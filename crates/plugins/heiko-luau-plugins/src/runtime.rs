//! Reading a plugin's folder, loading it, and calling its hooks, each in
//! a fresh codemode VM with codemode's limits.
//!
//! Every call is a short script: it requires the `heiko` module and the
//! plugin, builds `ctx` from what the host sends, calls the hook, and
//! returns the hook's answer with the state it left. The plugin's files
//! are codemode modules: `heiko`, `plugin`, and one per file beside its entry
//! under `src/`.
//!
//! Agent workspaces supply their parsed modules directly. They share
//! the compiler and test runner without loading a plugin declaration.

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use heiko_ai::message::Usage;
use heiko_decide::Decider;
use heiko_luau::Definition;
pub use heiko_luau::{ToolCall, ToolReply};
pub use heiko_ui_plugin::luau::{
    MANIFEST,
    Manifest,
    PLUGIN,
    Root,
    long_string,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::{
    Declaration,
    HEIKO_CLIENT_TEST_MODULE,
    HEIKO_MODULE,
    HEIKO_TEST_HEGEL_MODULE,
    HEIKO_TEST_MODULE,
    place::Site,
};

/// A folder's modules, by name: what its scripts run against.
pub type Modules = BTreeMap<String, Definition>;

/// What a plugin's folder holds, or an agent's: a package (ADR 0051).
#[derive(Debug, Clone, Default)]
pub struct Files {
    /// How its entry is required.
    pub root: Root,
    /// Its `heiko.toml`.
    pub manifest: Manifest,
    /// Its entry.
    pub source: String,
    /// The opted-in client entry. Its source is never installed as a host module.
    pub client: Option<ClientSource>,
    /// Literal provider contract source, separate from executable modules.
    pub contract: Option<String>,
    /// `src/<name>.luau`, each file beside the entry, by name.
    pub libs: BTreeMap<String, String>,
    /// `tests/<name>.luau`, by name.
    pub tests: BTreeMap<String, String>,
    pub readme: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ClientSource {
    pub source: String,
    pub has_host: bool,
}

impl Files {
    /// Reads a plain folder of `*.luau` test files (with no `heiko.toml`, e.g.
    /// `tests/ui/`) as a synthetic test suite. Returns `Ok(None)` if the
    /// folder has no `.luau` files directly inside it.
    pub fn read_suite(folder: &Path) -> Result<Option<Self>, String> {
        let name = folder
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("suite")
            .to_owned();
        Self::read_suite_named(folder, &name)
    }

    pub(crate) fn read_suite_named(
        folder: &Path,
        name: &str,
    ) -> Result<Option<Self>, String> {
        let entries = std::fs::read_dir(folder).map_err(|error| {
            format!("cannot read {}: {error}", folder.display())
        })?;
        let mut tests = BTreeMap::new();
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("luau")
                && path.is_file()
            {
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or_default()
                    .to_owned();
                let source =
                    std::fs::read_to_string(&path).map_err(|error| {
                        format!("cannot read {}: {error}", path.display())
                    })?;
                tests.insert(format!("{name}/{stem}"), source);
            }
        }
        if tests.is_empty() {
            return Ok(None);
        }
        let mut libs = BTreeMap::new();
        let helpers_dir = folder.join("helpers");
        if helpers_dir.is_dir() {
            let helper_entries =
                std::fs::read_dir(&helpers_dir).map_err(|error| {
                    format!("cannot read {}: {error}", helpers_dir.display())
                })?;
            for entry in helper_entries {
                let entry = entry.map_err(|error| error.to_string())?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("luau")
                    && path.is_file()
                {
                    let stem = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_owned();
                    let source =
                        std::fs::read_to_string(&path).map_err(|error| {
                            format!("cannot read {}: {error}", path.display())
                        })?;
                    libs.insert(stem, source);
                }
            }
        }
        let mut files = Self::named(name.rsplit('/').next().unwrap_or(name));
        files.source = "return {}".to_owned();
        files.libs = libs;
        files.tests = tests;
        Ok(Some(files))
    }

    /// A package named `name` that says nothing else: what a test builds
    /// by hand, in place of a folder and its `heiko.toml`.
    pub fn named(name: &str) -> Self {
        Self {
            manifest: Manifest {
                name: name.to_owned(),
                version: "0.1.0".to_owned(),
                ..Manifest::default()
            },
            ..Self::default()
        }
    }

    /// Its entry's path in the folder.
    pub fn entry(&self) -> &str {
        self.manifest.entry_for(self.root)
    }

    /// Serializes this package back into `(relative_path, bytes)` entries for
    /// writing into a repository (e.g. forking a built-in, ADR 0066).
    pub fn to_paths(&self) -> Vec<(String, Vec<u8>)> {
        let mut paths =
            vec![(MANIFEST.to_owned(), self.manifest.to_toml().into_bytes())];
        if self.client.as_ref().is_none_or(|client| client.has_host) {
            paths.push((
                self.entry().to_owned(),
                self.source.as_bytes().to_vec(),
            ));
        }
        if let (Some(client), Some(manifest)) =
            (&self.client, &self.manifest.client)
        {
            paths.push((
                manifest.entry.clone(),
                client.source.as_bytes().to_vec(),
            ));
        }
        if let (Some(path), Some(contract)) =
            (&self.manifest.contract, &self.contract)
        {
            paths.push((path.clone(), contract.as_bytes().to_vec()));
        }
        for (stem, body) in &self.libs {
            paths.push((
                format!("{}{stem}.luau", self.root.libs),
                body.as_bytes().to_vec(),
            ));
        }
        for (stem, body) in &self.tests {
            paths
                .push((format!("tests/{stem}.luau"), body.as_bytes().to_vec()));
        }
        if let Some(readme) = &self.readme {
            paths.push(("README.md".to_owned(), readme.as_bytes().to_vec()));
        }
        paths.sort_by(|a, b| a.0.cmp(&b.0));
        paths
    }

    /// Reads a folder as a `root`. It reads what [`Self::from_paths`] would
    /// be given, so the two agree. It blocks: call it from `spawn_blocking`.
    pub fn read(dir: &Path, root: Root) -> Result<Self, String> {
        let mut paths = Vec::new();
        for name in [MANIFEST, "README.md"] {
            if let Ok(bytes) = std::fs::read(dir.join(name)) {
                paths.push((name.to_owned(), bytes));
            }
        }
        fn walk(
            dir: &Path,
            prefix: &str,
            paths: &mut Vec<(String, Vec<u8>)>,
        ) -> Result<(), String> {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return Ok(());
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = entry.file_name().to_str().map(str::to_owned)
                else {
                    continue;
                };
                let inner = format!("{prefix}/{name}");
                if path.is_dir() {
                    walk(&path, &inner, paths)?;
                } else if name.ends_with(".luau") {
                    let bytes = std::fs::read(&path).map_err(|error| {
                        format!("{}: {error}", path.display())
                    })?;
                    paths.push((inner, bytes));
                }
            }
            Ok(())
        }
        if paths.iter().all(|(path, _)| path != MANIFEST) {
            return Err(format!("{}: it has no {MANIFEST}", dir.display()));
        }
        walk(&dir.join("src"), "src", &mut paths)?;
        walk(&dir.join("tests"), "tests", &mut paths)?;
        Self::from_paths(&paths, root)
    }

    /// A package from its files at a commit or in a folder, by their paths
    /// in it (`heiko.toml`, `src/x.luau`): what heiko reads of it. `fixtures/`
    /// and anything else is not read.
    pub fn from_paths(
        paths: &[(String, Vec<u8>)],
        root: Root,
    ) -> Result<Self, String> {
        let text = |path: &str, bytes: &[u8]| {
            String::from_utf8(bytes.to_vec())
                .map_err(|_| format!("{path} is not UTF-8"))
        };
        let Some((_, manifest)) =
            paths.iter().find(|(path, _)| path == MANIFEST)
        else {
            return Err(format!("the folder has no {MANIFEST}"));
        };
        let manifest = Manifest::parse(&text(MANIFEST, manifest)?)?;
        let roles = crate::source_roles::SourceRoles::classify(
            &manifest,
            root,
            paths.iter().map(|(path, _)| path.as_str()),
        )?;
        let mut files = Self {
            root,
            ..Self::default()
        };
        for (path, bytes) in paths {
            let luau = |sub: &str| {
                path.strip_prefix(sub)
                    .and_then(|rest| rest.strip_suffix(".luau"))
            };
            if roles.host == Some(path.as_str()) {
                files.source = text(path, bytes)?;
            } else if roles.client == Some(path.as_str()) {
                files.client = Some(ClientSource {
                    source: text(path, bytes)?,
                    has_host: roles.host.is_some(),
                });
            } else if roles.contract == Some(path.as_str()) {
                files.contract = Some(text(path, bytes)?);
            } else if path == "README.md" {
                files.readme = Some(text(path, bytes)?);
            } else if let Some(stem) = luau("src/") {
                if stem.contains('/') {
                    return Err(format!(
                        "{path}: modules sit beside the entry, in `src/`"
                    ));
                }
                files.libs.insert(stem.to_owned(), text(path, bytes)?);
            } else if let Some(stem) = luau("tests/") {
                if stem.contains('/') {
                    return Err(format!(
                        "{path}: tests sit directly in `tests/`"
                    ));
                }
                files.tests.insert(stem.to_owned(), text(path, bytes)?);
            }
        }
        files.manifest = manifest;
        Ok(files)
    }

    /// The digest of what heiko reads of the folder: what names a version.
    pub fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        // Each part after its length, so no text runs on into the next.
        let mut add = |path: &str, text: &str| {
            for part in [path, text] {
                hasher.update((part.len() as u64).to_le_bytes());
                hasher.update(part.as_bytes());
            }
        };
        let manifest = &self.manifest;
        add(
            MANIFEST,
            &format!(
                "{}\n{}\n{}\n{}",
                manifest.name,
                manifest.version,
                manifest.description,
                self.entry()
            ),
        );
        if self.client.as_ref().is_none_or(|client| client.has_host) {
            add(self.entry(), &self.source);
        }
        if let (Some(client), Some(manifest)) = (&self.client, &manifest.client)
        {
            add("[client]", &u32::from(manifest.api).to_string());
            add(&manifest.entry, &client.source);
        }
        if let (Some(path), Some(contract)) =
            (&manifest.contract, &self.contract)
        {
            add(path, contract);
        }
        for (name, text) in &self.libs {
            add(&format!("{}{name}.luau", self.root.libs), text);
        }
        for (name, text) in &self.tests {
            add(&format!("tests/{name}.luau"), text);
        }
        if let Some(readme) = &self.readme {
            add("README.md", readme);
        }
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// The codemode modules the folder makes: `heiko`, each file beside its
    /// entry under `src/` (which may require `heiko` and each other, but not
    /// in a cycle), and its entry, `plugin` or `agent` (which may require
    /// them all).
    pub fn modules(&self) -> Result<Modules, String> {
        let std = std_parts()?;
        self.build_modules(&std)
    }

    /// Async counterpart to [`Self::modules`], loading `heiko-std` parts
    /// through tokio's files.
    pub async fn modules_async(&self) -> Result<Modules, String> {
        let std = std_parts_async().await?;
        self.build_modules(&std)
    }

    fn build_modules(
        &self,
        std_sources: &[(String, String)],
    ) -> Result<Modules, String> {
        if let Some(client) = &self.client
            && !client.has_host
        {
            return Err("client activation is not supported yet".to_owned());
        }
        let libs = &self.libs;
        let lib_path = |name: &str| format!("{}{name}.luau", self.root.libs);
        let entry = self.entry().to_owned();
        let (file, module) = (entry.as_str(), self.root.module);
        let actor = Definition::new(
            "heiko_actor".into(),
            crate::HEIKO_ACTOR_MODULE.into(),
            json!({}),
            BTreeMap::new(),
        )?;
        let pure = Definition::new(
            "heiko_pure".into(),
            crate::HEIKO_PURE_MODULE.into(),
            json!({}),
            BTreeMap::new(),
        )?;
        // The standard part, which `heiko` installs into itself too.
        let std = std_sources
            .iter()
            .map(|(name, source)| {
                Definition::new(
                    name.clone(),
                    source.clone(),
                    json!({}),
                    BTreeMap::new(),
                )
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut heiko_deps = BTreeMap::from([
            (actor.name().to_owned(), actor.version().to_owned()),
            (pure.name().to_owned(), pure.version().to_owned()),
        ]);
        for part in &std {
            heiko_deps
                .insert(part.name().to_owned(), part.version().to_owned());
        }
        let heiko = Definition::new(
            "heiko".into(),
            HEIKO_MODULE.into(),
            json!({}),
            heiko_deps,
        )?;
        let mut modules = BTreeMap::new();
        let mut plugin_deps =
            BTreeMap::from([("heiko".to_owned(), heiko.version().to_owned())]);
        for name in libs.keys() {
            // `heiko`, and every part of it, are heiko's own.
            if name == "heiko" || name.starts_with("heiko_") || name == module {
                return Err(format!("{}: `{name}` is taken", lib_path(name)));
            }
        }
        // Each lib once the libs it requires are: their versions pin it.
        let mut versions: BTreeMap<String, String> = BTreeMap::new();
        while versions.len() < libs.len() {
            let ready = libs.iter().find(|(name, source)| {
                !versions.contains_key(*name)
                    && required(source, libs)
                        .iter()
                        .all(|dep| versions.contains_key(dep))
            });
            let Some((name, source)) = ready else {
                let left: Vec<String> = libs
                    .keys()
                    .filter(|name| !versions.contains_key(*name))
                    .map(|name| lib_path(name))
                    .collect();
                return Err(format!(
                    "{} require each other: one of them cannot",
                    left.join(", ")
                ));
            };
            let mut deps = BTreeMap::from([(
                "heiko".to_owned(),
                heiko.version().to_owned(),
            )]);
            for dep in required(source, libs) {
                deps.insert(dep.clone(), versions[&dep].clone());
            }
            let lib =
                Definition::new(name.clone(), source.clone(), json!({}), deps)
                    .map_err(|error| format!("{}: {error}", lib_path(name)))?;
            versions.insert(name.clone(), lib.version().to_owned());
            plugin_deps.insert(name.clone(), lib.version().to_owned());
            modules.insert(name.clone(), lib.in_package(self.root));
        }
        let root = Definition::new(
            module.into(),
            self.source.clone(),
            json!({}),
            plugin_deps,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        modules.insert(module.into(), root.in_package(self.root));
        // The test harness, which only tests load.
        let harness_hegel = Definition::new(
            "heiko_test_hegel".into(),
            HEIKO_TEST_HEGEL_MODULE.into(),
            json!({}),
            BTreeMap::new(),
        )?;
        let client_test = Definition::new(
            "heiko_client_test".into(),
            HEIKO_CLIENT_TEST_MODULE.into(),
            json!({}),
            BTreeMap::new(),
        )?;
        let harness = Definition::new(
            "heiko_test".into(),
            HEIKO_TEST_MODULE.into(),
            json!({}),
            BTreeMap::from([
                ("heiko".to_owned(), heiko.version().to_owned()),
                (
                    "heiko_client_test".to_owned(),
                    client_test.version().to_owned(),
                ),
                (
                    "heiko_test_hegel".to_owned(),
                    harness_hegel.version().to_owned(),
                ),
            ]),
        )?;
        modules.insert("heiko_client_test".into(), client_test);
        modules.insert("heiko_test_hegel".into(), harness_hegel);
        modules.insert("heiko_test".into(), harness);
        modules.insert("heiko".into(), heiko);
        modules.insert("heiko_actor".into(), actor);
        modules.insert("heiko_pure".into(), pure);
        for part in std {
            modules.insert(part.name().to_owned(), part);
        }
        Ok(modules)
    }
}

type CachedStdParts =
    (Vec<Option<std::time::SystemTime>>, Arc<[(String, String)]>);

static STD_PARTS_CACHE: std::sync::Mutex<Option<CachedStdParts>> =
    std::sync::Mutex::new(None);

/// The standard part of `heiko` (ADR 0058): each part's module name and
/// its source, read from heiko's packages folder and cached by file
/// modification time so hot-reloading edits to `heiko-std` takes effect
/// without restarting.
pub fn std_parts() -> Result<Arc<[(String, String)]>, String> {
    let dir = crate::packages::find()?.join(crate::STD).join("src");
    let paths: Vec<(&str, std::path::PathBuf)> = crate::STD_PARTS
        .iter()
        .map(|part| (*part, dir.join(format!("{part}.luau"))))
        .collect();
    let stamps: Vec<Option<std::time::SystemTime>> = paths
        .iter()
        .map(|(_, path)| {
            std::fs::metadata(path)
                .ok()
                .and_then(|meta| meta.modified().ok())
        })
        .collect();
    {
        let cache = STD_PARTS_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_stamps, cached_parts)) = cache.as_ref()
            && *cached_stamps == stamps
        {
            return Ok(Arc::clone(cached_parts));
        }
    }
    let loaded: Vec<(String, String)> = paths
        .iter()
        .map(|(part, path)| {
            std::fs::read_to_string(path)
                .map(|source| (format!("heiko_{part}"), source))
                .map_err(|error| format!("{}: {error}", path.display()))
        })
        .collect::<Result<_, _>>()?;
    let arc: Arc<[(String, String)]> = Arc::from(loaded);
    *STD_PARTS_CACHE.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((stamps, Arc::clone(&arc)));
    Ok(arc)
}

/// Async counterpart to [`std_parts`], offloading the package lookup and
/// file reads onto a blocking thread so async plugin loading never blocks
/// a worker.
pub async fn std_parts_async() -> Result<Arc<[(String, String)]>, String> {
    tokio::task::spawn_blocking(std_parts)
        .await
        .map_err(|error| error.to_string())?
}

/// The `libs` that `source` requires, by name: a call of `require` on a
/// string, with or without its parentheses, outside comments and strings.
fn required(source: &str, libs: &BTreeMap<String, String>) -> Vec<String> {
    let names = requires(source);
    libs.keys()
        .filter(|name| names.contains(name.as_str()))
        .cloned()
        .collect()
}

/// Each name `source` calls `require` on as a string: `require("x")`,
/// `require 'x'`, `require [[x]]`, spaced or not, including inside `{...}`
/// backtick interpolations. Comments and string bodies are skipped whole, so a
/// require in one is none.
fn requires(source: &str) -> std::collections::BTreeSet<String> {
    heiko_luau::lex::requires(source)
}

/// A hook of a plugin, as the host calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hook {
    /// A tool's handler, with its arguments as input.
    Tool(String),
    /// A tool's step (ADR 0064), with `{ call, result }` as input.
    Step(String),
    /// As the run starts, with `{ input, context, instructions }`.
    Start,
    BeforeTool,
    /// Before each turn's request, with `{ model, effort, turn, messages }`.
    BeforeRequest,
    /// After a call, with `{ id, name, args, ok, text, truncated }`.
    AfterToolResult,
    /// Offered the context, with `{ trigger, turn, tokens, window,
    /// messages }` ([`crate::rewrite::summary`]).
    RewriteContext,
    /// A rewrite replaced the context, with `{ plugin, before, after,
    /// drops_conversation }`.
    Rewritten,
    BeforeStop,
    TurnEnd,
    /// One of the run's events it names in `events`, as
    /// `{ kind, turn, ... }`.
    OnEvent,
    /// One of heiko's notices, for `heiko.notify`, with `{ title, body }`.
    Notify,
    /// Composes a pull request draft, for `heiko.pr-draft`.
    PrDraft,
    /// One of the forge's hooks, for `heiko.forge`, by name.
    Forge(String),
    /// One of its jobs, by name.
    Job(crate::JobName),
    /// What it keeps of a workspace (`owner_data`), with nothing as input.
    OwnerData,
    /// What it keeps of the whole app (`app`, ADR 0050 gap K), with
    /// nothing as input.
    App,
    /// The page its `nav` opens, with what `app` kept as input.
    AppPage,
    /// Its commands, `commands.list` of what `app` kept.
    ListCommands,
    /// Its step of first-run setup, of what `app` kept (gap E).
    AppSetup,
    /// Its section of the Models screen, of what `app` kept.
    AppModels,
    /// One of its pages of a workspace, by name, with the page's params.
    Page(String),
    /// heiko started, with the runs it found cut off as `{ runs }`.
    Recover,
    /// A run of the workspace started (ADR 0075), with `{ run, issue?,
    /// parent?, text, repo }`: it answers the id of the run's issue.
    RunStarted,
    /// A host-addressed request for the local tracker.
    ReceiveWork,
    /// Resolve one issue under the tracker's store transaction.
    WorkIssue,
    /// A session published one change to its tracker.
    RunPublished,
    RunEnd,
    View,
    /// Its settings page, with the settings shown as input (ADR 0029).
    SettingsView,
    /// A button's action, with its arguments as input.
    Action(String),
}

impl Hook {
    /// Where it is in the plugin's table, as its actor finds it (ADR
    /// 0056).
    pub fn path(&self) -> Vec<String> {
        let keys: &[&str] = match self {
            Self::Tool(name) => {
                return vec!["tools".into(), name.clone(), "call".into()];
            }
            Self::Step(name) => {
                return vec!["tools".into(), name.clone(), "step".into()];
            }
            Self::Forge(name) => return vec!["forge".into(), name.clone()],
            Self::Job(name) => {
                return vec!["jobs".into(), name.to_string(), "run".into()];
            }
            Self::Page(name) => return vec!["pages".into(), name.clone()],
            Self::Action(name) => return vec!["actions".into(), name.clone()],
            Self::Start => &["start"],
            Self::BeforeTool => &["before_tool"],
            Self::BeforeRequest => &["before_request"],
            Self::AfterToolResult => &["after_tool_result"],
            Self::RewriteContext => &["rewrite_context"],
            Self::Rewritten => &["rewritten"],
            Self::BeforeStop => &["before_stop"],
            Self::TurnEnd => &["turn_end"],
            Self::OnEvent => &["on_event"],
            Self::Notify => &["notify"],
            Self::PrDraft => &["pr_draft"],
            Self::OwnerData => &["owner_data"],
            Self::App => &["app"],
            Self::AppPage => &["page"],
            Self::ListCommands => &["listed", "_list"],
            Self::AppSetup => &["setup"],
            Self::AppModels => &["models"],
            Self::Recover => &["recover"],
            Self::ReceiveWork => &["receive_work"],
            Self::WorkIssue => &["work_issue"],
            Self::RunStarted => &["run_started"],
            Self::RunPublished => &["run_published"],
            Self::RunEnd => &["run_end"],
            Self::View => &["view"],
            Self::SettingsView => &["settings", "view"],
        };
        keys.iter().map(|key| (*key).to_owned()).collect()
    }

    /// Whether it draws from a frozen copy of the model, waiting on
    /// nothing, rather than taking a step.
    pub fn draws(&self) -> bool {
        matches!(self, Self::View | Self::Step(_) | Self::SettingsView)
    }

    /// How long it may run (ADR 0027).
    pub fn limit(&self) -> Duration {
        Duration::from_millis(match self {
            Self::Tool(_) | Self::Job(_) => 60_000,
            Self::Forge(_) => 30_000,
            Self::Step(_)
            | Self::View
            | Self::SettingsView
            | Self::BeforeRequest
            | Self::OnEvent => 200,
            Self::Start
            | Self::OwnerData
            | Self::App
            | Self::AppPage
            | Self::AppSetup
            | Self::AppModels
            | Self::ListCommands
            | Self::Page(_)
            | Self::PrDraft
            | Self::BeforeTool
            | Self::AfterToolResult
            | Self::Rewritten
            | Self::TurnEnd
            | Self::Action(_) => 2_000,
            Self::BeforeStop
            | Self::RunEnd
            | Self::RewriteContext
            | Self::Recover
            | Self::ReceiveWork
            | Self::WorkIssue
            | Self::RunStarted
            | Self::RunPublished
            | Self::Notify => 10_000,
        })
    }

    /// How long it may run for `declaration`: a run hook of a plugin
    /// whose `uses` names `infer` or `decide` may call them, and has a
    /// tool's time for it (ADR 0050), `rewrite_context` ten minutes;
    /// `on_event` never does.
    pub fn limit_for(&self, declaration: &Declaration) -> Duration {
        // An action may ask the decider too, through the host's.
        if matches!(self, Self::Action(_)) && declaration.uses.decide {
            return Self::Tool(String::new()).limit();
        }
        let run_hook = matches!(
            self,
            Self::Start
                | Self::BeforeTool
                | Self::BeforeRequest
                | Self::AfterToolResult
                | Self::RewriteContext
                | Self::Rewritten
                | Self::BeforeStop
                | Self::TurnEnd
                | Self::RunEnd
        );
        let uses = &declaration.uses;
        if !run_hook || !(uses.infer || uses.decide) {
            return self.limit();
        }
        // A compaction asks for many summaries, or a long one, while the
        // run waits for it as it waits for the loop's own.
        match self {
            Self::RewriteContext => REWRITE_LIMIT,
            _ => Self::Tool(String::new()).limit(),
        }
    }

    /// Whether `declaration` has this hook.
    pub fn declared_in(&self, declaration: &Declaration) -> bool {
        let tool =
            |name: &str| declaration.tools.iter().find(|t| t.name == name);
        match self {
            Self::Tool(name) => tool(name).is_some(),
            Self::Step(name) => tool(name).is_some_and(|t| t.step),
            Self::Start => declaration.hooks.start,
            Self::BeforeTool => declaration.hooks.before_tool,
            Self::BeforeRequest => declaration.hooks.before_request,
            Self::AfterToolResult => declaration.hooks.after_tool_result,
            Self::RewriteContext => declaration.hooks.rewrite_context,
            Self::Rewritten => declaration.hooks.rewritten,
            Self::BeforeStop => declaration.hooks.before_stop,
            Self::TurnEnd => declaration.hooks.turn_end,
            Self::OnEvent => declaration.hooks.on_event,
            Self::Notify => declaration.hooks.notify,
            Self::PrDraft => declaration.hooks.pr_draft,
            Self::Job(name) => {
                declaration.jobs.iter().any(|job| &job.name == name)
            }
            Self::OwnerData => declaration.hooks.owner_data,
            Self::App => declaration.hooks.app,
            Self::AppPage => declaration.hooks.page,
            Self::AppSetup => declaration.hooks.setup,
            Self::AppModels => declaration.hooks.models,
            Self::ListCommands => declaration.listed_commands,
            Self::Recover => declaration.hooks.recover,
            Self::ReceiveWork => declaration.hooks.receive_work,
            Self::WorkIssue => declaration.hooks.work_issue,
            Self::RunStarted => declaration.hooks.run_started,
            Self::RunPublished => declaration.hooks.run_published,
            Self::Page(name) => declaration.pages.contains(name),
            Self::Forge(name) => declaration
                .forge
                .as_ref()
                .is_some_and(|forge| forge.hooks.contains(name)),
            Self::RunEnd => declaration.hooks.run_end,
            Self::View => declaration.hooks.view,
            Self::SettingsView => declaration.hooks.settings_view,
            Self::Action(name) => {
                declaration.actions.contains(name)
                    || (declaration.listed_commands && name.starts_with('/'))
            }
        }
    }
}

/// Jobs with `uses.owner_stores` can address owners. Access to their
/// per-owner databases and indexes also requires `uses.store` or `uses.search`.
#[derive(Clone)]
pub struct JobRef {
    pub stores: Arc<crate::store::Stores>,
    pub searches: Option<Arc<crate::search::SearchIndexes>>,
}

impl std::fmt::Debug for JobRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRef").finish_non_exhaustive()
    }
}

/// Data a package can open in one scope.
#[derive(Clone, Debug, Default)]
pub struct Data {
    pub store: Option<Arc<crate::store::Kv>>,
    pub search: Option<Arc<crate::search::SearchIndex>>,
}

impl Data {
    async fn open(
        scope: crate::Scope,
        declaration: &Declaration,
        stores: Option<&crate::store::Stores>,
        searches: Option<&crate::search::SearchIndexes>,
    ) -> Self {
        let name = &declaration.name;
        let store = match stores.filter(|_| declaration.uses.store) {
            Some(stores) => stores
                .of(name, scope)
                .await
                .inspect_err(|why| eprintln!("{name} store in {scope}: {why}"))
                .ok(),
            None => None,
        };
        let search =
            searches
                .filter(|_| declaration.uses.search)
                .and_then(|indexes| {
                    indexes
                        .of(name, scope)
                        .inspect_err(|why| {
                            eprintln!("{name} search in {scope}: {why}")
                        })
                        .ok()
                });
        Self { store, search }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Context {
    pub site: Site,
    pub app: Data,
    pub decide: bool,
    pub now: Value,
    pub settings: Value,
    pub state: Value,
    pub secrets: Option<std::path::PathBuf>,
    pub github: Option<heiko_net::github::GithubTransport>,
}

impl Context {
    pub(crate) async fn with_data(
        mut self,
        declaration: &Declaration,
        stores: Option<&crate::store::Stores>,
        searches: Option<&crate::search::SearchIndexes>,
    ) -> Self {
        self.app =
            Data::open(crate::Scope::App, declaration, stores, searches).await;
        if let Site::Workspace { owner, data, .. } = &mut self.site {
            *data = Data::open(owner.id.into(), declaration, stores, searches)
                .await;
        }
        self
    }

    pub fn env(&self, models: Value) -> Value {
        let mut env = json!({
            "decide": self.decide,
            "now": self.now,
            "settings": self.settings,
            "models": models,
        });
        if let Site::Workspace { owner, session, .. } = &self.site {
            env["owner"] = json!(owner);
            if let Some(run) = session {
                env["run"] = json!(run);
            }
        }
        env
    }

    /// What an action reads as `env`: [`Self::env`], and `seen`, the
    /// model as the interface that sent the action had it (`state`). The
    /// model may have gone on since, other devices' actions and the run's
    /// hooks changing it; the plugin judges whether the action still holds.
    pub fn action_env(&self, models: Value) -> Value {
        let mut env = self.env(models);
        if !self.state.is_null() {
            env["seen"] = self.state.clone();
        }
        env
    }
}

/// The file the plugin `plugin`'s secrets are kept in, in heiko's
/// configuration directory `config`: apart from every agent's, and from
/// every other plugin's.
pub fn secrets_of(
    config: &std::path::Path,
    plugin: &str,
) -> std::path::PathBuf {
    config
        .join(heiko_net::secrets::AGENTS_DIR)
        .join("plugins")
        .join(format!("{plugin}.json"))
}

/// What a hook may reach beyond the VM: the tools its plugin's `uses`
/// names, the decider. A tool handler gets tools; other hooks, none.
#[async_trait]
pub trait Reach: Send + Sync {
    async fn call(&self, call: ToolCall) -> Result<ToolReply, String> {
        Err(format!("`{}` cannot be called from this hook", call.name))
    }

    /// Calls a host tool named in `uses.tools` via `heiko.cmd.tool` (ADR 0067).
    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        Err(format!("`{}` cannot be called from this hook", call.name))
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        None
    }

    fn charge(&self, _usage: &Usage) {}
}

/// Nothing to reach: for every hook but a tool's handler, and tests.
pub struct NoReach;

impl Reach for NoReach {}

/// Chat and agent commands shared by run hooks and actions. Keep the
/// tool-only repository commands in `ToolReach`, where the run is known.
pub(crate) async fn dispatch_host_command(
    call: ToolCall,
    chats: Option<&dyn heiko_ui_plugin::Conversations>,
    agents: Option<&dyn heiko_ui_plugin::agents::AgentsControl>,
    place: &crate::place::Place,
    context: &'static str,
) -> Result<ToolReply, String> {
    match call.name.as_str() {
        "chat_steer" => crate::chats::steer(chats, place, call.args).await,
        name => {
            let op =
                crate::agents_bridge::operation(name).ok_or_else(|| {
                    format!("`{name}` cannot be called {context}")
                })?;
            crate::agents_bridge::call(
                agents,
                place.actor(),
                None,
                op,
                call.args,
            )
            .await
        }
    }
    .map(ToolReply::success)
}

/// `reach`, with `ctx.files` too (ADR 0050, gap K): for the hooks past a
/// tool's call that read the folders `uses.files` names, `start` and
/// `app`.
pub struct WithFiles {
    pub reach: Arc<dyn Reach>,
    pub files: Arc<crate::files::Files>,
}

#[async_trait]
impl Reach for WithFiles {
    async fn call(&self, call: ToolCall) -> Result<ToolReply, String> {
        if crate::files::Files::handles(&call.name) {
            return self.files.call(&call.name, &call.args).await;
        }
        self.reach.call(call).await
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        self.reach.call_tool(call).await
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.reach.decide()
    }

    fn charge(&self, usage: &Usage) {
        self.reach.charge(usage);
    }
}

/// The folder of `plugin`'s package, when it is one of heiko's own: what
/// `uses.files`' `package` names. It blocks, once.
pub fn package_dir(plugin: &str) -> Option<std::path::PathBuf> {
    static FOUND: std::sync::OnceLock<
        Option<(std::path::PathBuf, Vec<String>)>,
    > = std::sync::OnceLock::new();
    let (dir, listed) = FOUND
        .get_or_init(|| {
            let dir = crate::packages::find().ok()?;
            let listed = crate::built_in::listed(&dir).ok()?;
            Some((dir, listed))
        })
        .as_ref()?;
    listed
        .iter()
        .any(|name| name == plugin)
        .then(|| dir.join(plugin))
}

/// What a hook did.
#[derive(Debug, Clone, PartialEq)]
pub struct HookOutput {
    pub value: Value,
    pub state: Value,
    pub logs: Vec<String>,
}

/// Sessions share the checked package. Settings and hook state stay local.
pub type Loaded = Arc<Package>;

/// The immutable sources, declaration and modules for a single version.
pub struct Package {
    pub files: Files,
    /// [`Files::digest`].
    pub digest: String,
    pub declaration: Arc<Declaration>,
    pub(crate) modules: Arc<Modules>,
}

impl std::fmt::Debug for Package {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Package")
            .field("digest", &self.digest)
            .field("declaration", &self.declaration)
            .finish()
    }
}

/// Builds the layout test subject from the bundled SDK without evaluating
/// a provider entry.
pub(crate) async fn layout_test_subject(
    files: Files,
) -> Result<Loaded, String> {
    let mut subject = files.clone();
    subject.client = None;
    subject.libs.clear();
    subject.source = "return {}".to_owned();
    let std = std_parts_async().await?;
    let modules = Arc::new(subject.build_modules(&std)?);
    Ok(Arc::new(Package {
        digest: files.digest(),
        declaration: Arc::new(Declaration {
            name: files.manifest.name.clone(),
            description: files.manifest.description.clone(),
            ..Declaration::default()
        }),
        files,
        modules,
    }))
}

/// Reads what `files` declare, in a fresh VM, and checks it: the
/// plugin's name is its folder's, its tools have names a model can call.
pub async fn load(folder: &str, files: Files) -> Result<Loaded, String> {
    Manifest::folder(folder)?;
    if files.manifest.name != folder {
        return Err(format!(
            "{MANIFEST}: the package is named `{}`, but its folder is `{folder}`",
            files.manifest.name
        ));
    }
    let modules = Arc::new(files.modules_async().await?);
    let entry = files.entry().to_owned();
    let script = "local heiko = require(\"heiko\")\n\
                  local p = require(\"plugin\")\n\
                  return heiko._describe(p)\n";
    let value = evaluate(
        folder,
        modules.clone(),
        script.into(),
        Duration::from_secs(2),
        CancellationToken::new(),
    )
    .await?;
    let mut declaration: Declaration = serde_json::from_value(value)
        .map_err(|error| format!("{entry}: {error}"))?;
    declaration.name.clone_from(&files.manifest.name);
    declaration
        .description
        .clone_from(&files.manifest.description);
    if declaration.accent.is_none() {
        declaration.accent = files.manifest.accent;
    }
    // A nav's label is its name unless it says.
    let app = declaration
        .nav
        .as_mut()
        .map(|n| (&mut n.label, n.page.as_deref()));
    let owner = declaration
        .owner_nav
        .as_mut()
        .map(|n| (&mut n.label, Some(n.page.as_str())));
    for (label, page) in [app, owner].into_iter().flatten() {
        if label.is_empty() {
            label.clone_from(&declaration.name);
        }
        if let Some(page) = page
            && !declaration.pages.iter().any(|p| p == page)
        {
            return Err(format!(
                "{entry}: sidebar opens undeclared page `{page}`"
            ));
        }
    }
    for slot in &declaration.fills {
        let missing = match slot.as_str() {
            s if s == heiko_ui_plugin::pr_draft::PR_DRAFT.name() => {
                (!declaration.hooks.pr_draft).then_some("a `pr_draft` hook")
            }
            s if s == heiko_ui_plugin::forge::FORGE.name() => {
                match &declaration.forge {
                    None => Some("a `forge` table"),
                    Some(forge)
                        if forge.id.is_github()
                            && (folder != crate::names::GITHUB
                                || !forge
                                    .host
                                    .eq_ignore_ascii_case("github.com")) =>
                    {
                        return Err(format!(
                            "{entry}: the github forge ID belongs to heiko-github on github.com"
                        ));
                    }
                    Some(forge)
                        if [&forge.name, &forge.host]
                            .iter()
                            .any(|field| field.is_empty()) =>
                    {
                        Some("its `forge` table's `name` and `host`")
                    }
                    Some(forge)
                        if !declaration.uses.secrets.contains(&forge.token) =>
                    {
                        Some("its `token` named in `uses.secrets`")
                    }
                    Some(_) => None,
                }
            }
            s if s == heiko_ui_plugin::notify::NOTIFY.name() => {
                (!declaration.hooks.notify).then_some("a `notify` hook")
            }
            _ => {
                return Err(format!(
                    "{entry}: `fills` names `{slot}`; a plugin may fill {}",
                    crate::SLOTS.join(", ")
                ));
            }
        };
        if let Some(missing) = missing {
            return Err(format!(
                "{entry}: it fills `{slot}`, which needs {missing}"
            ));
        }
    }
    if declaration.uses.github
        && declaration
            .uses
            .network
            .iter()
            .any(|host| host.eq_ignore_ascii_case("api.github.com"))
    {
        return Err(format!(
            "{entry}: `uses.github` already reaches `api.github.com`; \
             remove it from `uses.network`"
        ));
    }
    if let Some(folder) = declaration
        .uses
        .files
        .iter()
        .find(|folder| crate::has_dot_segment(folder))
    {
        return Err(format!(
            "{entry}: `uses.files` names `{folder}`; a folder is named \
             without `.` or `..`"
        ));
    }
    if let Some(unknown) = declaration
        .events
        .iter()
        .find(|event| !crate::EVENTS.contains(&event.as_str()))
    {
        return Err(format!(
            "{entry}: `events` names `{unknown}`, which is not one of {}",
            crate::EVENTS.join(", ")
        ));
    }
    for tool in &declaration.tools {
        let valid = tool
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
            && tool
                .name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && tool.name.len() <= 64;
        if !valid {
            return Err(format!(
                "{entry}: `{}` is not a tool name: letters, digits and \
                 `_`, starting with a letter",
                tool.name
            ));
        }
    }
    Ok(Arc::new(Package {
        digest: files.digest(),
        files,
        declaration: Arc::new(declaration),
        modules,
    }))
}

/// A non-session hook owns its actor and its logs together. Only a
/// successful invocation can hand the VM back to a recurring job.
pub(crate) struct HookVm {
    digest: String,
    pub(crate) mailbox: crate::mailbox::Mailbox,
    pub(crate) logs: Arc<crate::mailbox::KeepLogs>,
}

impl Package {
    pub(crate) async fn actor(
        &self,
        model: Value,
    ) -> Result<crate::actor::Actor, String> {
        let modules = self.modules.clone();
        let module = self.files.root.module;
        let name = self.declaration.name.clone();
        tokio::task::spawn_blocking(move || {
            crate::actor::Actor::new(&modules, module, &model)
                .map(|actor| actor.named(&name))
        })
        .await
        .map_err(|error| format!("the plugin's VM stopped: {error}"))?
    }

    pub(crate) async fn instance(&self, seed: Value) -> Result<HookVm, String> {
        let actor = self
            .actor(if seed.is_null() { json!({}) } else { seed })
            .await?;
        let logs = Arc::new(crate::mailbox::KeepLogs::default());
        Ok(HookVm {
            digest: self.digest.clone(),
            mailbox: crate::mailbox::Mailbox::new(actor, logs.clone()),
            logs,
        })
    }

    /// Calls `hook` with `input` and `context`, reaching only what
    /// `reach` gives and the plugin's `uses` allows. A hook the plugin
    /// does not have answers `null` and leaves the state.
    pub async fn call(
        &self,
        hook: &Hook,
        input: Value,
        context: &Context,
        reach: Arc<dyn Reach>,
        cancel: CancellationToken,
    ) -> Result<HookOutput, String> {
        self.call_reusing(hook, input, context, reach, cancel, &mut None)
            .await
    }

    pub(crate) async fn call_reusing(
        &self,
        hook: &Hook,
        input: Value,
        context: &Context,
        reach: Arc<dyn Reach>,
        cancel: CancellationToken,
        cached: &mut Option<HookVm>,
    ) -> Result<HookOutput, String> {
        let unchanged = |value| HookOutput {
            value,
            state: context.state.clone(),
            logs: Vec::new(),
        };
        if !hook.declared_in(&self.declaration) {
            return Ok(unchanged(Value::Null));
        }
        let vm = match cached.take().filter(|vm| vm.digest == self.digest) {
            Some(vm) => vm,
            None => self.instance(context.state.clone()).await?,
        };
        let mailbox = &vm.mailbox;
        let env = match hook {
            Hook::Action(_) => context.action_env(plan_models()),
            _ => context.env(plan_models()),
        };
        let limit = hook.limit_for(&self.declaration);
        if hook.draws() {
            let input = (!matches!(hook, Hook::View)).then_some(&input);
            return mailbox
                .draw(&hook.path(), input, &env, limit)
                .await
                .map(unchanged);
        }
        let executor = Executor::new(self, context, reach);
        let done = mailbox
            .call_kept(hook.path(), input, env, &executor, limit, &cancel, None)
            .await
            .map_err(|error| error.to_string())?;
        let logs = vm.logs.take();
        *cached = Some(vm);
        Ok(HookOutput {
            value: done.value,
            state: done.model,
            logs,
        })
    }
}

/// The models of the person's plan, newest of each family, as
/// `ctx.models` lists them: `{ id, family, tier, efforts }`.
pub fn plan_models() -> Value {
    Value::Array(
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|model| {
                let family = heiko_ai::model::family_version(&model.id)
                    .map(|(family, _)| family);
                let tier = match family {
                    Some("luna") => "fast",
                    Some("astra") => "deep",
                    _ => "balanced",
                };
                json!({
                    "id": model.id,
                    "family": family,
                    "tier": tier,
                    "efforts": model.efforts,
                })
            })
            .collect(),
    )
}

/// Converts provider-supplied [`ModelOption`]s into the `ctx.models` JSON
/// array exposed to Luau plugins (`{ id, family, tier, provider, efforts }`).
pub fn models_value(
    options: &[heiko_ui_plugin::provider::ModelOption],
) -> Value {
    Value::Array(
        options
            .iter()
            .map(|option| {
                let family = heiko_ai::model::family_version(&option.id)
                    .map(|(family, _)| family);
                json!({
                    "id": option.id,
                    "family": family,
                    "tier": option.tier.map(|t| t.as_str()),
                    "provider": (!option.provider.is_empty()).then_some(option.provider.as_str()),
                    "efforts": option.efforts,
                })
            })
            .collect(),
    )
}

/// Converts provider-supplied [`ModelOption`]s into `ctx.models`, falling back
/// to the static [`plan_models`] table when `options` is empty.
pub fn models_value_or_plan(
    options: &[heiko_ui_plugin::provider::ModelOption],
) -> Value {
    if options.is_empty() {
        plan_models()
    } else {
        models_value(options)
    }
}

/// How long `rewrite_context` may run when it reaches the model or the decider.
pub const REWRITE_LIMIT: Duration = Duration::from_secs(600);

/// How long a test file may run.
mod runner;
pub(crate) use runner::evaluate_with_inputs;
pub use runner::{
    Made,
    Progress,
    ScreenRunner,
    ScreenSession,
    Step,
    TestOptions,
    Tested,
    evaluate,
    preview_digest,
    run_all,
    run_all_with,
    run_tests,
};

mod batch;

impl Executor {
    fn declared_secret(
        &self,
        name: &str,
    ) -> Result<&heiko_ui_plugin::agents::SecretName, String> {
        self.declaration.uses.secrets.iter().find(|secret| secret.as_str()==name)
        .ok_or_else(||format!("this plugin does not use the secret `{name}`: add it to `uses.secrets`"))
    }

    /// Sends the HTTP request `args` names, when it goes to a host the
    /// plugin declares and names only the secrets it declares.
    async fn request(&self, args: &Value) -> Result<ToolReply, String> {
        use heiko_net::http;
        // `keep` is the host's, not the request's (gap H).
        let mut sent = args.clone();
        let keep_spec = sent
            .as_object_mut()
            .and_then(|fields| fields.remove("keep"))
            .unwrap_or(Value::Null);
        let args = &sent;
        let request = http::Request::parse(args)?;
        let host = request.url.host_str().unwrap_or_default();
        if !self
            .declaration
            .uses
            .network
            .iter()
            .any(|allowed| allowed == host)
        {
            return Err(format!(
                "this plugin does not reach `{host}`: add it to `uses.network`"
            ));
        }
        let names = http::secret_names(args);
        for name in &names {
            self.declared_secret(name)?;
        }
        let store = self.secrets.as_ref();
        if !names.is_empty() && store.is_none() {
            return Err("this host keeps no secrets".into());
        }
        // `keep`: a field of the answer saved as a secret, never seen
        // (ADR 0050, gap H).
        let keep = match &keep_spec {
            Value::Null => None,
            keep => {
                let secret = keep["secret"]
                    .as_str()
                    .ok_or("`keep` names its `secret`")?;
                let from = keep["from"]
                    .as_str()
                    .ok_or("`keep` names the field it is `from`")?;
                let secret = self.declared_secret(secret)?;
                Some((store.ok_or("this host keeps no secrets")?, secret, from))
            }
        };
        let mut fetched = http::fetch(
            &http::client(),
            store,
            args,
            &CancellationToken::new(),
        )
        .await?;
        let mut kept = false;
        if let Some((store, secret, from)) = keep {
            let value = fetched
                .json
                .as_mut()
                .and_then(Value::as_object_mut)
                .and_then(|fields| fields.remove(from));
            if let Some(Value::String(value)) = value.filter(|value| {
                value.as_str().is_some_and(|text| !text.is_empty())
            }) {
                store
                    .put(secret, &value, heiko_net::secrets::WriteMode::Upsert)
                    .await
                    .map_err(|error| {
                        format!("cannot keep `{secret}`: {error}")
                    })?;
                let hidden = format!("[secret {secret}]");
                fetched.body = fetched.body.replace(&value, &hidden);
                for header in fetched.headers.values_mut() {
                    *header = header.replace(&value, &hidden);
                }
                kept = true;
            }
        }
        Ok(ToolReply::success(json!({
            "status": fetched.status,
            "headers": fetched.headers,
            "body": fetched.body,
            "json": fetched.json,
            "truncated": fetched.cut,
            "kept": kept,
        })))
    }

    /// Sends one GitHub API request through the host-managed forge transport
    /// (`uses.github`, ADR 0095).
    async fn github_request(&self, args: &Value) -> Result<ToolReply, String> {
        let transport = self
            .github
            .as_ref()
            .ok_or("GitHub transport is unavailable on this host")?;
        let parsed = heiko_net::github::GithubRequest::parse(args)
            .map_err(|err| err.to_string())?;
        match transport
            .request(&self.declaration.name, &parsed, &CancellationToken::new())
            .await
        {
            Ok(response) => Ok(ToolReply::success(response.to_json())),
            Err(heiko_net::github::GithubError::RateLimited {
                retry_at,
                reason,
            }) => Ok(ToolReply::success(json!({
                "status": 429,
                "headers": {},
                "body": "",
                "json": Value::Null,
                "truncated": false,
                "cached": false,
                "rate_limited": true,
                "retry_at": retry_at,
                "error": {
                    "kind": "rate_limited",
                    "retry_at": retry_at,
                    "message": reason,
                },
                "rate_limit": {
                    "remaining": 0,
                    "reset": retry_at,
                    "poll_interval": Value::Null,
                },
            }))),
            Err(err) => Err(err.to_string()),
        }
    }

    /// Downloads and tails a GitHub Actions job log through the host-managed
    /// forge transport (`uses.github`, ADR 0095).
    async fn github_download_log(
        &self,
        args: &Value,
    ) -> Result<ToolReply, String> {
        let transport = self
            .github
            .as_ref()
            .ok_or("GitHub transport is unavailable on this host")?;
        let parsed = heiko_net::github::LogRequest::parse(args)
            .map_err(|err| err.to_string())?;
        let response = transport
            .download_log(&parsed, &CancellationToken::new())
            .await
            .map_err(|err| err.to_string())?;
        Ok(ToolReply::success(json!({
            "text": response.text,
            "total_lines": response.total_lines,
            "truncated": response.truncated,
        })))
    }
}

use crate::command_op::{CommandOp, StoreOp, TimeOp};

impl Executor {
    fn allowed_reach(&self, op: CommandOp) -> bool {
        match op {
            CommandOp::Infer => self.declaration.uses.infer,
            CommandOp::Transcript => self.declaration.uses.transcript,
            CommandOp::FilesRead
            | CommandOp::FilesWrite
            | CommandOp::BlobsWrite => !self.declaration.uses.files.is_empty(),
            CommandOp::Chat => self.declaration.uses.chats,
            CommandOp::Agents => self.declaration.uses.agents,
            CommandOp::BuiltIn => true,
            _ => false,
        }
    }

    fn denied(name: &str, op: Option<CommandOp>) -> String {
        let field = op.map_or("uses.tools", CommandOp::uses_field);
        format!("this plugin does not use `{name}`: add it to `{field}`")
    }
}

#[derive(serde::Deserialize)]
struct ToolCallArgs {
    name: String,
    #[serde(default)]
    args: Value,
}

#[derive(serde::Deserialize)]
struct DecideArgs {
    #[serde(rename = "fn", default = "default_decide_fn")]
    function: String,
    #[serde(default)]
    request: Value,
}

fn default_decide_fn() -> String {
    "ask".to_owned()
}

#[derive(serde::Deserialize)]
struct TimeLocalArgs {
    at: i64,
}

#[derive(Default, serde::Deserialize)]
struct TimeTextArgs {
    #[serde(default)]
    text: String,
}

#[derive(serde::Deserialize)]
struct SecretNameArgs {
    name: String,
}

#[derive(serde::Deserialize)]
struct StoreKeyArgs {
    key: String,
}

#[derive(serde::Deserialize)]
struct StoreGetManyArgs {
    keys: Vec<String>,
}

#[derive(serde::Deserialize)]
struct StorePutArgs {
    key: String,
    #[serde(default)]
    value: Value,
}

#[derive(Default, serde::Deserialize)]
struct StoreListArgs {
    #[serde(default)]
    prefix: String,
    #[serde(default)]
    from: Option<String>,
    #[serde(default)]
    to: Option<String>,
    #[serde(default)]
    limit: Option<u64>,
    #[serde(default)]
    reverse: bool,
}

#[derive(serde::Deserialize)]
struct StoreSearchArgs {
    #[serde(default)]
    prefix: String,
    query: String,
    #[serde(default)]
    regex: bool,
    #[serde(default)]
    limit: Option<u64>,
}

#[derive(Default, serde::Deserialize)]
struct StoreCommitArgs {
    #[serde(default)]
    expect: serde_json::Map<String, Value>,
    #[serde(default)]
    put: serde_json::Map<String, Value>,
    #[serde(default)]
    delete: Vec<Value>,
}

impl Executor {
    /// The command `op` with `args` (ADR 0056, ADR 0067): the values it
    /// answers with. The decider answers with two, its answer and what it
    /// cost; `tool_call` routes to host tools named in `uses.tools`; every
    /// other op is a built-in host command answering with one value.
    async fn command(
        &self,
        parsed: CommandOp,
        command: &crate::actor::Command,
    ) -> Result<Vec<Value>, String> {
        let op = &command.op;
        let args = &command.args;
        match parsed {
            CommandOp::Decide => return self.decide_command(args).await,
            CommandOp::ToolCall => return self.tool_call_command(args).await,
            _ => {}
        }
        let call = ToolCall {
            id: format!("plugin:{op}"),
            name: op.to_owned(),
            args: args.clone(),
        };
        let reply = self.call_tool(parsed, call).await?;
        match reply.error {
            Some(error) => Err(error),
            None => Ok(vec![reply.value]),
        }
    }

    /// `tool_call` with `{ name, args }` (ADR 0067): calls a host tool
    /// declared in `uses.tools`, isolated from built-in command ops.
    async fn tool_call_command(
        &self,
        args: &Value,
    ) -> Result<Vec<Value>, String> {
        let parsed: ToolCallArgs = serde_json::from_value(args.clone())
            .ok()
            .filter(|a: &ToolCallArgs| !a.name.is_empty())
            .ok_or("`heiko.cmd.tool` takes a non-empty tool name")?;
        if !self
            .declaration
            .uses
            .tools
            .iter()
            .any(|tool| tool == &parsed.name)
        {
            return Err(Self::denied(&parsed.name, None));
        }
        let call = ToolCall {
            id: format!("plugin:tool:{}", parsed.name),
            name: parsed.name,
            args: parsed.args,
        };
        let reply = self.reach.call_tool(call).await?;
        match reply.error {
            Some(error) => Err(error),
            None => Ok(vec![reply.value]),
        }
    }

    /// `decide` with `{ fn, request }`, `fn` one of `ask`, `predicate`, `choice`
    /// and `score`: the request shaped as the function asks, the usage
    /// charged, and the answer shaped back, with its cost.
    async fn decide_command(&self, args: &Value) -> Result<Vec<Value>, String> {
        let parsed: DecideArgs = serde_json::from_value(args.clone())
            .unwrap_or(DecideArgs {
                function: default_decide_fn(),
                request: Value::Null,
            });
        let Some(client) =
            self.reach.decide().filter(|_| self.declaration.uses.decide)
        else {
            return Err("The decider is not available in this run".into());
        };
        let (request, shape) =
            heiko_luau::decide::request(&parsed.function, &parsed.request)?;
        let response = client
            .ask(&request)
            .await
            .map_err(|error| error.to_string())?;
        let usage = response.usage();
        self.reach.charge(&usage);
        let answer = heiko_luau::decide::answer(&shape, &response)
            .map_err(|error| error.to_string())?;
        Ok(vec![answer, json!(usage.cost.total)])
    }

    async fn call_tool(
        &self,
        op: CommandOp,
        call: ToolCall,
    ) -> Result<ToolReply, String> {
        match op {
            CommandOp::Time(TimeOp::Local) => {
                let parsed: TimeLocalArgs =
                    serde_json::from_value(call.args.clone())
                        .map_err(|_| "`at` is a number")?;
                Ok(ToolReply::success(json!(heiko_clock::local(
                    &heiko_clock::SystemClock,
                    parsed.at
                ))))
            }
            CommandOp::Time(TimeOp::Duration) => {
                let parsed: TimeTextArgs =
                    serde_json::from_value(call.args.clone())
                        .unwrap_or_default();
                Ok(ToolReply::success(json!(heiko_clock::duration(
                    &parsed.text
                ))))
            }
            CommandOp::Time(TimeOp::Parse) => {
                let parsed: TimeTextArgs =
                    serde_json::from_value(call.args.clone())
                        .unwrap_or_default();
                Ok(ToolReply::success(json!(heiko_clock::parse_local(
                    &heiko_clock::SystemClock,
                    &parsed.text
                ))))
            }
            CommandOp::Http => {
                if self.declaration.uses.network.is_empty() {
                    return Err(Self::denied(&call.name, Some(op)));
                }
                self.request(&call.args).await
            }
            CommandOp::GithubRequest => {
                if !self.declaration.uses.github {
                    return Err(Self::denied(&call.name, Some(op)));
                }
                self.github_request(&call.args).await
            }
            CommandOp::GithubDownloadLog => {
                if !self.declaration.uses.github {
                    return Err(Self::denied(&call.name, Some(op)));
                }
                self.github_download_log(&call.args).await
            }
            CommandOp::SecretHas | CommandOp::SecretForget => {
                if self.declaration.uses.network.is_empty() {
                    return Err(Self::denied(&call.name, Some(op)));
                }
                let parsed: SecretNameArgs =
                    serde_json::from_value(call.args.clone())
                        .map_err(|_| "a secret needs a name")?;
                let name = self.declared_secret(&parsed.name)?.as_str();
                let store = self
                    .secrets
                    .as_ref()
                    .ok_or("this host keeps no secrets")?;
                if op == CommandOp::SecretForget {
                    store.remove(name).await.map_err(|error| {
                        format!("cannot forget `{name}`: {error}")
                    })?;
                    return Ok(ToolReply::success(Value::Null));
                }
                let set = store
                    .read()
                    .await
                    .map_err(|error| error.to_string())?
                    .get(name)
                    .is_some_and(|value| !value.is_empty());
                Ok(ToolReply::success(json!(set)))
            }
            other => {
                if !self.allowed_reach(other) {
                    return Err(Self::denied(&call.name, Some(other)));
                }
                self.reach.call(call).await
            }
        }
    }
}

/// A script's call to a store session: `get`, `get_many`, `put`, `delete`,
/// `list`, `search` or `commit`.
async fn store_op(
    session: &mut crate::store::Session,
    op: StoreOp,
    call: &crate::actor::Command,
) -> Result<Value, String> {
    let missing =
        |field: &str| format!("`{}` needs its `{field}`, a string", call.op);
    let value = match op {
        StoreOp::Get => {
            let parsed: StoreKeyArgs =
                serde_json::from_value(call.args.clone())
                    .map_err(|_| missing("key"))?;
            session.get(&parsed.key).await?.unwrap_or(Value::Null)
        }
        StoreOp::GetMany => {
            let parsed: StoreGetManyArgs =
                serde_json::from_value(call.args.clone()).map_err(|_| {
                    format!("`{}` needs `keys`, a list of strings", call.op)
                })?;
            let found = session.get_many(&parsed.keys).await?;
            Value::Object(found.into_iter().collect())
        }
        StoreOp::Put => {
            let parsed: StorePutArgs =
                serde_json::from_value(call.args.clone())
                    .map_err(|_| missing("key"))?;
            session.try_put(&parsed.key, parsed.value)?;
            Value::Null
        }
        StoreOp::Delete => {
            let parsed: StoreKeyArgs =
                serde_json::from_value(call.args.clone())
                    .map_err(|_| missing("key"))?;
            session.delete(&parsed.key);
            Value::Null
        }
        StoreOp::List => {
            let parsed: StoreListArgs =
                serde_json::from_value(call.args.clone()).unwrap_or_default();
            let opts = crate::store::ListOpts {
                from: parsed.from.as_deref(),
                to: parsed.to.as_deref(),
                limit: parsed.limit.map(|n| n as usize),
                reverse: parsed.reverse,
            };
            Value::Array(
                session
                    .list_range(&parsed.prefix, opts)
                    .await?
                    .into_iter()
                    .map(|(key, value)| json!({ "key": key, "value": value }))
                    .collect(),
            )
        }
        StoreOp::Search => {
            let parsed: StoreSearchArgs =
                serde_json::from_value(call.args.clone())
                    .map_err(|_| missing("query"))?;
            let limit = parsed.limit.map_or(20, |n| n as usize);
            Value::Array(
                session
                    .search(&parsed.prefix, &parsed.query, parsed.regex, limit)
                    .await?
                    .into_iter()
                    .map(|(key, value, score)| match score {
                        Some(s) => {
                            json!({ "key": key, "value": value, "score": s })
                        }
                        None => json!({ "key": key, "value": value }),
                    })
                    .collect(),
            )
        }
        // Writes that go in together, only while every key it expects
        // still holds what it expects (ADR 0056): what a hook read, then
        // awaited, then decided on, is still so, or nothing is written.
        // A key it expects null is one the store does not have.
        StoreOp::Commit => {
            let parsed: StoreCommitArgs =
                serde_json::from_value(call.args.clone()).unwrap_or_default();
            for (key, value) in &parsed.expect {
                let now = session.get(key).await?.unwrap_or(Value::Null);
                if now != *value {
                    return Ok(Value::Bool(false));
                }
            }
            for (key, value) in parsed.put {
                session.try_put(&key, value)?;
            }
            for key in parsed.delete {
                if let Some(key) = key.as_str() {
                    session.delete(key);
                }
            }
            Value::Bool(true)
        }
    };
    Ok(value)
}

/// What a plugin's commands reach (ADR 0056): what its hooks reached
/// through `ctx`, now carried out by the host for one awaited command at
/// a time, or for the commands a step gave, in one turn with the store.
pub struct Executor {
    declaration: Arc<Declaration>,
    reach: Arc<dyn Reach>,
    secrets: Option<heiko_net::secrets::SecretStore>,
    github: Option<heiko_net::github::GithubTransport>,
    current: Data,
    app: Data,
    job: Option<JobRef>,
}

impl std::fmt::Debug for Executor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Executor")
            .field("plugin", &self.declaration.name)
            .finish_non_exhaustive()
    }
}

/// Maximum number of commands a single `heiko.all(...)` may fan out.
const MAX_ALL_FANOUT: usize = 64;
/// Maximum leaves (including empty batches) across a `heiko.all` tree.
const MAX_ALL_TOTAL: usize = 64;
/// Maximum nesting depth of `heiko.all(...)` commands.
const MAX_ALL_DEPTH: usize = 4;

/// Prove the shape and size of the entire call tree before scheduling
/// any leaf. A valid tree still reports individual command failures.
enum Parallel {
    One(crate::actor::Command),
    All(Vec<Self>),
}

impl Parallel {
    fn parse(
        command: crate::actor::Command,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<Self, String> {
        if command.op == "all" {
            if depth >= MAX_ALL_DEPTH {
                return Err(format!(
                    "`heiko.all` nested deeper than {MAX_ALL_DEPTH}"
                ));
            }
            let calls: Vec<crate::actor::Command> =
                serde_json::from_value(command.args).map_err(|error| {
                    format!("`heiko.all` expects a list of commands: {error}")
                })?;
            if calls.len() > MAX_ALL_FANOUT {
                return Err(format!(
                    "`heiko.all` accepts at most {MAX_ALL_FANOUT} commands (got {})",
                    calls.len()
                ));
            }
            if calls.is_empty() {
                Self::leaf(remaining)?;
            }
            calls
                .into_iter()
                .map(|call| Self::parse(call, depth + 1, remaining))
                .collect::<Result<_, _>>()
                .map(Self::All)
        } else {
            Self::leaf(remaining)?;
            Ok(Self::One(command))
        }
    }

    fn leaf(remaining: &mut usize) -> Result<(), String> {
        *remaining = remaining.checked_sub(1).ok_or_else(|| format!(
            "`heiko.all` accepts at most {MAX_ALL_TOTAL} total commands across nested calls"
        ))?;
        Ok(())
    }

    async fn run(self, host: &Executor) -> crate::actor::Answer {
        match self {
            Self::One(command) => host.execute(&[command]).await,
            Self::All(calls) => {
                let replies = futures_util::future::join_all(
                    calls.into_iter().map(|call| Box::pin(call.run(host))),
                )
                .await;
                let answers = replies.into_iter().map(|reply| match reply {
                    Ok(values) => json!({"ok":true, "values":values}),
                    Err(error) => json!({"ok":false, "error":error}),
                });
                Ok(vec![Value::Array(answers.collect())])
            }
        }
    }
}

impl Executor {
    /// What `loaded`'s commands reach in `context`, through `reach`.
    pub fn new(
        loaded: &Package,
        context: &Context,
        reach: Arc<dyn Reach>,
    ) -> Self {
        let (current, job) = match &context.site {
            Site::App => (context.app.clone(), None),
            Site::Job(job) => (context.app.clone(), Some(job.clone())),
            Site::Workspace { data, .. } => (data.clone(), None),
        };
        Self {
            declaration: loaded.declaration.clone(),
            reach,
            secrets: context
                .secrets
                .as_ref()
                .map(heiko_net::secrets::SecretStore::new),
            github: context.github.clone(),
            current,
            app: context.app.clone(),
            job,
        }
    }

    /// Carries out `command` and gives its answer.
    pub async fn run(
        &self,
        command: crate::actor::Command,
    ) -> crate::actor::Answer {
        let mut remaining = MAX_ALL_TOTAL;
        Parallel::parse(command, 0, &mut remaining)?.run(self).await
    }

    pub async fn give(
        &self,
        commands: &[crate::actor::Command],
    ) -> Result<(), String> {
        self.execute(commands).await.map(drop)
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::time::Duration;

    use hegel::generators as gs;
    use heiko_ui_plugin::{OwnerId, agents::AgentId};

    use super::*;

    struct EmptyReach;
    impl Reach for EmptyReach {}

    fn test_executor(
        stores: Arc<crate::store::Stores>,
        own: Arc<crate::store::Kv>,
    ) -> Executor {
        let mut declaration = Declaration {
            name: "p".into(),
            ..Declaration::default()
        };
        declaration.uses.store = true;
        declaration.uses.owner_stores = true;
        Executor {
            declaration: Arc::new(declaration),
            reach: Arc::new(EmptyReach),
            secrets: None,
            github: None,
            current: Data {
                store: Some(own.clone()),
                search: None,
            },
            app: Data {
                store: Some(own),
                search: None,
            },
            job: Some(JobRef {
                stores,
                searches: None,
            }),
        }
    }

    fn cmd(op: &str, args: Value) -> crate::actor::Command {
        crate::actor::Command {
            op: op.into(),
            args,
        }
    }

    #[tokio::test]
    async fn chat_reach_cannot_enumerate_or_open_undeclared_data() {
        let home = tempfile::tempdir().unwrap();
        let stores = Arc::new(crate::store::Stores::at(home.path().to_owned()));
        let own = stores.of("p", crate::Scope::App).await.unwrap();
        let mut exec = test_executor(stores.clone(), own.clone());
        Arc::make_mut(&mut exec.declaration).uses.store = false;
        for (op, field) in [
            ("owner_stores", "store"),
            ("store_get", "store"),
            ("app_store_get", "store"),
            ("owner_store_put", "store"),
            ("owner_search_query", "search"),
        ] {
            let error = exec
                .give(&[cmd(
                    op,
                    json!({"owner":heiko_ui_plugin::sample::CEO,"key":"k","value":1}),
                )])
                .await
                .unwrap_err();
            assert!(error.contains(&format!("uses.{field}")), "{op}: {error}");
        }
        Arc::make_mut(&mut exec.declaration).uses.store = true;
        let uses = &mut Arc::make_mut(&mut exec.declaration).uses;
        uses.owner_stores = false;
        uses.chats = true;
        let error = exec
            .give(&[
                cmd("store_put", json!({"key":"local","value":1})),
                cmd(
                    "owner_store_put",
                    json!({"owner":heiko_ui_plugin::sample::CEO,"key":"k","value":1}),
                ),
            ])
            .await
            .unwrap_err();
        assert!(error.contains("uses.owner_stores"), "{error}");
        assert!(stores.owners_of("p").await.is_empty());
        assert!(
            !home
                .path()
                .join(format!("p/{}.db", heiko_ui_plugin::sample::CEO))
                .exists()
        );
        assert!(own.session().await.get("local").await.unwrap().is_none());
    }

    #[tokio::test]
    async fn concurrent_ab_ba_and_same_store_batches_never_deadlock() {
        let stores = Arc::new(crate::store::Stores::memory());
        let app_kv = stores.of("p", crate::Scope::App).await.unwrap();
        let a = heiko_ui_plugin::sample::CEO;
        let b = AgentId::allocate().scope();
        let a_kv = stores.of("p", a).await.unwrap();
        let b_kv = stores.of("p", b).await.unwrap();
        let exec = Arc::new(test_executor(stores.clone(), app_kv.clone()));

        // An app job can address its own database through either command.
        // Acquire the shared handle once so the batch cannot wait on itself.
        let self_batch = vec![
            cmd("store_put", json!({ "key": "k1", "value": 1 })),
            cmd("app_store_put", json!({ "key": "k2", "value": 2 })),
        ];
        tokio::time::timeout(Duration::from_secs(2), exec.give(&self_batch))
            .await
            .expect("self-store batch must not deadlock")
            .unwrap();
        let all_app = app_kv.everything().await.unwrap();
        assert_eq!(all_app.get("k1"), Some(&json!(1)));
        assert_eq!(all_app.get("k2"), Some(&json!(2)));

        for invalid in [".app", "review", "personal ", "../personal", ""] {
            let rejected = exec
                .run(cmd(
                    "owner_store_put",
                    json!({"owner":invalid,"key":"k2","value":9}),
                ))
                .await;
            assert!(rejected.is_err(), "accepted owner {invalid:?}");
        }
        assert_eq!(
            app_kv.everything().await.unwrap().get("k2"),
            Some(&json!(2))
        );

        // AB-BA pin: opposing orders `(owner-a, owner-b)` vs `(owner-b, owner-a)`
        // run concurrently across many rounds without deadlocking.
        for round in 0..25 {
            let e1 = exec.clone();
            let e2 = exec.clone();
            let b1 = vec![
                cmd(
                    "owner_store_put",
                    json!({ "owner": a, "key": format!("a{round}"), "value": 1 }),
                ),
                cmd(
                    "owner_store_put",
                    json!({ "owner": b, "key": format!("b{round}"), "value": 1 }),
                ),
            ];
            let b2 = vec![
                cmd(
                    "owner_store_put",
                    json!({ "owner": b, "key": format!("b2_{round}"), "value": 2 }),
                ),
                cmd(
                    "owner_store_put",
                    json!({ "owner": a, "key": format!("a2_{round}"), "value": 2 }),
                ),
            ];
            let (r1, r2) =
                tokio::time::timeout(Duration::from_secs(3), async move {
                    tokio::join!(e1.give(&b1), e2.give(&b2))
                })
                .await
                .expect("AB-BA concurrent batches must not deadlock");
            r1.unwrap();
            r2.unwrap();
        }
        assert_eq!(a_kv.everything().await.unwrap().len(), 50);
        assert_eq!(b_kv.everything().await.unwrap().len(), 50);
    }

    #[hegel::test(test_cases = 60)]
    fn random_concurrent_multi_owner_batches_complete_without_deadlock(
        tc: hegel::TestCase,
    ) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let owners = [
            heiko_ui_plugin::sample::CEO,
            AgentId::allocate().scope(),
            AgentId::allocate().scope(),
        ];
        let worker_count =
            tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let mut batches = Vec::with_capacity(worker_count);
        for w in 0..worker_count {
            let ops =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
            let mut batch = Vec::with_capacity(ops);
            for step in 0..ops {
                let use_own = tc.draw(gs::booleans());
                let key = format!("w{w}_s{step}");
                if use_own {
                    batch.push(cmd(
                        "store_put",
                        json!({ "key": key, "value": step }),
                    ));
                } else {
                    let owner = owners[tc.draw(
                        gs::integers::<usize>().max_value(owners.len() - 1),
                    )];
                    batch.push(cmd(
                        "owner_store_put",
                        json!({ "owner": owner, "key": key, "value": step }),
                    ));
                }
            }
            batches.push(batch);
        }

        rt.block_on(async move {
            let stores = Arc::new(crate::store::Stores::memory());
            let own = stores.of("p", crate::Scope::App).await.unwrap();
            let exec = Arc::new(test_executor(stores.clone(), own));
            let results = tokio::time::timeout(
                Duration::from_secs(5),
                futures_util::future::join_all(batches.iter().map(|batch| {
                    let exec = exec.clone();
                    async move { exec.give(batch).await }
                })),
            )
            .await
            .expect("concurrent multi-owner batches deadlocked");
            for res in results {
                res.unwrap();
            }
        });
    }

    #[tokio::test]
    async fn invalid_parallel_batches_do_not_start_their_first_write() {
        let stores = Arc::new(crate::store::Stores::memory());
        let own = stores.of("p", crate::Scope::App).await.unwrap();
        let exec = test_executor(stores, own.clone());
        let read = json!({"op":"store_get","args":{"key":"k"}});
        let mut deep = read.clone();
        for _ in 0..MAX_ALL_DEPTH {
            deep = json!({"op":"all","args":[deep]});
        }
        let write = json!({"op":"store_put","args":{"key":"k","value":1}});
        let too_many =
            json!({"op":"all","args":vec![read.clone();MAX_ALL_TOTAL]});
        for (bad, reason) in [
            (too_many, "total commands"),
            (deep, "nested deeper"),
            (json!({"op":"all","args":[true]}), "list of commands"),
            (
                json!({"op":"all","args":vec![read;MAX_ALL_FANOUT + 1]}),
                "at most",
            ),
        ] {
            let answer = exec.run(cmd("all", json!([write, bad]))).await;
            let stored = own.everything().await.unwrap();
            assert!(
                stored.is_empty(),
                "rejected {reason} after writing {stored:?}"
            );
            assert!(answer.unwrap_err().contains(reason));
        }
    }

    #[hegel::test(test_cases = 50)]
    fn random_nested_heiko_all_trees_respect_total_budget(tc: hegel::TestCase) {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let groups =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(10));
        let per_group =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        let total_leaves = groups * per_group;

        rt.block_on(async move {
            let stores = Arc::new(crate::store::Stores::memory());
            let own = stores.of("p", crate::Scope::App).await.unwrap();
            let exec = test_executor(stores, own);
            let leaf = json!({ "op": "store_get", "args": { "key": "k" } });
            let group = json!({ "op": "all", "args": vec![leaf; per_group] });
            let nested = cmd("all", json!(vec![group; groups]));
            let answer = exec.run(nested).await;
            if total_leaves > MAX_ALL_TOTAL {
                assert!(answer.unwrap_err().contains("total commands"));
            } else {
                let reply = answer.unwrap();
                let groups_received = reply[0].as_array().unwrap();
                assert_eq!(groups_received.len(), groups);
                for group in groups_received {
                    assert_eq!(group["ok"], true);
                    let leaves = group["values"][0].as_array().unwrap();
                    assert_eq!(leaves.len(), per_group);
                    assert!(leaves.iter().all(|leaf| leaf["ok"] == true));
                }
            }
        });
    }

    /// A plugin's store in each of `owners`, as plain maps: what the
    /// real stores must hold after the same commands.
    type StoreModel = std::collections::BTreeMap<
        OwnerId,
        std::collections::BTreeMap<String, Value>,
    >;

    /// One store command a hook gives: on its own owner's store
    /// (`store_*`), or on the owner `to`'s (`owner_store_*`).
    #[derive(Debug, Clone)]
    struct StoreStep {
        /// The owner whose store it is on, when not the hook's own.
        to: Option<OwnerId>,
        op: &'static str,
        key: String,
        value: i64,
        /// For a commit: the key it expects, and the value it expects
        /// there (`None`: no such key).
        expect: Option<(String, Option<i64>)>,
    }

    impl StoreStep {
        fn command(&self) -> crate::actor::Command {
            let mut args = match self.op {
                "put" => json!({ "key": self.key, "value": self.value }),
                "delete" => json!({ "key": self.key }),
                _ => {
                    let (key, value) = self.expect.clone().unwrap();
                    json!({
                        "expect": { key: value },
                        "put": { self.key.clone(): self.value },
                        "delete": [format!("{}-gone", self.key)],
                    })
                }
            };
            let name = match &self.to {
                Some(owner) => {
                    args["owner"] = json!(owner);
                    format!("owner_store_{}", self.op)
                }
                None => format!("store_{}", self.op),
            };
            cmd(&name, args)
        }

        /// What it does to the store of the owner it is on.
        fn apply(&self, store: &mut std::collections::BTreeMap<String, Value>) {
            match self.op {
                "put" => {
                    store.insert(self.key.clone(), json!(self.value));
                }
                "delete" => {
                    store.remove(&self.key);
                }
                _ => {
                    let (key, value) = self.expect.clone().unwrap();
                    if store.get(&key).cloned() == value.map(|v| json!(v)) {
                        store.insert(self.key.clone(), json!(self.value));
                        store.remove(&format!("{}-gone", self.key));
                    }
                }
            }
        }
    }

    /// Gives each batch of `steps` through the executor of the owner it
    /// names, in order, then reads every owner's store back both ways:
    /// through its own hook's `store_list` and through another's
    /// `owner_store_list`. Each must be what the model holds for that
    /// owner, and nothing of any other.
    async fn owners_keep_their_own(
        stores: Arc<crate::store::Stores>,
        owners: &[OwnerId],
        batches: &[(usize, Vec<StoreStep>)],
    ) {
        let mut executors = Vec::new();
        for &owner in owners {
            let own = stores.of("p", owner).await.unwrap();
            executors.push(test_executor(stores.clone(), own));
        }
        let mut model: StoreModel = owners
            .iter()
            .map(|owner| (*owner, Default::default()))
            .collect();
        for (from, steps) in batches {
            let commands: Vec<_> =
                steps.iter().map(StoreStep::command).collect();
            executors[*from].give(&commands).await.unwrap();
            for step in steps {
                let on = step.to.as_ref().unwrap_or(&owners[*from]);
                step.apply(model.get_mut(on).unwrap());
            }
        }
        let listed = |answer: crate::actor::Answer| -> Value {
            answer.unwrap().remove(0)
        };
        for (at, owner) in owners.iter().enumerate() {
            let want: Vec<Value> = model[owner]
                .iter()
                .map(|(key, value)| json!({ "key": key, "value": value }))
                .collect();
            let own = listed(
                executors[at]
                    .run(cmd("store_list", json!({ "prefix": "" })))
                    .await,
            );
            assert_eq!(own, json!(want), "{owner}'s own store");
            let other = &executors[(at + 1) % executors.len()];
            let reached = listed(
                other
                    .run(cmd(
                        "owner_store_list",
                        json!({ "owner": owner, "prefix": "" }),
                    ))
                    .await,
            );
            assert_eq!(reached, json!(want), "{owner}'s store, reached");
        }
        let mut ids = owners.to_vec();
        ids.sort();
        let kept =
            listed(executors[0].run(cmd("owner_stores", json!({}))).await);
        assert_eq!(kept, json!(ids), "the owners it keeps a store in");
    }

    /// ADR 0075, the store's scope: a plugin's store for one owner
    /// never returns another owner's keys, under any order of puts,
    /// deletes and commits given through `store_*` (a hook's own
    /// owner) and `owner_store_*` (any owner, by id), alone or
    /// several in one step, on disk or in memory. The ids are the kind
    /// that could meet in a file's name, and the keys are shared.
    #[hegel::test(test_cases = 60)]
    fn an_owners_store_never_returns_another_owners_keys(tc: hegel::TestCase) {
        let count = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let owners: Vec<_> = std::iter::once(heiko_ui_plugin::sample::CEO)
            .chain((1..count).map(|_| AgentId::allocate().scope()))
            .collect();
        let keys = ["k", "a", "a/b"];
        let key = |tc: &hegel::TestCase| {
            keys[tc.draw(gs::integers::<usize>().max_value(keys.len() - 1))]
                .to_owned()
        };
        let steps_count =
            tc.draw(gs::integers::<usize>().min_value(1).max_value(12));
        let mut batches = Vec::new();
        for _ in 0..steps_count {
            let from = tc.draw(gs::integers::<usize>().max_value(count - 1));
            let size =
                tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
            let mut steps = Vec::new();
            for _ in 0..size {
                let to = tc.draw(gs::booleans()).then(|| {
                    owners
                        [tc.draw(gs::integers::<usize>().max_value(count - 1))]
                });
                let op = ["put", "delete", "commit"]
                    [tc.draw(gs::integers::<usize>().max_value(2))];
                let expect = (op == "commit").then(|| {
                    let value = tc.draw(gs::booleans()).then(|| {
                        tc.draw(gs::integers::<i64>().max_value(3).min_value(0))
                    });
                    (key(&tc), value)
                });
                steps.push(StoreStep {
                    to,
                    op,
                    key: key(&tc),
                    value: tc
                        .draw(gs::integers::<i64>().min_value(0).max_value(3)),
                    expect,
                });
            }
            batches.push((from, steps));
        }
        let on_disk = tc.draw(gs::booleans());
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        rt.block_on(async {
            let stores = Arc::new(if on_disk {
                crate::store::Stores::at(dir.path().to_owned())
            } else {
                crate::store::Stores::memory()
            });
            owners_keep_their_own(stores, &owners, &batches).await;
        });
    }

    /// Cross-owner writes and compare-and-set commands target the intended
    /// database even when three owners use the same keys.
    #[tokio::test]
    async fn personal_and_agent_stores_are_independent_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Arc::new(crate::store::Stores::at(dir.path().to_owned()));
        let owners = [
            heiko_ui_plugin::sample::CEO,
            AgentId::allocate().scope(),
            AgentId::allocate().scope(),
        ];
        let [me, one, two] = owners;
        let step = |to, op, key: &str, value, expect| StoreStep {
            to,
            op,
            key: key.to_owned(),
            value,
            expect,
        };
        let batches = vec![
            (0, vec![step(None, "put", "k", 1, None)]),
            (1, vec![step(None, "put", "k", 2, None)]),
            (0, vec![step(Some(two), "put", "k", 3, None)]),
            (
                1,
                vec![step(None, "commit", "a", 0, Some(("k".into(), Some(2))))],
            ),
            (
                0,
                vec![step(None, "commit", "a", 9, Some(("k".into(), Some(2))))],
            ),
            (2, vec![step(Some(me), "delete", "k", 0, None)]),
        ];
        owners_keep_their_own(stores.clone(), &owners, &batches).await;
        let of = |owner: OwnerId| {
            let stores = stores.clone();
            async move {
                stores
                    .of("p", owner)
                    .await
                    .unwrap()
                    .everything()
                    .await
                    .unwrap()
            }
        };
        assert!(of(me).await.is_empty());
        assert_eq!(
            of(one).await,
            BTreeMap::from([
                ("a".to_owned(), json!(0)),
                ("k".to_owned(), json!(2))
            ])
        );
        assert_eq!(of(two).await, BTreeMap::from([("k".to_owned(), json!(3))]));
        for owner in owners {
            let file = format!("{owner}.db");
            assert!(dir.path().join("p").join(&file).is_file(), "{file}");
        }
    }
}
