//! A person opens `workspaces/milo`. The host and sandbox always open the
//! immutable identity's home. A rename never redirects an issued grant.

use std::{
    fs,
    io,
    os::unix::fs::{DirBuilderExt as _, symlink},
    path::{Path, PathBuf},
};

use heiko_ai::files::{confined::Dir, create_private_dir};
use heiko_ui_plugin::{AgentName, agents::Identity};

use super::Book;
use crate::AgentId;

pub(crate) const STARTER: &str = r#"local heiko = require("heiko")

return heiko.agent({
    triggers = { message = { message = true } },
})
"#;

pub(super) fn home(roster: &Path, id: AgentId) -> PathBuf {
    roster.with_file_name("homes").join(id.to_string())
}

/// A reservation rolls back on a failed roster write. Retiring an address
/// removes only the exact link issued to that identity.
struct Address {
    path: PathBuf,
    target: PathBuf,
}

impl Address {
    fn for_agent(roster: &Path, id: AgentId, name: &AgentName) -> Self {
        Self {
            path: roster.with_file_name("workspaces").join(name.as_str()),
            target: Path::new("../homes").join(id.to_string()),
        }
    }

    fn retire(&self) {
        if fs::read_link(&self.path).is_ok_and(|target| target == self.target)
            && let Err(error) = fs::remove_file(&self.path)
        {
            eprintln!(
                "Cannot retire workspace {}: {error}",
                self.path.display()
            );
        }
    }
}

const FOLDERS: [&str; 4] = ["memory", "skills", "programs", "apps"];

/// These two roots are host-owned. The links under workspaces are for
/// people. Never use them as the path to an agent's private files.
fn roots(roster: &Path) -> io::Result<Dir> {
    let parent = roster
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    create_private_dir(parent)?;
    let root = Dir::open(parent)?;
    root.ensure_child("workspaces")?;
    root.ensure_child("homes")
}

/// Repair missing addresses, never replace a person's file or regenerate
/// a working copy from the starter on an existing registration.
pub(super) fn restore(roster: &Path, book: &Book) -> io::Result<()> {
    if book.0.is_empty() {
        return Ok(());
    }
    let homes = roots(roster)?;
    for entry in &book.0 {
        let who = &entry.identity;
        let dir = homes.ensure_child(&who.id.to_string())?;
        for folder in FOLDERS {
            dir.ensure_child(folder)?;
        }
        let address = Address::for_agent(roster, who.id, &who.name);
        if let Err(error) = symlink(&address.target, &address.path)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
    }
    Ok(())
}

/// A new address is reserved before writing the roster. A failed write
/// releases that link and a newly allocated home. A successful rename
/// releases the old link instead.
#[derive(Default)]
pub(super) struct Reservation {
    new: Option<Address>,
    old: Option<Address>,
    fresh: Option<PathBuf>,
}

impl Reservation {
    pub(super) fn create(roster: &Path, who: &Identity) -> io::Result<Self> {
        let homes = roots(roster)?;
        let path = home(roster, who.id);
        fs::DirBuilder::new().mode(0o700).create(&path)?;
        let mut pending = Self {
            fresh: Some(path),
            new: None,
            old: None,
        };
        let root = homes.child(&who.id.to_string())?;
        for folder in FOLDERS {
            root.ensure_child(folder)?;
        }
        root.write(crate::ENTRY, STARTER)?;
        pending.link(roster, who)?;
        Ok(pending)
    }

    pub(super) fn rename(
        roster: &Path,
        before: &AgentName,
        after: &Identity,
    ) -> io::Result<Self> {
        let mut pending = Self::default();
        if *before != after.name {
            roots(roster)?.child(&after.id.to_string())?;
            pending.old = Some(Address::for_agent(roster, after.id, before));
            pending.link(roster, after)?;
        }
        Ok(pending)
    }

    fn link(&mut self, roster: &Path, who: &Identity) -> io::Result<()> {
        let address = Address::for_agent(roster, who.id, &who.name);
        symlink(&address.target, &address.path)?;
        self.new = Some(address);
        Ok(())
    }

    pub(super) fn commit(mut self) {
        self.new = None;
        self.fresh = None;
        if let Some(old) = self.old.take() {
            old.retire();
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(link) = &self.new {
            link.retire();
        }
        // Remove only our untouched scaffold, never files an editor may
        // have added while the roster was being written.
        if let Some(home) = &self.fresh
            && let Ok(dir) = Dir::open(home)
        {
            if dir
                .read(crate::ENTRY, STARTER.len() as u64)
                .is_ok_and(|text| text == STARTER)
            {
                let _ = dir.remove(crate::ENTRY);
            }
            for folder in FOLDERS {
                let _ = fs::remove_dir(home.join(folder));
            }
            let _ = fs::remove_dir(home);
        }
    }
}
