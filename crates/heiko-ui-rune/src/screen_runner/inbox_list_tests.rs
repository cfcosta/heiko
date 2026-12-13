use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_state::{
    catalog::{Catalog as HostCatalog, Project},
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
};

use super::*;
use crate::shell::root::{Catalog, Choice};

fn catalog() -> HostUpdate {
    HostUpdate::Catalog(Box::new(HostCatalog {
        projects: vec![
            Project::new("alpha", "Alpha", []),
            Project::new("beta", "Beta", []),
        ],
        ..HostCatalog::default()
    }))
}

fn waiting(id: &str, project: &str) -> HostUpdate {
    let mut run = RunView::new(
        heiko_agent::tool::RunId(id.into()),
        "Same waiting title",
        "coder",
        "example",
    );
    run.project = project.into();
    run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    run.main_conflicts = Some(heiko_ui_state::queue::MainConflicts {
        files: vec!["fixture.txt".into()],
        ..Default::default()
    });
    run.items.push(Item::User("transcript canary".into()));
    HostUpdate::Run(Box::new(run))
}

fn button(runner: &RuneScreenRunner) -> ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some("Same waiting title")
        })
        .expect("one clickable waiting item")
}

#[test]
fn client_inbox_list_installed_root_rejects_a_held_project_row() {
    let identity = ClientContribution {
        package: PackageId::new("inbox-list-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots.register_luau(identity.clone(), 1, BTreeMap::from([("client".into(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body)
    local inbox = window.inbox
    if not inbox then return body end
    local rows = {}
    for _, row in inbox.rows do
        if string.find(row.title, "transcript canary", 1, true)
            or string.find(row.caption, "transcript canary", 1, true)
            or row.transcript ~= nil then
            error("Inbox summaries must not contain preview content")
        end
        table.insert(rows, ui.button(row.title, nav.inbox({kind = "select", row = row.id}), row.id))
    end
    return ui.stack(rows)
end }
"#.into())]), "client".into()).unwrap();
    let choice = Choice::Installed(identity);
    for width in [390.0, 719.0, 720.0, 1440.0] {
        let mut state = RuneShellState::new_workspace(width);
        for update in [
            catalog(),
            waiting("run-a", "alpha"),
            waiting("run-b", "beta"),
        ] {
            state.apply_host_update(&update, 1);
        }
        state.update_workspace(|workspace| {
            ((), workspace.select_project(&"alpha".into()))
        });
        let mut runner =
            RuneScreenRunner::with_root(state, (width, 900.0), &roots, &choice)
                .unwrap();
        assert_eq!(runner.root(), choice);
        runner.state_mut().take_workspace_events();

        let [x, y, w, h] = button(&runner).rect;
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        runner.runtime.pointer_move(x, y);
        runner.runtime.pointer_down(x, y);
        runner.state_mut().update_workspace(|workspace| {
            ((), workspace.select_project(&"beta".into()))
        });
        runner.state_mut().take_workspace_events();
        runner.invalidate();
        runner.settle();
        runner.runtime.pointer_up(x, y);
        runner.settle();
        assert_eq!(
            runner.state().route_debug(),
            "Inbox { done: false, item: None }"
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());

        runner.click(&button(&runner).key.unwrap()).unwrap();
        let expected = if width < 720.0 {
            r#"Run(RunId("run-b"))"#
        } else {
            r#"Inbox { done: false, item: Some("inbox-run-b") }"#
        };
        assert_eq!(runner.state().route_debug(), expected);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Left,
            mods: rune::Mods {
                alt: true,
                ..rune::Mods::default()
            },
        });
        assert_eq!(
            runner.state().route_debug(),
            "Inbox { done: false, item: None }"
        );
    }
}

#[test]
fn client_inbox_preview_rejects_stale_send_and_disabled_enter() {
    let identity = ClientContribution {
        package: PackageId::new("inbox-preview-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let mut roots = Catalog::default();
    roots
        .register_luau(
            identity.clone(),
            1,
            BTreeMap::from([(
                "client".into(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav, body, children)
    local preview = window.inbox_preview
    if not preview then return body end
    local items = {
        ui.text(preview.title),
        ui.button("Open the run", nav.inbox_preview({kind = "open_run"}), "open-run"),
    }
    local detail = children["native/inbox-preview-body"]
    if detail then table.insert(items, detail) end
    local reply = children["native/inbox-preview-reply"]
    if reply then
        table.insert(items, reply)
        table.insert(items, ui.style(
            ui.button("Send", nav.inbox_preview({kind = "send"}), "send"),
            {disabled = not preview.can_send}
        ))
    end
    return ui.stack(items)
end }
"#
                .into(),
            )]),
            "client".into(),
        )
        .unwrap();
    let choice = Choice::Installed(identity);

    let mut state = RuneShellState::new_workspace(1440.0);
    for update in [
        catalog(),
        waiting("run-a", "alpha"),
        waiting("run-b", "alpha"),
        waiting("run-c", "alpha"),
    ] {
        state.apply_host_update(&update, 1);
    }
    state.update_workspace(|workspace| {
        ((), workspace.select_project(&"alpha".into()))
    });
    // Open run A first so last_open_run is A.
    state.navigate_workspace(heiko_ui_state::route::Route::Run(
        heiko_agent::tool::RunId("run-a".into()),
    ));
    // Seed a draft for C.
    state.navigate_workspace(heiko_ui_state::route::Route::Inbox {
        done: false,
        item: Some("inbox-run-c".into()),
    });
    let mut runner =
        RuneScreenRunner::with_root(state, (1440.0, 900.0), &roots, &choice)
            .unwrap();
    assert_eq!(runner.root(), choice);
    runner.click("composer-input").unwrap();
    for ch in "keep C draft".chars() {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Text(ch.to_string()),
            mods: rune::Mods::default(),
        });
    }

    // Switch to B: empty composer + Enter must NOT emit Say or NewRun.
    runner.state_mut().navigate_workspace(
        heiko_ui_state::route::Route::Inbox {
            done: false,
            item: Some("inbox-run-b".into()),
        },
    );
    runner.invalidate();
    runner.settle();
    runner.state_mut().take_workspace_events();
    runner.click("composer-input").unwrap();
    runner.send_key(rune::KeyEvent {
        key: rune::Key::Enter,
        mods: rune::Mods::default(),
    });
    assert!(
        runner.state_mut().take_workspace_events().is_empty(),
        "disabled Send must not fire through Enter"
    );

    // Type in B, hold pointer_down on Send, then complete/remove B and deliver a
    // late run update for C before pointer_up.
    for ch in "unsent B".chars() {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Text(ch.to_string()),
            mods: rune::Mods::default(),
        });
    }
    let send_btn = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some("Send")
        })
        .expect("Send button");
    let [x, y, w, h] = send_btn.rect;
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    runner.runtime.pointer_move(x, y);
    runner.runtime.pointer_down(x, y);

    let mut closed = HostCatalog {
        projects: vec![
            Project::new("alpha", "Alpha", []),
            Project::new("beta", "Beta", []),
        ],
        closed_runs: vec![heiko_agent::tool::RunId("run-b".into())],
        ..HostCatalog::default()
    };
    closed.closed_runs.sort();
    runner
        .state_mut()
        .apply_host_update(&HostUpdate::Catalog(Box::new(closed)), 2);
    runner
        .state_mut()
        .apply_host_update(&waiting("run-c", "alpha"), 3);
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
    runner.runtime.pointer_up(x, y);
    runner.settle();

    let after = runner.state_mut().take_workspace_events();
    assert!(
        after.is_empty(),
        "stale Send after removing B must not emit any action, got {after:?}"
    );
    assert!(
        !crate::shell::accepts_scoped_plugin_fetch(
            runner.state(),
            "heiko-luau-plugins",
            "heiko-inbox-preview/stale/item",
        ),
        "stale plugin preview fetch must be rejected"
    );

    // Verify C's draft is still intact.
    runner.state_mut().navigate_workspace(
        heiko_ui_state::route::Route::Inbox {
            done: false,
            item: Some("inbox-run-c".into()),
        },
    );
    runner.invalidate();
    runner.settle();
    assert_eq!(runner.state().composer_text(), "keep C draft");
}
