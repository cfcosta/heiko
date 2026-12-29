//! The host owns the roster. Only an explicit registration allocates an
//! identity. Names are addresses and never serve as storage keys.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, RwLock},
};

use anyhow::{Context, ensure};
use heiko_ui_plugin::{
    AgentName,
    agents::{AgentId, Directory, Identity, Purpose},
};
use serde::{Deserialize, Serialize};

use crate::Settings;

mod address;
pub(crate) use address::STARTER;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    identity: Identity,
    settings: Settings,
}

#[derive(Default, Clone, Serialize, Deserialize)]
#[serde(try_from = "Vec<Registration>")]
struct Book(Vec<Registration>);

impl Book {
    fn insert(&mut self, entry: Registration) -> anyhow::Result<()> {
        ensure!(
            self.0
                .iter()
                .all(|known| known.identity.id != entry.identity.id),
            "duplicate agent id"
        );
        self.reserve(&entry.identity.name, None)?;
        self.0.push(entry);
        Ok(())
    }

    fn reserve(
        &self,
        name: &AgentName,
        except: Option<AgentId>,
    ) -> anyhow::Result<()> {
        ensure!(
            !self.0.iter().any(|entry| entry.identity.name == *name
                && Some(entry.identity.id) != except),
            "Agent {} already exists",
            name.as_str()
        );
        Ok(())
    }

    fn edit(&mut self, id: AgentId) -> anyhow::Result<&mut Registration> {
        self.0
            .iter_mut()
            .find(|entry| entry.identity.id == id)
            .context("unknown agent")
    }
}

impl TryFrom<Vec<Registration>> for Book {
    type Error = anyhow::Error;
    fn try_from(entries: Vec<Registration>) -> anyhow::Result<Self> {
        let mut book = Self::default();
        for entry in entries {
            book.insert(entry)?;
        }
        Ok(book)
    }
}

struct Local {
    path: PathBuf,
    book: RwLock<Book>,
    writer: Mutex<()>,
}

#[derive(Clone)]
pub struct Roster(Arc<Local>);

impl Roster {
    pub async fn open(path: PathBuf) -> anyhow::Result<Self> {
        let book = match tokio::fs::read(&path).await {
            Ok(data) => serde_json::from_slice(&data)
                .context("cannot decode the agent roster")?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Book::default()
            }
            Err(error) => {
                return Err(error).context("cannot read the agent roster");
            }
        };
        Ok(Self(Arc::new(Local {
            path,
            book: RwLock::new(book),
            writer: Mutex::new(()),
        })))
    }

    /// A canceled caller cannot publish a stale view after the rename.
    async fn change<T: Send + 'static>(
        &self,
        apply: impl FnOnce(&mut Book) -> anyhow::Result<T> + Send + 'static,
    ) -> anyhow::Result<T> {
        let local = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let _write = local.writer.lock().expect("not poisoned");
            let current = local.book.read().expect("not poisoned");
            let mut next = current.clone();
            let output = apply(&mut next)?;
            let reserved =
                address::Reservations::prepare(&local.path, &current, &next)
                    .context("cannot prepare the named workspace")?;
            drop(current);
            heiko_ai::files::write_private(
                &local.path,
                &serde_json::to_vec(&next)?,
            )?;
            *local.book.write().expect("not poisoned") = next;
            reserved.commit();
            Ok(output)
        })
        .await?
    }

    /// A rename changes only the public address. Sessions keep the same
    /// private files, and a new registration cannot inherit them by name.
    pub fn home(&self, id: AgentId) -> Option<PathBuf> {
        self.lookup(id)?;
        Some(address::home(&self.0.path, id))
    }

    pub async fn create(
        &self,
        name: AgentName,
        purpose: Purpose,
        servers: std::collections::BTreeSet<String>,
        settings: Settings,
    ) -> anyhow::Result<Identity> {
        self.change(move |book| {
            let identity = Identity {
                id: AgentId::allocate(),
                name,
                purpose,
                servers,
            };
            book.insert(Registration {
                identity: identity.clone(),
                settings,
            })?;
            Ok(identity)
        })
        .await
    }

    pub async fn rename(
        &self,
        id: AgentId,
        name: AgentName,
    ) -> anyhow::Result<()> {
        self.change(move |book| {
            book.reserve(&name, Some(id))?;
            book.edit(id)?.identity.name = name;
            Ok(())
        })
        .await
    }

    pub fn settings(&self, id: AgentId) -> Option<Settings> {
        self.0
            .book
            .read()
            .expect("not poisoned")
            .0
            .iter()
            .find(|entry| entry.identity.id == id)
            .map(|entry| entry.settings.clone())
    }

    pub async fn update_settings(
        &self,
        id: AgentId,
        apply: impl FnOnce(&mut Settings) + Send + 'static,
    ) -> anyhow::Result<()> {
        self.change(move |book| {
            apply(&mut book.edit(id)?.settings);
            Ok(())
        })
        .await
    }
}

impl Directory for Roster {
    fn lookup(&self, id: AgentId) -> Option<Identity> {
        self.0
            .book
            .read()
            .expect("not poisoned")
            .0
            .iter()
            .find(|entry| entry.identity.id == id)
            .map(|entry| entry.identity.clone())
    }
    fn named(&self, name: &AgentName) -> Option<Identity> {
        self.0
            .book
            .read()
            .expect("not poisoned")
            .0
            .iter()
            .find(|entry| entry.identity.name == *name)
            .map(|entry| entry.identity.clone())
    }
    fn list(&self) -> Vec<Identity> {
        self.0
            .book
            .read()
            .expect("not poisoned")
            .0
            .iter()
            .map(|entry| entry.identity.clone())
            .collect()
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    fn name(name: &str) -> AgentName {
        AgentName::try_from(name.to_owned()).unwrap()
    }

    #[test]
    fn settings_and_grants_survive_a_rename_and_restart() {
        heiko_testing::block_on_io(async {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("user/roster.json");
            let roster = Roster::open(path.clone()).await.unwrap();
            let create = || {
                roster.create(
                    name("triage"),
                    Purpose::try_from("Sort issues".to_owned()).unwrap(),
                    ["origin".into()].into(),
                    Settings::default(),
                )
            };
            let (a, b) = tokio::join!(create(), create());
            assert_ne!(a.is_ok(), b.is_ok());
            let id = a.or(b).unwrap().id;
            assert_eq!(roster.list().len(), 1);
            let homes = tmp.path().join("user/workspaces");
            let folder = homes.join("triage");
            for name in ["memory", "skills", "programs", "apps"] {
                assert!(
                    tokio::fs::metadata(folder.join(name))
                        .await
                        .unwrap()
                        .is_dir()
                );
            }
            assert_eq!(
                tokio::fs::read_to_string(folder.join("agent.luau"))
                    .await
                    .unwrap(),
                STARTER
            );
            tokio::fs::write(folder.join("memory/note.md"), "Team only")
                .await
                .unwrap();
            roster
                .update_settings(id, |settings| settings.daily_cap = 1234)
                .await
                .unwrap();
            roster.rename(id, name("review")).await.unwrap();
            let fresh = create().await.unwrap();
            assert_ne!(fresh.id, id);
            assert_eq!(
                tokio::fs::read_to_string(homes.join("review/memory/note.md"))
                    .await
                    .unwrap(),
                "Team only"
            );
            assert!(
                !tokio::fs::try_exists(folder.join("memory/note.md"))
                    .await
                    .unwrap()
            );
            assert_eq!(
                tokio::fs::canonicalize(homes.join("review")).await.unwrap(),
                roster.home(id).unwrap()
            );
            assert!(roster.rename(id, name("triage")).await.is_err());

            let saved = path.with_extension("saved");
            tokio::fs::rename(&path, &saved).await.unwrap();
            tokio::fs::create_dir(&path).await.unwrap();
            assert!(roster.rename(id, name("lost")).await.is_err());
            assert_eq!(roster.named(&name("review")).unwrap().id, id);
            assert!(
                tokio::fs::symlink_metadata(homes.join("lost"))
                    .await
                    .is_err()
            );
            assert!(
                tokio::fs::try_exists(homes.join("review/memory/note.md"))
                    .await
                    .unwrap()
            );
            tokio::fs::remove_dir(&path).await.unwrap();
            tokio::fs::rename(&saved, &path).await.unwrap();
            let reopened = Roster::open(path).await.unwrap();
            assert_eq!(reopened.list(), roster.list());
            assert_eq!(reopened.lookup(id).unwrap().name, name("review"));
            assert!(reopened.lookup(id).unwrap().servers.contains("origin"));
            assert_eq!(reopened.settings(id).unwrap().daily_cap, 1234);
            assert_eq!(
                reopened.settings(fresh.id).unwrap(),
                Settings::default()
            );
        })
    }

    #[test]
    fn a_corrupt_roster_cannot_hide_or_reassign_a_name() {
        heiko_testing::block_on_io(async {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("roster.json");
            let roster = Roster::open(path.clone()).await.unwrap();
            roster
                .create(
                    name("triage"),
                    Purpose::try_from("Triage".to_owned()).unwrap(),
                    [].into(),
                    Settings::default(),
                )
                .await
                .unwrap();
            let first: serde_json::Value =
                serde_json::from_slice(&tokio::fs::read(&path).await.unwrap())
                    .unwrap();
            for field in ["name", "id"] {
                let mut second = first[0].clone();
                second["identity"][field] = if field == "name" {
                    serde_json::json!("other")
                } else {
                    serde_json::json!(AgentId::allocate())
                };
                let data =
                    serde_json::to_vec(&serde_json::json!([first[0], second]))
                        .unwrap();
                tokio::fs::write(&path, &data).await.unwrap();
                assert!(Roster::open(path.clone()).await.is_err());
                assert_eq!(tokio::fs::read(&path).await.unwrap(), data);
            }
        });
    }
}
