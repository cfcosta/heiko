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
use heiko_ai::files::confined::{Dir, EntryKind};
use heiko_ui_plugin::agents::{
    AgentId,
    apps::AppId,
    authored::{
        Application,
        Draft,
        DraftRevision,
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

use super::{Package, Registry, Revision};
mod offline;
pub use offline::{WorkspaceTest, test_workspace};

pub(super) enum Folder {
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

pub(super) trait Layout: Entry + Send + 'static {
    type Key: Clone + Send + 'static;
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

/// Keep discovery consistent for the CLI and the agent. A broken
/// app directory must not turn a whole workspace check into a success.
fn app_ids(apps: &Dir) -> anyhow::Result<Vec<AppId>> {
    let mut ids = Vec::new();
    for (name, kind) in apps.scan()? {
        if name.starts_with('.') || kind == EntryKind::File {
            continue;
        }
        ensure!(
            kind == EntryKind::Directory,
            "apps/{name} must be a folder without links"
        );
        let id = AppId::try_from(name.clone())
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("apps/{name}"))?;
        ids.push(id);
    }
    Ok(ids)
}

/// Desktop tests and the editable draft read exactly the same bounded files.
fn modules<E: Entry>(dir: &Dir) -> anyhow::Result<Modules> {
    let mut files = Modules::new();
    let mut left = MAX_BYTES;
    let mut take =
        |dir: &Dir, prefix: &str, name: &str| -> anyhow::Result<()> {
            ensure!(files.len() < MAX_FILES, "Too many files in the workspace");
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
                optional(dir.child(prefix.trim_end_matches('/')))
                    .with_context(|| format!("Cannot open {prefix}"))?
            else {
                continue;
            };
            child = opened;
            &child
        };
        for (name, kind) in folder.scan()? {
            ensure!(
                prefix.is_empty() || kind != EntryKind::Directory,
                "Unexpected folder {prefix}{name}/. Put Luau files directly in {prefix}"
            );
            if name.ends_with(".luau") {
                ensure!(
                    kind == EntryKind::File,
                    "{prefix}{name} must be a regular file without links"
                );
                take(folder, prefix, &name)?;
            }
        }
    }
    Ok(files)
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
        let files = match &root {
            Folder::Existing(dir) => modules::<E>(dir)?,
            Folder::New { .. } => Modules::new(),
        };
        Ok(Self {
            root,
            files,
            path,
            key,
        })
    }

    fn at(
        self,
        owner: AgentId,
        base: Option<Edition>,
        expected: Stamp,
    ) -> anyhow::Result<Self> {
        ensure!(
            Stamp::of(owner, E::app(self.key), base, &self.files)? == expected,
            "The draft or its active version changed. Read the workspace again."
        );
        Ok(self)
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

    async fn restore_tree<E: Layout>(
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
            let tree = Tree::<E>::open(&home, &key)?;
            if next.matches(&tree.files) {
                return Ok(());
            }
            ensure!(
                tree.files == baseline,
                "The workspace has unpublished edits. Read them with workspace_read before replacing them."
            );
            tree.replace(next).map(drop)
        }).await?
    }

    pub(super) async fn restore_program(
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
        self.restore_tree::<Program>(owner, (), before, next).await
    }

    pub(super) async fn restore_app(
        &self,
        owner: AgentId,
        app: AppId,
        before: Option<Revision>,
        after: Revision,
    ) -> anyhow::Result<()> {
        let next = Package::open(self, after).await?.stage;
        self.restore_tree::<Application>(owner, app, before, next)
            .await
    }
}

/// Bound once to an owner and code activation. Neither a successful
/// preview nor a caller-provided file map is authority to activate.
#[derive(Clone)]
pub(super) struct Saved<E: Layout> {
    owner: AgentId,
    key: E::Key,
    base: Option<Edition>,
    stamp: Stamp,
}

impl<E: Layout> Saved<E> {
    pub(super) fn new(
        owner: AgentId,
        key: E::Key,
        base: Option<Edition>,
        stamp: Stamp,
    ) -> Self {
        Self {
            owner,
            key,
            base,
            stamp,
        }
    }

    /// Read exactly these bytes for the trial. Repeat at commit under
    /// the publication lock, after all the untrusted Luau has finished.
    pub(super) async fn read(
        &self,
        registry: &Registry,
    ) -> anyhow::Result<Modules> {
        let home = registry.workspace(self.owner)?;
        let (owner, key, base, stamp) =
            (self.owner, self.key.clone(), self.base, self.stamp);
        tokio::task::spawn_blocking(move || {
            Ok(Tree::<E>::open(&home, &key)?.at(owner, base, stamp)?.files)
        })
        .await?
    }
}

/// Installation always starts with an exact working copy or an immutable
/// revision selected by the owner's undo history.
pub(super) enum Activation<E: Layout> {
    Saved(Saved<E>),
    Restore(Revision),
}

impl<E: Layout> Activation<E> {
    pub(super) async fn package(
        &self,
        registry: &Registry,
    ) -> anyhow::Result<Package<Files<E>>> {
        match self {
            Self::Saved(saved) => Package::new(
                saved
                    .read(registry)
                    .await?
                    .try_into()
                    .map_err(anyhow::Error::msg)?,
            ),
            Self::Restore(code) => Package::open(registry, *code).await,
        }
    }
}

async fn edit<E: Layout>(
    path: PathBuf,
    owner: AgentId,
    key: E::Key,
    base: Option<Edition>,
    edit: Edit<E>,
) -> anyhow::Result<Value> {
    tokio::task::spawn_blocking(move || {
        let tree = Tree::<E>::open(&path, &key)?;
        let app = E::app(&key);
        let files = match edit {
            Edit::Read => tree.files,
            Edit::Save { stamp, files } => {
                tree.at(owner, base, stamp)?.replace(files)?
            }
        };
        let stamp = Stamp::of(owner, app, base, &files)?;
        let revision = DraftRevision {
            app: app.cloned(),
            stamp,
        };
        Ok(serde_json::to_value(Draft { revision, files })?)
    })
    .await?
}

impl Registry {
    pub(crate) async fn workspace_command(
        &self,
        owner: AgentId,
        command: Workspace,
    ) -> anyhow::Result<Value> {
        let path = self.workspace(owner)?;
        let registry = self.clone();
        match command {
            Workspace::List => {
                tokio::task::spawn_blocking(move || {
                    let apps = app_ids(&open_home(&path)?.child("apps")?)?;
                    Ok(json!({"apps":apps}))
                })
                .await?
            }
            Workspace::Program(request) => {
                let slot = self.0.store.slot(owner);
                slot.publish(async move {
                    let store = &registry.0.store;
                    let base =
                        store.read(owner, |k| k.definition.version()).await?;
                    edit(path, owner, (), base, request).await
                })
                .await
            }
            Workspace::Application(app, request) => {
                let slot = self.0.apps.slot(owner);
                slot.publish(async move {
                    let apps = &registry.0.apps;
                    let base = apps
                        .read(owner, |all| {
                            all.get(&app).map(|a| a.installation)
                        })
                        .await?;
                    edit(path, owner, app, base, request).await
                })
                .await
            }
        }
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
