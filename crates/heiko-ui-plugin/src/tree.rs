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

/// What a button is for, as its look says.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Primary,
    #[default]
    Secondary,
    Danger,
    /// One that needs the person: a small block in the offset print.
    Hot,
}

/// How big a primary [`Node::Button`] is, by name on the wire.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum ButtonSize {
    /// In a header or a list.
    #[default]
    Small,
    /// Beside a composer.
    Medium,
    /// A screen's main action.
    Large,
}

/// Whether a value is what a builder leaves out, and so is not written.
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The color a mark, a stamp, a square or a slip is printed in, by name
/// on the wire: one of the tones, or one of the palette's other colors.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Ink {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
    Teal,
    Cyan,
    Purple,
    Yellow,
    Bright,
}

/// The state a [`Node::Mark`] shows, by name on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkState {
    Working,
    Asks,
    Failing,
    Met,
    Limit,
    Cap,
    Idle,
}

/// How a [`Node::Square`] is drawn, by name on the wire: not reached yet,
/// outlined in its color, or filled with it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum SquareLook {
    #[default]
    Quiet,
    Outlined,
    Filled,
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

/// A label under a tick of [`Node::Ticks`]: the tick's index, from 0,
/// and what it says.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TickLabel {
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

/// One piece of a view tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "lowercase")]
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
    /// A small label over a group, in `tone` when given.
    Heading {
        text: String,
        #[serde(default, skip_serializing_if = "is_default")]
        tone: Ink,
    },
    /// A section's head, which does not fold: its title over the heavy
    /// rule, `meta` in small print at the right, then `actions`.
    Header {
        title: String,
        #[serde(default)]
        meta: Option<String>,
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
    Badge {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// A word or two in a tone, with no frame: a count, a state.
    Pill {
        text: String,
        #[serde(default)]
        tone: Tone,
    },
    /// A mark, a line and small print: a plugin's status.
    Status {
        text: String,
        #[serde(default)]
        detail: Option<String>,
        #[serde(default)]
        tone: Tone,
    },
    Rows {
        #[serde(default)]
        rows: Vec<KeyValue>,
    },
    /// A header row over rows of pieces.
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
    /// A page's title, with what it is about under it.
    Title {
        text: String,
        #[serde(default)]
        subtitle: Option<String>,
        /// The title's ink; a note's title takes its tone.
        #[serde(default, skip_serializing_if = "is_default")]
        tone: Ink,
    },
    List {
        #[serde(default, deserialize_with = "nodes")]
        items: Vec<Node>,
    },
    /// A strip of ticks `share` of the way lit, from 0 to 1.
    Progress {
        #[serde(default)]
        share: f64,
        #[serde(default)]
        label: Option<String>,
    },
    /// `first_line`, when given, numbers its lines from it.
    Code {
        #[serde(default)]
        lang: Option<String>,
        text: String,
        #[serde(default)]
        first_line: Option<u32>,
    },
    /// A line in a tone: a passed test in green, a line that matters
    /// less dimmed (neutral). `mono` sets it in the monospace face.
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
    /// Pieces side by side, wrapping. After a [`Node::Kanji`] they do
    /// not wrap under it: the glyph keeps its width and the rest takes
    /// what is left.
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
    /// Pieces in a group of their own, under a hairline.
    Card {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// Pieces one under the other on the flat darker plane, padded: a
    /// result.
    Band {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// Pieces one under the other, a line down the left joining the
    /// squares they start with: the steps of a change, a queue.
    Rail {
        #[serde(default, deserialize_with = "nodes")]
        children: Vec<Node>,
    },
    /// A setting's row: its label and small print, and a switch showing
    /// `on`. A click carries out `action`, the plugin's own.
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
    /// note: its title in the mono face, over a hairline once open,
    /// with the pieces of `lead` before the title.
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
        /// Raised to give it the keys: each new number moves them here
        /// once, so drawing again never takes them back.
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
    /// pairing code. With `offset`, printed over the hard offset.
    Qr {
        text: String,
        #[serde(deserialize_with = "finite")]
        size: f32,
        #[serde(default, skip_serializing_if = "is_default")]
        offset: bool,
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
    /// One line of code, the `spans` of it on a flat blue ground: a line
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
        #[serde(
            default = "default_graph_height",
            deserialize_with = "finite"
        )]
        height: f32,
        #[serde(default)]
        nodes: Vec<GraphNode>,
        #[serde(default)]
        edges: Vec<(String, String)>,
    },
    /// Columns of cards. Dragging a card to another column carries out
    /// `action` with `{ card, from, to }`, the card's id and the two
    /// columns': what the move stands for is the plugin's to do. Too
    /// narrow for its columns, as on a phone, it shows one at a time, as
    /// tabs.
    Board {
        action: String,
        #[serde(default)]
        columns: Vec<BoardColumn>,
    },
    /// Tabs, one shown at a time. Which is chosen is the interface's
    /// state, under the plugin's `id`; until the person picks, the first.
    Tabs {
        id: String,
        #[serde(default)]
        tabs: Vec<Tab>,
    },
    /// What shows where there is nothing yet.
    Empty {
        text: String,
    },
    /// A button that asks the plugin to carry out `action` with `args`.
    /// With no label and an icon, a small square around the icon.
    /// `size` is a primary button's. A `wide` one takes the whole
    /// width, its label at the left; a wide primary one may have
    /// `detail`, a second line in smaller text inside the block.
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// A labelled choice: its `choices` side by side, the one whose
    /// value is `picked` outlined in blue over the offset, the others
    /// quiet flat blocks. A click carries out `action`, the plugin's
    /// own, with `args` and the choice's `value`.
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
    /// A quantity: `total` square ticks, the first `lit` of them in
    /// `tone`, those at the indexes in `marked` (from 0) white, as
    /// thresholds on the strip. `labels` are small print under it, each
    /// centred under its tick.
    Ticks {
        #[serde(default)]
        lit: u32,
        total: u32,
        #[serde(default)]
        tone: Ink,
        #[serde(default)]
        marked: Vec<u32>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<TickLabel>,
    },
    /// One small square for each of a few things, each in its ink: the
    /// calls a script made, by how they went. No wider than its squares.
    Pips {
        #[serde(default)]
        tones: Vec<Ink>,
    },
    /// The small mark of a state; with a `count` above one, the count
    /// before it.
    Mark {
        state: MarkState,
        #[serde(default)]
        count: Option<u32>,
    },
    /// A word or two in mono, outlined in `tone`: `exit 0`, `queued`.
    Stamp {
        label: String,
        #[serde(default)]
        tone: Ink,
    },
    /// A small square holding a number or a letter: a step, a check, a
    /// place in a queue. With an `action`, the plugin's own, a click
    /// carries it out with `args`: a segment, a toggle.
    Square {
        label: String,
        #[serde(default)]
        style: SquareLook,
        #[serde(default)]
        tone: Ink,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Value::is_null")]
        args: Value,
    },
    /// A call made inside another (ADR 0060): a lettered step, its tool
    /// in its kind's color, what it is about, and what came back.
    Step {
        label: String,
        tool: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        kind: Option<theme::ToolKind>,
        #[serde(default)]
        subject: String,
        #[serde(default)]
        receipt: String,
        #[serde(default)]
        state: StepState,
    },
    /// A note or an id on a label outlined in `tone`; `dashed` for one
    /// proposed, not kept yet. With `to`, a click opens that page.
    Slip {
        text: String,
        #[serde(default)]
        tone: Ink,
        #[serde(default)]
        dashed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Link>,
    },
    /// A big number or time, in the display face.
    Figure {
        text: String,
    },
    /// A large glyph in the display face, in `tone`: the mark beside a
    /// note.
    Kanji {
        text: String,
        #[serde(default)]
        tone: Ink,
    },
    /// A piece that did not read, and why.
    #[serde(skip_deserializing)]
    Invalid {
        why: String,
    },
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
            { "piece": "status", "text": "on", "detail": "2 turns", "tone": "good" },
            { "piece": "rows", "rows": [{ "key": "a", "value": "1" }] },
            { "piece": "progress", "share": 0.5, "label": "half" },
            { "piece": "code", "lang": "rust", "text": "fn f() {}", "first_line": 3 },
            { "piece": "button", "label": "Reset", "action": "reset", "args": { "n": 1 }, "kind": "danger", "icon": null },
            { "piece": "row", "children": [{ "piece": "badge", "text": "x", "tone": "warn" }] },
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
    /// text, `null` is no value, a button without a kind is secondary.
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
                kind: Kind::Secondary,
                icon: None,
                size: ButtonSize::Small,
                wide: false,
                detail: None,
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
                { "label": "One", "children": [{ "piece": "rule" }] },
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

    /// The pieces of the printed language read and write their wire
    /// shape; what a builder leaves out is neutral, quiet and unmarked,
    /// and a color or a state with no such name does not read.
    #[test]
    fn marks_stamps_and_ticks() {
        let wire = json!({ "piece": "row", "children": [
            { "piece": "kanji", "text": "憶", "tone": "teal" },
            { "piece": "ticks", "lit": 6, "total": 21, "tone": "bad", "marked": [6, 16] },
            { "piece": "mark", "state": "asks", "count": 3 },
            { "piece": "stamp", "label": "exit 0", "tone": "good" },
            { "piece": "square", "label": "1", "style": "outlined", "tone": "yellow" },
            { "piece": "slip", "text": "Cap applies to server hints too", "tone": "teal", "dashed": true },
            { "piece": "figure", "text": "14:00" },
        ]});
        let node = Node::read(&wire);
        assert!(
            matches!(&node, Node::Row { children } if children.iter().all(|child| !matches!(child, Node::Invalid { .. }))),
            "{node:?}"
        );
        assert_eq!(node.value(), wire);
        assert_eq!(
            Node::read(&json!({ "piece": "ticks", "total": 10 })),
            Node::Ticks {
                lit: 0,
                total: 10,
                tone: Ink::Neutral,
                marked: Vec::new(),
                labels: Vec::new(),
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "square", "label": "2" })),
            Node::Square {
                label: "2".into(),
                style: SquareLook::Quiet,
                tone: Ink::Neutral,
                action: None,
                args: Value::Null,
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "mark", "state": "met" })),
            Node::Mark {
                state: MarkState::Met,
                count: None,
            }
        );
        for bad in [
            json!({ "piece": "mark", "state": "happy" }),
            json!({ "piece": "stamp", "label": "x", "tone": "mauve" }),
            json!({ "piece": "ticks", "lit": 2 }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
    }

    /// The pieces results and change lists are made of read and write
    /// their wire shape; what a builder leaves out is not written, so a
    /// piece from before them reads and writes as it did.
    #[test]
    fn headers_bands_rails_and_marked_lines() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "header", "title": "Changes", "meta": "3 files", "actions": [
                { "piece": "button", "label": "Land", "action": "land", "args": {},
                  "kind": "hot", "icon": null },
            ] },
            { "piece": "heading", "text": "Recalled", "tone": "teal" },
            { "piece": "band", "children": [
                { "piece": "marked", "text": "let retry = after;", "spans": [[5, 9], [13, 17]] },
            ] },
            { "piece": "rail", "children": [
                { "piece": "row", "children": [
                    { "piece": "square", "label": "1", "style": "filled", "tone": "info",
                      "action": "pick", "args": { "n": 1 } },
                    { "piece": "text", "text": "first" },
                ] },
            ] },
            { "piece": "slip", "text": "Cap applies to hints", "tone": "teal", "dashed": false,
              "to": { "plugin": null, "page": "note", "params": { "id": "cap" } } },
            { "piece": "button", "label": "Start", "action": "start", "args": {},
              "kind": "primary", "icon": null, "size": "large" },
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
            children[5],
            Node::Button {
                label: "Start".into(),
                action: "start".into(),
                args: json!({}),
                kind: Kind::Primary,
                icon: None,
                size: ButtonSize::Large,
                wide: false,
                detail: None,
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "header", "title": "Files" })),
            Node::Header {
                title: "Files".into(),
                meta: None,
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
        // Pieces from before these: nothing new is written for them.
        for old in [
            json!({ "piece": "heading", "text": "Rules" }),
            json!({ "piece": "square", "label": "2", "style": "quiet", "tone": "neutral" }),
            json!({ "piece": "slip", "text": "kept", "tone": "good", "dashed": false }),
            json!({ "piece": "button", "label": "Go", "action": "go", "args": {},
                    "kind": "secondary", "icon": null }),
        ] {
            let node = Node::read(&old);
            assert!(!matches!(node, Node::Invalid { .. }), "{node:?}");
            assert_eq!(node.value(), old);
        }
        assert_eq!(
            Node::read(&json!({ "piece": "heading", "text": "Rules" })),
            Node::Heading {
                text: "Rules".into(),
                tone: Ink::Neutral,
            }
        );
        for bad in [
            json!({ "piece": "button", "label": "Go", "action": "go", "size": "huge" }),
            json!({ "piece": "heading", "text": "x", "tone": "mauve" }),
            json!({ "piece": "marked", "text": "x", "spans": [[1]] }),
            json!({ "piece": "header" }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
    }

    /// Wide buttons, gaps, tick labels, the printed QR code and segments
    /// read and write their wire shape; what a builder leaves out is not
    /// written, so a piece from before them reads and writes as it did.
    #[test]
    fn wide_buttons_gaps_labels_and_segments() {
        let wire = json!({ "piece": "stack", "children": [
            { "piece": "button", "label": "Start a run", "action": "start", "args": {},
              "kind": "primary", "icon": null, "size": "large", "wide": true,
              "detail": "on main, with the plan" },
            { "piece": "button", "label": "Skip", "action": "skip", "args": {},
              "kind": "secondary", "icon": null, "wide": true },
            { "piece": "gap", "size": "large" },
            { "piece": "ticks", "lit": 6, "total": 21, "tone": "info", "marked": [16],
              "labels": [{ "at": 0, "text": "0" }, { "at": 16, "text": "compacts" }] },
            { "piece": "qr", "text": "heiko://pair", "size": 200.0, "offset": true },
            { "piece": "segments",
              "choices": [
                { "label": "Daily", "value": "daily" },
                { "label": "Weekly", "value": "weekly" },
                { "label": "3", "value": 3 },
              ],
              "picked": "weekly", "action": "every", "args": { "agent": "tidy" } },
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
            children[0],
            Node::Button {
                label: "Start a run".into(),
                action: "start".into(),
                args: json!({}),
                kind: Kind::Primary,
                icon: None,
                size: ButtonSize::Large,
                wide: true,
                detail: Some("on main, with the plan".into()),
            }
        );
        assert_eq!(
            children[3],
            Node::Ticks {
                lit: 6,
                total: 21,
                tone: Ink::Info,
                marked: vec![16],
                labels: vec![
                    TickLabel {
                        at: 0,
                        text: "0".into(),
                    },
                    TickLabel {
                        at: 16,
                        text: "compacts".into(),
                    },
                ],
            }
        );
        // What a builder leaves out: a medium gap, a plain QR code,
        // nothing picked.
        assert_eq!(
            Node::read(&json!({ "piece": "gap" })),
            Node::Gap {
                size: GapSize::Medium,
            }
        );
        assert_eq!(
            Node::read(&json!({ "piece": "qr", "text": "x", "size": 120.0 })),
            Node::Qr {
                text: "x".into(),
                size: 120.,
                offset: false,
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
        // Pieces from before these: nothing new is written for them.
        for old in [
            json!({ "piece": "button", "label": "Go", "action": "go", "args": {},
                    "kind": "primary", "icon": null, "size": "medium" }),
            json!({ "piece": "ticks", "lit": 2, "total": 10, "tone": "good", "marked": [] }),
            json!({ "piece": "qr", "text": "x", "size": 200.0 }),
        ] {
            let node = Node::read(&old);
            assert!(!matches!(node, Node::Invalid { .. }), "{node:?}");
            assert_eq!(node.value(), old);
        }
        for bad in [
            json!({ "piece": "gap", "size": "huge" }),
            json!({ "piece": "ticks", "total": 4, "labels": [{ "at": 1 }] }),
            json!({ "piece": "segments", "choices": [{ "label": "x", "value": 1 }] }),
            json!({ "piece": "segments", "action": "pick", "choices": [{ "value": 1 }] }),
            json!({ "piece": "button", "label": "Go", "action": "go", "wide": "yes" }),
        ] {
            assert!(matches!(Node::read(&bad), Node::Invalid { .. }), "{bad}");
        }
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
        Ink,
        Children,
        Rows,
        Short,
        Count,
        Time,
        Size,
        Share,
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
            ("heading", &[("text", Text), ("tone", Ink)]),
            (
                "header",
                &[("title", Text), ("meta", MaybeText), ("actions", Children)],
            ),
            ("markdown", &[("text", Text)]),
            ("icon", &[("name", Text), ("tone", Tone)]),
            ("badge", &[("text", Text), ("tone", Tone)]),
            ("pill", &[("text", Text), ("tone", Tone)]),
            (
                "status",
                &[("text", Text), ("detail", MaybeText), ("tone", Tone)],
            ),
            ("table", &[("rows", Rows), ("widths", Size)]),
            (
                "title",
                &[("text", Text), ("subtitle", MaybeText), ("tone", Ink)],
            ),
            ("list", &[("items", Children)]),
            ("progress", &[("share", Share), ("label", MaybeText)]),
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
            ("card", &[("children", Children)]),
            ("band", &[("children", Children)]),
            ("rail", &[("children", Children)]),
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
            ("qr", &[("text", Text), ("size", Size), ("offset", Flag)]),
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
            ("empty", &[("text", Text)]),
            (
                "button",
                &[
                    ("label", Text),
                    ("action", Text),
                    ("args", Any),
                    ("icon", MaybeText),
                    ("wide", Flag),
                    ("detail", MaybeText),
                ],
            ),
            ("link", &[("label", Text), ("to", To)]),
            ("toggle", &[("key", Text), ("label", MaybeText)]),
            ("choice", &[("key", Text), ("args", Any)]),
            ("field", &[("key", Text)]),
            (
                "ticks",
                &[("lit", Count), ("total", Count), ("tone", Ink)],
            ),
            ("mark", &[("count", Count)]),
            ("stamp", &[("label", Text), ("tone", Ink)]),
            (
                "square",
                &[
                    ("label", Text),
                    ("tone", Ink),
                    ("action", MaybeText),
                    ("args", Any),
                ],
            ),
            (
                "slip",
                &[("text", Text), ("tone", Ink), ("dashed", Flag), ("to", To)],
            ),
            ("figure", &[("text", Text)]),
            ("kanji", &[("text", Text), ("tone", Ink)]),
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
                Field::Ink => json!(
                    ["neutral", "teal", "bright", "bad", "loud"][pick(4)]
                ),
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
                Field::Share => json!([0.5, 1e300, -0.0, 2.0][pick(3)]),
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
}
