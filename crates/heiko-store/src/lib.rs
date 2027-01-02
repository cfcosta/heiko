//! Storage for sessions and their transcripts: what the agent loop
//! and plugins keep and read back, behind the [`Backend`] a host picks.
//!
//! See `docs/reference/storage.md`. The desktop's backend is SQLite
//! (`heiko-store-sqlite`); this crate holds only the shapes and the
//! interface, so what uses a store builds without a database driver.

use std::{error::Error, fmt::Debug, sync::Arc};

use async_trait::async_trait;
mod exchange;
mod transcript;
pub use exchange::{
    ClosedTurn,
    CompletedCall,
    Exchange,
    ExchangeError,
    ExchangeKind,
    Exchanges,
    PendingTools,
    ToolOutcome,
    Turn,
};
pub use heiko_identity::{OwnerId, RepoId, RequestId, SessionOrigin};
pub use heiko_messages::{Message, UserMessage};
use serde::{Deserialize, Serialize};
pub use transcript::{
    LastEdit,
    MessageId,
    Positions,
    Projection,
    Revision,
    Transcript,
    project,
};

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(Box<dyn Error + Send + Sync>),
    #[error("context archive failed: {0}")]
    Archive(#[source] Box<dyn Error + Send + Sync>),
    #[error("stored JSON is invalid: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unknown run {0}")]
    UnknownRun(String),
    #[error("run {0} is still running")]
    StillRunning(String),
    #[error("run {0} is no longer an unclaimed reservation")]
    NotReserved(String),
    #[error("run {0} already finished")]
    AlreadyFinished(String),
    #[error("run {0} changed while preparing a context edit")]
    StaleContext(String),
    #[error("retained run history is malformed: {0}")]
    CorruptHistory(String),
    #[error("run {0} is stored in a shape the store never writes")]
    CorruptRun(String),
}

impl From<ExchangeError> for StoreError {
    fn from(error: ExchangeError) -> Self {
        Self::CorruptHistory(error.to_string())
    }
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// One destination for a batch of entries and the costs they incurred.
/// The store checks an idle write inside the transaction so compaction
/// cannot race a resumed turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Append<'a> {
    /// Claim a reservation together with the first accepted input, or
    /// explicitly open an empty conversation. A failed batch leaves the
    /// reservation invisible to the host.
    Open {
        run: &'a str,
        origin: &'a SessionOrigin,
        request: RequestId,
    },
    Turn(&'a str),
    Idle(&'a str),
}

impl<'a> Append<'a> {
    pub fn run(self) -> &'a str {
        match self {
            Self::Open { run, .. } | Self::Turn(run) | Self::Idle(run) => run,
        }
    }
}

/// A store, shared: every clone reads and writes the same runs.
pub type Store = Arc<dyn Backend>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun<'a> {
    pub id: &'a str,
    pub agent: &'a str,
    pub model: &'a str,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, minicbor::Encode, minicbor::Decode,
)]
#[cbor(index_only)]
#[derive(Serialize, Deserialize)]
pub enum LimitKind {
    #[n(0)]
    Turns,
    #[n(1)]
    Tokens,
    #[n(2)]
    Time,
}

impl LimitKind {
    /// Every limit.
    pub const ALL: [Self; 3] = [Self::Turns, Self::Tokens, Self::Time];

    /// Short name used in records and reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Turns => "turns",
            Self::Tokens => "tokens",
            Self::Time => "time",
        }
    }
}

/// The result of a completed session turn. An interrupted process left
/// no result. A provider failure can preserve partial output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum Completion {
    Done {
        text: String,
    },
    Failed {
        error: String,
        partial: Option<String>,
    },
    Cancelled {
        text: String,
    },
    Limit {
        kind: LimitKind,
        text: String,
    },
    Interrupted {},
}

/// Captured while claiming a finished session. The caller can restore
/// the previous answer and model if setup fails before the first turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResumePoint {
    pub model: String,
    pub turns: u32,
    pub completion: Completion,
}

/// One append to the run log. Only plugin records and their rewrite
/// details have a plugin-defined JSON shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Message(Message),
    /// An atomic rewrite. The log keeps the inserted messages inside
    /// this row so replay cannot consume a subsequent user prompt.
    Context {
        plugin: String,
        edit: ContextEdit,
    },
    /// A record `plugin` keeps with the run. It is never part of the
    /// transcript; [`Backend::records`] reads it back, and
    /// [`Backend::timeline`] shows it in place.
    Plugin {
        plugin: String,
        body: String,
    },
}

/// The origin of one message in a working transcript. A retained
/// message refers to its position immediately before this edit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Keep(usize),
    Insert(Box<Message>),
}

impl Slot {
    pub fn insert(message: Message) -> Self {
        Self::Insert(Box::new(message))
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContextEdit {
    /// The effective log revision this edit addresses.
    pub base: Revision,
    pub slots: Vec<Slot>,
    pub details: serde_json::Value,
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub trigger: Trigger,
}

/// Why the context is offered for a rewrite.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, minicbor::Encode, minicbor::Decode,
)]
#[cbor(index_only)]
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// A turn ended, and the run goes on.
    #[n(0)]
    TurnEnd,
    /// Before a resumed session's first request. Its history may need
    /// to fit the window of a different model.
    #[n(1)]
    Start,
    /// The last request failed because the context was too long.
    #[n(2)]
    Overflow,
    /// Compact an idle session before its prompt cache expires.
    #[n(3)]
    Idle,
    /// Explicit edit requested by the model.
    #[n(4)]
    Model,
}

impl Trigger {
    /// The trigger's name, as a stored rewrite records it.
    pub fn name(self) -> &'static str {
        match self {
            Self::TurnEnd => "turn_end",
            Self::Start => "start",
            Self::Overflow => "overflow",
            Self::Idle => "idle",
            Self::Model => "model",
        }
    }
}

/// Token and cost totals added by one turn.
///
/// Token counts are unsigned and 32-bit: a turn never has negative or
/// billions of tokens, and the run totals, stored as SQLite's 64-bit
/// INTEGER, cannot overflow from any realistic number of turns.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TurnUsage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cost_usd: f64,
    /// Model turns the write ends: 1 for a turn's reply and results, 0
    /// for anything else.
    pub turns: u32,
}

/// One charge to a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spend {
    pub run: String,
    /// The id of the agent whose session it is.
    pub agent: Option<String>,
    pub title: Option<String>,
    /// Seconds since the epoch.
    pub at: i64,
    pub tokens: u64,
}

/// A run as stored.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub id: String,
    /// Standalone runs and reservations have no host session.
    pub origin: Option<SessionOrigin>,
    pub agent: String,
    pub model: String,
    /// Absent while a runner holds the session.
    pub completion: Option<Completion>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
    /// Model turns so far, across every time the run was resumed.
    pub turns: u32,
    /// A model's short name for the run, once one is written.
    pub title: Option<String>,
    /// The publication state owns the session's terminal outcome.
    pub publication: Option<String>,
    /// When the run started, as SQLite's `strftime` writes it
    /// (`2026-09-28T14:03:11.402Z`).
    pub created_at: String,
}

/// What one plugin charged to a run.
#[derive(Debug, Clone, PartialEq)]
pub struct PluginCost {
    pub plugin: String,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
}

/// What a query returned, as text.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Table {
    #[n(0)]
    pub columns: Vec<String>,
    #[n(1)]
    pub rows: Vec<Vec<String>>,
    /// There were more rows than the limit.
    #[n(2)]
    pub truncated: bool,
}

/// What a store does. Its methods are what a [`Store`] answers.
#[async_trait]
pub trait Backend: Debug + Send + Sync {
    /// Runs a query someone typed, such as History's query box, and
    /// returns at most `limit` rows, every value as text. The query only
    /// reads: the store refuses anything that would write. It is SQL from
    /// a person, not from heiko's code.
    async fn query(&self, sql: &str, limit: usize) -> Result<Table>;

    /// Records a new run with status `running`.
    async fn create_run(&self, run: &NewRun<'_>) -> Result<()>;

    /// Appends one turn's entries and adds its usage to the run's totals,
    /// in one write transaction: either all of it is stored or none.
    /// Returns the `seq` of the run's last entry afterwards, or -1 when
    /// the run has none.
    async fn append_turn(
        &self,
        run: &str,
        entries: &[Entry],
        usage: TurnUsage,
    ) -> Result<i64> {
        self.append(Append::Turn(run), entries, usage, &[]).await
    }

    /// [`Backend::append_turn`], with what each plugin charged among
    /// `usage`: added to the run's per-plugin costs in the same
    /// transaction. `usage` already counts it; `plugins` only says whose
    /// it is.
    async fn append(
        &self,
        target: Append<'_>,
        entries: &[Entry],
        usage: TurnUsage,
        plugins: &[(&str, TurnUsage)],
    ) -> Result<i64>;

    /// What each plugin charged to the run itself, by plugin name.
    async fn plugin_costs(&self, run: &str) -> Result<Vec<PluginCost>>;

    /// Books `usage` to `plugin` alone, outside any run: what its host
    /// half asked the person's model (ADR 0044). No run's totals count
    /// it; [`Backend::plugin_spend`] does.
    async fn charge_plugin(&self, plugin: &str, usage: TurnUsage)
    -> Result<()>;

    /// Each plugin's cost from `since` on (a time as
    /// [`RunRecord::created_at`] writes it), by plugin name: what it
    /// charged the runs started since, and what it spent outside any run
    /// since.
    async fn plugin_spend(&self, since: &str) -> Result<Vec<(String, f64)>>;

    /// The effective model input after context rewrites. Includes the
    /// latest rewrite marker and excludes private plugin records.
    async fn transcript(&self, run: &str) -> Result<Transcript>;

    /// The original first user message, including after compaction.
    async fn first_prompt(&self, run: &str) -> Result<Option<UserMessage>>;

    /// What happened, in order. Show the rewrite marker in place of its
    /// synthetic messages and keep the plugin records.
    async fn timeline(&self, run: &str) -> Result<Vec<Entry>>;

    /// Bodies of the plugin's records for this session in storage order.
    async fn records(&self, run: &str, plugin: &str) -> Result<Vec<String>> {
        Ok(self
            .plugin_entries(run, plugin)
            .await?
            .into_iter()
            .map(|(_, body)| body)
            .collect())
    }

    /// Finishes a running session once. Restoring a failed resume passes
    /// the model and completion captured together by `reopen_run`.
    async fn finish_run(
        &self,
        run: &str,
        model: &str,
        completion: &Completion,
    ) -> Result<()>;

    /// Marks every run still `running` as `interrupted`, and returns
    /// their ids, sorted: what a process finds as it opens a store the
    /// last one left, whose runs it no longer runs. Call it before any
    /// run starts. When they were last active stays as it was.
    async fn interrupt_running(&self) -> Result<Vec<String>>;

    /// Sorted IDs of host sessions still interrupted, including earlier
    /// restarts. Unclaimed reservations and standalone runs are excluded.
    async fn interrupted_sessions(&self) -> Result<Vec<String>>;

    /// Names the run `title`, in place of any name it had.
    async fn set_title(&self, run: &str, title: &str) -> Result<()>;

    /// Replaces the publication state in one write, independent of the transcript.
    async fn set_publication(&self, run: &str, publication: &str)
    -> Result<()>;

    /// Only sessions with a publication, including those outside the history page.
    async fn publications(&self) -> Result<Vec<(String, String)>>;

    /// Claims a finished session for `model` and returns its prior result
    /// from the same transaction. A second claimant sees `StillRunning`.
    async fn reopen_run(&self, run: &str, model: &str) -> Result<ResumePoint>;

    /// The run `run`, if the store has it.
    async fn run(&self, run: &str) -> Result<Option<RunRecord>>;

    /// Only a committed opening batch makes a launch discoverable.
    async fn launched(&self, request: RequestId) -> Result<Option<RunRecord>>;

    /// The latest `limit` host sessions in descending activity order.
    /// Standalone runs and unopened reservations never use a history slot.
    async fn recent_sessions(&self, limit: u32) -> Result<Vec<RunRecord>>;

    /// All stored runs, including unclaimed reservations and standalone runs.
    async fn retained_runs(&self) -> Result<Vec<RunRecord>>;

    /// All original message bodies in one run, including those hidden by a
    /// later context rewrite. Callers must inspect them as opaque JSON.
    async fn retention_entries(&self, run: &str) -> Result<Vec<(i64, String)>>;

    /// The session's records for `plugin` with their sequence numbers, oldest first.
    async fn plugin_entries(
        &self,
        run: &str,
        plugin: &str,
    ) -> Result<Vec<(i64, String)>>;

    /// All records for `plugin` by session, oldest first within each session.
    async fn plugin_entries_everywhere(
        &self,
        plugin: &str,
    ) -> Result<Vec<(String, String)>>;

    /// The tokens `owner` used across all its sessions from `since` on (a time as
    /// [`RunRecord::created_at`] writes it), input and output together:
    /// every write's, its turns', its compactions' and its plugins'
    /// charges.
    async fn tokens_since(&self, owner: OwnerId, since: &str) -> Result<u64>;

    /// What every session was charged from `since` on, oldest first.
    async fn spent_since(&self, since: &str) -> Result<Vec<Spend>>;
}
