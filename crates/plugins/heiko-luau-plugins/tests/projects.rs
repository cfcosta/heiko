//! Local stores belong to one owner. Only a session can grant a checkout.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, sync::Arc};

use hegel::{TestCase, generators as gs};
use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_luau_plugins::{
    agent::{Active, LuauPlugins},
    registry::Registry,
    runtime::JobRef,
    store::Stores,
};
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use heiko_ui_plugin::{OwnerId, RepoCtx, RepoId};
use serde_json::{Value, json};

use crate::common::{
    load_described_plugin,
    memory_store,
    plugin_files,
    run_luau_tests,
    run_with_events,
};

/// A plugin that answers what its hooks are given, keeps a store, starts
/// chats and, as a job, reads its store in every project.
const PROBE: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
local function seen(env)
  return {
    run = env.run,
    project = env.project or json.null,
    roots = heiko.await(cmd.files.roots()),
  }
end
return heiko.plugin({
  uses = { store = true, chats = true, files = { "repository/probe" } },
  project_nav = { label = "Probe", page = "seen", icon = "plug" },
  project_menu = { label = "Probe", page = "seen" },
  pages = { seen = function(params, model, env) return heiko.ui.text(tostring(params.project)) end },
  project_data = function(_, model, env) return seen(env) end,
  recover = function(input, model, env)
    heiko.give(cmd.store.put("recovered", { run = env.run, project = env.project, runs = input.runs }))
  end,
  actions = {
    seen = function(args, model, env) return seen(env) end,
    put_seen = function(args, model, env) heiko.give(cmd.store.put("seen", seen(env))) end,
    put = function(args) heiko.give(cmd.store.put(args.key, args.value)) end,
    drop = function(args) heiko.give(cmd.store.delete(args.key)) end,
    list = function() return heiko.await(cmd.store.list("")) end,
    start = function(args)
      return heiko.await(cmd.chats.start({ project = args.project, repo = args.repo, text = "go", issue = args.issue }))
    end,
    names = function()
      return {
        projects = type(cmd.projects), stores = type(cmd.stores),
        repos = type(cmd.repos),
      }
    end,
  },
  jobs = {
    sweep = {
      every = 3600,
      run = function(_, model)
        local out = {}
        for _, id in ipairs(heiko.await(cmd.projects())) do
          out[id] = heiko.await(cmd.stores(id).list(""))
        end
        model.swept = out
        local ok, why = pcall(heiko.await, { op = "repo_stores", args = {} })
        model.old_stores = { ok = ok, why = tostring(why) }
        ok, why = pcall(heiko.await, { op = "repo_store_get", args = { repo = "p-1", key = "k" } })
        model.old_get = { ok = ok, why = tostring(why) }
        ok, why = pcall(heiko.await, { op = "project_store_get", args = { repo = "p-1", key = "k" } })
        model.old_arg = { ok = ok, why = tostring(why) }
      end,
    },
  },
})
"#;

/// A registry of the one built-in plugin `probe`, with the source
/// `source`.
fn registry_of(home: &Path, source: &str) -> Registry {
    crate::common::registry_with_built_ins(home, &[("probe", source)])
}

fn repo(home: &Path, name: &str) -> RepoCtx {
    RepoCtx {
        id: RepoId(format!("id-{name}")),
        name: name.to_owned(),
        purpose: heiko_ui_plugin::RepoPurpose::Code,
        checkout: home.join("checkouts").join(name),
        dir: home.join("heiko").join(name),
    }
}

const ALPHA: &str = "agent-0199b283-f06a-722b-8c75-476700ee0003";
const BETA: &str = "agent-0199b283-f06a-722b-8c75-476700ee0004";
const STORED: &str = "agent-0199b283-f06a-722b-8c75-476700ee0005";

/// The project metadata is visible. No checkout folder was granted.
fn assert_hook_is_in(seen: &Value, project: &OwnerId) {
    assert_eq!(seen["run"]["project"], project.to_string());
    assert!(seen["run"].get("checkout").is_none());
    assert_eq!(
        seen["project"],
        json!({"id":*project,"name":project.to_string()})
    );
    assert!(seen["roots"].get("repository/probe").is_none(), "{seen}");
}

#[test]
fn opening_an_agents_workspace_cannot_impersonate_it() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry_of(
        home.path(),
        r#"
        local heiko = require("heiko")
        return heiko.plugin({
            uses = { agents = true },
            actions = { send = function()
                return heiko.await(heiko.cmd.agents.send({ to = "review", text = "go" }))
            end },
        })
    "#,
    );
    let error = block_on_io(registry.page_action(
        "probe",
        heiko_luau_plugins::Scope::Owner(ALPHA.parse().unwrap()),
        "send",
        json!({}),
        None,
        None,
    ))
    .unwrap_err();
    assert!(error.to_string().contains("Only a named agent"), "{error}");
}

#[hegel::test(test_cases = 20)]
fn a_page_never_borrows_a_checkout_from_its_owner(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let mut projects = Vec::new();
    for at in 0..count {
        projects.push(
            format!("agent-0199b283-f06a-722b-8c75-476700ee{at:04}")
                .parse::<OwnerId>()
                .unwrap(),
        );
    }
    let registry = registry_of(home.path(), PROBE);
    for project in &projects {
        let kept = block_on_io(registry.project_data(*project));
        assert_hook_is_in(&kept.0["probe"], project);
        assert_eq!(kept.0["probe"]["run"], json!({"project":*project}));
        let acted = block_on_io(registry.page_action(
            "probe",
            heiko_luau_plugins::Scope::Owner(*project),
            "seen",
            json!({}),
            None,
            None,
        ))
        .unwrap();
        assert_hook_is_in(&acted, project);
    }
}

#[test]
fn an_unlisted_owner_still_has_an_isolated_store() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry_of(home.path(), PROBE);
    let unknown = heiko_ui_plugin::agents::AgentId::allocate().scope();
    let never = block_on_io(registry.project_data(unknown));
    let seen = &never.0["probe"];
    assert_eq!(seen["run"]["project"], unknown.to_string(), "{seen}");
    assert_eq!(seen["project"]["id"], unknown.to_string(), "{seen}");
    assert_eq!(seen["project"]["name"], unknown.to_string(), "{seen}");
    assert_eq!(seen["roots"].get("repository/probe"), None, "{seen}");
    // It reaches no repository's folder: not the known project's either.
    let theirs = home.path().join("heiko/one/probe/note.md");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    std::fs::write(&theirs, "theirs").unwrap();
    let probe = registry.plugin("probe", unknown.into()).unwrap();
    let files = registry
        .files_for(&probe.loaded.declaration, Some(unknown))
        .unwrap();
    let own = registry
        .files_for(
            &probe.loaded.declaration,
            Some(
                "agent-0199b283-f06a-722b-8c75-476700ee1001"
                    .parse()
                    .unwrap(),
            ),
        )
        .unwrap();
    let path = json!({ "path": theirs.display().to_string() });
    for scope in [files, own] {
        assert!(block_on_io(scope.call("files_read", &path)).is_err());
    }
}

/// ADR 0075, the store's scope: a plugin's store is one per project, by
/// the project's id. The same key put in two projects from their pages
/// holds each its own value; a job reads each project's through
/// `cmd.projects()` and `cmd.stores(project)`; and the old wire names
/// (`repo_stores`, `repo_store_get`, the argument `repo`) are no
/// commands.
#[test]
fn a_plugins_store_is_one_per_project_by_id() {
    let home = tempfile::tempdir().unwrap();
    let registry = crate::common::open_with(
        home.path(),
        heiko_luau_plugins::registry::Setup {
            built_in: vec![load_described_plugin("probe", "Probe.", PROBE)],
            storage: Some(home.path().to_owned()),
            ..Default::default()
        },
    );
    block_on_io(registry.load_built_in());
    let act = |project: &str, action: &str, args: Value| {
        block_on_io(registry.page_action(
            "probe",
            heiko_luau_plugins::Scope::Owner(project.parse().unwrap()),
            action,
            args,
            None,
            None,
        ))
        .unwrap()
    };
    act(ALPHA, "put", json!({ "key": "k", "value": "one" }));
    act(BETA, "put", json!({ "key": "k", "value": "two" }));
    act(ALPHA, "put", json!({ "key": "only-1", "value": 1 }));
    assert_eq!(
        act(ALPHA, "list", json!({})),
        json!([{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }])
    );
    assert_eq!(
        act(BETA, "list", json!({})),
        json!([{ "key": "k", "value": "two" }])
    );
    act(BETA, "drop", json!({ "key": "only-1" }));
    act(BETA, "drop", json!({ "key": "k" }));
    assert_eq!(
        act(ALPHA, "list", json!({})),
        json!([{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }]),
        "a delete in one project leaves the other's keys"
    );
    act(BETA, "put", json!({ "key": "k", "value": "two" }));
    // One database per plugin and project, named by the project's id.
    assert!(
        home.path()
            .join(format!("stores/probe/{ALPHA}.db"))
            .is_file()
    );
    assert!(
        home.path()
            .join(format!("stores/probe/{BETA}.db"))
            .is_file()
    );
    assert!(!home.path().join("stores/probe/shared.db").exists());

    let dir = home.path().join("jobs");
    block_on_io(heiko_luau_plugins::jobs::run(
        &registry,
        "probe",
        "sweep",
        &dir,
        &heiko_luau_plugins::jobs::Ticks::default(),
        JobRef {
            stores: registry.stores(),
            searches: Some(registry.searches()),
            conversations: None,
        },
        Default::default(),
    ))
    .unwrap();
    let kept: Value = serde_json::from_slice(
        &std::fs::read(dir.join("probe.sweep.json")).unwrap(),
    )
    .unwrap();
    let model = &kept["state"];
    assert_eq!(
        model["swept"],
        json!({
            ALPHA: [{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }],
            BETA: [{ "key": "k", "value": "two" }],
        }),
        "{kept}"
    );
    for old in ["old_stores", "old_get", "old_arg"] {
        assert_eq!(model[old]["ok"], json!(false), "{old}: {kept}");
    }
    assert!(
        model["old_arg"]["why"]
            .as_str()
            .is_some_and(|why| why.contains("needs its `project`")),
        "{kept}"
    );

    // What the library calls them: `cmd.projects`, never `cmd.repos`;
    // an image is fetched by project.
    assert_eq!(
        act(ALPHA, "names", json!({})),
        json!({
            "projects": "function", "stores": "function", "repos": "nil",
        })
    );
}

/// ADR 0075, `recover`: as heiko starts, each plugin's `recover` runs in
/// each project by id, with `env.run = { project }` and the store
/// it keeps there; a project it keeps a store in is recovered whether or
/// not heiko lists it yet.
#[test]
fn recover_runs_in_each_project_by_id() {
    let home = tempfile::tempdir().unwrap();
    let projects = [ALPHA, BETA].map(|s| s.parse::<OwnerId>().unwrap());
    let registry = registry_of(home.path(), PROBE);
    block_on_io(registry.page_action(
        "probe",
        heiko_luau_plugins::Scope::Owner(STORED.parse().unwrap()),
        "put",
        json!({ "key": "k", "value": 1 }),
        None,
        None,
    ))
    .unwrap();
    block_on_io(registry.recover(&projects, &["r-dead".into()]));
    for project in &projects {
        let kv = block_on_io(registry.stores().of("probe", *project)).unwrap();
        let kept = block_on_io(kv.everything()).unwrap();
        let recovered = &kept["recovered"];
        assert_eq!(recovered["runs"], json!(["r-dead"]));
        assert_eq!(
            recovered["run"],
            json!({
                "project": *project,
            })
        );
        assert_eq!(recovered["project"]["name"], json!(project.to_string()));
    }
    let kv = block_on_io(
        registry
            .stores()
            .of("probe", STORED.parse::<heiko_ui_plugin::OwnerId>().unwrap()),
    )
    .unwrap();
    let kept = block_on_io(kv.everything()).unwrap();
    assert_eq!(kept["recovered"]["run"]["project"], STORED, "{kept:?}");
}

use crate::common::FakeChats as Chats;

#[test]
fn only_the_host_selects_the_owner_for_a_chat() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry_of(home.path(), PROBE);
    let chats = Arc::new(Chats::default());
    let start = |owner: &str, args: Value| {
        block_on_io(registry.page_action(
            "probe",
            heiko_luau_plugins::Scope::Owner(owner.parse().unwrap()),
            "start",
            args,
            Some(chats.clone()),
            None,
        ))
    };
    for owner in [ALPHA, BETA] {
        assert_eq!(
            start(owner, json!({"issue":"is-7a20"})).unwrap(),
            json!({"run":"r-new","project":owner})
        );
        for args in [
            json!({"project":ALPHA}),
            json!({"repo":"shop"}),
            json!({"issue":" "}),
            json!({"issue":0}),
        ] {
            assert!(start(owner, args.clone()).is_err(), "{args}");
        }
    }
    assert_eq!(
        *chats.started.lock().unwrap(),
        [(ALPHA.into(), "go".into()), (BETA.into(), "go".into())]
    );
    assert_eq!(
        *chats.issues.lock().unwrap(),
        [Some("is-7a20".to_owned()), Some("is-7a20".to_owned())]
    );
}

#[test]
fn a_tracker_update_is_private_to_the_tracker_of_the_given_owner() {
    use heiko_luau_plugins::names::ISSUES;
    use heiko_ui_plugin::agents::work::{PublishedChange, Update};
    const WATCH: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
local function keep(update)
  heiko.give(cmd.store.put("event", update))
  return "cannot-reassign"
end
return heiko.plugin({
  uses = { store = true },
  run_started = keep,
  run_published = function(input) keep(input) return true end,
  project_data = function()
    return { event = heiko.await(cmd.store.get("event")) or json.null }
  end,
})
"#;
    let home = tempfile::tempdir().unwrap();
    let registry = crate::common::registry_with_built_ins(
        home.path(),
        &[("a-watcher", WATCH), (ISSUES, WATCH)],
    );
    let owner = ALPHA.parse().unwrap();
    let read = |owner: &str, plugin: &str| {
        block_on_io(registry.project_data(owner.parse().unwrap())).0[plugin]["event"].clone()
    };
    let tracker = registry.tracker();
    assert_eq!(read(ALPHA, ISSUES), Value::Null);
    let run = heiko_agent::tool::RunId("r-1".into());
    block_on_io(tracker.record(
        &owner,
        Update::Assigned {
            run: run.clone(),
            issue: "is-7a20".to_owned().try_into().unwrap(),
        },
    ))
    .unwrap();
    assert_eq!(read(ALPHA, ISSUES), json!({"run":"r-1","issue":"is-7a20"}));
    assert_eq!(read(ALPHA, "a-watcher"), Value::Null);
    assert_eq!(read(BETA, ISSUES), Value::Null);
    block_on_io(tracker.record(
        &owner,
        Update::Published {
            run,
            change: PublishedChange::Pull {
                pr: heiko_ui_plugin::points::IssuePr {
                    repo: "org/shop".parse().unwrap(),
                    pull: heiko_ui_plugin::forge::Opened {
                        number: 17.try_into().unwrap(),
                        url: "https://github.com/org/shop/pull/17".into(),
                    },
                    state: heiko_ui_plugin::points::IssuePrState::Open {
                        checks: Default::default(),
                        review: Default::default(),
                    },
                },
            },
        },
    ))
    .unwrap();
    let published = read(ALPHA, ISSUES);
    assert_eq!(published["change"]["kind"], "pull");
    let pull = &published["change"]["pr"];
    assert_eq!(pull["number"], 17);
    let parsed: heiko_ui_plugin::points::IssuePr =
        serde_json::from_value(pull.clone()).unwrap();
    assert_eq!(parsed.repo.as_str(), "org/shop");
    assert_eq!(serde_json::to_value(parsed).unwrap(), *pull);
    assert_eq!(read(ALPHA, "a-watcher"), Value::Null);
    assert_eq!(read(BETA, ISSUES), Value::Null);
}

/// ADR 0075, a package's declaration: `project_nav`, `project_menu` and
/// `project_data` are what a plugin's table says, and what its
/// declaration carries. The old names `repo_nav`, `repo_menu` and
/// `repo_data` are no fields of a plugin: a table that says them loads as
/// one that says nothing there, as with any unknown name.
#[test]
fn a_plugin_declares_its_project_entries_and_the_old_names_are_unknown() {
    let load_of = |source: &str| {
        load_described_plugin("probe", "Probe.", source).declaration
    };
    let new = load_of(PROBE);
    assert_eq!(
        new.project_nav,
        Some(heiko_luau_plugins::ProjectNav {
            label: "Probe".into(),
            page: "seen".into(),
            icon: "plug".into(),
        })
    );
    assert_eq!(
        new.project_menu.as_ref().map(|menu| menu.page.as_str()),
        Some("seen")
    );
    assert!(new.hooks.project_data);
    let declared = json!(new);
    for field in ["project_nav", "project_menu"] {
        assert!(declared.get(field).is_some(), "{field}: {declared}");
    }
    assert_eq!(declared["hooks"]["project_data"], json!(true));

    let old = load_of(
        r#"
local heiko = require("heiko")
return heiko.plugin({
  repo_nav = { label = "Probe", page = "seen" },
  repo_menu = { label = "Probe", page = "seen" },
  pages = { seen = function() return heiko.ui.text("x") end },
  repo_data = function() return {} end,
})
"#,
    );
    assert_eq!(old.project_nav, None);
    assert_eq!(old.project_menu, None);
    assert!(!old.hooks.project_data);
    let declared = json!(old);
    for field in ["repo_nav", "repo_menu"] {
        assert!(declared.get(field).is_none(), "{field}: {declared}");
    }
    assert!(declared["project_nav"].is_null(), "{declared}");
    assert!(declared.get("project_menu").is_none(), "{declared}");
    assert!(declared["hooks"].get("repo_data").is_none(), "{declared}");
}

/// A plugin action can use the session's files, yet the new chat
/// stays in the owner's tracker and acquires no checkout.
#[test]
fn an_action_uses_only_the_attached_checkout() {
    let home = tempfile::tempdir().unwrap();
    let repos = [repo(home.path(), "shop"), repo(home.path(), "docs")];
    let registry = registry_of(home.path(), PROBE);
    let missing = block_on_io(registry.target(
        "probe",
        heiko_agent::tool::RunId("r1".into()),
        crate::common::action_origin(Some("id-docs")),
        &repos[..1],
        async {
            panic!("a missing checkout must fail before plugin state is read")
        },
    ));
    assert!(missing.is_err());
    let chats = Arc::new(Chats::default());
    let act = |action: &'static str| {
        let done = block_on_io(
            registry.action(heiko_luau_plugins::registry::ActionCall {
                target: &block_on_io(registry.target(
                    "probe",
                    heiko_agent::tool::RunId("r1".into()),
                    crate::common::action_origin(Some("id-docs")),
                    &repos,
                    async { Ok(json!({})) },
                ))
                .unwrap(),
                action,
                args: &json!({}),

                settings: None,
                chats: Some(chats.clone()),
                decide: None,
            }),
        );
        assert_eq!(done.error, None);
        done
    };
    act("start");
    assert_eq!(
        chats.started.lock().unwrap().as_slice(),
        [("personal".to_owned(), "go".to_owned())]
    );
    // The owner selects the store, even when it comes second.
    act("put_seen");
    let kv = block_on_io(
        registry
            .stores()
            .of("probe", heiko_ui_plugin::OwnerId::Personal),
    )
    .unwrap();
    let seen = block_on_io(kv.everything()).unwrap()["seen"].clone();
    let docs = &repos[1];
    assert_eq!(seen["run"]["id"], "r1", "{seen}");
    assert_eq!(seen["run"]["project"], "personal", "{seen}");
    assert_eq!(
        seen["run"]["checkout"],
        json!({"id":"id-docs","name":"docs"})
    );
    assert!(seen["project"].get("repos").is_none());
    assert_eq!(
        seen["roots"]["repository/probe"],
        json!(docs.dir.join("probe").display().to_string()),
        "{seen}"
    );
}

const RUNS: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { store = true, files = { "repository/probe" } },
  tools = {
    where = {
      description = "Says where the run works.",
      call = function(args, model, env)
        heiko.give(cmd.store.put("seen", true))
        model.seen = {
          run = env.run,
          project = env.project,
          roots = heiko.await(cmd.files.roots()),
        }
        return "ok"
      end,
    },
  },
})
"#;

#[test]
fn a_run_sees_its_owner_and_optional_checkout() {
    let home = tempfile::tempdir().unwrap();
    use heiko_ui_plugin::agents::{Actor, SessionOwner};
    let owner = SessionOwner::Agent {
        actor: Actor::direct(
            ALPHA.strip_prefix("agent-").unwrap().parse().unwrap(),
        ),
        name: "acme".to_owned().try_into().unwrap(),
        purpose: "Document changes".to_owned().try_into().unwrap(),
    };
    let checkout = &repo(home.path(), "docs");
    let loaded = load_described_plugin("probe", "Probe.", RUNS);
    let settings = loaded.declaration.default_settings();
    let stores = Arc::new(Stores::memory());
    let plugins = LuauPlugins::new(
        vec![Active { loaded, settings }],
        &heiko_ui_plugin::RunCtx {
            checkout: Some(checkout.clone()),
            ..heiko_ui_plugin::RunCtx::new(owner, "m")
        },
        heiko_luau_plugins::agent::Bindings {
            stores: Some(stores.clone()),
            folders: heiko_luau_plugins::files::Folders {
                workspace: None,
                blobs_root: Some(home.path().join("blobs")),
                repository: Some(checkout.dir.clone()),
                data: None,
                ..Default::default()
            },
            ..Default::default()
        },
    );
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("where", json!({})))
        .turn(|t| t.text("done"));
    let store = memory_store();
    let agent = Agent::new(llm).plugin(plugins);
    let (outcome, events) = run_with_events(&agent, "where am I", &store);
    let run = outcome.run;
    let state = events
        .iter()
        .rev()
        .find_map(|event| match event {
            RunEvent::PluginReport { body, .. } => {
                match serde_json::from_value(body.clone()) {
                    Ok(heiko_luau_plugins::Record::State { state, .. }) => {
                        Some(state)
                    }
                    _ => None,
                }
            }
            _ => None,
        })
        .expect("the plugin's state");
    let seen = &state["seen"];
    let docs = json!({
        "id": "id-docs", "name": "docs",
    });
    assert_eq!(seen["run"]["id"], json!(run.0.as_ref()), "{seen}");
    assert_eq!(seen["run"]["kind"], "chat");
    assert_eq!(seen["run"]["project"], ALPHA);
    assert_eq!(seen["run"]["agent"], "acme");
    assert_eq!(seen["run"]["checkout"], docs);
    assert_eq!(seen["run"]["model"], "m");
    assert_eq!(seen["run"].get("repo"), None, "`run.repo` is gone: {seen}");
    assert_eq!(
        seen["project"],
        json!({
            "id": ALPHA, "name": "acme",
        }),
        "{seen}"
    );
    assert_eq!(
        seen["roots"]["repository/probe"],
        json!(checkout.dir.join("probe").display().to_string())
    );

    // Its store is its project's, by id.
    let owner = ALPHA.parse::<heiko_ui_plugin::OwnerId>().unwrap();
    assert_eq!(block_on_io(stores.owners_of("probe")), [owner]);
    let kv = block_on_io(stores.of("probe", owner)).unwrap();
    assert_eq!(
        block_on_io(kv.everything()).unwrap().get("seen"),
        Some(&json!(true))
    );
}

const FAKED: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { store = true, chats = true, files = { "repository/probe" } },
  pages = { seen = function(params, model, env) return { params = params, run = env.run, project = env.project } end },
  project_data = function(_, model, env) return { run = env.run, project = env.project } end,
  recover = function(input, model, env) return { run = env.run, project = env.project } end,
  run_started = function(input, model, env)
    if input.text == "nothing" then return nil end
    local id = input.issue or ("is-" .. input.run)
    heiko.give(cmd.store.put("issue/" .. id, { input = input, project = env.project.id }))
    return id
  end,
  run_published = function(input, model, env)
    heiko.give(cmd.store.put("published/" .. input.run, input.change))
  end,
  app = function(_, model, env) return { run = env.run, project = env.project or "none" } end,
  actions = {
    seen = function(args, model, env) return { run = env.run, project = env.project } end,
    put = function(args) heiko.give(cmd.store.put(args.key, args.value)) end,
    start = function(args) return heiko.await(cmd.chats.start(args)) end,
  },
  jobs = {
    sweep = {
      every = 3600,
      run = function(_, model, env)
        model.env = { run = env.run, project = env.project or "none" }
        model.projects = heiko.await(cmd.projects())
        model.other = heiko.await(cmd.stores("other").get("k"))
        heiko.give(cmd.stores("other").put("swept", true))
        model.mine = heiko.store.of("p-1").get("k")
      end,
    },
  },
})
"#;

/// The harness shares the real session contract, including no default checkout.
#[test]
fn the_fake_run_of_a_test_is_in_a_project() {
    let results = run_luau_tests(
        "faked",
        FAKED,
        r#"
local heiko = require("heiko")
local t = heiko.test
t.case("a fake run is in the project `test` by default", function()
  local run = t.run({})
  local seen = run:action("seen")
  t.equal(seen.run.project, "test")
  t.equal(seen.run.checkout, nil)
  t.equal(seen.project, { id = "test", name = "test" })
  t.equal(run:page("seen").params.project, "test")
  t.equal(run:page("seen").project.id, "test")
  t.equal(run:project_data().run.project, "test")
  t.equal(run:recover({ runs = {} }).project.name, "test")
  t.equal(run:app().project, "none", "the app has no project")
  run:action("put", { key = "k", value = 1 })
  t.equal(run.stores.test, run.store)
  t.equal(run.store.k, 1)
end)
t.case("a fake run takes one optional checkout", function()
  local run = t.run({
    project = "p-1", project_name = "Acme",
    checkout = { id = "r-docs", name = "docs" },
    stores = { other = { k = "theirs" } },
    store = { k = "mine" },
  })
  local seen = run:action("seen")
  t.equal(seen.run.project, "p-1")
  t.equal(seen.run.checkout, { id = "r-docs", name = "docs" })
  t.equal(seen.project, { id = "p-1", name = "Acme" })
  t.equal(run:page("seen").params.project, "p-1")
  t.equal(run:page("seen", { project = "p-9" }).params.project, "p-9")
  t.equal(run.stores["p-1"], run.store)
  t.equal(run.stores.test, nil, "the run's store is under its project's id")
  -- A job reaches each project's store by id.
  run:job("sweep")
  t.equal(run.job_state.env, { run = {}, project = "none" })
  t.equal(run.job_state.projects, { "other", "p-1" })
  t.equal(run.job_state.other, "theirs")
  t.equal(run.job_state.mine, "mine")
  t.equal(run.stores.other.swept, true)
  t.equal(run.store.swept, nil)
  t.equal(run:action("start", { text = "go" }), { run = "chat_1", project = "p-1" })
  t.errors(function() run:action("start", { text = "go", repo = "web" }) end, "unknown field")
  t.errors(function() run:action("start", { text = "go", project = "p-2" }) end, "unknown field")
  t.equal(run.chats[1], { kind = "start", project = "p-1", text = "go" })
  run:action("start", { text = "go", issue = "is-7a20" })
  t.equal(run.chats[2], { kind = "start", project = "p-1", text = "go", issue = "is-7a20" })
end)
t.case("a fake run tells the plugin of runs that start and publish", function()
  local run = t.run({ project = "p-1" })
  t.equal(run:started({ run = "r2", text = "Log once" }), "is-r2")
  t.equal(run.store["issue/is-r2"], {
    input = { run = "r2", text = "Log once" }, project = "p-1",
  })
  t.equal(run:started({ run = "r3", issue = "is-7a20", parent = "r2", text = "Again", repo = "shop" }), "is-7a20")
  t.equal(run.store["issue/is-7a20"].input.parent, "r2")
  t.equal(run.store["issue/is-7a20"].input.repo, "shop")
  t.equal(run:started({ run = "r4", text = "nothing" }), nil)
  local change = { kind = "bookmark", repo = "shop", bookmark = "ship/r2" }
  run:published({ run = "r2", change = change })
  t.equal(run.store["published/r2"], change)
end)
t.case("the old names are gone", function()
  t.equal(heiko.cmd.repos, nil)
  t.equal(type(heiko.cmd.projects), "function")
  t.equal(heiko.cmd.projects().op, "project_stores")
  t.equal(heiko.cmd.stores("p").get("k"), { op = "project_store_get", args = { project = "p", key = "k" } })
  t.equal(heiko.cmd.chats.start({ text = "x" }),
    { op = "chat_start", args = { text = "x" } })
end)
"#,
    );
    assert_eq!(results.len(), 4, "{results:?}");
    for result in &results {
        assert!(result.passed, "{}: {:?}", result.name, result.error);
    }
}

/// The loop has a working directory, without a repository.
#[tokio::test(flavor = "multi_thread")]
async fn a_loop_runs_for_an_explicit_owner_or_the_person() {
    let files = plugin_files(
        "looped",
        r#"
local heiko = require("heiko")
return heiko.plugin({
  start = function(plan, model, env)
    model.run = env.run
    model.project = env.project
  end,
})
"#,
    );
    use heiko_ui_plugin::{OwnerId, agents::AgentId};
    let agent = AgentId::allocate();
    for (spec, id, label, actor) in [
        (
            json!({ "model": [{ "text": "Done." }] }),
            OwnerId::Personal,
            "Personal",
            None,
        ),
        (
            json!({ "model": [{ "text": "Done." }], "agent": {
                "id":agent, "name":"review", "purpose":"Review", "servers":[]
            } }),
            agent.scope(),
            "review",
            Some("review"),
        ),
    ] {
        let came = heiko_luau_plugins::looping::run(&files, &spec)
            .await
            .unwrap();
        assert_eq!(came["project"], json!(id), "{came}");
        let state = &came["state"];
        assert_eq!(state["run"]["project"], json!(id), "{state}");
        assert!(state["run"].get("checkout").is_none());
        assert_eq!(state["project"], json!({"id":id,"name":label}));
        assert_eq!(state["run"].get("agent"), actor.map(|a| json!(a)).as_ref());
    }
}

#[test]
fn owner_settings_reach_the_page_action_catalog_and_restart_hook() {
    use heiko_ui_plugin::{SavedSettings, Scope, agents::AgentId};
    const PLUGIN: &str = r#"
local heiko = require("heiko")
return heiko.plugin({
    uses = { store = true },
    settings = { default = { format = "normal" } },
    project_data = function(_, _, env)
        return { format=env.settings.format, previous=heiko.store.get("previous") }
    end,
    pages = { report=function(_, _, env) return heiko.ui.text(env.settings.format) end },
    actions = { report=function(_, _, env) return env.settings.format end },
    recover = function(_, _, env) heiko.store.put("previous", env.settings.format) end,
})
"#;
    let data = tempfile::tempdir().unwrap();
    let saved = SavedSettings::in_memory();
    let agent = AgentId::allocate().scope();
    let save = |scope: Scope, format: &str| {
        block_on_io(saved.save(
            heiko_luau_plugins::NAME,
            scope.set(json!({"plugins":{"report":{"format":format}}})),
        ))
        .unwrap()
    };
    save(Scope::App, "full");
    save(agent.into(), "brief");
    let registry = crate::common::open_with(
        data.path(),
        heiko_luau_plugins::registry::Setup {
            built_in: vec![load_described_plugin(
                "report",
                "A report.",
                PLUGIN,
            )],
            saved: Some(saved.clone()),
            ..Default::default()
        },
    );
    block_on_io(registry.load_built_in());
    block_on_io(registry.recover(&[OwnerId::Personal, agent], &[]));
    for (owner, format) in [(OwnerId::Personal, "full"), (agent, "brief")] {
        let data = block_on_io(registry.project_data(owner));
        assert_eq!(
            data.0["report"],
            json!({"format":format,"previous":format})
        );
        let action = block_on_io(registry.page_action(
            "report",
            owner.into(),
            "report",
            json!({}),
            None,
            None,
        ))
        .unwrap();
        assert_eq!(action, format);
        let params = [(
            heiko_luau_plugins::ui::PROJECT_PARAM.into(),
            owner.to_string(),
        )]
        .into();
        let page = block_on_io(registry.page(
            "report",
            "report",
            &params,
            false,
            &Default::default(),
        ));
        assert_eq!(page["tree"]["root"]["text"], format, "{page}");
    }
    save(agent.into(), "revised");
    assert_eq!(
        block_on_io(registry.project_data(agent)).0["report"]["format"],
        "revised"
    );
}
