//! Direct-bridge `window.state` capture for Nav, Lists & Discovery screens:
//! `active_work`, `conversations`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `inbox_list`, `inbox_preview`, and `plugin_directory`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::state::nav::{
    ActiveWorkLane,
    ActiveWorkRow,
    ActiveWorkState,
    ConversationRow,
    ConversationsState,
    PhoneNavigationState,
    PluginDirectoryItem,
    PluginDirectoryRow,
    PluginDirectoryState,
    SidebarPageState,
    SidebarRow,
    SidebarRowKind,
    TabSize,
    TabSizes,
    TabState,
};
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    ENTRY,
    Group,
    OwnerId,
    points::{self, AtApp},
};
use heiko_ui_state::{
    plugins::registry,
    route::Route,
    run_display::RunDisplay,
    tabs::Thing,
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Map, Value};

use super::{insert_opt, insert_view};
use crate::{
    RuneShellState,
    plugins::{contributions_by, link_to_route, plugin_roles},
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        phone_layout,
    },
};

const ACTIVE_WORK_MAX_ROWS: usize = 64;
pub(in crate::shell::luau_root) use heiko_ui_plugin::luau::catalog::{
    MANAGER,
    MANAGER_PAGE,
};
const SIDEBAR_KEY: &str = "desktop-sidebar";
const PHONE_DRAWER_KEY: &str = "phone-sidebar";

/// Populates Nav, Lists & Discovery domain keys into `window.state`.
pub(super) fn populate(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    route: &heiko_ui_client::route::Route,
    owner: heiko_ui_plugin::OwnerId,
    attention: usize,
    width: f32,
) {
    let compact = phone_layout(state);
    let (active_work, conversations, plugin_directory) =
        state.with_workspace(|ws| {
            (
                capture_active_work(state, ws),
                capture_conversations(ws, state.conversation_focus.as_ref()),
                capture_plugin_directory(state, ws),
            )
        });
    insert_opt(map, "active_work", active_work);
    insert_opt(map, "conversations", conversations);
    let nav = menu(state, owner, compact, attention);
    insert_opt(map, "more", nav.more(route));
    let sidebar = nav.sidebar(compact);
    if compact {
        insert_view(map, "phone_drawer", sidebar);
        insert_view(
            map,
            "phone_navigation",
            capture_phone_navigation(state, attention),
        );
    } else {
        insert_view(map, "sidebar", sidebar);
        let sizes = tab_sizes(state, width);
        let tabs: Vec<TabState> = open_tabs(state)
            .into_iter()
            .map(|(_, tab)| TabState {
                size: sizes.filter(|_| tab.selected),
                ..tab
            })
            .collect();
        insert_opt(map, "tabs", (!tabs.is_empty()).then_some(tabs));
    }
    insert_opt(map, "plugin_directory", plugin_directory);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveLane {
    NeedsYou,
    Working,
    Idle,
}

impl ActiveLane {
    const ALL: [Self; 3] = [Self::NeedsYou, Self::Working, Self::Idle];

    fn meta(self) -> (&'static str, &'static str) {
        match self {
            Self::NeedsYou => ("needs_you", "Needs you"),
            Self::Working => ("working", "Working"),
            Self::Idle => ("idle", "Idle"),
        }
    }

    fn of(display: RunDisplay, unread: usize) -> Self {
        match display {
            _ if unread > 0 => Self::NeedsYou,
            RunDisplay::Failed | RunDisplay::Interrupted => Self::NeedsYou,
            RunDisplay::Working { .. } => Self::Working,
            RunDisplay::Stopped | RunDisplay::Done | RunDisplay::Merged => {
                Self::Idle
            }
        }
    }
}

struct ActiveRunRow<'a> {
    run: &'a RunView,
    owner: &'a str,
    lane: ActiveLane,
    unread: usize,
    display: RunDisplay,
}

fn active_work_runs(workspace: &HeadlessWorkspace) -> Vec<ActiveRunRow<'_>> {
    let synced = &workspace.synced;
    let mut rows = Vec::new();
    for (id, owner) in synced.catalog.owners() {
        for run in &synced.runs {
            if run.owner != id
                || run.ending.is_some()
                || synced.is_closed(&run.id)
            {
                continue;
            }
            let unread = workspace.unread(run);
            let display = RunDisplay::of(run);
            rows.push(ActiveRunRow {
                run,
                owner: &owner.name,
                lane: ActiveLane::of(display, unread),
                unread,
                display,
            });
        }
    }
    rows
}

fn capture_active_work(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<ActiveWorkState> {
    if !matches!(workspace.route(), Route::Active) {
        return None;
    }
    let work = active_work_runs(workspace);
    let mut lanes = Vec::new();
    let mut remaining = ACTIVE_WORK_MAX_ROWS;
    for lane in ActiveLane::ALL {
        if remaining == 0 {
            break;
        }
        let (key, title) = lane.meta();
        let lane_rows: Vec<&ActiveRunRow> =
            work.iter().filter(|row| row.lane == lane).collect();
        if lane_rows.is_empty() {
            continue;
        }
        let count = lane_rows.len();
        let rows: Vec<ActiveWorkRow> = lane_rows
            .into_iter()
            .take(remaining)
            .map(|item| {
                let run = item.run;
                let owner = display(item.owner, 120);
                let context = match &run.issue {
                    Some(issue) if !issue.is_empty() => {
                        format!("{owner} · {}", display(issue, 80))
                    }
                    _ => owner,
                };
                ActiveWorkRow {
                    run: run.id.0.to_string(),
                    title: display(&run.title, 200),
                    context,
                    status: item.display.word(),
                    unread_label: (item.unread > 0).then(|| {
                        heiko_ui_data::format::counted(item.unread, "new reply")
                    }),
                    control: if run.status.is_live() {
                        state.run_controls(run)
                    } else {
                        heiko_ui_client::bridge::state::run::RunControls::Idle
                    },
                }
            })
            .collect();
        remaining = remaining.saturating_sub(rows.len());
        lanes.push(ActiveWorkLane {
            key,
            title,
            count,
            accent: lane == ActiveLane::NeedsYou,
            rows,
        });
    }
    Some(ActiveWorkState {
        revision: digest(&lanes),
        title: "Active work",
        empty_message: "No sessions are open.",
        lanes,
    })
}

fn capture_conversations(
    workspace: &HeadlessWorkspace,
    focus: Option<&heiko_agent::tool::RunId>,
) -> Option<ConversationsState> {
    if workspace.route() != &Route::Conversations {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let scoped: Vec<_> = workspace.owner_runs().collect();
    let rows: Vec<ConversationRow> = scoped
        .iter()
        .map(|run| {
            let model = run.model.trim();
            let started = run.started.trim();
            ConversationRow {
                id: run.id.0.to_string(),
                title: display(&run.title, 120),
                subtitle: match &run.checkout {
                    Some(id) => display(catalog.checkout_name(id), 160),
                    None if run.owner.agent().is_some() => "Chat".into(),
                    None => "Personal".into(),
                },
                status: RunDisplay::of(run).word(),
                model: (!model.is_empty()).then(|| display(model, 64)),
                timestamp: (!started.is_empty()).then(|| display(started, 32)),
            }
        })
        .collect();
    let anchor_index =
        focus.and_then(|id| scoped.iter().position(|run| &run.id == id));
    Some(ConversationsState {
        revision: digest((workspace.owner, &rows)),
        anchor_index,
        rows,
    })
}

struct AppEntry {
    route: Route,
    /// Its detail names the owner.
    entry: heiko_ui_plugin::NavEntry,
    proposed: bool,
}

/// The apps of every workspace.
fn apps(state: &RuneShellState) -> Vec<AppEntry> {
    let owners: Vec<(OwnerId, String)> = state.with_workspace(|ws| {
        ws.synced
            .catalog
            .owners()
            .map(|(id, owner)| (id, owner.name.clone()))
            .collect()
    });
    owners
        .into_iter()
        .flat_map(|(owner, name)| {
            contributions_by(state, points::OWNER_APPS, &owner)
                .into_iter()
                .map(move |(plugin, entry)| (plugin, entry, name.clone()))
        })
        .map(|(plugin, entry, owner)| AppEntry {
            route: link_to_route(state, plugin, entry.to.clone()),
            proposed: entry.detail.is_some(),
            entry: entry.detail(owner),
        })
        .collect()
}

/// Whether the open screen is an app, and not another plugin page.
pub(crate) fn is_app(state: &RuneShellState, route: &Route) -> bool {
    apps(state).iter().any(|app| app.route == *route)
}

/// The tabs as they show. A tab stays saved while its app or run is not
/// there: at launch the catalog comes after it, and a removed app can come
/// back.
pub(in crate::shell::luau_root) fn open_tabs(
    state: &RuneShellState,
) -> Vec<(Thing, TabState)> {
    let (tabs, shown) =
        state.with_workspace(|ws| (ws.tabs(), Thing::of(ws.route())));
    if tabs.iter().len() == 0 || state.is_remote() {
        return Vec::new();
    }
    let apps = apps(state);
    tabs.iter()
        .filter_map(|thing| {
            let route = thing.route();
            let (title, kind) = match thing {
                Thing::App { .. } => {
                    let app = apps.iter().find(|app| app.route == route)?;
                    let app = &app.entry;
                    let icon = app.icon.name();
                    (display(&app.label, 100), SidebarRowKind::Link { icon })
                }
                Thing::Run { .. } => state.with_workspace(|ws| {
                    let id = route.run()?;
                    let run = ws.synced.runs.iter().find(|r| r.id == *id)?;
                    let status = RunDisplay::of(run).word();
                    Some((
                        display(&run.title, 120),
                        SidebarRowKind::Run { status },
                    ))
                })?,
            };
            let tab = TabState {
                id: address_id("tab", thing),
                title,
                selected: shown.as_ref() == Some(thing),
                kind,
                size: None,
            };
            Some((thing.clone(), tab))
        })
        .collect()
}

/// Two halves need this much window. A narrower one shows them in turns.
pub(crate) const TWO_HALVES: f32 = 1120.0;

/// The sizes of the tab on show, when it has a thing and a session.
pub(in crate::shell::luau_root) fn tab_sizes(
    state: &RuneShellState,
    width: f32,
) -> Option<TabSizes> {
    if state.is_remote() || phone_layout(state) {
        return None;
    }
    let (saved, one_half) = state.with_workspace(|ws| {
        let thing = Thing::of(ws.route())?;
        let one_half = match &thing {
            Thing::App { .. } => TabSize::Thing,
            Thing::Run { .. } => {
                let run = ws.route().run()?;
                if !ws.synced.reviews.contains_key(run)
                    && !state.run_changes.shows(run)
                {
                    return None;
                }
                TabSize::Session
            }
        };
        Some((ws.tabs().size(&thing)?, one_half))
    })?;
    Some(if width >= TWO_HALVES {
        TabSizes {
            now: saved,
            all: &TabSize::ALL,
        }
    } else {
        TabSizes {
            now: match saved {
                TabSize::Both => one_half,
                one => one,
            },
            all: &TabSize::ONE_HALF,
        }
    })
}

/// Whether the session has the whole tab to itself.
pub(crate) fn shows_session_only(state: &RuneShellState, width: f32) -> bool {
    tab_sizes(state, width).is_none_or(|sizes| sizes.now == TabSize::Session)
}

/// Whether the session shares the tab with its thing.
pub(crate) fn session_beside(state: &RuneShellState) -> bool {
    tab_sizes(state, state.window_size.0)
        .is_some_and(|sizes| sizes.now == TabSize::Both)
}

/// The desktop, drawer and lists publish the same typed destinations.
pub(in crate::shell::luau_root) enum SidebarTarget {
    Route(Route),
    Search,
    Owner(OwnerId),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Team,
    Apps,
    Main,
    Activity,
    Extra,
    Sessions,
    Footer,
    Devices,
}

struct Menu<'a> {
    state: &'a RuneShellState,
    owner: OwnerId,
    route: Route,
    items: Vec<(Section, SidebarRow)>,
    actions: BTreeMap<String, SidebarTarget>,
}

impl Menu<'_> {
    fn heading(&mut self, section: Section, id: &str, label: &str) {
        self.items.push((
            section,
            SidebarRow {
                id: id.into(),
                label: label.into(),
                detail: None,
                selected: false,
                proposed: false,
                kind: SidebarRowKind::Heading,
            },
        ));
    }

    fn link(
        &mut self,
        section: Section,
        id: &str,
        label: &str,
        icon: Icon,
        target: SidebarTarget,
        detail: Option<String>,
    ) {
        let (kind, selected) = match &target {
            SidebarTarget::Owner(id) => (
                SidebarRowKind::Link { icon: icon.name() },
                self.owner == *id,
            ),
            SidebarTarget::Search => (
                SidebarRowKind::Link { icon: icon.name() },
                self.state.overlay.is_search(),
            ),
            SidebarTarget::Route(route) => {
                let selected = match route {
                    Route::Issues { .. } => matches!(
                        self.route,
                        Route::Issues { .. } | Route::Issue { .. }
                    ),
                    Route::Pair(_) => matches!(self.route, Route::Pair(_)),
                    _ => self.route == *route,
                };
                (SidebarRowKind::Link { icon: icon.name() }, selected)
            }
        };
        if self.actions.insert(id.into(), target).is_none() {
            self.items.push((
                section,
                SidebarRow {
                    id: id.into(),
                    label: display(label, 100),
                    detail,
                    selected,
                    proposed: false,
                    kind,
                },
            ));
        }
    }

    fn extensions(
        &mut self,
        section: Section,
        entries: Vec<(&'static str, heiko_ui_plugin::NavEntry)>,
    ) {
        for (plugin, entry) in entries {
            if plugin == heiko_ui_plugin::phones::NAME
                && entry.to.page == heiko_ui_plugin::phones::PAGE
            {
                continue;
            }
            let target = link_to_route(self.state, plugin, entry.to);
            self.page(section, &entry.label, entry.icon, target, entry.detail);
        }
    }

    fn page(
        &mut self,
        section: Section,
        label: &str,
        icon: Icon,
        page: Route,
        detail: Option<String>,
    ) {
        let id =
            address_id("nav-page", heiko_ui_client::route::Route::from(&page));
        let target = SidebarTarget::Route(page);
        self.link(section, &id, label, icon, target, detail);
    }

    fn sidebar(mut self, compact: bool) -> SidebarPageState {
        use Section::*;
        if compact {
            // Tabs are already at the bottom of the phone. Keep the
            // current conversations near their workspace in the drawer.
            self.items.sort_by_key(|(section, _)| {
                !matches!(section, Team | Apps | Sessions)
            });
        }
        let focused = !compact && self.owner.agent().is_some();
        let (footer, rows) = self
            .items
            .into_iter()
            .filter(|(s, _)| {
                !focused
                    || matches!(
                        s,
                        Team | Main | Activity | Apps | Footer | Devices
                    )
            })
            .partition::<Vec<_>, _>(|(s, _)| matches!(s, Footer | Devices));
        let rows_of = |v: Vec<(Section, SidebarRow)>| {
            v.into_iter().map(|(_, r)| r).collect()
        };
        page(
            if compact {
                PHONE_DRAWER_KEY
            } else {
                SIDEBAR_KEY
            },
            self.owner,
            rows_of(rows),
            rows_of(footer),
        )
    }

    fn more(
        &self,
        route: &heiko_ui_client::route::Route,
    ) -> Option<SidebarPageState> {
        use Section::*;
        use heiko_ui_client::route::Route as Screen;
        let sections: &[Section] = match route {
            Screen::More if phone_layout(self.state) => {
                &[Apps, Activity, Extra, Footer, Devices]
            }
            Screen::More => &[Extra, Footer, Devices],
            _ => return None,
        };
        let rows = self
            .items
            .iter()
            .filter(|(s, r)| {
                sections.contains(s) && self.actions.contains_key(&r.id)
            })
            .map(|(_, r)| r.clone())
            .collect();
        Some(page("phone-more", self.owner, rows, vec![]))
    }
}

fn page(
    key: &str,
    owner: OwnerId,
    rows: Vec<SidebarRow>,
    footer_rows: Vec<SidebarRow>,
) -> SidebarPageState {
    SidebarPageState {
        revision: digest((key, owner, &rows, &footer_rows)),
        count: rows.len(),
        start: 0,
        rows,
        footer_rows,
    }
}

fn menu(
    state: &RuneShellState,
    owner: OwnerId,
    compact: bool,
    attention: usize,
) -> Menu<'_> {
    use Section::*;
    use SidebarTarget::Route as Go;
    let mut m = Menu {
        state,
        owner,
        route: state.with_workspace(|ws| ws.route().clone()),
        items: Vec::new(),
        actions: BTreeMap::new(),
    };
    let apps = apps(state);
    if !apps.is_empty() {
        m.heading(Apps, "heading-apps", "Apps");
    }
    let on_app = apps.iter().any(|app| app.route == m.route);
    for app in apps {
        let AppEntry {
            route,
            entry,
            proposed,
        } = app;
        m.page(Apps, &entry.label, entry.icon, route, entry.detail);
        if let Some((_, row)) = m.items.last_mut() {
            row.proposed = proposed;
        }
    }
    m.heading(Team, "heading-team", "Team");
    let (work, repos) = state.with_workspace(|ws| {
        let overview = super::super::plugin_helpers::read_overview(ws);
        let mut notices: BTreeMap<_, _> = overview
            .into_iter()
            .flat_map(|overview| overview.notice_agents(OwnerId::Personal))
            .map(|agent| (agent.id.scope(), agent.notices.len().to_string()))
            .collect();
        let work = active_work_runs(ws);
        let working_owners: BTreeSet<OwnerId> = overview
            .into_iter()
            .flat_map(|overview| &overview.agents)
            .filter(|agent| {
                matches!(agent.status, heiko_ui_plugin::agents::Status::Working)
            })
            .map(|agent| agent.id.scope())
            .chain(
                work.iter()
                    .filter(|r| matches!(r.display, RunDisplay::Working { .. }))
                    .map(|r| r.run.owner),
            )
            .collect();
        for (id, entry) in ws.synced.catalog.team_owners() {
            let key = address_id("nav-owner", id);
            let icon = if working_owners.contains(&id) {
                Icon::Spinner
            } else {
                Icon::Agent
            };
            m.link(
                Team,
                &key,
                &entry.name,
                icon,
                SidebarTarget::Owner(id),
                notices.remove(&id),
            );
        }
        let waiting = work
            .iter()
            .filter(|r| r.lane == ActiveLane::NeedsYou)
            .count();
        let working = work
            .iter()
            .filter(|r| r.lane == ActiveLane::Working)
            .count();
        (
            if waiting == 0 { working } else { waiting },
            ws.synced.catalog.listed().count(),
        )
    });
    if on_app {
        // The app is the place, not its owner's workspace.
        for (section, row) in &mut m.items {
            row.selected &= *section != Team;
        }
    }
    m.extensions(Team, contributions_by(state, points::SIDEBAR, &AtApp));
    m.heading(Main, "heading-owner", "Workspace");
    let _ = attention;
    m.link(
        Main,
        "nav-issues",
        "Issues",
        Icon::Text,
        Go(Route::board()),
        None,
    );
    m.link(
        Activity,
        "nav-active",
        "Active work",
        Icon::Runs,
        Go(Route::Active),
        count_opt(work),
    );
    m.link(
        Main,
        "btn-search",
        "Search",
        Icon::Search,
        SidebarTarget::Search,
        (!compact).then(|| "Ctrl+K".into()),
    );
    if !compact {
        m.link(
            Main,
            "nav-conversations",
            "Conversations",
            Icon::Chat,
            Go(Route::Conversations),
            None,
        );
    }
    if !compact && owner.agent().is_some() {
        m.link(
            Main,
            "nav-more",
            "More",
            Icon::Settings,
            Go(Route::More),
            None,
        );
    }
    m.link(
        Extra,
        "nav-new-run",
        "New run",
        Icon::Plus,
        Go(Route::NewRun),
        (!compact).then(|| "Ctrl+N".into()),
    );
    m.link(
        Extra,
        "nav-repositories",
        "Repositories",
        Icon::Repo,
        Go(Route::Repositories),
        count_opt(repos),
    );
    m.extensions(
        Extra,
        contributions_by(state, points::SIDEBAR_OWNER, &owner),
    );
    m.link(
        Footer,
        "nav-plugins",
        "Plugins",
        Icon::Plug,
        Go(Route::Plugins),
        None,
    );
    m.link(
        Devices,
        "nav-pairing",
        "Phones",
        Icon::Phone,
        Go(crate::shell::phones_route(compact)),
        None,
    );
    m.link(
        Footer,
        "nav-models",
        "Models and accounts",
        Icon::Settings,
        Go(Route::Models),
        None,
    );
    m.extensions(Footer, contributions_by(state, points::EVERYWHERE, &AtApp));
    if !compact && owner.agent().is_some() {
        return m;
    }
    state.with_workspace(|ws| {
        for (index, run) in ws.recent_runs().enumerate() {
            if index == 0 {
                m.heading(Sessions, "heading-runs", "Recent conversations");
            }
            let id = address_id("nav-run", run.id.0.as_ref());
            let route = Route::Run(run.id.clone());
            m.items.push((
                Sessions,
                SidebarRow {
                    id: id.clone(),
                    label: display(&run.title, 120),
                    detail: None,
                    selected: m.route == route,
                    proposed: false,
                    kind: SidebarRowKind::Run {
                        status: RunDisplay::of(run).word(),
                    },
                },
            ));
            m.actions.insert(id, Go(route));
        }
    });
    m
}

pub(in crate::shell::luau_root) fn destination(
    state: &RuneShellState,
    row: &str,
) -> Option<SidebarTarget> {
    menu(state, state.active_owner(), phone_layout(state), 0)
        .actions
        .remove(row)
}

fn format_plugin_slug(raw: &str) -> String {
    let trimmed = raw.strip_prefix("heiko-").unwrap_or(raw);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(chars.as_str());
            out.replace(['-', '_'], " ")
        }
        None => raw.to_owned(),
    }
}

fn phone_plugin_title(
    state: &RuneShellState,
    active_owner: heiko_ui_plugin::OwnerId,
    plugin: &str,
    page: &str,
    params: &BTreeMap<String, String>,
    ws_route: &Route,
) -> String {
    let mut nav_entries =
        contributions_by(state, points::OWNER_APPS, &active_owner);
    nav_entries.extend(contributions_by(
        state,
        points::SIDEBAR_OWNER,
        &active_owner,
    ));
    nav_entries.extend(contributions_by(state, points::EVERYWHERE, &AtApp));
    nav_entries.extend(contributions_by(state, points::SEARCH, &AtApp));

    let mut fallback_label: Option<String> = None;
    let route_entry = params.get(ENTRY);
    for (contrib_plugin, entry) in nav_entries {
        let target = link_to_route(state, contrib_plugin, entry.to);
        if &target == ws_route {
            return entry.label;
        }
        if fallback_label.is_none()
            && let Route::Plugin {
                plugin: target_plugin,
                page: target_page,
                params: target_params,
            } = &target
            && target_plugin == plugin
            && target_page == page
            && target_params.get(ENTRY) == route_entry
        {
            fallback_label = Some(entry.label);
        }
    }
    if let Some(label) = fallback_label {
        return label;
    }
    if plugin == MANAGER
        && let Some(entry) = route_entry
        && !entry.is_empty()
    {
        return format_plugin_slug(entry);
    }
    crate::shell::active_route_title(state)
}

fn capture_phone_navigation(
    state: &RuneShellState,
    attention: usize,
) -> PhoneNavigationState {
    let (ws_route, back, owner_name, unsent, active, route) = state
        .with_workspace(|ws| {
            let active = ws.owner;
            let name = ws
                .synced
                .catalog
                .owner(active)
                .map(|owner| owner.name.clone());
            (
                ws.route().clone(),
                ws.can_go_back(),
                name,
                ws.pairing.unsent.len(),
                active,
                heiko_ui_client::route::Route::from(ws.route()),
            )
        });
    let tab = ws_route.tab();
    let run = state.active_run_id();
    let title = match &ws_route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => phone_plugin_title(state, active, plugin, page, params, &ws_route),
        _ => crate::shell::active_route_title(state),
    };
    let has_run_banners = run.as_deref().is_some_and(|run_id| {
        state
            .with_workspace(|ws| {
                ws.synced
                    .runs
                    .iter()
                    .find(|r| r.id.0.as_ref() == run_id)
                    .map(|r| r.info())
            })
            .is_some_and(|info| {
                !crate::plugins::drawn_point(
                    state,
                    points::RUN_BANNER,
                    &points::AtRun { run: info },
                    360.0,
                )
                .is_empty()
            })
    });
    let details = run.is_some();
    PhoneNavigationState {
        revision: digest((
            route,
            active,
            run,
            &title,
            tab,
            &owner_name,
            back,
            attention,
            unsent,
            details,
            has_run_banners,
        )),
        title,
        tab,
        owner: owner_name,
        back,
        drawer_open: false,
        attention,
        unsent,
        details,
        has_run_banners,
    }
}

use heiko_ui_plugin::luau::catalog::{Entry, EntryState, PackageSource};
use heiko_ui_state::catalog::Catalog;

pub(in crate::shell::luau_root) struct DirectoryPackage<'a> {
    name: &'a str,
    summary: &'a str,
    group: Option<Group>,
    status: Option<&'a str>,
    route: Option<Route>,
    entry: Option<&'a Entry>,
}

impl DirectoryPackage<'_> {
    fn id(&self) -> String {
        digest(("package", self.entry.is_some(), self.name))
    }

    fn enabled(&self) -> bool {
        self.entry.is_none_or(Entry::enabled)
    }

    fn revision(&self, id: &str, catalog: &Catalog) -> String {
        let route =
            self.route.as_ref().map(heiko_ui_client::route::Route::from);
        let build = self.entry.map(|entry| {
            (
                &entry.version,
                entry.source(),
                catalog.luau().and_then(|o| o.commit.as_deref()),
            )
        });
        digest((id, self.enabled(), self.status, route, build))
    }
}

/// Built-ins with both a personal app page and an owner library must
/// open the same page from Plugins as from the workspace's sidebar.
pub(in crate::shell::luau_root) fn package_params(
    entry: &Entry,
    owner: OwnerId,
) -> BTreeMap<String, String> {
    let mut params = BTreeMap::from([(ENTRY.to_owned(), entry.name.clone())]);
    if owner.agent().is_some()
        && entry.source() == PackageSource::BuiltIn
        && let Some(declared) = entry.declaration()
        && declared.hooks.page
        && let Some(nav) = &declared.owner_nav
    {
        params.insert("owner".into(), owner.to_string());
        params.insert("page".into(), nav.page.clone());
    }
    params
}

fn directory_packages(
    catalog: &Catalog,
    owner: OwnerId,
) -> impl Iterator<Item = DirectoryPackage<'_>> {
    let packages = catalog.packages();
    let built_in = catalog
        .plugins
        .iter()
        .filter(|plugin| packages.is_empty() || plugin.name != MANAGER)
        .map(|plugin| DirectoryPackage {
            name: &plugin.name,
            summary: &plugin.description,
            group: (plugin.group != Group::Yours).then_some(plugin.group),
            status: plugin.note.as_ref().map(|note| note.text.as_str()),
            entry: None,
            route: registry()
                .get(&plugin.name)
                .and_then(|e| e.pages().first().map(|p| p.name))
                .map(|page| Route::Plugin {
                    plugin: plugin.name.clone(),
                    page: page.to_owned(),
                    params: Default::default(),
                }),
        });
    built_in.chain(packages.iter().map(move |entry| DirectoryPackage {
        name: &entry.name,
        summary: &entry.description,
        group: None,
        status: match entry.state {
            EntryState::Failing { .. } => Some("tests failing"),
            EntryState::Broken { .. } => Some("does not load"),
            EntryState::Active { .. } | EntryState::Disabled { .. } => None,
        },
        entry: Some(entry),
        route: Some(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: package_params(entry, owner),
        }),
    }))
}

pub(in crate::shell::luau_root) fn directory_target<T>(
    workspace: &HeadlessWorkspace,
    id: &str,
    revision: &str,
    select: impl FnOnce(Option<Route>, Option<&Entry>) -> Option<T>,
) -> Option<T> {
    if !matches!(workspace.route(), Route::Plugins) {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let package =
        directory_packages(catalog, workspace.owner).find(|p| p.id() == id)?;
    if package.revision(id, catalog) != revision {
        return None;
    }
    select(package.route, package.entry)
}

#[derive(Default)]
struct DirectoryRows {
    seen: BTreeSet<String>,
    ids: Vec<String>,
    values: Vec<PluginDirectoryRow>,
}

impl DirectoryRows {
    fn contains(&self, id: &str) -> bool {
        self.seen.contains(id)
    }

    fn push(&mut self, id: String, item: PluginDirectoryItem) {
        if self.seen.insert(id.clone()) {
            self.values.push(PluginDirectoryRow {
                id: id.clone(),
                item,
            });
            self.ids.push(id);
        }
    }

    fn heading(&mut self, label: &str) {
        self.push(
            digest(("heading", label)),
            PluginDirectoryItem::Heading {
                label: label.to_owned(),
            },
        );
    }
}

fn capture_plugin_directory(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<PluginDirectoryState> {
    if !matches!(workspace.route(), Route::Plugins) {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let mut rows = DirectoryRows::default();
    let role_candidates = push_directory_role_rows(workspace, &mut rows);
    let (mut built_in_count, mut user_count) = (0usize, 0usize);
    let mut selected_assigned = false;

    let mut push_package =
        |plugin: &DirectoryPackage,
         group_label: Option<&str>,
         rows: &mut DirectoryRows| {
            let id = plugin.id();
            if rows.contains(&id) {
                return;
            }
            let revision = plugin.revision(&id, catalog);

            let selected = !std::mem::replace(&mut selected_assigned, true);
            if plugin.entry.is_some() {
                user_count += 1;
            } else {
                built_in_count += 1;
            }
            rows.push(
                id,
                PluginDirectoryItem::Package {
                    name: display(plugin.name, 128),
                    description: display(plugin.summary, 150),
                    status: plugin.status.map(|n| display(n, 100)),
                    enabled: plugin.enabled(),
                    can_open: plugin.route.is_some(),
                    can_toggle: plugin.entry.is_some(),
                    selected,
                    group: group_label.map(str::to_owned),
                    revision,
                },
            );
        };

    let packages: Vec<_> = directory_packages(catalog, workspace.owner)
        .filter(|p| !role_candidates.contains(p.name))
        .collect();
    let show_groups = packages.iter().any(|p| p.group.is_some())
        || packages.iter().any(|p| p.entry.is_some())
            && packages.iter().any(|p| p.entry.is_none());
    let mut push_group = |label: &str, group: Option<Group>, managed: bool| {
        let mut members = packages
            .iter()
            .filter(|p| p.group == group && p.entry.is_some() == managed)
            .peekable();
        if show_groups && members.peek().is_some() {
            rows.heading(label);
        }
        for plugin in members {
            push_package(plugin, Some(label), &mut rows);
        }
    };
    for group in Group::ALL.into_iter().filter(|g| *g != Group::Yours) {
        push_group(group.label(), Some(group), false);
    }
    push_group("Built-in", None, false);
    push_group("Luau plugins", None, true);

    if built_in_count + user_count == 0 {
        rows.push(
            "no-plugins".into(),
            PluginDirectoryItem::Message {
                text: "No plugins".to_owned(),
            },
        );
    }

    Some(PluginDirectoryState {
        revision: digest(&rows.ids),
        count: rows.values.len(),
        start: 0,
        rows: rows.values,
        built_in_count,
        user_count,
        compact: state.is_compact(),
    })
}

fn push_directory_role_rows(
    workspace: &HeadlessWorkspace,
    rows: &mut DirectoryRows,
) -> BTreeSet<String> {
    let roles = plugin_roles(workspace);
    let mut candidates = BTreeSet::new();
    if !roles.is_empty() {
        rows.heading("Roles");
    }
    for role in roles {
        rows.push(
            digest(("role-slot", &role.slot)),
            PluginDirectoryItem::Heading {
                label: role.slot.clone(),
            },
        );
        for candidate in role.candidates {
            let preferred = role.preferred == candidate;
            candidates.insert(candidate.clone());
            rows.push(
                digest(("role", &role.slot, &candidate)),
                PluginDirectoryItem::RoleChoice {
                    slot: role.slot.clone(),
                    candidate,
                    preferred,
                },
            );
        }
    }
    candidates
}

fn count_opt(n: usize) -> Option<String> {
    (n > 0).then(|| n.to_string())
}

fn address_id(namespace: &str, value: impl serde::Serialize) -> String {
    format!("{namespace}-{}", digest(value))
}

#[cfg(test)]
mod tests {
    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::OwnerId;
    use heiko_ui_state::{
        catalog::{Catalog, OwnerCatalog},
        view::RunStatus,
    };

    use super::*;

    fn phone_state() -> RuneShellState {
        let mut state = RuneShellState::default();
        state.window_size = (390.0, 844.0);
        state.set_phone_preview(true);
        let catalog = Catalog {
            owners: Some(OwnerCatalog::new([(
                OwnerId::Personal,
                "heiko-agent",
            )])),
            ..Catalog::default()
        };
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(catalog)),
            0,
        );
        state.select_owner(OwnerId::Personal);
        state
    }

    #[test]
    fn skills_directory_follows_the_workspace_and_leaves_forks_alone() {
        use heiko_ui_plugin::luau::catalog::{Declaration, Nav, PluginOrigin};
        let mut declaration = Declaration::named("heiko-skills");
        declaration.hooks.page = true;
        declaration.owner_nav = Some(Nav {
            label: "Skills".into(),
            icon: "skill".into(),
            page: "library".into(),
        });
        let package = |overridden| Entry {
            name: declaration.name.clone(),
            description: String::new(),
            version: String::new(),
            state: EntryState::Active {
                declaration: declaration.clone().into(),
                app: None,
                origin: PluginOrigin::BuiltIn {
                    setup: None,
                    overridden,
                },
            },
            tests: vec![],
        };
        let agent = heiko_ui_plugin::agents::AgentId::allocate().scope();
        let personal =
            BTreeMap::from([(ENTRY.to_owned(), "heiko-skills".to_owned())]);
        assert_eq!(
            package_params(&package(false), OwnerId::Personal),
            personal
        );
        assert_eq!(package_params(&package(true), agent), personal);
        let library = package_params(&package(false), agent);
        assert_eq!(library["owner"], agent.to_string());
        assert_eq!(library["page"], "library");
    }

    /// A plugin whose page's slug is not the name its entry gives it.
    struct Pages;
    impl heiko_ui_plugin::UiPlugin for Pages {
        type State = ();
        type Data = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "heiko-mcp"
        }

        fn declaration(&self) -> heiko_ui_plugin::Declaration {
            heiko_ui_plugin::Declaration::default()
        }

        fn manifest(&self) -> heiko_ui_plugin::Manifest<Self> {
            heiko_ui_plugin::Manifest::new().contribute(
                points::SIDEBAR_OWNER,
                |_, _| {
                    Some(heiko_ui_plugin::NavEntry::new(
                        "MCP servers",
                        Icon::Plug,
                        heiko_ui_plugin::Link::page("servers"),
                    ))
                },
            )
        }
    }

    #[test]
    fn phone_plugin_page_titles_and_tabs_are_accurate() {
        heiko_ui_state::plugins::install_if_unset(|| {
            heiko_ui_plugin::Registry::new().with(Pages)
        });
        let mut state = phone_state();

        state.navigate_workspace(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(
                ENTRY.to_owned(),
                "heiko-memory".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.title, "Memory");
        assert_eq!(nav.tab, heiko_ui_client::route::Tab::More);

        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-mcp".to_owned(),
            page: "servers".to_owned(),
            params: BTreeMap::from([(
                "owner".to_owned(),
                "personal".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.title, "MCP servers");
        assert_eq!(nav.tab, heiko_ui_client::route::Tab::More);

        state.navigate_workspace(Route::Repositories);
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.tab, heiko_ui_client::route::Tab::More);

        let mut run = RunView::new(
            RunId("retry-after".into()),
            "retry-after",
            "coder",
            "m",
        )
        .in_owner(OwnerId::Personal, "heiko-agent");
        run.status = RunStatus::Running;
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::History(vec![run]),
            0,
        );
        state.navigate_workspace(Route::Run(RunId("retry-after".into())));
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.title, "retry-after");
        assert_eq!(nav.tab, heiko_ui_client::route::Tab::Chats);
        assert!(!nav.has_run_banners);
    }

    #[test]
    fn phone_more_list_excludes_issues_duplicate() {
        let mut state = phone_state();
        state.navigate_workspace(Route::More);
        let route = heiko_ui_client::route::Route::More;
        let list = menu(&state, state.active_owner(), true, 0)
            .more(&route)
            .expect("phone more list");
        assert!(
            !list.rows.iter().any(|row| matches!(
                row.label.as_str(),
                "Conversations" | "Issues"
            )),
            "phone More list must not duplicate the Issues bottom tab"
        );
        assert!(
            list.rows.iter().any(|row| row.label == "Phones"),
            "phone More list must include Phones"
        );
        assert!(
            list.rows
                .iter()
                .filter(|row| matches!(
                    row.id.as_str(),
                    "nav-new-run" | "btn-search"
                ))
                .all(|row| row.detail.is_none()),
            "phone More list must omit desktop keyboard shortcut hints"
        );
    }

    #[test]
    fn plugin_directory_deduplicates_role_candidates_from_package_groups() {
        use heiko_ui_plugin::{Group, PluginInfo};
        use heiko_ui_state::catalog::SlotInfo;

        let mut state = RuneShellState::default();
        let plugin = |name: &str| PluginInfo {
            name: name.to_owned(),
            description: format!("{name} description"),
            group: Group::App,
            page: None,
            reach: Default::default(),
            note: None,
            entries: Vec::new(),
            settings: false,
            ui: true,
            rewrites_keep_transcript: false,
            accent: None,
        };
        let catalog = Catalog {
            plugins: vec![
                plugin("heiko-chatgpt"),
                plugin("heiko-openrouter"),
                plugin("heiko-google"),
                plugin("heiko-phones"),
            ],
            slots: vec![SlotInfo {
                name: "model.provider".to_owned(),
                candidates: vec![
                    "heiko-chatgpt".to_owned(),
                    "heiko-openrouter".to_owned(),
                    "heiko-google".to_owned(),
                ],
            }],
            ..Catalog::default()
        };
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(catalog)),
            0,
        );
        state.navigate_workspace(Route::Plugins);

        let dir = state
            .with_workspace(|ws| capture_plugin_directory(&state, ws))
            .expect("plugins directory");

        let role_names: Vec<&str> = dir
            .rows
            .iter()
            .filter_map(|row| match &row.item {
                PluginDirectoryItem::RoleChoice { candidate, .. } => {
                    Some(candidate.as_str())
                }
                _ => None,
            })
            .collect();
        let package_names: Vec<&str> = dir
            .rows
            .iter()
            .filter_map(|row| match &row.item {
                PluginDirectoryItem::Package { name, .. } => {
                    Some(name.as_str())
                }
                _ => None,
            })
            .collect();

        assert_eq!(
            role_names,
            vec!["heiko-chatgpt", "heiko-openrouter", "heiko-google"]
        );
        assert_eq!(package_names, vec!["heiko-phones"]);
    }

    #[test]
    fn team_sidebar_rows_match_workspace_links_and_spin_when_working() {
        use heiko_ui_plugin::{
            PluginValue,
            agents::{
                Agent,
                AgentId,
                DailyGrant,
                MessageText,
                NAME as AGENTS_PLUGIN,
                Notice,
                NoticeId,
                NoticeKind,
                Overview,
                Settings,
                Status,
            },
        };

        let ceo_id = AgentId::allocate();
        let peer_id = AgentId::allocate();
        let ceo_owner = ceo_id.scope();
        let peer_owner = peer_id.scope();

        let make_agent =
            |id: AgentId, name: &str, status: Status, notices| Agent {
                id,
                name: name.to_owned(),
                purpose: "Help".to_owned(),
                status,
                triggers: Vec::new(),
                used_today: 0,
                grant: DailyGrant {
                    since: 0,
                    tokens: 0,
                },
                queued: 0,
                last: None,
                settings: Settings::default(),
                chat: None,
                secrets: BTreeSet::new(),
                sandbox: None,
                notices,
                scheduled: Vec::new(),
                apps: Vec::new(),
            };

        let mut state = RuneShellState::default();
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (OwnerId::Personal, "Personal"),
                (ceo_owner, "CEO"),
                (peer_owner, "Analyst"),
            ])),
            ..Catalog::default()
        };
        let idle_overview = Overview {
            agents: vec![
                make_agent(ceo_id, "CEO", Status::Waiting, Vec::new()),
                make_agent(
                    peer_id,
                    "Analyst",
                    Status::Waiting,
                    vec![Notice {
                        id: NoticeId::allocate(),
                        at: 1,
                        text: MessageText::try_from("Please review").unwrap(),
                        kind: NoticeKind::Note,
                    }],
                ),
            ],
            ..Overview::default()
        };
        catalog
            .plugin_data
            .insert(AGENTS_PLUGIN.into(), PluginValue::typed(idle_overview));
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(catalog)),
            0,
        );
        state.select_owner(ceo_owner);

        let idle_sidebar = menu(&state, ceo_owner, false, 0).sidebar(false);
        let ceo_row = idle_sidebar
            .rows
            .iter()
            .find(|r| r.label == "CEO")
            .expect("CEO sidebar row");
        let peer_row = idle_sidebar
            .rows
            .iter()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        let issues_row = idle_sidebar
            .rows
            .iter()
            .find(|r| r.id == "nav-issues")
            .expect("Issues sidebar row");

        // Team rows use the exact same Link row kind as Workspace rows.
        assert_eq!(ceo_row.kind, SidebarRowKind::Link { icon: "agent" });
        assert!(ceo_row.selected);
        assert_eq!(peer_row.kind, SidebarRowKind::Link { icon: "agent" });
        assert!(!peer_row.selected);
        assert_eq!(peer_row.detail.as_deref(), Some("1"));
        assert!(matches!(issues_row.kind, SidebarRowKind::Link { .. }));

        // When an agent is working (via Overview Status::Working), its icon
        // switches to "spinner" and the sidebar revision updates.
        let mut working_catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (OwnerId::Personal, "Personal"),
                (ceo_owner, "CEO"),
                (peer_owner, "Analyst"),
            ])),
            ..Catalog::default()
        };
        let working_overview = Overview {
            agents: vec![
                make_agent(ceo_id, "CEO", Status::Working, Vec::new()),
                make_agent(peer_id, "Analyst", Status::Waiting, Vec::new()),
            ],
            ..Overview::default()
        };
        working_catalog
            .plugin_data
            .insert(AGENTS_PLUGIN.into(), PluginValue::typed(working_overview));
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(
                working_catalog,
            )),
            1,
        );

        let working_sidebar = menu(&state, ceo_owner, false, 0).sidebar(false);
        assert_ne!(
            idle_sidebar.revision, working_sidebar.revision,
            "sidebar revision must change when an agent starts working"
        );
        let ceo_working = working_sidebar
            .rows
            .iter()
            .find(|r| r.label == "CEO")
            .expect("CEO sidebar row");
        let peer_idle = working_sidebar
            .rows
            .iter()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        assert_eq!(ceo_working.kind, SidebarRowKind::Link { icon: "spinner" });
        assert_eq!(peer_idle.kind, SidebarRowKind::Link { icon: "agent" });

        // A live running session owned by an agent also triggers the spinner.
        let mut run = RunView::new(
            RunId("peer-live".into()),
            "Check metrics",
            "coder",
            "m",
        )
        .in_owner(peer_owner, "Analyst");
        run.status = RunStatus::Running;
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::History(vec![run]),
            2,
        );
        let live_sidebar = menu(&state, ceo_owner, false, 0).sidebar(false);
        let peer_working = live_sidebar
            .rows
            .iter()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        assert_eq!(peer_working.kind, SidebarRowKind::Link { icon: "spinner" });
    }
}
