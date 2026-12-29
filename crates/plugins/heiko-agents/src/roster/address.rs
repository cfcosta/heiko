//! A person opens `workspaces/milo`. The host and sandbox always open the
//! immutable identity's home. A rename never redirects an issued grant.

use std::{
    fs,
    io,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
};

use heiko_ai::files::{confined::Dir, create_private_dir};
use heiko_ui_plugin::agents::Identity;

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
    fn for_agent(roster: &Path, who: &Identity) -> Self {
        Self {
            path: roster.with_file_name("workspaces").join(who.name.as_str()),
            target: Path::new("../homes").join(who.id.to_string()),
        }
    }

    fn retire(self) {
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

#[derive(Default)]
pub(super) struct Reservations {
    created: Vec<Address>,
    previous: Vec<Address>,
}

impl Reservations {
    pub(super) fn prepare(
        roster: &Path,
        before: &Book,
        after: &Book,
    ) -> io::Result<Self> {
        let mut addresses = Self::default();
        for registration in &after.0 {
            let who = &registration.identity;
            let old = before
                .0
                .iter()
                .map(|r| &r.identity)
                .find(|r| r.id == who.id);
            if let Some(old) = old {
                if old.name == who.name {
                    continue;
                }
                addresses.previous.push(Address::for_agent(roster, old));
            } else {
                let dir = home(roster, who.id);
                create_private_dir(&dir)?;
                let root = Dir::open(&dir)?;
                for folder in ["memory", "skills", "programs", "apps"] {
                    root.ensure_child(folder)?;
                }
                root.write("agent.luau", STARTER)?;
            }
            let address = Address::for_agent(roster, who);
            create_private_dir(&roster.with_file_name("workspaces"))?;
            symlink(&address.target, &address.path)?;
            addresses.created.push(address);
        }
        Ok(addresses)
    }

    pub(super) fn commit(mut self) {
        self.created.clear();
        for old in self.previous.drain(..) {
            old.retire();
        }
    }
}

impl Drop for Reservations {
    fn drop(&mut self) {
        for link in self.created.drain(..) {
            link.retire();
        }
    }
}
