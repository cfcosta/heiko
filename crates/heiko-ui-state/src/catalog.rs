//! What the workspace shows beyond single runs: the agent's plugins, the
//! projects with each plugin's data for them, their repositories, and
//! the store. The
//! host fills it from its agents and plugin crates; `heiko_demo` has
//! an example.

use heiko_ui_client::release::{CATALOG_KEY, Notice, Release};
use heiko_ui_plugin::{PluginValue, ProjectId, RepoId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Catalog {
    /// The agent the plugin screen describes.
    pub agent: String,
    /// Where the agent is defined, for the header.
    pub agent_source: Option<String>,
    /// In registration order.
    pub plugins: Vec<PluginInfo>,
    /// The projects, in the switcher's order (ADR 0075). Each holds
    /// repositories, and has its own issues, notes and rules. A project
    /// of one of heiko's own repositories is among them, and so is a
    /// hidden one or one with no repository left, whose runs History
    /// still names: only [`Catalog::listed_projects`] are the person's
    /// to switch between.
    #[serde(default)]
    pub projects: Vec<Project>,
    /// The repositories runs work in, each in exactly one project.
    /// heiko's own are among them, but only [`Catalog::listed`] are the
    /// person's.
    pub repos: Vec<Repo>,
    /// The projects the sidebar had open when the user last left it.
    pub open_projects: Vec<ProjectId>,
    /// Conversations the user closed: History lists them, the sidebar
    /// does not.
    pub closed_runs: Vec<heiko_agent::tool::RunId>,
    pub store: StoreInfo,
    /// Whether the host can open pull requests from runs: the forge is
    /// signed in.
    pub pull_requests: bool,
    /// What the forge is called, for labels: `GitHub`. `None` when no
    /// plugin fills the forge's slot.
    #[serde(default)]
    pub forge: Option<String>,
    /// The person's name, as the host knows it: their account on the
    /// forge, else their user on the host's machine. Empty when the
    /// host knows neither. Their mark is its initial
    /// ([`Catalog::person_initial`]).
    #[serde(default)]
    pub person: String,
    /// Each slot some plugin can fill, with those plugins in the slot's
    /// order (ADR 0045): the first fills it until the person picks
    /// another, which the UI state keeps (`heiko_ui_plugin::slots::PICKS`).
    #[serde(default)]
    pub slots: Vec<SlotInfo>,
    /// Where runs work.
    pub checkout: CheckoutStatus,
    /// What the latest update of a repository found, for the status bar:
    /// `heiko-agent is up to date`.
    pub update: Option<String>,
    /// The models the picker offers, and the user's choices about them.
    pub models: crate::models::Models,
    /// Each plugin's data across projects, by plugin (`UiPlugin::data`).
    #[serde(default)]
    pub plugin_data: std::collections::BTreeMap<String, PluginValue>,
    /// Each plugin's settings, as JSON, by plugin.
    #[serde(default)]
    pub plugin_settings: std::collections::BTreeMap<String, PluginValue>,
    /// The projects' own copies of plugins' settings, by project id,
    /// then plugin (ADR 0029).
    #[serde(default)]
    pub project_plugin_settings: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, PluginValue>,
    >,
    /// The jobs the host keeps for plugins, going on now (ADR 0044): by
    /// plugin, then name, each with its progress.
    #[serde(default)]
    pub jobs: Vec<heiko_ui_plugin::JobInfo>,
}

impl Catalog {
    /// Installs the host's notice after ordinary plugin projection.
    pub fn set_client_release(&mut self, host: &str, notice: Option<Notice>) {
        self.plugin_data.remove(CATALOG_KEY);
        if let Some(notice) = notice
            && notice.validate(host).is_ok()
            && let Ok(encoded) = serde_json::to_string(&notice)
        {
            self.plugin_data
                .insert(CATALOG_KEY.into(), PluginValue::typed(encoded));
        }
    }

    pub(crate) fn client_release(&self) -> Result<Option<Notice>, String> {
        self.plugin_data
            .get(CATALOG_KEY)
            .map(|value| {
                let encoded = value
                    .json()
                    .as_str()
                    .ok_or("invalid client release value")?;
                Notice::decode(encoded)
            })
            .transpose()
    }

    /// A validated release visible to paired phones.
    pub fn client_release_for_phones(&self) -> Option<Notice> {
        use crate::update::computer_only;

        let notice = self.client_release().ok()??;
        if notice.validate(&notice.host).is_err()
            || computer_only(notice.package.as_str())
            || matches!(&notice.release, Release::Published { services, .. }
                if services.values().any(|pin| computer_only(pin.provider.as_str())))
        {
            return None;
        }
        Some(notice)
    }

    /// Adds only the host's explicitly shared projections. Project plugin
    /// contributions cannot install values under this reserved key.
    pub fn set_shared_client_graphs(
        &mut self,
        host: &str,
        graphs: impl IntoIterator<Item = heiko_ui_client::graph::shared::Published>,
    ) {
        use heiko_ui_client::graph::shared::KEY;

        for project in &mut self.projects {
            project.plugins.remove(KEY);
        }
        for graph in graphs {
            let access = graph.access();
            let Some(project) = self.projects.iter_mut().find(|project| {
                !project.hidden && project.id.as_str() == access.project
            }) else {
                continue;
            };
            if access.host == host
                && let Ok(encoded) = graph.encode()
            {
                project
                    .plugins
                    .insert(KEY.into(), PluginValue::typed(encoded));
            }
        }
    }

    pub fn shared_client_graph(
        &self,
        project: &str,
    ) -> Option<heiko_ui_client::graph::shared::Published> {
        use heiko_ui_client::graph::shared::{KEY, Published};

        let project = self
            .projects
            .iter()
            .find(|item| !item.hidden && item.id.as_str() == project)?;
        let value = project.plugins.get(KEY)?;
        let encoded = value.json().as_str()?;
        let graph = Published::decode(encoded).ok()?;
        (graph.access().project == project.id.as_str()).then_some(graph)
    }

    /// `plugin`'s settings in `scope`, a project's id: the project's own
    /// copy when it has one, else the value everywhere.
    pub fn settings_in(
        &self,
        plugin: &str,
        scope: Option<&str>,
    ) -> Option<&PluginValue> {
        scope
            .and_then(|project| {
                self.project_plugin_settings.get(project)?.get(plugin)
            })
            .or_else(|| self.plugin_settings.get(plugin))
    }

    /// Whether the project `project` keeps its own copy of `plugin`'s
    /// settings.
    pub fn has_own_settings(&self, project: &str, plugin: &str) -> bool {
        self.project_plugin_settings
            .get(project)
            .is_some_and(|plugins| plugins.contains_key(plugin))
    }
}

impl Catalog {
    /// What labels call the forge: its name, or `the forge` when no
    /// plugin fills its slot.
    pub fn forge_name(&self) -> &str {
        self.forge.as_deref().unwrap_or("the forge")
    }

    /// The person's letter, on their messages and on what they made:
    /// the first letter or digit of their name, in upper case, or `Y`
    /// (for "you") when the host gave no name.
    pub fn person_initial(&self) -> String {
        self.person
            .chars()
            .find(|letter| letter.is_alphanumeric())
            .map_or_else(
                || "Y".to_owned(),
                |letter| letter.to_uppercase().collect(),
            )
    }

    pub fn repo(&self, name: &str) -> Option<&Repo> {
        self.repos.iter().find(|repo| repo.name == name)
    }

    pub fn repo_mut(&mut self, name: &str) -> Option<&mut Repo> {
        self.repos.iter_mut().find(|repo| repo.name == name)
    }

    pub fn repo_by_id(&self, id: &RepoId) -> Option<&Repo> {
        self.repos.iter().find(|repo| &repo.id == id)
    }

    /// The person's repositories, in the list's order: heiko's own,
    /// removed ones and those of a hidden project are left out.
    pub fn listed(&self) -> impl Iterator<Item = &Repo> {
        self.repos.iter().filter(|repo| {
            repo.kind.is_none()
                && !repo.hidden
                && self
                    .project(&repo.project)
                    .is_none_or(|project| !project.hidden)
        })
    }

    /// Whether `name` is one of the person's repositories.
    pub fn is_listed(&self, name: &str) -> bool {
        self.listed().any(|repo| repo.name == name)
    }

    pub fn project(&self, id: &ProjectId) -> Option<&Project> {
        self.projects.iter().find(|project| &project.id == id)
    }

    pub fn project_mut(&mut self, id: &ProjectId) -> Option<&mut Project> {
        self.projects.iter_mut().find(|project| &project.id == id)
    }

    /// What `id` is called: the project's name, or nothing when the
    /// catalog has none such.
    pub fn project_name(&self, id: &ProjectId) -> &str {
        self.project(id).map_or("", |project| &project.name)
    }

    /// The project the repository named `repo` belongs to.
    pub fn project_of_repo(&self, repo: &str) -> Option<&Project> {
        self.project(&self.repo(repo)?.project)
    }

    /// The kind of heiko's own repository a project is of, when it is
    /// one: its first repository's.
    pub fn project_kind(&self, id: &ProjectId) -> Option<&str> {
        let project = self.project(id)?;
        self.repo_by_id(project.repos.first()?)?.kind.as_deref()
    }

    /// The person's projects, in the switcher's order: hidden ones and
    /// those of heiko's own repositories are left out. Projects with 0
    /// repositories remain listed (ADR 0076).
    pub fn listed_projects(&self) -> impl Iterator<Item = &Project> {
        self.projects.iter().filter(|project| {
            !project.hidden && self.project_kind(&project.id).is_none()
        })
    }

    /// Whether `id` is one of the person's projects.
    pub fn is_listed_project(&self, id: &ProjectId) -> bool {
        self.listed_projects().any(|project| &project.id == id)
    }

    /// The repositories of `project` the person has not removed, in the
    /// project's order, the home first.
    pub fn repos_of(&self, project: &ProjectId) -> Vec<&Repo> {
        self.project(project)
            .into_iter()
            .flat_map(|project| &project.repos)
            .filter_map(|id| self.repo_by_id(id))
            .filter(|repo| !repo.hidden)
            .collect()
    }

    /// Whether the repository `repo` is one of `project`'s.
    pub fn in_project(&self, project: &ProjectId, repo: &RepoId) -> bool {
        self.project(project)
            .is_some_and(|project| project.repos.contains(repo))
    }

    /// Holds what [`Project::repos`] and [`Repo::project`] say together:
    /// every repository is in exactly one project. A repository whose
    /// project the catalog lacks gets one of its own, under its name; a
    /// project lists each of its repositories once, and no other's.
    pub fn settle_projects(&mut self) {
        for repo in &self.repos {
            match self
                .projects
                .iter_mut()
                .find(|project| project.id == repo.project)
            {
                Some(project) => {
                    if !project.repos.contains(&repo.id) {
                        project.repos.push(repo.id.clone());
                    }
                }
                None => self.projects.push(Project::new(
                    repo.project.clone(),
                    repo.name.clone(),
                    [repo.id.clone()],
                )),
            }
        }
        let repos = &self.repos;
        for project in &mut self.projects {
            let mut seen = std::collections::BTreeSet::new();
            project.repos.retain(|id| {
                seen.insert(id.clone())
                    && repos.iter().any(|repo| {
                        &repo.id == id && repo.project == project.id
                    })
            });
        }
    }

    /// The repositories of the kind `kind` (`RepoKind`), such as the
    /// agents' (ADR 0037), by name.
    pub fn of_kind(&self, kind: &str) -> impl Iterator<Item = &Repo> {
        let mut agents: Vec<&Repo> = self
            .repos
            .iter()
            .filter(|repo| repo.kind.as_deref() == Some(kind))
            .collect();
        agents.sort_by(|a, b| a.name.cmp(&b.name));
        agents.into_iter()
    }

    /// The plugins heiko has built in: every one but the person's own.
    pub fn built_in(&self) -> impl Iterator<Item = &PluginInfo> {
        self.plugins
            .iter()
            .filter(|plugin| plugin.group != heiko_ui_plugin::Group::Yours)
    }

    /// The plugin that keeps the person's own plugins, each an entry of
    /// it.
    pub fn yours(&self) -> Option<&PluginInfo> {
        self.plugins
            .iter()
            .find(|plugin| plugin.group == heiko_ui_plugin::Group::Yours)
    }

    /// How many of the person's plugins need them: a version to allow,
    /// tests to fix, one that does not load. A note on the entry says
    /// which.
    pub fn yours_need_you(&self) -> usize {
        self.yours().map_or(0, |yours| {
            yours
                .entries
                .iter()
                .filter(|entry| entry.note.is_some())
                .count()
        })
    }
}

/// A project (ADR 0075): what the switcher selects, the scope of every
/// plugin's data and pages, and what a run belongs to.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Project {
    /// Its own id, which a new name keeps: what a page, a store and the
    /// phone key on.
    pub id: ProjectId,
    /// What the switcher calls it.
    pub name: String,
    /// Its repositories, the home first. Each repository is in exactly
    /// one project.
    pub repos: Vec<RepoId>,
    /// Each plugin's data for the project, by plugin
    /// (`UiPlugin::project_data`).
    #[serde(default)]
    pub plugins: std::collections::BTreeMap<String, PluginValue>,
    /// Removed from the switcher: its runs leave the sidebar and search,
    /// and History still lists them.
    #[serde(default)]
    pub hidden: bool,
}

impl Project {
    pub fn new(
        id: impl Into<ProjectId>,
        name: impl Into<String>,
        repos: impl IntoIterator<Item = RepoId>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            repos: repos.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The letters on the project's square.
    pub fn letters(&self) -> String {
        letters_of(&self.name)
    }
}

/// The two letters a name's square shows.
pub fn letters_of(name: &str) -> String {
    let mut letters: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if let Some(first) = letters.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    letters
}

/// A slot, and the plugins that can fill it, in its order.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SlotInfo {
    pub name: String,
    pub candidates: Vec<String>,
}

/// A repository runs work in: its path and trunk are its own;
/// everything else is its project's.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Repo {
    /// Its own id, which a move or a new name keeps.
    #[serde(default)]
    pub id: RepoId,
    /// The project it belongs to: exactly one.
    #[serde(default)]
    pub project: ProjectId,
    /// What the sidebar calls it; unique in the catalog.
    pub name: String,
    /// Where its clone is.
    pub path: String,
    /// Where it came from on the forge, as its full name
    /// (`owner/name`), when it did.
    #[serde(default)]
    pub forge: Option<String>,
    /// Removed from its project: its runs leave the sidebar, and History
    /// still lists them.
    #[serde(default)]
    pub hidden: bool,
    /// Trunk's branch, which `origin/<trunk>` names on the forge.
    #[serde(default)]
    pub trunk: Option<String>,
    /// Number of open pull requests tracked across runs in this repository
    /// (ADR 0077).
    #[serde(default)]
    pub open_prs: u32,
    /// The kind of heiko's own repository it is, as a plugin names it,
    /// like the plugins repository (ADR 0027) or an agent's (ADR 0037):
    /// runs work in it, but the sidebar's Repositories, search and
    /// pickers do not list it.
    #[serde(default)]
    pub kind: Option<String>,
    /// The model and effort its conversations go to unless the person
    /// picks others, when a plugin sets them: an agent's own (ADR 0037).
    #[serde(default)]
    pub model: Option<crate::models::ModelChoice>,
}

/// The kinds of heiko's own repositories, as plugins name them
/// (`RepoKind::kind`).
impl Repo {
    /// The repository `name` at `path`, with its name for an id, in a
    /// project of the same id until [`Self::in_project`] says another.
    pub fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id: RepoId(name.clone()),
            project: ProjectId(name.clone()),
            name,
            path: path.into(),
            ..Self::default()
        }
    }

    pub fn in_project(mut self, project: impl Into<ProjectId>) -> Self {
        self.project = project.into();
        self
    }

    /// The letter on the repository's mark.
    pub fn letter(&self) -> String {
        self.name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map_or("?".into(), |c| c.to_lowercase().to_string())
    }
}

/// Where the host's runs work, for the status bar.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CheckoutStatus {
    /// No host, or one that says nothing.
    #[default]
    Unknown,
    /// The clone named this is being imported.
    Importing(String),
    /// The repository named this is taking in new commits from the forge.
    Updating(String),
    /// The clone named this could not be imported; runs cannot
    /// start in it.
    Failed(String),
}

pub use heiko_ui_plugin::{PluginInfo, Seam};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct StoreInfo {
    pub path: String,
    pub size: String,
    /// A query the history screen offers to run.
    pub sample_query: String,
}
