//! The host's projects and their repositories (ADR 0075) against a
//! plain model of them: a list of projects, each with a name, whether
//! it is hidden, and its repositories by name, and the repositories
//! removed.
//!
//! The host is the real one, on a directory that outlives it, with a
//! forge that serves clones from a folder and folders of the person's
//! to add where they are. The rules are what the person and the host do
//! with projects: clone a repository from the forge or add a folder, as
//! a project of its own, into a new project by name, or into one there
//! already; add one again; hide a project; rename one; remove a
//! repository from its project; move one to another project; and close
//! heiko and start it again.
//!
//! What every case must show, after every step:
//! - every repository is in exactly one project
//!   ([`assert_one_project_each`]);
//! - the catalog lists the projects the model has, in its order, each
//!   with its name, its repositories and what is hidden;
//! - a restart changes none of it, and no id.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeSet,
    ops::ControlFlow,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig, NotAdded},
};
use heiko_ui_plugin::{ProjectId, RepoId, vcs::SetupStep};
use heiko_ui_remote::{catalog::Catalog, workspace::AddTo};
use heiko_vcs_host::{Identity, JjEnv};
use serde_json::json;

use crate::common::{
    LuauSettings as _,
    forge::FakeForge,
    projects::assert_one_project_each,
};

/// The repositories the forge serves, by full name: each clones under
/// its own name.
const SERVED: [&str; 4] = ["acme/lib0", "acme/lib1", "acme/lib2", "acme/lib3"];
/// The person's folders, by name.
const FOLDERS: [&str; 3] = ["app0", "app1", "app2"];
/// What projects are named and renamed: few, so that names meet.
const NAMES: [&str; 4] = ["work", "play", "lib0", "app1"];

/// A project as the model has it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    name: String,
    hidden: bool,
    /// Its repositories by name, each with whether it was removed.
    repos: Vec<(String, bool)>,
}

/// The projects, in the switcher's order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Model {
    projects: Vec<Shape>,
}

/// `base`, or the first of `base-2`, `base-3`… that `taken` lacks.
fn free(base: &str, taken: &[&str]) -> String {
    let mut name = base.to_owned();
    let mut n = 1;
    while taken.contains(&name.as_str()) {
        n += 1;
        name = format!("{base}-{n}");
    }
    name
}

impl Model {
    /// What `catalog` says of its projects, as the model keeps them.
    fn of(catalog: &Catalog) -> Self {
        let projects = catalog
            .projects
            .iter()
            .map(|project| Shape {
                name: project.name.clone(),
                hidden: project.hidden,
                repos: project
                    .repos
                    .iter()
                    .map(|id| {
                        let repo = catalog.repo_by_id(id).expect("listed");
                        (repo.name.clone(), repo.hidden)
                    })
                    .collect(),
            })
            .collect();
        Self { projects }
    }

    fn names(&self) -> Vec<&str> {
        self.projects.iter().map(|p| p.name.as_str()).collect()
    }

    /// Where the repository `repo` is: its project, and its place there.
    fn place(&self, repo: &str) -> Option<(usize, usize)> {
        self.projects.iter().enumerate().find_map(|(p, project)| {
            let r = project.repos.iter().position(|(name, _)| name == repo)?;
            Some((p, r))
        })
    }

    /// The repository `repo` is added, into what `into` says: `at` is the
    /// place of the project an id named, when there is such a project.
    /// An already-visible repository keeps its project; an unshown one
    /// moves into `into` when `into` names a target project, or revives
    /// where it was for [`AddTo::Own`].
    fn add(&mut self, repo: &str, into: &AddTo, at: Option<usize>) {
        if let Some((p, r)) = self.place(repo) {
            let was_shown =
                !self.projects[p].repos[r].1 && !self.projects[p].hidden;
            self.projects[p].repos[r].1 = false;
            let same_or_untargeted = was_shown
                || match into {
                    AddTo::Own => true,
                    AddTo::New(name) => {
                        let name = name.trim();
                        name.is_empty()
                            || (!self.projects[p].hidden
                                && self.projects[p].name == name)
                    }
                    AddTo::Project(_) => at.is_none() || at == Some(p),
                };
            if same_or_untargeted {
                self.projects[p].hidden = false;
                return;
            }
            self.projects[p].repos.remove(r);
        }
        let found = match into {
            AddTo::Own => None,
            AddTo::New(name) => self
                .projects
                .iter()
                .position(|project| !project.hidden && &project.name == name),
            AddTo::Project(_) => at,
        };
        match found {
            Some(p) => {
                self.projects[p].repos.push((repo.to_owned(), false));
                self.projects[p].hidden = false;
            }
            None => {
                let base = match into {
                    AddTo::New(name) => name.as_str(),
                    _ => repo,
                };
                let name = free(base, &self.names());
                self.projects.push(Shape {
                    name,
                    hidden: false,
                    repos: vec![(repo.to_owned(), false)],
                });
            }
        }
    }

    /// The name `p` gets when asked to be `name`.
    fn rename(&mut self, p: usize, name: &str) {
        if self.projects[p].name != name {
            self.projects[p].name = free(name, &self.names());
        }
    }

    /// Whether `repo` may be removed: it is listed. A project's last
    /// repository may go too; the project stays, with none (ADR 0076).
    fn remove(&mut self, repo: &str) -> bool {
        let Some((p, r)) = self.place(repo) else {
            return false;
        };
        let project = &mut self.projects[p];
        if project.repos[r].1 {
            return false;
        }
        project.repos[r].1 = true;
        true
    }

    /// Whether `repo` moves to the project at `to`: to another than its
    /// own. A project it leaves empty stays (ADR 0076).
    fn move_to(&mut self, repo: &str, to: usize) -> bool {
        let Some((p, r)) = self.place(repo) else {
            return false;
        };
        if p == to {
            return false;
        }
        let moved = self.projects[p].repos.remove(r);
        self.projects[to].repos.push(moved);
        true
    }
}

/// What outlives the host: heiko's directory, what the forge serves and
/// the person's folders.
struct Disk {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// A repository with one commit at `dir`.
fn commit_in(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "--quiet"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "README.md"]);
    git(dir, &["commit", "--quiet", "-m", "first"]);
}

impl Disk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for full_name in SERVED {
            commit_in(&root.join("forge").join(format!("{full_name}.git")));
        }
        for folder in FOLDERS {
            commit_in(&root.join("folders").join(folder));
        }
        for dir in ["home", "config/jj"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        Self { _dir: dir, root }
    }

    fn folder(&self, name: &str) -> PathBuf {
        self.root.join("folders").join(name)
    }

    /// heiko's identity under a config directory and a home of its own,
    /// both empty: none of the person's.
    fn identity(&self) -> Identity {
        let config = self.root.join("config");
        Identity {
            env: JjEnv {
                config_dir: Some(config.clone()),
                home_dir: Some(self.root.join("home")),
                vars: [(
                    "XDG_CONFIG_HOME".to_owned(),
                    config.display().to_string(),
                )]
                .into(),
                ..JjEnv::default()
            },
            ..Identity::default()
        }
    }

    /// A host started on what is on disk, as heiko starts: it opens what
    /// the list holds.
    fn start(&self) -> Host {
        self.start_with_events().0
    }

    /// The same, with its runs' events, for a window to attach to.
    fn start_with_events(
        &self,
    ) -> (
        Host,
        tokio::sync::mpsc::UnboundedReceiver<heiko_agent::event::RunEvent>,
    ) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let store = runtime
            .block_on(heiko_store_sqlite::open(self.root.join("runs.db")))
            .unwrap();
        let config = HostConfig {
            credentials: Credentials::new(self.root.join("config")),
            model: Some("gpt-6-luna".into()),
            store: self.root.join("runs.db"),
            repos: self.root.join("data/repos"),
            settings: self.root.join("models.json"),
            project_list: self.root.join("projects.json"),
            home: Some(self.root.join("home")),
            services: heiko_ui_plugin::Services::default().offer(
                heiko_ui_plugin::services::names::IDENTITY,
                self.identity(),
            ),
        };
        let agent =
            heiko_agent::agent::Agent::new(ScriptedModel::new()).name("coder");
        heiko::install();
        let (host, events) =
            Host::with_agent_no_jobs(runtime, agent, store, config);
        let web = format!("file://{}", self.root.join("forge").display());
        let host = host
            .with_luau_settings(
                heiko_luau_plugins::names::MEMORY,
                json!({ "after_each_run": false }),
            )
            .with_forge(std::sync::Arc::new(
                FakeForge::at(web).signed_in("cfcosta"),
            ))
            .with_listed_repos()
            .unwrap();
        (host, events)
    }
}

fn go_on(_: SetupStep) -> ControlFlow<()> {
    ControlFlow::Continue(())
}

/// What `catalog` keeps of each project and repository beyond the
/// model's shape: their ids, where a repository came from and its main
/// chat, which a restart must keep.
fn kept(catalog: &Catalog) -> serde_json::Value {
    let projects: Vec<_> = catalog
        .projects
        .iter()
        .map(|project| {
            json!({
                "id": project.id, "name": project.name,
                "repos": project.repos, "hidden": project.hidden,
            })
        })
        .collect();
    let repos: Vec<_> = catalog
        .repos
        .iter()
        .map(|repo| {
            json!({
                "id": repo.id, "name": repo.name, "path": repo.path,
                "project": repo.project, "hidden": repo.hidden,
                "forge": repo.forge, "kind": repo.kind,
            })
        })
        .collect();
    json!({
        "projects": projects, "repos": repos, "open": catalog.open_projects,
    })
}

struct Hosts {
    disk: Disk,
    /// The host, between two closings.
    host: Option<Host>,
    model: Model,
}

impl Hosts {
    fn new() -> Self {
        let disk = Disk::new();
        let host = disk.start();
        // What the host lists from the start: heiko's own repositories,
        // when it has any.
        let model = Model::of(&host.block_on(host.catalog()));
        Self {
            disk,
            host: Some(host),
            model,
        }
    }

    fn host(&self) -> &Host {
        self.host.as_ref().expect("heiko is open")
    }

    fn catalog(&self) -> Catalog {
        let host = self.host();
        host.block_on(host.catalog())
    }

    /// A project of the host's, when it has one: its place and its id.
    fn pick_project(&self, tc: &TestCase) -> Option<(usize, ProjectId)> {
        let ids: Vec<ProjectId> = self
            .catalog()
            .projects
            .iter()
            .map(|project| project.id.clone())
            .collect();
        let last = ids.len().checked_sub(1)?;
        let at = tc.draw(gs::integers::<usize>().max_value(last));
        Some((at, ids[at].clone()))
    }

    /// Where something is added: a project of its own, a new one by
    /// name, one there, or one that is not.
    fn pick_into(&self, tc: &TestCase) -> (AddTo, Option<usize>) {
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 => (AddTo::Own, None),
            1 => {
                let name = tc.draw(gs::sampled_from(NAMES.to_vec()));
                (AddTo::New(name.to_owned()), None)
            }
            2 => (AddTo::Project("nowhere".into()), None),
            _ => match self.pick_project(tc) {
                Some((at, id)) => (AddTo::Project(id), Some(at)),
                None => (AddTo::Own, None),
            },
        }
    }

    /// A repository listed, removed or not, by name, when there is one.
    fn pick_repo(&self, tc: &TestCase) -> Option<String> {
        let names: Vec<String> = self
            .model
            .projects
            .iter()
            .flat_map(|project| &project.repos)
            .map(|(name, _)| name.clone())
            .collect();
        (!names.is_empty()).then(|| tc.draw(gs::sampled_from(names)))
    }

    /// The person hides the project `id`, as the interface asks the
    /// host: in what every interface shares, and in the list.
    fn hide(&mut self, at: usize, id: &ProjectId) {
        let host = self.host();
        let _ = host.hide_project_crdt(id.as_str(), None);
        host.block_on(host.save_crdt()).unwrap();
        host.block_on(host.hide_project(id)).unwrap();
        self.model.projects[at].hidden = true;
    }

    fn clone_into(&mut self, full_name: &str, into: &AddTo, at: Option<usize>) {
        let host = self.host();
        let repo = host
            .block_on(host.clone_from_forge_into(full_name, into))
            .unwrap();
        let name = full_name.split_once('/').unwrap().1;
        assert_eq!(repo.name, name);
        self.model.add(name, into, at);
    }

    fn add_folder(&mut self, name: &str, into: AddTo, at: Option<usize>) {
        let host = self.host();
        let folder = self.disk.folder(name);
        let added =
            host.block_on(host.add_local_into(&folder, into.clone(), go_on));
        // A folder the sidebar shows is not added twice; one removed
        // from its project, or whose project is hidden, is listed again
        // where it was.
        let shows = self.model.place(name).map(|(p, r)| {
            let project = &self.model.projects[p];
            !project.repos[r].1 && !project.hidden
        });
        match (added, shows) {
            (Err(NotAdded::Listed { name: as_name, .. }), Some(true)) => {
                assert_eq!(as_name, name);
            }
            (Ok(repo), None | Some(false)) => {
                assert_eq!(repo.name, name);
                self.model.add(name, &into, at);
            }
            (Ok(_), Some(true)) => panic!("{name} was added twice"),
            (Err(error), _) => panic!("{name} was not added: {error}"),
        }
    }

    /// heiko closes and starts again on what it kept: the catalog lists
    /// what it listed, under the same ids.
    fn restart(&mut self) {
        self.imported();
        let before = kept(&self.catalog());
        drop(self.host.take());
        self.host = Some(self.disk.start());
        self.imported();
        assert_eq!(kept(&self.catalog()), before, "a restart changed the list");
    }

    /// Waits until every import ends.
    fn imported(&self) {
        let started = Instant::now();
        while self.host().is_importing() {
            assert!(
                started.elapsed() < Duration::from_secs(60),
                "an import never ends"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Every repository is in exactly one project, and the catalog lists
    /// what the model does.
    fn check(&self) {
        let catalog = self.catalog();
        assert_one_project_each(&catalog);
        assert_eq!(Model::of(&catalog), self.model);
        let names: BTreeSet<&str> = self.model.names().into_iter().collect();
        assert_eq!(names.len(), self.model.projects.len(), "a name twice");
        let ids: BTreeSet<&RepoId> =
            catalog.repos.iter().map(|repo| &repo.id).collect();
        assert_eq!(ids.len(), catalog.repos.len(), "an id twice");
        // What every interface shares hides no project the list shows:
        // an interface would hide it again.
        let hidden = self.host().crdt_state().hidden_projects;
        for project in catalog.projects.iter().filter(|p| !p.hidden) {
            assert!(
                !hidden.contains(&project.id.0),
                "{} is listed, and hidden for every interface",
                project.name
            );
        }
        // What is listed is what is neither removed nor in a hidden
        // project.
        for project in &self.model.projects {
            for (name, removed) in &project.repos {
                let own = catalog.repo(name).unwrap().kind.is_some();
                assert_eq!(
                    catalog.is_listed(name),
                    !own && !removed && !project.hidden,
                    "{name}"
                );
            }
        }
    }
}

#[hegel::state_machine]
impl Hosts {
    /// A repository is cloned from the forge: a new one, or one cloned
    /// before.
    #[rule(weight = 3)]
    fn clone_from_the_forge(&mut self, tc: TestCase) {
        let full_name = tc.draw(gs::sampled_from(SERVED.to_vec()));
        let (into, at) = self.pick_into(&tc);
        self.clone_into(full_name, &into, at);
    }

    /// A folder of the person's is added: a new one, or one added
    /// before.
    #[rule(weight = 3)]
    fn add_a_folder(&mut self, tc: TestCase) {
        let name = tc.draw(gs::sampled_from(FOLDERS.to_vec()));
        let (into, at) = self.pick_into(&tc);
        self.add_folder(name, into, at);
    }

    #[rule(weight = 2)]
    fn hide_a_project(&mut self, tc: TestCase) {
        let Some((at, id)) = self.pick_project(&tc) else {
            tc.reject()
        };
        self.hide(at, &id);
    }

    #[rule(weight = 2)]
    fn rename_a_project(&mut self, tc: TestCase) {
        let Some((at, id)) = self.pick_project(&tc) else {
            tc.reject()
        };
        let name = tc.draw(gs::sampled_from(NAMES.to_vec()));
        self.model.rename(at, name);
        let host = self.host();
        host.block_on(host.rename_project(&id, name)).unwrap();
        // No name is none: the project keeps the one it has.
        assert!(host.block_on(host.rename_project(&id, "  ")).is_err());
    }

    #[rule(weight = 2)]
    fn remove_a_repository(&mut self, tc: TestCase) {
        let Some(name) = self.pick_repo(&tc) else {
            tc.reject()
        };
        let may = self.model.remove(&name);
        let host = self.host();
        let removed = host.block_on(host.remove_repo(&name)).is_ok();
        assert_eq!(removed, may, "removing {name}");
    }

    #[rule(weight = 3)]
    fn move_a_repository(&mut self, tc: TestCase) {
        let Some(name) = self.pick_repo(&tc) else {
            tc.reject()
        };
        let (to, id) = self.pick_project(&tc).expect("it is in one");
        let may = self.model.move_to(&name, to);
        let host = self.host();
        let moved = host.block_on(host.move_repo(&name, &id)).is_ok();
        assert_eq!(moved, may, "moving {name}");
        assert!(
            host.block_on(host.move_repo(&name, &"nowhere".into()))
                .is_err()
        );
    }

    #[rule(weight = 2)]
    fn close_and_start_again(&mut self, _tc: TestCase) {
        self.restart();
    }

    #[invariant]
    fn the_host_lists_what_the_model_does(&mut self, _tc: TestCase) {
        self.check();
    }
}

fn run(tc: TestCase, steps: i64) {
    let hosts = Hosts::new();
    hosts.check();
    hegel::stateful::machine(hosts).steps(steps).run(tc);
}

/// After any sequence of cloning, adding, hiding, renaming, removing
/// and moving, and any restart between, every repository is in exactly
/// one project, the catalog lists what was asked, and a restart changes
/// nothing (ADR 0075).
// A real host per case, and real clones.
#[hegel::test(test_cases = 20, suppress_health_check = [HealthCheck::TooSlow])]
fn every_repository_stays_in_exactly_one_project(tc: TestCase) {
    run(tc, 14);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn every_repository_stays_in_exactly_one_project_nightly(tc: TestCase) {
    run(tc, 30);
}

/// Repositories added together under one new name share one project,
/// one added into a project there joins it, and a restart keeps both.
#[test]
fn repositories_added_under_one_name_share_a_project() {
    let mut hosts = Hosts::new();
    let own = hosts.model.projects.len();
    let work = AddTo::New("work".into());
    hosts.clone_into("acme/lib0", &work, None);
    hosts.add_folder("app0", work.clone(), None);
    hosts.check();
    let id = hosts.host().project_of("lib0").unwrap();
    assert_eq!(hosts.host().project_of("app0"), Some(id.clone()));
    hosts.clone_into("acme/lib1", &AddTo::Project(id.clone()), Some(own));
    hosts.check();
    assert_eq!(
        hosts.model.projects[own].repos,
        [("lib0", false), ("app0", false), ("lib1", false)]
            .map(|(name, removed)| (name.to_owned(), removed))
    );
    hosts.restart();
    hosts.check();
    assert_eq!(hosts.host().project_of("lib1"), Some(id));
}

/// A folder added into a hidden project shows the project again, and a
/// restart keeps it shown: the hiding every interface shares is taken
/// back too.
#[test]
fn a_folder_added_into_a_hidden_project_shows_it_for_good() {
    let mut hosts = Hosts::new();
    let own = hosts.model.projects.len();
    hosts.clone_into("acme/lib0", &AddTo::Own, None);
    let id = hosts.host().project_of("lib0").unwrap();
    hosts.hide(own, &id);
    hosts.check();
    hosts.add_folder("app0", AddTo::Project(id.clone()), Some(own));
    hosts.check();
    assert!(!hosts.catalog().project(&id).unwrap().hidden);
    assert!(
        !hosts.host().crdt_state().hidden_projects.contains(&id.0),
        "the project is shown in the list and hidden for every interface"
    );
    hosts.restart();
    hosts.check();
}

/// A project stays when its last repository moves away or is removed:
/// a project may hold none (ADR 0076).
#[test]
fn a_project_stays_when_its_last_repository_goes() {
    let mut hosts = Hosts::new();
    hosts.clone_into("acme/lib0", &AddTo::Own, None);
    hosts.clone_into("acme/lib1", &AddTo::Own, None);
    let host = hosts.host();
    let (from, to) = (
        host.project_of("lib0").unwrap(),
        host.project_of("lib1").unwrap(),
    );
    host.block_on(host.move_repo("lib0", &to)).unwrap();
    let catalog = hosts.catalog();
    assert!(catalog.project(&from).is_some(), "the empty project stays");
    assert!(catalog.repos_of(&from).is_empty());
    assert_eq!(catalog.repos_of(&to).len(), 2);
    assert_one_project_each(&catalog);
    // Both may go; the project stays, with none.
    let host = hosts.host();
    host.block_on(host.remove_repo("lib0")).unwrap();
    host.block_on(host.remove_repo("lib1")).unwrap();
    assert!(hosts.catalog().project(&to).is_some());
    let before = kept(&hosts.catalog());
    hosts.model = Model::of(&hosts.catalog());
    hosts.restart();
    assert_eq!(kept(&hosts.catalog()), before);
}

/// Waits, running the window, until `done`.
fn until(
    cx: &mut gpui::VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut gpui::VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A project the person hid, whose repository is cloned again, is
/// listed again on the interface too, and stays listed through the
/// catalogs that follow: the host takes the hiding back for every
/// interface, not only in its own list.
#[gpui::test]
fn a_hidden_project_cloned_again_stays_shown_on_the_interface(
    cx: &mut gpui::TestAppContext,
) {
    use heiko_ui_remote::{Workspace, WorkspaceEvent};

    cx.executor().allow_parking();
    let disk = Disk::new();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
    let (host, events) = disk.start_with_events();
    host.block_on(host.clone_from_forge("acme/lib0")).unwrap();
    // Another stays listed, as the sidebar asks before it hides one.
    host.block_on(host.clone_from_forge("acme/lib1")).unwrap();
    let (id, other) = (
        host.project_of("lib0").unwrap(),
        host.project_of("lib1").unwrap(),
    );
    let host = cx.update(|_, cx| host.attach(&workspace, events, cx));
    let listed = |cx: &mut gpui::VisualTestContext, id: &ProjectId| {
        workspace.read_with(cx, |ws, _| ws.catalog().is_listed_project(id))
    };
    until(&mut cx, "the host's catalog", |cx| listed(cx, &id));

    workspace.update(&mut cx, |ws, cx| ws.remove_project(&id, cx));
    until(&mut cx, "the host to hide the project", |_| {
        host.block_on(host.catalog())
            .project(&id)
            .is_some_and(|project| project.hidden)
            && !host.catalog_pending()
    });
    assert!(!listed(&mut cx, &id));

    // The person clones it again, from the repositories they pick.
    workspace.update(&mut cx, |_, cx| {
        cx.emit(WorkspaceEvent::CloneRepos {
            repos: vec!["acme/lib0".into()],
            into: AddTo::Own,
        })
    });
    until(&mut cx, "the project to be listed again", |cx| {
        listed(cx, &id)
    });
    // The host sends another catalog, as it does whenever anything it
    // lists changes: the project is still shown.
    host.block_on(host.rename_project(&other, "renamed"))
        .unwrap();
    host.catalog_changed();
    until(&mut cx, "the next catalog", |cx| {
        workspace.read_with(cx, |ws, _| {
            ws.catalog().project_name(&other) == "renamed"
        })
    });
    assert!(
        listed(&mut cx, &id),
        "the project the person cloned again was hidden by the next catalog"
    );
    host.cancel_all();
    host.detach();
}

/// First-run onboarding requires a project name before cloning and, when two
/// repositories are chosen and the user immediately clicks "Skip to app",
/// puts both repositories into one shared project instead of creating two
/// separate single-repository projects.
#[gpui::test]
fn onboarding_two_repos_and_skip_to_app_creates_one_project_with_both_repos(
    cx: &mut gpui::TestAppContext,
) {
    use heiko_ui_remote::{
        Workspace,
        route::Route,
        setup::{RepoChoice, Setup, SetupStep},
    };

    cx.executor().allow_parking();
    let disk = Disk::new();
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut cx = gpui::VisualTestContext::from_window(window.into(), cx);
    let (host, events) = disk.start_with_events();
    let host = cx.update(|_, cx| host.attach(&workspace, events, cx));

    workspace.update(&mut cx, |ws, cx| {
        ws.set_setup(
            Setup {
                repos: ["acme/lib0", "acme/lib1"]
                    .into_iter()
                    .map(|name| RepoChoice {
                        name: name.into(),
                        description: String::new(),
                        branch: "main".into(),
                        selected: true,
                        pushed_at: String::new(),
                        remote: None,
                    })
                    .collect(),
                ..Setup::default()
            },
            cx,
        );
        ws.start_setup(SetupStep::Repos, cx);
        // Blank project name blocks submission and emits nothing.
        ws.clone_selected(cx);
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
        assert!(ws.setup().clones.is_empty());

        // Naming the project submits both repositories into one project.
        ws.set_project_name("heiko", cx);
        ws.clone_selected(cx);
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Ready));
        // Immediately clicking "Skip to app" goes to the app.
        ws.finish_setup(cx);
        assert_eq!(ws.route(), &Route::NewRun);
    });

    until(
        &mut cx,
        "both repositories to arrive in one project",
        |cx| {
            workspace.read_with(cx, |ws, _| {
                let projects: Vec<_> = ws.catalog().listed_projects().collect();
                projects.len() == 1
                    && ws.catalog().repos_of(&projects[0].id).len() == 2
            })
        },
    );

    workspace.read_with(&cx, |ws, _| {
        let projects: Vec<_> = ws.catalog().listed_projects().collect();
        assert_eq!(
            projects.len(),
            1,
            "onboarding must create 1 project, got {projects:?}"
        );
        assert_eq!(projects[0].name, "heiko");
        assert_eq!(ws.open_project().as_ref(), Some(&projects[0].id));
        let mut repo_names: Vec<_> = ws
            .catalog()
            .repos_of(&projects[0].id)
            .into_iter()
            .map(|r| r.name.clone())
            .collect();
        repo_names.sort();
        assert_eq!(repo_names, ["lib0", "lib1"]);
        assert_one_project_each(ws.catalog());
    });

    host.cancel_all();
    host.detach();
}
