//! Shared toolkit-free view DTOs used by both `heiko-ui-state` and plugin
//! [`crate::client_surface::ClientSurface`] implementations.

use std::{collections::BTreeMap, sync::Arc};

use heiko_agent::tool::RunId;
pub use heiko_ui_data::view::{Forecast, ToolState};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    CallData,
    Dropped,
    OutputCut,
    PluginValue,
    ProjectId,
    RepoId,
    summarize_args,
    vcs::{ChangeInfo, Landing, LandingRecord},
};

impl From<&Landing> for Forecast {
    fn from(landing: &Landing) -> Self {
        Self {
            changes: landing.changes.len(),
            conflicts: landing.conflicts.clone(),
        }
    }
}

/// Where a run that works in several repositories stands in one of
/// them, as far as landing goes (ADR 0075).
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
    pub repo: RepoId,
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
    pub forecast: Option<Forecast>,
    /// It landed there: how many changes.
    #[n(4)]
    #[serde(default)]
    pub landed: Option<usize>,
    /// Why its last landing there did not happen.
    #[n(5)]
    #[serde(default)]
    pub failed: Option<String>,
}

/// A child run that landed on this run: what it brought.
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
pub struct LandedCard {
    #[n(0)]
    pub from: RunId,
    /// The child's title, as the run list called it.
    #[n(1)]
    pub title: String,
    /// Its changes on this run's stack, newest first.
    #[n(2)]
    pub changes: Vec<ChangeInfo>,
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

/// A tool call card in a run transcript.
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
    pub data: Arc<CallData>,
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

impl ToolCard {
    /// A running call's card, before it reports or finishes.
    pub fn new(
        call_id: impl Into<String>,
        tool: impl Into<String>,
        args: Value,
    ) -> Self {
        let summary = summarize_args(&args);
        Self {
            call_id: call_id.into(),
            tool: tool.into(),
            summary,
            state: ToolState::Running,
            data: Arc::new(CallData {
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
    pub fn inner(call: &crate::step::Call) -> Self {
        use crate::step::Went;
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
            data: Arc::new(CallData {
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

/// A project (ADR 0075): what the switcher selects, the scope of every
/// plugin's data and pages, and what a run belongs to.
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
pub struct Project {
    /// Its own id, which a new name keeps: what a page, a store and the
    /// phone key on.
    #[n(0)]
    pub id: ProjectId,
    /// What the switcher calls it.
    #[n(1)]
    pub name: String,
    /// Its repositories, the home first. Each repository is in exactly
    /// one project.
    #[n(2)]
    pub repos: Vec<RepoId>,
    /// Each plugin's data for the project, by plugin
    /// (`UiPlugin::project_data`).
    #[n(3)]
    #[serde(default)]
    pub plugins: BTreeMap<String, PluginValue>,
    /// Removed from the switcher: its runs leave the sidebar and search,
    /// and History still lists them.
    #[n(4)]
    #[serde(default)]
    pub hidden: bool,
}

impl Project {
    pub fn new(
        id: impl Into<ProjectId>,
        name: impl Into<String>,
        repos: impl IntoIterator<Item = RepoId>,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            repos: repos.into_iter().collect(),
            ..Self::default()
        }
    }

    /// The letters on the project's square.
    pub fn letters(&self) -> String {
        letters_of(&self.name)
    }

    /// Reads this project's typed plugin data for `plugin`, if present.
    pub fn plugin_data<T>(&self, plugin: &str) -> Option<T>
    where
        T: Serialize
            + serde::de::DeserializeOwned
            + Default
            + Clone
            + Send
            + Sync
            + 'static,
    {
        self.plugins.get(plugin).map(|pv| pv.get::<T>().clone())
    }
}

/// The two letters a name's square shows.
pub fn letters_of(name: &str) -> String {
    let mut letters: String = name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect();
    if let Some(first) = letters.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    letters
}
