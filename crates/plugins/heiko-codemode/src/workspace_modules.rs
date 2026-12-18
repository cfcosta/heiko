//! Workspace `.luau` module loader for `codemode`.
//!
//! Resolves `require(name)` inside the codemode Luau sandbox against plain
//! `.luau` files under `<workspace>/.heiko/lib/<name>.luau`, with strict path
//! validation and symlink-escape rejection.

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

/// Relative directory under the workspace root where codemode modules live.
pub const LIB_DIR: &str = ".heiko/lib";

/// Maximum size of a single workspace `.luau` module in bytes.
pub const MAX_MODULE_BYTES: usize = 256 * 1024;

/// Maximum length of a module name passed to `require(name)`.
pub const MAX_NAME_BYTES: usize = 256;

/// Resolves plain `.luau` modules from `<workspace>/.heiko/lib/`.
#[derive(Debug, Clone)]
pub struct WorkspaceModules {
    workspace_root: PathBuf,
}

impl WorkspaceModules {
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        Self {
            workspace_root: workspace_root.into(),
        }
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn lib_dir(&self) -> PathBuf {
        self.workspace_root.join(".heiko").join("lib")
    }

    /// Validates a module name and returns its path segments.
    ///
    /// Rejects empty names, NUL bytes, backslashes, absolute paths, drive
    /// prefixes, empty segments, and `.` / `..` traversal components.
    pub fn validate_name(name: &str) -> Result<Vec<&str>, String> {
        if name.is_empty() {
            return Err("module name must not be empty".into());
        }
        if name.len() > MAX_NAME_BYTES {
            return Err(format!("module name exceeds {MAX_NAME_BYTES} bytes"));
        }
        if name.contains('\0') {
            return Err("module name must not contain NUL bytes".into());
        }
        if name.contains('\\') {
            return Err("module name must use '/' separators, not '\\'".into());
        }
        if name.starts_with('/') {
            return Err("absolute module paths are not allowed".into());
        }
        if name.ends_with('/') {
            return Err("module name must not end with '/'".into());
        }
        let mut segments = Vec::new();
        for segment in name.split('/') {
            if segment.is_empty() {
                return Err(
                    "module name must not contain empty segments".into()
                );
            }
            if segment == "." || segment == ".." {
                return Err(format!(
                    "module name `{name}` must not contain path traversal"
                ));
            }
            if segment.contains(':') {
                return Err(format!(
                    "module name `{name}` must not contain ':'"
                ));
            }
            segments.push(segment);
        }
        Ok(segments)
    }

    /// Synchronously resolves and reads `<workspace>/.heiko/lib/<name>.luau`.
    ///
    /// Returns `Ok(None)` when `.heiko/lib/` or the requested module file does
    /// not exist, and `Err(..)` on invalid names, symlink escapes, non-file
    /// targets, oversized files, or I/O errors.
    pub fn resolve_sync(&self, name: &str) -> Result<Option<String>, String> {
        let segments = Self::validate_name(name)?;
        let canonical_root = match std::fs::canonicalize(&self.workspace_root) {
            Ok(path) => path,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(format!("cannot access workspace root: {error}"));
            }
        };
        let lib_dir = self.lib_dir();
        let canonical_lib = match std::fs::canonicalize(&lib_dir) {
            Ok(path) => path,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(format!("cannot access {LIB_DIR}: {error}"));
            }
        };
        if !canonical_lib.starts_with(&canonical_root) {
            return Err(format!(
                "{LIB_DIR} resolves outside the workspace root"
            ));
        }

        let mut candidate = canonical_lib.clone();
        let (parents, last) = segments.split_at(segments.len() - 1);
        for parent in parents {
            candidate.push(parent);
        }
        candidate.push(format!("{}.luau", last[0]));

        let canonical_file = match std::fs::canonicalize(&candidate) {
            Ok(path) => path,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => {
                return Err(format!("cannot resolve module `{name}`: {error}"));
            }
        };
        if !canonical_file.starts_with(&canonical_lib)
            || canonical_file == canonical_lib
        {
            return Err(format!(
                "module `{name}` escapes {LIB_DIR} via symlink"
            ));
        }

        let metadata = std::fs::metadata(&canonical_file).map_err(|error| {
            format!("cannot inspect module `{name}`: {error}")
        })?;
        if !metadata.is_file() {
            return Err(format!("module `{name}` is not a regular file"));
        }
        if metadata.len() > MAX_MODULE_BYTES as u64 {
            return Err(format!(
                "module `{name}` exceeds {MAX_MODULE_BYTES} bytes"
            ));
        }

        let source = std::fs::read_to_string(&canonical_file)
            .map_err(|error| format!("cannot read module `{name}`: {error}"))?;
        if source.len() > MAX_MODULE_BYTES {
            return Err(format!(
                "module `{name}` exceeds {MAX_MODULE_BYTES} bytes"
            ));
        }
        Ok(Some(source))
    }

    /// Asynchronously resolves and reads `<workspace>/.heiko/lib/<name>.luau`.
    pub async fn load(&self, name: &str) -> Result<Option<String>, String> {
        Self::validate_name(name)?;
        let loader = self.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || loader.resolve_sync(&name))
            .await
            .map_err(|error| format!("module loader task failed: {error}"))?
    }
}
