//! Each agent's versions, read from its trunk (ADR 0037): a passing
//! version is live at once; one that fails leaves the one before live
//! and tells the agent, once.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, sync::Arc};

use heiko_agents::{
    TriggerKind,
    clock::FakeClock,
    event::{Event, Kind},
    registry::{Registry, VERSION_TRIGGER},
};
use heiko_testing::block_on_io;
use heiko_vcs::{Checkout, CheckoutRepo, Identity, JjRepository, JjVcs};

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

/// A repository for the agent `greet` whose trunk holds `agent` and,
/// when given, a test.
fn checkout(
    home: &Path,
    n: usize,
    agent: Option<&str>,
    test: Option<&str>,
) -> (JjRepository, String) {
    let mut files = vec![(
        "AGENTS.md".to_owned(),
        "# greet\n\nGreets people.\n".to_owned(),
    )];
    if let Some(agent) = agent {
        files.extend(heiko_agents::package("greet", agent));
    }
    if let Some(test) = test {
        files.push(("tests/basic.luau".to_owned(), test.to_owned()));
    }
    let repo = CheckoutRepo::init(
        home.join(format!("v{n}")),
        Identity::default(),
        &files,
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    (
        JjRepository::new(Checkout::from(repo), Identity::default()),
        trunk,
    )
}

fn open(home: &Path) -> (Registry, Arc<heiko_agents::state::Store>) {
    let store = Arc::new(heiko_agents::state::Store::at(home.join("state")));
    let registry = Registry::at(
        home.join("agents"),
        store.clone(),
        Some(Arc::new(JjVcs {
            identity: Identity::default(),
        })),
        Some(Arc::new(heiko_luau_plugins::LuauPackageRuntime)),
        Arc::new(FakeClock::new(1_000, 0)),
        || {},
    );
    (registry, store)
}

fn pending(store: &heiko_agents::state::Store) -> Vec<Event> {
    block_on_io(store.read("greet", |kept| kept.queue.clone())).unwrap()
}

fn live_triggers(registry: &Registry) -> Vec<String> {
    block_on_io(registry.live("greet"))
        .map(|live| {
            live.declared
                .triggers
                .iter()
                .map(|trigger| trigger.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_passing_version_is_live_and_a_failing_one_keeps_the_one_before() {
    let home = tempfile::tempdir().unwrap();
    let (registry, told) = open(home.path());

    let (v1, trunk1) = checkout(home.path(), 1, Some(EVENING), Some(PASSING));
    block_on_io(registry.reload("greet", &v1, &trunk1));
    assert_eq!(live_triggers(&registry), ["evening", "hello"]);
    let read = block_on_io(registry.agents())["greet"].clone();
    assert_eq!(read.purpose, "The agent greet.");
    assert_eq!(read.error, None);
    assert!(read.versions[0].live);
    assert_eq!(
        block_on_io(registry.live("greet"))
            .unwrap()
            .declared
            .triggers[1]
            .kind,
        TriggerKind::Command {
            command: "hello".into(),
            hint: None
        }
    );
    assert!(pending(&told).is_empty());

    // Its tests fail: the version before stays live, and it hears why.
    let (v2, trunk2) = checkout(home.path(), 2, Some(HOURLY), Some(FAILING));
    block_on_io(registry.reload("greet", &v2, &trunk2));
    assert_eq!(live_triggers(&registry), ["evening", "hello"]);
    let read = block_on_io(registry.agents())["greet"].clone();
    assert_eq!(read.error, None, "a version is live");
    assert_eq!(read.versions.len(), 2);
    assert!(!read.versions[0].live);
    assert_eq!(read.versions[0].error.as_deref(), Some("1 test fails"));
    assert!(read.versions[1].live);
    let events = pending(&told);
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(event.kind, Kind::Version);
    assert_eq!(event.trigger, VERSION_TRIGGER);
    assert_eq!(event.at, 1_000);
    assert_eq!(event.data["failing"][0]["case"], "it has none");

    // Read again, it is not told again.
    block_on_io(registry.reload("greet", &v2, &trunk2));
    assert_eq!(pending(&told).len(), 1);

    // A passing version takes over.
    let (v3, trunk3) = checkout(home.path(), 3, Some(HOURLY), Some(PASSING));
    block_on_io(registry.reload("greet", &v3, &trunk3));
    assert_eq!(live_triggers(&registry), ["hourly"]);
}

#[test]
fn a_version_that_does_not_load_says_why() {
    let home = tempfile::tempdir().unwrap();
    let (registry, told) = open(home.path());

    let (v1, trunk) =
        checkout(home.path(), 1, Some("return heiko.agent {"), None);
    block_on_io(registry.reload("greet", &v1, &trunk));
    let read = block_on_io(registry.agents())["greet"].clone();
    assert!(read.live.is_none());
    assert!(read.error.is_some(), "{read:?}");
    assert_eq!(pending(&told).len(), 1);

    // Its name must be its repository's.
    let other = CheckoutRepo::init(
        home.path().join("v2"),
        Identity::default(),
        &heiko_agents::package("other", EVENING),
    )
    .unwrap();
    let trunk = other.trunk().unwrap();
    let v2 = JjRepository::new(Checkout::from(other), Identity::default());
    block_on_io(registry.reload("greet", &v2, &trunk));
    let error = block_on_io(registry.agents())["greet"]
        .error
        .clone()
        .unwrap();
    assert!(error.contains("its repository is `greet`"), "{error}");

    // A restart does not tell it again about a version it heard of.
    let (restarted, told_again) = open(home.path());
    block_on_io(restarted.reload("greet", &v2, &trunk));
    assert_eq!(pending(&told_again), pending(&told));
}

#[test]
fn an_agent_with_no_agent_luau_yet_is_waiting() {
    let home = tempfile::tempdir().unwrap();
    let (registry, told) = open(home.path());
    let (v1, trunk) = checkout(home.path(), 1, None, None);
    block_on_io(registry.reload("greet", &v1, &trunk));
    let read = block_on_io(registry.agents())["greet"].clone();
    assert!(read.live.is_none());
    assert_eq!(read.error, None);
    assert!(read.versions.is_empty());
    assert_eq!(read.purpose, "Greets people.");
    assert!(pending(&told).is_empty());
}

#[test]
fn a_scan_reads_every_agent_in_its_directory() {
    let home = tempfile::tempdir().unwrap();
    let (registry, _) = open(home.path());
    let agents = home.path().join("agents");
    CheckoutRepo::init(
        agents.join("greet"),
        Identity::default(),
        &[
            (
                "heiko.toml".to_owned(),
                heiko_luau_plugins::runtime::Manifest::text("greet", "Greets."),
            ),
            ("src/agent.luau".to_owned(), EVENING.to_owned()),
            ("tests/basic.luau".to_owned(), PASSING.to_owned()),
        ],
    )
    .unwrap();
    // Not an agent's name: left alone.
    std::fs::create_dir_all(agents.join("Not An Agent")).unwrap();
    block_on_io(registry.scan());
    let names: Vec<String> =
        block_on_io(registry.agents()).into_keys().collect();
    assert_eq!(names, ["greet"]);
    assert_eq!(live_triggers(&registry), ["evening", "hello"]);

    std::fs::remove_dir_all(agents.join("greet")).unwrap();
    block_on_io(registry.scan());
    assert!(block_on_io(registry.agents()).is_empty());
}

#[test]
fn only_a_committed_selection_can_change_the_live_definition() {
    let home = tempfile::tempdir().unwrap();
    let (registry, store) = open(home.path());
    let (original, initial) =
        checkout(home.path(), 1, Some(EVENING), Some(PASSING));
    block_on_io(registry.reload("greet", &original, &initial));
    assert_eq!(live_triggers(&registry), ["evening", "hello"]);
    let (update, candidate) =
        checkout(home.path(), 2, Some(HOURLY), Some(PASSING));
    let (bad, rejected) = checkout(home.path(), 3, Some(HOURLY), Some(FAILING));

    let inbox = home.path().join("state/greet.json");
    let saved = inbox.with_extension("backup");
    std::fs::rename(&inbox, &saved).unwrap();
    std::fs::create_dir(&inbox).unwrap();
    block_on_io(registry.reload("greet", &update, &candidate));
    assert_eq!(live_triggers(&registry), ["evening", "hello"]);
    block_on_io(registry.reload("greet", &bad, &rejected));
    assert!(pending(&store).is_empty());
    std::fs::remove_dir(&inbox).unwrap();
    std::fs::rename(&saved, &inbox).unwrap();

    block_on_io(registry.reload("greet", &bad, &rejected));
    assert_eq!(pending(&store).len(), 1);
    block_on_io(store.update("greet", |kept| kept.queue.clear())).unwrap();
    let (restarted, inboxes) = open(home.path());
    block_on_io(restarted.reload("greet", &bad, &rejected));
    assert!(
        pending(&inboxes).is_empty(),
        "a consumed report was sent twice"
    );
    block_on_io(restarted.reload("greet", &update, &candidate));
    assert_eq!(live_triggers(&restarted), ["hourly"]);
}
