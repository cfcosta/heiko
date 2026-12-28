//! heiko-schedule through the real host (ADR 0050, gap D): a chat's tool
//! keeps a wake-up in its project's store and the job, which is in no
//! project, wakes the chats of every project on theirs, in the host's
//! local time, letting go of each store first. Its
//! Luau tests and fixtures are `heiko-plugin test`'s (ADR 0053).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{Arc, Mutex};

use heiko_luau_plugins::{
    runtime::{Context, Hook, JobRef, Loaded, NoReach, StoreRef, load},
    store::Stores,
};
use heiko_testing::block_on_io;
use heiko_ui_plugin::{Conversations, Turn, Waking, registry::HostFuture};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

fn loaded() -> Loaded {
    let files = heiko_luau_plugins::built_in::files(
        heiko_luau_plugins::names::SCHEDULE,
    )
    .unwrap();
    block_on_io(load(heiko_luau_plugins::names::SCHEDULE, files)).unwrap()
}

/// Chats that keep what woke them, and whose turn, as a real one does,
/// opens the plugin's store in the chat's project as it starts.
struct Chats {
    stores: Arc<Stores>,
    woken: Mutex<Vec<(String, String)>>,
}

/// The projects, each with one chat: `r-<project>`.
const PROJECTS: [&str; 2] = [
    "agent-0199b283-f06a-722b-8c75-476700ee0003",
    "agent-0199b283-f06a-722b-8c75-476700ee0004",
];

fn chat_of(project: &str) -> String {
    format!("r-{project}")
}

fn project_of(run: &str) -> &'static str {
    PROJECTS
        .into_iter()
        .find(|project| chat_of(project) == run)
        .expect("a chat of one of the projects")
}

/// What a chat's hook has in `project`: its run, its project and its
/// store there.
fn in_chat(project: &str, now: &Value, kv: StoreRef) -> Context {
    Context {
        run: json!({
            "id": chat_of(project), "kind": "chat", "project": project,
            "call": "call_1",
        }),
        project: json!({ "id": project, "name": "Home" }),
        now: now.clone(),
        settings: json!({}),
        state: json!({}),
        secrets: None,
        store: Some(kv),
        app_store: None,
        search: None,
        app_search: None,
        job: None,
    }
}

impl Conversations for Chats {
    fn running(&self, _run: &str) -> bool {
        false
    }

    fn turn(
        &self,
        _turn: Turn,
    ) -> HostFuture<'_, anyhow::Result<heiko_ui_plugin::Waking>> {
        Box::pin(async { Ok(heiko_ui_plugin::Waking::Started) })
    }

    fn wake(
        &self,
        run: &str,
        text: String,
    ) -> HostFuture<'_, anyhow::Result<Waking>> {
        let project = project_of(run);
        self.woken.lock().unwrap().push((run.to_owned(), text));
        Box::pin(async move {
            let kv = self
                .stores
                .of(
                    heiko_luau_plugins::names::SCHEDULE,
                    project.parse::<heiko_ui_plugin::OwnerId>().unwrap(),
                )
                .await
                .map_err(anyhow::Error::msg)?;
            drop(kv.session().await);
            Ok(Waking::Started)
        })
    }
}

/// `hook` with `input`: its value, after its store writes are kept.
fn call(loaded: &Loaded, hook: Hook, input: Value, context: &Context) -> Value {
    let outcome = block_on_io(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(20),
            loaded.call(
                &hook,
                input,
                context,
                Arc::new(NoReach),
                CancellationToken::new(),
            ),
        )
        .await
        .expect("the hook ends")
    });
    assert_eq!(outcome.error, None, "{hook:?}");
    outcome.value
}

#[test]
fn chats_of_two_projects_are_woken_on_their_own_notes_through_the_host() {
    let loaded = loaded();
    let stores = Arc::new(Stores::memory());
    let now = heiko_luau_plugins::agent::now();
    let unix = now["unix"].as_i64().unwrap();
    let local = |at: i64| heiko_clock::local(&heiko_clock::SystemClock, at);
    let mut kept = Vec::new();
    for project in PROJECTS {
        let kv = block_on_io(stores.of(
            heiko_luau_plugins::names::SCHEDULE,
            project.parse::<heiko_ui_plugin::OwnerId>().unwrap(),
        ))
        .unwrap();
        // The same name in each project, with a note of its own.
        let answer = call(
            &loaded,
            Hook::Tool("schedule".into()),
            json!({ "name": "recheck", "note": format!("Did {project} merge?"), "in": "2h" }),
            &in_chat(project, &now, StoreRef(kv.clone())),
        );
        // What the model reads; the step reads the reply's data.
        assert_eq!(
            answer["heiko_reply"]["text"],
            json!(format!(
                "Scheduled `recheck` for {}. This chat wakes then with your note.",
                local(unix + 7200)
            ))
        );
        // Each project's store holds its own chat's wake-up, alone.
        let held = block_on_io(kv.everything()).unwrap();
        assert_eq!(held.len(), 1, "{held:?}");
        assert!(
            held.contains_key(&format!("wake/{}/recheck", chat_of(project))),
            "{held:?}"
        );
        kept.push(kv);
    }
    let mut listed =
        block_on_io(stores.owners_of(heiko_luau_plugins::names::SCHEDULE));
    listed.sort();
    assert_eq!(
        listed,
        PROJECTS.map(|key| key.parse::<heiko_ui_plugin::OwnerId>().unwrap())
    );
    // Two hours on: both came due.
    let mut later = heiko_luau_plugins::agent::at(unix + 7200);
    later["local"] = json!(local(unix + 7200));
    let chats = Arc::new(Chats {
        stores: stores.clone(),
        woken: Mutex::default(),
    });
    let in_job = Context {
        run: json!({}),
        project: Value::Null,
        now: later,
        settings: json!({}),
        state: json!({}),
        secrets: None,
        store: None,
        app_store: None,
        search: None,
        app_search: None,
        job: Some(JobRef {
            stores: stores.clone(),
            searches: None,
            conversations: Some(chats.clone()),
        }),
    };
    call(&loaded, Hook::Job("wake".into()), Value::Null, &in_job);
    let mut woken = chats.woken.lock().unwrap().clone();
    woken.sort();
    let expected: Vec<(String, String)> = PROJECTS
        .into_iter()
        .map(|project| {
            (
                chat_of(project),
                format!(
                    "[scheduled · recheck · {}]\nDid {project} merge?",
                    local(unix + 7200)
                ),
            )
        })
        .collect();
    assert_eq!(woken, expected);
    for kv in kept {
        let left = block_on_io(kv.everything()).unwrap();
        assert!(left.is_empty(), "{left:?}");
    }
}
