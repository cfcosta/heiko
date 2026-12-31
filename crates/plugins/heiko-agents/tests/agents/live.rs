//! Opt in with HEIKO_LIVE_CHATGPT_DIR pointing to a signed-in
//! Heiko ChatGPT store and optionally HEIKO_LIVE_MODEL. To inspect the
//! synthetic workspace afterwards, set HEIKO_LIVE_OUTPUT_DIR to a private
//! directory for the two app snapshots and their tested source files.
//! cargo test -p heiko-agents --test tests agents::live::build_an_app -- --ignored --exact --nocapture

use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use heiko_agent::{agent::Agent, event::StopReason, limits::Limits};
use heiko_agents::{AgentId, Agents, Settings, apps, clock::SystemClock};
use heiko_ai::{
    chatgpt::{AccountStatus, ChatGpt, PlanUsage, Store},
    client::OpenAi,
};
use heiko_codemode::{Codemode, inference_budget};
use heiko_luau_plugins::names::{AGENTS_TOOLS, SKILLS};
use heiko_testing::block_on_io;
use heiko_ui_plugin::{
    RunCtx,
    agents::{
        Actor,
        AgentsControl,
        Command,
        ServerAccess,
        apps::Step,
        authored::Workspace,
    },
    registry::HostFuture,
};
use serde_json::Value;

use super::{local_plugin, local_registry};
use crate::common::Host;

const TIMEOUT: Duration = Duration::from_secs(300);
const REQUEST: &str = "Build me a Customers app for companies I work with. \
    For now just give me Customers and Follow-ups. I want to enter a company, \
    contact, stage, deal value and follow-up date. Start empty, test and \
    publish it. Then use the form to add Orbit, contact Lea Chen, proposal \
    stage, $18,400, follow up today. Keep it simple. No pipeline page yet.";

const FOLLOW_UP: &str = "Please add a Pipeline page to my existing Customers \
    app, with a way to move deals between stages. I also want to download \
    my customer list as CSV. Keep my current records and existing pages. \
    Test it and publish it.";

// No personal folders, server grants, background programs or other agents.
struct AppsOnly(Agents);

impl AgentsControl for AppsOnly {
    fn inbox(
        &self,
        _: AgentId,
    ) -> HostFuture<'_, anyhow::Result<Option<heiko_agent::tool::RunId>>> {
        Box::pin(async { Ok(None) })
    }

    fn home(&self, _: AgentId) -> Option<PathBuf> {
        None
    }

    fn server_access(&self, _: AgentId) -> Option<ServerAccess> {
        None
    }

    fn call<'a>(
        &'a self,
        actor: Actor,
        step: Option<Step>,
        command: Command,
    ) -> HostFuture<'a, Result<Value, String>> {
        Box::pin(async move {
            match command {
                Command::App(_)
                | Command::Workspace(
                    Workspace::List | Workspace::Application(..),
                ) => self.0.downgrade().call(actor, step, command).await,
                _ => Err("Only local apps are enabled for this session".into()),
            }
        })
    }
}

async fn provider() -> OpenAi {
    let dir = std::env::var_os("HEIKO_LIVE_CHATGPT_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .expect("Set HEIKO_LIVE_CHATGPT_DIR to your Heiko account directory");
    let store = Store::at(dir);
    let account = store
        .active_async()
        .await
        .ok()
        .flatten()
        .expect("No active account");
    let status = store
        .load_async(&account)
        .await
        .ok()
        .map(|account| account.status());
    assert_eq!(
        status,
        Some(AccountStatus::SignedIn(PlanUsage::Enabled)),
        "Use a Heiko account signed in for plan inference"
    );
    // The standard provider owns token refresh. No credentials, profile
    // or account identifiers are made available to the agent.
    OpenAi::chatgpt(ChatGpt::new(store), account)
}

#[test]
#[ignore = "uses a real signed-in ChatGPT plan"]
fn build_an_app() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    let open = || {
        Agents::at(
            root.to_owned(),
            root.join("state"),
            Host::new(&root.join("config")),
            Arc::new(SystemClock),
        )
    };
    let agents = block_on_io(open()).unwrap();
    let owner = block_on_io(agents.roster().create(
        "milo".to_owned().try_into().unwrap(),
        "Help me organize my work.".to_owned().try_into().unwrap(),
        Default::default(),
        Settings::default(),
    ))
    .unwrap();
    let id = owner.id;
    assert!(block_on_io(agents.registry().apps(id)).unwrap().is_empty());
    session(root, agents, REQUEST);
    let first = block_on_io(async {
        let restored = open().await.unwrap();
        let (app, saved) = snapshot(&restored, id, "before").await;
        assert!(!app.view.pages().iter().any(|page| {
            page.title.as_str().to_lowercase().contains("pipeline")
        }));
        assert!(
            saved["data"].to_string().contains("Orbit"),
            "A contact must be stored before the next session"
        );
        (app, saved["data"].clone())
    });
    // A fresh runtime, model conversation and SQLite store must find the
    // app and its records through Milo's durable identity alone.
    session(root, block_on_io(open()).unwrap(), FOLLOW_UP);

    block_on_io(async {
        let restored = open().await.unwrap();
        let registry = restored.registry();
        let (app, saved) = snapshot(&restored, id, "after").await;
        assert_eq!(first.0.target.app, app.target.app);
        assert_ne!(first.0.installation, app.installation);
        assert_eq!(
            first.1, saved["data"],
            "Publishing changed existing records"
        );
        assert!(app.view.pages().iter().any(|page| {
            page.title.as_str().to_lowercase().contains("pipeline")
        }));
        let draft = restored
            .downgrade()
            .call(
                Actor::direct(id),
                None,
                Command::Workspace(Workspace::Application(
                    app.target.app.clone(),
                    heiko_ui_plugin::agents::authored::Edit::Read,
                )),
            )
            .await
            .unwrap();
        assert_eq!(draft["files"], saved["files"]);
        for (path, source) in draft["files"].as_object().unwrap() {
            println!("{path} · {} bytes", source.as_str().unwrap().len());
        }
        let candidate =
            serde_json::from_value(draft["revision"].clone()).unwrap();
        let preview = restored
            .downgrade()
            .call(
                Actor::direct(id),
                None,
                Command::App(apps::Command::Test(candidate)),
            )
            .await
            .expect("The installed app must still pass its tests");
        let tests = preview["tests"].as_array().unwrap();
        assert!(!tests.is_empty());
        let pages = app.view.pages();
        println!("{} · {} passing tests", app.view.title(), tests.len());
        for page in pages {
            println!(
                "  {} · {} fields · {} buttons · {} downloads",
                page.title.as_str(),
                page.inputs().count(),
                page.buttons().count(),
                page.downloads().count()
            );
        }
        assert!(
            pages.len() >= 3
                && pages.iter().any(|p| p.buttons().next().is_some())
        );
        let page = pages
            .iter()
            .position(|p| p.downloads().next().is_some())
            .expect("Missing CSV download");
        let sheet = registry
            .export_app(
                id,
                apps::Export {
                    target: app.target.clone(),
                    page: ((page + 1) as u16).try_into().unwrap(),
                    download: 1.try_into().unwrap(),
                },
            )
            .await
            .expect("The visible download must produce a valid table");
        assert!(sheet.csv().contains("Orbit"));
        println!("CSV header · {:?}", sheet.csv().lines().next().unwrap());
    });
}

fn session(root: &Path, agents: Agents, request: &str) {
    let owner = agents.identity("milo").unwrap();
    let model = std::env::var("HEIKO_LIVE_MODEL")
        .unwrap_or_else(|_| heiko_agents::default_model());
    let registry = local_registry(
        root,
        Arc::new(AppsOnly(agents)),
        &[AGENTS_TOOLS, SKILLS],
    );
    let plugin = local_plugin(registry, &RunCtx::new(owner.into(), &model));

    block_on_io(async move {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let limits = Limits::default()
            .max_turns(16)
            .max_tokens(200_000)
            .timeout(TIMEOUT);
        let codemode = Codemode::default().with_inference_limits(
            inference_budget::Limits {
                max_calls: 0,
                ..Default::default()
            },
        );
        let agent = Agent::new(provider().await)
            .name("milo")
            .model(&model)
            .reasoning(heiko_agents::ReasoningEffort::Medium)
            .instructions(
                "Your name is milo. Your purpose is to help me organize \
                 my work. Only local applications are enabled.",
            )
            .limits(limits)
            .plugin(plugin)
            .plugin(codemode);
        let result = agent
            .run(request, &store)
            .await
            .expect("Start a local session");
        assert_eq!(
            result.stop,
            StopReason::Stop,
            "Live session did not finish normally"
        );
    });
}

async fn snapshot(
    agents: &Agents,
    id: AgentId,
    label: &str,
) -> (apps::App, Value) {
    let registry = agents.registry();
    let apps = registry.apps(id).await.unwrap();
    let [app] = apps.as_slice() else {
        panic!("Expected one published app after restart")
    };
    let saved = registry.read_app(id, &app.target.app).await.unwrap();
    let folder = agents
        .roster()
        .home(id)
        .unwrap()
        .join("apps")
        .join(app.target.app.as_str());
    let output = std::env::var_os("HEIKO_LIVE_OUTPUT_DIR")
        .map(|path| PathBuf::from(path).join(label));
    if let Some(root) = &output {
        tokio::fs::create_dir(root).await.unwrap();
        heiko_ai::files::write_private_async(
            &root.join("app.json"),
            &serde_json::to_vec_pretty(app).unwrap(),
        )
        .await
        .unwrap();
    }
    let files: heiko_ui_plugin::agents::authored::Files<
        heiko_ui_plugin::agents::authored::Application,
    > = serde_json::from_value(saved["files"].clone()).unwrap();
    for (path, source) in files.paths() {
        assert_eq!(
            tokio::fs::read_to_string(folder.join(&path)).await.unwrap(),
            source
        );
        if let Some(root) = &output {
            let file =
                root.join("apps").join(app.target.app.as_str()).join(&path);
            heiko_ai::files::write_private_async(&file, source.as_bytes())
                .await
                .unwrap();
        }
    }
    println!("{label} · {} pages", app.view.pages().len());
    (app.clone(), saved)
}
