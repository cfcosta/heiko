//! Toolkit-free workspace state, events, CRDT replica reducer,
//! and [`headless::HeadlessWorkspace`].

use heiko_agent::{event::RunEvent, tool::RunId};
use heiko_crdt::dot::Hlc;

use crate::{
    class_a::ClassAState,
    models::ModelChoice,
    pairing::PairRequest,
    view::RunView,
};

pub mod headless;
pub mod issue_form;
pub mod replica;
pub mod synced;

pub use replica::{RemoteApplied, ReplicaOutcome};
pub use synced::{AppliedUpdate, ReplicaRole, Synced};

/// Whether `event` is a pure streaming token delta (`TextDelta`,
/// `ThinkingDelta`, or `ToolCallDelta`) that does not alter run lifecycle,
/// composer placeholder, reply counts, or remote plugin views.
pub fn is_streaming_delta(event: &RunEvent) -> bool {
    matches!(
        event,
        RunEvent::TextDelta { .. }
            | RunEvent::ThinkingDelta { .. }
            | RunEvent::ToolCallDelta { .. }
    )
}

/// How many replies `run` has: its texts from the model.
pub fn replies(run: &RunView) -> usize {
    run.items
        .iter()
        .filter(|item| matches!(item, crate::view::Item::Text(_)))
        .count()
}

/// Causal Class A metadata carried directly on a Class A [`WorkspaceEvent`].
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ClassAEdit {
    #[n(0)]
    pub stamp: Hlc,
    #[n(1)]
    // Screen test event summaries only expose the stamp. CBOR carries both.
    #[serde(skip_serializing)]
    pub delta: Box<ClassAState>,
}

impl ClassAEdit {
    pub fn new(stamp: Hlc, delta: ClassAState) -> Self {
        Self {
            stamp,
            delta: Box::new(delta),
        }
    }
}

/// Actions accepted by the host on either desktop or phone.
/// Only commands in this enum can enter the phone outbox.
#[derive(
    Debug,
    Clone,
    PartialEq,
    serde::Serialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum HostCommand {
    /// A plugin's UI state changed here: the host keeps it, and every
    /// interface shows it (ADR 0045).
    #[n(0)]
    Ui {
        #[n(0)]
        event: heiko_ui_plugin::UiEvent,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(1)]
        class_a: Option<ClassAEdit>,
    },
    /// Start a run under its chosen owner with an optional checkout
    /// (ADR 0076).
    #[n(1)]
    NewRun {
        #[n(0)]
        prompt: String,
        #[n(1)]
        model: ModelChoice,
        #[n(2)]
        owner: heiko_ui_plugin::OwnerId,
        /// Images that go with the prompt.
        #[n(3)]
        images: Vec<heiko_ai::message::ImageContent>,
        /// The id of the issue the run works on (ADR 0075); none starts
        /// it on none.
        #[n(4)]
        issue: Option<String>,
        /// The asking interface's launch ([`crate::launch::Launch`]),
        /// which the host echoes on the run it starts
        /// ([`crate::update::HostUpdate::Launched`]). The same request
        /// sent again starts no second run.
        #[n(5)]
        request: crate::RequestId,
        #[n(6)]
        checkout: Option<heiko_ui_plugin::RepoId>,
    },
    /// Refresh or unlist one repository by its stable ID.
    #[n(2)]
    Repository {
        #[n(0)]
        scope: RepoOperation,
    },
    /// A plugin's UI asks its host half to carry out `action`.
    #[n(3)]
    PluginAct {
        #[n(0)]
        plugin: String,
        #[cbor(n(1), with = "heiko_cbor_json")]
        action: serde_json::Value,
        /// The native setup contribution that may receive this action's reply.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(2)]
        setup_scope: Option<String>,
        /// An interface waiting for the action to finish, even without a reply.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(3)]
        request: Option<heiko_ui_client::operation::OperationId>,
    },
    /// A tree's image asks its plugin's host half for the picture `key`
    /// with `action` (ADR 0045).
    #[n(4)]
    PluginFetch {
        #[n(0)]
        plugin: String,
        #[n(1)]
        key: String,
        #[cbor(n(2), with = "heiko_cbor_json")]
        query: serde_json::Value,
    },
    #[n(5)]
    PluginSettings {
        #[n(0)]
        plugin: String,
        #[n(1)]
        edit: heiko_ui_plugin::SettingsEdit,
    },
    #[n(6)]
    CloseRun {
        #[n(0)]
        run: RunId,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(1)]
        class_a: Option<ClassAEdit>,
    },
    /// The person's message to a run. The host decides what it does,
    /// as the run is when it arrives: a run that is going reads it
    /// before its next turn (`Run::steer`); a finished one goes on with
    /// it, on `model`.
    #[n(7)]
    Say {
        #[n(0)]
        run: RunId,
        #[n(1)]
        text: String,
        /// Correlates delivery with the interface that sent this message.
        #[n(2)]
        request: crate::RequestId,
        #[n(3)]
        model: ModelChoice,
        /// Images that go with the text.
        #[n(4)]
        images: Vec<heiko_ai::message::ImageContent>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(5)]
        class_a: Option<ClassAEdit>,
    },
    /// The bytes of an image the person sent `run`, which an interface
    /// draws. The host answers with [`crate::update::HostUpdate::Picture`].
    #[n(8)]
    Picture {
        #[n(0)]
        run: RunId,
        #[n(1)]
        picture: crate::view::Picture,
    },
    #[n(9)]
    Cancel {
        #[n(0)]
        run: RunId,
    },
    /// Save the composer choice for new work.
    #[n(10)]
    SetDefaultModel {
        #[n(0)]
        choice: ModelChoice,
        /// If selected from the live Models page, require this provider at dispatch.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(1)]
        catalog_provider: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(2)]
        class_a: Option<ClassAEdit>,
    },
    /// Leave the model out of the picker, or show it again.
    #[n(11)]
    HideModel {
        #[n(0)]
        id: String,
        #[n(1)]
        hidden: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[n(2)]
        class_a: Option<ClassAEdit>,
    },
    /// Run a query against the store.
    #[n(12)]
    Query {
        #[n(0)]
        sql: String,
    },
    /// Go on with a run heiko closing cut off, in its workspace, with
    /// heiko's message saying so. The host answers with a
    /// [`crate::update::HostUpdate::Resumed`] on success.
    #[n(13)]
    ResumeCutOff {
        #[n(0)]
        run: RunId,
    },
    /// Fetch the forge's repository list again during setup.
    #[n(14)]
    RefreshRepos,
    /// Acquire one repository through the configured forge.
    #[n(15)]
    CloneRepo {
        #[n(0)]
        name: heiko_ui_plugin::forge::RepositoryName,
        #[n(1)]
        request: crate::RequestId,
    },
    /// Review the committed change in this checkout.
    #[n(16)]
    PrepareReview {
        #[n(0)]
        run: RunId,
    },
    /// Publish or reconcile the specific proposal the user approved.
    #[n(17)]
    Publish {
        #[n(0)]
        run: RunId,
        #[n(1)]
        request: crate::pull_request::Publish,
    },
    #[n(18)]
    MergePullRequest {
        #[n(0)]
        run: RunId,
        #[n(1)]
        target: crate::pull_request::MergeTarget,
    },
    /// Manually sync the live model catalogs across all signed-in providers,
    /// replacing cached catalogs on success and keeping the last cache offline.
    #[n(19)]
    RefreshModels,
    /// Set the app-level model for background tasks and `uses.infer` plugins.
    #[n(20)]
    SetAppModel {
        #[n(0)]
        choice: crate::models::AppModel,
    },
    /// Set a per-plugin model override for a plugin that uses inference.
    #[n(21)]
    SetPluginModel {
        #[n(0)]
        plugin: String,
        #[n(1)]
        choice: crate::models::PluginModelChoice,
    },
    /// A versioned, explicit setting from a trusted interface.
    #[n(22)]
    AgentRepository(#[n(0)] heiko_ui_plugin::agents::work::RepositoryGrant),
}

/// The device routes local inputs itself. Only shared commands can
/// cross a connection. Reconciliation originates in the mirror.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum WorkspaceEvent {
    /// Pair this phone with the heiko on a computer, or reach it again.
    /// Handled on the phone, never sent up.
    #[serde(skip)]
    Pair(PairRequest),
    /// Native editor only. Observers can see which key changed.
    EditKey {
        change: heiko_ui_plugin::credentials::Edit,
        request: heiko_ui_client::operation::OperationId,
    },
    /// Adds a Git or Jujutsu folder selected on the host computer.
    AddLocalRepo {
        request: crate::RequestId,
        folder: std::path::PathBuf,
    },
    SyncClassA(Box<ClassAState>),
    #[serde(untagged)]
    Command(HostCommand),
}

impl HostCommand {
    pub fn edit_mut(&mut self) -> Option<&mut ClassAEdit> {
        match self {
            Self::Ui { class_a, .. }
            | Self::CloseRun { class_a, .. }
            | Self::Say { class_a, .. }
            | Self::SetDefaultModel { class_a, .. }
            | Self::HideModel { class_a, .. } => class_a.as_mut(),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupGoal {
    Onboarding,
    AddRepositories,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
pub enum RepoAction {
    #[n(0)]
    Update,
    #[n(1)]
    Remove,
}

/// An operation on a repository selected in the catalog.
/// Its request ID lets a window correlate one completion with one attempt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RepoOperation {
    #[n(0)]
    pub repository: heiko_ui_plugin::RepoId,
    #[n(1)]
    pub action: RepoAction,
    #[cbor(n(2), with = "heiko_crdt::canonical::cbor::uuid")]
    pub request: uuid::Uuid,
    #[n(3)]
    pub registration: heiko_ui_plugin::agents::work::RepositoryRegistration,
}
