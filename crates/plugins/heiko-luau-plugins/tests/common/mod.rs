#![allow(
    dead_code,
    clippy::disallowed_methods,
    reason = "shared test fixtures and helpers used across integration test modules"
)]

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, Outcome},
    event::RunEvent,
    tool::RunId,
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use heiko_luau_plugins::{
    NAME,
    Record,
    Standing,
    TestResult,
    agent::{Active, Dispatch, LuauPlugins},
    registry::Registry,
    runtime::{Files, Loaded, Manifest, load},
};
use heiko_store::Store;
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use heiko_ui_plugin::{Conversations, Turn, registry::HostFuture, vcs::Vcs};
use heiko_vcs::{Checkout, CheckoutRepo, Identity, JjRepository, JjVcs};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// A minimal empty Luau plugin.
pub const EMPTY_PLUGIN: &str = r#"
local heiko = require("heiko")
return heiko.plugin {}
"#;

/// Build a single-file `Files` package for `name` with `source`.
pub fn plugin_files(name: &str, source: &str) -> Files {
    Files {
        source: source.into(),
        ..Files::named(name)
    }
}

/// Build a `Files` package for `name` with a parsed manifest description and `source`.
pub fn plugin_files_described(
    name: &str,
    description: &str,
    source: &str,
) -> Files {
    Files {
        manifest: Manifest::parse(&Manifest::text(name, description)).unwrap(),
        source: source.into(),
        ..Files::named(name)
    }
}

/// Load a single-file plugin `name` with `source`.
pub fn load_plugin(name: &str, source: &str) -> Loaded {
    block_on_io(load(name, plugin_files(name, source))).unwrap()
}

/// Load a plugin `name` with a parsed manifest description and `source`.
pub fn load_described_plugin(
    name: &str,
    description: &str,
    source: &str,
) -> Loaded {
    block_on_io(load(
        name,
        plugin_files_described(name, description, source),
    ))
    .unwrap()
}

/// Load a plugin `name` with `source` into an `Active` with default settings.
pub fn active_plugin(name: &str, source: &str) -> Active {
    let loaded = load_plugin(name, source);
    let settings = loaded.declaration.default_settings();
    Active { loaded, settings }
}

/// Run a Luau test file against a plugin `name` with `source`.
pub fn run_luau_tests(
    name: &str,
    source: &str,
    tests: &str,
) -> Vec<TestResult> {
    let files = Files {
        source: source.into(),
        tests: BTreeMap::from([(name.to_owned(), tests.to_owned())]),
        ..Files::named(name)
    };
    let loaded = block_on_io(load(name, files)).unwrap();
    block_on_io(loaded.test(CancellationToken::new()))
}

/// Run a Luau test file expecting exactly one test result.
pub fn run_luau_test(name: &str, source: &str, tests: &str) -> TestResult {
    let mut results = run_luau_tests(name, source, tests);
    assert_eq!(results.len(), 1, "{results:?}");
    results.remove(0)
}

/// Assert that a single Luau test in `tests` passes.
pub fn assert_luau_test_passes(name: &str, source: &str, tests: &str) {
    let result = run_luau_test(name, source, tests);
    assert!(result.passed, "{:?}", result.error);
}

/// Error message from a `TestResult`, or empty string if none.
pub fn test_error(result: &TestResult) -> &str {
    result.error.as_deref().unwrap_or_default()
}

/// `env.run` as a run's host gives it: a run of `kind` on `model` in the
/// project with the id `project`, working in its one repository of the
/// same name.
pub fn run_of(kind: &str, project: &str, model: &str) -> Value {
    json!({
        "kind": kind,
        "project": project,
        "repos": [{
            "id": project,
            "name": project,
            "path": format!("/{project}"),
        }],
        "model": model,
    })
}

/// An in-memory SQLite `Store`.
pub fn memory_store() -> Store {
    block_on_io(heiko_store_sqlite::memory()).unwrap()
}

/// Build `LuauPlugins` for a single active plugin in `run_of("main", "r", "m")`.
pub fn main_plugin(name: &str, source: &str) -> LuauPlugins {
    LuauPlugins::new(
        vec![active_plugin(name, source)],
        run_of("main", "r", "m"),
        None,
    )
}

/// Run `agent` on `prompt` against `store`, collecting all `RunEvent`s alongside the `Outcome`.
pub fn run_with_events(
    agent: &Agent,
    prompt: &str,
    store: &Store,
) -> (Outcome, Vec<RunEvent>) {
    block_on_io(async {
        let mut run = agent.start(prompt, store);
        let events: Vec<RunEvent> = run.events().collect().await;
        (run.outcome().await.unwrap(), events)
    })
}

/// The schema of a tool that takes any object.
pub fn any_object() -> &'static Value {
    static SCHEMA: std::sync::LazyLock<Value> =
        std::sync::LazyLock::new(|| json!({ "type": "object" }));
    &SCHEMA
}

/// Concatenate all text blocks from an `InputBlock` slice.
pub fn blocks_text(blocks: &[InputBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.as_str()),
            InputBlock::Image(_) => None,
        })
        .collect()
}

/// The tool results the model's last request carried: text, and whether each failed.
pub fn tool_results(llm: &ScriptedModel) -> Vec<(String, bool)> {
    llm.requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => {
                Some((blocks_text(&result.content), result.is_error))
            }
            _ => None,
        })
        .collect()
}

/// The user messages the model's last request carried.
pub fn user_texts(llm: &ScriptedModel) -> Vec<String> {
    llm.requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => Some(match &user.content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(blocks) => blocks_text(blocks),
            }),
            _ => None,
        })
        .collect()
}

/// Read all Luau plugin records stored for `run`.
pub fn plugin_records(store: &Store, run: &RunId) -> Vec<Record> {
    block_on_io(store.records(&run.0, NAME))
        .unwrap()
        .iter()
        .filter_map(|body| serde_json::from_str(body).ok())
        .collect()
}

/// Open a `Registry` under `home/plugins` with `home/disabled.json` and a no-op callback.
pub fn open_registry(home: &Path) -> Registry {
    Registry::at(home.join("plugins"), home.join("disabled.json"), || {})
}

/// Open a `Registry` loaded with the given built-in `(name, source)` plugins.
pub fn registry_with_built_ins(
    home: &Path,
    plugins: &[(&str, &str)],
) -> Registry {
    let loaded = plugins
        .iter()
        .map(|(name, source)| load_described_plugin(name, "A plugin.", source))
        .collect();
    let registry = open_registry(home).with_built_in(loaded);
    block_on_io(registry.load_built_in());
    registry
}

/// Initialize a Jujutsu checkout at `path` with `files` and return `(JjRepository, trunk)`.
pub fn init_checkout(
    path: impl AsRef<Path>,
    files: &[(String, String)],
) -> (JjRepository, String) {
    let repo =
        CheckoutRepo::init(path.as_ref(), Identity::default(), files).unwrap();
    let trunk = repo.trunk().unwrap();
    (
        JjRepository::new(Checkout::from(repo), Identity::default()),
        trunk,
    )
}

/// Initialize a Jujutsu checkout containing a single plugin package `name`.
pub fn single_plugin_checkout(
    path: impl AsRef<Path>,
    name: &str,
    description: &str,
    source: &str,
    test: Option<&str>,
) -> (JjRepository, String) {
    let mut files = vec![
        (
            format!("{name}/heiko.toml"),
            Manifest::text(name, description),
        ),
        (format!("{name}/src/plugin.luau"), source.to_owned()),
    ];
    if let Some(test) = test {
        files.push((format!("{name}/tests/basic.luau"), test.to_owned()));
    }
    init_checkout(path, &files)
}

/// Fake `Conversations` recording started chats, steered runs, and issues.
#[derive(Default)]
pub struct FakeChats {
    pub started: Mutex<Vec<(String, String)>>,
    pub steered: Mutex<Vec<(String, String, String)>>,
    pub issues: Mutex<Vec<Option<String>>>,
    pub refuse: bool,
}

impl Conversations for FakeChats {
    fn running(&self, _run: &str) -> bool {
        false
    }

    fn turn(&self, _turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn start(
        &self,
        owner: heiko_ui_plugin::ProjectId,
        text: String,
        issue: Option<heiko_ui_plugin::agents::work::IssueId>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.started.lock().unwrap().push((owner.0, text));
        self.issues.lock().unwrap().push(issue.map(Into::into));
        let refuse = self.refuse;
        Box::pin(async move {
            if refuse {
                anyhow::bail!("the code is conflicted")
            }
            Ok("r-new".to_owned())
        })
    }

    fn steer(
        &self,
        owner: heiko_ui_plugin::ProjectId,
        run: heiko_agent::tool::RunId,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.steered
            .lock()
            .unwrap()
            .push((owner.0, run.0.to_string(), text));
        Box::pin(async { Ok(()) })
    }
}

/// Call a host `files` tool synchronously and return its JSON value.
pub fn call_files(
    files: &heiko_luau_plugins::files::Files,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    block_on_io(files.call(name, &args)).map(|reply| reply.value)
}

/// Write `text` to `dir/path`, creating any missing parent directories.
pub fn write_file(dir: &Path, path: &str, text: &str) {
    let full = dir.join(path);
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(full, text).unwrap();
}

/// Build a `Files` package for `name` with `source` and extra library modules.
pub fn plugin_files_with_libs(
    name: &str,
    source: &str,
    libs: &[(&str, &str)],
) -> Files {
    Files {
        source: source.into(),
        libs: libs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        ..Files::named(name)
    }
}

/// Default `JjVcs` wrapped in an `Arc<dyn Vcs>`.
pub fn jj_vcs() -> Arc<dyn Vcs> {
    Arc::new(JjVcs {
        identity: Identity::default(),
    })
}

/// Build a `Dispatch` wired to `registry` and optional `chats`.
pub fn registry_dispatch(
    registry: &Registry,
    chats: Option<Arc<dyn Conversations>>,
) -> Dispatch {
    Dispatch {
        allows: registry.allows(),
        forms: registry.forms(),
        registry: registry.clone(),
        chats,
    }
}

/// Open a `Registry` under `home` and reload it from a single-plugin checkout in `home/v1`.
pub fn loaded_registry(
    home: &Path,
    name: &str,
    description: &str,
    source: &str,
    test: Option<&str>,
) -> Registry {
    let (jj, trunk) = single_plugin_checkout(
        home.join("v1"),
        name,
        description,
        source,
        test,
    );
    let registry = open_registry(home);
    block_on_io(registry.reload(&jj, &trunk));
    registry
}

/// Standing of the first plugin in `registry`'s overview.
pub fn first_standing(registry: &Registry) -> Standing {
    block_on_io(registry.overview()).plugins[0].standing()
}

/// Standing of the named plugin in `registry`'s overview.
pub fn standing_of(registry: &Registry, name: &str) -> Standing {
    let overview = block_on_io(registry.overview());
    overview
        .plugins
        .into_iter()
        .find(|entry| entry.name == name)
        .unwrap_or_else(|| panic!("plugin {name:?} not found in overview"))
        .standing()
}

/// Names of all currently active plugins in `registry`, in canonical order.
pub fn active_names(registry: &Registry) -> Vec<String> {
    block_on_io(registry.active())
        .into_iter()
        .map(|active| active.loaded.declaration.name)
        .collect()
}

/// Write a plugin package folder `dir/<name>` with `heiko.toml`, `src/plugin.luau`,
/// and an optional `tests/basic.luau` (removing any previous `tests/basic.luau` when `None`).
pub fn write_plugin_folder(
    dir: &Path,
    name: &str,
    description: &str,
    source: &str,
    test: Option<&str>,
) {
    let folder = dir.join(name);
    write_file(&folder, "heiko.toml", &Manifest::text(name, description));
    write_file(&folder, "src/plugin.luau", source);
    match test {
        Some(test) => write_file(&folder, "tests/basic.luau", test),
        None => {
            let _ = std::fs::remove_file(folder.join("tests/basic.luau"));
        }
    }
}

/// Poll `poll` every 5ms until it returns `Some(value)` or `timeout` elapses.
pub async fn wait_first<T>(
    timeout: Duration,
    mut poll: impl FnMut() -> Option<T>,
    msg: &str,
) -> T {
    tokio::time::timeout(timeout, async {
        loop {
            if let Some(value) = poll() {
                return value;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect(msg)
}

/// Poll `pred` every 5ms until it returns `true` or `timeout` elapses.
pub async fn wait_until(
    timeout: Duration,
    mut pred: impl FnMut() -> bool,
    msg: &str,
) {
    wait_first(timeout, || pred().then_some(()), msg).await;
}

/// Extract `(text, is_error, step)` from the first `RunEvent::ToolEnd`, or defaults if none.
pub fn first_tool_end(events: &[RunEvent]) -> (String, bool, Value) {
    events
        .iter()
        .find_map(|event| match event {
            RunEvent::ToolEnd {
                output, is_error, ..
            } => Some((
                output.text_content(),
                *is_error,
                output
                    .details
                    .as_ref()
                    .map_or(Value::Null, |details| details["step"].clone()),
            )),
            _ => None,
        })
        .unwrap_or_default()
}

/// Last `Record::State` value in `records`.
pub fn last_state(records: &[Record]) -> Option<Value> {
    records.iter().rev().find_map(|record| match record {
        Record::State { state, .. } => Some(state.clone()),
        _ => None,
    })
}

/// Last `Record::State` value for `plugin` in `records`.
pub fn last_state_of(records: &[Record], plugin: &str) -> Option<Value> {
    records.iter().rev().find_map(|record| match record {
        Record::State { plugin: p, state } if p == plugin => {
            Some(state.clone())
        }
        _ => None,
    })
}

/// Last `Record::View` value in `records`.
pub fn last_view(records: &[Record]) -> Option<Value> {
    records.iter().rev().find_map(|record| match record {
        Record::View { view, .. } => Some(view.clone()),
        _ => None,
    })
}

/// Count of `Record::Error` entries in `records`.
pub fn error_count(records: &[Record]) -> usize {
    records
        .iter()
        .filter(|record| matches!(record, Record::Error { .. }))
        .count()
}

/// Count of `Record::Off` entries in `records`.
pub fn off_count(records: &[Record]) -> usize {
    records
        .iter()
        .filter(|record| matches!(record, Record::Off { .. }))
        .count()
}

pub fn action_origin(
    scope: &str,
    checkout: Option<&str>,
) -> heiko_ui_plugin::SessionOrigin {
    heiko_ui_plugin::SessionOrigin {
        owner: heiko_ui_plugin::SessionOwner::Local(
            heiko_ui_plugin::ProjectId(scope.to_owned()),
        ),
        checkout: checkout.map(|id| heiko_ui_plugin::RepoId(id.to_owned())),
    }
}

pub async fn action_target<'a>(
    registry: &Registry,
    plugin: &'a str,
    run: &str,
    scope: &str,
    checkout: Option<&str>,
    state: &Value,
) -> heiko_luau_plugins::registry::ActionTarget<'a> {
    registry
        .target(
            plugin,
            RunId(run.into()),
            action_origin(scope, checkout),
            async { Ok(state.clone()) },
        )
        .await
        .unwrap()
}
