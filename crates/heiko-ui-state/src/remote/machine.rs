//! Pure sans-IO `statig` pairing and session lifecycle machine for the phone
//! remote (decision 0013, ADR 0028, ADR 0072).
//!
//! Owns all protocol lifecycle decisions without any UI toolkit, Tokio, sockets, or
//! filesystem I/O:
//! - Orthogonal `statig` state machines for active pairing (`PairingFlow`) and
//!   the paired computer's session (`SessionFlow`), so starting, failing, or
//!   cancelling a new pairing never clobbers an existing session until the new
//!   pairing succeeds.
//! - Monotonic generation numbering (`From::Session` / `From::Pairing`) that
//!   drops stale results after cancel, re-pair, computer switch, forget, or
//!   token revocation with zero state mutation or side effects.
//! - Consecutive failure counting across [`TRIES`], surfacing
//!   [`PairingUpdate::Unreachable`] from attempt `TRIES` onward while
//!   continuing exponential backoff retries, surfacing
//!   [`PairingUpdate::Rejected`] immediately on certificate or protocol
//!   mismatch, and resetting failures to `0` on `SessionConnected`.
//! - Durable [`Outbox`] monotonic sequencing, host binding (`bind_host`),
//!   reconnect acknowledgment + in-order replay, `Taken(ack)` pruning, and
//!   clean wipe on `Forget` or host switch.
//! - The durable-save boundary as data: every outbox write is a correlated
//!   [`DriverCommand::SaveOutbox`] whose [`MachineEvent::OutboxSaved`]
//!   completion decides what is sent ([`DriverCommand::SendUps`]) or retried
//!   ([`DriverCommand::WaitSaveRetry`]). A request is sent only once a
//!   stored snapshot holds it, so a crash never reuses its number, and only
//!   after every earlier request, so a cumulative ACK never prunes one the
//!   computer never saw (#67, #84).
//! - Class A CRDT and Class B BLAKE3 Merkle anti-entropy sync trigger routing.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use heiko_remote::{
    Address,
    ClientError,
    Credentials,
    DotContext,
    Down,
    FeedCursor,
    Fingerprint,
    PairingSecret,
    Payload,
    Refusal,
    ReplicaId,
    Up,
    outbox::{ClientScope, Outbox},
    wire::ClientServices,
};
use heiko_ui_client::{
    PackageId,
    contract::OfflinePolicy,
    operation::{Frozen, OperationId, Outcome, Status},
    read::Page,
    remote::{
        ClientConsumedReply,
        ClientReadReply,
        ClientStatus,
        ClientStatusReply,
    },
};
use heiko_ui_plugin::{client_services::Origin, wire::legacy_page};
use statig::blocking::{IntoStateMachineExt as _, StateMachine};

pub use self::{
    pairing_flow::{PairingFlow, PairingState},
    session_flow::{SessionFlow, SessionState},
};
use super::{
    client_lookup::{Lookups, Work},
    client_read::{Input as ReadInput, Notice as ReadNotice, Reads},
};
use crate::{
    class_a::PersistedClassA,
    class_b::PersistedReplica,
    client_operations::{
        Notice,
        Observation,
        Operations,
        State as OperationState,
    },
    client_saved_frontier::SavedForm,
    pairing::{
        ClientAction,
        Computer,
        PairRequest,
        PairStep,
        PairingUpdate,
        Waiting,
    },
    phones::PhoneUp,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};

/// Consecutive unreachable session attempts before surfacing connection
/// trouble to the person; background retries continue afterward.
pub const TRIES: u32 = 3;

/// The outbox changed: [`RemoteMachine::handle`] fills in what waits, as
/// the step leaves it, before the step goes out (ADR 0081).
fn unsent_changed() -> RemoteOut {
    RemoteOut::Pairing(PairingUpdate::Unsent(Vec::new()))
}

/// The alert for `dropped` requests made for a computer the phone no
/// longer pairs with.
fn dropped_alert(dropped: usize) -> RemoteOut {
    let requests = if dropped == 1 {
        "1 request was".to_owned()
    } else {
        format!("{dropped} requests were")
    };
    RemoteOut::Alert {
        title: format!("{requests} not sent"),
        message: "They were made for the computer this phone was paired \
                  with before, so heiko dropped them."
            .into(),
    }
}

/// Exponential reconnect backoff (`2^min(failures, 5)` seconds, up to 32s).
pub fn retry_backoff(failures: u32) -> Duration {
    Duration::from_secs(1 << failures.min(5))
}

/// Builds the UI [`Computer`] summary from persisted [`Credentials`].
pub fn computer_of(credentials: &Credentials) -> Computer {
    Computer {
        name: credentials.host.clone(),
        address: credentials.address.clone(),
        fingerprint: credentials.fingerprint,
        via: heiko_remote::reach(&credentials.address.host).map(str::to_owned),
    }
}

/// Human-actionable failure explanation for pairing or probing errors.
pub fn failure_message(error: &ClientError) -> String {
    match error {
        ClientError::CertificateMismatch { .. } => {
            "The computer's certificate is not the one in the code, so heiko \
             stopped before sending it."
                .into()
        }
        ClientError::Refused(Refusal::BadSecret) => {
            "The code was used or has expired. Show a new one on your \
             computer."
                .into()
        }
        ClientError::Refused(Refusal::Version { .. }) => {
            "This phone and your computer run different versions of heiko. \
             Update both."
                .into()
        }
        error if error.is_unreachable() => format!(
            "{error}. Is Allow phones on, and is this phone on the same \
             network or VPN?"
        ),
        error => error.to_string(),
    }
}

/// Human-actionable failure explanation when reconnecting to an already-paired
/// computer.
pub fn reconnect_failure_message(error: &ClientError) -> String {
    match error {
        ClientError::CertificateMismatch { .. } => {
            "The computer's certificate changed, so heiko stopped before \
             connecting. Pair again if you reset heiko on your computer."
                .into()
        }
        _ => failure_message(error),
    }
}

/// Encodes `up` as a wire [`Payload`] for the paired computer.
pub fn to_computer(up: &PhoneUp) -> Option<Payload> {
    Payload::encode_wire(up)
        .inspect_err(|error| {
            eprintln!("heiko: cannot send to the computer: {error}")
        })
        .ok()
}

/// Decodes every [`HostUpdate`] carried by `down` in application order,
/// excluding computer-local onboarding (`HostUpdate::Setup`).
///
/// Returns `Err` if *any* inner payload fails to decode, so callers never
/// partially apply a snapshot or advance a replay cursor past an unreadable
/// update.
pub fn decode_down(down: Down) -> Result<Vec<HostUpdate>, String> {
    let bodies = match down {
        Down::Snapshot { bodies, .. } => bodies,
        Down::Message { body, .. } | Down::Transient { body } => vec![body],
        Down::Ack { .. } | Down::ClientReply { .. } => Vec::new(),
        Down::Chunk { .. } => {
            return Err("unexpected raw chunk frame".into());
        }
    };
    let mut decoded = Vec::with_capacity(bodies.len());
    for body in bodies {
        let update = body.decode::<HostUpdate>().map_err(|error| {
            eprintln!(
                "heiko: the computer sent what this phone cannot read: \
                 {error}"
            );
            error.to_string()
        })?;
        decoded.push(update);
    }
    Ok(decoded)
}

/// Decodes [`HostUpdate`]s carried by `down` in application order, returning
/// an empty list if any inner payload fails to decode.
pub fn updates(down: Down) -> Vec<HostUpdate> {
    decode_down(down).unwrap_or_default()
}

/// Whether applying `update` mutates durable offline replica state
/// (`Synced` or cached plugin `views`) that must be persisted to
/// `replica.cbor`.
///
/// Uses an exhaustive `match` so any future [`HostUpdate`] variant forces an
/// explicit durability classification.
pub fn persists_replica(update: &HostUpdate) -> bool {
    match update {
        // Mutates `Synced` or `PersistedReplica::views`:
        HostUpdate::Event(_)
        | HostUpdate::Reasoned { .. }
        | HostUpdate::History(_)
        | HostUpdate::Run(_)
        | HostUpdate::Catalog(_)
        | HostUpdate::QueryResult(_)
        | HostUpdate::PullRequest { .. }
        | HostUpdate::PullRequestState { .. }
        | HostUpdate::PullRequestMerged { .. }
        | HostUpdate::RunHeads { .. }
        | HostUpdate::Forecast { .. }
        | HostUpdate::Landed { .. }
        | HostUpdate::RepoForecast { .. }
        | HostUpdate::Dropped { result: Ok(()), .. }
        | HostUpdate::LandingQueue { .. }
        | HostUpdate::LandingFinished(_)
        | HostUpdate::LandedItself(_)
        | HostUpdate::HeikoTurn { .. }
        | HostUpdate::CallEnded { .. }
        | HostUpdate::BranchCode { .. }
        | HostUpdate::Steered { .. }
        | HostUpdate::Resumed { .. }
        | HostUpdate::Pictures { .. }
        | HostUpdate::ResumeFailed(_)
        | HostUpdate::PluginRecord { .. }
        | HostUpdate::PluginFold { .. }
        | HostUpdate::PluginFolded { .. }
        | HostUpdate::Views { .. }
        | HostUpdate::Titled { .. }
        | HostUpdate::Repo { .. }
        | HostUpdate::BranchKept(_)
        | HostUpdate::Snapshot(_)
        | HostUpdate::Ui(_)
        | HostUpdate::UiState(_)
        | HostUpdate::ClassADelta(_)
        | HostUpdate::MerklePut { .. }
        | HostUpdate::ProjectWorkspace(_) => true,

        // Ephemeral UI notifications, transient RPC answers, or host-only
        // updates that do not mutate `PersistedReplica`:
        HostUpdate::Alert { .. }
        | HostUpdate::ShipFailed { .. }
        | HostUpdate::LaunchFailed { .. }
        | HostUpdate::ProjectCreationFinished { .. }
        | HostUpdate::RepositoryFinished { .. }
        | HostUpdate::SayFinished { .. }
        | HostUpdate::Stopped(_)
        | HostUpdate::LandingPreview { .. }
        | HostUpdate::Dropped { result: Err(_), .. }
        | HostUpdate::Picture { .. }
        | HostUpdate::PluginActionFinished { .. }
        | HostUpdate::PluginReply { .. }
        | HostUpdate::Called { .. }
        | HostUpdate::PluginFetched { .. }
        | HostUpdate::Setup(_)
        | HostUpdate::MerkleReply { .. }
        | HostUpdate::RootHeartbeat { .. }
        | HostUpdate::ProjectWorkspaceRejected { .. }
        | HostUpdate::ProjectWorkspaceFileDiff { .. } => false,
    }
}

/// Identifies the session or pairing generation that produced an asynchronous
/// network or camera outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum From {
    Session(u64),
    Pairing(u64),
}

/// Classification of a failed `client::resume` attempt on an active session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionFailure {
    /// Computer refused `UnknownToken`: the phone was revoked on the computer.
    Revoked,
    /// Computer answered with a changed TLS certificate or incompatible
    /// protocol version: reported immediately while continuing retries.
    Rejected { reason: String },
    /// Network timeout, unreachable socket, or transient I/O error: retried
    /// quietly until `consecutive_failures >= TRIES`.
    Unreachable,
}

impl SessionFailure {
    pub fn from_client_error(error: &ClientError) -> Self {
        match error {
            ClientError::Refused(Refusal::UnknownToken) => Self::Revoked,
            ClientError::CertificateMismatch { .. }
            | ClientError::Refused(Refusal::Version { .. }) => Self::Rejected {
                reason: reconnect_failure_message(error),
            },
            _ => Self::Unreachable,
        }
    }
}

/// Completed handshake data from a successful `client::pair` exchange.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairedSession {
    pub credentials: Credentials,
    pub conn_id: u64,
    pub executed: DotContext,
    pub store_error: Option<String>,
}

/// The number of the newest request `outbox` holds (`0` when it holds
/// none): once a snapshot is stored, every request it holds is durable.
pub fn newest_pending(outbox: &Outbox) -> u64 {
    outbox.entries().last().map_or(0, |(id, _)| id)
}

/// Correlates one [`DriverCommand::SaveOutbox`] with its
/// [`MachineEvent::OutboxSaved`] completion. Numbers only grow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SaveId(pub u64);

/// Events driving [`RemoteMachine`].
#[derive(Debug, Clone, PartialEq)]
pub enum MachineEvent {
    /// A [`WorkspaceEvent`] emitted by the attached UI or headless caller.
    Workspace(WorkspaceEvent),
    /// An explicit outbound [`PhoneUp`] (such as Class A / Class B Merkle
    /// anti-entropy queries).
    SendUp(PhoneUp),
    /// A command captured by the native client activation gate.
    ClientSubmit {
        scope: ClientScope,
        package: PackageId,
        operation: Frozen,
    },
    /// A scoped native read observed a record after or before its answer.
    ClientObserved(Observation),
    LegacyPage {
        scope: ClientScope,
        request: legacy_page::Request,
    },
    ClientRead {
        scope: ClientScope,
        input: ReadInput,
    },
    ReleaseChunk {
        id: u64,
        scope: ClientScope,
        notice: heiko_ui_client::release::Notice,
        request: heiko_ui_client::release::chunks::ChunkRequest,
    },
    CancelReleaseChunk {
        id: u64,
    },
    ClientReadExpired {
        conn_id: u64,
        token: u64,
    },
    ClientReply {
        conn_id: u64,
        correlation: u64,
        body: Payload,
    },
    ClientLookupReady {
        conn_id: u64,
        token: u64,
    },
    /// Explicit unpair: aborts active tasks, deletes credentials, wipes
    /// pending outbox items (preserving monotonic IDs), and returns to Welcome.
    Forget,
    /// Result of opening the QR scanner for pairing generation `from`.
    ScanFinished {
        from: From,
        result: Result<Option<String>, String>,
    },
    /// Result of probing a typed computer address for pairing generation `from`.
    ProbeFinished {
        from: From,
        result: Result<Fingerprint, String>,
    },
    /// Result of trading a pairing secret for credentials under `from`.
    PairFinished {
        from: From,
        result: Result<PairedSession, String>,
    },
    /// Active session `from` established connection `conn_id`.
    SessionConnected {
        from: From,
        conn_id: u64,
        executed: DotContext,
    },
    /// The capabilities negotiated for this exact connection at handshake.
    SessionCapabilities {
        conn_id: u64,
        services: Option<ClientServices>,
    },
    /// Active session `from` failed a `resume` connection attempt.
    SessionConnectFailed {
        from: From,
        failure: SessionFailure,
    },
    /// Active session `from` received a [`Down`] frame (with optional sequence
    /// [`FeedCursor`]).
    SessionDown {
        from: From,
        cursor: Option<FeedCursor>,
        down: Down,
    },
    /// Active session `from`'s live connection closed.
    SessionDisconnected {
        from: From,
    },
    /// Backoff timer expired for session `from`.
    SessionRetryReady {
        from: From,
    },
    /// The driver finished writing the snapshot of `save` to `outbox.cbor`.
    /// A driver that coalesced queued saves reports only the newest one it
    /// wrote; that completion covers every earlier [`SaveId`].
    OutboxSaved {
        save: SaveId,
        result: Result<(), String>,
    },
    /// The timer of [`DriverCommand::WaitSaveRetry`] expired.
    OutboxRetryReady {
        generation: u64,
    },
}

/// Toolkit-free updates emitted by [`RemoteMachine`] and [`super::drive`] to an
/// attached frontend (Rune or headless Tokio client).
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteOut {
    /// Initial phone name configured from [`super::Platform::name`].
    PhoneName(String),
    /// Cold-start offline replica restored from `replica.cbor` when still
    /// bound to the same computer.
    RestoreReplica(Box<PersistedReplica>),
    /// Cold-start fresh Class A CRDT state when no replica matches the current
    /// computer.
    RestoreClassA(Box<PersistedClassA>),
    /// Clear local Class A CRDT state and mint a fresh HLC replica identity
    /// because the phone switched to a different computer (`host_id`).
    ResetCrdt,
    /// Open pairing at `step` (e.g. [`PairStep::Welcome`] on cold unpaired
    /// start, revocation, or forget).
    StartPairing(PairStep),
    /// Pairing or session connection/reachability/unsent update.
    Pairing(PairingUpdate),
    /// Navigate back after cancelling the QR camera scanner.
    NavigateBack,
    /// Host state update from the paired computer.
    Host(HostUpdate),
    /// Host root digest heartbeat trigger for Class A CRDT + Class B BLAKE3
    /// Merkle anti-entropy reconciliation.
    RootHeartbeat {
        generation: u64,
        root: heiko_crdt::merkle::RootDigest,
    },
    /// Class B BLAKE3 Merkle node summary reply for `domain`.
    MerkleReply {
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: heiko_crdt::Hash,
        answers: Vec<(
            heiko_crdt::merkle::NibblePrefix,
            heiko_crdt::merkle::NodeSummary,
        )>,
    },
    /// Class B BLAKE3 Merkle leaf payloads/chunks and tombstones for `domain`.
    MerklePut {
        generation: u64,
        domain: heiko_crdt::sync::Domain,
        target_root: heiko_crdt::Hash,
        entries: Vec<(Vec<u8>, Vec<u8>)>,
        chunks: Vec<heiko_crdt::sync::MerkleChunk>,
        deleted: Vec<Vec<u8>>,
    },
    /// Request that the frontend snapshot its [`PersistedReplica`] for
    /// coalesced background persistence to `replica.cbor`.
    PersistReplica,
    /// User-facing alert dialog (`title`, `message`).
    Alert {
        title: String,
        message: String,
    },
    ClientOperation {
        origin: Origin,
        notice: Notice,
    },
    ClientFormSaved {
        scope: ClientScope,
        saved: SavedForm,
    },
    ClientScopeChanged(Option<ClientScope>),
    ClientReleaseConnection(Option<(u64, ClientScope)>),
    LegacyPageReply {
        correlation: u64,
        reply: Box<legacy_page::Reply>,
    },
    LegacyPageDisconnected,
    ClientRead {
        scope: ClientScope,
        notice: ReadNotice,
    },
    ClientOperationDiscarded {
        scope: ClientScope,
        operation: OperationId,
    },
}

/// Low-level I/O side effects requested of the async Tokio channel driver by
/// [`RemoteMachine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverCommand {
    /// Abort any in-flight camera scan, TLS probe, or pairing task.
    AbortPairing,
    /// Spawn a blocking QR camera scan reporting back under `from`.
    Scan { from: From },
    /// Spawn a TLS certificate probe to `address` reporting back under `from`.
    Probe { from: From, address: Address },
    /// Spawn `client::pair` + credential persistence reporting back under
    /// `from`.
    Pair {
        from: From,
        address: Address,
        fingerprint: Fingerprint,
        secret: PairingSecret,
        name: String,
        replica: ReplicaId,
    },
    /// Abort any in-flight session connect, reader loop, or backoff timer.
    AbortSession,
    /// Promote pre-opened paired connection `conn_id` as active session `from`
    /// and spawn its `Down` reader loop.
    ActivatePairedConnection { from: From, conn_id: u64 },
    /// Spawn `client::resume` for session `from`.
    ConnectSession {
        from: From,
        credentials: Credentials,
        replica: ReplicaId,
        last_seq: Option<FeedCursor>,
    },
    /// Schedule a reconnect timer of `delay` reporting `SessionRetryReady`
    /// under `from`.
    WaitRetry { from: From, delay: Duration },
    /// Remove `remote.cbor` from disk before surfacing revocation/forget UI.
    DeleteCredentials,
    /// Remove `replica.cbor` from disk strictly before updating `outbox.cbor`'s
    /// `target_host`, so a crash before the UI thread resets its local CRDT can
    /// never reload the previous computer's replica under the new `host_id`.
    DeleteReplica,
    /// Atomically persist `snapshot` to `outbox.cbor` (with `fsync`) and
    /// report [`MachineEvent::OutboxSaved`] for `save`. Sends nothing: the
    /// machine decides what to send once the save completes.
    SaveOutbox { save: SaveId, snapshot: Outbox },
    /// Transmit durable `ups`, in order, over live connection `conn_id`;
    /// dropped if that connection is no longer the active one.
    SendUps { conn_id: u64, ups: Vec<Up> },
    /// Schedule [`MachineEvent::OutboxRetryReady`] after `delay`, to write
    /// the outbox again after a failed save.
    WaitSaveRetry { generation: u64, delay: Duration },
    WaitClientLookup {
        conn_id: u64,
        token: u64,
        delay: Duration,
    },
    AnswerReleaseChunk {
        id: u64,
        result: Result<
            heiko_ui_client::release::chunks::ChunkReply,
            super::ReleaseChunkError,
        >,
    },
    WaitClientRead {
        conn_id: u64,
        token: u64,
        delay: Duration,
    },
    /// Send an ephemeral read-only frame directly over live connection
    /// `conn_id` without touching `Outbox`.
    SendEphemeral { conn_id: u64, up: Up },
}

/// Ordered frontend updates and I/O commands produced by one synchronous step
/// of [`RemoteMachine`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MachineStep {
    pub outs: Vec<RemoteOut>,
    pub commands: Vec<DriverCommand>,
}

impl MachineStep {
    pub fn is_empty(&self) -> bool {
        self.outs.is_empty() && self.commands.is_empty()
    }
}

// ---------------------------------------------------------------------------
// Orthogonal `statig` Machine 1: PairingFlow
// ---------------------------------------------------------------------------

mod pairing_flow {
    use heiko_remote::{
        Address,
        Fingerprint,
        PairingCode,
        PairingSecret,
        ReplicaId,
    };
    use statig::{
        Outcome::{self, Handled, Super, Transition},
        state_machine,
    };

    use super::{DriverCommand, From, PairedSession, RemoteOut};
    use crate::pairing::{PairingUpdate, Progress};

    pub enum PairingInput {
        Scan,
        Typed {
            address: Address,
            secret: PairingSecret,
        },
        Trust(Fingerprint),
        Cancel,
        Forget,
        ScanFinished {
            from: From,
            result: Result<Option<String>, String>,
        },
        ProbeFinished {
            from: From,
            result: Result<Fingerprint, String>,
        },
        PairFinished {
            from: From,
            result: Result<PairedSession, String>,
        },
    }

    pub struct PairingContext {
        pub(super) phone_name: String,
        pub(super) replica: ReplicaId,
        pub(super) outs: Vec<RemoteOut>,
        pub(super) commands: Vec<DriverCommand>,
        pub(super) paired: Option<PairedSession>,
    }

    impl PairingContext {
        fn progress(&mut self, progress: Progress) {
            self.outs
                .push(RemoteOut::Pairing(PairingUpdate::Progress(progress)));
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct PairingFlow {
        pub(super) generation: u64,
    }

    #[state_machine(
        initial = "PairingState::idle()",
        state(name = "PairingState", derive(Debug, Clone, PartialEq, Eq))
    )]
    impl PairingFlow {
        /// No pairing attempt in progress.
        #[state(superstate = "root")]
        fn idle(
            &mut self,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            let _ = (self, context, event);
            Super
        }

        /// Waiting for the QR camera scanner to return a pairing code.
        #[state(superstate = "active")]
        fn scanning(
            &mut self,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            match event {
                PairingInput::ScanFinished { from, result } => {
                    if *from != From::Pairing(self.generation) {
                        return Handled;
                    }
                    match result {
                        Ok(None) => {
                            context.progress(Progress::Idle);
                            context.outs.push(RemoteOut::NavigateBack);
                            Transition(PairingState::idle())
                        }
                        Err(error) => {
                            context.progress(Progress::Failed(error.clone()));
                            Transition(PairingState::idle())
                        }
                        Ok(Some(text)) => match text.parse::<PairingCode>() {
                            Ok(code) => {
                                context.progress(Progress::Connecting {
                                    address: code.address.clone(),
                                });
                                context.progress(Progress::Pairing {
                                    address: code.address.clone(),
                                    fingerprint: code.fingerprint,
                                });
                                context.commands.push(DriverCommand::Pair {
                                    from: From::Pairing(self.generation),
                                    address: code.address.clone(),
                                    fingerprint: code.fingerprint,
                                    secret: code.secret,
                                    name: context.phone_name.clone(),
                                    replica: context.replica,
                                });
                                Transition(PairingState::trading(
                                    code.address,
                                    code.fingerprint,
                                ))
                            }
                            Err(_) => {
                                context.progress(Progress::Failed(
                                    "That is not a heiko pairing code. On \
                                     your computer, open heiko › Phones and \
                                     show the code."
                                        .into(),
                                ));
                                Transition(PairingState::idle())
                            }
                        },
                    }
                }
                _ => Super,
            }
        }

        /// Probing a typed address to fetch its TLS certificate fingerprint
        /// before sending the one-time secret.
        #[state(superstate = "active")]
        fn probing_typed(
            &mut self,
            address: &mut Address,
            secret: &mut PairingSecret,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            match event {
                PairingInput::ProbeFinished { from, result } => {
                    if *from != From::Pairing(self.generation) {
                        return Handled;
                    }
                    match result {
                        Ok(fingerprint) => {
                            context.progress(Progress::Compare {
                                address: address.clone(),
                                fingerprint: *fingerprint,
                            });
                            Transition(PairingState::awaiting_trust(
                                address.clone(),
                                secret.clone(),
                                *fingerprint,
                            ))
                        }
                        Err(message) => {
                            context.progress(Progress::Failed(message.clone()));
                            Transition(PairingState::idle())
                        }
                    }
                }
                _ => Super,
            }
        }

        /// Waiting for the person to confirm the probed TLS certificate
        /// fingerprint matches what the computer displays.
        #[state(superstate = "active")]
        fn awaiting_trust(
            &mut self,
            address: &mut Address,
            secret: &mut PairingSecret,
            fingerprint: &mut Fingerprint,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            match event {
                PairingInput::Trust(trusted) => {
                    if trusted != fingerprint {
                        return Handled;
                    }
                    self.generation += 1;
                    let from = From::Pairing(self.generation);
                    context.commands.push(DriverCommand::AbortPairing);
                    context.progress(Progress::Pairing {
                        address: address.clone(),
                        fingerprint: *fingerprint,
                    });
                    context.commands.push(DriverCommand::Pair {
                        from,
                        address: address.clone(),
                        fingerprint: *fingerprint,
                        secret: secret.clone(),
                        name: context.phone_name.clone(),
                        replica: context.replica,
                    });
                    Transition(PairingState::trading(
                        address.clone(),
                        *fingerprint,
                    ))
                }
                _ => Super,
            }
        }

        /// Trading the pairing secret for a device token against a verified
        /// certificate fingerprint.
        #[state(superstate = "active")]
        fn trading(
            &mut self,
            address: &mut Address,
            fingerprint: &mut Fingerprint,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            let _ = (address, fingerprint);
            match event {
                PairingInput::PairFinished { from, result } => {
                    if *from != From::Pairing(self.generation) {
                        return Handled;
                    }
                    match result {
                        Ok(paired) => {
                            context.paired = Some(paired.clone());
                            Transition(PairingState::idle())
                        }
                        Err(message) => {
                            context.progress(Progress::Failed(message.clone()));
                            Transition(PairingState::idle())
                        }
                    }
                }
                _ => Super,
            }
        }

        /// Superstate for any in-flight pairing step (`scanning`,
        /// `probing_typed`, `awaiting_trust`, `trading`): cancelling or
        /// forgetting bumps the generation, aborts any running pairing task,
        /// and drops typed secrets.
        #[superstate(superstate = "root")]
        fn active(
            &mut self,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            match event {
                PairingInput::Cancel | PairingInput::Forget => {
                    self.generation += 1;
                    context.commands.push(DriverCommand::AbortPairing);
                    Transition(PairingState::idle())
                }
                _ => Super,
            }
        }

        /// Root superstate handling new pairing initiation from any state and
        /// dropping stale async outcomes with zero side effects.
        #[superstate]
        fn root(
            &mut self,
            context: &mut PairingContext,
            event: &PairingInput,
        ) -> Outcome<PairingState> {
            match event {
                PairingInput::Scan => {
                    self.generation += 1;
                    let from = From::Pairing(self.generation);
                    context.commands.push(DriverCommand::AbortPairing);
                    context.commands.push(DriverCommand::Scan { from });
                    Transition(PairingState::scanning())
                }
                PairingInput::Typed { address, secret } => {
                    self.generation += 1;
                    let from = From::Pairing(self.generation);
                    context.commands.push(DriverCommand::AbortPairing);
                    context.commands.push(DriverCommand::Probe {
                        from,
                        address: address.clone(),
                    });
                    Transition(PairingState::probing_typed(
                        address.clone(),
                        secret.clone(),
                    ))
                }
                PairingInput::Trust(_)
                | PairingInput::Cancel
                | PairingInput::Forget
                | PairingInput::ScanFinished { .. }
                | PairingInput::ProbeFinished { .. }
                | PairingInput::PairFinished { .. } => Handled,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Orthogonal `statig` Machine 2: SessionFlow
// ---------------------------------------------------------------------------

mod session_flow {
    use std::time::Duration;

    use heiko_remote::{
        Credentials,
        DotContext,
        Down,
        FeedCursor,
        outbox::{ClientScope, Outbox},
    };
    use statig::{
        Outcome::{self, Handled, Super, Transition},
        state_machine,
    };

    use super::{
        DriverCommand,
        From,
        PairedSession,
        RemoteOut,
        SessionFailure,
        TRIES,
        computer_of,
        decode_down,
        dropped_alert,
        persists_replica,
        retry_backoff,
        unsent_changed,
    };
    use crate::{
        pairing::{PairStep, PairingUpdate},
        update::HostUpdate,
    };

    pub enum SessionInput {
        Boot {
            credentials: Credentials,
        },
        ActivatePaired {
            paired: PairedSession,
        },
        Retry,
        Forget,
        Connected {
            from: From,
            conn_id: u64,
            executed: DotContext,
        },
        ConnectFailed {
            from: From,
            failure: SessionFailure,
        },
        Down {
            from: From,
            cursor: Option<FeedCursor>,
            down: Down,
        },
        Disconnected {
            from: From,
        },
        RetryReady {
            from: From,
        },
    }

    pub struct SessionContext {
        pub(super) outbox: Outbox,
        pub(super) outs: Vec<RemoteOut>,
        pub(super) commands: Vec<DriverCommand>,
        /// The outbox changed and must be written again.
        pub(super) save: bool,
    }

    impl SessionContext {
        fn start_connect(
            &mut self,
            from: From,
            credentials: &Credentials,
            last_seq: Option<FeedCursor>,
        ) {
            self.commands.push(DriverCommand::ConnectSession {
                from,
                credentials: credentials.clone(),
                replica: self.outbox.replica(),
                last_seq,
            });
        }

        fn activate_paired(&mut self, from: From, paired: &PairedSession) {
            let computer = computer_of(&paired.credentials);
            let waiting = self.outbox.len();
            let switched = self.outbox.bind_host(paired.credentials.host_id);
            self.outbox
                .bind_client_scope(&ClientScope::from(&paired.credentials));
            if switched && waiting > 0 {
                self.outs.push(dropped_alert(waiting));
            }
            if switched {
                self.commands.push(DriverCommand::DeleteReplica);
                self.outs.push(RemoteOut::ResetCrdt);
                self.outs.push(RemoteOut::PersistReplica);
            }
            self.outbox.acknowledge(&paired.executed);
            self.commands.push(DriverCommand::ActivatePairedConnection {
                from,
                conn_id: paired.conn_id,
            });
            self.save = true;
            self.outs.push(RemoteOut::Pairing(PairingUpdate::Paired(
                computer.clone(),
            )));
            self.outs.push(unsent_changed());
            if let Some(error) = &paired.store_error {
                self.outs.push(RemoteOut::Alert {
                    title: "Paired, but heiko could not save it".into(),
                    message: format!(
                        "The phone will pair again next time: {error}"
                    ),
                });
            }
            self.outs
                .push(RemoteOut::Pairing(PairingUpdate::Connected(computer)));
            self.outs.push(unsent_changed());
        }

        fn on_connected(
            &mut self,
            credentials: &Credentials,
            executed: &DotContext,
        ) {
            let computer = computer_of(credentials);
            self.outbox.acknowledge(executed);
            self.save = true;
            self.outs
                .push(RemoteOut::Pairing(PairingUpdate::Connected(computer)));
            self.outs.push(unsent_changed());
        }

        fn on_revoked(&mut self, host: &str) {
            self.save |= self.outbox.clear_client_scope();
            self.commands.push(DriverCommand::AbortSession);
            self.commands.push(DriverCommand::DeleteCredentials);
            self.outs.push(unsent_changed());
            self.outs.push(RemoteOut::StartPairing(PairStep::Welcome));
            self.outs.push(RemoteOut::Alert {
                title: format!("{host} no longer knows this phone"),
                message: "It was revoked on the computer. Pair it again with \
                          a new code."
                    .into(),
            });
        }

        fn on_rejected(
            &mut self,
            credentials: &Credentials,
            tries: u32,
            reason: String,
            from: From,
            delay: Duration,
        ) {
            self.outs.push(RemoteOut::Pairing(PairingUpdate::Rejected {
                computer: computer_of(credentials),
                tries,
                reason,
            }));
            self.commands.push(DriverCommand::WaitRetry { from, delay });
        }

        fn on_unreachable(
            &mut self,
            credentials: &Credentials,
            tries: u32,
            from: From,
            delay: Duration,
        ) {
            if tries >= TRIES {
                self.outs.push(RemoteOut::Pairing(
                    PairingUpdate::Unreachable {
                        computer: computer_of(credentials),
                        tries,
                    },
                ));
            }
            self.commands.push(DriverCommand::WaitRetry { from, delay });
        }

        /// Applies `down` to the session, returning `Err(reason)` if a
        /// numbered frame (`Down::Snapshot` or `Down::Message`) contained an
        /// unreadable inner payload so the caller can abort and recover
        /// without advancing `last_seq`.
        fn on_down(
            &mut self,
            last_seq: &mut Option<FeedCursor>,
            cursor: Option<FeedCursor>,
            down: Down,
        ) -> Result<(), String> {
            if let Down::Ack { up } = down {
                self.outbox.taken(up);
                self.save = true;
                self.outs.push(unsent_changed());
                return Ok(());
            }
            let is_snapshot = matches!(down, Down::Snapshot { .. });
            let decoded = match decode_down(down) {
                Ok(decoded) => decoded,
                Err(error) => {
                    // Unnumbered transient replies do not affect the replay
                    // cursor; numbered frames must NOT advance `last_seq` or
                    // apply partial snapshot bodies.
                    if cursor.is_some() {
                        return Err(error);
                    }
                    return Ok(());
                }
            };
            // Guard against advancing `last_seq` past a sequence gap on the
            // same feed (snapshots establish a fresh baseline).
            if let Some(next_cursor) = cursor {
                if !is_snapshot
                    && let Some(prev) = *last_seq
                    && prev.feed == next_cursor.feed
                    && next_cursor.seq > prev.seq.saturating_add(1)
                {
                    return Err(format!(
                        "received sequence {} after {} (gap in feed)",
                        next_cursor.seq, prev.seq
                    ));
                }
                if is_snapshot
                    || last_seq.is_none_or(|prev| {
                        prev.feed != next_cursor.feed
                            || next_cursor.seq > prev.seq
                    })
                {
                    *last_seq = Some(next_cursor);
                }
            }
            for update in decoded {
                match update {
                    HostUpdate::RootHeartbeat { generation, root } => {
                        self.outs.push(RemoteOut::RootHeartbeat {
                            generation,
                            root,
                        });
                    }
                    HostUpdate::MerkleReply {
                        generation,
                        domain,
                        target_root,
                        answers,
                    } => {
                        self.outs.push(RemoteOut::MerkleReply {
                            generation,
                            domain,
                            target_root,
                            answers,
                        });
                    }
                    HostUpdate::MerklePut {
                        generation,
                        domain,
                        target_root,
                        entries,
                        chunks,
                        deleted,
                    } => {
                        self.outs.push(RemoteOut::MerklePut {
                            generation,
                            domain,
                            target_root,
                            entries,
                            chunks,
                            deleted,
                        });
                    }
                    other => {
                        let persist = persists_replica(&other);
                        self.outs.push(RemoteOut::Host(other));
                        if persist {
                            self.outs.push(RemoteOut::PersistReplica);
                        }
                    }
                }
            }
            Ok(())
        }

        fn on_unreadable_down(
            &mut self,
            credentials: &Credentials,
            tries: u32,
            error: &str,
            from: From,
            delay: Duration,
        ) {
            let reason = format!(
                "This phone could not read an update from {} ({error}). \
                 Update heiko on both devices if this keeps happening.",
                credentials.host
            );
            self.commands.push(DriverCommand::AbortSession);
            self.outs.push(RemoteOut::Pairing(PairingUpdate::Rejected {
                computer: computer_of(credentials),
                tries,
                reason: reason.clone(),
            }));
            self.outs.push(RemoteOut::Alert {
                title: "Could not read an update from the computer".into(),
                message: reason,
            });
            self.commands.push(DriverCommand::WaitRetry { from, delay });
        }

        fn on_disconnected(&mut self, from: From, delay: Duration) {
            self.commands.push(DriverCommand::WaitRetry { from, delay });
        }
    }

    #[derive(Debug, Clone, Default)]
    pub struct SessionFlow {
        pub(super) generation: u64,
    }

    #[state_machine(
        initial = "SessionState::unpaired()",
        state(name = "SessionState", derive(Debug, Clone, PartialEq, Eq))
    )]
    impl SessionFlow {
        /// No paired computer (cold unpaired start, revoked, or forgotten).
        #[state(superstate = "root")]
        fn unpaired(
            &mut self,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            let _ = (self, context, event);
            Super
        }

        /// Attempting `client::resume` against the paired computer.
        #[state(superstate = "paired")]
        fn connecting(
            &mut self,
            credentials: &mut Credentials,
            failures: &mut u32,
            last_seq: &mut Option<FeedCursor>,
            retry_queued: &mut bool,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            match event {
                SessionInput::Retry => {
                    *retry_queued = true;
                    Handled
                }
                SessionInput::Connected {
                    from,
                    conn_id,
                    executed,
                } => {
                    if *from != From::Session(self.generation) {
                        return Handled;
                    }
                    *failures = 0;
                    *retry_queued = false;
                    context.on_connected(credentials, executed);
                    Transition(SessionState::connected(
                        credentials.clone(),
                        0,
                        *last_seq,
                        *conn_id,
                    ))
                }
                SessionInput::ConnectFailed { from, failure } => {
                    if *from != From::Session(self.generation) {
                        return Handled;
                    }
                    match failure {
                        SessionFailure::Revoked => {
                            let host = credentials.host.clone();
                            self.generation += 1;
                            context.on_revoked(&host);
                            Transition(SessionState::unpaired())
                        }
                        SessionFailure::Rejected { reason } => {
                            *failures += 1;
                            let delay = if *retry_queued {
                                Duration::ZERO
                            } else {
                                retry_backoff(*failures)
                            };
                            context.on_rejected(
                                credentials,
                                *failures,
                                reason.clone(),
                                From::Session(self.generation),
                                delay,
                            );
                            Transition(SessionState::backing_off(
                                credentials.clone(),
                                *failures,
                                *last_seq,
                            ))
                        }
                        SessionFailure::Unreachable => {
                            *failures += 1;
                            let delay = if *retry_queued {
                                Duration::ZERO
                            } else {
                                retry_backoff(*failures)
                            };
                            context.on_unreachable(
                                credentials,
                                *failures,
                                From::Session(self.generation),
                                delay,
                            );
                            Transition(SessionState::backing_off(
                                credentials.clone(),
                                *failures,
                                *last_seq,
                            ))
                        }
                    }
                }
                _ => Super,
            }
        }

        /// Live authenticated connection `conn_id` streaming `Down` frames and
        /// accepting live `Up` frames.
        #[state(superstate = "paired")]
        fn connected(
            &mut self,
            credentials: &mut Credentials,
            failures: &mut u32,
            last_seq: &mut Option<FeedCursor>,
            conn_id: &mut u64,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            let _ = conn_id;
            match event {
                SessionInput::Down { from, cursor, down } => {
                    if *from != From::Session(self.generation) {
                        return Handled;
                    }
                    if let Err(error) =
                        context.on_down(last_seq, *cursor, down.clone())
                    {
                        *failures += 1;
                        let delay = retry_backoff(*failures);
                        context.on_unreadable_down(
                            credentials,
                            *failures,
                            &error,
                            From::Session(self.generation),
                            delay,
                        );
                        return Transition(SessionState::backing_off(
                            credentials.clone(),
                            *failures,
                            *last_seq,
                        ));
                    }
                    Handled
                }
                SessionInput::Disconnected { from } => {
                    if *from != From::Session(self.generation) {
                        return Handled;
                    }
                    let delay = retry_backoff(*failures);
                    context
                        .on_disconnected(From::Session(self.generation), delay);
                    Transition(SessionState::backing_off(
                        credentials.clone(),
                        *failures,
                        *last_seq,
                    ))
                }
                _ => Super,
            }
        }

        /// Waiting for exponential backoff or manual `PairRequest::Retry`
        /// before the next `client::resume` attempt.
        #[state(superstate = "paired")]
        fn backing_off(
            &mut self,
            credentials: &mut Credentials,
            failures: &mut u32,
            last_seq: &mut Option<FeedCursor>,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            match event {
                SessionInput::Retry => {
                    let from = From::Session(self.generation);
                    context.start_connect(from, credentials, *last_seq);
                    Transition(SessionState::connecting(
                        credentials.clone(),
                        *failures,
                        *last_seq,
                        false,
                    ))
                }
                SessionInput::RetryReady { from } => {
                    if *from != From::Session(self.generation) {
                        return Handled;
                    }
                    context.start_connect(*from, credentials, *last_seq);
                    Transition(SessionState::connecting(
                        credentials.clone(),
                        *failures,
                        *last_seq,
                        false,
                    ))
                }
                _ => Super,
            }
        }

        /// Superstate for all paired states (`connecting`, `connected`,
        /// `backing_off`): replacing or forgetting an active session aborts its
        /// background task and advances `generation`.
        #[superstate(superstate = "root")]
        fn paired(
            &mut self,
            credentials: &mut Credentials,
            failures: &mut u32,
            last_seq: &mut Option<FeedCursor>,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            let _ = (credentials, failures, last_seq);
            match event {
                SessionInput::Forget => {
                    self.generation += 1;
                    context.commands.push(DriverCommand::AbortSession);
                    Transition(SessionState::unpaired())
                }
                SessionInput::Boot { .. }
                | SessionInput::ActivatePaired { .. } => {
                    context.commands.push(DriverCommand::AbortSession);
                    Super
                }
                _ => Handled,
            }
        }

        /// Root superstate handling initial boot, activation of a newly paired
        /// session, and ignoring stale events with zero side effects.
        #[superstate]
        fn root(
            &mut self,
            context: &mut SessionContext,
            event: &SessionInput,
        ) -> Outcome<SessionState> {
            match event {
                SessionInput::Boot { credentials } => {
                    self.generation += 1;
                    let from = From::Session(self.generation);
                    context.start_connect(from, credentials, None);
                    Transition(SessionState::connecting(
                        credentials.clone(),
                        0,
                        None,
                        false,
                    ))
                }
                SessionInput::ActivatePaired { paired } => {
                    self.generation += 1;
                    let from = From::Session(self.generation);
                    context.activate_paired(from, paired);
                    Transition(SessionState::connected(
                        paired.credentials.clone(),
                        0,
                        None,
                        paired.conn_id,
                    ))
                }
                SessionInput::Retry
                | SessionInput::Forget
                | SessionInput::Connected { .. }
                | SessionInput::ConnectFailed { .. }
                | SessionInput::Down { .. }
                | SessionInput::Disconnected { .. }
                | SessionInput::RetryReady { .. } => Handled,
            }
        }
    }
}

use self::{
    pairing_flow::{PairingContext, PairingInput},
    session_flow::{SessionContext, SessionInput},
};

// ---------------------------------------------------------------------------
// Composed Sans-IO RemoteMachine
// ---------------------------------------------------------------------------

/// What the machine knows of the outbox on disk and on the wire: which
/// saves are in flight, how far stored snapshots reach, and how far the
/// active connection was sent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutboxDurability {
    /// The last [`SaveId`] handed out.
    issued: u64,
    /// Saves not yet completed, with the [`newest_pending`] of their snapshot.
    in_flight: BTreeMap<SaveId, SavePoint>,
    /// Every request numbered up to this is in a stored snapshot.
    durable_last: u64,
    saved_terminal: Option<SavedTerminal>,
    /// `(conn_id, id)`: the highest request sent on that connection.
    sent: Option<(u64, u64)>,
    /// Consecutive failed saves (`0` after a save succeeds).
    failures: u32,
    /// A [`DriverCommand::WaitSaveRetry`] timer is running.
    retry_waiting: bool,
    retry_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SavePoint {
    last: u64,
    terminal: Option<SavedTerminal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SavedTerminal {
    scope: ClientScope,
    pending: BTreeSet<OperationId>,
}

impl SavePoint {
    fn snapshot(outbox: &Outbox) -> Self {
        let terminal = outbox.client_scope().map(|scope| SavedTerminal {
            pending: outbox
                .client_operations(&scope)
                .filter(|operation| operation.outcome_to_confirm().is_some())
                .map(|operation| operation.id)
                .collect(),
            scope,
        });
        Self {
            last: newest_pending(outbox),
            terminal,
        }
    }
}

impl OutboxDurability {
    fn stored(outbox: &Outbox) -> Self {
        let saved = SavePoint::snapshot(outbox);
        Self {
            durable_last: saved.last,
            saved_terminal: saved.terminal,
            ..Self::default()
        }
    }

    /// Every request numbered up to this is in a stored snapshot.
    pub fn durable_last(&self) -> u64 {
        self.durable_last
    }

    /// Saves handed to the driver and not yet reported.
    pub fn in_flight(&self) -> usize {
        self.in_flight.len()
    }

    /// Consecutive failed saves.
    pub fn failures(&self) -> u32 {
        self.failures
    }
}

/// Synchronous, toolkit-free `statig` state machine coordinating the phone
/// remote's pairing flow, session connection/retry lifecycle, and durable
/// [`Outbox`].
#[derive(Clone)]
pub struct RemoteMachine {
    phone_name: String,
    outbox: Outbox,
    /// Times this session sent each waiting request, by number: what
    /// tells the person which request the computer keeps refusing.
    sends: std::collections::BTreeMap<u64, u32>,
    durability: OutboxDurability,
    pairing: StateMachine<PairingFlow>,
    session: StateMachine<SessionFlow>,
    client_services: Option<(u64, ClientServices)>,
    lookup: Lookups,
    reads: Reads,
    release_chunks: super::client_chunk::Transfers,
    release_connection: Option<(u64, ClientScope)>,
    operations: Operations,
    operations_scope: Option<ClientScope>,
}

impl std::fmt::Debug for RemoteMachine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteMachine")
            .field("phone_name", &self.phone_name)
            .field("pairing_gen", &self.pairing.inner().generation)
            .field("pairing_state", self.pairing.state())
            .field("session_gen", &self.session.inner().generation)
            .field("session_state", self.session.state())
            .field("outbox_len", &self.outbox.len())
            .field("durability", &self.durability)
            .finish()
    }
}

fn status_outcome(status: Status) -> Option<Outcome> {
    match status {
        Status::NeedsReview => Some(Outcome::NeedsReview),
        Status::Terminal {
            version: 1,
            outcome,
        } if outcome != Outcome::Accepted => Some(outcome),
        _ => None,
    }
}

impl RemoteMachine {
    /// Creates an unpaired [`RemoteMachine`] with no active session, taking
    /// `outbox` as already stored (as loaded from `outbox.cbor`).
    pub fn new(phone_name: impl Into<String>, outbox: Outbox) -> Self {
        Self {
            phone_name: phone_name.into(),
            durability: OutboxDurability::stored(&outbox),
            outbox,
            sends: std::collections::BTreeMap::new(),
            pairing: PairingFlow::default().state_machine(),
            session: SessionFlow::default().state_machine(),
            client_services: None,
            lookup: Lookups::default(),
            reads: Reads::default(),
            release_chunks: Default::default(),
            release_connection: None,
            operations: Operations::default(),
            operations_scope: None,
        }
    }

    /// Initializes [`RemoteMachine`] from cold-start persisted state
    /// (`remote.cbor`, `outbox.cbor`, and optional `replica.cbor`), returning
    /// the machine and initial [`MachineStep`] side effects.
    pub fn boot(
        phone_name: String,
        credentials: Option<Credentials>,
        mut outbox: Outbox,
        persisted_replica: Option<PersistedReplica>,
    ) -> (Self, MachineStep) {
        let mut step = MachineStep::default();

        // If the app closed between writing new credentials and processing
        // `Paired`, the persisted outbox and replica belong to the previous
        // computer and must not merge into the new one.
        let waiting = outbox.len();
        let switched = credentials
            .as_ref()
            .is_some_and(|creds| outbox.bind_host(creds.host_id));
        let rebound = match &credentials {
            Some(credentials) => {
                outbox.bind_client_scope(&ClientScope::from(credentials))
            }
            None => outbox.clear_client_scope(),
        };
        if switched && waiting > 0 {
            step.outs.push(dropped_alert(waiting));
        }
        let replica_to_restore =
            (!switched).then_some(persisted_replica).flatten();
        if let Some(mut replica) = replica_to_restore {
            let peer = credentials.as_ref().map(ClientScope::from);
            replica.client_graph.retain_peer(peer.as_ref());
            if let Some(credentials) = &credentials {
                replica
                    .client_release
                    .bind_host(&credentials.host_id.to_string());
            } else {
                replica.client_release = Default::default();
            }
            step.outs.push(RemoteOut::RestoreReplica(Box::new(replica)));
        } else {
            step.outs.push(RemoteOut::RestoreClassA(Box::new(
                PersistedClassA::new(ReplicaId::random()),
            )));
        }

        let unsent = outbox.len();
        let mut machine = Self::new(phone_name.clone(), outbox);
        if switched {
            step.commands.push(DriverCommand::DeleteReplica);
        }
        if switched || rebound {
            machine.request_save(&mut step);
        }
        if switched {
            step.outs.push(RemoteOut::PersistReplica);
        }
        step.outs.push(RemoteOut::PhoneName(phone_name));

        match credentials {
            Some(credentials) => {
                step.outs.push(RemoteOut::Pairing(PairingUpdate::Reaching {
                    address: credentials.address.clone(),
                }));
                if unsent > 0 {
                    step.outs.push(unsent_changed());
                }
                machine.run_session(
                    &SessionInput::Boot { credentials },
                    &mut step,
                );
            }
            None => {
                step.outs.push(RemoteOut::StartPairing(PairStep::Welcome));
            }
        }
        machine.restore_client_operations(&mut step);
        machine.flush(&mut step);
        machine.settle(&mut step);

        (machine, step)
    }

    /// Current `(pairing_state, session_state)` pair (compare via `.state()`).
    pub fn state(&self) -> (&PairingState, &SessionState) {
        (self.pairing.state(), self.session.state())
    }

    /// Current `statig` state of the pairing flow.
    pub fn pairing_state(&self) -> &PairingState {
        self.pairing.state()
    }

    /// Current `statig` state of the session lifecycle.
    pub fn session_state(&self) -> &SessionState {
        self.session.state()
    }

    /// Current pairing generation counter (`0` before any pairing attempt).
    pub fn pairing_gen(&self) -> u64 {
        self.pairing.inner().generation
    }

    /// Current session generation counter (`0` before any session starts).
    pub fn session_gen(&self) -> u64 {
        self.session.inner().generation
    }

    /// Durable outbox tracking unacknowledged requests and stable [`ReplicaId`].
    pub fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    /// What the machine knows of stored and sent outbox requests.
    pub fn durability(&self) -> &OutboxDurability {
        &self.durability
    }

    pub fn save_retry_generation(&self) -> u64 {
        self.durability.retry_generation
    }

    /// Active paired [`Credentials`], if paired.
    pub fn credentials(&self) -> Option<&Credentials> {
        match self.session.state() {
            SessionState::Unpaired {} => None,
            SessionState::Connecting { credentials, .. }
            | SessionState::Connected { credentials, .. }
            | SessionState::BackingOff { credentials, .. } => Some(credentials),
        }
    }

    /// Active live connection id if currently in `SessionState::Connected`.
    pub fn active_connection(&self) -> Option<u64> {
        match self.session.state() {
            SessionState::Connected { conn_id, .. } => Some(*conn_id),
            _ => None,
        }
    }

    pub fn active_client_services(&self) -> Option<ClientServices> {
        let (conn_id, services) = self.client_services?;
        (self.active_connection() == Some(conn_id)).then_some(services)
    }

    pub fn client_operation_state(
        &self,
        id: OperationId,
    ) -> Option<&OperationState> {
        self.operations.get(id).map(|entry| entry.state())
    }

    /// Consecutive failed `resume` attempts in the current session (`0` when
    /// unpaired or connected).
    pub fn consecutive_failures(&self) -> u32 {
        match self.session.state() {
            SessionState::Unpaired {} => 0,
            SessionState::Connecting { failures, .. }
            | SessionState::Connected { failures, .. }
            | SessionState::BackingOff { failures, .. } => *failures,
        }
    }

    /// Highest applied [`FeedCursor`] in the current session, if any.
    pub fn last_cursor(&self) -> Option<FeedCursor> {
        match self.session.state() {
            SessionState::Unpaired {} => None,
            SessionState::Connecting { last_seq, .. }
            | SessionState::Connected { last_seq, .. }
            | SessionState::BackingOff { last_seq, .. } => *last_seq,
        }
    }

    /// What waits for the computer, oldest first, as the phone's Outbox
    /// lists it (ADR 0081).
    pub fn waiting(&self) -> Vec<Waiting> {
        self.outbox
            .entries()
            .map(|(id, body)| {
                let (what, run) = if self.outbox.is_client_delivery(id) {
                    ("Update project record".to_owned(), None)
                } else {
                    heiko_remote::wire::decode::<PhoneUp>(body.as_slice())
                        .map_or_else(
                            |_| {
                                ("A request heiko cannot read".to_owned(), None)
                            },
                            |up| up.what(),
                        )
                };
                Waiting {
                    id,
                    what,
                    run,
                    sends: self.sends.get(&id).copied().unwrap_or(0),
                }
            })
            .collect()
    }

    /// Counts the requests `step` sends, forgets those no longer
    /// waiting, and fills in its outbox updates with what waits now.
    fn settle(&mut self, step: &mut MachineStep) {
        for command in &step.commands {
            if let DriverCommand::SendUps { ups: frames, .. } = command {
                for frame in frames {
                    if let Up::Up { id, .. } = frame {
                        *self.sends.entry(*id).or_default() += 1;
                    }
                }
            }
        }
        let outbox = &self.outbox;
        self.sends.retain(|id, _| {
            outbox.entries().any(|(waiting, _)| waiting == *id)
        });
        let sent = step
            .commands
            .iter()
            .any(|command| matches!(command, DriverCommand::SendUps { .. }));
        let mut changed = step.outs.iter().any(|out| {
            matches!(out, RemoteOut::Pairing(PairingUpdate::Unsent(_)))
        });
        if sent && !changed {
            // Sends are counted when stored requests go out, which may be
            // a step after they were made: tell the outbox view the counts.
            step.outs.push(unsent_changed());
            changed = true;
        }
        if changed {
            let waiting = self.waiting();
            for out in &mut step.outs {
                if let RemoteOut::Pairing(PairingUpdate::Unsent(list)) = out {
                    list.clone_from(&waiting);
                }
            }
        }
    }

    /// Advances the state machine synchronously by one [`MachineEvent`],
    /// returning ordered [`RemoteOut`]s and [`DriverCommand`]s.
    pub fn handle(&mut self, event: MachineEvent) -> MachineStep {
        let before = self
            .active_connection()
            .filter(|_| self.active_client_services().is_some());
        let mut step = self.step(event);
        self.settle(&mut step);
        if before.is_some() && before != self.active_connection() {
            step.outs.push(RemoteOut::LegacyPageDisconnected);
        }
        step
    }

    fn step(&mut self, event: MachineEvent) -> MachineStep {
        let mut step = MachineStep::default();
        let restore = matches!(
            &event,
            MachineEvent::ClientSubmit { .. }
                | MachineEvent::PairFinished { .. }
                | MachineEvent::Forget
                | MachineEvent::SessionConnected { .. }
                | MachineEvent::SessionConnectFailed { .. }
                | MachineEvent::SessionDown {
                    down: Down::Ack { .. },
                    ..
                }
        );
        match event {
            MachineEvent::Workspace(WorkspaceEvent::Pair(request)) => {
                match request {
                    PairRequest::Scan => {
                        self.run_pairing(&PairingInput::Scan, &mut step);
                    }
                    PairRequest::Typed { address, secret } => {
                        self.run_pairing(
                            &PairingInput::Typed { address, secret },
                            &mut step,
                        );
                    }
                    PairRequest::Trust(fingerprint) => {
                        self.run_pairing(
                            &PairingInput::Trust(fingerprint),
                            &mut step,
                        );
                    }
                    PairRequest::Name(name) => {
                        self.queue_up(PhoneUp::Name(name), true, &mut step);
                    }
                    PairRequest::Retry => {
                        self.run_session(&SessionInput::Retry, &mut step);
                    }
                    PairRequest::Discard(id) => {
                        if let Some(scope) = self.operations_scope.clone()
                            && let Some(operation) =
                                self.outbox.discard_client_delivery(&scope, id)
                        {
                            self.client_discarded(scope, operation, &mut step);
                        } else if self.outbox.discard(id) {
                            self.request_save(&mut step);
                        }
                        step.outs.push(unsent_changed());
                    }
                    PairRequest::Client {
                        scope,
                        operation,
                        action,
                    } => {
                        self.client_action(scope, operation, action, &mut step);
                    }
                    PairRequest::Cancel => {
                        self.run_pairing(&PairingInput::Cancel, &mut step);
                    }
                }
            }
            MachineEvent::Workspace(ws_event) => {
                if !ws_event.from_phone() {
                    return step;
                }
                if ws_event.class_a_stamp().is_some() {
                    step.outs.push(RemoteOut::PersistReplica);
                }
                self.queue_up(PhoneUp::Event(ws_event), true, &mut step);
            }
            MachineEvent::SendUp(up) => {
                let emit_unsent = !up.is_ephemeral();
                self.queue_up(up, emit_unsent, &mut step);
            }
            MachineEvent::ClientSubmit {
                scope,
                package,
                operation,
            } => {
                if self.operations_scope.as_ref() != Some(&scope) {
                    return step;
                }
                if let Err(reason) =
                    self.queue_client(package, operation, &mut step)
                {
                    step.outs.push(RemoteOut::Alert {
                        title: "Could not queue this change".to_owned(),
                        message: reason,
                    });
                }
            }
            MachineEvent::ClientObserved(observation) => {
                self.client_observed(&observation, &mut step);
            }
            MachineEvent::LegacyPage { scope, request } => {
                let correlation = match &request {
                    legacy_page::Request::Bind { correlation, .. }
                    | legacy_page::Request::Invoke { correlation, .. } => {
                        *correlation
                    }
                };
                let connection = self.active_connection().filter(|_| {
                    !super::client_chunk::owns_correlation(correlation)
                        && self.active_client_services().is_some()
                        && self.operations_scope.as_ref() == Some(&scope)
                });
                if let Some(conn_id) = connection
                    && let Ok(body) = Payload::encode_wire(&request)
                {
                    step.commands.push(DriverCommand::SendEphemeral {
                        conn_id,
                        up: Up::Client { id: None, body },
                    });
                }
            }
            MachineEvent::ClientRead { scope, input } => {
                self.reads.input(&scope, input, &mut step);
            }
            MachineEvent::ReleaseChunk {
                id,
                scope,
                notice,
                request,
            } => {
                let connection = self.active_connection().filter(|_| {
                    self.active_client_services() == Some(ClientServices::V1)
                        && self.operations_scope.as_ref() == Some(&scope)
                });
                self.release_chunks
                    .start(id, connection, scope, notice, request, &mut step);
            }
            MachineEvent::CancelReleaseChunk { id } => {
                self.release_chunks.cancel(id, &mut step)
            }
            MachineEvent::ClientReadExpired { conn_id, token } => {
                self.reads.expire(conn_id, token, &mut step);
            }
            MachineEvent::ClientReply {
                conn_id,
                correlation,
                body,
            } => {
                if self.active_connection() != Some(conn_id)
                    || self.active_client_services().is_none()
                {
                    return step;
                }
                if super::client_chunk::owns_correlation(correlation) {
                    self.release_chunks.receive(
                        conn_id,
                        self.operations_scope.as_ref(),
                        correlation,
                        body,
                        &mut step,
                    );
                } else if let Ok(reply) = body.decode::<legacy_page::Reply>() {
                    step.outs.push(RemoteOut::LegacyPageReply {
                        correlation,
                        reply: Box::new(reply),
                    });
                } else if let Ok(reply) = body.decode::<ClientReadReply>() {
                    if let Some(((package, pin), page)) = self.reads.answer(
                        conn_id,
                        correlation,
                        reply,
                        &mut step,
                    ) {
                        self.client_page_observed(
                            package, &pin, &page, &mut step,
                        );
                    }
                } else {
                    self.client_reply(conn_id, correlation, body, &mut step);
                }
            }
            MachineEvent::ClientLookupReady { conn_id, token } => {
                if self.active_connection() != Some(conn_id)
                    || !self.lookup.expire(conn_id, token)
                {
                    return step;
                }
            }
            MachineEvent::Forget => {
                self.run_pairing(&PairingInput::Forget, &mut step);
                self.run_session(&SessionInput::Forget, &mut step);
                step.commands.push(DriverCommand::DeleteCredentials);
                step.commands.push(DriverCommand::DeleteReplica);
                self.outbox.taken(u64::MAX);
                self.outbox.clear_client_scope();
                self.client_services = None;
                self.request_save(&mut step);
                step.outs.push(RemoteOut::ResetCrdt);
                step.outs.push(RemoteOut::PersistReplica);
                step.outs.push(unsent_changed());
                step.outs.push(RemoteOut::StartPairing(PairStep::Welcome));
            }
            MachineEvent::ScanFinished { from, result } => {
                self.run_pairing(
                    &PairingInput::ScanFinished { from, result },
                    &mut step,
                );
            }
            MachineEvent::ProbeFinished { from, result } => {
                self.run_pairing(
                    &PairingInput::ProbeFinished { from, result },
                    &mut step,
                );
            }
            MachineEvent::PairFinished { from, result } => {
                if let Some(paired) = self.run_pairing(
                    &PairingInput::PairFinished { from, result },
                    &mut step,
                ) {
                    self.run_session(
                        &SessionInput::ActivatePaired { paired },
                        &mut step,
                    );
                }
            }
            MachineEvent::SessionConnected {
                from,
                conn_id,
                executed,
            } => {
                self.run_session(
                    &SessionInput::Connected {
                        from,
                        conn_id,
                        executed,
                    },
                    &mut step,
                );
            }
            MachineEvent::SessionCapabilities { conn_id, services } => {
                if self.active_connection() != Some(conn_id) {
                    return step;
                }
                let Some(scope) = self.credentials().map(ClientScope::from)
                else {
                    return step;
                };
                self.client_services =
                    services.map(|service| (conn_id, service));
                if self.outbox.note_client_services(&scope, services) {
                    self.request_save(&mut step);
                }
                self.flush(&mut step);
            }
            MachineEvent::SessionConnectFailed { from, failure } => {
                self.run_session(
                    &SessionInput::ConnectFailed { from, failure },
                    &mut step,
                );
            }
            MachineEvent::SessionDown { from, cursor, down } => {
                self.run_session(
                    &SessionInput::Down { from, cursor, down },
                    &mut step,
                );
            }
            MachineEvent::SessionDisconnected { from } => {
                self.run_session(
                    &SessionInput::Disconnected { from },
                    &mut step,
                );
            }
            MachineEvent::SessionRetryReady { from } => {
                self.run_session(&SessionInput::RetryReady { from }, &mut step);
            }
            MachineEvent::OutboxSaved { save, result } => {
                self.on_saved(save, result, &mut step);
            }
            MachineEvent::OutboxRetryReady { generation } => {
                if generation != self.durability.retry_generation {
                    return step;
                }
                self.durability.retry_waiting = false;
                if self.durability.failures > 0
                    && self.durability.in_flight.is_empty()
                {
                    self.request_save(&mut step);
                }
            }
        }
        if restore {
            self.restore_client_operations(&mut step);
        }
        self.flush(&mut step);
        self.advance_client_lookups(&mut step);
        let connection = self
            .active_connection()
            .filter(|_| self.active_client_services().is_some());
        let release_connection = connection.filter(|_| {
            self.active_client_services() == Some(ClientServices::V1)
        });
        self.release_chunks.disconnect_unless(
            release_connection,
            self.operations_scope.as_ref(),
            &mut step,
        );
        let release_peer =
            release_connection.zip(self.operations_scope.clone());
        if self.release_connection != release_peer {
            step.outs
                .push(RemoteOut::ClientReleaseConnection(release_peer.clone()));
            self.release_connection = release_peer;
        }
        self.reads.connect(connection, &mut step);
        self.reads.flush(&mut step);
        step
    }

    fn restore_client_operations(&mut self, step: &mut MachineStep) {
        let scope = self.credentials().map(ClientScope::from);
        if self.operations_scope != scope {
            self.operations = Operations::default();
            self.lookup.reset();
            self.reads.set_scope(scope.clone());
            self.durability.retry_generation += 1;
            self.durability.failures = 0;
            self.durability.retry_waiting = false;
            step.outs.push(RemoteOut::ClientScopeChanged(scope.clone()));
            self.operations_scope = scope;
        }
        let Some(scope) = &self.operations_scope else {
            return;
        };
        for record in self.outbox.client_operations(scope) {
            let origin = Origin {
                host: scope.host.to_string(),
                principal: scope.pairing.clone(),
                package: record.package.clone(),
            };
            let before = self
                .operations
                .get(record.id)
                .map(|entry| entry.state().clone());
            if before.is_none()
                && let Some(frozen) = record.frozen()
            {
                self.operations.submit(origin.clone(), &frozen, None);
            }
            if record.delivery_confirmed() {
                self.operations.acknowledge(&origin, record.id);
            }
            if let Some(outcome) =
                record.outcome.clone().and_then(status_outcome)
            {
                self.operations.answer(&origin, record.id, outcome);
            }
            if let Some(entry) = self.operations.get(record.id)
                && Some(entry.state()) != before.as_ref()
            {
                self.emit_client_notice(record.id, record.dot().counter, step);
            }
        }
    }

    fn emit_client_notice(
        &self,
        id: OperationId,
        delivery: u64,
        step: &mut MachineStep,
    ) {
        if let Some(entry) = self.operations.get(id) {
            step.outs.push(RemoteOut::ClientOperation {
                origin: entry.submission.origin.clone(),
                notice: Notice {
                    id,
                    delivery,
                    target: entry.submission.target.clone(),
                    state: entry.state().clone(),
                },
            });
            if let Some(scope) = &self.operations_scope
                && let Some(saved) = self
                    .operations
                    .confirmed_form_save(&entry.submission.origin, id)
            {
                step.outs.push(RemoteOut::ClientFormSaved {
                    scope: scope.clone(),
                    saved,
                });
            }
        }
    }

    fn client_action(
        &mut self,
        scope: ClientScope,
        id: OperationId,
        action: ClientAction,
        step: &mut MachineStep,
    ) {
        if self.operations_scope.as_ref() != Some(&scope)
            || !self
                .operations
                .get(id)
                .is_some_and(|entry| action.allowed(entry.state()))
        {
            return;
        }
        match action {
            ClientAction::Lookup => self.lookup.request(id),
            ClientAction::Discard => {
                let delivery = self
                    .outbox
                    .client_operations(&scope)
                    .find(|record| record.id == id)
                    .map(|record| record.dot().counter);
                if let Some(delivery) = delivery
                    && let Some(operation) =
                        self.outbox.discard_client_delivery(&scope, delivery)
                {
                    self.client_discarded(scope, operation, step);
                    step.outs.push(unsent_changed());
                }
            }
        }
    }

    fn client_discarded(
        &mut self,
        scope: ClientScope,
        operation: OperationId,
        step: &mut MachineStep,
    ) {
        self.operations.discard(operation);
        self.lookup.discard(operation);
        if let Some(saved) = &mut self.durability.saved_terminal {
            saved.pending.remove(&operation);
        }
        self.request_save(step);
        step.outs
            .push(RemoteOut::ClientOperationDiscarded { scope, operation });
    }

    fn advance_client_lookups(&mut self, step: &mut MachineStep) {
        let connection = self
            .active_connection()
            .filter(|_| self.active_client_services().is_some());
        self.lookup.connect(connection);
        let Some(conn_id) = connection else { return };
        let Some(scope) = &self.operations_scope else {
            return;
        };
        let durable = self
            .durability
            .saved_terminal
            .as_ref()
            .filter(|point| &point.scope == scope);
        let (requests, retry) =
            self.lookup.ask(self.outbox.client_operations(scope), |id| {
                durable.is_some_and(|point| point.pending.contains(&id))
            });
        for request in requests {
            if let Ok(body) = Payload::encode_wire(&request) {
                step.commands.push(DriverCommand::SendEphemeral {
                    conn_id,
                    up: Up::Client { id: None, body },
                });
            }
        }
        if let Some(retry) = retry {
            step.commands.push(DriverCommand::WaitClientLookup {
                conn_id,
                token: retry.token,
                delay: retry.delay,
            });
        }
    }

    fn client_reply(
        &mut self,
        conn_id: u64,
        correlation: u64,
        body: Payload,
        step: &mut MachineStep,
    ) {
        let Ok(reply) = body.decode::<ClientStatusReply>() else {
            if let Ok(reply) = body.decode::<ClientConsumedReply>() {
                self.client_consumed(conn_id, correlation, reply, step);
            }
            return;
        };
        if !self.lookup.answer(
            conn_id,
            correlation,
            Work::Lookup,
            reply.operation,
            &reply.project,
        ) {
            return;
        }
        let ClientStatus::Report { status } = reply.answer else {
            return;
        };
        let Some(outcome) = status_outcome(status.clone()) else {
            return;
        };
        let Some(scope) = &self.operations_scope else {
            return;
        };
        let Some(entry) = self.operations.get(reply.operation) else {
            return;
        };
        let origin = entry.submission.origin.clone();
        let before = entry.state().clone();
        self.operations.review(&origin, reply.operation, outcome);
        let after = self
            .operations
            .get(reply.operation)
            .expect("an answered operation remains tracked")
            .state();
        if *after == before {
            return;
        }
        if matches!(
            after,
            OperationState::AppliedAwaitingRefresh(_)
                | OperationState::Complete(_)
                | OperationState::Conflict(_)
        ) {
            let target = &self
                .operations
                .get(reply.operation)
                .expect("answered operation")
                .submission
                .target;
            self.reads.changed_target(target, step);
        }
        if let Some(record) = self
            .outbox
            .client_operations(scope)
            .find(|record| record.id == reply.operation)
        {
            self.emit_client_notice(
                reply.operation,
                record.dot().counter,
                step,
            );
        }
        self.lookup.terminal(reply.operation, Work::Lookup);
        if self
            .outbox
            .record_client_outcome(scope, reply.operation, status)
        {
            self.request_save(step);
        }
    }

    fn client_consumed(
        &mut self,
        conn_id: u64,
        correlation: u64,
        reply: ClientConsumedReply,
        step: &mut MachineStep,
    ) {
        if !self.lookup.answer(
            conn_id,
            correlation,
            Work::Consume,
            reply.operation,
            &reply.project,
        ) || !reply.consumed
        {
            return;
        }
        let Some(scope) = &self.operations_scope else {
            return;
        };
        if self
            .outbox
            .confirm_client_consumption(scope, reply.operation)
        {
            self.lookup.terminal(reply.operation, Work::Consume);
            self.request_save(step);
        }
    }

    fn client_page_observed(
        &mut self,
        package: PackageId,
        pin: &str,
        page: &Page,
        step: &mut MachineStep,
    ) {
        let scope = &page.key().scope;
        let origin = Origin {
            host: scope.host.clone(),
            principal: scope.principal.clone(),
            package,
        };
        let observations: Vec<_> = self
            .operations
            .states()
            .filter_map(|(id, entry)| {
                let target = &entry.submission.target;
                if entry.submission.origin != origin
                    || entry.submission.pin != pin
                    || target.project != scope.project
                    || target.provider != scope.provider
                    || target.service != scope.service
                {
                    return None;
                }
                let record = page
                    .rows()
                    .iter()
                    .find(|record| record.reference.id == target.record)?;
                let verified_after = (matches!(
                    entry.state(),
                    OperationState::AppliedAwaitingRefresh(_)
                ) && record.reference.revision
                    != entry.submission.base)
                    .then_some(id);
                Some(Observation {
                    origin: origin.clone(),
                    target: target.clone(),
                    revision: Some(record.reference.revision.clone()),
                    verified_after,
                })
            })
            .collect();
        for observation in observations {
            self.client_observed(&observation, step);
        }
    }

    fn client_observed(
        &mut self,
        observation: &Observation,
        step: &mut MachineStep,
    ) {
        let before = self
            .operations
            .states()
            .filter_map(|(id, entry)| {
                (entry.submission.origin == observation.origin
                    && entry.submission.target == observation.target)
                    .then(|| (id, entry.state().clone()))
            })
            .collect::<Vec<_>>();
        self.operations.observe(observation);
        for (operation, before) in before {
            if let Some(entry) = self.operations.get(operation)
                && *entry.state() != before
                && let Some(scope) = &self.operations_scope
                && let Some(record) = self
                    .outbox
                    .client_operations(scope)
                    .find(|record| record.id == operation)
            {
                self.emit_client_notice(operation, record.dot().counter, step);
            }
        }
    }

    /// Hands the current outbox to the driver to store.
    fn request_save(&mut self, step: &mut MachineStep) {
        self.durability.issued += 1;
        let save = SaveId(self.durability.issued);
        self.durability
            .in_flight
            .insert(save, SavePoint::snapshot(&self.outbox));
        step.commands.push(DriverCommand::SaveOutbox {
            save,
            snapshot: self.outbox.clone(),
        });
    }

    /// Settles every save up to `save`; a completion for no save in flight
    /// (duplicated, or covered by a newer one) changes nothing.
    fn on_saved(
        &mut self,
        save: SaveId,
        result: Result<(), String>,
        step: &mut MachineStep,
    ) {
        let Some(saved) = self.durability.in_flight.remove(&save) else {
            return;
        };
        self.durability.in_flight.retain(|id, _| *id > save);
        if saved.terminal.as_ref().map(|point| &point.scope)
            != self.operations_scope.as_ref()
        {
            return;
        }
        match result {
            Ok(()) => {
                self.durability.durable_last =
                    self.durability.durable_last.max(saved.last);
                self.durability.saved_terminal = saved.terminal;
                self.durability.failures = 0;
            }
            Err(error) => {
                self.durability.failures += 1;
                if self.durability.failures == 1 {
                    step.outs.push(RemoteOut::Alert {
                        title: "Could not save a change on this phone".into(),
                        message: format!(
                            "heiko keeps it and tries again before sending \
                             it: {error}"
                        ),
                    });
                }
                if !self.durability.retry_waiting {
                    self.durability.retry_waiting = true;
                    step.commands.push(DriverCommand::WaitSaveRetry {
                        generation: self.durability.retry_generation,
                        delay: retry_backoff(self.durability.failures),
                    });
                }
            }
        }
    }

    /// Sends, on the active connection, every stored request it was not
    /// sent yet, in order. Stops at the first request not stored, so no
    /// later one overtakes it.
    fn flush(&mut self, step: &mut MachineStep) {
        let Some(conn_id) = self.active_connection() else {
            return;
        };
        let floor = match self.durability.sent {
            Some((sent_conn, through)) if sent_conn == conn_id => through,
            _ => 0,
        };
        let durable = self.durability.durable_last;
        let can_send_clients =
            self.active_client_services() == Some(ClientServices::V1);
        let ups: Vec<Up> = self
            .outbox
            .pending()
            .filter(|up| up.id().is_some_and(|id| id > floor && id <= durable))
            .take_while(|up| {
                can_send_clients || !matches!(up, Up::Client { .. })
            })
            .collect();
        let through = ups.iter().filter_map(Up::id).max().unwrap_or(floor);
        self.durability.sent = Some((conn_id, through));
        if !ups.is_empty() {
            step.commands.push(DriverCommand::SendUps { conn_id, ups });
        }
    }

    fn run_pairing(
        &mut self,
        input: &PairingInput,
        step: &mut MachineStep,
    ) -> Option<PairedSession> {
        let mut ctx = PairingContext {
            phone_name: self.phone_name.clone(),
            replica: self.outbox.replica(),
            outs: Vec::new(),
            commands: Vec::new(),
            paired: None,
        };
        self.pairing.handle_with_context(input, &mut ctx);
        step.outs.extend(ctx.outs);
        step.commands.extend(ctx.commands);
        ctx.paired
    }

    fn run_session(&mut self, input: &SessionInput, step: &mut MachineStep) {
        let outbox = std::mem::replace(
            &mut self.outbox,
            Outbox::with_replica(ReplicaId::from_bytes([0; 16])),
        );
        let mut ctx = SessionContext {
            outbox,
            outs: Vec::new(),
            commands: Vec::new(),
            save: false,
        };
        self.session.handle_with_context(input, &mut ctx);
        self.outbox = ctx.outbox;
        step.outs.extend(ctx.outs);
        step.commands.extend(ctx.commands);
        if ctx.save {
            self.request_save(step);
        }
    }

    fn queue_up(
        &mut self,
        up: PhoneUp,
        emit_unsent: bool,
        step: &mut MachineStep,
    ) {
        let Some(body) = to_computer(&up) else {
            if emit_unsent {
                step.outs.push(unsent_changed());
            }
            return;
        };
        if up.is_ephemeral() {
            if let Some(conn_id) = self.active_connection() {
                step.commands.push(DriverCommand::SendEphemeral {
                    conn_id,
                    up: Up::Ephemeral { body },
                });
            }
            if emit_unsent {
                step.outs.push(unsent_changed());
            }
            return;
        }
        self.outbox.push(body);
        self.request_save(step);
        if emit_unsent {
            step.outs.push(unsent_changed());
        }
    }

    fn queue_client(
        &mut self,
        package: PackageId,
        operation: Frozen,
        step: &mut MachineStep,
    ) -> Result<(), String> {
        let scope = self.credentials().map(ClientScope::from).ok_or(
            "Pair this phone with the computer before submitting the change.",
        )?;
        let request = operation.request();
        let method = request.pin.commands.get(&request.method).ok_or(
            "This command is missing from the layout's service import.",
        )?;
        if self.active_connection().is_some() {
            if self.active_client_services() != Some(ClientServices::V1) {
                return Err("Reconnect to a computer that supports client service commands.".to_owned());
            }
        } else {
            if method.offline != OfflinePolicy::Queue {
                return Err(
                    "Connect to the computer to submit this change.".to_owned()
                );
            }
            if self.outbox.known_client_services(&scope)
                != Some(ClientServices::V1)
            {
                return Err("Connect once to confirm this computer can accept queued commands.".to_owned());
            }
        }
        self.outbox
            .push_client(&scope, package, &operation)
            .map_err(|error| error.to_string())?;
        self.request_save(step);
        step.outs.push(unsent_changed());
        Ok(())
    }
}
