//! Reading a plugin's folder, loading it, and calling its hooks, each in
//! a fresh codemode VM with codemode's limits.
//!
//! Every call is a short script: it requires the `heiko` module and the
//! plugin, builds `ctx` from what the host sends, calls the hook, and
//! returns the hook's answer with the state it left. The plugin's files
//! are codemode modules: `heiko`, `plugin`, and one per file beside its entry
//! under `src/`.
//!
//! An agent's repository (ADR 0037) is a package of the same layout whose
//! [`Root`] requires its entry as `agent` (ADR 0051): [`Files`], [`evaluate`]
//! and [`run_tests`] serve both.

use std::{collections::BTreeMap, path::Path, sync::Arc, time::Duration};

use async_trait::async_trait;
use heiko_ai::message::Usage;
use heiko_codemode::result::{Failure, Item};
use heiko_decide::Decider;
use heiko_luau::{Definition, Host, Options, Request, Source, ToolEntry};
pub use heiko_luau::{ToolCall, ToolReply};
use heiko_luau_plugins::{
    HEIKO_CLIENT_TEST_MODULE,
    HEIKO_TEST_HEGEL_MODULE,
    HEIKO_TEST_MODULE,
    TestKind,
};
pub use heiko_ui_plugin::luau::{
    MANIFEST,
    Manifest,
    PLUGIN,
    Root,
    long_string,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use crate::{Declaration, HEIKO_MODULE, TestResult};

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
            paths.push((format!("src/{stem}.luau"), body.as_bytes().to_vec()));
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
            add(&format!("src/{name}.luau"), text);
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
        let graph = if let Some(client) = &self.client {
            if !client.has_host {
                return Err("client activation is not supported yet".to_owned());
            }
            Some(
                crate::client_import_graph::resolve(self)?
                    .host
                    .expect("declared host"),
            )
        } else {
            None
        };
        let reachable;
        let libs = if let Some(graph) = &graph {
            reachable = self
                .libs
                .iter()
                .filter(|(name, _)| {
                    graph.sources.contains(&format!("src/{name}.luau"))
                })
                .map(|(name, text)| (name.clone(), text.clone()))
                .collect();
            &reachable
        } else {
            &self.libs
        };
        let required_libs = |name: &str, source: &str| {
            graph.as_ref().map_or_else(
                || required(source, libs),
                |graph| {
                    graph.dependencies[&format!("src/{name}.luau")]
                        .iter()
                        .cloned()
                        .collect()
                },
            )
        };
        let entry = self.entry().to_owned();
        let (file, module) = (entry.as_str(), self.root.module);
        let actor = Definition::new(
            "heiko_actor".into(),
            heiko_luau_plugins::HEIKO_ACTOR_MODULE.into(),
            json!({}),
            BTreeMap::new(),
        )?;
        let pure = Definition::new(
            "heiko_pure".into(),
            heiko_luau_plugins::HEIKO_PURE_MODULE.into(),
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
                return Err(format!("src/{name}.luau: `{name}` is taken"));
            }
        }
        // Each lib once the libs it requires are: their versions pin it.
        let mut versions: BTreeMap<String, String> = BTreeMap::new();
        while versions.len() < libs.len() {
            let ready = libs.iter().find(|(name, source)| {
                !versions.contains_key(*name)
                    && required_libs(name, source)
                        .iter()
                        .all(|dep| versions.contains_key(dep))
            });
            let Some((name, source)) = ready else {
                let left: Vec<String> = libs
                    .keys()
                    .filter(|name| !versions.contains_key(*name))
                    .map(|name| format!("src/{name}.luau"))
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
            for dep in required_libs(name, source) {
                deps.insert(dep.clone(), versions[&dep].clone());
            }
            let lib =
                Definition::new(name.clone(), source.clone(), json!({}), deps)
                    .map_err(|error| format!("src/{name}.luau: {error}"))?;
            versions.insert(name.clone(), lib.version().to_owned());
            if graph.as_ref().is_none_or(|graph| {
                graph.dependencies[entry.as_str()].contains(name)
            }) {
                plugin_deps.insert(name.clone(), lib.version().to_owned());
            }
            modules.insert(name.clone(), lib);
        }
        let root = Definition::new(
            module.into(),
            self.source.clone(),
            json!({}),
            plugin_deps,
        )
        .map_err(|error| format!("{file}: {error}"))?;
        modules.insert(module.into(), root);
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
    let dir = heiko_luau_plugins::packages::find()?
        .join(heiko_luau_plugins::STD)
        .join("src");
    let paths: Vec<(&str, std::path::PathBuf)> = heiko_luau_plugins::STD_PARTS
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
    /// A run's title, for `heiko.title`, with `{ task, model }`.
    Title,
    /// One of heiko's notices, for `heiko.notify`, with `{ title, body }`.
    Notify,
    /// Composes a pull request draft, for `heiko.pr-draft`.
    PrDraft,
    /// Autonomous agent orchestration policy hook (`agent_policy.<op>`), for
    /// `heiko.agent-policy`.
    AgentPolicy(String),
    /// One of the forge's hooks, for `heiko.forge`, by name.
    Forge(String),
    /// One of its jobs, by name.
    Job(String),
    /// What it keeps of a project (`project_data`), with nothing as input.
    ProjectData,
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
    /// One of its pages of a project, by name, with the page's params.
    Page(String),
    /// heiko started, with the runs it found cut off as `{ runs }`.
    Recover,
    /// A run of the project started (ADR 0075), with `{ run, issue?,
    /// parent?, text, repo }`: it answers the id of the run's issue.
    RunStarted,
    /// A run of the project landed, with `{ run, repos }`.
    RunLanded,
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
            Self::AgentPolicy(name) => {
                return vec!["agent_policy".into(), name.clone()];
            }
            Self::Job(name) => {
                return vec!["jobs".into(), name.clone(), "run".into()];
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
            Self::Title => &["title"],
            Self::Notify => &["notify"],
            Self::PrDraft => &["pr_draft"],
            Self::ProjectData => &["project_data"],
            Self::App => &["app"],
            Self::AppPage => &["page"],
            Self::ListCommands => &["listed", "_list"],
            Self::AppSetup => &["setup"],
            Self::AppModels => &["models"],
            Self::Recover => &["recover"],
            Self::RunStarted => &["run_started"],
            Self::RunLanded => &["run_landed"],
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
            | Self::ProjectData
            | Self::App
            | Self::AppPage
            | Self::AppSetup
            | Self::AppModels
            | Self::ListCommands
            | Self::Page(_)
            | Self::Title
            | Self::PrDraft
            | Self::AgentPolicy(_)
            | Self::BeforeTool
            | Self::AfterToolResult
            | Self::Rewritten
            | Self::TurnEnd
            | Self::Action(_) => 2_000,
            Self::BeforeStop
            | Self::RunEnd
            | Self::RewriteContext
            | Self::Recover
            | Self::RunStarted
            | Self::RunLanded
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
            Self::Title => declaration.hooks.title,
            Self::Notify => declaration.hooks.notify,
            Self::PrDraft => declaration.hooks.pr_draft,
            Self::AgentPolicy(_) => declaration.hooks.agent_policy,
            Self::Job(name) => {
                declaration.jobs.iter().any(|job| &job.name == name)
            }
            Self::ProjectData => declaration.hooks.project_data,
            Self::App => declaration.hooks.app,
            Self::AppPage => declaration.hooks.page,
            Self::AppSetup => declaration.hooks.setup,
            Self::AppModels => declaration.hooks.models,
            Self::ListCommands => declaration.listed_commands,
            Self::Recover => declaration.hooks.recover,
            Self::RunStarted => declaration.hooks.run_started,
            Self::RunLanded => declaration.hooks.run_landed,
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

/// A plugin's store, as a hook's context names it.
#[derive(Debug, Clone)]
pub struct StoreRef(pub Arc<crate::store::Kv>);

impl PartialEq for StoreRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A plugin's full-text search index, as a hook's context names it.
#[derive(Debug, Clone)]
pub struct SearchRef(pub Arc<crate::search::SearchIndex>);

impl PartialEq for SearchRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A hook's session with its plugin's store.
type SessionRef = Arc<tokio::sync::Mutex<crate::store::Session>>;

/// What a job reaches beyond the hook's own (ADR 0050, gap D): with
/// `uses.chats`, its plugin's store and search index in every project, and the
/// host's chats to wake.
#[derive(Clone)]
pub struct JobRef {
    pub stores: Arc<crate::store::Stores>,
    pub searches: Option<Arc<crate::search::SearchIndexes>>,
    pub conversations: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
}

impl std::fmt::Debug for JobRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobRef").finish_non_exhaustive()
    }
}

impl PartialEq for JobRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.stores, &other.stores)
    }
}

/// What a hook's `ctx` holds, besides what it may reach.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Context {
    /// `{ id, kind, project, repos, model, turn }`: the project's id,
    /// and the repositories the hook has there (`{ id, name, path }`
    /// each): a run's, its home first, or all the project's outside one.
    pub run: Value,
    /// `{ id, name, repos }`, the project the hook works in with all its
    /// repositories; null in a hook with no project.
    pub project: Value,
    /// `{ unix, iso, weekday, local, offset }`.
    pub now: Value,
    pub settings: Value,
    pub state: Value,
    /// The plugin's own secret store, which its HTTP requests name
    /// secrets from ([`secrets_of`]); none where the host keeps none.
    #[serde(skip)]
    pub secrets: Option<std::path::PathBuf>,
    /// The plugin's store in the project the hook works in, when it
    /// has one and the plugin uses it (`uses.store`).
    #[serde(skip)]
    pub store: Option<StoreRef>,
    /// The plugin's store of the whole app (`store::APP`), when the plugin
    /// uses one (`uses.store`).
    #[serde(skip)]
    pub app_store: Option<StoreRef>,
    /// The plugin's full-text search index in the project the hook works in,
    /// when it has one and the plugin uses it (`uses.search`).
    #[serde(skip)]
    pub search: Option<SearchRef>,
    /// The plugin's app-wide full-text search index (`store::APP`), when the
    /// plugin uses one (`uses.search`).
    #[serde(skip)]
    pub app_search: Option<SearchRef>,
    /// What a job reaches beyond that, when the hook is a job.
    #[serde(skip)]
    pub job: Option<JobRef>,
}

impl Context {
    /// What a hook reads as `env`: the run, the project when the hook has
    /// one, the time, the person's settings and `models`.
    pub fn env(&self, models: Value) -> Value {
        let mut env = json!({
            "run": self.run,
            "now": self.now,
            "settings": self.settings,
            "models": models,
        });
        if !self.project.is_null() {
            env["project"] = self.project.clone();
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

/// Dispatches the host commands shared across `ToolReach`, `RunReach`, and
/// `ModelReach`: `chat_start`, `chat_steer`, and the `agents_*` bridge.
/// Returns `None` when `call.name` is not one of those commands.
pub(crate) async fn dispatch_host_command(
    call: &ToolCall,
    chats: Option<&dyn heiko_ui_plugin::Conversations>,
    agents: Option<&dyn heiko_ui_plugin::agents::AgentsControl>,
    place: &crate::place::Place,
    listed: Option<&crate::registry::Registry>,
) -> Option<Result<ToolReply, String>> {
    match call.name.as_str() {
        "chat_start" => Some(
            crate::chats::start(chats, place, listed, &call.args)
                .await
                .map(ToolReply::success),
        ),
        "chat_steer" => Some(
            crate::chats::steer(chats, &call.args)
                .await
                .map(ToolReply::success),
        ),
        name if crate::agents_bridge::handles(name) => Some(
            crate::agents_bridge::call(
                agents,
                place.home.as_deref(),
                name,
                &call.args,
            )
            .await
            .map(ToolReply::success),
        ),
        _ => None,
    }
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
            let dir = heiko_luau_plugins::packages::find().ok()?;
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
pub struct Outcome {
    /// Its answer; `null` when it gave none, or failed.
    pub value: Value,
    /// The state it left; the state it got when it failed.
    pub state: Value,
    /// What it wrote with `ctx.log`.
    pub logs: Vec<String>,
    /// Why it failed, if it did: its error, a time out, a cancel.
    pub error: Option<String>,
    /// Whether `error` is one the hook raised itself (`error()`, or a
    /// Lua error), rather than a time out, a cancel or its store's.
    pub raised: bool,
    pub wall: Duration,
}

/// A plugin read from its folder and checked: what it declares, and the
/// modules its hooks run from.
#[derive(Clone)]
pub struct Loaded {
    pub files: Files,
    /// [`Files::digest`].
    pub digest: String,
    pub declaration: Declaration,
    pub services: crate::client_services::Registered,
    pub(crate) modules: Arc<Modules>,
}

impl std::fmt::Debug for Loaded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Loaded")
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
    Ok(Loaded {
        digest: files.digest(),
        declaration: Declaration {
            name: files.manifest.name.clone(),
            description: files.manifest.description.clone(),
            ..Declaration::default()
        },
        files,
        services: BTreeMap::new(),
        modules,
    })
}

/// Reads what `files` declare, in a fresh VM, and checks it: the
/// plugin's name is its folder's, its tools have names a model can call.
pub async fn load(folder: &str, files: Files) -> Result<Loaded, String> {
    if files.manifest.name != folder {
        return Err(format!(
            "{MANIFEST}: the package is named `{}`, but its folder is `{folder}`",
            files.manifest.name
        ));
    }
    let contract = files
        .public_contract()
        .map_err(|error| format!("{folder}/{error}"))?;
    let modules = Arc::new(files.modules_async().await?);
    let entry = files.entry().to_owned();
    let script = "local heiko = require(\"heiko\")\n\
                  local p = require(\"plugin\")\n\
                  return heiko._describe(p)\n";
    let describe = if contract.is_some() {
        crate::client_services::DESCRIBE
    } else {
        script
    };
    let result = evaluate(
        folder,
        modules.clone(),
        describe.into(),
        Duration::from_secs(2),
        CancellationToken::new(),
    )
    .await;
    let (value, services) = if let Some(contract) = contract {
        let checked = |message| format!("{folder}/{entry}: {message}");
        let description: crate::client_services::Description =
            serde_json::from_value(result.map_err(checked)?)
                .map_err(|error| checked(error.to_string()))?;
        let services =
            description.validate(&contract.schema).map_err(checked)?;
        for (service, registered) in &services {
            for (method, module) in &registered.transaction_modules {
                if !files.libs.contains_key(module) {
                    return Err(checked(format!(
                        "services.{service}.commands.{method}: missing transaction module {module:?}"
                    )));
                }
            }
        }
        (description.declaration, services)
    } else {
        (result?, BTreeMap::new())
    };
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
    if let Some(nav) = &mut declaration.nav
        && nav.label.is_empty()
    {
        nav.label.clone_from(&declaration.name);
    }
    if let Some(nav) = &mut declaration.project_nav
        && nav.label.is_empty()
    {
        nav.label.clone_from(&declaration.name);
    }
    for slot in &declaration.fills {
        let missing = match slot.as_str() {
            s if s == heiko_ui_plugin::title::TITLE.name() => {
                (!declaration.hooks.title).then_some("a `title` hook")
            }
            s if s == heiko_ui_plugin::pr_draft::PR_DRAFT.name() => {
                (!declaration.hooks.pr_draft).then_some("a `pr_draft` hook")
            }
            s if s == heiko_ui_plugin::agent_policy::AGENT_POLICY.name() => {
                (!declaration.hooks.agent_policy)
                    .then_some("an `agent_policy` table")
            }
            s if s == heiko_ui_plugin::forge::FORGE.name() => {
                match &declaration.forge {
                    None => Some("a `forge` table"),
                    Some(forge)
                        if [
                            &forge.name,
                            &forge.id,
                            &forge.host,
                            &forge.token,
                        ]
                        .iter()
                        .any(|field| field.is_empty()) =>
                    {
                        Some(
                            "its `forge` table's `name`, `id`, `host` and `token`",
                        )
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
            s if s
                == heiko_ui_plugin::sub_agent_policy::SUB_AGENT_POLICY
                    .name() =>
            {
                declaration
                    .sub_agent_policy
                    .is_none()
                    .then_some("a `sub_agent_policy` table")
            }
            _ => {
                return Err(format!(
                    "{entry}: `fills` names `{slot}`; a plugin may fill {}",
                    heiko_luau_plugins::SLOTS.join(", ")
                ));
            }
        };
        if let Some(missing) = missing {
            return Err(format!(
                "{entry}: it fills `{slot}`, which needs {missing}"
            ));
        }
    }
    if let Some(folder) = declaration
        .uses
        .files
        .iter()
        .find(|folder| heiko_luau_plugins::has_dot_segment(folder))
    {
        return Err(format!(
            "{entry}: `uses.files` names `{folder}`; a folder is named \
             without `.` or `..`"
        ));
    }
    if let Some(nav) = &declaration.project_nav
        && !declaration.pages.contains(&nav.page)
    {
        return Err(format!(
            "{entry}: `project_nav` opens the page `{}`, which `pages` lacks",
            nav.page
        ));
    }
    if let Some(job) = declaration
        .jobs
        .iter()
        .find(|job| !crate::jobs::valid_name(&job.name))
    {
        return Err(format!(
            "{entry}: job `{}` must name a job with letters, digits, `-` or `_`",
            job.name
        ));
    }
    if let Some(job) = declaration
        .jobs
        .iter()
        .find(|job| job.every < heiko_luau_plugins::SHORTEST_EVERY)
    {
        return Err(format!(
            "{entry}: job `{}` runs `every` {} seconds; the shortest is {}",
            job.name,
            job.every,
            heiko_luau_plugins::SHORTEST_EVERY
        ));
    }
    if let Some(unknown) = declaration
        .events
        .iter()
        .find(|event| !heiko_luau_plugins::EVENTS.contains(&event.as_str()))
    {
        return Err(format!(
            "{entry}: `events` names `{unknown}`, which is not one of {}",
            heiko_luau_plugins::EVENTS.join(", ")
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
    Ok(Loaded {
        digest: files.digest(),
        files,
        declaration,
        services,
        modules,
    })
}

impl Loaded {
    /// Starts a fresh plugin actor initialized with `model`.
    pub fn actor(&self, model: &Value) -> Result<crate::actor::Actor, String> {
        crate::actor::Actor::new(&self.modules, "plugin", model)
            .map(|actor| actor.named(&self.declaration.name))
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
    ) -> Outcome {
        if !hook.declared_in(&self.declaration) {
            return Outcome {
                value: Value::Null,
                state: context.state.clone(),
                logs: Vec::new(),
                error: None,
                raised: false,
                wall: Duration::ZERO,
            };
        }
        // A hook alone (ADR 0056): an actor made from the context's state,
        // taking the hook's steps, what it awaits carried out on `reach`,
        // and what it leaves of the model given back.
        let started = std::time::Instant::now();
        let failed = |error: String| Outcome {
            value: Value::Null,
            state: context.state.clone(),
            logs: Vec::new(),
            raised: !(error.contains("it ran past its")
                || error.contains("it was cancelled")),
            error: Some(error),
            wall: started.elapsed(),
        };
        let model = match &context.state {
            Value::Null => json!({}),
            state => state.clone(),
        };
        let actor = match crate::actor::Actor::new(
            &self.modules,
            self.files.root.module,
            &model,
        ) {
            Ok(actor) => actor.named(&self.declaration.name),
            Err(error) => return failed(error),
        };
        let logs = Arc::new(crate::mailbox::KeepLogs::default());
        let mailbox = crate::mailbox::Mailbox::new(actor, logs.clone());
        self.call_on_mailbox(
            &mailbox, &logs, hook, input, context, reach, cancel,
        )
        .await
    }

    /// Calls `hook` against an existing `mailbox` and its `logs` collector so
    /// callers such as recurring tick jobs can reuse a warm VM across calls.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn call_on_mailbox(
        &self,
        mailbox: &crate::mailbox::Mailbox,
        logs: &crate::mailbox::KeepLogs,
        hook: &Hook,
        input: Value,
        context: &Context,
        reach: Arc<dyn Reach>,
        cancel: CancellationToken,
    ) -> Outcome {
        if !hook.declared_in(&self.declaration) {
            return Outcome {
                value: Value::Null,
                state: context.state.clone(),
                logs: Vec::new(),
                error: None,
                raised: false,
                wall: Duration::ZERO,
            };
        }
        let started = std::time::Instant::now();
        let failed = |error: String| Outcome {
            value: Value::Null,
            state: context.state.clone(),
            logs: Vec::new(),
            raised: !(error.contains("it ran past its")
                || error.contains("it was cancelled")),
            error: Some(error),
            wall: started.elapsed(),
        };
        let env = match hook {
            Hook::Action(_) => context.action_env(plan_models()),
            _ => context.env(plan_models()),
        };
        let limit = hook.limit_for(&self.declaration);
        if hook.draws() {
            let input = (!matches!(hook, Hook::View)).then_some(&input);
            return match mailbox.draw(&hook.path(), input, &env, limit).await {
                Ok(value) => Outcome {
                    value,
                    state: context.state.clone(),
                    logs: Vec::new(),
                    error: None,
                    raised: false,
                    wall: started.elapsed(),
                },
                Err(error) => failed(error),
            };
        }
        let executor = Executor::new(self, context, reach);
        let (ended, kept) = mailbox
            .call_kept(hook.path(), input, env, &executor, limit, &cancel, None)
            .await;
        let logs = logs.take();
        match ended {
            crate::actor::Ended::Value { value } => Outcome {
                value,
                state: match kept {
                    Some(state) => state,
                    None => match mailbox.model().await {
                        Ok(state) => state,
                        Err(error) => return failed(error),
                    },
                },
                logs,
                error: None,
                raised: false,
                wall: started.elapsed(),
            },
            crate::actor::Ended::Error { error } => Outcome {
                logs,
                ..failed(error)
            },
        }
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
const TEST_LIMIT: Duration = Duration::from_secs(10);

impl Loaded {
    /// Runs the plugin's tests, each file in a fresh VM against fake
    /// runs, reaching nothing. A file that fails outside its cases is one
    /// failed result, named after the file.
    pub async fn test(&self, cancel: CancellationToken) -> Vec<TestResult> {
        self.tested(cancel, &Progress::default()).await.results
    }

    /// [`Self::test`], with the fixtures its files made (ADR 0053),
    /// telling `progress` how it goes.
    pub async fn tested(
        &self,
        cancel: CancellationToken,
        progress: &Progress,
    ) -> Tested {
        self.tested_with(cancel, progress, &TestOptions::default())
            .await
    }

    /// [`Self::tested`], configured by `options` (`--filter`, `--seed`,
    /// `--cases`, `--reproduce`, `--timeout`).
    pub async fn tested_with(
        &self,
        cancel: CancellationToken,
        progress: &Progress,
        options: &TestOptions,
    ) -> Tested {
        run_all_with(
            &self.declaration.name,
            self.modules.clone(),
            &self.files,
            cancel,
            progress,
            options,
        )
        .await
    }
}

/// How a package's tests go as they run, for a runner to show.
#[derive(Debug, Clone, Copy)]
pub enum Step<'a> {
    /// A test began: a file's cases, named after the file, or a
    /// property, machine or loop; a property says the cases it asks for.
    Began {
        file: &'a str,
        name: &'a str,
        kind: TestKind,
        cases: Option<u64>,
    },
    /// The property `name` of `file` began a case: the cases begun, and
    /// the case its first failure was found in. Several go on at once.
    Case {
        file: &'a str,
        name: &'a str,
        ran: u64,
        failed_at: Option<u64>,
    },
    /// A test ended.
    Ended(&'a TestResult),
}

/// Where [`Step`]s go: nowhere, unless made [`Progress::to`] a runner.
#[derive(Clone, Default)]
pub struct Progress(Option<Arc<Tell>>);

/// What a runner does with a [`Step`].
type Tell = dyn Fn(Step<'_>) + Send + Sync;

impl Progress {
    pub fn to(tell: impl Fn(Step<'_>) + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(tell)))
    }

    pub fn tell(&self, step: Step<'_>) {
        if let Some(tell) = &self.0 {
            tell(step);
        }
    }

    /// Tells that `result` ended, and gives it back.
    fn ended(&self, result: TestResult) -> TestResult {
        self.tell(Step::Ended(&result));
        result
    }
}

/// What a package's tests came to: each case's and property's result,
/// a fixture that failed to be made among them, and the fixtures made.
#[derive(Debug, Clone, Default)]
pub struct Tested {
    pub results: Vec<TestResult>,
    pub fixtures: Vec<Made>,
}

/// A fixture a test file made with `t.fixture`.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// The file under `tests/` that made it, without `.luau`.
    pub file: String,
    pub name: String,
    pub value: Value,
}

/// One active headless Rune screen-test session driven by `t.screen` Luau
/// tests through the `tools.ui` bridge.
pub trait ScreenSession: Send {
    /// Handles a single synchronous `tools.ui(args)` call from Luau.
    fn call(&mut self, args: Value) -> Result<Value, String>;

    fn preview_checkpoint(
        &mut self,
    ) -> Option<heiko_ui_client::diagnostic::Inspection> {
        None
    }

    /// Builds an agent-friendly diagnostic block (screen snapshot, recent
    /// events/actions, and a saved PNG screenshot path) after a test fails.
    ///
    /// Called once per failed `t.screen` or `t.screen_property` test (after
    /// Hegel finishes shrinking), never on passing runs.
    fn failure_context(&mut self, _label: &str) -> Option<String> {
        None
    }
}

/// Identifies a diagnostic or fixture without putting its payload in a replay token.
pub fn preview_digest(value: &impl Serialize) -> String {
    Sha256::digest(serde_json::to_vec(value).expect("preview metadata is JSON"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Factory injected into [`TestOptions`] by callers that link Rune (such as
/// `heiko-plugin` and `heiko-built-in-tests`), keeping `heiko-luau-plugins-host`
/// UI-toolkit-free.
pub trait ScreenRunner: Send + Sync {
    /// Starts a fresh headless Rune session for one `t.screen` test.
    fn start(&self) -> Result<Box<dyn ScreenSession>, String>;

    /// Gives an opted-in package an isolated client fixture runner.
    fn for_client(
        &self,
        _package: Arc<crate::client_fixture::Package>,
    ) -> Option<Arc<dyn ScreenRunner>> {
        None
    }
}

/// Options controlling which tests run and how Hegel properties are configured
/// (`heiko-plugin test`).
#[derive(Clone, Default)]
pub struct TestOptions {
    /// Only run tests whose file or name contains this substring.
    pub filter: Option<String>,
    /// Exact file and test name for a scoped preview replay.
    pub exact: Option<(String, String)>,
    /// Override the deterministic per-property Hegel seed.
    pub seed: Option<u64>,
    /// Override the per-property case count (clamped to `1..=MOST_CASES`).
    pub cases: Option<u64>,
    /// Replay a Hegel reproduce blob without editing `.luau` files.
    pub reproduce: Option<String>,
    /// Override the per-property timeout (defaults to `PROPERTY_LIMIT`).
    pub timeout: Option<Duration>,
    /// Optional headless Rune runner for `t.screen` UI tests.
    pub screen_runner: Option<Arc<dyn ScreenRunner>>,
}

impl std::fmt::Debug for TestOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestOptions")
            .field("filter", &self.filter)
            .field("exact", &self.exact)
            .field("seed", &self.seed)
            .field("cases", &self.cases)
            .field("reproduce", &self.reproduce)
            .field("timeout", &self.timeout)
            .field("screen_runner", &self.screen_runner.is_some())
            .finish()
    }
}

impl TestOptions {
    /// Whether `file` or `name` matches `self.filter` (always true when no
    /// filter is set).
    pub fn matches(&self, file: &str, name: &str) -> bool {
        self.exact
            .as_ref()
            .is_none_or(|(expected_file, expected_name)| {
                expected_file == file && expected_name == name
            })
            && self.filter.as_deref().is_none_or(|filter| {
                file.contains(filter) || name.contains(filter)
            })
    }
}

/// Runs `files`' tests against `modules`, each file in a fresh VM,
/// reaching nothing; `name` names the folder. A file that fails outside
/// its cases is one failed result, named after the file.
pub async fn run_tests(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
) -> Vec<TestResult> {
    run_all(name, modules, files, cancel, &Progress::default())
        .await
        .results
}

/// [`run_tests`], with the fixtures the files made, telling `progress`
/// how it goes.
///
/// Its tests run in the [`crate::pool`], at once: each file's cases
/// first, which register what else runs, then each property and loop,
/// the costliest first. Results come in the order the files declare
/// them, as when they ran one by one, and a property's seed is its own,
/// so what they come to does not depend on the order they ran in.
pub async fn run_all(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
    progress: &Progress,
) -> Tested {
    run_all_with(
        name,
        modules,
        files,
        cancel,
        progress,
        &TestOptions::default(),
    )
    .await
}

/// [`run_all`], configured by `options` so filtered runs skip unselected
/// properties and loops and CLI overrides apply to every property.
pub async fn run_all_with(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
    progress: &Progress,
    options: &TestOptions,
) -> Tested {
    use futures_util::future::{BoxFuture, join_all};

    let Root {
        module, subject, ..
    } = files.root;
    let digest = files.digest();
    let shared = Arc::new(files.clone());
    // Each file's cases, all at once: a file runs as a function, from the
    // script's first line, so its errors keep their line numbers.
    let ran = join_all(files.tests.iter().map(|(file, source)| {
        let script = format!(
            "local __test = function() {source}\nend\n\
             require(\"heiko_test\")\n\
             require(\"heiko\").test.{subject} = require(\"{module}\")\n\
             __test()\n\
             return {{ cases = require(\"heiko\")._run_tests(), \
             properties = require(\"heiko\")._properties(), \
             fixtures = require(\"heiko\")._run_fixtures(), \
             loops = require(\"heiko\")._loops(), \
             screens = require(\"heiko\")._screens() }}\n"
        );
        let (modules, cancel, progress) =
            (modules.clone(), cancel.clone(), progress.clone());
        let (name, file) = (name.to_owned(), file.clone());
        // What every other test waits on goes first.
        async move {
            crate::pool::run(u64::MAX, move || async move {
                let whole = format!("tests/{file}.luau");
                progress.tell(Step::Began {
                    file: &file,
                    name: &whole,
                    kind: TestKind::Case,
                    cases: None,
                });
                run(
                    &name,
                    modules,
                    None,
                    script,
                    Vec::new(),
                    TEST_LIMIT,
                    cancel,
                )
                .await
            })
            .await
            .unwrap_or_else(|why| (Value::Null, Some(Failed { why })))
        }
    }))
    .await;
    // What each file came to, in order: its cases' results, then the
    // properties and loops it registered, each a job of the pool.
    enum Slot {
        Done(TestResult),
        Pending(usize),
    }
    let mut slots = Vec::new();
    let mut pending: Vec<BoxFuture<'static, TestResult>> = Vec::new();
    let mut fixtures: Vec<Made> = Vec::new();
    for ((file, source), (value, error)) in files.tests.iter().zip(ran) {
        let whole = format!("tests/{file}.luau");
        if let Some(failed) = error {
            slots.push(Slot::Done(progress.ended(TestResult {
                file: file.clone(),
                name: whole,
                passed: false,
                error: Some(failed.why),
                kind: TestKind::File,
                ..TestResult::default()
            })));
            continue;
        }
        for case in value["cases"].as_array().into_iter().flatten() {
            let case_name =
                case["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &case_name) {
                continue;
            }
            slots.push(Slot::Done(progress.ended(TestResult {
                file: file.clone(),
                name: case_name,
                passed: case["passed"] == true,
                error: case["error"].as_str().map(str::to_owned),
                millis: case["millis"].as_u64(),
                kind: TestKind::Case,
                ..TestResult::default()
            })));
        }
        for fixture in value["fixtures"].as_array().into_iter().flatten() {
            let name = fixture["name"].as_str().unwrap_or_default().to_owned();
            let error = match fixture["error"].as_str() {
                Some(error) => Some(error.to_owned()),
                None if fixtures.iter().any(|made| made.name == name) => {
                    Some(format!("the fixture {name} is made twice"))
                }
                None => None,
            };
            match error {
                Some(error) => {
                    if options.matches(file, &format!("fixture {name}")) {
                        slots.push(Slot::Done(progress.ended(TestResult {
                            file: file.clone(),
                            name: format!("fixture {name}"),
                            passed: false,
                            error: Some(error),
                            kind: TestKind::Fixture,
                            ..TestResult::default()
                        })));
                    }
                }
                None => fixtures.push(Made {
                    file: file.clone(),
                    name,
                    value: fixture["value"].clone(),
                }),
            }
        }
        for property in value["properties"].as_array().into_iter().flatten() {
            let property = Property {
                name: property["name"].as_str().unwrap_or_default().to_owned(),
                cases: property["cases"].as_u64(),
                reproduce: property["reproduce"].as_str().map(str::to_owned),
                kind: if property["machine"] == true {
                    TestKind::Machine
                } else {
                    TestKind::Property
                },
                screen: property["screen"] == true,
            };
            if !options.matches(file, &property.name) {
                continue;
            }
            // What it took the last time, or the cases it asks for, a
            // machine's each a run of steps.
            let asks = options.cases.or(property.cases).unwrap_or(CASES)
                * if property.kind == TestKind::Machine {
                    10
                } else {
                    1
                };
            let cost =
                crate::pool::took(name, file, &property.name).unwrap_or(asks);
            let source = PropertySource {
                name: name.to_owned(),
                modules: modules.clone(),
                digest: digest.clone(),
                file: file.clone(),
                script: property_script(source, module, subject),
            };
            let (cancel, progress, prop_opts) =
                (cancel.clone(), progress.clone(), options.clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let prop_file = source.file.clone();
                let prop_name = property.name.clone();
                let result = crate::pool::run(cost, move || async move {
                    run_property(
                        &source, property, &cancel, &telling, &prop_opts,
                    )
                    .await
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: prop_file,
                    name: prop_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Property,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
        for each in value["loops"].as_array().into_iter().flatten() {
            let loop_name =
                each["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &loop_name) {
                continue;
            }
            let cost = crate::pool::took(name, file, &loop_name).unwrap_or(300);
            let script = loop_script(source, module, subject);
            let (modules, shared, cancel, progress) = (
                modules.clone(),
                shared.clone(),
                cancel.clone(),
                progress.clone(),
            );
            let (name, file, spec) =
                (name.to_owned(), file.clone(), each["spec"].clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let fail_file = file.clone();
                let fail_name = loop_name.clone();
                let result = crate::pool::run(cost, move || async move {
                    telling.tell(Step::Began {
                        file: &file,
                        name: &loop_name,
                        kind: TestKind::Loop,
                        cases: None,
                    });
                    let began = std::time::Instant::now();
                    let mut result = run_loop(
                        &name, &modules, &shared, &file, &loop_name, &spec,
                        script, &cancel,
                    )
                    .await;
                    result.millis = Some(millis(began.elapsed()));
                    result
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: fail_file,
                    name: fail_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Loop,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
        for each in value["screens"].as_array().into_iter().flatten() {
            let screen_name =
                each["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &screen_name) {
                continue;
            }
            let Some(runner) = options.screen_runner.clone() else {
                slots.push(Slot::Done(
                    progress.ended(TestResult {
                        file: file.clone(),
                        name: screen_name,
                        passed: false,
                        error: Some(
                            "screen tests require a Rune harness (run via \
                         heiko-plugin test)"
                                .into(),
                        ),
                        kind: TestKind::Screen,
                        ..TestResult::default()
                    }),
                ));
                continue;
            };
            let cost =
                crate::pool::took(name, file, &screen_name).unwrap_or(200);
            let script = screen_script(source, module, subject);
            let (modules, cancel, progress) =
                (modules.clone(), cancel.clone(), progress.clone());
            let (name, file) = (name.to_owned(), file.clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let fail_file = file.clone();
                let fail_name = screen_name.clone();
                let result = crate::pool::run(cost, move || async move {
                    telling.tell(Step::Began {
                        file: &file,
                        name: &screen_name,
                        kind: TestKind::Screen,
                        cases: None,
                    });
                    let began = std::time::Instant::now();
                    let mut result = run_screen(
                        &name,
                        modules,
                        runner,
                        &file,
                        &screen_name,
                        script,
                        cancel,
                    )
                    .await;
                    result.millis = Some(millis(began.elapsed()));
                    result
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: fail_file,
                    name: fail_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Screen,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
    }
    let mut done: Vec<Option<TestResult>> =
        join_all(pending).await.into_iter().map(Some).collect();
    let results = slots
        .into_iter()
        .map(|slot| match slot {
            Slot::Done(result) => result,
            Slot::Pending(at) => done[at].take().expect("each job ends once"),
        })
        .collect();
    Tested { results, fixtures }
}

/// The cases a property runs, unless it asks for others, and the most
/// it may ask for (ADR 0049).
const CASES: u64 = 100;
const MOST_CASES: u64 = 1000;

/// How long a property may go on finding and shrinking its failures.
const PROPERTY_LIMIT: Duration = Duration::from_secs(90);

/// A property a test file registered: `t.property(name, check, opts)`.
struct Property {
    name: String,
    cases: Option<u64>,
    reproduce: Option<String>,
    /// A property, or a machine registered as one.
    kind: TestKind,
    /// Whether the property drives a headless Rune screen session.
    screen: bool,
}

/// `elapsed` in whole milliseconds.
fn millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

/// Where a property comes from: its plugin, the version's digest, and
/// the script each of its cases runs.
struct PropertySource {
    name: String,
    modules: Arc<Modules>,
    digest: String,
    file: String,
    script: String,
}

/// The script a screen test runs: the file, registering its screen tests,
/// then the check of the screen test `__screen` names.
fn screen_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._run_screen(__screen)\n"
    )
}

/// Runs one `t.screen` test against a fresh headless Rune session.
async fn run_screen(
    name: &str,
    modules: Arc<Modules>,
    runner: Arc<dyn ScreenRunner>,
    file: &str,
    screen_name: &str,
    script: String,
    cancel: CancellationToken,
) -> TestResult {
    let session = match runner.start() {
        Ok(session) => Arc::new(tokio::sync::Mutex::new(session)),
        Err(why) => {
            return TestResult {
                file: file.to_owned(),
                name: screen_name.to_owned(),
                passed: false,
                error: Some(why),
                kind: TestKind::Screen,
                ..TestResult::default()
            };
        }
    };
    let inputs = vec![("__screen".into(), json!(screen_name))];
    let (value, error) = run_with_screen(
        name,
        modules,
        None,
        Some(session.clone()),
        script,
        inputs,
        PROPERTY_LIMIT,
        cancel,
    )
    .await;
    let (passed, mut error) = match error {
        Some(failed) => (false, Some(failed.why)),
        None => (
            value["passed"] == true,
            value["error"].as_str().map(str::to_owned),
        ),
    };
    if !passed
        && let Some(context) = session
            .lock()
            .await
            .failure_context(&format!("{name}--{screen_name}"))
    {
        error =
            Some(append_failure_context(error.unwrap_or_default(), &context));
    }
    TestResult {
        file: file.to_owned(),
        name: screen_name.to_owned(),
        passed,
        error,
        kind: TestKind::Screen,
        ..TestResult::default()
    }
}

/// The script a loop's check runs: the file, registering its loops,
/// then the check of the loop `__loop` names on `__run`.
fn loop_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._check_loop(__loop, __run)\n"
    )
}

/// Runs the loop `loop_name` of `file`: its `spec` in a real agent loop,
/// then its check, in a fresh VM, on what the run came to.
#[allow(clippy::too_many_arguments, reason = "one loop of one file")]
async fn run_loop(
    name: &str,
    modules: &Arc<Modules>,
    files: &Files,
    file: &str,
    loop_name: &str,
    spec: &Value,
    script: String,
    cancel: &CancellationToken,
) -> TestResult {
    let result = |error: Option<String>| TestResult {
        file: file.to_owned(),
        name: loop_name.to_owned(),
        passed: error.is_none(),
        error,
        kind: TestKind::Loop,
        ..TestResult::default()
    };
    let ran = match crate::looping::run(files, spec).await {
        Ok(ran) => ran,
        Err(error) => {
            return result(Some(format!("the loop did not run: {error}")));
        }
    };
    let (value, failed) = run(
        name,
        modules.clone(),
        None,
        script,
        vec![
            ("__loop".to_owned(), Value::String(loop_name.to_owned())),
            ("__run".to_owned(), ran),
        ],
        TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    if let Some(failed) = failed {
        return result(Some(failed.why));
    }
    result(match value["passed"].as_bool() {
        Some(true) => None,
        _ => Some(value["error"].as_str().unwrap_or("it failed").to_owned()),
    })
}

/// The script a property runs: the file, registering its cases and
/// properties, then every case of the property `__property` names.
fn property_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._run_cases(__property)\n"
    )
}

/// The seed a property runs from: its version's, file's and name's, so
/// a version gives the same result each time heiko tries it.
fn seed(digest: &str, file: &str, name: &str) -> u64 {
    let hash = Sha256::new()
        .chain_update(digest)
        .chain_update([0])
        .chain_update(file)
        .chain_update([0])
        .chain_update(name)
        .finalize();
    u64::from_le_bytes(hash[..8].try_into().expect("eight bytes"))
}

/// Runs one property on hegel's engine, every case it offers in one VM,
/// and gives its one result: passed, or its failure shrunk, with what
/// reproduces it.
async fn run_property(
    source: &PropertySource,
    property: Property,
    cancel: &CancellationToken,
    progress: &Progress,
    options: &TestOptions,
) -> TestResult {
    use crate::hegel::{Driver, Run, Settings};
    let began = std::time::Instant::now();
    let result = |error: Option<String>| TestResult {
        file: source.file.clone(),
        name: property.name.clone(),
        passed: error.is_none(),
        error,
        kind: property.kind,
        millis: Some(millis(began.elapsed())),
        ..TestResult::default()
    };
    let limit = options.timeout.unwrap_or(PROPERTY_LIMIT);
    let settings = Settings {
        cases: options
            .cases
            .or(property.cases)
            .unwrap_or(CASES)
            .clamp(1, MOST_CASES),
        seed: options.seed.unwrap_or_else(|| {
            seed(&source.digest, &source.file, &property.name)
        }),
    };
    progress.tell(Step::Began {
        file: &source.file,
        name: &property.name,
        kind: property.kind,
        cases: Some(settings.cases),
    });
    let reproduce = options
        .reproduce
        .as_deref()
        .or(property.reproduce.as_deref());
    let run = match Run::start(&settings, reproduce) {
        Ok(run) => run,
        Err(error) => {
            return result(Some(format!("hegel could not start: {error}")));
        }
    };
    let telling = progress.clone();
    let (file, name) = (source.file.clone(), property.name.clone());
    let on_case = Box::new(move |ran, failed_at| {
        telling.tell(Step::Case {
            file: &file,
            name: &name,
            ran,
            failed_at,
        });
    });
    let screen_session = if property.screen {
        let Some(runner) = options.screen_runner.as_ref() else {
            return result(Some(
                "screen properties require a Rune harness (run via \
                 heiko-plugin test)"
                    .into(),
            ));
        };
        match runner.start() {
            Ok(session) => Some(Arc::new(tokio::sync::Mutex::new(session))),
            Err(why) => return result(Some(why)),
        }
    } else {
        None
    };
    let driver =
        Arc::new(std::sync::Mutex::new(Driver::telling(run, limit, on_case)));
    let (_, failed) = run_with_screen(
        &source.name,
        source.modules.clone(),
        Some(driver.clone()),
        screen_session.clone(),
        source.script.clone(),
        vec![(
            "__property".to_owned(),
            Value::String(property.name.clone()),
        )],
        limit + TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    let (ran, failed_at, mut failure, blob) = {
        let mut driver = driver.lock().expect("not poisoned");
        let (ran, failed_at) = driver.counts();
        let failure = driver.failure(failed.map(|failed| failed.why));
        (ran, failed_at, failure, driver.replay().map(str::to_owned))
    };
    let mut preview = None;
    if let Some(session) = screen_session.as_ref()
        && let Some(why) = failure.take()
    {
        let checkpoint = session.lock().await.preview_checkpoint();
        if let Some(checkpoint) = checkpoint {
            let selected = if let Some(token) = reproduce {
                Some((token.to_owned(), checkpoint))
            } else if let Some(token) = blob {
                replay_preview_checkpoint(
                    source,
                    &property.name,
                    options,
                    &settings,
                    &token,
                    limit,
                    cancel,
                )
                .await
                .map(|checkpoint| (token, checkpoint))
            } else {
                None
            };
            preview = selected.map(|(hegel, inspection)| {
                use heiko_ui_client::diagnostic::{Failure, Replay};
                let replay = Replay {
                    version: 1,
                    package: inspection.package.clone(),
                    package_digest: source.digest.clone(),
                    fixture_digest: inspection.fixture_digest.clone(),
                    inspection_digest: preview_digest(&inspection),
                    file: source.file.clone(),
                    test: property.name.clone(),
                    hegel,
                };
                Failure { replay, inspection }
            });
        }
        let label = format!("{}--{}", source.name, property.name);
        let mut enriched = match session.lock().await.failure_context(&label) {
            Some(context) => append_failure_context(why, &context),
            None => why,
        };
        if let Some(trace) = &preview {
            let token = serde_json::to_string(&trace.replay)
                .expect("preview replay token");
            enriched = append_failure_context(
                enriched,
                &format!("preview-reproduce: {token}"),
            );
        }
        failure = Some(enriched);
    }
    TestResult {
        cases: Some(failed_at.unwrap_or(ran)),
        shrinks: failed_at.map(|at| ran - at),
        preview,
        ..result(failure)
    }
}

async fn replay_preview_checkpoint(
    source: &PropertySource,
    property: &str,
    options: &TestOptions,
    settings: &crate::hegel::Settings,
    token: &str,
    limit: Duration,
    cancel: &CancellationToken,
) -> Option<heiko_ui_client::diagnostic::Inspection> {
    use crate::hegel::{Driver, Run};
    let session = options.screen_runner.as_ref()?.start().ok()?;
    let session = Arc::new(tokio::sync::Mutex::new(session));
    let run = Run::start(settings, Some(token)).ok()?;
    let driver = Arc::new(std::sync::Mutex::new(Driver::new(run, limit)));
    let (_, failed) = run_with_screen(
        &source.name,
        source.modules.clone(),
        Some(driver.clone()),
        Some(session.clone()),
        source.script.clone(),
        vec![("__property".to_owned(), Value::String(property.to_owned()))],
        limit + TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    driver
        .lock()
        .expect("hegel replay")
        .failure(failed.map(|failed| failed.why))?;
    session.lock().await.preview_checkpoint()
}

/// Inserts a screen `failure_context` block into `error` right before any
/// trailing `\nreproduce:` line so `screenshot:` and `reproduce:` sit
/// together at the end of the failure recap.
fn append_failure_context(error: String, context: &str) -> String {
    if context.is_empty() {
        return error;
    }
    if error.is_empty() {
        return context.to_owned();
    }
    if let Some(pos) = error.rfind("\nreproduce:") {
        let (head, tail) = error.split_at(pos);
        format!("{head}\n\n{context}{tail}")
    } else {
        format!("{error}\n\n{context}")
    }
}

/// Runs `script` against `modules`, reaching nothing, and gives back
/// the value it returned, or why it failed; `name` names the folder.
pub async fn evaluate(
    name: &str,
    modules: Arc<Modules>,
    script: String,
    limit: Duration,
    cancel: CancellationToken,
) -> Result<Value, String> {
    evaluate_with_inputs(name, modules, script, Vec::new(), limit, cancel).await
}

pub(crate) async fn evaluate_with_inputs(
    name: &str,
    modules: Arc<Modules>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let (value, error) =
        run(name, modules, None, script, inputs, limit, cancel).await;
    match error {
        Some(failed) => Err(failed.why),
        None => Ok(value),
    }
}

/// The HTTP requests a plugin may send (`uses.network`): to these hosts,
/// naming these secrets from its own store.
#[derive(Clone)]
struct Network {
    hosts: Vec<String>,
    secrets: Vec<String>,
    store: Option<heiko_net::secrets::SecretStore>,
}

/// Why a script failed.
struct Failed {
    why: String,
}

/// Minimal `heiko_luau::Host` for plugin test/property/evaluation scripts:
/// loads the plugin's modules, provides RAM-backed Tantivy search indexes for
/// `heiko.search`, and during a property/screen test exposes `hegel`/`ui`.
struct TestHost {
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    screen: Option<Arc<tokio::sync::Mutex<Box<dyn ScreenSession>>>>,
    search: Arc<crate::search::SearchIndexes>,
}

#[async_trait]
impl Host for TestHost {
    fn tools(&self) -> Vec<ToolEntry> {
        let mut entries = vec![ToolEntry {
            name: "search".into(),
            description:
                "RAM-backed Tantivy full-text search for plugin tests.".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            namespace: None,
            sequential: false,
        }];
        if self.hegel.is_some() {
            entries.push(ToolEntry {
                name: "hegel".into(),
                description: "A draw from the property case going on.".into(),
                input_schema: json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                // Not codemode's sequential lock: a property's VM is one
                // thread, and the driver has its own. Under that lock a
                // long case stalled for good (ADR 0050, "As built").
                sequential: false,
            });
        }
        if self.screen.is_some() {
            entries.push(ToolEntry {
                name: "ui".into(),
                description: "Drive a headless Rune screen test session."
                    .into(),
                input_schema: json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                sequential: false,
            });
        }
        entries
    }

    async fn module(
        &self,
        name: &str,
        version: Option<&str>,
    ) -> Result<Option<Definition>, String> {
        Ok(self
            .modules
            .get(name)
            .filter(|module| {
                version.is_none_or(|version| module.version() == version)
            })
            .cloned())
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        if call.name == "search" {
            let scope = call.args["scope"]
                .as_str()
                .ok_or("`search` test tool needs `scope`")?;
            let op = call.args["op"]
                .as_str()
                .ok_or("`search` test tool needs `op`")?;
            let args = &call.args["args"];
            let index = self.search.of("test", scope)?;
            let call_name = format!("search_{op}");
            return crate::search::dispatch_op(&index, op, args, &call_name)
                .map(ToolReply::success);
        }
        if let (Some(driver), "hegel") = (&self.hegel, call.name.as_str()) {
            return crate::hegel::call(driver, &call.args)
                .await
                .map(ToolReply::success);
        }
        if let (Some(session), "ui") = (&self.screen, call.name.as_str()) {
            let mut guard = session.lock().await;
            return guard.call(call.args).map(ToolReply::success);
        }
        Err(format!("`{}` cannot be called from this script", call.name))
    }
}

/// Runs `script` (a test file, a property, a loop), with `inputs` as its
/// globals, and gives back the table it returned, or why it failed.
async fn run(
    name: &str,
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> (Value, Option<Failed>) {
    run_with_screen(name, modules, hegel, None, script, inputs, limit, cancel)
        .await
}

#[allow(clippy::too_many_arguments, reason = "internal test runner helper")]
async fn run_with_screen(
    name: &str,
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    screen: Option<Arc<tokio::sync::Mutex<Box<dyn ScreenSession>>>>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> (Value, Option<Failed>) {
    let host = Arc::new(TestHost {
        modules,
        hegel,
        screen,
        search: Arc::new(crate::search::SearchIndexes::in_memory()),
    });
    let request = Request {
        call_id: format!("plugin:{name}"),
        source: Source {
            options: Options {
                max_output_tokens: None,
                timeout_ms: Some(limit.as_millis() as u64),
            },
            code: script,
        },
        store: Default::default(),
        cancel,
        inputs,
    };
    let outcome = heiko_luau::run(host, request).await;
    if let Some(failure) = outcome.failure {
        let why = failure_text(&failure);
        return (Value::Null, Some(Failed { why }));
    }
    let returned = outcome.items.iter().rev().find_map(|item| match item {
        Item::Json(text) => serde_json::from_str(text).ok(),
        _ => None,
    });
    match returned {
        Some(value) => (value, None),
        None => (
            Value::Null,
            Some(Failed {
                why: "the script returned nothing".into(),
            }),
        ),
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Error(error) => error.clone(),
        Failure::TimedOut { timeout_ms } => {
            format!("it ran past its {timeout_ms} ms")
        }
        Failure::Cancelled => "it was cancelled".into(),
        Failure::Sandbox(error) => {
            format!("the sandbox could not start: {error}")
        }
    }
}

/// Command dispatcher for one actor step: gates host commands against the
/// plugin's `uses` declaration and routes them to `reach`, `store`, `job`,
/// or `network`.
struct PluginHost {
    reach: Arc<dyn Reach>,
    /// The tools `uses` names.
    tools: Vec<String>,
    infer: bool,
    decide: bool,
    network: Option<Network>,
    store: Option<SessionRef>,
    app_store: Option<SessionRef>,
    search: Option<SearchRef>,
    app_search: Option<SearchRef>,
    /// Whether it reads the run's conversation (`uses.transcript`).
    transcript: bool,
    /// Whether it keeps files of what it cuts (`uses.archive`).
    archive: bool,
    /// Whether its tools read folders it declares (`uses.files`).
    files: bool,
    /// Whether it starts, steers, or wakes chats (`uses.chats`).
    chats: bool,
    /// Whether it reaches autonomous-agent control (`uses.agents`).
    agents: bool,
    job: Option<Arc<JobReaches>>,
}

impl PluginHost {
    #[allow(clippy::too_many_arguments)]
    fn from_declaration(
        declaration: &Declaration,
        secrets: Option<&std::path::Path>,
        reach: Arc<dyn Reach>,
        store: Option<SessionRef>,
        app_store: Option<SessionRef>,
        search: Option<SearchRef>,
        app_search: Option<SearchRef>,
        job: Option<Arc<JobReaches>>,
    ) -> Self {
        let uses = &declaration.uses;
        Self {
            reach,
            tools: uses.tools.clone(),
            infer: uses.infer,
            decide: uses.decide,
            network: (!uses.network.is_empty()).then(|| Network {
                hosts: uses.network.clone(),
                secrets: uses.secrets.clone(),
                store: secrets.map(heiko_net::secrets::SecretStore::new),
            }),
            store,
            app_store,
            search,
            app_search,
            transcript: uses.transcript,
            archive: uses.archive,
            files: !uses.files.is_empty(),
            chats: uses.chats,
            agents: uses.agents,
            job,
        }
    }
}

impl PluginHost {
    /// Sends the HTTP request `args` names, when it goes to a host the
    /// plugin declares and names only the secrets it declares.
    async fn request(
        &self,
        network: &Network,
        args: &Value,
    ) -> Result<ToolReply, String> {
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
        if !network.hosts.iter().any(|allowed| allowed == host) {
            return Err(format!(
                "this plugin does not reach `{host}`: add it to `uses.network`"
            ));
        }
        let names = http::secret_names(args);
        if let Some(name) =
            names.iter().find(|name| !network.secrets.contains(name))
        {
            return Err(format!(
                "this plugin does not use the secret `{name}`: add it to `uses.secrets`"
            ));
        }
        let empty;
        let store = match &network.store {
            Some(store) => store,
            None if names.is_empty() => {
                empty = heiko_net::secrets::SecretStore::new(
                    std::path::PathBuf::from("/nonexistent/heiko-secrets.json"),
                );
                &empty
            }
            None => return Err("this host keeps no secrets".into()),
        };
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
                if !network.secrets.iter().any(|name| name == secret) {
                    return Err(format!(
                        "this plugin does not use the secret `{secret}`: add it to `uses.secrets`"
                    ));
                }
                Some((secret.to_owned(), from.to_owned()))
            }
        };
        if keep.is_some() && network.store.is_none() {
            return Err("this host keeps no secrets".into());
        }
        let mut fetched = http::fetch(
            &http::client(),
            store,
            args,
            &CancellationToken::new(),
        )
        .await?;
        let mut kept = false;
        if let Some((secret, from)) = keep {
            let value = fetched
                .json
                .as_mut()
                .and_then(Value::as_object_mut)
                .and_then(|fields| fields.remove(&from));
            if let Some(Value::String(value)) = value.filter(|value| {
                value.as_str().is_some_and(|text| !text.is_empty())
            }) {
                store.set(&secret, &value).await.map_err(|error| {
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
}

impl PluginHost {
    fn allowed(&self, name: &str) -> bool {
        (self.infer && matches!(name, "infer" | "infer_turn"))
            || (self.transcript && name == "transcript")
            || (self.archive && matches!(name, "archive_path" | "archive_write"))
            || (self.files && crate::files::Files::handles(name))
            || (self.chats && matches!(name, "chat_start" | "chat_steer"))
            || (self.agents && crate::agents_bridge::handles(name))
            || matches!(name, "allow" | "ask" | "answer" | "interface")
            // Sizes only, where the hook holds the run's conversation.
            || name == "measure"
            // Only the notify slot's reach offers it (ADR 0050).
            || name == crate::desktop::NOTICE
    }
}

impl PluginHost {
    /// The command `op` with `args` (ADR 0056, ADR 0067): the values it
    /// answers with. The decider answers with two, its answer and what it
    /// cost; `tool_call` routes to host tools named in `uses.tools`; every
    /// other op is a built-in host command answering with one value.
    async fn command(
        &self,
        op: &str,
        args: &Value,
    ) -> Result<Vec<Value>, String> {
        if op == "decide" {
            return self.decide_command(args).await;
        }
        if op == "tool_call" {
            return self.tool_call_command(args).await;
        }
        let call = ToolCall {
            id: format!("plugin:{op}"),
            name: op.to_owned(),
            args: args.clone(),
        };
        let reply = self.call_tool(call).await?;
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
        let name = args["name"]
            .as_str()
            .filter(|name| !name.is_empty())
            .ok_or("`heiko.cmd.tool` takes a non-empty tool name")?;
        if !self.tools.iter().any(|tool| tool == name) {
            return Err(format!(
                "this plugin does not use `{name}`: add it to `uses.tools`"
            ));
        }
        let tool_args = args.get("args").cloned().unwrap_or(Value::Null);
        let call = ToolCall {
            id: format!("plugin:tool:{name}"),
            name: name.to_owned(),
            args: tool_args,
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
        let function = args["fn"].as_str().unwrap_or("ask");
        let Some(client) = self.reach.decide().filter(|_| self.decide) else {
            return Err("The decider is not available in this run".into());
        };
        let (request, shape) =
            heiko_luau::decide::request(function, &args["request"])?;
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

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        if let Some(store) = &self.store
            && let Some(op) = call.name.strip_prefix("store_")
        {
            return store_call(store, op, &call).await;
        }
        if let Some(app_store) = &self.app_store
            && let Some(op) = call.name.strip_prefix("app_store_")
        {
            return store_call(app_store, op, &call).await;
        }
        if let Some(search) = &self.search
            && let Some(op) = call.name.strip_prefix("search_")
        {
            return crate::search::dispatch_op(
                &search.0, op, &call.args, &call.name,
            )
            .map(ToolReply::success);
        }
        if let Some(app_search) = &self.app_search
            && let Some(op) = call.name.strip_prefix("app_search_")
        {
            return crate::search::dispatch_op(
                &app_search.0,
                op,
                &call.args,
                &call.name,
            )
            .map(ToolReply::success);
        }
        match call.name.as_str() {
            "time_local" => {
                let at = call.args["at"].as_i64().ok_or("`at` is a number")?;
                return Ok(ToolReply::success(json!(heiko_clock::local(
                    &heiko_clock::SystemClock,
                    at
                ))));
            }
            "time_duration" => {
                let text = call.args["text"].as_str().unwrap_or_default();
                return Ok(ToolReply::success(json!(heiko_clock::duration(
                    text
                ))));
            }
            "time_parse" => {
                let text = call.args["text"].as_str().unwrap_or_default();
                return Ok(ToolReply::success(json!(
                    heiko_clock::parse_local(&heiko_clock::SystemClock, text)
                )));
            }
            _ => {}
        }
        if let Some(job) = &self.job
            && (call.name.starts_with("project_store")
                || call.name.starts_with("project_search_")
                || call.name == "chat_wake")
        {
            return job.call(&call).await.map(ToolReply::success);
        }
        if let (Some(network), "http") = (&self.network, call.name.as_str()) {
            return self.request(network, &call.args).await;
        }
        if let (Some(network), "secret_has" | "secret_forget") =
            (&self.network, call.name.as_str())
        {
            let name = call.args["name"].as_str().unwrap_or_default();
            if !network.secrets.iter().any(|secret| secret == name) {
                return Err(format!(
                    "this plugin does not use the secret `{name}`: add it to `uses.secrets`"
                ));
            }
            let store =
                network.store.as_ref().ok_or("this host keeps no secrets")?;
            if call.name == "secret_forget" {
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
            return Ok(ToolReply::success(json!(set)));
        }
        if !self.allowed(&call.name) {
            // The `uses` key that grants the command, not always a tool.
            let field = match call.name.as_str() {
                "infer" | "infer_turn" => "uses.infer",
                "transcript" => "uses.transcript",
                "archive_path" | "archive_write" => "uses.archive",
                "chat_start" | "chat_steer" => "uses.chats",
                name if crate::agents_bridge::handles(name) => "uses.agents",
                "files_write" | "files_remove" | "files_rename"
                | "files_mkdir" => "uses.writes",
                name if name.starts_with("store_")
                    || name.starts_with("app_store_") =>
                {
                    "uses.store"
                }
                name if name.starts_with("search_")
                    || name.starts_with("app_search_")
                    || name.starts_with("project_search_") =>
                {
                    "uses.search"
                }
                name if crate::files::Files::handles(name) => "uses.files",
                _ => "uses.tools",
            };
            return Err(format!(
                "this plugin does not use `{}`: add it to `{field}`",
                call.name
            ));
        }
        self.reach.call(call).await
    }
}

/// A script's call to a store session: `get`, `get_many`, `put`, `delete`,
/// `list`, `search` or `commit`.
async fn store_call(
    store: &SessionRef,
    op: &str,
    call: &ToolCall,
) -> Result<ToolReply, String> {
    let mut session = store.lock().await;
    store_op(&mut session, op, call)
        .await
        .map(ToolReply::success)
}

/// `op` (`get`, `get_many`, `put`, `delete`, `list`, `search` or `commit`)
/// on a session, as `call` asks.
async fn store_op(
    session: &mut crate::store::Session,
    op: &str,
    call: &ToolCall,
) -> Result<Value, String> {
    let text = |field: &str| -> Result<String, String> {
        call.args[field].as_str().map(str::to_owned).ok_or_else(|| {
            format!("`{}` needs its `{field}`, a string", call.name)
        })
    };
    let value = match op {
        "get" => session.get(&text("key")?).await?.unwrap_or(Value::Null),
        "get_many" => {
            let keys_val = call.args["keys"].as_array().ok_or_else(|| {
                format!("`{}` needs `keys`, a list of strings", call.name)
            })?;
            let mut keys = Vec::with_capacity(keys_val.len());
            for item in keys_val {
                let k = item.as_str().ok_or_else(|| {
                    format!("`{}` needs `keys`, a list of strings", call.name)
                })?;
                keys.push(k.to_owned());
            }
            let found = session.get_many(&keys).await?;
            Value::Object(found.into_iter().collect())
        }
        "put" => {
            session.try_put(&text("key")?, call.args["value"].clone())?;
            Value::Null
        }
        "delete" => {
            session.delete(&text("key")?);
            Value::Null
        }
        "list" => {
            let prefix = call.args["prefix"].as_str().unwrap_or_default();
            let opts = crate::store::ListOpts {
                from: call.args["from"].as_str(),
                to: call.args["to"].as_str(),
                limit: call.args["limit"].as_u64().map(|n| n as usize),
                reverse: call.args["reverse"].as_bool() == Some(true),
            };
            Value::Array(
                session
                    .list_range(prefix, opts)
                    .await?
                    .into_iter()
                    .map(|(key, value)| json!({ "key": key, "value": value }))
                    .collect(),
            )
        }
        "search" => {
            let prefix = call.args["prefix"].as_str().unwrap_or_default();
            let query = text("query")?;
            let regex_mode = call.args["regex"].as_bool() == Some(true);
            let limit = call.args["limit"].as_u64().map_or(20, |n| n as usize);
            Value::Array(
                session
                    .search(prefix, &query, regex_mode, limit)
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
        "commit" => {
            let expected =
                call.args["expect"].as_object().cloned().unwrap_or_default();
            for (key, value) in &expected {
                let now = session.get(key).await?.unwrap_or(Value::Null);
                if now != *value {
                    return Ok(Value::Bool(false));
                }
            }
            for (key, value) in
                call.args["put"].as_object().into_iter().flatten()
            {
                session.try_put(key, value.clone())?;
            }
            for key in call.args["delete"].as_array().into_iter().flatten() {
                if let Some(key) = key.as_str() {
                    session.delete(key);
                }
            }
            Value::Bool(true)
        }
        other => return Err(format!("the store has no `{other}`")),
    };
    Ok(value)
}

/// A job's reach across projects: its plugin's store in each, a
/// session opened as the job first names it (or pre-acquired in canonical
/// order for multi-command batches), and the chats it wakes.
struct JobReaches {
    plugin: String,
    stores: Arc<crate::store::Stores>,
    searches: Option<Arc<crate::search::SearchIndexes>>,
    search_allowed: bool,
    conversations: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
    /// The plugin's own stores (`ctx.store` and `ctx.app_store`), if already
    /// acquired in this turn, so `project_store_*` targeting the same `Kv`
    /// shares its session instead of self-deadlocking.
    known_stores: Vec<(Arc<crate::store::Kv>, SessionRef)>,
    sessions: std::sync::Mutex<
        std::collections::BTreeMap<
            String,
            Arc<tokio::sync::OnceCell<SessionRef>>,
        >,
    >,
    touched_searches: std::sync::Mutex<Vec<Arc<crate::search::SearchIndex>>>,
}

impl JobReaches {
    async fn call(&self, call: &ToolCall) -> Result<Value, String> {
        match call.name.as_str() {
            "project_stores" => {
                return Ok(json!(self.stores.projects_of(&self.plugin).await));
            }
            "chat_wake" => {
                let conversations = self
                    .conversations
                    .as_ref()
                    .ok_or("this host wakes no chats")?;
                let text = |field: &str| {
                    call.args[field].as_str().map(str::to_owned).ok_or_else(
                        || format!("`chat_wake` needs its `{field}`, a string"),
                    )
                };
                let (run, message) = (text("run")?, text("text")?);
                // What the job wrote is kept first: the turn it starts may
                // read the same stores.
                self.commit().await?;
                let waking = conversations
                    .wake(&run, message)
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                return Ok(json!(match waking {
                    heiko_ui_plugin::Waking::Started => "started",
                    heiko_ui_plugin::Waking::Busy => "busy",
                    heiko_ui_plugin::Waking::Gone => "gone",
                }));
            }
            _ => {}
        }
        let project = call.args["project"]
            .as_str()
            .ok_or_else(|| format!("`{}` needs its `project`", call.name))?
            .to_owned();
        if let Some(op) = call.name.strip_prefix("project_search_") {
            if !self.search_allowed {
                return Err(format!(
                    "this plugin does not use `{}`: add it to `uses.search`",
                    call.name
                ));
            }
            let searches = self
                .searches
                .as_ref()
                .ok_or("this host keeps no search indexes")?;
            let index = searches.of(&self.plugin, &project)?;
            let out =
                crate::search::dispatch_op(&index, op, &call.args, &call.name)?;
            self.touched_searches
                .lock()
                .expect("not poisoned")
                .push(index);
            return Ok(out);
        }
        let op = call.name.strip_prefix("project_store_").unwrap_or_default();
        let cell = {
            let mut sessions = self.sessions.lock().expect("not poisoned");
            sessions
                .entry(project.clone())
                .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new()))
                .clone()
        };
        let session = cell
            .get_or_try_init(|| async {
                let kv = self.stores.of(&self.plugin, &project).await?;
                let session = match self
                    .known_stores
                    .iter()
                    .find(|(known_kv, _)| Arc::ptr_eq(&kv, known_kv))
                {
                    Some((_, known_session)) => known_session.clone(),
                    None => {
                        Arc::new(tokio::sync::Mutex::new(kv.session().await))
                    }
                };
                Ok::<SessionRef, String>(session)
            })
            .await?
            .clone();
        let mut guard = session.lock().await;
        store_op(&mut guard, op, call).await
    }

    /// Keeps what the job wrote to each store and search index, and lets go of them.
    async fn commit(&self) -> Result<(), String> {
        let sessions =
            std::mem::take(&mut *self.sessions.lock().expect("not poisoned"));
        for (_, cell) in sessions {
            if let Some(session) = cell.get() {
                session.lock().await.flush().await?;
            }
        }
        let searches = std::mem::take(
            &mut *self.touched_searches.lock().expect("not poisoned"),
        );
        for index in searches {
            index.commit()?;
        }
        Ok(())
    }
}

/// What a plugin's commands reach (ADR 0056): what its hooks reached
/// through `ctx`, now carried out by the host for one awaited command at
/// a time, or for the commands a step gave, in one turn with the store.
pub struct Executor {
    declaration: Declaration,
    reach: Arc<dyn Reach>,
    secrets: Option<std::path::PathBuf>,
    store: Option<StoreRef>,
    app_store: Option<StoreRef>,
    search: Option<SearchRef>,
    app_search: Option<SearchRef>,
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
/// Maximum total commands across a nested `heiko.all(...)` tree.
const MAX_ALL_TOTAL: usize = 64;
/// Maximum nesting depth of `heiko.all(...)` commands.
const MAX_ALL_DEPTH: usize = 4;

/// Whether `op` touches the plugin's own KV store and therefore needs a
/// store session lock. Non-store commands (`http`, `infer`, `decide`,
/// `files_*`, `time_*`, etc.) never acquire the store lock so `heiko.all`
/// runs concurrently and I/O never blocks store access.
fn needs_store(op: &str) -> bool {
    matches!(
        op,
        "store_get"
            | "store_get_many"
            | "store_list"
            | "store_search"
            | "store_put"
            | "store_delete"
            | "store_commit"
    )
}

fn needs_app_store(op: &str) -> bool {
    matches!(
        op,
        "app_store_get"
            | "app_store_get_many"
            | "app_store_list"
            | "app_store_search"
            | "app_store_put"
            | "app_store_delete"
            | "app_store_commit"
    )
}

impl Executor {
    /// What `loaded`'s commands reach in `context`, through `reach`.
    pub fn new(
        loaded: &Loaded,
        context: &Context,
        reach: Arc<dyn Reach>,
    ) -> Self {
        Self {
            declaration: loaded.declaration.clone(),
            reach,
            secrets: context.secrets.clone(),
            store: context.store.clone(),
            app_store: context.app_store.clone(),
            search: context.search.clone(),
            app_search: context.app_search.clone(),
            job: context.job.clone(),
        }
    }

    /// A host for one turn, pre-acquiring every KV store session referenced by
    /// `commands` in canonical `Arc<Kv>` pointer order so concurrent batches
    /// cannot AB-BA deadlock and `store_*`, `app_store_*`, and `project_store_*`
    /// on the same store share one session without self-deadlocking.
    async fn host_for(
        &self,
        commands: &[crate::actor::Command],
    ) -> Result<
        (
            Arc<PluginHost>,
            Option<SessionRef>,
            Option<SessionRef>,
            Option<Arc<JobReaches>>,
        ),
        String,
    > {
        let acquire_store = commands.iter().any(|c| needs_store(&c.op));
        let own_kv = if acquire_store && self.declaration.uses.store {
            self.store.as_ref().map(|store| store.0.clone())
        } else {
            None
        };

        let acquire_app_store = commands.iter().any(|c| needs_app_store(&c.op));
        let app_kv = if acquire_app_store && self.declaration.uses.store {
            match &self.app_store {
                Some(store) => Some(store.0.clone()),
                None => match &self.job {
                    Some(job) => Some(
                        job.stores
                            .of(&self.declaration.name, crate::store::APP)
                            .await?,
                    ),
                    None => None,
                },
            }
        } else {
            None
        };

        let mut project_kvs: Vec<(String, Arc<crate::store::Kv>)> = Vec::new();
        if self.declaration.uses.chats
            && let Some(job) = &self.job
        {
            let mut projects = std::collections::BTreeSet::new();
            for command in commands {
                if command.op.starts_with("project_store_")
                    && let Some(project) = command.args["project"].as_str()
                {
                    projects.insert(project.to_owned());
                }
            }
            for project in projects {
                let kv =
                    job.stores.of(&self.declaration.name, &project).await?;
                project_kvs.push((project, kv));
            }
        }

        // Deduplicate every unique `Kv` by pointer identity and acquire their
        // sessions in strict ascending pointer order to eliminate AB-BA and
        // self-deadlock.
        let mut to_lock: Vec<(usize, Arc<crate::store::Kv>)> = Vec::new();
        if let Some(kv) = &own_kv {
            to_lock.push((Arc::as_ptr(kv) as usize, kv.clone()));
        }
        if let Some(kv) = &app_kv {
            to_lock.push((Arc::as_ptr(kv) as usize, kv.clone()));
        }
        for (_, kv) in &project_kvs {
            to_lock.push((Arc::as_ptr(kv) as usize, kv.clone()));
        }
        to_lock.sort_by_key(|(ptr, _)| *ptr);
        to_lock.dedup_by_key(|(ptr, _)| *ptr);

        let mut locked: std::collections::HashMap<usize, SessionRef> =
            std::collections::HashMap::with_capacity(to_lock.len());
        for (ptr, kv) in to_lock {
            let session = Arc::new(tokio::sync::Mutex::new(kv.session().await));
            locked.insert(ptr, session);
        }

        let session = own_kv.as_ref().map(|kv| {
            locked
                .get(&(Arc::as_ptr(kv) as usize))
                .expect("just locked")
                .clone()
        });
        let app_session = app_kv.as_ref().map(|kv| {
            locked
                .get(&(Arc::as_ptr(kv) as usize))
                .expect("just locked")
                .clone()
        });
        let job = self
            .job
            .as_ref()
            .filter(|_| self.declaration.uses.chats)
            .map(|job| {
                let mut pre_sessions = std::collections::BTreeMap::new();
                for (project, kv) in &project_kvs {
                    let s = locked
                        .get(&(Arc::as_ptr(kv) as usize))
                        .expect("just locked")
                        .clone();
                    pre_sessions.insert(
                        project.clone(),
                        Arc::new(tokio::sync::OnceCell::from(s)),
                    );
                }
                let mut known_stores = Vec::new();
                if let Some(pair) = own_kv.zip(session.clone()) {
                    known_stores.push(pair);
                }
                if let Some(pair) = app_kv.zip(app_session.clone()) {
                    known_stores.push(pair);
                }
                Arc::new(JobReaches {
                    plugin: self.declaration.name.clone(),
                    stores: job.stores.clone(),
                    searches: job.searches.clone(),
                    search_allowed: self.declaration.uses.search,
                    conversations: job.conversations.clone(),
                    known_stores,
                    sessions: std::sync::Mutex::new(pre_sessions),
                    touched_searches: std::sync::Mutex::new(Vec::new()),
                })
            });
        let search = self
            .declaration
            .uses
            .search
            .then(|| self.search.clone())
            .flatten();
        let app_search = if self.declaration.uses.search {
            match &self.app_search {
                Some(s) => Some(s.clone()),
                None => {
                    match self.job.as_ref().and_then(|j| j.searches.as_ref()) {
                        Some(searches) => {
                            Some(SearchRef(searches.of(
                                &self.declaration.name,
                                crate::store::APP,
                            )?))
                        }
                        None => None,
                    }
                }
            }
        } else {
            None
        };
        let host = Arc::new(PluginHost::from_declaration(
            &self.declaration,
            self.secrets.as_deref(),
            self.reach.clone(),
            session.clone(),
            app_session.clone(),
            search,
            app_search,
            job.clone(),
        ));
        Ok((host, session, app_session, job))
    }

    /// What it writes to its stores goes in whole.
    async fn commit(
        session: Option<SessionRef>,
        app_session: Option<SessionRef>,
        job: Option<Arc<JobReaches>>,
    ) -> Result<(), String> {
        let mut unique: Vec<(usize, SessionRef)> = Vec::new();
        if let Some(job) = job {
            let sessions = std::mem::take(
                &mut *job.sessions.lock().expect("not poisoned"),
            );
            for (_, cell) in sessions {
                if let Some(s) = cell.get().cloned() {
                    unique.push((Arc::as_ptr(&s) as usize, s));
                }
            }
            let searches = std::mem::take(
                &mut *job.touched_searches.lock().expect("not poisoned"),
            );
            for index in searches {
                index.commit()?;
            }
            drop(job);
        }
        if let Some(s) = session {
            unique.push((Arc::as_ptr(&s) as usize, s));
        }
        if let Some(s) = app_session {
            unique.push((Arc::as_ptr(&s) as usize, s));
        }
        unique.sort_by_key(|(ptr, _)| *ptr);
        unique.dedup_by_key(|(ptr, _)| *ptr);
        for (_, s) in unique {
            match Arc::into_inner(s) {
                Some(s) => s.into_inner().commit().await?,
                None => return Err("the store was still in use".into()),
            }
        }
        Ok(())
    }

    /// Carries out `command` and gives its answer.
    pub async fn run(
        &self,
        command: &crate::actor::Command,
    ) -> crate::actor::Answer {
        let total = std::sync::atomic::AtomicUsize::new(0);
        self.run_depth(command, 0, &total).await
    }

    async fn run_depth(
        &self,
        command: &crate::actor::Command,
        depth: usize,
        total: &std::sync::atomic::AtomicUsize,
    ) -> crate::actor::Answer {
        if command.op == "all" {
            if depth >= MAX_ALL_DEPTH {
                return crate::actor::Answer::failed(format!(
                    "`heiko.all` nested deeper than {MAX_ALL_DEPTH}"
                ));
            }
            let commands: Vec<crate::actor::Command> =
                match serde_json::from_value(command.args.clone()) {
                    Ok(commands) => commands,
                    Err(error) => {
                        return crate::actor::Answer::failed(format!(
                            "`heiko.all` expects a list of commands: {error}"
                        ));
                    }
                };
            if commands.len() > MAX_ALL_FANOUT {
                return crate::actor::Answer::failed(format!(
                    "`heiko.all` accepts at most {MAX_ALL_FANOUT} commands (got {})",
                    commands.len()
                ));
            }
            let leaf_count = commands.iter().filter(|c| c.op != "all").count();
            let used = total
                .fetch_add(leaf_count, std::sync::atomic::Ordering::Relaxed)
                + leaf_count;
            if used > MAX_ALL_TOTAL {
                return crate::actor::Answer::failed(format!(
                    "`heiko.all` accepts at most {MAX_ALL_TOTAL} total commands across nested calls"
                ));
            }
            let answers = futures_util::future::join_all(commands.iter().map(
                |command| Box::pin(self.run_depth(command, depth + 1, total)),
            ))
            .await;
            return crate::actor::Answer::of(json!(answers));
        }
        let (host, session, app_session, job) =
            match self.host_for(std::slice::from_ref(command)).await {
                Ok(parts) => parts,
                Err(error) => return crate::actor::Answer::failed(error),
            };
        let answer = execute(&host, command).await;
        drop(host);
        match (answer, Self::commit(session, app_session, job).await) {
            (Ok(values), Ok(())) => crate::actor::Answer::values(values),
            (Err(error), _) | (Ok(_), Err(error)) => {
                crate::actor::Answer::failed(error)
            }
        }
    }

    /// Carries out the commands a step gave, in order, in one turn with
    /// the store: they go in whole, or none does.
    pub async fn give(
        &self,
        commands: &[crate::actor::Command],
    ) -> Result<(), String> {
        if commands.is_empty() {
            return Ok(());
        }
        let (host, session, app_session, job) = self.host_for(commands).await?;
        for command in commands {
            execute(&host, command).await?;
        }
        drop(host);
        if let Some(search) = &self.search {
            search.0.commit()?;
        }
        if let Some(app_search) = &self.app_search {
            app_search.0.commit()?;
        }
        Self::commit(session, app_session, job).await
    }
}

/// One command on `host`: the values it answers with.
async fn execute(
    host: &Arc<PluginHost>,
    command: &crate::actor::Command,
) -> Result<Vec<Value>, String> {
    host.command(&command.op, &command.args).await
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use std::time::Duration;

    use hegel::generators as gs;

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
        declaration.uses.chats = true;
        Executor {
            declaration,
            reach: Arc::new(EmptyReach),
            secrets: None,
            store: Some(StoreRef(own.clone())),
            app_store: Some(StoreRef(own)),
            search: None,
            app_search: None,
            job: Some(JobRef {
                stores,
                searches: None,
                conversations: None,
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
    async fn concurrent_ab_ba_and_same_store_batches_never_deadlock() {
        let stores = Arc::new(crate::store::Stores::memory());
        let app_kv = stores.of("p", crate::store::APP).await.unwrap();
        let a_kv = stores.of("p", "project-a").await.unwrap();
        let b_kv = stores.of("p", "project-b").await.unwrap();
        let exec = Arc::new(test_executor(stores.clone(), app_kv.clone()));

        // Self-deadlock pin: `store_put` and `project_store_put(".app")` target
        // the exact same `Kv` in one batch.
        let self_batch = vec![
            cmd("store_put", json!({ "key": "k1", "value": 1 })),
            cmd(
                "project_store_put",
                json!({ "project": crate::store::APP, "key": "k2", "value": 2 }),
            ),
        ];
        tokio::time::timeout(Duration::from_secs(2), exec.give(&self_batch))
            .await
            .expect("self-store batch must not deadlock")
            .unwrap();
        let all_app = app_kv.everything().await.unwrap();
        assert_eq!(all_app.get("k1"), Some(&json!(1)));
        assert_eq!(all_app.get("k2"), Some(&json!(2)));

        // AB-BA pin: opposing orders `(project-a, project-b)` vs `(project-b, project-a)`
        // run concurrently across many rounds without deadlocking.
        for round in 0..25 {
            let e1 = exec.clone();
            let e2 = exec.clone();
            let b1 = vec![
                cmd(
                    "project_store_put",
                    json!({ "project": "project-a", "key": format!("a{round}"), "value": 1 }),
                ),
                cmd(
                    "project_store_put",
                    json!({ "project": "project-b", "key": format!("b{round}"), "value": 1 }),
                ),
            ];
            let b2 = vec![
                cmd(
                    "project_store_put",
                    json!({ "project": "project-b", "key": format!("b2_{round}"), "value": 2 }),
                ),
                cmd(
                    "project_store_put",
                    json!({ "project": "project-a", "key": format!("a2_{round}"), "value": 2 }),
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
    fn random_concurrent_multi_project_batches_complete_without_deadlock(
        tc: hegel::TestCase,
    ) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let projects =
            ["project-a", "project-b", "project-c", crate::store::APP];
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
                    let project = projects[tc.draw(
                        gs::integers::<usize>().max_value(projects.len() - 1),
                    )];
                    batch.push(cmd(
                        "project_store_put",
                        json!({ "project": project, "key": key, "value": step }),
                    ));
                }
            }
            batches.push(batch);
        }

        rt.block_on(async move {
            let stores = Arc::new(crate::store::Stores::memory());
            let own = stores.of("p", crate::store::APP).await.unwrap();
            let exec = Arc::new(test_executor(stores.clone(), own));
            let results = tokio::time::timeout(
                Duration::from_secs(5),
                futures_util::future::join_all(batches.iter().map(|batch| {
                    let exec = exec.clone();
                    async move { exec.give(batch).await }
                })),
            )
            .await
            .expect("concurrent multi-project batches deadlocked");
            for res in results {
                res.unwrap();
            }
        });
    }

    #[test]
    fn requires_handles_utf8_bom_and_non_ascii_without_panicking() {
        let src = "\u{feff}local é = 'αβγ'\n-- résumé\nlocal x = require(\"helper\")\nlocal y = require 'other'\nlocal z = require [[third]]";
        let found = requires(src);
        assert!(found.contains("helper"));
        assert!(found.contains("other"));
        assert!(found.contains("third"));
        assert_eq!(found.len(), 3);

        // Unterminated strings/comments with non-ASCII bytes and escapes.
        let _ = requires("\u{feff}\"\\é");
        let _ = requires("🦀--[=[é");
    }

    #[test]
    fn requires_finds_interpolated_calls_and_handles_quotes_in_backtick_braces()
    {
        let src = r#"
            local a = `hello {require("foo")} and require("literal")`
            local b = `hello {"}"} ` .. tostring(require("bar"))
            local c = `nested { { tag = `deep {require('baz')}` } }`
            --[=[ require("commented") ]=]
            local d = [=[ require("raw_long_bracket") ]=]
        "#;
        assert_eq!(
            requires(src),
            std::collections::BTreeSet::from([
                "bar".to_owned(),
                "baz".to_owned(),
                "foo".to_owned(),
            ])
        );
    }

    #[hegel::test(test_cases = 300)]
    fn requires_handles_random_backtick_interpolations_quotes_and_comments(
        tc: hegel::TestCase,
    ) {
        let names = ["m_a", "m_b", "m_c", "m_d"];
        let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
        let mut lines = Vec::new();
        let mut expected = std::collections::BTreeSet::new();

        for i in 0..count {
            let name = names[tc.draw(gs::integers::<usize>().max_value(3))];
            match tc.draw(gs::integers::<usize>().max_value(7)) {
                0 => {
                    expected.insert(name.to_owned());
                    lines.push(format!(
                        "local x{i} = `hi {{require(\"{name}\")}}`"
                    ));
                }
                1 => {
                    expected.insert(name.to_owned());
                    lines.push(format!(
                        "local x{i} = `q {{\"}}\"}}` .. tostring(require(\"{name}\"))"
                    ));
                }
                2 => {
                    expected.insert(name.to_owned());
                    lines.push(format!(
                        "local x{i} = `n {{{{ k = `in {{require('{name}')}}` }}}}`"
                    ));
                }
                3 => {
                    expected.insert(name.to_owned());
                    lines.push(format!(
                        "local x{i} = `c {{--[=[ }} ` ]=] require [[{name}]]}}`"
                    ));
                }
                4 => {
                    lines.push(format!("local x{i} = `require(\"{name}\")`"));
                }
                5 => {
                    lines.push(format!(
                        "local x{i} = `{{\"require('{name}')\"}}`"
                    ));
                }
                6 => {
                    lines.push(format!(
                        "local x{i} = `--[[ require(\"{name}\") ]]`"
                    ));
                }
                _ => {
                    lines.push(format!(
                        "local x{i} = [=[ require(\"{name}\") ]=]"
                    ));
                }
            }
        }
        let src = lines.join("\n");
        assert_eq!(requires(&src), expected, "src:\n{src}");
    }

    #[hegel::test(test_cases = 300)]
    fn requires_never_panics_on_arbitrary_utf8_and_extracts_valid_calls(
        tc: hegel::TestCase,
    ) {
        let noise = tc.draw(gs::text().max_size(120));
        let prefix = tc.draw(gs::sampled_from(vec![
            "",
            "\u{feff}",
            "é🦀",
            "-- comment\n",
            "local a = \"\\é\"\n",
        ]));
        let suffix = tc.draw(gs::text().max_size(60));
        let _ = requires(&format!("{prefix}{noise}{suffix}"));

        // When a clean top-level `require("target")` follows arbitrary
        // non-ASCII identifier/comment noise on a new line, it is extracted.
        let safe_comment = noise.replace(['\r', '\n'], " ");
        let with_call = format!(
            "{prefix}-- {safe_comment}\nlocal m = require(\"mod_a\")\n"
        );
        let found = requires(&with_call);
        assert!(found.contains("mod_a"), "missed require in {with_call:?}");
    }

    #[tokio::test]
    async fn nested_heiko_all_enforces_total_command_budget() {
        let stores = Arc::new(crate::store::Stores::memory());
        let own = stores.of("p", crate::store::APP).await.unwrap();
        let exec = test_executor(stores, own);

        // 8 groups of 10 leaf commands = 80 > MAX_ALL_TOTAL (64), even though
        // each level has <= MAX_ALL_FANOUT (64) and depth <= MAX_ALL_DEPTH (4).
        let leaf = json!({ "op": "store_get", "args": { "key": "k" } });
        let group = json!({ "op": "all", "args": vec![leaf; 10] });
        let nested = cmd("all", json!(vec![group; 8]));
        let answer = exec.run(&nested).await;
        // At least one nested group must fail with the total-command cap.
        let text = serde_json::to_string(&answer).unwrap();
        assert!(
            text.contains("total commands"),
            "expected nested heiko.all total cap failure, got {text}"
        );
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
            let own = stores.of("p", crate::store::APP).await.unwrap();
            let exec = test_executor(stores, own);
            let leaf = json!({ "op": "store_get", "args": { "key": "k" } });
            let group = json!({ "op": "all", "args": vec![leaf; per_group] });
            let nested = cmd("all", json!(vec![group; groups]));
            let answer = exec.run(&nested).await;
            let text = serde_json::to_string(&answer).unwrap();
            if total_leaves > MAX_ALL_TOTAL {
                assert!(
                    text.contains("total commands"),
                    "expected cap failure for {groups}x{per_group}={total_leaves}, got {text}"
                );
            } else {
                assert!(
                    !text.contains("total commands"),
                    "unexpected cap failure for {groups}x{per_group}={total_leaves}: {text}"
                );
            }
        });
    }

    /// A plugin's store in each of `projects`, as plain maps: what the
    /// real stores must hold after the same commands.
    type StoreModel = std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, Value>,
    >;

    /// One store command a hook gives: on its own project's store
    /// (`store_*`), or on the project `to`'s (`project_store_*`).
    #[derive(Debug, Clone)]
    struct StoreStep {
        /// The project whose store it is on, when not the hook's own.
        to: Option<String>,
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
                Some(project) => {
                    args["project"] = json!(project);
                    format!("project_store_{}", self.op)
                }
                None => format!("store_{}", self.op),
            };
            cmd(&name, args)
        }

        /// What it does to the store of the project it is on.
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

    /// Gives each batch of `steps` through the executor of the project it
    /// names, in order, then reads every project's store back both ways:
    /// through its own hook's `store_list` and through another's
    /// `project_store_list`. Each must be what the model holds for that
    /// project, and nothing of any other.
    async fn projects_keep_their_own(
        stores: Arc<crate::store::Stores>,
        projects: &[String],
        batches: &[(usize, Vec<StoreStep>)],
    ) {
        let mut executors = Vec::new();
        for project in projects {
            let own = stores.of("p", project).await.unwrap();
            executors.push(test_executor(stores.clone(), own));
        }
        let mut model: StoreModel = projects
            .iter()
            .map(|project| (project.clone(), Default::default()))
            .collect();
        for (from, steps) in batches {
            let commands: Vec<_> =
                steps.iter().map(StoreStep::command).collect();
            executors[*from].give(&commands).await.unwrap();
            for step in steps {
                let on = step.to.as_ref().unwrap_or(&projects[*from]);
                step.apply(model.get_mut(on).unwrap());
            }
        }
        let listed = |answer: crate::actor::Answer| -> Value {
            assert!(answer.ok, "{answer:?}");
            answer.values[0].clone()
        };
        for (at, project) in projects.iter().enumerate() {
            let want: Vec<Value> = model[project]
                .iter()
                .map(|(key, value)| json!({ "key": key, "value": value }))
                .collect();
            let own = listed(
                executors[at]
                    .run(&cmd("store_list", json!({ "prefix": "" })))
                    .await,
            );
            assert_eq!(own, json!(want), "{project}'s own store");
            let other = &executors[(at + 1) % executors.len()];
            let reached = listed(
                other
                    .run(&cmd(
                        "project_store_list",
                        json!({ "project": project, "prefix": "" }),
                    ))
                    .await,
            );
            assert_eq!(reached, json!(want), "{project}'s store, reached");
        }
        let mut ids = projects.to_vec();
        ids.sort();
        let kept =
            listed(executors[0].run(&cmd("project_stores", json!({}))).await);
        assert_eq!(kept, json!(ids), "the projects it keeps a store in");
    }

    /// ADR 0075, the store's scope: a plugin's store for one project
    /// never returns another project's keys, under any order of puts,
    /// deletes and commits given through `store_*` (a hook's own
    /// project) and `project_store_*` (any project, by id), alone or
    /// several in one step, on disk or in memory. The ids are the kind
    /// that could meet in a file's name, and the keys are shared.
    #[hegel::test(test_cases = 60)]
    fn a_projects_store_never_returns_another_projects_keys(
        tc: hegel::TestCase,
    ) {
        let pool = [
            "a", "A", "a/b", "a_b", "a%2fb", "a b", "a.b", "p-1", "p-10",
            "home",
        ];
        // Distinct ids: a walk of the pool by a stride its length shares
        // no factor with.
        let count = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
        let first = tc.draw(gs::integers::<usize>().max_value(pool.len() - 1));
        let stride =
            [1, 3, 7, 9][tc.draw(gs::integers::<usize>().max_value(3))];
        let projects: Vec<String> = (0..count)
            .map(|nth| pool[(first + nth * stride) % pool.len()].to_owned())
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
                    projects
                        [tc.draw(gs::integers::<usize>().max_value(count - 1))]
                    .clone()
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
            projects_keep_their_own(stores, &projects, &batches).await;
        });
    }

    /// Pin of the property above: two projects whose ids differ only in
    /// what a file's name cannot hold (`a/b`, `a_b`, `a%2fb`) each keep
    /// the same key apart, on disk; a put through `project_store_put`
    /// lands in the project it names and not in the hook's own; and a
    /// commit in one project does not read the other's value.
    #[tokio::test]
    async fn projects_whose_ids_meet_in_a_files_name_keep_apart() {
        let dir = tempfile::tempdir().unwrap();
        let stores = Arc::new(crate::store::Stores::at(dir.path().to_owned()));
        let projects: Vec<String> =
            ["a/b", "a_b", "a%2fb"].map(str::to_owned).to_vec();
        let step = |to: Option<&str>, op, key: &str, value, expect| StoreStep {
            to: to.map(str::to_owned),
            op,
            key: key.to_owned(),
            value,
            expect,
        };
        let batches = vec![
            (0, vec![step(None, "put", "k", 1, None)]),
            (1, vec![step(None, "put", "k", 2, None)]),
            // From `a/b`'s hook, into `a%2fb`'s store.
            (0, vec![step(Some("a%2fb"), "put", "k", 3, None)]),
            // `a_b` expects its own 2, not `a/b`'s 1: it goes through.
            (
                1,
                vec![step(None, "commit", "a", 0, Some(("k".into(), Some(2))))],
            ),
            // `a/b` expects 2, which only `a_b` holds: nothing is written.
            (
                0,
                vec![step(None, "commit", "a", 9, Some(("k".into(), Some(2))))],
            ),
            (2, vec![step(Some("a/b"), "delete", "k", 0, None)]),
        ];
        projects_keep_their_own(stores.clone(), &projects, &batches).await;
        let of = |project: &'static str| {
            let stores = stores.clone();
            async move {
                stores
                    .of("p", project)
                    .await
                    .unwrap()
                    .everything()
                    .await
                    .unwrap()
            }
        };
        assert!(of("a/b").await.is_empty());
        assert_eq!(
            of("a_b").await,
            BTreeMap::from([
                ("a".to_owned(), json!(0)),
                ("k".to_owned(), json!(2))
            ])
        );
        assert_eq!(
            of("a%2fb").await,
            BTreeMap::from([("k".to_owned(), json!(3))])
        );
        for file in ["a%2fb.db", "a_b.db", "a%252fb.db"] {
            assert!(dir.path().join("p").join(file).is_file(), "{file}");
        }
    }
}
