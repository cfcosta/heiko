//! What the workspace shows beyond single runs: the agent's plugins, the
//! projects with each plugin's data for them, their repositories, and
//! the store. The
//! host fills it from its agents and plugin crates; `heiko_demo` has
//! an example.

use heiko_ui_plugin::{PluginValue, ProjectId, RepoId};
use serde::{Deserialize, Serialize};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Catalog {
    /// The agent the plugin screen describes.
    #[n(0)]
    pub agent: String,
    /// Where the agent is defined, for the header.
    #[n(1)]
    pub agent_source: Option<String>,
    /// In registration order.
    #[n(2)]
    pub plugins: Vec<PluginInfo>,
    /// The personal workspace and the registered agents.
    #[n(3)]
    #[serde(default)]
    pub projects: Vec<Project>,
    /// Available checkouts and those retained for history.
    #[n(4)]
    pub repos: Vec<Repo>,
    #[n(7)]
    pub store: StoreInfo,
    /// Whether the host can open pull requests from runs: the forge is
    /// signed in.
    #[n(8)]
    pub pull_requests: bool,
    /// What the forge is called, for labels: `GitHub`. `None` when no
    /// plugin fills the forge's slot.
    #[n(9)]
    #[serde(default)]
    pub forge: Option<String>,
    /// The person's name, as the host knows it: their account on the
    /// forge, else their user on the host's machine. Empty when the
    /// host knows neither. Their mark is its initial
    /// ([`Catalog::person_initial`]).
    #[n(10)]
    #[serde(default)]
    pub person: String,
    /// Each slot some plugin can fill, with those plugins in the slot's
    /// order (ADR 0045): the first fills it until the person picks
    /// another, which the UI state keeps (`heiko_ui_plugin::slots::PICKS`).
    #[n(11)]
    #[serde(default)]
    pub slots: Vec<SlotInfo>,
    /// Only one maintenance operation may be active on a repository.
    #[n(12)]
    #[serde(default)]
    pub maintenance:
        std::collections::BTreeMap<RepoId, crate::workspace::RepoAction>,
    /// The models the picker offers, and the user's choices about them.
    #[n(14)]
    pub models: crate::models::Models,
    /// Each plugin's data across projects, by plugin (`UiPlugin::data`).
    #[n(15)]
    #[serde(default)]
    pub plugin_data: std::collections::BTreeMap<String, PluginValue>,
    /// Each plugin's settings, as JSON, by plugin.
    #[n(16)]
    #[serde(default)]
    pub plugin_settings: std::collections::BTreeMap<String, PluginValue>,
    /// The projects' own copies of plugins' settings, by project id,
    /// then plugin (ADR 0029).
    #[n(17)]
    #[serde(default)]
    pub project_plugin_settings: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, PluginValue>,
    >,
    /// The jobs the host keeps for plugins, going on now (ADR 0044): by
    /// plugin, then name, each with its progress.
    #[n(18)]
    #[serde(default)]
    pub jobs: Vec<heiko_ui_plugin::JobInfo>,
}

impl Catalog {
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

    pub fn repo_by_id(&self, id: &RepoId) -> Option<&Repo> {
        self.repos.iter().find(|repo| &repo.id == id)
    }

    /// The plugin editor always uses the installed source checkout.
    pub fn plugin_source(&self) -> Option<&RepoId> {
        self.repos
            .iter()
            .find(|repo| {
                !repo.hidden && repo.kind.as_deref() == Some("plugins")
            })
            .map(|repo| &repo.id)
    }

    /// A removed checkout still has a stable id in history.
    pub fn checkout_name<'a>(&'a self, id: &'a RepoId) -> &'a str {
        self.repo_by_id(id).map_or(&id.0, |repo| &repo.name)
    }

    /// Checkouts available for ordinary changes.
    pub fn listed(&self) -> impl Iterator<Item = &Repo> {
        self.repos
            .iter()
            .filter(|repo| repo.kind.is_none() && !repo.hidden)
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

    pub fn listed_projects(&self) -> impl Iterator<Item = &Project> {
        self.projects.iter()
    }

    /// Whether `id` is one of the person's projects.
    pub fn is_listed_project(&self, id: &ProjectId) -> bool {
        self.listed_projects().any(|project| &project.id == id)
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

pub use heiko_ui_plugin::{Project, letters_of};

/// A slot, and the plugins that can fill it, in its order.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct SlotInfo {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub candidates: Vec<String>,
}

/// A repository runs work in: its path and trunk are its own;
/// everything else is its project's.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Repo {
    /// Its own id, which a move or a new name keeps.
    #[n(0)]
    #[serde(default)]
    pub id: RepoId,
    /// What the sidebar calls it; unique in the catalog.
    #[n(2)]
    pub name: String,
    /// Where its clone is.
    #[n(3)]
    pub path: String,
    /// Where it came from on the forge, as its full name
    /// (`owner/name`), when it did.
    #[n(4)]
    #[serde(default)]
    pub forge: Option<String>,
    /// A hidden checkout remains available to existing sessions.
    #[n(5)]
    #[serde(default)]
    pub hidden: bool,
    /// Trunk's branch, which `origin/<trunk>` names on the forge.
    #[n(6)]
    #[serde(default)]
    pub trunk: Option<String>,
    /// Number of open pull requests tracked across runs in this repository
    /// (ADR 0077).
    #[n(7)]
    #[serde(default)]
    pub open_prs: u32,
    /// The kind of heiko's own repository it is, as a plugin names it,
    /// like the plugins repository (ADR 0027) or an agent's (ADR 0037):
    /// runs work in it, but the sidebar's Repositories, search and
    /// pickers do not list it.
    #[n(8)]
    #[serde(default)]
    pub kind: Option<String>,
}

impl Repo {
    /// A repository fixture keyed by its name.
    pub fn new(name: impl Into<String>, path: impl Into<String>) -> Self {
        let name = name.into();
        Self {
            id: RepoId(name.clone()),
            name,
            path: path.into(),
            ..Self::default()
        }
    }

    /// The letter on the repository's mark.
    pub fn letter(&self) -> String {
        self.name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map_or("?".into(), |c| c.to_lowercase().to_string())
    }
}

pub use heiko_ui_plugin::{PluginInfo, Seam};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct StoreInfo {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub size: String,
    /// A query the history screen offers to run.
    #[n(2)]
    pub sample_query: String,
}
