use std::{collections::BTreeMap, sync::Mutex};

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    activation::{Effect, Source},
    binding::Handle,
    plan::NodeKey,
};
use heiko_ui_state::{
    catalog::{Catalog, OwnerCatalog},
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::{HostCommand, WorkspaceEvent},
};
use rune::{ElementInfo, Ime, Key, KeyEvent, Mods};

use super::{mounts::SliceMounts, *};
use crate::{
    RuneScreenRunner,
    ShellAction,
    shell::root::{Catalog as Roots, Choice, Error},
};

fn choice(package: &str) -> Choice {
    Choice::Installed(identity(package))
}

fn identity(package: &str) -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(package),
        contribution: ContributionId::new("window"),
    }
}

fn package(roots: &mut Roots, name: &str, api: u32, layout: &str) {
    let source = format!(
        r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(view, nav, body, children)
    assert(view.viewport.width >= 390 and view.viewport.height > 0)
    local controls = {{ ui.button("Layout back", nav.back()) }}
    for _, owner in ipairs(view.state.owners) do
        table.insert(controls, ui.button(owner.name, nav.owner(owner.id)))
    end
    local sb = view.state.sidebar or view.state.phone_drawer
    if view.state.conversations then
        for _, item in ipairs(view.state.conversations.rows) do
            table.insert(controls, ui.button(item.title, {{ kind = "conversation_open", run = item.id }}))
        end
    end
    local is_phone = view.state.phone_drawer ~= nil
    for _, rows in ipairs(if sb then sb.groups else {{}}) do
        for _, row in ipairs(rows) do
            local listed = view.state.conversations ~= nil
            if (row.kind.kind == "run" and not listed) or row.id == "nav-conversations" then
                table.insert(controls, ui.button(row.label, {{ kind = "sidebar_open", row = row.id, compact = is_phone }}))
            end
        end
    end
    local bar = ui.row(controls)
    local content = children.composer or ui.stack({{}})
    return {layout}
end }}
"#
    );
    roots
        .register_luau(
            identity(name),
            api,
            BTreeMap::from([("client".to_owned(), source)]),
            "client".to_owned(),
        )
        .unwrap();
}

fn workspace(width: f32) -> RuneShellState {
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(Catalog {
            owners: Some(OwnerCatalog::new([
                (heiko_ui_plugin::sample::CEO, "Work layout"),
                (
                    "agent-0199b283-f06a-722b-8c75-476700ee1002"
                        .parse()
                        .unwrap(),
                    "Home layout",
                ),
            ])),
            ..Default::default()
        })),
        0,
    );
    for (id, title, owner, checkout) in [
        ("run-a", "Open alpha", heiko_ui_plugin::sample::CEO, "work"),
        (
            "run-b",
            "Open beta",
            "agent-0199b283-f06a-722b-8c75-476700ee1002"
                .parse()
                .unwrap(),
            "home",
        ),
    ] {
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(RunId(id.into()), title, "coder", "model")
                    .in_owner(owner, checkout),
            )),
            0,
        );
    }
    state.select_owner(heiko_ui_plugin::sample::CEO);
    state.navigate_workspace(Route::board());
    state.take_workspace_events();
    state
}

fn button(runner: &RuneScreenRunner, label: &str) -> ElementInfo {
    let mut controls = runner.elements().into_iter().filter(|element| {
        !element.exiting
            && element.role == "button"
            && element.label.as_deref() == Some(label)
            && element
                .key
                .as_ref()
                .is_some_and(|key| key.starts_with("client-"))
    });
    let control = controls
        .next()
        .unwrap_or_else(|| panic!("missing {label:?}"));
    assert!(controls.next().is_none(), "duplicate button {label:?}");
    control
}

fn click(runner: &mut RuneScreenRunner, label: &str) {
    let [x, y, w, h] = button(runner, label).rect;
    assert!(
        x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0,
        "{label}: {:?}",
        [x, y, w, h]
    );
    assert!(
        x + w / 2.0 < runner.viewport().0 && y + h / 2.0 < runner.viewport().1
    );
    runner.click_xy(x + w / 2.0, y + h / 2.0);
}

fn route(state: &RuneShellState) -> Route {
    state.with_workspace(|workspace| workspace.route().clone())
}

#[test]
fn client_search_keeps_focus_and_rejects_a_removed_selection_or_composition() {
    let mut roots = Roots::default();
    roots
        .register_luau(
            identity("search-layout"),
            1,
            BTreeMap::from([
                (
                    "client".into(),
                    r#"
local ui = require("heiko").ui
local palette = require("search-palette")
return ui.root { id = "window", render = function(view, nav)
    local opener = ui.stack({ui.button("Open palette", { kind = "phone_nav", action = "search" }, "opener")})
    if view.state.search then
        return ui.window(opener, {}, palette.render(view.state.search, nav))
    end
    return opener
end }
"#
                    .into(),
                ),
                (
                    "ui-kit".into(),
                    include_str!(
                        "../../../../../../client/default/src/ui-kit.luau"
                    )
                    .into(),
                ),
                (
                    "search-palette".into(),
                    include_str!(
                        "../../../../../../client/default/src/search-palette.luau"
                    )
                    .into(),
                ),
            ]),
            "client".into(),
        )
        .unwrap();
    let mut state = workspace(390.0);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(
            RunView::new(
                RunId("run-alternate".into()),
                "Open alternate",
                "coder",
                "model",
            )
            .in_owner(heiko_ui_plugin::sample::CEO, "work"),
        )),
        0,
    );
    let mut runner = RuneScreenRunner::with_root(
        state,
        (390.0, 844.0),
        &roots,
        &choice("search-layout"),
    )
    .unwrap();
    let press = |runner: &mut RuneScreenRunner, key| {
        runner.send_key(KeyEvent {
            key,
            mods: Mods::default(),
        });
    };
    let focused = |runner: &RuneScreenRunner| {
        runner
            .elements()
            .into_iter()
            .find(|node| node.focused && !node.exiting)
            .and_then(|node| node.key)
    };
    let opener = button(&runner, "Open palette").key.unwrap();
    click(&mut runner, "Open palette");
    assert_eq!(focused(&runner).as_deref(), Some("search-input"));
    press(&mut runner, Key::Escape);
    assert_eq!(focused(&runner).as_ref(), Some(&opener));

    click(&mut runner, "Open palette");
    press(&mut runner, Key::Text("Open".into()));
    press(&mut runner, Key::Down);
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected the search layout")
    };
    let live = Arc::clone(live);
    {
        let root = live.lock().unwrap();
        let rendered = root.rendered.as_ref().unwrap();
        assert_eq!(rendered.owner.package, PackageId::new("search-layout"));
        assert_eq!(rendered.owner.contribution, ContributionId::new("window"));
        let id = rendered
            .frame
            .search
            .as_ref()
            .unwrap()
            .selected
            .as_ref()
            .unwrap();
        assert_eq!(
            root.input
                .as_ref()
                .unwrap()
                .search
                .as_ref()
                .unwrap()
                .view
                .rows
                .iter()
                .find(|row| row.id == *id)
                .unwrap()
                .label,
            "Open beta"
        );
        assert!(root.search_control(id).is_some());
    }

    runner.state_mut().update_workspace(|ws| {
        ws.synced.runs.retain(|run| run.id.0.as_ref() != "run-b");
        ((), Vec::new())
    });
    runner.state_mut().take_events();
    runner.state_mut().take_workspace_events();
    press(&mut runner, Key::Enter);
    press(&mut runner, Key::Enter);
    assert_eq!(route(runner.state()), Route::board());
    assert!(runner.state().overlay.is_search());
    assert!(runner.state_mut().take_events().is_empty());
    assert!(runner.state_mut().take_workspace_events().is_empty());

    press(&mut runner, Key::Escape);
    click(&mut runner, "Open palette");
    press(&mut runner, Key::Text("Open alternate".into()));
    runner.ime(Ime::Preedit("続".into(), Some((3, 3)), Vec::new()));
    press(&mut runner, Key::Enter);
    assert_eq!(route(runner.state()), Route::board());
    assert!(runner.state().overlay.is_search());
    runner.ime(Ime::Commit(" ".into()));
    press(&mut runner, Key::Enter);
    assert_eq!(
        route(runner.state()),
        Route::Run(RunId("run-alternate".into()))
    );
    let mut asked = runner.state_mut().take_workspace_events();
    // The run's tab, and what the run changed.
    asked.retain(|event| {
        !matches!(
            event,
            WorkspaceEvent::Command(
                HostCommand::Change { .. } | HostCommand::Ui { .. }
            )
        )
    });
    assert!(asked.is_empty(), "{asked:?}");
    assert_eq!(runner.state_mut().take_events().iter().filter(|event| matches!(
        event, crate::ShellEvent::Navigated { to: Route::Run(id), .. } if id.0.as_ref() == "run-alternate"
    )).count(), 1);
}

fn events(
    runner: &mut RuneScreenRunner,
    state: &mut RuneShellState,
) -> Vec<WorkspaceEvent> {
    assert_eq!(route(runner.state()), route(state));
    // Both open the same tabs, each at its own time.
    let opened = |state: &mut RuneShellState| {
        let mut events = state.take_workspace_events();
        events.retain(|event| {
            !matches!(event, WorkspaceEvent::Command(
                heiko_ui_state::HostCommand::Ui { event, .. }
            ) if event.plugin == heiko_ui_state::tabs::TABS)
        });
        (events, state.with_workspace(|ws| ws.tabs()))
    };
    let actual = opened(runner.state_mut());
    assert_eq!(actual, opened(state));
    actual.0
}

#[test]
fn unfocused_paste_needs_a_visible_editor_even_on_a_writable_route() {
    let mut roots = Roots::default();
    package(&mut roots, "hidden", 1, "ui.stack({ bar })");
    package(&mut roots, "visible", 1, "ui.with_header(bar, content)");
    for (name, count) in [("hidden", 0), ("visible", 1)] {
        let mut runner = RuneScreenRunner::with_root(
            workspace(1280.),
            (1280., 900.),
            &roots,
            &choice(name),
        )
        .unwrap();
        runner.open(Route::run_id("run-a"));
        assert!(
            runner
                .state()
                .with_workspace(|ws| ws.composer_target().is_some())
        );
        let image =
            rune::clipboard::ClipboardImage::from_rgba(1, 1, &[2, 3, 4, 255])
                .unwrap();
        runner.paste_content(rune::ClipboardContent::new("").with_image(image));
        assert_eq!(
            runner.state().active_composer_image_count(),
            count,
            "{name}"
        );
    }
}

#[test]
fn client_activation_lifetime_repeats_native_clicks_on_one_root_mount() {
    for width in [390.0, 1440.0] {
        let mut roots = Roots::default();
        package(&mut roots, "activation-lifetime", 1, "ui.stack({ bar })");
        let mut runner = RuneScreenRunner::with_root(
            workspace(width),
            (width, 900.0),
            &roots,
            &choice("activation-lifetime"),
        )
        .unwrap();
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected the installed Luau root");
        };
        let live = Arc::clone(live);
        let mount = || live.lock().unwrap().rendered.as_ref().unwrap().mount;
        let original = mount();
        for _ in 0..128 {
            click(&mut runner, "Open alpha");
            assert_eq!(
                route(runner.state()),
                Route::Run(RunId("run-a".into()))
            );
            click(&mut runner, "Layout back");
            assert_eq!(route(runner.state()), Route::board());
            assert_eq!(mount(), original);
            runner.state_mut().take_workspace_events();
        }
        click(&mut runner, "Home layout");
        if !phone_layout(runner.state()) {
            click(&mut runner, "Conversations");
            assert_eq!(route(runner.state()), Route::Conversations);
        }
        click(&mut runner, "Open beta");
        assert_eq!(route(runner.state()), Route::Run(RunId("run-b".into())));
        assert_ne!(mount(), original);
    }
}

#[test]
fn client_workspace_snapshot_renders_the_owned_header_in_a_real_root() {
    let mut state = workspace(760.0);
    let run = RunId("run-a".into());
    state.update_workspace(|workspace| {
        let active = workspace
            .synced
            .runs
            .iter_mut()
            .find(|item| item.id == run)
            .unwrap();
        active.items.push(heiko_ui_state::view::Item::Text(
            "PRIVATE TRANSCRIPT".into(),
        ));
        ((), Vec::new())
    });
    state.navigate_workspace(Route::Run(run));
    state.take_workspace_events();
    let mut roots = Roots::default();
    let id = identity("header");
    roots
        .register_luau(
            id,
            1,
            [(
                "client".into(),
                r#"
local h = require("heiko")
return h.ui.root { id = "window", render = function(view)
    assert(view.workspace == nil and view.registry == nil)
    assert(view.run_header == nil and view.owner_pages == nil and view.slots == nil)
    local header = view.state.run_chrome
    if header == nil then return h.ui.text("No selected run") end
    assert(header.kind=="ready" and header.items == nil and header.transcript == nil)
    local connection = if header.control.kind == "offline" then "offline" else "connected"
    return h.ui.text(connection .. ":" .. view.state.owner.id .. ":" .. header.title)
end }
"#
                .into(),
            )]
            .into(),
            "client".into(),
        )
        .unwrap();
    let mut runner = RuneScreenRunner::new(state, (760.0, 844.0));
    runner.choose_root(&roots, &choice("header")).unwrap();
    let shown = |runner: &RuneScreenRunner, expected: &str| {
        let elements = runner.elements();
        assert!(
            elements
                .iter()
                .any(|element| element.text.as_deref() == Some(expected)),
            "{elements:?}"
        );
        assert!(!elements.iter().any(
            |element| element.text.as_deref() == Some("PRIVATE TRANSCRIPT")
        ));
    };
    shown(
        &runner,
        &format!("connected:{}:Open alpha", heiko_ui_plugin::sample::CEO),
    );
    runner.state_mut().use_remote_shell();
    runner.state_mut().set_remote_connection(false);
    runner.invalidate();
    runner.settle();
    shown(
        &runner,
        &format!("offline:{}:Open alpha", heiko_ui_plugin::sample::CEO),
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());
    runner.state_mut().navigate_workspace(Route::board());
    runner.invalidate();
    runner.settle();
    shown(&runner, "No selected run");
}

#[test]
fn client_first_root_real_navigation_at_every_breakpoint() {
    let mut roots = Roots::default();
    package(&mut roots, "above", 1, "ui.with_header(bar, content)");
    package(&mut roots, "below", 1, "ui.with_footer(content, bar)");
    for width in [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0] {
        let mut results = Vec::new();
        for (first, second) in [("above", "below"), ("below", "above")] {
            let viewport = (width, 900.0);
            let mut native = workspace(width);
            let mut runner = RuneScreenRunner::with_root(
                workspace(width),
                viewport,
                &roots,
                &choice(first),
            )
            .unwrap();
            assert_eq!(runner.root(), choice(first));
            let position = button(&runner, "Layout back").rect[1];
            click(&mut runner, "Open alpha");
            native.navigate_workspace(Route::Run(RunId("run-a".into())));
            let open_first = events(&mut runner, &mut native).len();
            click(&mut runner, "Layout back");
            native.apply(ShellAction::GoBack);
            let back = events(&mut runner, &mut native).len();
            click(&mut runner, "Home layout");
            native.select_owner(
                "agent-0199b283-f06a-722b-8c75-476700ee1002"
                    .parse()
                    .unwrap(),
            );
            assert_eq!(
                runner.state().with_workspace(|workspace| workspace.owner),
                "agent-0199b283-f06a-722b-8c75-476700ee1002"
                    .parse::<heiko_ui_plugin::OwnerId>()
                    .unwrap()
            );
            let owner = events(&mut runner, &mut native).len();
            runner.choose_root(&roots, &choice(second)).unwrap();
            assert_eq!(runner.root(), choice(second));
            assert!(events(&mut runner, &mut native).is_empty());
            let new_position = button(&runner, "Layout back").rect[1];
            assert!(
                (new_position - position).abs() > 100.0,
                "{width} {first} {position} {new_position}"
            );
            if !phone_layout(runner.state()) {
                click(&mut runner, "Conversations");
                native.navigate_workspace(Route::Conversations);
                events(&mut runner, &mut native);
            }
            click(&mut runner, "Open beta");
            native.navigate_workspace(Route::Run(RunId("run-b".into())));
            let open_second = events(&mut runner, &mut native).len();
            results.push((open_first, back, owner, open_second));
        }
        assert_eq!(results[0], results[1]);
    }
}

#[test]
fn client_first_root_rejects_invalid_candidates_and_keeps_native_edit_focus() {
    let mut roots = Roots::default();
    package(&mut roots, "above", 1, "ui.with_header(bar, content)");
    package(&mut roots, "below", 1, "ui.with_footer(content, bar)");
    package(&mut roots, "wrong-api", 2, "ui.with_header(bar, content)");
    package(&mut roots, "duplicate", 1, "ui.stack({ bar, body, body })");
    let viewport = (1440.0, 900.0);
    let mut runner = RuneScreenRunner::with_root(
        workspace(viewport.0),
        viewport,
        &roots,
        &choice("above"),
    )
    .unwrap();
    assert_eq!(
        RuneScreenRunner::new(workspace(viewport.0), viewport).root(),
        Choice::Bundled
    );
    for (name, expected) in [
        ("wrong-api", "unsupported client API"),
        ("duplicate", "evaluation or validation failed"),
    ] {
        let error = runner.choose_root(&roots, &choice(name)).unwrap_err();
        assert!(
            matches!(error, Error::Invalid { message, .. } if message.contains(expected)),
            "{name}"
        );
        assert_eq!(runner.root(), choice("above"));
    }
    click(&mut runner, "Open alpha");
    runner.click("composer-input").unwrap();
    runner.send_key(KeyEvent {
        key: Key::Text("ab".to_owned()),
        mods: Mods::default(),
    });
    runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
    assert!(runner.state().composer.is_composing());
    assert_eq!(runner.state().composer_text(), "ab");
    let position = button(&runner, "Layout back").rect[1];
    runner.state_mut().take_workspace_events();
    runner.choose_root(&roots, &choice("below")).unwrap();
    assert_ne!(position, button(&runner, "Layout back").rect[1]);
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert!(runner.elements().iter().any(|element| {
        element.key.as_deref() == Some("composer-input") && element.focused
    }));
    runner.ime(Ime::Commit("日本".into()));
    assert_eq!(runner.state().composer_text(), "ab日本");
    assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
}

#[test]
fn client_release_activate_expires_an_already_captured_click() {
    use heiko_ui_client_luau::Program;

    let mut state = workspace(390.0);
    let id = identity("downloaded");
    let program = Program::v1(
        id.package.clone(),
        BTreeMap::from([(
            "client".to_owned(),
            r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, nav)
    return ui.button("Open alpha", nav.run("run-a"))
end }
"#
            .to_owned(),
        )]),
    );
    let mut old =
        Live::new(Root::load(program, "client".into()).unwrap(), 9001);
    old.refresh(
        &state,
        Input::capture(
            heiko_ui_state::plugins::registry(),
            &state,
            (390., 844.),
            false,
            TranscriptPosition::Tail,
        ),
    )
    .unwrap();
    let rendered = old.rendered.as_ref().unwrap();
    assert_eq!(rendered.frame.bindings.len(), 1);
    let key = rendered.frame.bindings.values().next().unwrap();
    let captured = old.registry.handle(rendered.mount, key).unwrap();
    state.window_root = ActiveRoot::Installed {
        id,
        render: Arc::new(|_, _| rune::text("Previous root")),
        client: None,
        installation: old.installation,
    };
    old.press(&mut state, captured);
    assert_eq!(route(&state), Route::Run(RunId("run-a".into())));
    state.navigate_workspace(Route::board());
    state.take_workspace_events();

    let mut next = Roots::default();
    package(&mut next, "next", 1, "ui.with_header(bar, content)");
    state.choose_root(&next, &choice("next")).unwrap();
    old.press(&mut state, captured);
    assert_eq!(route(&state), Route::board());
    assert!(state.take_workspace_events().is_empty());
}

#[test]
fn client_ui_failure_boundary_retires_live_root_handles_and_keeps_native_recovery()
 {
    let mut roots = Roots::default();
    let live_source = r#"
local ui = require("heiko").ui
local attempts = 0
return ui.root { id = "window", render = function(window, nav, body)
    local width = window.viewport.width
    if width == 580 then
        attempts += 1
        return ui.stack({body, body})
    elseif width == 610 then
        attempts += 1
        return require("throwing")
    elseif width == 630 then
        attempts += 1
        while true do end
    end
    return ui.stack({ui.text(tostring(attempts)), ui.button("Open alpha", nav.run("run-a"))})
end }
"#;
    let modules = BTreeMap::from([
        ("client".into(), live_source.into()),
        (
            "throwing".into(),
            "error('hidden customer content 9456')".into(),
        ),
    ]);
    roots
        .register_luau(identity("live-failure"), 1, modules, "client".into())
        .unwrap();
    roots
        .register_luau(
            identity("bad-candidate"),
            1,
            [(
                "candidate".into(),
                "error('hidden customer content 9456')".into(),
            )]
            .into(),
            "candidate".into(),
        )
        .unwrap();

    let mut runner = RuneScreenRunner::with_root(
        workspace(760.0),
        (760.0, 844.0),
        &roots,
        &choice("live-failure"),
    )
    .unwrap();
    let old = runner
        .choose_root(&roots, &choice("bad-candidate"))
        .unwrap_err();
    assert!(matches!(old, Error::Invalid { ref message, .. }
        if message.contains("src/candidate.luau") && message.contains("(Load)")
            && !message.contains("hidden customer content")));
    assert_eq!(runner.root(), choice("live-failure"));
    assert_eq!(button(&runner, "Open alpha").role, "button");

    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected a live root");
    };
    let live = Arc::clone(live);
    let captured = {
        let live = live.lock().unwrap();
        let frame = live.rendered.as_ref().unwrap();
        let key = frame.frame.bindings.values().next().unwrap();
        live.registry.handle(frame.mount, key).unwrap()
    };

    for (width, location, expected) in [
        (580.0, "src/client.luau", "validation failed"),
        (610.0, "src/throwing.luau", "evaluation"),
        (630.0, "src/client.luau", "limit exceeded"),
    ] {
        runner.resize(width, 844.0);
        assert_eq!(runner.root(), choice("live-failure"));
        for _ in 0..3 {
            runner.invalidate();
            runner.settle();
            let elements = runner
                .elements()
                .into_iter()
                .filter(|el| !el.exiting)
                .collect::<Vec<_>>();
            let lines = elements
                .iter()
                .filter_map(|el| el.text.as_deref())
                .collect::<Vec<_>>();
            assert_eq!(
                lines
                    .iter()
                    .filter(|line| line.contains(location)
                        && line.contains(expected)
                        && line.contains("(View)")
                        && line.contains("live-failure"))
                    .count(),
                1,
                "{lines:?}"
            );
            assert!(
                !lines
                    .iter()
                    .any(|line| line.contains("hidden customer content"))
            );
            assert!(
                elements
                    .iter()
                    .all(|el| el.label.as_deref() != Some("Open alpha"))
            );
        }
        live.lock().unwrap().press(runner.state_mut(), captured);
        assert_eq!(route(runner.state()), Route::board());
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    runner.click("client-root-retry").unwrap();
    runner.resize(760.0, 844.0);
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("4"))
    );
    click(&mut runner, "Open alpha");
    assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
    runner.resize(580.0, 844.0);
    runner.click("client-root-recover").unwrap();
    assert_eq!(runner.root(), Choice::Bundled);
    assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
}

mod direct_bridge;
mod harness;
mod management_ownership;
mod nav_ownership;
mod overlay_focus;
mod run_ownership;
mod setup_ownership;
mod theme_tokens;
mod virtual_rows;
