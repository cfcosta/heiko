//! Only the passing versions on trunk can contribute plugins.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use heiko_luau_plugins::{
    PackageSource,
    Standing,
    jobs::{Due, Schedule},
    registry::{Registry, Setup},
    runtime::{Files, Loaded, Manifest, load},
};
use heiko_testing::block_on_io;
use heiko_vcs::{Checkout, Identity, JjRepository};

use crate::common::{
    active_names,
    first_standing as standing,
    init_checkout,
    jj_vcs,
    load_described_plugin,
    load_plugin,
    open_registry,
    open_with,
    single_plugin_checkout,
    write_plugin_folder,
};

const TOOL_ONLY: &str = r#"
local heiko = require("heiko")
return heiko.plugin {
  tools = { hello = { description = "Hello.", call = function() return "hi" end } },
}
"#;

const BLOCKING: &str = r#"
local heiko = require("heiko")
return heiko.plugin {
  tools = { hello = { description = "Hello.", call = function() return "hi" end } },
  before_tool = function(call, model, env)
    if call.name == "exec_command" then return heiko.block("no") end
  end,
}
"#;

const PASSING: &str = r#"
local heiko = require("heiko")
local t = heiko.test
t.case("says hi", function() t.equal(t.run{}:tool("hello"), "hi") end)
"#;

const FAILING: &str = r#"
local heiko = require("heiko")
local t = heiko.test
t.case("says bye", function() t.equal(t.run{}:tool("hello"), "bye") end)
"#;

const BROKEN: &str = "not valid luau(((";

/// What `greet`'s `heiko.toml` says of `plugin`.
fn described(plugin: &str) -> &'static str {
    if plugin == BLOCKING {
        "Says hello, and blocks rm."
    } else {
        "Says hello."
    }
}

/// A checkout whose trunk holds the plugin `greet` with `plugin` and,
/// when given, a test file.
fn checkout(
    home: &std::path::Path,
    n: usize,
    plugin: &str,
    test: Option<&str>,
) -> (JjRepository, String) {
    single_plugin_checkout(
        home.join(format!("v{n}")),
        "greet",
        described(plugin),
        plugin,
        test,
    )
}

/// Reload `registry` from a fresh `greet` checkout `v{n}` and return its trunk commit.
fn reload_greet(
    home: &std::path::Path,
    registry: &Registry,
    n: usize,
    plugin: &str,
    test: Option<&str>,
) -> String {
    let (repo, trunk) = checkout(home, n, plugin, test);
    block_on_io(registry.reload(&repo, &trunk));
    trunk
}

/// Open a registry under `home` and reload it with `greet`.
fn greet_registry(
    home: &std::path::Path,
    plugin: &str,
    test: Option<&str>,
) -> Registry {
    let registry = open_registry(home);
    reload_greet(home, &registry, 1, plugin, test);
    registry
}

fn active_description(registry: &Registry) -> Option<String> {
    block_on_io(registry.active())
        .first()
        .map(|active| active.loaded.declaration.description.clone())
}

#[test]
fn a_rejected_update_deactivates_a_plugin_until_repaired() {
    let home = tempfile::tempdir().unwrap();
    let refreshed = Arc::new(AtomicUsize::new(0));
    let seen = refreshed.clone();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("disabled.json"),
        move || {
            seen.fetch_add(1, Ordering::SeqCst);
        },
        Default::default(),
    );

    // A tool: it activates immediately.
    let (v1, trunk) = checkout(home.path(), 1, TOOL_ONLY, Some(PASSING));
    block_on_io(registry.reload(&v1, &trunk));
    assert_eq!(standing(&registry), Standing::Active);
    assert_eq!(
        active_description(&registry).as_deref(),
        Some("Says hello.")
    );
    let overview = block_on_io(registry.overview());
    assert_eq!(overview.commit.as_deref(), Some(trunk.as_str()));
    assert!(overview.plugins[0].tests.iter().all(|test| test.passed));
    assert_eq!(refreshed.load(Ordering::SeqCst), 1);

    // It gains `before_tool`: it activates immediately once its tests pass.
    let (v2, trunk) = checkout(home.path(), 2, BLOCKING, Some(PASSING));
    block_on_io(registry.reload(&v2, &trunk));
    assert_eq!(standing(&registry), Standing::Active);
    assert_eq!(
        active_description(&registry).as_deref(),
        Some("Says hello, and blocks rm.")
    );
    block_on_io(registry.reload(&v2, &trunk));
    assert_eq!(standing(&registry), Standing::Active);

    for (n, source, tests, status) in [
        (3, BLOCKING, Some(FAILING), Standing::Failing),
        (5, "return heiko.plugin {", None, Standing::Broken),
    ] {
        let (broken, trunk) = checkout(home.path(), n, source, tests);
        let cold = open_registry(home.path());
        for current in [&registry, &cold] {
            block_on_io(current.reload(&broken, &trunk));
            let overview = block_on_io(current.overview());
            let [entry] = overview.plugins.as_slice() else {
                panic!("{overview:?}");
            };
            assert_eq!(entry.standing(), status);
            assert!(entry.declaration().is_none());
            assert!(active_names(current).is_empty());
        }
        reload_greet(home.path(), &registry, n + 1, TOOL_ONLY, Some(PASSING));
        assert_eq!(
            active_description(&registry).as_deref(),
            Some("Says hello.")
        );
    }
}

/// A plugin's own settings page is drawn on the host, of the settings it
/// is given (ADR 0029); one that is not loaded says so.
#[test]
fn enabling_a_published_package_uses_the_same_revision_without_vcs() {
    for (tests, expected) in
        [(PASSING, Standing::Active), (FAILING, Standing::Failing)]
    {
        let home = tempfile::tempdir().unwrap();
        let registry = open_registry(home.path());
        block_on_io(registry.set_enabled("greet", false)).unwrap();
        let trunk =
            reload_greet(home.path(), &registry, 1, TOOL_ONLY, Some(tests));
        let disabled = block_on_io(registry.overview());
        assert_eq!(disabled.plugins[0].standing(), Standing::Disabled);
        assert!(disabled.plugins[0].tests.is_empty());
        assert!(active_names(&registry).is_empty());

        // No VCS service was bound. Enabling must test the saved source.
        for enabled in [true, false, true] {
            block_on_io(registry.set_enabled("greet", enabled)).unwrap();
            let overview = block_on_io(registry.overview());
            assert_eq!(overview.commit.as_deref(), Some(trunk.as_str()));
            let entry = &overview.plugins[0];
            assert_eq!(
                entry.standing(),
                if enabled {
                    expected
                } else {
                    Standing::Disabled
                }
            );
            assert_eq!(!entry.tests.is_empty(), enabled);
            let live = enabled && expected == Standing::Active;
            assert_eq!(entry.declaration().is_some(), live);
            assert_eq!(
                active_names(&registry),
                if live { vec!["greet"] } else { vec![] }
            );
        }
    }
}

#[test]
fn a_settings_page_is_drawn_of_the_settings_given() {
    const PAGED: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { tools = { hello = { description = "Hello.", call = function() return "hi" end } },
  settings = {
    schema = { type = "object", properties = { loud = { type = "boolean" } } },
    default = { loud = false },
    view = function(settings, env)
      return ui.stack { ui.text(settings.loud and "loud" or "quiet"), ui.toggle("loud", "Shout") }
    end,
  },
}
"#;
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), PAGED, None);
    assert_eq!(standing(&registry), Standing::Active);
    let page = block_on_io(
        registry.settings_page("greet", serde_json::json!({ "loud": true })),
    );
    assert_eq!(
        page.page.unwrap(),
        serde_json::json!({ "piece": "stack", "children": [
            { "piece": "text", "text": "loud" },
            { "piece": "toggle", "key": "loud", "label": "Shout" },
        ] })
    );
    let declared = &block_on_io(registry.overview()).plugins[0];
    assert!(declared.declaration().unwrap().hooks.settings_view);

    let mut first = registry
        .plugin("greet", heiko_luau_plugins::Scope::App)
        .unwrap();
    let second = registry
        .plugin("greet", heiko_luau_plugins::Scope::App)
        .unwrap();
    assert!(Arc::ptr_eq(&first.loaded, &second.loaded));
    first.settings["loud"] = serde_json::json!(true);
    assert_eq!(second.settings["loud"], false);
    assert!(
        block_on_io(registry.settings_page("other", serde_json::json!({})))
            .page
            .is_err()
    );

    reload_greet(home.path(), &registry, 2, PAGED, Some(FAILING));
    assert_eq!(standing(&registry), Standing::Failing);
    let rejected = block_on_io(
        registry.settings_page("greet", serde_json::json!({ "loud": true })),
    );
    assert!(rejected.page.is_err());
}

/// Writes `greet` into a workspace `dir`: its plugin and, when given, a
/// test file.
fn write_greet(dir: &std::path::Path, plugin: &str, test: Option<&str>) {
    write_plugin_folder(dir, "greet", described(plugin), plugin, test);
}

#[test]
fn checkout_files_cannot_grant_themselves_tools() {
    use heiko_luau_plugins::{LuauPluginsHost, LuauSettings, REPO};
    use heiko_ui_plugin::{
        HostHalf as _,
        WorkspaceDir,
        services::names,
        testing::run_ctx,
    };

    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    write_greet(workspace.path(), TOOL_ONLY, Some(PASSING));
    let registry = open_registry(home.path());
    let mut run = run_ctx();
    run.services = run.services.offer(
        names::WORKSPACE_DIR,
        WorkspaceDir(workspace.path().to_owned()),
    );
    use heiko_ui_plugin::RepoPurpose::{Code, PluginSource};
    for (name, purpose, expected) in [
        (REPO, PluginSource, vec!["plugin_test"]),
        (REPO, Code, vec![]),
        ("renamed", PluginSource, vec!["plugin_test"]),
    ] {
        let repo = run.checkout.as_mut().unwrap();
        repo.name = name.into();
        repo.purpose = purpose;
        repo.checkout = home.path().join("plugins");
        let plugins = block_on_io(LuauPluginsHost.agent_plugins(
            &registry,
            &run,
            &LuauSettings::default(),
        ))
        .unwrap();
        let tools = plugins
            .iter()
            .flat_map(|p| p.tools())
            .map(|t| t.name().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(tools, expected, "{name} as {purpose:?}");
    }
    use heiko_ui_plugin::agents::{AgentId, Identity};
    let identity = Identity {
        id: AgentId::allocate(),
        name: String::from("alex").try_into().unwrap(),
        purpose: String::from("write").try_into().unwrap(),
        servers: Default::default(),
    };
    run.owner = identity.into();
    let plugins = block_on_io(LuauPluginsHost.agent_plugins(
        &registry,
        &run,
        &LuauSettings::default(),
    ))
    .unwrap();
    assert!(
        plugins
            .iter()
            .flat_map(|p| p.tools())
            .all(|t| t.name() != "plugin_test")
    );
}

/// A button's action runs on the state the run has, under the person's
/// settings, and its view is drawn from the state it left; one that
/// fails, or that the plugin lacks, leaves the state as it was and says
/// why (ADR 0045).
#[test]
fn an_action_changes_the_state_and_draws_it() {
    const COUNTER: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { tools = { hello = { description = "Hello.", call = function() return "hi" end } },
  settings = {
    schema = { type = "object", properties = { step = { type = "integer" } } },
    default = { step = 1 },
  },
  view = function(state, env)
    return { status = ui.status_line(tostring(state.n or 0)) }
  end,
  actions = {
    add = function(args, model, env)
      model.n = (model.n or 0) + env.settings.step * (args.times or 1)
      heiko.log("added")
    end,
    broken = function(args, model, env) error("no luck") end,
  },
}
"#;
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), COUNTER, None);
    assert_eq!(standing(&registry), Standing::Active);
    let act = |action: &str, state: serde_json::Value| {
        block_on_io(registry.action(heiko_luau_plugins::registry::ActionCall {
            target: &block_on_io(crate::common::action_target(
                &registry, "greet", "r1", &state,
            )),
            action,
            args: &serde_json::json!({ "times": 2 }),

            settings: Some(&serde_json::json!({ "step": 5 })),
            chats: None,
            decide: None,
        }))
    };

    let done = act("add", serde_json::json!({ "n": 1 }));
    assert_eq!(done.error, None);
    assert_eq!(done.state, serde_json::json!({ "n": 11 }));
    assert_eq!(done.logs, ["added"]);
    assert_eq!(
        done.view.unwrap()["status"]["text"],
        serde_json::json!("11")
    );

    for action in ["broken", "missing"] {
        let failed = act(action, serde_json::json!({ "n": 1 }));
        assert_eq!(failed.state, serde_json::json!({ "n": 1 }), "{action}");
        assert_eq!(failed.view, None);
        let (hook, _) = failed.error.unwrap();
        assert_eq!(hook, format!("actions.{action}"));
    }
}

const TITLES: &str = r#"
local heiko = require("heiko")
return heiko.plugin {
  fills = { "heiko.title" },
  title = function(run, model, env)
    return "Asked: " .. run.task
  end,
}
"#;

#[test]
fn a_plugin_title_is_bounded_by_the_slot() {
    use heiko_luau_plugins::slots::LuauTitle;
    use heiko_ui_plugin::title::Title;
    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());
    let title = LuauTitle(registry.clone());
    let (v1, trunk) = checkout(home.path(), 1, TITLES, None);
    block_on_io(registry.reload(&v1, &trunk));
    assert_eq!(standing(&registry), Standing::Active);
    assert_eq!(
        block_on_io(title.write("fix it", "m")).unwrap().as_deref(),
        Some("Asked: fix it")
    );
    let long = "x".repeat(100);
    let written = block_on_io(title.write(&long, "m")).unwrap().unwrap();
    assert_eq!(written.chars().count(), heiko_ui_plugin::title::MAX_CHARS);
}

const TITLE_CHOICES: [&str; 2] = ["alpha", "beta"];

fn title_package(name: &str, revision: &str) -> String {
    format!(
        r#"
local h = require("heiko")
return h.plugin {{
    fills = {{ "heiko.title" }},
    title = function(run) return "{name}{revision}: " .. run.task end,
}}
"#
    )
}

fn title_checkout(
    root: &std::path::Path,
    alpha: String,
    beta: String,
) -> (JjRepository, String) {
    let files = TITLE_CHOICES
        .into_iter()
        .zip([alpha, beta])
        .flat_map(|(name, source)| {
            [
                (
                    format!("{name}/heiko.toml"),
                    Manifest::text(name, "Title policy."),
                ),
                (format!("{name}/src/plugin.luau"), source),
            ]
        })
        .collect::<Vec<_>>();
    init_checkout(root, &files)
}

fn check_title_policy(
    registry: &Registry,
    expected_active: &[(&str, &str)],
    preferred: Option<&str>,
) {
    use heiko_luau_plugins::{
        registry::UnavailableTitlePolicy,
        slots::LuauTitle,
    };
    use heiko_ui_plugin::title::Title;

    let policy = registry.title_policy();
    let candidates = expected_active
        .iter()
        .map(|(name, _)| *name)
        .collect::<Vec<_>>();
    assert_eq!(policy.candidates, candidates);
    assert_eq!(policy.preferred.as_deref(), preferred);
    let selected = if let Some(name) = preferred {
        expected_active
            .iter()
            .find(|(candidate, _)| *candidate == name)
    } else {
        expected_active.first()
    };
    assert_eq!(policy.effective.as_deref(), selected.map(|(name, _)| *name));
    let result = block_on_io(LuauTitle(registry.clone()).write("task", "m"));
    match (selected, preferred) {
        (Some((_, identifier)), _) => assert_eq!(
            result.unwrap().as_deref(),
            Some(format!("{identifier}: task").as_str())
        ),
        (None, Some(package)) => {
            let error = result.unwrap_err();
            assert_eq!(
                error
                    .downcast_ref::<UnavailableTitlePolicy>()
                    .unwrap()
                    .package,
                package
            );
        }
        (None, None) => assert_eq!(result.unwrap(), None),
    }
}

#[test]
fn title_policy_choice_keeps_both_packages_active() {
    let home = tempfile::tempdir().unwrap();
    let (repo, trunk) = title_checkout(
        &home.path().join("versions"),
        title_package("alpha", ""),
        title_package("beta", ""),
    );
    let registry = open_registry(home.path());
    block_on_io(registry.reload(&repo, &trunk));
    let all = [("alpha", "alpha"), ("beta", "beta")];
    check_title_policy(&registry, &all, None);
    for preferred in [Some("beta"), Some("alpha"), None] {
        registry.set_title_policy(preferred.map(str::to_owned));
        check_title_policy(&registry, &all, preferred);
    }
    registry.set_title_policy(Some("beta".into()));
    block_on_io(registry.reload(&repo, &trunk));
    check_title_policy(&registry, &all, Some("beta"));
}

#[hegel::test(test_cases = 24)]
fn title_policy_choice_models_failure_and_reload(tc: hegel::TestCase) {
    use hegel::generators as gs;

    let home = tempfile::tempdir().unwrap();
    let versions = |tag: &str| {
        title_checkout(
            &home.path().join(tag),
            title_package("alpha", ""),
            title_package("beta", ""),
        )
    };
    let (repo, trunk) = versions("original");
    let registry = open_registry(home.path());
    block_on_io(registry.reload(&repo, &trunk));

    let preference = tc.draw(gs::sampled_from(
        &[None, Some("alpha"), Some("beta"), Some("missing")][..],
    ));
    registry.set_title_policy(preference.map(str::to_owned));
    let all = [("alpha", "alpha"), ("beta", "beta")];
    check_title_policy(&registry, &all, preference);

    let disabled = tc.draw(gs::sampled_from(&TITLE_CHOICES[..]));
    block_on_io(registry.set_enabled(disabled, false)).unwrap();
    let remaining: Vec<_> = all
        .into_iter()
        .filter(|(name, _)| *name != disabled)
        .collect();
    check_title_policy(&registry, &remaining, preference);
    block_on_io(registry.set_enabled(disabled, true)).unwrap();
    check_title_policy(&registry, &all, preference);

    let (broken, bad) = title_checkout(
        &home.path().join("broken"),
        if disabled == "alpha" {
            BROKEN.to_owned()
        } else {
            title_package("alpha", "")
        },
        if disabled == "beta" {
            BROKEN.to_owned()
        } else {
            title_package("beta", "")
        },
    );
    block_on_io(registry.reload(&broken, &bad));
    check_title_policy(&registry, &remaining, preference);
    let (fixed, fresh) = title_checkout(
        &home.path().join("repaired"),
        title_package("alpha", " v2"),
        title_package("beta", " v2"),
    );
    block_on_io(registry.reload(&fixed, &fresh));
    check_title_policy(
        &registry,
        &[("alpha", "alpha v2"), ("beta", "beta v2")],
        preference,
    );
}

/// A plugin fills only the slots a Luau plugin may, and only with what
/// each needs.
#[test]
fn a_plugin_fills_only_what_it_may() {
    let refused = |source: &str| {
        let files = Files {
            source: source.into(),
            ..Files::named("greet")
        };
        block_on_io(load("greet", files)).unwrap_err()
    };
    let vcs = refused(
        r#"return require("heiko").plugin { fills = { "heiko.vcs" } }"#,
    );
    assert!(vcs.contains("`heiko.vcs`"), "{vcs}");
    let no_hook = refused(
        r#"return require("heiko").plugin { fills = { "heiko.title" } }"#,
    );
    assert!(no_hook.contains("a `title` hook"), "{no_hook}");
}

/// A plugin that fills `heiko.notify` sends each notice where it reaches:
/// here, a server on this computer that hears the notice's words.
#[test]
fn a_plugin_sends_heiko_s_notices_on() {
    use std::io::{Read, Write};

    use heiko_luau_plugins::slots::LuauNotify;
    use heiko_ui_plugin::notify::{Notice, Notify};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let heard = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buffer = vec![0u8; 4096];
        let read = stream.read(&mut buffer).unwrap();
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        );
        String::from_utf8_lossy(&buffer[..read]).into_owned()
    });
    let source = format!(
        r#"
local heiko = require("heiko")
return heiko.plugin {{
  uses = {{ network = {{ "127.0.0.1" }} }},
  fills = {{ "heiko.notify" }},
  notify = function(notice, model, env)
    heiko.await(heiko.cmd.http.request({{ method = "POST", url = "http://127.0.0.1:{port}/", body = notice.title .. ": " .. notice.body }}))
  end,
}}
"#
    );
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let home = tempfile::tempdir().unwrap();
    let registry = open_with(
        home.path(),
        Setup {
            runtime: Some(runtime.handle().clone()),
            ..Default::default()
        },
    );
    let (v1, trunk) = checkout(home.path(), 1, &source, None);
    block_on_io(registry.reload(&v1, &trunk));
    LuauNotify(registry).show(
        Notice {
            title: "Ready to land".into(),
            body: "fix the login".into(),
        },
        Box::new(|| {}),
    );
    let request = heard.join().unwrap();
    assert!(
        request.ends_with("Ready to land: fix the login"),
        "{request}"
    );
}

const FORGE: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { secrets = { "forge-token" } },
  fills = { "heiko.forge" },
  forge = {
    name = "Gitea at home",
    id = "home",
    host = "git.home.lan",
    token = "forge-token",
    account = function(input, model, env) return "cainã" end,
    repos = function(input, model, env)
      return { { name = "me/heiko", description = "the agent", branch = "trunk" } }
    end,
    can_push = function(input, model, env) return input.repo == "me/heiko" end,
    pull_status = function(input, model, env)
      return { state = "open", head_sha = "abc", mergeable = true, review = "none", checks = "passed" }
    end,
  },
}
"#;

fn forge_source(
    registry: &Registry,
) -> Arc<heiko_ui_plugin::forge::ForgeSource> {
    use heiko_luau_plugins::{LuauPluginsHost, LuauPluginsUi};
    use heiko_ui_plugin::{HostHalf, UiPlugin, slots::Fills};

    let mut fills = Fills::default();
    fills.filling(
        LuauPluginsUi.name(),
        &LuauPluginsUi.declaration().reach.fills,
    );
    LuauPluginsHost.fill(registry, &mut fills);
    fills.get(&heiko_ui_plugin::forge::FORGE).unwrap()
}

#[test]
fn a_github_grant_uses_only_the_bundled_connection() {
    use heiko_luau_plugins::{built_in, names::GITHUB};
    let declaration = FORGE.replace(r#"id = "home""#, r#"id = "github""#);
    let source = declaration.replace("git.home.lan", "github.com");
    for (name, script) in [("greet", &source), (GITHUB, &declaration)] {
        let files = Files {
            source: script.clone(),
            ..Files::named(name)
        };
        let message = block_on_io(load(name, files)).unwrap_err();
        assert!(message.contains("github forge ID"), "{message}");
    }
    // A personal replacement with the same name and host is still a
    // different program. It must not inherit delegated reads.
    let home = tempfile::tempdir().unwrap();
    let local = crate::common::loaded_registry(
        home.path(),
        GITHUB,
        "Local forge",
        &source,
        None,
    );
    let provider = forge_source(&local)().unwrap();
    assert!(provider.id().is_github());
    assert!(!provider.permits_agent_requests());

    let installed = tempfile::tempdir().unwrap();
    let connection =
        block_on_io(load(GITHUB, built_in::files(GITHUB).unwrap())).unwrap();
    let registry = open_with(
        installed.path(),
        Setup {
            built_in: vec![connection],
            ..Default::default()
        },
    );
    block_on_io(registry.load_built_in());
    assert!(forge_source(&registry)().unwrap().permits_agent_requests());
}

#[test]
fn a_forge_request_keeps_the_plugin_that_was_authorized() {
    let home = tempfile::tempdir().unwrap();
    let second = FORGE.replace("home", "other").replace("abc", "def");
    let registry = crate::common::registry_with_built_ins(
        home.path(),
        &[("alpha", FORGE), ("beta", &second)],
    );
    let acquire = forge_source(&registry);
    let first = acquire().unwrap();
    assert_eq!(first.id().as_str(), "home");
    block_on_io(registry.set_enabled("alpha", false)).unwrap();
    let next = acquire().unwrap();
    assert_eq!(next.id().as_str(), "other");
    let repo = "me/heiko".parse().unwrap();
    assert_eq!(first.clone_url(&repo), "https://git.home.lan/me/heiko.git");
    assert_eq!(
        block_on_io(first.pull_status("me/heiko", 1, None))
            .unwrap()
            .head_sha,
        "abc"
    );
    assert_eq!(
        block_on_io(next.pull_status("me/heiko", 1, None))
            .unwrap()
            .head_sha,
        "def"
    );
    block_on_io(registry.set_enabled("beta", false)).unwrap();
    assert!(acquire().is_none());
}

/// A plugin that fills `heiko.forge` is the forge heiko clones from and
/// pushes to: it is named and placed by its `forge` table, signed in by
/// the secret it names, which only heiko's remote reads, and asked the
/// rest through its hooks.
#[test]
fn a_plugin_fills_the_forge_slot() {
    use heiko_ui_plugin::forge::Checks;
    let home = tempfile::tempdir().unwrap();
    let registry = open_with(
        home.path(),
        Setup {
            config: Some(home.path().join("config")),
            ..Default::default()
        },
    );
    let (v1, trunk) = checkout(home.path(), 1, FORGE, None);
    block_on_io(registry.reload(&v1, &trunk));
    let acquire = forge_source(&registry);
    let forge = acquire().unwrap();
    let me = "me/heiko".parse().unwrap();
    assert_eq!(
        (forge.name(), forge.id().as_str()),
        ("Gitea at home", "home")
    );
    assert_eq!(forge.clone_url(&me), "https://git.home.lan/me/heiko.git");
    assert_eq!(
        forge.repository_of("git@git.home.lan:me/heiko.git"),
        Some(me.clone())
    );
    assert_eq!(forge.repository_of("https://github.com/me/heiko"), None);

    // Signed out until its secret is set.
    assert_eq!(block_on_io(forge.signed_in()), None);
    let error = block_on_io(forge.remote(&me)).unwrap_err().to_string();
    assert!(error.contains("forge-token"), "{error}");
    block_on_io(registry.set_secret(
        "greet",
        &"forge-token".parse().unwrap(),
        &heiko_ui_plugin::credentials::KeyValue::parse("t0k3n").unwrap(),
    ))
    .unwrap();
    assert_eq!(block_on_io(forge.signed_in()).as_deref(), Some("cainã"));
    let remote = block_on_io(forge.remote(&me)).unwrap();
    assert_eq!(remote.token.as_deref(), Some("t0k3n"));
    // A secret it does not name is refused.
    assert!(
        block_on_io(registry.set_secret(
            "greet",
            &"github".parse().unwrap(),
            &heiko_ui_plugin::credentials::KeyValue::parse("x").unwrap()
        ))
        .is_err()
    );

    let repos = block_on_io(forge.repos()).unwrap();
    assert_eq!(repos[0].name, me);
    assert_eq!(repos[0].branch, "trunk");
    assert!(block_on_io(forge.can_push(&me)).unwrap());
    assert!(!block_on_io(forge.can_push(&"you/x".parse().unwrap())).unwrap());
    assert_eq!(
        block_on_io(forge.pull_status("me/heiko", 1, None))
            .unwrap()
            .checks,
        Checks::Passed
    );
    // A hook it lacks says so.
    let pull = heiko_ui_plugin::forge::OpenPull {
        repo: "me/heiko".into(),
        title: "t".into(),
        body: String::new(),
        head: "h".into(),
        expected_head: "abc".into(),
        base: "trunk".into(),
        draft: false,
        reviewers: Vec::new(),
    };
    let error = block_on_io(forge.open_pull(pull)).unwrap_err().to_string();
    assert!(error.contains("`open_pull`"), "{error}");
}

/// A repository's full name comes from every form of URL Git takes for
/// the forge's host, and from no other host's.
#[test]
fn a_forge_reads_its_own_urls() {
    use heiko_luau_plugins::slots::repository_of;
    for url in [
        "https://git.home.lan/me/heiko",
        "https://git.home.lan/me/heiko.git",
        "https://git.home.lan/me/heiko/",
        "ssh://git@git.home.lan/me/heiko.git",
        "git@git.home.lan:me/heiko.git",
    ] {
        assert_eq!(
            repository_of("git.home.lan", url),
            Some("me/heiko".parse().unwrap()),
            "{url}"
        );
    }
    // Non-GitHub forge owners (underscores, dots, >39 chars) are accepted.
    let long_owner = format!("org_name.v2_{}", "a".repeat(40));
    assert_eq!(
        repository_of(
            "git.home.lan",
            &format!("https://git.home.lan/{long_owner}/heiko.git")
        ),
        Some(format!("{long_owner}/heiko").try_into().unwrap())
    );
    for url in [
        "https://git.home.lan.evil/me/heiko",
        "https://git.home.lan/me",
        "https://git.home.lan/me/heiko/extra",
        "https://git.home.lan/../heiko",
        "https://git.home.lan/-bad/heiko",
        "git@other:me/heiko.git",
    ] {
        assert_eq!(repository_of("git.home.lan", url), None, "{url}");
    }
}

const ASKS_THE_MODEL: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { infer = true },
  fills = { "heiko.title" },
  title = function(run, model, env)
    local ok, answer = pcall(heiko.await, heiko.cmd.infer({ task = "A title for this task", context = run.task }))
    if ok then return answer end
  end,
}
"#;

/// A hook outside any run asks the person's model with `infer`: the
/// title hook, with the run's own model, as a run's `infer` answers.
#[test]
fn a_title_hook_asks_the_persons_model() {
    use heiko_luau_plugins::slots::LuauTitle;
    use heiko_ui_plugin::title::Title;
    let home = tempfile::tempdir().unwrap();
    let llm = heiko_testing::scripted::ScriptedModel::new()
        .turn(|t| t.text("Fix the login"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let reached = llm.clone();
    let model = heiko_ui_plugin::Model::new(
        move || Some(std::sync::Arc::new(reached.clone()) as _),
        store,
    );
    let registry = open_with(
        home.path(),
        Setup {
            model: Some(model),
            ..Default::default()
        },
    );
    let (v1, trunk) = checkout(home.path(), 1, ASKS_THE_MODEL, None);
    block_on_io(registry.reload(&v1, &trunk));
    let title =
        block_on_io(LuauTitle(registry).write("fix the login bug", "m-run"))
            .unwrap();
    assert_eq!(title.as_deref(), Some("Fix the login"));
    let requests = llm.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].settings.model, "m-run");
}

const COUNTS: &str = r#"
local heiko = require("heiko")
return heiko.plugin { jobs = {
    count = {
      every = 3600,
      label = "Counts",
      run = function(_, model, env) model.n = (model.n or 0) + 1 end,
    },
  },
}
"#;

fn claim(schedule: &mut Schedule, registry: &Registry, at: u64) -> Due {
    let mut ready = block_on_io(schedule.due_at(registry, at));
    assert_eq!(ready.len(), 1, "due at {at}");
    ready.pop().unwrap()
}

fn tick(
    schedule: &mut Schedule,
    registry: &Registry,
    at: u64,
) -> anyhow::Result<bool> {
    block_on_io(claim(schedule, registry, at).run(None, Default::default()))
}

#[test]
fn a_job_keeps_its_interval_and_model_when_the_host_restarts() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), COUNTS, None);
    let dir = home.path().join("jobs");
    let mut schedule = Schedule::new(dir.clone());
    let first = claim(&mut schedule, &registry, 0);
    assert_eq!(first.id(), "greet/count");
    assert_eq!(first.label(), "greet: Counts");
    assert!(!first.is_tick());
    // A second poll cannot launch the same job while this claim exists.
    assert!(block_on_io(schedule.due_at(&registry, 7200)).is_empty());
    // Abandoning an unstarted claim makes it due immediately.
    drop(first);
    assert!(tick(&mut schedule, &registry, 3600).unwrap());
    drop(schedule);
    let mut resumed = Schedule::new(dir.clone());
    for early in [3599, 3600, 7199] {
        assert!(block_on_io(resumed.due_at(&registry, early)).is_empty());
    }
    assert!(tick(&mut resumed, &registry, 7200).unwrap());
    let kept: serde_json::Value = serde_json::from_slice(
        &std::fs::read(dir.join("greet.count.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(
        kept,
        serde_json::json!({ "state": { "n": 2 }, "ran_at": 7200 })
    );
}

#[test]
fn an_unreadable_job_does_not_restart_at_zero_or_block_other_jobs() {
    let home = tempfile::tempdir().unwrap();
    let source = COUNTS.replace(
        "count = {",
        "other = { every = 1, run = function() end }, count = {",
    );
    let registry = greet_registry(home.path(), &source, None);
    let dir = home.path().join("jobs");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("greet.count.json");
    std::fs::write(&file, br#"{"state": {"n": 5}}"#).unwrap();
    let mut schedule = Schedule::new(dir);
    let other = claim(&mut schedule, &registry, 3600);
    assert_eq!(other.id(), "greet/other");
    std::fs::write(&file, br#"{"state":{"n":5},"ran_at":0}"#).unwrap();
    assert!(block_on_io(schedule.due_at(&registry, 3659)).is_empty());
    assert!(tick(&mut schedule, &registry, 3660).unwrap());
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
    assert_eq!(kept["state"]["n"], 6);
}

const STEPS: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { store = true },
  actions = {
    begin = function(_, model, env) heiko.give(heiko.cmd.store.put("going", { n = 0 })) end,
  },
  jobs = {
    step = {
      every = 1,
      run = function(_, model, env)
        local going = heiko.await(heiko.cmd.store.get("going"))
        if going then
          going.n += 1
          heiko.give(heiko.cmd.store.put("going", going))
        end
      end,
    },
  },
}
"#;

/// A job reads and writes its plugin's store of the app, the one its
/// actions and pages use: what an action began, the job carries on, as
/// heiko-github's sign-in polls the device code its action asked for.
#[test]
fn a_job_shares_its_plugins_store_with_its_actions() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), STEPS, None);
    block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::App,
        "begin",
        serde_json::Value::Null,
        None,
        None,
    ))
    .unwrap();
    let dir = home.path().join("jobs");
    let mut schedule = Schedule::new(dir);
    for at in [1, 2] {
        let changed = tick(&mut schedule, &registry, at).unwrap();
        assert!(!changed, "it wrote its store, and left its state");
    }
    let store = block_on_io(
        registry
            .stores()
            .of("greet", heiko_luau_plugins::Scope::App),
    )
    .unwrap();
    let going = block_on_io(async { store.session().await.get("going").await })
        .unwrap();
    assert_eq!(going, Some(serde_json::json!({ "n": 2 })));
}

#[test]
fn a_failed_tick_save_is_retried_even_if_the_next_tick_is_unchanged() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(
        home.path(),
        r#"
local heiko = require("heiko")
return heiko.plugin { jobs = {
    pulse = { every = 1, run = function(_, model)
        model.n = math.min(2, (model.n or 0) + 1)
    end },
} }
"#,
        None,
    );
    let dir = home.path().join("jobs");
    let mut schedule = Schedule::new(dir.clone());
    let file = dir.join("greet.pulse.json");
    let saved = dir.join("previous");
    assert!(tick(&mut schedule, &registry, 1).unwrap());
    std::fs::rename(&file, &saved).unwrap();
    std::fs::create_dir(&file).unwrap();
    tick(&mut schedule, &registry, 2)
        .expect_err("a directory blocks the atomic save");
    std::fs::remove_dir(&file).unwrap();
    std::fs::rename(&saved, &file).unwrap();
    block_on_io(registry.set_enabled("greet", false)).unwrap();
    assert!(block_on_io(schedule.due_at(&registry, 6)).is_empty());
    // The retry completes the previous save without invoking the hook.
    assert!(tick(&mut schedule, &registry, 7).unwrap());
    let kept: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(kept, serde_json::json!({"state":{"n":2},"ran_at":2}));
    assert!(block_on_io(schedule.due_at(&registry, 8)).is_empty());
    block_on_io(registry.set_enabled("greet", true)).unwrap();
    assert!(!tick(&mut Schedule::new(dir), &registry, 8).unwrap());
}

/// A tick job reuses its warm VM across ticks, drops the VM on error so the
/// next tick recovers cleanly from persisted state, and replaces the VM when
/// the plugin reloads to a new version.
#[test]
fn a_tick_job_reuses_its_vm_recovers_from_errors_and_reloads() {
    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());
    let source_v1 = r#"
local heiko = require("heiko")
local loads = 0
return heiko.plugin {
  jobs = {
    pulse = {
      every = 1,
      run = function(_, model, _env)
        loads += 1
        model.n = (model.n or 0) + 1
        model.loads = loads
        if model.n == 2 then
          error("transient tick error", 0)
        end
      end,
    },
  },
}
"#;
    let (v1, trunk) = checkout(home.path(), 1, source_v1, None);
    block_on_io(registry.reload(&v1, &trunk));
    let dir = home.path().join("jobs");
    let mut schedule = Schedule::new(dir.clone());
    assert!(tick(&mut schedule, &registry, 1).unwrap());
    let err = tick(&mut schedule, &registry, 2).unwrap_err();
    assert!(
        format!("{err:#}").contains("transient tick error"),
        "{err:#}"
    );
    assert!(block_on_io(schedule.due_at(&registry, 6)).is_empty());
    let stale = claim(&mut schedule, &registry, 7);

    let source_v2 = r#"
local heiko = require("heiko")
local loads = 0
return heiko.plugin {
  jobs = {
    pulse = {
      every = 1,
      run = function(_, model, _env)
        loads += 1
        model.n = (model.n or 0) + 1
        model.loads = loads
        model.v = 2
      end,
    },
  },
}
"#;
    let (v2, trunk2) = checkout(home.path(), 2, source_v2, None);
    block_on_io(registry.reload(&v2, &trunk2));
    // A previously selected invocation must not run replacement code.
    assert!(!block_on_io(stale.run(None, Default::default())).unwrap());
    for at in [7, 8] {
        assert!(tick(&mut schedule, &registry, at).unwrap());
    }
    let kept: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("greet.pulse.json")).unwrap(),
    )
    .unwrap();
    // Two ticks on the same warm v2 VM: n advanced twice (1 -> 2 -> 3) and
    // module-level `loads` reached 2 (confirming VM reuse across ticks).
    assert_eq!(kept["state"]["v"], serde_json::json!(2));
    assert_eq!(kept["state"]["n"], serde_json::json!(3));
    assert_eq!(kept["state"]["loads"], serde_json::json!(2));
}

/// The built-in `shipped`, loaded.
fn shipped() -> Loaded {
    load_plugin(
        "shipped",
        r#"return require("heiko").plugin { before_tool = function() end }"#,
    )
}

/// A plugin heiko comes with is active once loaded, with no Allow, even
/// A built-in plugin starts active without approval; a trunk folder with
/// A folder with a built-in's name overrides it and takes the built-in's slot
/// order (ADR 0066).
#[test]
fn a_built_in_override_activates_and_keeps_slot_order() {
    let home = tempfile::tempdir().unwrap();
    let registry = open_with(
        home.path(),
        Setup {
            built_in: vec![shipped()],
            ..Default::default()
        },
    );
    block_on_io(registry.load_built_in());
    assert_eq!(active_names(&registry), ["shipped"]);
    // The repository's `greet` loads beside it; a folder named `shipped`
    // overrides the built-in in-place ahead of user plugins.
    let (jj, trunk) = init_checkout(
        home.path().join("v1"),
        &[
            (
                "greet/heiko.toml".to_owned(),
                Manifest::text("greet", "Says hello."),
            ),
            ("greet/src/plugin.luau".to_owned(), TOOL_ONLY.to_owned()),
            (
                "shipped/heiko.toml".to_owned(),
                Manifest::text("shipped", "Custom shipped."),
            ),
            (
                "shipped/src/plugin.luau".to_owned(),
                r#"return require("heiko").plugin { }"#.to_owned(),
            ),
        ],
    );
    block_on_io(registry.reload(&jj, &trunk));
    assert_eq!(active_names(&registry), ["shipped", "greet"]);
    let overview = block_on_io(registry.overview());
    let entries: Vec<(&str, bool, bool)> = overview
        .plugins
        .iter()
        .map(|entry| {
            (
                entry.name.as_str(),
                entry.source() != PackageSource::User,
                entry.source() == PackageSource::Override,
            )
        })
        .collect();
    assert_eq!(entries, [("shipped", true, true), ("greet", false, false)]);
    assert_eq!(overview.plugins[0].standing(), Standing::Active);
    let active = block_on_io(registry.active());
    assert_eq!(active[0].loaded.declaration.description, "Custom shipped.");
}

const LISTS: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { uses = { store = true },
  owner_nav = { label = "List", page = "list" },
  pages = {
    list = function(params, model, env)
      local rows = {}
      for _, item in ipairs(heiko.await(heiko.cmd.store.list("item/"))) do
        table.insert(rows, ui.button(item.value, "drop", { key = item.key }))
      end
      table.insert(rows, env.decide and "keyed" or "no key")
      return ui.stack(rows)
    end,
  },
  owner_data = function(_, model, env)
    return { nav = { detail = tostring(#heiko.await(heiko.cmd.store.list("item/"))) .. " items" } }
  end,
  actions = {
    add = function(args, model, env) heiko.give(heiko.cmd.store.put("item/" .. args.text, args.text)) end,
    drop = function(args, model, env) heiko.give(heiko.cmd.store.delete(args.key)) end,
  },
}
"#;

/// A plugin's page of a workspace and what it keeps of it read its
/// store there, and whether a decider key is saved; an action from the page
/// writes it, and another workspace's store is its own (ADR 0075).
#[test]
fn a_plugins_page_of_a_owner_reads_and_writes_its_store_there() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), LISTS, None);
    for text in ["milk", "eggs"] {
        block_on_io(registry.page_action(
            "greet",
            heiko_luau_plugins::Scope::Owner(
                heiko_ui_plugin::OwnerId::Personal,
            ),
            "add",
            serde_json::json!({ "text": text }),
            None,
            None,
        ))
        .unwrap();
    }
    let kept =
        block_on_io(registry.owner_data(heiko_ui_plugin::OwnerId::Personal));
    assert_eq!(kept.0["greet"]["nav"]["detail"], "2 items");
    let elsewhere = block_on_io(
        registry.owner_data(
            "agent-0199b283-f06a-722b-8c75-476700ee0004"
                .parse()
                .unwrap(),
        ),
    );
    assert_eq!(elsewhere.0["greet"]["nav"]["detail"], "0 items");

    let scope =
        heiko_ui_plugin::Scope::Owner(heiko_ui_plugin::OwnerId::Personal);
    let page = block_on_io(registry.page(
        "greet",
        "list",
        scope,
        &Default::default(),
        false,
        &Default::default(),
    ));
    let tree = page.value().to_string();
    assert!(tree.contains("eggs") && tree.contains("milk"), "{tree}");
    assert!(tree.contains("no key"), "{tree}");
    let keyed = block_on_io(registry.page(
        "greet",
        "list",
        scope,
        &Default::default(),
        true,
        &Default::default(),
    ));
    assert!(keyed.value().to_string().contains("keyed"), "{keyed:?}");
    // Its buttons act in the workspace the page shows.
    assert!(tree.contains("luau-owner/greet/drop"), "{tree}");
    // Page data cannot turn an application fetch into a personal one.
    let params = serde_json::from_value(
        serde_json::json!({"owner":"personal","scope":"personal"}),
    )
    .unwrap();
    let app = block_on_io(registry.page(
        "greet",
        "list",
        heiko_ui_plugin::Scope::App,
        &params,
        false,
        &Default::default(),
    ))
    .value()
    .to_string();
    assert!(!app.contains("eggs") && !app.contains("milk"), "{app}");
    assert!(app.contains("no key"), "{app}");
    block_on_io(registry.page_action(
        "greet",
        heiko_luau_plugins::Scope::Owner(heiko_ui_plugin::OwnerId::Personal),
        "drop",
        serde_json::json!({ "key": "item/milk" }),
        None,
        None,
    ))
    .unwrap();
    assert_eq!(
        block_on_io(registry.owner_data(heiko_ui_plugin::OwnerId::Personal)).0
            ["greet"]["nav"]["detail"],
        "1 items"
    );
}

const CLAIMS: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { store = true },
  actions = {
    claim = function(args, model, env) heiko.give(heiko.cmd.store.put("claim/" .. args.issue, args.run)) end,
  },
  recover = function(input, model, env)
    local dead = {}
    for _, run in ipairs(input.runs) do dead[run] = true end
    for _, claim in ipairs(heiko.await(heiko.cmd.store.list("claim/"))) do
      if dead[claim.value] then heiko.give(heiko.cmd.store.delete(claim.key)) end
    end
  end,
}
"#;

/// As heiko starts, `recover` lets go of what a plugin held for the runs
/// found cut off, in each workspace, and keeps what it holds for
/// others.
#[test]
fn recover_lets_go_of_what_dead_runs_held() {
    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());
    let (v1, trunk) = checkout(home.path(), 1, CLAIMS, None);
    block_on_io(registry.reload(&v1, &trunk));
    for (owner, issue, run) in [
        ("personal", "td-1", "r-dead"),
        ("personal", "td-2", "r-live"),
        (
            "agent-0199b283-f06a-722b-8c75-476700ee0004",
            "td-3",
            "r-dead",
        ),
    ] {
        block_on_io(registry.page_action(
            "greet",
            heiko_luau_plugins::Scope::Owner(owner.parse().unwrap()),
            "claim",
            serde_json::json!({ "issue": issue, "run": run }),
            None,
            None,
        ))
        .unwrap();
    }
    block_on_io(
        registry.recover(
            &[
                heiko_ui_plugin::OwnerId::Personal,
                "agent-0199b283-f06a-722b-8c75-476700ee0004"
                    .parse()
                    .unwrap(),
            ],
            &["r-dead".into()],
        ),
    );
    let held = |owner: &str| -> Vec<String> {
        let kv =
            block_on_io(registry.stores().of(
                "greet",
                owner.parse::<heiko_ui_plugin::OwnerId>().unwrap(),
            ))
            .unwrap();
        block_on_io(kv.everything()).unwrap().into_keys().collect()
    };
    assert_eq!(held("personal"), ["claim/td-2"]);
    assert!(held("agent-0199b283-f06a-722b-8c75-476700ee0004").is_empty());
}

#[test]
fn a_malformed_command_list_is_not_an_empty_menu() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(
        home.path(),
        r#"
local heiko = require("heiko")
return heiko.plugin {
    app = function() return {} end,
    commands = {
        list = function() return { visit = { description = 42 } } end,
        run = function() end,
    },
}
"#,
        None,
    );
    let overview = block_on_io(registry.app_overview());
    let app = overview.plugins[0].app().unwrap();
    assert!(
        app.error
            .as_deref()
            .is_some_and(|why| why.starts_with("commands.list:")
                && why.contains("string")),
        "{app:?}"
    );
}

#[test]
fn a_store_commit_immediately_refreshes_app_and_owner_views() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(
        home.path(),
        r#"
local heiko = require("heiko")
local function count()
  return { count = heiko.await(heiko.cmd.app_store.get("count")) or 0 }
end
return heiko.plugin { uses = { store = true }, app = count, owner_data = count }
"#,
        None,
    );
    block_on_io(async {
        let store = registry
            .stores()
            .of("greet", heiko_luau_plugins::Scope::App)
            .await
            .unwrap();
        for count in 0..3 {
            if count != 0 {
                let mut session = store.session().await;
                session.put("count", serde_json::json!(count));
                session.commit().await.unwrap();
            }
            let overview = registry.app_overview().await;
            let app = overview.plugins[0].app().unwrap();
            assert_eq!(app.error, None);
            let owner = registry
                .owner_data(heiko_ui_plugin::OwnerId::Personal)
                .await;
            assert_eq!(owner.0["greet"]["count"], count);
            assert_eq!(app.value["count"], count);
        }
    });
}

#[test]
fn a_late_render_cannot_refill_a_reloaded_packages_cache() {
    use std::{future::poll_fn, pin::pin, task::Poll};
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(
        home.path(),
        r#"
local heiko = require("heiko")
local function slow()
  heiko.await(heiko.cmd.app_store.get("lock"))
  return { version = 1 }
end
return heiko.plugin { uses = {store=true}, app = slow, owner_data = slow }
"#,
        None,
    );
    let (repo, trunk) = checkout(
        home.path(),
        2,
        r#"
local heiko = require("heiko")
local function current() return { version = 2 } end
return heiko.plugin { app = current, owner_data = current }
"#,
        None,
    );
    block_on_io(async {
        let owner = heiko_ui_plugin::OwnerId::Personal;
        let store = registry
            .stores()
            .of("greet", heiko_luau_plugins::Scope::App)
            .await
            .unwrap();
        let held = store.session().await;
        let mut app = pin!(registry.app_overview());
        let mut data = pin!(registry.owner_data(owner));
        // Start both reads while the first package cannot finish.
        poll_fn(|cx| {
            assert!(app.as_mut().poll(cx).is_pending());
            assert!(data.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        })
        .await;
        registry.reload(&repo, &trunk).await;
        drop(held);
        let version = |overview: heiko_luau_plugins::Overview| {
            overview.plugins[0].app().unwrap().value["version"].clone()
        };
        assert_eq!(version(app.await), 1);
        assert_eq!(data.await.0["greet"]["version"], 1);
        assert_eq!(version(registry.app_overview().await), 2);
        assert_eq!(registry.owner_data(owner).await.0["greet"]["version"], 2);
    });
}

const APP_PAGES: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { uses = { files = { "repository/greet" } },
  drafts = { "search" },
  nav = { label = "Greet", page = "notes" },
  pages = {
    notes = function(params, model, env)
      return ui.stack({
        ui.text("owner " .. tostring(params.owner) .. "/" .. tostring(env.owner and env.owner.id)),
        ui.text("named " .. tostring(env.owner and env.owner.name)),
        ui.text("session " .. tostring(env.run)),
        ui.text("search " .. tostring((params.drafts or {}).search)),
        ui.text("here " .. tostring(heiko.await(heiko.cmd.files.roots())["repository/greet"])),
        ui.link("Open", "notes", { params = { note = "a" } }),
        ui.switch("Tick", nil, true, "tick", { id = 1 }),
      })
    end,
  },
  app = function(_, model, env) return { n = 1 } end,
  actions = { tick = function(args, model, env) end },
}
"#;

#[test]
fn a_page_reads_its_drafts_and_links_without_a_checkout() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), APP_PAGES, None);
    let params = Default::default();
    let drafts = std::collections::BTreeMap::from([(
        "search".to_owned(),
        "milk".to_owned(),
    )]);
    let page = block_on_io(registry.page(
        "greet",
        "notes",
        heiko_ui_plugin::Scope::App,
        &params,
        false,
        &drafts,
    ));
    let tree = page.value().to_string();
    assert!(tree.contains("owner nil/nil"), "{tree}");
    assert!(tree.contains("named nil"), "{tree}");
    assert!(tree.contains("search milk"), "{tree}");
    assert!(tree.contains("here nil"), "{tree}");
    // Its links open its pages of the app, its switches its actions.
    assert!(tree.contains(r#""page":"notes""#), "{tree}");
    assert!(!tree.contains(r#""owner":"#), "{tree}");
    assert!(tree.contains("luau-app/greet/tick"), "{tree}");

    // Reads and commands have disjoint wire shapes, even for this package.
    let command = serde_json::json!({"act":"set_enabled","plugin":"greet","enabled":false});
    let query = serde_json::json!({"view":"page","plugin":"greet","page":"notes","scope":"app","params":{}});
    assert!(
        serde_json::from_value::<heiko_luau_plugins::Act>(command.clone())
            .is_ok()
    );
    assert!(
        serde_json::from_value::<heiko_luau_plugins::Fetch>(query.clone())
            .is_ok()
    );
    assert!(serde_json::from_value::<heiko_luau_plugins::Act>(query).is_err());
    assert!(
        serde_json::from_value::<heiko_luau_plugins::Fetch>(command).is_err()
    );
    for invalid in ["", "shop", "personal "] {
        let request = serde_json::json!({"view":"page","plugin":"greet","page":"notes","scope":{"owner":invalid},"params":{}});
        assert!(
            serde_json::from_value::<heiko_luau_plugins::Fetch>(request)
                .is_err()
        );
    }
    let shop = block_on_io(registry.page(
        "greet",
        "notes",
        heiko_ui_plugin::OwnerId::Personal.into(),
        &params,
        false,
        &Default::default(),
    ));
    let tree = shop.value().to_string();
    assert!(tree.contains("owner personal/personal"), "{tree}");
    assert!(tree.contains("named Personal"), "{tree}");
    assert!(tree.contains("session nil"), "{tree}");
    assert!(tree.contains("here nil"), "{tree}");
    assert!(tree.contains("luau-owner/greet/tick"), "{tree}");
    // Its links open its pages of that owner.
    assert!(tree.contains(r#""owner":"personal""#), "{tree}");
}

/// A disconnected client cannot lose state. Race two actions on the same
/// idle session and resume from its committed model in a new registry.
#[test]
fn action_state_survives_disconnects_and_host_restart() {
    use heiko_agent::tool::RunId;
    use heiko_luau_plugins::{LuauPluginsHost, NAME, Record};
    use heiko_ui_plugin::{HostHalf, Services, UnscopedHostCx};
    use serde_json::json;

    const SLOW: &str = r#"
local heiko = require("heiko")
return heiko.plugin { tools = { hello = { description = "Hello.", call = function() return "hi" end } },
  actions = {
    add = function(_, model)
      -- What it awaits lets the other in, between its steps.
      heiko.await(heiko.cmd.time["local"](0))
      model.n = (model.n or 0) + 1
    end,
  },
}
"#;
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(home.path(), SLOW, None);
    let store = crate::common::memory_store();
    let id = RunId("r1".into());
    let cx = block_on_io(async {
        store
            .create_run(&heiko_store::NewRun {
                id: &id.0,
                agent: "me",
                model: "m",
            })
            .await
            .unwrap();
        let root = UnscopedHostCx::new(
            store.clone(),
            tokio::runtime::Handle::current(),
            Services::default(),
            home.path().to_owned(),
            Arc::new(|_| {}),
        );
        let origin = crate::common::action_origin(None);
        store
            .append(
                heiko_store::Append::Open {
                    request: heiko_store::RequestId::fresh(),
                    run: &id.0,
                    origin: &origin,
                },
                &[],
                heiko_store::TurnUsage::default(),
                &[],
            )
            .await
            .unwrap();
        root.scoped(NAME, &[])
    });
    let request = |run: &str| json!({"act":"action","plugin":"greet","run":run,"action":"add","args":{}});
    let act = || LuauPluginsHost.act(&registry, request("r1"), &cx);
    let (first, second) =
        block_on_io(async { futures_util::join!(act(), act()) });
    let states = || {
        crate::common::plugin_records(&store, &id)
            .into_iter()
            .filter_map(|r| match r {
                Record::State { plugin, state } if plugin == "greet" => {
                    Some(state["n"].as_u64().unwrap())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let replies = [first.unwrap().unwrap(), second.unwrap().unwrap()];
    assert_eq!(states(), [1, 2]);
    for reply in replies {
        assert!(reply["error"].is_null(), "{reply}");
        assert!(reply.get("state").is_none(), "{reply}");
    }
    drop(registry);
    let restarted = open_registry(home.path());
    reload_greet(home.path(), &restarted, 2, SLOW, None);
    assert!(
        block_on_io(LuauPluginsHost.act(&restarted, request("unknown"), &cx))
            .is_err()
    );
    block_on_io(LuauPluginsHost.act(&restarted, request("r1"), &cx)).unwrap();
    assert_eq!(states(), [1, 2, 3]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverrideTrunkKind {
    Cap0(&'static str),
    Cap1(&'static str),
    Failing,
    Broken,
}

#[derive(Debug, Clone, Default)]
struct OverrideModelSlot {
    disabled: bool,
    trunk: Option<OverrideTrunkKind>,
}

const OVERRIDE_NAMES: [&str; 2] = ["alpha", "beta"];
const OVERRIDE_SHIPPED: [&str; 2] = ["Shipped alpha.", "Shipped beta."];

/// Real `#[hegel::state_machine]` model (ADR 0066): arbitrary sequences of
/// fork, revert, disable, enable, trunk commits (valid/growing/failing/broken),
/// allow checks must match the fail-closed reference model
/// and preserve built-in slot ordering at every step.
struct OverrideRegistryMachine {
    _home: tempfile::TempDir,
    checkout: Checkout,
    jj: JjRepository,
    registry: Registry,
    model: [OverrideModelSlot; 2],
}

impl OverrideRegistryMachine {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("plugins");
        let checkout = block_on_io(Checkout::open_or_init(
            root.clone(),
            Identity::default(),
            Vec::new(),
        ))
        .unwrap();
        let jj = JjRepository::new(checkout.clone(), Identity::default());
        let registry = {
            let reg = open_with(
                home.path(),
                Setup {
                    built_in: vec![
                        load_described_plugin(
                            OVERRIDE_NAMES[0],
                            OVERRIDE_SHIPPED[0],
                            TOOL_ONLY,
                        ),
                        load_described_plugin(
                            OVERRIDE_NAMES[1],
                            OVERRIDE_SHIPPED[1],
                            TOOL_ONLY,
                        ),
                    ],
                    ..Default::default()
                },
            );
            reg.bind_vcs(jj_vcs());
            reg
        };
        block_on_io(registry.load_built_in());

        Self {
            _home: home,
            checkout,
            jj,
            registry,
            model: [OverrideModelSlot::default(), OverrideModelSlot::default()],
        }
    }

    fn pick(tc: &hegel::TestCase) -> usize {
        tc.draw(
            hegel::generators::integers::<usize>()
                .min_value(0)
                .max_value(1),
        )
    }

    fn commit_trunk(
        &mut self,
        idx: usize,
        files: Vec<(String, Vec<u8>)>,
        msg: &'static str,
    ) {
        let folder = OVERRIDE_NAMES[idx].to_owned();
        let trunk = block_on_io(self.checkout.run(move |repo| {
            repo.commit_folder_on_trunk(&folder, &files, msg)
        }))
        .unwrap();
        block_on_io(self.registry.reload(&self.jj, &trunk));
    }
}

#[hegel::state_machine]
impl OverrideRegistryMachine {
    #[rule]
    fn fork_built_in(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        block_on_io(self.registry.fork_built_in(OVERRIDE_NAMES[idx])).unwrap();
        self.model[idx].trunk =
            Some(OverrideTrunkKind::Cap0(OVERRIDE_SHIPPED[idx]));
    }

    #[rule]
    fn revert_built_in(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        block_on_io(self.registry.revert_built_in(OVERRIDE_NAMES[idx]))
            .unwrap();
        self.model[idx].trunk = None;
    }

    #[rule]
    fn disable(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        block_on_io(self.registry.set_enabled(OVERRIDE_NAMES[idx], false))
            .unwrap();
        self.model[idx].disabled = true;
    }

    #[rule]
    fn enable(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        block_on_io(self.registry.set_enabled(OVERRIDE_NAMES[idx], true))
            .unwrap();
        self.model[idx].disabled = false;
    }

    #[rule]
    fn commit_cap0(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        let name = OVERRIDE_NAMES[idx];
        let files = vec![
            (
                "heiko.toml".to_owned(),
                Manifest::text(name, "Custom cap0.").into_bytes(),
            ),
            ("src/plugin.luau".to_owned(), TOOL_ONLY.as_bytes().to_vec()),
        ];
        self.commit_trunk(idx, files, "cap0");
        self.model[idx].trunk = Some(OverrideTrunkKind::Cap0("Custom cap0."));
    }

    #[rule]
    fn commit_cap1(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        let name = OVERRIDE_NAMES[idx];
        let files = vec![
            (
                "heiko.toml".to_owned(),
                Manifest::text(name, "Custom cap1.").into_bytes(),
            ),
            ("src/plugin.luau".to_owned(), BLOCKING.as_bytes().to_vec()),
        ];
        self.commit_trunk(idx, files, "cap1");
        self.model[idx].trunk = Some(OverrideTrunkKind::Cap1("Custom cap1."));
    }

    #[rule]
    fn commit_failing(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        let name = OVERRIDE_NAMES[idx];
        let files = vec![
            (
                "heiko.toml".to_owned(),
                Manifest::text(name, "Failing.").into_bytes(),
            ),
            ("src/plugin.luau".to_owned(), TOOL_ONLY.as_bytes().to_vec()),
            ("tests/f.luau".to_owned(), FAILING.as_bytes().to_vec()),
        ];
        self.commit_trunk(idx, files, "failing");
        self.model[idx].trunk = Some(OverrideTrunkKind::Failing);
    }

    #[rule]
    fn commit_broken(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        let name = OVERRIDE_NAMES[idx];
        let files = vec![
            (
                "heiko.toml".to_owned(),
                Manifest::text(name, "Broken.").into_bytes(),
            ),
            ("src/plugin.luau".to_owned(), BROKEN.as_bytes().to_vec()),
        ];
        self.commit_trunk(idx, files, "broken");
        self.model[idx].trunk = Some(OverrideTrunkKind::Broken);
    }

    #[invariant(always_run)]
    fn fail_closed_and_order_hold(&self, _tc: hegel::TestCase) {
        let overview = block_on_io(self.registry.overview());
        assert_eq!(overview.plugins.len(), 2);
        let mut expected_active: Vec<(&str, &str)> = Vec::new();
        for i in 0..2 {
            let entry = &overview.plugins[i];
            let slot = &self.model[i];
            assert_eq!(entry.name, OVERRIDE_NAMES[i]);
            assert!(entry.source() != PackageSource::User);
            assert_eq!(
                entry.source() == PackageSource::Override,
                slot.trunk.is_some()
            );
            if slot.disabled {
                assert_eq!(entry.standing(), Standing::Disabled);
            } else {
                match slot.trunk {
                    None => {
                        assert_eq!(entry.standing(), Standing::Active);
                        expected_active
                            .push((OVERRIDE_NAMES[i], OVERRIDE_SHIPPED[i]));
                    }
                    Some(OverrideTrunkKind::Broken) => {
                        assert!(matches!(entry.standing(), Standing::Broken));
                    }
                    Some(OverrideTrunkKind::Failing) => {
                        assert_eq!(entry.standing(), Standing::Failing);
                    }
                    Some(
                        OverrideTrunkKind::Cap0(desc)
                        | OverrideTrunkKind::Cap1(desc),
                    ) => {
                        assert_eq!(entry.standing(), Standing::Active);
                        expected_active.push((OVERRIDE_NAMES[i], desc));
                    }
                }
            }
        }
        let active_owned = block_on_io(self.registry.active());
        let actual_active: Vec<(&str, &str)> = active_owned
            .iter()
            .map(|a| {
                (
                    a.loaded.declaration.name.as_str(),
                    a.loaded.declaration.description.as_str(),
                )
            })
            .collect();
        assert_eq!(actual_active, expected_active);
    }
}

#[hegel::test(test_cases = 20)]
fn built_in_override_state_machine_model(tc: hegel::TestCase) {
    hegel::stateful::machine(OverrideRegistryMachine::new())
        .steps(8)
        .run(tc);
}

#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn built_in_override_state_machine_model_nightly(tc: hegel::TestCase) {
    hegel::stateful::machine(OverrideRegistryMachine::new())
        .steps(14)
        .run(tc);
}

/// Pin (#94): creating a directory at `disabled.json` makes `set_enabled`
/// return `Err`, leaves the confirmed state unchanged, and does not fire a
/// refresh; on cold load it fails closed and surfaces recovery status.
#[test]
fn set_enabled_fails_when_disabled_json_is_a_directory_and_cold_load_fails_closed()
 {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let disabled_path = home.path().join("disabled.json");
    std::fs::create_dir(&disabled_path).unwrap();

    let files = Files {
        manifest: Manifest::parse(&Manifest::text("sample", "Sample."))
            .unwrap(),
        source: TOOL_ONLY.into(),
        ..Files::named("sample")
    };
    let sample = block_on_io(load("sample", files)).unwrap();
    let refreshes = Arc::new(AtomicUsize::new(0));
    let r = refreshes.clone();
    let registry = Registry::at(
        root,
        disabled_path,
        move || {
            r.fetch_add(1, Ordering::SeqCst);
        },
        Setup {
            built_in: vec![sample],
            ..Default::default()
        },
    );

    block_on_io(registry.load_built_in());
    assert!(
        block_on_io(registry.overview()).error.is_some(),
        "expected overview.error to surface preferences recovery status"
    );
    assert!(
        block_on_io(registry.active()).is_empty(),
        "cold load with unreadable disabled.json must fail closed"
    );

    let before = refreshes.load(Ordering::SeqCst);
    let err = block_on_io(registry.set_enabled("sample", false));
    assert!(
        err.is_err(),
        "expected set_enabled to propagate I/O failure"
    );
    assert_eq!(
        refreshes.load(Ordering::SeqCst),
        before,
        "failed save must not publish a refresh"
    );
}

/// Pin (#94): missing preferences use `default_disabled`, valid toggles
/// persist across restart, a corrupted `disabled.json` never silently
/// reactivates disabled plugins on reload or cold restart, and a failed save
/// preserves the last confirmed preferences without publishing a toggle.
#[test]
fn corrupted_preferences_and_failed_saves_preserve_confirmed_state() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let disabled_path = home.path().join("disabled.json");

    let make_plugin = |name: &str| {
        let files = Files {
            manifest: Manifest::parse(&Manifest::text(name, "Built-in."))
                .unwrap(),
            source: TOOL_ONLY.into(),
            ..Files::named(name)
        };
        block_on_io(load(name, files)).unwrap()
    };
    let defaults: std::collections::BTreeSet<String> =
        ["opt_a".to_owned()].into_iter().collect();
    let make_registry = |refreshes: Arc<AtomicUsize>| {
        Registry::at(
            root.clone(),
            disabled_path.clone(),
            move || {
                refreshes.fetch_add(1, Ordering::SeqCst);
            },
            Setup {
                built_in: vec![
                    make_plugin("core"),
                    make_plugin("opt_a"),
                    make_plugin("opt_b"),
                ],
                default_disabled: defaults.clone(),
                ..Default::default()
            },
        )
    };

    // 1. Fresh install: missing disabled.json uses defaults with no error.
    let refreshes = Arc::new(AtomicUsize::new(0));
    let reg = make_registry(refreshes.clone());
    block_on_io(reg.load_built_in());
    assert!(block_on_io(reg.overview()).error.is_none());
    assert_eq!(active_names(&reg), ["core", "opt_b"]);

    // 2. Customize preferences: disable `core`, enable `opt_a`.
    block_on_io(reg.set_enabled("core", false)).unwrap();
    block_on_io(reg.set_enabled("opt_a", true)).unwrap();
    assert_eq!(active_names(&reg), ["opt_a", "opt_b"]);

    // 3. Corrupt disabled.json on disk and reload the running registry:
    //    must keep the last confirmed disabled set (`core` stays disabled!)
    //    and surface the recovery error.
    std::fs::write(&disabled_path, "{corrupt json").unwrap();
    block_on_io(reg.load_built_in());
    assert!(block_on_io(reg.overview()).error.is_some());
    assert_eq!(
        active_names(&reg),
        ["opt_a", "opt_b"],
        "corrupted preferences must not reactivate previously disabled `core`"
    );

    // 4. Failed toggle while corrupted returns Err, does not fire refresh,
    //    and preserves the last confirmed active set.
    let before_failed_toggle = refreshes.load(Ordering::SeqCst);
    assert!(block_on_io(reg.set_enabled("opt_b", false)).is_err());
    assert_eq!(refreshes.load(Ordering::SeqCst), before_failed_toggle);
    assert_eq!(active_names(&reg), ["opt_a", "opt_b"]);

    // 5. Cold restart with corrupted disabled.json fails closed (no plugins
    //    reactivated from defaults) and surfaces recovery status.
    let cold = make_registry(Arc::new(AtomicUsize::new(0)));
    block_on_io(cold.load_built_in());
    assert!(block_on_io(cold.overview()).error.is_some());
    assert!(active_names(&cold).is_empty());

    // 6. Repairing disabled.json restores normal operation and clears error.
    std::fs::write(&disabled_path, r#"["core"]"#).unwrap();
    block_on_io(cold.load_built_in());
    assert!(block_on_io(cold.overview()).error.is_none());
    assert_eq!(active_names(&cold), ["opt_a", "opt_b"]);
}

/// Property (#94): across random toggle, corruption, write-failure, and
/// restart sequences, missing preferences use `default_disabled`, valid
/// toggles persist durably, failed saves never publish or mutate confirmed
/// state, and corrupted preferences never silently reactivate disabled plugins.
#[hegel::test(test_cases = 40)]
fn plugin_preferences_io_lifecycle_preserves_confirmed_state(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let disabled_path = home.path().join("disabled.json");
    let names = ["alpha", "beta", "gamma"];
    let make_plugin = |name: &str| {
        let files = Files {
            manifest: Manifest::parse(&Manifest::text(name, "Built-in."))
                .unwrap(),
            source: TOOL_ONLY.into(),
            ..Files::named(name)
        };
        block_on_io(load(name, files)).unwrap()
    };
    let built_in: Vec<Loaded> = names.iter().map(|n| make_plugin(n)).collect();
    let defaults: std::collections::BTreeSet<String> =
        ["gamma".to_owned()].into_iter().collect();

    let setup = || Setup {
        built_in: built_in.clone(),
        default_disabled: defaults.clone(),
        ..Default::default()
    };
    let refreshes = Arc::new(AtomicUsize::new(0));
    let r = refreshes.clone();
    let reg = Registry::at(
        root.clone(),
        disabled_path.clone(),
        move || {
            r.fetch_add(1, Ordering::SeqCst);
        },
        setup(),
    );

    block_on_io(reg.load_built_in());
    let mut model_disabled = defaults.clone();
    let mut corrupted = false;

    let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(8));
    for _ in 0..steps {
        let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
        match op {
            // Toggle a random plugin
            0 => {
                let target = tc.draw(gs::sampled_from(names.to_vec()));
                let enable = tc.draw(gs::booleans());
                let before_refreshes = refreshes.load(Ordering::SeqCst);
                let res = block_on_io(reg.set_enabled(target, enable));
                if corrupted {
                    assert!(res.is_err());
                    assert_eq!(
                        refreshes.load(Ordering::SeqCst),
                        before_refreshes
                    );
                } else {
                    res.unwrap();
                    if enable {
                        model_disabled.remove(target);
                    } else {
                        model_disabled.insert(target.to_owned());
                    }
                    assert!(block_on_io(reg.overview()).error.is_none());
                }
            }
            // Corrupt or block disabled.json with invalid JSON or a directory
            1 => {
                if !corrupted {
                    if disabled_path.is_dir() {
                        let _ = std::fs::remove_dir_all(&disabled_path);
                    } else {
                        let _ = std::fs::remove_file(&disabled_path);
                    }
                    if tc.draw(gs::booleans()) {
                        std::fs::write(&disabled_path, "not-json").unwrap();
                    } else {
                        std::fs::create_dir(&disabled_path).unwrap();
                    }
                    corrupted = true;
                    block_on_io(reg.load_built_in());
                    assert!(block_on_io(reg.overview()).error.is_some());
                }
            }
            // Repair disabled.json back to model_disabled
            2 => {
                if corrupted {
                    if disabled_path.is_dir() {
                        std::fs::remove_dir_all(&disabled_path).unwrap();
                    }
                    let json = serde_json::to_string(&model_disabled).unwrap();
                    std::fs::write(&disabled_path, json).unwrap();
                    corrupted = false;
                    block_on_io(reg.load_built_in());
                    assert!(block_on_io(reg.overview()).error.is_none());
                }
            }
            // Verify cold restart behavior
            _ => {
                let cold = Registry::at(
                    root.clone(),
                    disabled_path.clone(),
                    || {},
                    setup(),
                );
                block_on_io(cold.load_built_in());
                let cold_active = active_names(&cold);
                if corrupted {
                    assert!(block_on_io(cold.overview()).error.is_some());
                    assert!(cold_active.is_empty());
                } else {
                    assert!(block_on_io(cold.overview()).error.is_none());
                    let expected: Vec<String> = names
                        .iter()
                        .filter(|n| !model_disabled.contains(**n))
                        .map(|n| (*n).to_owned())
                        .collect();
                    assert_eq!(cold_active, expected);
                }
            }
        }

        let actual_active = active_names(&reg);
        let expected_active: Vec<String> = names
            .iter()
            .filter(|n| !model_disabled.contains(**n))
            .map(|n| (*n).to_owned())
            .collect();
        assert_eq!(actual_active, expected_active);
    }
}

#[test]
fn standalone_commands_do_not_share_anonymous_state() {
    let home = tempfile::tempdir().unwrap();
    let registry = greet_registry(
        home.path(),
        r#"
local heiko = require("heiko")
return heiko.plugin {
  tools = { hello = { description = "Hello.", call = function() return "hi" end } },
  actions = { add = function(_, model) model.n = (model.n or 0) + 1 end },
}
"#,
        None,
    );
    for _ in 0..2 {
        let done = block_on_io(registry.action(
            heiko_luau_plugins::registry::ActionCall {
                target: &heiko_luau_plugins::registry::ActionTarget::standalone(
                    "greet",
                ),
                action: "add",
                args: &serde_json::json!({}),
                settings: None,
                chats: None,
                decide: None,
            },
        ));
        assert_eq!(done.error, None);
        assert_eq!(done.state["n"], 1);
        assert!(!done.changed);
    }
}

#[test]
fn a_standalone_command_cannot_call_an_agent_only_action() {
    use heiko_luau_plugins::registry::{ActionCall, ActionTarget};
    let home = tempfile::tempdir().unwrap();
    let registry = crate::common::registry_with_built_ins(
        home.path(),
        &[(
            "private",
            r#"
local heiko=require("heiko")
return heiko.plugin {
  audience="agent",
  tools={hello={description="Say hello.",call=function()return "hi" end}},
  actions={bump=function(_,model) model.n=1 end},
}
"#,
        )],
    );
    assert!(
        block_on_io(registry.active()).iter().any(|active| active
            .loaded
            .declaration
            .name
            == "private")
    );
    let done = block_on_io(registry.action(ActionCall {
        target: &ActionTarget::standalone("private"),
        action: "bump",
        args: &serde_json::json!({}),
        settings: None,
        chats: None,
        decide: None,
    }));
    assert!(done.error.unwrap().1.contains("not active"));
    assert!(done.state.get("n").is_none());
    let origin = heiko_ui_plugin::SessionOrigin {
        owner: heiko_ui_plugin::OwnerId::Agent(
            heiko_ui_plugin::agents::AgentId::allocate(),
        ),
        checkout: None,
    };
    let target = block_on_io(registry.target(
        "private",
        heiko_agent::tool::RunId("s".into()),
        origin,
        &[],
        async { Ok(serde_json::json!({})) },
    ))
    .unwrap();
    let allowed = block_on_io(registry.action(ActionCall {
        target: &target,
        action: "bump",
        args: &serde_json::json!({}),
        settings: None,
        chats: None,
        decide: None,
    }));
    assert_eq!(allowed.error, None);
    assert_eq!(allowed.state["n"], 1);
}

#[test]
fn pr_draft_slot_round_trips_and_surfaces_invalid_or_failing_replies() {
    use heiko_luau_plugins::slots::LuauPrDraft;
    use heiko_ui_plugin::pr_draft::{PrDraft, PrDraftInput};

    let sample_input = || PrDraftInput {
        repo: "me/heiko".into(),
        base: "main".into(),
        run_id: "r1".into(),
        run_title: "Refactor slots".into(),
        prompt: "Unify slot dispatch".into(),
        answer: "Unified".into(),
        turns: 1,
        changed: 1,
        commits: Vec::new(),
        issue_id: None,
        issue_title: None,
        closes: Vec::new(),
    };

    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());
    let slot = LuauPrDraft(registry.clone());

    let missing = block_on_io(slot.draft(sample_input()))
        .unwrap_err()
        .to_string();
    assert!(missing.contains("heiko.pr-draft"), "{missing}");

    let valid = r#"
local heiko = require("heiko")
return heiko.plugin {
  fills = { "heiko.pr-draft" },
  pr_draft = function(input)
    return {
      title = "PR: " .. input.run_title,
      body = input.answer,
      summary = "1 file",
      tests = "cargo nextest",
      draft = true,
      keep_pushing = false,
    }
  end,
}
"#;
    let (repo, trunk) = checkout(home.path(), 1, valid, None);
    block_on_io(registry.reload(&repo, &trunk));
    let out = block_on_io(slot.draft(sample_input())).unwrap();
    assert_eq!(out.title, "PR: Refactor slots");
    assert_eq!(out.tests.as_deref(), Some("cargo nextest"));
    assert!(out.draft);

    let invalid = r#"
local heiko = require("heiko")
return heiko.plugin {
  fills = { "heiko.pr-draft" },
  pr_draft = function()
    return { title = "incomplete" }
  end,
}
"#;
    let (repo, trunk) = checkout(home.path(), 2, invalid, None);
    block_on_io(registry.reload(&repo, &trunk));
    let err = block_on_io(slot.draft(sample_input()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("`pr_draft`"), "{err}");
    assert!(err.contains("invalid reply"), "{err}");

    let failing = r#"
local heiko = require("heiko")
return heiko.plugin {
  fills = { "heiko.pr-draft" },
  pr_draft = function()
    error("draft exploded")
  end,
}
"#;
    let (repo, trunk) = checkout(home.path(), 3, failing, None);
    block_on_io(registry.reload(&repo, &trunk));
    let err = block_on_io(slot.draft(sample_input()))
        .unwrap_err()
        .to_string();
    assert!(err.contains("draft exploded"), "{err}");
}

#[test]
fn title_slot_rejects_invalid_reply_types_and_allows_nil_or_blank() {
    use heiko_luau_plugins::slots::LuauTitle;
    use heiko_ui_plugin::title::Title;

    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());
    let slot = LuauTitle(registry.clone());

    let source = r#"
local heiko = require("heiko")
return heiko.plugin {
  fills = { "heiko.title" },
  title = function(run)
    if run.task == "nil" then return nil end
    if run.task == "blank" then return "   " end
    if run.task == "bad" then return { wrong = true } end
    if run.task == "boom" then error("title failed") end
    return "  Valid title  "
  end,
}
"#;
    let (repo, trunk) = checkout(home.path(), 1, source, None);
    block_on_io(registry.reload(&repo, &trunk));

    assert_eq!(block_on_io(slot.write("nil", "m")).unwrap(), None);
    assert_eq!(block_on_io(slot.write("blank", "m")).unwrap(), None);
    assert_eq!(
        block_on_io(slot.write("ok", "m")).unwrap().as_deref(),
        Some("Valid title")
    );

    let invalid = block_on_io(slot.write("bad", "m")).unwrap_err().to_string();
    assert!(invalid.contains("`title`"), "{invalid}");
    assert!(invalid.contains("invalid reply"), "{invalid}");

    let boom = block_on_io(slot.write("boom", "m"))
        .unwrap_err()
        .to_string();
    assert!(boom.contains("title failed"), "{boom}");
}

#[test]
fn forge_slot_surfaces_invalid_replies_and_uses_refused_hook_when_valid() {
    let home = tempfile::tempdir().unwrap();
    let registry = open_registry(home.path());

    let source = r#"
local heiko = require("heiko")
return heiko.plugin {
  uses = { secrets = { "tok" } },
  fills = { "heiko.forge" },
  forge = {
    name = "Test Forge",
    id = "test",
    host = "git.test.lan",
    token = "tok",
    repos = function() return "not-a-list" end,
    refused = function(input)
      if input.repo == "me/custom" then return "custom refusal" end
      error("refused hook broke")
    end,
  },
}
"#;
    let (repo, trunk) = checkout(home.path(), 1, source, None);
    block_on_io(registry.reload(&repo, &trunk));

    let forge = forge_source(&registry)().unwrap();
    let err = block_on_io(forge.repos())
        .unwrap_err()
        .to_string();
    assert!(err.contains("`repos`"), "{err}");
    assert!(err.contains("invalid reply"), "{err}");

    assert_eq!(
        block_on_io(forge.push_refused("me/custom")),
        "custom refusal"
    );
    let fallback = block_on_io(forge.push_refused("me/broken"));
    assert!(
        fallback.contains("Test Forge refused the push to me/broken"),
        "{fallback}"
    );
}
