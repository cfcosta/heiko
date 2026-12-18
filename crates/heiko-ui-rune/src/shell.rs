//! Responsive Rune application shell matching Heiko's flat-printed ADR 0075
//! design language.

use heiko_ui_kit_rune::{
    assets::{Icon, icon},
    pieces::{self, BtnKind, BtnSize, SquareLook},
    theme::{IconSize, Theme, Type, radius, size, sp, text_style},
};
use heiko_ui_state::route::Route;
use rune::{Cursor, Cx, El, Key, KeyEvent, Tx, col, row, text, tok};

use crate::{
    plugins::plugin_setup_meta,
    state::{RuneShellState, ShellAction, ShellLayout},
};

pub(crate) mod agent_form;
pub use agent_form::{
    Connection as AgentFormConnection,
    Submission as AgentFormSubmission,
};
pub(crate) mod create_confirmation;
pub use create_confirmation::{Decision as EffectDecision, EffectWindow};
pub(crate) mod client_fields;
mod frame;
pub(crate) mod luau_root;
pub(crate) use luau_root::{
    ui_dispatch::issues::finish_issue_triage,
    ui_state::{
        setup_helpers as repository_folder,
        setup_helpers::RepositoryOperations,
    },
};
mod mcp_summary;
pub mod navigation;
pub mod packaged_root;
mod phone_client;
#[cfg(test)]
mod point_inventory_tests;
pub(crate) mod project_picker;
pub mod root;
mod search;
pub(crate) mod secret_entry;
mod shortcuts;
pub use frame::ContentFrame;
pub(crate) use luau_root::{
    accepts_scoped_plugin_fetch,
    accepts_setup_reply,
    is_setup_input,
    reconcile_account_slices,
};
pub use secret_entry::Submission as SecretEntrySubmission;

/// Top-level Rune view function for Heiko's shell.
pub fn view(s: &RuneShellState, cx: &mut Cx<RuneShellState>) -> El {
    frame::render(s, cx, |state, frame| match &state.window_root {
        root::ActiveRoot::Installed { render, .. } => render(state, frame),
        root::ActiveRoot::Bundled => {
            luau_root::suspend_overlays(state);
            recovery_shell(state, frame)
        }
    })
}

/// Minimal crash-recovery banner rendered when `ActiveRoot::Bundled` is active
/// (either because a Luau client root failed to load or recovery mode was chosen).
fn recovery_shell(s: &RuneShellState, frame: ContentFrame<'_>) -> El {
    let t = frame.theme;
    let btn_size = if frame.layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    };

    let mut card = col()
        .w_full()
        .max_w(520.0)
        .min_w(0.0)
        .padding(sp(4.0))
        .gap(sp(2.5))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border);

    if s.packaged_root_recovery {
        card = card.child(
            text("The Luau interface could not start.")
                .key("packaged-root-recovery")
                .font(text_style(Type::SECTION))
                .color(t.bright)
                .wrap(),
        );
        if let Some(reason) = &s.packaged_root_recovery_reason {
            card = card.child(
                text(reason.clone())
                    .key("recovery-error-reason")
                    .font(text_style(Type::BODY))
                    .color(t.red)
                    .wrap_anywhere(),
            );
        }
    } else {
        card = card
            .child(
                text("Recovery mode")
                    .key("recovery-status")
                    .font(text_style(Type::SECTION))
                    .color(t.bright)
                    .wrap(),
            )
            .child(
                text("No Luau client root is loaded.")
                    .font(text_style(Type::BODY))
                    .color(t.text_soft)
                    .wrap(),
            );
    }

    let actions = row().w_full().min_w(0.0).gap(sp(2.0)).flex_wrap().child(
        pieces::btn("Reload client", BtnKind::Primary, btn_size, t)
            .key("recovery-retry-client")
            .on_press(|state: &mut RuneShellState| {
                let _ = packaged_root::activate(state);
            }),
    );

    col()
        .key("recovery-shell")
        .w_full()
        .h_full()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.bg)
        .padding(sp(4.0))
        .child(card.child(actions))
}

/// Native Rune dispatch offers the focused control the key before this hook.
pub fn handle_key(s: &mut RuneShellState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    if s.secret_entry_active() {
        if ev.key == Key::Escape {
            s.cancel_secret_entry();
            tx.instant();
            return true;
        }
        return false;
    }
    if s.effect_confirmations.is_active() {
        return false;
    }
    shortcuts::activate_client(s, ev, tx) || shortcuts::handle(s, ev)
}

/// Delivers phone Back to the top layer before changing the route history.
pub(crate) fn phone_back(s: &mut RuneShellState) -> bool {
    if !s.phone_preview && !ShellLayout::from_width(s.window_size.0).is_phone()
    {
        return false;
    }
    if s.effect_confirmations.is_active() {
        return true;
    }
    if s.secret_entry_active() {
        s.cancel_secret_entry();
        return true;
    }
    if s.overlay != crate::ShellOverlay::None {
        s.apply(ShellAction::DismissTopOverlay);
        return true;
    }
    luau_root::dismiss_phone_back(s)
}

fn format_plugin_route_title(plugin: &str, page: &str) -> String {
    let raw = if matches!(page, "" | "index" | "home" | "main") {
        plugin.strip_prefix("heiko-").unwrap_or(plugin)
    } else {
        page
    };
    let mut chars = raw.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out.replace(['-', '_'], " ")
        }
        None => plugin.to_owned(),
    }
}

fn active_route_title(s: &RuneShellState) -> String {
    s.with_workspace(|ws| match ws.route() {
        Route::Run(id) => ws
            .synced
            .runs
            .iter()
            .find(|r| &r.id == id)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| id.0.to_string()),
        Route::Issues { .. } => "Issues".to_owned(),
        Route::Issue { issue } => format!("Issues / {issue}"),
        Route::PullRequest(_) => "Review & ship".to_owned(),
        Route::Compare { .. } => "Compare forks".to_owned(),
        Route::Plugin { plugin, page, .. } => {
            format_plugin_route_title(plugin, page)
        }
        other => {
            let title = other.title();
            if title.is_empty() {
                s.route.title().to_owned()
            } else {
                title.to_owned()
            }
        }
    })
}

fn project_initials(name: &str, used_first_letters: &[char]) -> String {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return "P".to_owned();
    };
    let upper = first.to_ascii_uppercase();
    if used_first_letters.contains(&upper)
        && let Some(second) = chars.next()
    {
        return format!("{upper}{}", second.to_ascii_lowercase());
    }
    upper.to_string()
}

fn sidebar_brand(titlebar_inset: f32, t: &Theme) -> El {
    // When macOS traffic lights sit over the top-left of the sidebar, align the
    // brand on the same 44pt draggable band to their right.
    if titlebar_inset > 0.0 {
        row()
            .w_full()
            .h(size::TOP_BAR)
            .center_y()
            .justify_start()
            .pl((titlebar_inset - sp(3.0)).max(0.0) + sp(3.0))
            .window_drag()
            .child(
                row()
                    .center_y()
                    .gap(sp(2.25))
                    .child(pieces::brand_mark(t))
                    .child(
                        text("heiko")
                            .font(text_style(Type::BRAND))
                            .color(t.text),
                    ),
            )
    } else {
        row()
            .w_full()
            .justify_start()
            .child(pieces::brand(t))
            .window_drag()
    }
}

fn project_selector(s: &RuneShellState, key_prefix: &str, t: &Theme) -> El {
    let projects: Vec<(String, String)> = s.with_workspace(|ws| {
        ws.synced
            .catalog
            .listed_projects()
            .map(|p| (p.id.0.clone(), p.name.clone()))
            .collect()
    });
    let current_project = s
        .selected_project
        .as_deref()
        .and_then(|id| projects.iter().find(|(pid, _)| pid == id))
        .or_else(|| projects.first());

    let mut used_letters: Vec<char> = Vec::new();
    let mut project_row = row()
        .w_full()
        .min_w(0.0)
        .center_y()
        .gap(sp(1.5))
        .h(size::ROW)
        .px(sp(2.5))
        .mb(sp(1.5));

    if let Some((cur_id_ref, cur_name)) = current_project {
        let cur_initials = project_initials(cur_name, &used_letters);
        if let Some(ch) = cur_name.chars().next() {
            used_letters.push(ch.to_ascii_uppercase());
        }
        let cur_id = cur_id_ref.clone();
        project_row = project_row.child(
            row()
                .key(format!("{key_prefix}project-{cur_id_ref}"))
                .role("button")
                .label(cur_name.clone())
                .focusable(true)
                .grow(1.0)
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .cursor(Cursor::Pointer)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectProject(cur_id.clone()));
                })
                .child(pieces::project_square(
                    cur_initials,
                    SquareLook::Current,
                    t,
                ))
                .child(
                    text(cur_name)
                        .font(text_style(Type::CONTROL))
                        .color(t.text)
                        .truncate()
                        .grow(1.0)
                        .min_w(0.0),
                ),
        );
    }

    for (proj_id_ref, proj_name) in &projects {
        if current_project.is_some_and(|(c_id, _)| c_id == proj_id_ref) {
            continue;
        }
        let initials = project_initials(proj_name, &used_letters);
        if let Some(ch) = proj_name.chars().next() {
            used_letters.push(ch.to_ascii_uppercase());
        }
        let proj_id = proj_id_ref.clone();
        project_row = project_row.child(
            pieces::project_square(initials, SquareLook::Dim, t)
                .key(format!("{key_prefix}project-{proj_id_ref}"))
                .role("button")
                .label(proj_name.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .hover_fill(t.border_strong)
                .motion(tok::motion::SNAPPY)
                .on_press(move |state: &mut RuneShellState| {
                    state.apply(ShellAction::SelectProject(proj_id.clone()));
                }),
        );
    }

    // Trailing `+` square button on the project switcher row.
    project_row.child(
        row()
            .key(format!("{key_prefix}btn-add-project"))
            .role("button")
            .label("Add project")
            .focusable(true)
            .center()
            .size(size::SQUARE, size::SQUARE)
            .radius(radius::TAG)
            .fill(t.raised)
            .hover_fill(t.border_strong)
            .cursor(Cursor::Pointer)
            .motion(tok::motion::SNAPPY)
            .on_press(|state: &mut RuneShellState| {
                let meta = plugin_setup_meta(state);
                state.update_workspace(|ws| {
                    let events = ws.new_project(&meta);
                    ((), events)
                });
            })
            .child(icon(Icon::Plus, IconSize::SMALL, t.text_soft)),
    )
}

#[cfg(test)]
mod sidebar_parity_tests {
    use crate::RuneScreenRunner;

    fn install_default_root(state: &mut crate::RuneShellState) {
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
    fn desktop_sidebar_brand_density_and_footer_match_gpui_parity() {
        let mut runner = RuneScreenRunner::sample((1440.0, 900.0));
        install_default_root(runner.state_mut());
        runner.resize(1440.0, 900.0);
        let elements = runner.elements();

        let rail = elements
            .iter()
            .find(|el| {
                !el.exiting && el.key.as_deref() == Some("client-split-rail")
            })
            .expect("desktop sidebar rail");
        let rail_left = rail.rect[0];
        let rail_width = rail.rect[2];

        let brand = elements
            .iter()
            .find(|el| !el.exiting && el.text.as_deref() == Some("heiko"))
            .expect("sidebar brand text");
        assert!(
            brand.rect[0] - rail_left < 60.0,
            "brand text should be left-aligned in rail, got x={} (rail_left={rail_left}, rail_width={rail_width})",
            brand.rect[0]
        );

        let button_rect = |label: &str| {
            elements
                .iter()
                .find(|el| {
                    !el.exiting
                        && el.role == "button"
                        && el.label.as_deref() == Some(label)
                })
                .map(|el| el.rect)
                .unwrap_or_else(|| panic!("missing sidebar button {label:?}"))
        };

        let new_run = button_rect("New run");
        let search = button_rect("Search");
        let row_step = search[1] - new_run[1];
        assert!(
            (row_step - 28.0).abs() < 1.0,
            "desktop sidebar row height should be 28pt, got {row_step}"
        );

        let plugins = button_rect("Plugins");
        assert!(
            plugins[1] > 600.0,
            "footer rows should sit at bottom of sidebar, got y={}",
            plugins[1]
        );
        assert!(
            plugins[2] > rail_width * 0.75,
            "footer row button should be full-width, got w={} in rail_width={rail_width}",
            plugins[2]
        );
        assert!(
            (plugins[0] - new_run[0]).abs() < 1.0,
            "footer row should align with nav rows, plugins.x={} vs new_run.x={}",
            plugins[0],
            new_run[0]
        );
        let overflows = runner.overflow_boxes();
        assert!(
            overflows.is_empty(),
            "desktop sidebar must not overflow: {overflows:?}"
        );
    }
}
