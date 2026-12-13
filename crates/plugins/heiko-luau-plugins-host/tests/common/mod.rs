#![allow(
    dead_code,
    clippy::disallowed_methods,
    reason = "shared test fixtures and helpers used across integration test modules"
)]

use std::{collections::BTreeMap, path::Path, sync::Mutex};

use futures_util::StreamExt;
use heiko_agent::{
    agent::{Agent, Outcome},
    event::RunEvent,
    tool::RunId,
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use heiko_luau_plugins::{NAME, Record, Standing, TestResult};
use heiko_luau_plugins_host::{
    agent::{Active, LuauPlugins},
    registry::Registry,
    runtime::{Files, Loaded, Manifest, load},
};
use heiko_store::Store;
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use heiko_ui_plugin::{Conversations, Turn, registry::HostFuture};
use heiko_vcs::{Checkout, CheckoutRepo, Identity, JjRepository};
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

/// Open a `Registry` under `home/plugins` with `home/allowed.json` and a no-op callback.
pub fn open_registry(home: &Path) -> Registry {
    Registry::at(home.join("plugins"), home.join("allowed.json"), || {})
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

/// Extract the `grown` capabilities of the first plugin if it is `Standing::Waiting`.
pub fn waiting_grown(registry: &Registry) -> Vec<String> {
    match block_on_io(registry.overview()).plugins[0].standing.clone() {
        Standing::Waiting { grown } => grown,
        _ => Vec::new(),
    }
}

/// Allow the waiting plugin `name` with its currently grown capabilities.
pub fn allow_waiting(registry: &Registry, name: &str) -> anyhow::Result<()> {
    block_on_io(registry.allow(name, &waiting_grown(registry)))
}

/// Fake `Conversations` recording started chats, steered runs, and issues.
#[derive(Default)]
pub struct FakeChats {
    pub started: Mutex<Vec<(String, String)>>,
    pub steered: Mutex<Vec<(String, String)>>,
    pub issues: Mutex<Vec<Option<String>>>,
    pub refuse: bool,
}

impl Conversations for FakeChats {
    fn make_repo(
        &self,
        _kind: &str,
        _name: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn running(&self, _run: &str) -> bool {
        false
    }

    fn turn(&self, _turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn start(
        &self,
        repo: &str,
        text: String,
        issue: Option<String>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.started.lock().unwrap().push((repo.to_owned(), text));
        self.issues.lock().unwrap().push(issue);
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
        run: &str,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        self.steered.lock().unwrap().push((run.to_owned(), text));
        Box::pin(async { Ok(()) })
    }
}

/// Call a host `files` tool synchronously and return its JSON value.
pub fn call_files(
    files: &heiko_luau_plugins_host::files::Files,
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
