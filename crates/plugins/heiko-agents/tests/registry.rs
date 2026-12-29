//! Only an explicitly installed and tested package can drive an agent.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, sync::Arc};

use heiko_agents::{
    AgentId,
    Agents,
    Settings,
    clock::FakeClock,
    registry::{Registry, Rule, Source},
    roster::Roster,
};
use heiko_ui_plugin::agents::Directory;

const EVENING: &str = r#"
local heiko = require("heiko")
return heiko.agent {
  triggers = { evening = { at = "18:00" }, hello = { command = "hello" } },
}
"#;

const HOURLY: &str = r#"
local heiko = require("heiko")
return heiko.agent { triggers = { hourly = { every = "1h" } },
}
"#;

const PASSING: &str = r#"
local heiko = require("heiko")
local t = heiko.test
t.case("it has triggers", function() t.equal(#t.agent({}):describe().triggers > 0, true) end)
"#;

const FAILING: &str = r#"
local heiko = require("heiko")
local t = heiko.test
t.case("it has none", function() t.equal(#t.agent({}):describe().triggers, 0) end)
"#;

struct Fixture {
    registry: Registry,
    id: AgentId,
    agents: Agents,
}

fn source(entry: &str, test: &str) -> Source {
    std::collections::BTreeMap::from([
        (heiko_agents::ENTRY.to_owned(), entry.to_owned()),
        ("tests/basic.luau".into(), test.to_owned()),
    ])
    .try_into()
    .unwrap()
}

impl Fixture {
    async fn open(home: &Path) -> Self {
        let agents = Agents::at(
            home.to_owned(),
            home.to_owned(),
            crate::common::SimpleHost::new(&home.join("config")),
            Arc::new(FakeClock::new(1_000, 0)),
        )
        .await
        .unwrap();
        let roster = agents.roster();
        let id = match roster.list().first() {
            Some(profile) => profile.id,
            None => {
                roster
                    .create(
                        "greet".to_owned().try_into().unwrap(),
                        "Welcome new users".to_owned().try_into().unwrap(),
                        [].into(),
                        Settings::default(),
                    )
                    .await
                    .unwrap()
                    .id
            }
        };
        Self {
            registry: agents.registry().clone(),
            id,
            agents,
        }
    }

    async fn publish(&self, entry: &str, test: &str) -> anyhow::Result<()> {
        crate::common::publish(&self.agents, self.id, source(entry, test)).await
    }

    fn triggers(&self) -> Vec<String> {
        self.registry
            .live(self.id)
            .map(|live| {
                live.declared
                    .triggers
                    .iter()
                    .map(|trigger| trigger.name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[test]
fn a_failed_test_keeps_the_last_working_program_after_a_restart() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        f.publish(EVENING, PASSING).await.unwrap();
        assert_eq!(f.triggers(), ["evening", "hello"]);
        assert_eq!(
            f.registry.live(f.id).unwrap().declared.triggers[1].kind,
            Rule::Command {
                command: "hello".into(),
                hint: None
            }
        );
        let failed = f.publish(HOURLY, FAILING).await.unwrap_err().to_string();
        assert!(failed.contains("it has none"), "{failed}");
        assert_eq!(f.triggers(), ["evening", "hello"]);
        let restored = Fixture::open(home.path()).await;
        assert_eq!(restored.id, f.id);
        assert_eq!(restored.triggers(), ["evening", "hello"]);
        assert_eq!(restored.agents.overview().await.agents[0].queued, 0);
        restored.publish(HOURLY, PASSING).await.unwrap();
        assert_eq!(restored.triggers(), ["hourly"]);
    });
}

#[test]
fn an_agent_can_have_no_program_and_never_discovers_one_from_disk() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let path = f.agents.roster().home(f.id).unwrap();
        tokio::fs::write(path.join("agent.luau"), EVENING)
            .await
            .unwrap();
        let f = Fixture::open(home.path()).await;
        let agents = f.registry.agents();
        let read = &agents[&f.id];
        assert!(read.live().is_none());
        assert_eq!(read.error(), None);
        assert!(f.publish("return heiko.agent {", PASSING).await.is_err());
        let next = Fixture::open(home.path()).await;
        assert!(next.registry.live(next.id).is_none());
        assert_eq!(next.registry.agents()[&next.id].error(), None);
        assert_eq!(next.agents.overview().await.agents[0].queued, 0);
    });
}

#[test]
fn another_valid_package_cannot_replace_the_selected_bytes() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        f.publish(EVENING, PASSING).await.unwrap();
        let file = std::fs::read_dir(home.path().join("packages"))
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.is_file())
            .unwrap();
        tokio::fs::write(
            file,
            serde_json::to_vec(&source(HOURLY, PASSING)).unwrap(),
        )
        .await
        .unwrap();
        let next = Fixture::open(home.path()).await;
        assert!(next.registry.live(next.id).is_none());
        assert_eq!(
            next.registry.agents()[&next.id].error(),
            Some("installed agent package changed")
        );
        next.publish(EVENING, PASSING).await.unwrap();
        assert_eq!(
            Fixture::open(home.path()).await.triggers(),
            ["evening", "hello"]
        );
    });
}

#[test]
fn only_a_committed_selection_can_change_the_live_definition() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        f.publish(EVENING, PASSING).await.unwrap();
        let inbox = home.path().join(format!("agents/{}.json", f.id));
        let saved = inbox.with_extension("backup");
        tokio::fs::rename(&inbox, &saved).await.unwrap();
        tokio::fs::create_dir(&inbox).await.unwrap();
        assert!(f.publish(HOURLY, PASSING).await.is_err());
        assert_eq!(f.triggers(), ["evening", "hello"]);
        tokio::fs::remove_dir(&inbox).await.unwrap();
        tokio::fs::rename(&saved, &inbox).await.unwrap();
        let restored = Fixture::open(home.path()).await;
        assert_eq!(restored.triggers(), ["evening", "hello"]);
        restored.publish(HOURLY, PASSING).await.unwrap();
        assert_eq!(restored.triggers(), ["hourly"]);
    });
}

#[test]
fn a_page_sees_a_rename_without_a_roster_refresh_or_a_new_store() {
    heiko_testing::block_on_io(async {
        use heiko_luau_plugins::{
            registry::{Registry as Plugins, Setup},
            runtime::{Files, Manifest, load},
        };
        use heiko_ui_plugin::{Services, services::names};
        use serde_json::json;

        let home = tempfile::tempdir().unwrap();
        let roster =
            Roster::open(home.path().join("roster.json")).await.unwrap();
        let register = || {
            roster.create(
                "greet".to_owned().try_into().unwrap(),
                "Welcome new users".to_owned().try_into().unwrap(),
                [].into(),
                Settings::default(),
            )
        };
        let profile = register().await.unwrap();
        let id = profile.id.scope();
        let package=Files{
        manifest:Manifest::parse(&Manifest::text("notes","Personal notes")).unwrap(),
        source:r#"
            local heiko = require("heiko")
            local store = heiko.cmd.store
            return heiko.plugin({
                uses = {store=true},
                owner_data = function(_,_,env)
                    return {label=env.owner.name, memo=heiko.await(store.get("memo"))}
                end,
                actions = { save=function(args) heiko.give(store.put("memo", args.memo)) end }
            })
        "#.into(),
        ..Files::named("notes")
    };
        let loaded = load("notes", package).await.unwrap();
        let registry = Plugins::at(
            home.path().join("plugins"),
            home.path().join("disabled.json"),
            || {},
            Setup {
                built_in: vec![loaded],
                ..Default::default()
            },
        );
        registry.load_built_in().await;
        registry.bind_services(&Services::default().offer(
            names::AGENT_DIRECTORY,
            Arc::new(roster.clone()) as Arc<dyn Directory>,
        ));
        registry
            .page_action(
                "notes",
                heiko_luau_plugins::Scope::Owner(id),
                "save",
                json!({"memo":"private"}),
                None,
                None,
            )
            .await
            .unwrap();
        let before = registry.owner_data(id).await;
        assert_eq!(
            before.0["notes"],
            json!({"label":"greet","memo":"private"})
        );
        roster
            .rename(profile.id, "welcome".to_owned().try_into().unwrap())
            .await
            .unwrap();
        let replacement = register().await.unwrap();
        let renamed = registry.owner_data(id).await;
        assert_eq!(
            renamed.0["notes"],
            json!({"label":"welcome","memo":"private"})
        );
        let fresh = registry.owner_data(replacement.id.scope()).await;
        assert_eq!(fresh.0["notes"]["label"], "greet");
        assert!(fresh.0["notes"]["memo"].is_null());
    });
}

mod apps;
