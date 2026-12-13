//! Builds a scoped sidebar index without projecting any run transcript data.

use std::collections::{BTreeMap, HashSet};

use heiko_crdt::canonical::{hash_value, hex_encode};
use heiko_ui_client::{
    phone_navigation::ListKind,
    plan::{MAX_VIRTUAL_ROWS, VirtualViewport},
    route::Route as ClientRoute,
    sidebar::{Action, Binding, Kind, Row, Sidebar},
};
use heiko_ui_plugin::points::{self, AtApp, AtProject};
use heiko_ui_state::{
    project_workspace::WorkspaceSidebarIndicator,
    route::{IssuesView, Route},
};

use crate::{
    RuneShellState,
    plugins::{contributions_by, link_to_route},
    shell::client_page::PageEntry,
    state::{RunSummary, ShellAction, ShellRoute},
};

pub(super) const KEY: &str = "desktop-sidebar";
pub(super) const DRAWER_KEY: &str = "phone-sidebar";
pub(super) const BRAND: &str = "native/sidebar-brand";
pub(super) const PICKER: &str = "native/project-picker";

#[derive(Debug)]
pub(super) enum Target {
    Shell(ShellRoute),
    Workspace(Route),
    Listed(PageEntry),
    Run { id: String, grouped: bool },
    Search,
    Project(String),
}

impl Target {
    pub(super) fn apply(self, state: &mut RuneShellState, toggle: bool) {
        match self {
            Self::Shell(route) => state.apply(ShellAction::Navigate(route)),
            Self::Workspace(route) => state.navigate_workspace(route),
            Self::Listed(entry) => {
                let _ = state.open_listed_client_page(entry);
            }
            Self::Run { id, .. } if toggle => {
                state.apply(ShellAction::ToggleRunTree(id));
            }
            Self::Run { id, .. } => {
                state.apply(ShellAction::Navigate(ShellRoute::Run(id)));
            }
            Self::Search => state.apply(ShellAction::OpenSearch),
            Self::Project(id) => state.apply(ShellAction::SelectProject(id)),
        }
    }
}

pub(super) struct Index {
    rows: Vec<(Row, Option<Target>)>,
    ids: HashSet<String>,
    revision: String,
}

impl Index {
    fn empty() -> Self {
        Self {
            rows: Vec::new(),
            ids: HashSet::new(),
            revision: String::new(),
        }
    }

    pub(super) fn capture(
        state: &RuneShellState,
        project: Option<&str>,
        pages: &[PageEntry],
        compact: bool,
    ) -> Self {
        let mut index = Self::empty();
        if compact && !state.projects.is_empty() {
            index.heading("heading-projects", "Projects");
            for entry in &state.projects {
                index.link(
                    &address_id("nav-project", &entry.id),
                    &entry.name,
                    None,
                    project == Some(entry.id.as_str()),
                    Target::Project(entry.id.clone()),
                );
            }
        }
        let (route, work) = state.with_workspace(|ws| {
            let work = ws.active_work();
            (
                ws.route().clone(),
                if work.needs_you() > 0 {
                    work.needs_you()
                } else {
                    work.len()
                },
            )
        });
        index.shell(
            state,
            "nav-new-run",
            "New run",
            Some("Ctrl+N".into()),
            ShellRoute::NewRun,
        );
        index.link(
            "btn-search",
            "Search",
            Some("Ctrl+K".into()),
            state.overlay.is_search(),
            Target::Search,
        );
        index.shell(
            state,
            "nav-inbox",
            "Inbox",
            count(state.attention_count()),
            ShellRoute::Inbox,
        );
        index.shell(
            state,
            "nav-active",
            "Active work",
            count(work),
            ShellRoute::Active,
        );
        index.heading("heading-runs", "Runs");
        index.runs(state, project);

        if let Some(project) = project {
            index.heading("heading-project", "Project");
            let workspace_status =
                state.active_workspace_sidebar_indicator().map(|value| {
                    match value {
                        WorkspaceSidebarIndicator::Conflict => "Conflict",
                        WorkspaceSidebarIndicator::Dirty => "Modified",
                    }
                    .to_owned()
                });
            index.shell(
                state,
                "nav-workspace",
                "Workspace",
                workspace_status,
                ShellRoute::Workspace,
            );
            index.shell(
                state,
                "nav-repositories",
                "Repositories",
                count(state.repositories.len()),
                ShellRoute::Repositories,
            );
            index.link(
                "nav-issues",
                "Issues",
                None,
                matches!(route, Route::Issues { .. } | Route::Issue { .. }),
                Target::Workspace(Route::Issues {
                    view: IssuesView::Board,
                    column: None,
                    filters: Default::default(),
                }),
            );
            for (plugin, entry) in contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: project.into(),
                },
            ) {
                if !entry.label.eq_ignore_ascii_case("Issues") {
                    let target = link_to_route(state, plugin, entry.to);
                    index.link(
                        &address_id(
                            "nav-plugin",
                            (
                                plugin,
                                heiko_ui_client::route::Route::from(&target),
                            ),
                        ),
                        &entry.label,
                        entry.detail,
                        route == target,
                        Target::Workspace(target),
                    );
                }
            }
        }
        for entry in pages {
            let selected = matches!(&route, Route::Plugin { plugin, page, params }
                if plugin == entry.address.package.as_str() && page == entry.address.page.as_str()
                    && params == &entry.address.params);
            index.link(
                &address_id("nav-client-page", &entry.address),
                &entry.title,
                None,
                selected,
                Target::Listed(entry.clone()),
            );
        }

        index.shell(state, "nav-plugins", "Plugins", None, ShellRoute::Plugins);
        index.shell(state, "nav-history", "History", None, ShellRoute::History);
        if !compact
            && let Some(page) = heiko_ui_state::plugins::registry()
                .get("heiko-phones")
                .and_then(|plugin| {
                    plugin.pages().first().map(|page| page.name.to_owned())
                })
        {
            index.link("nav-pairing", "Phones", None, matches!(&route, Route::Plugin { plugin, .. } if plugin == "heiko-phones"), Target::Workspace(Route::Plugin {
                plugin: "heiko-phones".into(),
                page,
                params: Default::default(),
            }));
        } else {
            index.shell(
                state,
                "nav-pairing",
                "Phones",
                None,
                ShellRoute::Pairing,
            );
        }
        index.shell(
            state,
            "nav-models",
            "Models and accounts",
            None,
            ShellRoute::Models,
        );
        for (plugin, entry) in
            contributions_by(state, points::EVERYWHERE, &AtApp)
        {
            if !entry.label.eq_ignore_ascii_case("Phones") {
                let target = link_to_route(state, plugin, entry.to);
                index.link(
                    &address_id(
                        "nav-app",
                        (plugin, heiko_ui_client::route::Route::from(&target)),
                    ),
                    &entry.label,
                    entry.detail,
                    route == target,
                    Target::Workspace(target),
                );
            }
        }

        index.finish(if compact { DRAWER_KEY } else { KEY }, project);
        index
    }

    pub(super) fn phone_body(
        state: &RuneShellState,
        kind: ListKind,
        project: Option<&str>,
        pages: &[PageEntry],
    ) -> Self {
        let mut index = Self::empty();
        match kind {
            ListKind::Runs => {
                for run in &state.runs {
                    if project == Some(run.project_id.as_str()) {
                        index.run(state, run, false, None);
                    }
                }
            }
            ListKind::More => index.more_links(state, project, pages),
        }
        index.finish(kind.key(), project);
        index
    }

    fn more_links(
        &mut self,
        state: &RuneShellState,
        project: Option<&str>,
        pages: &[PageEntry],
    ) {
        for (label, route) in [
            ("Active work", Route::Active),
            ("Workspace", Route::Workspace),
            ("Repositories", Route::Repositories),
            ("Plugins", Route::Plugins),
            ("History", Route::History),
            ("Models and accounts", Route::Models),
        ] {
            self.more_link(
                ClientRoute::from(&route),
                label,
                None,
                Target::Workspace(route),
            );
        }
        for entry in pages {
            self.more_link(
                ClientRoute::Plugin {
                    address: entry.address.clone(),
                },
                &entry.title,
                None,
                Target::Listed(entry.clone()),
            );
        }
        if let Some(project) = project {
            for (plugin, link) in contributions_by(
                state,
                points::SIDEBAR_PROJECT,
                &AtProject {
                    project: project.into(),
                },
            ) {
                let route = link_to_route(state, plugin, link.to);
                self.more_link(
                    ClientRoute::from(&route),
                    &link.label,
                    link.detail,
                    Target::Workspace(route),
                );
            }
        }
        for (plugin, link) in
            contributions_by(state, points::EVERYWHERE, &AtApp)
        {
            let route = link_to_route(state, plugin, link.to);
            self.more_link(
                ClientRoute::from(&route),
                &link.label,
                link.detail,
                Target::Workspace(route),
            );
        }
    }

    fn more_link(
        &mut self,
        route: ClientRoute,
        label: &str,
        detail: Option<String>,
        target: Target,
    ) {
        self.link(&address_id("more", &route), label, detail, false, target);
    }

    fn finish(&mut self, source: &str, project: Option<&str>) {
        // Hash identity, order and target authority, independently of selection,
        // status details and mutable labels that change during ordinary repaint.
        let identity: Vec<_> = self
            .rows
            .iter()
            .map(|(row, target)| {
                let install = match target {
                    Some(Target::Listed(entry)) => {
                        Some(format!("{:?}", entry.mount))
                    }
                    _ => None,
                };
                (&row.id, install)
            })
            .collect();
        self.revision = digest((source, project, identity));
    }

    pub(super) fn view(&self, viewport: Option<&VirtualViewport>) -> Sidebar {
        let count = self.rows.len();
        let anchor_index = viewport
            .filter(|view| view.revision != self.revision)
            .and_then(|view| view.anchor.as_ref())
            .and_then(|anchor| {
                self.rows.iter().position(|(row, _)| row.id == anchor.0)
            });
        let first = anchor_index
            .or_else(|| viewport.map(|view| view.start))
            .unwrap_or_default()
            .min(count.saturating_sub(1));
        let visible = viewport.map_or(24, |view| {
            view.end_exclusive.saturating_sub(view.start).max(1)
        });
        let overscan = visible.div_ceil(2).min(24);
        let start = first.saturating_sub(overscan);
        let length = visible
            .saturating_add(2 * overscan)
            .min(MAX_VIRTUAL_ROWS)
            .min(count - start);
        Sidebar {
            revision: self.revision.clone(),
            count,
            start,
            anchor_index,
            rows: self.rows[start..start + length]
                .iter()
                .map(|(row, _)| row.clone())
                .collect(),
        }
    }

    pub(super) fn resolve(self, binding: &Binding) -> Option<(Target, bool)> {
        if self.revision != binding.revision {
            return None;
        }
        let (id, toggle) = match &binding.action {
            Action::Open { row } => (row, false),
            Action::ToggleGroup { row } => (row, true),
        };
        self.rows.into_iter().find_map(|(row, target)| {
            let target = target?;
            (row.id == *id
                && (!toggle
                    || matches!(target, Target::Run { grouped: true, .. })))
            .then_some((target, toggle))
        })
    }

    fn runs(&mut self, state: &RuneShellState, project: Option<&str>) {
        let Some(project) = project else { return };
        let runs: Vec<_> = state
            .runs
            .iter()
            .filter(|run| run.project_id == project)
            .collect();
        let present: HashSet<_> =
            runs.iter().map(|run| run.id.as_str()).collect();
        let mut children: BTreeMap<&str, Vec<&RunSummary>> = BTreeMap::new();
        let mut roots = Vec::new();
        for run in runs {
            if let Some(parent) = run.parent_id.as_deref()
                && parent != run.id
                && present.contains(parent)
            {
                children.entry(parent).or_default().push(run);
            } else {
                roots.push(run);
            }
        }
        for run in roots {
            let grouped = children.get(run.id.as_str());
            let collapsed =
                grouped.map(|_| state.collapsed_run_trees.contains(&run.id));
            self.run(state, run, false, collapsed);
            if let Some(group) = grouped.filter(|_| collapsed == Some(false)) {
                for child in group {
                    self.run(state, child, true, None);
                }
            }
        }
    }

    fn run(
        &mut self,
        state: &RuneShellState,
        run: &RunSummary,
        child: bool,
        collapsed: Option<bool>,
    ) {
        self.push(
            Row {
                id: address_id("nav-run", &run.id),
                label: run.title.clone(),
                detail: None,
                selected: state.route == ShellRoute::Run(run.id.clone()),
                kind: Kind::Run {
                    status: run.status.label().into(),
                    child,
                    collapsed,
                },
            },
            Some(Target::Run {
                id: run.id.clone(),
                grouped: collapsed.is_some(),
            }),
        );
    }

    fn heading(&mut self, id: &str, label: &str) {
        self.push(
            Row {
                id: id.into(),
                label: label.into(),
                detail: None,
                selected: false,
                kind: Kind::Heading,
            },
            None,
        );
    }

    fn shell(
        &mut self,
        state: &RuneShellState,
        id: &str,
        label: &str,
        detail: Option<String>,
        route: ShellRoute,
    ) {
        self.link(
            id,
            label,
            detail,
            state.route == route,
            Target::Shell(route),
        );
    }

    fn link(
        &mut self,
        id: &str,
        label: &str,
        detail: Option<String>,
        selected: bool,
        target: Target,
    ) {
        self.push(
            Row {
                id: id.into(),
                label: label.into(),
                detail,
                selected,
                kind: Kind::Link,
            },
            Some(target),
        );
    }

    fn push(&mut self, row: Row, target: Option<Target>) {
        if self.ids.insert(row.id.clone()) {
            self.rows.push((row, target));
        }
    }
}

fn count(n: usize) -> Option<String> {
    (n > 0).then(|| n.to_string())
}

fn address_id(namespace: &str, value: impl serde::Serialize) -> String {
    format!("{namespace}-{}", digest(value))
}

fn digest(value: impl serde::Serialize) -> String {
    hex_encode(&hash_value(&value).expect("owned sidebar identity"))
}
