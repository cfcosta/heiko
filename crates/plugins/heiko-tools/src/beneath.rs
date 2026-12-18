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

/// A folder to list, opened at a plain path or beneath a confined root:
/// what `ls` reads of it never leaves the root when confined.
pub enum Folder {
    Free(PathBuf),
    Beneath(Dir),
}

/// What a folder's entry is, as `ls` shows it (symlinks followed).
pub struct Stat {
    pub is_dir: bool,
    pub is_file: bool,
    pub len: u64,
    pub modified: Option<std::time::SystemTime>,
}

impl Place {
    /// The folder at this place.
    pub fn folder(&self) -> io::Result<Folder> {
        match self {
            Self::Free(path) => Ok(Folder::Free(path.clone())),
            Self::Beneath { dir, path } if path.as_os_str().is_empty() => {
                Ok(Folder::Beneath(dir.try_clone()?))
            }
            Self::Beneath { dir, path } => {
                Ok(Folder::Beneath(dir.open_dir(path)?))
            }
        }
    }
}

impl Folder {
    /// Its entries' names, each `None` when it could not be read.
    pub fn names(&self) -> io::Result<Vec<Option<String>>> {
        let name =
            |name: std::ffi::OsString| name.to_string_lossy().into_owned();
        Ok(match self {
            Self::Free(path) => std::fs::read_dir(path)?
                .map(|entry| entry.ok().map(|entry| name(entry.file_name())))
                .collect(),
            Self::Beneath(dir) => dir
                .entries()?
                .map(|entry| entry.ok().map(|entry| name(entry.file_name())))
                .collect(),
        })
    }

    /// What entry `name` is, symlinks followed (beneath the root only,
    /// when confined).
    pub fn stat(&self, name: &str) -> io::Result<Stat> {
        Ok(match self {
            Self::Free(path) => {
                let meta = std::fs::metadata(path.join(name))?;
                Stat {
                    is_dir: meta.is_dir(),
                    is_file: meta.is_file(),
                    len: meta.len(),
                    modified: meta.modified().ok(),
                }
            }
            Self::Beneath(dir) => {
                let meta = dir.metadata(name)?;
                Stat {
                    is_dir: meta.is_dir(),
                    is_file: meta.is_file(),
                    len: meta.len(),
                    modified: meta.modified().ok().map(|time| time.into_std()),
                }
            }
        })
    }

    /// Where entry `name` points when it is a symlink.
    pub fn link_target(&self, name: &str) -> io::Result<Option<PathBuf>> {
        match self {
            Self::Free(path) => {
                let full = path.join(name);
                if std::fs::symlink_metadata(&full)?.file_type().is_symlink() {
                    std::fs::read_link(full).map(Some)
                } else {
                    Ok(None)
                }
            }
            Self::Beneath(dir) => {
                if dir.symlink_metadata(name)?.file_type().is_symlink() {
                    dir.read_link_contents(name).map(Some)
                } else {
                    Ok(None)
                }
            }
        }
    }

    /// How many entries folder `name` holds, and whether every one
    /// could be read.
    pub fn count(&self, name: &str) -> io::Result<(u64, bool)> {
        let tally = |entries: &mut dyn Iterator<Item = bool>| {
            let mut count = 0u64;
            let mut whole = true;
            for ok in entries {
                count += 1;
                whole &= ok;
            }
            (count, whole)
        };
        Ok(match self {
            Self::Free(path) => tally(
                &mut std::fs::read_dir(path.join(name))?
                    .map(|entry| entry.is_ok()),
            ),
            Self::Beneath(dir) => {
                tally(&mut dir.read_dir(name)?.map(|entry| entry.is_ok()))
            }
        })
    }
}
