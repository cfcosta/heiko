//! The remote of the repository a folder is in (`ctx.files.remote`, ADR
//! 0050, gap L), read from its Git config without running Git, as
//! heiko-memory read it: a Git checkout (`.git` a directory, or a file
//! pointing at one), or a jj repository, whose Git store
//! `.jj/repo/store/git_target` names. `origin` when there is one, else
//! the first remote listed.

use std::path::{Path, PathBuf};

/// Maximum bytes read from a single `.git` pointer or config file.
const MAX_CONFIG_BYTES: u64 = 1024 * 1024;

/// The remote URL of the repository holding `folder`, as its config
/// writes it; `None` when it is in none or has no remote. Reads only
/// `.git` / `.jj` metadata (bounded by [`MAX_CONFIG_BYTES`]) and returns
/// only the remote URL string.
pub async fn of_folder(folder: &Path) -> Option<String> {
    of_folder_inner(folder, None).await
}

/// The remote URL of the repository holding `folder`, as its config
/// writes it; `None` when it is in none, has no remote, or would walk
/// or follow indirections outside canonical `roots`.
pub async fn of_folder_confined(
    folder: &Path,
    roots: &[PathBuf],
) -> Option<String> {
    of_folder_inner(folder, Some(roots)).await
}

async fn of_folder_inner(
    folder: &Path,
    roots: Option<&[PathBuf]>,
) -> Option<String> {
    let canon_folder = tokio::fs::canonicalize(folder).await.ok()?;
    for dir in canon_folder.ancestors() {
        if let Some(roots) = roots
            && !roots.iter().any(|root| dir.starts_with(root))
        {
            break;
        }
        if let Some(git) = git_dir(dir, roots).await {
            let config_path = git.join("config");
            let canon_config = check_root(config_path, roots).await?;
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
    let canon = tokio::fs::canonicalize(&path).await.ok()?;
    match roots {
        Some(roots) => roots
            .iter()
            .any(|root| canon.starts_with(root))
            .then_some(canon),
        None => Some(canon),
    }
}

async fn git_dir(dir: &Path, roots: Option<&[PathBuf]>) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if let Ok(meta) = tokio::fs::metadata(&dot_git).await {
        if meta.is_dir() {
            let dot_git = check_root(dot_git, roots).await?;
            return common(dot_git, roots).await;
        }
        if meta.is_file() {
            let dot_git = check_root(dot_git, roots).await?;
            let text = read_text_bounded(&dot_git).await?;
            let target = text.trim().strip_prefix("gitdir:")?.trim();
            let resolved = check_root(dir.join(target), roots).await?;
            return common(resolved, roots).await;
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
    } else {
        repo = check_root(repo, roots).await?;
    }
    let store = repo.join("store");
    let git_target = check_root(store.join("git_target"), roots).await?;
    let target = read_text_bounded(&git_target).await?;
    check_root(store.join(target.trim()), roots).await
}

async fn common(git: PathBuf, roots: Option<&[PathBuf]>) -> Option<PathBuf> {
    let commondir = git.join("commondir");
    if let Some(checked) = check_root(commondir, roots).await
        && let Some(text) = read_text_bounded(&checked).await
    {
        return check_root(git.join(text.trim()), roots).await;
    }
    Some(git)
}

/// The URL of `origin` in a Git config, else of the first remote.
pub fn from_config(config: &str) -> Option<String> {
    use gix::bstr::ByteSlice as _;
    let file = gix::config::File::try_from(config).ok()?;
    let mut first = None;
    for section in file.sections_by_name("remote")? {
        let Some(name) = section.header().subsection_name() else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        let Some(url) = section.value("url") else {
            continue;
        };
        let url = url.to_str().ok()?.trim().to_owned();
        if url.is_empty() {
            continue;
        }
        if name == "origin" {
            return Some(url);
        }
        if first.is_none() {
            first = Some(url);
        }
    }
    first
}

/// A remote's URL as one string whichever way it is written: the host
/// lowercased, then the path, without a scheme, user, port, `.git` or
/// trailing slash. `git@github.com:o/n.git`, `ssh://git@github.com/o/n`
/// and `https://github.com/o/n` are all `github.com/o/n`. A local path
/// stays a path. `None` for an empty one.
pub fn normalize(url: &str) -> Option<String> {
    use gix::bstr::{BStr, ByteSlice as _};
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    // `gix::url` only recognizes bracketed IPv6 SCP URLs when `[` is at byte 0;
    // strip an SCP `user@` prefix before `[` since `normalize` discards `user`.
    let candidate = if !url.contains("://")
        && let Some((user, rest)) = url.split_once("@[")
        && !user.contains(['/', ':'])
        && rest.contains("]:")
    {
        &url[user.len() + 1..]
    } else {
        url
    };
    let parsed = gix::url::parse(BStr::new(candidate)).ok()?;
    let path = parsed.path.to_str().ok()?;
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let path = path.trim_end_matches('/');
    Some(match parsed.host() {
        Some(host) if !host.is_empty() => {
            let host = host.to_ascii_lowercase();
            if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]/{path}")
            } else {
                format!("{host}/{path}")
            }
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
        assert_eq!(of_folder_confined(&nested, &roots).await, None);

        // `.git` pointer file escaping outside `root` must NOT be followed.
        std::fs::write(
            root.join(".git"),
            format!("gitdir: {}\n", outside_git.display()),
        )
        .unwrap();
        assert_eq!(of_folder_confined(&nested, &roots).await, None);

        // Valid `.git` directory inside `root` IS discovered.
        std::fs::remove_file(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(
            root.join(".git/config"),
            "[remote \"origin\"]\n\turl = https://inside.example/repo.git\n",
        )
        .unwrap();
        assert_eq!(
            of_folder_confined(&nested, &roots).await.as_deref(),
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
            std::fs::write(root.join(".git/commondir"), "../../outside_git\n")
                .unwrap();
        }

        let roots = vec![std::fs::canonicalize(&root).unwrap()];
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let got = rt.block_on(of_folder_confined(&target_dir, &roots));
        assert_eq!(got, None, "leaked remote from outside root");
    }

    #[test]
    fn from_config_prefers_origin_and_handles_git_syntax() {
        let cfg = r#"
[remote "upstream"]
    url = https://github.com/acme/upstream.git
[remote "origin"]
    URL = "git@github.com:acme/app.git" # trailing comment
"#;
        assert_eq!(
            from_config(cfg).as_deref(),
            Some("git@github.com:acme/app.git")
        );

        let no_origin = r#"
[remote "upstream"]
    url = https://github.com/acme/first.git
[remote "fork"]
    url = https://github.com/acme/second.git
"#;
        assert_eq!(
            from_config(no_origin).as_deref(),
            Some("https://github.com/acme/first.git")
        );
    }

    #[test]
    fn normalize_handles_scp_https_local_and_ipv6_hosts() {
        assert_eq!(
            normalize("git@github.com:acme/app.git").as_deref(),
            Some("github.com/acme/app")
        );
        assert_eq!(
            normalize("ssh://git@GitHub.com:22/acme/app/").as_deref(),
            Some("github.com/acme/app")
        );
        assert_eq!(
            normalize("https://[::1]:8080/acme/app.git").as_deref(),
            Some("[::1]/acme/app")
        );
        assert_eq!(
            normalize("ssh://git@[::1]:22/acme/app.git").as_deref(),
            Some("[::1]/acme/app")
        );
        assert_eq!(
            normalize("git@[::1]:acme/app.git").as_deref(),
            Some("[::1]/acme/app")
        );
        assert_eq!(
            normalize("[::1]:acme/app.git").as_deref(),
            Some("[::1]/acme/app")
        );
        assert_eq!(
            normalize("/srv/git/app.git").as_deref(),
            Some("/srv/git/app")
        );
        assert_eq!(normalize("   "), None);
    }
}
