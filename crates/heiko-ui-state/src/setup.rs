//! What onboarding shows: the repositories to clone from the forge and
//! how their clones are going. Plugins add their own steps
//! (`points::SETUP`): the provider's sign-in first, the forge's before
//! the repositories.
//!
//! The host fills it in as sign-ins and clones progress, through
//! [`Workspace::update_setup`](crate::Workspace::update_setup).

use std::collections::BTreeMap;

use heiko_ui_plugin::points::{SetupAt, SetupClone, SetupRepo};
use serde::{Deserialize, Serialize};

/// The screens of onboarding, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    Welcome,
    Repos,
    /// A plugin's step (`points::SETUP`), before the repositories or
    /// after them as it says: `step` is the plugin's name for it.
    Plugin {
        plugin: &'static str,
        step: &'static str,
    },
    /// Clones, and the first run's prompt.
    Ready,
}

/// A stage of onboarding's step bar: its name, its leading step, and
/// every step that belongs to it (multiple model providers share one
/// stage).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub name: String,
    pub step: SetupStep,
    pub steps: Vec<SetupStep>,
}

impl Stage {
    /// Whether `step` belongs to this stage.
    pub fn contains(&self, step: SetupStep) -> bool {
        self.step == step || self.steps.contains(&step)
    }

    /// heiko's stages around the plugins' `steps`, each a step, what the
    /// bar calls it and where it sits: the plugins' model steps (grouped
    /// under one `"Model"` stage when more than one provider offers
    /// setup), the plugins' before the repositories, Repositories, the
    /// plugins' after them, then Ready; plugins' in the order given.
    pub fn all(
        steps: impl IntoIterator<Item = (SetupStep, String, SetupAt)>,
    ) -> Vec<Self> {
        let single = |name: String, step| Self {
            name,
            step,
            steps: vec![step],
        };
        let steps: Vec<_> = steps.into_iter().collect();
        let at = |place: SetupAt| {
            steps
                .iter()
                .filter(move |(_, _, at)| *at == place)
                .map(move |(step, name, _)| single(name.clone(), *step))
        };
        let mut stages: Vec<Self> = Vec::new();
        let models: Vec<_> = steps
            .iter()
            .filter(|(_, _, place)| *place == SetupAt::Model)
            .collect();
        match models.as_slice() {
            [] => {}
            [(step, name, _)] => stages.push(single(name.clone(), *step)),
            [(first, _, _), ..] => stages.push(Self {
                name: "Model".to_owned(),
                step: *first,
                steps: models.iter().map(|(step, _, _)| *step).collect(),
            }),
        }
        stages.extend(at(SetupAt::BeforeRepositories));
        stages.push(single("Repositories".to_owned(), SetupStep::Repos));
        stages.extend(at(SetupAt::AfterRepositories));
        stages.push(single("Ready".to_owned(), SetupStep::Ready));
        stages
    }
}

impl SetupStep {
    /// The stage the step bar marks among `stages`: none for the welcome,
    /// which comes before any. A plugin's step that is not among them
    /// marks the repositories', where it would follow.
    pub fn stage(self, stages: &[Stage]) -> Option<usize> {
        let of =
            |step: Self| stages.iter().position(|stage| stage.contains(step));
        match self {
            Self::Welcome => None,
            Self::Plugin { .. } => of(self).or_else(|| of(Self::Repos)),
            step => of(step),
        }
    }

    /// The screen's name in the title bar and the phone's header; a
    /// plugin's step names itself (`Workspace::route_title`).
    pub fn title(self) -> &'static str {
        match self {
            Self::Welcome => "Welcome",
            Self::Repos => "Pick repositories",
            Self::Plugin { .. } => "Set up",
            Self::Ready => "First run",
        }
    }
}

pub(crate) mod cbor_opt_uuid {
    use minicbor::{Decoder, Encoder, data::Type};

    pub fn encode<C, W: minicbor::encode::Write>(
        value: &Option<uuid::Uuid>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        match value {
            Some(id) => heiko_crdt::canonical::cbor::uuid::encode(id, e, ctx),
            None => {
                e.null()?;
                Ok(())
            }
        }
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<Option<uuid::Uuid>, minicbor::decode::Error> {
        if d.datatype()? == Type::Null {
            d.null()?;
            Ok(None)
        } else {
            heiko_crdt::canonical::cbor::uuid::decode(d, ctx).map(Some)
        }
    }
}

/// A repository on the forge the user can pick.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoChoice {
    /// Its full name on the forge: `owner/name`.
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub description: String,
    #[n(2)]
    pub branch: String,
    #[n(3)]
    pub selected: bool,
    /// False when a selected repository no longer appears in the current list.
    #[n(4)]
    #[serde(
        default = "repository_available",
        skip_serializing_if = "is_available"
    )]
    pub available: bool,
    /// When it was last pushed to, as the forge writes it
    /// (`2026-10-04T21:13:07Z`): the list shows the newest first.
    #[n(5)]
    #[serde(default)]
    pub pushed_at: String,
    /// The URL heiko clones it from, as the forge gives it.
    #[n(6)]
    #[serde(default)]
    pub remote: Option<String>,
    /// Stable identity sent when the clone URL is withheld from a phone.
    #[n(7)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_fingerprint: Option<String>,
}

impl RepoChoice {
    pub fn identity(&self) -> (&str, Option<&str>) {
        (
            &self.name,
            self.remote_fingerprint
                .as_deref()
                .or(self.remote.as_deref()),
        )
    }

    pub(crate) fn conceal_remote(&mut self) {
        if let Some(remote) = self.remote.take() {
            self.remote_fingerprint =
                heiko_crdt::canonical::hash_value(&remote)
                    .ok()
                    .map(|digest| heiko_crdt::canonical::hex_encode(&digest));
        }
    }
}

fn repository_available() -> bool {
    true
}

fn is_available(value: &bool) -> bool {
    *value
}

/// How many repositories the picker shows before "Show more".
pub const SHOWN_REPOS: usize = 20;

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum CloneState {
    /// How far the clone is, from 0 to 1, and what it is doing.
    #[n(0)]
    Cloning {
        #[n(0)]
        share: f32,
        #[n(1)]
        detail: String,
    },
    #[n(1)]
    Ready,
    #[n(2)]
    Failed(#[n(0)] String),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoClone {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub state: CloneState,
    /// heiko's id for the repository, once its clone is listed.
    #[n(2)]
    #[serde(default)]
    pub id: Option<heiko_ui_plugin::RepoId>,
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum ReposState {
    #[default]
    #[n(0)]
    Idle,
    #[n(1)]
    Loading,
    #[n(2)]
    Ready,
    #[n(3)]
    Failed(#[n(0)] String),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Setup {
    #[n(0)]
    pub repos: Vec<RepoChoice>,
    /// Whether the forge's repository list is loading, loaded, or failed.
    #[n(1)]
    #[serde(default)]
    pub repos_state: ReposState,
    #[n(2)]
    pub clones: Vec<RepoClone>,
    /// Where clones go, as the user reads it: `~/.local/share/heiko/repos/`.
    #[n(3)]
    pub storage: String,
    /// Where tokens are kept, as the user reads it.
    #[n(4)]
    pub config: String,
}

fn display_xdg_path(
    override_dir: Option<&str>,
    fallback_home_rel: &str,
    suffix: &str,
) -> String {
    match override_dir {
        Some(dir)
            if !dir.is_empty() && std::path::Path::new(dir).is_absolute() =>
        {
            let trimmed = dir.trim_end_matches('/');
            format!("{trimmed}/{suffix}")
        }
        _ => format!("~/{fallback_home_rel}/{suffix}"),
    }
}

impl Default for Setup {
    fn default() -> Self {
        let data_home = std::env::var("XDG_DATA_HOME").ok();
        let config_home = std::env::var("XDG_CONFIG_HOME").ok();
        Self::from_xdg(data_home.as_deref(), config_home.as_deref())
    }
}

/// What the host learned while the user set up.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum SetupUpdate {
    /// The host started fetching the forge's repositories.
    #[n(0)]
    ReposLoading,
    /// The repositories on the forge the user can pick from.
    #[n(1)]
    Repos(#[n(0)] Vec<RepoChoice>),
    /// Fetching the forge's repositories failed.
    #[n(2)]
    ReposFailed(#[n(0)] String),
    #[n(3)]
    Clone(#[n(0)] RepoClone),
    /// A clone requested for a project that already exists.
    #[n(4)]
    CloneForProject {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        clone: RepoClone,
        #[cbor(n(2), with = "cbor_opt_uuid")]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<uuid::Uuid>,
    },
    /// Result of adding a folder on the host computer.
    #[n(5)]
    LocalRepoAdded {
        #[n(0)]
        request: String,
        #[n(1)]
        result: Result<String, String>,
    },
}

impl Setup {
    /// Onboarding defaults using explicit `XDG_DATA_HOME` / `XDG_CONFIG_HOME`
    /// overrides when absolute, falling back to `~/.local/share` and
    /// `~/.config`.
    pub fn from_xdg(
        data_home: Option<&str>,
        config_home: Option<&str>,
    ) -> Self {
        Self {
            repos: Vec::new(),
            repos_state: ReposState::Idle,
            clones: Vec::new(),
            storage: display_xdg_path(
                data_home,
                ".local/share",
                "heiko/repos/",
            ),
            config: display_xdg_path(config_home, ".config", "heiko"),
        }
    }

    pub fn update(&mut self, update: SetupUpdate) {
        match update {
            SetupUpdate::ReposLoading => {
                self.repos_state = ReposState::Loading;
            }
            SetupUpdate::Repos(repos) => {
                self.replace_repositories(repos);
                self.repos_state = ReposState::Ready;
            }
            SetupUpdate::ReposFailed(error) => {
                self.repos_state = ReposState::Failed(error);
            }
            SetupUpdate::Clone(clone) => {
                match self.clones.iter_mut().find(|c| c.name == clone.name) {
                    Some(known) => *known = clone,
                    None => self.clones.push(clone),
                }
            }
            SetupUpdate::CloneForProject { .. }
            | SetupUpdate::LocalRepoAdded { .. } => {}
        }
    }

    fn replace_repositories(&mut self, repos: Vec<RepoChoice>) {
        let previous = std::mem::take(&mut self.repos);
        let mut old = previous
            .iter()
            .enumerate()
            .map(|(index, repo)| {
                (
                    (repo.name.clone(), repo.identity().1.map(str::to_owned)),
                    index,
                )
            })
            .collect::<BTreeMap<_, _>>();
        for mut repo in repos {
            if let Some(index) = old.remove(&(
                repo.name.clone(),
                repo.identity().1.map(str::to_owned),
            )) {
                repo.selected = previous[index].selected;
            }
            repo.available = true;
            self.repos.push(repo);
        }
        let mut retained = old
            .into_values()
            .filter(|index| previous[*index].selected)
            .collect::<Vec<_>>();
        retained.sort_unstable();
        self.repos.extend(retained.into_iter().map(|index| {
            let mut repo = previous[index].clone();
            repo.available = false;
            repo
        }));
    }

    pub fn selected(&self) -> impl Iterator<Item = &RepoChoice> {
        self.repos.iter().filter(|repo| repo.selected)
    }

    /// The repositories picked so far, as plugins' setup steps see them:
    /// those picked, then any other being cloned, each with its clone's
    /// state.
    pub fn picked(&self) -> Vec<SetupRepo> {
        let clone_of =
            |name: &str| self.clones.iter().find(|clone| clone.name == name);
        let state = |clone: Option<&RepoClone>| match clone.map(|c| &c.state) {
            None => SetupClone::Picked,
            Some(CloneState::Cloning { share, .. }) => {
                SetupClone::Cloning(*share)
            }
            Some(CloneState::Ready) => SetupClone::Ready,
            Some(CloneState::Failed(why)) => SetupClone::Failed(why.clone()),
        };
        let picked =
            self.selected().filter(|repo| repo.available).map(|repo| {
                let clone = clone_of(&repo.name);
                SetupRepo {
                    name: repo.name.clone(),
                    id: clone.and_then(|clone| clone.id.clone()),
                    remote: repo.remote.clone(),
                    folder: None,
                    clone: state(clone),
                }
            });
        let others = self
            .clones
            .iter()
            .filter(|clone| {
                !self
                    .selected()
                    .any(|repo| repo.available && repo.name == clone.name)
            })
            .map(|clone| SetupRepo {
                name: clone.name.clone(),
                id: clone.id.clone(),
                remote: self
                    .repos
                    .iter()
                    .find(|repo| repo.name == clone.name)
                    .and_then(|repo| repo.remote.clone()),
                folder: None,
                clone: state(Some(clone)),
            });
        picked.chain(others).collect()
    }

    pub fn toggle(&mut self, name: &str) {
        if let Some(repo) = self.repos.iter().find(|repo| repo.name == name) {
            let remote = repo.identity().1.map(str::to_owned);
            self.toggle_identity(name, remote.as_deref());
        }
    }

    /// Applies the choice displayed for one exact forge repository.
    pub fn toggle_identity(&mut self, name: &str, remote: Option<&str>) {
        if let Some(repo) = self
            .repos
            .iter_mut()
            .find(|repo| repo.identity() == (name, remote))
        {
            repo.selected = !repo.selected;
        }
        self.repos.retain(|repo| repo.available || repo.selected);
    }

    /// Repositories whose name or description contains `filter`,
    /// ignoring case.
    pub fn matching<'a>(
        &'a self,
        filter: &'a str,
    ) -> impl Iterator<Item = &'a RepoChoice> {
        let filter = filter.trim().to_lowercase();
        self.repos.iter().filter(move |repo| {
            filter.is_empty()
                || repo.name.to_lowercase().contains(&filter)
                || repo.description.to_lowercase().contains(&filter)
        })
    }

    /// What the picker shows for `filter`: the first [`SHOWN_REPOS`]
    /// matches, and any picked one past them, unless `expanded`, which
    /// shows them all; and how many matches it leaves out.
    pub fn shown<'a>(
        &'a self,
        filter: &'a str,
        expanded: bool,
    ) -> (Vec<&'a RepoChoice>, usize) {
        let matching: Vec<&RepoChoice> = self.matching(filter).collect();
        if expanded {
            return (matching, 0);
        }
        let shown: Vec<&RepoChoice> = matching
            .iter()
            .enumerate()
            .filter(|(n, repo)| *n < SHOWN_REPOS || repo.selected)
            .map(|(_, repo)| *repo)
            .collect();
        let hidden = matching.len() - shown.len();
        (shown, hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, description: &str) -> RepoChoice {
        RepoChoice {
            name: name.into(),
            description: description.into(),
            branch: "main".into(),
            selected: false,
            available: true,
            remote_fingerprint: None,
            pushed_at: String::new(),
            remote: None,
        }
    }

    #[test]
    fn existing_project_picker_preserves_the_destination_through_forge_sign_in()
    {
        use crate::{
            catalog::{Catalog, Project},
            route::Route,
            update::HostUpdate,
            workspace::{
                AddTo,
                WorkspaceEvent,
                headless::{HeadlessWorkspace, PluginSetupStep},
            },
        };

        let mut ws = HeadlessWorkspace::new(
            heiko_crdt::dot::ReplicaId::from_bytes([7; 16]),
        );
        ws.apply(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![Project::new("project-7", "Example Team", [])],
                ..Catalog::default()
            })),
            1,
        );
        ws.navigate(Route::Repositories);
        let sign_in = SetupStep::Plugin {
            plugin: "forge-test",
            step: "sign-in",
        };
        let steps = [PluginSetupStep {
            step: sign_in,
            title: "Forge".into(),
            at: SetupAt::BeforeRepositories,
            disabled: false,
        }];
        assert!(ws.pick_repos(&steps).is_empty());
        assert_eq!(ws.route(), &Route::Setup(sign_in));
        ws.leave_setup();
        assert_eq!(ws.route(), &Route::Repositories);

        ws.pick_repos(&steps);
        ws.synced.catalog.pull_requests = true;
        assert_eq!(ws.forge_signed_in(&steps), [WorkspaceEvent::RefreshRepos]);
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
        ws.setup
            .update(SetupUpdate::Repos(vec![repo("team/lib", "Library")]));
        ws.toggle_repo("team/lib");
        assert_eq!(
            ws.clone_selected(&steps),
            [WorkspaceEvent::CloneRepos {
                repos: vec!["team/lib".into()],
                into: AddTo::Project("project-7".into()),
                request: None,
            }]
        );
    }

    /// The picker shows the first twenty matches and any picked one past
    /// them, in the list's order, and counts the rest; expanded, it shows
    /// every match.
    #[test]
    fn the_picker_shows_twenty_and_what_is_picked() {
        let mut setup = Setup {
            repos: (0..30).map(|n| repo(&format!("a/r{n:02}"), "")).collect(),
            ..Setup::default()
        };
        setup.toggle("a/r25");
        let (shown, hidden) = setup.shown("", false);
        let names: Vec<&str> = shown.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names.len(), SHOWN_REPOS + 1);
        assert_eq!(names[SHOWN_REPOS - 1], "a/r19");
        assert_eq!(names[SHOWN_REPOS], "a/r25");
        assert_eq!(hidden, 9);
        assert_eq!(setup.shown("", true), (setup.repos.iter().collect(), 0));
        let (shown, hidden) = setup.shown("r1", false);
        assert_eq!((shown.len(), hidden), (10, 0));
    }

    #[test]
    fn filters_and_toggles_repositories() {
        let mut setup = Setup {
            repos: vec![repo("a/heiko", "agents"), repo("a/docs", "Search")],
            ..Setup::default()
        };
        let found: Vec<_> =
            setup.matching("SEARCH").map(|r| r.name.as_str()).collect();
        assert_eq!(found, ["a/docs"]);
        assert_eq!(setup.matching(" ").count(), 2);
        setup.toggle("a/heiko");
        assert_eq!(setup.selected().count(), 1);
        setup.toggle("a/heiko");
        assert_eq!(setup.selected().count(), 0);
    }

    /// A clone's update replaces the one of its name, in its place, and
    /// leaves the others; a new name joins at the end.
    #[test]
    fn clone_updates_replace_by_name() {
        let mut setup = Setup::default();
        let cloning = |name: &str, share| RepoClone {
            name: name.into(),
            state: CloneState::Cloning {
                share,
                detail: String::new(),
            },
            id: None,
        };
        setup.update(SetupUpdate::Clone(cloning("a/heiko", 0.1)));
        setup.update(SetupUpdate::Clone(cloning("a/docs", 0.2)));
        setup.update(SetupUpdate::Clone(cloning("a/heiko", 0.5)));
        assert_eq!(
            setup.clones,
            [cloning("a/heiko", 0.5), cloning("a/docs", 0.2)]
        );
        setup.update(SetupUpdate::Clone(cloning("a/docs", 0.9)));
        setup.update(SetupUpdate::Clone(cloning("a/web", 0.0)));
        assert_eq!(
            setup.clones,
            [
                cloning("a/heiko", 0.5),
                cloning("a/docs", 0.9),
                cloning("a/web", 0.0)
            ]
        );
    }

    /// Plugins' steps sit first, before the repositories or between
    /// them and Ready, as each says, in the order given; each step marks
    /// its own stage, and the welcome none.
    #[test]
    fn plugins_steps_sit_around_the_repositories() {
        let step = |step| SetupStep::Plugin { plugin: "p", step };
        let (model, sign_in, one, two) =
            (step("model"), step("sign-in"), step("one"), step("two"));
        let stages = Stage::all([
            (one, "One".to_owned(), SetupAt::AfterRepositories),
            (sign_in, "Sign in".to_owned(), SetupAt::BeforeRepositories),
            (model, "Model".to_owned(), SetupAt::Model),
            (two, "Two".to_owned(), SetupAt::AfterRepositories),
        ]);
        let names: Vec<&str> =
            stages.iter().map(|stage| stage.name.as_str()).collect();
        assert_eq!(
            names,
            ["Model", "Sign in", "Repositories", "One", "Two", "Ready"]
        );
        assert_eq!(sign_in.stage(&stages), Some(1));
        assert_eq!(one.stage(&stages), Some(3));
        assert_eq!(SetupStep::Ready.stage(&stages), Some(5));
        assert_eq!(model.stage(&stages), Some(0));
        assert_eq!(SetupStep::Welcome.stage(&stages), None);
        let gone = step("gone");
        assert_eq!(gone.stage(&stages), Some(2), "where it would follow");
        assert_eq!(Stage::all([]).len(), 2);
    }

    /// Multiple model providers share one `"Model"` stage in the step bar,
    /// keeping both steps in order so either can be selected and both
    /// mark stage 0.
    #[test]
    fn multiple_model_steps_share_one_model_stage() {
        let chatgpt = SetupStep::Plugin {
            plugin: "heiko-chatgpt",
            step: "sign-in",
        };
        let google = SetupStep::Plugin {
            plugin: "heiko-google",
            step: "sign-in",
        };
        let forge = SetupStep::Plugin {
            plugin: "heiko-github",
            step: "sign-in",
        };
        let stages = Stage::all([
            (chatgpt, "ChatGPT".to_owned(), SetupAt::Model),
            (google, "Google".to_owned(), SetupAt::Model),
            (forge, "Sign in".to_owned(), SetupAt::BeforeRepositories),
        ]);
        let names: Vec<&str> =
            stages.iter().map(|stage| stage.name.as_str()).collect();
        assert_eq!(names, ["Model", "Sign in", "Repositories", "Ready"]);
        assert_eq!(stages[0].steps, [chatgpt, google]);
        assert_eq!(chatgpt.stage(&stages), Some(0));
        assert_eq!(google.stage(&stages), Some(0));
        assert_eq!(forge.stage(&stages), Some(1));
        assert_eq!(SetupStep::Repos.stage(&stages), Some(2));
        assert_eq!(SetupStep::Ready.stage(&stages), Some(3));
    }

    /// What plugins' steps see: the picked repositories with their
    /// remotes, and each clone's state and id once it has one.
    #[test]
    fn picked_repositories_carry_their_clone() {
        let mut setup = Setup {
            repos: vec![
                RepoChoice {
                    remote: Some("https://github.com/a/heiko.git".into()),
                    ..repo("a/heiko", "")
                },
                repo("a/docs", ""),
            ],
            ..Setup::default()
        };
        setup.toggle("a/heiko");
        setup.toggle("a/docs");
        setup.update(SetupUpdate::Clone(RepoClone {
            name: "a/heiko".into(),
            state: CloneState::Ready,
            id: Some(heiko_ui_plugin::RepoId("id-heiko".into())),
        }));
        assert_eq!(
            setup.picked(),
            [
                SetupRepo {
                    name: "a/heiko".into(),
                    id: Some(heiko_ui_plugin::RepoId("id-heiko".into())),
                    remote: Some("https://github.com/a/heiko.git".into()),
                    folder: None,
                    clone: SetupClone::Ready,
                },
                SetupRepo {
                    name: "a/docs".into(),
                    id: None,
                    remote: None,
                    folder: None,
                    clone: SetupClone::Picked,
                },
            ]
        );
    }

    #[test]
    fn repos_state_tracks_loading_failure_and_recovery() {
        let mut setup = Setup::from_xdg(None, None);
        assert_eq!(setup.repos_state, ReposState::Idle);
        setup.update(SetupUpdate::ReposLoading);
        assert_eq!(setup.repos_state, ReposState::Loading);
        setup.update(SetupUpdate::ReposFailed("network down".into()));
        assert_eq!(
            setup.repos_state,
            ReposState::Failed("network down".into())
        );
        setup.update(SetupUpdate::ReposLoading);
        assert_eq!(setup.repos_state, ReposState::Loading);
        setup.update(SetupUpdate::Repos(vec![repo("a/heiko", "")]));
        assert_eq!(setup.repos_state, ReposState::Ready);
        assert_eq!(setup.repos.len(), 1);
    }

    #[test]
    fn xdg_overrides_set_displayed_storage_and_config_paths() {
        let default = Setup::from_xdg(None, None);
        assert_eq!(default.storage, "~/.local/share/heiko/repos/");
        assert_eq!(default.config, "~/.config/heiko");

        let custom = Setup::from_xdg(Some("/srv/data/"), Some("/srv/cfg"));
        assert_eq!(custom.storage, "/srv/data/heiko/repos/");
        assert_eq!(custom.config, "/srv/cfg/heiko");

        // Relative or empty overrides are ignored per XDG Base Directory spec.
        let ignored = Setup::from_xdg(Some("relative/data"), Some(""));
        assert_eq!(ignored.storage, "~/.local/share/heiko/repos/");
        assert_eq!(ignored.config, "~/.config/heiko");
    }

    struct SetupModel {
        setup: Setup,
        repos_state: ReposState,
        selected: std::collections::HashSet<String>,
        clones: std::collections::HashMap<String, CloneState>,
    }

    impl SetupModel {
        fn new() -> Self {
            Self {
                setup: Setup::from_xdg(None, None),
                repos_state: ReposState::Idle,
                selected: std::collections::HashSet::new(),
                clones: std::collections::HashMap::new(),
            }
        }

        fn check(&self) {
            assert_eq!(self.setup.repos_state, self.repos_state);
            // Clones are deduplicated by name.
            let clone_names: std::collections::HashSet<&str> =
                self.setup.clones.iter().map(|c| c.name.as_str()).collect();
            assert_eq!(clone_names.len(), self.setup.clones.len());
            assert_eq!(self.setup.clones.len(), self.clones.len());

            // picked() contains every selected repo and every cloned repo,
            // with no duplicates and matching clone state.
            let picked = self.setup.picked();
            let picked_names: std::collections::HashSet<&str> =
                picked.iter().map(|r| r.name.as_str()).collect();
            assert_eq!(picked_names.len(), picked.len());
            let selected = self
                .setup
                .selected()
                .map(|repo| repo.name.clone())
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(selected, self.selected);
            for repo in self.setup.selected().filter(|repo| repo.available) {
                assert!(picked_names.contains(repo.name.as_str()));
            }
            for (name, expected_state) in &self.clones {
                let entry = picked
                    .iter()
                    .find(|r| &r.name == name)
                    .expect("cloned repo must appear in picked()");
                match (expected_state, &entry.clone) {
                    (
                        CloneState::Cloning { share, .. },
                        SetupClone::Cloning(s),
                    ) => {
                        assert_eq!(share, s);
                    }
                    (CloneState::Ready, SetupClone::Ready) => {}
                    (CloneState::Failed(a), SetupClone::Failed(b)) => {
                        assert_eq!(a, b);
                    }
                    other => panic!("clone state mismatch: {other:?}"),
                }
            }
        }
    }

    #[hegel::state_machine]
    impl SetupModel {
        #[rule(weight = 2)]
        fn repos_loading(&mut self, _tc: hegel::TestCase) {
            self.setup.update(SetupUpdate::ReposLoading);
            self.repos_state = ReposState::Loading;
            self.check();
        }

        #[rule(weight = 2)]
        fn repos_failed(&mut self, _tc: hegel::TestCase) {
            self.setup
                .update(SetupUpdate::ReposFailed("offline".into()));
            self.repos_state = ReposState::Failed("offline".into());
            self.check();
        }

        #[rule(weight = 3)]
        fn repos_loaded(&mut self, tc: hegel::TestCase) {
            let count = tc.draw(
                hegel::generators::integers::<usize>()
                    .min_value(1)
                    .max_value(3),
            );
            let repos: Vec<RepoChoice> =
                (0..count).map(|i| repo(&format!("a/r{i}"), "")).collect();
            self.setup.update(SetupUpdate::Repos(repos));
            self.repos_state = ReposState::Ready;
            self.check();
        }

        #[rule(weight = 3)]
        fn toggle(&mut self, tc: hegel::TestCase) {
            let i =
                tc.draw(hegel::generators::integers::<usize>().max_value(2));
            let name = format!("a/r{i}");
            let present = self.setup.repos.iter().any(|r| r.name == name);
            self.setup.toggle(&name);
            if present && !self.selected.remove(&name) {
                self.selected.insert(name);
            }
            self.check();
        }

        #[rule(weight = 4)]
        fn clone_update(&mut self, tc: hegel::TestCase) {
            let i =
                tc.draw(hegel::generators::integers::<usize>().max_value(2));
            let name = format!("a/r{i}");
            let state = match tc
                .draw(hegel::generators::integers::<u8>().max_value(2))
            {
                0 => CloneState::Cloning {
                    share: 0.5,
                    detail: "fetching".into(),
                },
                1 => CloneState::Ready,
                _ => CloneState::Failed("denied".into()),
            };
            self.setup.update(SetupUpdate::Clone(RepoClone {
                name: name.clone(),
                state: state.clone(),
                id: matches!(state, CloneState::Ready)
                    .then(|| heiko_ui_plugin::RepoId(format!("id-{i}"))),
            }));
            self.clones.insert(name, state);
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn setup_onboarding_state_machine_laws(tc: hegel::TestCase) {
        hegel::stateful::machine(SetupModel::new())
            .steps(25)
            .run(tc);
    }
}
