//! What heiko-issues' models share (ADR 0048, "Testing"): the reference
//! model, plain Rust over `BTreeMap`s that answers every question the
//! slow, obvious way; what draws issue graphs; and the plugin's Luau, to
//! call its modules with what was drawn.

#![allow(dead_code, reason = "each test file uses its own part")]

pub mod store;

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use hegel::{TestCase, generators as gs};
use heiko_luau_plugins_host::runtime::{Modules, evaluate, long_string};
use heiko_testing::block_on_io;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

pub const COLUMNS: [&str; 5] =
    ["ready", "in_progress", "in_review", "blocked", "done"];
pub const KINDS: [&str; 4] = ["blocks", "parent", "found_while", "related"];
pub const TYPES: [&str; 5] = ["bug", "feature", "task", "epic", "chore"];

/// One issue, as the model keeps it.
#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub id: String,
    pub kind: String,
    pub priority: i64,
    /// The column it is kept in.
    pub column: String,
    pub created: i64,
    /// `(id, kind)`: kept on the issue that depends.
    pub links: Vec<(String, String)>,
}

/// The reference model of an issue graph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Model {
    pub issues: BTreeMap<String, Issue>,
}

impl Model {
    /// Whether `blocker` blocks `id`, read off every link of every issue.
    fn blocks(&self, blocker: &str, id: &str) -> bool {
        self.issues.values().any(|issue| {
            issue.id == id
                && issue
                    .links
                    .iter()
                    .any(|(on, kind)| on == blocker && kind == "blocks")
        })
    }

    /// The issues not Done that block `id`.
    pub fn open_blockers(&self, id: &str) -> Vec<String> {
        self.issues
            .values()
            .filter(|other| {
                other.column != "done" && self.blocks(&other.id, id)
            })
            .map(|other| other.id.clone())
            .collect()
    }

    /// The column `id` shows in: the one it is kept in, but Blocked for
    /// a Ready issue that waits on one not Done.
    pub fn shown(&self, id: &str) -> &str {
        let issue = &self.issues[id];
        if issue.column == "ready" && !self.open_blockers(id).is_empty() {
            return "blocked";
        }
        &issue.column
    }

    /// The issues shown in `column`: by priority, then age, then id.
    pub fn in_column(&self, column: &str) -> Vec<String> {
        let mut found: Vec<&Issue> = self
            .issues
            .values()
            .filter(|issue| self.shown(&issue.id) == column)
            .collect();
        found.sort_by(|a, b| {
            (a.priority, a.created, &a.id).cmp(&(b.priority, b.created, &b.id))
        });
        found.into_iter().map(|issue| issue.id.clone()).collect()
    }

    /// Ready: kept in Ready, nothing not Done blocking it.
    pub fn ready(&self) -> Vec<String> {
        self.in_column("ready")
    }

    /// Shown blocked: kept so, or Ready and waiting.
    pub fn is_blocked(&self, id: &str) -> bool {
        self.shown(id) == "blocked"
    }

    /// Whether some way leads from `from` to `to` through `blocks`
    /// links, blocker to blocked: every path walked.
    pub fn reaches(&self, from: &str, to: &str) -> bool {
        fn walk(
            model: &Model,
            at: &str,
            to: &str,
            seen: &mut Vec<String>,
        ) -> bool {
            if at == to {
                return true;
            }
            if seen.iter().any(|s| s == at) {
                return false;
            }
            seen.push(at.to_owned());
            let found = model.issues.keys().any(|next| {
                model.blocks(at, next) && walk(model, next, to, seen)
            });
            seen.pop();
            found
        }
        walk(self, from, to, &mut Vec::new())
    }

    /// An epic's children, and how many are Done.
    pub fn progress(&self, epic: &str) -> (usize, usize) {
        let children: Vec<&Issue> = self
            .issues
            .values()
            .filter(|issue| {
                issue
                    .links
                    .iter()
                    .any(|(on, kind)| on == epic && kind == "parent")
            })
            .collect();
        let done = children
            .iter()
            .filter(|issue| issue.column == "done")
            .count();
        (done, children.len())
    }

    /// The issues as the plugin keeps them, by id.
    pub fn luau(&self) -> Value {
        Value::Object(
            self.issues
                .values()
                .map(|issue| (issue.id.clone(), issue_json(issue)))
                .collect(),
        )
    }
}

/// `issue` as the plugin keeps it, with every field filled.
pub fn issue_json(issue: &Issue) -> Value {
    let mut out = json!({
        "id": issue.id,
        "title": format!("issue {}", issue.id),
        "description": "",
        "criteria": [],
        "type": issue.kind,
        "priority": issue.priority,
        "column": issue.column,
        "maker": "person",
        "runs": [],
        "labels": [],
        "comments": [],
        "links": issue.links.iter().map(|(id, kind)| json!({ "id": id, "kind": kind })).collect::<Vec<_>>(),
        "created": issue.created,
        "updated": issue.created,
    });
    if issue.column == "done" {
        out["closed"] = json!(issue.created + 1);
        out["close_reason"] = json!("done");
    }
    out
}

/// A graph of one to `most` issues: priorities, ages that tie, columns,
/// epics, and links of every kind between them, cycles of `blocks`
/// among them.
pub fn graph(tc: &TestCase, most: usize) -> Model {
    let n: usize = tc.draw(gs::integers().min_value(1).max_value(most));
    let mut model = Model::default();
    for at in 0..n {
        let id = format!("is-{at:04x}");
        let kind = tc.draw(gs::sampled_from(TYPES.to_vec()));
        let column = tc.draw(gs::sampled_from(COLUMNS.to_vec()));
        model.issues.insert(
            id.clone(),
            Issue {
                id,
                kind: kind.to_owned(),
                priority: tc.draw(gs::integers().min_value(0).max_value(4)),
                column: column.to_owned(),
                created: tc.draw(gs::integers().min_value(0).max_value(5)),
                links: Vec::new(),
            },
        );
    }
    let ids: Vec<String> = model.issues.keys().cloned().collect();
    let links: usize = tc.draw(gs::integers().max_value(n * 2));
    for _ in 0..links {
        let from = tc.draw(gs::sampled_from(ids.clone()));
        let on = tc.draw(gs::sampled_from(ids.clone()));
        let kind = tc.draw(gs::sampled_from(KINDS.to_vec()));
        if from == on {
            continue;
        }
        let issue = model.issues.get_mut(&from).unwrap();
        let link = (on, kind.to_owned());
        if !issue.links.contains(&link) {
            issue.links.push(link);
        }
    }
    model
}

/// The plugin's Luau, to call its modules.
pub struct Luau {
    modules: Arc<Modules>,
}

impl Luau {
    pub fn new() -> Self {
        let files = heiko_luau_plugins_host::built_in::files(
            heiko_luau_plugins::names::ISSUES,
        )
        .unwrap();
        Self {
            modules: Arc::new(files.modules().unwrap()),
        }
    }

    /// What `body`, Luau with `input` decoded as its local `input`,
    /// returns; or why it failed.
    pub fn eval(&self, body: &str, input: &Value) -> Result<Value, String> {
        let script = format!(
            "local graph = require(\"graph\")\n\
             local beads = require(\"beads\")\n\
             local input = json.decode({})\n\
             {body}",
            long_string(&input.to_string())
        );
        block_on_io(evaluate(
            heiko_luau_plugins::names::ISSUES,
            self.modules.clone(),
            script,
            Duration::from_secs(10),
            CancellationToken::new(),
        ))
    }

    pub fn call(&self, body: &str, input: &Value) -> Value {
        self.eval(body, input)
            .unwrap_or_else(|error| panic!("{body}: {error}"))
    }
}

/// `value` as a list of texts: an empty Luau table comes as either.
pub fn texts(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_str().unwrap().to_owned())
            .collect(),
        Value::Object(map) if map.is_empty() => Vec::new(),
        other => panic!("not a list: {other}"),
    }
}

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
        use heiko_luau_plugins_host::runtime::{Context, NoReach, StoreRef};
        let context = Context {
            run: json!({ "id": run, "kind": "chat", "project": "home", "repos": [{ "id": "home", "name": "home", "path": "/home" }], "model": "m", "turn": 1 }),
            project: json!({ "id": "home", "name": "Home", "repos": [{ "id": "home", "name": "home", "path": "/home" }] }),
            now: json!({ "unix": now, "iso": "", "weekday": "Monday" }),
            settings: json!({}),
            state: json!({}),
            secrets: None,
            store: Some(StoreRef(store.clone())),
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

    pub async fn tool(
        &self,
        store: &Arc<heiko_luau_plugins_host::store::Kv>,
        run: &str,
        now: i64,
        name: &str,
        args: Value,
    ) -> Result<Value, String> {
        self.call(
            store,
            run,
            now,
            heiko_luau_plugins_host::runtime::Hook::Tool(name.into()),
            args,
        )
        .await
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
