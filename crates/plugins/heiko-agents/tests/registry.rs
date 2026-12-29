//! Only an explicitly installed and tested package can drive an agent.
//! Publication and a rejection report survive a host restart together.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, sync::Arc};

use heiko_agents::{
    AgentId,
    Settings,
    TriggerKind,
    clock::FakeClock,
    event::{Event, Kind},
    registry::{Registry, Source, VERSION_TRIGGER},
    roster::Roster,
    state::Store,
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
    store: Arc<Store>,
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
        let roster = Roster::open(home.join("roster.json")).await.unwrap();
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
        let store = Arc::new(Store::at(home.join("state")));
        let registry = Registry::at(
            home.join("packages"),
            roster,
            store.clone(),
            crate::common::default_luau_packages(),
            Arc::new(FakeClock::new(1_000, 0)),
            || {},
        );
        registry.restore().await;
        Self {
            registry,
            id,
            store,
        }
    }

    async fn pending(&self) -> Vec<Event> {
        self.store
            .read(self.id, |kept| kept.waiting.clone())
            .await
            .unwrap()
    }

    async fn install(&self, entry: &str, test: &str) -> heiko_agents::Version {
        self.registry
            .install(self.id, source(entry, test))
            .await
            .unwrap()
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
        let version = f.install(EVENING, PASSING).await;
        assert!(version.active(), "{version:?}");
        assert_eq!(f.triggers(), ["evening", "hello"]);
        assert_eq!(
            f.registry.live(f.id).unwrap().declared.triggers[1].kind,
            TriggerKind::Command {
                command: "hello".into(),
                hint: None
            }
        );
        assert!(f.pending().await.is_empty());

        let failed = f.install(HOURLY, FAILING).await;
        assert!(!failed.active());
        assert_eq!(failed.failure(), Some("1 test fails"));
        assert_eq!(f.triggers(), ["evening", "hello"]);
        let restored = Fixture::open(home.path()).await;
        assert_eq!(restored.id, f.id);
        let agents = restored.registry.agents();
        let read = &agents[&f.id];
        assert_eq!(read.error(), None);
        assert_eq!(read.versions, [failed, version]);
        assert_eq!(restored.triggers(), ["evening", "hello"]);
        let events = restored.pending().await;
        assert_eq!(events.len(), 1);
        let event = &events[0];
        assert_eq!(event.kind, Kind::Version);
        assert_eq!(event.trigger, VERSION_TRIGGER);
        assert_eq!(event.at, 1_000);
        assert_eq!(event.data["failing"][0]["case"], "it has none");
        restored
            .store
            .update(f.id, |kept| kept.waiting.clear())
            .await
            .unwrap();
        let next = Fixture::open(home.path()).await;
        assert!(!next.install(HOURLY, FAILING).await.active());
        assert!(
            next.pending().await.is_empty(),
            "a consumed report was sent twice"
        );
        assert!(next.install(HOURLY, PASSING).await.active());
        assert_eq!(next.triggers(), ["hourly"]);
    });
}

#[test]
fn an_agent_can_have_no_program_and_never_discovers_one_from_disk() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("agents/greet/src");
        tokio::fs::create_dir_all(&path).await.unwrap();
        tokio::fs::write(path.join("agent.luau"), EVENING)
            .await
            .unwrap();
        let f = Fixture::open(home.path()).await;
        let agents = f.registry.agents();
        let read = &agents[&f.id];
        assert!(read.live().is_none());
        assert_eq!(read.error(), None);
        assert!(read.versions.is_empty());
        assert!(f.pending().await.is_empty());
        let rejected = f.install("return heiko.agent {", PASSING).await;
        assert!(!rejected.active());
        assert!(rejected.failure().is_some());
        let next = Fixture::open(home.path()).await;
        assert!(next.registry.live(next.id).is_none());
        assert_eq!(
            next.registry.agents()[&next.id].error(),
            rejected.failure()
        );
        assert_eq!(next.pending().await.len(), 1);
    });
}

#[test]
fn another_valid_package_cannot_replace_the_selected_bytes() {
    heiko_testing::block_on_io(async {
        let home = tempfile::tempdir().unwrap();
        let f = Fixture::open(home.path()).await;
        let good = f.install(EVENING, PASSING).await;
        let file = home.path().join(format!("packages/{}.json", good.revision));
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
        assert!(next.install(EVENING, PASSING).await.active());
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
        assert!(f.install(EVENING, PASSING).await.active());
        let inbox = home.path().join(format!("state/{}.json", f.id));
        let saved = inbox.with_extension("backup");
        tokio::fs::rename(&inbox, &saved).await.unwrap();
        tokio::fs::create_dir(&inbox).await.unwrap();
        for tests in [PASSING, FAILING] {
            assert!(
                f.registry
                    .install(f.id, source(HOURLY, tests))
                    .await
                    .is_err()
            );
            assert_eq!(f.triggers(), ["evening", "hello"]);
            assert!(f.pending().await.is_empty());
        }
        tokio::fs::remove_dir(&inbox).await.unwrap();
        tokio::fs::rename(&saved, &inbox).await.unwrap();
        assert!(!f.install(HOURLY, FAILING).await.active());
        assert_eq!(f.pending().await.len(), 1);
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
