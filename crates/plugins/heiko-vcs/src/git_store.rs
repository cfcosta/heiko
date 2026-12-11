//! Copying and updating a checkout's internal Git store from a local Git
//! repository without spawning `git`: hard-linking immutable object files
//! and mirroring upstream branches, tags, `HEAD`, and `shallow`.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
};

use crate::{
    clone::{Head, TRACKING},
    error::VcsError,
};

/// Fills the new Git store at `into` from the Git directory `from`:
/// the object files hard-linked (copied across file systems) from `from`
/// and every transitive Git alternate object directory (never copying
/// `info/alternates` or `info/http-alternates`), and the branches, tags,
/// `HEAD` and `shallow` as [`copy_upstream_refs`] takes them. Objects
/// never change once written, so sharing them is safe.
pub(crate) fn copy_git_store(from: &Path, into: &Path) -> std::io::Result<()> {
    let object_dirs = resolve_object_dirs(&from.join("objects"))?;
    let into_objects = into.join("objects");
    for obj_dir in &object_dirs {
        copy_objects_tree(obj_dir, &into_objects, true, false)?;
    }
    copy_upstream_refs(from, into, true)
}

/// Brings a store filled by [`copy_git_store`] up to date with its
/// source: the objects it lacks (object files never change, so the ones
/// it has are kept) from the source and all its transitive alternates,
/// and the source's branches and tags. A checkout's `HEAD` names the
/// branch checked out in it, not its default one, so the store keeps the
/// `origin/HEAD` it had from the import; a bare repository's is its
/// default branch, and comes along.
pub(crate) fn update_git_store(
    source: &Path,
    into: &Path,
) -> Result<(), VcsError> {
    let git_dir = source_git_dir(source)
        .ok_or_else(|| VcsError::NoLongerGitRepo(source.to_owned()))?;
    verify_matching_object_hash(&git_dir, into)?;
    (|| -> std::io::Result<()> {
        let object_dirs = resolve_object_dirs(&git_dir.join("objects"))?;
        let into_objects = into.join("objects");
        for obj_dir in &object_dirs {
            add_missing_objects(obj_dir, &into_objects, false)?;
        }
        copy_upstream_refs(&git_dir, into, git_dir == source)
    })()
    .map_err(|error| VcsError::UpdateGitStore {
        path: source.to_owned(),
        source: error,
    })
}

/// Ensures `source_git_dir` and `into` use the same Git object hash format.
fn verify_matching_object_hash(
    source_git_dir: &Path,
    into: &Path,
) -> Result<(), VcsError> {
    let source_repo = gix::open(source_git_dir).map_err(|error| {
        VcsError::UpdateGitStore {
            path: source_git_dir.to_owned(),
            source: io::Error::other(error.to_string()),
        }
    })?;
    let target_repo =
        crate::clone::open(into).map_err(|error| VcsError::NoGitStore {
            root: into.to_owned(),
            source: error,
        })?;
    if source_repo.object_hash() != target_repo.object_hash() {
        return Err(VcsError::UnsupportedObjectFormat {
            format: source_repo.object_hash().to_string(),
            reason: format!(
                "source uses {} while checkout uses {}",
                source_repo.object_hash(),
                target_repo.object_hash()
            ),
        });
    }
    Ok(())
}

/// Resolves `objects_dir` and every transitive alternate object directory
/// referenced by `info/alternates` (skipping `#` comments and blank lines,
/// resolving relative paths against the declaring `objects/` directory,
/// guarding against cycles, and failing fast if a declared alternate is
/// missing or unreadable).
fn resolve_object_dirs(objects_dir: &Path) -> io::Result<Vec<PathBuf>> {
    let mut resolved = Vec::new();
    let mut visited = HashSet::new();
    let mut queue = std::collections::VecDeque::new();
    if objects_dir.is_dir() {
        let canon = std::fs::canonicalize(objects_dir)
            .unwrap_or_else(|_| objects_dir.to_owned());
        visited.insert(canon);
        queue.push_back(objects_dir.to_owned());
    } else {
        return Ok(resolved);
    }
    while let Some(dir) = queue.pop_front() {
        resolved.push(dir.clone());
        let http_alt = dir.join("info").join("http-alternates");
        if http_alt.exists() {
            let text = std::fs::read_to_string(&http_alt)?;
            let has_entries = text.lines().any(|line| {
                let line = line.trim();
                !line.is_empty() && !line.starts_with('#')
            });
            if has_entries {
                return Err(io::Error::other(format!(
                    "HTTP Git alternates in {} are not supported",
                    http_alt.display()
                )));
            }
        }
        let alt_file = dir.join("info").join("alternates");
        let text = match std::fs::read_to_string(&alt_file) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        for raw_line in text.lines() {
            let line = raw_line.trim_end_matches('\r');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let alt_path = Path::new(line);
            let full = if alt_path.is_absolute() {
                alt_path.to_owned()
            } else {
                dir.join(alt_path)
            };
            // Fail fast if declared alternate is missing or unreadable.
            std::fs::read_dir(&full).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "Git alternate object directory {} (referenced by {}) \
                         is missing or unreadable: {error}",
                        full.display(),
                        alt_file.display()
                    ),
                )
            })?;
            let canon =
                std::fs::canonicalize(&full).unwrap_or_else(|_| full.clone());
            if visited.insert(canon) {
                queue.push_back(full);
            }
        }
    }
    Ok(resolved)
}

/// Makes the remote-tracking branches and tags of the store at `into`
/// the branches and tags of the Git directory `from`, as a fetch from
/// it would: those `from` lacks go (tags reconciled via upstream provenance
/// in [`crate::clone::mirror`] so local tags are preserved). With `head`,
/// `origin/HEAD` names the branch `from`'s `HEAD` does. `shallow`, the
/// commits of a shallow clone whose parents it lacks, comes too; a stale
/// one would cut history short, so it goes when `from` has none.
fn copy_upstream_refs(
    from: &Path,
    into: &Path,
    head: bool,
) -> std::io::Result<()> {
    use gix::{
        bstr::BString,
        refs::{
            Target,
            transaction::{Change, LogChange, PreviousValue, RefEdit},
        },
    };
    let other = |error: &dyn std::fmt::Display| {
        std::io::Error::other(error.to_string())
    };
    let source = gix::open(from).map_err(|error| other(&error))?;
    let target = crate::clone::open(into).map_err(|error| other(&error))?;
    if source.object_hash() != target.object_hash() {
        return Err(io::Error::other(format!(
            "object format mismatch: source uses {} while checkout uses {}",
            source.object_hash(),
            target.object_hash()
        )));
    }
    let mut edits = Vec::new();
    let mut branches = HashSet::new();
    let mut fetched_tags = HashMap::new();
    let references = source.references().map_err(|error| other(&error))?;
    for reference in references
        .prefixed("refs/heads/")
        .map_err(|error| other(&error))?
    {
        let reference = reference.map_err(|error| other(&error))?;
        let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
        else {
            continue;
        };
        let short = &reference.name().as_bstr()["refs/heads/".len()..];
        let mut name = BString::from(TRACKING);
        name.extend_from_slice(short);
        edits.push(RefEdit {
            change: Change::Update {
                log: LogChange::default(),
                expected: PreviousValue::Any,
                new: Target::Object(id),
            },
            name: name.try_into().map_err(|error| other(&error))?,
            deref: false,
        });
        branches.insert(BString::from(short));
    }
    for reference in references
        .prefixed("refs/tags/")
        .map_err(|error| other(&error))?
    {
        let reference = reference.map_err(|error| other(&error))?;
        let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
        else {
            continue;
        };
        let short = &reference.name().as_bstr()["refs/tags/".len()..];
        fetched_tags.insert(BString::from(short), id);
    }
    target
        .edit_references(edits)
        .map_err(|error| other(&error))?;
    let head = if head {
        match source.head_name().map_err(|error| other(&error))? {
            Some(name) => Head::of(name.as_bstr()),
            None => Head::Detached,
        }
    } else {
        Head::Keep
    };
    crate::clone::mirror(&target, &branches, &fetched_tags, head)
        .map_err(|error| other(&error))?;
    let shallow = from.join("shallow");
    if shallow.is_file() {
        std::fs::copy(&shallow, into.join("shallow"))?;
    } else if into.join("shallow").is_file() {
        std::fs::remove_file(into.join("shallow"))?;
    }
    Ok(())
}

/// Links (or copies) the object files under `from` that `into` lacks,
/// skipping lock files and `info/alternates` / `info/http-alternates`.
fn add_missing_objects(
    from: &Path,
    into: &Path,
    in_info_dir: bool,
) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(into)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = into.join(&name);
        if is_dir(&entry)? {
            let child_is_info = !in_info_dir && name == "info";
            add_missing_objects(&entry.path(), &target, child_is_info)?;
        } else if !skipped_object(&entry, in_info_dir) && !target.exists() {
            link_or_copy(&entry, &target)?;
        }
    }
    Ok(())
}

/// Resolves the Git directory of a repository working tree at `repo_root`:
/// follows `gitdir: <path>` (relative or absolute) when `.git` is a regular
/// file (such as `git init --separate-git-dir`), otherwise returns
/// `repo_root/.git`.
pub(crate) fn resolve_git_dir(repo_root: &Path) -> PathBuf {
    let dot_git = repo_root.join(".git");
    if dot_git.is_file()
        && let Ok(text) = std::fs::read_to_string(&dot_git)
        && let Some(target) = text.trim().strip_prefix("gitdir:")
    {
        let target = target.trim();
        if !target.is_empty() {
            let pointed = PathBuf::from(target);
            return if pointed.is_absolute() {
                pointed
            } else {
                repo_root.join(pointed)
            };
        }
    }
    dot_git
}

/// The directory holding a repository's objects and refs: `.git` of a
/// checkout, the common directory of a linked worktree or separate Git
/// directory, or the repository itself when it is bare.
pub(crate) fn source_git_dir(source: &Path) -> Option<PathBuf> {
    let dot_git = source.join(".git");
    let dir = if dot_git.is_dir() {
        dot_git
    } else if dot_git.is_file() {
        let pointed = resolve_git_dir(source);
        match std::fs::read_to_string(pointed.join("commondir")) {
            Ok(common) => pointed.join(common.trim()),
            Err(_) => pointed,
        }
    } else {
        source.to_owned()
    };
    (dir.join("objects").is_dir() && dir.join("HEAD").is_file()).then_some(dir)
}

/// Copies the object files under `from` to `into`, hard-linking them when
/// `link` is set and the file system allows it, skipping lock files and
/// `info/alternates` / `info/http-alternates`.
fn copy_objects_tree(
    from: &Path,
    into: &Path,
    link: bool,
    in_info_dir: bool,
) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(into)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = into.join(&name);
        if is_dir(&entry)? {
            let child_is_info = !in_info_dir && name == "info";
            copy_objects_tree(&entry.path(), &target, link, child_is_info)?;
        } else if skipped_object(&entry, in_info_dir) {
            continue;
        } else if link {
            link_or_copy(&entry, &target)?;
        } else {
            copy(&entry, &target)?;
        }
    }
    Ok(())
}

/// Whether `entry` is a directory; one that went away is not.
fn is_dir(entry: &std::fs::DirEntry) -> std::io::Result<bool> {
    match entry.file_type() {
        Ok(kind) => Ok(kind.is_dir()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Hard-links `entry`, an object file, to `target`, or copies it when
/// linking fails. A `target` that exists already is kept: jj may have
/// written the same object meanwhile, and an object's name is its
/// content's hash.
fn link_or_copy(
    entry: &std::fs::DirEntry,
    target: &Path,
) -> std::io::Result<()> {
    if skipped(entry) {
        return Ok(());
    }
    match std::fs::hard_link(entry.path(), target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            Ok(())
        }
        Err(_) => match copy(entry, target) {
            Err(_) if target.exists() => Ok(()),
            copied => copied,
        },
    }
}

/// Copies `entry` to `target`. Git may be working in the store as it is
/// copied, as background maintenance does after a commit: its lock
/// files are skipped, and a file that goes away before it is copied was
/// one of git's own temporary files.
fn copy(entry: &std::fs::DirEntry, target: &Path) -> std::io::Result<()> {
    if skipped(entry) {
        return Ok(());
    }
    match std::fs::copy(entry.path(), target) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// Git's lock files, which belong to whatever git process holds them.
fn skipped(entry: &std::fs::DirEntry) -> bool {
    entry.file_name().to_string_lossy().ends_with(".lock")
}

/// Object-store files never copied into an independent checkout: lock files,
/// and `info/alternates` / `info/http-alternates` (whose objects are
/// materialized directly instead).
fn skipped_object(entry: &std::fs::DirEntry, in_info_dir: bool) -> bool {
    if skipped(entry) {
        return true;
    }
    if in_info_dir {
        let name = entry.file_name();
        return name == "alternates" || name == "http-alternates";
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git's lock files are left out of a copy of its store: they belong
    /// to a git process that may be working in the source.
    #[test]
    fn a_copy_leaves_out_git_lock_files() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::create_dir_all(from.join("ab")).unwrap();
        std::fs::write(from.join("ab").join("cdef"), "object").unwrap();
        std::fs::write(from.join("maintenance.lock"), "").unwrap();
        let into = dir.path().join("into");
        copy_objects_tree(&from, &into, true, false).unwrap();
        assert!(into.join("ab").join("cdef").exists());
        assert!(!into.join("maintenance.lock").exists());
        let again = dir.path().join("again");
        add_missing_objects(&from, &again, false).unwrap();
        assert!(!again.join("maintenance.lock").exists());
    }

    /// An update links in the objects its copy lacks while jj may write
    /// objects into the same store: a chat's commit can write a file
    /// upstream has too. An object that appears between the check and
    /// the link is the same object, since its name is its content's
    /// hash, and is kept.
    #[test]
    fn an_object_written_meanwhile_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        std::fs::create_dir_all(&from).unwrap();
        std::fs::write(from.join("cdef"), "object").unwrap();
        let into = dir.path().join("into");
        std::fs::create_dir_all(&into).unwrap();
        let target = into.join("cdef");
        std::fs::write(&target, "object").unwrap();
        // Object files are read-only, as git and jj write them.
        let mut mode = std::fs::metadata(&target).unwrap().permissions();
        mode.set_readonly(true);
        std::fs::set_permissions(&target, mode).unwrap();
        let entry = std::fs::read_dir(&from).unwrap().next().unwrap().unwrap();
        link_or_copy(&entry, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "object");
    }
}
