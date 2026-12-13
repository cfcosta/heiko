//! Where the host keeps its files, and the repositories it lists.

use super::*;

/// What the host needs to start.
#[derive(Debug, Clone)]
pub struct HostConfig {
    /// Where sign-ins and keys are kept.
    pub credentials: Credentials,
    /// The model runs use when nothing else is chosen; `None` takes the
    /// provider's first (`Models::fit`).
    pub model: Option<String>,
    /// The run store, usually `$XDG_DATA_HOME/heiko/runs.db`.
    pub store: PathBuf,
    /// Where checkouts live, usually `$XDG_DATA_HOME/heiko/repos`.
    pub repos: PathBuf,
    /// The user's model choices, usually `$XDG_CONFIG_HOME/heiko/models.json`.
    pub settings: PathBuf,
    /// The projects heiko lists and their repositories, usually
    /// `$XDG_DATA_HOME/heiko/projects.json`.
    pub project_list: PathBuf,
    /// The person's home, where plugins find the other tools' files they
    /// say they read (`Manifest::reads`): `$HOME` in the app. `None`
    /// gives plugins no home, as in tests.
    pub home: Option<PathBuf>,
    /// What the app gives its plugins beside the host's own services:
    /// the person's identity for commits, their skills, how memory
    /// searches (`heiko::app_services`). None, as in tests,
    /// gives them their defaults.
    pub services: heiko_ui_plugin::Services,
}

impl HostConfig {
    /// The model runs use when nothing else is chosen, as the person
    /// said it (`--model`); empty for the provider's first
    /// ([`Host::default_model`]).
    pub fn default_model(&self) -> String {
        self.model.clone().unwrap_or_default()
    }

    /// Resolves `$XDG_DATA_HOME/heiko` or `~/.local/share/heiko`, returning an
    /// error if neither `XDG_DATA_HOME` nor `HOME` is set.
    pub fn try_data_dir() -> anyhow::Result<PathBuf> {
        use etcetera::BaseStrategy as _;
        let base = etcetera::base_strategy::Xdg::new()
            .map(|xdg| xdg.data_dir())
            .ok()
            .or_else(|| {
                std::env::var_os("XDG_DATA_HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
            })
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "neither XDG_DATA_HOME nor HOME is set; cannot locate \
                     heiko's data directory"
                )
            })?;
        Ok(base.join("heiko"))
    }

    /// `$XDG_DATA_HOME/heiko`, or `~/.local/share/heiko`.
    pub fn data_dir() -> PathBuf {
        Self::try_data_dir()
            .unwrap_or_else(|_| std::env::temp_dir().join("heiko"))
    }

    /// `models.json` in heiko's config directory.
    pub fn default_settings() -> PathBuf {
        Credentials::default_dir().dir.join("models.json")
    }

    /// `interface.json` in heiko's config directory: the interface's own
    /// settings, such as `reduce_motion`.
    pub fn default_interface_settings() -> PathBuf {
        Credentials::default_dir().dir.join("interface.json")
    }

    /// The directory of a kind of heiko's own repository whose root is
    /// `root` (`KindHost::root`): beside the clones', in heiko's data
    /// directory.
    pub fn kind_dir(&self, root: &str) -> PathBuf {
        self.repos.parent().unwrap_or(&self.repos).join(root)
    }

    /// The kind of heiko's own repository at `path`, of those the plugins
    /// keep (`UiPlugin::repo_kinds`), with the plugin that keeps it.
    pub fn kind_of(
        &self,
        path: &Path,
    ) -> Option<(&'static str, heiko_ui_plugin::kinds::KindHost)> {
        use heiko_ui_plugin::kinds::KindList;
        crate::hosted::repo_kinds().into_iter().find(|(_, kind)| {
            let dir = self.kind_dir(kind.root);
            match kind.list {
                KindList::One { .. } => path == dir,
                KindList::Each { .. } => path.parent() == Some(dir.as_path()),
            }
        })
    }

    /// Where clones from the forge `id` (`Forge::id`) live, each a
    /// checkout of its own, under its full name, such as `<owner>/<name>`.
    pub fn forge_dir(&self, id: &str) -> PathBuf {
        self.repos.join(id)
    }

    /// heiko's own directory for the local repository `id` (ADR 0043), out
    /// of the person's folder: the main chat's workspace, the runs', and
    /// what plugins keep for it (`RepoCtx::dir`).
    pub fn local_dir(&self, id: &RepoId) -> PathBuf {
        self.repos.join("local").join(&id.0)
    }

    /// heiko's directory for data shared by every repository, where each
    /// plugin keeps its own (`HostCx::plugin_dir`).
    pub fn shared_dir(&self) -> PathBuf {
        self.repos.parent().unwrap_or(&self.repos).to_owned()
    }

    /// Where per-run project workspaces live (`<data>/runs`, ADR 0076).
    pub fn runs_dir(&self) -> PathBuf {
        self.shared_dir().join("runs")
    }

    /// Where heiko-managed per-project state and megamerge workspaces live
    /// (`<data>/projects`, ADR 0078).
    pub fn projects_dir(&self) -> PathBuf {
        self.shared_dir().join("projects")
    }

    /// heiko's directory for `project` (`<data>/projects/<project-id>`).
    pub fn project_dir(&self, project: &ProjectId) -> PathBuf {
        self.projects_dir().join(project.as_str())
    }

    /// The root directory of `project`'s always-on megamerge workspace
    /// (`<data>/projects/<project-id>/workspace`, ADR 0078 §1).
    pub fn project_workspace_dir(&self, project: &ProjectId) -> PathBuf {
        self.project_dir(project).join("workspace")
    }

    /// The interactive directory `Open terminal` and `Open in editor`
    /// target for `project` given its active `repo_names` (ADR 0078 §1):
    /// - `None` when `repo_names` is empty (0-repository project);
    /// - `Some(<workspace>/<repo>)` for a 1-repository project so tools,
    ///   `.envrc`, VCS, and LSPs run directly at the repository root;
    /// - `Some(<workspace>)` when `repo_names` mounts 2 or more
    ///   repositories.
    pub fn project_interactive_dir(
        &self,
        project: &ProjectId,
        repo_names: &[String],
    ) -> Option<PathBuf> {
        match repo_names {
            [] => None,
            [only] => Some(self.project_workspace_dir(project).join(only)),
            _ => Some(self.project_workspace_dir(project)),
        }
    }

    /// The checkout directory for the clone at `path`: its name and a
    /// hash of its full path, so two clones with one name get two
    /// checkouts. A repository of heiko's own, and a clone heiko made among
    /// the checkouts (from the forge, [`Self::forge_dir`]), is its
    /// checkout.
    pub fn checkout_dir_of(&self, path: &Path) -> PathBuf {
        // heiko's own repositories are checkouts where they are.
        if self.kind_of(path).is_some()
            || path.starts_with(&self.repos)
            || path.starts_with(canonical(&self.repos))
        {
            return path.to_owned();
        }
        let full = canonical(path);
        self.repos.join(format!(
            "{}-{:08x}",
            dir_name(&full),
            fnv(&full.to_string_lossy())
        ))
    }

    /// Async counterpart to [`Self::checkout_dir_of`], resolving symlinks
    /// via `tokio::fs::canonicalize` without blocking a Tokio worker.
    pub async fn checkout_dir_of_async(&self, path: &Path) -> PathBuf {
        if self.kind_of(path).is_some() || path.starts_with(&self.repos) {
            return path.to_owned();
        }
        let repos_canonical = tokio::fs::canonicalize(&self.repos)
            .await
            .unwrap_or_else(|_| self.repos.clone());
        if path.starts_with(&repos_canonical) {
            return path.to_owned();
        }
        let full = tokio::fs::canonicalize(path)
            .await
            .unwrap_or_else(|_| path.to_owned());
        self.repos.join(format!(
            "{}-{:08x}",
            dir_name(&full),
            fnv(&full.to_string_lossy())
        ))
    }
}

pub(super) fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// A directory's last component, or `checkout`.
pub(super) fn dir_name(path: &Path) -> String {
    path.file_name().map_or("checkout".into(), |name| {
        name.to_string_lossy().into_owned()
    })
}

/// The projects heiko lists and their repositories, as `projects.json`
/// keeps them (ADR 0075). A repository belongs to exactly one project.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ProjectList {
    /// In the switcher's order.
    pub(super) projects: Vec<ListedProject>,
    pub(super) repos: Vec<Listed>,
    /// The projects the sidebar shows open.
    #[serde(default)]
    pub(super) open: Vec<ProjectId>,
    /// Conversations closed: History lists them, the sidebar does not.
    #[serde(default)]
    pub(super) closed: Vec<String>,
}

/// A listed project: its own id, which a new name keeps, its name, and
/// its repositories, the home first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct ListedProject {
    pub(super) id: ProjectId,
    pub(super) name: String,
    pub(super) repos: Vec<RepoId>,
    /// Removed from the switcher: its runs keep it, and History names
    /// it.
    #[serde(default)]
    pub(super) hidden: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Listed {
    /// Its own id, given as it is first listed.
    pub(super) id: RepoId,
    pub(super) name: String,
    pub(super) path: PathBuf,
    /// Removed from its project: not listed, but its runs keep it.
    #[serde(default)]
    pub(super) hidden: bool,
    /// Cloned from the forge, as its full name (`owner/name`): updates
    /// fetch from there.
    #[serde(default)]
    pub(super) forge: Option<String>,
    /// A repository of heiko's own, the plugins repository (ADR 0027) or an
    /// agent's (ADR 0037): made here, not cloned, and listed though it is
    /// not from the forge.
    #[serde(default)]
    pub(super) kind: Option<String>,
    /// A local repository, worked in the person's folder (ADR 0043), at
    /// `path`: what opens it again.
    #[serde(default)]
    pub(super) local: Option<Local>,
}

/// What the host keeps of a local repository (ADR 0043) to open it
/// again: its folder, and heiko's directories for it, under
/// [`HostConfig::local_dir`], each named once, as it was added, and
/// never made again from the folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Local {
    /// The person's folder, as inspecting it found it.
    pub(super) folder: PathBuf,
    /// The main chat's workspace's directory.
    pub(super) main_dir: PathBuf,
    /// Where the runs' workspaces are (`local::runs_dir_name`).
    pub(super) runs_dir: PathBuf,
    /// The main chat's workspace's name, as the setup picked it.
    pub(super) main_workspace: String,
    /// Where pushes go, chosen as it was added.
    pub(super) push: PushTo,
    /// The untracked paths in the folder linked into each run's
    /// workspace: none until the person names some.
    pub(super) links: Vec<PathBuf>,
}

/// Where a local repository's pushes go (ADR 0043): to the forge when
/// its `origin` is there and the forge's sign-in could push to it as it
/// was added, else nowhere, which hides Push and pull requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum PushTo {
    Nowhere,
    /// The forge's repository, by its full name (`owner/name`), reached
    /// with the sign-in's token.
    Forge(String),
}

impl ProjectList {
    /// The list `path` keeps, or an empty one. A file that does not read
    /// is set aside. What it says of projects and repositories is made to
    /// hold together ([`Self::settle`]).
    pub(super) async fn load(path: &Path) -> Self {
        let mut list: Self = match tokio::fs::read_to_string(path).await {
            Ok(text) => match serde_json::from_str(&text) {
                Ok(list) => list,
                Err(error) => {
                    heiko_ai::files::backup_corrupt_async(path, &error).await;
                    Self::default()
                }
            },
            Err(_) => Self::default(),
        };
        list.settle();
        list
    }

    /// Makes every repository belong to exactly one project: a project
    /// names each of its repositories once and no repository the list
    /// lacks; a repository two projects name stays in the first; one no
    /// project names gets a project of its own; a project left with no
    /// repository goes, and one that is not listed ([`Self::lists`]) has
    /// no place among the open ones.
    pub(super) fn settle(&mut self) {
        let mut taken: std::collections::BTreeSet<RepoId> = Default::default();
        let known: Vec<RepoId> =
            self.repos.iter().map(|listed| listed.id.clone()).collect();
        for project in &mut self.projects {
            project
                .repos
                .retain(|id| known.contains(id) && taken.insert(id.clone()));
        }
        let lone: Vec<(RepoId, String, bool)> = self
            .repos
            .iter()
            .filter(|listed| !taken.contains(&listed.id))
            .map(|listed| {
                (listed.id.clone(), listed.name.clone(), listed.hidden)
            })
            .collect();
        for (id, name, hidden) in lone {
            let name = self.free_project_name(&name);
            self.projects.push(ListedProject {
                id: new_project_id(),
                name,
                repos: vec![id],
                hidden,
            });
        }
        let projects: Vec<ProjectId> = self
            .projects
            .iter()
            .filter(|project| self.lists(&project.id))
            .map(|project| project.id.clone())
            .collect();
        self.open.retain(|id| projects.contains(id));
    }

    pub(super) async fn save(&self, path: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        super::write_atomic(path, json.as_bytes()).await
    }

    /// The id of the repository listed as `name`.
    ///
    /// # Panics
    ///
    /// When none is: callers ask for one they just listed.
    pub(super) fn id_of(&self, name: &str) -> RepoId {
        self.repo(name)
            .map(|listed| listed.id.clone())
            .expect("the repository is listed")
    }

    /// The repository listed as `name`, removed or not.
    pub(super) fn repo(&self, name: &str) -> Option<&Listed> {
        self.repos.iter().find(|listed| listed.name == name)
    }

    pub(super) fn repo_mut(&mut self, name: &str) -> Option<&mut Listed> {
        self.repos.iter_mut().find(|listed| listed.name == name)
    }

    pub(super) fn repo_by_id(&self, id: &RepoId) -> Option<&Listed> {
        self.repos.iter().find(|listed| &listed.id == id)
    }

    pub(super) fn project(&self, id: &ProjectId) -> Option<&ListedProject> {
        self.projects.iter().find(|project| &project.id == id)
    }

    pub(super) fn project_mut(
        &mut self,
        id: &ProjectId,
    ) -> Option<&mut ListedProject> {
        self.projects.iter_mut().find(|project| &project.id == id)
    }

    /// The project the repository `repo` belongs to: exactly one.
    pub(super) fn project_of(&self, repo: &RepoId) -> Option<&ListedProject> {
        self.projects
            .iter()
            .find(|project| project.repos.contains(repo))
    }

    /// The project of the repository listed as `name`.
    pub(super) fn project_of_named(
        &self,
        name: &str,
    ) -> Option<&ListedProject> {
        self.project_of(&self.repo(name)?.id)
    }

    /// The repositories of `project` the person has not removed, in the
    /// project's order.
    pub(super) fn repos_of(&self, project: &ProjectId) -> Vec<&Listed> {
        self.project(project)
            .into_iter()
            .flat_map(|project| &project.repos)
            .filter_map(|id| self.repo_by_id(id))
            .filter(|listed| !listed.hidden)
            .collect()
    }

    /// Whether the project `id` is listed: it is not removed. Projects
    /// with 0 repositories stay listed (ADR 0076).
    pub(super) fn lists(&self, id: &ProjectId) -> bool {
        self.project(id).is_some_and(|project| !project.hidden)
    }

    /// Whether the repository listed as `name` shows: neither it nor its
    /// project is removed.
    pub(super) fn shows(&self, name: &str) -> bool {
        self.repo(name).is_some_and(|listed| !listed.hidden)
            && self
                .project_of_named(name)
                .is_some_and(|project| !project.hidden)
    }

    pub(super) fn admits_repo_destination(&self, id: &ProjectId) -> bool {
        self.project(id).is_some_and(|project| {
            !project.hidden
                && project
                    .repos
                    .first()
                    .and_then(|repo| self.repo_by_id(repo))
                    .is_none_or(|repo| repo.kind.is_none())
        })
    }

    pub(super) fn admits_repo_operation(
        &self,
        name: &str,
        scope: &heiko_ui_state::workspace::RepoOperation,
    ) -> bool {
        self.repo(name).is_some_and(|listed| {
            !listed.hidden
                && listed.kind.is_none()
                && listed.id == scope.repository
        }) && self
            .project_of(&scope.repository)
            .is_some_and(|project| !project.hidden && project.id == scope.owner)
    }

    /// Puts the repository `repo`, just listed, into the project `into`
    /// says, and returns that project's id: one of its own under `name`,
    /// a new one under the name given (which the repositories added
    /// with that name share), or one there already. A project that is
    /// not there stands for one of its own.
    fn put_into(
        &mut self,
        repo: RepoId,
        name: &str,
        into: &AddTo,
    ) -> ProjectId {
        let found = match into {
            AddTo::Own => None,
            AddTo::New(named) => {
                let named = named.trim();
                (!named.is_empty())
                    .then(|| {
                        self.projects.iter().position(|project| {
                            self.lists(&project.id) && project.name == named
                        })
                    })
                    .flatten()
            }
            AddTo::Project(id) => {
                self.projects.iter().position(|project| &project.id == id)
            }
        };
        match found {
            Some(at) => {
                let project = &mut self.projects[at];
                project.repos.push(repo);
                project.hidden = false;
                project.id.clone()
            }
            None => {
                let named = match into {
                    AddTo::New(named) if !named.trim().is_empty() => {
                        named.trim()
                    }
                    _ => name,
                };
                let id = new_project_id();
                self.projects.push(ListedProject {
                    id: id.clone(),
                    name: self.free_project_name(named),
                    repos: vec![repo],
                    hidden: false,
                });
                id
            }
        }
    }

    /// Lists the clone at `path`, a canonical path, in the project `into`
    /// says, or lists it again where it was if it was removed, and
    /// returns its name: the directory's, made unique.
    pub(super) fn list(&mut self, path: &Path, into: &AddTo) -> String {
        self.list_as(path, None, into)
    }

    /// Lists the repository at `path` as [`Self::list`] does, as one of
    /// heiko's own when `kind` says which.
    pub(super) fn list_as(
        &mut self,
        path: &Path,
        kind: Option<String>,
        into: &AddTo,
    ) -> String {
        let path = path.to_owned();
        if let Some((id, name)) = self
            .repos
            .iter()
            .find(|listed| listed.path == path)
            .map(|listed| (listed.id.clone(), listed.name.clone()))
        {
            let was_shown = self.shows(&name);
            if let Some(listed) = self.repo_mut(&name) {
                listed.hidden = false;
                if kind.is_some() {
                    listed.kind = kind;
                }
            }
            self.relist_into(&id, &name, was_shown, into);
            return name;
        }
        let name = self.free_name(&path);
        let id = new_id();
        self.repos.push(Listed {
            id: id.clone(),
            name: name.clone(),
            path,
            hidden: false,
            forge: None,
            kind,
            local: None,
        });
        self.put_into(id, &name, into);
        name
    }

    /// Places a previously known repository `id` (`name`) when added
    /// again under `into`. Actively visible repositories keep their
    /// current project; unshown ones move into `into` when `into` names
    /// a target project, or revive their prior project for [`AddTo::Own`].
    pub(super) fn relist_into(
        &mut self,
        id: &RepoId,
        name: &str,
        was_shown: bool,
        into: &AddTo,
    ) {
        if was_shown {
            self.show_project_of(id);
            return;
        }
        let same_or_untargeted = match into {
            AddTo::Own => true,
            AddTo::New(named) => {
                let named = named.trim();
                named.is_empty()
                    || self.project_of(id).is_some_and(|project| {
                        self.lists(&project.id) && project.name == named
                    })
            }
            AddTo::Project(target) => {
                self.project(target).is_none()
                    || self
                        .project_of(id)
                        .is_some_and(|project| &project.id == target)
            }
        };
        if same_or_untargeted {
            self.show_project_of(id);
            return;
        }
        for project in &mut self.projects {
            project.repos.retain(|repo| repo != id);
        }
        self.put_into(id.clone(), name, into);
        self.settle();
    }

    /// Lists the project of the repository `repo` again, if it was
    /// removed.
    pub(super) fn show_project_of(&mut self, repo: &RepoId) {
        if let Some(project) = self
            .projects
            .iter_mut()
            .find(|project| project.repos.contains(repo))
        {
            project.hidden = false;
        }
    }

    /// A name for the repository at `path` that none listed has: its
    /// directory's, made unique.
    fn free_name(&self, path: &Path) -> String {
        let base = dir_name(path);
        free(&base, |name| self.repos.iter().any(|l| l.name == name))
    }

    /// `base`, made a name no project has.
    fn free_project_name(&self, base: &str) -> String {
        free(base, |name| {
            self.projects.iter().any(|project| project.name == name)
        })
    }

    /// Lists the local repository `local` as `id`, under its folder's
    /// name made unique, in the project `into` says, and returns the
    /// name.
    pub(super) fn list_local(
        &mut self,
        id: RepoId,
        local: Local,
        into: &AddTo,
    ) -> String {
        let name = self.free_name(&local.folder);
        self.repos.push(Listed {
            id: id.clone(),
            name: name.clone(),
            path: local.folder.clone(),
            hidden: false,
            forge: None,
            kind: None,
            local: Some(local),
        });
        self.put_into(id, &name, into);
        name
    }

    /// Removes the project from the switcher, or lists it again. Says
    /// whether there is such a project.
    pub(super) fn hide_project(
        &mut self,
        id: &ProjectId,
        hidden: bool,
    ) -> bool {
        let Some(project) = self.project_mut(id) else {
            return false;
        };
        project.hidden = hidden;
        if hidden {
            self.open.retain(|open| open != id);
        }
        true
    }

    /// Gives the project another name; its id stays. A name another
    /// project has is made unique. Says the name it got, when there is
    /// such a project and the name is not empty.
    pub(super) fn rename_project(
        &mut self,
        id: &ProjectId,
        name: &str,
    ) -> Option<String> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        let at = self.projects.iter().position(|project| &project.id == id)?;
        if self.projects[at].name == name {
            return Some(name.to_owned());
        }
        let name = self.free_project_name(name);
        self.projects[at].name = name.clone();
        Some(name)
    }

    /// Creates a new listed project with 0 repositories under `name`
    /// (made unique if taken). Returns `None` when `name` is blank.
    pub(super) fn create_project(&mut self, name: &str) -> Option<ProjectId> {
        self.create_project_at(new_project_id(), name)
    }

    pub(super) fn create_project_at(
        &mut self,
        id: ProjectId,
        name: &str,
    ) -> Option<ProjectId> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if self.project(&id).is_some() {
            return Some(id);
        }
        let name = self.free_project_name(name);
        self.projects.push(ListedProject {
            id: id.clone(),
            name,
            repos: Vec::new(),
            hidden: false,
        });
        Some(id)
    }

    /// Ensures a single listed project exists for a new-project request
    /// named `name`: returns the existing listed project of that trimmed
    /// name, or creates a new 0-repository listed project under `name`.
    /// Returns `None` when `name` is blank.
    pub(super) fn ensure_new_project(
        &mut self,
        name: &str,
    ) -> Option<ProjectId> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if let Some(existing) = self
            .projects
            .iter()
            .find(|project| self.lists(&project.id) && project.name == name)
        {
            return Some(existing.id.clone());
        }
        self.create_project(name)
    }

    /// Removes the repository listed as `name` from its project, leaving
    /// the project intact even when that was its last repository (ADR
    /// 0076). Says whether it was removed.
    pub(super) fn remove_repo(&mut self, name: &str) -> bool {
        if self.project_of_named(name).is_none() {
            return false;
        }
        match self.repo_mut(name) {
            Some(listed) if !listed.hidden => {
                listed.hidden = true;
                true
            }
            _ => false,
        }
    }

    /// Moves the repository listed as `name` into the project `to`: it
    /// leaves the one it was in, which goes when that was its last
    /// repository, and is no longer listed ([`Self::lists`]) when only
    /// removed ones are left in it. Says whether it moved.
    pub(super) fn move_repo(&mut self, name: &str, to: &ProjectId) -> bool {
        let Some(id) = self.repo(name).map(|listed| listed.id.clone()) else {
            return false;
        };
        if self.project(to).is_none()
            || self.project_of(&id).is_some_and(|from| &from.id == to)
        {
            return false;
        }
        for project in &mut self.projects {
            project.repos.retain(|repo| repo != &id);
        }
        if let Some(project) = self.project_mut(to) {
            project.repos.push(id);
        }
        self.settle();
        true
    }
}

/// `base` when `taken` does not have it, else `base-2`, `base-3`, …: the
/// first that is free.
fn free(base: &str, taken: impl Fn(&str) -> bool) -> String {
    (1..)
        .map(|n| {
            if n == 1 {
                base.to_owned()
            } else {
                format!("{base}-{n}")
            }
        })
        .find(|name| !taken(name))
        .expect("some suffix is free")
}

/// A new project's id: a UUID, unique on its own, and not made from its
/// name, which may change.
pub(super) fn new_project_id() -> ProjectId {
    ProjectId(uuid::Uuid::now_v7().to_string())
}

/// A new repository's id: a UUID, unique on its own, and not made from
/// its path, which may change.
pub(super) fn new_id() -> RepoId {
    RepoId(uuid::Uuid::now_v7().to_string())
}

/// The saved model choices at `path`, or the defaults with `model` for
/// coder when there are none (or the file does not read).
pub(super) async fn load_settings(
    path: &std::path::Path,
    model: &str,
) -> ModelSettings {
    tokio::fs::read_to_string(path)
        .await
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_else(|| {
            let mut settings = ModelSettings::default();
            settings
                .set_default("coder", ModelChoice::new(model, Effort::Medium));
            settings
        })
}

/// Canonical jj workspace name for `project`'s always-on megamerge
/// workspace (`heiko-megamerge-<project-id>`, ADR 0078 §1).
pub fn megamerge_workspace_name(project: &ProjectId) -> String {
    format!("heiko-megamerge-{}", project.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_into_trims_new_name_and_does_not_revive_unlisted_project() {
        let mut list = ProjectList::default();
        let a =
            list.list(Path::new("/tmp/repo-a"), &AddTo::New("Alpha".into()));
        assert_eq!(a, "repo-a");
        let first_project = list.projects[0].id.clone();

        // Untrimmed matching name joins the existing listed project.
        let b = list
            .list(Path::new("/tmp/repo-b"), &AddTo::New("  Alpha  ".into()));
        assert_eq!(b, "repo-b");
        assert_eq!(list.projects.len(), 1);
        assert_eq!(list.projects[0].repos.len(), 2);

        // Hide `first_project` so it is unlisted (`!lists`). Reusing its
        // name must create a fresh project instead of reviving the hidden
        // one.
        assert!(list.hide_project(&first_project, true));
        assert!(!list.lists(&first_project));

        let c =
            list.list(Path::new("/tmp/repo-c"), &AddTo::New("Alpha".into()));
        assert_eq!(c, "repo-c");
        assert_eq!(list.projects.len(), 2);
        assert_ne!(list.projects[1].id, first_project);
    }

    #[test]
    fn create_project_creates_zero_repo_listed_project() {
        let mut list = ProjectList::default();
        assert_eq!(list.create_project("   "), None);
        let id = list.create_project("  Notes  ").unwrap();
        assert!(list.lists(&id));
        assert!(list.repos_of(&id).is_empty());
        assert_eq!(list.project(&id).unwrap().name, "Notes");
        // Survives settle().
        list.settle();
        assert!(list.lists(&id));
    }

    #[test]
    fn multi_repo_batch_under_one_name_never_creates_multiple_projects() {
        let mut list = ProjectList::default();
        // Even if two repositories previously lived in separate hidden
        // projects, adding them together under one project name places
        // both into that single project.
        list.list(Path::new("/tmp/rust-dev-tools.nix"), &AddTo::Own);
        list.list(Path::new("/tmp/heiko"), &AddTo::Own);
        let old_a = list.projects[0].id.clone();
        let old_b = list.projects[1].id.clone();
        assert!(list.hide_project(&old_a, true));
        assert!(list.hide_project(&old_b, true));

        let shared = list.ensure_new_project("  Workspace  ").unwrap();
        let target = AddTo::Project(shared.clone());
        list.list(Path::new("/tmp/rust-dev-tools.nix"), &target);
        list.list(Path::new("/tmp/heiko"), &target);
        list.list(Path::new("/tmp/brand-new"), &target);

        let listed: Vec<_> = list
            .projects
            .iter()
            .filter(|project| list.lists(&project.id))
            .collect();
        assert_eq!(listed.len(), 1, "expected exactly 1 listed project");
        assert_eq!(listed[0].id, shared);
        assert_eq!(listed[0].name, "Workspace");
        assert_eq!(
            list.repos_of(&shared)
                .into_iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>(),
            ["rust-dev-tools.nix", "heiko", "brand-new"]
        );
    }

    #[test]
    fn host_config_resolves_run_and_project_workspace_directories() {
        let data = Path::new("/tmp/heiko-data");
        let config = HostConfig {
            credentials: Credentials::new(data.join("config")),
            model: None,
            store: data.join("runs.db"),
            repos: data.join("repos"),
            settings: data.join("models.json"),
            project_list: data.join("projects.json"),
            home: None,
            services: Services::default(),
        };
        let project = ProjectId("proj-01".into());

        assert_eq!(config.shared_dir(), data);
        assert_eq!(config.runs_dir(), data.join("runs"));
        assert_eq!(config.projects_dir(), data.join("projects"));
        assert_eq!(config.project_dir(&project), data.join("projects/proj-01"));
        assert_eq!(
            config.project_workspace_dir(&project),
            data.join("projects/proj-01/workspace")
        );
        assert_eq!(
            megamerge_workspace_name(&project),
            "heiko-megamerge-proj-01"
        );

        // 0-repository project has no interactive VCS workspace directory.
        assert_eq!(config.project_interactive_dir(&project, &[]), None);

        // 1-repository project targets `<workspace>/<repo>` directly.
        assert_eq!(
            config.project_interactive_dir(&project, &["backend".to_owned()]),
            Some(data.join("projects/proj-01/workspace/backend"))
        );

        // 2+ repository project targets `<workspace>` across all mounts.
        assert_eq!(
            config.project_interactive_dir(
                &project,
                &["backend".to_owned(), "frontend".to_owned()],
            ),
            Some(data.join("projects/proj-01/workspace"))
        );
    }
}
