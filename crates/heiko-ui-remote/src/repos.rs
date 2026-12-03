//! Projects in the workspace (ADR 0075): which one is open, whose tree
//! the sidebar shows, which are open in a phone's list, their runs and
//! repositories, and adding and removing them. A project's runs are the
//! runs of its repositories; its memory, issues and constitution are
//! its own.

use std::sync::LazyLock;

use gpui::{Context, Window};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    KindPlace,
    Link,
    ProjectId,
    RepoKind,
    Waiting,
    points::{self, AtApp},
};

use crate::{
    catalog::{Project, Repo},
    route::Route,
    view::{ChildKind, ChildRun, Item, Origin, RunView},
    workspace::{Workspace, WorkspaceEvent},
};

/// How many runs an open project lists under each main chat before
/// "Show older runs".
pub const RUNS_SHOWN: usize = 5;

/// What a project shows in the sidebar.
pub struct ProjectRows<'a> {
    pub project: &'a Project,
    pub open: bool,
    /// The runs listed: each repository's main chat first, in the
    /// project's order, then others newest first; forks and sub-agents
    /// go under them.
    pub runs: Vec<&'a RunView>,
    /// How many of [`Self::runs`] are main chats, at its start.
    pub mains: usize,
    /// How many of a main chat's chats are listed under it, newest
    /// first; `None` when there is no main chat or all are.
    pub main_children: Option<usize>,
    /// The runs are a filter's matches, listed without what is under
    /// them.
    pub flat: bool,
    /// Older runs not listed.
    pub older: usize,
    /// All its runs.
    pub total: usize,
    /// Its runs still going.
    pub live: usize,
}

/// One row of a project's run tree, as the sidebar and the phone's
/// list both draw it.
#[derive(Debug, Clone, Copy)]
pub enum TreeRow<'a> {
    /// A conversation, `depth` levels in. `folded` says whether its
    /// children are folded away; none when it has no children.
    Run {
        run: &'a RunView,
        depth: usize,
        folded: Option<bool>,
    },
    /// A child of `parent` with no conversation here: a fork opens the
    /// comparison with its run.
    Child {
        parent: &'a RunView,
        child: &'a ChildRun,
        depth: usize,
    },
}

impl TreeRow<'_> {
    /// Where the row goes when chosen, if anywhere.
    pub fn route(&self) -> Option<Route> {
        match self {
            Self::Run { run, .. } => Some(Route::Run(run.id.clone())),
            Self::Child { parent, child, .. } => {
                (child.kind == ChildKind::Fork).then(|| Route::Compare {
                    main: parent.id.clone(),
                    fork: child.id.clone(),
                })
            }
        }
    }
}

/// What the sidebar's tree is of: the tile chosen on its rail, or what
/// the screen is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeOf {
    /// One of the person's projects, or the one of heiko's own
    /// repository for plugins: its chats and what plugins keep for it.
    Project(ProjectId),
    /// A repository of a kind a plugin makes, by name: an agent's
    /// conversation and what is under it (ADR 0037).
    Agent(String),
    /// A kind's own pages: the list of its repositories, the agents.
    Kind(&'static str, Box<RepoKind>),
}

static NO_REPO: LazyLock<Repo> = LazyLock::new(Repo::default);

impl Workspace {
    /// The repository `run` started in, by name: its own home, or the
    /// open project's first when the host did not say.
    pub fn repo_of<'a>(&'a self, run: &'a RunView) -> &'a str {
        match run.repos.first() {
            Some(home) => self
                .catalog
                .repo_by_id(home)
                .map_or("", |repo| &repo.name),
            None => self.catalog.listed().next().map_or("", |repo| &repo.name),
        }
    }

    /// The project `run` belongs to: the one its home repository is in
    /// now, so a repository that moves takes its runs along; else the
    /// one it recorded, or the first listed when the host did not say.
    pub fn project_of<'a>(&'a self, run: &'a RunView) -> &'a ProjectId {
        let home = run
            .repos
            .first()
            .and_then(|home| self.catalog.repo_by_id(home));
        if let Some(home) = home {
            return &home.project;
        }
        if run.project.0.is_empty() {
            self.catalog
                .listed_projects()
                .next()
                .map_or(&run.project, |project| &project.id)
        } else {
            &run.project
        }
    }

    /// The runs of `project`: those of its repositories.
    pub fn runs_of<'a>(
        &'a self,
        project: &'a ProjectId,
    ) -> impl Iterator<Item = &'a RunView> {
        self.runs
            .iter()
            .filter(move |run| self.project_of(run) == project)
    }

    /// The runs History lists of `project`, or of every project for
    /// none: a hidden project's and a removed repository's among them,
    /// since History is where those still are.
    pub fn history_runs<'a>(
        &'a self,
        project: Option<&'a ProjectId>,
    ) -> impl Iterator<Item = &'a RunView> {
        self.runs.iter().filter(move |run| {
            project.is_none_or(|project| self.project_of(run) == project)
        })
    }

    /// The project the switcher has selected: the one last chosen, else
    /// the first listed.
    pub fn selected_project(&self) -> Option<&ProjectId> {
        self.project
            .as_ref()
            .filter(|id| self.catalog.is_listed_project(id))
            .or_else(|| {
                self.catalog.listed_projects().next().map(|project| &project.id)
            })
    }

    /// The repository new runs start in, by name: the one the new run's
    /// sentence names when it is one of the open project's, else the
    /// project's first.
    pub fn selected_repo(&self) -> Option<&str> {
        let repos = self.catalog.repos_of(self.selected_project()?);
        repos
            .iter()
            .find(|repo| self.new_run_repo.as_deref() == Some(&*repo.name))
            .or(repos.first())
            .map(|repo| &*repo.name)
    }

    /// The project the sidebar is about: the one the screen is on, else
    /// the one selected. An agent's screen keeps the selected one.
    pub fn open_project(&self) -> Option<ProjectId> {
        match self.tree_of() {
            Some(TreeOf::Project(id)) => Some(id),
            _ => self.selected_project().cloned(),
        }
    }

    /// The open project's name, for crumbs.
    pub fn open_project_name(&self) -> Option<String> {
        let id = self.open_project()?;
        Some(self.catalog.project(&id)?.name.clone())
    }

    /// What the sidebar's tree shows. A kind's page shows its
    /// repositories; a screen about a project or one of its runs shows
    /// that project's; any other shows the selected one's.
    pub fn tree_of(&self) -> Option<TreeOf> {
        let kinds: Vec<(&'static str, RepoKind)> = self
            .repo_kinds()
            .into_iter()
            .filter(|(_, kind)| kind.place == KindPlace::Section)
            .collect();
        for (plugin, kind) in &kinds {
            let on_page = std::iter::once(&kind.page)
                .chain(kind.new.as_ref())
                .any(|link| {
                    self.kind_route(plugin, link).as_ref() == Some(&self.route)
                });
            if on_page {
                return Some(TreeOf::Kind(plugin, Box::new(kind.clone())));
            }
        }
        let about = self.route.project().map(ProjectId::from).or_else(|| {
            let run = self.run(self.route.run()?)?;
            Some(self.project_of(run).clone())
        });
        let id = about
            .filter(|id| self.catalog.project(id).is_some())
            .or_else(|| self.selected_project().cloned())?;
        let own = self.catalog.project_kind(&id);
        let agent = own
            .is_some_and(|own| kinds.iter().any(|(_, kind)| kind.kind == own));
        if agent {
            let project = self.catalog.project(&id)?;
            let repo = self.catalog.repo_by_id(project.repos.first()?)?;
            return Some(TreeOf::Agent(repo.name.clone()));
        }
        Some(TreeOf::Project(id))
    }

    /// Chooses a project in the switcher: its tree shows, and new runs
    /// start in it. A screen about another project gives way to Home.
    pub fn choose_project(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if self.project.as_ref() != Some(id) {
            self.new_run_issue = None;
        }
        self.project = Some(id.clone());
        self.project_menu = None;
        self.switcher_open = false;
        if self.open_projects.insert(id.clone()) {
            self.emit_open_projects(cx);
        }
        // Another project opens on its inbox, from the top.
        if self.tree_of() != Some(TreeOf::Project(id.clone())) {
            self.open_inbox(false, cx);
        }
        if matches!(self.route, Route::Inbox { .. }) {
            self.inbox_at.set(0);
            self.route = Route::inbox();
            self.entered(cx);
        }
        // An issue is its project's: another project shows its board.
        if matches!(self.route, Route::Issue { .. }) {
            self.navigate(Route::board(), cx);
        }
        cx.notify();
    }

    /// Names the repository the new run's sentence starts in.
    pub fn choose_new_run_repo(&mut self, name: &str, cx: &mut Context<Self>) {
        self.new_run_repo = Some(name.to_owned());
        cx.notify();
    }

    /// The chats of the project `id`, whatever its kind, as the
    /// sidebar's tree lists them.
    pub fn rows_of_project(&self, id: &ProjectId) -> Option<ProjectRows<'_>> {
        self.rows_of(self.catalog.project(id)?, true, "")
    }

    /// The chats of the repository `name` of heiko's own, an agent's or
    /// the plugins repository's: those of its project.
    pub fn rows_named(&self, name: &str) -> Option<ProjectRows<'_>> {
        self.rows_of(self.catalog.project_of_repo(name)?, true, "")
    }

    /// `repo`'s main chat while nothing was said in it: a new run there
    /// goes to main, since a chat forked from it would start from
    /// nothing.
    pub fn fresh_main(&self, repo: &str) -> Option<RunId> {
        let main = self.catalog.repo(repo)?.main.as_ref()?;
        self.run(main)
            .filter(|view| {
                !view.status.is_live()
                    && view.ending.is_none()
                    && !view
                        .items
                        .iter()
                        .any(|item| matches!(item, Item::User(_)))
            })
            .map(|view| view.id.clone())
    }

    /// A repository by name, or an empty one when it is not listed.
    pub fn repo_named(&self, name: &str) -> &Repo {
        self.catalog.repo(name).unwrap_or(&NO_REPO)
    }

    /// Whether `run` is a listed repository's main chat, which every
    /// other chat in the repository forks from and which cannot be
    /// closed. The main chat of a removed repository, or of a hidden
    /// project's, is a chat like any other: it can be closed.
    pub fn is_main(&self, run: &RunId) -> bool {
        self.catalog.repos.iter().any(|repo| {
            repo.main.as_ref() == Some(run)
                && !repo.hidden
                && self
                    .catalog
                    .project(&repo.project)
                    .is_none_or(|project| !project.hidden)
        })
    }

    /// `run`'s forks and sub-agents the sidebar lists under it: active
    /// (live) chats first, then finished chats, then landed/dropped chats
    /// at the bottom, preserving newest-first within each tier.
    pub fn listed_children<'a>(
        &'a self,
        run: &'a RunView,
    ) -> impl Iterator<Item = &'a RunView> {
        let mut children: Vec<&'a RunView> = self
            .runs
            .iter()
            .filter(move |view| {
                view.origin.parent() == Some(&run.id)
                    && self.is_listed_child(view)
            })
            .collect();
        children.sort_by_key(|view| self.tree_tier(view));
        children.into_iter()
    }

    /// Sort tier for a chat in the sidebar tree: active/live chats first
    /// (`0`), finished and ended chats below them (`1`).
    fn tree_tier(&self, run: &RunView) -> u8 {
        if !self.has_ended(run) && run.status.is_live() {
            0
        } else {
            1
        }
    }

    /// Whether the sidebar lists `run`, a fork or a sub-agent, under the
    /// run it came from: while it is open, and once it landed or was
    /// dropped.
    pub fn is_listed_child(&self, run: &RunView) -> bool {
        !self.closed.contains(&run.id) || run.ending.is_some()
    }

    /// Whether `run` is a sub-agent at work: listed whatever the limit
    /// on the chats shown under its main chat.
    fn is_working_sub_agent(&self, run: &RunView) -> bool {
        matches!(run.origin, Origin::SubAgent { .. })
            && run.status.is_live()
            && run.ending.is_none()
    }

    /// Whether `run` ended for good: it landed, was dropped, or was
    /// closed. The sidebar draws it dim.
    pub fn has_ended(&self, run: &RunView) -> bool {
        run.ending.is_some() || self.closed.contains(&run.id)
    }

    /// Folds `run`'s forks away in the sidebar, or shows them again.
    pub fn toggle_fold(&mut self, run: &RunId, cx: &mut Context<Self>) {
        if !self.folded.remove(run) {
            self.folded.insert(run.clone());
        }
        cx.notify();
    }

    /// A project's listed runs as its tree has them: each run, then its
    /// listed conversations newest first (a main chat's, at most
    /// `rows.main_children`), each with what is under it, then its
    /// children with no conversation here. A filter's matches are listed
    /// alone.
    pub fn project_tree<'a>(
        &'a self,
        rows: &ProjectRows<'a>,
    ) -> Vec<TreeRow<'a>> {
        let mut tree = Vec::new();
        for (n, run) in rows.runs.iter().enumerate() {
            let limit = if n < rows.mains {
                rows.main_children
            } else {
                None
            };
            self.tree_rows(&mut tree, run, 0, limit, rows.flat);
        }
        tree
    }

    fn tree_rows<'a>(
        &'a self,
        tree: &mut Vec<TreeRow<'a>>,
        run: &'a RunView,
        depth: usize,
        limit: Option<usize>,
        flat: bool,
    ) {
        // A fork is a conversation of its own: it opens like one.
        let children: Vec<&RunView> = self.listed_children(run).collect();
        let others: Vec<&ChildRun> = run
            .children
            .iter()
            .filter(|child| {
                child.kind == ChildKind::Fork
                    && !self.is_closed(&child.id)
                    && self.run(&child.id).is_none()
            })
            .collect();
        let has = !flat && (!children.is_empty() || !others.is_empty());
        let folded = has && self.folded.contains(&run.id);
        tree.push(TreeRow::Run {
            run,
            depth,
            folded: has.then_some(folded),
        });
        if !has || folded {
            return;
        }
        // Sub-agents at work are all listed, outside the limit.
        let mut shown = limit.unwrap_or(usize::MAX);
        for child in children {
            if !self.is_working_sub_agent(child) {
                if shown == 0 {
                    continue;
                }
                shown -= 1;
            }
            self.tree_rows(tree, child, depth + 1, None, false);
        }
        for child in others {
            tree.push(TreeRow::Child {
                parent: run,
                child,
                depth: depth + 1,
            });
        }
    }

    pub fn is_project_open(&self, id: &ProjectId) -> bool {
        self.open_projects.contains(id)
    }

    /// The main chats of `project`'s repositories, in the project's
    /// order.
    pub fn mains_of<'a>(&'a self, project: &'a ProjectId) -> Vec<&'a RunView> {
        self.catalog
            .repos_of(project)
            .into_iter()
            .filter_map(|repo| self.run(repo.main.as_ref()?))
            .collect()
    }

    /// Runs of `project` that are not a fork or sub-agent of another:
    /// its repositories' main chats first, then active chats newest
    /// first, then finished chats.
    pub fn root_runs<'a>(
        &'a self,
        project: &'a ProjectId,
    ) -> impl Iterator<Item = &'a RunView> {
        let mains = self.mains_of(project);
        let mut others: Vec<&'a RunView> = self
            .runs_of(project)
            .filter(|run| {
                run.origin == Origin::Root
                    && !self.is_main(&run.id)
                    && !self.closed.contains(&run.id)
                    && !self.in_removed_repo(run)
            })
            .collect();
        others.sort_by_key(|view| self.tree_tier(view));
        mains.into_iter().chain(others)
    }

    /// Whether `run`'s project is hidden, or its home repository was
    /// removed from its project: the sidebar, search and Home leave it
    /// out, and History lists it.
    pub fn in_removed_repo(&self, run: &RunView) -> bool {
        self.catalog
            .project(self.project_of(run))
            .is_some_and(|project| project.hidden)
            || run.repos.first().is_some_and(|home| {
                self.catalog
                    .repo_by_id(home)
                    .is_some_and(|repo| repo.hidden)
            })
    }

    /// The sidebar's tree. A filter keeps projects whose name matches,
    /// and opens the others on their runs that match.
    pub fn project_rows(&self, filter: &str) -> Vec<ProjectRows<'_>> {
        let filter = filter.trim().to_lowercase();
        self.catalog
            .listed_projects()
            .filter_map(|project| {
                self.rows_of(
                    project,
                    self.is_project_open(&project.id),
                    &filter,
                )
            })
            .collect()
    }

    /// The repository whose chats the sidebar lists under Plugins: the
    /// one of a kind placed there (ADR 0027).
    pub fn plugins_repo(&self) -> Option<&Repo> {
        let kinds = self.repo_kinds();
        self.catalog.repos.iter().find(|repo| {
            kinds.iter().any(|(_, kind)| {
                kind.place == KindPlace::Plugins
                    && repo.kind.as_deref() == Some(kind.kind.as_str())
            })
        })
    }

    /// The kinds of repository plugins make, each with its section of
    /// the sidebar (`REPO_KIND`), and the plugin that makes it.
    pub fn repo_kinds(&self) -> Vec<(&'static str, RepoKind)> {
        self.contributions_named(points::REPO_KIND, |_| Some(&AtApp))
    }

    /// The route a kind's link opens: `plugin`'s page when it names
    /// none of another's.
    pub fn kind_route(&self, plugin: &str, link: &Link) -> Option<Route> {
        self.link_route(&link.clone().from(plugin), None)
    }

    /// What waits on the person among plugins' things (`WAITING`), by
    /// plugin, for the notices told while they are away.
    pub fn waiting(&self) -> Vec<(&'static str, Waiting)> {
        self.contributions_named(points::WAITING, |_| Some(&AtApp))
    }

    /// `project`'s rows, `open` or folded, for a lowercase `filter`.
    fn rows_of<'a>(
        &'a self,
        project: &'a Project,
        open: bool,
        filter: &str,
    ) -> Option<ProjectRows<'a>> {
        let id = &project.id;
        let all: Vec<&RunView> = self.root_runs(id).collect();
        let live = self
            .runs_of(id)
            .filter(|run| run.status.is_live())
            .count();
        let everything = self.all_runs.contains(id);
        // With a main chat, the chats under it are what gets long; its
        // sub-agents at work are listed whatever the limit.
        let mains = self.mains_of(id);
        let chats_of = |main: &RunView| {
            self.listed_children(main)
                .filter(|run| !self.is_working_sub_agent(run))
                .count()
        };
        let chats: usize = mains.iter().map(|main| chats_of(main)).sum();
        let total = all.len() + chats;
        let named = project.name.to_lowercase().contains(filter);
        if filter.is_empty() || named {
            if !mains.is_empty() {
                let shown: usize = mains
                    .iter()
                    .map(|main| {
                        let chats = chats_of(main);
                        if everything {
                            chats
                        } else {
                            chats.min(RUNS_SHOWN)
                        }
                    })
                    .sum();
                return Some(ProjectRows {
                    project,
                    open,
                    runs: all,
                    mains: mains.len(),
                    main_children: (shown < chats).then_some(RUNS_SHOWN),
                    flat: false,
                    older: chats - shown,
                    total,
                    live,
                });
            }
            let shown = if everything {
                total
            } else {
                total.min(RUNS_SHOWN)
            };
            return Some(ProjectRows {
                project,
                open,
                runs: all[..shown].to_vec(),
                mains: 0,
                main_children: None,
                flat: false,
                older: total - shown,
                total,
                live,
            });
        }
        // Any conversation in the project whose title matches, listed
        // on its own.
        let runs: Vec<&RunView> = self
            .runs_of(id)
            .filter(|run| {
                !self.closed.contains(&run.id)
                    && !self.in_removed_repo(run)
                    && run.title.to_lowercase().contains(filter)
            })
            .collect();
        (!runs.is_empty()).then_some(ProjectRows {
            project,
            open: true,
            runs,
            mains: 0,
            main_children: None,
            flat: true,
            older: 0,
            total,
            live,
        })
    }

    /// Opens the projects the sidebar had open last time, or the
    /// selected one on a first start, and forgets any no longer listed.
    pub(crate) fn restore_projects(&mut self) {
        let listed = |id: &ProjectId| self.catalog.is_listed_project(id);
        let mut open: std::collections::HashSet<ProjectId> = self
            .open_projects
            .iter()
            .filter(|id| listed(id))
            .cloned()
            .collect();
        if open.is_empty() {
            open = self
                .catalog
                .open_projects
                .iter()
                .filter(|id| listed(id))
                .cloned()
                .collect();
        }
        if self.project.as_ref().is_none_or(|id| !listed(id)) {
            self.project = self
                .current()
                .map(|run| self.project_of(run).clone())
                .filter(|id| listed(id))
                .or_else(|| {
                    self.catalog
                        .listed_projects()
                        .next()
                        .map(|project| project.id.clone())
                });
        }
        if open.is_empty() {
            open.extend(self.project.clone());
        }
        self.open_projects = open;
    }

    pub(crate) fn emit_open_projects(&self, cx: &mut Context<Self>) {
        // In the switcher's order, so what is saved reads well.
        let open = self
            .catalog
            .listed_projects()
            .filter(|project| self.open_projects.contains(&project.id))
            .map(|project| project.id.clone())
            .collect();
        cx.emit(WorkspaceEvent::OpenProjects(open));
    }

    /// Opens an agent's conversation: its repository's main chat, with
    /// the inspector beside it, where the agent's panel is (ADR 0037).
    pub fn open_agent(&mut self, name: &str, cx: &mut Context<Self>) {
        let repo = self.catalog.repo(name);
        let main = repo.and_then(|repo| repo.main.clone());
        // Without a conversation yet, its kind's page.
        let own = repo.and_then(|repo| repo.kind.clone());
        match main {
            Some(main) => {
                self.details_open = true;
                self.navigate(Route::Run(main), cx)
            }
            None => {
                let page =
                    self.repo_kinds().into_iter().find_map(|(plugin, kind)| {
                        (own.as_deref() == Some(kind.kind.as_str()))
                            .then(|| self.kind_route(plugin, &kind.page))
                            .flatten()
                    });
                if let Some(page) = page {
                    self.navigate(page, cx)
                }
            }
        }
    }

    /// Opens an agent's conversation once the window knows it: for a
    /// notification tapped before the computer said what its agents are.
    /// Whether it opened; nothing changes until it can.
    pub fn open_agent_once_known(
        &mut self,
        name: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let known = self
            .catalog
            .repo(name)
            .is_some_and(|repo| repo.main.is_some());
        if known {
            self.open_agent(name, cx);
        }
        known
    }

    /// Opens or closes a project in the phone's list, and selects it.
    pub fn toggle_project_open(
        &mut self,
        id: &ProjectId,
        cx: &mut Context<Self>,
    ) {
        if !self.open_projects.remove(id) {
            self.open_projects.insert(id.clone());
        }
        self.project = Some(id.clone());
        self.project_menu = None;
        self.emit_open_projects(cx);
        cx.notify();
    }

    /// Opens the project's Repositories screen.
    pub fn open_repositories(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if self.open_projects.insert(id.clone()) {
            self.emit_open_projects(cx);
        }
        self.project = Some(id.clone());
        self.project_menu = None;
        self.switcher_open = false;
        self.navigate(Route::Repositories, cx);
        cx.notify();
    }

    /// Lists all of a project's runs, not only the newest.
    pub fn show_older_runs(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        self.all_runs.insert(id.clone());
        cx.notify();
    }

    /// Starts writing a new run in the project `id`.
    pub fn new_run_in(
        &mut self,
        id: &ProjectId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project = Some(id.clone());
        self.project_menu = None;
        self.switcher_open = false;
        self.start_new_run(window, cx);
    }

    pub fn toggle_project_menu(
        &mut self,
        id: &ProjectId,
        cx: &mut Context<Self>,
    ) {
        self.project_menu = match &self.project_menu {
            Some(open) if open == id => None,
            _ => Some(id.clone()),
        };
        cx.notify();
    }

    pub fn close_project_menu(&mut self, cx: &mut Context<Self>) {
        if self.project_menu.take().is_some() {
            cx.notify();
        }
    }

    /// Opens or closes the switcher's menu: every project, then New
    /// project.
    pub fn toggle_switcher(&mut self, cx: &mut Context<Self>) {
        self.switcher_open = !self.switcher_open;
        self.project_menu = None;
        cx.notify();
    }

    /// Opens or closes a repository's row menu on the Repositories
    /// screen.
    pub fn toggle_repo_row_menu(&mut self, name: &str, cx: &mut Context<Self>) {
        self.repo_row_menu = match self.repo_row_menu.as_deref() {
            Some(open) if open == name => None,
            _ => Some(name.to_owned()),
        };
        cx.notify();
    }

    /// Asks the host to bring in the repository's new commits.
    pub fn update_repo(&mut self, name: &str, cx: &mut Context<Self>) {
        self.project_menu = None;
        self.repo_row_menu = None;
        cx.emit(WorkspaceEvent::UpdateRepo {
            repo: name.to_owned(),
        });
        cx.notify();
    }

    /// Opens the repository's clone in the file manager.
    pub fn show_in_files(&mut self, name: &str, cx: &mut Context<Self>) {
        let path = self.repo_named(name).path.clone();
        self.project_menu = None;
        self.repo_row_menu = None;
        if !path.is_empty() {
            cx.reveal_path(&expand_home(&path));
        }
        cx.notify();
    }

    /// Removes a repository from its project. Its runs stay in the store
    /// and in History; the host keeps its checkout. A project's last
    /// repository stays: the project is removed instead.
    pub fn remove_repo(&mut self, name: &str, cx: &mut Context<Self>) {
        self.repo_row_menu = None;
        let Some(repo) = self.catalog.repo(name) else {
            return;
        };
        if self.catalog.repos_of(&repo.project).len() < 2 {
            return;
        }
        if let Some(repo) = self.catalog.repo_mut(name) {
            repo.hidden = true;
        }
        if self.new_run_repo.as_deref() == Some(name) {
            self.new_run_repo = None;
        }
        cx.emit(WorkspaceEvent::RemoveRepo {
            repo: name.to_owned(),
        });
        cx.notify();
    }

    /// Stops listing a project. Its runs stay in the store and in
    /// History; the host keeps its repositories' checkouts.
    pub fn remove_project(&mut self, id: &ProjectId, cx: &mut Context<Self>) {
        if let Some(project) = self.catalog.project_mut(id) {
            project.hidden = true;
        }
        self.open_projects.remove(id);
        self.project_menu = None;
        self.switcher_open = false;
        if self.project.as_ref() == Some(id) {
            self.project = None;
            self.new_run_repo = None;
            self.restore_projects();
        }
        let about = self
            .route
            .run()
            .and_then(|run| self.run(run))
            .map(|run| self.project_of(run).clone());
        if self.route.project() == Some(id.as_str())
            || about.as_ref() == Some(id)
            || self.route == Route::Repositories
        {
            self.back_stack.clear();
            self.route = Route::inbox();
        }
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta = self.crdt.hide_project(id.as_str(), replica);
        cx.emit(WorkspaceEvent::HideProject {
            project: id.clone(),
            class_a: Some(crate::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        });
        self.emit_open_projects(cx);
        cx.notify();
    }

    /// Gives a project another name. Its id, and so its store, pages and
    /// runs, stay.
    pub fn rename_project(
        &mut self,
        id: &ProjectId,
        name: &str,
        cx: &mut Context<Self>,
    ) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(project) = self.catalog.project_mut(id) {
            project.name = name.to_owned();
        }
        cx.emit(WorkspaceEvent::RenameProject {
            project: id.clone(),
            name: name.to_owned(),
        });
        cx.notify();
    }

    /// A repository the host added, with its project as it now stands:
    /// the project is listed (last, when it is new), open and selected,
    /// and the repository in it. One already listed under the name is
    /// replaced.
    pub fn add_repo(
        &mut self,
        project: Project,
        repo: Repo,
        cx: &mut Context<Self>,
    ) {
        let id = project.id.clone();
        match self.catalog.project_mut(&id) {
            Some(listed) => *listed = project,
            None => self.catalog.projects.push(project),
        }
        let name = repo.name.clone();
        match self.catalog.repo_mut(&name) {
            Some(listed) => *listed = repo,
            None => self.catalog.repos.push(repo),
        }
        self.catalog.settle_projects();
        if self.catalog.is_listed_project(&id) {
            self.open_projects.insert(id.clone());
            self.project = Some(id);
            self.new_run_repo = Some(name);
            self.emit_open_projects(cx);
        }
        cx.notify();
    }
}

/// `~/x` as a path under the home directory.
pub(crate) fn expand_home(path: &str) -> std::path::PathBuf {
    match (path.strip_prefix("~/"), std::env::var_os("HOME")) {
        (Some(rest), Some(home)) => std::path::PathBuf::from(home).join(rest),
        _ => std::path::PathBuf::from(path),
    }
}
