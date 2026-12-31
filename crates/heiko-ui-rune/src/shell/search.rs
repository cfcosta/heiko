//! Search result discovery and the native search handlers.

use std::{
    collections::BTreeMap,
    hash::{BuildHasher, RandomState},
    sync::{Arc, LazyLock, Mutex},
};

use heiko_ui_client::{
    binding::MountId,
    bridge::search::{self, Binding, View},
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::points::{self, AtApp};
use heiko_ui_state::route::Route;
use rune::{El, Key, KeyEvent, ScrollSpec, Tx, col, edit_access, text_input};

use super::luau_root::Live;
use crate::{
    plugins::{contributions_by, link_to_route},
    state::{RuneShellState, ShellAction, ShellLayout},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SearchTarget {
    Route(Route),
    Owner(heiko_ui_plugin::OwnerId),
    Repository(heiko_ui_plugin::RepoId),
}

impl SearchTarget {
    pub(super) fn activate(self, state: &mut RuneShellState, tx: &mut Tx) {
        match self {
            Self::Route(Route::NewRun) => {
                if let Some(focus) = state.open_new_work() {
                    tx.focus_when_shown(focus, false);
                }
            }
            Self::Route(route) => {
                state.apply(ShellAction::Navigate(route));
            }
            Self::Owner(id) => {
                state.select_owner(id);
                state.apply(ShellAction::CloseSearch);
            }
            Self::Repository(id) => {
                let already_open = state
                    .with_workspace(|ws| ws.route() == &Route::Repositories);
                state.apply(ShellAction::Navigate(Route::Repositories));
                let repo_index = state.with_workspace(|ws| {
                    ws.synced.catalog.listed().position(|entry| entry.id == id)
                });
                state.repo_row_menu = repo_index.map(|_| id.clone());
                if let Some(index) = repo_index {
                    if !already_open {
                        state.repository_focus = Some(id.clone());
                    }
                    tx.scroll_to_instant(
                        super::luau_root::ui_state::setup_helpers::REPO_SCROLLER,
                        0.0,
                        index as f32
                            * super::luau_root::ui_state::setup_helpers::REPO_ROW_HEIGHT,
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
                    SearchTarget::Route(route) => {
                        format!(
                            "{:?}",
                            heiko_ui_client::route::Route::from(route)
                        )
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
                    label: crate::shell::luau_root::display_capped(
                        &entry.label,
                        200,
                    ),
                    detail: crate::shell::luau_root::display_capped(
                        &entry.meta,
                        200,
                    ),
                })
            })
            .collect();
        Some(Self {
            view: View {
                revision: state.search_revision.to_string(),
                query: crate::shell::luau_root::display_capped(
                    state.search_input.text.trim(),
                    200,
                ),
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
        .fill(theme.panel)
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

struct Entry {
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
    let mut push_result = |label: String, meta: &str, target| {
        if found.len() < limit {
            found.push(Entry {
                label,
                meta: meta.to_owned(),
                target,
            });
        }
    };

    let phones_target =
        SearchTarget::Route(super::phones_route(layout.is_phone()));
    let routes = [
        ("New run", SearchTarget::Route(Route::NewRun)),
        ("Issues", SearchTarget::Route(Route::board())),
        ("Conversations", SearchTarget::Route(Route::Conversations)),
        ("Models and accounts", SearchTarget::Route(Route::Models)),
        ("Plugins", SearchTarget::Route(Route::Plugins)),
        ("Active work", SearchTarget::Route(Route::Active)),
        ("Repositories", SearchTarget::Route(Route::Repositories)),
        ("Phones", phones_target),
    ];
    let selected_owner = s.active_owner();
    for (title, target) in routes {
        if matches(title) {
            push_result(title.to_owned(), "screen", target);
        }
    }

    // App-level plugin navigation and search contributions (e.g. Manage team /
    // Agents, Add agent).
    for (plugin, entry) in contributions_by(s, points::EVERYWHERE, &AtApp)
        .into_iter()
        .chain(contributions_by(s, points::SIDEBAR, &AtApp))
    {
        if matches(&entry.label) || matches(plugin) {
            push_result(
                entry.label.clone(),
                "screen",
                SearchTarget::Route(link_to_route(s, plugin, entry.to)),
            );
        }
    }
    for (plugin, entry) in contributions_by(s, points::SEARCH, &AtApp) {
        if matches(&entry.label) || matches(plugin) {
            push_result(
                entry.label.clone(),
                "screen",
                SearchTarget::Route(link_to_route(s, plugin, entry.to)),
            );
        }
    }

    // Plugin pages for the selected owner.

    for (plugin, entry) in
        contributions_by(s, points::OWNER_APPS, &selected_owner)
            .into_iter()
            .chain(contributions_by(s, points::SIDEBAR_OWNER, &selected_owner))
    {
        if matches(&entry.label) || matches(plugin) {
            push_result(
                entry.label.clone(),
                "workspace",
                SearchTarget::Route(link_to_route(s, plugin, entry.to)),
            );
        }
    }

    // 3. Runs (match by title or id).
    s.with_workspace(|ws| {
        for run in &ws.synced.runs {
            let run_id = run.id.0.as_ref();
            if matches(&run.title) || matches(run_id) {
                push_result(
                    run.title.clone(),
                    heiko_ui_state::run_display::RunDisplay::of(run).word(),
                    SearchTarget::Route(Route::run_id(run_id)),
                );
            }
        }
    });

    // Local issues for the same owner.

    for (_plugin, book) in contributions_by(s, points::ISSUES, &selected_owner)
    {
        for issue in &book.issues {
            if matches(&issue.title) || matches(&issue.id) {
                push_result(
                    issue.title.clone(),
                    &issue.id,
                    SearchTarget::Route(Route::issue(issue.id.clone())),
                );
            }
        }
    }

    // 5. Workspaces and repositories (shown when filtering so default list stays focused).
    if !query.is_empty() {
        s.with_workspace(|ws| {
            for (id, owner) in ws.synced.catalog.team_owners() {
                if matches(&owner.name) || matches(&id.to_string()) {
                    push_result(
                        owner.name.clone(),
                        "workspace",
                        SearchTarget::Owner(id),
                    );
                }
            }
            for repo in ws.synced.catalog.listed() {
                if matches(&repo.name) {
                    push_result(
                        repo.name.clone(),
                        "repo",
                        SearchTarget::Repository(repo.id.clone()),
                    );
                }
            }
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_search_rejects_results_from_an_earlier_query() {
        let mut state = RuneShellState::sample();
        state.apply(ShellAction::OpenSearch);
        state.search_input.text = "Conversations".into();
        let shown = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        let id = shown
            .view
            .rows
            .iter()
            .find(|row| row.label == "Conversations")
            .unwrap()
            .id
            .clone();
        let binding = shown
            .view
            .bind(search::Action::Open { row: id.clone() })
            .unwrap();
        assert_eq!(
            shown.resolve(&binding, &shown),
            Some(Some(SearchTarget::Route(Route::Conversations)))
        );

        state.search_input.text = "conversations".into();
        state.search_revision += 1;
        let newer = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        assert!(newer.view.contains(&id));
        assert_eq!(shown.resolve(&binding, &newer), None);
    }

    #[test]
    fn client_search_includes_everywhere_sidebar_and_search_contributions() {
        use heiko_ui_data::assets::Icon;
        use heiko_ui_plugin::{
            Declaration,
            Link,
            Manifest,
            NavEntry,
            Registry,
            UiPlugin,
        };

        struct FakeAgents;
        impl UiPlugin for FakeAgents {
            type State = ();
            type Data = ();
            type Settings = ();

            fn name(&self) -> &'static str {
                "heiko-agents"
            }

            fn declaration(&self) -> Declaration {
                Declaration::default()
            }

            fn manifest(&self) -> Manifest<Self> {
                Manifest::new()
                    .contribute(points::EVERYWHERE, |_: &AtApp, _| {
                        Some(NavEntry::new(
                            "Manage team",
                            Icon::Agent,
                            Link::page("overview"),
                        ))
                    })
                    .contribute(points::SIDEBAR, |_: &AtApp, _| {
                        Some(NavEntry::new(
                            "Add agent",
                            Icon::Plus,
                            Link::page("new-agent"),
                        ))
                    })
            }
        }

        struct FakeMcp;
        impl UiPlugin for FakeMcp {
            type State = ();
            type Data = ();
            type Settings = ();

            fn name(&self) -> &'static str {
                "heiko-mcp"
            }

            fn declaration(&self) -> Declaration {
                Declaration::default()
            }

            fn manifest(&self) -> Manifest<Self> {
                Manifest::new()
                    .contribute(points::SIDEBAR_OWNER, |_, _| {
                        Some(NavEntry::new(
                            "MCP servers",
                            Icon::Plug,
                            Link::page("servers"),
                        ))
                    })
                    .contribute(points::SEARCH, |_: &AtApp, _| {
                        Some(NavEntry::new(
                            "MCP tools",
                            Icon::Plug,
                            Link::page("tools"),
                        ))
                    })
            }
        }

        heiko_ui_state::plugins::install_if_unset(|| {
            Registry::new().with(FakeAgents).with(FakeMcp)
        });

        let mut state = RuneShellState::sample();
        state.apply(ShellAction::OpenSearch);

        let all = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        let labels: Vec<&str> =
            all.view.rows.iter().map(|r| r.label.as_str()).collect();
        assert!(labels.contains(&"Manage team"), "labels: {labels:?}");
        assert!(labels.contains(&"Add agent"), "labels: {labels:?}");
        assert!(labels.contains(&"MCP servers"), "labels: {labels:?}");
        assert!(labels.contains(&"MCP tools"), "labels: {labels:?}");

        state.search_input.text = "Agents".into();
        state.search_revision += 1;
        let agents = Snapshot::capture(&state, ShellLayout::Desktop).unwrap();
        assert!(
            agents.view.rows.iter().any(|r| r.label == "Manage team"),
            "searching 'Agents' should find Manage team"
        );
    }

    #[test]
    fn search_hides_personal_owner_when_ceo_exists_and_keeps_it_otherwise() {
        use heiko_ui_plugin::{OwnerId, agents::AgentId};
        use heiko_ui_state::{
            catalog::{Catalog, OwnerCatalog},
            update::HostUpdate,
        };

        // Without ceo: Personal remains searchable.
        let mut legacy = RuneShellState::sample();
        legacy.apply(ShellAction::OpenSearch);
        legacy.search_input.text = "Personal".into();
        let legacy_snap =
            Snapshot::capture(&legacy, ShellLayout::Desktop).unwrap();
        assert!(
            legacy_snap
                .targets
                .values()
                .any(|t| *t == SearchTarget::Owner(OwnerId::Personal)),
            "legacy catalog without ceo should keep Personal searchable"
        );

        // With ceo: Personal is hidden from search results while ceo is found.
        let ceo = AgentId::allocate().scope();
        let mut modern = RuneShellState::new_workspace(1440.0);
        modern.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                owners: Some(OwnerCatalog::new([
                    (OwnerId::Personal, "Personal"),
                    (ceo, "ceo"),
                ])),
                ..Catalog::default()
            })),
            0,
        );
        modern.apply(ShellAction::OpenSearch);
        modern.search_input.text = "Personal".into();
        let hidden = Snapshot::capture(&modern, ShellLayout::Desktop).unwrap();
        assert!(
            !hidden
                .targets
                .values()
                .any(|t| *t == SearchTarget::Owner(OwnerId::Personal)),
            "Personal must be hidden from search when ceo exists"
        );
        modern.search_input.text = "ceo".into();
        modern.search_revision += 1;
        let ceo_snap =
            Snapshot::capture(&modern, ShellLayout::Desktop).unwrap();
        assert!(
            ceo_snap
                .targets
                .values()
                .any(|t| *t == SearchTarget::Owner(ceo)),
            "ceo must be searchable as a workspace owner"
        );
    }
}
