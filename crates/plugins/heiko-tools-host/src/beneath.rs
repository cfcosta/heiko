//! Where the file tools open a file their root resolved. A confined
//! root opens it beneath its directory, through cap-std: the path is
//! walked from the directory's handle and no symlink may lead out of
//! it, so a process of the run that swaps a folder for a symlink
//! between the path check and the open cannot point a read or a write
//! outside the workspace. Symlinks that stay inside still work. A root
//! that is not confined opens the plain path.

use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

use cap_std::{ambient_authority, fs::Dir};

/// A file to open: at a plain path, or beneath a confined root.
pub enum Place {
    Free(PathBuf),
    Beneath { dir: Dir, path: PathBuf },
}

impl Place {
    /// `resolved` beneath the directory `root`, which holds it.
    pub fn beneath(root: &Path, resolved: &Path) -> io::Result<Self> {
        let path = resolved
            .strip_prefix(root)
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("{} is outside the workspace", resolved.display()),
                )
            })?
            .to_owned();
        let dir = Dir::open_ambient_dir(root, ambient_authority())?;
        Ok(Self::Beneath { dir, path })
    }

    pub fn open(&self) -> io::Result<File> {
        match self {
            Self::Free(path) => File::open(path),
            Self::Beneath { dir, path } => {
                dir.open(path).map(cap_std::fs::File::into_std)
            }
        }
    }

    pub fn read(&self) -> io::Result<Vec<u8>> {
        match self {
            Self::Free(path) => std::fs::read(path),
            Self::Beneath { dir, path } => dir.read(path),
        }
    }

    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        match self {
            Self::Free(path) => std::fs::write(path, bytes),
            Self::Beneath { dir, path } => dir.write(path, bytes),
        }
    }

    pub fn exists(&self) -> bool {
        match self {
            Self::Free(path) => path.exists(),
            Self::Beneath { dir, path } => dir.exists(path),
        }
    }

    /// Makes the folders the file goes in.
    pub fn create_parent(&self) -> io::Result<()> {
        match self {
            Self::Free(path) => match path.parent() {
                Some(parent) => std::fs::create_dir_all(parent),
                None => Ok(()),
            },
            Self::Beneath { dir, path } => match path.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => {
                    dir.create_dir_all(parent)
                }
                _ => Ok(()),
            },
        }
    }
}

/// Runs `work` on a blocking thread: the tools' file operations are
/// synchronous beneath a root.
pub async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(io::Error::other)?
}
