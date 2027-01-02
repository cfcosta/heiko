//! Hear how the prompts do on real requests. The same words go to a lead
//! on an empty desk and everything that happens stays in a folder, so
//! two versions of the prompts can be read side by side.
//!
//! HEIKO_LIVE_CHATGPT_DIR points at a Heiko account store,
//! HEIKO_LIVE_OUTPUT_DIR at a folder for the results, HEIKO_LIVE_MODEL
//! selects the lead's model and HEIKO_LIVE_SCENE one scene by name.

use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use heiko_agent::{agent::Agent, limits::Limits};
use heiko_ai::{
    chatgpt::{ChatGpt, Store},
    client::OpenAi,
};
use heiko_ui::host::Host;
use serde_json::json;

use super::{AgentId, NAME};
use crate::common::host::{host_in, runtime};

/// Longer than a batch of messages between agents waits.
const QUIET: Duration = Duration::from_secs(40);
const STEP: Duration = Duration::from_secs(900);

enum Say {
    /// In the lead's own chat.
    Lead(&'static str),
    /// In the chat of the app that changed last.
    App(&'static str),
}

const SCENES: &[(&str, &[Say])] = &[
    (
        "company",
        &[
            Say::Lead(
                "we are going to build a development company. hire a chief \
                 of staff, and delegate to it the task of hiring a \
                 development team",
            ),
            Say::Lead(
                "cool, I also would like to see a dashboard to understand \
                 how the company is doing",
            ),
            Say::Lead(
                "cool, I was thinking that we could create a company, we \
                 already have the team",
            ),
        ],
    ),
    (
        "invoices",
        &[
            Say::Lead("what is 15% of 240?"),
            Say::Lead(
                "I keep losing track of which clients still owe me money",
            ),
            Say::App("can I also see who is late at a glance?"),
        ],
    ),
];

#[test]
#[ignore = "uses a real signed-in ChatGPT plan"]
fn rehearse() {
    let var = |name: &str| std::env::var(name).ok();
    let out = PathBuf::from(
        var("HEIKO_LIVE_OUTPUT_DIR").expect("Set HEIKO_LIVE_OUTPUT_DIR"),
    );
    let accounts = PathBuf::from(
        var("HEIKO_LIVE_CHATGPT_DIR").expect("Set HEIKO_LIVE_CHATGPT_DIR"),
    );
    let model =
        var("HEIKO_LIVE_MODEL").unwrap_or_else(heiko_agents::default_model);
    let only = var("HEIKO_LIVE_SCENE");
    for (name, steps) in SCENES {
        if only.as_deref().is_none_or(|only| only == *name) {
            play(&out.join(name), &accounts, &model, steps);
        }
    }
}

fn play(data: &std::path::Path, accounts: &Path, model: &str, steps: &[Say]) {
    std::fs::create_dir_all(data).unwrap();
    let rt = runtime();
    let agent = rt.block_on(async {
        let store = Store::at(accounts);
        let account = store
            .active_async()
            .await
            .expect("Cannot read the account")
            .expect("No active account");
        Agent::new(OpenAi::chatgpt(ChatGpt::new(store), account))
    });
    let agent = agent.name("coder").limits(
        Limits::default()
            .max_turns(40)
            .timeout(Duration::from_secs(600)),
    );
    let store = rt
        .block_on(heiko_store_sqlite::open(data.join("runs.db")))
        .unwrap();
    let (host, events) = host_in(data, rt, store, agent);
    // A fresh host makes its own lead. Only the model is chosen here.
    let catalog = host.block_on(host.catalog());
    let team = catalog.plugin_data[NAME].get::<heiko_agents::Overview>();
    let lead: AgentId = team.agents[0].id;
    for (field, value) in [("model", model), ("effort", "medium")] {
        host.block_on(host.plugin_act(
            NAME,
            json!({"act": "for", "agent": lead, "operation": {
                "configure": {"field": field, "value": value},
            }}),
        ))
        .unwrap();
    }
    let (host, channels) = host.drive(events);
    let _stop = channels.closed.clone().drop_guard();
    for (at, step) in steps.iter().enumerate() {
        let started = Instant::now();
        let message = match step {
            Say::Lead(text) => {
                json!({"act":"for","agent":lead,"operation":{"say":text}})
            }
            Say::App(text) => {
                let catalog = host.block_on(host.catalog());
                let team =
                    catalog.plugin_data[NAME].get::<heiko_agents::Overview>();
                let Some(app) = team.apps.last() else {
                    println!("step {at} · there is no app to talk in");
                    continue;
                };
                json!({"act": "app", "say": {
                    "app": app.target.app, "text": text,
                }})
            }
        };
        host.block_on(host.plugin_act(NAME, message)).unwrap();
        let ended = host.block_on(quiet(&host));
        println!("step {at} · {:?} · settled {ended}", started.elapsed());
    }
}

/// Whether everyone stopped before the step ran out of time.
async fn quiet(host: &Host) -> bool {
    let end = Instant::now() + STEP;
    let mut since = Instant::now();
    while Instant::now() < end {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let runs = host.history().await.unwrap();
        if runs.is_empty() || runs.iter().any(|run| host.is_running(&run.id)) {
            since = Instant::now();
        }
        if since.elapsed() > QUIET {
            return true;
        }
    }
    false
}
