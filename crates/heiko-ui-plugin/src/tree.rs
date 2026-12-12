//! The view tree (ADR 0045): what every plugin draws with, Rust or Luau.
//! A tree is plain data, the same on the computer and the phone, and
//! `heiko-ui-tree` draws it with `heiko-ui-kit`'s pieces (ADR 0055).
//!
//! On the wire a piece is a JSON object named by its `piece` key, as
//! heiko-luau-plugins' `heiko.ui` builds it; a bare string is a `text`. A
//! piece that does not read draws as a red box that says why, so one
//! bad piece never hides the rest.

use heiko_ui_data::theme;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value};

use crate::Link;

/// How deep a tree may nest, and how many pieces a list or a row may
/// hold, before the rest is left out.
pub const MAX_DEPTH: usize = 12;
pub const MAX_CHILDREN: usize = 200;

/// How a piece reads, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
}

impl From<Tone> for theme::Tone {
    fn from(tone: Tone) -> Self {
        match tone {
            Tone::Neutral => theme::Tone::Quiet,
            Tone::Good => theme::Tone::Good,
            Tone::Warn => theme::Tone::Warn,
            Tone::Bad => theme::Tone::Danger,
            Tone::Info => theme::Tone::Info,
        }
    }
}

/// What a button is for, as its look says (`.btn`): the one thing to
/// do, anything else, or a word in a bar or a row.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Primary,
    #[default]
    Plain,
    Ghost,
}

/// How big a [`Node::Button`] is, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ButtonSize {
    /// In a row or a card's foot (`.btn.sm`): 24 px.
    Small,
    /// In a bar or on a page (`.btn`): 28 px, the primary one 30 px.
    #[default]
    Medium,
    /// On an end card or an ask (`.btn.md`): 30 px, and 44 px on a
    /// phone, where a finger hits it.
    Large,
}

/// Whether a value is what a builder leaves out, and so is not written.
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The state a [`Node::Status`] shows as its icon, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// At work: an outline, its left half filled.
    Working,
    /// Done: a quiet check.
    Done,
    /// Met its goal, connected, clear: a check in the running color.
    Met,
    /// Stopped, failed or refused: a cross.
    Stopped,
    /// Asks the person: a question mark.
    Ask,
    /// Ready to land: an arrow down onto a line.
    Ready,
    /// A call a rule flagged: a flag.
    Flagged,
    /// Held for the person, or paused: two bars.
    Held,
    /// Has a goal: an outline around a small square.
    Goal,
    /// Nothing to say yet: the quiet check.
    #[default]
    Idle,
}

/// How a [`Node::Step`] stands, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum StepState {
    #[default]
    Done,
    Running,
    Failed,
    /// It waits on the person.
    Waits,
    /// Cancelled, or stopped before it ended.
    Stopped,
}

/// How much room a [`Node::Gap`] leaves, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum GapSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// How a row of [`Node::Bars`] is drawn, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum BarsLook {
    /// A measure that only informs (`.bars.calm`): 8 px, lit in violet.
    #[default]
    Calm,
    /// A measure that warns (`.bars`): 12 px, lit in pink.
    Hot,
}

/// A label under a bar of [`Node::Bars`]: the bar's index, from 0, and
/// what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BarLabel {
    pub at: u32,
    pub text: String,
}

/// One of the choices of [`Node::Segments`]: what it says, and the
/// value a click on it sends.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Segment {
    pub label: String,
    pub value: Value,
}

/// A line of [`Node::Rows`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyValue {
    pub key: String,
    pub value: String,
}

fn default_bars() -> u32 {
    20
}

/// One piece of a view tree. Each is drawn by the piece of the boards
/// of ADR 0075 its doc names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
pub enum Node {
    Text {
        text: String,
    },
    /// Text with `code` and `**bold**`.
    Rich {
        text: String,
    },
    Mono {
        text: String,
    },
    /// A number that is data (`.num`): a count with its noun, a time,
    /// an id.
    Num {
        text: String,
    },
    /// What is said to the person, as the chat's prose is (`.say`):
    /// large, with `code` in the tool color.
    Say {
        text: String,
    },
    /// A small quiet label over a group (`.sub`).
    Heading {
        text: String,
    },
    /// A page's head. First in a page's tree, it is the top bar's
    /// content: `title` is the last crumb, `meta` sits at the bar's
    /// right (numbers, a [`Node::Status`] with its total) and `actions`
    /// after it. Anywhere else it is a section's title (`.h2`) with its
    /// meta and actions at the right.
    Header {
        title: String,
        #[serde(default, deserialize_with = "nodes")]
        meta: Vec<Node>,
        #[serde(default, deserialize_with = "nodes")]
        actions: Vec<Node>,
    },
    /// Markdown, as a model's reply draws: paragraphs, lists, code,
    /// tables, links that open in the browser.
    Markdown {
        text: String,
    },
    /// One of the interface's icons, by its file's name: `sub-agent`.
    Icon {
        name: String,
        #[serde(default)]
        tone: Tone,
    },
    /// A count (`.badge`); `hot` is one that needs the person.
    Badge {
        text: String,
        #[serde(default)]
        hot: bool,
    },
    /// A word in an outline (`.pill`): a kind, a column; `mono` for a
    /// code, such as a priority.
    Pill {
        text: String,
        #[serde(default)]
        mono: bool,
    },
    /// A state, as its icon (`.ic.st-*`), with `count` beside it when
    /// given (`.st`): how many things are in it. `label` names it for
    /// who cannot see it. A state is never a word.
    Status {
        state: State,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default)]
        label: Option<String>,
    },
    /// Properties (`.prop`): a name and its value on each line.
    Rows {
        #[serde(default)]
        rows: Vec<KeyValue>,
    },
    /// A header row over rows of pieces (`.tbl`).
    /// `widths` are the columns' shares of the width; 1 each when not
    /// given.
    Table {
        #[serde(default)]
        head: Vec<String>,
        #[serde(default, deserialize_with = "table_rows")]
        rows: Vec<Vec<Node>>,
        #[serde(default, deserialize_with = "finite_sizes")]
        widths: Vec<f32>,
    },
    /// A title on a page that has no bar of its own (`.title`), with
    /// what it is about under it (`.desc`).
    Title {
        text: String,
        #[serde(default)]
        subtitle: Option<String>,
    },
    List {
        #[serde(default, deserialize_with = "nodes")]
        items: Vec<Node>,
    },
    /// Code in a well (`.json`). `first_line`, when given, numbers its
    /// lines from it.
    Code {
        #[serde(default)]
        lang: Option<String>,
        text: String,
        #[serde(default)]
        first_line: Option<u32>,
    },
    /// A line in a tone: a passed test in green, a line that matters
    /// less dimmed (neutral). `mono` sets it in the code face; a bad
    /// one in mono is what went wrong, as a tool wrote it (`.err`).
    Toned {
        text: String,
        tone: Tone,
        #[serde(default)]
        mono: bool,
    },
    /// Pieces one under the other.
    Stack {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// Pieces side by side, wrapping.
    Row {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// Pieces on one line that never wraps: the last takes what is left
    /// of the width, and what does not fit of it is cut.
    Line {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// Pieces one under the other that scroll past `height` rems.
    Scroll {
        #[serde(default, deserialize_with = "finite_size")]
        height: Option<f32>,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A line across.
    Rule,
    /// Room between two pieces one under the other.
    Gap {
        #[serde(default)]
        size: GapSize,
    },
    /// Pieces in a box of their own (`.card`). One that holds only
    /// [`Node::Change`] rows is a list of them, with no room around.
    Card {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A question that waits on the person (`.ask`), under the call
    /// that asks it: `text` in the body face, then its `answers` side
    /// by side (one under the other on a phone, each the whole width),
    /// then the rest of its pieces.
    Ask {
        text: String,
        #[serde(default, deserialize_with = "nodes")]
        answers: Vec<Node>,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A change, an issue or a rule as one row (`.chg`): its `id` in
    /// quiet mono when given, or in its tag (`.name`) when `named`, its
    /// title (in the code face when `mono`), and `trailing` at its end.
    /// A click opens `to`, or carries out `action`, the plugin's own,
    /// with `args`.
    Change {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "is_default")]
        mono: bool,
        #[serde(default, skip_serializing_if = "is_default")]
        named: bool,
        #[serde(default, deserialize_with = "nodes")]
        trailing: Vec<Node>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Link>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        args: Value,
    },
    /// A rule of the constitution (`.crule`): its `name` in a tag, what
    /// it says, the line of what it `checks`, the last thing it caught
    /// (`example`), its thresholds as `marks` on a calm row of `total`
    /// bars with `labels` under them, its `state` with `count` (a rule
    /// that is clear is [`State::Met`] with no count), and the
    /// `actions` on it.
    RuleRow {
        name: String,
        text: String,
        #[serde(default)]
        checks: String,
        #[serde(default)]
        example: Option<String>,
        #[serde(default = "default_bars")]
        total: u32,
        #[serde(default)]
        marks: Vec<u32>,
        #[serde(default)]
        labels: Vec<BarLabel>,
        #[serde(default = "met")]
        state: State,
        #[serde(default)]
        count: Option<u32>,
        #[serde(default, deserialize_with = "nodes")]
        actions: Vec<Node>,
    },
    /// A server (`.srv`): its `state`'s icon, its name and command, the
    /// `actions` on it at the right, and under them `children`: its
    /// tools, its entry, its error.
    Server {
        state: State,
        name: String,
        #[serde(default)]
        command: String,
        #[serde(default, deserialize_with = "nodes")]
        actions: Vec<Node>,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A tool's name in an outline (`.tool`).
    Tool {
        name: String,
    },
    /// A note of memory (`.note`): its title, its kind in a `pill`, how
    /// many notes link it and how old it is as two numbers, and its
    /// first line. A click opens `to`, or carries out `action`, the
    /// plugin's own, with `args`.
    Note {
        title: String,
        #[serde(default)]
        pill: Option<String>,
        #[serde(default)]
        links: Option<String>,
        #[serde(default)]
        age: Option<String>,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Link>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        args: Value,
    },
    /// A setting (`.set`): what it decides, and its control at the
    /// right: [`Node::Segments`], a [`Node::Switch`], an input.
    Setting {
        label: String,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A switch showing `on`, with its label and small print before it.
    /// A click carries out `action`, the plugin's own.
    Switch {
        label: String,
        #[serde(default)]
        detail: Option<String>,
        on: bool,
        action: String,
        #[serde(default)]
        args: Value,
    },
    /// A heading that opens and closes the pieces under it. Whether it
    /// is open is the interface's state, under the plugin's `id`; until
    /// the person clicks, `open` says. A `small` one is a line inside a
    /// card: its title in quiet print, over a hairline once open, with
    /// the pieces of `lead` before the title.
    Section {
        id: String,
        title: String,
        #[serde(default)]
        open: bool,
        #[serde(default)]
        small: bool,
        #[serde(default, deserialize_with = "nodes")]
        lead: Vec<Node>,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A text input whose draft is the interface's state, under the
    /// plugin's `id`. Enter carries out `submit`, when given, with
    /// `{ "text": draft }`, and clears the draft.
    Input {
        id: String,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        multiline: bool,
        #[serde(default)]
        submit: Option<String>,
        /// Whether Enter keeps the draft: a value to keep, not a message
        /// to send.
        #[serde(default)]
        keep: bool,
        /// A secret: drawn as dots, and its draft stays in the window that
        /// edits it, never in the state the interfaces share; only Enter
        /// gives it to the plugin.
        #[serde(default)]
        secret: bool,
        /// Keep the visible draft in this window, outside shared UI state.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        local: bool,
        /// Raised to give it the keys: each new number moves them here
        /// once, so drawing again never takes them back.
        #[serde(default)]
        focus: Option<u64>,
    },
    /// The field a list is searched with (`.search`): an input as
    /// [`Node::Input`] is, 320 px wide. Its draft is kept under `id`;
    /// Enter carries out `submit`, when given, with `{ "text": draft }`
    /// and keeps the draft.
    Search {
        id: String,
        #[serde(default)]
        placeholder: Option<String>,
        #[serde(default)]
        submit: Option<String>,
        #[serde(default)]
        focus: Option<u64>,
    },
    /// An area that takes the keys (ADR 0045): while it has them, each of
    /// its `keys` (`up`, `enter`, `n`, ...) carries out `action` with
    /// `{ "key": k, "field": false }`; in a field inside it, `through`
    /// keys still come to it with `"field": true`. A click outside its
    /// fields gives it the keys, and a new `focus` number does too.
    Keys {
        id: String,
        #[serde(default)]
        keys: Vec<String>,
        #[serde(default)]
        through: Vec<String>,
        action: String,
        #[serde(default)]
        focus: Option<u64>,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A panel over the page, for a choice or a form that stops the rest
    /// until it is done. The tree holds it only while it is open; a
    /// click outside it carries out `dismiss`, the plugin's own action.
    Modal {
        title: String,
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
        #[serde(default)]
        dismiss: Option<String>,
    },
    /// A picture the interface fetches and keeps (ADR 0045): `key` names
    /// it, such as its blob's digest; `fetch` is the plugin's own action
    /// that asks its host half for it, answered with `{ "data": base64 }`
    /// or `{ "error": why }`; `mime` is its type. It fits `height` rems,
    /// keeping its shape.
    Image {
        key: String,
        mime: String,
        fetch: Value,
        #[serde(default, deserialize_with = "finite_size")]
        height: Option<f32>,
    },
    /// `text` as a QR code `size` pixels wide, for a phone's camera: a
    /// pairing code.
    Qr {
        text: String,
        #[serde(deserialize_with = "finite")]
        size: f32,
    },
    /// A tree the interface fetches and keeps (ADR 0045), as a picture:
    /// `key` names it, and changes when what it shows does; `fetch` is the
    /// plugin's own action that asks its host half for it, answered with
    /// `{ "tree": node }` or `{ "error": why }`. Its actions are the
    /// plugin's, as the rest of the tree's.
    Fetched {
        key: String,
        fetch: Value,
    },
    /// A unified diff, each line after its number in its version of the
    /// file, colored as `path`'s language when known.
    Diff {
        text: String,
        #[serde(default)]
        path: Option<String>,
    },
    /// One line of code, the `spans` of it marked (`.hit mark`): a line
    /// a search found, and where. A span is the first and last byte it
    /// covers, counted from 1.
    Marked {
        text: String,
        #[serde(default)]
        spans: Vec<(u32, u32)>,
    },
    /// What a program drew on a terminal of `cols` by `rows`, as the bytes
    /// it wrote (or a replay of them); `live` while it is still writing.
    /// The interface keeps its screen under the plugin's `id`, with its
    /// scrollback and selection.
    Terminal {
        id: String,
        #[serde(default)]
        text: String,
        #[serde(default = "default_cols")]
        cols: u16,
        #[serde(default = "default_rows")]
        rows: u16,
        #[serde(default)]
        live: bool,
        /// Whether it folds to a few rows, with a button that shows them
        /// all; the interface keeps which.
        #[serde(default)]
        fold: bool,
    },
    /// The time since `since`, counting while `until` is not given, in
    /// milliseconds since 1970: the state says when, the interface counts.
    Ticker {
        id: String,
        since: i64,
        #[serde(default)]
        until: Option<i64>,
    },
    /// The time left until `at`, in milliseconds since 1970: `in 5m`,
    /// then `now`. The state says when, the interface counts down.
    Due {
        id: String,
        at: i64,
    },
    /// How long ago `at` was, in milliseconds since 1970: `now`, then
    /// `4m ago`. The state says when, the interface counts.
    Ago {
        id: String,
        at: i64,
    },
    /// Room that pushes what follows in a row to its end.
    Spacer,
    /// A small map: nodes at fractions of a box `height` rems tall,
    /// joined by `edges` of node ids.
    Graph {
        #[serde(default = "default_graph_height", deserialize_with = "finite")]
        height: f32,
        #[serde(default)]
        nodes: Vec<GraphNode>,
        #[serde(default)]
        edges: Vec<(String, String)>,
    },
    /// Columns of cards (`.kan`). Dragging a card to another column
    /// carries out `action` with `{ card, from, to }`, the card's id and
    /// the two columns': what the move stands for is the plugin's to do.
    /// Too narrow for its columns, as on a phone, it shows one at a
    /// time, as tabs.
    Board {
        action: String,
        #[serde(default)]
        columns: Vec<BoardColumn>,
    },
    /// Tabs (`.tabx`), one shown at a time. Which is chosen is the
    /// interface's state, under the plugin's `id`; until the person
    /// picks, the first. Pieces `before` them share their row, the
    /// tabs then at its right: the search of a list its tabs filter.
    Tabs {
        id: String,
        #[serde(default)]
        tabs: Vec<Tab>,
        #[serde(
            default,
            deserialize_with = "nodes",
            skip_serializing_if = "Vec::is_empty"
        )]
        before: Vec<Node>,
    },
    /// What shows where there is nothing yet.
    Empty {
        text: String,
    },
    /// A button (`.btn`) that asks the plugin to carry out `action`
    /// with `args`. With no label and an icon, a small square around
    /// the icon (`.ib`). A `wide` one takes the whole width.
    Button {
        label: String,
        action: String,
        #[serde(default)]
        args: Value,
        #[serde(default)]
        kind: Kind,
        #[serde(default)]
        icon: Option<String>,
        #[serde(default, skip_serializing_if = "is_default")]
        size: ButtonSize,
        #[serde(default, skip_serializing_if = "is_default")]
        wide: bool,
    },
    /// A choice (`.seg`): its `choices` side by side in one outline,
    /// the one whose value is `picked` on the raised fill. A click
    /// carries out `action`, the plugin's own, with `args` and the
    /// choice's `value`.
    Segments {
        #[serde(default)]
        choices: Vec<Segment>,
        #[serde(default)]
        picked: Value,
        action: String,
        #[serde(default)]
        args: Value,
    },
    /// Text that opens a page.
    Link {
        label: String,
        to: Link,
    },
    /// Pieces bound to a key of the plugin's settings, drawn on a
    /// settings page only; kept as they came, for the page that binds
    /// them.
    Toggle {
        #[serde(flatten)]
        rest: Map<String, Value>,
    },
    Choice {
        #[serde(flatten)]
        rest: Map<String, Value>,
    },
    Field {
        #[serde(flatten)]
        rest: Map<String, Value>,
    },
    /// A measure (`.bars`): `total` bars (20 when not given), the first
    /// `lit` of them lit, those at the indexes in `marks` (from 0) in
    /// the text's color, as thresholds on the row. `labels` are small
    /// print under it (`.cols`), each from the bar at its index.
    Bars {
        #[serde(default)]
        lit: u32,
        #[serde(default = "default_bars")]
        total: u32,
        #[serde(default, skip_serializing_if = "is_default")]
        look: BarsLook,
        #[serde(default)]
        marks: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<BarLabel>,
    },
    /// A call made inside another (ADR 0060), as a row of the feed
    /// (`.ev`): its icon, its tool in the tool color, what it is
    /// about, and what came back.
    Step {
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<theme::ToolKind>,
        #[serde(default)]
        subject: String,
        #[serde(default)]
        receipt: String,
        #[serde(default)]
        state: StepState,
        /// One of the interface's line icons by name (`goal`), for a
        /// step that is done: in place of its kind's.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon: Option<String>,
    },
    /// A measured number set large (`.pv-top b`), in the code face.
    Figure {
        text: String,
    },
    /// A piece that did not read, and why.
    #[serde(skip_deserializing)]
    Invalid {
        why: String,
    },
}

fn met() -> State {
    State::Met
}

/// A page's head, taken off its tree ([`Node::split_head`]): what the
/// page is called, and what its bar holds at the right.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub title: String,
    pub meta: Vec<Node>,
    pub actions: Vec<Node>,
}

/// A column of [`Node::Board`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardColumn {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub cards: Vec<BoardCard>,
}

/// A card of a [`BoardColumn`]: its id, and what it shows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BoardCard {
    pub id: String,
    #[serde(default, deserialize_with = "nodes")]
    pub children: Vec<Node>,
}

/// One tab of [`Node::Tabs`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    pub label: String,
    /// A count after its label (`.badge`), when given; `hot` is one
    /// that needs the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub hot: bool,
    #[serde(default, deserialize_with = "nodes")]
    pub children: Vec<Node>,
}

/// The UI state key under which a section's `id` keeps whether it is
/// open, and tabs' `id` the tab chosen.
pub fn open_key(id: &str) -> String {
    format!("{id}.open")
}

pub fn tab_key(id: &str) -> String {
    format!("{id}.tab")
}

fn default_graph_height() -> f32 {
    12.5
}

/// A node of [`Node::Graph`]: where it is, from 0 to 1 across and down,
/// how it reads, and the page it opens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(deserialize_with = "finite")]
    pub x: f32,
    #[serde(deserialize_with = "finite")]
    pub y: f32,
    #[serde(default)]
    pub tone: Tone,
    /// The one the map is about: drawn larger, in the accent.
    #[serde(default)]
    pub focus: bool,
    #[serde(default)]
    pub to: Option<Link>,
}

fn default_cols() -> u16 {
    80
}

fn default_rows() -> u16 {
    24
}

/// What a terminal is drawn from: its key, what was written to it, its
/// size, and whether more is coming.
pub struct TerminalSpec {
    pub key: String,
    pub bytes: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    pub live: bool,
    /// How many rows it shows; all of them when `None`.
    pub shown: Option<u16>,
}

/// What a ticker is drawn from: its key, and the time it counts from and,
/// once it stops, to, in milliseconds since 1970.
pub struct TickerSpec {
    pub key: String,
    pub count: heiko_ui_data::ticker::Count,
}

/// What an image is drawn from: its key, its type, the plugin's action
/// that fetches it, and the height it fits.
pub struct ImageSpec {
    pub key: String,
    pub mime: String,
    pub fetch: Value,
    pub height: Option<f32>,
}

/// How many rows a folded terminal shows.
pub const FOLDED_ROWS: u16 = 12;

/// The UI state key under which an input's `id` keeps its draft.
pub fn draft_key(id: &str) -> String {
    format!("{id}.draft")
}

/// Children that read one by one, each failing alone.
fn nodes<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<Node>, D::Error> {
    let values = Option::<Vec<Value>>::deserialize(de)?.unwrap_or_default();
    Ok(values.iter().map(Node::read).collect())
}

/// A size, which must be one an `f32` holds: a number past it would
/// read as infinite, and write back as `null`.
fn finite<'de, D: Deserializer<'de>>(de: D) -> Result<f32, D::Error> {
    let size = f32::deserialize(de)?;
    if size.is_finite() {
        Ok(size)
    } else {
        Err(serde::de::Error::custom(format!(
            "{size} is not a size an f32 holds"
        )))
    }
}

fn finite_size<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<f32>, D::Error> {
    #[derive(Deserialize)]
    struct Size(#[serde(deserialize_with = "finite")] f32);
    Ok(Option::<Size>::deserialize(de)?.map(|Size(size)| size))
}

fn finite_sizes<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Vec<f32>, D::Error> {
    #[derive(Deserialize)]
    struct Size(#[serde(deserialize_with = "finite")] f32);
    Ok(Vec::<Size>::deserialize(de)?
        .into_iter()
        .map(|Size(size)| size)
        .collect())
}

fn table_rows<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Vec<Vec<Node>>, D::Error> {
    let rows = Option::<Vec<Vec<Value>>>::deserialize(de)?.unwrap_or_default();
    Ok(rows
        .iter()
        .map(|row| row.iter().map(Node::read).collect())
        .collect())
}

impl Node {
    /// Keeps display content without dispatching actions, opening links, or
    /// requesting more data when an approved legacy page is drawn on a phone.
    pub fn into_read_only(self) -> Self {
        self.with_bound_phone_controls(&mut |_, _| None)
    }

    /// Preserves only buttons for which an authenticated host supplied a
    /// private handle. Every other effect is removed.
    pub fn with_bound_phone_controls(
        mut self,
        bind: &mut impl FnMut(&str, &Value) -> Option<String>,
    ) -> Self {
        fn project(
            nodes: &mut Vec<Node>,
            bind: &mut impl FnMut(&str, &Value) -> Option<String>,
        ) {
            *nodes = std::mem::take(nodes)
                .into_iter()
                .map(|node| node.with_bound_phone_controls(bind))
                .collect();
        }
        fn unavailable_control(text: String) -> Node {
            if text.is_empty() {
                Node::Stack {
                    children: Vec::new(),
                }
            } else {
                Node::Toned {
                    text,
                    tone: Tone::Neutral,
                    mono: false,
                }
            }
        }
        match &mut self {
            Self::Header { meta, actions, .. } => {
                project(meta, bind);
                actions.clear();
            }
            Self::Server {
                command,
                children,
                actions,
                ..
            } => {
                command.clear();
                project(children, bind);
                actions.clear();
            }
            Self::RuleRow { actions, .. } => actions.clear(),
            Self::Table { rows, .. } => {
                rows.iter_mut().for_each(|row| project(row, bind))
            }
            Self::List { items } => project(items, bind),
            Self::Stack { children }
            | Self::Row { children }
            | Self::Line { children }
            | Self::Scroll { children, .. }
            | Self::Card { children }
            | Self::Setting { children, .. } => project(children, bind),
            Self::Ask {
                children, answers, ..
            } => {
                project(children, bind);
                answers.clear();
            }
            Self::Change {
                to,
                action,
                args,
                trailing,
                ..
            } => {
                *to = None;
                *action = None;
                *args = Value::Null;
                project(trailing, bind);
            }
            Self::Note {
                to, action, args, ..
            } => {
                *to = None;
                *action = None;
                *args = Value::Null;
            }
            Self::Graph { nodes, .. } => {
                for node in nodes {
                    node.to = None;
                }
            }
            Self::Section {
                title,
                lead,
                children,
                open,
                ..
            } => {
                let mut pieces = vec![Self::Heading {
                    text: std::mem::take(title),
                }];
                pieces.append(lead);
                if *open {
                    pieces.append(children);
                }
                project(&mut pieces, bind);
                return Self::Stack { children: pieces };
            }
            Self::Keys { children, .. } => {
                project(children, bind);
                return Self::Stack {
                    children: std::mem::take(children),
                };
            }
            Self::Tabs { tabs, before, .. } => {
                let mut children = std::mem::take(before);
                if let Some(tab) = tabs.first_mut() {
                    children.push(Self::Heading {
                        text: std::mem::take(&mut tab.label),
                    });
                    children.append(&mut tab.children);
                }
                project(&mut children, bind);
                return Self::Stack { children };
            }
            Self::Markdown { text } | Self::Link { label: text, .. } => {
                return Self::Text {
                    text: std::mem::take(text),
                };
            }
            Self::Button {
                label,
                action,
                args,
                ..
            } => {
                if let Some(token) = bind(action, args) {
                    *action =
                        crate::wire::legacy_page::HANDLE_ACTION.to_owned();
                    *args = Value::String(token);
                } else {
                    return unavailable_control(std::mem::take(label));
                }
            }
            Self::Switch { label, .. } => {
                return unavailable_control(std::mem::take(label));
            }
            Self::Modal { .. }
            | Self::Image { .. }
            | Self::Qr { .. }
            | Self::Fetched { .. }
            | Self::Terminal { .. }
            | Self::Board { .. }
            | Self::Input { .. }
            | Self::Search { .. }
            | Self::Segments { .. }
            | Self::Toggle { .. }
            | Self::Choice { .. }
            | Self::Field { .. }
            | Self::Invalid { .. } => {
                return Self::Stack {
                    children: Vec::new(),
                };
            }
            Self::Text { .. }
            | Self::Rich { .. }
            | Self::Mono { .. }
            | Self::Num { .. }
            | Self::Say { .. }
            | Self::Heading { .. }
            | Self::Icon { .. }
            | Self::Badge { .. }
            | Self::Pill { .. }
            | Self::Status { .. }
            | Self::Rows { .. }
            | Self::Title { .. }
            | Self::Code { .. }
            | Self::Toned { .. }
            | Self::Rule
            | Self::Gap { .. }
            | Self::Tool { .. }
            | Self::Diff { .. }
            | Self::Marked { .. }
            | Self::Ticker { .. }
            | Self::Due { .. }
            | Self::Ago { .. }
            | Self::Spacer
            | Self::Empty { .. }
            | Self::Bars { .. }
            | Self::Step { .. }
            | Self::Figure { .. } => {}
        }
        self
    }

    /// Reads a tree, never failing: what does not read becomes
    /// [`Node::Invalid`] where it stands.
    pub fn read(value: &Value) -> Self {
        if let Some(text) = value.as_str() {
            return Self::text(text);
        }
        // One that did not read before, sent on as it was written: it
        // keeps why.
        if value.get("piece").and_then(Value::as_str) == Some("invalid") {
            return Self::Invalid {
                why: value["why"].as_str().unwrap_or_default().to_owned(),
            };
        }
        match Self::deserialize(value) {
            Ok(node) => node,
            Err(error) => Self::Invalid {
                why: match value.get("piece").and_then(Value::as_str) {
                    Some(piece) => format!("piece `{piece}`: {error}"),
                    None => "a piece without `piece`".to_owned(),
                },
            },
        }
    }

    /// The tree as JSON, the shape [`Node::read`] takes.
    pub fn value(&self) -> Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    pub fn mono(text: impl Into<String>) -> Self {
        Self::Mono { text: text.into() }
    }

    pub fn num(text: impl Into<String>) -> Self {
        Self::Num { text: text.into() }
    }

    pub fn heading(text: impl Into<String>) -> Self {
        Self::Heading { text: text.into() }
    }

    pub fn rich(text: impl Into<String>) -> Self {
        Self::Rich { text: text.into() }
    }

    pub fn toned(text: impl Into<String>, tone: Tone) -> Self {
        Self::Toned {
            text: text.into(),
            tone,
            mono: false,
        }
    }

    pub fn toned_mono(text: impl Into<String>, tone: Tone) -> Self {
        Self::Toned {
            text: text.into(),
            tone,
            mono: true,
        }
    }

    pub fn quiet(text: impl Into<String>) -> Self {
        Self::toned(text, Tone::Neutral)
    }

    pub fn quiet_mono(text: impl Into<String>) -> Self {
        Self::toned_mono(text, Tone::Neutral)
    }

    pub fn status(state: State, label: impl Into<String>) -> Self {
        Self::Status {
            state,
            count: None,
            label: Some(label.into()),
        }
    }

    pub fn problem(text: impl Into<String>) -> Self {
        Self::row([Self::status(State::Stopped, "Failed"), Self::text(text)])
    }

    /// `rows` with a [`Node::Rule`] between each two.
    pub fn ruled(rows: impl IntoIterator<Item = Node>) -> Vec<Node> {
        let mut ruled = Vec::new();
        for (at, row) in rows.into_iter().enumerate() {
            if at > 0 {
                ruled.push(Self::Rule);
            }
            ruled.push(row);
        }
        ruled
    }

    pub fn button(
        label: impl Into<String>,
        kind: Kind,
        size: ButtonSize,
        action: impl Into<String>,
        args: Value,
    ) -> Self {
        Self::Button {
            label: label.into(),
            action: action.into(),
            args,
            kind,
            icon: None,
            size,
            wide: false,
        }
    }

    pub fn ghost_button(
        label: impl Into<String>,
        size: ButtonSize,
        action: impl Into<String>,
        args: Value,
    ) -> Self {
        Self::button(label, Kind::Ghost, size, action, args)
    }

    pub fn primary_button(
        label: impl Into<String>,
        size: ButtonSize,
        action: impl Into<String>,
        args: Value,
    ) -> Self {
        Self::button(label, Kind::Primary, size, action, args)
    }

    pub fn stack(children: impl IntoIterator<Item = Node>) -> Self {
        Self::Stack {
            children: children.into_iter().collect(),
        }
    }

    pub fn row(children: impl IntoIterator<Item = Node>) -> Self {
        Self::Row {
            children: children.into_iter().collect(),
        }
    }

    /// The tree with its head apart, when it starts with one: a
    /// [`Node::Header`] that is the tree, or the first piece of the
    /// stack that is. What draws a page puts the head in the page's
    /// bar and the rest under it.
    pub fn split_head(self) -> (Option<Head>, Node) {
        let head = |title, meta, actions| {
            Some(Head {
                title,
                meta,
                actions,
            })
        };
        match self {
            Self::Header {
                title,
                meta,
                actions,
            } => (head(title, meta, actions), Self::stack([])),
            Self::Stack { mut children }
                if matches!(children.first(), Some(Self::Header { .. })) =>
            {
                let Self::Header {
                    title,
                    meta,
                    actions,
                } = children.remove(0)
                else {
                    unreachable!("the first piece is a header")
                };
                (head(title, meta, actions), Self::Stack { children })
            }
            other => (None, other),
        }
    }

    /// The piece with each piece it holds put through `f`: its
    /// children, a header's meta and actions, a table's cells, a tab's
    /// or a card's pieces. A piece that holds none is given back as it
    /// is. Every walk of a tree goes through here, so a piece that
    /// holds others is known in one place.
    pub fn map_children(self, f: &mut dyn FnMut(Node) -> Node) -> Node {
        fn each(
            nodes: Vec<Node>,
            f: &mut dyn FnMut(Node) -> Node,
        ) -> Vec<Node> {
            nodes.into_iter().map(&mut *f).collect()
        }
        match self {
            Self::Stack { children } => Self::Stack {
                children: each(children, f),
            },
            Self::Row { children } => Self::Row {
                children: each(children, f),
            },
            Self::Line { children } => Self::Line {
                children: each(children, f),
            },
            Self::Scroll { height, children } => Self::Scroll {
                height,
                children: each(children, f),
            },
            Self::Card { children } => Self::Card {
                children: each(children, f),
            },
            Self::Ask {
                text,
                answers,
                children,
            } => Self::Ask {
                text,
                answers: each(answers, f),
                children: each(children, f),
            },
            Self::List { items } => Self::List {
                items: each(items, f),
            },
            Self::Header {
                title,
                meta,
                actions,
            } => Self::Header {
                title,
                meta: each(meta, f),
                actions: each(actions, f),
            },
            Self::Change {
                id,
                title,
                mono,
                named,
                trailing,
                to,
                action,
                args,
            } => Self::Change {
                id,
                title,
                mono,
                named,
                trailing: each(trailing, f),
                to,
                action,
                args,
            },
            Self::RuleRow {
                name,
                text,
                checks,
                example,
                total,
                marks,
                labels,
                state,
                count,
                actions,
            } => Self::RuleRow {
                name,
                text,
                checks,
                example,
                total,
                marks,
                labels,
                state,
                count,
                actions: each(actions, f),
            },
            Self::Server {
                state,
                name,
                command,
                actions,
                children,
            } => Self::Server {
                state,
                name,
                command,
                actions: each(actions, f),
                children: each(children, f),
            },
            Self::Setting { label, children } => Self::Setting {
                label,
                children: each(children, f),
            },
            Self::Section {
                id,
                title,
                open,
                small,
                lead,
                children,
            } => Self::Section {
                id,
                title,
                open,
                small,
                lead: each(lead, f),
                children: each(children, f),
            },
            Self::Keys {
                id,
                keys,
                through,
                action,
                focus,
                children,
            } => Self::Keys {
                id,
                keys,
                through,
                action,
                focus,
                children: each(children, f),
            },
            Self::Modal {
                title,
                children,
                dismiss,
            } => Self::Modal {
                title,
                children: each(children, f),
                dismiss,
            },
            Self::Table { head, rows, widths } => Self::Table {
                head,
                rows: rows.into_iter().map(|row| each(row, f)).collect(),
                widths,
            },
            Self::Tabs { id, tabs, before } => Self::Tabs {
                id,
                before: each(before, f),
                tabs: tabs
                    .into_iter()
                    .map(|tab| Tab {
                        children: each(tab.children, f),
                        ..tab
                    })
                    .collect(),
            },
            Self::Board { action, columns } => Self::Board {
                action,
                columns: columns
                    .into_iter()
                    .map(|column| BoardColumn {
                        cards: column
                            .cards
                            .into_iter()
                            .map(|card| BoardCard {
                                id: card.id,
                                children: each(card.children, f),
                            })
                            .collect(),
                        ..column
                    })
                    .collect(),
            },
            other => other,
        }
    }

    /// The pieces this one holds, in the order they are drawn.
    pub fn held(&self) -> Vec<&Node> {
        match self {
            Self::Stack { children }
            | Self::Row { children }
            | Self::Line { children }
            | Self::Scroll { children, .. }
            | Self::Card { children }
            | Self::Setting { children, .. }
            | Self::Keys { children, .. }
            | Self::Modal { children, .. } => children.iter().collect(),
            Self::List { items } => items.iter().collect(),
            Self::Header { meta, actions, .. } => {
                meta.iter().chain(actions).collect()
            }
            Self::Change { trailing, .. } => trailing.iter().collect(),
            Self::Ask {
                answers, children, ..
            } => answers.iter().chain(children).collect(),
            Self::RuleRow { actions, .. } => actions.iter().collect(),
            Self::Server {
                actions, children, ..
            } => actions.iter().chain(children).collect(),
            Self::Section { lead, children, .. } => {
                lead.iter().chain(children).collect()
            }
            Self::Table { rows, .. } => rows.iter().flatten().collect(),
            Self::Tabs { tabs, before, .. } => before
                .iter()
                .chain(tabs.iter().flat_map(|tab| &tab.children))
                .collect(),
            Self::Board { columns, .. } => columns
                .iter()
                .flat_map(|column| &column.cards)
                .flat_map(|card| &card.children)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// Whether it is one of the pieces a settings page binds.
    pub fn is_setting(&self) -> bool {
        matches!(
            self,
            Self::Toggle { .. } | Self::Choice { .. } | Self::Field { .. }
        )
    }
}

/// What a click in a tree asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// The plugin's own action, with its arguments.
    Plugin { action: String, args: Value },
    /// Opens a page.
    Navigate(Link),
    /// Sets a key of the plugin's UI state, or forgets it: a section
    /// opened, a tab chosen (ADR 0045).
    Ui { key: String, value: Option<Value> },
}

#[cfg(test)]
mod tests {
    use heiko_ui_data::assets::Icon;
    use serde_json::json;

    use super::*;

    /// Trees read in the shape `heiko.ui` builds them, and write back the
    /// same.
    #[test]
    fn reads_and_writes_the_wire_shape() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "status", "state": "working", "count": 2, "label": "2 running" },
            { "piece": "rows", "rows": [{ "key": "a", "value": "1" }] },
            { "piece": "bars", "lit": 10, "total": 20, "marks": [] },
            { "piece": "code", "lang": "rust", "text": "fn f() {}", "first_line": 3 },
            { "piece": "button", "label": "Reset", "action": "reset", "args": { "n": 1 }, "kind": "ghost", "icon": null },
            { "piece": "row", "children": [{ "piece": "badge", "text": "x", "hot": true }] },
            { "piece": "list", "items": [{ "piece": "mono", "text": "m" }] },
            { "piece": "table", "head": ["a"], "rows": [[{ "piece": "text", "text": "1" }]], "widths": [2.0] },
            { "piece": "title", "text": "Ledger", "subtitle": "What was pruned" },
            { "piece": "scroll", "height": 10.0, "children": [{ "piece": "rule" }] },
            { "piece": "link", "label": "Notes", "to": { "plugin": null, "page": "notes", "params": {} } },
            { "piece": "icon", "name": "memory", "tone": "info" },
        ]});
        let node = Node::read(&wire);
        assert!(
            matches!(&node, Node::Stack { children } if children.len() == 12)
        );
        assert_eq!(Node::read(&node.value()), node);
        assert_eq!(node.value(), wire);
    }

    /// What Luau's builders leave out reads as missing: a bare string is
    /// text, `null` is no value, a button without a kind is plain.
    #[test]
    fn strings_nulls_and_defaults() {
        assert_eq!(Node::read(&json!("hi")), Node::text("hi"));
        assert_eq!(
            Node::read(&json!({ "piece": "code", "lang": null, "text": "x" })),
            Node::Code {
                lang: None,
                text: "x".into(),
                first_line: None,
            }
        );
        assert_eq!(
            Node::read(
                &json!({ "piece": "button", "label": "Go", "action": "go", "args": {} })
            ),
            Node::Button {
                label: "Go".into(),
                action: "go".into(),
                args: json!({}),
                kind: Kind::Plain,
                icon: None,
                size: ButtonSize::Medium,
                wide: false,
            }
        );
    }

    /// A piece that does not read is invalid where it stands; its
    /// siblings, and the cells of a table, still read.
    #[test]
    fn bad_pieces_stay_local() {
        let node = Node::read(&json!({ "piece": "row", "children": [
            { "piece": "sparkle" },
            { "piece": "badge" },
            { "text": "no piece" },
            { "piece": "table", "rows": [[{ "piece": "nope" }, "ok"]] },
            { "piece": "text", "text": "fine" },
        ]}));
        let Node::Row { children } = node else {
            panic!("a row: {node:?}")
        };
        let why = |n: usize| match &children[n] {
            Node::Invalid { why } => why.clone(),
            other => panic!("invalid: {other:?}"),
        };
        assert!(why(0).contains("sparkle"));
        assert!(why(1).contains("badge"));
        assert!(why(2).contains("without"));
        let Node::Table { rows, .. } = &children[3] else {
            panic!("a table: {:?}", children[3])
        };
        assert!(matches!(rows[0][0], Node::Invalid { .. }));
        assert_eq!(rows[0][1], Node::text("ok"));
        assert_eq!(children[4], Node::text("fine"));
    }

    /// Settings pieces are kept as they came, for the page that binds
    /// them.
    #[test]
    fn settings_pieces_pass_through() {
        let piece = json!({ "piece": "toggle", "key": "on", "label": null });
        let node = Node::read(&piece);
        assert!(node.is_setting());
        assert_eq!(node.value(), piece);
    }

    /// Sections and tabs read and write their wire shape; where they
    /// were left is UI state under their `id`, apart from the tree.
    #[test]
    fn sections_and_tabs() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "section", "id": "more", "title": "More", "open": true,
              "children": [{ "piece": "text", "text": "in" }] },
            { "piece": "tabs", "id": "views", "tabs": [
                { "label": "One", "badge": "3", "children": [{ "piece": "rule" }] },
                { "label": "Two", "children": [{ "piece": "nope" }] },
            ] },
        ]});
        let node = Node::read(&wire);
        let Node::Stack { children } = &node else {
            panic!("a stack: {node:?}")
        };
        let Node::Tabs { tabs, .. } = &children[1] else {
            panic!("tabs: {:?}", children[1])
        };
        assert!(matches!(tabs[1].children[0], Node::Invalid { .. }));
        assert_eq!(Node::read(&node.value()), node);
        assert_eq!(open_key("more"), "more.open");
        assert_eq!(draft_key("note"), "note.draft");
        let widgets = json!({ "piece": "stack", "children": [
            { "piece": "diff", "text": "@@ -1 +1 @@\n-a\n+b\n", "path": "src/lib.rs" },
            { "piece": "terminal", "id": "out", "text": "\u{1b}[32mok\u{1b}[0m\r\n",
              "cols": 40, "rows": 4, "live": false, "fold": true },
        ]});
        assert_eq!(Node::read(&widgets).value(), widgets);
        let more = json!({ "piece": "stack", "children": [
            { "piece": "ticker", "id": "load", "since": 1000, "until": null },
            { "piece": "graph", "height": 10.0,
              "nodes": [
                { "id": "a", "label": "A", "x": 0.5, "y": 0.5, "tone": "neutral", "focus": true, "to": null },
                { "id": "b", "label": null, "x": 0.25, "y": 0.25, "tone": "info", "focus": false,
                  "to": { "plugin": null, "page": "note", "params": { "id": "b" } } },
              ],
              "edges": [["a", "b"]] },
        ]});
        assert_eq!(Node::read(&more).value(), more);
        let setting = json!({ "piece": "card", "children": [
            { "piece": "switch", "label": "Compact idle chats", "detail": null,
              "on": true, "action": "idle", "args": null },
        ]});
        assert_eq!(Node::read(&setting).value(), setting);
        let modal = json!({ "piece": "modal", "title": "Add server",
            "children": [{ "piece": "input", "id": "name", "placeholder": null,
                           "multiline": false, "submit": null, "keep": true, "secret": false, "focus": null }],
            "dismiss": "cancel" });
        assert_eq!(Node::read(&modal).value(), modal);
        assert_eq!(
            Node::read(&json!({ "piece": "terminal", "id": "t" })),
            Node::Terminal {
                id: "t".into(),
                text: String::new(),
                cols: 80,
                rows: 24,
                live: false,
                fold: false,
            }
        );
        let input = json!({ "piece": "input", "id": "note", "placeholder": null,
                            "multiline": true, "submit": "save", "keep": false, "secret": false, "focus": null });
        assert_eq!(Node::read(&input).value(), input);
        assert_eq!(tab_key("views"), "views.tab");
    }

    /// The tags of the pieces, as they are on the wire: a tree kept in a
    /// fixture or sent to a phone reads by these, so a rename here is a
    /// change of the contract.
    #[test]
    fn the_wire_names_of_the_pieces_are_pinned() {
        let link = json!({ "plugin": null, "page": "note", "params": {} });
        let pieces = [
            json!({ "piece": "text", "text": "x" }),
            json!({ "piece": "rich", "text": "x" }),
            json!({ "piece": "mono", "text": "x" }),
            json!({ "piece": "num", "text": "5 checked" }),
            json!({ "piece": "say", "text": "x" }),
            json!({ "piece": "heading", "text": "x" }),
            json!({ "piece": "header", "title": "x" }),
            json!({ "piece": "markdown", "text": "x" }),
            json!({ "piece": "icon", "name": "memory" }),
            json!({ "piece": "badge", "text": "3", "hot": true }),
            json!({ "piece": "pill", "text": "fact", "mono": true }),
            json!({ "piece": "status", "state": "working" }),
            json!({ "piece": "rows" }),
            json!({ "piece": "table" }),
            json!({ "piece": "title", "text": "x" }),
            json!({ "piece": "list" }),
            json!({ "piece": "code", "text": "x" }),
            json!({ "piece": "toned", "text": "x", "tone": "bad" }),
            json!({ "piece": "stack" }),
            json!({ "piece": "row" }),
            json!({ "piece": "line" }),
            json!({ "piece": "scroll" }),
            json!({ "piece": "rule" }),
            json!({ "piece": "gap" }),
            json!({ "piece": "card" }),
            json!({ "piece": "change", "title": "x", "to": link }),
            json!({ "piece": "rule_row", "name": "R1", "text": "x" }),
            json!({ "piece": "server", "state": "ask", "name": "db" }),
            json!({ "piece": "tool", "name": "git_push" }),
            json!({ "piece": "note", "title": "x" }),
            json!({ "piece": "setting", "label": "x" }),
            json!({ "piece": "switch", "label": "x", "on": true, "action": "a" }),
            json!({ "piece": "section", "id": "s", "title": "x" }),
            json!({ "piece": "input", "id": "i" }),
            json!({ "piece": "search", "id": "q" }),
            json!({ "piece": "keys", "id": "k", "action": "a" }),
            json!({ "piece": "modal", "title": "x" }),
            json!({ "piece": "image", "key": "k", "mime": "image/png", "fetch": {} }),
            json!({ "piece": "qr", "text": "x", "size": 120.0 }),
            json!({ "piece": "fetched", "key": "k", "fetch": {} }),
            json!({ "piece": "diff", "text": "x" }),
            json!({ "piece": "marked", "text": "x" }),
            json!({ "piece": "terminal", "id": "t" }),
            json!({ "piece": "ticker", "id": "t", "since": 0 }),
            json!({ "piece": "due", "id": "d", "at": 0 }),
            json!({ "piece": "ago", "id": "a", "at": 0 }),
            json!({ "piece": "spacer" }),
            json!({ "piece": "graph" }),
            json!({ "piece": "board", "action": "move" }),
            json!({ "piece": "tabs", "id": "t" }),
            json!({ "piece": "empty", "text": "x" }),
            json!({ "piece": "button", "label": "x", "action": "a" }),
            json!({ "piece": "segments", "action": "a" }),
            json!({ "piece": "link", "label": "x", "to": link }),
            json!({ "piece": "toggle", "key": "k" }),
            json!({ "piece": "choice", "key": "k" }),
            json!({ "piece": "field", "key": "k" }),
            json!({ "piece": "bars", "lit": 3 }),
            json!({ "piece": "step", "tool": "read" }),
            json!({ "piece": "figure", "text": "0.95" }),
            json!({ "piece": "ask", "text": "Which?" }),
        ];
        for piece in &pieces {
            let node = Node::read(piece);
            assert!(!matches!(node, Node::Invalid { .. }), "{node:?}");
            assert_eq!(node.value()["piece"], piece["piece"], "{piece}");
        }
        // Every piece but the one that did not read is in the list.
        let named: Vec<&str> = PIECES.iter().map(|(name, _)| *name).collect();
        for piece in &pieces {
            let name = piece["piece"].as_str().unwrap();
            assert!(named.contains(&name), "{name} is not drawn by `wire`");
        }
        assert_eq!(named.len(), pieces.len() + 1, "a piece with no pin");
        // The names of what a field holds.
        for (value, name) in [
            (json!(Kind::Primary), "primary"),
            (json!(Kind::Plain), "plain"),
            (json!(Kind::Ghost), "ghost"),
            (json!(ButtonSize::Small), "small"),
            (json!(ButtonSize::Medium), "medium"),
            (json!(ButtonSize::Large), "large"),
            (json!(State::Working), "working"),
            (json!(State::Done), "done"),
            (json!(State::Met), "met"),
            (json!(State::Stopped), "stopped"),
            (json!(State::Ask), "ask"),
            (json!(State::Ready), "ready"),
            (json!(State::Flagged), "flagged"),
            (json!(State::Held), "held"),
            (json!(State::Goal), "goal"),
            (json!(State::Idle), "idle"),
            (json!(BarsLook::Calm), "calm"),
            (json!(BarsLook::Hot), "hot"),
            (json!(Tone::Neutral), "neutral"),
            (json!(Tone::Good), "good"),
            (json!(Tone::Warn), "warn"),
            (json!(Tone::Bad), "bad"),
            (json!(Tone::Info), "info"),
            (json!(StepState::Done), "done"),
            (json!(StepState::Running), "running"),
            (json!(StepState::Failed), "failed"),
            (json!(StepState::Waits), "waits"),
            (json!(StepState::Stopped), "stopped"),
            (json!(GapSize::Small), "small"),
            (json!(GapSize::Medium), "medium"),
            (json!(GapSize::Large), "large"),
        ] {
            assert_eq!(value, json!(name));
        }
    }

    /// The pieces of the old printed look are gone: a tree that still
    /// names one says so where it stands.
    #[test]
    fn the_old_pieces_do_not_read() {
        for old in [
            json!({ "piece": "kanji", "text": "憶" }),
            json!({ "piece": "slip", "text": "a note" }),
            json!({ "piece": "stamp", "label": "exit 0" }),
            json!({ "piece": "square", "label": "1" }),
            json!({ "piece": "pips", "tones": [] }),
            json!({ "piece": "ticks", "total": 10 }),
            json!({ "piece": "progress", "share": 0.5 }),
            json!({ "piece": "mark", "state": "met" }),
            json!({ "piece": "rail" }),
            json!({ "piece": "band" }),
            json!({ "piece": "status", "text": "on", "tone": "good" }),
            json!({ "piece": "button", "label": "x", "action": "a", "kind": "hot" }),
            json!({ "piece": "button", "label": "x", "action": "a", "kind": "danger" }),
            json!({ "piece": "button", "label": "x", "action": "a", "kind": "secondary" }),
        ] {
            assert!(matches!(Node::read(&old), Node::Invalid { .. }), "{old}");
        }
    }

    /// States, counts, measures and the rows of the project's screens
    /// read and write their wire shape; what a builder leaves out is
    /// quiet, calm and unmarked, and a state or a look with no such
    /// name does not read.
    #[test]
    fn statuses_bars_and_rows() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "status", "state": "flagged", "count": 1, "label": "1 flagged" },
            { "piece": "badge", "text": "8", "hot": true },
            { "piece": "pill", "text": "P1", "mono": true },
            { "piece": "bars", "lit": 19, "total": 20, "look": "hot", "marks": [6, 16],
              "labels": [{ "at": 6, "text": "review" }, { "at": 16, "text": "block" }] },
            { "piece": "rule_row", "name": "R6", "text": "The final answer names the tests.",
              "checks": "checks final answer", "example": "Make the client honor retry-after",
              "total": 20, "marks": [7, 14],
              "labels": [{ "at": 5, "text": "0.40" }, { "at": 13, "text": "0.75" }],
              "state": "held", "count": 1,
              "actions": [{ "piece": "button", "label": "Edit", "action": "edit", "args": {},
                            "kind": "ghost", "icon": null, "size": "small" }] },
            { "piece": "server", "state": "met", "name": "linear", "command": "https://mcp.linear.app/mcp",
              "actions": [], "children": [
                { "piece": "row", "children": [{ "piece": "tool", "name": "list_issues" }] },
              ] },
            { "piece": "note", "title": "16 in flight per connection", "pill": "fact",
              "links": "1 link", "age": "3 days ago", "text": "The pool enforces the limit.",
              "to": { "plugin": null, "page": "note", "params": { "id": "n1" } } },
            { "piece": "setting", "label": "Answers sent back per run", "children": [
                { "piece": "segments", "choices": [{ "label": "1", "value": 1 }],
                  "picked": 1, "action": "retries", "args": {} },
            ] },
            { "piece": "search", "id": "q", "placeholder": "Search notes", "submit": "find", "focus": null },
            { "piece": "card", "children": [
                { "piece": "change", "id": "R6", "title": "The final answer names the tests.", "trailing": [] },
                { "piece": "change", "title": "./scripts/db-mcp --readonly", "mono": true, "trailing": [],
                  "action": "open", "args": { "n": 1 } },
            ] },
            { "piece": "say", "text": "Make the HTTP client honor `retry-after` on 429s" },
            { "piece": "figure", "text": "0.95" },
            { "piece": "ask", "text": "Which should the reference follow?", "answers": [
                { "piece": "button", "label": "hooks.rs", "action": "pick", "args": { "row": 0 },
                  "kind": "primary", "icon": null, "size": "large" },
            ], "children": [
                { "piece": "toned", "text": "What the code does.", "tone": "neutral", "mono": false },
            ] },
        ]});
        let node = Node::read(&wire);
        let Node::Stack { children } = &node else {
            panic!("a stack: {node:?}")
        };
        assert!(
            children
                .iter()
                .all(|child| !matches!(child, Node::Invalid { .. })),
            "{node:?}"
        );
        assert_eq!(node.value(), wire);
        assert_eq!(Node::read(&node.value()), node);
        assert_eq!(
            Node::read(&json!({ "piece": "bars" })),
            Node::Bars {
                lit: 0,
                total: 20,
                look: BarsLook::Calm,
                marks: Vec::new(),
                labels: Vec::new(),
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "status", "state": "met" })),
            Node::Status {
                state: State::Met,
                count: None,
                label: None,
            }
        );
        // A rule with nothing said of its state is clear.
        assert_eq!(
            Node::read(
                &json!({ "piece": "rule_row", "name": "R3", "text": "x" })
            ),
            Node::RuleRow {
                name: "R3".into(),
                text: "x".into(),
                checks: String::new(),
                example: None,
                total: 20,
                marks: Vec::new(),
                labels: Vec::new(),
                state: State::Met,
                count: None,
                actions: Vec::new(),
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "badge", "text": "3" })),
            Node::Badge {
                text: "3".into(),
                hot: false,
            }
        );
        for bad in [
            json!({ "piece": "status", "state": "happy" }),
            json!({ "piece": "status" }),
            json!({ "piece": "bars", "look": "loud" }),
            json!({ "piece": "bars", "labels": [{ "at": 1 }] }),
            json!({ "piece": "badge", "text": "x", "hot": "yes" }),
            json!({ "piece": "server", "name": "db" }),
            json!({ "piece": "change" }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
    }

    /// Headers, marked lines and buttons read and write their wire
    /// shape; what a builder leaves out is not written.
    #[test]
    fn headers_marked_lines_and_buttons() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "header", "title": "Constitution",
              "meta": [
                { "piece": "num", "text": "5 checked" },
                { "piece": "status", "state": "stopped", "count": 1, "label": "1 blocked" },
              ],
              "actions": [
                { "piece": "button", "label": "Add a rule", "action": "add", "args": {},
                  "kind": "plain", "icon": "plus" },
            ] },
            { "piece": "heading", "text": "Recalled" },
            { "piece": "marked", "text": "let retry = after;", "spans": [[5, 9], [13, 17]] },
            { "piece": "button", "label": "Start", "action": "start", "args": {},
              "kind": "primary", "icon": null, "size": "large" },
            { "piece": "button", "label": "Skip", "action": "skip", "args": {},
              "kind": "ghost", "icon": null, "size": "small", "wide": true },
        ]});
        let node = Node::read(&wire);
        let Node::Stack { children } = &node else {
            panic!("a stack: {node:?}")
        };
        assert!(
            children
                .iter()
                .all(|child| !matches!(child, Node::Invalid { .. })),
            "{node:?}"
        );
        assert_eq!(node.value(), wire);
        assert_eq!(
            children[3],
            Node::Button {
                label: "Start".into(),
                action: "start".into(),
                args: json!({}),
                kind: Kind::Primary,
                icon: None,
                size: ButtonSize::Large,
                wide: false,
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "header", "title": "Files" })),
            Node::Header {
                title: "Files".into(),
                meta: Vec::new(),
                actions: Vec::new(),
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "marked", "text": "plain" })),
            Node::Marked {
                text: "plain".into(),
                spans: Vec::new(),
            }
        );
        for bad in [
            json!({ "piece": "button", "label": "Go", "action": "go", "size": "huge" }),
            json!({ "piece": "button", "label": "Go", "action": "go", "wide": "yes" }),
            json!({ "piece": "marked", "text": "x", "spans": [[1]] }),
            json!({ "piece": "header" }),
            json!({ "piece": "header", "title": "x", "meta": "3 files" }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
    }

    /// Gaps, the QR code, segments and tabs with counts read and write
    /// their wire shape.
    #[test]
    fn gaps_segments_and_counted_tabs() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "gap", "size": "large" },
            { "piece": "qr", "text": "heiko://pair", "size": 200.0 },
            { "piece": "segments",
              "choices": [
                { "label": "Daily", "value": "daily" },
                { "label": "Weekly", "value": "weekly" },
                { "label": "3", "value": 3 },
              ],
              "picked": "weekly", "action": "every", "args": { "agent": "tidy" } },
            { "piece": "tabs", "id": "views", "tabs": [
                { "label": "Rules", "badge": "6", "children": [] },
                { "label": "Review", "badge": "1", "hot": true, "children": [] },
                { "label": "Plain", "children": [] },
            ] },
        ]});
        let node = Node::read(&wire);
        let Node::Stack { children } = &node else {
            panic!("a stack: {node:?}")
        };
        assert!(
            children
                .iter()
                .all(|child| !matches!(child, Node::Invalid { .. })),
            "{node:?}"
        );
        assert_eq!(node.value(), wire);
        assert_eq!(Node::read(&node.value()), node);
        assert_eq!(
            Node::read(&json!({ "piece": "gap" })),
            Node::Gap {
                size: GapSize::Medium,
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "segments", "action": "pick" })),
            Node::Segments {
                choices: Vec::new(),
                picked: Value::Null,
                action: "pick".into(),
                args: Value::Null,
            }
        );
        for bad in [
            json!({ "piece": "gap", "size": "huge" }),
            json!({ "piece": "segments", "choices": [{ "label": "x", "value": 1 }] }),
            json!({ "piece": "segments", "action": "pick", "choices": [{ "value": 1 }] }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
    }

    /// A walk of a tree reaches every piece a piece holds, by either
    /// way of walking: a piece that holds others is known in one place.
    #[test]
    fn a_walk_reaches_what_every_piece_holds() {
        let leaf = |n: u32| json!({ "piece": "num", "text": n.to_string() });
        let holders = [
            json!({ "piece": "stack", "children": [leaf(1)] }),
            json!({ "piece": "row", "children": [leaf(1)] }),
            json!({ "piece": "line", "children": [leaf(1)] }),
            json!({ "piece": "scroll", "children": [leaf(1)] }),
            json!({ "piece": "card", "children": [leaf(1)] }),
            json!({ "piece": "list", "items": [leaf(1)] }),
            json!({ "piece": "header", "title": "t", "meta": [leaf(1)], "actions": [leaf(2)] }),
            json!({ "piece": "change", "title": "t", "trailing": [leaf(1)] }),
            json!({ "piece": "rule_row", "name": "R1", "text": "t", "actions": [leaf(1)] }),
            json!({ "piece": "server", "state": "met", "name": "s", "actions": [leaf(1)], "children": [leaf(2)] }),
            json!({ "piece": "setting", "label": "l", "children": [leaf(1)] }),
            json!({ "piece": "section", "id": "s", "title": "t", "lead": [leaf(1)], "children": [leaf(2)] }),
            json!({ "piece": "keys", "id": "k", "action": "a", "children": [leaf(1)] }),
            json!({ "piece": "modal", "title": "t", "children": [leaf(1)] }),
            json!({ "piece": "table", "rows": [[leaf(1), leaf(2)]] }),
            json!({ "piece": "tabs", "id": "t", "tabs": [{ "label": "a", "children": [leaf(1)] }] }),
            json!({ "piece": "board", "action": "a", "columns": [
                { "id": "c", "title": "C", "cards": [{ "id": "k", "children": [leaf(1)] }] },
            ] }),
        ];
        for holder in holders {
            let node = Node::read(&holder);
            let held = node.held().len();
            assert!(held > 0, "{holder}");
            let mut seen = 0;
            let mapped = node.clone().map_children(&mut |child| {
                seen += 1;
                assert!(matches!(child, Node::Num { .. }), "{child:?}");
                Node::Rule
            });
            assert_eq!(seen, held, "{holder}");
            assert!(
                mapped.held().iter().all(|child| **child == Node::Rule),
                "{mapped:?}"
            );
        }
        // Every piece that reads with pieces in it is one of them.
        for (name, fields) in PIECES {
            let holds = fields.iter().any(|(_, field)| {
                matches!(field, Field::Children | Field::Rows)
            });
            let mut object = Map::new();
            object.insert("piece".into(), json!(name));
            for (field, kind) in *fields {
                let value = match kind {
                    Field::Children => json!([leaf(1)]),
                    Field::Rows => json!([[leaf(1)]]),
                    Field::Text | Field::MaybeText => json!("x"),
                    Field::Flag => json!(true),
                    Field::Tone => json!("good"),
                    Field::State => json!("met"),
                    Field::Kind => json!("plain"),
                    Field::Look => json!("calm"),
                    Field::Short | Field::Count | Field::Time => json!(1),
                    Field::Size => continue,
                    Field::Any => json!({}),
                    Field::To => {
                        json!({ "plugin": null, "page": "p", "params": {} })
                    }
                };
                object.insert((*field).into(), value);
            }
            let node = Node::read(&Value::Object(object));
            if holds && !matches!(node, Node::Invalid { .. }) {
                assert!(!node.held().is_empty(), "{name} holds pieces");
            }
        }
    }

    /// A page's head comes off a tree that starts with one, and off no
    /// other: a header further down is a section's title.
    #[test]
    fn a_tree_that_starts_with_a_header_gives_its_head() {
        let header = |title: &str| Node::Header {
            title: title.into(),
            meta: vec![Node::Num { text: "5".into() }],
            actions: vec![Node::Rule],
        };
        let (head, rest) =
            Node::stack([header("Memory"), Node::text("a")]).split_head();
        let head = head.unwrap();
        assert_eq!(head.title, "Memory");
        assert_eq!(head.meta, [Node::Num { text: "5".into() }]);
        assert_eq!(head.actions, [Node::Rule]);
        assert_eq!(rest, Node::stack([Node::text("a")]));
        let (head, rest) = header("Alone").split_head();
        assert_eq!(head.unwrap().title, "Alone");
        assert_eq!(rest, Node::stack([]));
        let later = Node::stack([Node::text("a"), header("Settings")]);
        assert_eq!(later.clone().split_head(), (None, later));
        let row = Node::row([header("In a row")]);
        assert_eq!(row.clone().split_head(), (None, row));
    }

    /// Every icon a tree can name is found by its file's name.
    #[test]
    fn icons_by_name() {
        assert_eq!(Icon::named("sub-agent"), Some(Icon::SubAgent));
        assert_eq!(Icon::named("memory"), Some(Icon::Memory));
        assert_eq!(Icon::named("no-such-icon"), None);
    }

    /// What a field of a piece holds, for [`wire`] to draw.
    #[derive(Clone, Copy)]
    enum Field {
        Text,
        MaybeText,
        Flag,
        Tone,
        State,
        Kind,
        Look,
        Children,
        Rows,
        Short,
        Count,
        Time,
        Size,
        Any,
        To,
    }

    /// The pieces [`wire`] draws, each with its fields. Every field may
    /// be left out, so that some pieces fail to read.
    const PIECES: &[(&str, &[(&str, Field)])] = {
        use Field::*;
        &[
            ("text", &[("text", Text)]),
            ("rich", &[("text", Text)]),
            ("mono", &[("text", Text)]),
            ("num", &[("text", Text)]),
            ("say", &[("text", Text)]),
            ("heading", &[("text", Text)]),
            (
                "header",
                &[("title", Text), ("meta", Children), ("actions", Children)],
            ),
            ("markdown", &[("text", Text)]),
            ("icon", &[("name", Text), ("tone", Tone)]),
            ("badge", &[("text", Text), ("hot", Flag)]),
            ("pill", &[("text", Text), ("mono", Flag)]),
            (
                "status",
                &[("state", State), ("count", Count), ("label", MaybeText)],
            ),
            ("rows", &[]),
            ("table", &[("rows", Rows), ("widths", Size)]),
            ("title", &[("text", Text), ("subtitle", MaybeText)]),
            ("list", &[("items", Children)]),
            (
                "code",
                &[("lang", MaybeText), ("text", Text), ("first_line", Count)],
            ),
            ("toned", &[("text", Text), ("tone", Tone), ("mono", Flag)]),
            ("stack", &[("children", Children)]),
            ("row", &[("children", Children)]),
            ("line", &[("children", Children)]),
            ("scroll", &[("height", Size), ("children", Children)]),
            ("rule", &[]),
            ("gap", &[]),
            ("card", &[("children", Children)]),
            (
                "change",
                &[
                    ("id", MaybeText),
                    ("title", Text),
                    ("mono", Flag),
                    ("trailing", Children),
                    ("to", To),
                    ("action", MaybeText),
                    ("args", Any),
                ],
            ),
            (
                "rule_row",
                &[
                    ("name", Text),
                    ("text", Text),
                    ("checks", Text),
                    ("example", MaybeText),
                    ("total", Count),
                    ("state", State),
                    ("count", Count),
                    ("actions", Children),
                ],
            ),
            (
                "server",
                &[
                    ("state", State),
                    ("name", Text),
                    ("command", Text),
                    ("actions", Children),
                    ("children", Children),
                ],
            ),
            ("tool", &[("name", Text)]),
            (
                "note",
                &[
                    ("title", Text),
                    ("pill", MaybeText),
                    ("links", MaybeText),
                    ("age", MaybeText),
                    ("text", Text),
                    ("to", To),
                    ("action", MaybeText),
                    ("args", Any),
                ],
            ),
            ("setting", &[("label", Text), ("children", Children)]),
            (
                "switch",
                &[
                    ("label", Text),
                    ("detail", MaybeText),
                    ("on", Flag),
                    ("action", Text),
                    ("args", Any),
                ],
            ),
            (
                "section",
                &[
                    ("id", Text),
                    ("title", Text),
                    ("open", Flag),
                    ("lead", Children),
                    ("children", Children),
                ],
            ),
            (
                "input",
                &[
                    ("id", Text),
                    ("placeholder", MaybeText),
                    ("multiline", Flag),
                    ("focus", Count),
                ],
            ),
            (
                "search",
                &[
                    ("id", Text),
                    ("placeholder", MaybeText),
                    ("submit", MaybeText),
                    ("focus", Count),
                ],
            ),
            (
                "keys",
                &[("id", Text), ("action", Text), ("children", Children)],
            ),
            (
                "modal",
                &[
                    ("title", Text),
                    ("children", Children),
                    ("dismiss", MaybeText),
                ],
            ),
            (
                "image",
                &[
                    ("key", Text),
                    ("mime", Text),
                    ("fetch", Any),
                    ("height", Size),
                ],
            ),
            ("qr", &[("text", Text), ("size", Size)]),
            ("fetched", &[("key", Text), ("fetch", Any)]),
            ("diff", &[("text", Text), ("path", MaybeText)]),
            ("marked", &[("text", Text)]),
            (
                "terminal",
                &[
                    ("id", Text),
                    ("text", Text),
                    ("cols", Short),
                    ("live", Flag),
                ],
            ),
            ("ticker", &[("id", Text), ("since", Time), ("until", Time)]),
            ("due", &[("id", Text), ("at", Time)]),
            ("ago", &[("id", Text), ("at", Time)]),
            ("spacer", &[]),
            ("graph", &[("height", Size)]),
            ("board", &[("action", Text)]),
            ("tabs", &[("id", Text)]),
            ("empty", &[("text", Text)]),
            (
                "button",
                &[
                    ("label", Text),
                    ("action", Text),
                    ("args", Any),
                    ("kind", Kind),
                    ("icon", MaybeText),
                    ("wide", Flag),
                ],
            ),
            ("segments", &[("action", Text), ("picked", Any)]),
            ("link", &[("label", Text), ("to", To)]),
            ("toggle", &[("key", Text), ("label", MaybeText)]),
            ("choice", &[("key", Text), ("args", Any)]),
            ("field", &[("key", Text)]),
            ("bars", &[("lit", Count), ("total", Count), ("look", Look)]),
            (
                "step",
                &[
                    ("tool", Text),
                    ("subject", Text),
                    ("receipt", Text),
                    ("icon", MaybeText),
                ],
            ),
            ("figure", &[("text", Text)]),
            (
                "ask",
                &[
                    ("text", Text),
                    ("answers", Children),
                    ("children", Children),
                ],
            ),
            ("invalid", &[("why", Text)]),
        ]
    };

    /// A tree in the shape `heiko.ui` sends, some of it wrong: a field
    /// left out or of the wrong kind, a tone no one knows, a size past
    /// what an `f32` holds, a count past what a `u16` holds.
    #[hegel::composite]
    fn wire(tc: &hegel::TestCase, depth: u8) -> Value {
        use hegel::generators as gs;
        let pick = |n: usize| tc.draw(gs::integers::<usize>().max_value(n));
        if pick(9) == 0 {
            return json!(tc.draw(gs::text().max_size(3)));
        }
        let (piece, fields) = PIECES[pick(PIECES.len() - 1)];
        let mut object = Map::new();
        object.insert("piece".into(), json!(piece));
        for &(name, field) in fields {
            if pick(5) == 0 {
                continue;
            }
            let children = |tc: &hegel::TestCase| -> Value {
                if depth == 0 {
                    return json!([]);
                }
                let count = tc.draw(gs::integers::<usize>().max_value(2));
                let child = |_| tc.draw(wire(depth - 1));
                Value::Array((0..count).map(child).collect())
            };
            let value = match field {
                Field::Text => json!(tc.draw(gs::text().max_size(3))),
                Field::MaybeText => match pick(2) {
                    0 => Value::Null,
                    1 => json!(5),
                    _ => json!(tc.draw(gs::text().max_size(3))),
                },
                Field::Flag => json!(tc.draw(gs::booleans())),
                Field::Tone => json!(
                    ["neutral", "good", "warn", "bad", "info", "loud"][pick(5)]
                ),
                Field::State => {
                    json!(["working", "met", "ask", "held", "happy"][pick(4)])
                }
                Field::Kind => {
                    json!(["primary", "plain", "ghost", "hot"][pick(3)])
                }
                Field::Look => json!(["calm", "hot", "loud"][pick(2)]),
                Field::Children => children(tc),
                Field::Rows => {
                    let rows = pick(2);
                    Value::Array((0..rows).map(|_| children(tc)).collect())
                }
                Field::Short => json!([0u64, 80, 65_535, 65_536][pick(3)]),
                Field::Count => {
                    json!([0u64, 7, u64::from(u32::MAX), 1 << 40][pick(3)])
                }
                Field::Time => json!([0i64, -1, i64::MAX, i64::MIN][pick(3)]),
                Field::Size => match pick(5) {
                    0 => json!([1.5, 1e39]),
                    1 => json!(1e39),
                    2 => json!(-3.5e38),
                    3 => json!(1e-50),
                    4 => json!(0.1),
                    _ => json!(12),
                },
                Field::Any => match pick(3) {
                    0 => Value::Null,
                    1 => json!({ "n": 1 }),
                    2 => json!("x"),
                    _ => json!([1.5]),
                },
                Field::To => {
                    json!({ "plugin": null, "page": "notes", "params": {} })
                }
            };
            object.insert(name.into(), value);
        }
        Value::Object(object)
    }

    /// Shrunk from `reading_a_ui_tree_is_idempotent`: a size past what
    /// an `f32` holds does not read, as it would read as infinite and
    /// write back as `null`, which reads as something else again.
    #[test]
    fn a_size_past_an_f32_does_not_read() {
        let sent = json!({ "piece": "qr", "text": "", "size": 1e39 });
        let read = Node::read(&sent);
        assert!(matches!(read, Node::Invalid { .. }), "{read:?}");
        assert_eq!(Node::read(&read.value()), read);
        let scroll = json!({ "piece": "scroll", "height": -1e39 });
        assert!(matches!(Node::read(&scroll), Node::Invalid { .. }));
        let fits = json!({ "piece": "qr", "text": "", "size": 3e38 });
        assert!(matches!(Node::read(&fits), Node::Qr { .. }));
    }

    /// Reading a plugin's UI tree is idempotent: a tree read, written
    /// and read again is the tree read the first time, whatever was
    /// sent, so a tree that passes through the wire twice draws the
    /// same. Generator: [`wire`], over the pieces, some wrong.
    #[hegel::test(test_cases = 1000)]
    fn reading_a_ui_tree_is_idempotent(tc: hegel::TestCase) {
        let sent = tc.draw(wire(3));
        let read = Node::read(&sent);
        assert_eq!(Node::read(&read.value()), read, "{sent}");
    }

    #[test]
    fn flat_node_constructors_round_trip_and_rule_between_rows() {
        let pieces = vec![
            Node::mono("src/lib.rs"),
            Node::num("3 files"),
            Node::heading("Tools"),
            Node::rich("**bold**"),
            Node::toned("warn", Tone::Warn),
            Node::toned_mono("err", Tone::Bad),
            Node::quiet("note"),
            Node::quiet_mono("7a8d41b"),
            Node::status(State::Met, "Saved"),
            Node::problem("broken"),
            Node::button(
                "Run",
                Kind::Plain,
                ButtonSize::Small,
                "run",
                json!(1),
            ),
            Node::ghost_button(
                "Cancel",
                ButtonSize::Medium,
                "cancel",
                Value::Null,
            ),
            Node::primary_button("Save", ButtonSize::Large, "save", json!({})),
        ];
        for piece in &pieces {
            assert_eq!(Node::read(&piece.value()), *piece);
        }
        assert!(Node::ruled(std::iter::empty()).is_empty());
        assert_eq!(Node::ruled([Node::text("a")]), vec![Node::text("a")]);
        assert_eq!(
            Node::ruled([Node::text("a"), Node::text("b")]),
            vec![Node::text("a"), Node::Rule, Node::text("b")]
        );
    }
}
