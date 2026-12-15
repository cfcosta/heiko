//! Validated boundary types for `heiko-vcs`.
//!
//! Each type enforces its invariant at construction so invalid states
//! (empty tokens, reserved workspace names, non-id revisions, invalid or
//! empty path lists) are unrepresentable inside core VCS operations.

use std::{
    borrow::Cow,
    fmt,
    path::{Component, Path, PathBuf},
};

use jj_lib::{object_id::HexPrefix, repo_path::RepoPathBuf};

use crate::{checkout::MAIN_WORKSPACE, error::VcsError};

/// A non-empty credential token for remote Git operations.
///
/// Empty strings are rejected at construction ([`Self::new`]), making
/// `Some("")` unrepresentable in clone, fetch, and push APIs.
#[derive(Clone, PartialEq, Eq)]
pub struct NonEmptyToken(String);

impl NonEmptyToken {
    /// Returns `Some(NonEmptyToken)` when `token` is non-empty, or `None` when
    /// `token` is empty.
    pub fn new(token: impl Into<String>) -> Option<Self> {
        let token = token.into();
        if token.is_empty() {
            None
        } else {
            Some(Self(token))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for NonEmptyToken {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for NonEmptyToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NonEmptyToken([REDACTED])")
    }
}

/// A validated run workspace name that is never empty, never
/// [`MAIN_WORKSPACE`], and never `"default"`.
///
/// Rejecting reserved workspace names at construction makes forgetting the
/// main or default workspace unrepresentable in
/// [`crate::CheckoutRepo::forget_workspace`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RunWorkspaceName(String);

impl RunWorkspaceName {
    /// Validates `name` as a run workspace name. Returns `None` if `name` is
    /// empty, [`MAIN_WORKSPACE`], or `"default"`.
    pub fn new(name: impl Into<String>) -> Option<Self> {
        let name = name.into();
        if name.is_empty() || name == MAIN_WORKSPACE || name == "default" {
            None
        } else {
            Some(Self(name))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RunWorkspaceName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for RunWorkspaceName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// A validated change-id or commit-id prefix parsed at the VCS tool boundary.
///
/// Revsets, branch names, `@`, uppercase hex, mixed alphabets, and empty
/// strings are rejected at construction ([`Self::parse`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeRef {
    ChangePrefix { raw: String, prefix: HexPrefix },
    CommitPrefix { raw: String, prefix: HexPrefix },
}

impl ChangeRef {
    /// Parses a trimmed change-id prefix (`k..=z`) or commit-id prefix
    /// (`0..=9`, `a..=f`).
    pub fn parse(input: &str) -> Result<Self, VcsError> {
        let rev = input.trim();
        let not_an_id = || VcsError::NotAnId(rev.to_owned());
        if rev.is_empty() {
            return Err(not_an_id());
        }
        if rev.bytes().all(|b| (b'k'..=b'z').contains(&b)) {
            let prefix =
                HexPrefix::try_from_reverse_hex(rev).ok_or_else(not_an_id)?;
            return Ok(Self::ChangePrefix {
                raw: rev.to_owned(),
                prefix,
            });
        }
        if rev
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            let prefix = HexPrefix::try_from_hex(rev).ok_or_else(not_an_id)?;
            return Ok(Self::CommitPrefix {
                raw: rev.to_owned(),
                prefix,
            });
        }
        Err(not_an_id())
    }
}

/// A validated repository-relative path parsed at the VCS tool boundary.
///
/// Rejects empty strings, `..` traversal, and absolute paths outside the
/// repository root at construction ([`Self::try_from_input`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoPath {
    raw: String,
    inner: RepoPathBuf,
}

impl RepoPath {
    /// Parses `input` against `repo_root`, rejecting empty strings, `..`
    /// components, and absolute paths outside `repo_root`.
    pub fn try_from_input(
        repo_root: &Path,
        input: &str,
    ) -> Result<Self, VcsError> {
        if input.is_empty() {
            return Err(VcsError::EmptyPath);
        }
        let path = Path::new(input);
        let relative = if path.is_absolute() {
            if let Ok(rest) = path.strip_prefix(repo_root) {
                Cow::Borrowed(rest)
            } else if let Some(rest) =
                std::fs::canonicalize(repo_root).ok().and_then(|canonical| {
                    path.strip_prefix(&canonical).ok().map(Path::to_path_buf)
                })
            {
                Cow::Owned(rest)
            } else {
                return Err(VcsError::OutsideRepo(input.to_owned()));
            }
        } else {
            Cow::Borrowed(path)
        };
        let cleaned: PathBuf = relative
            .components()
            .filter(|component| !matches!(component, Component::CurDir))
            .collect();
        let inner = if cleaned.as_os_str().is_empty() {
            RepoPathBuf::root()
        } else {
            RepoPathBuf::from_relative_path(&cleaned)
                .map_err(|_| VcsError::NotInRepo(input.to_owned()))?
        };
        Ok(Self {
            raw: input.to_owned(),
            inner,
        })
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn is_root(&self) -> bool {
        self.inner.is_root()
    }

    pub fn as_internal_file_string(&self) -> &str {
        self.inner.as_internal_file_string()
    }

    pub(crate) fn into_jj(self) -> RepoPathBuf {
        self.inner
    }
}

/// A vector guaranteed to contain at least one element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NonEmptyVec<T>(Vec<T>);

impl<T> NonEmptyVec<T> {
    /// Returns `Some(NonEmptyVec)` when `items` is non-empty, otherwise `None`.
    pub fn new(items: Vec<T>) -> Option<Self> {
        if items.is_empty() {
            None
        } else {
            Some(Self(items))
        }
    }

    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.0.iter()
    }

    pub fn into_vec(self) -> Vec<T> {
        self.0
    }
}
