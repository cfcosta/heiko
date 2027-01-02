//! Applications that agents build and everyone uses (ADR 0096). No agent
//! owns one. A client can press a button on a particular page it saw, never
//! submit a command or substitute arguments for the ones the app attached to
//! that button.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
};

mod about;
mod company;
mod records;
mod sheet;
pub use about::{About, point_at, read_about, write_about};
pub use company::{Destination, Face, Lane, Lanes, Note};
pub use heiko_identity::AppId;
use heiko_identity::RequestId;
pub use records::{Change, MAX_CHANGES, Place, Seen, Step};
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use sheet::Sheet;

pub use super::authored::Edition;
use super::{AgentId, authored::Stamp};

/// Only the host knows which agent a command is from.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// What was said in the app's chat, before the message `before`.
    Chat {
        app: AppId,
        #[serde(default)]
        before: Option<u64>,
    },
    List {},
    Read {
        app: AppId,
    },
    Test(AppRevision),
    Publish(AppRevision),
    Press(Submit),
    Revert(Target),
}

/// A specific rendered view, invalidated on every write and daily refresh.
/// Code activation has its own identity so record edits preserve source drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ViewVersion(RequestId);

impl ViewVersion {
    pub fn fresh() -> Self {
        Self(RequestId::fresh())
    }
}

/// Both testing and publication reopen the exact on-disk draft.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppRevision {
    pub app: AppId,
    pub stamp: Stamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub app: AppId,
    pub version: ViewVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub target: Target,
    pub page: NonZeroU16,
    pub download: NonZeroU16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    pub target: Target,
    /// Ordinals start at one, as in the author's Luau.
    pub page: NonZeroU16,
    pub button: NonZeroU16,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldText>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct FieldText(String);

impl TryFrom<String> for FieldText {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 16 * 1024 {
            return Err("An app field exceeds 16 KiB");
        }
        Ok(Self(value))
    }
}

impl FieldText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(
    Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(try_from = "String")]
pub struct Label(String);

impl TryFrom<String> for Label {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        let text = text.trim();
        if text.is_empty()
            || text.len() > 120
            || text.contains(char::is_control)
        {
            return Err("Use one line of 1 to 120 bytes for an app label");
        }
        Ok(Self(text.into()))
    }
}

impl Label {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Plain,
    Primary,
    Ghost,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Tone {
    #[default]
    Neutral,
    Info,
    Good,
    Warn,
    Bad,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    Text,
    Number,
    Date,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChoiceStyle {
    #[default]
    Pills,
    Dropdown,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChartKind {
    #[default]
    Bar,
    HorizontalBar,
    Line,
    /// Upright bars beside each other, such as the days of a week.
    Columns,
}

/// Opaque app JSON stored under the collection, app and possibly a view
/// tree. Leave room for those wrappers under the JSON reader's depth limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct AppValue(Value);

impl TryFrom<Value> for AppValue {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        fn fits(value: &Value, left: usize) -> bool {
            match value {
                Value::Object(map) => {
                    left > 0 && map.values().all(|v| fits(v, left - 1))
                }
                Value::Array(list) => {
                    left > 0 && list.iter().all(|v| fits(v, left - 1))
                }
                _ => true,
            }
        }
        if !fits(&value, 64) {
            return Err("App data and arguments may nest at most 64 levels");
        }
        Ok(Self(value))
    }
}

impl AppValue {
    pub fn as_json(&self) -> &Value {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailRow {
    pub label: Label,
    pub value: Box<Piece>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardColumn {
    pub title: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<Label>,
    #[serde(default)]
    pub items: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartPoint {
    pub label: Label,
    pub value: f64,
    #[serde(default)]
    pub tone: Tone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimelineItem {
    pub date: Label,
    pub title: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<Label>,
    #[serde(default)]
    pub tone: Tone,
    /// The record the entry is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<Label>,
    #[serde(default)]
    pub children: Vec<Piece>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChoiceField {
    pub id: Label,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<Label>,
    pub options: Vec<Label>,
    #[serde(default)]
    pub initial: FieldText,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub style: ChoiceStyle,
    #[serde(default)]
    pub keep: bool,
}

/// A closed subset of `heiko.ui`. In particular an app cannot draw
/// links into other plugins, native slots, secret inputs or host actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case", deny_unknown_fields)]
pub enum Piece {
    Stack {
        children: Vec<Self>,
    },
    Row {
        children: Vec<Self>,
    },
    Card {
        children: Vec<Self>,
        /// The record the card is about, by a short stable key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record: Option<Label>,
    },
    Table {
        head: Vec<Label>,
        rows: Vec<Vec<Self>>,
        /// The record of each row, or none at all.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        records: Vec<Label>,
        #[serde(default)]
        sortable: bool,
        #[serde(default)]
        searchable: bool,
    },
    Text {
        text: String,
    },
    Prose {
        markdown: String,
    },
    Mono {
        text: String,
    },
    Code {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<Label>,
        text: String,
    },
    Heading {
        text: Label,
    },
    /// The first line of a page, in large type.
    Title {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<Face>,
    },
    /// One thing on a line of its own, with what can be done about it.
    Item {
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        face: Option<Face>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        /// Short words at the end of the line, such as a time.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        /// It stands out from the lines around it.
        #[serde(default)]
        card: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        record: Option<Label>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        children: Vec<Self>,
    },
    /// A choice as large as a card. The whole card is the button.
    Tile {
        label: Label,
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        faces: Vec<Face>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        notes: Vec<Note>,
        action: Label,
        #[serde(default)]
        args: AppValue,
    },
    Lanes(Lanes),
    /// Leads to a place in heiko.
    Open {
        label: Label,
        to: Destination,
        #[serde(default)]
        kind: Style,
    },
    Rule,
    Empty {
        text: String,
    },
    Badge {
        text: String,
        #[serde(default)]
        hot: bool,
    },
    Progress {
        value: u8,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        #[serde(default)]
        tone: Tone,
    },
    Alert {
        #[serde(default)]
        tone: Tone,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<Label>,
        text: String,
    },
    Metric {
        label: Label,
        value: Label,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<Label>,
        #[serde(default)]
        tone: Tone,
    },
    Details {
        rows: Vec<DetailRow>,
    },
    Board {
        columns: Vec<BoardColumn>,
    },
    Disclosure {
        title: Label,
        #[serde(default)]
        open: bool,
        children: Vec<Self>,
    },
    Switch {
        label: Label,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
        #[serde(default)]
        on: bool,
        action: Label,
        #[serde(default)]
        args: AppValue,
    },
    Choice(ChoiceField),
    Chart {
        #[serde(default)]
        kind: ChartKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<Label>,
        series: Vec<ChartPoint>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unit: Option<Label>,
    },
    Timeline {
        items: Vec<TimelineItem>,
    },
    Drawer {
        trigger: Label,
        title: Label,
        #[serde(default)]
        kind: Style,
        children: Vec<Self>,
    },
    Button {
        label: Label,
        action: Label,
        #[serde(default)]
        args: AppValue,
        #[serde(default)]
        kind: Style,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confirm: Option<Label>,
    },
    Csv {
        label: Label,
        action: Label,
        #[serde(default)]
        args: AppValue,
    },
    Input(Field),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: Label,
    pub placeholder: Option<String>,
    #[serde(default)]
    pub initial: FieldText,
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub kind: FieldKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<Label>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<Label>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub title: Label,
    /// A page that edits several records gives each form its own identity.
    /// Never put identifying details here. An opaque stable key is enough.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<Label>,
    pub body: Piece,
    /// Stands beside the body, or under it in a narrow window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<Piece>,
}

/// Live harness state slices an app can subscribe to in its rendered `View`.
/// Only declared slices are assembled and injected into `ctx` when rendering
/// or handling an action; static apps pay zero overhead.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReadSource {
    Agents,
    Notices,
    Schedules,
    Handoffs,
    Issues,
    Memory,
    Mcp,
    Models,
    Repos,
    /// Who worked when, on what, and the tokens of the last days.
    Work,
    /// The other apps.
    Apps,
    /// What the person connected: repositories, GitHub, phones.
    Connected,
}

/// Maximum number of harness effects a single `update(...)` call may return.
pub const MAX_EFFECTS: usize = 8;

/// A validated host side effect returned as the second value from an app's
/// pure `update(data, action, args, fields, ctx)` function.
///
/// Security boundary: apps can never invoke raw shell commands, arbitrary file
/// writes, secret reads/writes, or repository-grant approvals.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "effect", rename_all = "snake_case", deny_unknown_fields)]
pub enum AppEffect {
    Say {
        agent: crate::AgentName,
        text: super::MessageText,
    },
    Pause {
        agent: crate::AgentName,
    },
    Resume {
        agent: crate::AgentName,
    },
    Command {
        agent: crate::AgentName,
        command: Label,
        #[serde(default)]
        args: String,
    },
    CreateAgent {
        name: crate::AgentName,
        purpose: super::Purpose,
    },
    ConfigureAgent {
        agent: crate::AgentName,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        effort: Option<heiko_ai::responses::request::ReasoningEffort>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        daily_cap: Option<u64>,
    },
    AllowMore {
        agent: crate::AgentName,
    },
    AnswerNotice {
        agent: crate::AgentName,
        notice: super::NoticeId,
        answer: super::MessageText,
    },
    DismissNotice {
        agent: crate::AgentName,
        notice: super::NoticeId,
    },
    Schedule {
        agent: crate::AgentName,
        plan: super::Plan,
    },
    Unschedule {
        agent: crate::AgentName,
        name: super::TimerName,
    },
    Notify {
        text: super::MessageText,
    },
    Handoff {
        to: crate::AgentName,
        key: super::work::RequestKey,
        brief: super::work::Brief,
    },
    IssueCreate {
        owner: crate::AgentName,
        title: Label,
        #[serde(default)]
        description: String,
        #[serde(default)]
        criteria: Vec<String>,
    },
    IssueUpdate {
        owner: crate::AgentName,
        issue: super::work::IssueId,
        status: Label,
    },
    MemoryNote {
        owner: crate::AgentName,
        text: super::MessageText,
    },
    McpCall {
        tool: Label,
        #[serde(default)]
        args: AppValue,
    },
}

impl AppEffect {
    /// It changes what an agent may do, or speaks for the person. An agent
    /// that presses the button could raise its own limit this way.
    pub fn needs_person(&self) -> bool {
        match self {
            Self::Resume { .. }
            | Self::CreateAgent { .. }
            | Self::ConfigureAgent { .. }
            | Self::AllowMore { .. }
            | Self::AnswerNotice { .. }
            | Self::DismissNotice { .. } => true,
            Self::Say { .. }
            | Self::Pause { .. }
            | Self::Command { .. }
            | Self::Schedule { .. }
            | Self::Unschedule { .. }
            | Self::Notify { .. }
            | Self::Handoff { .. }
            | Self::IssueCreate { .. }
            | Self::IssueUpdate { .. }
            | Self::MemoryNote { .. }
            | Self::McpCall { .. } => false,
        }
    }
}

/// The parsed tree is also the dispatch table. Render and submission
/// walk it in the same order. No second tree of action bindings can drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Layout")]
pub struct View(Layout);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    /// Recompute the projection when the host's local date changes.
    #[serde(default)]
    daily: bool,
    /// Live harness slices to inject into `ctx` when rendering or updating.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    reads: BTreeSet<ReadSource>,
    title: Label,
    pages: Vec<Page>,
}

pub const MAX_FIELDS: usize = 12;

impl TryFrom<Layout> for View {
    type Error = &'static str;
    fn try_from(layout: Layout) -> Result<Self, Self::Error> {
        let pages = &layout.pages;
        if !(1..=12).contains(&pages.len()) {
            return Err("An app needs 1 to 12 pages");
        }
        let mut titles = BTreeSet::new();
        let mut remaining = 512;
        for page in pages {
            if !titles.insert(page.title.as_str()) {
                return Err("Use different page titles");
            }
            let mut inputs = BTreeSet::new();
            for (depth, piece) in page.pieces() {
                if remaining == 0 || depth > 12 {
                    return Err("App view is too large or nested too deeply");
                }
                remaining -= 1;
                match piece {
                    Piece::Table { head, rows, .. }
                        if !(1..=8).contains(&head.len())
                            || rows
                                .iter()
                                .any(|row| row.len() != head.len()) =>
                    {
                        return Err(
                            "Use 1 to 8 named columns with one cell per column",
                        );
                    }
                    Piece::Table { rows, records, .. }
                        if !records.is_empty()
                            && records.len() != rows.len() =>
                    {
                        return Err("Give a record for each row, or none");
                    }
                    Piece::Progress { value, .. } if *value > 100 => {
                        return Err("Progress value must be between 0 and 100");
                    }
                    Piece::Details { rows }
                        if !(1..=24).contains(&rows.len()) =>
                    {
                        return Err("Details must have 1 to 24 rows");
                    }
                    Piece::Board { columns }
                        if !(1..=6).contains(&columns.len()) =>
                    {
                        return Err("Board must have 1 to 6 columns");
                    }
                    Piece::Chart { series, .. }
                        if !(1..=24).contains(&series.len())
                            || series.iter().any(|p| !p.value.is_finite()) =>
                    {
                        return Err(
                            "Chart must have 1 to 24 finite data points",
                        );
                    }
                    Piece::Lanes(lanes) => lanes.check()?,
                    Piece::Tile { faces, notes, .. }
                        if faces.len() > 3 || notes.len() > 4 =>
                    {
                        return Err("A tile has at most 3 faces and 4 notes");
                    }
                    Piece::Timeline { items } if items.len() > 40 => {
                        return Err("Timeline may have at most 40 items");
                    }
                    Piece::Choice(ChoiceField { id, options, .. }) => {
                        if !(1..=32).contains(&options.len()) {
                            return Err("Choice must have 1 to 32 options");
                        }
                        if !inputs.insert(id.as_str()) {
                            return Err("Duplicate input on this page");
                        }
                        if inputs.len() > MAX_FIELDS {
                            return Err("Use at most 12 inputs per page");
                        }
                    }
                    Piece::Input(Field { id, .. }) => {
                        if !inputs.insert(id.as_str()) {
                            return Err("Duplicate input on this page");
                        }
                        if inputs.len() > MAX_FIELDS {
                            return Err("Use at most 12 inputs per page");
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(Self(layout))
    }
}

impl View {
    pub fn daily(&self) -> bool {
        self.0.daily
    }
    pub fn reads(&self) -> &BTreeSet<ReadSource> {
        &self.0.reads
    }
    pub fn title(&self) -> &str {
        self.0.title.as_str()
    }
    pub fn pages(&self) -> &[Page] {
        &self.0.pages
    }
    pub fn page(&self, index: NonZeroU16) -> Option<&Page> {
        self.0.pages.get(usize::from(index.get() - 1))
    }
}

impl Page {
    fn pieces(&self) -> impl Iterator<Item = (usize, &Piece)> {
        let mut stack: Vec<_> = self
            .aside
            .iter()
            .chain([&self.body])
            .map(|piece| (1, piece))
            .collect();
        std::iter::from_fn(move || {
            let (depth, node) = stack.pop()?;
            let child = |piece| (depth + 1, piece);
            match node {
                Piece::Row { children }
                | Piece::Stack { children }
                | Piece::Card { children, .. }
                | Piece::Item { children, .. }
                | Piece::Disclosure { children, .. }
                | Piece::Drawer { children, .. } => {
                    stack.extend(children.iter().rev().map(child))
                }
                Piece::Table { rows, .. } => {
                    stack.extend(rows.iter().flatten().rev().map(child))
                }
                Piece::Details { rows } => {
                    stack.extend(rows.iter().rev().map(|r| child(&r.value)))
                }
                Piece::Board { columns } => stack.extend(
                    columns
                        .iter()
                        .flat_map(|col| col.items.iter())
                        .rev()
                        .map(child),
                ),
                Piece::Timeline { items } => stack.extend(
                    items
                        .iter()
                        .flat_map(|item| item.children.iter())
                        .rev()
                        .map(child),
                ),
                _ => (),
            }
            Some((depth, node))
        })
    }

    pub fn inputs(&self) -> impl Iterator<Item = &Field> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Input(input) => Some(input),
            _ => None,
        })
    }

    pub fn choices(&self) -> impl Iterator<Item = &ChoiceField> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Choice(choice) => Some(choice),
            _ => None,
        })
    }

    pub fn searchable_tables(&self) -> impl Iterator<Item = u16> + '_ {
        let mut ordinal = 0u16;
        self.pieces().filter_map(move |(_, piece)| match piece {
            Piece::Table { searchable, .. } => {
                ordinal = ordinal.saturating_add(1);
                searchable.then_some(ordinal)
            }
            _ => None,
        })
    }

    pub fn downloads(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Csv { action, args, .. } => {
                Some((action.as_str(), args.as_json()))
            }
            _ => None,
        })
    }

    /// The places it leads to, in reading order.
    pub fn links(&self) -> impl Iterator<Item = &Destination> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Open { to, .. } => Some(to),
            _ => None,
        })
    }

    pub fn buttons(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Button { action, args, .. }
            | Piece::Tile { action, args, .. }
            | Piece::Switch { action, args, .. } => {
                Some((action.as_str(), args.as_json()))
            }
            _ => None,
        })
    }
}

/// The only part of a published application shared with the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub target: Target,
    pub view: View,
    /// Identifies the installed code across updates to the app's data.
    /// Drafts belong to this installation, even if the same program is restored.
    pub installation: Edition,
    pub can_revert: bool,
    /// The agent that first published it.
    pub made_by: AgentId,
    pub edited: Edited,
    /// The last presses, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changes: Vec<Change>,
    /// The MCP servers it asked for. `true`: the person allowed it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub servers: BTreeMap<String, bool>,
}

/// The last change of the program, not of the records.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edited {
    pub at: i64,
    pub by: Editor,
    /// It brought the previous version back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub undo: bool,
}

/// Who acts on an app. An agent leaves the step it did it in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Editor {
    Person,
    Agent {
        agent: AgentId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        step: Option<Step>,
    },
}

impl From<AgentId> for Editor {
    fn from(agent: AgentId) -> Self {
        Self::Agent { agent, step: None }
    }
}

impl Editor {
    pub fn agent(&self) -> Option<AgentId> {
        match self {
            Self::Person => None,
            Self::Agent { agent, .. } => Some(*agent),
        }
    }

    pub fn step(&self) -> Option<&Step> {
        match self {
            Self::Person => None,
            Self::Agent { step, .. } => step.as_ref(),
        }
    }
}

impl App {
    /// The agent and the step that last changed `record`, and the record as
    /// it left it. None when a person changed it last.
    pub fn changed_by(
        &self,
        record: &Label,
    ) -> Option<(AgentId, &Step, &Place)> {
        let (change, place) = self.changes.iter().rev().find_map(|change| {
            let mut places = change.records.iter();
            Some((change, places.find(|place| place.record == *record)?))
        })?;
        Some((change.by.agent()?, change.by.step()?, place))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn layout(items: Value) -> Value {
        json!({"title":"Contacts","pages":[{"title":"All","body":{"piece":"stack","children":items}}]})
    }

    #[test]
    fn app_arguments_fit_in_persisted_views() {
        let nested = (0..64).fold(Value::Null, |v, _| Value::Array(vec![v]));
        for piece in ["button", "csv"] {
            let view = |args: Value| {
                serde_json::from_value::<View>(layout(json!([{
                    "piece":piece, "label":"Save", "action":"save", "args":args
                }])))
            };
            let valid = view(nested.clone()).unwrap();
            let saved = serde_json::to_vec(&valid).unwrap();
            assert_eq!(serde_json::from_slice::<View>(&saved).unwrap(), valid);
            assert!(view(json!({"extra":nested})).is_err());
        }
    }

    #[test]
    fn app_views_are_closed_over_their_own_actions() {
        let field = json!({"piece":"input","id":"name"});
        let save = json!({"piece":"button","label":"Save","action":"save","args":{"id":"a"}});
        let valid = layout(json!([field,{"piece":"card","children":[save]}]));
        let view: View = serde_json::from_value(valid).unwrap();
        let page = &view.pages()[0];
        assert_eq!(page.inputs().next().unwrap().id.as_str(), "name");
        assert_eq!(page.buttons().next(), Some(("save", &json!({"id":"a"}))));
        for bad in [
            layout(json!([field, field])),
            layout(
                json!([{"piece":"table","head":["Who","When"],"rows":[[save]]}]),
            ),
            layout(
                json!([{"piece":"table","head":["Who"],"rows":[[field],[field]]}]),
            ),
            layout(json!([{"piece":"input","id":"x","submit":"agents_pause"}])),
            layout(
                json!([{"piece":"link","page":"settings","plugin":"outside"}]),
            ),
            layout(
                json!([{"piece":"button","label":"x","action":"x","plugin":"outside"}]),
            ),
            layout(json!([{"piece":"progress","value":101}])),
            layout(json!([{"piece":"details","rows":[]}])),
            layout(json!([{"piece":"board","columns":[]}])),
            layout(json!([{"piece":"chart","series":[]}])),
            layout(json!([{"piece":"choice","id":"stage","options":[]}])),
            json!({"title":"Empty","pages":[]}),
        ] {
            assert!(
                serde_json::from_value::<View>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }

    #[test]
    fn tier_1_2_3_crm_components_parse_and_preserve_action_order() {
        let crm = layout(json!([
            {"piece":"prose","markdown":"**Q4** pipeline overview"},
            {"piece":"rule"},
            {"piece":"alert","tone":"warn","title":"Follow-ups","text":"2 deals overdue"},
            {"piece":"metric","label":"Pipeline","value":"$142k","delta":"+12%","tone":"good"},
            {"piece":"progress","value":75,"label":"Quarter goal","tone":"info"},
            {"piece":"code","lang":"sql","text":"SELECT count(*) FROM deals"},
            {"piece":"empty","text":"No archived deals"},
            {"piece":"details","rows":[
                {"label":"Owner","value":{"piece":"text","text":"Milo"}},
                {"label":"Stage","value":{"piece":"badge","text":"Qualified","hot":false}}
            ]},
            {"piece":"choice","id":"stage","label":"Stage","options":["Lead","Qualified","Won"],"initial":"Lead","style":"dropdown"},
            {"piece":"input","id":"amount","kind":"number","prefix":"USD","placeholder":"10000"},
            {"piece":"input","id":"due","kind":"date","placeholder":"2026-12-31"},
            {"piece":"switch","label":"Auto-remind","detail":"Daily at 9am","on":true,"action":"toggle_remind","args":{"id":"1"}},
            {"piece":"disclosure","title":"Notes","open":false,"children":[
                {"piece":"button","label":"Delete","action":"delete","args":{"id":"1"},"kind":"ghost","confirm":"Delete this deal?"}
            ]},
            {"piece":"board","columns":[
                {"title":"Lead","badge":"1","items":[
                    {"piece":"card","children":[
                        {"piece":"button","label":"Advance","action":"advance","args":{"id":"1"},"kind":"primary"}
                    ]}
                ]}
            ]},
            {"piece":"chart","kind":"bar","title":"By Stage","unit":"k","series":[
                {"label":"Lead","value":40.0,"tone":"info"},
                {"label":"Won","value":102.0,"tone":"good"}
            ]},
            {"piece":"timeline","items":[
                {"date":"2026-12-20","title":"Discovery call","detail":"Budget confirmed","badge":"Done","tone":"good","children":[]}
            ]},
            {"piece":"drawer","trigger":"Inspect","title":"Deal details","kind":"plain","children":[
                {"piece":"button","label":"Close won","action":"win","args":{"id":"1"},"kind":"primary"}
            ]},
            {"piece":"table","head":["Deal","Value"],"sortable":true,"searchable":true,"rows":[
                [{"piece":"text","text":"Orbit"},{"piece":"mono","text":"$40k"}]
            ]}
        ]));
        let view: View = serde_json::from_value(crm).unwrap();
        let page = &view.pages()[0];
        let buttons: Vec<&str> = page.buttons().map(|(a, _)| a).collect();
        assert_eq!(buttons, ["toggle_remind", "delete", "advance", "win"]);
        let inputs: Vec<&str> = page.inputs().map(|f| f.id.as_str()).collect();
        assert_eq!(inputs, ["amount", "due"]);
        let choices: Vec<&str> =
            page.choices().map(|c| c.id.as_str()).collect();
        assert_eq!(choices, ["stage"]);
        let searchable: Vec<u16> = page.searchable_tables().collect();
        assert_eq!(searchable, [1]);
    }

    #[test]
    fn a_page_reads_its_body_before_what_stands_beside_it() {
        let page = json!({"title": "Company", "pages": [{
            "title": "Home",
            "body": {"piece": "stack", "children": [
                {"piece": "title", "text": "Hi", "face": {"agent": "ceo"}},
                {"piece": "tile", "label": "Clients", "text": "Calls",
                 "faces": [{"agent": "sales"}], "action": "pick",
                 "args": "clients",
                 "notes": [{"text": "Customers", "face": {"app": "Customers"}}]},
                {"piece": "item", "title": "Ship it?", "card": true,
                 "face": {"number": 1}, "children": [
                    {"piece": "button", "label": "Ship", "action": "ship"},
                    {"piece": "open", "label": "Show", "to": {"agent": "ceo"}},
                 ]},
            ]},
            "aside": {"piece": "stack", "children": [
                {"piece": "item", "title": "Phone",
                 "face": {"icon": "phone"}, "children": [
                    {"piece": "open", "label": "Pair", "to": "phones"},
                 ]},
                {"piece": "button", "label": "Hide", "action": "hide"},
            ]},
        }]});
        let view: View = serde_json::from_value(page.clone()).unwrap();
        let shown = &view.pages()[0];
        let buttons: Vec<_> = shown.buttons().map(|(name, _)| name).collect();
        assert_eq!(buttons, ["pick", "ship", "hide"]);
        let links: Vec<_> = shown.links().collect();
        assert!(matches!(
            links[..],
            [Destination::Agent(_), Destination::Phones]
        ));
        let again: View =
            serde_json::from_value(serde_json::to_value(&view).unwrap())
                .unwrap();
        assert_eq!(again, view);
    }

    #[test]
    fn a_page_about_work_says_what_is_wrong_with_it() {
        let refused = |piece: Value| {
            serde_json::from_value::<View>(layout(json!([piece])))
                .unwrap_err()
                .to_string()
        };
        let face = json!({"agent": "ceo"});
        let tile = |faces: usize, notes: usize| {
            json!({"piece": "tile", "label": "A", "text": "B", "action": "go",
                "faces": vec![face.clone(); faces],
                "notes": vec![json!({"text": "N"}); notes]})
        };
        assert!(
            serde_json::from_value::<View>(layout(json!([tile(3, 4)]))).is_ok()
        );
        for (faces, notes) in [(4, 0), (0, 5)] {
            assert!(refused(tile(faces, notes)).contains("at most 3 faces"));
        }
        let icon = json!({"piece": "title", "text": "A",
            "face": {"icon": "unicorn"}});
        assert!(refused(icon).contains("There is no icon \"unicorn\""));
        // An app leads to places heiko names, never to an address.
        for to in [json!("settings"), json!({"url": "https://example.com"})] {
            refused(json!({"piece": "open", "label": "Go", "to": to}));
        }
        let lanes = json!({"piece": "lanes", "from": 5, "to": 5,
            "rows": [{"title": "ceo"}]});
        assert!(refused(lanes).contains("comes before"));
    }

    #[test]
    fn reads_and_effects_parse_and_reject_unknown_values() {
        let live: View = serde_json::from_value(json!({
            "title": "Team Console",
            "reads": ["agents", "notices", "schedules", "handoffs", "issues", "memory", "mcp", "models", "repos"],
            "pages": [{"title": "Overview", "body": {"piece": "text", "text": "ok"}}]
        }))
        .unwrap();
        assert_eq!(live.reads().len(), 9);
        assert!(live.reads().contains(&ReadSource::Agents));
        assert!(live.reads().contains(&ReadSource::Mcp));

        assert!(
            serde_json::from_value::<View>(json!({
                "title": "Bad",
                "reads": ["secrets"],
                "pages": [{"title": "Overview", "body": {"piece": "text", "text": "ok"}}]
            }))
            .is_err()
        );

        let pause: AppEffect =
            serde_json::from_value(json!({"effect": "pause", "agent": "ceo"}))
                .unwrap();
        assert!(matches!(pause, AppEffect::Pause { .. }));

        let mcp: AppEffect = serde_json::from_value(json!({
            "effect": "mcp_call",
            "tool": "mcp__linear__list_issues",
            "args": {"limit": 5}
        }))
        .unwrap();
        assert!(matches!(mcp, AppEffect::McpCall { .. }));

        assert!(
            serde_json::from_value::<AppEffect>(json!({
                "effect": "shell",
                "cmd": "rm -rf /"
            }))
            .is_err()
        );
    }
}
