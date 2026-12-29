//! The host owns the roster. Only an explicit registration allocates an
//! identity. Names are addresses and never serve as storage keys.

use std::{
    path::{Path, PathBuf},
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
use address::Reservation;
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
        tokio::task::spawn_blocking(move || {
            let book = match std::fs::read(&path) {
                Ok(data) => serde_json::from_slice(&data)
                    .context("cannot decode the agent roster")?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    Book::default()
                }
                Err(error) => {
                    return Err(error).context("cannot read the agent roster");
                }
            };
            address::restore(&path, &book)
                .context("cannot restore named workspaces")?;
            Ok(Self(Arc::new(Local {
                path,
                book: RwLock::new(book),
                writer: Mutex::new(()),
            })))
        })
        .await?
    }

    /// A canceled caller cannot publish a stale view after the rename.
    async fn change<T: Send + 'static>(
        &self,
        apply: impl FnOnce(&mut Book, &Path) -> anyhow::Result<(T, Reservation)>
        + Send
        + 'static,
    ) -> anyhow::Result<T> {
        let local = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let _write = local.writer.lock().expect("not poisoned");
            let mut next = local.book.read().expect("not poisoned").clone();
            let (output, reserved) = apply(&mut next, &local.path)?;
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
        self.change(move |book, path| {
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
            let reserved = Reservation::create(path, &identity)
                .context("cannot create the named workspace")?;
            Ok((identity, reserved))
        })
        .await
    }

    pub async fn rename(
        &self,
        id: AgentId,
        name: AgentName,
    ) -> anyhow::Result<()> {
        self.change(move |book, path| {
            book.reserve(&name, Some(id))?;
            let who = &mut book.edit(id)?.identity;
            let before = std::mem::replace(&mut who.name, name);
            let reserved = Reservation::rename(path, before, who)
                .context("cannot rename the workspace")?;
            Ok(((), reserved))
        })
        .await
    }

    /// Project the fields a reader needs from the same roster snapshot.
    pub(crate) fn collect<T, C: FromIterator<T>>(
        &self,
        project: impl Fn(&Identity, &Settings) -> T,
    ) -> C {
        self.0
            .book
            .read()
            .expect("not poisoned")
            .0
            .iter()
            .map(|record| project(&record.identity, &record.settings))
            .collect()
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
        self.change(move |book, _| {
            apply(&mut book.edit(id)?.settings);
            Ok(((), Reservation::default()))
        })
        .await
    }
}

impl Directory for Roster {
    fn workspace(&self, id: AgentId) -> Option<PathBuf> {
        address::workspace(&self.0.path, &self.lookup(id)?)
    }

    fn settings(&self, id: AgentId) -> Option<Settings> {
        self.settings(id)
    }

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
        self.collect(|profile, _| profile.clone())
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

    async fn create_milo(roster: &Roster) -> anyhow::Result<Identity> {
        roster
            .create(
                name("milo"),
                Purpose::try_from("Sort issues".to_owned()).unwrap(),
                [].into(),
                Settings::default(),
            )
            .await
    }

    async fn assert_empty(path: &Path) {
        let mut entries = tokio::fs::read_dir(path).await.unwrap();
        assert!(entries.next_entry().await.unwrap().is_none());
    }

    #[test]
    fn failed_registration_releases_the_home_and_restart_repairs_the_address() {
        use tokio::fs;
        heiko_testing::block_on_io(async {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("roster.json");
            let homes = tmp.path().join("homes");
            let public = tmp.path().join("workspaces");
            let alias = public.join("milo");
            let roster = Roster::open(path.clone()).await.unwrap();
            fs::create_dir(&public).await.unwrap();
            fs::write(&alias, "occupied").await.unwrap();
            assert!(create_milo(&roster).await.is_err());
            assert_eq!(fs::read_to_string(&alias).await.unwrap(), "occupied");
            assert_empty(&homes).await;

            fs::remove_file(&alias).await.unwrap();
            fs::create_dir(&path).await.unwrap();
            assert!(create_milo(&roster).await.is_err());
            assert!(fs::symlink_metadata(&alias).await.is_err());
            assert_empty(&homes).await;
            fs::remove_dir(&path).await.unwrap();

            let id = create_milo(&roster).await.unwrap().id;
            fs::write(alias.join("agent.luau"), "edited").await.unwrap();
            fs::write(public.join("blocked"), "occupied").await.unwrap();
            assert!(roster.rename(id, name("blocked")).await.is_err());
            assert_eq!(
                fs::read_to_string(public.join("blocked")).await.unwrap(),
                "occupied"
            );
            fs::remove_file(&alias).await.unwrap();
            let reopened = Roster::open(path.clone()).await.unwrap();
            assert_eq!(reopened.named(&name("milo")).unwrap().id, id);
            assert_eq!(
                fs::read_to_string(alias.join("agent.luau")).await.unwrap(),
                "edited"
            );

            fs::remove_file(&alias).await.unwrap();
            fs::write(&alias, "user file").await.unwrap();
            let roster = Roster::open(path).await.unwrap();
            assert_eq!(roster.workspace(id), None);
            assert_eq!(fs::read_to_string(&alias).await.unwrap(), "user file");
            fs::remove_file(&alias).await.unwrap();
            fs::symlink("../homes/wrong-agent", &alias).await.unwrap();
            assert_eq!(roster.workspace(id), None);
        });
    }

    #[test]
    fn workspace_roots_cannot_be_redirected_by_symlinks() {
        heiko_testing::block_on_io(async {
            for folder in ["homes", "workspaces"] {
                let tmp = tempfile::tempdir().unwrap();
                let outside = tempfile::tempdir().unwrap();
                tokio::fs::symlink(outside.path(), tmp.path().join(folder))
                    .await
                    .unwrap();
                let roster =
                    Roster::open(tmp.path().join("roster.json")).await.unwrap();
                assert!(create_milo(&roster).await.is_err());
                assert!(roster.list().is_empty());
                assert_empty(outside.path()).await;
            }
        });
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
            assert_eq!(roster.workspace(id).as_ref(), Some(&folder));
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
            assert_eq!(roster.workspace(id), Some(homes.join("review")));
            assert_eq!(roster.workspace(fresh.id).as_ref(), Some(&folder));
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
