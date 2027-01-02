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
    agents::{apps::App, chat::AppChat},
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
        in_app_chat,
        phone_layout,
    },
};

const ACTIVE_WORK_MAX_ROWS: usize = 64;
pub(in crate::shell::luau_root) use heiko_ui_plugin::luau::catalog::{
    MANAGER,
    MANAGER_PAGE,
    PAGE_PARAM,
};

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
    let nav = menu(state, owner, compact);
    insert_opt(map, "more", nav.more(route));
    let sidebar = nav.sidebar();
    let sizes = tab_sizes(state, width);
    let tabs: Vec<TabState> = open_tabs(state)
        .into_iter()
        .map(|(_, tab)| TabState {
            size: sizes.filter(|_| tab.selected),
            ..tab
        })
        .collect();
    if compact {
        insert_view(map, "phone_drawer", sidebar);
        insert_view(
            map,
            "phone_navigation",
            capture_phone_navigation(state, attention),
        );
    } else {
        insert_view(map, "sidebar", sidebar);
    }
    insert_opt(map, "tabs", (!tabs.is_empty()).then_some(tabs));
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
    /// The app in whose chat it answers.
    app: Option<&'a App>,
    lane: ActiveLane,
    unread: usize,
    display: RunDisplay,
}

fn active_work_runs(workspace: &HeadlessWorkspace) -> Vec<ActiveRunRow<'_>> {
    let synced = &workspace.synced;
    let overview = super::super::plugin_helpers::read_overview(workspace);
    let mut rows = Vec::new();
    for (id, owner) in synced.catalog.owners() {
        for run in &synced.runs {
            if run.owner != id
                || run.ending.is_some()
                || synced.is_closed(&run.id)
            {
                continue;
            }
            let app = overview.and_then(|all| all.app_of(&run.id));
            // What it said is in the app, which marks it until it is seen.
            if app.is_some() && !run.status.is_live() {
                continue;
            }
            let unread = if app.is_some() {
                0
            } else {
                workspace.unread(run)
            };
            let display = RunDisplay::of(run);
            rows.push(ActiveRunRow {
                run,
                app,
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
                    title: display(
                        item.app.map_or(&run.title, |app| app.view.title()),
                        200,
                    ),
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
    let scoped: Vec<_> = workspace
        .owner_runs()
        .filter(|run| !in_app_chat(workspace, &run.id))
        .collect();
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
                    None => "Chat".into(),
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

/// The sessions that the sidebar lists.
const RECENT_RUNS: usize = 6;

struct AppEntry {
    route: Route,
    label: String,
    /// What others wrote in its chat since the person last looked.
    unseen: usize,
    /// The agent that works on it now.
    agent: Option<String>,
}

impl AppEntry {
    fn kind(&self) -> SidebarRowKind {
        SidebarRowKind::App {
            agent: self.agent.clone(),
        }
    }
}

/// The owners with an agent or a run at work.
fn working_owners(workspace: &HeadlessWorkspace) -> BTreeSet<OwnerId> {
    super::super::plugin_helpers::read_overview(workspace)
        .into_iter()
        .flat_map(|overview| &overview.agents)
        .filter(|agent| {
            matches!(agent.status, heiko_ui_plugin::agents::Status::Working)
        })
        .map(|agent| agent.id.scope())
        .chain(
            active_work_runs(workspace)
                .iter()
                .filter(|r| matches!(r.display, RunDisplay::Working { .. }))
                .map(|r| r.run.owner),
        )
        .collect()
}

/// The chat of the app that `route` shows.
fn chat_at<'a>(
    workspace: &'a HeadlessWorkspace,
    route: &Route,
) -> Option<&'a AppChat> {
    let Route::Plugin { params, .. } = route else {
        return None;
    };
    let id = params.get("app")?;
    super::super::plugin_helpers::read_overview(workspace)?
        .chats
        .iter()
        .find(|chat| chat.app.as_str() == id)
}

/// Opens the app in whose chat the session `run` answers.
pub(in crate::shell::luau_root) fn app_route(
    state: &RuneShellState,
    run: &heiko_agent::tool::RunId,
) -> Option<Route> {
    apps(state).into_iter().map(|app| app.route).find(|route| {
        state.with_workspace(|ws| {
            chat_at(ws, route).is_some_and(|chat| chat.sessions.contains(run))
        })
    })
}

pub(in crate::shell::luau_root) enum Place {
    Owner(OwnerId),
    Route(Route),
}

/// Where a link of an app leads. An agent or an app that is gone leads
/// nowhere.
pub(in crate::shell::luau_root) fn place(
    state: &RuneShellState,
    to: &heiko_ui_plugin::agents::apps::Destination,
) -> Option<Place> {
    use heiko_ui_plugin::agents::apps::Destination as To;
    Some(Place::Route(match to {
        To::Repositories => Route::Repositories,
        To::Phones => crate::shell::phones_route(phone_layout(state)),
        To::Plugins => Route::Plugins,
        To::Models => Route::Models,
        To::Issues => Route::board(),
        To::ActiveWork => Route::Active,
        To::Session(run) => Route::Run(run.clone()),
        To::App(id) => {
            apps(state)
                .into_iter()
                .map(|app| app.route)
                .find(|route| {
                    matches!(route, Route::Plugin { params, .. }
                    if params.get("app").map(String::as_str) == Some(id.as_str()))
                })?
        }
        To::Agent(name) => {
            return state.with_workspace(|ws| {
                super::super::plugin_helpers::read_overview(ws)?
                    .agents
                    .iter()
                    .find(|agent| agent.name.as_str() == name.as_str())
                    .map(|agent| Place::Owner(OwnerId::Agent(agent.id)))
            });
        }
    }))
}

/// Every app, whichever agent is selected.
fn apps(state: &RuneShellState) -> Vec<AppEntry> {
    contributions_by(state, points::APPS, &AtApp)
        .into_iter()
        .map(|(plugin, entry)| {
            let route = link_to_route(state, plugin, entry.to);
            let unseen = state.with_workspace(|ws| {
                let chat = chat_at(ws, &route)?;
                Some(chat.unseen().count())
            });
            AppEntry {
                route,
                label: display(&entry.label, 100),
                unseen: unseen.unwrap_or_default(),
                agent: entry.detail.map(|name| display(&name, 100)),
            }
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
    if tabs.iter().len() == 0 {
        return Vec::new();
    }
    let apps = apps(state);
    tabs.iter()
        .filter_map(|thing| {
            let route = thing.route();
            let (title, kind) = match thing {
                Thing::App { .. } => {
                    let app = apps.iter().find(|app| app.route == route)?;
                    (app.label.clone(), app.kind())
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
                row: row_of(&route),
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
    Some(if width >= TWO_HALVES && !phone_layout(state) {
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
    /// The chat of the agent on show.
    Chat,
    Owner(OwnerId),
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Apps,
    Runs,
    Places,
    Team,
    Footer,
}

struct Menu<'a> {
    state: &'a RuneShellState,
    owner: OwnerId,
    route: Route,
    items: Vec<(Section, SidebarRow)>,
    actions: BTreeMap<String, SidebarTarget>,
}

impl Menu<'_> {
    fn row(
        &mut self,
        section: Section,
        id: String,
        label: &str,
        kind: SidebarRowKind,
        target: SidebarTarget,
        detail: Option<String>,
    ) {
        let selected = match &target {
            SidebarTarget::Owner(id) => {
                self.owner == *id && self.route == Route::Home
            }
            SidebarTarget::Search => self.state.overlay.is_search(),
            SidebarTarget::Chat => false,
            SidebarTarget::Route(route) => match route {
                Route::Issues { .. } => matches!(
                    self.route,
                    Route::Issues { .. } | Route::Issue { .. }
                ),
                Route::Pair(_) => matches!(self.route, Route::Pair(_)),
                Route::Repositories => {
                    self.route == Route::Repositories
                        || self.state.with_workspace(|ws| ws.is_setup_import())
                }
                Route::Models => matches!(
                    self.route,
                    Route::Models | Route::Accounts | Route::Connect
                ),
                Route::Plugins => {
                    self.route == Route::Plugins || is_plugin_entry(&self.route)
                }
                _ => self.route == *route || same_package(route, &self.route),
            },
        };
        if self.actions.insert(id.clone(), target).is_none() {
            self.items.push((
                section,
                SidebarRow {
                    id,
                    label: display(label, 120),
                    detail,
                    selected,
                    kind,
                },
            ));
        }
    }

    fn link(
        &mut self,
        section: Section,
        id: &str,
        label: &str,
        icon: Icon,
        route: Route,
        detail: Option<String>,
    ) {
        self.row(
            section,
            id.into(),
            label,
            SidebarRowKind::Link { icon: icon.name() },
            SidebarTarget::Route(route),
            detail,
        );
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
            let page = link_to_route(self.state, plugin, entry.to);
            self.link(
                section,
                &page_id(&page),
                &entry.label,
                entry.icon,
                page,
                entry.detail,
            );
        }
    }

    fn groups(&self, sections: &[Section]) -> Vec<Vec<SidebarRow>> {
        sections
            .iter()
            .map(|section| {
                self.items
                    .iter()
                    .filter(|(s, _)| s == section)
                    .map(|(_, row)| row.clone())
                    .collect::<Vec<_>>()
            })
            .filter(|rows| !rows.is_empty())
            .collect()
    }

    fn page(&self, sections: &[Section], footer: bool) -> SidebarPageState {
        let groups = self.groups(sections);
        let footer = if footer {
            self.groups(&[Section::Footer]).concat()
        } else {
            Vec::new()
        };
        SidebarPageState {
            revision: digest((self.owner, &groups, &footer)),
            groups,
            footer,
        }
    }

    fn sidebar(&self) -> SidebarPageState {
        use Section::*;
        self.page(&[Apps, Runs, Places, Team], true)
    }

    fn more(
        &self,
        route: &heiko_ui_client::route::Route,
    ) -> Option<SidebarPageState> {
        use Section::*;
        matches!(route, heiko_ui_client::route::Route::More).then(|| {
            let mut page = self.page(&[Apps, Places, Footer], false);
            if phone_layout(self.state) {
                // They have tabs of their own on a phone.
                for rows in &mut page.groups {
                    rows.retain(|row| {
                        row.id != "nav-issues" && row.id != "nav-conversations"
                    });
                }
            }
            page
        })
    }
}

/// The package whose own page `route` shows.
fn package_page(route: &Route) -> Option<&str> {
    match route {
        Route::Plugin {
            plugin,
            page,
            params,
        } if plugin == MANAGER
            && page == MANAGER_PAGE
            && params.contains_key(PAGE_PARAM) =>
        {
            params.get(ENTRY).map(String::as_str)
        }
        _ => None,
    }
}

/// One memory is still Memory: a page deeper in a package keeps the row
/// that leads to the package.
fn same_package(row: &Route, shown: &Route) -> bool {
    package_page(row).is_some_and(|name| package_page(shown) == Some(name))
}

/// The list of your plugins, or the settings of one of them.
fn is_plugin_entry(route: &Route) -> bool {
    matches!(route, Route::Plugin { plugin, page, .. }
        if plugin == MANAGER && page == MANAGER_PAGE)
        && package_page(route).is_none()
}

fn page_id(page: &Route) -> String {
    address_id("nav-page", heiko_ui_client::route::Route::from(page))
}

/// The id of the row that leads to an app or a run.
fn row_of(route: &Route) -> String {
    match route.run() {
        Some(run) => address_id("nav-run", run.0.as_ref()),
        None => page_id(route),
    }
}

fn menu(state: &RuneShellState, owner: OwnerId, compact: bool) -> Menu<'_> {
    use Section::*;
    use SidebarTarget::Route as Go;
    let mut m = Menu {
        state,
        owner,
        route: state.with_workspace(|ws| ws.route().clone()),
        items: Vec::new(),
        actions: BTreeMap::new(),
    };
    // Their buttons are at the top of the window.
    m.actions.insert("btn-search".into(), SidebarTarget::Search);
    m.actions.insert("btn-chat".into(), SidebarTarget::Chat);
    let working = state.with_workspace(working_owners);
    let apps = apps(state);
    for app in apps {
        m.row(
            Apps,
            page_id(&app.route),
            &app.label,
            app.kind(),
            Go(app.route),
            count_opt(app.unseen),
        );
    }
    let (work, repos) = state.with_workspace(|ws| {
        let overview = super::super::plugin_helpers::read_overview(ws);
        let mut notices: BTreeMap<_, _> = overview
            .into_iter()
            .flat_map(|overview| overview.notice_agents(OwnerId::Nobody))
            .map(|agent| (agent.id.scope(), agent.notices.len().to_string()))
            .collect();
        // An agent's conversation is the agent itself, further down.
        let chat = overview
            .and_then(|overview| overview.owner(owner))
            .and_then(|agent| agent.chat.as_deref());
        for run in ws
            .owner_runs()
            .filter(|run| Some(run.id.0.as_ref()) != chat)
            .filter(|run| !in_app_chat(ws, &run.id))
            .take(RECENT_RUNS)
        {
            m.row(
                Runs,
                row_of(&Route::Run(run.id.clone())),
                &run.title,
                SidebarRowKind::Run {
                    status: RunDisplay::of(run).word(),
                },
                Go(Route::Run(run.id.clone())),
                None,
            );
        }
        for (id, entry) in ws.synced.catalog.owners() {
            m.row(
                Team,
                address_id("nav-owner", id),
                &entry.name,
                SidebarRowKind::Agent {
                    working: working.contains(&id),
                },
                SidebarTarget::Owner(id),
                notices.remove(&id),
            );
        }
        let work = active_work_runs(ws);
        let lane = |lane| work.iter().filter(|r| r.lane == lane).count();
        let waiting = lane(ActiveLane::NeedsYou);
        (
            if waiting == 0 {
                lane(ActiveLane::Working)
            } else {
                waiting
            },
            ws.synced.catalog.listed().count(),
        )
    });
    m.extensions(Team, contributions_by(state, points::SIDEBAR, &AtApp));
    m.link(
        Places,
        "nav-issues",
        "Issues",
        Icon::Issue,
        Route::board(),
        None,
    );
    m.link(
        Places,
        "nav-active",
        "Active work",
        Icon::Runs,
        Route::Active,
        count_opt(work),
    );
    m.link(
        Places,
        "nav-conversations",
        "Conversations",
        Icon::Chat,
        Route::Conversations,
        None,
    );
    m.link(
        Places,
        "nav-repositories",
        "Repositories",
        Icon::Repo,
        Route::Repositories,
        count_opt(repos),
    );
    m.extensions(
        Places,
        contributions_by(state, points::SIDEBAR_OWNER, &owner),
    );
    m.link(
        Footer,
        "nav-plugins",
        "Plugins",
        Icon::Puzzle,
        Route::Plugins,
        None,
    );
    m.link(
        Footer,
        "nav-pairing",
        "Phones",
        Icon::Phone,
        crate::shell::phones_route(compact),
        None,
    );
    m.link(
        Footer,
        "nav-models",
        "Models and accounts",
        Icon::Settings,
        Route::Models,
        None,
    );
    m.extensions(Footer, contributions_by(state, points::EVERYWHERE, &AtApp));
    m
}

pub(in crate::shell::luau_root) fn destination(
    state: &RuneShellState,
    row: &str,
) -> Option<SidebarTarget> {
    menu(state, state.active_owner(), phone_layout(state))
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
    let mut nav_entries = contributions_by(state, points::APPS, &AtApp);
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
        // The page of an agent is its chat.
        Route::Home if owner_name.is_some() => {
            owner_name.clone().unwrap_or_default()
        }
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

/// Built-ins with both an app page and an owner library must open the same page from Plugins as from the workspace's sidebar.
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
                heiko_ui_plugin::sample::CEO,
                "heiko-agent",
            )])),
            ..Catalog::default()
        };
        state.apply_host_update(
            &heiko_ui_state::update::HostUpdate::Catalog(Box::new(catalog)),
            0,
        );
        state.select_owner(heiko_ui_plugin::sample::CEO);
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
        let app =
            BTreeMap::from([(ENTRY.to_owned(), "heiko-skills".to_owned())]);
        assert_eq!(package_params(&package(false), OwnerId::Nobody), app);
        assert_eq!(package_params(&package(true), agent), app);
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
                "agent-0199b283-f06a-722b-8c75-476700ee1000".to_owned(),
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
        .in_owner(heiko_ui_plugin::sample::CEO, "heiko-agent");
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
        let list = menu(&state, state.active_owner(), true)
            .more(&route)
            .expect("phone more list");
        let labels: Vec<_> =
            list.groups.iter().flatten().map(|r| &*r.label).collect();
        assert!(!labels.contains(&"Issues"), "{labels:?}");
        assert!(!labels.contains(&"Conversations"), "{labels:?}");
        assert!(labels.contains(&"Phones"), "{labels:?}");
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
    fn team_rows_say_who_works() {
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
            };

        let mut state = RuneShellState::default();
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (heiko_ui_plugin::sample::CEO, "ceo"),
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

        let idle_sidebar = menu(&state, ceo_owner, false).sidebar();
        let ceo_row = idle_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.label == "CEO")
            .expect("CEO sidebar row");
        let peer_row = idle_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        let issues_row = idle_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.id == "nav-issues")
            .expect("Issues sidebar row");

        assert_eq!(ceo_row.kind, SidebarRowKind::Agent { working: false });
        assert!(ceo_row.selected);
        assert_eq!(peer_row.kind, SidebarRowKind::Agent { working: false });
        assert!(!peer_row.selected);
        assert_eq!(peer_row.detail.as_deref(), Some("1"));
        assert!(matches!(issues_row.kind, SidebarRowKind::Link { .. }));

        // When an agent is working (via Overview Status::Working), its
        // eyes open and the sidebar revision updates.
        let mut working_catalog = Catalog {
            owners: Some(OwnerCatalog::new([
                (heiko_ui_plugin::sample::CEO, "ceo"),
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

        let working_sidebar = menu(&state, ceo_owner, false).sidebar();
        assert_ne!(
            idle_sidebar.revision, working_sidebar.revision,
            "sidebar revision must change when an agent starts working"
        );
        let ceo_working = working_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.label == "CEO")
            .expect("CEO sidebar row");
        let peer_idle = working_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        assert_eq!(ceo_working.kind, SidebarRowKind::Agent { working: true });
        assert_eq!(peer_idle.kind, SidebarRowKind::Agent { working: false });

        // A live running session owned by an agent also opens its eyes.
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
        let live_sidebar = menu(&state, ceo_owner, false).sidebar();
        let peer_working = live_sidebar
            .groups
            .iter()
            .flatten()
            .find(|r| r.label == "Analyst")
            .expect("Analyst sidebar row");
        assert_eq!(peer_working.kind, SidebarRowKind::Agent { working: true });
    }
}
