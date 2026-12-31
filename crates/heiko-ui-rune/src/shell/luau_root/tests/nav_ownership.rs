use heiko_ui_state::view::RunStatus;
use rune::{Ime, Key, KeyEvent, Mods};

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

fn seeded_state(width: f32, height: f32) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    let mut run_a =
        RunView::new(RunId("hist-run-a".into()), "Alpha active", "coder", "m")
            .in_owner(heiko_ui_plugin::sample::CEO, "heiko");
    run_a.status = RunStatus::Running;
    let run_b = RunView::new(
        RunId("hist-run-b".into()),
        "Home historical run",
        "coder",
        "m",
    )
    .in_owner(
        "agent-0199b283-f06a-722b-8c75-476700ee1002"
            .parse()
            .unwrap(),
        "heiko",
    );
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_owner(heiko_ui_plugin::sample::CEO);
    state.navigate_workspace(Route::Active);
    state.take_workspace_events();
    state
}

#[derive(Debug, PartialEq, Eq)]
struct JourneyStep {
    route: Route,
    owner: Option<String>,
    selected_run: Option<String>,
    events: Vec<String>,
}

fn run_journey(choice: Choice, roots: &Roots) -> Vec<JourneyStep> {
    let state = seeded_state(1280.0, 800.0);
    let mut runner =
        RuneScreenRunner::with_root(state, (1280.0, 800.0), roots, &choice)
            .expect("mount root");
    runner.settle();

    let snapshot = |runner: &mut RuneScreenRunner| -> JourneyStep {
        let (route, owner, selected_run) =
            runner.state().with_workspace(|ws| {
                (
                    ws.route().clone(),
                    Some(ws.owner.to_string()),
                    match ws.route() {
                        Route::Run(id) => Some(id.0.to_string()),
                        _ => None,
                    },
                )
            });
        let events = runner
            .state_mut()
            .take_workspace_events()
            .into_iter()
            .map(|e| format!("{e:?}"))
            .collect();
        JourneyStep {
            route,
            owner,
            selected_run,
            events,
        }
    };

    let mut steps = Vec::new();
    // 1. Desktop Active
    steps.push(snapshot(&mut runner));

    // 2. Switch owner to "home"
    let owner_key = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && (el.text.as_deref() == Some("Home layout")
                    || el.label.as_deref() == Some("Home layout"))
        })
        .and_then(|el| el.key)
        .expect("workspace row for home");
    runner.click(&owner_key).expect("switch owner to home");
    runner.settle();
    steps.push(snapshot(&mut runner));

    // 3. Open Search, query historical run, press Enter
    runner.state_mut().apply(ShellAction::OpenSearch);
    runner.invalidate();
    runner.settle();
    runner.ime(Ime::Commit("Home historical run".into()));
    runner.settle();
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runner.settle();
    steps.push(snapshot(&mut runner));

    // 4. Resize to phone and open the current owner’s conversations.
    runner.resize(390.0, 844.0);
    runner.settle();
    let click_more = |runner: &mut RuneScreenRunner| {
        let key = runner
            .elements()
            .into_iter()
            .find(|el| {
                !el.exiting
                    && (el.key.as_deref() == Some("tab-more")
                        || el.label.as_deref() == Some("More")
                        || el.text.as_deref() == Some("More"))
            })
            .and_then(|el| el.key)
            .expect("More tab button");
        runner.click(&key).expect("click More tab");
        runner.settle();
    };
    let click_nav =
        |runner: &mut RuneScreenRunner, native_key: &str, label: &str| {
            let key = runner
                .elements()
                .into_iter()
                .find(|el| {
                    !el.exiting
                        && (el.key.as_deref() == Some(native_key)
                            || el.text.as_deref() == Some(label)
                            || el.label.as_deref() == Some(label))
                })
                .and_then(|el| el.key)
                .unwrap_or_else(|| panic!("missing nav control {label}"));
            runner.click(&key).expect("click nav control");
            runner.settle();
        };
    click_nav(&mut runner, "phone-tab-chats", "Chats");
    steps.push(snapshot(&mut runner));

    // 5. Return to Active work via More drawer
    click_more(&mut runner);
    click_nav(&mut runner, "drawer-nav-active", "Active work");
    steps.push(snapshot(&mut runner));

    steps
}

#[test]
fn client_nav_ownership_journey_matches_state_focus_and_actions() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let luau = run_journey(Choice::Installed(installed), &roots);

    assert_eq!(luau.len(), 5);
    assert_eq!(luau[0].route, Route::Active);
    assert_eq!(
        luau[1].owner.as_deref(),
        Some("agent-0199b283-f06a-722b-8c75-476700ee1002")
    );
    assert_eq!(luau[2].route, Route::Run(RunId("hist-run-b".into())));
    assert_eq!(luau[3].route, Route::Conversations);
    assert_eq!(luau[4].route, Route::Active);
}

/// What `state` sends the client at `size`.
fn sent(state: &RuneShellState, size: (f32, f32)) -> serde_json::Value {
    serde_json::to_value(
        super::super::ui_state::capture(state, size, false, Default::default())
            .snapshot,
    )
    .expect("ui_state")
}

#[test]
fn inbox_badges_follow_live_agent_notices_across_issues_and_owner_changes() {
    use heiko_ui_plugin::agents::{AgentId, NAME, NoticeId};
    use serde_json::json;

    let milo = AgentId::allocate();
    let peer = AgentId::allocate();
    let question = json!({
        "id":NoticeId::allocate(), "at":1, "kind":"repository", "text":"Make local changes?",
        "request":{"repo":"acme/api","listing":{"kind":"unlisted"},"via":null}
    });
    let catalog = |pending: bool| {
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (heiko_ui_plugin::sample::CEO, "Home"),
                (milo.scope(), "Milo"),
                (peer.scope(), "Ada"),
            ])),
            ..Default::default()
        };
        let agent = |id: AgentId, name: &str, notices: serde_json::Value| {
            json!({
                "id":id, "name":name, "purpose":"review", "status":{"state":"waiting"},
                "triggers":[], "used_today":0, "grant":{"since":0,"tokens":0},
                "queued":0, "notices":notices
            })
        };
        let requests = if pending {
            json!([question])
        } else {
            json!([])
        };
        let note = json!([{"id":NoticeId::allocate(),"at":2,"kind":"note","text":"Ready"}]);
        catalog.plugin_data.insert(
            NAME.into(),
            json!({"agents":[
                agent(milo, "Milo", requests), agent(peer, "Ada", note)
            ]})
            .into(),
        );
        HostUpdate::catalog(catalog)
    };

    for size in [(1280., 800.), (390., 844.)] {
        let mut state = RuneShellState::new_workspace(size.0);
        state.window_size = size;
        state.apply_host_update(&catalog(false), 1);
        state.select_owner(milo.scope());
        state.navigate_workspace(Route::board());
        // Ada waits for an answer whoever is on show.
        let baseline = 1usize;
        let check = |state: &RuneShellState, count: usize| {
            let view = sent(state, size);
            let phone = size.0 < 720.;
            let menu = if phone { "phone_drawer" } else { "sidebar" };
            let detail = |label: &str| {
                view[menu]["groups"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .flat_map(|rows| rows.as_array().unwrap())
                    .find(|row| row["label"] == label)
                    .unwrap()["detail"]
                    .as_str()
                    .unwrap_or("0")
                    .parse::<usize>()
                    .unwrap()
            };
            assert_eq!(detail("Milo"), count);
            assert_eq!(detail("Ada"), 1);
            if phone {
                assert_eq!(
                    view["phone_navigation"]["attention"],
                    baseline + count
                );
            }
        };
        state.apply_host_update(&catalog(true), 2);
        check(&state, 1);
        state.navigate_workspace(Route::Home);
        assert_eq!(
            super::management_ownership::agent_page(&state)["notices"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        state.select_owner(heiko_ui_plugin::sample::CEO);
        assert_eq!(state.attention_count(), 2);
        state.select_owner(milo.scope());
        state.navigate_workspace(Route::board());
        state.apply_host_update(&catalog(false), 3);
        check(&state, 0);
    }
}

/// The word each of the two seeded runs' rows carries.
fn row_statuses(rows: &serde_json::Value) -> Vec<(String, String)> {
    rows.as_array()
        .expect("rows")
        .iter()
        .filter_map(|row| {
            let status = row["kind"]["status"]
                .as_str()
                .or_else(|| row["status"].as_str())?;
            let title =
                row["label"].as_str().or_else(|| row["title"].as_str())?;
            ["Going", "Over"]
                .contains(&title)
                .then(|| (title.to_owned(), status.to_owned()))
        })
        .collect()
}

/// A run the model finished, with nothing to land, is "done" on every
/// list: the phone's run list sent "landed" for it and the sidebar
/// "done", from two tables of their own.
#[test]
fn a_finished_run_is_the_same_word_on_every_list() {
    let finished = |state: &mut RuneShellState| {
        let mut going =
            RunView::new(RunId("going".into()), "Going", "coder", "m")
                .in_owner(heiko_ui_plugin::sample::CEO, "heiko");
        going.status = RunStatus::Running;
        let mut over = RunView::new(RunId("over".into()), "Over", "coder", "m")
            .in_owner(heiko_ui_plugin::sample::CEO, "heiko");
        over.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
        state.apply_host_update(&HostUpdate::History(vec![going, over]), 0);
        state.select_owner(heiko_ui_plugin::sample::CEO);
    };
    let expected = vec![
        ("Going".to_owned(), "working".to_owned()),
        ("Over".to_owned(), "done".to_owned()),
    ];

    let mut desktop = workspace(1280.0);
    desktop.window_size = (1280.0, 800.0);
    finished(&mut desktop);
    desktop.navigate_workspace(Route::Conversations);
    let ui = sent(&desktop, (1280.0, 800.0));
    let sidebar = ui["sidebar"]["groups"].as_array().unwrap();
    let rows: Vec<_> = sidebar.iter().flat_map(row_statuses).collect();
    assert_eq!(rows, expected);
    assert_eq!(row_statuses(&ui["conversations"]["rows"]), expected);

    let mut phone = workspace(390.0);
    phone.window_size = (390.0, 844.0);
    finished(&mut phone);
    phone.navigate_workspace(Route::Conversations);
    let ui = sent(&phone, (390.0, 844.0));
    assert_eq!(row_statuses(&ui["conversations"]["rows"]), expected);
}

mod plugin_manager {
    use heiko_ui_plugin::{
        PluginInfo,
        PluginValue,
        luau::catalog::{
            Declaration,
            Entry,
            EntryState,
            MANAGER,
            Overview,
            PluginOrigin,
            TestResult,
        },
    };
    use serde_json::{Value, json};

    use super::{super::super::ui_dispatch::apply, *};

    fn manager(state: &mut RuneShellState, plugins: Vec<Entry>) -> Route {
        state.update_workspace(|ws| {
            let catalog = &mut ws.synced.catalog;
            catalog.plugins.push(PluginInfo {
                name: MANAGER.into(),
                ..Default::default()
            });
            catalog.plugin_data.insert(
                MANAGER.into(),
                PluginValue::typed(Overview {
                    plugins,
                    ..Default::default()
                }),
            );
            ((), vec![])
        });
        let route = Route::Plugin {
            plugin: MANAGER.into(),
            page: "luau-plugins".into(),
            params: BTreeMap::new(),
        };
        state.navigate_workspace(route.clone());
        state.take_workspace_events();
        route
    }

    fn page(state: &RuneShellState) -> Value {
        sent(state, (1280., 800.))["plugin_details"].take()
    }

    #[test]
    fn changing_enablement_requires_the_selected_package_and_current_state() {
        use heiko_ui_state::{HostCommand, workspace::WorkspaceEvent};
        for overridden in [false, true] {
            let name = "heiko-notify";
            let mut state = workspace(1280.);
            manager(
                &mut state,
                vec![Entry {
                    name: name.to_owned(),
                    version: "1".into(),
                    description: String::new(),
                    tests: vec![],
                    state: EntryState::Active {
                        declaration: std::sync::Arc::new(Declaration::named(
                            name,
                        )),
                        app: None,
                        origin: PluginOrigin::BuiltIn {
                            setup: None,
                            overridden,
                        },
                    },
                }],
            );
            let id = page(&state)["packages"][0]["id"].take();
            let change = |enabled: bool, package: &Value| json!({"kind":"plugin_details_set_enabled","enabled":enabled,"id":package});
            apply(&mut state, change(false, &id));
            assert!(state.take_workspace_events().is_empty());
            apply(
                &mut state,
                json!({"kind":"plugin_details_open_package","id":id}),
            );
            state.take_workspace_events();
            apply(&mut state, change(true, &id));
            apply(&mut state, change(false, &json!("unknown")));
            apply(&mut state, change(false, &id));
            assert!(matches!(state.take_workspace_events().as_slice(),
                [WorkspaceEvent::Command(HostCommand::PluginAct { plugin, action, .. })]
            if plugin == MANAGER && action == &json!({"act":"set_enabled","plugin":name,"enabled":false})));
        }
    }

    #[test]
    fn all_packages_tests_and_declared_access_are_visible_and_addressable() {
        let mut state = workspace(1280.);
        let mut entries: Vec<Entry> = (0..65)
            .map(|i| {
                let name = format!("package-{i}");
                let mut declaration = Declaration::named(&name);
                declaration.uses.search = true;
                declaration.uses.tools =
                    (0..34).map(|n| format!("tool-{n}")).collect();
                declaration.uses.network = vec!["example.org".to_owned()];
                Entry {
                    name,
                    version: "1".into(),
                    description: String::new(),
                    tests: vec![],
                    state: EntryState::Active {
                        declaration: std::sync::Arc::new(declaration),
                        origin: PluginOrigin::User {},
                        app: None,
                    },
                }
            })
            .collect();
        entries[64].tests = (0..129)
            .map(|i| TestResult {
                name: format!("test-{i}"),
                file: "spec.luau".into(),
                passed: i < 128,
                ..Default::default()
            })
            .collect();
        manager(&mut state, entries);
        let overview = page(&state);
        assert_eq!(overview["active_count"], 65);
        let id = overview["packages"][64]["id"].as_str().unwrap();
        apply(
            &mut state,
            json!({"kind":"plugin_details_open_package","id":id}),
        );
        let detail = page(&state);
        assert_eq!(detail["package"]["name"], "package-64");
        assert_eq!(detail["package"]["failed_tests"], 1);
        let reaches = detail["reaches"].as_array().unwrap();
        assert!(
            reaches
                .iter()
                .any(|item| item == "a full-text search index of its own")
        );
        assert!(reaches.iter().any(|item| item == "reaching `example.org`"));
        let failed = &detail["tests"][128];
        assert_eq!(failed["passed"], false);
        apply(
            &mut state,
            json!({"kind":"plugin_details_toggle_test","id":failed["id"]}),
        );
        assert_eq!(page(&state)["tests"][128]["expanded"], true);
        let select = |state: &mut RuneShellState, id: &Value| {
            apply(state, json!({"kind":"plugin_details_select_scope","id":id}));
            state.with_workspace(|ws| ws.route().clone())
        };
        let before = state.with_workspace(|ws| ws.route().clone());
        assert_eq!(
            select(
                &mut state,
                &json!("agent-0199b283-f06a-722b-8c75-476700ee1000")
            ),
            before
        );
        let choice = &detail["scopes"][1]["id"];
        assert_ne!(select(&mut state, choice), before);
        assert_eq!(page(&state)["scopes"][1]["selected"], true);
        assert_eq!(select(&mut state, &detail["scopes"][0]["id"]), before);
        state.update_workspace(|ws| {
            ws.synced
                .catalog
                .plugin_data
                .get_mut(MANAGER)
                .unwrap()
                .get_mut::<Overview>()
                .commit = Some("next".into());
            ((), vec![])
        });
        assert_eq!(select(&mut state, choice), before);
    }
}

#[test]
fn conversations_rows_show_timestamp_model_and_status() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let mut state = workspace(1280.);
    state.window_size = (1280., 800.);
    let mut run = RunView::new(
        RunId("conv-1".into()),
        "Draft release notes",
        "coder",
        "gpt-5.4",
    )
    .started("2026-03-14 09:42");
    run.owner = heiko_ui_plugin::sample::CEO;
    run.checkout = None;
    run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run]), 0);
    state.select_owner(heiko_ui_plugin::sample::CEO);
    state.navigate_workspace(Route::Conversations);

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280., 800.),
        &roots,
        &Choice::Installed(installed),
    )
    .unwrap();
    runner.settle();

    assert!(has_text(&runner, "Draft release notes"));
    assert!(has_text(&runner, "2026-03-14 09:42"));
    assert!(has_text(&runner, "Chat · gpt-5.4"));
    let marks = |el: &rune::ElementInfo| {
        el.role == "mark" && el.label.as_deref() == Some("Done")
    };
    assert!(runner.elements().iter().any(marks));
}
