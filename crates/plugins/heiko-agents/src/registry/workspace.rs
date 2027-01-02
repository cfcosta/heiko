//! An agent edits its own program and every app. The live selection belongs
//! to the host. Opening or saving a tree never runs it. Explicit publication
//! checks the working files again under the same lock as activation. If persisting
//! the live selection then fails, the complete draft stays available for a
//! retry. The running VM still uses the last tested, committed archive.

use std::{
    collections::BTreeMap,
    io,
    marker::PhantomData,
    path::{Path, PathBuf},
};

use anyhow::{Context, ensure};
use heiko_ai::files::{
    confined::{Dir, EntryKind},
    create_private_dir,
};
use heiko_ui_plugin::agents::{
    AgentId,
    apps::{AppId, AppRevision},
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
use serde::Serialize;
use serde_json::{Value, json};

use super::{Package, Registry, Revision};
mod offline;
pub use offline::{WorkspaceTest, test_workspace};

pub(super) enum Folder {
    Existing(Dir),
    New { parent: Dir, name: String },
}

impl Folder {
    fn create(self) -> io::Result<Dir> {
        match self {
            Self::Existing(dir) => Ok(dir),
            Self::New { parent, name } => parent.ensure_child(&name),
        }
    }
}

/// What a source tree is the source of, and where it is kept.
pub(super) trait Layout: Entry + Send + 'static {
    /// The agent whose program it is, or the app.
    type Key: Clone + Serialize + Send + 'static;
    fn place(registry: &Registry, key: &Self::Key) -> anyhow::Result<PathBuf>;
    /// Opens the folder below its already opened parent, without following
    /// a link.
    fn open(path: &Path) -> anyhow::Result<Folder>;
    fn initial() -> Modules;
    fn app(key: &Self::Key) -> Option<&AppId>;
}

impl Layout for Program {
    type Key = AgentId;
    fn app(_: &AgentId) -> Option<&AppId> {
        None
    }
    fn place(registry: &Registry, id: &AgentId) -> anyhow::Result<PathBuf> {
        registry.0.roster.home(*id).context("Unknown agent")
    }
    fn open(path: &Path) -> anyhow::Result<Folder> {
        let (parent, name) = parts(path)?;
        Ok(Folder::Existing(Dir::open(parent)?.child(name)?))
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
    fn place(registry: &Registry, id: &AppId) -> anyhow::Result<PathBuf> {
        Ok(registry.app_sources().join(id.as_str()))
    }
    /// An app's first save makes its folder.
    fn open(path: &Path) -> anyhow::Result<Folder> {
        let (parent, name) = parts(path)?;
        create_private_dir(parent)?;
        let parent = Dir::open(parent)?;
        Ok(match optional(parent.child(name))? {
            Some(dir) => Folder::Existing(dir),
            None => Folder::New {
                parent,
                name: name.to_owned(),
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

fn parts(path: &Path) -> anyhow::Result<(&Path, &str)> {
    let parent = path.parent().context("Missing parent directory")?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("Missing workspace identity")?;
    Ok((parent, name))
}

/// Keep discovery consistent for the CLI and the agents. A broken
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
    files: Modules,
    entry: PhantomData<E>,
}

impl<'a, E: Layout> Tree<'a, E> {
    fn open(path: &'a Path) -> anyhow::Result<Self> {
        let root = E::open(path)?;
        let files = match &root {
            Folder::Existing(dir) => modules::<E>(dir)?,
            Folder::New { .. } => Modules::new(),
        };
        Ok(Self {
            root,
            files,
            path,
            entry: PhantomData,
        })
    }

    fn at(
        self,
        key: &E::Key,
        base: Option<Edition>,
        expected: Stamp,
    ) -> anyhow::Result<Editable<'a, E>> {
        ensure!(
            Stamp::of(key, base, &self.files)? == expected,
            "The draft or its active version changed. Read the workspace again."
        );
        Ok(Editable(self))
    }

    fn clean(self, baseline: &Modules) -> anyhow::Result<Editable<'a, E>> {
        ensure!(
            &self.files == baseline,
            "The workspace has unpublished edits. Read them with workspace_read before replacing them."
        );
        Ok(Editable(self))
    }
}

/// Only a matched read or an unchanged undo baseline permits replacement.
struct Editable<'a, E: Layout>(Tree<'a, E>);

impl<E: Layout> Editable<'_, E> {
    fn replace(self, files: Files<E>) -> anyhow::Result<Modules> {
        let Self(tree) = self;
        let next = files.to_modules();
        let root = tree.root.create()?;
        let mut changes = next
            .keys()
            .filter(|path| tree.files.get(*path) != next.get(*path))
            .chain(tree.files.keys().filter(|path| !next.contains_key(*path)))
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
                update(path, &tree.files, &next)?;
                written += 1;
            }
            // Catch an editor changing an untouched module, adding a file,
            // or replacing the whole directory while the entry was saved.
            ensure!(
                Tree::<E>::open(tree.path)?.files == next,
                "Workspace changed during save"
            );
            Ok(())
        })();
        if let Err(error) = result {
            // Undo only files still containing exactly what we wrote.
            let mut incomplete = false;
            for path in changes[..written].iter().rev() {
                incomplete |= update(path, &next, &tree.files).is_err();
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
    /// Every app's source is in one folder that no agent owns.
    pub(super) fn app_sources(&self) -> PathBuf {
        self.0.dir.with_file_name("apps")
    }

    async fn restore_tree<E: Layout>(
        &self,
        key: E::Key,
        before: Option<Revision>,
        next: Files<E>,
        unpublished: Unpublished,
    ) -> anyhow::Result<()> {
        let place = E::place(self, &key)?;
        let baseline = match before {
            Some(code) => Package::<Files<E>>::open(self, code)
                .await?
                .stage
                .to_modules(),
            None => E::initial(),
        };
        tokio::task::spawn_blocking(move || {
            let tree = Tree::<E>::open(&place)?;
            let kept =
                unpublished == Unpublished::Keep && tree.files != baseline;
            if kept || next.matches(&tree.files) {
                return Ok(());
            }
            tree.clean(&baseline)?.replace(next).map(drop)
        })
        .await?
    }

    pub(super) async fn restore_starter(
        &self,
        owner: AgentId,
        before: Revision,
    ) -> anyhow::Result<()> {
        let starter =
            Files::try_from(Program::initial()).map_err(anyhow::Error::msg)?;
        self.restore_tree::<Program>(
            owner,
            Some(before),
            starter,
            Unpublished::Refuse,
        )
        .await
    }
}

/// A saved draft is editable. An archived revision is immutable and
/// may replace the working tree only if it still matches the active code.
#[derive(Clone, Copy)]
pub(super) enum Input {
    Draft(Stamp),
    Archive(Revision, Unpublished),
}

/// What an undo does with edits that nobody published.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unpublished {
    /// The agent that asks can read and merge them first.
    Refuse,
    /// The person wants the last version back now. The files stay as they
    /// are, and their author has to read them again to publish.
    Keep,
}

/// Bind source and installation together before running any Luau.
/// Publication uses this same binding when it acquires the lock.
pub(super) struct Activation<E: Layout> {
    pub(super) key: E::Key,
    pub(super) base: Option<Edition>,
    pub(super) input: Input,
}

impl<E: Layout> Activation<E> {
    async fn draft(
        &self,
        registry: &Registry,
        expected: Stamp,
    ) -> anyhow::Result<Modules> {
        let place = E::place(registry, &self.key)?;
        let (key, base) = (self.key.clone(), self.base);
        tokio::task::spawn_blocking(move || {
            let tree = Tree::<E>::open(&place)?.at(&key, base, expected)?;
            Ok(tree.0.files)
        })
        .await?
    }

    pub(super) async fn package(
        &self,
        registry: &Registry,
    ) -> anyhow::Result<Package<Files<E>>> {
        match self.input {
            Input::Draft(stamp) => Package::new(
                self.draft(registry, stamp)
                    .await?
                    .try_into()
                    .map_err(anyhow::Error::msg)?,
            ),
            Input::Archive(code, _) => Package::open(registry, code).await,
        }
    }

    pub(super) async fn commit(
        self,
        registry: &Registry,
        previous: Option<Revision>,
    ) -> anyhow::Result<()> {
        match self.input {
            Input::Draft(stamp) => self.draft(registry, stamp).await.map(drop),
            Input::Archive(code, unpublished) => {
                let next = Package::open(registry, code).await?.stage;
                registry
                    .restore_tree::<E>(self.key, previous, next, unpublished)
                    .await
            }
        }
    }
}

async fn edit<E: Layout>(
    registry: &Registry,
    key: E::Key,
    base: Option<Edition>,
    edit: Edit<E>,
) -> anyhow::Result<Value> {
    let place = E::place(registry, &key)?;
    tokio::task::spawn_blocking(move || {
        let tree = Tree::<E>::open(&place)?;
        let files = match edit {
            Edit::Read => tree.files,
            Edit::Save { stamp, files } => {
                tree.at(&key, base, stamp)?.replace(files)?
            }
        };
        let stamp = Stamp::of(&key, base, &files)?;
        let revision = DraftRevision {
            app: E::app(&key).cloned(),
            stamp,
        };
        Ok(serde_json::to_value(Draft { revision, files })?)
    })
    .await?
}

impl Registry {
    /// Publish `files` as a new app. Nothing happens when the app is there,
    /// or when its folder holds other files: an agent works on its own.
    pub(crate) async fn install_app(
        &self,
        by: AgentId,
        app: AppId,
        files: Modules,
        ctx: serde_json::Map<String, Value>,
    ) -> anyhow::Result<bool> {
        let place = Application::place(self, &app)?;
        let slot = self.0.apps.slot(app.clone());
        let registry = self.clone();
        let id = app.clone();
        let saved = slot
            .publish(async move {
                let there =
                    registry.0.apps.read(id.clone(), Option::is_some).await?;
                if there {
                    return Ok(None);
                }
                if tokio::fs::try_exists(&place).await? {
                    // heiko can stop after it saved the files and before it
                    // published them.
                    let saved =
                        edit::<Application>(&registry, id, None, Edit::Read)
                            .await?;
                    let same = saved["files"] == serde_json::to_value(&files)?;
                    return Ok(same.then_some(saved));
                }
                let files = Files::<Application>::try_from(files)
                    .map_err(anyhow::Error::msg)?;
                let stamp = Stamp::of(&id, None, &Modules::new())?;
                let save = Edit::Save { stamp, files };
                edit(&registry, id, None, save).await.map(Some)
            })
            .await?;
        let Some(saved) = saved else {
            return Ok(false);
        };
        let draft: Draft = serde_json::from_value(saved)?;
        let revision = AppRevision {
            app,
            stamp: draft.revision.stamp,
        };
        self.publish_app_with_ctx(by.into(), revision, ctx).await?;
        Ok(true)
    }

    pub(crate) async fn workspace_command(
        &self,
        owner: AgentId,
        command: Workspace,
    ) -> anyhow::Result<Value> {
        let registry = self.clone();
        match command {
            Workspace::List => {
                let sources = self.app_sources();
                tokio::task::spawn_blocking(move || {
                    let apps = match optional(Dir::open(&sources))? {
                        Some(dir) => app_ids(&dir)?,
                        None => Vec::new(),
                    };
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
                    edit(&registry, owner, base, request).await
                })
                .await
            }
            Workspace::Application(app, request) => {
                let slot = self.0.apps.slot(app.clone());
                slot.publish(async move {
                    let base = registry
                        .0
                        .apps
                        .read(app.clone(), |it| {
                            it.as_ref().map(|it| it.installation)
                        })
                        .await?;
                    edit(&registry, app, base, request).await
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
            let tree = Tree::<Program>::open(&home).unwrap();
            let baseline = tree.files.clone();
            let tree = tree.clean(&baseline).unwrap();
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
        assert!(Tree::<Program>::open(&tmp.path().join("homes/home")).is_err());
    }
}
