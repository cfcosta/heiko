use heiko_ui_client::project_picker::{NAME_EDITOR_SLOT, OVERLAY};

use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root {id = "window", render = function(window, nav, _, children)
    return ui.window(ui.stack({ui.button("Add project", nav.open_overlay("project-create"), "opener")}), {
        ui.overlay {id = "project-create", anchor = "opener", label = "New project", kind = "sheet",
            content = ui.stack({
                children["native/project-create-name"],
                ui.style(ui.button("Create project", nav.project_picker("submit"), "submit"), {
                    disabled = not window.project_picker.valid_name or window.project_picker.phase == "saving",
                }),
                ui.button("Cancel", nav.project_picker("cancel"), "cancel"),
            }),
        },
    })
end }
"#;

fn root(source: &str) -> Root {
    Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("project-picker-fixture"),
            [("client".into(), source.into())].into(),
        ),
        "client".into(),
    )
    .unwrap()
}

#[test]
fn client_project_picker_name_slot_is_sealed_to_the_create_overlay() {
    let name_field = MountId::allocate().unwrap();
    let slots = [(NAME_EDITOR_SLOT.to_owned(), name_field)].into();
    let view = serde_json::json!({
        "project_picker": { "revision": "1", "open": false, "phase": "editing", "valid_name": false },
    });
    let allowed = root(ROOT).render_with_children(&view, &slots).unwrap();
    assert_eq!(
        allowed.children.values().copied().collect::<Vec<_>>(),
        [name_field]
    );
    let other_overlay =
        ROOT.replace(&format!("\"{OVERLAY}\""), "\"unrelated-overlay\"");
    assert!(
        root(&other_overlay)
            .render_with_children(&view, &slots)
            .is_err()
    );
    let in_body = format!(
        r#"local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(_, _, _, children)
    return children["{NAME_EDITOR_SLOT}"]
end }}"#
    );
    assert!(root(&in_body).render_with_children(&view, &slots).is_err());
    let duplicate = ROOT.replace(
        "ui.window(ui.stack({ui.button(",
        "ui.window(ui.stack({children[\"native/project-create-name\"], ui.button(",
    );
    assert!(
        root(&duplicate)
            .render_with_children(&view, &slots)
            .is_err()
    );
}

#[test]
fn client_project_picker_suppresses_duplicate_delivery_and_restores_focus_on_cancel()
 {
    let mut state = workspace(390.);
    state.install_local_root(root(ROOT)).unwrap();
    let mut runner = RuneScreenRunner::new(state, (390., 844.));
    let opener = button(&runner, "Add project").key.unwrap();
    assert!(runner.accessibility_action(
        &opener,
        rune::accesskit::Action::Focus,
        None
    ));
    runner.click(&opener).unwrap();
    assert!(runner.elements().iter().any(|element| {
        element.key.as_deref() == Some("client-project-create-name")
            && element.focused
    }));
    for c in "Project note".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(c.to_string()),
            mods: Mods::default(),
        });
    }
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("installed project picker");
    };
    let live = Arc::clone(live);
    let handle = {
        let live = live.lock().unwrap();
        let current = live.rendered.as_ref().unwrap();
        let key = current.frame.targets.iter().find_map(|(key, effect)| {
            matches!(effect, Effect::ProjectPicker(binding) if binding.action == PickerAction::Submit)
                .then_some(key)
        }).unwrap();
        live.registry.handle(current.mount, key).unwrap()
    };
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Pointer);
    live.lock()
        .unwrap()
        .activate(runner.state_mut(), handle, Source::Keyboard);
    let events = runner.state_mut().take_workspace_events();
    let [
        WorkspaceEvent::CreateProject {
            name,
            request: Some(request),
        },
    ] = events.as_slice()
    else {
        panic!("expected one exact create-project request: {events:?}");
    };
    assert_eq!(name, "Project note");
    runner.state_mut().apply_host_update(
        &HostUpdate::ProjectCreationFinished {
            request: request.clone(),
            project: None,
        },
        0,
    );
    runner.invalidate();
    runner.settle();
    click(&mut runner, "Cancel");
    assert!(button(&runner, "Add project").focused);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}
