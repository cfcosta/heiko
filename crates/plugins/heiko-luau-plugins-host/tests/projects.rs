//! A project is the scope of what a Luau plugin keeps and draws (ADR
//! 0075): its store, its pages and its hooks outside a run are keyed by
//! the project's id, and a hook reads the project's repositories in
//! `env.run.repos` and `env.project`.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    path::Path,
    sync::{Arc, Mutex},
};

use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_agent::{agent::Agent, event::RunEvent};
use heiko_luau_plugins_host::{
    agent::{Active, LuauPlugins},
    chats::start_at,
    place::{Place, ProjectAt, RepoAt},
    registry::Registry,
    runtime::{Files, JobRef, Manifest, load},
    store::Stores,
};
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use heiko_ui_plugin::{
    Conversations,
    ProjectCtx,
    RepoCtx,
    RepoId,
    Turn,
    registry::HostFuture,
};
use serde_json::{Value, json};

/// A plugin that answers what its hooks are given, keeps a store, starts
/// chats and, as a job, reads its store in every project.
const PROBE: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
local function seen(env)
  return {
    run = env.run,
    project = env.project or json.null,
    listed = heiko.await(cmd.files.repositories()),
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
        repos = type(cmd.repos), image = heiko.ui.image({ id = "b" }, "image/png", "p-1", 2).fetch,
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
    let files = Files {
        manifest: Manifest::parse(&Manifest::text("probe", "Probe.")).unwrap(),
        source: source.to_owned(),
        ..Files::named("probe")
    };
    let loaded = block_on_io(load("probe", files)).unwrap();
    let registry =
        Registry::at(home.join("plugins"), home.join("allowed.json"), || {})
            .with_built_in(vec![loaded]);
    block_on_io(registry.load_built_in());
    registry
}

fn repo(home: &Path, project: &str, name: &str) -> RepoCtx {
    RepoCtx {
        id: RepoId(format!("id-{name}")),
        project: project.into(),
        name: name.to_owned(),
        remote: None,
        folder: None,
        checkout: home.join("checkouts").join(name),
        dir: home.join("heiko").join(name),
        workspaces: home.join("ws").join(name),
    }
}

fn project(home: &Path, id: &str, name: &str, repos: &[&str]) -> ProjectCtx {
    ProjectCtx {
        id: id.into(),
        name: name.to_owned(),
        repos: repos.iter().map(|name| repo(home, id, name)).collect(),
    }
}

/// `{ id, name, path }` of each of `repos`, as a hook reads them.
fn repos_json(repos: &[RepoCtx]) -> Value {
    json!(
        repos
            .iter()
            .map(|repo| json!({
                "id": repo.id.0.to_string(),
                "name": repo.name,
                "path": repo.checkout.display().to_string(),
            }))
            .collect::<Vec<_>>()
    )
}

/// What a hook of `project` outside a run must read, in what `seen`
/// answered: `env.run.repos` exactly the project's repositories in its
/// order, `env.project` its id, name and the same repositories, and of
/// the repositories heiko lists, those of the project exactly its own.
fn assert_hook_is_in(seen: &Value, project: &ProjectCtx, all: &[ProjectCtx]) {
    let repos = repos_json(&project.repos);
    assert_eq!(seen["run"]["project"], json!(project.id.0), "{seen}");
    assert_eq!(seen["run"]["repos"], repos, "{seen}");
    assert_eq!(seen["run"].get("repo"), None, "`run.repo` is gone: {seen}");
    assert_eq!(
        seen["project"],
        json!({ "id": project.id.0, "name": project.name, "repos": repos }),
        "{seen}"
    );
    let listed = seen["listed"].as_array().expect("the repositories listed");
    let names = |of: &str| -> Vec<&str> {
        listed
            .iter()
            .filter(|repo| repo["project"] == of)
            .map(|repo| repo["name"].as_str().unwrap())
            .collect()
    };
    for known in all {
        let want: Vec<&str> =
            known.repos.iter().map(|repo| repo.name.as_str()).collect();
        assert_eq!(names(known.id.as_str()), want, "{seen}");
    }
    let total: usize = all.iter().map(|known| known.repos.len()).sum();
    assert_eq!(listed.len(), total, "{seen}");
    // Its `repository` folder is the project's first repository's.
    assert_eq!(
        seen["roots"]["repository/probe"],
        json!(project.repos[0].dir.join("probe").display().to_string()),
        "{seen}"
    );
}

/// ADR 0075, a hook outside a run that has a project: for any projects of
/// one to three repositories each, `env.run` of a project's
/// `project_data` and of an action from its pages is `{ project, repos }`
/// with exactly that project's repositories, in the project's order;
/// `env.project` is `{ id, name, repos }`; and `files.repositories()`
/// filtered by the project's id gives exactly its repositories, each
/// repository heiko lists being in exactly one project.
#[hegel::test(test_cases = 20)]
fn a_project_hook_works_in_exactly_its_projects_repositories(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
    let mut projects = Vec::new();
    for at in 0..count {
        let repos = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        // A repository's name may be another project's id or name: a
        // name keys nothing.
        let names: Vec<String> = (0..repos)
            .map(|nth| {
                if tc.draw(gs::booleans()) {
                    format!("p-{}-{nth}", (at + 1) % count)
                } else {
                    format!("repo-{at}-{nth}")
                }
            })
            .collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        projects.push(project(
            home.path(),
            &format!("p-{at}"),
            &format!("Project {at}"),
            &names,
        ));
    }
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&projects);
    for project in &projects {
        let kept = block_on_io(registry.project_data(project.id.as_str()));
        assert_hook_is_in(&kept.0["probe"], project, &projects);
        assert_eq!(
            kept.0["probe"]["run"],
            json!({
                "project": project.id.0,
                "repos": repos_json(&project.repos),
            }),
            "a project hook's run is its project and repositories alone"
        );
        let acted = block_on_io(registry.project_action(
            "probe",
            project.id.as_str(),
            "seen",
            json!({}),
            None,
            None,
        ))
        .unwrap();
        assert_hook_is_in(&acted, project, &projects);
    }
}

/// Pin of the property above: a project of three repositories gives its
/// hooks all three, in the project's order and not by name; the one
/// repository of another project is not among them, though it is listed.
#[test]
fn a_project_of_three_repositories_gives_its_hooks_all_three_in_order() {
    let home = tempfile::tempdir().unwrap();
    let projects = [
        project(home.path(), "p-1", "Acme", &["shop", "api", "docs"]),
        project(home.path(), "p-2", "Site", &["web"]),
    ];
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&projects);
    let kept = block_on_io(registry.project_data("p-1"));
    let seen = &kept.0["probe"];
    assert_hook_is_in(seen, &projects[0], &projects);
    let names: Vec<&str> = seen["run"]["repos"]
        .as_array()
        .unwrap()
        .iter()
        .map(|repo| repo["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["shop", "api", "docs"]);
    assert_eq!(seen["project"]["name"], "Acme");
    let site = block_on_io(registry.project_data("p-2"));
    assert_hook_is_in(&site.0["probe"], &projects[1], &projects);
}

/// Pin: a project the host told the registry of but does not list yet
/// (`knows_project`, as a run's host does) gives its hooks its
/// repositories all the same; and one it never heard of is read under
/// its id, with no repository, its store still its own.
#[test]
fn a_project_known_before_it_is_listed_has_its_repositories() {
    let home = tempfile::tempdir().unwrap();
    let known = project(home.path(), "p-9", "Early", &["one", "two"]);
    let registry = registry_of(home.path(), PROBE);
    registry.knows_project(&known);
    let kept = block_on_io(registry.project_data("p-9"));
    let seen = &kept.0["probe"];
    assert_eq!(seen["run"]["repos"], repos_json(&known.repos), "{seen}");
    assert_eq!(seen["project"]["name"], "Early");
    assert_eq!(registry.project_ctx("p-9"), Some(known));

    let never = block_on_io(registry.project_data("p-never"));
    let seen = &never.0["probe"];
    assert_eq!(seen["run"]["project"], "p-never", "{seen}");
    assert_eq!(seen["project"]["id"], "p-never", "{seen}");
    assert_eq!(seen["project"]["name"], "p-never", "{seen}");
    assert_eq!(seen["roots"].get("repository/probe"), None, "{seen}");
    assert_eq!(registry.project_ctx("p-never"), None);
    // It reaches no repository's folder: not the known project's either.
    let theirs = home.path().join("heiko/one/probe/note.md");
    std::fs::create_dir_all(theirs.parent().unwrap()).unwrap();
    std::fs::write(&theirs, "theirs").unwrap();
    let probe = block_on_io(registry.plugin("probe")).unwrap();
    let files = registry
        .files_for(&probe.loaded.declaration, Some("p-never"))
        .unwrap();
    let own = registry
        .files_for(&probe.loaded.declaration, Some("p-9"))
        .unwrap();
    let path = json!({ "path": theirs.display().to_string() });
    assert_eq!(
        block_on_io(own.call("files_read", &path)).unwrap().value,
        json!("theirs"),
        "its own project's folder is reached"
    );
    let read = block_on_io(files.call(
        "files_read",
        &json!({ "path": theirs.display().to_string() }),
    ));
    assert!(read.is_err(), "another project's folder is not reached");
    let named =
        block_on_io(files.call("files_repository", &json!({ "name": "one" })))
            .unwrap();
    assert_eq!(named.value, Value::Null);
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
    // Two projects whose repositories have each other's names: a
    // repository's name keys no store.
    let projects = [
        project(home.path(), "p-1", "One", &["shared", "p-2"]),
        project(home.path(), "p-2", "Two", &["p-1"]),
    ];
    let registry = registry_of(home.path(), PROBE)
        .with_stores(Arc::new(Stores::at(home.path().join("stores"))));
    block_on_io(registry.load_built_in());
    registry.lists_projects(&projects);
    let act = |project: &str, action: &str, args: Value| {
        block_on_io(
            registry.project_action("probe", project, action, args, None, None),
        )
        .unwrap()
    };
    act("p-1", "put", json!({ "key": "k", "value": "one" }));
    act("p-2", "put", json!({ "key": "k", "value": "two" }));
    act("p-1", "put", json!({ "key": "only-1", "value": 1 }));
    assert_eq!(
        act("p-1", "list", json!({})),
        json!([{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }])
    );
    assert_eq!(
        act("p-2", "list", json!({})),
        json!([{ "key": "k", "value": "two" }])
    );
    act("p-2", "drop", json!({ "key": "only-1" }));
    act("p-2", "drop", json!({ "key": "k" }));
    assert_eq!(
        act("p-1", "list", json!({})),
        json!([{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }]),
        "a delete in one project leaves the other's keys"
    );
    act("p-2", "put", json!({ "key": "k", "value": "two" }));
    // One database per plugin and project, named by the project's id.
    assert!(home.path().join("stores/probe/p-1.db").is_file());
    assert!(home.path().join("stores/probe/p-2.db").is_file());
    assert!(!home.path().join("stores/probe/shared.db").exists());

    let dir = home.path().join("jobs");
    block_on_io(heiko_luau_plugins_host::jobs::run(
        &registry,
        "probe",
        "sweep",
        &dir,
        &heiko_luau_plugins_host::jobs::Ticks::default(),
        JobRef {
            stores: registry.stores(),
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
            "p-1": [{ "key": "k", "value": "one" }, { "key": "only-1", "value": 1 }],
            "p-2": [{ "key": "k", "value": "two" }],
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
        act("p-1", "names", json!({})),
        json!({
            "projects": "function", "stores": "function", "repos": "nil",
            "image": { "blob": { "id": "b" }, "project": "p-1" },
        })
    );
}

/// ADR 0075, `recover`: as heiko starts, each plugin's `recover` runs in
/// each project by id, with `env.run = { project, repos }` and the store
/// it keeps there; a project it keeps a store in is recovered whether or
/// not heiko lists it yet.
#[test]
fn recover_runs_in_each_project_by_id() {
    let home = tempfile::tempdir().unwrap();
    let projects = [
        project(home.path(), "p-1", "One", &["a", "b"]),
        project(home.path(), "p-2", "Two", &["c"]),
    ];
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&projects);
    block_on_io(registry.project_action(
        "probe",
        "p-kept",
        "put",
        json!({ "key": "k", "value": 1 }),
        None,
        None,
    ))
    .unwrap();
    block_on_io(
        registry.recover(&["p-1".into(), "p-2".into()], &["r-dead".into()]),
    );
    for project in &projects {
        let kv =
            block_on_io(registry.stores().of("probe", project.id.as_str()))
                .unwrap();
        let kept = block_on_io(kv.everything()).unwrap();
        let recovered = &kept["recovered"];
        assert_eq!(recovered["runs"], json!(["r-dead"]));
        assert_eq!(
            recovered["run"],
            json!({
                "project": project.id.0,
                "repos": repos_json(&project.repos),
            })
        );
        assert_eq!(recovered["project"]["name"], json!(project.name));
    }
    let kv = block_on_io(registry.stores().of("probe", "p-kept")).unwrap();
    let kept = block_on_io(kv.everything()).unwrap();
    assert_eq!(kept["recovered"]["run"]["project"], "p-kept", "{kept:?}");
}

/// The chats a plugin started: each start's repository and text, and
/// the issue each was started on.
#[derive(Default)]
struct Chats {
    started: Mutex<Vec<(String, String)>>,
    issues: Mutex<Vec<Option<String>>>,
}

impl Conversations for Chats {
    fn make_repo(
        &self,
        _kind: &str,
        _name: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn main_of(&self, _repo: &str) -> Option<String> {
        None
    }

    fn running(&self, _repo: &str) -> bool {
        false
    }

    fn turn(&self, _turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }

    fn start(
        &self,
        repo: &str,
        text: String,
        issue: Option<String>,
    ) -> HostFuture<'_, anyhow::Result<String>> {
        self.started.lock().unwrap().push((repo.to_owned(), text));
        self.issues.lock().unwrap().push(issue);
        Box::pin(async { Ok("r-new".to_owned()) })
    }

    fn steer(
        &self,
        _run: &str,
        _text: String,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async { Ok(()) })
    }
}

/// ADR 0075, `heiko.chats.start`: `{ project?, repo?, text }` answers
/// `{ run, project, repo }`. With neither, the chat starts in the hook's
/// own project, in its first repository; `repo` names one of the
/// project's repositories; `project` another project, by id, whose first
/// repository it then is. A repository that is not the project's, and a
/// project heiko does not list, are refused, and start nothing.
#[test]
fn a_chat_starts_in_a_project_and_one_of_its_repositories() {
    let home = tempfile::tempdir().unwrap();
    let projects = [
        project(home.path(), "p-1", "One", &["shop", "docs"]),
        project(home.path(), "p-2", "Two", &["web"]),
    ];
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&projects);
    let chats = Arc::new(Chats::default());
    let start = |args: Value| {
        block_on_io(registry.project_action(
            "probe",
            "p-1",
            "start",
            args,
            Some(chats.clone()),
            None,
        ))
        .map_err(|error| error.to_string())
    };
    let answer = |project: &str, repo: &str| {
        Ok(json!({ "run": "r-new", "project": project, "repo": repo }))
    };
    assert_eq!(start(json!({})), answer("p-1", "shop"));
    assert_eq!(start(json!({ "repo": "docs" })), answer("p-1", "docs"));
    assert_eq!(start(json!({ "project": "p-2" })), answer("p-2", "web"));
    assert_eq!(
        start(json!({ "project": "p-2", "repo": "web" })),
        answer("p-2", "web")
    );
    let before = chats.started.lock().unwrap().len();
    let other = start(json!({ "repo": "web" })).unwrap_err();
    assert!(
        other.contains("`web` is not a repository of the project `p-1`"),
        "{other}"
    );
    let cross = start(json!({ "project": "p-2", "repo": "shop" })).unwrap_err();
    assert!(
        cross.contains("not a repository of the project `p-2`"),
        "{cross}"
    );
    let unknown = start(json!({ "project": "shop" })).unwrap_err();
    assert!(
        unknown.contains("heiko lists no project `shop`"),
        "{unknown}"
    );
    let started = chats.started.lock().unwrap().clone();
    assert_eq!(started.len(), before, "a refused start starts nothing");
    let repos: Vec<&str> =
        started.iter().map(|(repo, _)| repo.as_str()).collect();
    assert_eq!(repos, ["shop", "docs", "web", "web"]);
}

/// ADR 0075, `heiko.chats.start`'s `issue`: the chat starts on the issue
/// with that id; with none, or an empty one, on a new issue.
#[test]
fn a_chat_starts_on_the_issue_it_names() {
    let home = tempfile::tempdir().unwrap();
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&[project(home.path(), "p-1", "One", &["shop"])]);
    let chats = Arc::new(Chats::default());
    for args in [
        json!({ "issue": "is-7a20" }),
        json!({}),
        json!({ "issue": "" }),
    ] {
        block_on_io(registry.project_action(
            "probe",
            "p-1",
            "start",
            args,
            Some(chats.clone()),
            None,
        ))
        .unwrap();
    }
    assert_eq!(
        *chats.issues.lock().unwrap(),
        [Some("is-7a20".to_owned()), None, None]
    );
}

/// A plugin that keeps issues: `run_started` adds the run to the issue it
/// was started on, or makes one, and answers its id; `run_landed` keeps
/// what landed.
const TRACKER: &str = r#"
local heiko = require("heiko")
local cmd = heiko.cmd
return heiko.plugin({
  uses = { store = true },
  project_data = function()
    return { started = heiko.await(cmd.store.get("started")) or json.null }
  end,
  run_started = function(input, model, env)
    local id = input.issue or ("is-" .. input.run)
    heiko.give(cmd.store.put("started", { input = input, project = env.project.id, run = env.run }))
    if input.text == "nothing" then return nil end
    return id
  end,
  run_landed = function(input, model, env)
    heiko.give(cmd.store.put("landed", { input = input, project = env.project.id }))
  end,
})
"#;

/// A registry of the built-in plugins `plugins`, each a name and its
/// source, in that order.
fn registry_of_all(home: &Path, plugins: &[(&str, &str)]) -> Registry {
    let loaded = plugins
        .iter()
        .map(|(name, source)| {
            let files = Files {
                manifest: Manifest::parse(&Manifest::text(name, "A plugin."))
                    .unwrap(),
                source: (*source).to_owned(),
                ..Files::named(name)
            };
            block_on_io(load(name, files)).unwrap()
        })
        .collect();
    let registry =
        Registry::at(home.join("plugins"), home.join("allowed.json"), || {})
            .with_built_in(loaded);
    block_on_io(registry.load_built_in());
    registry
}

/// ADR 0075, `run_started` and `run_landed`: as a run of a project
/// starts, the first plugin with a `run_started` that answers an id
/// names the run's issue, in the project's context and on its store
/// there; a plugin without the hook is skipped, and so is one that
/// answers nothing. `run_landed` hears what landed the same way. What
/// the plugin keeps of the project is read again after each.
#[test]
fn run_started_names_the_runs_issue_and_run_landed_hears_the_landing() {
    let home = tempfile::tempdir().unwrap();
    let projects = [project(home.path(), "p-1", "One", &["shop", "docs"])];
    // `probe` has neither hook; `quiet` answers nothing.
    let quiet = TRACKER.replace("return id", "return nil");
    let registry = registry_of_all(
        home.path(),
        &[("probe", PROBE), ("quiet", &quiet), ("tracker", TRACKER)],
    );
    registry.lists_projects(&projects);
    let kept = |plugin: &str| {
        let kv = block_on_io(registry.stores().of(plugin, "p-1")).unwrap();
        block_on_io(kv.everything()).unwrap()
    };
    let data = || {
        block_on_io(registry.project_data("p-1")).0["tracker"]["started"]
            ["input"]["run"]
            .clone()
    };
    assert_eq!(data(), Value::Null);

    // A new issue: the plugin makes one, and answers its id.
    let new = json!({
        "run": "r-1", "issue": null, "parent": null,
        "text": "Log once", "repo": "shop",
    });
    assert_eq!(
        block_on_io(registry.run_started("p-1", new)),
        Some("is-r-1".to_owned())
    );
    let started = kept("tracker")["started"].clone();
    assert_eq!(
        started["input"],
        json!({ "run": "r-1", "text": "Log once", "repo": "shop" }),
        "a nil issue and parent are left out"
    );
    assert_eq!(started["project"], "p-1");
    assert_eq!(
        started["run"],
        json!({ "project": "p-1", "repos": repos_json(&projects[0].repos) })
    );
    // The one before it heard it too, and answered nothing.
    assert_eq!(kept("quiet")["started"]["input"]["run"], "r-1");
    assert!(kept("probe").is_empty());
    // Its `project_data` is read again, not kept from before.
    assert_eq!(data(), "r-1");

    // A fork, on its parent's issue.
    let fork = json!({
        "run": "r-2", "issue": "is-7a20", "parent": "r-1",
        "text": "Again", "repo": "docs",
    });
    assert_eq!(
        block_on_io(registry.run_started("p-1", fork.clone())),
        Some("is-7a20".to_owned())
    );
    assert_eq!(kept("tracker")["started"]["input"], fork);
    assert_eq!(data(), "r-2");

    // None answers: the run has no issue from the plugins.
    let nothing = json!({ "run": "r-3", "text": "nothing", "repo": "shop" });
    assert_eq!(block_on_io(registry.run_started("p-1", nothing)), None);

    // A landing reaches every plugin with the hook.
    let landed = json!({ "run": "r-2", "repos": ["shop", "docs"] });
    block_on_io(registry.run_landed("p-1", landed.clone()));
    for plugin in ["quiet", "tracker"] {
        let kept = kept(plugin);
        assert_eq!(kept["landed"]["input"], landed, "{plugin}");
        assert_eq!(kept["landed"]["project"], "p-1");
    }
}

/// The same rule where no registry lists projects, as in a run's own
/// reach: the run's home is where a chat starts by default, not its
/// project's first repository; and a hook in no project names one.
#[test]
fn a_runs_chat_starts_in_its_home_by_default() {
    let at = |name: &str| RepoAt {
        id: format!("id-{name}"),
        name: name.to_owned(),
        path: format!("/{name}"),
    };
    let own = ProjectAt {
        id: "p-1".into(),
        name: "One".into(),
        repos: vec![at("shop"), at("docs")],
    };
    let run = json!({ "project": "p-1", "repos": [at("docs")] });
    let place = Place::of_run(&run, Some(own.clone()));
    assert_eq!(place.home.as_deref(), Some("docs"));
    assert_eq!(
        start_at(&place, None, &json!({})),
        Ok(("p-1".to_owned(), "docs".to_owned()))
    );
    assert_eq!(
        start_at(&place, None, &json!({ "repo": "shop" })),
        Ok(("p-1".to_owned(), "shop".to_owned()))
    );
    assert!(start_at(&place, None, &json!({ "repo": "web" })).is_err());
    assert!(start_at(&place, None, &json!({ "project": "p-2" })).is_err());
    // A project's hook outside a run: its first repository.
    assert_eq!(
        start_at(&Place::of_project(own), None, &json!({})),
        Ok(("p-1".to_owned(), "shop".to_owned()))
    );
    // Of the app: no project of its own.
    let error = start_at(&Place::default(), None, &json!({})).unwrap_err();
    assert!(error.contains("needs the project"), "{error}");
}

/// ADR 0075, a package's declaration: `project_nav`, `project_menu` and
/// `project_data` are what a plugin's table says, and what its
/// declaration carries. The old names `repo_nav`, `repo_menu` and
/// `repo_data` are no fields of a plugin: a table that says them loads as
/// one that says nothing there, as with any unknown name.
#[test]
fn a_plugin_declares_its_project_entries_and_the_old_names_are_unknown() {
    let load_of = |source: &str| {
        let files = Files {
            manifest: Manifest::parse(&Manifest::text("probe", "Probe."))
                .unwrap(),
            source: source.to_owned(),
            ..Files::named("probe")
        };
        block_on_io(load("probe", files)).unwrap().declaration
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

/// ADR 0075, an action on a run: `env.run` has the run's project and,
/// of its repositories, those the run works in, its home first; a chat
/// it starts with no place named starts in the run's home, and its
/// `repository` folder is its home's, not the project's first.
#[test]
fn an_action_on_a_run_works_in_the_runs_repositories() {
    let home = tempfile::tempdir().unwrap();
    let projects = [project(home.path(), "p-1", "One", &["shop", "docs"])];
    let registry = registry_of(home.path(), PROBE);
    registry.lists_projects(&projects);
    let chats = Arc::new(Chats::default());
    let works_in = ["id-docs".to_owned()];
    let act = |action: &'static str| {
        let done = block_on_io(registry.action(
            heiko_luau_plugins_host::registry::ActionCall {
                plugin: "probe",
                action,
                args: &json!({}),
                run: "r1",
                project: Some("p-1"),
                repos: &works_in,
                state: &json!({}),
                settings: None,
                chats: Some(chats.clone()),
                decide: None,
                live: false,
                keyed: false,
            },
        ));
        assert_eq!(done.error, None);
        done
    };
    act("start");
    assert_eq!(
        chats.started.lock().unwrap().as_slice(),
        [("docs".to_owned(), "go".to_owned())]
    );
    // Its store is the project's.
    act("put_seen");
    let kv = block_on_io(registry.stores().of("probe", "p-1")).unwrap();
    let seen = block_on_io(kv.everything()).unwrap()["seen"].clone();
    let docs = &projects[0].repos[1];
    assert_eq!(seen["run"]["id"], "r1", "{seen}");
    assert_eq!(seen["run"]["project"], "p-1", "{seen}");
    assert_eq!(
        seen["run"]["repos"],
        repos_json(std::slice::from_ref(docs)),
        "{seen}"
    );
    assert_eq!(
        seen["project"]["repos"],
        repos_json(&projects[0].repos),
        "{seen}"
    );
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
          listed = heiko.await(cmd.files.repositories()),
          roots = heiko.await(cmd.files.roots()),
          docs = heiko.await(cmd.files.repository("docs")),
        }
        return "ok"
      end,
    },
  },
})
"#;

/// ADR 0075, a run's context: `env.run` is `{ id, kind, project, repos,
/// repo_kind, model, turn }`, `project` its project's id and `repos` the
/// repositories it works in, its home first; `env.project` is the whole
/// project, with the repositories the run does not work in too. Its
/// store is its project's, by id, and never one named by its home; its
/// `repository` folder is its home's, with the project's other
/// repositories reached by name.
#[test]
fn a_runs_env_names_its_project_and_the_repositories_it_works_in() {
    let home = tempfile::tempdir().unwrap();
    let project = project(home.path(), "p-1", "Acme", &["shop", "docs"]);
    // The run works in `docs`, which is not the project's first.
    let works_in = [project.repos[1].clone()];
    let files = Files {
        manifest: Manifest::parse(&Manifest::text("probe", "Probe.")).unwrap(),
        source: RUNS.to_owned(),
        ..Files::named("probe")
    };
    let loaded = block_on_io(load("probe", files)).unwrap();
    let settings = loaded.declaration.default_settings();
    let stores = Arc::new(Stores::memory());
    let plugins = LuauPlugins::new(
        vec![Active { loaded, settings }],
        heiko_luau_plugins_host::place::run_info(
            "chat", "p-1", &works_in, None, "m",
        ),
        None,
    )
    .with_stores(stores.clone())
    .with_project(&project)
    .with_files(None, home.path().join("blobs"))
    .with_folders(Some(works_in[0].dir.clone()), None);
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("where", json!({})))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let agent = Agent::new(llm).plugin(plugins);
    let (run, state) = block_on_io(async {
        let mut run = agent.start("where am I", &store);
        let id = run.id();
        let events: Vec<RunEvent> = run.events().collect().await;
        run.outcome().await.unwrap();
        let state = events
            .iter()
            .rev()
            .find_map(|event| match event {
                RunEvent::PluginReport { body, .. } => {
                    match serde_json::from_value(body.clone()) {
                        Ok(heiko_luau_plugins::Record::State {
                            state, ..
                        }) => Some(state),
                        _ => None,
                    }
                }
                _ => None,
            })
            .expect("the plugin's state");
        (id, state)
    });
    let seen = &state["seen"];
    let docs = json!({
        "id": "id-docs", "name": "docs",
        "path": project.repos[1].checkout.display().to_string(),
    });
    assert_eq!(seen["run"]["id"], json!(run.0.as_ref()), "{seen}");
    assert_eq!(seen["run"]["kind"], "chat");
    assert_eq!(seen["run"]["project"], "p-1");
    assert_eq!(seen["run"]["repos"], json!([docs]), "{seen}");
    assert_eq!(seen["run"]["model"], "m");
    assert_eq!(seen["run"].get("repo"), None, "`run.repo` is gone: {seen}");
    assert_eq!(
        seen["project"],
        json!({
            "id": "p-1", "name": "Acme",
            "repos": repos_json(&project.repos),
        }),
        "{seen}"
    );
    // Its `repository` folder is its home's; the project's other
    // repositories are found by name, and listed with their project.
    assert_eq!(
        seen["roots"]["repository/probe"],
        json!(works_in[0].dir.join("probe").display().to_string())
    );
    assert_eq!(seen["docs"], json!(works_in[0].dir.display().to_string()));
    let listed: Vec<(&str, &str)> = seen["listed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|repo| {
            (
                repo["name"].as_str().unwrap(),
                repo["project"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(listed, [("shop", "p-1"), ("docs", "p-1")]);

    // Its store is its project's, by id.
    let of = |project: &str| {
        let kv = block_on_io(stores.of("probe", project)).unwrap();
        block_on_io(kv.everything()).unwrap()
    };
    assert_eq!(of("p-1").get("seen"), Some(&json!(true)));
    assert!(of("docs").is_empty() && of("shop").is_empty());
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
  run_landed = function(input, model, env)
    heiko.give(cmd.store.put("landed/" .. input.run, input.repos))
  end,
  app = function(_, model, env) return { run = env.run, project = env.project or "none" } end,
  actions = {
    seen = function(args, model, env) return { run = env.run, project = env.project } end,
    put = function(args) heiko.give(cmd.store.put(args.key, args.value)) end,
    start = function(args) return heiko.await(cmd.chats.start(args)) end,
    listed = function() return heiko.await(cmd.files.repositories()) end,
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

/// ADR 0075, the test framework: a fake run (`t.run`) is in a project.
/// `spec.project` is its id (`test` unless given), `spec.project_name`
/// its name, `spec.run_repos` the repositories the run works in
/// (`env.run.repos`; the one repository `test` unless given) and
/// `spec.project_repos` all the project's (`env.project.repos`; the
/// run's unless given). Its own store is under its project's id among
/// `run.stores`; a job's fakes are `cmd.projects()` and
/// `cmd.stores(project)`; a fake chat starts in the run's project and
/// first repository and answers `{ run, project, repo }`; and each
/// repository `spec.repos` lists is in the run's project unless it says
/// another.
#[test]
fn the_fake_run_of_a_test_is_in_a_project() {
    let files = Files {
        source: FAKED.into(),
        tests: std::collections::BTreeMap::from([(
            "projects".to_owned(),
            r#"
local heiko = require("heiko")
local t = heiko.test
t.case("a fake run is in the project `test` by default", function()
  local run = t.run({})
  local seen = run:action("seen")
  local test = { { id = "test", name = "test", path = "/test" } }
  t.equal(seen.run.project, "test")
  t.equal(seen.run.repos, test)
  t.equal(seen.run.repo, nil, "run.repo is gone")
  t.equal(seen.project, { id = "test", name = "test", repos = test })
  t.equal(run:page("seen").params.project, "test")
  t.equal(run:page("seen").project.id, "test")
  t.equal(run:project_data().run.project, "test")
  t.equal(run:recover({ runs = {} }).project.name, "test")
  t.equal(run:app().project, "none", "the app has no project")
  run:action("put", { key = "k", value = 1 })
  t.equal(run.stores.test, run.store)
  t.equal(run.store.k, 1)
end)
t.case("a fake run takes its project and repositories", function()
  local run = t.run({
    project = "p-1", project_name = "Acme",
    run_repos = { { id = "r-docs", name = "docs", path = "/w/docs" } },
    project_repos = { { name = "shop" }, { id = "r-docs", name = "docs", path = "/w/docs" } },
    stores = { other = { k = "theirs" } },
    store = { k = "mine" },
    repos = { { name = "shop" }, { name = "web", project = "p-2" } },
  })
  local seen = run:action("seen")
  t.equal(seen.run.project, "p-1")
  t.equal(seen.run.repos, { { id = "r-docs", name = "docs", path = "/w/docs" } })
  t.equal(seen.project, { id = "p-1", name = "Acme", repos = {
    { id = "shop", name = "shop", path = "/shop" },
    { id = "r-docs", name = "docs", path = "/w/docs" },
  } })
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
  -- A chat starts in the run's project and home, and answers both.
  t.equal(run:action("start", { text = "go" }), { run = "chat_1", project = "p-1", repo = "docs" })
  t.equal(run:action("start", { text = "go", project = "p-2", repo = "web" }),
    { run = "chat_2", project = "p-2", repo = "web" })
  t.errors(function() run:action("start", { text = "go", project = "p-2" }) end, "name its `repo`")
  t.equal(run.chats[1], { kind = "start", project = "p-1", repo = "docs", text = "go" })
  -- A chat started on an issue says which.
  run:action("start", { text = "go", issue = "is-7a20" })
  t.equal(run.chats[3], { kind = "start", project = "p-1", repo = "docs", text = "go", issue = "is-7a20" })
  -- Each repository listed says its project: the run's unless given.
  local listed = run:action("listed")
  t.equal({ listed[1].project, listed[2].project }, { "p-1", "p-2" })
end)
t.case("a fake run tells the plugin of runs that start and land", function()
  local run = t.run({ project = "p-1", run_repos = { { name = "docs" } } })
  -- `run:started` answers the issue's id; `repo` is the run's home.
  t.equal(run:started({ run = "r2", text = "Log once" }), "is-r2")
  t.equal(run.store["issue/is-r2"], {
    input = { run = "r2", text = "Log once", repo = "docs" }, project = "p-1",
  })
  t.equal(run:started({ run = "r3", issue = "is-7a20", parent = "r2", text = "Again", repo = "shop" }), "is-7a20")
  t.equal(run.store["issue/is-7a20"].input.parent, "r2")
  t.equal(run.store["issue/is-7a20"].input.repo, "shop")
  t.equal(run:started({ run = "r4", text = "nothing" }), nil)
  run:landed({ run = "r2", repos = { "docs", "shop" } })
  t.equal(run.store["landed/r2"], { "docs", "shop" })
end)
t.case("the old names are gone", function()
  t.equal(heiko.cmd.repos, nil)
  t.equal(type(heiko.cmd.projects), "function")
  t.equal(heiko.cmd.projects().op, "project_stores")
  t.equal(heiko.cmd.stores("p").get("k"), { op = "project_store_get", args = { project = "p", key = "k" } })
  t.equal(heiko.cmd.chats.start({ project = "p", repo = "r", text = "x" }),
    { op = "chat_start", args = { project = "p", repo = "r", text = "x" } })
  t.equal(heiko.ui.image({ id = "b" }, "image/png", "p", 2).fetch, { blob = { id = "b" }, project = "p" })
end)
"#
            .to_owned(),
        )]),
        ..Files::named("faked")
    };
    let loaded = block_on_io(load("faked", files)).unwrap();
    let results = block_on_io(loaded.test(Default::default()));
    assert_eq!(results.len(), 4, "{results:?}");
    for result in &results {
        assert!(result.passed, "{}: {:?}", result.name, result.error);
    }
}

/// ADR 0075, `t.loop`: a loop's run is in the project `spec.project`
/// (`test` unless given), working in the one repository `test`, whose
/// path is the loop's workspace; what it came to says the project.
#[tokio::test(flavor = "multi_thread")]
async fn a_loops_run_is_in_a_project() {
    let files = Files {
        source: r#"
local heiko = require("heiko")
return heiko.plugin({
  start = function(plan, model, env)
    model.run = env.run
    model.project = env.project
  end,
})
"#
        .into(),
        ..Files::named("looped")
    };
    for (spec, id) in [
        (json!({ "model": [{ "text": "Done." }] }), "test"),
        (
            json!({ "model": [{ "text": "Done." }], "project": "p-1" }),
            "p-1",
        ),
    ] {
        let came = heiko_luau_plugins_host::looping::run(&files, &spec)
            .await
            .unwrap();
        assert_eq!(came["project"], json!(id), "{came}");
        let state = &came["state"];
        assert_eq!(state["run"]["project"], json!(id), "{state}");
        assert_eq!(state["run"]["repos"][0]["name"], "test", "{state}");
        assert_eq!(state["run"]["repos"][0]["id"], "test", "{state}");
        assert!(
            state["run"]["repos"][0]["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("/work")),
            "{state}"
        );
        assert_eq!(state["run"].get("repo"), None, "{state}");
        assert_eq!(state["project"]["id"], json!(id), "{state}");
        assert_eq!(state["project"]["repos"], state["run"]["repos"], "{state}");
    }
}
