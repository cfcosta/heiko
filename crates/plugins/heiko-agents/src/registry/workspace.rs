//! The editable tree belongs to the agent, the live selection to the host.
//! Opening or saving a tree never runs it. Explicit publication checks the
//! working files again under the same owner lock as activation. If persisting
//! the live selection then fails, the complete draft stays available for a
//! retry. The running VM still uses the last tested, committed archive.

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use heiko_ai::files::confined::Dir;
use heiko_ui_plugin::agents::{
    AgentId,
    apps::AppId,
    authored::{
        Application,
        Edit,
        Edition,
        Entry,
        Files,
        MAX_BYTES,
        MAX_FILES,
        Modules,
        Program,
        Stamp,
        Workspace,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Package, Registry, Revision};

enum Folder {
    Existing(Dir),
    New { apps: Dir, app: AppId },
}

impl Folder {
    fn create(self) -> io::Result<Dir> {
        match self {
            Self::Existing(dir) => Ok(dir),
            Self::New { apps, app } => apps.ensure_child(app.as_str()),
        }
    }
}

trait Layout: Entry + Send + 'static {
    type Key: Send + 'static;
    fn open(home: Dir, key: &Self::Key) -> io::Result<Folder>;
    fn initial() -> Modules;
    fn app(key: &Self::Key) -> Option<&AppId>;
}

impl Layout for Program {
    type Key = ();
    fn app(_: &()) -> Option<&AppId> {
        None
    }
    fn open(home: Dir, _: &()) -> io::Result<Folder> {
        Ok(Folder::Existing(home))
    }
    fn initial() -> Modules {
        Modules::from([(
            Self::ROOT.entry.to_owned(),
            crate::roster::STARTER.to_owned(),
        )])
    }
}

impl Layout for Application {
    type Key = AppId;
    fn app(id: &AppId) -> Option<&AppId> {
        Some(id)
    }
    fn open(home: Dir, app: &AppId) -> io::Result<Folder> {
        let apps = home.child("apps")?;
        Ok(match optional(apps.child(app.as_str()))? {
            Some(dir) => Folder::Existing(dir),
            None => Folder::New {
                apps,
                app: app.clone(),
            },
        })
    }
    fn initial() -> Modules {
        Modules::new()
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

// Open both components below the trusted roster directory without
// following a replaced homes/ or identity directory.
fn open_home(path: &Path) -> anyhow::Result<Dir> {
    let homes = Dir::open(path.parent().context("Missing homes directory")?)?;
    let id = path
        .file_name()
        .and_then(|id| id.to_str())
        .context("Missing workspace identity")?;
    Ok(homes.child(id)?)
}

/// Retain directory descriptors through a read and the subsequent edit.
/// Only the bounded Luau sources in this layout participate in the edit.
struct Tree<'a, E: Layout> {
    root: Folder,
    path: &'a Path,
    key: &'a E::Key,
    files: Modules,
}

impl<'a, E: Layout> Tree<'a, E> {
    fn open(path: &'a Path, key: &'a E::Key) -> anyhow::Result<Self> {
        let home = open_home(path)?;
        let root = E::open(home, key)?;
        let mut files = Modules::new();
        if let Folder::Existing(dir) = &root {
            let mut left = MAX_BYTES;
            let mut take =
                |dir: &Dir, prefix: &str, name: &str| -> anyhow::Result<()> {
                    ensure!(
                        files.len() < MAX_FILES,
                        "Too many files in the workspace"
                    );
                    let path = format!("{prefix}{name}");
                    left = left
                        .checked_sub(path.len())
                        .context("Workspace source is too large")?;
                    if let Some(text) = optional(dir.read(name, left as u64))
                        .with_context(|| format!("Cannot read {path}"))?
                    {
                        left -= text.len();
                        files.insert(path, text);
                    }
                    Ok(())
                };
            let libs = E::ROOT.libs;
            if !libs.is_empty() {
                take(dir, "", E::ROOT.entry)?;
            }
            for prefix in [libs, "tests/"] {
                let child;
                let folder = if prefix.is_empty() {
                    dir
                } else {
                    let Some(opened) =
                        optional(dir.child(prefix.trim_end_matches('/')))?
                    else {
                        continue;
                    };
                    child = opened;
                    &child
                };
                for (name, is_dir) in folder.entries()? {
                    if !is_dir && name.ends_with(".luau") {
                        take(folder, prefix, &name)?;
                    }
                }
            }
        }
        Ok(Self {
            root,
            files,
            path,
            key,
        })
    }

    fn replace(self, files: Files<E>) -> anyhow::Result<Modules> {
        let next = files.to_modules();
        let root = self.root.create()?;
        let mut changes = next
            .keys()
            .filter(|path| self.files.get(*path) != next.get(*path))
            .chain(self.files.keys().filter(|path| !next.contains_key(*path)))
            .collect::<Vec<_>>();
        changes.sort_by_key(|path| path.as_str() == E::ROOT.entry);
        // Keep the exact directories for both the write and any undo.
        let mut children = BTreeMap::new();
        for path in &changes {
            if let Some((prefix, _)) = path.split_once('/')
                && !children.contains_key(prefix)
            {
                children.insert(prefix, root.ensure_child(prefix)?);
            }
        }
        let update =
            |path: &str, from: &Modules, to: &Modules| -> anyhow::Result<()> {
                let (dir, name) = match path.split_once('/') {
                    Some((prefix, name)) => (&children[prefix], name),
                    None => (&root, path),
                };
                let now = optional(dir.read(name, MAX_BYTES as u64))?;
                ensure!(
                    from.get(path) == now.as_ref(),
                    "Workspace file {path} changed"
                );
                match to.get(path) {
                    Some(text) => dir.write(name, text)?,
                    None => dir.remove(name)?,
                }
                Ok(())
            };
        let mut written = 0;
        let result = (|| -> anyhow::Result<()> {
            for path in &changes {
                update(path, &self.files, &next)?;
                written += 1;
            }
            // Catch an editor changing an untouched module, adding a file,
            // or replacing the whole directory while the entry was saved.
            ensure!(
                Self::open(self.path, self.key)?.files == next,
                "Workspace changed during save"
            );
            Ok(())
        })();
        if let Err(error) = result {
            // Undo only files still containing exactly what we wrote.
            let mut incomplete = false;
            for path in changes[..written].iter().rev() {
                incomplete |= update(path, &next, &self.files).is_err();
            }
            if incomplete {
                return Err(error.context("Could not restore all draft files. Read the workspace again."));
            }
            return Err(error);
        }
        Ok(next)
    }
}

impl Registry {
    fn workspace(&self, id: AgentId) -> anyhow::Result<PathBuf> {
        self.0.roster.home(id).context("Unknown agent")
    }

    async fn sync<E: Layout>(
        &self,
        owner: AgentId,
        key: E::Key,
        before: Option<Revision>,
        next: Files<E>,
    ) -> anyhow::Result<()> {
        let home = self.workspace(owner)?;
        let baseline = match before {
            Some(code) => Package::<Files<E>>::open(self, code)
                .await?
                .stage
                .to_modules(),
            None => E::initial(),
        };
        tokio::task::spawn_blocking(move || {
            let tree=Tree::<E>::open(&home,&key)?;
            if next.to_modules()==tree.files {
                return Ok(());
            }
            ensure!(tree.files==baseline, "The workspace has unpublished edits. Read them with workspace_read before replacing them.");
            tree.replace(next).map(drop)
        }).await?
    }

    pub(super) async fn sync_program(
        &self,
        owner: AgentId,
        before: Option<Revision>,
        after: Option<Revision>,
    ) -> anyhow::Result<()> {
        let next = match after {
            Some(code) => Package::open(self, code).await?.stage,
            None => Files::try_from(Program::initial())
                .map_err(anyhow::Error::msg)?,
        };
        self.sync::<Program>(owner, (), before, next).await
    }

    pub(super) async fn sync_app(
        &self,
        owner: AgentId,
        app: AppId,
        before: Option<Revision>,
        after: Revision,
    ) -> anyhow::Result<()> {
        let next = Package::open(self, after).await?.stage;
        self.sync::<Application>(owner, app, before, next).await
    }
}

/// Edits and reads describe the same object. `change` can go straight to
/// a test or publication tool. A stamp belongs to one owner's exact tree.
struct Save<E> {
    stamp: Stamp,
    base: Option<Edition>,
    files: Files<E>,
}

async fn edit<E: Layout>(
    path: PathBuf,
    owner: AgentId,
    key: E::Key,
    base: Option<Edition>,
    save: Option<Save<E>>,
) -> anyhow::Result<Value> {
    tokio::task::spawn_blocking(move || {
        let app=E::app(&key).cloned();
        let tree=Tree::<E>::open(&path,&key)?;
        let stamp=|files:&Modules|->anyhow::Result<String>{
            let bytes=serde_json::to_vec(&(owner,&app,files))?;
            Ok(hex::encode(Sha256::digest(bytes)))
        };
        let files=match save {
            None=>tree.files,
            Some(save)=>{
                ensure!(save.base==base && save.stamp.as_str()==stamp(&tree.files)?,
                    "The draft or its active version changed. Read the workspace again.");
                tree.replace(save.files)?
            }
        };
        let mut change=json!({"files":files});
        if let Some(app)=&app { change["app"]=json!(app); }
        if let Some(base)=base { change["base"]=json!(base); }
        Ok(json!({"stamp":stamp(&files)?,"change":change}))
    }).await?
}

impl Registry {
    pub(crate) async fn workspace_command(
        &self,
        owner: AgentId,
        command: Workspace,
    ) -> anyhow::Result<Value> {
        let path = self.workspace(owner)?;
        let registry = self.clone();
        // Finish a started write while still owning the publication lock.
        tokio::spawn(async move {
            match command {
                Workspace::List {} => {
                    tokio::task::spawn_blocking(move || {
                        let apps = open_home(&path)?
                            .child("apps")?
                            .entries()?
                            .into_iter()
                            .filter(|(_, is_directory)| *is_directory)
                            .filter_map(|(name, _)| AppId::try_from(name).ok())
                            .collect::<Vec<_>>();
                        Ok(json!({"apps":apps}))
                    })
                    .await?
                }
                Workspace::Read { app: None } => {
                    registry.program_files(owner, path, None).await
                }
                Workspace::Read { app: Some(app) } => {
                    registry.app_files(owner, path, app, None).await
                }
                Workspace::Save {
                    stamp,
                    change: Edit::Program(change),
                } => {
                    registry
                        .program_files(
                            owner,
                            path,
                            Some(Save {
                                stamp,
                                base: change.base,
                                files: change.files,
                            }),
                        )
                        .await
                }
                Workspace::Save {
                    stamp,
                    change: Edit::Application(change),
                } => {
                    registry
                        .app_files(
                            owner,
                            path,
                            change.app,
                            Some(Save {
                                stamp,
                                base: change.base,
                                files: change.files,
                            }),
                        )
                        .await
                }
            }
        })
        .await?
    }

    async fn program_files(
        &self,
        owner: AgentId,
        path: PathBuf,
        save: Option<Save<Program>>,
    ) -> anyhow::Result<Value> {
        let slot = self.0.store.slot(owner);
        let _guard = slot.publishing.lock().await;
        let base = self
            .0
            .store
            .read(owner, |kept| kept.definition.history.version())
            .await?;
        edit(path, owner, (), base, save).await
    }

    async fn app_files(
        &self,
        owner: AgentId,
        path: PathBuf,
        app: AppId,
        save: Option<Save<Application>>,
    ) -> anyhow::Result<Value> {
        let slot = self.0.apps.slot(owner);
        let _guard = slot.publishing.lock().await;
        let base = self
            .0
            .apps
            .read(owner, |apps| apps.get(&app).map(|a| a.edition))
            .await?;
        edit(path, owner, app, base, save).await
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;

    #[test]
    fn stale_save_restores_touched_files_and_preserves_external_edits() {
        for external in ["agent.luau", "programs/external.luau"] {
            let tmp = tempfile::tempdir().unwrap();
            let home = tmp.path().join("home");
            fs::create_dir_all(home.join("programs")).unwrap();
            fs::write(home.join("agent.luau"), "original").unwrap();
            fs::write(home.join("programs/before.luau"), "old").unwrap();
            let tree = Tree::<Program>::open(&home, &()).unwrap();
            fs::write(home.join(external), "edited").unwrap();
            let next = Files::<Program>::try_from(Modules::from([
                ("agent.luau".into(), "next".into()),
                ("programs/helper.luau".into(), "updated".into()),
            ]))
            .unwrap();
            assert!(tree.replace(next).is_err());
            assert_eq!(
                fs::read_to_string(home.join(external)).unwrap(),
                "edited"
            );
            assert_eq!(
                fs::read_to_string(home.join("programs/before.luau")).unwrap(),
                "old"
            );
            assert!(!home.join("programs/helper.luau").exists());
            if external != "agent.luau" {
                assert_eq!(
                    fs::read_to_string(home.join("agent.luau")).unwrap(),
                    "original"
                );
            }
        }
    }

    #[test]
    fn workspace_read_rejects_redirected_homes() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(outside.path().join("home")).unwrap();
        symlink(outside.path(), tmp.path().join("homes")).unwrap();
        assert!(
            Tree::<Program>::open(&tmp.path().join("homes/home"), &()).is_err()
        );
    }
}
