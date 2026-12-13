use super::*;

const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(view, nav)
    local open = ui.button("Open options", nav.open_overlay("options"), "options-trigger")
    local under = ui.button("Underlying route", nav.tab("runs"), "under")
    local base = { under }
    if view.text_fields then
        table.insert(base, ui.input("title-editor", "Issue title", "title"))
    end
    if view.viewport.height >= 650 then
        table.insert(base, view.viewport.height < 820 and 1 or #base + 1, open)
    end
    return ui.window(ui.stack(base), {
        ui.overlay {
            id = "options", anchor = "options-trigger", label = "Options", kind = "popover",
            content = ui.stack({
                ui.button("Review draft", nav.open_overlay("review"), "review-trigger"),
                ui.button("Close options", nav.dismiss_overlay("options"), "close-options"),
            }),
        },
        ui.overlay {
            id = "review", anchor = "review-trigger", label = "Review", kind = "sheet",
            content = ui.stack({
                ui.button("Close review", nav.dismiss_overlay("review"), "close-review"),
                ui.button("Invalid lower dismissal", nav.dismiss_overlay("options"), "wrong-dismiss"),
                ui.button("Apply navigation", nav.tab("more"), "overlay-route"),
                ui.button("Try a third dialog", nav.open_overlay("third"), "third-trigger"),
            }),
        },
        ui.overlay {
            id = "third", anchor = "third-trigger", label = "Third", kind = "sheet",
            content = ui.text("Unreachable third dialog"),
        },
    })
end }
"#;

fn fixture(width: f32) -> (RuneScreenRunner, Arc<Mutex<Live>>, FieldChanges) {
    let id = identity("modal-root");
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            id.package.clone(),
            [("client".to_owned(), ROOT.to_owned())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    let mut state = workspace(width);
    let prepared = Live::new(root, 701).into_prepared();
    let live = prepared.client.as_ref().unwrap().clone();
    state.window_root = ActiveRoot::Installed {
        id,
        digest: None,
        release: None,
        installation: 701,
        render: prepared.render,
        shortcuts: None,
        client: prepared.client,
    };
    let mut runner = RuneScreenRunner::new(state, (width, 900.));
    let changes = Arc::new(Mutex::new(Vec::new()));
    grant_editor(&mut runner, "issue-a", 1, "Draft", &changes);
    (runner, live, changes)
}

fn find(runner: &RuneScreenRunner, key: &str) -> Option<ElementInfo> {
    runner
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(key) && !element.exiting)
}

fn key(runner: &mut RuneScreenRunner, key: Key) {
    runner.send_key(KeyEvent {
        key,
        mods: Mods::default(),
    });
}

fn desktop_escape(runner: &mut RuneScreenRunner) {
    for pressed in [true, false] {
        runner.send_physical_key(
            rune::PhysicalInput::Key {
                key: rune::PhysicalKeyCode::Escape,
                pressed,
                repeat: false,
                mods: Mods::default(),
                text: None,
                consumed_mods: Mods::default(),
            },
            KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            },
        );
    }
}

fn handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let rendered = live.rendered.as_ref().unwrap();
    live.registry
        .handle(
            rendered.mount,
            &heiko_ui_client::binding::LocalControl {
                key: NodeKey(key.into()),
                entity: None,
            },
        )
        .unwrap()
}

fn dialog(runner: &RuneScreenRunner, id: &str, label: &str) -> [f32; 4] {
    let element = find(runner, &format!("client-overlay-{id}")).unwrap();
    assert_eq!(element.role, "dialog");
    assert_eq!(element.label.as_deref(), Some(label));
    let [x, y, w, h] = element.rect;
    let (width, height) = runner.viewport();
    assert!(x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0);
    assert!(
        x + w <= width && y + h <= height,
        "{:?} in {:?}",
        element.rect,
        runner.viewport()
    );
    element.rect
}

fn replay(runner: &mut RuneScreenRunner, live: &Mutex<Live>, handle: Handle) {
    live.lock().unwrap().press(runner.state_mut(), handle);
    runner.invalidate();
    runner.settle();
}

#[test]
fn client_overlay_focus_tracks_its_anchor_and_dismisses_one_layer() {
    for width in [390.0, 1200.0] {
        let (mut runner, live, changes) = fixture(width);
        let field = field(&live);
        click(&mut runner, "Open options");
        let original = dialog(&runner, "options", "Options");
        runner.resize(width, 780.);
        let moved = dialog(&runner, "options", "Options");
        assert!(moved[1] + 20. < original[1], "{original:?} -> {moved:?}");
        key(&mut runner, Key::Tab);
        assert!(
            button(&runner, "Review draft").focused
                || button(&runner, "Close options").focused
        );
        click(&mut runner, "Review draft");
        dialog(&runner, "review", "Review");
        for _ in 0..5 {
            key(&mut runner, Key::Tab);
            assert!(
                [
                    "Close review",
                    "Invalid lower dismissal",
                    "Apply navigation",
                    "Try a third dialog"
                ]
                .iter()
                .any(|label| button(&runner, label).focused)
            );
            assert!(!textbox(&runner, &field).focused);
            assert!(!button(&runner, "Review draft").focused);
        }
        click(&mut runner, "Try a third dialog");
        assert!(find(&runner, "client-overlay-third").is_none());
        click(&mut runner, "Invalid lower dismissal");
        dialog(&runner, "review", "Review");
        let old = handle(&live, "overlay-route");
        let under = handle(&live, "under");
        let underlying = button(&runner, "Underlying route").key.unwrap();
        runner.accessibility_action(
            &underlying,
            rune::accesskit::Action::Click,
            None,
        );
        replay(&mut runner, &live, under);
        assert_eq!(route(runner.state()), Route::inbox());

        desktop_escape(&mut runner);
        assert!(find(&runner, "client-overlay-review").is_none());
        assert!(button(&runner, "Review draft").focused);
        replay(&mut runner, &live, old);
        assert_eq!(route(runner.state()), Route::inbox());
        click(&mut runner, "Review draft");
        click(&mut runner, "Close review");
        assert!(find(&runner, "client-overlay-review").is_none());
        dialog(&runner, "options", "Options");
        click(&mut runner, "Review draft");
        let under = button(&runner, "Underlying route").rect;
        runner.click_xy(under[0] + under[2] / 2.0, under[1] + under[3] / 2.0);
        assert!(find(&runner, "client-overlay-review").is_none());
        dialog(&runner, "options", "Options");
        assert_eq!(route(runner.state()), Route::inbox());

        // Rune's Android host dispatches Back as an unmodified logical Escape.
        key(&mut runner, Key::Escape);
        assert!(find(&runner, "client-overlay-options").is_none());
        assert!(button(&runner, "Open options").focused);
        assert!(changes.lock().unwrap().is_empty());
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
}

#[test]
fn client_overlay_focus_expires_handles_on_opener_loss_and_native_permission() {
    use heiko_ui_client::release::{FORMAT, Notice, Release};

    for width in [390.0, 1200.0] {
        let (mut runner, live, _) = fixture(width);
        click(&mut runner, "Open options");
        click(&mut runner, "Review draft");
        let child = handle(&live, "overlay-route");
        runner.resize(width, 600.);
        assert!(find(&runner, "client-overlay-options").is_none());
        assert!(find(&runner, "client-overlay-review").is_none());
        key(&mut runner, Key::Tab);
        assert!(
            button(&runner, "Underlying route").focused
                || textbox(&runner, &field(&live)).focused
        );
        replay(&mut runner, &live, child);
        assert_eq!(route(runner.state()), Route::inbox());

        runner.resize(width, 900.);
        click(&mut runner, "Open options");
        click(&mut runner, "Review draft");
        let old = handle(&live, "overlay-route");
        runner.state_mut().client_consent.offer =
            Some(crate::client_consent::Offer {
                id: uuid::Uuid::from_u128(31),
                notice: Notice {
                    format: FORMAT,
                    host: "paired-host".into(),
                    generation: 1.try_into().unwrap(),
                    package: PackageId::new("publisher-layout"),
                    publisher: "owner".into(),
                    release: Release::Published {
                        digest: "1".repeat(64),
                        bytes: 101,
                        api: ApiVersion::V1,
                        grants: Vec::new(),
                        services: BTreeMap::new(),
                    },
                },
            });
        runner.invalidate();
        runner.settle();
        replay(&mut runner, &live, old);
        assert!(find(&runner, "client-consent-once").is_some());
        assert!(find(&runner, "client-overlay-review").is_none());
        assert_eq!(route(runner.state()), Route::inbox());
        key(&mut runner, Key::Escape);
        assert!(find(&runner, "client-consent-once").is_some());

        runner.state_mut().client_consent.offer = None;
        runner.invalidate();
        runner.settle();
        replay(&mut runner, &live, old);
        assert!(find(&runner, "client-overlay-options").is_none());
        assert_eq!(route(runner.state()), Route::inbox());
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }
}

#[test]
fn client_overlay_focus_preserves_native_preedit_without_publishing_it() {
    for width in [390.0, 1200.0] {
        let (mut runner, live, changes) = fixture(width);
        let field = field(&live);
        runner.click(&field.key()).unwrap();
        runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        assert_eq!(
            runner
                .state()
                .client_editors
                .native(&field)
                .unwrap()
                .preedit(),
            Some(("にほ", Some((6, 6))))
        );
        click(&mut runner, "Open options");
        dialog(&runner, "options", "Options");
        click(&mut runner, "Review draft");
        dialog(&runner, "review", "Review");
        assert_eq!(
            runner.state().client_editors.native(&field).unwrap().text,
            "Draft"
        );
        assert!(changes.lock().unwrap().is_empty());

        key(&mut runner, Key::Escape);
        dialog(&runner, "options", "Options");
        let outside = button(&runner, "Underlying route").rect;
        runner.click_xy(
            outside[0] + outside[2] / 2.0,
            outside[1] + outside[3] / 2.0,
        );
        assert!(find(&runner, "client-overlay-options").is_none());
        assert_eq!(route(runner.state()), Route::inbox());
        assert!(textbox(&runner, &field).focused);
        let editor = runner.state().client_editors.native(&field).unwrap();
        assert_eq!(editor.preedit(), Some(("にほ", Some((6, 6)))));
        assert!(changes.lock().unwrap().is_empty());
        runner.ime(Ime::Commit("日本".into()));
        assert_eq!(changes.lock().unwrap().len(), 1);
        assert!(
            runner
                .state()
                .client_editors
                .native(&field)
                .unwrap()
                .text
                .contains("日本")
        );
    }
}

#[test]
fn client_overlay_focus_cannot_mount_native_surfaces_in_a_package_overlay() {
    let program = heiko_ui_client_luau::Program::v1(
        PackageId::new("invalid-overlay"),
        [("client".to_owned(), r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, nav, native)
    return ui.window(ui.button("Open", nav.open_overlay("dialog"), "opener"), {
        ui.overlay {
            id = "dialog", anchor = "opener", label = "Dialog", kind = "sheet", content = native,
        },
    })
end }
"#.to_owned())].into(),
    );
    let root = Root::load(program, "client".to_owned()).unwrap();
    assert!(
        root.render(&serde_json::json!({}))
            .err()
            .unwrap()
            .message
            .contains("mount token")
    );
}

#[test]
fn client_effect_confirmation_keeps_native_choices_above_custom_overlays() {
    use std::time::{Duration, Instant};

    use heiko_ui_client::{
        ContributionId,
        binding::{MountId, Owner},
        contract::ServiceContract,
        imports::ServiceImport,
        operation::{
            OperationId,
            create::{
                Frozen,
                confirmation::{
                    Context,
                    Gate,
                    GrantRevision,
                    Refusal,
                    Summary,
                },
            },
        },
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };

    use crate::shell::{EffectDecision, EffectWindow};

    const CANARY: &str = "private-create-argument-canary";
    let contract = ServiceContract::parse_json(r#"{
        "manage": {"version":1, "scope":"host", "row":{}, "commands":{
            "create":{"target":"create", "returns":"repository", "handler":"effect",
                "arguments":{"name":"nonempty_string","purpose":"nonempty_string"}}
        }}
    }"#).unwrap();
    let schema = &contract.0["manage"];
    let package = PackageId::new("modal-root");
    let resolved = resolve(
        &package,
        &[],
        &[PublishedService {
            provider: PackageId::new("agents-provider"),
            name: "agents.manage".into(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "agents".into(),
            ServiceImport {
                service: "agents.manage".into(),
                version: schema.version,
                queries: Default::default(),
                commands: ["create".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &resolved["agents"] else {
        panic!("expected available effect provider");
    };
    let pin = &pin.public;
    let request = |name: &str| {
        Frozen::submit(
            OperationId::new(),
            pin,
            "create",
            &[
                ("name".into(), serde_json::json!(name)),
                ("purpose".into(), serde_json::json!(CANARY)),
            ]
            .into(),
            &BTreeMap::new(),
        )
        .unwrap()
    };
    let owner = Owner {
        window: 1,
        surface: "root".into(),
        package,
        contribution: ContributionId::new("window"),
        project: None,
    };
    let context = Context {
        host: "native-computer".into(),
        principal: "paired-phone".into(),
        owner,
        mount: MountId::allocate().unwrap(),
        grant_revision: GrantRevision::new(),
    };
    let window = EffectWindow {
        window: context.owner.window,
        host: context.host.clone(),
        principal: context.principal.clone(),
    };
    let a = request("Agent A");
    let b = request("Agent B");
    let mut host = Gate::default();
    let now = Instant::now();
    let summary = |target: &str| Summary {
        purpose: "Create an agent",
        target: target.to_owned(),
        options: 2,
    };
    let review_a = host
        .review(context.clone(), pin, a.clone(), summary("Agent A"), now)
        .unwrap();
    let review_b = host
        .review(context.clone(), pin, b.clone(), summary("Agent B"), now)
        .unwrap();
    let (mut runner, live, _) = fixture(390.0);
    runner.state_mut().navigate_workspace(Route::Runs);
    runner.state_mut().navigate_workspace(Route::inbox());
    runner.invalidate();
    runner.settle();
    click(&mut runner, "Open options");
    click(&mut runner, "Review draft");
    let imitation = handle(&live, "overlay-route");
    runner.state_mut().bind_effect_window(Some(window.clone()));
    assert!(
        runner
            .state_mut()
            .present_effect_confirmation(review_a.clone())
    );
    assert!(
        runner
            .state_mut()
            .present_effect_confirmation(review_b.clone())
    );
    runner.invalidate();
    runner.settle();

    let native = find(&runner, "effect-confirmation-dialog").unwrap();
    assert_eq!(native.role, "dialog");
    assert!(find(&runner, "client-overlay-review").is_none());
    for element in runner.elements() {
        for text in [element.text, element.label].into_iter().flatten() {
            assert!(!text.contains(CANARY));
        }
    }
    let depth = runner
        .state()
        .with_workspace(|workspace| workspace.back_stack().len());
    assert!(depth > 0);
    runner.state_mut().apply(ShellAction::GoBack);
    runner.invalidate();
    runner.settle();
    assert!(find(&runner, "effect-confirmation-dialog").is_some());
    assert_eq!(
        runner
            .state()
            .with_workspace(|workspace| workspace.back_stack().len()),
        depth
    );
    replay(&mut runner, &live, imitation);
    assert!(runner.state_mut().take_effect_decisions().is_empty());
    assert_eq!(route(runner.state()), Route::inbox());
    key(&mut runner, Key::Tab);
    assert!(runner.elements().iter().any(|element| {
        element.focused
            && element
                .key
                .as_deref()
                .is_some_and(|key| key.starts_with("effect-"))
    }));
    runner
        .click(&format!("effect-confirm-{}", b.request().id))
        .unwrap();
    let [EffectDecision::Confirm(confirmed)] =
        runner.state_mut().take_effect_decisions()[..]
    else {
        panic!("expected only B's native confirmation");
    };
    assert_eq!(confirmed, review_b.decision());
    let approved = host.approve(confirmed, &context, pin, &b, now).unwrap();
    assert_eq!(approved.request(), &b);
    assert!(approved.is_current(now));
    assert!(matches!(
        host.approve(confirmed, &context, pin, &b, now),
        Err(Refusal::Retired)
    ));

    key(&mut runner, Key::Escape);
    let [EffectDecision::Cancel(canceled)] =
        runner.state_mut().take_effect_decisions()[..]
    else {
        panic!("expected only A's native cancellation");
    };
    assert_eq!(canceled, review_a.decision());
    host.decline(canceled, &context, now).unwrap();
    assert!(matches!(
        host.approve(canceled, &context, pin, &a, now),
        Err(Refusal::Retired)
    ));
    assert!(find(&runner, "effect-confirmation-dialog").is_none());
    assert!(runner.state_mut().take_workspace_events().is_empty());

    let c = request("Agent C");
    let review = host
        .review(context.clone(), pin, c.clone(), summary("Agent C"), now)
        .unwrap();
    runner.state_mut().bind_effect_window(Some(EffectWindow {
        window: 2,
        ..window.clone()
    }));
    assert!(
        !runner
            .state_mut()
            .present_effect_confirmation(review.clone())
    );
    runner.state_mut().bind_effect_window(Some(window));
    assert!(
        runner
            .state_mut()
            .present_effect_confirmation(review.clone())
    );
    assert!(matches!(
        host.approve(
            review.decision(),
            &context,
            pin,
            &c,
            now + Duration::from_secs(121)
        ),
        Err(Refusal::Retired)
    ));
    runner.state_mut().bind_effect_window(None);
    host.disconnect();
    assert!(!approved.is_current(now));
    runner.invalidate();
    runner.settle();
    assert!(find(&runner, "effect-confirmation-dialog").is_none());
    assert!(runner.state_mut().take_effect_decisions().is_empty());
}
