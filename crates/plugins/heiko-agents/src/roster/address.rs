//! A person opens `workspaces/milo`. The host and sandbox always open the
//! immutable identity's home. A rename never redirects an issued grant.

use std::{
    io,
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

const FOLDERS: [&str; 4] = ["memory", "skills", "programs", "apps"];

fn layout(home: &Dir) -> io::Result<()> {
    for folder in FOLDERS {
        home.ensure_child(folder)?;
    }
    Ok(())
}

fn target(id: AgentId) -> PathBuf {
    Path::new("../homes").join(id.to_string())
}

/// Resolve only an existing address for an explicit desktop action.
/// Never create a missing folder or return a path supplied by a client.
pub(super) fn workspace(roster: &Path, who: &Identity) -> Option<PathBuf> {
    let names = roster.with_file_name("workspaces");
    Dir::open(&roster.with_file_name("homes"))
        .ok()?
        .child(&who.id.to_string())
        .ok()?;
    Dir::open(&names)
        .ok()?
        .links_to(who.name.as_str(), &target(who.id))
        .ok()?
        .then(|| names.join(who.name.as_str()))
}

struct Roots {
    homes: Dir,
    names: Dir,
}

impl Roots {
    fn open(roster: &Path) -> io::Result<Self> {
        let parent = roster
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        create_private_dir(parent)?;
        let root = Dir::open(parent)?;
        Ok(Self {
            homes: root.ensure_child("homes")?,
            names: root.ensure_child("workspaces")?,
        })
    }
}

/// Repair a lost name without replacing an editor's file or regenerating
/// a working copy from the starter on an existing registration.
pub(super) fn restore(roster: &Path, book: &Book) -> io::Result<()> {
    if book.0.is_empty() {
        return Ok(());
    }
    let root = Roots::open(roster)?;
    for entry in &book.0 {
        let who = &entry.identity;
        layout(&root.homes.ensure_child(&who.id.to_string())?)?;
        if let Err(error) = root.names.link(who.name.as_str(), &target(who.id))
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error);
        }
    }
    Ok(())
}

enum Origin {
    New { homes: Dir, home: Dir },
    Rename(AgentName),
}

struct Address {
    names: Dir,
    id: AgentId,
    new: AgentName,
    origin: Origin,
}

impl Address {
    fn retire(&self, name: &AgentName) {
        let key = name.as_str();
        if self.names.links_to(key, &target(self.id)).unwrap_or(false)
            && let Err(error) = self.names.remove(key)
        {
            eprintln!("Cannot retire workspace {key}: {error}");
        }
    }

    /// Only undo the untouched scaffold. Leave any other edits intact.
    fn discard_starter(&self) {
        let Origin::New { homes, home } = &self.origin else {
            return;
        };
        if home
            .read(crate::ENTRY, STARTER.len() as u64)
            .is_ok_and(|text| text == STARTER)
        {
            let _ = home.remove(crate::ENTRY);
        }
        for folder in FOLDERS {
            let _ = home.remove_empty(folder);
        }
        let _ = homes.remove_empty(&self.id.to_string());
    }

    fn reserve(self) -> io::Result<Reservation> {
        let prepare = || -> io::Result<()> {
            if let Origin::New { home, .. } = &self.origin {
                layout(home)?;
                home.write(crate::ENTRY, STARTER)?;
            }
            self.names.link(self.new.as_str(), &target(self.id))
        };
        if let Err(error) = prepare() {
            self.discard_starter();
            return Err(error);
        }
        Ok(Reservation(Some(self)))
    }
}

/// The roster writer owns the new address until its transaction ends.
/// On commit retire the old name. On abort release the new one.
#[derive(Default)]
pub(super) struct Reservation(Option<Address>);

impl Reservation {
    pub(super) fn create(roster: &Path, who: &Identity) -> io::Result<Self> {
        let Roots { homes, names } = Roots::open(roster)?;
        let home = homes.create_child(&who.id.to_string())?;
        Address {
            names,
            id: who.id,
            new: who.name.clone(),
            origin: Origin::New { homes, home },
        }
        .reserve()
    }

    pub(super) fn rename(
        roster: &Path,
        before: AgentName,
        after: &Identity,
    ) -> io::Result<Self> {
        if before == after.name {
            return Ok(Self::default());
        }
        let Roots { homes, names } = Roots::open(roster)?;
        homes.child(&after.id.to_string())?;
        Address {
            names,
            id: after.id,
            new: after.name.clone(),
            origin: Origin::Rename(before),
        }
        .reserve()
    }

    pub(super) fn commit(mut self) {
        if let Some(address) = self.0.take()
            && let Origin::Rename(old) = &address.origin
        {
            address.retire(old);
        }
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(address) = &self.0 {
            address.retire(&address.new);
            address.discard_starter();
        }
    }
}
