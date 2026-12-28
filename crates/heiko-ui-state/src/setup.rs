//! What onboarding shows: the repositories to clone from the forge and
//! how their clones are going. Plugins add their own steps
//! (`points::SETUP`): the provider's sign-in first, the forge's before
//! the repositories.
//!
//! The host fills it in as sign-ins and clones progress, through
//! [`Workspace::update_setup`](crate::Workspace::update_setup).

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    forge::{ForgeRepo, RepositoryName},
    points::SetupAt,
};
use serde::{Deserialize, Serialize};

use crate::RequestId;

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

/// The client already receives the catalog entry on success. Keep private
/// local paths and forge diagnostics out of the completion message.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum ImportOutcome {
    #[n(0)]
    Added,
    #[n(1)]
    Failed,
}

/// A missing row is retained only while the user still has it selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Selection {
    Off,
    Picked,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoChoice {
    pub repo: ForgeRepo,
    selection: Selection,
}

impl RepoChoice {
    pub fn selected(&self) -> bool {
        self.selection != Selection::Off
    }
    pub fn available(&self) -> bool {
        self.selection != Selection::Missing
    }
}

/// Maximum initial rows, excluding additional selected repositories.
pub const SHOWN_REPOS: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneState {
    Fetching,
    Ready,
    Failed,
}

/// The request identifies one attempt. Retry replaces the entire attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoClone {
    pub name: RepositoryName,
    pub request: RequestId,
    pub state: CloneState,
}

impl RepoClone {
    fn start(name: RepositoryName) -> Self {
        Self {
            name,
            request: RequestId::fresh(),
            state: CloneState::Fetching,
        }
    }

    fn event(&self) -> crate::workspace::WorkspaceEvent {
        crate::workspace::WorkspaceEvent::Command(
            crate::workspace::HostCommand::CloneRepo {
                name: self.name.clone(),
                request: self.request,
            },
        )
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReposState {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setup {
    repos: Vec<RepoChoice>,
    pub repos_state: ReposState,
    clones: Vec<RepoClone>,
    /// Display paths for setup. Both stay on the client.
    pub storage: String,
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
    Repos(#[n(0)] Vec<ForgeRepo>),
    /// Fetching the forge's repositories failed.
    #[n(2)]
    ReposFailed(#[n(0)] String),
    #[n(3)]
    CloneFinished {
        #[n(0)]
        request: RequestId,
        #[n(1)]
        result: ImportOutcome,
    },
    /// Result of adding a folder on the host computer.
    #[n(5)]
    LocalRepoAdded {
        #[n(0)]
        request: RequestId,
        #[n(1)]
        result: ImportOutcome,
    },
}

impl Setup {
    /// Onboarding defaults using explicit `XDG_DATA_HOME` / `XDG_CONFIG_HOME`
    /// overrides when absolute, falling back to `~/.local/share` and
    /// `~/.config`.
    fn from_xdg(data_home: Option<&str>, config_home: Option<&str>) -> Self {
        Self {
            repos: Vec::new(),
            repos_state: ReposState::Idle,
            clones: Vec::new(),
            storage: display_xdg_path(
                data_home,
                ".local/share",
                &format!("{}/repos/", heiko_ai::files::DATA_ROOT),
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
            SetupUpdate::CloneFinished { request, result } => {
                if let Some(entry) = self.clones.iter_mut().find(|entry| {
                    entry.request == request
                        && entry.state == CloneState::Fetching
                }) {
                    entry.state = match result {
                        ImportOutcome::Added => CloneState::Ready,
                        ImportOutcome::Failed => CloneState::Failed,
                    };
                }
            }
            SetupUpdate::LocalRepoAdded { .. } => {}
        }
    }

    pub fn clones(&self) -> &[RepoClone] {
        &self.clones
    }

    pub fn can_clone(&self) -> bool {
        self.clones.is_empty()
            && self.selected().next().is_some()
            && self.selected().all(RepoChoice::available)
    }

    pub fn begin_clones(&mut self) -> Vec<crate::workspace::WorkspaceEvent> {
        if !self.can_clone() {
            return Vec::new();
        }
        self.clones = self
            .selected()
            .map(|entry| RepoClone::start(entry.repo.name.clone()))
            .collect();
        self.clear_selection();
        self.clones.iter().map(RepoClone::event).collect()
    }

    pub fn retry_clone(
        &mut self,
        request: RequestId,
    ) -> Option<crate::workspace::WorkspaceEvent> {
        let entry = self.clones.iter_mut().find(|entry| {
            entry.request == request && entry.state == CloneState::Failed
        })?;
        *entry = RepoClone::start(entry.name.clone());
        Some(entry.event())
    }

    pub(crate) fn finished(&self) -> bool {
        !self.clones.is_empty()
            && self
                .clones
                .iter()
                .all(|entry| entry.state == CloneState::Ready)
    }

    pub(crate) fn reset(&mut self) {
        self.clear_selection();
        self.clones.clear();
    }

    // The active forge resolves a clone by full name. A repository can
    // appear twice when the order changes between pages of one response.
    fn replace_repositories(&mut self, repos: Vec<ForgeRepo>) {
        let previous = std::mem::take(&mut self.repos);
        let mut picked = previous
            .iter()
            .filter(|r| r.selected())
            .map(|r| &r.repo.name)
            .collect::<BTreeSet<_>>();
        let mut seen = BTreeSet::new();
        for repo in repos {
            if !seen.insert(repo.name.clone()) {
                continue;
            }
            let selection = if picked.remove(&repo.name) {
                Selection::Picked
            } else {
                Selection::Off
            };
            self.repos.push(RepoChoice { repo, selection });
        }
        self.repos.extend(
            previous
                .iter()
                .filter(|r| picked.contains(&r.repo.name))
                .map(|r| RepoChoice {
                    repo: r.repo.clone(),
                    selection: Selection::Missing,
                }),
        );
    }

    pub fn available_count(&self) -> usize {
        self.repos.iter().filter(|entry| entry.available()).count()
    }

    pub fn selected(&self) -> impl Iterator<Item = &RepoChoice> {
        self.repos.iter().filter(|entry| entry.selected())
    }

    fn clear_selection(&mut self) {
        self.repos.retain_mut(|entry| {
            if !entry.available() {
                return false;
            }
            entry.selection = Selection::Off;
            true
        });
    }

    pub fn toggle(&mut self, name: &str) {
        let Some(index) =
            self.repos.iter().position(|r| r.repo.name.as_str() == name)
        else {
            return;
        };
        let row = &mut self.repos[index];
        match row.selection {
            Selection::Off => row.selection = Selection::Picked,
            Selection::Picked => row.selection = Selection::Off,
            Selection::Missing => {
                self.repos.remove(index);
            }
        }
    }

    /// Repositories whose name or description contains `filter`,
    /// ignoring case.
    pub fn matching<'a>(
        &'a self,
        filter: &'a str,
    ) -> impl Iterator<Item = &'a RepoChoice> {
        let filter = filter.trim().to_lowercase();
        self.repos.iter().filter(move |entry| {
            filter.is_empty()
                || entry.repo.name.as_str().to_lowercase().contains(&filter)
                || entry.repo.description.to_lowercase().contains(&filter)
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
            .filter(|(n, repo)| *n < SHOWN_REPOS || repo.selected())
            .map(|(_, repo)| *repo)
            .collect();
        let hidden = matching.len() - shown.len();
        (shown, hidden)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(name: &str, description: &str) -> ForgeRepo {
        ForgeRepo {
            name: name.parse().unwrap(),
            description: description.into(),
            branch: "main".into(),
        }
    }

    #[test]
    fn duplicate_pages_keep_one_pick_and_missing_selections_can_only_be_dismissed()
     {
        let mut s = Setup::default();
        let first = repo("team/a", "latest");
        s.update(SetupUpdate::Repos(vec![first.clone()]));
        s.toggle("team/a");
        s.update(SetupUpdate::Repos(vec![
            first.clone(),
            repo("team/a", "earlier"),
        ]));
        assert_eq!(s.available_count(), 1);
        assert_eq!(s.selected().map(|r| &r.repo).collect::<Vec<_>>(), [&first]);
        s.update(SetupUpdate::Repos(vec![]));
        assert_eq!(s.available_count(), 0);
        assert!(!s.selected().next().unwrap().available());
        s.toggle("team/a");
        assert!(s.repos.is_empty());
        s.update(SetupUpdate::Repos(vec![first]));
        assert_eq!(s.selected().count(), 0);
    }

    #[test]
    fn going_back_from_clone_progress_starts_new_attempts() {
        use crate::{
            route::Route,
            workspace::{
                HostCommand,
                WorkspaceEvent,
                headless::HeadlessWorkspace,
            },
        };
        let mut ws = HeadlessWorkspace::new(
            heiko_crdt::dot::ReplicaId::from_bytes([7; 16]),
        );
        ws.start_setup(SetupStep::Repos);
        ws.setup
            .update(SetupUpdate::Repos(vec![repo("team/lib", "Library")]));
        let start = |ws: &mut HeadlessWorkspace| {
            ws.setup.toggle("team/lib");
            let events = ws.clone_selected(&[]);
            let [
                WorkspaceEvent::Command(HostCommand::CloneRepo {
                    request, ..
                }),
            ] = events.as_slice()
            else {
                panic!("{events:?}")
            };
            assert_eq!(ws.route(), &Route::Setup(SetupStep::Ready));
            *request
        };
        let old = start(&mut ws);
        ws.go_back();
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
        let new = start(&mut ws);
        assert_ne!(new, old);
        ws.setup.update(SetupUpdate::CloneFinished {
            request: old,
            result: ImportOutcome::Added,
        });
        assert_eq!(ws.setup.clones()[0].state, CloneState::Fetching);
        ws.setup.update(SetupUpdate::CloneFinished {
            request: new,
            result: ImportOutcome::Added,
        });
        assert!(ws.setup.finished());
    }

    #[test]
    fn importing_from_the_catalog_returns_there_after_sign_in_and_clone() {
        use crate::{
            route::Route,
            update::HostUpdate,
            workspace::{
                HostCommand,
                WorkspaceEvent,
                headless::{HeadlessWorkspace, PluginSetupStep},
            },
        };

        let mut ws = HeadlessWorkspace::new(
            heiko_crdt::dot::ReplicaId::from_bytes([7; 16]),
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
        assert_eq!(
            ws.forge_signed_in(&steps),
            [WorkspaceEvent::Command(HostCommand::RefreshRepos)]
        );
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Repos));
        ws.setup
            .update(SetupUpdate::Repos(vec![repo("team/lib", "Library")]));
        ws.setup.toggle("team/lib");
        let events = ws.clone_selected(&steps);
        let [WorkspaceEvent::Command(HostCommand::CloneRepo { name, request })] =
            events.as_slice()
        else {
            panic!("{events:?}");
        };
        assert_eq!(name.as_str(), "team/lib");
        assert_eq!(ws.route(), &Route::Setup(SetupStep::Ready));
        ws.apply(
            &HostUpdate::Setup(SetupUpdate::CloneFinished {
                request: *request,
                result: ImportOutcome::Added,
            }),
            2,
        );
        assert_eq!(ws.route(), &Route::Repositories);
        assert!(ws.setup.clones().is_empty());
    }

    /// The picker shows the first twenty matches and any picked one past
    /// them, in the list's order, and counts the rest; expanded, it shows
    /// every match.
    #[test]
    fn the_picker_shows_twenty_and_what_is_picked() {
        let mut setup = Setup::default();
        setup.update(SetupUpdate::Repos(
            (0..30).map(|n| repo(&format!("a/r{n:02}"), "")).collect(),
        ));
        setup.toggle("a/r25");
        let (shown, hidden) = setup.shown("", false);
        let names: Vec<&str> =
            shown.iter().map(|r| r.repo.name.as_str()).collect();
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
        let mut setup = Setup::default();
        setup.update(SetupUpdate::Repos(vec![
            repo("a/heiko", "agents"),
            repo("a/docs", "Search"),
        ]));
        let found: Vec<_> = setup
            .matching("SEARCH")
            .map(|r| r.repo.name.as_str())
            .collect();
        assert_eq!(found, ["a/docs"]);
        assert_eq!(setup.matching(" ").count(), 2);
        setup.toggle("a/heiko");
        assert_eq!(setup.selected().count(), 1);
        setup.toggle("a/heiko");
        assert_eq!(setup.selected().count(), 0);
    }

    #[test]
    fn completion_targets_one_attempt_and_retry_replaces_only_a_failed_request()
    {
        use ImportOutcome::*;

        use crate::workspace::{HostCommand, WorkspaceEvent};
        let mut s = Setup::default();
        assert!(s.begin_clones().is_empty());
        let repos = vec![repo("org/a", ""), repo("org/b", "")];
        s.update(SetupUpdate::Repos(repos.clone()));
        s.toggle("org/b");
        s.toggle("org/a");
        s.update(SetupUpdate::Repos(vec![repos[1].clone()]));
        assert!(s.begin_clones().is_empty());
        s.update(SetupUpdate::Repos(repos));
        let requests = s.begin_clones();
        let [
            WorkspaceEvent::Command(HostCommand::CloneRepo {
                request: a, ..
            }),
            WorkspaceEvent::Command(HostCommand::CloneRepo {
                request: b, ..
            }),
        ] = requests.as_slice()
        else {
            panic!("{requests:?}");
        };
        assert_ne!(a, b);
        assert!(s.retry_clone(*a).is_none());
        assert!(s.begin_clones().is_empty());
        let finish =
            |request, result| SetupUpdate::CloneFinished { request, result };
        s.update(finish(*b, Failed));
        s.update(finish(*a, Added));
        s.update(finish(*a, Failed));
        assert!(!s.finished());
        assert!(s.retry_clone(*a).is_none());
        let Some(WorkspaceEvent::Command(HostCommand::CloneRepo {
            name,
            request: retry,
        })) = s.retry_clone(*b)
        else {
            panic!("expected one retry")
        };
        assert_eq!(name.as_str(), "org/b");
        assert_ne!(retry, *b);
        s.update(finish(*b, Added));
        assert!(!s.finished());
        s.update(finish(retry, Added));
        assert!(s.finished());
        s.reset();
        s.update(finish(retry, Failed));
        assert!(s.clones().is_empty());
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

    struct SetupModel {
        setup: Setup,
        repos_state: ReposState,
        selected: std::collections::HashSet<String>,
    }

    impl SetupModel {
        fn new() -> Self {
            Self {
                setup: Setup::from_xdg(None, None),
                repos_state: ReposState::Idle,
                selected: std::collections::HashSet::new(),
            }
        }

        fn check(&self) {
            assert_eq!(self.setup.repos_state, self.repos_state);
            let available =
                self.setup.selected().filter(|r| r.available()).count();
            assert_eq!(
                self.setup.can_clone(),
                !self.selected.is_empty() && available == self.selected.len()
            );
            let selected = self
                .setup
                .selected()
                .map(|r| r.repo.name.to_string())
                .collect::<std::collections::HashSet<_>>();
            assert_eq!(selected, self.selected);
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
            let repos: Vec<ForgeRepo> =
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
            let present = self
                .setup
                .repos
                .iter()
                .any(|r| r.repo.name.as_str() == name);
            self.setup.toggle(&name);
            if present && !self.selected.remove(&name) {
                self.selected.insert(name);
            }
            self.check();
        }

        #[rule]
        fn submit(&mut self, _tc: hegel::TestCase) {
            let expected = self.setup.can_clone();
            let requests = self.setup.begin_clones();
            if expected {
                let names = requests
                    .iter()
                    .map(|event| match event {
                        crate::workspace::WorkspaceEvent::Command(
                            crate::workspace::HostCommand::CloneRepo {
                                name,
                                ..
                            },
                        ) => name.to_string(),
                        _ => panic!("unexpected event {event:?}"),
                    })
                    .collect::<std::collections::HashSet<_>>();
                assert_eq!(requests.len(), self.selected.len());
                assert_eq!(names, self.selected);
                self.selected.clear();
                self.setup.reset();
            } else {
                assert!(requests.is_empty());
            }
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
