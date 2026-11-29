//! Keys plugins declare (`Manifest::key`): bound in the workspace, each
//! acting in the repository the person is in. A key heiko binds stays
//! heiko's, one an earlier plugin declared stays that plugin's, and one
//! that is not a key is dropped.

use std::{cell::RefCell, rc::Rc, sync::Once};

use gpui::{TestAppContext, VisualTestContext, size};
use heiko_ui_plugin::{Manifest, UiPlugin};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Repo},
    plugins,
    route::{Route, Tab},
    workspace::WorkspaceEvent,
};

const REPO: &str = "heiko-agent";

/// A plugin after heiko-luau-plugins that declares heiko's ctrl-1, memory's
/// ctrl-2 (a key Luau plugins bind, heiko-memory there), a
/// key gpui cannot read and a key of its own, each asking its host half
/// to say which.
struct Keys;

impl UiPlugin for Keys {
    type State = ();
    type Data = ();
    type RepoData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "keys"
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new().after(&[heiko_luau_plugins::NAME])
    }

    fn manifest(&self) -> Manifest<Self> {
        let press = |key: &'static str| {
            move |at: &heiko_ui_plugin::KeyAt,
                  view: &mut heiko_ui_plugin::ViewCx<'_, Keys>| {
                view.handle
                    .act(serde_json::json!({ "key": key, "repo": at.repo }));
            }
        };
        Manifest::new()
            .key("ctrl-1", press("ctrl-1"))
            .key("ctrl-2", press("ctrl-2"))
            .key("ctrl-5", press("ctrl-5"))
            .key("hyper-x", press("bad"))
    }
}

/// The app's plugins and the one above: a process has one registry.
fn install() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| plugins::install(heiko_plugins::plugins().with(Keys)));
}

/// heiko-luau-plugins' data with heiko-memory active, binding ctrl-2 to its
/// notes page.
fn memory_binds_ctrl_2() -> heiko_ui_plugin::PluginValue {
    let declaration = heiko_luau_plugins::Declaration {
        name: heiko_luau_plugins::names::MEMORY.into(),
        keys: [("ctrl-2".to_owned(), "notes".to_owned())].into(),
        ..Default::default()
    };
    heiko_ui_plugin::PluginValue::typed(heiko_luau_plugins::Overview {
        plugins: vec![heiko_luau_plugins::Entry {
            name: heiko_luau_plugins::names::MEMORY.into(),
            description: String::new(),
            version: String::new(),
            standing: heiko_luau_plugins::Standing::Active,
            declaration: Some(declaration),
            tests: Vec::new(),
            keeps_earlier: false,
            built_in: true,
            overrides_built_in: false,
            app: None,
        }],
        ..Default::default()
    })
}

#[gpui::test]
fn ctrl_2_opens_the_repositorys_memory_and_conflicting_keys_are_dropped(
    cx: &mut TestAppContext,
) {
    install();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        let mut catalog = Catalog {
            repos: vec![Repo::new(REPO, "~/heiko-agent")],
            open_repos: vec![REPO.into()],
            ..Default::default()
        };
        catalog
            .plugin_data
            .insert(heiko_luau_plugins::NAME.into(), memory_binds_ctrl_2());
        Workspace::new("heiko", Vec::new(), catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let events: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();
    let seen = events.clone();
    cx.update(|cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach()
    });
    let mut cx = VisualTestContext::from_window(window.into(), cx);
    cx.simulate_resize(size(gpui::px(1200.), gpui::px(800.)));
    workspace.update_in(&mut cx, |ws, window, cx| {
        window.focus(&gpui::Focusable::focus_handle(ws, cx), cx)
    });
    cx.run_until_parked();
    let pressed = |events: &Rc<RefCell<Vec<WorkspaceEvent>>>| -> Vec<String> {
        events
            .borrow()
            .iter()
            .filter_map(|event| match event {
                WorkspaceEvent::PluginAct { plugin, action, .. }
                    if plugin == "keys" =>
                {
                    Some(format!("{} {}", action["key"], action["repo"]))
                }
                _ => None,
            })
            .collect()
    };

    // Memory's: the repository's notes, as the old ctrl-2 opened them.
    cx.simulate_keystrokes("ctrl-2");
    cx.run_until_parked();
    workspace.read_with(&cx, |ws, _| {
        assert_eq!(*ws.route(), {
            let link = heiko_luau_plugins::ui::repo_page_link(
                heiko_luau_plugins::names::MEMORY,
                "notes",
                REPO,
            );
            Route::Plugin {
                plugin: heiko_luau_plugins::NAME.into(),
                page: link.page,
                params: link.params,
            }
        })
    });

    // heiko's own: the Runs tab.
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    workspace
        .read_with(&cx, |ws, _| assert_eq!(*ws.route(), Tab::Runs.route()));

    // The plugin's own key, in the repository the person is in.
    cx.simulate_keystrokes("ctrl-5");
    cx.run_until_parked();
    assert_eq!(pressed(&events), [format!("\"ctrl-5\" \"{REPO}\"")]);

    // Dynamically adding a Luau plugin with a brand-new shortcut (`alt-g`)
    // and disabling `heiko-memory` updates bindings live on `set_catalog`:
    // `alt-g` navigates to the new plugin's page, reserved keys (`ctrl-1`,
    // `ctrl-c`, bare `a`) are ignored, and `ctrl-2` is released to `Keys`.
    let custom_decl = heiko_luau_plugins::Declaration {
        name: "custom-board".into(),
        keys: [
            ("alt-g".to_owned(), "board".to_owned()),
            ("ctrl-1".to_owned(), "hijack".to_owned()),
            ("ctrl-c".to_owned(), "hijack".to_owned()),
            ("a".to_owned(), "hijack".to_owned()),
        ]
        .into(),
        ..Default::default()
    };
    let disabled_memory = heiko_luau_plugins::Declaration {
        name: heiko_luau_plugins::names::MEMORY.into(),
        keys: [("ctrl-2".to_owned(), "notes".to_owned())].into(),
        ..Default::default()
    };
    let updated_overview =
        heiko_ui_plugin::PluginValue::typed(heiko_luau_plugins::Overview {
            plugins: vec![
                heiko_luau_plugins::Entry {
                    name: heiko_luau_plugins::names::MEMORY.into(),
                    description: String::new(),
                    version: String::new(),
                    standing: heiko_luau_plugins::Standing::Disabled,
                    declaration: Some(disabled_memory),
                    tests: Vec::new(),
                    keeps_earlier: false,
                    built_in: true,
                    overrides_built_in: false,
                    app: None,
                },
                heiko_luau_plugins::Entry {
                    name: "custom-board".into(),
                    description: String::new(),
                    version: String::new(),
                    standing: heiko_luau_plugins::Standing::Active,
                    declaration: Some(custom_decl),
                    tests: Vec::new(),
                    keeps_earlier: false,
                    built_in: false,
                    overrides_built_in: false,
                    app: None,
                },
            ],
            ..Default::default()
        });
    workspace.update_in(&mut cx, |ws, _, cx| {
        let mut catalog = Catalog {
            repos: vec![Repo::new(REPO, "~/heiko-agent")],
            open_repos: vec![REPO.into()],
            ..Default::default()
        };
        catalog
            .plugin_data
            .insert(heiko_luau_plugins::NAME.into(), updated_overview);
        ws.set_catalog(catalog, cx);
    });
    cx.run_until_parked();

    // New arbitrary Luau plugin shortcut works immediately without restart.
    cx.simulate_keystrokes("alt-g");
    cx.run_until_parked();
    workspace.read_with(&cx, |ws, _| {
        assert_eq!(*ws.route(), {
            let link = heiko_luau_plugins::ui::repo_page_link(
                "custom-board",
                "board",
                REPO,
            );
            Route::Plugin {
                plugin: heiko_luau_plugins::NAME.into(),
                page: link.page,
                params: link.params,
            }
        })
    });

    // Core `ctrl-1` is still protected from custom-board's hijack attempt.
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    workspace
        .read_with(&cx, |ws, _| assert_eq!(*ws.route(), Tab::Runs.route()));

    // With heiko-memory disabled, `ctrl-2` is released to `Keys`.
    cx.simulate_keystrokes("ctrl-2");
    cx.run_until_parked();
    assert_eq!(
        pressed(&events),
        [
            format!("\"ctrl-5\" \"{REPO}\""),
            format!("\"ctrl-2\" \"{REPO}\""),
        ]
    );
}

/// Property model: for arbitrary plugin key declarations mixing valid
/// shortcuts, reserved workspace/editing keys, bare typing keys, and
/// invalid specs, `resolve_plugin_keys` never binds a reserved, bare, or
/// invalid key, never produces duplicate keystrokes, and deterministically
/// awards every eligible keystroke to the first plugin that declared it.
#[hegel::test(test_cases = 100)]
fn resolve_plugin_keys_conflict_and_reserved_property(tc: hegel::TestCase) {
    use hegel::generators as gs;
    use heiko_ui_remote::workspace::{
        reserved_keystrokes, resolve_plugin_keys,
    };

    const PLUGINS: [&str; 5] = ["p0", "p1", "p2", "p3", "p4"];
    const CANDIDATES: [&str; 16] = [
        // Eligible shortcuts
        "ctrl-2",
        "ctrl-5",
        "alt-g",
        "alt-m",
        "ctrl-shift-p",
        "f6",
        // Reserved workspace / editing / clipboard keys
        "ctrl-1",
        "ctrl-k",
        "escape",
        "backspace",
        "ctrl-c",
        "secondary-v",
        // Bare typing keys (forbidden as global shortcuts)
        "a",
        "shift-a",
        // Invalid / multi-stroke specs
        "hyper-x",
        "ctrl-x ctrl-s",
    ];
    const ELIGIBLE: [&str; 6] = [
        "ctrl-2",
        "ctrl-5",
        "alt-g",
        "alt-m",
        "ctrl-shift-p",
        "f6",
    ];

    let reserved = reserved_keystrokes();
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let declarations: Vec<(&'static str, Vec<String>)> = (0..count)
        .map(|i| {
            let keys = tc
                .draw(
                    gs::vecs(gs::sampled_from(CANDIDATES.to_vec())).max_size(6),
                )
                .into_iter()
                .map(str::to_owned)
                .collect();
            (PLUGINS[i], keys)
        })
        .collect();

    let resolved = resolve_plugin_keys(&reserved, &declarations);

    // Invariant 1: No reserved keystroke is ever bound.
    for bound in &resolved {
        assert!(
            !reserved.iter().any(|r| r.key == bound.keystroke.key
                && r.modifiers == bound.keystroke.modifiers),
            "reserved keystroke leaked: {bound:?}"
        );
        // Only eligible candidates could possibly pass validation.
        assert!(
            ELIGIBLE.contains(&bound.key.as_str()),
            "ineligible key leaked: {bound:?}"
        );
    }

    // Invariant 2: No duplicate keystrokes in the resolved set.
    for (i, a) in resolved.iter().enumerate() {
        for b in &resolved[i + 1..] {
            assert!(
                !(a.keystroke.key == b.keystroke.key
                    && a.keystroke.modifiers == b.keystroke.modifiers),
                "duplicate keystroke: {a:?} vs {b:?}"
            );
        }
    }

    // Invariant 3: Oracle — every eligible key declared by any plugin is
    // awarded to the exact first plugin in declaration order.
    for key in ELIGIBLE {
        let first_owner = declarations.iter().find_map(|(plugin, keys)| {
            keys.iter().any(|k| k == key).then_some(*plugin)
        });
        let actual_owner = resolved
            .iter()
            .find(|b| b.key == key)
            .map(|b| b.plugin);
        assert_eq!(actual_owner, first_owner, "mismatch for key {key}");
    }

    // Invariant 4: Removing plugin 0 promotes the next claimant for every
    // key plugin 0 previously held.
    if declarations.len() > 1 {
        let without_first = resolve_plugin_keys(&reserved, &declarations[1..]);
        for key in ELIGIBLE {
            let expected =
                declarations[1..].iter().find_map(|(plugin, keys)| {
                    keys.iter().any(|k| k == key).then_some(*plugin)
                });
            let actual = without_first
                .iter()
                .find(|b| b.key == key)
                .map(|b| b.plugin);
            assert_eq!(actual, expected, "promotion mismatch for key {key}");
        }
    }
}
