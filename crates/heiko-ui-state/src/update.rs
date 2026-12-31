//! What a host tells an interface, as one enum (decision 0013).
//!
//! A desktop host applies each [`HostUpdate`] to its own
//! [`Workspace`](crate::Workspace) with
//! [`Workspace::apply`](crate::Workspace::apply); a phone gets the same
//! updates over the wire and applies them the same way, so both
//! interfaces take one path.

use heiko_agent::{event::RunEvent, tool::RunId};
use serde::{Deserialize, Serialize};

use crate::{
    catalog::{Catalog, Repo},
    pull_request::ChangeReview,
    setup::SetupUpdate,
    view::RunView,
};

/// A resumed session whose first input has been stored.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Resumption {
    #[n(0)]
    pub run: RunId,
    #[n(1)]
    pub plan: heiko_ui_plugin::SessionPlan,
    #[n(2)]
    pub input: Input,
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
pub struct Input {
    #[n(0)]
    pub source: heiko_ai::message::InputSource,
    #[n(1)]
    pub prompt: String,
    #[n(2)]
    pub pictures: Vec<crate::view::Picture>,
}

impl From<&heiko_agent::agent::Prompt> for Input {
    fn from(prompt: &heiko_agent::agent::Prompt) -> Self {
        Self {
            source: prompt.source().clone(),
            prompt: prompt.text.clone(),
            pictures: prompt
                .images
                .iter()
                .map(crate::view::Picture::of)
                .collect(),
        }
    }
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
    /// A run the host started or resumed without a launch request.
    #[n(3)]
    Run(#[n(0)] Box<RunView>),
    #[n(4)]
    Catalog(#[n(0)] Box<Catalog>),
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
    /// The full review, including the outcome of a completed change.
    #[n(9)]
    Review {
        #[n(0)]
        run: RunId,
        #[n(1)]
        review: Box<ChangeReview>,
    },
    /// Shipping `run` failed after it was asked for, leaving its pull
    /// request as it was (ADR 0082).
    #[n(12)]
    ShipFailed {
        #[n(0)]
        run: RunId,
        #[n(1)]
        error: String,
    },
    /// The session's current local revision.
    #[n(13)]
    Revision {
        #[n(0)]
        run: RunId,
        #[n(1)]
        revision: Option<String>,
    },
    /// What the session changed, or why the host cannot say
    /// (`HostCommand::Change`).
    #[n(53)]
    Change {
        #[n(0)]
        run: RunId,
        #[n(1)]
        change: Result<Option<Box<heiko_ui_plugin::vcs::RunChange>>, String>,
    },
    /// The work a call left running ended. A live session can receive
    /// a steering message about the result.
    #[n(23)]
    CallEnded {
        #[n(0)]
        run: RunId,
        #[n(1)]
        ended: heiko_ui_plugin::LaterEnd,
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
        request: crate::RequestId,
    },
    /// A tracked message was resumed, forwarded, or rejected.
    #[n(26)]
    SayFinished {
        #[n(0)]
        run: RunId,
        #[n(1)]
        request: crate::RequestId,
        #[n(2)]
        error: Option<String>,
    },
    #[n(27)]
    Resumed(#[n(0)] Box<Resumption>),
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
    /// (`HostCommand::Picture`): its raw image bytes (encoded as a native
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
    /// Acknowledges the requesting interface exactly once. Snapshots
    /// and later updates to this run never repeat the launch.
    #[n(52)]
    Launched {
        #[n(0)]
        request: crate::RequestId,
        #[n(1)]
        view: Box<RunView>,
    },
    /// The host could not start the run for `request`.
    #[n(31)]
    LaunchFailed {
        #[n(0)]
        request: crate::RequestId,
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
        #[cbor(n(2), with = "heiko_cbor_json")]
        body: serde_json::Value,
    },
    /// The folded state and structural [`crate::view::FoldEffect`]s the
    /// computer produced when folding a plugin's report/record/restate into
    /// `run`. Applied by phones so live transcript items, card
    /// marks/anchors/cuts/drops, and their indices stay identical to the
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
        #[cbor(n(1), with = "heiko_cbor_json")]
        reply: serde_json::Value,
        #[n(2)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request: Option<heiko_ui_client::operation::OperationId>,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        setup_scope: Option<String>,
    },
    /// The result of a plugin action for an interface waiting for completion.
    #[n(36)]
    PluginActionFinished(
        #[n(0)] heiko_ui_plugin::client_surface::PluginActionFinished,
    ),
    /// The picture `key` a plugin's host half answered a tree's image
    /// with (ADR 0045).
    #[n(39)]
    PluginFetched {
        #[n(0)]
        plugin: String,
        #[n(1)]
        key: String,
        #[n(2)]
        reply: Result<Box<heiko_ui_plugin::tree::Node>, String>,
    },
    /// One checkout has been registered or made visible again.
    #[n(41)]
    Repo(#[n(0)] Box<Repo>),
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
    /// Periodic 32-byte four-domain BLAKE3 root commitment for drift detection,
    /// tagged with the host's monotonic Class B snapshot `generation`.
    #[n(51)]
    RootHeartbeat {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        root: heiko_crdt::merkle::RootDigest,
    },
}

impl HostUpdate {
    /// Attach correlation only to the message that answers a launch.
    pub fn started(view: RunView, request: crate::RequestId) -> Self {
        Self::Launched {
            request,
            view: Box::new(view),
        }
    }

    /// Which update it is, in words: the name its time is measured under
    /// (`heiko-perf`). A run's event says which event.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Event(event) => event_kind(event),
            Self::Reasoned { .. } => "reasoned",
            Self::History(..) => "history",
            Self::Run(..) => "run",
            Self::Launched { .. } => "launched",
            Self::Catalog(..) => "catalog",
            Self::Alert { .. } => "alert",
            Self::Stopped(..) => "stopped",
            Self::QueryResult(..) => "query result",
            Self::Review { .. } => "review",
            Self::ShipFailed { .. } => "ship failed",
            Self::Revision { .. } => "revision",
            Self::Change { .. } => "change",
            Self::CallEnded { .. } => "call ended",
            Self::Steered { .. } => "steered",
            Self::SayFinished { .. } => "message delivery finished",
            Self::Resumed(_) => "resumed",
            Self::Pictures { .. } => "pictures",
            Self::Picture { .. } => "picture",
            Self::LaunchFailed { .. } => "launch failed",
            Self::PluginRecord { .. } => "plugin record",
            Self::PluginFolded { .. } => "plugin folded",
            Self::PluginReply { .. } => "plugin reply",
            Self::PluginActionFinished(_) => "plugin action finished",
            Self::PluginFetched { .. } => "plugin fetched",
            Self::Repo(_) => "repo",
            Self::RepositoryFinished { .. } => "repository operation finished",
            Self::Setup(..) => "setup",
            Self::Snapshot(..) => "snapshot",
            Self::Ui(..) => "ui",
            Self::UiState(..) => "ui state",
            Self::ClassADelta(..) => "class a delta",
            Self::MerkleReply { .. } => "merkle reply",
            Self::MerklePut { .. } => "merkle put",
            Self::RootHeartbeat { .. } => "root heartbeat",
        }
    }

    pub fn alert(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Alert {
            title: title.into(),
            message: message.into(),
        }
    }

    /// An application-level failure encoded in a plugin's successful RPC reply.
    pub fn plugin_action_finished(
        plugin: String,
        request: heiko_ui_client::operation::OperationId,
        error: Option<String>,
    ) -> Self {
        Self::PluginActionFinished(
            heiko_ui_plugin::client_surface::PluginActionFinished {
                plugin,
                request,
                error,
            },
        )
    }

    pub fn plugin_action_error(reply: &serde_json::Value) -> Option<String> {
        reply.get("error")?.as_str().map(str::to_owned)
    }

    pub fn catalog(catalog: Catalog) -> Self {
        Self::Catalog(Box::new(catalog))
    }
}

impl HostUpdate {
    /// This update as phones are sent it: without what plugins that only
    /// the computer may reach keep (`Declaration::computer_only`), such as
    /// a sign-in or the pairing code, in the catalog, in runs, in the
    /// interface's state or in settings. One that is only such a
    /// plugin's, such as its reply or its record, is not sent at all.
    pub fn for_phones(mut self) -> Option<Self> {
        let kept = |plugin: &str| !computer_only(plugin);
        match &mut self {
            Self::Setup(SetupUpdate::LocalRepoAdded { .. }) => return None,
            Self::Catalog(catalog) => catalog.strip_for_phones(),
            Self::Snapshot(synced) => synced.strip_for_phones(),
            Self::History(runs) => {
                runs.iter_mut().for_each(RunView::strip_for_phones);
            }
            Self::Run(run) | Self::Launched { view: run, .. } => {
                run.strip_for_phones()
            }
            Self::UiState(state) => strip_ui_state(state),
            Self::ClassADelta(delta) => delta.strip_for_phones(computer_only),
            Self::PluginRecord { plugin, .. }
            | Self::PluginFolded { plugin, .. }
            | Self::PluginReply { plugin, .. }
            | Self::PluginActionFinished(
                heiko_ui_plugin::client_surface::PluginActionFinished {
                    plugin,
                    ..
                },
            )
            | Self::PluginFetched { plugin, .. }
            | Self::Ui(heiko_ui_plugin::UiEvent { plugin, .. })
                if !kept(plugin) =>
            {
                return None;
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
        self.settings.retain(|plugin| !computer_only(plugin));
        for (_, owner) in self.owners_mut() {
            if computer_only(heiko_ui_plugin::luau::catalog::MANAGER) {
                owner.data = Default::default();
            } else if owner.data.0.keys().any(|name| computer_only(name)) {
                std::sync::Arc::make_mut(&mut owner.data)
                    .0
                    .retain(|name, _| !computer_only(name));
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
    use heiko_ui_plugin::{PluginValue, UiEvent, UiState};
    use serde_json::json;

    use super::*;
    use crate::{view::RunView, workspace::Synced};

    /// How many kinds of update [`carrying`] makes.
    const KINDS: u8 = 20;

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
            4 => HostUpdate::PluginRecord { run, plugin, body },
            5 => HostUpdate::PluginFolded {
                run,
                plugin,
                state: Some(value()),
                effects: vec![crate::view::FoldEffect::Transcript {
                    key: secret.into(),
                    by: None,
                }],
            },
            6 => HostUpdate::PluginFolded {
                run,
                plugin,
                state: Some(value()),
                effects: Vec::new(),
            },
            7 => HostUpdate::PluginReply {
                plugin,
                reply: body,
                request: None,
                setup_scope: None,
            },
            8 => {
                let mut catalog = Catalog::default();
                let mut owners = crate::catalog::OwnerCatalog::new([(
                    heiko_ui_plugin::agents::AgentId::allocate().scope(),
                    "agent",
                )]);
                for (_, owner) in owners.iter_mut() {
                    std::sync::Arc::make_mut(&mut owner.data)
                        .0
                        .insert(plugin.clone(), value().json().clone());
                }
                catalog.owners = Some(owners);
                HostUpdate::catalog(catalog)
            }
            9 => HostUpdate::PluginFetched {
                plugin,
                key: "picture".into(),
                reply: Ok(Box::new(heiko_ui_plugin::tree::Node::text(secret))),
            },
            10 => HostUpdate::Ui(event),
            11 => {
                let mut state = UiState::default();
                state.apply(&event);
                HostUpdate::UiState(state)
            }
            12 => HostUpdate::Event(RunEvent::PluginReport {
                run,
                plugin: plugin.into(),
                body,
            }),
            13 => HostUpdate::Event(RunEvent::PluginError {
                run,
                plugin: plugin.into(),
                message: secret.into(),
            }),
            14 | 15 => {
                let mut view = RunView::new(run, "t", "a", "m");
                view.plugin_states.insert(plugin, value());
                if kind == 14 {
                    HostUpdate::Run(Box::new(view))
                } else {
                    HostUpdate::History(vec![view])
                }
            }
            16 => {
                let mut view = RunView::new(run, "t", "a", "m");
                view.plugin_states.insert(plugin, value());
                HostUpdate::started(view, crate::RequestId::fresh())
            }
            17 => {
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
            18 => HostUpdate::PluginActionFinished(
                heiko_ui_plugin::client_surface::PluginActionFinished {
                    plugin,
                    request: Default::default(),
                    error: Some(secret.into()),
                },
            ),
            _ => {
                let mut catalog = Catalog::default();
                catalog.settings.defaults.insert(plugin.clone(), value());
                catalog
                    .settings
                    .overrides
                    .entry(heiko_ui_plugin::OwnerId::Personal)
                    .or_default()
                    .insert(plugin, value());
                HostUpdate::catalog(catalog)
            }
        }
    }

    /// What a phone is sent of `update`, as lossy UTF-8 over its binary CBOR
    /// wire bytes (CBOR text strings appear verbatim in the byte stream).
    #[test]
    fn plugin_operations_reject_bad_ids_and_retain_identity_on_phones() {
        use heiko_crdt::canonical::{decode, encode};
        use heiko_ui_plugin::client_surface::{
            OperationId,
            PluginActionFinished,
        };

        use crate::workspace::HostCommand;

        let request = OperationId::new();
        let act = HostCommand::PluginAct {
            plugin: "tracker".into(),
            action: json!({"edit":1}),
            request: Some(request),
            setup_scope: None,
        };
        let reply = HostUpdate::PluginActionFinished(PluginActionFinished {
            plugin: "tracker".into(),
            request,
            error: None,
        });
        let mut payload = encode(&act).unwrap();
        assert_eq!(decode::<HostCommand>(&payload).unwrap(), act);
        // A nil UUID has the correct byte width but cannot identify an operation.
        let id = encode(&request).unwrap();
        let start = payload
            .windows(id.len())
            .position(|part| part == id)
            .unwrap();
        let end = start + id.len();
        payload[end - 16..end].fill(0);
        assert!(decode::<HostCommand>(&payload).is_err());
        assert_eq!(
            decode::<HostUpdate>(&encode(&reply).unwrap()).unwrap(),
            reply
        );
        for invalid in ["", "edit#1", "00000000-0000-0000-0000-000000000000"] {
            let mut receipt = serde_json::to_value(&reply).unwrap();
            receipt["PluginActionFinished"]["request"] = json!(invalid);
            assert!(serde_json::from_value::<HostUpdate>(receipt).is_err());
        }
    }

    fn sent(update: HostUpdate) -> String {
        let bytes =
            heiko_crdt::canonical::encode(&update.for_phones()).unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    }

    /// Nothing a plugin that only the computer may reach holds reaches a
    /// phone, in any update it rides in; the same update for a plugin a
    /// phone may reach reaches it whole.
    #[test]
    fn nothing_a_computer_only_plugin_holds_reaches_a_phone() {
        let (only, open) = plugins();
        assert!(!only.is_empty());
        let marker = "private-marker-9z";
        for kind in 0..KINDS {
            let kept = sent(carrying(kind, &open, marker));
            assert!(kept.contains(marker), "{open}, kind {kind}: {kept}");
            for plugin in &only {
                let leaked = sent(carrying(kind, plugin, marker));
                assert!(
                    !leaked.contains(marker),
                    "{plugin}, kind {kind}: {leaked}"
                );
            }
        }
    }
}
