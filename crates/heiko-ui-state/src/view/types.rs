//! Data shapes carried by [`RunView`](super::RunView): items, cards, totals,
//! context breakdown, limits, and stored timeline records.

use std::time::Duration;

use heiko_agent::{
    event::{LimitKind, RunEvent, StopReason},
    tool::RunId,
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use heiko_ui_data::diff::ChangeKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::RunView;

mod cbor_cow_str {
    use std::borrow::Cow;

    use minicbor::{Decoder, Encoder};

    pub fn encode<C, W: minicbor::encode::Write>(
        value: &str,
        e: &mut Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(value)?;
        Ok(())
    }

    pub fn decode<C>(
        d: &mut Decoder<'_>,
        _ctx: &mut C,
    ) -> Result<Cow<'static, str>, minicbor::decode::Error> {
        Ok(Cow::Owned(d.str()?.to_owned()))
    }
}

/// How a chat ended for good: what [`RunView::ending`] holds.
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
pub enum Ending {
    /// Its changes landed on `on`, its parent: `changes` of them.
    #[n(0)]
    Landed {
        #[n(0)]
        on: RunId,
        #[n(1)]
        changes: usize,
    },
    /// Its pull requests merged (or local bookmarks shipped) cleanly (ADR 0077).
    #[n(1)]
    Merged {
        #[n(0)]
        prs: usize,
    },
    /// It was dropped: its own changes were abandoned.
    #[n(2)]
    Dropped,
}

/// Where a run that works in several repositories stands in one of
/// them, as far as landing goes (ADR 0075): what
/// [`RunView::landings`] holds, one for each.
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
pub struct RepoLanding {
    #[n(0)]
    pub repo: heiko_ui_plugin::RepoId,
    /// The lines its work there adds and removes, as last worked out.
    #[n(1)]
    #[serde(default)]
    pub added: usize,
    #[n(2)]
    #[serde(default)]
    pub removed: usize,
    /// What landing it there would do, as last worked out; none when it
    /// has nothing to land there, or nobody looked yet.
    #[n(3)]
    #[serde(default)]
    pub forecast: Option<crate::attention::Forecast>,
    /// It landed there: how many changes.
    #[n(4)]
    #[serde(default)]
    pub landed: Option<usize>,
    /// Why its last landing there did not happen.
    #[n(5)]
    #[serde(default)]
    pub failed: Option<String>,
}

/// One run event, as the Events tab lists it.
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
pub struct LogLine {
    #[n(0)]
    pub turn: u32,
    #[cbor(n(1), with = "cbor_cow_str")]
    pub kind: std::borrow::Cow<'static, str>,
    #[n(2)]
    pub text: String,
}

/// How many events a run keeps for the Events tab.
pub(super) const LOG_LIMIT: usize = 200;

/// Where a run came from.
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
pub enum Origin {
    #[default]
    #[n(0)]
    Root,
    /// Forked from `from` at the checkpoint after `turn`.
    #[n(1)]
    Fork {
        #[n(0)]
        from: RunId,
        #[n(1)]
        turn: u32,
    },
    #[n(2)]
    SubAgent {
        #[n(0)]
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

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum RunStatus {
    /// Plugins are preparing the run; the session is not open yet.
    #[n(0)]
    Planning,
    #[n(1)]
    Running,
    #[n(2)]
    Finished(#[n(0)] StopReason),
    /// heiko closed while it ran: it stopped mid-turn, its files as the
    /// cut-off turn left them. Not live; it waits to be resumed. The
    /// sidebar reads it as "Interrupted · heiko closed".
    #[n(3)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Picture {
    #[n(0)]
    pub key: String,
    /// `image/png`, ...
    #[n(1)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Item {
    #[n(0)]
    User(#[n(0)] String),
    /// The images the person sent with the message before it, by
    /// reference: the bytes stay on the host ([`Picture`]).
    #[n(1)]
    Pictures(#[n(0)] Vec<Picture>),
    /// Assistant text; deltas append to the last one.
    #[n(2)]
    Text(#[n(0)] String),
    /// What the model reasoned, and how long it took once it ended: the
    /// seconds from asking the model to its first answer. A model that
    /// keeps its reasoning to itself leaves only the time.
    #[n(3)]
    Thinking {
        #[n(0)]
        text: String,
        #[n(1)]
        secs: Option<u64>,
    },
    /// Boxed: a card is the largest item by far.
    #[n(4)]
    Tool(#[n(0)] Box<ToolCard>),
    #[n(5)]
    Plugin(#[n(0)] PluginNote),
    /// A plugin's anchor: the plugin draws what goes here, at the
    /// transcript's point (ADR 0017).
    #[n(6)]
    Anchor {
        #[n(0)]
        plugin: String,
        #[n(1)]
        key: String,
        /// Who says what stands here, when the plugin draws for
        /// another: a Luau package's name.
        #[n(2)]
        #[serde(default)]
        by: Option<String>,
    },
    /// A child run's changes landed on this run (ADR 0009).
    #[n(7)]
    Landed(#[n(0)] LandedCard),
    /// A fork of this run finished and waits to land or be dropped.
    #[n(8)]
    ForkReady {
        #[n(0)]
        fork: RunId,
    },
    /// A message heiko sent to start a turn itself: resolving what a
    /// landing left in conflict (ADR 0014).
    #[n(9)]
    Heiko(#[n(0)] String),
    /// A plugin rewrote the context: the tokens before and after, when
    /// the run saw it, and what the plugin named it, to draw it. `idle`:
    /// it compacted the chat while it was idle, before its prompt cache
    /// lapsed.
    #[n(10)]
    Rewrite {
        #[n(0)]
        plugin: String,
        #[n(1)]
        tokens: Option<(u64, u64)>,
        #[n(2)]
        key: Option<String>,
        #[n(3)]
        idle: bool,
        #[n(4)]
        #[serde(default)]
        model_edited: bool,
    },
    #[n(11)]
    Retry {
        #[n(0)]
        attempt: u32,
        #[n(1)]
        delay: Duration,
        #[n(2)]
        error: String,
    },
    /// A turn ended here: the point a fork can start from.
    #[n(12)]
    TurnEnd {
        #[n(0)]
        turn: u32,
    },
    /// The run ended.
    #[n(13)]
    Stop {
        #[n(0)]
        stop: StopReason,
        #[n(1)]
        turns: u32,
        #[n(2)]
        tokens: u64,
        #[n(3)]
        cost: f64,
        #[n(4)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct LandedCard {
    #[n(0)]
    pub from: RunId,
    /// The child's title, as the run list called it.
    #[n(1)]
    pub title: String,
    /// Its changes on this run's stack, newest first.
    #[n(2)]
    pub changes: Vec<heiko_ui_plugin::vcs::ChangeInfo>,
    /// Paths left with conflict markers for this run's next turn.
    #[n(3)]
    pub conflicts: Vec<String>,
    /// heiko finished the landing at start, after closing in its middle.
    #[n(4)]
    #[serde(default)]
    pub recovered: bool,
    /// The chat went on after it landed (ADR 0034).
    #[n(5)]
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

mod cbor_arc {
    use std::sync::Arc;

    use minicbor::{Decode, Decoder, Encode, Encoder};

    pub fn encode<T: Encode<C>, C, W: minicbor::encode::Write>(
        value: &Arc<T>,
        e: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        T::encode(value.as_ref(), e, ctx)
    }

    pub fn decode<'b, T: Decode<'b, C>, C>(
        d: &mut Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Arc<T>, minicbor::decode::Error> {
        T::decode(d, ctx).map(Arc::new)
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
pub struct ToolCard {
    #[n(0)]
    pub call_id: String,
    #[n(1)]
    pub tool: String,
    /// The argument worth reading at a glance: a path, a command, a
    /// pattern.
    #[n(2)]
    pub summary: String,
    #[n(3)]
    pub state: ToolState,
    /// What the call sent and returned, for the tool's plugin to draw.
    /// Shared: cloning a card, and handing it to plugins, is cheap.
    #[cbor(n(4), with = "cbor_arc")]
    pub data: std::sync::Arc<CallData>,
    /// What a context rewrite left of the call, when it dropped some.
    #[n(5)]
    pub dropped: Option<Dropped>,
    /// What a plugin cut from the call's result, when it did.
    /// Boxed: most cards have none, and it is the card's largest part.
    #[n(6)]
    pub cut: Option<Box<OutputCut>>,
    /// Characters the call's arguments and result take in the context.
    #[n(7)]
    pub size: usize,
    /// Plugins' anchors on the card, as `(plugin, key)`, in the order
    /// they came: what a plugin draws at the card's points.
    #[n(8)]
    #[serde(default)]
    pub anchors: Vec<(String, String)>,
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
pub enum ToolState {
    #[n(0)]
    Running,
    #[n(1)]
    Done {
        #[n(0)]
        summary: Option<String>,
    },
    #[n(2)]
    Failed(#[n(0)] String),
    /// A plugin refused the call. The reason went back to the model.
    #[n(3)]
    Blocked {
        #[n(0)]
        plugin: String,
        #[n(1)]
        reason: String,
    },
    /// The call ran, but a plugin wants a person to look at it.
    #[n(4)]
    Flagged {
        #[n(0)]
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
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PluginNote {
    #[n(0)]
    pub plugin: String,
    #[n(1)]
    pub text: String,
    /// Cost, latency or confidence, in small print.
    #[n(2)]
    pub detail: Option<String>,
    #[n(3)]
    pub tone: Tone,
}

use heiko_ui_data::{diff::DiffLine, theme::Tone};
use heiko_ui_plugin::{CallData, Dropped, OutputCut, PlanField, PluginStatus};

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
pub struct Limits {
    #[n(0)]
    pub max_turns: Option<u32>,
    #[n(1)]
    pub max_tokens: Option<u64>,
    #[n(2)]
    pub timeout: Option<Duration>,
    #[n(3)]
    pub elapsed: Duration,
}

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
pub struct Totals {
    #[n(0)]
    pub tokens: u64,
    #[n(1)]
    pub cost: f64,
    /// Charged by plugins; part of `cost`.
    #[n(2)]
    pub plugin_cost: f64,
}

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
pub struct ContextWindow {
    #[n(0)]
    pub used: u64,
    #[n(1)]
    pub window: Option<u64>,
    /// The size before the last rewrite, while it is worth showing.
    #[n(2)]
    pub before: Option<u64>,
}

/// What fills the context, estimated at four characters a token and
/// scaled to the model's own count ([`ContextWindow::used`]).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ContextParts {
    /// What the transcript does not account for: the instructions, the
    /// tool definitions, and the reasoning the model carries between
    /// turns.
    #[n(0)]
    pub fixed: u64,
    /// What the person and the model wrote, tool calls included.
    #[n(1)]
    pub conversation: u64,
    /// What the tools returned.
    #[n(2)]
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

#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ChildRun {
    #[n(0)]
    pub id: RunId,
    #[n(1)]
    pub title: String,
    #[n(2)]
    pub kind: ChildKind,
    #[n(3)]
    pub status: RunStatus,
    /// The parent's tool call that started a live sub-agent.
    #[n(4)]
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

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum ChildKind {
    #[n(0)]
    SubAgent,
    #[n(1)]
    Fork,
}

/// How [`FileStat`] writes its kind. It had a kind of its own once,
/// written as a variant with no fields (`[index, []]` in CBOR, `Added`
/// in serde) where [`ChangeKind`] writes a bare index and `added`.
/// What is stored and what a paired phone sends still reads, so the
/// field keeps that form.
mod stat_kind {
    use heiko_ui_data::diff::ChangeKind;
    use minicbor::{Decoder, Encoder};
    use serde::{Deserialize, Serialize};

    /// The serde form, by serde's remote derive: `Serde::serialize`
    /// and `Serde::deserialize` read and write a [`ChangeKind`].
    #[derive(Serialize, Deserialize)]
    #[serde(remote = "ChangeKind", rename = "FileKind")]
    pub(super) enum Serde {
        Added,
        Modified,
        Removed,
    }

    pub(super) fn encode<C, W: minicbor::encode::Write>(
        kind: &ChangeKind,
        e: &mut Encoder<W>,
        _: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        let index: u32 = match kind {
            ChangeKind::Added => 0,
            ChangeKind::Modified => 1,
            ChangeKind::Removed => 2,
        };
        e.array(2)?.u32(index)?.array(0)?;
        Ok(())
    }

    pub(super) fn decode<C>(
        d: &mut Decoder<'_>,
        _: &mut C,
    ) -> Result<ChangeKind, minicbor::decode::Error> {
        if d.array()? != Some(2) {
            return Err(minicbor::decode::Error::message(
                "a file's kind is an index and its fields",
            ));
        }
        let kind = match d.u32()? {
            0 => ChangeKind::Added,
            1 => ChangeKind::Modified,
            2 => ChangeKind::Removed,
            other => {
                return Err(minicbor::decode::Error::unknown_variant(
                    other.into(),
                ));
            }
        };
        d.skip()?;
        Ok(kind)
    }
}

/// A changed file, with its line counts.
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
pub struct FileStat {
    #[n(0)]
    pub path: String,
    #[cbor(n(1), with = "stat_kind")]
    #[serde(with = "stat_kind::Serde")]
    pub kind: ChangeKind,
    #[n(2)]
    pub added: usize,
    #[n(3)]
    pub removed: usize,
}

/// A changed file and its diff.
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
pub struct FileChange {
    #[n(0)]
    pub stat: FileStat,
    #[n(1)]
    pub lines: Vec<DiffLine>,
    /// Each line's number in its own version of the file; none when
    /// whoever sent it did not say.
    #[n(2)]
    #[serde(default)]
    pub numbers: Vec<u32>,
}

/// The code of a run and one of its forks, side by side.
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
pub struct BranchCode {
    /// What the run changed after the fork point.
    #[n(0)]
    pub main: Vec<FileStat>,
    /// What the fork changed after the fork point.
    #[n(1)]
    pub fork: Vec<FileStat>,
    /// How the fork's code differs from the run's now, file by file.
    #[n(2)]
    pub between: Vec<FileChange>,
}

/// Where the code of a comparison is.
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
pub enum CodeState {
    #[n(0)]
    Loading,
    #[n(1)]
    Ready(#[n(0)] BranchCode),
    /// The host cannot say: no checkout, or the diff failed.
    #[n(2)]
    Unavailable(#[n(0)] String),
}

/// Anything that changes a [`RunView`]: a run event, or what the host
/// knows that no event carries yet.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum RunUpdate {
    #[n(0)]
    Event(#[n(0)] RunEvent),
    /// The user's message. Run events never carry it.
    #[n(1)]
    User(#[n(0)] String),
    #[n(2)]
    Plan(#[n(0)] Vec<PlanField>),
    #[n(3)]
    Plugins(#[n(0)] Vec<PluginStatus>),
    #[n(4)]
    Limits(#[n(0)] Limits),
}

impl From<RunEvent> for RunUpdate {
    fn from(event: RunEvent) -> Self {
        Self::Event(event)
    }
}

/// One entry of a stored run, in order: a message, or a record a
/// plugin kept.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum Stored {
    #[n(0)]
    Message(#[n(0)] Message),
    #[n(1)]
    Record {
        #[n(0)]
        plugin: String,
        #[cbor(n(1), with = "heiko_cbor_json")]
        body: Value,
    },
    /// A context rewrite, in place: the details the plugin gave it, the
    /// context's tokens before and after, when stored, and whether it
    /// compacted an idle chat.
    #[n(2)]
    Rewrite {
        #[n(0)]
        plugin: String,
        #[cbor(n(1), with = "heiko_cbor_json")]
        body: Value,
        #[n(2)]
        tokens: Option<(u64, u64)>,
        #[n(3)]
        idle: bool,
        #[n(4)]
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
