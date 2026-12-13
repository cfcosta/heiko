//! Search result discovery and the native search handlers.

use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    sync::{Arc, LazyLock, Mutex},
};

use heiko_ui_client::{
    binding::MountId,
    search::{self, Binding, View},
};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces,
    theme::{IconSize, Theme, Type, radius, size, sp, text_style},
};
use heiko_ui_plugin::points::{self, AtApp, AtProject};
use heiko_ui_state::route::{IssuesView, Route};
use rune::{
    Cursor,
    El,
    Key,
    KeyEvent,
    ScrollSpec,
    Transition,
    Tx,
    col,
    edit_access,
    el,
    hairline,
    row,
    text,
    text_input,
    tok,
};

use super::{client_page, luau_root::Live};
use crate::{
    plugins::{contributions_by, link_to_route},
    screens::run_state,
    state::{RuneShellState, ShellAction, ShellLayout, ShellRoute},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SearchTarget {
    Shell(ShellRoute),
    Workspace(Route),
    ClientPage(client_page::PageEntry),
    Project(String),
    Repository(heiko_ui_plugin::RepoId),
}

impl SearchTarget {
    pub(super) fn activate(self, state: &mut RuneShellState, tx: &mut Tx) {
        match self {
            Self::Shell(route) => state.apply(ShellAction::Navigate(route)),
            Self::Workspace(route) => state.navigate_workspace(route),
            Self::ClientPage(entry) => {
                let _ = state.open_listed_client_page(entry);
            }
            Self::Project(id) => {
                state.apply(ShellAction::SelectProject(id));
                state.apply(ShellAction::CloseSearch);
            }
            Self::Repository(id) => {
                let already_open = state
                    .with_workspace(|ws| ws.route() == &Route::Repositories);
                state.apply(ShellAction::Navigate(ShellRoute::Repositories));
                state.repo_row_menu = state
                    .repositories
                    .iter()
                    .any(|repo| repo.id == id)
                    .then(|| id.clone());
                let was_picking = state.repository_operations.close_picker();
                if let Some(index) =
                    state.repositories.iter().position(|entry| entry.id == id)
                {
                    if !already_open || was_picking {
                        state.repository_focus = Some(id.clone());
                    }
                    tx.scroll_to_instant(
                        super::luau_root::repository_rows::SCROLLER,
                        0.0,
                        index as f32
                            * super::luau_root::repository_rows::ROW_HEIGHT,
                    );
                    tx.scroll_into_view_in(
                        "repositories-scroll",
                        format!("repo-card-{}", id.0),
                    );
                }
            }
        }
    }
}

#[derive(PartialEq, Eq)]
pub(super) struct Snapshot {
    pub view: View,
    query: String,
    targets: BTreeMap<String, SearchTarget>,
}

impl Snapshot {
    pub(super) fn capture(
        state: &RuneShellState,
        layout: ShellLayout,
    ) -> Option<Self> {
        if !state.overlay.is_search() {
            return None;
        }
        static IDS: LazyLock<RandomState> = LazyLock::new(RandomState::new);
        let mut targets = BTreeMap::new();
        let rows = find(state, layout, search::MAX_RESULTS)
            .into_iter()
            .filter_map(|entry| {
                let identity = match &entry.target {
                    SearchTarget::Workspace(route) => {
                        format!(
                            "{:?}",
                            heiko_ui_client::route::Route::from(route)
                        )
                    }
                    SearchTarget::ClientPage(page) => {
                        format!("{:?}/{:?}", page.address, page.mount)
                    }
                    target => format!("{target:?}"),
                };
                let id = format!("{:016x}", IDS.hash_one(identity));
                if targets.contains_key(&id) {
                    return None;
                }
                targets.insert(id.clone(), entry.target);
                Some(search::Row {
                    id,
                    label: display(&entry.label),
                    detail: display(&entry.meta),
                })
            })
            .collect();
        Some(Self {
            view: View {
                revision: state.search_revision.to_string(),
                query: display(state.search_input.text.trim()),
                selected: None,
                rows,
            },
            query: state.search_input.text.clone(),
            targets,
        })
    }

    pub(super) fn resolve(
        &self,
        binding: &Binding,
        latest: &Self,
    ) -> Option<Option<SearchTarget>> {
        if self.view.revision != binding.revision
            || latest.view.revision != binding.revision
            || self.query != latest.query
        {
            return None;
        }
        match &binding.action {
            search::Action::Close => Some(None),
            search::Action::Open { row } => {
                let target = self.targets.get(row)?;
                (latest.targets.get(row) == Some(target))
                    .then(|| Some(target.clone()))
            }
        }
    }
}

fn display(value: &str) -> String {
    let mut text = String::new();
    for ch in value.chars().filter(|ch| !ch.is_control()) {
        if text.len() + ch.len_utf8() > 200 {
            break;
        }
        text.push(ch);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_search_rejects_results_from_an_earlier_query() {
        let mut state = RuneShellState::sample();
        state.apply(ShellAction::OpenSearch);
        state.search_input.text = "History".into();
        let shown = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        let id = shown
            .view
            .rows
            .iter()
            .find(|row| row.label == "History")
            .unwrap()
            .id
            .clone();
        let binding = shown
            .view
            .bind(search::Action::Open { row: id.clone() })
            .unwrap();
        assert_eq!(
            shown.resolve(&binding, &shown),
            Some(Some(SearchTarget::Shell(ShellRoute::History)))
        );

        state.search_input.text = "history".into();
        state.search_revision += 1;
        let newer = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        assert!(newer.view.contains(&id));
        assert_eq!(shown.resolve(&binding, &newer), None);
    }
}

pub(super) fn input(
    state: &RuneShellState,
    live: &Arc<Mutex<Live>>,
    mount: MountId,
    label: &str,
    active: Option<String>,
) -> El {
    let live = Arc::downgrade(live);
    let theme = Theme::heiko();
    text_input(&state.search_input, text_style(Type::BODY))
        .key("search-input")
        .label(label)
        .single_line()
        .autofocus()
        .grow(1.0)
        .min_w(0.0)
        .color(theme.text)
        .placeholder("Jump to a screen, run, or issue", theme.dim)
        .active_descendant(active.unwrap_or_default())
        .on_edit(edit_access(|state: &mut RuneShellState| {
            &mut state.search_input
        }))
        .on_input_change(|state: &mut RuneShellState, tx| {
            state.search_revision = state.search_revision.wrapping_add(1);
            tx.scroll_to_instant("search-results", 0.0, 0.0);
        })
        .on_submit(move |state: &mut RuneShellState, tx| {
            if !tx.key_repeat()
                && state.search_input.preedit().is_none()
                && let Some(live) = live.upgrade()
            {
                live.lock()
                    .expect("search palette")
                    .submit_search(state, mount, tx);
            }
        })
}

pub(super) fn dialog(
    header: El,
    results: El,
    active: Option<String>,
    live: &Arc<Mutex<Live>>,
    mount: MountId,
    viewport: (f32, f32),
    theme: &Theme,
) -> El {
    let (width, height) = viewport;
    let dialog_width = (width - sp(8.0)).clamp(240.0, 520.0).min(width);
    let dialog_height = (height - size::DIALOG_TOP - sp(8.0)).max(0.0);
    let live = Arc::downgrade(live);
    let content = col()
        .key("search-palette-dialog")
        .role("dialog")
        .label("Search")
        .modal(true, |state: &mut RuneShellState| {
            state.apply(ShellAction::CloseSearch)
        })
        .on_key_preview(
            move |state: &mut RuneShellState, event: &KeyEvent, tx: &mut Tx| {
                if !matches!(event.key, Key::Up | Key::Down)
                    || state.search_input.preedit().is_some()
                {
                    return false;
                }
                if let Some(live) = live.upgrade() {
                    live.lock()
                        .expect("search palette")
                        .step_search(state, mount, &event.key, tx);
                }
                true
            },
        )
        .w(dialog_width)
        .max_h(dialog_height)
        .padding(sp(3.5))
        .gap(sp(2.5))
        .radius(radius::LARGE)
        .fill(theme.raised)
        .border(size::LINE, theme.border_strong)
        .child(header.w_full().shrink_by(0.0))
        .child(
            col()
                .key("search-results")
                .w_full()
                .min_w(0.0)
                .min_h(0.0)
                .max_h((dialog_height - 84.0).max(0.0))
                .on_layout_any(move |_, tx| {
                    if let Some(active) = &active {
                        tx.scroll_into_view_in(
                            "search-results",
                            active.clone(),
                        );
                    }
                })
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(results.w_full()),
        );

    col()
        .key("search-palette")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .pt(size::DIALOG_TOP)
        .items_center()
        .raise()
        .fill(theme.scrim)
        .child(content)
}

fn desktop_phones_route(is_phone: bool) -> Option<Route> {
    if is_phone {
        return None;
    }
    let erased = heiko_ui_state::plugins::registry().get("heiko-phones")?;
    let pages = erased.pages();
    let first_page = pages.first()?;
    Some(Route::Plugin {
        plugin: "heiko-phones".to_owned(),
        page: first_page.name.to_owned(),
        params: Default::default(),
    })
}

enum Leading {
    Run(State),
    Plugin(Icon),
}

struct Entry {
    key: String,
    leading: Option<Leading>,
    label: String,
    meta: String,
    target: SearchTarget,
}

fn find(s: &RuneShellState, layout: ShellLayout, limit: usize) -> Vec<Entry> {
    let query = s.search_input.text.trim().to_ascii_lowercase();
    let matches = |haystack: &str| {
        query.is_empty() || haystack.to_ascii_lowercase().contains(&query)
    };
    let mut found = Vec::new();
    let mut push_result =
        |key: String, leading, label: String, meta: &str, target| {
            if found.len() < limit {
                found.push(Entry {
                    key,
                    leading,
                    label,
                    meta: meta.to_owned(),
                    target,
                });
            }
        };

    // 1. Core screens (with desktop Phones routed to the `heiko-phones` plugin).
    let phones_target = desktop_phones_route(layout.is_phone())
        .map(SearchTarget::Workspace)
        .unwrap_or(SearchTarget::Shell(ShellRoute::Pairing));
    let mut routes: Vec<(&str, &str, SearchTarget)> = vec![
        ("Inbox", "inbox", SearchTarget::Shell(ShellRoute::Inbox)),
        (
            "New run",
            "new-run",
            SearchTarget::Shell(ShellRoute::NewRun),
        ),
        (
            "History",
            "history",
            SearchTarget::Shell(ShellRoute::History),
        ),
        (
            "Models and accounts",
            "models",
            SearchTarget::Shell(ShellRoute::Models),
        ),
        (
            "Plugins",
            "plugins",
            SearchTarget::Shell(ShellRoute::Plugins),
        ),
        (
            "Workspace",
            "workspace",
            SearchTarget::Shell(ShellRoute::Workspace),
        ),
        (
            "Active work",
            "active",
            SearchTarget::Shell(ShellRoute::Active),
        ),
        (
            "Repositories",
            "repositories",
            SearchTarget::Shell(ShellRoute::Repositories),
        ),
        ("Phones", "pairing", phones_target),
    ];
    if s.selected_project.is_some() {
        routes.insert(
            2,
            (
                "Issues",
                "issues",
                SearchTarget::Workspace(Route::Issues {
                    view: IssuesView::Board,
                    column: None,
                    filters: Default::default(),
                }),
            ),
        );
    }

    for (title, slug, target) in routes {
        if matches(title) {
            push_result(
                format!("search-route-{slug}"),
                None,
                title.to_owned(),
                "screen",
                target,
            );
        }
    }

    // 2. Project plugin pages (Memory, Constitution, Suggestions, MCP servers, etc.).
    if let Some(proj_id) = s.selected_project.clone() {
        let at = AtProject {
            project: proj_id.into(),
        };
        for (idx, (plugin, entry)) in
            contributions_by(s, points::SIDEBAR_PROJECT, &at)
                .into_iter()
                .enumerate()
        {
            if entry.label.eq_ignore_ascii_case("Issues") {
                continue;
            }
            if matches(&entry.label) || matches(plugin) {
                push_result(
                    format!("search-page-{plugin}-{idx}"),
                    None,
                    entry.label.clone(),
                    "project",
                    SearchTarget::Workspace(link_to_route(s, plugin, entry.to)),
                );
            }
        }
    }

    for entry in s.client_page_entries() {
        if matches(&entry.title) || matches(entry.address.package.as_str()) {
            push_result(
                format!("search-client-page-{}", entry.key()),
                None,
                entry.title.clone(),
                entry.address.package.as_str(),
                SearchTarget::ClientPage(entry.clone()),
            );
        }
    }

    // 3. Runs (match by title or id).
    for run in &s.runs {
        if matches(&run.title) || matches(&run.id) {
            let st: State = run_state(run);
            push_result(
                format!("search-run-{}", run.id),
                Some(Leading::Run(st)),
                run.title.clone(),
                run.status.label(),
                SearchTarget::Shell(ShellRoute::Run(run.id.clone())),
            );
        }
    }

    // 4. Project issues (match by title or id).
    if let Some(proj_id) = s.selected_project.clone() {
        let at = AtProject {
            project: proj_id.into(),
        };
        for (_plugin, book) in contributions_by(s, points::ISSUES, &at) {
            for issue in &book.issues {
                if matches(&issue.title) || matches(&issue.id) {
                    push_result(
                        format!("search-issue-{}", issue.id),
                        None,
                        issue.title.clone(),
                        &issue.id,
                        SearchTarget::Workspace(Route::issue(issue.id.clone())),
                    );
                }
            }
        }
    }

    // 5. App-level plugin search contributions.
    for (idx, (plugin, entry)) in contributions_by(s, points::SEARCH, &AtApp)
        .into_iter()
        .enumerate()
    {
        if matches(&entry.label) || matches(plugin) {
            push_result(
                format!("search-plugin-{plugin}-{idx}"),
                Some(Leading::Plugin(entry.icon)),
                entry.label.clone(),
                plugin,
                SearchTarget::Workspace(link_to_route(s, plugin, entry.to)),
            );
        }
    }

    // 6. Projects & repositories (shown when filtering so default list stays focused).
    if !query.is_empty() {
        for proj in &s.projects {
            if matches(&proj.name) || matches(&proj.id) {
                push_result(
                    format!("search-project-{}", proj.id),
                    None,
                    proj.name.clone(),
                    "project",
                    SearchTarget::Project(proj.id.clone()),
                );
            }
        }
        for repo in &s.repositories {
            if matches(&repo.name) || matches(&repo.branch) {
                push_result(
                    format!("search-repo-{}", repo.name),
                    None,
                    repo.name.clone(),
                    "repo",
                    SearchTarget::Repository(repo.id.clone()),
                );
            }
        }
    }
    found
}

pub(super) fn search_palette_overlay(
    s: &RuneShellState,
    width: f32,
    height: f32,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let raw_query = s.search_input.text.trim();
    let modal_w = (width - sp(8.0)).clamp(240.0, 520.0).min(width);
    let dialog_max_h = (height - size::DIALOG_TOP - sp(8.0)).max(200.0);
    let results_max_h = (dialog_max_h - 84.0).max(120.0);
    let found = find(s, layout, usize::MAX);

    // The active result (issue #107): highlighted, selected for
    // assistive technology, and the search field's active descendant.
    let active = s.search_cursor.active(found.len());
    let keys: Vec<String> =
        found.iter().map(|entry| entry.key.clone()).collect();
    let targets: Vec<SearchTarget> =
        found.iter().map(|entry| entry.target.clone()).collect();
    let active_key = active.map(|i| keys[i].clone()).unwrap_or_default();
    let mut result_rows: Vec<El> = Vec::new();
    for (
        index,
        Entry {
            key,
            leading,
            label,
            meta,
            target,
        },
    ) in found.into_iter().enumerate()
    {
        let is_active = active == Some(index);
        result_rows.push(
            pieces::menu_row(
                leading.map(|leading| match leading {
                    Leading::Run(status) => pieces::status_icon(status, t),
                    Leading::Plugin(value) => {
                        icon(value, IconSize::BASE, t.muted)
                    }
                }),
                &label,
                Some(pieces::row_meta(meta, t)),
                is_active,
                t,
            )
            .key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .focus_selected(is_active)
            .motion(tok::motion::SNAPPY)
            .on_press_tx(move |state: &mut RuneShellState, tx| {
                target.clone().activate(state, tx);
            }),
        );
    }

    if result_rows.is_empty() {
        result_rows.push(
            el().key("search-empty")
                .w_full()
                .px(sp(2.5))
                .py(sp(3.0))
                .child(
                    text(format!("No matches for \"{raw_query}\""))
                        .font(text_style(Type::BODY))
                        .color(t.dim),
                ),
        );
    }

    let results = col().w_full().min_w(0.0).gap(sp(0.5)).children(result_rows);

    let mut input = text_input(&s.search_input, text_style(Type::BODY))
        .key("search-input")
        .label("Search")
        .single_line()
        .autofocus()
        .grow(1.0)
        .min_w(0.0)
        .color(t.text)
        .placeholder("Jump to a screen, run, or issue", t.dim)
        .active_descendant(active_key.clone())
        .on_edit(edit_access(|state: &mut RuneShellState| {
            &mut state.search_input
        }))
        // A new query starts over at its first result.
        .on_input_change(|state: &mut RuneShellState, tx| {
            state.search_cursor.reset();
            tx.scroll_to_instant("search-results", 0.0, 0.0);
        });
    if !targets.is_empty() {
        let targets = targets.clone();
        input = input.on_submit(move |state: &mut RuneShellState, tx| {
            // Enter opens the active result, exactly (issue #107).
            if let Some(index) = state.search_cursor.active(targets.len()) {
                targets[index].clone().activate(state, tx);
            }
        });
    }
    // Up and Down move the active result while the field keeps focus.
    let arrows =
        move |state: &mut RuneShellState, ev: &KeyEvent, tx: &mut Tx| {
            let by = match ev.key {
                Key::Up => -1,
                Key::Down => 1,
                _ => return false,
            };
            if let Some(index) = state.search_cursor.step(keys.len(), by) {
                tx.scroll_into_view_in("search-results", keys[index].clone());
            }
            true
        };

    let modal = col()
        .key("search-palette-dialog")
        .role("dialog")
        .label("Search")
        .modal(true, |state: &mut RuneShellState| {
            state.apply(ShellAction::CloseSearch);
        })
        .on_key_preview(arrows)
        .w(modal_w)
        .max_h(dialog_max_h)
        .padding(sp(3.5))
        .gap(sp(2.5))
        .radius(radius::LARGE)
        .fill(t.raised)
        .border(size::LINE, t.border_strong)
        .motion(tok::motion::SNAPPY)
        .transition(Transition::scale(0.97).combined(Transition::opacity()))
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .child(icon(Icon::Search, IconSize::BASE, t.dim))
                .child(input)
                .child(
                    pieces::kbd("esc", t)
                        .key("search-close")
                        .role("button")
                        .label("Close")
                        .focusable(true)
                        .cursor(Cursor::Pointer)
                        .on_press(|state: &mut RuneShellState| {
                            state.apply(ShellAction::CloseSearch);
                        }),
                ),
        )
        .child(hairline(t.hairline).w_full())
        .child(
            col()
                .key("search-results")
                .w_full()
                .min_w(0.0)
                .max_h(results_max_h)
                .on_layout_any(move |_, tx| {
                    if !active_key.is_empty() {
                        tx.scroll_into_view_in(
                            "search-results",
                            active_key.clone(),
                        );
                    }
                })
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(results),
        );

    col()
        .key("search-palette")
        .absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .pt(size::DIALOG_TOP)
        .items_center()
        .raise()
        .fill(t.scrim)
        .transition(Transition::opacity())
        .child(modal)
}
