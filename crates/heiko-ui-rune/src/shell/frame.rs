//! Native window framing and interaction around the selected content.

use heiko_ui_kit_rune::theme::{Theme, radius, size, sp};
use rune::{ClipboardContent, Cx, El, Tx, col, el, row};

use crate::state::{RuneShellState, ShellAction, ShellLayout};

pub struct ContentFrame<'a> {
    pub layout: ShellLayout,
    pub(super) viewport: (f32, f32),
    pub titlebar_inset: f32,
    pub theme: &'a Theme,
    pub mount_modal: &'a dyn Fn(El),
    pub(super) mount_client_overlay: &'a dyn Fn(El),
    pub(super) mount_search: &'a dyn Fn(El),
    pub(super) client_overlay_viewport: (f32, f32),
}

pub(super) const CLIENT_OVERLAY_BOUNDARY: &str = "client-overlay-boundary";

impl ContentFrame<'_> {
    pub(super) fn with_modal_mount<'a>(
        &'a self,
        mount_modal: &'a dyn Fn(El),
    ) -> ContentFrame<'a> {
        ContentFrame {
            layout: self.layout,
            viewport: self.viewport,
            titlebar_inset: self.titlebar_inset,
            theme: self.theme,
            mount_modal,
            mount_client_overlay: self.mount_client_overlay,
            mount_search: self.mount_search,
            client_overlay_viewport: self.client_overlay_viewport,
        }
    }
}

pub(super) fn render(
    s: &RuneShellState,
    cx: &mut Cx<RuneShellState>,
    contents: impl FnOnce(&RuneShellState, ContentFrame<'_>) -> El,
) -> El {
    let t = Theme::heiko();
    let (width, height) = cx.window_size();
    let effective_width = if s.phone_preview { 390.0 } else { width };
    let layout = ShellLayout::from_width(effective_width);
    cx.foreground(t.text);
    if let Some(prompt) = super::client_consent::prompt(s, cx, &t) {
        super::luau_root::suspend_overlays(s);
        return prompt;
    }

    if let Some(prompt) = super::create_confirmation::prompt(s, cx, &t) {
        super::luau_root::suspend_overlays(s);
        return prompt;
    }
    if let Some(prompt) = super::secret_entry::prompt(s, &t) {
        super::luau_root::suspend_overlays(s);
        return prompt;
    }

    let titlebar_inset = if s.phone_preview {
        0.0
    } else {
        cx.titlebar_inset()
    };

    let modals = std::cell::RefCell::new(Vec::new());
    let mount_modal = |modal| modals.borrow_mut().push(modal);
    let client_overlays = std::cell::RefCell::new(Vec::new());
    let mount_client_overlay =
        |overlay| client_overlays.borrow_mut().push(overlay);
    let client_search = std::cell::RefCell::new(None);
    let mount_search = |view| *client_search.borrow_mut() = Some(view);
    let [safe_top, safe_right, safe_bottom, safe_left] = cx.safe_area();
    let safe_top = safe_top.max(cx.full_screen_top_inset());
    let safe_bottom = safe_bottom.max(cx.keyboard_inset());
    let client_overlay_viewport = if s.phone_preview {
        (390.0, 844.0)
    } else {
        (
            (width - safe_left - safe_right).max(0.0),
            (height - safe_top - safe_bottom).max(0.0),
        )
    };
    let mut base = contents(
        s,
        ContentFrame {
            layout,
            viewport: (width, height),
            titlebar_inset,
            theme: &t,
            mount_modal: &mount_modal,
            mount_client_overlay: &mount_client_overlay,
            mount_search: &mount_search,
            client_overlay_viewport,
        },
    );

    if let Some(controls) = super::desktop_layout::controls(s, &t) {
        base = col()
            .w_full()
            .h_full()
            .child(el().w_full().min_h(0.0).grow(1.0).child(base))
            .child(controls);
    }

    if let Some(controls) = super::phone_client::controls(s, &t) {
        base = col()
            .w_full()
            .h_full()
            .child(el().w_full().min_h(0.0).grow(1.0).child(base))
            .child(controls);
    }
    if let Some(controls) = super::client_consent::controls(s, &t) {
        base = col()
            .w_full()
            .h_full()
            .child(controls)
            .child(el().w_full().min_h(0.0).grow(1.0).child(base));
    }

    if s.packaged_root_recovery {
        use heiko_ui_kit_rune::theme::{Type, text_style};

        base = col()
            .w_full()
            .h_full()
            .child(
                row().w_full().px(sp(3.0)).py(sp(2.0)).fill(t.panel).child(
                    rune::text("The Luau interface could not start. The native interface is active.")
                        .key("packaged-root-recovery")
                        .font(text_style(Type::BODY))
                        .color(t.text),
                ),
            )
            .child(el().w_full().min_h(0.0).grow(1.0).child(base));
    }

    if layout.is_phone()
        && let Some(entry) = crate::pending_changes::entry(s, &t)
    {
        base = col()
            .w_full()
            .h_full()
            .child(el().w_full().min_h(0.0).grow(1.0).child(base))
            .child(
                row()
                    .w_full()
                    .justify_end()
                    .px(sp(2.0))
                    .py(sp(1.0))
                    .child(entry),
            );
    }

    let base = el()
        .key(CLIENT_OVERLAY_BOUNDARY)
        .w_full()
        .h_full()
        .child(base)
        .children(client_overlays.into_inner());
    if s.phone_preview {
        let mut phone_frame = el()
            .key("phone-preview-frame")
            .w(390.0)
            .h(844.0)
            .radius(radius::LARGE)
            .border(size::LINE, t.border_strong)
            .fill(t.bg)
            .child(base)
            .children(modals.into_inner());
        if s.overlay.is_search()
            && let Some(search) = client_search.into_inner()
        {
            phone_frame = phone_frame.child(search);
        }
        let root = col()
            .key("shell-root")
            .w_full()
            .h_full()
            .center()
            .fill(t.panel)
            .on_paste_content(paste)
            .child(phone_frame);
        return escape(s, root);
    }

    let mut root = el()
        .key("shell-root")
        .w_full()
        .h_full()
        .pt(safe_top)
        .pr(safe_right)
        .pb(safe_bottom)
        .pl(safe_left)
        .fill(t.panel)
        .on_paste_content(paste)
        .child(base)
        .children(modals.into_inner());

    if s.overlay.is_search()
        && let Some(search) = client_search.into_inner()
    {
        root = root.child(search);
    }

    escape(s, root)
}

fn escape(state: &RuneShellState, root: El) -> El {
    if super::shortcuts::has_overlay(state) {
        root.on_escape(|state: &mut RuneShellState, _| {
            state.apply(ShellAction::DismissTopOverlay);
        })
    } else {
        root
    }
}

fn paste(state: &mut RuneShellState, content: &ClipboardContent, _tx: &mut Tx) {
    if state.has_active_composer() {
        state.attach_clipboard_content(content);
    }
}

#[cfg(test)]
mod tests {
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_state::{
        route::Route,
        setup::SetupStep,
        update::HostUpdate,
        view::RunView,
        workspace::headless::HeadlessWorkspace,
    };
    use rune::{ElementInfo, Env, Runtime};

    use super::*;
    use crate::{RuneScreenRunner, state::ShellRoute};

    const WIDTHS: [f32; 7] =
        [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0];

    fn element(elements: &[ElementInfo], name: &str) -> Vec<[f32; 4]> {
        elements
            .iter()
            .filter(|el| el.key.as_deref() == Some(name) && !el.exiting)
            .map(|el| el.rect)
            .collect()
    }

    fn fixture(s: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
        render(s, cx, |_, frame| {
            (frame.mount_modal)(el().key("sample-first-modal").w(24.0).h(24.0));
            (frame.mount_modal)(el().key("sample-last-modal").w(24.0).h(24.0));
            el().key("sample-content").w_full().h_full()
        })
    }

    #[test]
    fn client_native_frame_applies_insets_and_modals_once() {
        for width in WIDTHS {
            for preview in [false, true] {
                let height = 900.0;
                let mut state = RuneShellState::new(width);
                state.phone_preview = preview;
                state.reconcile_secret_entry();
                let mut runtime = Runtime::new(
                    state,
                    fixture,
                    (width, height),
                    Env::new(true, 1.0),
                );
                runtime.set_safe_area([12.0, 18.0, 14.0, 7.0]);
                runtime.set_keyboard_inset(29.0);
                runtime.set_full_screen_top_inset(16.0);
                runtime.frame(0.0);
                runtime.settle_all();
                runtime.frame(1.0 / 60.0);
                let elements = runtime.elements();
                assert_eq!(
                    element(&elements, "shell-root"),
                    [[0.0, 0.0, width, height]]
                );
                let content = element(&elements, "sample-content");
                if preview {
                    assert_eq!(
                        element(&elements, "phone-preview-frame"),
                        [[
                            (width - 390.0) / 2.0,
                            (height - 844.0) / 2.0,
                            390.0,
                            844.0
                        ]]
                    );
                    assert_eq!(content.len(), 1);
                    assert!(content[0][2] >= 388.0);
                } else {
                    assert!(
                        element(&elements, "phone-preview-frame").is_empty()
                    );
                    assert_eq!(
                        content,
                        [[7.0, 16.0, width - 25.0, height - 45.0]]
                    );
                }
                let modal_order: Vec<_> = elements
                    .iter()
                    .filter_map(|el| el.key.as_deref())
                    .filter(|key| {
                        key.starts_with("sample-") && key.ends_with("-modal")
                    })
                    .collect();
                assert_eq!(
                    modal_order,
                    ["sample-first-modal", "sample-last-modal"]
                );
            }
        }
    }

    fn install_default_root(state: &mut RuneShellState) {
        let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../client/default/src");
        let mut modules = std::collections::BTreeMap::new();
        for entry in std::fs::read_dir(&src_dir).expect("read default root src")
        {
            let path = entry.expect("dir entry").path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("luau") {
                let name = path
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .expect("module stem")
                    .to_owned();
                let source = std::fs::read_to_string(&path)
                    .expect("read default module");
                modules.insert(name, source);
            }
        }
        let root = heiko_ui_client_luau::root::Root::load(
            heiko_ui_client_luau::Program::v1(
                heiko_ui_client::PackageId::new("heiko-default-root"),
                modules,
            ),
            "client".into(),
        )
        .unwrap();
        state.install_local_root(root).unwrap();
    }

    #[test]
    fn client_native_frame_keeps_route_controls_and_paste_routing() {
        let run = heiko_agent::tool::RunId("layout-run".into());
        for width in WIDTHS {
            let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([7; 16]));
            let _ = ws.apply(
                &HostUpdate::Run(Box::new(RunView::new(
                    run.clone(),
                    "Frame test",
                    "coder",
                    "model",
                ))),
                0,
            );
            let mut runner = RuneScreenRunner::new(
                RuneShellState::from_workspace(ws, width),
                (width, 900.0),
            );
            for route in [
                Route::inbox(),
                Route::Run(run.clone()),
                Route::Setup(SetupStep::Welcome),
            ] {
                let state = runner.state_mut();
                state.navigate_workspace(route.clone());
                state.take_workspace_events();
                runner.invalidate();
                runner.settle();
                assert_eq!(
                    runner.state().with_workspace(|ws| ws.route().clone()),
                    route
                );
                let elements = runner.elements();
                assert_eq!(element(&elements, "shell-root").len(), 1);
                let key = match route {
                    Route::Setup(_) => "setup-root",
                    _ => "recovery-shell",
                };
                assert_eq!(element(&elements, key).len(), 1, "{width} {key}");
                assert!(runner.state_mut().take_workspace_events().is_empty());
            }
        }
        for (width, preview) in [(390.0, false), (1440.0, true)] {
            let mut runner = RuneScreenRunner::sample((width, 900.0));
            install_default_root(runner.state_mut());
            runner.state_mut().phone_preview = preview;
            runner.resize(width, 900.0);
            let image = rune::clipboard::ClipboardImage::from_rgba(
                1,
                1,
                &[0, 0, 0, 255],
            )
            .unwrap();
            let content =
                || ClipboardContent::new("").with_image(image.clone());
            let click_button = |runner: &mut RuneScreenRunner, label: &str| {
                let key = runner
                    .elements()
                    .into_iter()
                    .find(|el| {
                        !el.exiting
                            && el.role == "button"
                            && el.label.as_deref() == Some(label)
                    })
                    .and_then(|el| el.key)
                    .unwrap_or_else(|| {
                        panic!("{width} missing button {label:?}")
                    });
                runner.click(&key).unwrap();
            };
            for (open_label, close_label, overlay) in [
                ("More", "Close menu", "client-overlay-phone-drawer"),
                ("Details", "Close", "client-overlay-inspector-drawer"),
            ] {
                runner.open(ShellRoute::Run("run-1".to_owned()));
                click_button(&mut runner, open_label);
                assert_eq!(
                    element(&runner.elements(), overlay).len(),
                    1,
                    "{width} {overlay}"
                );
                click_button(&mut runner, close_label);
            }
            runner.open(ShellRoute::Run("run-1".to_owned()));
            runner.state_mut().apply(ShellAction::OpenSearch);
            runner.invalidate();
            runner.settle();
            assert_eq!(
                element(&runner.elements(), "search-palette").len(),
                1,
                "{width} search-palette"
            );
            runner.state_mut().apply(ShellAction::DismissTopOverlay);
            runner.open(ShellRoute::History);
            runner.paste_content(content());
            assert_eq!(runner.state().active_composer_image_count(), 0);
            assert!(runner.state().composer_images.is_empty());
            runner.open(ShellRoute::NewRun);
            runner.paste_content(content());
            assert_eq!(runner.state().active_composer_image_count(), 1);
            assert!(runner.state().composer_images.is_empty());
        }
    }
}

#[cfg(test)]
mod body_tests {
    use heiko_agent::tool::RunId;
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
    };
    use heiko_ui_plugin::{
        Manifest,
        Page,
        UiPlugin,
        ViewCx,
        tree::{ButtonSize, Kind, Node},
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        setup::SetupStep,
        update::HostUpdate,
        view::RunView,
        workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
    };
    use rune::{Ime, Key, KeyEvent, Mods};
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        RuneScreenRunner,
        shell::root::{Catalog as Roots, Choice},
    };

    fn root(id: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(id),
            contribution: ContributionId::new("root"),
        }
    }

    fn register_layout(
        roots: &mut Roots,
        id: ClientContribution,
        bottom: bool,
    ) {
        let order = if bottom { "{body, nav}" } else { "{nav, body}" };
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{
    id = "root",
    render = function(_, nav, body)
        local nav = ui.button("Open run", nav.run("r-71"), "alternate-nav")
        return ui.stack({order})
    end,
}}
"#
        );
        roots
            .register_luau(
                id,
                1,
                [("client".into(), source)].into(),
                "client".into(),
            )
            .unwrap();
    }

    fn navigation_element(rects: &[rune::ElementInfo]) -> &rune::ElementInfo {
        rects
            .iter()
            .find(|element| {
                !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some("Open run")
            })
            .expect("the alternate navigation is actually rendered")
    }

    fn navigation(rects: &[rune::ElementInfo]) -> [f32; 4] {
        navigation_element(rects).rect
    }

    struct BodyPlugin;

    impl UiPlugin for BodyPlugin {
        type State = ();
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "body-fixture"
        }

        fn declaration(&self) -> heiko_ui_plugin::Declaration {
            heiko_ui_plugin::Declaration::default()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().page(Page::new("body", |view| {
                if view.ui_value("open").is_some() {
                    Node::Modal {
                        title: "Body dialog".to_owned(),
                        children: vec![Node::button(
                            "Confirm body action",
                            Kind::Plain,
                            ButtonSize::Large,
                            "confirm",
                            json!({"item": "a"}),
                        )],
                        dismiss: None,
                    }
                } else {
                    Node::button(
                        "Open body dialog",
                        Kind::Plain,
                        ButtonSize::Large,
                        "open",
                        Value::Null,
                    )
                }
            }))
        }

        fn on_action(
            &self,
            action: &str,
            args: &Value,
            view: &mut ViewCx<'_, Self>,
        ) {
            if action == "open" {
                view.handle.set_local_ui("open", Some(Value::Bool(true)));
            } else {
                view.handle.set_local_ui("open", None);
                view.handle.act(json!({"action": action, "args": args, "origin": view.params}));
            }
        }
    }

    #[test]
    fn client_legacy_body_preserves_plugin_subtree_and_modal_owner() {
        heiko_ui_state::plugins::install_if_unset(|| {
            heiko_ui_plugin::Registry::new().with(BodyPlugin)
        });
        let mut state = RuneShellState::new_workspace(1440.0);
        state.navigate_workspace(Route::Plugin {
            plugin: "body-fixture".to_owned(),
            page: "body".to_owned(),
            params: [("source".to_owned(), "fixture".to_owned())].into(),
        });
        state.take_workspace_events();
        let mut roots = Roots::default();
        register_layout(&mut roots, root("above"), false);
        register_layout(&mut roots, root("below"), true);
        let mut runner = RuneScreenRunner::with_root(
            state,
            (1440.0, 900.0),
            &roots,
            &Choice::Installed(root("above")),
        )
        .unwrap();
        let control = |runner: &RuneScreenRunner, label: &str| {
            let controls: Vec<_> = runner
                .elements()
                .into_iter()
                .filter(|element| {
                    !element.exiting
                        && element.role == "button"
                        && element.label.as_deref() == Some(label)
                })
                .collect();
            assert_eq!(controls.len(), 1, "{label}");
            controls[0].key.clone().unwrap()
        };
        runner.click(&control(&runner, "Open body dialog")).unwrap();
        runner
            .choose_root(&roots, &Choice::Installed(root("below")))
            .unwrap();
        let dialogs: Vec<_> = runner
            .elements()
            .into_iter()
            .filter(|element| {
                element.role == "dialog"
                    && element.label.as_deref() == Some("Body dialog")
                    && !element.exiting
            })
            .collect();
        assert_eq!(dialogs.len(), 1);
        assert!(!dialogs[0].path.contains("legacy-root-body"));
        runner
            .click(&control(&runner, "Confirm body action"))
            .unwrap();
        let pending = runner.state_mut().take_workspace_events();
        assert!(
            matches!(pending.as_slice(), [WorkspaceEvent::PluginAct { plugin, action, .. }]
            if plugin == "body-fixture" && action == &json!({"action": "confirm", "args": {"item": "a"}, "origin": {"source": "fixture"}}))
        );
    }

    fn register_composer_layout(
        roots: &mut Roots,
        id: ClientContribution,
        bottom: bool,
    ) {
        let order = if bottom {
            "{composer, nav}"
        } else {
            "{nav, composer}"
        };
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{
    id = "root",
    render = function(_, nav, _, children)
        local nav = ui.button("Open run", nav.run("r-71"), "alternate-nav")
        local composer = children.composer or ui.stack({{}})
        return ui.stack({order})
    end,
}}
"#
        );
        roots
            .register_luau(
                id,
                1,
                [("client".into(), source)].into(),
                "client".into(),
            )
            .unwrap();
    }

    #[test]
    fn client_legacy_body_keeps_editor_and_ime_active_across_layout_changes() {
        let mut workspace =
            HeadlessWorkspace::new(ReplicaId::from_bytes([5; 16]));
        workspace.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![Project::new("work", "Work", [])],
                ..Default::default()
            })),
            0,
        );
        workspace.apply(
            &HostUpdate::Run(Box::new(
                RunView::new(RunId("r-71".into()), "Run", "coder", "model")
                    .in_project("work", "work"),
            )),
            0,
        );
        workspace.navigate(Route::inbox());
        let mut roots = Roots::default();
        let above = root("above");
        let below = root("below");
        register_composer_layout(&mut roots, above.clone(), false);
        register_composer_layout(&mut roots, below.clone(), true);
        let mut runner = RuneScreenRunner::with_root(
            RuneShellState::from_workspace(workspace, 1440.0),
            (1440.0, 900.0),
            &roots,
            &Choice::Installed(above),
        )
        .unwrap();
        let elements = runner.elements();
        let nav = navigation_element(&elements);
        let top = nav.rect;
        let nav_key = nav.key.clone().unwrap();
        runner.click(&nav_key).unwrap();
        let route = Route::Run(RunId("r-71".into()));
        assert_eq!(
            runner
                .state()
                .with_workspace(|workspace| workspace.route().clone()),
            route
        );
        runner.click("composer-input").unwrap();
        for letter in ["a", "b"] {
            runner.send_key(KeyEvent {
                key: Key::Text(letter.to_owned()),
                mods: Mods::default(),
            });
        }
        runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        assert!(runner.state().composer.is_composing());
        let _ = runner.state_mut().take_workspace_events();
        runner
            .choose_root(&roots, &Choice::Installed(below.clone()))
            .unwrap();
        assert_ne!(navigation(&runner.elements()), top);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(runner.state().composer.is_composing());
        assert_eq!(runner.state().composer_text(), "ab");
        assert!(
            runner
                .elements()
                .iter()
                .any(|element| element.key.as_deref()
                    == Some("composer-input")
                    && element.focused)
        );
        runner.ime(Ime::Commit("日本".into()));
        assert_eq!(runner.state().composer_text(), "ab日本");
        assert_eq!(
            runner
                .state()
                .with_workspace(|workspace| workspace.route().clone()),
            route
        );
        runner.resize(390.0, 844.0);
        assert_eq!(runner.state().composer_text(), "ab日本");
        runner.state_mut().apply(ShellAction::GoBack);
        assert_eq!(
            runner
                .state()
                .with_workspace(|workspace| workspace.route().clone()),
            Route::inbox()
        );

        runner
            .state_mut()
            .navigate_workspace(Route::Setup(SetupStep::Welcome));
        runner.invalidate();
        runner.settle();
        assert_eq!(runner.root(), Choice::Installed(below.clone()));
        let _ = navigation(&runner.elements());
        runner.state_mut().navigate_workspace(Route::inbox());
        runner.invalidate();
        runner.settle();
        assert_eq!(runner.root(), Choice::Installed(below));
        let _ = navigation(&runner.elements());
    }
}
