//! Copying and updating a checkout's internal Git store from a local Git
//! repository without spawning `git`: hard-linking immutable object files
//! and mirroring upstream branches, tags, `HEAD`, and `shallow`.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use crate::{
    clone::{Head, TRACKING},
    error::VcsError,
};

/// Fills the new Git store at `into` from the Git directory `from`:
/// the object files hard-linked (copied across file systems), and the
/// branches, tags, `HEAD` and `shallow` as [`copy_upstream_refs`] takes
/// them. Objects never change once written, so sharing them is safe.
pub(crate) fn copy_git_store(from: &Path, into: &Path) -> std::io::Result<()> {
    copy_tree(&from.join("objects"), &into.join("objects"), true)?;
    copy_upstream_refs(from, into, true)
}

/// Brings a store filled by [`copy_git_store`] up to date with its
/// source: the objects it lacks (object files never change, so the ones
/// it has are kept), and the source's branches and tags. A checkout's
/// `HEAD` names the branch checked out in it, not its default one, so
/// the store keeps the `origin/HEAD` it had from the import; a bare
/// repository's is its default branch, and comes along.
pub(crate) fn update_git_store(
    source: &Path,
    into: &Path,
) -> Result<(), VcsError> {
    let git_dir = source_git_dir(source)
        .ok_or_else(|| VcsError::NoLongerGitRepo(source.to_owned()))?;
    (|| -> std::io::Result<()> {
        add_missing(&git_dir.join("objects"), &into.join("objects"))?;
        copy_upstream_refs(&git_dir, into, git_dir == source)
    })()
    .map_err(|error| VcsError::UpdateGitStore {
        path: source.to_owned(),
        source: error,
    })
}

/// Makes the remote-tracking branches and tags of the store at `into`
/// the branches and tags of the Git directory `from`, as a fetch from
/// it would: those `from` lacks go. With `head`, `origin/HEAD` names the
/// branch `from`'s `HEAD` does. `shallow`, the commits of a shallow
/// clone whose parents it lacks, comes too; a stale one would cut
/// history short, so it goes when `from` has none.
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
    let mut edits = Vec::new();
    let mut upstream = |prefix: &str,
                        into_prefix: &str|
     -> std::io::Result<HashSet<BString>> {
        let mut names = HashSet::new();
        let references = source.references().map_err(|error| other(&error))?;
        for reference in
            references.prefixed(prefix).map_err(|error| other(&error))?
        {
            let reference = reference.map_err(|error| other(&error))?;
            let Some(id) = reference.target().try_id().map(ToOwned::to_owned)
            else {
                continue;
            };
            let short = &reference.name().as_bstr()[prefix.len()..];
            let mut name = BString::from(into_prefix);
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
            names.insert(short.into());
        }
        Ok(names)
    };
    let branches = upstream("refs/heads/", TRACKING)?;
    let tags = upstream("refs/tags/", "refs/tags/")?;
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
    crate::clone::mirror(&target, &branches, &tags, head)
        .map_err(|error| other(&error))?;
    let shallow = from.join("shallow");
    if shallow.is_file() {
        std::fs::copy(&shallow, into.join("shallow"))?;
    } else if into.join("shallow").is_file() {
        std::fs::remove_file(into.join("shallow"))?;
    }
    Ok(())
}

/// Links (or copies) the files under `from` that `into` lacks.
fn add_missing(from: &Path, into: &Path) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(into)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = into.join(entry.file_name());
        if is_dir(&entry)? {
            add_missing(&entry.path(), &target)?;
        } else if !target.exists() {
            link_or_copy(&entry, &target)?;
        }
    }
    Ok(())
}

/// The directory holding a repository's objects and refs: `.git` of a
/// checkout, the common directory of a linked worktree, or the
/// repository itself when it is bare.
pub(crate) fn source_git_dir(source: &Path) -> Option<PathBuf> {
    let dot_git = source.join(".git");
    let dir = if dot_git.is_dir() {
        dot_git
    } else if dot_git.is_file() {
        // A linked worktree: `gitdir: <path>`, whose `commondir` names
        // the repository the worktree belongs to.
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let pointed =
            PathBuf::from(text.trim().strip_prefix("gitdir:")?.trim());
        let pointed = if pointed.is_absolute() {
            pointed
        } else {
            source.join(pointed)
        };
        match std::fs::read_to_string(pointed.join("commondir")) {
            Ok(common) => pointed.join(common.trim()),
            Err(_) => pointed,
        }
    } else {
        source.to_owned()
    };
    (dir.join("objects").is_dir() && dir.join("HEAD").is_file()).then_some(dir)
}

/// Copies the files under `from` to `into`, hard-linking them when
/// `link` is set and the file system allows it.
fn copy_tree(from: &Path, into: &Path, link: bool) -> std::io::Result<()> {
    if !from.is_dir() {
        return Ok(());
    }
    std::fs::create_dir_all(into)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = into.join(entry.file_name());
        if is_dir(&entry)? {
            copy_tree(&entry.path(), &target, link)?;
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
        copy_tree(&from, &into, true).unwrap();
        assert!(into.join("ab").join("cdef").exists());
        assert!(!into.join("maintenance.lock").exists());
        let again = dir.path().join("again");
        add_missing(&from, &again).unwrap();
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
