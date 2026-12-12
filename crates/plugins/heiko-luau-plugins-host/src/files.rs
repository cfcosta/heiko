//! What a Luau plugin's tools read and keep (ADR 0050, gap G): the files
//! of the folders its `uses.files` names, read-only, a path relative to
//! the run's workspace, `~/` from home, or absolute; and blobs, the
//! bytes of files it keeps in the run's project for `ui.image`, which
//! never pass through the VM.
//!
//! A path is read where it really is: through a link or `..`, it must
//! still land in one of the folders.
//!
//! The folders it names `{ name, write = true }` it writes too (ADR 0050,
//! gap L): a file whole or not at all, a folder made, a file removed or
//! moved, each where it really is, in one of those.

use std::{
    io::Cursor,
    path::{Path, PathBuf},
};

use base64::Engine as _;
use heiko_luau::ToolReply;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The most a file read, or a blob, takes: 8 MiB, so a blob's base64
/// reaches a phone in one message.
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// Maximum directory entries returned by `files_list`.
const MAX_LIST_ENTRIES: usize = 10_000;

/// The most a plugin's blobs in a project take in all: 1 GiB.
const TOTAL_BYTES: u64 = 1024 * 1024 * 1024;

/// One read of a blob: the most a range gives that is a multiple of 3,
/// so its base64 joins the next range's whole.
const RANGE: u32 = 65_535;

/// What a plugin's tools reach of the files: its folders, and its blobs
/// in the run's repository.
pub struct Files {
    declared: Vec<String>,
    /// The declared folders it writes too.
    writes: Vec<String>,
    /// heiko's directory for the repository the hook has (`uses.files`'
    /// `repository`): a run's home, or its project's first outside one.
    repository: Option<PathBuf>,
    /// heiko's directory for each other repository of the hook's
    /// project: a `repository` folder is reached in each of them too, by
    /// its path there (ADR 0075).
    siblings: Vec<PathBuf>,
    /// heiko's directory for each repository a hook finds by name
    /// (`ctx.files.repository`): its project's, or outside any project
    /// every one heiko knows.
    repositories: Vec<(String, PathBuf)>,
    /// The repositories heiko lists, `{ id, project, name, folder,
    /// remote, normalized }` each, for a plugin whose `uses.files` names
    /// `repository` (`ctx.files.repositories`, ADR 0050, gap L).
    listed: Vec<Value>,
    workspace: Option<PathBuf>,
    home: Option<PathBuf>,
    blobs: Option<PathBuf>,
    /// The plugin's own package, for a plugin heiko comes with.
    package: Option<PathBuf>,
    /// heiko's data folder.
    data: Option<PathBuf>,
    /// The person's skills folder, as the host has it.
    skills: Option<PathBuf>,
    /// Notified when a plugin mutates files under `uses.writes`.
    changed: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
}

impl Files {
    /// The folders `declared` names (`uses.files`), the run's workspace
    /// at `workspace`, and the plugin's blobs kept in `blobs`.
    pub fn new(
        declared: &[String],
        workspace: Option<PathBuf>,
        blobs: Option<PathBuf>,
    ) -> Self {
        Self {
            declared: declared.to_vec(),
            writes: Vec::new(),
            repository: None,
            siblings: Vec::new(),
            repositories: Vec::new(),
            listed: Vec::new(),
            workspace,
            home: std::env::var_os("HOME").map(PathBuf::from),
            blobs,
            package: None,
            data: Some(crate::packages::data_dir()),
            skills: None,
            changed: None,
        }
    }

    /// Calls `changed` after any file write, removal, rename, or directory
    /// creation succeeds so host caches (`project_data`, `app_views`) stay fresh.
    pub fn with_changed(
        mut self,
        changed: std::sync::Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        self.changed = Some(changed);
        self
    }

    fn note_changed(&self) {
        if let Some(changed) = &self.changed {
            changed();
        }
    }

    /// With the person's skills folder at `dir` (`uses.files`' `skills`).
    pub fn with_skills(mut self, dir: Option<PathBuf>) -> Self {
        self.skills = dir;
        self
    }

    /// With the person's home folder at `dir` (overriding `$HOME` for `~/`
    /// paths in `uses.files` when `Some`).
    pub fn with_home(mut self, dir: Option<PathBuf>) -> Self {
        if let Some(dir) = dir {
            self.home = Some(dir);
        }
        self
    }

    /// With the plugin's own package at `dir` (`uses.files`' `package`).
    pub fn with_package(mut self, dir: Option<PathBuf>) -> Self {
        self.package = dir;
        self
    }

    /// Writing the declared folders `writes` too (`uses.writes`).
    pub fn writing(mut self, writes: &[String]) -> Self {
        self.writes = writes.to_vec();
        self
    }

    /// With heiko's directory for the hook's repository at `dir`
    /// (`uses.files`' `repository`): a run's home, or its project's
    /// first outside one.
    pub fn with_repository(mut self, dir: Option<PathBuf>) -> Self {
        self.repository = dir;
        self
    }

    /// With heiko's directory for each other repository of the hook's
    /// project: what `uses.files` names under `repository` is reached in
    /// each, by the path `ctx.files.repository(name)` gives.
    pub fn with_siblings(mut self, dirs: Vec<PathBuf>) -> Self {
        self.siblings = dirs;
        self
    }

    /// With heiko's directory for each repository, by name
    /// (`ctx.files.repository`).
    pub fn with_repositories(mut self, dirs: Vec<(String, PathBuf)>) -> Self {
        self.repositories = dirs;
        self
    }

    /// With the repositories heiko lists (`ctx.files.repositories`): their
    /// folders and remotes, as the host has them.
    pub fn with_listed(mut self, repos: &[heiko_ui_plugin::RepoCtx]) -> Self {
        self.listed = repos
            .iter()
            .map(|repo| {
                json!({
                    "id": repo.id.0.to_string(),
                    "project": repo.project.0,
                    "name": repo.name,
                    "folder": repo.folder.as_ref().map(|f| f.display().to_string()),
                    "remote": repo.remote,
                    "normalized": repo.remote.as_deref().and_then(crate::remote::normalize),
                })
            })
            .collect();
        self
    }

    /// With heiko's data folder at `dir` (`uses.files`' `data`).
    pub fn with_data(mut self, dir: PathBuf) -> Self {
        self.data = Some(dir);
        self
    }

    /// Whether `uses.files` declares `repository` (or a folder under it).
    fn declares_repository(&self) -> bool {
        self.declared.iter().any(|folder| {
            folder == heiko_luau_plugins::REPOSITORY
                || folder.starts_with(&format!(
                    "{}/",
                    heiko_luau_plugins::REPOSITORY
                ))
        })
    }

    /// Whether `name` is one of `ctx.files` / `ctx.blobs`'s host ops.
    pub fn handles(name: &str) -> bool {
        matches!(
            name,
            "files_read"
                | "files_list"
                | "files_image"
                | "files_frontmatter"
                | "files_roots"
                | "files_write"
                | "files_remove"
                | "files_rename"
                | "files_mkdir"
                | "files_remote"
                | "files_decode_path"
                | "files_repository"
                | "files_repositories"
                | "blobs_put"
                | "blobs_save"
        )
    }

    /// Carries out the call `name` with `args`.
    pub async fn call(
        &self,
        name: &str,
        args: &Value,
    ) -> Result<ToolReply, String> {
        if name == "files_roots" {
            return Ok(ToolReply::success(self.named_roots()));
        }
        if name == "files_repositories" {
            // Where each is and what it pushes to: a plugin that keeps
            // what it knows per repository reads them.
            if !self.declares_repository() {
                return Err("`cmd.files.repositories` needs `repository` among uses.files".into());
            }
            return Ok(ToolReply::success(json!(self.listed)));
        }
        if name == "files_repository" {
            if !self.declares_repository() {
                return Err("`cmd.files.repository` needs `repository` among uses.files".into());
            }
            let wanted = args["name"].as_str().unwrap_or_default();
            return Ok(ToolReply::success(
                self.repositories
                    .iter()
                    .find(|(name, _)| name == wanted)
                    .map_or(Value::Null, |(_, dir)| {
                        json!(dir.display().to_string())
                    }),
            ));
        }
        if name == "files_decode_path" {
            if !self.declares_repository() {
                return Err("`cmd.files.decode_path` needs `repository` among uses.files".into());
            }
            let encoded = args["encoded"]
                .as_str()
                .ok_or("`files_decode_path` needs `encoded`, a string")?;
            let mut bases = Vec::new();
            if let Some(home) = &self.home
                && let Ok(canon) = tokio::fs::canonicalize(home).await
            {
                bases.push(canon);
            }
            for root in self.canonical_roots().await {
                if !bases.contains(&root) {
                    bases.push(root);
                }
            }
            let decoded = decode_claude_path(encoded, &bases).await;
            return Ok(ToolReply::success(
                decoded.map_or(Value::Null, |p| json!(p.display().to_string())),
            ));
        }
        let input = args["path"]
            .as_str()
            .ok_or_else(|| format!("`{name}` needs its `path`, a string"))?;
        if name == "files_remote" {
            let remote = if self.declares_repository() {
                let path = self.path_of(input)?;
                let real = tokio::fs::canonicalize(&path)
                    .await
                    .map_err(|error| format!("Cannot read {input}: {error}"))?;
                crate::remote::of_folder(&real).await
            } else {
                let path = self.resolve(input).await?;
                let roots = self.canonical_roots().await;
                crate::remote::of_folder_confined(&path, &roots).await
            };
            let reply = remote.map(|url| {
                json!({
                    "normalized": crate::remote::normalize(&url),
                    "url": url,
                })
            });
            return Ok(ToolReply::success(reply.unwrap_or(Value::Null)));
        }
        match name {
            "files_write" => {
                let text = args["text"]
                    .as_str()
                    .ok_or("`files_write` needs its `text`, a string")?;
                let path = self.writable(input).await?;
                write(input, &path, text).await?;
                self.note_changed();
                return Ok(ToolReply::success(Value::Null));
            }
            "files_remove" => {
                let path = self.writable(input).await?;
                remove(input, &path).await?;
                self.note_changed();
                return Ok(ToolReply::success(Value::Null));
            }
            "files_rename" => {
                let to = args["to"]
                    .as_str()
                    .ok_or("`files_rename` needs `to`, a string")?;
                let from = self.writable(input).await?;
                let target = self.writable(to).await?;
                rename(input, &from, &target).await?;
                self.note_changed();
                return Ok(ToolReply::success(Value::Null));
            }
            // A kept blob, out to a file of its own: at `path`, or beside
            // it as `name (2).ext` and on when that is taken. Never in
            // place of a file. Gives where it went.
            "blobs_save" => {
                let dir = self
                    .blobs
                    .clone()
                    .ok_or("this hook keeps no blobs: it is in no project")?;
                let path = self.writable(input).await?;
                let saved = save(input, dir, &args["blob"], &path).await?;
                self.note_changed();
                return Ok(ToolReply::success(json!(
                    saved.display().to_string()
                )));
            }
            "files_mkdir" => {
                let path = self.writable(input).await?;
                tokio::fs::create_dir_all(&path)
                    .await
                    .map_err(|error| format!("Cannot make {input}: {error}"))?;
                self.note_changed();
                return Ok(ToolReply::success(Value::Null));
            }
            _ => {}
        }
        let path = self.resolve(input).await?;
        let value = match name {
            "files_read" => read(input, &path, args).await?,
            "files_list" => {
                let roots = self.canonical_roots().await;
                list(input, &path, &roots).await?
            }
            "files_image" => image(input, &path).await?,
            "files_frontmatter" => frontmatter(input, &path).await?,
            "blobs_put" => self.put(input, &path).await?,
            other => {
                return Err(format!("`{other}` is not a command of cmd.files"));
            }
        };
        Ok(ToolReply::success(value))
    }

    async fn canonical_roots(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for root in self.roots() {
            if let Ok(canon) = tokio::fs::canonicalize(&root).await {
                out.push(canon);
            }
        }
        out
    }

    /// Where the path `input` names really is, when one of the declared
    /// folders holds it.
    async fn resolve(&self, input: &str) -> Result<PathBuf, String> {
        let path = self.path_of(input)?;
        let real = tokio::fs::canonicalize(&path)
            .await
            .map_err(|error| format!("Cannot read {input}: {error}"))?;
        for root in self.roots() {
            if let Ok(root) = tokio::fs::canonicalize(&root).await
                && real.starts_with(&root)
            {
                return Ok(real);
            }
        }
        Err(format!(
            "This plugin does not read {input}: its folder is not in `uses.files`"
        ))
    }

    /// Where the path `input` names really is, made or not, when one of
    /// the folders it writes holds it and it is not that folder itself.
    async fn writable(&self, input: &str) -> Result<PathBuf, String> {
        let path = self.path_of(input)?;
        let real = real_path(&path)
            .await
            .map_err(|error| format!("Cannot write {input}: {error}"))?;
        for root in self.write_roots() {
            if let Ok(root) = real_path(&root).await
                && real.starts_with(&root)
            {
                if real == root {
                    return Err(format!(
                        "Cannot write {input}: it is a folder `uses.files` \
                         names, not one in it"
                    ));
                }
                return Ok(real);
            }
        }
        Err(format!(
            "This plugin does not write {input}: its folder is not one \
             `uses.files` names {{ name, write = true }}"
        ))
    }

    /// The folders it writes, as paths.
    fn write_roots(&self) -> Vec<PathBuf> {
        self.writes
            .iter()
            .filter(|folder| self.declared.contains(folder))
            .flat_map(|folder| self.roots_of(folder))
            .collect()
    }

    /// The path `input` names: relative to the workspace, `~/` from home,
    /// or absolute.
    fn path_of(&self, input: &str) -> Result<PathBuf, String> {
        let given = input.trim();
        let given = given.strip_prefix('@').unwrap_or(given);
        let given = given.strip_prefix("file://").unwrap_or(given);
        let path = match (given.strip_prefix("~/"), given == "~", &self.home) {
            (Some(rest), _, Some(home)) => home.join(rest),
            (_, true, Some(home)) => home.clone(),
            _ if Path::new(given).is_absolute() => PathBuf::from(given),
            _ => match &self.workspace {
                Some(workspace) => workspace.join(given),
                None => {
                    return Err(format!(
                        "Cannot read {input}: this hook has no workspace"
                    ));
                }
            },
        };
        Ok(path)
    }

    /// The folders `uses.files` names, as paths.
    fn roots(&self) -> Vec<PathBuf> {
        self.declared
            .iter()
            .flat_map(|folder| self.roots_of(folder))
            .collect()
    }

    /// Where the folder `folder` of `uses.files` is: [`Self::root`]; for
    /// a `repository` folder, that folder of each other repository of
    /// the hook's project too (ADR 0075), or, in a hook outside any
    /// project, of each repository heiko has (ADR 0050, gap L).
    fn roots_of(&self, folder: &str) -> Vec<PathBuf> {
        let rest = if folder == heiko_luau_plugins::REPOSITORY {
            Some("")
        } else {
            folder
                .strip_prefix(heiko_luau_plugins::REPOSITORY)
                .and_then(|rest| rest.strip_prefix('/'))
        };
        let in_dir = |dir: &PathBuf, rest: &str| {
            if rest.is_empty() {
                dir.clone()
            } else {
                dir.join(rest)
            }
        };
        if let Some(root) = self.root(folder) {
            let mut roots = vec![root.clone()];
            if folder == heiko_luau_plugins::WORKSPACE {
                for (name, _) in &self.repositories {
                    let mounted = root.join(name);
                    if mounted.exists() {
                        roots.push(mounted);
                    }
                }
            }
            if let (Some(rest), Some(_)) = (rest, &self.repository) {
                roots.extend(self.siblings.iter().map(|dir| in_dir(dir, rest)));
            }
            return roots;
        }
        match (rest, &self.repository) {
            (Some(rest), None) => self
                .repositories
                .iter()
                .map(|(_, dir)| in_dir(dir, rest))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Where the folder `folder` of `uses.files` is, if it is anywhere.
    fn root(&self, folder: &str) -> Option<PathBuf> {
        let under = |base: &Option<PathBuf>, token: &str| {
            let base = base.as_ref()?;
            if folder == token {
                return Some(base.clone());
            }
            let rest = folder.strip_prefix(token)?.strip_prefix('/')?;
            Some(base.join(rest))
        };
        if folder == heiko_luau_plugins::WORKSPACE {
            return self.workspace.clone();
        }
        if folder == "~" {
            return self.home.clone();
        }
        if let Some(rest) = folder.strip_prefix("~/") {
            return self.home.as_ref().map(|home| home.join(rest));
        }
        if let Some(path) = under(&self.package, heiko_luau_plugins::PACKAGE)
            .or_else(|| under(&self.data, heiko_luau_plugins::DATA))
            .or_else(|| under(&self.skills, heiko_luau_plugins::SKILLS))
            .or_else(|| under(&self.repository, heiko_luau_plugins::REPOSITORY))
        {
            return Some(path);
        }
        Path::new(folder)
            .is_absolute()
            .then(|| PathBuf::from(folder))
    }

    /// Where each folder `uses.files` names is, of those that are
    /// somewhere.
    pub fn root_paths(&self) -> Vec<String> {
        self.roots()
            .into_iter()
            .map(|path| path.display().to_string())
            .collect()
    }

    /// Each folder `uses.files` names that is somewhere, to its path.
    fn named_roots(&self) -> Value {
        let mut named = serde_json::Map::new();
        for folder in &self.declared {
            if let Some(path) = self.root(folder) {
                named.insert(folder.clone(), json!(path.display().to_string()));
            }
        }
        Value::Object(named)
    }

    /// Keeps the file at `path` as a blob.
    async fn put(&self, input: &str, path: &Path) -> Result<Value, String> {
        let dir = self
            .blobs
            .clone()
            .ok_or("this hook keeps no blobs: it is in no project")?;
        let bytes = read_bounded(input, path, MAX_BYTES, "a blob").await?;
        put_bytes(dir, bytes)
            .await
            .map_err(|error| format!("Cannot keep {input}: {error:#}"))
    }
}

/// Reads up to `max` bytes from `path` without a stat-then-read TOCTOU race.
async fn read_bounded(
    input: &str,
    path: &Path,
    max: u64,
    what: &str,
) -> Result<Vec<u8>, String> {
    use tokio::io::AsyncReadExt as _;
    let cannot =
        |error: std::io::Error| format!("Cannot read {input}: {error}");
    let file = tokio::fs::File::open(path).await.map_err(cannot)?;
    let mut bytes = Vec::new();
    file.take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(cannot)?;
    if bytes.len() as u64 > max {
        return Err(format!(
            "{input} is larger than {max} bytes; {what} is at most {max} bytes."
        ));
    }
    Ok(bytes)
}

/// Where `path` really is, made or not: its nearest ancestor that is
/// there, through its links, then the rest, which may not climb out with
/// `..`.
async fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    use std::path::Component;
    let mut rest = Vec::new();
    let mut there = path;
    loop {
        match tokio::fs::canonicalize(there).await {
            Ok(real) => {
                let mut real = real;
                for part in rest.iter().rev() {
                    real.push(part);
                }
                return Ok(real);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let name = match there.components().next_back() {
                    Some(Component::Normal(name)) => name.to_owned(),
                    _ => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "a path not made yet cannot go through `..`",
                        ));
                    }
                };
                rest.push(name);
                there = there.parent().ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// Writes `text` to `path` whole: to a file beside it, then in its
/// place, the folders it is in made first.
async fn write(input: &str, path: &Path, text: &str) -> Result<(), String> {
    if text.len() as u64 > MAX_BYTES {
        return Err(format!(
            "Cannot write {input}: {} bytes; a file is at most {MAX_BYTES}",
            text.len()
        ));
    }
    let failed =
        |error: std::io::Error| format!("Cannot write {input}: {error}");
    if tokio::fs::metadata(path)
        .await
        .is_ok_and(|meta| meta.is_dir())
    {
        return Err(format!("Cannot write {input}: it is a folder"));
    }
    let parent = path.parent().ok_or("Cannot write the root")?;
    tokio::fs::create_dir_all(parent).await.map_err(failed)?;
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    static WRITES: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    let temporary = parent.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let written: std::io::Result<()> = async {
        use tokio::io::AsyncWriteExt as _;
        let mut file = tokio::fs::File::create(&temporary).await?;
        file.write_all(text.as_bytes()).await?;
        file.sync_all().await
    }
    .await;
    if let Err(error) = written {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(failed(error));
    }
    if let Err(error) = tokio::fs::rename(&temporary, path).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return Err(failed(error));
    }
    Ok(())
}

/// The most names [`save`] tries beside a file that is taken.
const SAVE_TRIES: u32 = 1000;

/// `path`, or the `n`th name beside it: `report (2).pdf`.
fn numbered(path: &Path, n: u32) -> PathBuf {
    if n < 2 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    path.with_file_name(name)
}

/// Writes the blob `blob` kept in `dir` to `path`, or to the first free
/// [`numbered`] name beside it, made new so nothing is replaced, even by
/// a race; its folders are made first. Gives where it went.
async fn save(
    input: &str,
    dir: PathBuf,
    blob: &Value,
    path: &Path,
) -> Result<PathBuf, String> {
    use tokio::io::AsyncWriteExt as _;
    let data = self::blob(dir, blob).await.map_err(|error| {
        format!("Cannot read the blob for {input}: {error:#}")
    })?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|error| {
            format!("Cannot read the blob for {input}: {error}")
        })?;
    let failed =
        |error: std::io::Error| format!("Cannot save {input}: {error}");
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(failed)?;
    }
    for n in 1..=SAVE_TRIES {
        let target = numbered(path, n);
        let opened = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .await;
        let mut file = match opened {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                continue;
            }
            Err(error) => return Err(failed(error)),
        };
        let written: std::io::Result<()> = async {
            file.write_all(&bytes).await?;
            file.sync_all().await
        }
        .await;
        if let Err(error) = written {
            let _ = tokio::fs::remove_file(&target).await;
            return Err(failed(error));
        }
        return Ok(target);
    }
    Err(format!(
        "Cannot save {input}: {SAVE_TRIES} files of that name are there"
    ))
}

/// Removes the file, or the empty folder, at `path`.
async fn remove(input: &str, path: &Path) -> Result<(), String> {
    let failed =
        |error: std::io::Error| format!("Cannot remove {input}: {error}");
    let meta = tokio::fs::symlink_metadata(path).await.map_err(failed)?;
    if meta.is_dir() {
        tokio::fs::remove_dir(path).await.map_err(failed)
    } else {
        tokio::fs::remove_file(path).await.map_err(failed)
    }
}

/// Moves the file or folder at `from` to `to`, in place of a file there,
/// the folders `to` is in made first.
async fn rename(input: &str, from: &Path, to: &Path) -> Result<(), String> {
    let failed =
        |error: std::io::Error| format!("Cannot move {input}: {error}");
    tokio::fs::symlink_metadata(from).await.map_err(failed)?;
    if let Some(parent) = to.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(failed)?;
    }
    tokio::fs::rename(from, to).await.map_err(failed)
}

/// Keeps `bytes` as a blob in `dir`, as `ctx.blobs.put_file` does:
/// `{ id, digest, size_bytes }`.
pub async fn put_bytes(dir: PathBuf, bytes: Vec<u8>) -> anyhow::Result<Value> {
    let blob = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
        let store = open(&dir)?;
        Ok(store
            .publish_reader(Cursor::new(bytes), &CancellationToken::new())?)
    })
    .await??;
    Ok(json!({
        "id": blob.id(),
        "digest": blob.digest(),
        "size_bytes": blob.size_bytes(),
    }))
}

/// The blobs of `plugin` in the project with the id `project`, under
/// `root`.
pub fn blobs_dir(root: &Path, plugin: &str, project: &str) -> PathBuf {
    let project: String = project
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    root.join(plugin).join(project)
}

fn open(dir: &Path) -> anyhow::Result<heiko_artifacts::Bytes> {
    Ok(heiko_artifacts::Bytes::new(
        dir,
        heiko_artifacts::Quotas {
            max_artifact_bytes: MAX_BYTES,
            total_bytes: TOTAL_BYTES,
        },
    )?)
}

/// The bytes of the blob `blob` kept in `dir`, in base64.
pub async fn blob(dir: PathBuf, blob: &Value) -> anyhow::Result<String> {
    let artifact: heiko_artifacts::Artifact =
        serde_json::from_value(blob.clone())?;
    tokio::task::spawn_blocking(move || {
        let store = open(&dir)?;
        let cancel = CancellationToken::new();
        let mut data = String::new();
        let mut offset = 0;
        loop {
            let range = store.read_range(
                &artifact,
                offset,
                RANGE,
                heiko_artifacts::Encoding::Base64,
                &cancel,
            )?;
            data.push_str(&range.data);
            match range.next_offset {
                Some(next) if !range.eof => offset = next,
                _ => return Ok(data),
            }
        }
    })
    .await?
}

async fn size(input: &str, path: &Path) -> Result<u64, String> {
    Ok(tokio::fs::metadata(path)
        .await
        .map_err(|error| format!("Cannot read {input}: {error}"))?
        .len())
}

/// The file's text, or with `bytes` its bytes in base64, from `offset`
/// bytes in (none past its end); `limit` bytes at most, else the rest of
/// it up to [`MAX_BYTES`]. With `lossy`, bytes that are not UTF-8 read as
/// U+FFFD rather than failing.
async fn read(input: &str, path: &Path, args: &Value) -> Result<Value, String> {
    use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
    let size = size(input, path).await?;
    let offset = args["offset"].as_u64().unwrap_or(0).min(size);
    let limit = args["limit"].as_u64();
    if limit.is_none() && size - offset > MAX_BYTES {
        return Err(format!(
            "{input} is {size} bytes; a read takes at most {MAX_BYTES}: give a `limit`"
        ));
    }
    let cannot =
        |error: std::io::Error| format!("Cannot read {input}: {error}");
    let mut file = tokio::fs::File::open(path).await.map_err(cannot)?;
    file.seek(std::io::SeekFrom::Start(offset))
        .await
        .map_err(cannot)?;
    let mut bytes = Vec::new();
    file.take(limit.unwrap_or(MAX_BYTES).min(MAX_BYTES))
        .read_to_end(&mut bytes)
        .await
        .map_err(cannot)?;
    if args["bytes"].as_bool() == Some(true) {
        return Ok(json!(
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ));
    }
    if args["lossy"].as_bool() == Some(true) {
        return Ok(json!(String::from_utf8_lossy(&bytes)));
    }
    String::from_utf8(bytes).map(Value::String).map_err(|_| {
        format!("{input} is not text: read it with `{{ bytes = true }}`")
    })
}

/// What the folder at `path` holds, by name, confined to `roots` and capped
/// at [`MAX_LIST_ENTRIES`].
async fn list(
    input: &str,
    path: &Path,
    roots: &[PathBuf],
) -> Result<Value, String> {
    let mut entries = tokio::fs::read_dir(path)
        .await
        .map_err(|error| format!("Cannot list {input}: {error}"))?;
    let mut found = Vec::new();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|error| format!("Cannot list {input}: {error}"))?
    {
        if found.len() >= MAX_LIST_ENTRIES {
            break;
        }
        let entry_path = entry.path();
        let meta = match tokio::fs::symlink_metadata(&entry_path).await {
            Ok(sym) if sym.file_type().is_symlink() => {
                // Only dereference a symlink if its canonical target stays
                // inside an allowed root, so symlinks cannot probe metadata
                // of files outside the sandbox.
                match tokio::fs::canonicalize(&entry_path).await {
                    Ok(canon) if roots.iter().any(|r| canon.starts_with(r)) => {
                        tokio::fs::metadata(&canon).await.ok()
                    }
                    _ => None,
                }
            }
            Ok(meta) => Some(meta),
            Err(_) => None,
        };
        // When it was last written, in milliseconds since 1970.
        let modified = meta
            .as_ref()
            .and_then(|meta| meta.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as u64);
        found.push(json!({
            "name": entry.file_name().to_string_lossy(),
            "dir": meta.as_ref().is_some_and(std::fs::Metadata::is_dir),
            "size": meta.map_or(0, |meta| meta.len()),
            "modified": modified,
        }));
    }
    found.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Value::Array(found))
}

/// The file's size, and the image its bytes are: never by its
/// extension.
async fn image(input: &str, path: &Path) -> Result<Value, String> {
    use tokio::io::AsyncReadExt as _;
    let size = size(input, path).await?;
    let mut info = json!({ "size": size });
    if size > MAX_BYTES {
        return Ok(info);
    }
    let cannot =
        |error: std::io::Error| format!("Cannot read {input}: {error}");
    let file = tokio::fs::File::open(path).await.map_err(cannot)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)
        .await
        .map_err(cannot)?;
    if bytes.len() as u64 > MAX_BYTES {
        info["size"] = json!(bytes.len() as u64);
        return Ok(info);
    }
    if let Some(mime) = detect(&bytes) {
        info["mime"] = json!(mime);
        if let Some((width, height)) = dimensions(&bytes, mime) {
            info["width"] = json!(width);
            info["height"] = json!(height);
        }
    }
    Ok(info)
}

/// The image type `bytes` hold, by their first bytes: one heiko draws.
pub fn detect(bytes: &[u8]) -> Option<&'static str> {
    use image::ImageFormat;
    match image::guess_format(bytes) {
        Ok(ImageFormat::Png) => return Some("image/png"),
        Ok(ImageFormat::Jpeg) => return Some("image/jpeg"),
        Ok(ImageFormat::Gif) => return Some("image/gif"),
        Ok(ImageFormat::WebP) => return Some("image/webp"),
        Ok(ImageFormat::Bmp) => return Some("image/bmp"),
        _ => {}
    }
    // An SVG is text: an `<svg` element near the start, maybe after an
    // XML declaration, a doctype or comments.
    let head = &bytes[..bytes.len().min(4096)];
    let head = String::from_utf8_lossy(head);
    let head = head.trim_start_matches('\u{feff}').trim_start();
    (head.starts_with('<') && head.contains("<svg")).then_some("image/svg+xml")
}

/// The image's width and height in pixels, read from its header; none
/// for an SVG.
fn dimensions(bytes: &[u8], mime: &str) -> Option<(u32, u32)> {
    if mime == "image/svg+xml" {
        return None;
    }
    image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?
        .into_dimensions()
        .ok()
}

/// The Markdown file at `path`'s YAML frontmatter, between `---` lines at
/// its start, and the text after it: `{ keys, body }`, each key with its
/// value's `kind` (`string`, `integer`, `float`, `boolean`, `null` or
/// `other`) and its `text` as written; or `{ error }` when it has none,
/// or it is not a mapping of YAML.
async fn frontmatter(input: &str, path: &Path) -> Result<Value, String> {
    use tokio::io::AsyncReadExt as _;
    let len = size(input, path).await?;
    if len > MAX_BYTES {
        return Err(format!(
            "{input} is {len} bytes; frontmatter reads at most {MAX_BYTES}"
        ));
    }
    let cannot =
        |error: std::io::Error| format!("Cannot read {input}: {error}");
    let file = tokio::fs::File::open(path).await.map_err(cannot)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .map_err(cannot)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("{input} is larger than {MAX_BYTES} bytes"));
    }
    let text = String::from_utf8(bytes)
        .map_err(|_| format!("{input} is not UTF-8 text"))?;
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| input.to_owned());
    Ok(match split_front(&text, &file) {
        Err(error) => json!({ "error": error }),
        Ok((front, body)) => match front_keys(front) {
            Err(error) => json!({ "error": error, "body": body }),
            Ok(keys) => json!({ "keys": keys, "body": body }),
        },
    })
}

/// `text` split into its frontmatter and what follows it.
fn split_front<'a>(
    text: &'a str,
    file: &str,
) -> Result<(&'a str, &'a str), String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
        .ok_or_else(|| {
            format!("{file} does not start with frontmatter (---)")
        })?;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Ok((&rest[..at], &rest[at + line.len()..]));
        }
        at += line.len();
    }
    if rest[at..].trim_end() == "---" {
        return Ok((&rest[..at], ""));
    }
    Err(format!("{file}'s frontmatter has no closing ---"))
}

/// The keys of the frontmatter `front`, in order.
fn front_keys(front: &str) -> Result<Vec<Value>, String> {
    use saphyr::{LoadableYamlNode, Scalar, Yaml};
    let not_yaml = |error: &dyn std::fmt::Display| {
        format!("its frontmatter is not YAML: {error}")
    };
    let mut documents =
        Yaml::load_from_str(front).map_err(|error| not_yaml(&error))?;
    if documents.len() > 1 {
        return Err(not_yaml(&"it holds more than one document"));
    }
    let map = match documents.pop() {
        None | Some(Yaml::Value(Scalar::Null)) => return Ok(Vec::new()),
        Some(Yaml::Mapping(map)) => map,
        Some(_) => {
            return Err(
                "its frontmatter is not a list of keys and values".into()
            );
        }
    };
    Ok(map
        .into_iter()
        .filter_map(|(key, value)| {
            let Yaml::Value(Scalar::String(key)) = key else {
                return None;
            };
            let (kind, text) = match &value {
                Yaml::Value(Scalar::Null) => ("null", Value::Null),
                Yaml::Value(Scalar::String(text)) => {
                    ("string", json!(text.to_string()))
                }
                Yaml::Value(Scalar::Integer(number)) => {
                    ("integer", json!(number.to_string()))
                }
                // `1.0` stays `1.0`, which `Display` would make `1`.
                Yaml::Value(Scalar::FloatingPoint(number)) => {
                    ("float", json!(format!("{:?}", number.0)))
                }
                Yaml::Value(Scalar::Boolean(flag)) => {
                    ("boolean", json!(flag.to_string()))
                }
                _ => ("other", Value::Null),
            };
            Some(json!({ "key": key.to_string(), "kind": kind, "text": text }))
        })
        .collect())
}

/// Maximum directory reads performed by a single `files_decode_path` lookup.
const MAX_DECODE_DIRS: usize = 256;

/// Encodes a path or component the way Claude Code names project folders:
/// every character other than an ASCII letter or digit becomes `-`.
fn encode_claude_path(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

/// Decodes a Claude Code encoded project folder name (e.g.
/// `-home-alice-Code--tmp-app`) to the existing directory under one of
/// `bases` (typically `$HOME` and declared roots), using longest-first DFS
/// without exposing arbitrary directory listings.
async fn decode_claude_path(
    encoded: &str,
    bases: &[PathBuf],
) -> Option<PathBuf> {
    if encoded.is_empty() {
        return None;
    }
    let mut ordered: Vec<&PathBuf> = bases.iter().collect();
    ordered.sort_by(|a, b| {
        b.as_os_str()
            .len()
            .cmp(&a.as_os_str().len())
            .then_with(|| a.cmp(b))
    });
    let mut dirs_read = 0usize;
    for base in ordered {
        let base_str = base.to_str()?;
        let base_enc = encode_claude_path(base_str);
        let Some(initial_rest) = encoded.strip_prefix(&base_enc) else {
            continue;
        };
        if !initial_rest.is_empty() && !initial_rest.starts_with('-') {
            continue;
        }
        let mut stack: Vec<(PathBuf, &str)> =
            vec![(base.clone(), initial_rest)];
        while let Some((dir, rest)) = stack.pop() {
            if rest.is_empty() {
                return Some(dir);
            }
            let Some(after_slash) = rest.strip_prefix('-') else {
                continue;
            };
            if dirs_read >= MAX_DECODE_DIRS {
                return None;
            }
            dirs_read += 1;
            let Ok(mut entries) = tokio::fs::read_dir(&dir).await else {
                continue;
            };
            let mut fits: Vec<(String, usize, PathBuf)> = Vec::new();
            let mut seen = 0usize;
            while let Ok(Some(entry)) = entries.next_entry().await {
                if seen >= MAX_LIST_ENTRIES {
                    break;
                }
                seen += 1;
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let enc = encode_claude_path(&name);
                let Some(tail) = after_slash.strip_prefix(&enc) else {
                    continue;
                };
                if !tail.is_empty() && !tail.starts_with('-') {
                    continue;
                }
                let entry_path = entry.path();
                let is_dir =
                    match tokio::fs::symlink_metadata(&entry_path).await {
                        Ok(sym) if sym.file_type().is_symlink() => {
                            match tokio::fs::canonicalize(&entry_path).await {
                                Ok(canon) if canon.starts_with(base) => {
                                    tokio::fs::metadata(&canon)
                                        .await
                                        .is_ok_and(|m| m.is_dir())
                                }
                                _ => false,
                            }
                        }
                        Ok(meta) => meta.is_dir(),
                        Err(_) => false,
                    };
                if is_dir {
                    fits.push((name, enc.len(), entry_path));
                }
            }
            // Longest match first (`heiko-agent` before `heiko`), then by name.
            fits.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            for (_, len, path) in fits.into_iter().rev() {
                stack.push((path, &after_slash[len..]));
            }
        }
    }
    None
}

#[cfg(all(test, unix))]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[tokio::test]
    async fn files_list_does_not_leak_outside_symlink_metadata() {
        let dir = tempfile::tempdir().unwrap();
        let inside = dir.path().join("inside");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&inside).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(inside.join("local.txt"), b"hello").unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret-content-123456")
            .unwrap();
        symlink(inside.join("local.txt"), inside.join("in_link")).unwrap();
        symlink(outside.join("secret.txt"), inside.join("out_link")).unwrap();
        symlink(&outside, inside.join("out_dir_link")).unwrap();

        let roots = vec![std::fs::canonicalize(&inside).unwrap()];
        let listed = list(".", &inside, &roots).await.unwrap();
        let arr = listed.as_array().unwrap();
        let by_name = |name: &str| {
            arr.iter()
                .find(|v| v["name"].as_str() == Some(name))
                .unwrap()
        };
        assert_eq!(by_name("in_link")["size"], json!(5));
        assert_eq!(by_name("out_link")["size"], json!(0));
        assert_eq!(by_name("out_link")["dir"], json!(false));
        assert_eq!(by_name("out_dir_link")["dir"], json!(false));
        assert_eq!(by_name("out_dir_link")["size"], json!(0));
    }

    #[hegel::test(test_cases = 100)]
    fn detect_and_dimensions_never_panic_on_arbitrary_or_truncated_headers(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let prefix = tc.draw(gs::sampled_from(vec![
            Vec::new(),
            b"\x89PNG\r\n\x1a\n".to_vec(),
            b"\xff\xd8\xff\xe0".to_vec(),
            b"GIF89a".to_vec(),
            b"RIFF\x00\x00\x00\x00WEBP".to_vec(),
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>".to_vec(),
        ]));
        let tail = tc.draw(gs::vecs(gs::integers::<u8>()).max_size(64));
        let mut bytes = prefix;
        bytes.extend(tail);
        if let Some(mime) = detect(&bytes) {
            let dims = dimensions(&bytes, mime);
            if mime == "image/svg+xml" {
                assert_eq!(dims, None);
            }
        }
    }

    #[hegel::test(test_cases = 80)]
    fn writable_refuses_traversal_and_paths_outside_declared_writes(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("notes")).unwrap();
        let files = Files::new(&["repository/notes".to_owned()], None, None)
            .writing(&["repository/notes".to_owned()])
            .with_repository(Some(repo.clone()));

        let bad_input = tc.draw(gs::sampled_from(vec![
            format!("{}/../escape.md", repo.join("notes").display()),
            format!("{}/outside.md", dir.path().display()),
            repo.join("notes").display().to_string(),
            "/etc/passwd".to_owned(),
            "relative/escape.md".to_owned(),
        ]));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            assert!(
                files.writable(&bad_input).await.is_err(),
                "writable must refuse {bad_input:?}"
            );
        });
    }

    #[hegel::test(test_cases = 60)]
    fn decode_claude_path_recovers_encoded_dirs_and_blocks_outside_symlinks(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        symlink(&outside, home.join("escape-link")).unwrap();

        let segs = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "Code",
                "_tmp",
                "home.nix",
                "you-need-a-bean",
                "tau-agent",
                "tau",
            ]))
            .min_size(1)
            .max_size(3),
        );
        let mut target = home.clone();
        for seg in &segs {
            target = target.join(seg);
        }
        std::fs::create_dir_all(&target).unwrap();

        let canon_home = std::fs::canonicalize(&home).unwrap();
        let canon_target = std::fs::canonicalize(&target).unwrap();
        let encoded = encode_claude_path(&canon_target.display().to_string());
        let escaped_encoded = encode_claude_path(
            &canon_home.join("escape-link").display().to_string(),
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            assert_eq!(
                decode_claude_path(&encoded, std::slice::from_ref(&canon_home))
                    .await,
                Some(canon_target)
            );
            assert_eq!(
                decode_claude_path(&escaped_encoded, &[canon_home]).await,
                None,
                "symlink escaping base must never be decoded"
            );
        });
    }
}
