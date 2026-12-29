//! Directory-relative operations for an agent's mutable home. Every step
//! opens one component without following links. A concurrent rename cannot
//! redirect a later operation through a replacement symlink.

use std::{
    fs::File,
    io::{self, Read as _, Write as _},
    os::unix::{ffi::OsStrExt as _, fs::MetadataExt as _},
    path::Path,
};

use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
};

/// A directory handle. Open the trusted root once, then use child handles
/// for every name under the agent's control. Operations are blocking.
#[derive(Debug)]
pub struct Dir(OwnedFd);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    Directory,
    File,
    /// Links, multiply linked files and other non-regular entries.
    Other,
}

fn component(name: &str) -> io::Result<&str> {
    if matches!(name, "" | "." | "..") || name.contains(['/', '\0']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected one file name",
        ));
    }
    Ok(name)
}

fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::CLOEXEC | OFlags::DIRECTORY | OFlags::NOFOLLOW
}

impl Dir {
    /// The parent of this directory must be trusted.
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self(fs::open(path, directory_flags(), Mode::empty())?))
    }

    pub fn child(&self, name: &str) -> io::Result<Self> {
        Ok(Self(fs::openat(
            &self.0,
            component(name)?,
            directory_flags(),
            Mode::empty(),
        )?))
    }

    /// Allocate a new directory, never reuse a pre-existing entry.
    pub fn create_child(&self, name: &str) -> io::Result<Self> {
        fs::mkdirat(&self.0, component(name)?, Mode::RWXU)?;
        self.child(name)
    }

    pub fn remove_empty(&self, name: &str) -> io::Result<()> {
        Ok(fs::unlinkat(&self.0, component(name)?, AtFlags::REMOVEDIR)?)
    }

    /// Only public addresses are links. File and directory access above
    /// always uses the real identity directory.
    pub fn link(&self, name: &str, target: &Path) -> io::Result<()> {
        Ok(fs::symlinkat(target, &self.0, component(name)?)?)
    }

    pub fn links_to(&self, name: &str, target: &Path) -> io::Result<bool> {
        let value = fs::readlinkat(&self.0, component(name)?, Vec::new())?;
        Ok(value.as_bytes() == target.as_os_str().as_bytes())
    }

    pub fn ensure_child(&self, name: &str) -> io::Result<Self> {
        match fs::mkdirat(&self.0, component(name)?, Mode::RWXU) {
            Ok(()) | Err(Errno::EXIST) => self.child(name),
            Err(error) => Err(error.into()),
        }
    }

    /// Read bounded UTF-8 from a regular file. Never wait on a FIFO.
    pub fn read(&self, name: &str, limit: u64) -> io::Result<String> {
        let fd = fs::openat(
            &self.0,
            component(name)?,
            OFlags::RDONLY
                | OFlags::CLOEXEC
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK,
            Mode::empty(),
        )?;
        let file = File::from(fd);
        let meta = file.metadata()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a private regular file",
            ));
        }
        let mut text = String::new();
        file.take(limit.saturating_add(1))
            .read_to_string(&mut text)?;
        if text.len() as u64 > limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("file exceeds {limit} bytes"),
            ));
        }
        Ok(text)
    }

    /// Replace a directory entry atomically. Never open the destination
    /// for writing, even if the previous entry was a link.
    pub fn write(&self, name: &str, text: &str) -> io::Result<()> {
        let name = component(name)?;
        let temp = format!(".{}.tmp", uuid::Uuid::new_v4());
        let mut file = File::from(fs::openat(
            &self.0,
            temp.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?);
        let result = (|| -> io::Result<()> {
            file.write_all(text.as_bytes())?;
            file.sync_all()?;
            fs::renameat(&self.0, temp.as_str(), &self.0, name)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = self.remove(&temp);
        }
        result
    }

    pub fn remove(&self, name: &str) -> io::Result<()> {
        Ok(fs::unlinkat(&self.0, component(name)?, AtFlags::empty())?)
    }

    pub fn list(&self) -> io::Result<Vec<String>> {
        Ok(self.entries()?.into_iter().map(|(name, _)| name).collect())
    }

    /// UTF-8 files and directories, each paired with whether it is a directory.
    pub fn entries(&self) -> io::Result<Vec<(String, bool)>> {
        self.scan_with(|kind| match kind {
            EntryKind::Directory => Some(true),
            EntryKind::File => Some(false),
            EntryKind::Other => None,
        })
    }

    /// Include UTF-8 entries that cannot be opened so callers can diagnose them.
    /// As with `entries`, never follow a link or descend into a child.
    pub fn scan(&self) -> io::Result<Vec<(String, EntryKind)>> {
        self.scan_with(Some)
    }

    fn scan_with<T>(
        &self,
        classify: impl Fn(EntryKind) -> Option<T>,
    ) -> io::Result<Vec<(String, T)>> {
        let mut entries = Vec::new();
        for entry in fs::Dir::read_from(&self.0)? {
            let entry = entry?;
            let Ok(name) = entry.file_name().to_str() else {
                continue;
            };
            if name == "." || name == ".." {
                continue;
            }
            let stat =
                match fs::statat(&self.0, name, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(stat) => stat,
                    Err(Errno::NOENT) => continue,
                    Err(error) => return Err(error.into()),
                };
            let kind = match FileType::from_raw_mode(stat.st_mode) {
                FileType::Directory => EntryKind::Directory,
                FileType::RegularFile if stat.st_nlink == 1 => EntryKind::File,
                _ => EntryKind::Other,
            };
            let Some(value) = classify(kind) else {
                continue;
            };
            if entries.len() == 10_000 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "too many directory entries",
                ));
            }
            entries.push((name.to_owned(), value));
        }
        entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        Ok(entries)
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods, reason = "synchronous filesystem test")]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::Dir;

    #[test]
    fn operations_stay_on_the_open_directory_across_replacement() {
        let root = tempfile::tempdir().unwrap();
        let home = Dir::open(root.path()).unwrap();
        let skills = home.ensure_child("skills").unwrap();
        let peer = home.ensure_child("peer").unwrap();
        peer.write("note", "secret").unwrap();
        fs::rename(root.path().join("skills"), root.path().join("old"))
            .unwrap();
        symlink("peer", root.path().join("skills")).unwrap();
        symlink("../peer/note", root.path().join("old/note")).unwrap();
        fs::hard_link(
            root.path().join("peer/note"),
            root.path().join("old/link"),
        )
        .unwrap();
        assert!(home.child("skills").is_err());
        assert!(home.ensure_child("skills").is_err());
        assert!(skills.read("note", 10).is_err());
        assert!(skills.read("link", 10).is_err());
        assert!(skills.list().unwrap().is_empty());
        skills.remove("link").unwrap();
        for name in ["", ".", "..", "../peer/note", "/tmp", "sub/name", "a\0b"]
        {
            assert!(skills.write(name, "bad").is_err());
            assert!(skills.read(name, 10).is_err());
            assert!(skills.remove(name).is_err());
            assert!(skills.ensure_child(name).is_err());
        }
        skills.write("note", "mine").unwrap();
        assert!(skills.read("note", 3).is_err());
        assert_eq!(skills.read("note", 4).unwrap(), "mine");
        assert_eq!(skills.list().unwrap(), ["note"]);
        assert_eq!(peer.read("note", 6).unwrap(), "secret");
    }
}
