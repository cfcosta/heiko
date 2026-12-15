//! What a host tells an interface, as one enum (decision 0013).
//!
//! A desktop host applies each [`HostUpdate`] to its own
//! [`Workspace`](crate::Workspace) with
//! [`Workspace::apply`](crate::Workspace::apply); a phone gets the same
//! updates over the wire and applies them the same way, so both
//! interfaces take one path.

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_ui_plugin::vcs::Landing;
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Catalog, Project, Repo},
    models::ModelChoice,
    pull_request::{PrState, PullRequest},
    setup::SetupUpdate,
    view::{CodeState, RunView},
};

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum HostUpdate {
    /// What a run streamed.
    #[n(0)]
    Event(#[n(0)] RunEvent),
    /// How long a run's model reasoned, from its turn asking it to its
    /// first answer (`answered`) or to the turn's end, by the clock of
    /// the computer that runs it: every interface shows these seconds,
    /// however late it hears of the turn. Comes before the event that
    /// stopped the clock.
    #[n(1)]
    Reasoned {
        #[n(0)]
        run: RunId,
        #[n(1)]
        secs: u64,
        #[n(2)]
        answered: bool,
    },
    /// Past runs, as the host loaded them.
    #[n(2)]
    History(#[n(0)] Vec<RunView>),
    /// A run the host just started, forked or resumed.
    #[n(3)]
    Run(#[n(0)] Box<RunView>),
    #[n(4)]
    Catalog(#[n(0)] Box<Catalog>),
    /// The host finished the exact create-project request. An absent project
    /// indicates rejection and carries no raw host error details.
    #[n(5)]
    ProjectCreationFinished {
        #[n(0)]
        request: String,
        #[n(1)]
        project: Option<heiko_ui_plugin::ProjectId>,
    },
    /// Something went wrong that the person should hear about.
    #[n(6)]
    Alert {
        #[n(0)]
        title: String,
        #[n(1)]
        message: String,
    },
    /// A run the provider stopped, and what to do next, in its words.
    #[n(7)]
    Stopped(#[n(0)] heiko_ui_plugin::provider::Stopped),
    #[n(8)]
    QueryResult(#[n(0)] Result<heiko_store::Table, String>),
    #[n(9)]
    PullRequest {
        #[n(0)]
        run: RunId,
        #[n(1)]
        pr: Box<PullRequest>,
    },
    #[n(10)]
    PullRequestState {
        #[n(0)]
        run: RunId,
        #[n(1)]
        state: PrState,
    },
    /// Every pull request in `run`'s set merged (or local bookmarks
    /// shipped), ending the run cleanly (ADR 0077).
    #[n(11)]
    PullRequestMerged {
        #[n(0)]
        run: RunId,
        #[n(1)]
        prs: usize,
    },
    /// Shipping `run` failed after it was asked for, leaving its pull
    /// request set as it was (ADR 0082): a merge the forge refused.
    #[n(12)]
    ShipFailed {
        #[n(0)]
        run: RunId,
        #[n(1)]
        error: String,
    },
    /// `run`'s newest commit in each repository it works in, by the
    /// repository's name, after it committed (ADR 0082).
    #[n(13)]
    RunHeads {
        #[n(0)]
        run: RunId,
        #[n(1)]
        heads: std::collections::BTreeMap<String, String>,
    },
    /// What landing a child run would do.
    #[n(14)]
    LandingPreview {
        #[n(0)]
        run: RunId,
        #[n(1)]
        preview: Result<Landing, String>,
    },
    /// What landing a finished fork would do, worked out in the
    /// background; none when it cannot land now.
    #[n(15)]
    Forecast {
        #[n(0)]
        run: RunId,
        #[n(1)]
        forecast: Option<crate::attention::Forecast>,
    },
    /// What landing a child run did.
    #[n(16)]
    Landed {
        #[n(0)]
        run: RunId,
        #[n(1)]
        landing: Result<Landing, String>,
    },
    /// What landing a run that works in several repositories would do
    /// in `repo`, one of them, and the lines its work there adds and
    /// removes, worked out in the background.
    #[n(17)]
    RepoForecast {
        #[n(0)]
        run: RunId,
        #[n(1)]
        repo: heiko_ui_plugin::RepoId,
        #[n(2)]
        added: usize,
        #[n(3)]
        removed: usize,
        #[n(4)]
        forecast: Option<crate::attention::Forecast>,
    },
    #[n(18)]
    Dropped {
        #[n(0)]
        run: RunId,
        #[n(1)]
        result: Result<(), String>,
    },
    /// A main chat's landing queue and the conflicts on its stack, as
    /// the host has them now (ADR 0024): the chats waiting to land on
    /// it, in order, and what a turn left in conflict.
    #[n(19)]
    LandingQueue {
        #[n(0)]
        main: RunId,
        #[n(1)]
        queue: Vec<crate::queue::Waiting>,
        #[n(2)]
        conflicts: Option<crate::queue::MainConflicts>,
    },
    /// A landing heiko closed in the middle of, which it finished as it
    /// started: its card goes in the parent's chat, and the child closes.
    #[n(20)]
    LandingFinished(#[n(0)] crate::view::LandingRecord),
    /// A chat landed by itself and went on (ADR 0034): its card goes in
    /// its parent's chat and in its own.
    #[n(21)]
    LandedItself(#[n(0)] crate::view::LandingRecord),
    /// heiko started a run's next turn itself, with this message: resolving
    /// what a landing left in conflict (ADR 0014).
    #[n(22)]
    HeikoTurn {
        #[n(0)]
        run: RunId,
        #[n(1)]
        prompt: String,
    },
    /// The work a call of `run` left going ended (a command it left
    /// running): the call's row says the end. `text` is what heiko told
    /// the run of it, which no interface draws: none when a call had
    /// told it already. `turn`: it started a turn of heiko's, as
    /// [`Self::HeikoTurn`] does, with no message of its own in the
    /// transcript.
    #[n(23)]
    CallEnded {
        #[n(0)]
        run: RunId,
        #[n(1)]
        ended: heiko_ui_plugin::LaterEnd,
        #[n(2)]
        text: Option<String>,
        #[n(3)]
        turn: bool,
    },
    /// The code of a run and one of its forks, to compare.
    #[n(24)]
    BranchCode {
        #[n(0)]
        main: RunId,
        #[n(1)]
        fork: RunId,
        #[n(2)]
        code: CodeState,
    },
    /// The host took a message for a live run, which reads it as its
    /// next turn starts.
    #[n(25)]
    Steered {
        #[n(0)]
        run: RunId,
        #[n(1)]
        text: String,
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<String>,
    },
    /// A tracked message was resumed, forwarded, or rejected.
    #[n(26)]
    SayFinished {
        #[n(0)]
        run: RunId,
        #[n(1)]
        request: String,
        #[n(2)]
        error: Option<String>,
    },
    /// The host took a message to a finished run: it shows, the run
    /// moves to the top, opens again if it was closed, and starts again
    /// on `model`.
    #[n(27)]
    Resumed {
        #[n(0)]
        run: RunId,
        #[n(1)]
        prompt: String,
        #[n(2)]
        model: ModelChoice,
        /// The images sent with it.
        #[n(3)]
        #[serde(default)]
        pictures: Vec<crate::view::Picture>,
    },
    /// The images sent with the message `run` just read, as it was
    /// steered with it: they show under it.
    #[n(28)]
    Pictures {
        #[n(0)]
        run: RunId,
        #[n(1)]
        pictures: Vec<crate::view::Picture>,
    },
    /// What the host has of a picture an interface asked for
    /// (`WorkspaceEvent::Picture`): its raw image bytes (encoded as a native
    /// CBOR byte string), or why it has none. Phones get it unnumbered, and
    /// not again once back.
    #[n(29)]
    Picture {
        #[n(0)]
        picture: crate::view::Picture,
        #[cbor(n(1), with = "minicbor::bytes")]
        data: Option<Vec<u8>>,
        #[n(2)]
        error: Option<String>,
    },
    /// A run asked to go on could not.
    #[n(30)]
    ResumeFailed(#[n(0)] RunId),
    /// The host could not start the run of a New Run or Fork `request`.
    #[n(31)]
    LaunchFailed {
        #[n(0)]
        request: String,
        #[n(1)]
        error: String,
    },
    /// A body a plugin's host half stored with a run: the run's view
    /// folds it, as if the run had published it.
    #[n(32)]
    PluginRecord {
        #[n(0)]
        run: RunId,
        #[n(1)]
        plugin: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        body: serde_json::Value,
    },
    /// A body to fold into a run's view without storing it: what a plugin
    /// says as the run starts or goes on.
    #[n(33)]
    PluginFold {
        #[n(0)]
        run: RunId,
        #[n(1)]
        plugin: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        body: serde_json::Value,
    },
    /// The folded state and structural [`crate::view::FoldEffect`]s the
    /// computer produced when folding a plugin's report/record/restate into
    /// `run`. Applied by pluginless phones so live transcript items, card
    /// marks/anchors/cuts/drops, and `AtKey` indices stay identical to the
    /// computer without running plugin code locally.
    #[n(34)]
    PluginFolded {
        #[n(0)]
        run: RunId,
        #[n(1)]
        plugin: String,
        #[n(2)]
        state: Option<heiko_ui_plugin::PluginValue>,
        #[n(3)]
        effects: Vec<crate::view::FoldEffect>,
    },
    /// What a plugin's host half answered its UI.
    #[n(35)]
    PluginReply {
        #[n(0)]
        plugin: String,
        #[cbor(n(1), with = "heiko_ai::cbor_json")]
        reply: serde_json::Value,
        /// The phone's call whose action it answers, when a phone's
        /// click asked (ADR 0046).
        #[n(2)]
        #[serde(default)]
        asker: Option<u64>,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_scope: Option<String>,
    },
    /// The result of a plugin action for an interface waiting for completion.
    #[n(36)]
    PluginActionFinished {
        #[n(0)]
        plugin: String,
        #[n(1)]
        request: String,
        #[n(2)]
        error: Option<String>,
    },
    /// What a phone's call to a plugin asks of its own window, after the
    /// computer carried it out (ADR 0046).
    #[n(37)]
    Called {
        #[n(0)]
        id: u64,
        #[n(1)]
        plugin: String,
        #[n(2)]
        requests: Vec<heiko_ui_plugin::Request>,
    },
    /// Plugins' views the computer built for phones, each for the key a
    /// phone asked by (ADR 0046).
    #[n(38)]
    Views {
        #[n(0)]
        answers:
            Vec<(heiko_ui_plugin::wire::ViewKey, heiko_ui_plugin::wire::Built)>,
    },
    /// The picture `key` a plugin's host half answered a tree's image
    /// with (ADR 0045).
    #[n(39)]
    PluginFetched {
        #[n(0)]
        plugin: String,
        #[n(1)]
        key: String,
        #[cbor(n(2), with = "heiko_ai::cbor_json")]
        reply: serde_json::Value,
    },
    /// A model wrote a run's title.
    #[n(40)]
    Titled {
        #[n(0)]
        run: RunId,
        #[n(1)]
        title: String,
    },
    /// A repository was added to `project`, as the project now stands.
    #[n(41)]
    Repo {
        #[n(0)]
        project: Project,
        /// Boxed: it is one of the largest updates.
        #[n(1)]
        repo: Box<Repo>,
    },
    /// A repository list operation completed on the host.
    #[n(42)]
    RepositoryFinished {
        #[n(0)]
        scope: crate::workspace::RepoOperation,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    /// Onboarding or the in-app repository picker moved on.
    #[n(43)]
    Setup(#[n(0)] SetupUpdate),
    /// A fork's branch was kept, and its siblings dropped.
    #[n(44)]
    BranchKept(#[n(0)] RunId),
    /// Everything an interface shows alike, for one that just connected:
    /// what the host's interface shows.
    #[n(45)]
    Snapshot(#[n(0)] Box<crate::workspace::Synced>),
    /// A change to a plugin's UI state, from any interface (ADR 0045).
    #[n(46)]
    Ui(#[n(0)] heiko_ui_plugin::UiEvent),
    /// Every plugin's UI state, as the host kept it.
    #[n(47)]
    UiState(#[n(0)] heiko_ui_plugin::UiState),
    /// Causal delta-state CRDT update for Class A shared state (ADR 0072).
    ///
    /// Carries either a single-mutation delta (live feed, strong eventual
    /// consistency if delivered out-of-order across a gap) or a covering full
    /// `ClassAState` reply to `PhoneUp::SyncClassA` (restoring causal closure).
    #[n(48)]
    ClassADelta(#[n(0)] Box<crate::class_a::ClassAState>),
    /// Host answer to a phone's interactive BLAKE3 `MerkleProbe` pinned to an
    /// immutable host generation and domain root (ADR 0072 §6).
    #[n(49)]
    MerkleReply {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        domain: heiko_crdt::sync::Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        #[serde(default)]
        target_root: heiko_crdt::Hash,
        #[n(3)]
        answers: Vec<(
            heiko_crdt::merkle::NibblePrefix,
            heiko_crdt::merkle::NodeSummary,
        )>,
    },
    /// Host authoritative leaf entries (and/or oversize byte chunks) answering
    /// a phone's `MerkleFetch` for a pinned host generation and domain root.
    #[n(50)]
    MerklePut {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        domain: heiko_crdt::sync::Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        #[serde(default)]
        target_root: heiko_crdt::Hash,
        #[cbor(n(3), with = "heiko_crdt::canonical::cbor::vec_of_pairs")]
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        #[n(4)]
        #[serde(default)]
        chunks: Vec<heiko_crdt::sync::MerkleChunk>,
        #[cbor(n(5), with = "heiko_crdt::canonical::cbor::vec_of_vecs")]
        #[serde(default)]
        deleted: Vec<Vec<u8>>,
    },
    /// Periodic 32-byte 5-domain BLAKE3 root commitment for drift detection,
    /// tagged with the host's monotonic Class B snapshot `generation`.
    #[n(51)]
    RootHeartbeat {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        root: heiko_crdt::merkle::RootDigest,
    },
    /// Authoritative snapshot of a project's always-on workspace (ADR 0078).
    #[n(52)]
    ProjectWorkspace(
        #[n(0)] Box<crate::project_workspace::ProjectWorkspaceSnapshot>,
    ),
    /// A request to route changes in this project was rejected.
    #[n(53)]
    ProjectWorkspaceRejected {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        operation: crate::project_workspace::WorkspaceOperation,
        #[n(2)]
        request: String,
        #[n(3)]
        error: String,
    },
    /// On-demand unified diff for one file in a project's combined workspace
    /// diff against `main` (ADR 0078 §6).
    #[n(54)]
    ProjectWorkspaceFileDiff {
        #[n(0)]
        project: heiko_ui_plugin::ProjectId,
        #[n(1)]
        repo: String,
        #[n(2)]
        path: String,
        #[n(3)]
        #[serde(default)]
        diff_key: (String, String),
        #[n(4)]
        diff: Option<heiko_ui_data::diff::FileDiff>,
        #[n(5)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

impl HostUpdate {
    /// Which update it is, in words: the name its time is measured under
    /// (`heiko-perf`). A run's event says which event.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Event(event) => event_kind(event),
            Self::Reasoned { .. } => "reasoned",
            Self::History(..) => "history",
            Self::Run(..) => "run",
            Self::Catalog(..) => "catalog",
            Self::Alert { .. } => "alert",
            Self::Stopped(..) => "stopped",
            Self::QueryResult(..) => "query result",
            Self::PullRequest { .. } => "pull request",
            Self::PullRequestState { .. } => "pull request state",
            Self::PullRequestMerged { .. } => "pull request merged",
            Self::ShipFailed { .. } => "ship failed",
            Self::RunHeads { .. } => "run heads",
            Self::LandingPreview { .. } => "landing preview",
            Self::Forecast { .. } => "forecast",
            Self::Landed { .. } => "landed",
            Self::RepoForecast { .. } => "repo forecast",
            Self::Dropped { .. } => "dropped",
            Self::LandingQueue { .. } => "landing queue",
            Self::LandingFinished(..) => "landing finished",
            Self::LandedItself(..) => "landed itself",
            Self::HeikoTurn { .. } => "heiko turn",
            Self::CallEnded { .. } => "call ended",
            Self::BranchCode { .. } => "branch code",
            Self::Steered { .. } => "steered",
            Self::SayFinished { .. } => "message delivery finished",
            Self::Resumed { .. } => "resumed",
            Self::Pictures { .. } => "pictures",
            Self::Picture { .. } => "picture",
            Self::ResumeFailed(..) => "resume failed",
            Self::LaunchFailed { .. } => "launch failed",
            Self::ProjectCreationFinished { .. } => "project creation finished",
            Self::PluginRecord { .. } => "plugin record",
            Self::PluginFold { .. } => "plugin fold",
            Self::PluginFolded { .. } => "plugin folded",
            Self::PluginReply { .. } => "plugin reply",
            Self::PluginActionFinished { .. } => "plugin action finished",
            Self::Called { .. } => "called",
            Self::Views { .. } => "views",
            Self::PluginFetched { .. } => "plugin fetched",
            Self::Titled { .. } => "titled",
            Self::Repo { .. } => "repo",
            Self::RepositoryFinished { .. } => "repository operation finished",
            Self::Setup(..) => "setup",
            Self::BranchKept(..) => "branch kept",
            Self::Snapshot(..) => "snapshot",
            Self::Ui(..) => "ui",
            Self::UiState(..) => "ui state",
            Self::ClassADelta(..) => "class a delta",
            Self::MerkleReply { .. } => "merkle reply",
            Self::MerklePut { .. } => "merkle put",
            Self::RootHeartbeat { .. } => "root heartbeat",
            Self::ProjectWorkspace(..) => "project workspace",
            Self::ProjectWorkspaceRejected { .. } => {
                "project workspace rejected"
            }
            Self::ProjectWorkspaceFileDiff { .. } => {
                "project workspace file diff"
            }
        }
    }

    pub fn alert(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Alert {
            title: title.into(),
            message: message.into(),
        }
    }

    /// An application-level failure encoded in a plugin's successful RPC reply.
    pub fn plugin_action_error(reply: &serde_json::Value) -> Option<String> {
        let error = reply.get("error")?;
        // Luau's ActionDone names the hook and then gives its error message.
        error
            .as_str()
            .or_else(|| error.get(1)?.as_str())
            .map(str::to_owned)
    }

    pub fn catalog(catalog: Catalog) -> Self {
        Self::Catalog(Box::new(catalog))
    }
}

impl HostUpdate {
    /// This update as phones are sent it: without what plugins that only
    /// the computer may reach keep (`Declaration::computer_only`), such as
    /// a sign-in or the pairing code, in the catalog, in runs, in the
    /// interface's state or in their views. One that is only such a
    /// plugin's, such as its reply or its record, is not sent at all.
    pub fn for_phones(mut self) -> Option<Self> {
        let kept = |plugin: &str| !computer_only(plugin);
        match &mut self {
            Self::Setup(
                SetupUpdate::Clone(_) | SetupUpdate::LocalRepoAdded { .. },
            ) => return None,
            Self::Setup(SetupUpdate::Repos(repos)) => {
                for repo in repos {
                    repo.conceal_remote();
                }
            }
            Self::Catalog(catalog) => catalog.strip_for_phones(),
            Self::Snapshot(synced) => synced.strip_for_phones(),
            Self::History(runs) => {
                runs.iter_mut().for_each(RunView::strip_for_phones);
            }
            Self::Run(run) => run.strip_for_phones(),
            Self::Repo { project, repo: _ } => {
                project.plugins.retain(|plugin, _| kept(plugin));
            }
            Self::UiState(state) => strip_ui_state(state),
            Self::ClassADelta(delta) => delta.strip_for_phones(computer_only),
            Self::Views { answers } => {
                for (key, built) in answers.iter_mut() {
                    crate::class_b::strip_built_in_place(key, built);
                }
            }
            Self::PluginRecord { plugin, .. }
            | Self::PluginFold { plugin, .. }
            | Self::PluginFolded { plugin, .. }
            | Self::PluginReply { plugin, .. }
            | Self::PluginActionFinished { plugin, .. }
            | Self::Called { plugin, .. }
            | Self::PluginFetched { plugin, .. }
            | Self::Ui(heiko_ui_plugin::UiEvent { plugin, .. })
                if !kept(plugin) =>
            {
                return None;
            }
            Self::Called { requests, .. } => {
                // Computer-local filesystem paths never cross to a phone.
                requests.retain(|request| {
                    !matches!(
                        request,
                        heiko_ui_plugin::Request::Reveal(_)
                            | heiko_ui_plugin::Request::Open(_)
                    )
                });
            }
            Self::Event(
                RunEvent::PluginReport { plugin, .. }
                | RunEvent::PluginError { plugin, .. },
            ) if !kept(plugin) => return None,
            _ => {}
        }
        Some(self)
    }
}

/// Forgets the UI state of plugins only the computer may reach.
pub(crate) fn strip_ui_state(state: &mut heiko_ui_plugin::UiState) {
    let plugins = crate::plugins::registry()
        .plugins()
        .map(|plugin| plugin.name().to_owned())
        .filter(|plugin| computer_only(plugin));
    for plugin in plugins {
        let keys: Vec<String> = state.of(&plugin).keys().cloned().collect();
        for key in keys {
            state.apply(&heiko_ui_plugin::UiEvent {
                plugin: plugin.clone(),
                key,
                value: None,
            });
        }
    }
}

impl crate::workspace::Synced {
    /// Takes away what plugins only the computer may reach keep: what
    /// phones are sent of a snapshot ([`HostUpdate::for_phones`]).
    pub fn strip_for_phones(&mut self) {
        self.catalog.strip_for_phones();
        self.runs.iter_mut().for_each(RunView::strip_for_phones);
        strip_ui_state(&mut self.ui_state);
        self.crdt.strip_for_phones(computer_only);
    }
}

impl RunView {
    /// Takes away the state plugins only the computer may reach keep in
    /// the run ([`HostUpdate::for_phones`]).
    pub fn strip_for_phones(&mut self) {
        self.plugin_states
            .retain(|plugin, _| !computer_only(plugin));
        self.strip_pending_rewrites(computer_only);
    }
}

/// Whether only the computer may reach `plugin` (`Declaration::computer_only`).
pub fn computer_only(plugin: &str) -> bool {
    crate::plugins::registry()
        .get(plugin)
        .is_some_and(|erased| erased.declaration().reach.computer_only)
}

impl Catalog {
    /// Takes away what plugins only the computer may reach keep: what
    /// phones are sent of the catalog ([`HostUpdate::for_phones`]).
    pub fn strip_for_phones(&mut self) {
        let kept = |plugin: &String, _: &mut _| !computer_only(plugin);
        self.plugin_data.retain(kept);
        self.plugin_settings.retain(kept);
        for settings in self.project_plugin_settings.values_mut() {
            settings.retain(kept);
        }
        for project in &mut self.projects {
            use heiko_ui_client::graph::shared::{KEY, Published};

            project.plugins.retain(kept);
            if let Some(shared) = project.plugins.get(KEY)
                && (project.hidden
                    || shared
                        .json()
                        .as_str()
                        .and_then(|encoded| Published::decode(encoded).ok())
                        .is_none_or(|graph| {
                            graph.access().project != project.id.as_str()
                                || computer_only(
                                    graph.access().pin.provider.as_str(),
                                )
                        }))
            {
                project.plugins.remove(KEY);
            }
        }
        self.jobs.retain(|job| !computer_only(&job.plugin));
    }

    /// The catalog as phones are sent it.
    pub fn for_phones(mut self) -> Self {
        self.strip_for_phones();
        self
    }
}

/// Which event it is, in words: the name its time is measured under.
pub fn event_kind(event: &RunEvent) -> &'static str {
    match event {
        RunEvent::RunStart { .. } => "event: run start",
        RunEvent::TurnStart { .. } => "event: turn start",
        RunEvent::TextDelta { .. } => "event: text delta",
        RunEvent::ThinkingDelta { .. } => "event: thinking delta",
        RunEvent::ToolCallDelta { .. } => "event: tool call delta",
        RunEvent::ToolStart { .. } => "event: tool start",
        RunEvent::ToolUpdate { .. } => "event: tool update",
        RunEvent::ToolEnd { .. } => "event: tool end",
        RunEvent::TurnEnd { .. } => "event: turn end",
        RunEvent::ContextRewritten { .. } => "event: context rewritten",
        RunEvent::Retry { .. } => "event: retry",
        RunEvent::Steered { .. } => "event: steered",
        RunEvent::Continued { .. } => "event: continued",
        RunEvent::PluginReport { .. } => "event: plugin report",
        RunEvent::PluginCharged { .. } => "event: plugin charged",
        RunEvent::PluginError { .. } => "event: plugin error",
        RunEvent::RunEnd { .. } => "event: run end",
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::{
        PluginValue,
        Request,
        UiEvent,
        UiState,
        wire::{AtKey, Built, Contributed, Layout, View, ViewKey},
    };
    use serde_json::json;

    use super::*;
    use crate::{view::RunView, workspace::Synced};

    /// How many kinds of update [`carrying`] makes.
    const KINDS: u8 = 26;

    /// The plugins only the computer may reach, and one a phone may.
    fn plugins() -> (Vec<String>, String) {
        crate::plugins::test_fixtures::install();
        let names = || {
            crate::plugins::registry()
                .plugins()
                .map(|plugin| plugin.name().to_owned())
        };
        let only: Vec<String> = names().filter(|n| computer_only(n)).collect();
        let open = names().find(|n| !computer_only(n)).expect("a plugin");
        (only, open)
    }

    fn view(plugin: &str) -> ViewKey {
        ViewKey {
            view: View::Page {
                plugin: plugin.into(),
                page: "any".into(),
                params: Default::default(),
            },
            layout: Layout::default(),
        }
    }

    fn point() -> ViewKey {
        ViewKey {
            view: View::Point {
                point: heiko_ui_plugin::points::MODELS.name.into(),
                at: AtKey::App,
            },
            layout: Layout::default(),
        }
    }

    /// An update of kind `kind` that holds `secret` as `plugin`'s: each
    /// place a plugin's data rides to an interface in.
    fn carrying(kind: u8, plugin: &str, secret: &str) -> HostUpdate {
        let run = RunId("run".into());
        let plugin = plugin.to_owned();
        let body = json!({ "sign_in": secret });
        let value = || PluginValue::from_json(body.clone());
        let event = UiEvent {
            plugin: plugin.clone(),
            key: "draft".into(),
            value: Some(json!(secret)),
        };
        let mut synced = Synced::default();
        match kind {
            0 => {
                let mut catalog = Catalog::default();
                catalog.plugin_data.insert(plugin, value());
                HostUpdate::catalog(catalog)
            }
            1 => {
                synced.catalog.plugin_data.insert(plugin, value());
                HostUpdate::Snapshot(Box::new(synced))
            }
            2 => {
                let mut view = RunView::new(run, "t", "a", "m");
                view.plugin_states.insert(plugin, value());
                synced.runs.push(view);
                HostUpdate::Snapshot(Box::new(synced))
            }
            3 => {
                synced.ui_state.apply(&event);
                HostUpdate::Snapshot(Box::new(synced))
            }
            4 => HostUpdate::Views {
                answers: vec![(
                    view(&plugin),
                    Built::Title {
                        title: secret.into(),
                    },
                )],
            },
            5 => HostUpdate::Views {
                answers: vec![(
                    point(),
                    Built::Outs {
                        outs: vec![Contributed {
                            plugin,
                            out: heiko_ui_plugin::wire::WireOut::Text(
                                secret.into(),
                            ),
                        }],
                    },
                )],
            },
            6 => HostUpdate::PluginRecord { run, plugin, body },
            7 => HostUpdate::PluginFold { run, plugin, body },
            8 => HostUpdate::PluginFolded {
                run,
                plugin,
                state: Some(value()),
                effects: Vec::new(),
            },
            9 => HostUpdate::PluginReply {
                plugin,
                reply: body,
                asker: None,
                setup_scope: None,
            },
            10 => HostUpdate::Called {
                id: 1,
                plugin,
                requests: vec![Request::Act(body)],
            },
            11 => HostUpdate::PluginFetched {
                plugin,
                key: "picture".into(),
                reply: body,
            },
            12 => HostUpdate::Ui(event),
            13 => {
                let mut state = UiState::default();
                state.apply(&event);
                HostUpdate::UiState(state)
            }
            14 => HostUpdate::Event(RunEvent::PluginReport {
                run,
                plugin: plugin.into(),
                body,
            }),
            15 => HostUpdate::Event(RunEvent::PluginError {
                run,
                plugin: plugin.into(),
                message: secret.into(),
            }),
            16 | 17 => {
                let mut view = RunView::new(run, "t", "a", "m");
                view.plugin_states.insert(plugin, value());
                if kind == 16 {
                    HostUpdate::Run(Box::new(view))
                } else {
                    HostUpdate::History(vec![view])
                }
            }
            18 => {
                let mut view = RunView::new(run, "t", "a", "m");
                view.plugin_states.insert(plugin, value());
                HostUpdate::Run(Box::new(view))
            }
            19 | 20 => {
                let mut project = Project::default();
                project.plugins.insert(plugin, value());
                HostUpdate::Repo {
                    project,
                    repo: Box::new(Repo::default()),
                }
            }
            21 => {
                let mut catalog = Catalog::default();
                catalog.jobs.push(heiko_ui_plugin::JobInfo {
                    plugin,
                    name: "job".into(),
                    label: secret.into(),
                    fraction: 0.5,
                    line: secret.into(),
                    page: None,
                    stopping: false,
                });
                HostUpdate::catalog(catalog)
            }
            22 => {
                let mut catalog = Catalog::default();
                catalog.plugin_settings.insert(plugin.clone(), value());
                catalog
                    .project_plugin_settings
                    .entry("r".into())
                    .or_default()
                    .insert(plugin, value());
                HostUpdate::catalog(catalog)
            }
            23 => {
                let mut catalog = Catalog::default();
                let mut project = Project::default();
                project.plugins.insert(plugin, value());
                catalog.projects.push(project);
                HostUpdate::catalog(catalog)
            }
            24 => HostUpdate::PluginFolded {
                run,
                plugin,
                state: Some(value()),
                effects: vec![crate::view::FoldEffect::Transcript {
                    key: secret.into(),
                    by: None,
                }],
            },
            _ => HostUpdate::Views {
                answers: vec![(
                    ViewKey {
                        view: View::Commands { project: None },
                        layout: Layout::default(),
                    },
                    Built::Commands {
                        commands: vec![(
                            plugin,
                            heiko_ui_plugin::registry::CommandInfo {
                                name: secret.into(),
                                hint: secret.into(),
                                args: String::new(),
                                icon: heiko_ui_data::assets::Icon::Plug,
                                popover: false,
                            },
                        )],
                    },
                )],
            },
        }
    }

    /// What a phone is sent of `update`, as lossy UTF-8 over its binary CBOR
    /// wire bytes (CBOR text strings appear verbatim in the byte stream).
    fn sent(update: HostUpdate) -> String {
        let bytes =
            heiko_crdt::canonical::encode(&update.for_phones()).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// A snapshot's runs carry no state of a computer-only plugin: the
    /// property found its sign-in in a run's plugin states.
    #[test]
    fn a_snapshot_s_runs_carry_no_computer_only_state() {
        crate::plugins::test_fixtures::install();
        let plugin = crate::plugins::test_fixtures::FAKE_COMPUTER_ONLY;
        let update = carrying(2, plugin, "secret-0");
        assert!(computer_only(plugin));
        assert!(!sent(update).contains("secret-0"));
    }

    /// Computer-local filesystem requests (`Reveal`, `Open`) never cross
    /// inside `HostUpdate::Called` to a phone.
    #[test]
    fn local_file_requests_are_stripped_from_called_for_phones() {
        let (_, open) = plugins();
        let update = HostUpdate::Called {
            id: 7,
            plugin: open,
            requests: vec![
                Request::Reveal("/secret/local/path".into()),
                Request::Open("/secret/local/file".into()),
                Request::Note("kept".into()),
            ],
        };
        let wire = sent(update);
        assert!(!wire.contains("/secret/local/path"), "{wire}");
        assert!(!wire.contains("/secret/local/file"), "{wire}");
        assert!(wire.contains("kept"), "{wire}");
    }

    /// Nothing a plugin that only the computer may reach holds reaches a
    /// phone, in any update it rides in; the same update for a plugin a
    /// phone may reach reaches it whole.
    #[hegel::test(test_cases = 300)]
    fn nothing_a_computer_only_plugin_holds_reaches_a_phone(tc: TestCase) {
        let (only, open) = plugins();
        let plugin = tc.draw(gs::sampled_from(only));
        let kind = tc.draw(gs::integers::<u8>().max_value(KINDS - 1));
        let secret = format!("secret-{}", tc.draw(gs::integers::<u32>()));
        let leaked = sent(carrying(kind, &plugin, &secret));
        assert!(!leaked.contains(&secret), "{plugin}, kind {kind}: {leaked}");
        let kept = sent(carrying(kind, &open, &secret));
        assert!(kept.contains(&secret), "{open}, kind {kind}: {kept}");
    }

    #[test]
    fn project_workspace_updates_pass_for_phones_and_round_trip_cbor_and_json()
    {
        use heiko_ui_data::diff::{
            ChangeKind,
            DiffKind,
            FileDiff,
            Hunk,
            HunkLine,
        };
        use heiko_ui_plugin::ProjectId;

        use crate::project_workspace::{
            ProjectWorkspaceCombinedFile,
            ProjectWorkspaceConflict,
            ProjectWorkspaceDirtyFile,
            ProjectWorkspaceRun,
            ProjectWorkspaceSnapshot,
            QueuedWorkspaceRoute,
            WorkspaceOriginSync,
            WorkspaceRunStatus,
        };

        let diff = FileDiff {
            path: "src/lib.rs".into(),
            kind: ChangeKind::Modified,
            hunks: vec![Hunk {
                header: "@@ -1,1 +1,2 @@".into(),
                lines: vec![
                    HunkLine {
                        kind: DiffKind::Context,
                        old: Some(1),
                        new: Some(1),
                        text: "fn main() {}".into(),
                    },
                    HunkLine {
                        kind: DiffKind::Added,
                        old: None,
                        new: Some(2),
                        text: "// workspace".into(),
                    },
                ],
            }],
            added: 1,
            removed: 0,
            binary: false,
            old_mode: None,
            new_mode: None,
            truncated: false,
        };
        let snapshot = ProjectWorkspaceSnapshot {
            project: ProjectId("proj-1".into()),
            revision: 7,
            repo_names: vec!["api".into(), "web".into()],
            runs: vec![ProjectWorkspaceRun {
                run: RunId("run-1".into()),
                title: "Auth middleware".into(),
                status: WorkspaceRunStatus::InProgress,
                running: true,
                excluded: false,
                touched_repos: vec!["api".into()],
                conflicted: false,
            }],
            conflicts: vec![ProjectWorkspaceConflict {
                repo: "api".into(),
                path: "src/lib.rs".into(),
                colliding_runs: vec![RunId("run-1".into())],
                resolution_state: Default::default(),
                diff: Some(diff.clone()),
            }],
            dirty_files: vec![ProjectWorkspaceDirtyFile {
                repo: "web".into(),
                path: "src/app.tsx".into(),
                kind: ChangeKind::Added,
                added: 4,
                removed: 0,
                diff: None,
            }],
            dirty_added: 4,
            dirty_removed: 0,
            user_commits_above_megamerge: 1,
            combined_files: vec![ProjectWorkspaceCombinedFile {
                repo: "api".into(),
                path: "src/lib.rs".into(),
                kind: ChangeKind::Modified,
                added: 1,
                removed: 0,
                touched_by: vec![RunId("run-1".into())],
            }],
            repo_revisions: [(
                "api".to_owned(),
                ("trunk-1".to_owned(), "m-1".to_owned()),
            )]
            .into_iter()
            .collect(),
            repo_edit_identities: [(
                "api".to_owned(),
                crate::project_workspace::WorkspaceRepoEditIdentity {
                    megamerge_commit_id: "m-1".into(),
                    wc_commit_id: "wc-1".into(),
                    user_commits_above_megamerge: 1,
                },
            )]
            .into_iter()
            .collect(),
            omitted_large_files: Vec::new(),
            repo_errors: Vec::new(),
            queued_route: Some(QueuedWorkspaceRoute {
                target_run: RunId("run-1".into()),
                commit_title: "fix: edge case".into(),
                file_count: 1,
            }),
            dependency_block: None,
            origin_sync: WorkspaceOriginSync {
                up_to_date: false,
                behind_commits: 2,
                un_rebased_runs: vec![RunId("run-1".into())],
                main_conflicted_runs: Vec::new(),
                fetch_errors: Vec::new(),
            },
            resolving_with_agent: false,
            last_notice: Some("Queued while run finishes.".into()),
        };

        let updates = [
            HostUpdate::ProjectWorkspace(Box::new(snapshot.clone())),
            HostUpdate::ProjectWorkspaceFileDiff {
                project: ProjectId("proj-1".into()),
                repo: "api".into(),
                path: "src/lib.rs".into(),
                diff_key: ("trunk-1".into(), "m-1".into()),
                diff: Some(diff),
                error: None,
            },
            HostUpdate::ProjectWorkspaceFileDiff {
                project: ProjectId("proj-1".into()),
                repo: "api".into(),
                path: "src/lib.rs".into(),
                diff_key: ("trunk-1".into(), "m-1".into()),
                diff: None,
                error: Some("repository temporarily locked".into()),
            },
        ];
        for update in updates {
            let phone = update.clone().for_phones().expect("sent to phones");
            assert_eq!(phone, update);

            let cbor = heiko_crdt::canonical::encode(&phone).unwrap();
            let from_cbor: HostUpdate =
                heiko_crdt::canonical::decode(&cbor).unwrap();
            assert_eq!(from_cbor, update);

            let json = serde_json::to_string(&phone).unwrap();
            let from_json: HostUpdate = serde_json::from_str(&json).unwrap();
            assert_eq!(from_json, update);
        }

        let mut synced = Synced::default();
        synced
            .project_workspaces
            .insert(ProjectId("proj-1".into()), snapshot);
        let snap_up = HostUpdate::Snapshot(Box::new(synced));
        let phone_snap = snap_up.clone().for_phones().expect("snapshot sent");
        let wire = heiko_crdt::canonical::encode(&phone_snap).unwrap();
        let back: HostUpdate = heiko_crdt::canonical::decode(&wire).unwrap();
        assert_eq!(back, snap_up);
    }
}
