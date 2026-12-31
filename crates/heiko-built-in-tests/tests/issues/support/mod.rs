//! Shared test helpers for `heiko-issues` store and schema models.

pub mod store;

use std::{collections::BTreeMap, sync::Arc};

use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// The plugin, loaded, to call its hooks on a store as heiko does: each
/// call in its own session, kept whole when it ends or not at all.
pub struct Plugin {
    loaded: heiko_luau_plugins::runtime::Loaded,
}

impl Plugin {
    pub fn new() -> Self {
        Self::named(heiko_luau_plugins::names::ISSUES)
    }

    pub fn named(name: &str) -> Self {
        static CACHE: std::sync::OnceLock<
            std::sync::Mutex<
                BTreeMap<String, heiko_luau_plugins::runtime::Loaded>,
            >,
        > = std::sync::OnceLock::new();
        let cache = CACHE.get_or_init(Default::default);
        if let Some(loaded) = cache.lock().unwrap().get(name).cloned() {
            return Self { loaded };
        }
        let files = heiko_luau_plugins::built_in::files(name).unwrap();
        let loaded =
            block_on_io(heiko_luau_plugins::runtime::load(name, files))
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
        store: &Arc<heiko_luau_plugins::store::Kv>,
        run: &str,
        now: i64,
        hook: heiko_luau_plugins::runtime::Hook,
        input: Value,
    ) -> Result<Value, String> {
        use heiko_luau_plugins::{
            runtime::{Context, NoReach},
            search::SearchIndex,
        };
        let context = Context {
            now: json!({ "unix": now, "iso": "", "weekday": "Monday" }),
            settings: json!({}),
            state: json!({}),
            site: crate::turn(
                heiko_ui_plugin::sample::CEO,
                run,
                heiko_luau_plugins::runtime::Data {
                    store: Some(store.clone()),
                    search: Some(Arc::new(SearchIndex::in_memory().unwrap())),
                },
            ),
            ..Default::default()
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
        outcome.map(|output| output.value)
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
/// the moves that wait for the person, by issue, and how many moves were
/// ever asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub issues: BTreeMap<String, Value>,
    pub retired: Vec<String>,
    pub moves: BTreeMap<String, Value>,
    pub asked: i64,
}

/// What `store` keeps of issues.
pub async fn kept(store: &heiko_luau_plugins::store::Kv) -> Kept {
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
        asked: all
            .iter()
            .find(|(key, _)| *key == "moves")
            .and_then(|(_, value)| plain(value).as_f64())
            .unwrap_or_default() as i64,
    }
}
