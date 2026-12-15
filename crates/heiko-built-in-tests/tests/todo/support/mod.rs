//! Shared test helpers for `heiko-issues` store and schema models.

pub mod store;

use std::{collections::BTreeMap, sync::Arc};

use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The plugin, loaded, to call its hooks on a store as heiko does: each
/// call in its own session, kept whole when it ends or not at all.
pub struct Plugin {
    loaded: heiko_luau_plugins_host::runtime::Loaded,
}

impl Plugin {
    pub fn new() -> Self {
        Self::named(heiko_luau_plugins::names::ISSUES)
    }

    pub fn named(name: &str) -> Self {
        static CACHE: std::sync::OnceLock<
            std::sync::Mutex<
                BTreeMap<String, heiko_luau_plugins_host::runtime::Loaded>,
            >,
        > = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some(loaded) = cache.lock().unwrap().get(name).cloned() {
            return Self { loaded };
        }
        let files = heiko_luau_plugins_host::built_in::files(name).unwrap();
        let loaded =
            block_on_io(heiko_luau_plugins_host::runtime::load(name, files))
                .unwrap();
        cache
            .lock()
            .unwrap()
            .insert(name.to_owned(), loaded.clone());
        Self { loaded }
    }

    /// The tools it declares.
    pub fn tools(&self) -> Vec<heiko_luau_plugins::ToolSpec> {
        self.loaded.declaration.tools.clone()
    }

    /// `hook` with `input`, by the run `run` at `now`, on `store`: its
    /// answer, or why it failed.
    pub async fn call(
        &self,
        store: &Arc<heiko_luau_plugins_host::store::Kv>,
        run: &str,
        now: i64,
        hook: heiko_luau_plugins_host::runtime::Hook,
        input: Value,
    ) -> Result<Value, String> {
        use heiko_luau_plugins_host::{
            runtime::{Context, NoReach, SearchRef, StoreRef},
            search::SearchIndex,
        };
        let context = Context {
            run: json!({ "id": run, "kind": "chat", "project": "home", "repos": [{ "id": "home", "name": "home", "path": "/home" }], "model": "m", "turn": 1 }),
            project: json!({ "id": "home", "name": "Home", "repos": [{ "id": "home", "name": "home", "path": "/home" }] }),
            now: json!({ "unix": now, "iso": "", "weekday": "Monday" }),
            settings: json!({}),
            state: json!({}),
            secrets: None,
            store: Some(StoreRef(store.clone())),
            app_store: None,
            search: Some(SearchRef(Arc::new(
                SearchIndex::in_memory().unwrap(),
            ))),
            app_search: None,
            job: None,
        };
        let outcome = self
            .loaded
            .call(
                &hook,
                input,
                &context,
                Arc::new(NoReach),
                CancellationToken::new(),
            )
            .await;
        match outcome.error {
            Some(error) => Err(error),
            None => Ok(outcome.value),
        }
    }
}

/// `value` with every number a float and every empty table an empty
/// list: as the plugin reads it, whichever way Luau wrote it.
pub fn plain(value: &Value) -> Value {
    match value {
        Value::Object(map) if map.is_empty() => json!([]),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), plain(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(plain).collect()),
        Value::Number(n) => json!(n.as_f64().unwrap()),
        other => other.clone(),
    }
}

/// What a store keeps of issues: each issue by id, the ids retired,
/// and the moves that wait for the person, by issue.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub issues: BTreeMap<String, Value>,
    pub retired: Vec<String>,
    pub moves: BTreeMap<String, Value>,
}

/// What `store` keeps of issues.
pub async fn kept(store: &heiko_luau_plugins_host::store::Kv) -> Kept {
    let all = store.everything().await.unwrap();
    let under = |prefix: &str| -> BTreeMap<String, Value> {
        all.iter()
            .filter_map(|(key, value)| {
                Some((key.strip_prefix(prefix)?.to_owned(), plain(value)))
            })
            .collect()
    };
    Kept {
        issues: under("issue/"),
        retired: under("retired/").into_keys().collect(),
        moves: under("move/"),
    }
}
