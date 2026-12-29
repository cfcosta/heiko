//! Direct-bridge `window.state` capture for Nav, Lists & Discovery screens:
//! `active_work`, `history`, `sidebar`, `phone_drawer`, `phone_navigation`,
//! `inbox_list`, `inbox_preview`, and `plugin_directory`.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::state::nav::{
    ActiveWorkLane,
    ActiveWorkRow,
    ActiveWorkState,
    HistoryRow,
    HistoryState,
    PhoneListState,
    PhoneNavigationState,
    PluginDirectoryItem,
    PluginDirectoryRow,
    PluginDirectoryState,
    SidebarPageState,
    SidebarRow,
    SidebarRowKind,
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
    route::{Route, Tab as WorkspaceTab},
    run_display::RunDisplay,
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Map, Value};

use super::{insert_opt, insert_view};
use crate::{
    RuneShellState,
    format::format_tokens,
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
) {
    let compact = phone_layout(state);
    let (active_work, history, plugin_directory) = state.with_workspace(|ws| {
        (
            capture_active_work(state, ws),
            capture_history(ws, state.history_focus.as_ref()),
            capture_plugin_directory(state, ws),
        )
    });
    insert_opt(map, "active_work", active_work);
    insert_opt(map, "history", history);
    let nav = menu(state, owner, compact, attention);
    insert_opt(map, "phone_list", nav.list(route));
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

fn capture_history(
    workspace: &HeadlessWorkspace,
    focus: Option<&heiko_agent::tool::RunId>,
) -> Option<HistoryState> {
    if workspace.route() != &Route::History {
        return None;
    }
    let catalog = &workspace.synced.catalog;
    let scoped: Vec<_> = workspace.owner_runs().collect();
    let rows: Vec<HistoryRow> = scoped
        .iter()
        .map(|run| {
            let tokens_used = run.context.used.max(run.usage.tokens);
            let subtitle = match &run.checkout {
                None => run.model.clone(),
                Some(id) => {
                    let repository = catalog.checkout_name(id);
                    match catalog
                        .repo_by_id(id)
                        .and_then(|repo| repo.trunk.as_deref())
                    {
                        Some(branch) => {
                            format!("{repository} · {branch} · {}", run.model)
                        }
                        None => format!("{repository} · {}", run.model),
                    }
                }
            };
            HistoryRow {
                id: run.id.0.to_string(),
                title: display(&run.title, 120),
                subtitle: display(&subtitle, 160),
                tokens: format_tokens(tokens_used),
                status: RunDisplay::of(run).word(),
            }
        })
        .collect();
    let anchor_index =
        focus.and_then(|id| scoped.iter().position(|run| &run.id == id));
    Some(HistoryState {
        revision: digest((
            workspace.owner,
            scoped.iter().map(|run| &run.id).collect::<Vec<_>>(),
        )),
        anchor_index,
        rows,
    })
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
            SidebarTarget::Owner(id) => {
                (SidebarRowKind::Owner, self.owner == *id)
            }
            SidebarTarget::Search => (
                SidebarRowKind::Link { icon: icon.name() },
                self.state.overlay.is_search(),
            ),
            SidebarTarget::Route(route) => {
                let selected = match route {
                    Route::Inbox { .. } => {
                        matches!(self.route, Route::Inbox { .. })
                    }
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
            let id = address_id(
                "nav-page",
                heiko_ui_client::route::Route::from(&target),
            );
            self.link(
                section,
                &id,
                &entry.label,
                entry.icon,
                SidebarTarget::Route(target),
                entry.detail,
            );
        }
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
                !focused || matches!(s, Team | Main | Activity | Apps)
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

    fn list(
        &self,
        route: &heiko_ui_client::route::Route,
    ) -> Option<PhoneListState> {
        use Section::*;
        use heiko_ui_client::route::Route as Screen;
        let (kind, key, sections): (_, _, &[Section]) = match route {
            Screen::Runs => ("runs", "phone-runs", &[Sessions]),
            Screen::More if phone_layout(self.state) => {
                ("more", "phone-more", &[Apps, Activity, Extra, Footer])
            }
            Screen::More => ("more", "phone-more", &[Extra, Footer, Devices]),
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
        Some(PhoneListState {
            kind,
            page: page(key, self.owner, rows, vec![]),
        })
    }
}

fn page(
    key: &str,
    owner: OwnerId,
    rows: Vec<SidebarRow>,
    footer_rows: Vec<SidebarRow>,
) -> SidebarPageState {
    let ids = rows
        .iter()
        .chain(&footer_rows)
        .map(|r| &r.id)
        .collect::<Vec<_>>();
    SidebarPageState {
        revision: digest((key, owner, ids)),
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
    m.heading(Team, "heading-team", "Team");
    let (work, repos) = state.with_workspace(|ws| {
        let mut notices: BTreeMap<_, _> =
            super::super::plugin_helpers::read_overview(ws)
                .into_iter()
                .flat_map(|overview| overview.notice_agents(OwnerId::Personal))
                .map(|agent| {
                    (agent.id.scope(), agent.notices.len().to_string())
                })
                .collect();
        for (id, entry) in ws.synced.catalog.owners() {
            let key = address_id("nav-owner", id);
            m.link(
                Team,
                &key,
                &entry.name,
                Icon::Agent,
                SidebarTarget::Owner(id),
                notices.remove(&id),
            );
        }
        let work = active_work_runs(ws);
        let waiting = work
            .iter()
            .filter(|r| r.lane == ActiveLane::NeedsYou)
            .count();
        (
            if waiting == 0 { work.len() } else { waiting },
            ws.synced.catalog.listed().count(),
        )
    });
    m.extensions(Team, contributions_by(state, points::SIDEBAR, &AtApp));
    m.heading(Main, "heading-owner", "Workspace");
    m.extensions(Apps, contributions_by(state, points::OWNER_APPS, &owner));
    m.link(
        Main,
        "nav-inbox",
        "Inbox",
        Icon::Target,
        Go(Route::inbox()),
        count_opt(attention),
    );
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
        Some("Ctrl+K".into()),
    );
    if !compact && owner.agent().is_some() {
        m.link(
            Main,
            "nav-conversations",
            "Conversations",
            Icon::Chat,
            Go(Route::Runs),
            None,
        );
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
        Some("Ctrl+N".into()),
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
        Footer,
        "nav-history",
        "History",
        Icon::History,
        Go(Route::History),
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
    state.with_workspace(|ws| {
        for (index, run) in ws
            .synced
            .runs
            .iter()
            .filter(|r| r.owner == owner)
            .enumerate()
        {
            if index == 0 {
                m.heading(Sessions, "heading-runs", "Runs");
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

fn phone_tab_for_route(route: &Route) -> &'static str {
    if route.issues_graph().is_some() {
        return "issues";
    }
    match route {
        Route::Plugin { .. } | Route::Repositories => "more",
        _ => match route.tab() {
            WorkspaceTab::Inbox => "inbox",
            WorkspaceTab::Issues => "issues",
            WorkspaceTab::Runs => "runs",
            WorkspaceTab::More => "more",
        },
    }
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
                ws.can_go_back()
                    || matches!(ws.route(), Route::Inbox { item: Some(_), .. }),
                name,
                ws.pairing.unsent.len(),
                active,
                heiko_ui_client::route::Route::from(ws.route()),
            )
        });
    let tab_str = phone_tab_for_route(&ws_route);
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
            tab_str,
            &owner_name,
            back,
            attention,
            unsent,
            details,
            has_run_banners,
        )),
        title,
        tab: tab_str,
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
    push_directory_role_rows(workspace, &mut rows);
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

    let packages: Vec<_> =
        directory_packages(catalog, workspace.owner).collect();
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

    let can_write = super::plugin_details::source(catalog).is_ok();
    Some(PluginDirectoryState {
        revision: digest(&rows.ids),
        count: rows.values.len(),
        start: 0,
        rows: rows.values,
        can_write,
        built_in_count,
        user_count,
        compact: state.is_compact(),
    })
}

fn push_directory_role_rows(
    workspace: &HeadlessWorkspace,
    rows: &mut DirectoryRows,
) {
    let roles = plugin_roles(workspace);
    let title_policy = workspace
        .synced
        .catalog
        .luau()
        .and_then(|o| o.title_policy.as_ref())
        .filter(|p| !p.candidates.is_empty() || p.preferred.is_some());
    if !roles.is_empty() || title_policy.is_some() {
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
    if let Some(policy) = title_policy {
        rows.heading("Luau title policy");
        if policy.effective.is_none() {
            rows.push(
                "title-policy-unavailable".into(),
                PluginDirectoryItem::Message {
                    text: "Preferred title policy is unavailable.".to_owned(),
                },
            );
        }
        for package in &policy.candidates {
            let preferred = policy.effective.as_ref() == Some(package);
            rows.push(
                digest(("title-policy", &package)),
                PluginDirectoryItem::TitleChoice {
                    package: package.clone(),
                    preferred,
                },
            );
        }
        if policy.preferred.is_some() {
            rows.push(
                "title-policy-reset".into(),
                PluginDirectoryItem::TitleReset,
            );
        }
    }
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

    #[test]
    fn phone_plugin_page_titles_and_tabs_are_accurate() {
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
        assert_eq!(nav.tab, "more");

        state.navigate_workspace(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([(
                ENTRY.to_owned(),
                "heiko-suggestions".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.title, "Suggestions");
        assert_eq!(nav.tab, "more");

        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-mcp".to_owned(),
            page: "servers".to_owned(),
            params: BTreeMap::from([(
                "owner".to_owned(),
                "personal".to_owned(),
            )]),
        });
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.title, "Servers");
        assert_eq!(nav.tab, "more");

        state.navigate_workspace(Route::Plugin {
            plugin: MANAGER.to_owned(),
            page: MANAGER_PAGE.to_owned(),
            params: BTreeMap::from([
                (ENTRY.to_owned(), "heiko-issues".to_owned()),
                ("page".to_owned(), "board".to_owned()),
                ("view".to_owned(), "graph".to_owned()),
                ("owner".to_owned(), "personal".to_owned()),
            ]),
        });
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.tab, "issues");

        state.navigate_workspace(Route::Repositories);
        let nav = capture_phone_navigation(&state, 0);
        assert_eq!(nav.tab, "more");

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
        assert_eq!(nav.tab, "runs");
        assert!(!nav.has_run_banners);
    }

    #[test]
    fn phone_more_list_excludes_issues_duplicate() {
        let mut state = phone_state();
        state.navigate_workspace(Route::More);
        let route = heiko_ui_client::route::Route::More;
        let list = menu(&state, state.active_owner(), true, 0)
            .list(&route)
            .expect("phone more list");
        assert!(
            !list
                .page
                .rows
                .iter()
                .any(|row| row.label.eq_ignore_ascii_case("Issues")),
            "phone More list must not duplicate the Issues bottom tab"
        );
    }
}
