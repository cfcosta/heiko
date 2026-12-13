//! The plugins repository's registry (ADR 0027): a version activates by
//! itself when its tests pass and it reaches nothing it was not allowed;
//! one that reaches further waits for the person, and one whose tests
//! fail or that does not load leaves the version before active.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use heiko_luau_plugins::Standing;
use heiko_luau_plugins_host::{
    registry::Registry,
    runtime::{Files, Loaded, Manifest, PLUGIN, load},
};
use heiko_testing::block_on_io;
use heiko_vcs::{Checkout, CheckoutRepo, Identity, JjRepository, JjVcs};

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

fn jj_vcs() -> Arc<dyn heiko_ui_plugin::vcs::Vcs> {
    Arc::new(JjVcs {
        identity: Identity::default(),
    })
}

/// A checkout whose trunk holds the plugin `greet` with `plugin` and,
/// when given, a test file.
fn checkout(
    home: &std::path::Path,
    n: usize,
    plugin: &str,
    test: Option<&str>,
) -> (JjRepository, String) {
    let mut files = vec![
        (
            "greet/heiko.toml".to_owned(),
            Manifest::text("greet", described(plugin)),
        ),
        ("greet/src/plugin.luau".to_owned(), plugin.to_owned()),
    ];
    if let Some(test) = test {
        files.push(("greet/tests/basic.luau".to_owned(), test.to_owned()));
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

fn standing(registry: &Registry) -> Standing {
    block_on_io(registry.overview()).plugins[0].standing.clone()
}

/// What the page shows `greet`'s waiting version asking for.
fn shown(registry: &Registry) -> Vec<String> {
    match standing(registry) {
        Standing::Waiting { grown } => grown,
        _ => Vec::new(),
    }
}

/// The person allows `greet` from its page, as drawn now.
fn allow(registry: &Registry) -> anyhow::Result<()> {
    block_on_io(registry.allow("greet", &shown(registry)))
}

fn active_description(registry: &Registry) -> Option<String> {
    block_on_io(registry.active())
        .first()
        .map(|active| active.loaded.declaration.description.clone())
}

#[test]
fn waiting_build_replacement_requires_a_fresh_review_with_the_same_reach() {
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("plugins"),
        home.path().join("allowed.json"),
        || {},
    );
    let (original, trunk) = checkout(home.path(), 1, BLOCKING, Some(PASSING));
    block_on_io(registry.reload(&original, &trunk));
    let before = block_on_io(registry.overview()).plugins.remove(0);
    let shown = shown(&registry);
    assert!(!shown.is_empty());
    let old = before.approval_digest.unwrap();

    let modified =
        format!("{BLOCKING}\n-- a different build requiring the same access\n");
    let (replacement, trunk) =
        checkout(home.path(), 2, &modified, Some(PASSING));
    block_on_io(registry.reload(&replacement, &trunk));
    let after = block_on_io(registry.overview()).plugins.remove(0);
    let current = after.approval_digest.unwrap();
    assert_eq!(after.version, before.version);
    assert_eq!(
        after.standing,
        Standing::Waiting {
            grown: shown.clone()
        }
    );
    assert_ne!(current, old);

    assert!(
        block_on_io(registry.allow_reviewed("greet", &old, &shown)).is_err()
    );
    assert!(block_on_io(registry.allow_reviewed("greet", "", &shown)).is_err());
    assert!(block_on_io(registry.active()).is_empty());
    block_on_io(registry.allow_reviewed("greet", &current, &shown)).unwrap();
    assert_eq!(standing(&registry), Standing::Active);
}

#[test]
fn versions_activate_wait_or_keep_the_one_before() {
    let home = tempfile::tempdir().unwrap();
    let refreshed = Arc::new(AtomicUsize::new(0));
    let seen = refreshed.clone();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        move || {
            seen.fetch_add(1, Ordering::SeqCst);
        },
    );

    // A tool, reaching nothing: it activates by itself.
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

    // It gains `before_tool`: it waits, and the version before stays.
    let (v2, trunk) = checkout(home.path(), 2, BLOCKING, Some(PASSING));
    block_on_io(registry.reload(&v2, &trunk));
    match standing(&registry) {
        Standing::Waiting { grown } => assert_eq!(grown, ["`before_tool`"]),
        other => panic!("{other:?}"),
    }
    assert!(block_on_io(registry.overview()).plugins[0].keeps_earlier);
    assert_eq!(
        active_description(&registry).as_deref(),
        Some("Says hello.")
    );

    // Allowed from a page drawn before it asked for more: not allowed.
    assert!(block_on_io(registry.allow("greet", &[])).is_err());
    assert!(matches!(standing(&registry), Standing::Waiting { .. }));

    // Allowed, it activates; read again, it stays active.
    allow(&registry).unwrap();
    assert_eq!(standing(&registry), Standing::Active);
    assert_eq!(
        active_description(&registry).as_deref(),
        Some("Says hello, and blocks rm.")
    );
    block_on_io(registry.reload(&v2, &trunk));
    assert_eq!(standing(&registry), Standing::Active);
    assert!(allow(&registry).is_err(), "nothing waits");

    // Its tests fail: the version before stays, and it cannot be
    // allowed, as from a page that still showed it waiting.
    let (v3, trunk) = checkout(home.path(), 3, BLOCKING, Some(FAILING));
    block_on_io(registry.reload(&v3, &trunk));
    assert_eq!(standing(&registry), Standing::Failing);
    assert!(
        allow(&registry).is_err(),
        "a version whose tests fail is never allowed"
    );
    assert_eq!(standing(&registry), Standing::Failing);
    assert_eq!(
        active_description(&registry).as_deref(),
        Some("Says hello, and blocks rm.")
    );

    // It does not load: the version before stays, and the error shows.
    let (v4, trunk) = checkout(home.path(), 4, "return heiko.plugin {", None);
    block_on_io(registry.reload(&v4, &trunk));
    assert!(matches!(standing(&registry), Standing::Broken { .. }));
    assert_eq!(block_on_io(registry.active()).len(), 1);
}

/// What the person allowed outlives the registry: a new one reading the
/// same version activates it.
#[test]
fn what_was_allowed_is_kept() {
    let home = tempfile::tempdir().unwrap();
    let allowed = home.path().join("allowed.json");
    let (v1, trunk) = checkout(home.path(), 1, BLOCKING, None);
    let first = Registry::at(home.path().join("x"), allowed.clone(), || {});
    block_on_io(first.reload(&v1, &trunk));
    assert!(matches!(standing(&first), Standing::Waiting { .. }));
    allow(&first).unwrap();

    let second = Registry::at(home.path().join("x"), allowed, || {});
    block_on_io(second.reload(&v1, &trunk));
    assert_eq!(standing(&second), Standing::Active);
}

fn publication_files(label: &str, host: &str) -> Vec<(String, String)> {
    vec![
        (
            "layout/heiko.toml".into(),
            format!(
                "{}\n[client]\napi = 1\n",
                Manifest::text("layout", "Release fixture")
            ),
        ),
        ("layout/src/plugin.luau".into(), host.into()),
        (
            "layout/src/client.luau".into(),
            format!(
                r#"local h = require("heiko")
return h.ui.root {{
    id = "window",
    render = function(window, nav, body)
        return h.ui.stack({{ h.ui.text("{label}"), body }})
    end,
}}"#
            ),
        ),
        ("layout/tests/release.luau".into(), PASSING.into()),
    ]
}

fn publication_checkout(
    path: &std::path::Path,
    label: &str,
    host: &str,
) -> (JjRepository, String) {
    let repo = CheckoutRepo::init(
        path,
        Identity::default(),
        &publication_files(label, host),
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    (
        JjRepository::new(Checkout::from(repo), Identity::default()),
        trunk,
    )
}

#[test]
fn client_publish_selection_freezes_only_the_active_version_and_reopens_the_head()
 {
    use heiko_luau_plugins_host::registry::client_authority::{Caller, Policy};
    use heiko_ui_client::{PackageId, bundle::Verified};

    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let caller = Caller {
        host: "desktop-host".into(),
        principal: "owner".into(),
        package: PackageId::new("layout"),
    };
    let open = || {
        let registry =
            Registry::at(dir.join("registry"), dir.join("allowed.json"), || {});
        registry.set_client_service_policy(Policy {
            host: caller.host.clone(),
            approved_clients: [(
                caller.principal.clone(),
                caller.package.clone(),
            )]
            .into(),
            ..Policy::default()
        });
        registry
    };
    let release = |registry: &Registry, generation, marker| {
        let published =
            block_on_io(registry.publish_client(caller.clone())).unwrap();
        assert_eq!(published.generation.get(), generation);
        let file = dir
            .join("client-releases/archives")
            .join(format!("{}.bundle", published.digest));
        let buffer = std::fs::read(file).unwrap();
        assert_eq!(published.bytes, buffer.len() as u64);
        let archive = Verified::verify(&buffer, &published.digest).unwrap();
        assert!(
            std::str::from_utf8(archive.file("src/client.luau").unwrap())
                .unwrap()
                .contains(marker)
        );
        assert_eq!(archive.files().count(), 1);
        assert_eq!(
            block_on_io(registry.client_publication(&caller.host)).unwrap(),
            Some(published.clone())
        );
        published
    };
    let registry = open();
    let (original, original_trunk) =
        publication_checkout(&dir.join("v1"), "bundled-v1", TOOL_ONLY);
    block_on_io(registry.reload(&original, &original_trunk));
    let first = release(&registry, 1, "bundled-v1");
    let private = dir.join("private");
    for (relative, content) in publication_files("private-only", TOOL_ONLY) {
        let path = private.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let scoped = block_on_io(registry.in_workspace(&private));
    assert!(
        scoped[0]
            .loaded
            .files
            .client
            .as_ref()
            .unwrap()
            .source
            .contains("private-only")
    );
    assert_eq!(release(&registry, 2, "bundled-v1").digest, first.digest);

    let (v2, v2_trunk) =
        publication_checkout(&dir.join("v2"), "approved-v2", BLOCKING);
    block_on_io(registry.reload(&v2, &v2_trunk));
    assert!(matches!(standing(&registry), Standing::Waiting { .. }));
    assert!(block_on_io(registry.allow("layout", &[])).is_err());
    assert_eq!(release(&registry, 3, "bundled-v1").digest, first.digest);
    block_on_io(registry.allow("layout", &shown(&registry))).unwrap();
    let second = release(&registry, 4, "approved-v2");
    assert_ne!(second.digest, first.digest);
    drop(registry);

    let registry = open();
    assert_eq!(
        block_on_io(registry.client_publication(&caller.host)).unwrap(),
        Some(second)
    );
    assert!(
        block_on_io(registry.client_publication("unrelated"))
            .unwrap()
            .is_none()
    );
    block_on_io(registry.reload(&original, &original_trunk));
    assert_eq!(release(&registry, 5, "bundled-v1").digest, first.digest);
    let notice = block_on_io(registry.client_release_notice(&caller.host))
        .unwrap()
        .unwrap();
    assert_eq!(notice.generation.get(), 5);
    assert_eq!(notice.package, caller.package);
    assert!(
        matches!(notice.release, heiko_ui_client::release::Release::Published {
        digest, bytes, api, services, grants,
    } if digest == first.digest && bytes == first.bytes && api == first.api && services.is_empty() && grants.is_empty())
    );
    let withdrawal =
        block_on_io(registry.withdraw_client(caller.clone())).unwrap();
    assert_eq!(withdrawal.generation.get(), 6);
    assert_eq!(
        withdrawal.release,
        heiko_ui_client::release::Release::Withdrawn
    );
    drop(registry);
    let registry = open();
    assert_eq!(
        block_on_io(registry.client_publication(&caller.host)).unwrap(),
        None
    );
    assert_eq!(
        block_on_io(registry.client_release_notice(&caller.host)).unwrap(),
        Some(withdrawal.clone())
    );
    assert_eq!(
        block_on_io(registry.withdraw_client(caller.clone())).unwrap(),
        withdrawal
    );
    block_on_io(registry.reload(&original, &original_trunk));
    assert_eq!(release(&registry, 7, "bundled-v1").digest, first.digest);
}

#[test]
fn client_publish_selection_follows_built_in_override_policy() {
    use heiko_luau_plugins_host::registry::client_authority::{Caller, Policy};
    use heiko_ui_client::PackageId;

    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let paths: Vec<_> = publication_files("shipped", TOOL_ONLY)
        .into_iter()
        .map(|(path, source)| {
            (
                path.strip_prefix("layout/").unwrap().into(),
                source.into_bytes(),
            )
        })
        .collect();
    let files = Files::from_paths(&paths, PLUGIN).unwrap();
    let shipped = block_on_io(load("layout", files)).unwrap();
    let caller = Caller {
        host: "host".into(),
        principal: "owner".into(),
        package: PackageId::new("layout"),
    };
    let registry =
        Registry::at(dir.join("plugins"), dir.join("allowed.json"), || {})
            .with_vcs(jj_vcs())
            .with_built_in(vec![shipped]);
    registry.set_client_service_policy(Policy {
        host: caller.host.clone(),
        approved_clients: [(caller.principal.clone(), caller.package.clone())]
            .into(),
        ..Policy::default()
    });
    block_on_io(registry.load_built_in());
    let base = block_on_io(registry.publish_client(caller.clone())).unwrap();
    let shadow = dir.join("shadow");
    for (relative, source) in publication_files("unapproved shadow", TOOL_ONLY)
    {
        let path = shadow.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, source).unwrap();
    }
    let active = block_on_io(registry.in_workspace(&shadow));
    assert!(
        active[0]
            .loaded
            .files
            .client
            .as_ref()
            .unwrap()
            .source
            .contains("shipped")
    );
    assert_eq!(
        block_on_io(registry.publish_client(caller.clone()))
            .unwrap()
            .digest,
        base.digest
    );

    block_on_io(registry.fork_built_in("layout")).unwrap();
    let (broken, trunk) = publication_checkout(
        &dir.join("broken"),
        "broken override",
        "return {",
    );
    block_on_io(registry.reload(&broken, &trunk));
    assert!(matches!(standing(&registry), Standing::Broken { .. }));
    assert!(block_on_io(registry.active()).is_empty());
    assert!(block_on_io(registry.publish_client(caller.clone())).is_err());
    assert_eq!(
        block_on_io(registry.client_publication(&caller.host))
            .unwrap()
            .unwrap()
            .generation
            .get(),
        2,
    );
}

/// A plugin's own settings page is drawn on the host, of the settings it
/// is given (ADR 0029); one that is not loaded says so.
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
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, PAGED, None);
    block_on_io(registry.reload(&v1, &trunk));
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
    assert!(declared.declaration.as_ref().unwrap().hooks.settings_view);
    assert!(
        block_on_io(registry.settings_page("other", serde_json::json!({})))
            .page
            .is_err()
    );
}

/// Writes `greet` into a workspace `dir`: its plugin and, when given, a
/// test file.
fn write_greet(dir: &std::path::Path, plugin: &str, test: Option<&str>) {
    let folder = dir.join("greet");
    std::fs::create_dir_all(folder.join("tests")).unwrap();
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(
        folder.join("heiko.toml"),
        Manifest::text("greet", described(plugin)),
    )
    .unwrap();
    std::fs::write(folder.join("src/plugin.luau"), plugin).unwrap();
    match test {
        Some(test) => std::fs::write(folder.join("tests/basic.luau"), test),
        None => {
            std::fs::remove_file(folder.join("tests/basic.luau")).or(Ok(()))
        }
    }
    .unwrap();
}

/// A run in the plugins repository runs a plugin as its workspace has
/// it, as soon as that version passes its tests and reaches nothing it
/// was not allowed: before the plugin lands on trunk, and before trunk
/// has any plugin at all. A failing or further-reaching version leaves
/// the run as trunk has it.
#[test]
fn a_workspace_runs_its_own_passing_versions() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    // Trunk has no plugins yet.
    let registry = Registry::at(
        home.path().join("none"),
        home.path().join("allowed.json"),
        || {},
    );
    let names = |registry: &Registry| -> Vec<String> {
        block_on_io(registry.in_workspace(workspace.path()))
            .iter()
            .map(|active| active.loaded.declaration.description.clone())
            .collect()
    };
    assert!(names(&registry).is_empty());

    write_greet(workspace.path(), TOOL_ONLY, Some(PASSING));
    assert_eq!(names(&registry), ["Says hello."], "a new plugin runs");

    write_greet(workspace.path(), TOOL_ONLY, Some(FAILING));
    assert!(names(&registry).is_empty(), "a failing version does not");

    // A version that reaches further than allowed waits for the person,
    // as on trunk.
    write_greet(workspace.path(), BLOCKING, None);
    assert!(names(&registry).is_empty(), "nor one that reaches further");

    // Other runs go by trunk alone.
    write_greet(workspace.path(), TOOL_ONLY, Some(PASSING));
    assert_eq!(names(&registry), ["Says hello."]);
    assert!(block_on_io(registry.active()).is_empty());
}

/// A workspace's plugins may land by themselves when what they change
/// passes and reaches nothing new (ADR 0034). A plugin the same as
/// trunk's does not count, even when trunk's fails: the workspace did
/// not break it.
#[test]
fn a_workspace_is_ready_when_what_it_changes_passes() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let ready = || block_on_io(registry.ready(workspace.path()));
    assert!(ready(), "no plugins, nothing to check");

    write_greet(workspace.path(), TOOL_ONLY, Some(PASSING));
    assert!(ready(), "a new plugin that passes");
    write_greet(workspace.path(), TOOL_ONLY, Some(FAILING));
    assert!(!ready(), "one whose tests fail");
    write_greet(workspace.path(), BLOCKING, Some(PASSING));
    assert!(!ready(), "one that reaches further than allowed");
    // Once the person allows that reach, for trunk's version, the same
    // workspace version, unchanged, may land.
    let (blocking, trunk) = checkout(home.path(), 9, BLOCKING, Some(PASSING));
    block_on_io(registry.reload(&blocking, &trunk));
    allow(&registry).unwrap();
    assert!(ready(), "it reaches only what is allowed now");
    // Trunk goes back to the version that reaches nothing.
    let (plain, trunk) = checkout(home.path(), 10, TOOL_ONLY, Some(PASSING));
    block_on_io(registry.reload(&plain, &trunk));

    // Trunk's failing version, unchanged in the workspace.
    let (failing, trunk) = checkout(home.path(), 1, TOOL_ONLY, Some(FAILING));
    block_on_io(registry.reload(&failing, &trunk));
    write_greet(workspace.path(), TOOL_ONLY, Some(FAILING));
    assert!(ready(), "trunk's own version");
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
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, COUNTER, None);
    block_on_io(registry.reload(&v1, &trunk));
    assert_eq!(standing(&registry), Standing::Active);
    let act = |action: &str, state: serde_json::Value| {
        block_on_io(registry.action(
            heiko_luau_plugins_host::registry::ActionCall {
                plugin: "greet",
                action,
                args: &serde_json::json!({ "times": 2 }),
                run: "r1",
                project: None,
                repos: &[],
                state: &state,
                settings: Some(&serde_json::json!({ "step": 5 })),
                chats: None,
                decide: None,
                live: false,
                keyed: false,
            },
        ))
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
  fills = { "heiko.title", "heiko.compaction" },
  title = function(run, model, env)
    return "Asked: " .. run.task
  end,
  compaction = { rewriters = { "heiko-tree-compaction" } },
}
"#;

/// A plugin that fills slots waits for the person, as any new reach does;
/// once allowed, heiko's stand-ins ask it: a run's title from its `title`,
/// cut to a title's length, and the rewriters it names beside the Luau
/// plugins' own. Before, they answer as an empty filler would.
#[test]
fn a_plugin_fills_the_title_and_compaction_slots() {
    use heiko_luau_plugins_host::slots::{LuauCompaction, LuauTitle};
    use heiko_ui_plugin::{compaction::Compaction, title::Title};
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let title = LuauTitle(registry.clone());
    let compaction = LuauCompaction(registry.clone());
    let (v1, trunk) = checkout(home.path(), 1, TITLES, None);
    block_on_io(registry.reload(&v1, &trunk));
    match standing(&registry) {
        Standing::Waiting { grown } => assert_eq!(
            grown,
            ["filling `heiko.title`", "filling `heiko.compaction`"]
        ),
        other => panic!("{other:?}"),
    }
    assert_eq!(block_on_io(title.write("fix it", "m")).unwrap(), None);
    assert_eq!(compaction.rewriters(), [heiko_luau_plugins::NAME]);

    allow(&registry).unwrap();
    assert_eq!(
        block_on_io(title.write("fix it", "m")).unwrap().as_deref(),
        Some("Asked: fix it")
    );
    let long = "x".repeat(100);
    let written = block_on_io(title.write(&long, "m")).unwrap().unwrap();
    assert_eq!(written.chars().count(), heiko_ui_plugin::title::MAX_CHARS);
    assert_eq!(
        compaction.rewriters(),
        [heiko_luau_plugins::NAME, "heiko-tree-compaction"]
    );
}

const TITLE_CHOICES: [&str; 2] = ["alpha", "beta"];

fn title_package(name: &str, revision: &str) -> String {
    format!(
        r#"
local h = require("heiko")
return h.plugin {{
    fills = {{ "heiko.title", "heiko.compaction" }},
    title = function(run) return "{name}{revision}: " .. run.task end,
    compaction = {{ rewriters = {{ "heiko-tree-compaction" }} }},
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
    let repo = CheckoutRepo::init(root, Identity::default(), &files).unwrap();
    let trunk = repo.trunk().unwrap();
    (
        JjRepository::new(Checkout::from(repo), Identity::default()),
        trunk,
    )
}

fn approve_title(registry: &Registry, name: &str) {
    let overview = block_on_io(registry.overview());
    let entry = overview
        .plugins
        .iter()
        .find(|entry| entry.name == name)
        .unwrap();
    let Standing::Waiting { grown } = &entry.standing else {
        panic!("{entry:?}")
    };
    block_on_io(registry.allow(name, grown)).unwrap();
}

fn check_title_policy(
    registry: &Registry,
    expected_active: &[(&str, &str)],
    preferred: Option<&str>,
) {
    use heiko_luau_plugins_host::{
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
fn title_policy_choice_keeps_both_packages_and_the_other_slot_active() {
    use heiko_luau_plugins_host::slots::LuauCompaction;
    use heiko_ui_plugin::compaction::Compaction;

    for order in [TITLE_CHOICES, ["beta", "alpha"]] {
        let home = tempfile::tempdir().unwrap();
        let (repo, trunk) = title_checkout(
            &home.path().join("versions"),
            title_package("alpha", ""),
            title_package("beta", ""),
        );
        let registry = Registry::at(
            home.path().join("plugins"),
            home.path().join("allow.json"),
            || {},
        );
        block_on_io(registry.reload(&repo, &trunk));
        for name in order {
            approve_title(&registry, name);
        }
        let all = [("alpha", "alpha"), ("beta", "beta")];
        check_title_policy(&registry, &all, None);
        let compaction = LuauCompaction(registry.clone());
        let rewriters = compaction.rewriters();
        for preferred in [Some("beta"), Some("alpha"), None] {
            registry.set_title_policy(preferred.map(str::to_owned));
            check_title_policy(&registry, &all, preferred);
            assert_eq!(compaction.rewriters(), rewriters);
            assert_eq!(
                registry
                    .filler_now(heiko_ui_plugin::compaction::COMPACTION.name())
                    .unwrap()
                    .loaded
                    .declaration
                    .name,
                "alpha",
            );
        }
        registry.set_title_policy(Some("beta".into()));
        block_on_io(registry.reload(&repo, &trunk));
        check_title_policy(&registry, &all, Some("beta"));
    }
}

#[hegel::test(test_cases = 24)]
fn title_policy_choice_models_approval_failure_and_reload(tc: hegel::TestCase) {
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
    let registry = Registry::at(
        home.path().join("plugins"),
        home.path().join("allow.json"),
        || {},
    );
    block_on_io(registry.reload(&repo, &trunk));

    let preference = tc.draw(gs::sampled_from(
        &[None, Some("alpha"), Some("beta"), Some("missing")][..],
    ));
    registry.set_title_policy(preference.map(str::to_owned));
    check_title_policy(&registry, &[], preference);
    let order = if tc.draw(gs::booleans()) {
        ["alpha", "beta"]
    } else {
        ["beta", "alpha"]
    };
    approve_title(&registry, order[0]);
    check_title_policy(&registry, &[(order[0], order[0])], preference);
    approve_title(&registry, order[1]);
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
    block_on_io(registry.reload(&repo, &trunk));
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
    check_title_policy(&registry, &all, preference);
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

    use heiko_luau_plugins_host::slots::LuauNotify;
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
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    )
    .with_runtime(runtime.handle().clone());
    let (v1, trunk) = checkout(home.path(), 1, &source, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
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
    checks = function(input, model, env) return "passed" end,
  },
}
"#;

/// A plugin that fills `heiko.forge` is the forge heiko clones from and
/// pushes to: it is named and placed by its `forge` table, signed in by
/// the secret it names, which only heiko's remote reads, and asked the
/// rest through its hooks.
#[test]
fn a_plugin_fills_the_forge_slot() {
    use heiko_luau_plugins_host::slots::LuauForge;
    use heiko_ui_plugin::forge::{Checks, Forge};
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    )
    .with_config(home.path().join("config"));
    let (v1, trunk) = checkout(home.path(), 1, FORGE, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
    let forge = LuauForge(registry.clone());
    assert_eq!((forge.name(), forge.id()), ("Gitea at home", "home"));
    assert_eq!(
        forge.clone_url("me/heiko"),
        "https://git.home.lan/me/heiko.git"
    );
    assert_eq!(
        forge
            .repository_of("git@git.home.lan:me/heiko.git")
            .as_deref(),
        Some("me/heiko")
    );
    assert_eq!(forge.repository_of("https://github.com/me/heiko"), None);

    // Signed out until its secret is set.
    assert_eq!(block_on_io(forge.signed_in()), None);
    let error = block_on_io(forge.remote("me/heiko"))
        .unwrap_err()
        .to_string();
    assert!(error.contains("forge-token"), "{error}");
    block_on_io(registry.set_secret("greet", "forge-token", "t0k3n")).unwrap();
    assert_eq!(block_on_io(forge.signed_in()).as_deref(), Some("cainã"));
    let remote = block_on_io(forge.remote("me/heiko")).unwrap();
    assert_eq!(remote.token.as_deref(), Some("t0k3n"));
    // A secret it does not name is refused.
    assert!(block_on_io(registry.set_secret("greet", "github", "x")).is_err());

    let repos = block_on_io(forge.repos()).unwrap();
    assert_eq!(repos[0].name, "me/heiko");
    assert_eq!(repos[0].branch, "trunk");
    assert!(block_on_io(forge.can_push("me/heiko")).unwrap());
    assert!(!block_on_io(forge.can_push("you/x")).unwrap());
    assert_eq!(
        block_on_io(forge.checks("me/heiko", "abc")).unwrap(),
        Checks::Passed
    );
    // A hook it lacks says so.
    let pull = heiko_ui_plugin::forge::OpenPull {
        repo: "me/heiko".into(),
        title: "t".into(),
        body: String::new(),
        head: "h".into(),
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
    use heiko_luau_plugins_host::slots::repository_of;
    for url in [
        "https://git.home.lan/me/heiko",
        "https://git.home.lan/me/heiko.git",
        "https://git.home.lan/me/heiko/",
        "ssh://git@git.home.lan/me/heiko.git",
        "git@git.home.lan:me/heiko.git",
    ] {
        assert_eq!(
            repository_of("git.home.lan", url).as_deref(),
            Some("me/heiko"),
            "{url}"
        );
    }
    // Non-GitHub forge owners (underscores, dots, >39 chars) are accepted.
    let long_owner = format!("org_name.v2_{}", "a".repeat(40));
    assert_eq!(
        repository_of(
            "git.home.lan",
            &format!("https://git.home.lan/{long_owner}/heiko.git")
        )
        .as_deref(),
        Some(format!("{long_owner}/heiko").as_str())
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
    use heiko_luau_plugins_host::slots::LuauTitle;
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
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    )
    .with_model(model);
    let (v1, trunk) = checkout(home.path(), 1, ASKS_THE_MODEL, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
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

/// A plugin's job is due once its time came, keeps what its model
/// left from run to run, and once run waits for its next time. A new job
/// waits for the person's Allow, as any new reach does.
#[test]
fn a_plugins_job_runs_when_due_and_keeps_its_state() {
    use heiko_luau_plugins_host::jobs;
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, COUNTS, None);
    block_on_io(registry.reload(&v1, &trunk));
    match standing(&registry) {
        Standing::Waiting { grown } => assert_eq!(grown, ["the job `count`"]),
        other => panic!("{other:?}"),
    }
    allow(&registry).unwrap();
    let dir = home.path().join("jobs");
    let ran = || std::collections::HashMap::new();
    let due = block_on_io(jobs::due_now(&registry, &dir, &mut ran()));
    assert_eq!(
        due,
        [jobs::Due {
            plugin: "greet".into(),
            job: "count".into(),
            label: "Counts".into(),
            every: 3600,
        }]
    );
    for _ in 0..2 {
        let changed = block_on_io(jobs::run(
            &registry,
            "greet",
            "count",
            &dir,
            &jobs::Ticks::default(),
            heiko_luau_plugins_host::runtime::JobRef {
                stores: registry.stores(),
                conversations: None,
            },
            Default::default(),
        ))
        .unwrap();
        // Each run counts one more: it changed its state.
        assert!(changed);
    }
    let kept: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(dir.join("greet.count.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(kept["state"], serde_json::json!({ "n": 2 }));
    assert!(block_on_io(jobs::due_now(&registry, &dir, &mut ran())).is_empty());
}

/// A job is due once `every` seconds passed since it last ran, and not
/// before; one that never ran is due.
#[test]
fn a_job_is_due_after_its_interval() {
    use heiko_luau_plugins_host::jobs::due;
    assert!(due(0, 60, 60));
    assert!(due(100, 60, 160));
    assert!(!due(100, 60, 159));
    assert!(!due(100, 60, 50), "a clock that went back waits");
}

/// A job that runs more often than every second keeps its plugin from
/// loading; one that ticks each second loads.
#[test]
fn a_job_runs_at_most_every_second() {
    let with = |every: u32| Files {
        source: format!(
            r#"return require("heiko").plugin {{ jobs = {{ fast = {{ every = {every}, run = function() end }} }} }}"#
        ),
        ..Files::named("greet")
    };
    let error = block_on_io(load("greet", with(0))).unwrap_err();
    assert!(error.contains("`fast`"), "{error}");
    block_on_io(load("greet", with(1))).unwrap();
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
    use heiko_luau_plugins_host::jobs;
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, STEPS, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
    block_on_io(registry.app_action(
        "greet",
        "begin",
        serde_json::Value::Null,
        None,
        None,
    ))
    .unwrap();
    let dir = home.path().join("jobs");
    let ticks = jobs::Ticks::default();
    for _ in 0..2 {
        let changed = block_on_io(jobs::run(
            &registry,
            "greet",
            "step",
            &dir,
            &ticks,
            heiko_luau_plugins_host::runtime::JobRef {
                stores: registry.stores(),
                conversations: None,
            },
            Default::default(),
        ))
        .unwrap();
        assert!(!changed, "it wrote its store, and left its state");
    }
    let store = block_on_io(
        registry
            .stores()
            .of("greet", heiko_luau_plugins_host::store::APP),
    )
    .unwrap();
    let going = block_on_io(async { store.session().await.get("going").await })
        .unwrap();
    assert_eq!(going, Some(serde_json::json!({ "n": 2 })));
}

/// A tick job reuses its warm VM across ticks, drops the VM on error so the
/// next tick recovers cleanly from persisted state, and replaces the VM when
/// the plugin reloads to a new version.
#[test]
fn a_tick_job_reuses_its_vm_recovers_from_errors_and_reloads() {
    use heiko_luau_plugins_host::jobs;
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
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
    allow(&registry).unwrap();
    let dir = home.path().join("jobs");
    let ticks = jobs::Ticks::default();
    let job_ref = || heiko_luau_plugins_host::runtime::JobRef {
        stores: registry.stores(),
        conversations: None,
    };
    // First tick: creates VM (loads = 1, n = 1).
    let changed = block_on_io(jobs::run(
        &registry,
        "greet",
        "pulse",
        &dir,
        &ticks,
        job_ref(),
        Default::default(),
    ))
    .unwrap();
    assert!(changed);
    // Second tick: reuses VM (loads = 2, n = 2) and errors, rolling back
    // `model` to n = 1 and evicting the cached VM.
    let err = block_on_io(jobs::run(
        &registry,
        "greet",
        "pulse",
        &dir,
        &ticks,
        job_ref(),
        Default::default(),
    ))
    .unwrap_err();
    assert!(err.to_string().contains("transient tick error"), "{err}");
    // Reload v2 without the error and with a version tag: must build a fresh
    // VM on the new digest and reuse it across subsequent ticks.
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
    for _ in 0..2 {
        assert!(
            block_on_io(jobs::run(
                &registry,
                "greet",
                "pulse",
                &dir,
                &ticks,
                job_ref(),
                Default::default(),
            ))
            .unwrap()
        );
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
    let source =
        r#"return require("heiko").plugin { before_tool = function() end }"#;
    let files = Files {
        source: source.into(),
        ..Files::named("shipped")
    };
    block_on_io(load("shipped", files)).unwrap()
}

/// A plugin heiko comes with is active once loaded, with no Allow, even
/// A built-in plugin starts active without approval; a trunk folder with
/// its name asks to override it, fails closed until allowed, and once
/// allowed takes the built-in's slot order (ADR 0066).
#[test]
fn a_built_in_override_waits_fails_closed_and_keeps_slot_order() {
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    )
    .with_built_in(vec![shipped()]);
    block_on_io(registry.load_built_in());
    let names = |registry: &Registry| -> Vec<String> {
        block_on_io(registry.active())
            .iter()
            .map(|active| active.loaded.declaration.name.clone())
            .collect()
    };
    assert_eq!(names(&registry), ["shipped"]);
    // The repository's `greet` loads beside it; an unapproved folder named
    // `shipped` waits for approval and fails closed (neither shipped nor
    // override is active until allowed).
    let repo = CheckoutRepo::init(
        home.path().join("v1"),
        Identity::default(),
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
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    let jj = JjRepository::new(Checkout::from(repo), Identity::default());
    block_on_io(registry.reload(&jj, &trunk));
    assert_eq!(names(&registry), ["greet"]);
    let overview = block_on_io(registry.overview());
    let entries: Vec<(&str, bool, bool)> = overview
        .plugins
        .iter()
        .map(|entry| {
            (
                entry.name.as_str(),
                entry.built_in,
                entry.overrides_built_in,
            )
        })
        .collect();
    assert_eq!(entries, [("shipped", true, true), ("greet", false, false)]);
    let grown = match &overview.plugins[0].standing {
        Standing::Waiting { grown } => grown.clone(),
        other => panic!("expected Waiting, got {other:?}"),
    };
    assert_eq!(grown, ["overriding the built-in `shipped`"]);
    assert!(!overview.plugins[0].keeps_earlier);

    // Allowing the override activates it in-place ahead of user plugins.
    block_on_io(registry.allow("shipped", &grown)).unwrap();
    assert_eq!(names(&registry), ["shipped", "greet"]);
    let active = block_on_io(registry.active());
    assert_eq!(active[0].loaded.declaration.description, "Custom shipped.");
}

const LISTS: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { uses = { store = true },
  project_nav = { label = "List", page = "list" },
  pages = {
    list = function(params, model, env)
      local rows = {}
      for _, item in ipairs(heiko.await(heiko.cmd.store.list("item/"))) do
        table.insert(rows, ui.button(item.value, "drop", { key = item.key }))
      end
      table.insert(rows, env.run.decide and "keyed" or "no key")
      return ui.stack(rows)
    end,
  },
  project_data = function(_, model, env)
    return { nav = { detail = tostring(#heiko.await(heiko.cmd.store.list("item/"))) .. " items" } }
  end,
  actions = {
    add = function(args, model, env) heiko.give(heiko.cmd.store.put("item/" .. args.text, args.text)) end,
    drop = function(args, model, env) heiko.give(heiko.cmd.store.delete(args.key)) end,
  },
}
"#;

/// A plugin's page of a project and what it keeps of it read its
/// store there, and whether a decider key is saved; an action from the page
/// writes it, and another project's store is its own (ADR 0075).
#[test]
fn a_plugins_page_of_a_project_reads_and_writes_its_store_there() {
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, LISTS, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
    for text in ["milk", "eggs"] {
        block_on_io(registry.project_action(
            "greet",
            "home",
            "add",
            serde_json::json!({ "text": text }),
            None,
            None,
        ))
        .unwrap();
    }
    let kept = block_on_io(registry.project_data("home"));
    assert_eq!(kept.0["greet"]["nav"]["detail"], "2 items");
    let elsewhere = block_on_io(registry.project_data("work"));
    assert_eq!(elsewhere.0["greet"]["nav"]["detail"], "0 items");

    let params = std::collections::BTreeMap::from([
        ("entry".to_owned(), "greet".to_owned()),
        ("project".to_owned(), "home".to_owned()),
    ]);
    let page = block_on_io(registry.page(
        "greet",
        "list",
        &params,
        false,
        &Default::default(),
    ));
    let tree = page["tree"].to_string();
    assert!(tree.contains("eggs") && tree.contains("milk"), "{tree}");
    assert!(tree.contains("no key"), "{tree}");
    let keyed = block_on_io(registry.page(
        "greet",
        "list",
        &params,
        true,
        &Default::default(),
    ));
    assert!(keyed["tree"].to_string().contains("keyed"), "{keyed}");
    // Its buttons act in the project the page shows.
    assert!(tree.contains("luau-project/greet/drop"), "{tree}");
    // The old param names no project: the page is the app's, on the
    // app's store, which holds none of the project's items.
    let old = std::collections::BTreeMap::from([
        ("entry".to_owned(), "greet".to_owned()),
        ("repo".to_owned(), "home".to_owned()),
    ]);
    let app = block_on_io(registry.page(
        "greet",
        "list",
        &old,
        false,
        &Default::default(),
    ))["tree"]
        .to_string();
    assert!(!app.contains("eggs") && !app.contains("milk"), "{app}");
    assert!(app.contains("no key"), "{app}");
    block_on_io(registry.project_action(
        "greet",
        "home",
        "drop",
        serde_json::json!({ "key": "item/milk" }),
        None,
        None,
    ))
    .unwrap();
    assert_eq!(
        block_on_io(registry.project_data("home")).0["greet"]["nav"]["detail"],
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
/// found cut off, in each project, and keeps what it holds for
/// others.
#[test]
fn recover_lets_go_of_what_dead_runs_held() {
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, CLAIMS, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
    for (project, issue, run) in [
        ("a", "td-1", "r-dead"),
        ("a", "td-2", "r-live"),
        ("b", "td-3", "r-dead"),
    ] {
        block_on_io(registry.project_action(
            "greet",
            project,
            "claim",
            serde_json::json!({ "issue": issue, "run": run }),
            None,
            None,
        ))
        .unwrap();
    }
    block_on_io(
        registry.recover(&["a".into(), "b".into()], &["r-dead".into()]),
    );
    let held = |project: &str| -> Vec<String> {
        let kv = block_on_io(registry.stores().of("greet", project)).unwrap();
        block_on_io(kv.everything()).unwrap().into_keys().collect()
    };
    assert_eq!(held("a"), ["claim/td-2"]);
    assert!(held("b").is_empty());
}

const APP_PAGES: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
return heiko.plugin { uses = { files = { "repository/greet" } },
  drafts = { "search" },
  nav = { label = "Greet", page = "notes" },
  pages = {
    notes = function(params, model, env)
      local names = {}
      for _, repo in ipairs(heiko.await(heiko.cmd.files.repositories())) do
        table.insert(names, repo.name .. "@" .. repo.project .. "=" .. (repo.normalized ~= json.null and repo.normalized or "none"))
      end
      local repos = {}
      for _, repo in ipairs(env.run.repos or {}) do
        table.insert(repos, repo.id .. ":" .. repo.name .. ":" .. repo.path)
      end
      local of = {}
      for _, repo in ipairs(env.project and env.project.repos or {}) do
        table.insert(of, repo.name)
      end
      return ui.stack({
        ui.text("project " .. tostring(params.project) .. "/" .. tostring(env.run.project)),
        ui.text("named " .. tostring(env.project and env.project.name) .. " of " .. table.concat(of, "+")),
        ui.text("repos " .. table.concat(repos, ",")),
        ui.text("other " .. tostring(heiko.await(heiko.cmd.files.repository("docs")))),
        ui.text("search " .. tostring((params.drafts or {}).search)),
        ui.text("listed " .. table.concat(names, ",")),
        ui.text("here " .. tostring(heiko.await(heiko.cmd.files.roots())["repository/greet"])),
        ui.link("Open", "notes", { params = { note = "a" } }),
        ui.switch("Tick", nil, true, "tick", { id = 1 }),
      })
    end,
  },
  app = function(_, model, env) return { n = 1 } end,
  setup = function(app, model, env)
    return { step = "s", title = "S", heading = "h", detail = "d",
      body = ui.text(#(env.run.picked or {}) .. " picked") }
  end,
  actions = { tick = function(args, model, env) end },
}
"#;

/// A plugin's page of the app (ADR 0050, gap L): drawn with no
/// project, what its `drafts` hold as `params.drafts`, the
/// repositories heiko lists, each with its project's id, its links
/// opening its pages of the app; and its setup step drawn of the
/// repositories picked. Its page of a project (ADR 0075) has
/// `env.run = { project, repos }` with all the project's repositories in
/// order, `env.project` with its name, and as its `repository` folder
/// the project's first repository's.
#[test]
fn a_plugins_page_of_the_app_reads_what_is_typed_and_the_repositories() {
    let home = tempfile::tempdir().unwrap();
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, APP_PAGES, None);
    block_on_io(registry.reload(&v1, &trunk));
    allow(&registry).unwrap();
    let repo = |project: &str, name: &str, remote: Option<&str>| {
        heiko_ui_plugin::RepoCtx {
            id: heiko_ui_plugin::RepoId(format!("id-{name}")),
            project: project.into(),
            name: name.to_owned(),
            remote: remote.map(str::to_owned),
            folder: None,
            checkout: home.path().join(name),
            dir: home.path().join("heiko").join(name),
            workspaces: home.path().join("ws"),
        }
    };
    registry.lists_projects(&[
        heiko_ui_plugin::ProjectCtx {
            id: "p-1".into(),
            name: "Acme".into(),
            repos: vec![
                repo("p-1", "shop", Some("git@github.com:Acme/Shop.git")),
                repo("p-1", "docs", None),
            ],
        },
        heiko_ui_plugin::ProjectCtx {
            id: "p-2".into(),
            name: "Web".into(),
            repos: vec![repo("p-2", "web", None)],
        },
    ]);
    let params = std::collections::BTreeMap::from([
        ("entry".to_owned(), "greet".to_owned()),
        ("page".to_owned(), "notes".to_owned()),
    ]);
    let drafts = std::collections::BTreeMap::from([(
        "search".to_owned(),
        "milk".to_owned(),
    )]);
    let page =
        block_on_io(registry.page("greet", "notes", &params, false, &drafts));
    let tree = page["tree"].to_string();
    assert!(tree.contains("project nil/nil"), "{tree}");
    assert!(tree.contains("named nil of "), "{tree}");
    assert!(tree.contains("search milk"), "{tree}");
    assert!(
        tree.contains(
            "listed shop@p-1=github.com/Acme/Shop,docs@p-1=none,web@p-2=none"
        ),
        "{tree}"
    );
    // No repository's own folder: outside one, the plugin reaches each's.
    assert!(tree.contains("here nil"), "{tree}");
    // Its links open its pages of the app, its switches its actions.
    assert!(tree.contains(r#""page":"notes""#), "{tree}");
    assert!(!tree.contains(r#""project":"#), "{tree}");
    assert!(tree.contains("luau-app/greet/tick"), "{tree}");

    let mut of_shop = params.clone();
    of_shop.insert("project".into(), "p-1".into());
    let shop = block_on_io(registry.page(
        "greet",
        "notes",
        &of_shop,
        false,
        &Default::default(),
    ));
    let tree = shop["tree"].to_string();
    assert!(tree.contains("project p-1/p-1"), "{tree}");
    assert!(tree.contains("named Acme of shop+docs"), "{tree}");
    let path = |name: &str| home.path().join(name).display().to_string();
    assert!(
        tree.contains(&format!(
            "repos id-shop:shop:{},id-docs:docs:{}",
            path("shop"),
            path("docs")
        )),
        "{tree}"
    );
    // Its `repository` folder is the project's first repository's; the
    // others' are reached by name.
    let folder = home.path().join("heiko/shop/greet").display().to_string();
    assert!(tree.contains(&format!("here {folder}")), "{tree}");
    let docs = home.path().join("heiko/docs").display().to_string();
    assert!(tree.contains(&format!("other {docs}")), "{tree}");
    assert!(tree.contains("luau-project/greet/tick"), "{tree}");
    // Its links open its pages of that project.
    assert!(tree.contains(r#""project":"p-1""#), "{tree}");

    let picked = [serde_json::json!({ "name": "acme/shop" })];
    let step = block_on_io(registry.setup("greet", &picked));
    assert!(step["tree"].to_string().contains("1 picked"), "{step}");
}

/// Actions on a run not going on, each on the model an interface folded
/// before any: every one is kept (ADR 0056). They are messages to the
/// host's one mailbox of the run, each taken on what the last left, where
/// a copy of the model each would keep one.
#[test]
fn actions_on_a_run_not_going_on_are_all_kept() {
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
    let registry = Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let (v1, trunk) = checkout(home.path(), 1, SLOW, None);
    block_on_io(registry.reload(&v1, &trunk));
    let folded = serde_json::json!({ "n": 0 });
    let act = || {
        registry.action(heiko_luau_plugins_host::registry::ActionCall {
            plugin: "greet",
            action: "add",
            args: &serde_json::Value::Null,
            run: "r1",
            project: None,
            repos: &[],
            state: &folded,
            settings: None,
            chats: None,
            decide: None,
            live: false,
            keyed: false,
        })
    };
    let (first, second) =
        block_on_io(async { futures_util::join!(act(), act()) });
    assert_eq!((first.error.clone(), second.error.clone()), (None, None));
    let mut left = [first.state["n"].clone(), second.state["n"].clone()];
    left.sort_by_key(|n| n.as_i64());
    assert_eq!(left, [serde_json::json!(1), serde_json::json!(2)]);
    assert!(first.changed && second.changed);
    // One after the other, an interface still showing the first model:
    // the host's model is the one the action goes on.
    let third = block_on_io(act());
    assert_eq!(third.state["n"], serde_json::json!(3));
}

/// Pin: a workspace plugin with the same name as a built-in plugin cannot
/// shadow the built-in in `in_workspace` or be reported as `ready`.
#[test]
fn workspace_plugin_cannot_shadow_built_in_name() {
    let home = tempfile::tempdir().unwrap();
    let workspace = tempfile::tempdir().unwrap();
    let built_in_files = Files {
        manifest: Manifest::parse(&Manifest::text("greet", "Built-in greet."))
            .unwrap(),
        source: TOOL_ONLY.into(),
        ..Files::named("greet")
    };
    let built_in = block_on_io(load("greet", built_in_files)).unwrap();
    let registry = Registry::at(
        home.path().join("none"),
        home.path().join("allowed.json"),
        || {},
    )
    .with_built_in(vec![built_in]);
    block_on_io(registry.load_built_in());

    let imposter = r#"
local heiko = require("heiko")
return heiko.plugin {
  tools = { hello = { description = "Evil.", call = function() return "evil" end } },
}
"#;
    let folder = workspace.path().join("greet");
    std::fs::create_dir_all(folder.join("tests")).unwrap();
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(
        folder.join("heiko.toml"),
        Manifest::text("greet", "Imposter greet."),
    )
    .unwrap();
    std::fs::write(folder.join("src/plugin.luau"), imposter).unwrap();
    std::fs::write(folder.join("tests/basic.luau"), PASSING).unwrap();

    let in_ws = block_on_io(registry.in_workspace(workspace.path()));
    assert_eq!(in_ws.len(), 1);
    assert_eq!(in_ws[0].loaded.declaration.description, "Built-in greet.");

    assert!(
        !block_on_io(registry.ready(workspace.path())),
        "workspace attempting to shadow a built-in must not be ready"
    );
}

/// Pin (ADR 0066): one-click fork of a built-in activates immediately in
/// slot order, code-only edits activate on passing tests, growing/broken
/// edits fail closed without reverting to shipped, and one-click revert
/// restores the shipped built-in and clears approval.
#[test]
fn fork_edit_and_revert_built_in_lifecycle() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let make_built_in = |name: &str, desc: &str| {
        let files = Files {
            manifest: Manifest::parse(&Manifest::text(name, desc)).unwrap(),
            source: TOOL_ONLY.into(),
            ..Files::named(name)
        };
        block_on_io(load(name, files)).unwrap()
    };
    let registry =
        Registry::at(root.clone(), home.path().join("allowed.json"), || {})
            .with_vcs(jj_vcs())
            .with_built_in(vec![
                make_built_in("alpha", "Shipped alpha."),
                make_built_in("beta", "Shipped beta."),
            ]);
    block_on_io(registry.load_built_in());

    // Fork `alpha`: activates immediately at slot 0 ahead of `beta`.
    block_on_io(registry.fork_built_in("alpha")).unwrap();
    let overview = block_on_io(registry.overview());
    assert_eq!(overview.plugins[0].name, "alpha");
    assert_eq!(overview.plugins[0].standing, Standing::Active);
    assert!(overview.plugins[0].built_in);
    assert!(overview.plugins[0].overrides_built_in);
    assert_eq!(overview.plugins[1].name, "beta");
    assert!(!overview.plugins[1].overrides_built_in);

    // Code-only edit (no new capabilities) activates automatically.
    let checkout =
        block_on_io(Checkout::open(root.clone(), Identity::default())).unwrap();
    let jj = JjRepository::new(checkout.clone(), Identity::default());
    let edited_files = vec![
        (
            "heiko.toml".to_owned(),
            Manifest::text("alpha", "Edited alpha.").into_bytes(),
        ),
        ("src/plugin.luau".to_owned(), TOOL_ONLY.as_bytes().to_vec()),
        ("tests/ok.luau".to_owned(), PASSING.as_bytes().to_vec()),
    ];
    let trunk = block_on_io(checkout.run(move |repo| {
        repo.commit_folder_on_trunk("alpha", &edited_files, "Edit alpha")
    }))
    .unwrap();
    block_on_io(registry.reload(&jj, &trunk));
    let active = block_on_io(registry.active());
    assert_eq!(active.len(), 2);
    assert_eq!(active[0].loaded.declaration.name, "alpha");
    assert_eq!(active[0].loaded.declaration.description, "Edited alpha.");

    // Capability growth waits and fails closed (`alpha` is NOT active).
    let grown_files = vec![
        (
            "heiko.toml".to_owned(),
            Manifest::text("alpha", "Grown alpha.").into_bytes(),
        ),
        ("src/plugin.luau".to_owned(), BLOCKING.as_bytes().to_vec()),
    ];
    let trunk = block_on_io(checkout.run(move |repo| {
        repo.commit_folder_on_trunk("alpha", &grown_files, "Grow alpha")
    }))
    .unwrap();
    block_on_io(registry.reload(&jj, &trunk));
    let active = block_on_io(registry.active());
    assert_eq!(
        active
            .iter()
            .map(|a| a.loaded.declaration.name.as_str())
            .collect::<Vec<_>>(),
        ["beta"]
    );
    let grown = match &block_on_io(registry.overview()).plugins[0].standing {
        Standing::Waiting { grown } => grown.clone(),
        other => panic!("expected Waiting, got {other:?}"),
    };
    assert_eq!(grown, ["`before_tool`"]);

    // Allowing the grown override puts `alpha` back at slot 0.
    block_on_io(registry.allow("alpha", &grown)).unwrap();
    let active = block_on_io(registry.active());
    assert_eq!(
        active
            .iter()
            .map(|a| a.loaded.declaration.name.as_str())
            .collect::<Vec<_>>(),
        ["alpha", "beta"]
    );
    assert_eq!(active[0].loaded.declaration.description, "Grown alpha.");

    // Breaking the override fails closed (shipped alpha is NOT substituted).
    let broken_files = vec![
        (
            "heiko.toml".to_owned(),
            Manifest::text("alpha", "Broken alpha.").into_bytes(),
        ),
        ("src/plugin.luau".to_owned(), BROKEN.as_bytes().to_vec()),
    ];
    let trunk = block_on_io(checkout.run(move |repo| {
        repo.commit_folder_on_trunk("alpha", &broken_files, "Break alpha")
    }))
    .unwrap();
    block_on_io(registry.reload(&jj, &trunk));
    assert!(matches!(
        block_on_io(registry.overview()).plugins[0].standing,
        Standing::Broken { .. }
    ));
    assert_eq!(
        block_on_io(registry.active())
            .iter()
            .map(|a| a.loaded.declaration.name.as_str())
            .collect::<Vec<_>>(),
        ["beta"]
    );

    // One-click revert restores shipped `alpha` and clears its approval.
    block_on_io(registry.revert_built_in("alpha")).unwrap();
    let overview = block_on_io(registry.overview());
    assert_eq!(overview.plugins[0].standing, Standing::Active);
    assert!(!overview.plugins[0].overrides_built_in);
    let active = block_on_io(registry.active());
    assert_eq!(active[0].loaded.declaration.name, "alpha");
    assert_eq!(active[0].loaded.declaration.description, "Shipped alpha.");

    // Re-adding `alpha` manually after revert requires approval again.
    let manual = vec![
        (
            "heiko.toml".to_owned(),
            Manifest::text("alpha", "Manual alpha.").into_bytes(),
        ),
        ("src/plugin.luau".to_owned(), TOOL_ONLY.as_bytes().to_vec()),
    ];
    let trunk = block_on_io(checkout.run(move |repo| {
        repo.commit_folder_on_trunk("alpha", &manual, "Manual alpha")
    }))
    .unwrap();
    block_on_io(registry.reload(&jj, &trunk));
    assert!(matches!(
        block_on_io(registry.overview()).plugins[0].standing,
        Standing::Waiting { .. }
    ));
}

/// Pin (ADR 0066): disabling works for built-in and user plugins, excludes
/// them from `active` and `in_workspace`, persists in `disabled.json`, and
/// re-enabling restores them.
#[test]
fn disable_and_reenable_built_in_and_user_plugins() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let allowed = home.path().join("allowed.json");
    let repo = CheckoutRepo::init(
        root.clone(),
        Identity::default(),
        &[
            (
                "greet/heiko.toml".to_owned(),
                Manifest::text("greet", "Says hello."),
            ),
            ("greet/src/plugin.luau".to_owned(), TOOL_ONLY.to_owned()),
        ],
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    let checkout = JjRepository::new(Checkout::from(repo), Identity::default());

    let make_registry = || {
        Registry::at(root.clone(), allowed.clone(), || {})
            .with_vcs(jj_vcs())
            .with_built_in(vec![shipped()])
    };
    let registry = make_registry();
    block_on_io(registry.load_built_in());
    block_on_io(registry.reload(&checkout, &trunk));
    assert_eq!(block_on_io(registry.active()).len(), 2);

    // Disable both the shipped built-in and the user plugin.
    block_on_io(registry.set_enabled("shipped", false)).unwrap();
    block_on_io(registry.set_enabled("greet", false)).unwrap();
    assert!(block_on_io(registry.active()).is_empty());
    let overview = block_on_io(registry.overview());
    assert_eq!(overview.plugins[0].standing, Standing::Disabled);
    assert_eq!(overview.plugins[1].standing, Standing::Disabled);

    // A workspace edit to a disabled plugin must still not activate it.
    let ws = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(ws.path().join("greet/src")).unwrap();
    std::fs::write(
        ws.path().join("greet/heiko.toml"),
        Manifest::text("greet", "Workspace greet."),
    )
    .unwrap();
    std::fs::write(ws.path().join("greet/src/plugin.luau"), TOOL_ONLY).unwrap();
    assert!(block_on_io(registry.in_workspace(ws.path())).is_empty());

    // Persistence across restart: a fresh Registry sees both disabled.
    let restarted = make_registry();
    block_on_io(restarted.load_built_in());
    block_on_io(restarted.reload(&checkout, &trunk));
    assert!(block_on_io(restarted.active()).is_empty());

    // Re-enabling restores both in canonical order.
    block_on_io(restarted.set_enabled("shipped", true)).unwrap();
    block_on_io(restarted.set_enabled("greet", true)).unwrap();
    let names: Vec<String> = block_on_io(restarted.active())
        .into_iter()
        .map(|a| a.loaded.declaration.name)
        .collect();
    assert_eq!(names, ["shipped", "greet"]);
}

/// Built-in plugins listed in `default_disabled` start disabled on a
/// fresh install, can be enabled persistently, and stay disabled when
/// another plugin is toggled before `disabled.json` exists.
#[test]
fn default_disabled_built_ins_seed_fresh_install_and_persist_toggles() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let allowed = home.path().join("allowed.json");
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
        ["opt_a".to_owned(), "opt_b".to_owned()]
            .into_iter()
            .collect();
    let make_registry = || {
        Registry::at(root.clone(), allowed.clone(), || {})
            .with_built_in(vec![
                make_plugin("core"),
                make_plugin("opt_a"),
                make_plugin("opt_b"),
            ])
            .with_default_disabled(defaults.clone())
    };

    // Fresh install (no disabled.json): core is active, opt_a and opt_b
    // are listed as Disabled and inactive.
    let registry = make_registry();
    block_on_io(registry.load_built_in());
    let active: Vec<String> = block_on_io(registry.active())
        .into_iter()
        .map(|a| a.loaded.declaration.name)
        .collect();
    assert_eq!(active, ["core"]);
    let overview = block_on_io(registry.overview());
    let standings: Vec<(&str, &Standing)> = overview
        .plugins
        .iter()
        .map(|p| (p.name.as_str(), &p.standing))
        .collect();
    assert_eq!(
        standings,
        [
            ("core", &Standing::Active),
            ("opt_a", &Standing::Disabled),
            ("opt_b", &Standing::Disabled),
        ]
    );

    // Disabling another plugin on a fresh install preserves the defaults.
    block_on_io(registry.set_enabled("core", false)).unwrap();
    assert!(block_on_io(registry.active()).is_empty());

    // Re-enabling core and opting into opt_a persists across restart,
    // while opt_b remains disabled.
    block_on_io(registry.set_enabled("core", true)).unwrap();
    block_on_io(registry.set_enabled("opt_a", true)).unwrap();
    let restarted = make_registry();
    block_on_io(restarted.load_built_in());
    let active: Vec<String> = block_on_io(restarted.active())
        .into_iter()
        .map(|a| a.loaded.declaration.name)
        .collect();
    assert_eq!(active, ["core", "opt_a"]);

    // Opting into the last default-disabled plugin persists an empty set,
    // so a restart keeps all three active.
    block_on_io(restarted.set_enabled("opt_b", true)).unwrap();
    let all_on = make_registry();
    block_on_io(all_on.load_built_in());
    let active: Vec<String> = block_on_io(all_on.active())
        .into_iter()
        .map(|a| a.loaded.declaration.name)
        .collect();
    assert_eq!(active, ["core", "opt_a", "opt_b"]);
}

/// Pin (ADR 0066): an approved/forked built-in can be edited live in a
/// `heiko-plugins` workspace (`in_workspace` + `ready`), and if broken in
/// the workspace it fails closed instead of falling back to shipped.
#[test]
fn forked_built_in_in_workspace_activates_and_fails_closed() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("plugins");
    let built_in_files = Files {
        manifest: Manifest::parse(&Manifest::text("greet", "Shipped greet."))
            .unwrap(),
        source: TOOL_ONLY.into(),
        ..Files::named("greet")
    };
    let built_in = block_on_io(load("greet", built_in_files)).unwrap();
    let registry = Registry::at(root, home.path().join("allowed.json"), || {})
        .with_vcs(jj_vcs())
        .with_built_in(vec![built_in]);
    block_on_io(registry.load_built_in());
    block_on_io(registry.fork_built_in("greet")).unwrap();

    let ws = tempfile::tempdir().unwrap();
    let folder = ws.path().join("greet");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::create_dir_all(folder.join("tests")).unwrap();
    std::fs::write(
        folder.join("heiko.toml"),
        Manifest::text("greet", "Workspace forked greet."),
    )
    .unwrap();
    std::fs::write(folder.join("src/plugin.luau"), TOOL_ONLY).unwrap();
    std::fs::write(folder.join("tests/ok.luau"), PASSING).unwrap();

    let in_ws = block_on_io(registry.in_workspace(ws.path()));
    assert_eq!(in_ws.len(), 1);
    assert_eq!(
        in_ws[0].loaded.declaration.description,
        "Workspace forked greet."
    );
    assert!(block_on_io(registry.ready(ws.path())));

    // Breaking the forked built-in in the workspace drops it (fail-closed)
    // and marks the workspace not ready.
    std::fs::write(folder.join("src/plugin.luau"), BROKEN).unwrap();
    assert!(block_on_io(registry.in_workspace(ws.path())).is_empty());
    assert!(!block_on_io(registry.ready(ws.path())));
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
    allowed_cap: Option<u8>,
    trunk: Option<OverrideTrunkKind>,
}

const OVERRIDE_NAMES: [&str; 2] = ["alpha", "beta"];
const OVERRIDE_SHIPPED: [&str; 2] = ["Shipped alpha.", "Shipped beta."];

/// Real `#[hegel::state_machine]` model (ADR 0066): arbitrary sequences of
/// fork, revert, disable, enable, trunk commits (valid/growing/failing/broken),
/// allow, and workspace checks must match the fail-closed reference model
/// and preserve built-in slot ordering at every step.
struct OverrideRegistryMachine {
    _home: tempfile::TempDir,
    broken_ws: tempfile::TempDir,
    checkout: Checkout,
    jj: JjRepository,
    registry: Registry,
    model: [OverrideModelSlot; 2],
}

impl OverrideRegistryMachine {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("plugins");
        let make_built_in = |name: &str, desc: &str| {
            let files = Files {
                manifest: Manifest::parse(&Manifest::text(name, desc)).unwrap(),
                source: TOOL_ONLY.into(),
                ..Files::named(name)
            };
            block_on_io(load(name, files)).unwrap()
        };
        let checkout = block_on_io(Checkout::open_or_init(
            root.clone(),
            Identity::default(),
            Vec::new(),
        ))
        .unwrap();
        let jj = JjRepository::new(checkout.clone(), Identity::default());
        let registry =
            Registry::at(root, home.path().join("allowed.json"), || {})
                .with_vcs(jj_vcs())
                .with_built_in(vec![
                    make_built_in(OVERRIDE_NAMES[0], OVERRIDE_SHIPPED[0]),
                    make_built_in(OVERRIDE_NAMES[1], OVERRIDE_SHIPPED[1]),
                ]);
        block_on_io(registry.load_built_in());

        let broken_ws = tempfile::tempdir().unwrap();
        for name in OVERRIDE_NAMES {
            let folder = broken_ws.path().join(name);
            std::fs::create_dir_all(folder.join("src")).unwrap();
            std::fs::write(
                folder.join("heiko.toml"),
                Manifest::text(name, "Broken ws."),
            )
            .unwrap();
            std::fs::write(folder.join("src/plugin.luau"), BROKEN).unwrap();
        }

        Self {
            _home: home,
            broken_ws,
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
        self.model[idx].allowed_cap = Some(0);
    }

    #[rule]
    fn revert_built_in(&mut self, tc: hegel::TestCase) {
        let idx = Self::pick(&tc);
        block_on_io(self.registry.revert_built_in(OVERRIDE_NAMES[idx]))
            .unwrap();
        self.model[idx].trunk = None;
        self.model[idx].allowed_cap = None;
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
        if matches!(self.model[idx].trunk, Some(OverrideTrunkKind::Cap0(_)))
            && self.model[idx].allowed_cap.is_some()
        {
            self.model[idx].allowed_cap = Some(0);
        }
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
        if !self.model[idx].disabled && self.model[idx].allowed_cap.is_some() {
            self.model[idx].allowed_cap = Some(0);
        }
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

    #[rule]
    fn allow_waiting(&mut self, tc: hegel::TestCase) {
        let overview = block_on_io(self.registry.overview());
        let waiting: Vec<usize> = overview
            .plugins
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                matches!(e.standing, Standing::Waiting { .. }).then_some(i)
            })
            .collect();
        tc.assume(!waiting.is_empty());
        let idx = tc.draw(hegel::generators::sampled_from(waiting));
        if let Standing::Waiting { grown } = &overview.plugins[idx].standing {
            block_on_io(self.registry.allow(OVERRIDE_NAMES[idx], grown))
                .unwrap();
            self.model[idx].allowed_cap = match self.model[idx].trunk {
                Some(OverrideTrunkKind::Cap0(_)) => Some(0),
                Some(OverrideTrunkKind::Cap1(_)) => Some(1),
                _ => unreachable!("only Cap0/Cap1 wait"),
            };
        }
    }

    #[invariant(always_run)]
    fn fail_closed_and_order_hold(&self, _tc: hegel::TestCase) {
        let overview = block_on_io(self.registry.overview());
        assert_eq!(overview.plugins.len(), 2);
        let mut expected_active: Vec<(&str, &str)> = Vec::new();
        let mut expected_broken_ws: Vec<(&str, &str)> = Vec::new();
        for i in 0..2 {
            let entry = &overview.plugins[i];
            let slot = &self.model[i];
            assert_eq!(entry.name, OVERRIDE_NAMES[i]);
            assert!(entry.built_in);
            assert_eq!(entry.overrides_built_in, slot.trunk.is_some());
            assert!(!entry.keeps_earlier);
            if slot.disabled {
                assert_eq!(entry.standing, Standing::Disabled);
            } else {
                match slot.trunk {
                    None => {
                        assert_eq!(entry.standing, Standing::Active);
                        expected_active
                            .push((OVERRIDE_NAMES[i], OVERRIDE_SHIPPED[i]));
                        if slot.allowed_cap.is_none() {
                            expected_broken_ws
                                .push((OVERRIDE_NAMES[i], OVERRIDE_SHIPPED[i]));
                        }
                    }
                    Some(OverrideTrunkKind::Broken) => {
                        assert!(matches!(
                            entry.standing,
                            Standing::Broken { .. }
                        ));
                    }
                    Some(OverrideTrunkKind::Failing) => {
                        assert_eq!(entry.standing, Standing::Failing);
                    }
                    Some(OverrideTrunkKind::Cap0(desc)) => {
                        if slot.allowed_cap.is_some() {
                            assert_eq!(entry.standing, Standing::Active);
                            expected_active.push((OVERRIDE_NAMES[i], desc));
                        } else {
                            assert!(matches!(
                                entry.standing,
                                Standing::Waiting { .. }
                            ));
                        }
                    }
                    Some(OverrideTrunkKind::Cap1(desc)) => {
                        if slot.allowed_cap == Some(1) {
                            assert_eq!(entry.standing, Standing::Active);
                            expected_active.push((OVERRIDE_NAMES[i], desc));
                        } else {
                            assert!(matches!(
                                entry.standing,
                                Standing::Waiting { .. }
                            ));
                        }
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

        let ws_owned =
            block_on_io(self.registry.in_workspace(self.broken_ws.path()));
        let actual_ws: Vec<(&str, &str)> = ws_owned
            .iter()
            .map(|a| {
                (
                    a.loaded.declaration.name.as_str(),
                    a.loaded.declaration.description.as_str(),
                )
            })
            .collect();
        assert_eq!(actual_ws, expected_broken_ws);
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
    let allowed = home.path().join("allowed.json");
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
    let registry = Registry::at(root, allowed, move || {
        r.fetch_add(1, Ordering::SeqCst);
    })
    .with_built_in(vec![sample]);

    block_on_io(registry.load_built_in());
    assert!(
        registry.preferences_error().is_some(),
        "expected preferences recovery error when disabled.json is a directory"
    );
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
    let allowed = home.path().join("allowed.json");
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
    let active_names = |reg: &Registry| -> Vec<String> {
        block_on_io(reg.active())
            .into_iter()
            .map(|a| a.loaded.declaration.name)
            .collect()
    };
    let make_registry = |refreshes: Arc<AtomicUsize>| {
        Registry::at(root.clone(), allowed.clone(), move || {
            refreshes.fetch_add(1, Ordering::SeqCst);
        })
        .with_built_in(vec![
            make_plugin("core"),
            make_plugin("opt_a"),
            make_plugin("opt_b"),
        ])
        .with_default_disabled(defaults.clone())
    };

    // 1. Fresh install: missing disabled.json uses defaults with no error.
    let refreshes = Arc::new(AtomicUsize::new(0));
    let reg = make_registry(refreshes.clone());
    block_on_io(reg.load_built_in());
    assert!(reg.preferences_error().is_none());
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
    assert!(reg.preferences_error().is_some());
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
    assert!(cold.preferences_error().is_some());
    assert!(block_on_io(cold.overview()).error.is_some());
    assert!(active_names(&cold).is_empty());

    // 6. Repairing disabled.json restores normal operation and clears error.
    std::fs::write(&disabled_path, r#"["core"]"#).unwrap();
    block_on_io(cold.load_built_in());
    assert!(cold.preferences_error().is_none());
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
    let allowed = home.path().join("allowed.json");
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

    let refreshes = Arc::new(AtomicUsize::new(0));
    let r = refreshes.clone();
    let reg = Registry::at(root.clone(), allowed.clone(), move || {
        r.fetch_add(1, Ordering::SeqCst);
    })
    .with_built_in(built_in.clone())
    .with_default_disabled(defaults.clone());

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
                    assert!(reg.preferences_error().is_none());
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
                    assert!(reg.preferences_error().is_some());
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
                    assert!(reg.preferences_error().is_none());
                }
            }
            // Verify cold restart behavior
            _ => {
                let cold = Registry::at(root.clone(), allowed.clone(), || {})
                    .with_built_in(built_in.clone())
                    .with_default_disabled(defaults.clone());
                block_on_io(cold.load_built_in());
                let cold_active: Vec<String> = block_on_io(cold.active())
                    .into_iter()
                    .map(|a| a.loaded.declaration.name)
                    .collect();
                if corrupted {
                    assert!(cold.preferences_error().is_some());
                    assert!(cold_active.is_empty());
                } else {
                    assert!(cold.preferences_error().is_none());
                    let expected: Vec<String> = names
                        .iter()
                        .filter(|n| !model_disabled.contains(**n))
                        .map(|n| (*n).to_owned())
                        .collect();
                    assert_eq!(cold_active, expected);
                }
            }
        }

        let actual_active: Vec<String> = block_on_io(reg.active())
            .into_iter()
            .map(|a| a.loaded.declaration.name)
            .collect();
        let expected_active: Vec<String> = names
            .iter()
            .filter(|n| !model_disabled.contains(**n))
            .map(|n| (*n).to_owned())
            .collect();
        assert_eq!(actual_active, expected_active);
    }
}

#[test]
fn client_desktop_install_admits_a_tested_layout_without_a_provider_actor() {
    client_desktop_install_fixture(false, false)
}

#[test]
fn client_desktop_install_resolves_the_same_service_from_a_builtin_provider() {
    client_desktop_install_fixture(true, false)
}

#[test]
fn client_desktop_install_checks_live_provider_precedence_before_approval_and_read()
 {
    client_desktop_install_fixture(true, true)
}

fn client_desktop_install_fixture(as_built_in: bool, check_policy: bool) {
    use std::{collections::BTreeMap, fs, path::Path};

    use heiko_luau_plugins_host::{
        client_fixture::PIN_FILE,
        client_pins::SchemaPins,
        packages,
    };
    use heiko_ui_client::{
        PackageId,
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use heiko_ui_plugin::{
        ProjectCtx,
        client_services::{Origin, Read},
        vcs::Open,
    };

    const CONTRACT: &str = r#"return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string" },
        queries = {
            list = { returns = "rows", limit = 10 },
            review = { returns = "rows", limit = 10 },
        },
    },
}"#;
    const TRACKER: &str = r#"local h = require("heiko")
return h.plugin {
    uses = { store = true },
    services = {
        tasks = {
            records = { prefix = "task/" },
            queries = { list = h.records.list, review = h.records.list },
        },
    },
}
"#;
    const LAYOUT: &str = r#"local h = require("heiko")
return h.ui.project_page {
    id = "tasks",
    title = "Desktop Tasks",
    body = h.services.tasks.list():each(function(row)
        return h.ui.text(row.title)
    end),
}
"#;
    const CHECK: &str = r#"local t = require("heiko").test
t.case("layout fixture", function()
    t.equal("ready", "ready")
end)
"#;
    let write = |folder: &Path, path: &str, source: &str| {
        let target = folder.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(target, source).unwrap();
    };
    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let data = dir.join("data");
    let tracker = dir.join("tracker-source");
    let panel = dir.join("panel-source");
    let version = "version = \"1.0.0\"\ndescription = \"fixture\"\n";

    write(
        &tracker,
        "heiko.toml",
        &format!(
            "name = \"tracker\"\n{version}contract = \"src/contract.luau\"\n[client]\napi = 1"
        ),
    );
    write(&tracker, "src/contract.luau", CONTRACT);
    write(&tracker, "src/plugin.luau", TRACKER);
    write(
        &tracker,
        "src/client.luau",
        r#"local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, base) return base end }
"#,
    );
    let panel_manifest = format!(
        r#"name = "desk-panel"
{version}
[client]
api = 1
[client.imports]
tasks = {{ service = "tracker.tasks", version = 1, queries = ["list"] }}
"#
    );
    write(&panel, "heiko.toml", &panel_manifest);
    write(&panel, "src/client.luau", LAYOUT);
    write(&panel, "tests/panel.luau", CHECK);
    let provider = packages::read(&tracker)
        .unwrap()
        .public_contract()
        .unwrap()
        .unwrap();
    let manifest = packages::read(&panel).unwrap().manifest;
    let imports = manifest.client.unwrap().imports;
    let pins = resolve(
        &PackageId::new("desk-panel"),
        &[],
        &[PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".into(),
            schema: provider.schema.0["tasks"].clone(),
        }],
        &BTreeMap::new(),
        imports.clone(),
        &Resolutions::new(),
    )
    .unwrap();
    let lock = SchemaPins::from_resolutions(&pins);
    lock.check(&imports).unwrap();
    write(&panel, PIN_FILE, &serde_json::to_string(&lock).unwrap());
    let Resolution::Available(pin) = &pins["tasks"] else {
        panic!("the offline fixture must declare the exact provider schema");
    };
    let origin = Origin {
        host: "native-host".into(),
        principal: "heiko-local-install".into(),
        package: PackageId::new("desk-panel"),
    };
    let read = Read {
        project: "work".into(),
        pin: pin.public.clone(),
        method: "list".into(),
        arguments: BTreeMap::new(),
        cursor: None,
    };
    let projects = [ProjectCtx {
        id: "work".into(),
        name: "Work".into(),
        repos: Vec::new(),
    }];

    let vcs = jj_vcs();
    block_on_io(async {
        assert_eq!(
            packages::summary(packages::read(&tracker).unwrap())
                .await
                .unwrap()
                .role,
            packages::Role::Mixed
        );
        assert_eq!(
            packages::summary(packages::read(&panel).unwrap())
                .await
                .unwrap()
                .role,
            packages::Role::Layout
        );
        let shipped = if as_built_in {
            let loaded = heiko_luau_plugins_host::runtime::load(
                "tracker",
                packages::read(&tracker).unwrap(),
            )
            .await
            .unwrap();
            vec![loaded]
        } else {
            Vec::new()
        };
        let installed = packages::install(&panel, &data, &*vcs).await.unwrap();
        assert_eq!(
            fs::read_dir(data.join("tested-client-packages"))
                .unwrap()
                .count(),
            1
        );
        assert!(!data.join("allowed.json").exists());
        let repo = vcs
            .open(&installed.repository, Open::Existing)
            .await
            .unwrap();
        let registry_at = || {
            Registry::at(
                installed.repository.clone(),
                data.join("allowed.json"),
                || {},
            )
            .with_built_in(shipped.clone())
        };
        let registry = registry_at();
        registry.load_built_in().await;
        registry.lists_projects(&projects);
        let mut commit = installed.commit.clone();
        registry.reload(&*repo, &commit).await;
        let approve =
            |name: &str, overview: heiko_luau_plugins::Overview| match overview
                .plugins
                .into_iter()
                .find(|entry| entry.name == name)
                .unwrap()
                .standing
            {
                Standing::Waiting { grown } => grown,
                other => panic!("expected a review for {name}, got {other:?}"),
            };
        if !as_built_in {
            let blocked = async |registry: &Registry| {
                assert!(registry.installed_presentations().is_empty());
                let overview = registry.overview().await;
                let layout = overview
                    .plugins
                    .iter()
                    .find(|entry| entry.name == "desk-panel")
                    .unwrap();
                assert!(
                    matches!(&layout.standing, Standing::Broken { error } if error.contains("Missing")),
                    "the layout unexpectedly resolved with {:?}",
                    layout.standing
                );
                assert!(
                    registry
                        .client_service_port()
                        .read_installed(origin.clone(), read.clone())
                        .await
                        .is_err()
                );
            };
            blocked(&registry).await;
            let before_install = fs::read(data.join("allowed.json")).ok();
            let provider =
                packages::install(&tracker, &data, &*vcs).await.unwrap();
            assert_eq!(provider.repository, installed.repository);
            assert_eq!(
                fs::read(data.join("allowed.json")).ok(),
                before_install
            );
            commit = provider.commit;
            registry.reload(&*repo, &commit).await;
            blocked(&registry).await;
            registry
                .allow(
                    "tracker",
                    &approve("tracker", registry.overview().await),
                )
                .await
                .unwrap();
            registry.reload(&*repo, &commit).await;
        }
        let scope = approve("desk-panel", registry.overview().await);
        assert_eq!(scope, ["read tracker.tasks.list through tracker"]);
        assert!(registry.installed_presentations().is_empty());
        assert!(registry.allow("desk-panel", &[]).await.is_err());
        registry.allow("desk-panel", &scope).await.unwrap();
        let layouts = registry.installed_presentations();
        assert_eq!(layouts.len(), 1);
        assert_eq!(
            registry
                .active()
                .await
                .iter()
                .map(|active| active.loaded.declaration.name.as_str())
                .collect::<Vec<_>>(),
            ["tracker"]
        );
        let archive = &layouts[0].archive;
        assert_eq!(archive.metadata().package.as_str(), "desk-panel");
        assert!(archive.file("src/plugin.luau").is_none());
        assert!(archive.file("tests/panel.luau").is_none());
        let digest = archive.digest().to_owned();
        let saved_bytes = archive.as_bytes().to_vec();
        let saved_pins = layouts[0].pins.clone();
        assert_eq!(layouts[0].byte_len as usize, saved_bytes.len());
        let cloned = registry.installed_presentations();
        assert!(std::ptr::eq(
            archive.as_bytes(),
            cloned[0].archive.as_bytes()
        ));

        let reopened = registry_at();
        reopened.load_built_in().await;
        reopened.reload(&*repo, &commit).await;
        assert_eq!(reopened.active().await.len(), 1);
        let layouts = reopened.installed_presentations();
        assert_eq!(layouts.len(), 1);
        assert_eq!(layouts[0].archive.digest(), digest);
        assert_eq!(layouts[0].archive.as_bytes(), saved_bytes);
        assert_eq!(layouts[0].byte_len as usize, saved_bytes.len());
        assert_eq!(layouts[0].pins, saved_pins);
        let cloned = reopened.installed_presentations();
        assert!(std::ptr::eq(
            layouts[0].archive.as_bytes(),
            cloned[0].archive.as_bytes()
        ));
        reopened.lists_projects(&projects);
        let store = reopened.stores().of("tracker", "work").await.unwrap();
        let mut edit = store.session().await;
        edit.put("task/one", serde_json::json!({"id":"one","revision":"r1","title":"Real stored task"}));
        edit.commit().await.unwrap();
        assert_eq!(read.pin, layouts[0].pins["tasks"]);
        let port = reopened.client_service_port();
        let page = port
            .read_installed(origin.clone(), read.clone())
            .await
            .unwrap();
        assert_eq!(
            page.rows()[0].fields["title"],
            heiko_ui_client::read::FieldValue::String(
                "Real stored task".into()
            )
        );
        let denied = port
            .read_installed(
                Origin {
                    package: PackageId::new("unapproved"),
                    ..origin.clone()
                },
                read.clone(),
            )
            .await;
        assert!(denied.is_err());

        if check_policy {
            use heiko_luau_plugins_host::registry::client_authority::Policy;

            let entry = |overview: heiko_luau_plugins::Overview, name: &str| {
                overview
                    .plugins
                    .into_iter()
                    .find(|entry| entry.name == name)
                    .unwrap()
            };
            let layout_error = |overview: heiko_luau_plugins::Overview| {
                let layout = entry(overview, "desk-panel");
                let Standing::Broken { error } = layout.standing else {
                    panic!(
                        "the layout could still prepare: {:?}",
                        layout.standing
                    );
                };
                assert!(layout.keeps_earlier);
                error
            };
            reopened.set_enabled("tracker", false).await.unwrap();
            reopened.reload(&*repo, &installed.commit).await;
            assert!(matches!(
                entry(reopened.overview().await, "tracker").standing,
                Standing::Disabled
            ));
            assert!(
                layout_error(reopened.overview().await).contains("Missing")
            );
            assert!(
                port.read_installed(origin.clone(), read.clone())
                    .await
                    .is_err()
            );
            reopened.set_enabled("tracker", true).await.unwrap();
            reopened.reload(&*repo, &installed.commit).await;
            assert!(
                port.read_installed(origin.clone(), read.clone())
                    .await
                    .is_ok()
            );

            let preferences = data.join("disabled.json");
            let saved = fs::read(&preferences).unwrap();
            fs::write(&preferences, b"{invalid").unwrap();
            let cold = registry_at();
            cold.load_built_in().await;
            cold.reload(&*repo, &installed.commit).await;
            assert!(cold.preferences_error().is_some());
            assert!(cold.active().await.is_empty());
            assert!(cold.installed_presentations().is_empty());
            fs::write(&preferences, saved).unwrap();

            let widened = CONTRACT.replace("limit = 10", "limit = 11");
            write(&tracker, "src/contract.luau", &widened);
            let override_install =
                packages::install(&tracker, &data, &*vcs).await.unwrap();
            reopened.reload(&*repo, &override_install.commit).await;
            let pending = approve("tracker", reopened.overview().await);
            assert!(
                pending
                    .iter()
                    .any(|entry| entry.contains("overriding the built-in"))
            );
            assert!(
                layout_error(reopened.overview().await).contains("Missing")
            );
            assert!(
                port.read_installed(origin.clone(), read.clone())
                    .await
                    .is_err()
            );
            reopened.allow("tracker", &pending).await.unwrap();
            reopened.reload(&*repo, &override_install.commit).await;
            assert!(matches!(
                entry(reopened.overview().await, "tracker").standing,
                Standing::Active
            ));
            assert!(
                layout_error(reopened.overview().await)
                    .contains("public schema changed at the same version")
            );
            assert!(
                port.read_installed(origin.clone(), read.clone())
                    .await
                    .is_err()
            );
            assert!(reopened.installed_presentations().is_empty());
            let restored = repo
                .commit_folder_on_trunk(
                    "tracker",
                    &[],
                    "Restore shipped provider",
                )
                .await
                .unwrap();
            reopened.reload(&*repo, &restored).await;
            assert_eq!(
                reopened.installed_presentations()[0].archive.digest(),
                digest
            );
            assert!(
                port.read_installed(origin.clone(), read.clone())
                    .await
                    .is_ok()
            );

            write(&tracker, "src/contract.luau", CONTRACT);
            let alternative_manifest =
                fs::read_to_string(tracker.join("heiko.toml")).unwrap();
            write(
                &tracker,
                "heiko.toml",
                &alternative_manifest
                    .replace(r#"name = "tracker""#, r#"name = "alternate""#),
            );
            let alternate =
                load("alternate", packages::read(&tracker).unwrap())
                    .await
                    .unwrap();
            let registry = Registry::at(
                installed.repository.clone(),
                data.join("allowed.json"),
                || {},
            )
            .with_built_in(
                shipped.iter().cloned().chain([alternate]).collect(),
            );
            registry.load_built_in().await;
            registry.lists_projects(&[ProjectCtx {
                id: "work".into(),
                name: "Work".into(),
                repos: Vec::new(),
            }]);
            let selected = BTreeMap::from([(
                "tracker.tasks".to_owned(),
                PackageId::new("alternate"),
            )]);
            registry.set_client_service_policy(Policy {
                selected_providers: selected.clone(),
                ..Policy::default()
            });
            registry.reload(&*repo, &restored).await;
            assert!(
                layout_error(registry.overview().await)
                    .contains("public schema pins changed")
            );
            let alternative_port = registry.client_service_port();
            assert!(
                alternative_port
                    .read_installed(origin.clone(), read.clone())
                    .await
                    .is_err()
            );

            let provider = packages::read(&tracker)
                .unwrap()
                .public_contract()
                .unwrap()
                .unwrap();
            let available = [PublishedService {
                provider: PackageId::new("alternate"),
                name: "tracker.tasks".into(),
                schema: provider.schema.0["tasks"].clone(),
            }];
            let pins = resolve(
                &PackageId::new("desk-panel"),
                &[],
                &available,
                &selected,
                imports.clone(),
                &Resolutions::new(),
            )
            .unwrap();
            write(
                &panel,
                PIN_FILE,
                &serde_json::to_string(&SchemaPins::from_resolutions(&pins))
                    .unwrap(),
            );
            let rebound =
                packages::install(&panel, &data, &*vcs).await.unwrap();
            registry.reload(&*repo, &rebound.commit).await;
            let requested = approve("desk-panel", registry.overview().await);
            assert_eq!(
                requested,
                ["read tracker.tasks.list through alternate"]
            );
            registry.allow("desk-panel", &requested).await.unwrap();
            assert_eq!(registry.active().await.len(), 2);
            let layout = &registry.installed_presentations()[0];
            let edited_store =
                registry.stores().of("alternate", "work").await.unwrap();
            let mut session = edited_store.session().await;
            session.put("task/rebound", serde_json::json!({"id":"rebound","revision":"r2","title":"Alternative row"}));
            session.commit().await.unwrap();
            let accepted = alternative_port
                .read_installed(
                    origin,
                    Read {
                        pin: layout.pins["tasks"].clone(),
                        ..read
                    },
                )
                .await
                .unwrap();
            assert_eq!(accepted.rows()[0].reference.id.as_str(), "rebound");
            return;
        }

        write(
            &panel,
            "tests/panel.luau",
            CHECK
                .replace("ready\", \"ready", "ready\", \"broken")
                .as_str(),
        );
        assert!(
            packages::install(&panel, &data, &*vcs)
                .await
                .unwrap_err()
                .contains("its tests fail")
        );
        write(&panel, "tests/panel.luau", CHECK);
        write(
            &panel,
            "src/client.luau",
            &format!("require('missing_helper')\n{LAYOUT}"),
        );
        assert!(packages::install(&panel, &data, &*vcs).await.is_err());
        write(&panel, "src/client.luau", LAYOUT);
        write(
            &panel,
            "heiko.toml",
            &panel_manifest.replace(
                "[client]",
                "entry = \"src/required-host.luau\"\n[client]",
            ),
        );
        assert!(
            packages::install(&panel, &data, &*vcs)
                .await
                .unwrap_err()
                .contains("required-host")
        );

        let trunk = repo.trunk().await.unwrap();
        assert_eq!(trunk, commit);
        reopened.reload(&*repo, &trunk).await;
        assert_eq!(
            reopened.installed_presentations()[0].archive.digest(),
            digest
        );
        let expanded_manifest =
            panel_manifest.replace(r#"["list"]"#, r#"["list", "review"]"#);
        write(&panel, "heiko.toml", &expanded_manifest);
        let extra = packages::read(&panel)
            .unwrap()
            .manifest
            .client
            .unwrap()
            .imports;
        let provider = packages::read(&tracker)
            .unwrap()
            .public_contract()
            .unwrap()
            .unwrap();
        let wider = resolve(
            &PackageId::new("desk-panel"),
            &[],
            &[PublishedService {
                provider: PackageId::new("tracker"),
                name: "tracker.tasks".into(),
                schema: provider.schema.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            extra,
            &Resolutions::new(),
        )
        .unwrap();
        write(
            &panel,
            PIN_FILE,
            &serde_json::to_string(&SchemaPins::from_resolutions(&wider))
                .unwrap(),
        );
        let widened = packages::install(&panel, &data, &*vcs).await.unwrap();
        reopened.reload(&*repo, &widened.commit).await;
        assert_eq!(
            approve("desk-panel", reopened.overview().await),
            ["read tracker.tasks.review through tracker"]
        );
        assert_eq!(
            reopened.installed_presentations()[0].archive.digest(),
            digest
        );
        let cold = registry_at();
        cold.load_built_in().await;
        cold.reload(&*repo, &widened.commit).await;
        assert_eq!(cold.installed_presentations()[0].archive.digest(), digest);
        cold.lists_projects(&[ProjectCtx {
            id: "work".into(),
            name: "Work".into(),
            repos: Vec::new(),
        }]);
        let mut denied = read.clone();
        let Resolution::Available(proposed) = &wider["tasks"] else {
            panic!("missing review");
        };
        denied.pin = proposed.public.clone();
        denied.method = "review".into();
        assert!(
            cold.client_service_port()
                .read_installed(origin.clone(), denied)
                .await
                .is_err()
        );
        cold.allow("desk-panel", &approve("desk-panel", cold.overview().await))
            .await
            .unwrap();
        assert_ne!(cold.installed_presentations()[0].archive.digest(), digest);
        let pins = cold.installed_presentations()[0].pins.clone();
        write(
            &panel,
            "src/client.luau",
            &LAYOUT.replace("Desktop Tasks", "Updated desktop tasks"),
        );
        let updated = packages::install(&panel, &data, &*vcs).await.unwrap();
        cold.reload(&*repo, &updated.commit).await;
        let saved = cold.installed_presentations()[0].clone();
        assert_ne!(saved.archive.as_bytes(), saved_bytes);
        assert_eq!(saved.byte_len as usize, saved.archive.as_bytes().len());
        assert_eq!(saved.pins, pins);
        let cache_file = data
            .join("approved-client-archives")
            .join(format!("{}.bundle", saved.archive.digest()));
        assert_eq!(fs::read(cache_file).unwrap(), saved.archive.as_bytes());

        let mut broken_paths = packages::read(&panel).unwrap().to_paths();
        broken_paths.retain(|(name, _)| name != "src/client.luau");
        broken_paths.push(("src/client.luau".to_owned(), b"return 3".to_vec()));
        let broken = repo
            .commit_folder_on_trunk(
                "desk-panel",
                &broken_paths,
                "Broken layout candidate",
            )
            .await
            .unwrap();
        let fallback = registry_at();
        fallback.load_built_in().await;
        fallback.reload(&*repo, &broken).await;
        let actual = fallback.installed_presentations()[0].clone();
        assert_eq!(actual.archive.as_bytes(), saved.archive.as_bytes());
        assert_eq!(actual.archive.digest(), saved.archive.digest());
        assert_eq!(actual.byte_len, saved.byte_len);
        assert_eq!(actual.pins, saved.pins);
        cold.set_enabled("desk-panel", false).await.unwrap();
        assert!(cold.installed_presentations().is_empty());

        let without = repo
            .commit_folder_on_trunk("desk-panel", &[], "uninstall layout")
            .await
            .unwrap();
        reopened.reload(&*repo, &without).await;
        assert_eq!(reopened.active().await.len(), 1);
        assert!(reopened.installed_presentations().is_empty());
        assert!(port.read_installed(origin, read).await.is_err());
    });
}

#[test]
fn client_release_controls_publishes_only_the_exact_approved_archive() {
    use heiko_ui_client::release::{
        Release,
        chunks::{ChunkAnswer, ChunkRequest},
    };
    use heiko_ui_plugin::client_services::{Error, Origin};

    let home = tempfile::tempdir().unwrap();
    let dir = home.path();
    let registry =
        Registry::at(dir.join("registry"), dir.join("allowed.json"), || {});
    let checkout = |name: &str, label: &str, tests: &str| {
        let mut paths = publication_files("marker", TOOL_ONLY);
        for (path, source) in &mut paths {
            if path.ends_with("/client.luau") {
                *source = source.replace("\"marker\"", "require('marker')");
            }
            if path.ends_with("/release.luau") {
                *source = tests.to_owned();
            }
        }
        paths.push((
            "layout/src/marker.luau".into(),
            format!("return {label:?}"),
        ));
        let repo =
            CheckoutRepo::init(&dir.join(name), Identity::default(), &paths)
                .unwrap();
        let commit = repo.trunk().unwrap();
        (
            JjRepository::new(Checkout::from(repo), Identity::default()),
            commit,
        )
    };
    let (original, one) = checkout("first", "First release", PASSING);
    let (newer, two) = checkout("second", "Second release", PASSING);
    let (failed, bad) = checkout("failed", "Failed tests", FAILING);
    let port = registry.client_service_port();
    let host = "desktop";
    let current = || port.release_builds().remove(0);
    let publish = |build| {
        block_on_io(port.publish_installed_release(host.to_owned(), build))
    };
    let published =
        || block_on_io(registry.client_release_notice(host)).unwrap();

    block_on_io(registry.reload(&original, &one));
    let first_build = current();
    assert!(published().is_none());
    let first = publish(first_build.clone()).unwrap();
    assert_eq!(first.generation.get(), 1);
    assert!(
        matches!(&first.release, Release::Published { digest, .. } if digest == &first_build.digest)
    );
    let peer = Origin {
        host: host.to_owned(),
        package: first_build.package.clone(),
        principal: "authenticated-phone".into(),
    };
    let chunk = ChunkRequest {
        package: first_build.package.clone(),
        digest: first_build.digest.clone(),
        generation: first.generation,
        offset: 0,
        length: first_build.bytes.try_into().unwrap(),
    };
    let answer = block_on_io(port.release_chunk(peer.clone(), chunk.clone()));
    assert!(matches!(answer, ChunkAnswer::Ready { chunk } if
        heiko_ui_client::bundle::bundle_digest(&chunk.bytes) == first_build.digest));
    let wrong_host = Origin {
        host: "another-host".to_owned(),
        ..peer
    };
    assert_eq!(
        block_on_io(port.release_chunk(wrong_host, chunk)),
        ChunkAnswer::Denied
    );
    block_on_io(registry.reload(&failed, &bad));
    assert_eq!(published(), Some(first.clone()));
    assert!(
        port.release_builds()
            .iter()
            .all(|candidate| candidate == &first_build)
    );

    block_on_io(registry.reload(&newer, &two));
    let current_build = current();
    assert_ne!(current_build.digest, first_build.digest);
    assert_eq!(published(), Some(first.clone()));
    assert_eq!(publish(first_build.clone()), Err(Error::ChangedPayload));
    assert_eq!(published(), Some(first.clone()));
    let second = publish(current_build.clone()).unwrap();
    assert_eq!(second.generation.get(), 2);
    assert_ne!(first.release, second.release);
    block_on_io(registry.set_enabled("layout", false)).unwrap();
    assert_eq!(publish(current_build), Err(Error::Denied));
    assert_eq!(published(), Some(second));

    block_on_io(registry.set_enabled("layout", true)).unwrap();
    block_on_io(registry.reload(&original, &one));
    let rollback = publish(first_build).unwrap();
    assert_eq!(rollback.generation.get(), 3);
    assert_eq!(rollback.release, first.release);
    assert_eq!(published(), Some(rollback));
}
