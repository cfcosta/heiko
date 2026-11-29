//! The remote of the repository a folder is in (`ctx.files.remote`, ADR
//! 0050, gap L), read from its Git config without running Git, as
//! heiko-memory read it: a Git checkout (`.git` a directory, or a file
//! pointing at one), or a jj repository, whose Git store
//! `.jj/repo/store/git_target` names. `origin` when there is one, else
//! the first remote listed.

use std::path::{Path, PathBuf};

/// The remote URL of the repository holding `folder`, as its config
/// writes it; `None` when it is in none, or has no remote.
pub fn of_folder(folder: &Path) -> Option<String> {
    folder
        .ancestors()
        .find_map(git_dir)
        .and_then(|dir| std::fs::read_to_string(dir.join("config")).ok())
        .and_then(|config| from_config(&config))
}

/// Maximum bytes read from a single `.git` pointer or config file.
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// Async counterpart to [`of_folder`], reading repository metadata via tokio.
pub async fn of_folder_async(folder: &Path) -> Option<String> {
    for dir in folder.ancestors() {
        if let Some(git) = git_dir_async(dir, None).await {
            let config = read_text_bounded(&git.join("config")).await?;
            return from_config(&config);
        }
    }
    None
}

/// Like [`of_folder_async`], but confines ancestor walks and any `.git`,
/// `commondir`, `.jj/repo`, or `git_target` indirections to canonical `roots`.
pub async fn of_folder_confined_async(
    folder: &Path,
    roots: &[PathBuf],
) -> Option<String> {
    let canon_folder = tokio::fs::canonicalize(folder).await.ok()?;
    for dir in canon_folder.ancestors() {
        if !roots.iter().any(|root| dir.starts_with(root)) {
            break;
        }
        if let Some(git) = git_dir_async(dir, Some(roots)).await {
            let config_path = git.join("config");
            let canon_config =
                tokio::fs::canonicalize(&config_path).await.ok()?;
            if !roots.iter().any(|root| canon_config.starts_with(root)) {
                return None;
            }
            let config = read_text_bounded(&canon_config).await?;
            return from_config(&config);
        }
    }
    None
}

async fn read_text_bounded(path: &Path) -> Option<String> {
    use tokio::io::AsyncReadExt as _;
    let file = tokio::fs::File::open(path).await.ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .ok()?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return None;
    }
    String::from_utf8(bytes).ok()
}

async fn check_root(
    path: PathBuf,
    roots: Option<&[PathBuf]>,
) -> Option<PathBuf> {
    let Some(roots) = roots else {
        return Some(path);
    };
    let canon = tokio::fs::canonicalize(&path).await.ok()?;
    roots.iter().any(|root| canon.starts_with(root)).then_some(canon)
}

async fn git_dir_async(
    dir: &Path,
    roots: Option<&[PathBuf]>,
) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if let Ok(meta) = tokio::fs::metadata(&dot_git).await {
        if meta.is_dir() {
            let dot_git = check_root(dot_git, roots).await?;
            return common_async(dot_git, roots).await;
        }
        if meta.is_file() {
            let dot_git = check_root(dot_git, roots).await?;
            let text = read_text_bounded(&dot_git).await?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            let resolved = check_root(dir.join(target), roots).await?;
            return common_async(resolved, roots).await;
        }
    }
    let mut repo = dir.join(".jj").join("repo");
    if tokio::fs::metadata(&repo)
        .await
        .is_ok_and(|meta| meta.is_file())
    {
        let repo_file = check_root(repo, roots).await?;
        let text = read_text_bounded(&repo_file).await?;
        repo = check_root(dir.join(".jj").join(text.trim()), roots).await?;
    } else if roots.is_some() {
        repo = check_root(repo, roots).await?;
    }
    let store = repo.join("store");
    let git_target = check_root(store.join("git_target"), roots).await?;
    let target = read_text_bounded(&git_target).await?;
    check_root(store.join(target.trim()), roots).await
}

async fn common_async(
    git: PathBuf,
    roots: Option<&[PathBuf]>,
) -> Option<PathBuf> {
    let commondir = git.join("commondir");
    if let Ok(checked) = check_root(commondir.clone(), roots)
        .await
        .ok_or(())
        && let Some(text) = read_text_bounded(&checked).await
    {
        return check_root(git.join(text.trim()), roots).await;
    }
    Some(git)
}

/// The Git directory of the repository whose top is `dir`, if it is
/// one: the one whose config holds the remotes.
fn git_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(common(dot_git));
    }
    if dot_git.is_file() {
        let text = std::fs::read_to_string(&dot_git).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        return Some(common(dir.join(target)));
    }
    let mut repo = dir.join(".jj").join("repo");
    if repo.is_file() {
        // A secondary jj workspace: the file names the repository.
        let text = std::fs::read_to_string(&repo).ok()?;
        repo = dir.join(".jj").join(text.trim());
    }
    let store = repo.join("store");
    let target = std::fs::read_to_string(store.join("git_target")).ok()?;
    Some(store.join(target.trim()))
}

/// A worktree's Git directory names the shared one in `commondir`.
fn common(git: PathBuf) -> PathBuf {
    match std::fs::read_to_string(git.join("commondir")) {
        Ok(text) => git.join(text.trim()),
        Err(_) => git,
    }
}

/// The URL of `origin` in a Git config, else of the first remote.
pub fn from_config(config: &str) -> Option<String> {
    let mut remotes: Vec<(String, String)> = Vec::new();
    let mut section: Option<String> = None;
    for line in config.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(header) =
            line.strip_prefix('[').and_then(|l| l.strip_suffix(']'))
        {
            section = header
                .trim()
                .strip_prefix("remote")
                .map(|name| name.trim().trim_matches('"').to_owned())
                .filter(|name| !name.is_empty());
            continue;
        }
        let Some(name) = &section else { continue };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("url") {
            let value = value.trim().trim_matches('"').to_owned();
            if !remotes.iter().any(|(each, _)| each == name) {
                remotes.push((name.clone(), value));
            }
        }
    }
    remotes
        .iter()
        .find(|(name, _)| name == "origin")
        .or_else(|| remotes.first())
        .map(|(_, url)| url.clone())
}

/// A remote's URL as one string whichever way it is written: the host
/// lowercased, then the path, without a scheme, user, port, `.git` or
/// trailing slash. `git@github.com:o/n.git`, `ssh://git@github.com/o/n`
/// and `https://github.com/o/n` are all `github.com/o/n`. A local path
/// stays a path. `None` for an empty one.
pub fn normalize(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    let (host, path) = if let Some((_, rest)) = url.split_once("://") {
        // scheme://[user@]host[:port]/path
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host);
        (Some(host), path)
    } else if !url.starts_with('/')
        && let Some((authority, path)) = url.split_once(':')
        && !authority.contains('/')
    {
        // scp-like: [user@]host:path
        let host = authority.rsplit('@').next().unwrap_or(authority);
        (Some(host), path)
    } else {
        (None, url)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.trim_end_matches('/');
    Some(match host {
        Some(host) if !host.is_empty() => {
            format!("{}/{path}", host.to_ascii_lowercase())
        }
        _ => format!("/{path}"),
    })
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    #[tokio::test]
    async fn confined_remote_blocks_parent_walk_and_escaping_gitdir() {
        let dir = tempfile::tempdir().unwrap();
        let parent_git = dir.path().join(".git");
        let outside_git = dir.path().join("outside-git");
        let root = dir.path().join("workspace");
        let nested = root.join("sub");
        std::fs::create_dir_all(&parent_git).unwrap();
        std::fs::create_dir_all(&outside_git).unwrap();
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(
            parent_git.join("config"),
            "[remote \"origin\"]\n\turl = https://parent.example/secret.git\n",
        )
        .unwrap();
        std::fs::write(
            outside_git.join("config"),
            "[remote \"origin\"]\n\turl = https://outside.example/secret.git\n",
        )
        .unwrap();

        let roots = vec![std::fs::canonicalize(&root).unwrap()];
        // Parent `.git/config` above `root` must NOT be discovered.
        assert_eq!(of_folder_confined_async(&nested, &roots).await, None);

        // `.git` pointer file escaping outside `root` must NOT be followed.
        std::fs::write(
            root.join(".git"),
            format!("gitdir: {}\n", outside_git.display()),
        )
        .unwrap();
        assert_eq!(of_folder_confined_async(&nested, &roots).await, None);

        // Valid `.git` directory inside `root` IS discovered.
        std::fs::remove_file(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(
            root.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://inside.example/repo.git\n",
        )
        .unwrap();
        assert_eq!(
            of_folder_confined_async(&nested, &roots).await.as_deref(),
            Some("https://inside.example/repo.git")
        );
    }

    #[hegel::test(test_cases = 50)]
    fn confined_remote_never_reads_outside_roots(tc: hegel::TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let outside_git = dir.path().join("outside_git");
        let root = dir.path().join("ws");
        std::fs::create_dir_all(&outside_git).unwrap();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            outside_git.join("config"),
            "[remote \"origin\"]\n\turl = https://secret.example/x.git\n",
        )
        .unwrap();
        // Also place a `.git` above `root`.
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(
            dir.path().join(".git/config"),
            "[remote \"origin\"]\n\turl = https://parent.example/y.git\n",
        )
        .unwrap();

        let depth = tc.draw(gs::integers::<usize>().max_value(3));
        let mut target_dir = root.clone();
        for i in 0..depth {
            target_dir = target_dir.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&target_dir).unwrap();

        let escape_mode = tc.draw(gs::integers::<u8>().max_value(2));
        if escape_mode == 1 {
            std::fs::write(
                root.join(".git"),
                format!("gitdir: {}\n", outside_git.display()),
            )
            .unwrap();
        } else if escape_mode == 2 {
            std::fs::create_dir_all(root.join(".git")).unwrap();
            std::fs::write(
                root.join(".git/commondir"),
                "../../outside_git\n",
            )
            .unwrap();
        }

        let roots = vec![std::fs::canonicalize(&root).unwrap()];
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let got = rt.block_on(of_folder_confined_async(&target_dir, &roots));
        assert_eq!(got, None, "leaked remote from outside root");
    }
}
