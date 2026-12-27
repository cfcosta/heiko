//! Read-only repository snapshots for recursive inference.
//!
//! Only capture needs the workspace lock. Every read thereafter runs
//! against the pinned repo and commit, even if the parent keeps editing.

#![allow(
    clippy::disallowed_methods,
    reason = "jj tree jobs use the blocking pool (ADR 0028)"
)]

use std::sync::Arc;

use futures_util::StreamExt as _;
use heiko_ui_plugin::{
    registry::HostFuture,
    vcs::{RepoFileList, RepoFileSlice, RepoTreeReader, RepoTreeSource},
};
use jj_lib::{
    backend::TreeValue,
    commit::Commit,
    object_id::ObjectId as _,
    repo::{ReadonlyRepo, Repo},
    repo_path::RepoPathBuf,
};
use pollster::block_on;

use crate::{Vcs, session, types::ChangeRef};

#[derive(Clone)]
struct Tree {
    repo: Arc<ReadonlyRepo>,
    wc: Commit,
}

impl RepoTreeSource for Vcs {
    fn snapshot(
        &self,
    ) -> HostFuture<'_, Result<Arc<dyn RepoTreeReader>, String>> {
        Box::pin(async move {
            self.call(|worker| {
                let session::Snapshot { repo, wc, .. } =
                    session::snapshot(worker)?;
                Ok(Arc::new(Tree { repo, wc }) as Arc<dyn RepoTreeReader>)
            })
            .await
            .map_err(|err| err.to_string())
        })
    }
}

impl RepoTreeReader for Tree {
    fn list_files<'a>(
        &'a self,
        prefix: Option<&'a str>,
        rev: Option<&'a str>,
        limit: usize,
    ) -> HostFuture<'a, Result<RepoFileList, String>> {
        let tree = self.clone();
        let prefix = prefix.map(str::to_owned);
        let rev = rev.map(str::to_owned);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                tree.list(prefix.as_deref(), rev.as_deref(), limit)
            })
            .await
            .map_err(|err| err.to_string())?
        })
    }

    fn read_file<'a>(
        &'a self,
        path: &'a str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        rev: Option<&'a str>,
    ) -> HostFuture<'a, Result<RepoFileSlice, String>> {
        let tree = self.clone();
        let path = path.to_owned();
        let rev = rev.map(str::to_owned);
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                tree.read(&path, start_line, end_line, rev.as_deref())
            })
            .await
            .map_err(|err| err.to_string())?
        })
    }
}

/// Maximum entries returned by [`Tree::list`].
const MAX_TREE_LIST_FILES: usize = 500;
/// Maximum UTF-8 bytes returned per [`Tree::read`] slice.
const MAX_TREE_READ_BYTES: usize = 64 * 1024;
/// Maximum raw bytes read from a single object before refusing to slice.
const MAX_TREE_RAW_BYTES: usize = 4 * 1024 * 1024;

impl Tree {
    fn at(&self, rev: Option<&str>) -> Result<Commit, String> {
        let Some(rev) = rev else {
            return Ok(self.wc.clone());
        };
        let change = ChangeRef::parse(rev).map_err(|err| err.to_string())?;
        session::resolve(self.repo.as_ref(), &change)
            .map_err(|err| err.to_string())
    }

    fn list(
        &self,
        prefix: Option<&str>,
        rev: Option<&str>,
        limit: usize,
    ) -> Result<RepoFileList, String> {
        let commit = self.at(rev)?;
        let normalized_prefix = prefix
            .map(|p| p.trim().trim_start_matches("./").trim_start_matches('/'))
            .filter(|p| !p.is_empty());
        let cap = limit.clamp(1, MAX_TREE_LIST_FILES);
        let tree = commit.tree();
        let (files, truncated) = block_on(async {
            let mut files = Vec::new();
            let mut truncated = false;
            let mut stream = tree.entries();
            while let Some((path, value)) = stream.next().await {
                value.map_err(|err| err.to_string())?;
                let rel = path.as_internal_file_string();
                if let Some(pref) = normalized_prefix
                    && !rel.starts_with(pref)
                {
                    continue;
                }
                if files.len() >= cap {
                    truncated = true;
                    break;
                }
                files.push(rel.to_owned());
            }
            Ok::<_, String>((files, truncated))
        })?;
        Ok(RepoFileList {
            rev: commit.id().hex(),
            files,
            truncated,
        })
    }

    fn read(
        &self,
        path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
        rev: Option<&str>,
    ) -> Result<RepoFileSlice, String> {
        use futures_util::AsyncReadExt as _;
        let commit = self.at(rev)?;
        let resolved_rev = commit.id().hex();
        if path.is_empty() {
            return Err("path must not be empty".into());
        }
        let repo_path = RepoPathBuf::from_relative_path(path)
            .map_err(|e| format!("invalid path `{path}`: {e}"))?;
        let value = block_on(commit.tree().path_value(&repo_path))
            .map_err(|e| e.to_string())?;
        let file_id = match value.as_resolved() {
            Some(Some(TreeValue::File { id, .. })) => id.clone(),
            Some(None) => {
                return Err(format!(
                    "file not found at rev {resolved_rev}: {path}"
                ));
            }
            None => {
                return Err(format!(
                    "file has unresolved conflicts at rev {resolved_rev}: {path}"
                ));
            }
            Some(Some(_)) => {
                return Err(format!("path is not a regular file: {path}"));
            }
        };
        let bytes = block_on(async {
            let reader = self
                .repo
                .store()
                .read_file(&repo_path, &file_id)
                .await
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            reader
                .take(MAX_TREE_RAW_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|e| format!("read `{path}`: {e}"))?;
            Ok::<_, String>(bytes)
        })?;
        file_slice(resolved_rev, path, start_line, end_line, &bytes)
    }
}

/// A slice never splits a UTF-8 character or silently substitutes another
/// line. An oversized first line returns its bounded prefix.
fn file_slice(
    rev: String,
    path: &str,
    start: Option<usize>,
    end: Option<usize>,
    bytes: &[u8],
) -> Result<RepoFileSlice, String> {
    if bytes.len() > MAX_TREE_RAW_BYTES {
        return Err(format!(
            "file `{path}` exceeds {MAX_TREE_RAW_BYTES}-byte read limit"
        ));
    }
    if bytes.contains(&0) {
        return Err(format!(
            "binary file cannot be read as UTF-8 text: {path}"
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("file is not UTF-8 text: {path}"))?;
    let total_lines = text.lines().count();
    let start = start.unwrap_or(1);
    let end = end.unwrap_or(usize::MAX);
    if start == 0 || end < start || start > total_lines.max(1) {
        return Err(format!(
            "invalid line range for {path} ({total_lines} lines)"
        ));
    }
    let mut content = String::new();
    let mut end_line = 0;
    let mut truncated = start > 1;
    for (index, line) in text.lines().take(end).enumerate().skip(start - 1) {
        let separator = index > start - 1;
        if content.len() + usize::from(separator) + line.len()
            > MAX_TREE_READ_BYTES
        {
            if !separator {
                content.push_str(
                    &line[..line.floor_char_boundary(MAX_TREE_READ_BYTES)],
                );
                end_line = start;
            }
            truncated = true;
            break;
        }
        if separator {
            content.push('\n');
        }
        content.push_str(line);
        end_line = index + 1;
    }
    Ok(RepoFileSlice {
        rev,
        path: path.to_owned(),
        content,
        start_line: start.min(total_lines),
        end_line,
        total_lines,
        truncated: truncated || end_line < total_lines,
    })
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::vcs::RepoTreeSource as _;

    use crate::{Identity, Vcs, ops};
    #[test]
    fn tree_list_and_read_work_at_wc_and_explicit_rev_and_reject_binary() {
        heiko_testing::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let vcs = Vcs::init(dir.path(), Identity::default()).await.unwrap();

            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            std::fs::write(
                dir.path().join("src/a.txt"),
                "line1\nline2\nline3\nline4\n",
            )
            .unwrap();
            std::fs::write(dir.path().join("bin.dat"), b"\x00\x01\x02binary")
                .unwrap();

            let (committed, _) = vcs
                .call(|w| ops::commit(w, "feat: add files".into(), None, None))
                .await
                .unwrap();
            let first_rev = committed.details["committed"]["change_id"]
                .as_str()
                .unwrap()
                .to_owned();

            // Mutate working copy after commit so @ differs from first_rev.
            std::fs::write(dir.path().join("src/a.txt"), "updated\n").unwrap();

            let tree = vcs.snapshot().await.unwrap();
            let listed = tree.list_files(Some("src/"), None, 50).await.unwrap();
            assert_eq!(listed.files, vec!["src/a.txt"]);
            assert!(!listed.truncated);

            // Snapshotting again rewrites the same jj change. The earlier
            // reader must still see the old commit for every default read.
            std::fs::write(dir.path().join("src/a.txt"), "newer\n").unwrap();
            let fresh = vcs.snapshot().await.unwrap();
            let current = fresh
                .read_file("src/a.txt", None, None, None)
                .await
                .unwrap();
            assert_eq!(current.content, "newer");
            assert_ne!(listed.rev, current.rev);

            let at_wc =
                tree.read_file("src/a.txt", None, None, None).await.unwrap();
            assert_eq!(at_wc.rev, listed.rev);
            assert_eq!(at_wc.content, "updated");
            assert_eq!(at_wc.total_lines, 1);
            let by_id = tree
                .read_file("src/a.txt", None, None, Some(&listed.rev))
                .await
                .unwrap();
            assert_eq!(by_id, at_wc);

            let at_rev = tree
                .read_file("src/a.txt", Some(2), Some(3), Some(&first_rev))
                .await
                .unwrap();
            assert_ne!(at_rev.rev, listed.rev);
            assert_eq!(at_rev.content, "line2\nline3");
            assert_eq!(at_rev.start_line, 2);
            assert_eq!(at_rev.end_line, 3);
            assert_eq!(at_rev.total_lines, 4);
            assert!(at_rev.truncated);

            let bin_err = tree
                .read_file("bin.dat", None, None, None)
                .await
                .expect_err("binary files must be rejected");
            assert!(bin_err.contains("binary"), "{bin_err}");
        });
    }

    #[test]
    fn tree_slices_preserve_blank_lines_and_refuse_invalid_input() {
        let read = |bytes: &[u8], start, end| {
            super::file_slice("r".into(), "file", start, end, bytes)
        };
        let slice = read(b"\n\nabc\n", None, None).unwrap();
        assert_eq!(slice.content, "\n\nabc");
        assert_eq!((slice.start_line, slice.end_line), (1, 3));
        assert!(!slice.truncated);
        let empty = read(b"", None, None).unwrap();
        assert_eq!((empty.start_line, empty.end_line), (0, 0));
        assert!(!empty.truncated);
        assert!(read(b"abc", Some(0), None).is_err());
        assert!(read(b"abc", Some(2), None).is_err());
        assert!(read(b"a\nb", Some(2), Some(1)).is_err());
        assert!(read(b"\xff", None, None).is_err());
        let mut binary = vec![b'x'; 8192];
        binary.push(0);
        assert!(read(&binary, None, None).is_err());
    }

    #[test]
    fn tree_slices_bound_the_first_line_and_count_empty_lines() {
        let limit = super::MAX_TREE_READ_BYTES;
        let read = |text: &str| {
            super::file_slice("r".into(), "file", None, None, text.as_bytes())
                .unwrap()
        };
        let exact = read(&"x".repeat(limit));
        assert!(!exact.truncated);
        let prefix = "x".repeat(limit - 1);
        let long = read(&format!("{prefix}€"));
        assert_eq!(long.content, prefix);
        assert_eq!(long.end_line, 1);
        assert!(long.truncated);
        let blank = read(&"\n".repeat(limit + 2));
        assert_eq!(blank.content.len(), limit);
        assert_eq!(blank.end_line, limit + 1);
        assert!(blank.truncated);
    }
}
