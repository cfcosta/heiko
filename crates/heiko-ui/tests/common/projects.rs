//! What the models share of projects (ADR 0075): a world of several
//! projects, each of one to three repositories with runs across them,
//! what the host does to its list as a catalog shows it, and what must
//! hold of any catalog and any workspace that shows one.

use std::collections::BTreeSet;

use hegel::generators::{self as gs, Generator as _};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{ProjectId, RepoId};
use heiko_ui_remote::{
    Workspace,
    catalog::{Catalog, Project, Repo},
    view::RunView,
};

/// Several projects and their runs. A project's id is `p<n>`, its
/// repositories' ids and names `p<n>-r<m>`; each repository has a main
/// chat `<repository>-main` and up to `chats` chats `<repository>-c<k>`.
#[derive(Debug, Clone)]
pub struct World {
    pub catalog: Catalog,
    pub runs: Vec<RunView>,
}

impl World {
    /// The repositories, by name, in the catalog's order.
    pub fn repos(&self) -> Vec<String> {
        self.catalog
            .repos
            .iter()
            .map(|repo| repo.name.clone())
            .collect()
    }

    pub fn projects(&self) -> Vec<ProjectId> {
        self.catalog
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect()
    }

    /// The world's projects, repositories and runs after those of
    /// `catalog` and `runs`: a model's own stay first.
    pub fn after(mut self, mut catalog: Catalog, runs: Vec<RunView>) -> Self {
        catalog.settle_projects();
        catalog.projects.append(&mut self.catalog.projects);
        catalog.repos.append(&mut self.catalog.repos);
        if catalog.open_projects.is_empty() {
            catalog.open_projects = self.catalog.open_projects;
        }
        let runs = runs.into_iter().chain(self.runs).collect();
        Self { catalog, runs }
    }
}

/// What the host does to its list of projects, as the catalog it then
/// sends shows it: for models whose host is the test itself.
pub mod host {
    use super::*;

    /// The project gets another name; its id stays.
    pub fn rename(catalog: &mut Catalog, id: &ProjectId, name: &str) {
        if let Some(project) = catalog.project_mut(id) {
            project.name = name.to_owned();
        }
    }

    /// The project leaves the switcher, and stays for History.
    pub fn hide(catalog: &mut Catalog, id: &ProjectId) {
        if let Some(project) = catalog.project_mut(id) {
            project.hidden = true;
        }
        catalog.open_projects.retain(|open| open != id);
    }

    /// The repository leaves its project, even its last: the project
    /// stays, with none (ADR 0076). Says whether it left.
    pub fn remove_repo(catalog: &mut Catalog, name: &str) -> bool {
        let Some(repo) = catalog.repo(name) else {
            return false;
        };
        if repo.hidden {
            return false;
        }
        catalog.repo_mut(name).expect("listed").hidden = true;
        true
    }

    /// The repository moves to the project `to`; a project it leaves
    /// empty stays listed (ADR 0076). Says whether it moved.
    pub fn move_repo(
        catalog: &mut Catalog,
        name: &str,
        to: &ProjectId,
    ) -> bool {
        let Some(repo) = catalog.repo(name) else {
            return false;
        };
        let (id, from) = (repo.id.clone(), repo.project.clone());
        if &from == to || catalog.project(to).is_none() {
            return false;
        }
        catalog.repo_mut(name).expect("listed").project = to.clone();
        for project in &mut catalog.projects {
            project.repos.retain(|repo| repo != &id);
        }
        catalog.project_mut(to).expect("listed").repos.push(id);
        true
    }

    /// A new repository `name` in the project `to`, with its main chat:
    /// the repository, and its main chat's view.
    pub fn add_repo(
        catalog: &mut Catalog,
        to: &ProjectId,
        name: &str,
    ) -> (Repo, RunView) {
        let main = format!("{name}-main");
        let repo = Repo {
            main: Some(RunId(main.as_str().into())),
            ..Repo::new(name, format!("/home/p/{name}")).in_project(to.clone())
        };
        catalog.repos.push(repo.clone());
        if let Some(project) = catalog.project_mut(to) {
            project.repos.push(repo.id.clone());
            project.hidden = false;
        }
        let view = run_in(&main, "main", to.as_str(), name);
        (repo, view)
    }
}

/// A catalog's projects, as [`listing`] gives them.
pub type Listing = Vec<(ProjectId, String, bool, Vec<(String, bool)>)>;

/// What `catalog` lists of its projects, in order: each one's id, name,
/// whether it is hidden, and its repositories by name with whether each
/// was removed.
pub fn listing(catalog: &Catalog) -> Listing {
    catalog
        .projects
        .iter()
        .map(|project| {
            let repos = project
                .repos
                .iter()
                .filter_map(|id| catalog.repo_by_id(id))
                .map(|repo| (repo.name.clone(), repo.hidden))
                .collect();
            (
                project.id.clone(),
                project.name.clone(),
                project.hidden,
                repos,
            )
        })
        .collect()
}

/// One of `catalog`'s projects the person lists, but `keep`: none when
/// there is no other.
pub fn pick_listed(
    tc: &hegel::TestCase,
    catalog: &Catalog,
    keep: Option<&ProjectId>,
) -> Option<ProjectId> {
    let listed: Vec<ProjectId> = catalog
        .listed_projects()
        .map(|project| project.id.clone())
        .filter(|id| Some(id) != keep)
        .collect();
    (!listed.is_empty())
        .then(|| tc.draw(gs::sampled_from(listed).print_as_debug()))
}

/// One of `catalog`'s repositories not removed, by name.
pub fn pick_repo(tc: &hegel::TestCase, catalog: &Catalog) -> Option<String> {
    let names: Vec<String> = catalog
        .repos
        .iter()
        .filter(|repo| !repo.hidden && repo.kind.is_none())
        .map(|repo| repo.name.clone())
        .collect();
    (!names.is_empty()).then(|| tc.draw(gs::sampled_from(names)))
}

/// A run of `project` at home in its repository `repo`.
pub fn run_in(id: &str, title: &str, project: &str, repo: &str) -> RunView {
    RunView::new(RunId(id.into()), title, "coder", "gpt-5.5")
        .in_project(project, repo)
}

/// One to `projects` projects, each of one to three repositories, each
/// repository with its main chat and up to `chats` chats.
pub fn world(tc: &hegel::TestCase, projects: usize, chats: usize) -> World {
    world_of(tc, "p", projects, chats)
}

/// The same, its projects' ids `<prefix><n>`: for two hosts whose
/// projects are told apart, as their generated ids tell them.
pub fn world_of(
    tc: &hegel::TestCase,
    prefix: &str,
    projects: usize,
    chats: usize,
) -> World {
    let count =
        tc.draw(gs::integers::<usize>().min_value(1).max_value(projects));
    let mut catalog = Catalog::default();
    let mut runs = Vec::new();
    for p in 0..count {
        let project = format!("{prefix}{p}");
        let repos = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let mut ids = Vec::new();
        for r in 0..repos {
            let name = format!("{project}-r{r}");
            let main = format!("{name}-main");
            catalog.repos.push(Repo {
                main: Some(RunId(main.as_str().into())),
                ..Repo::new(&*name, format!("/home/p/{name}"))
                    .in_project(&*project)
            });
            runs.push(run_in(&main, "main", &project, &name));
            for c in 0..tc.draw(gs::integers::<usize>().max_value(chats)) {
                let id = format!("{name}-c{c}");
                runs.push(run_in(&id, &id, &project, &name));
            }
            ids.push(RepoId(name));
        }
        catalog.projects.push(Project::new(
            &*project,
            format!("Project {project}"),
            ids,
        ));
    }
    catalog.open_projects = vec![catalog.projects[0].id.clone()];
    World { catalog, runs }
}

/// Every repository of `catalog` is in exactly one project, which it
/// names; a project names each of its repositories once.
pub fn assert_one_project_each(catalog: &Catalog) {
    for repo in &catalog.repos {
        let owners: Vec<&Project> = catalog
            .projects
            .iter()
            .filter(|project| project.repos.contains(&repo.id))
            .collect();
        assert_eq!(
            owners.len(),
            1,
            "{} is in {} projects",
            repo.name,
            owners.len()
        );
        assert_eq!(owners[0].id, repo.project, "{} names another", repo.name);
    }
    for project in &catalog.projects {
        let once: BTreeSet<&RepoId> = project.repos.iter().collect();
        assert_eq!(once.len(), project.repos.len(), "{}", project.name);
    }
}

/// A project's runs in `ws` are exactly the runs of its repositories,
/// removed ones too, and those of no repository it names its own (ADR
/// 0076: a project of none has runs too), History lists every run, and
/// the sidebar lists no run of a hidden project or a removed
/// repository.
pub fn assert_projects_hold(ws: &Workspace) {
    let catalog = ws.catalog();
    assert_one_project_each(catalog);
    for project in &catalog.projects {
        let its: BTreeSet<&str> =
            ws.runs_of(&project.id).map(|run| &*run.id.0).collect();
        let of_repos: BTreeSet<&str> = ws
            .runs()
            .iter()
            .filter(|run| match run.repos.first() {
                // A repository removed from it, its last one too, is
                // still the project's (ADR 0076).
                Some(home) => {
                    project.repos.contains(home)
                        || catalog
                            .repo_by_id(home)
                            .is_some_and(|repo| repo.project == project.id)
                }
                None => run.project == project.id,
            })
            .map(|run| &*run.id.0)
            .collect();
        assert_eq!(its, of_repos, "the runs of {}", project.name);
        let history: BTreeSet<&str> = ws
            .history_runs(Some(&project.id))
            .map(|run| &*run.id.0)
            .collect();
        assert_eq!(history, its, "History's runs of {}", project.name);
    }
    for rows in ws.project_rows("") {
        assert!(!rows.project.hidden, "{} is hidden", rows.project.name);
        for run in &rows.runs {
            assert!(!ws.in_removed_repo(run), "{} is listed", run.id.0);
        }
    }
    assert_hidden_out_of_sight(ws);
}

/// Hiding a project hides its runs from the sidebar, whatever the
/// filter, and from search, whichever project is open; History still
/// lists every one of them. The same goes for the runs of a repository
/// removed from its project.
pub fn assert_hidden_out_of_sight(ws: &Workspace) {
    use heiko_ui_remote::search::Pick;
    let catalog = ws.catalog();
    let gone: Vec<&RunView> = ws
        .runs()
        .iter()
        .filter(|run| ws.in_removed_repo(run))
        .collect();
    let everywhere: BTreeSet<&str> =
        ws.history_runs(None).map(|run| &*run.id.0).collect();
    for run in &gone {
        assert!(everywhere.contains(&*run.id.0), "History lost {}", run.id.0);
        // Its own title finds it nowhere.
        for filter in ["", run.title.as_str()] {
            for rows in ws.project_rows(filter) {
                assert!(
                    rows.runs.iter().all(|listed| listed.id != run.id),
                    "the sidebar lists {} of a hidden project",
                    run.id.0
                );
            }
        }
        assert!(
            ws.search_hits(&run.title)
                .iter()
                .all(|hit| hit.pick != Pick::Run(run.id.clone())),
            "search finds {} of a hidden project",
            run.id.0
        );
    }
    for project in catalog.projects.iter().filter(|project| project.hidden) {
        let hits = ws.search_hits(&project.name);
        assert!(
            hits.iter().all(|hit| {
                hit.pick != Pick::Project(project.id.clone())
                    && hit.pick != Pick::NewRunIn(project.id.clone())
            }),
            "search offers the hidden project {}",
            project.name
        );
        assert_eq!(ws.waiting_count(&project.id), 0, "{} asks", project.name);
        // Every run of it is in History, under it.
        let its = ws.runs_of(&project.id).count();
        assert_eq!(ws.history_runs(Some(&project.id)).count(), its);
    }
}

/// None of `plugins`' data of one project is what another project has:
/// each project's data names that project, as [`tagged`] makes it.
pub fn assert_data_stays_home(catalog: &Catalog, plugins: &[&str]) {
    for project in &catalog.projects {
        for (plugin, data) in &project.plugins {
            if !plugins.contains(&plugin.as_str()) {
                continue;
            }
            let of = data.json()["project"].as_str();
            assert_eq!(
                of,
                Some(project.id.as_str()),
                "{plugin}'s data in {} is of another project",
                project.name
            );
        }
    }
    for (project, settings) in &catalog.project_plugin_settings {
        for (plugin, value) in settings {
            if !plugins.contains(&plugin.as_str()) {
                continue;
            }
            let of = value.json()["project"].as_str();
            assert_eq!(
                of,
                Some(project.as_str()),
                "{plugin}'s settings went astray"
            );
        }
    }
}

/// A plugin's data for the project `id`, which names it.
pub fn tagged(id: &ProjectId, n: u64) -> heiko_ui_plugin::PluginValue {
    heiko_ui_plugin::PluginValue::from_json(
        serde_json::json!({ "project": id.as_str(), "n": n }),
    )
}
