//! Data shapes carried by [`RunView`](super::RunView): items, cards, totals,
//! context breakdown, limits, and stored timeline records.

use std::time::Duration;

use heiko_agent::{
    event::{LimitKind, RunEvent, StopReason},
    tool::RunId,
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::RunView;

/// How a chat ended for good: what [`RunView::ending`] holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Ending {
    /// Its changes landed on `on`, its parent: `changes` of them.
    Landed { on: RunId, changes: usize },
    /// Its pull requests merged (or local bookmarks shipped) cleanly (ADR 0077).
    Merged { prs: usize },
    /// It was dropped: its own changes were abandoned.
    Dropped,
}

/// Where a run that works in several repositories stands in one of
/// them, as far as landing goes (ADR 0075): what
/// [`RunView::landings`] holds, one for each.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoLanding {
    pub repo: heiko_ui_plugin::RepoId,
    /// The lines its work there adds and removes, as last worked out.
    #[serde(default)]
    pub added: usize,
    #[serde(default)]
    pub removed: usize,
    /// What landing it there would do, as last worked out; none when it
    /// has nothing to land there, or nobody looked yet.
    #[serde(default)]
    pub forecast: Option<crate::attention::Forecast>,
    /// It landed there: how many changes.
    #[serde(default)]
    pub landed: Option<usize>,
    /// Why its last landing there did not happen.
    #[serde(default)]
    pub failed: Option<String>,
}

/// One run event, as the Events tab lists it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogLine {
    pub turn: u32,
    pub kind: std::borrow::Cow<'static, str>,
    pub text: String,
}

/// How many events a run keeps for the Events tab.
pub(super) const LOG_LIMIT: usize = 200;

/// Where a run came from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Origin {
    #[default]
    Root,
    /// Forked from `from` at the checkpoint after `turn`.
    Fork {
        from: RunId,
        turn: u32,
    },
    SubAgent {
        parent: RunId,
    },
}

impl Origin {
    pub fn parent(&self) -> Option<&RunId> {
        match self {
            Self::Root => None,
            Self::Fork { from, .. } => Some(from),
            Self::SubAgent { parent } => Some(parent),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RunStatus {
    /// Plugins are preparing the run; the session is not open yet.
    Planning,
    Running,
    Finished(StopReason),
    /// heiko closed while it ran: it stopped mid-turn, its files as the
    /// cut-off turn left them. Not live; it waits to be resumed. The
    /// sidebar reads it as "Interrupted · heiko closed".
    Interrupted,
}

impl RunStatus {
    pub fn is_live(&self) -> bool {
        matches!(self, Self::Planning | Self::Running)
    }
}

/// An image the person sent, as a transcript refers to it: by `key`,
/// the 256-bit BLAKE3 digest of its raw bytes (ADR 0072), which the host
/// and phone blob caches keep it under. An interface fetches the bytes
/// once (`WorkspaceEvent::Picture`) and caches them content-addressed on disk.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Picture {
    pub key: String,
    /// `image/png`, ...
    pub mime: String,
}

impl Picture {
    /// Content-addressed BLAKE3 key (64 lowercase hex digits) for raw `bytes`.
    pub fn key_for_bytes(bytes: &[u8]) -> String {
        heiko_crdt::canonical::hex_encode(&heiko_crdt::canonical::blake3_hash(
            bytes,
        ))
    }

    pub fn of(image: &heiko_ai::message::ImageContent) -> Self {
        use base64::{Engine as _, engine::general_purpose::STANDARD};
        let key = match STANDARD.decode(&image.data) {
            Ok(bytes) => Self::key_for_bytes(&bytes),
            Err(_) => Self::key_for_bytes(image.data.as_bytes()),
        };
        Self {
            key,
            mime: image.mime_type.clone(),
        }
    }

    /// Whether `key` could be a picture's: 64 lowercase hex digits, so
    /// it can never name a path.
    pub fn is_key(key: &str) -> bool {
        key.len() == 64
            && key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    }
}

/// The images in a user message.
pub fn pictures(content: &UserContent) -> Vec<Picture> {
    match content {
        UserContent::Text(_) => Vec::new(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .filter_map(|block| match block {
                InputBlock::Image(image) => Some(Picture::of(image)),
                InputBlock::Text(_) => None,
            })
            .collect(),
    }
}

/// One entry of the transcript, in the order it happened.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Item {
    User(String),
    /// The images the person sent with the message before it, by
    /// reference: the bytes stay on the host ([`Picture`]).
    Pictures(Vec<Picture>),
    /// Assistant text; deltas append to the last one.
    Text(String),
    /// What the model reasoned, and how long it took once it ended: the
    /// seconds from asking the model to its first answer. A model that
    /// keeps its reasoning to itself leaves only the time.
    Thinking {
        text: String,
        secs: Option<u64>,
    },
    /// Boxed: a card is the largest item by far.
    Tool(Box<ToolCard>),
    Plugin(PluginNote),
    /// A plugin's anchor: the plugin draws what goes here, at the
    /// transcript's point (ADR 0017).
    Anchor {
        plugin: String,
        key: String,
        /// Who says what stands here, when the plugin draws for
        /// another: a Luau package's name.
        #[serde(default)]
        by: Option<String>,
    },
    /// A child run's changes landed on this run (ADR 0009).
    Landed(LandedCard),
    /// A fork of this run finished and waits to land or be dropped.
    ForkReady {
        fork: RunId,
    },
    /// A message heiko sent to start a turn itself: resolving what a
    /// landing left in conflict (ADR 0014).
    Heiko(String),
    /// A plugin rewrote the context: the tokens before and after, when
    /// the run saw it, and what the plugin named it, to draw it. `idle`:
    /// it compacted the chat while it was idle, before its prompt cache
    /// lapsed.
    Rewrite {
        plugin: String,
        tokens: Option<(u64, u64)>,
        key: Option<String>,
        idle: bool,
        #[serde(default)]
        model_edited: bool,
    },
    Retry {
        attempt: u32,
        delay: Duration,
        error: String,
    },
    /// A turn ended here: the point a fork can start from.
    TurnEnd {
        turn: u32,
    },
    /// The run ended.
    Stop {
        stop: StopReason,
        turns: u32,
        tokens: u64,
        cost: f64,
        plugin_cost: f64,
    },
}

/// The plugin name a landing's record is stored under.
pub const LANDING_RECORD: &str = "landing";

/// The plugin name of the record a dropped chat keeps: it was dropped,
/// and takes no more messages.
pub const DROPPED_RECORD: &str = "dropped";

/// The plugin name of the record stored as heiko starts a turn with a
/// message of its own (a report, an agent's events): `{ "prompt": … }`.
/// The message that follows with those words is heiko's, not the person's,
/// in a stored run as in a live one. One that tells of a call's later end
/// carries it, `{ "prompt": …, "ended": LaterEnd }`, and draws nothing: the
/// call's row says the end. One with no `prompt` only tells of the end,
/// which a call reported to the model already.
pub const HEIKO_MESSAGE_RECORD: &str = "heiko-message";

pub use heiko_ui_plugin::vcs::LandingRecord;

/// A child run that landed on this run: what it brought.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LandedCard {
    pub from: RunId,
    /// The child's title, as the run list called it.
    pub title: String,
    /// Its changes on this run's stack, newest first.
    pub changes: Vec<heiko_ui_plugin::vcs::ChangeInfo>,
    /// Paths left with conflict markers for this run's next turn.
    pub conflicts: Vec<String>,
    /// heiko finished the landing at start, after closing in its middle.
    #[serde(default)]
    pub recovered: bool,
    /// The chat went on after it landed (ADR 0034).
    #[serde(default)]
    pub kept: bool,
}

impl LandedCard {
    pub fn from_record(record: LandingRecord) -> Self {
        Self {
            from: RunId(record.from.into()),
            title: record.title,
            changes: record.landing.changes,
            conflicts: record.landing.conflicts,
            recovered: record.recovered,
            kept: record.kept,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCard {
    pub call_id: String,
    pub tool: String,
    /// The argument worth reading at a glance: a path, a command, a
    /// pattern.
    pub summary: String,
    pub state: ToolState,
    /// What the call sent and returned, for the tool's plugin to draw.
    /// Shared: cloning a card, and handing it to plugins, is cheap.
    pub data: std::sync::Arc<CallData>,
    /// What a context rewrite left of the call, when it dropped some.
    pub dropped: Option<Dropped>,
    /// What a plugin cut from the call's result, when it did.
    /// Boxed: most cards have none, and it is the card's largest part.
    pub cut: Option<Box<OutputCut>>,
    /// Characters the call's arguments and result take in the context.
    pub size: usize,
    /// Plugins' anchors on the card, as `(plugin, key)`, in the order
    /// they came: what a plugin draws at the card's points.
    #[serde(default)]
    pub anchors: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ToolState {
    Running,
    Done {
        summary: Option<String>,
    },
    Failed(String),
    /// A plugin refused the call. The reason went back to the model.
    Blocked {
        plugin: String,
        reason: String,
    },
    /// The call ran, but a plugin wants a person to look at it.
    Flagged {
        plugin: String,
    },
}

impl ToolCard {
    /// A running call's card, before it reports or finishes.
    pub fn new(
        call_id: impl Into<String>,
        tool: impl Into<String>,
        args: Value,
    ) -> Self {
        let summary = super::summarize_args(&args);
        Self {
            call_id: call_id.into(),
            tool: tool.into(),
            summary,
            state: ToolState::Running,
            data: std::sync::Arc::new(CallData {
                args,
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }
    }

    /// The arguments the model sent.
    pub fn args(&self) -> &Value {
        &self.data.args
    }

    /// The card of a call another call made (a script's), as its step
    /// lists it: drawn as a top-level call of its tool is.
    pub fn inner(call: &heiko_ui_plugin::step::Call) -> Self {
        use heiko_ui_plugin::step::Went;
        let state = match &call.went {
            Went::Running => ToolState::Running,
            Went::Done => ToolState::Done { summary: None },
            Went::Failed { error } => ToolState::Failed(error.clone()),
            Went::Stopped => ToolState::Failed("cancelled".into()),
            Went::Refused { by, reason } => ToolState::Blocked {
                plugin: by.clone(),
                reason: reason.clone(),
            },
            Went::Flagged { by } => ToolState::Flagged { plugin: by.clone() },
        };
        Self {
            call_id: call.id.clone(),
            tool: call.tool.clone(),
            summary: call.subject.clone(),
            state,
            data: std::sync::Arc::new(CallData {
                args: call.args.clone(),
                result: call.result.clone(),
                later: call.later.clone(),
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }
    }
}

/// A plugin speaking in the transcript. Lighter than a tool card, and
/// always named.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PluginNote {
    pub plugin: String,
    pub text: String,
    /// Cost, latency or confidence, in small print.
    pub detail: Option<String>,
    pub tone: Tone,
}

use heiko_ui_data::{diff::DiffLine, theme::Tone};
use heiko_ui_plugin::{CallData, Dropped, OutputCut, PlanField, PluginStatus};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Limits {
    pub max_turns: Option<u32>,
    pub max_tokens: Option<u64>,
    pub timeout: Option<Duration>,
    pub elapsed: Duration,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Totals {
    pub tokens: u64,
    pub cost: f64,
    /// Charged by plugins; part of `cost`.
    pub plugin_cost: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ContextWindow {
    pub used: u64,
    pub window: Option<u64>,
    /// The size before the last rewrite, while it is worth showing.
    pub before: Option<u64>,
}

/// What fills the context, estimated at four characters a token and
/// scaled to the model's own count ([`ContextWindow::used`]).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
pub struct ContextParts {
    /// What the transcript does not account for: the instructions, the
    /// tool definitions, and the reasoning the model carries between
    /// turns.
    pub fixed: u64,
    /// What the person and the model wrote, tool calls included.
    pub conversation: u64,
    /// What the tools returned.
    pub results: u64,
}

impl ContextParts {
    /// The parts in `used` tokens of context, from what `items` hold
    /// after the last rewrite that replaced them (pruning keeps them,
    /// marked).
    pub fn estimate(items: &[Item], used: u64) -> Self {
        let from = items
            .iter()
            .rposition(|item| {
                matches!(item, Item::Rewrite { plugin, .. }
                    if !crate::plugins::keeps_transcript(plugin))
            })
            .map_or(0, |at| at + 1);
        let tokens = |chars: usize| chars.div_ceil(4) as u64;
        let (mut conversation, mut results) = (0, 0);
        for item in &items[from..] {
            match item {
                Item::User(text) | Item::Text(text) => {
                    conversation += tokens(text.len())
                }
                Item::Tool(card) => {
                    let args = card.args().to_string().len();
                    match card.dropped {
                        Some(Dropped::Call) => {}
                        Some(Dropped::Result) => conversation += tokens(args),
                        _ => {
                            conversation += tokens(args);
                            results += tokens(card.size.saturating_sub(args));
                        }
                    }
                }
                _ => {}
            }
        }
        let seen = conversation + results;
        if seen > used {
            // The estimate runs over the model's count: share the count
            // out in proportion.
            let conversation = conversation * used / seen;
            return Self {
                fixed: 0,
                conversation,
                results: used - conversation,
            };
        }
        Self {
            fixed: used - seen,
            conversation,
            results,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChildRun {
    pub id: RunId,
    pub title: String,
    pub kind: ChildKind,
    pub status: RunStatus,
    /// The parent's tool call that started a live sub-agent.
    #[serde(default)]
    pub call: Option<String>,
}

impl ChildRun {
    /// `child` as its parent lists it: a sub-agent it started (by its
    /// call `call`), or a fork of it. Live and stored runs list them
    /// alike.
    pub fn of(child: &RunView, kind: ChildKind, call: Option<String>) -> Self {
        Self {
            id: child.id.clone(),
            title: child.title.clone(),
            kind,
            status: child.status.clone(),
            call,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChildKind {
    SubAgent,
    Fork,
}

/// How a file changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FileKind {
    Added,
    Modified,
    Removed,
}

impl FileKind {
    /// The letter `jj status` shows.
    pub fn letter(self) -> char {
        match self {
            Self::Added => 'A',
            Self::Modified => 'M',
            Self::Removed => 'D',
        }
    }
}

/// A changed file, with its line counts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStat {
    pub path: String,
    pub kind: FileKind,
    pub added: usize,
    pub removed: usize,
}

/// A changed file and its diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub stat: FileStat,
    pub lines: Vec<DiffLine>,
    /// Each line's number in its own version of the file; none when
    /// whoever sent it did not say.
    #[serde(default)]
    pub numbers: Vec<u32>,
}

/// The code of a run and one of its forks, side by side.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BranchCode {
    /// What the run changed after the fork point.
    pub main: Vec<FileStat>,
    /// What the fork changed after the fork point.
    pub fork: Vec<FileStat>,
    /// How the fork's code differs from the run's now, file by file.
    pub between: Vec<FileChange>,
}

/// Where the code of a comparison is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeState {
    Loading,
    Ready(BranchCode),
    /// The host cannot say: no checkout, or the diff failed.
    Unavailable(String),
}

/// Anything that changes a [`RunView`]: a run event, or what the host
/// knows that no event carries yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RunUpdate {
    Event(RunEvent),
    /// The user's message. Run events never carry it.
    User(String),
    Plan(Vec<PlanField>),
    Plugins(Vec<PluginStatus>),
    Limits(Limits),
}

impl From<RunEvent> for RunUpdate {
    fn from(event: RunEvent) -> Self {
        Self::Event(event)
    }
}

/// One entry of a stored run, in order: a message, or a record a
/// plugin kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Stored {
    Message(Message),
    Record {
        plugin: String,
        body: Value,
    },
    /// A context rewrite, in place: the details the plugin gave it, the
    /// context's tokens before and after, when stored, and whether it
    /// compacted an idle chat.
    Rewrite {
        plugin: String,
        body: Value,
        tokens: Option<(u64, u64)>,
        idle: bool,
        model_edited: bool,
    },
}

/// One limit, ready to draw.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meter {
    pub kind: LimitKind,
    pub label: &'static str,
    pub value: String,
    /// Used share, clamped to `0..=1`.
    pub share: f32,
}

impl Meter {
    pub(super) fn new(kind: LimitKind, value: String, share: f32) -> Self {
        let label = match kind {
            LimitKind::Turns => "Turns",
            LimitKind::Tokens => "Tokens",
            LimitKind::Time => "Time",
        };
        Self {
            kind,
            label,
            value,
            share: share.clamp(0.0, 1.0),
        }
    }
}

/// The text an `edit` or `write` call would add, for showing a call that
/// has not run yet.
pub fn proposed_text(args: &Value) -> Vec<String> {
    let edits = args
        .get("edits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|edit| edit.get("newText")?.as_str());
    let content = args.get("content").and_then(Value::as_str);
    edits
        .chain(content)
        .flat_map(str::lines)
        .map(str::to_owned)
        .collect()
}

/// What the user wrote in a user message. A run's first message carries
/// plugins' context (memory, for one) as text blocks before the input,
/// so the user's words are its last text block.
pub fn user_words(content: &UserContent) -> String {
    match content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => blocks
            .iter()
            .rev()
            .find_map(|block| match block {
                InputBlock::Text(text) => Some(text.text.clone()),
                InputBlock::Image(_) => None,
            })
            .unwrap_or_default(),
    }
}

pub(super) fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

pub(super) fn line_count(text: &str) -> Option<String> {
    match text.lines().count() {
        0 => None,
        1 => Some("1 line".into()),
        count => Some(format!("{count} lines")),
    }
}
