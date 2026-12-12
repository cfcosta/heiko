//! Native window framing and interaction around the selected content.

use heiko_ui_kit_rune::theme::{Theme, radius, size};
use rune::{ClipboardContent, Cx, El, Tx, col, el};

use super::{
    inspector_drawer_overlay,
    phone_drawer_overlay,
    search_palette_overlay,
};
use crate::state::{RuneShellState, ShellAction, ShellLayout};

pub struct ContentFrame<'a> {
    pub layout: ShellLayout,
    pub titlebar_inset: f32,
    pub theme: &'a Theme,
    pub mount_modal: &'a dyn Fn(El),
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

    let titlebar_inset = if s.phone_preview {
        0.0
    } else {
        cx.titlebar_inset()
    };

    let modals = std::cell::RefCell::new(Vec::new());
    let mount_modal = |modal| modals.borrow_mut().push(modal);
    let base = contents(
        s,
        ContentFrame {
            layout,
            titlebar_inset,
            theme: &t,
            mount_modal: &mount_modal,
        },
    );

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
        if s.overlay.is_phone_drawer() {
            phone_frame =
                phone_frame.child(phone_drawer_overlay(s, 390.0, 844.0, &t));
        }
        if s.overlay.is_inspector() {
            phone_frame = phone_frame
                .child(inspector_drawer_overlay(s, 390.0, 844.0, layout, &t));
        }
        if s.overlay.is_search() {
            phone_frame = phone_frame
                .child(search_palette_overlay(s, 390.0, 844.0, layout, &t));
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

    let [safe_top, safe_right, safe_bottom, safe_left] = cx.safe_area();
    let safe_top = safe_top.max(cx.full_screen_top_inset());
    let safe_bottom = safe_bottom.max(cx.keyboard_inset());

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

    if layout.is_phone() && s.overlay.is_phone_drawer() {
        root = root.child(phone_drawer_overlay(s, width, height, &t));
    }

    if !layout.allows_inspector() && s.overlay.is_inspector() {
        root =
            root.child(inspector_drawer_overlay(s, width, height, layout, &t));
    }

    if s.overlay.is_search() {
        root = root.child(search_palette_overlay(s, width, height, layout, &t));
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
                    Route::Run(_) => "run-transcript-scroll",
                    _ if ShellLayout::from_width(width).is_phone() => {
                        "phone-header"
                    }
                    _ => "shell-sidebar",
                };
                assert_eq!(element(&elements, key).len(), 1, "{width} {key}");
                assert!(runner.state_mut().take_workspace_events().is_empty());
            }
        }
        for (width, preview) in [(390.0, false), (1440.0, true)] {
            let mut runner = RuneScreenRunner::sample((width, 900.0));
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
            for (action, overlay) in [
                (ShellAction::TogglePhoneDrawer, "phone-drawer"),
                (ShellAction::ToggleInspector, "inspector-drawer"),
                (ShellAction::OpenSearch, "search-palette"),
            ] {
                runner.open(ShellRoute::Run("run-1".to_owned()));
                runner.state_mut().apply(action);
                runner.invalidate();
                runner.settle();
                assert_eq!(
                    element(&runner.elements(), overlay).len(),
                    1,
                    "{width} {overlay}"
                );
                runner.state_mut().apply(ShellAction::DismissTopOverlay);
            }
            runner.open(ShellRoute::History);
            runner.paste_content(content());
            assert!(runner.state().composer_images.is_empty());
            runner.open(ShellRoute::NewRun);
            runner.paste_content(content());
            assert_eq!(runner.state().composer_images.len(), 1);
        }
    }
}
