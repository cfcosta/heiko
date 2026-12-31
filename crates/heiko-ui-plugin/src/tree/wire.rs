use heiko_ui_client::plan::{ButtonVariant, GraphTone};
use serde::{Deserialize, Deserializer, de::IgnoredAny};
use serde_json::{Map, Value};

use crate::Link;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum OrIgnore<T> {
    Ok(T),
    Ignore(IgnoredAny),
}

impl<T> OrIgnore<T> {
    pub(super) fn into_option(self) -> Option<T> {
        match self {
            Self::Ok(value) => Some(value),
            Self::Ignore(_) => None,
        }
    }

    pub(super) fn unwrap_or_default(self) -> T
    where
        T: Default,
    {
        self.into_option().unwrap_or_default()
    }
}

pub(super) fn lenient_opt<'de, D, T>(
    deserializer: D,
) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(OrIgnore::<T>::deserialize(deserializer)?.into_option())
}

pub(super) fn lenient_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(OrIgnore::<T>::deserialize(deserializer)?.unwrap_or_default())
}

pub(super) fn default_true() -> bool {
    true
}

pub(super) fn lenient_true<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(OrIgnore::<bool>::deserialize(deserializer)?
        .into_option()
        .unwrap_or(true))
}

pub(super) fn present_lenient_u64<'de, D>(
    deserializer: D,
) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Some(
        OrIgnore::<u64>::deserialize(deserializer)?
            .into_option()
            .unwrap_or(0),
    ))
}

pub(super) use crate::client_surface::some_value;

pub(super) fn empty_object() -> Value {
    Value::Object(Map::new())
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum LinkWire {
    Page(String),
    Link(Link),
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ToneWire {
    #[serde(alias = "ok", alias = "green")]
    Good,
    #[serde(alias = "amber", alias = "yellow")]
    Warn,
    #[serde(alias = "err", alias = "error", alias = "red")]
    Bad,
    #[serde(alias = "accent", alias = "blue")]
    Info,
    #[serde(other)]
    Neutral,
}

impl From<ToneWire> for GraphTone {
    fn from(tone: ToneWire) -> Self {
        match tone {
            ToneWire::Good => Self::Good,
            ToneWire::Warn => Self::Warn,
            ToneWire::Bad => Self::Bad,
            ToneWire::Info => Self::Info,
            ToneWire::Neutral => Self::Neutral,
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum ButtonKind {
    Primary,
    Danger,
    Ghost,
    #[default]
    #[serde(other)]
    Secondary,
}

impl From<ButtonKind> for ButtonVariant {
    fn from(kind: ButtonKind) -> Self {
        match kind {
            ButtonKind::Primary => Self::Primary,
            ButtonKind::Danger => Self::Danger,
            ButtonKind::Ghost => Self::Ghost,
            ButtonKind::Secondary => Self::Secondary,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum ScalarText {
    Str(String),
    U64(u64),
    I64(i64),
}

impl ScalarText {
    pub(super) fn into_non_empty(self) -> Option<String> {
        match self {
            Self::Str(s) if !s.is_empty() => Some(s),
            Self::Str(_) => None,
            Self::U64(n) => Some(n.to_string()),
            Self::I64(n) => Some(n.to_string()),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum TabActive {
    Index(u64),
    Label(String),
}

#[derive(Default, Deserialize)]
pub(super) struct SegmentChoiceWire {
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) label: String,
    #[serde(default)]
    pub(super) value: Value,
}

#[derive(Default, Deserialize)]
pub(super) struct KeyValueWire {
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) key: String,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) value: String,
}

#[derive(Default, Deserialize)]
pub(super) struct GraphNodeWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) id: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) x: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) y: Option<f64>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) to: Option<LinkWire>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) tone: Option<ToneWire>,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) focus: bool,
}

#[derive(Default, Deserialize)]
pub(super) struct TabWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) badge: Option<ScalarText>,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) selected: bool,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) active: bool,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) children: Vec<Value>,
}

#[derive(Default, Deserialize)]
pub(super) struct BoardColumnWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) badge: Option<ScalarText>,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) items: Vec<Value>,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) cards: Vec<OrIgnore<BoardCardWire>>,
}

#[derive(Default, Deserialize)]
pub(super) struct BoardCardWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) title: Option<String>,
}

#[derive(Default, Deserialize)]
pub(super) struct DetailRowWire {
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) label: String,
    #[serde(default)]
    pub(super) value: Value,
}

#[derive(Default, Deserialize)]
pub(super) struct ChartPointWire {
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) label: String,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) value: f64,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) tone: Option<ToneWire>,
}

#[derive(Default, Deserialize)]
pub(super) struct TimelineItemWire {
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) date: String,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) title: String,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) detail: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) badge: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) tone: Option<ToneWire>,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) children: Vec<Value>,
}

#[derive(Default, Deserialize)]
pub(super) struct BarWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) label: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct StepWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) tool: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) title: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) name: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) verb: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) subject: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) receipt: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) detail: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) sub: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) summary: Option<String>,
    /// A note's kind, how many notes link it and how old it is.
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) pill: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) links: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) age: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) to: Option<LinkWire>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) action: Option<String>,
    #[serde(default = "empty_object")]
    pub(super) args: Value,
    #[serde(default, deserialize_with = "lenient_default")]
    pub(super) children: Vec<Value>,
    #[serde(default, deserialize_with = "some_value")]
    pub(super) body: Option<Value>,
}

#[derive(Deserialize)]
pub(super) struct FallbackWire {
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) text: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) label: Option<String>,
    #[serde(default, deserialize_with = "lenient_opt")]
    pub(super) name: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum WireNode {
    Piece(Box<PieceWire>),
    Fallback(FallbackWire),
    Text(String),
    Empty(IgnoredAny),
}

#[derive(Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
pub(super) enum PieceWire {
    #[serde(alias = "scroll")]
    Stack {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Modal {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        dismiss: Option<String>,
    },
    List {
        #[serde(default, deserialize_with = "lenient_default")]
        items: Vec<Value>,
    },
    Card {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Ask {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        answers: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "line")]
    Row {
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "say", alias = "empty", alias = "marked")]
    Text {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Rich {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Mono {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Num {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    #[serde(alias = "figure")]
    Heading {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Title {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        sub: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        subtitle: Option<String>,
    },
    Toned {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        mono: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    #[serde(alias = "pill")]
    Badge {
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
        #[serde(default, deserialize_with = "lenient_default")]
        hot: bool,
    },
    #[serde(alias = "markdown")]
    Prose {
        #[serde(default, deserialize_with = "lenient_opt")]
        markdown: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        text: Option<String>,
    },
    #[serde(alias = "diff")]
    Code {
        #[serde(default, deserialize_with = "lenient_opt")]
        lang: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Rule,
    Button {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "lenient_default")]
        kind: ButtonKind,
        #[serde(default, deserialize_with = "lenient_opt")]
        disabled: Option<bool>,
        #[serde(default, deserialize_with = "lenient_opt")]
        icon: Option<String>,
    },
    Link {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        to: Option<LinkWire>,
    },
    Toggle {
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        key: String,
    },
    Switch {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "lenient_default")]
        on: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        detail: Option<String>,
    },
    Choice {
        #[serde(default, deserialize_with = "lenient_default")]
        id: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        options: Vec<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        initial: Option<String>,
    },
    Segments {
        #[serde(default, deserialize_with = "lenient_default")]
        action: String,
        #[serde(default = "empty_object")]
        args: Value,
        #[serde(default, deserialize_with = "some_value")]
        picked: Option<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        choices: Vec<OrIgnore<SegmentChoiceWire>>,
    },
    Section {
        #[serde(default = "default_true", deserialize_with = "lenient_true")]
        open: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        lead: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    #[serde(alias = "field")]
    Setting {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Header {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        meta: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        right: Option<Vec<Value>>,
        #[serde(default, deserialize_with = "lenient_opt")]
        actions: Option<Vec<Value>>,
    },
    Table {
        #[serde(default, deserialize_with = "lenient_opt")]
        widths: Option<Vec<OrIgnore<f64>>>,
        #[serde(default, deserialize_with = "lenient_default")]
        head: Vec<OrIgnore<String>>,
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<Vec<Value>>>,
    },
    Rows {
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<KeyValueWire>>,
    },
    Secret {
        #[serde(default, deserialize_with = "lenient_opt")]
        name: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        placeholder: Option<String>,
    },
    #[serde(alias = "search")]
    Input {
        #[serde(default, deserialize_with = "lenient_default")]
        id: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        placeholder: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        multiline: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        keep: bool,
        #[serde(default, deserialize_with = "lenient_opt")]
        action: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        submit: Option<String>,
        #[serde(default = "empty_object")]
        args: Value,
    },
    Graph {
        #[serde(default, deserialize_with = "lenient_opt")]
        height: Option<f64>,
        #[serde(default, deserialize_with = "lenient_default")]
        nodes: Vec<OrIgnore<GraphNodeWire>>,
        #[serde(default, deserialize_with = "lenient_default")]
        edges: Vec<OrIgnore<[String; 2]>>,
    },
    Status {
        #[serde(default, deserialize_with = "lenient_opt")]
        state: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        count: Option<ScalarText>,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
    },
    #[serde(
        alias = "rule_row",
        alias = "server",
        alias = "change",
        alias = "note"
    )]
    Step(Box<StepWire>),
    Tabs {
        #[serde(default, deserialize_with = "lenient_default")]
        before: Vec<Value>,
        #[serde(default, deserialize_with = "lenient_opt")]
        id: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        active: Option<TabActive>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tabs: Option<Vec<OrIgnore<TabWire>>>,
    },
    Board {
        #[serde(default, deserialize_with = "lenient_default")]
        columns: Vec<OrIgnore<BoardColumnWire>>,
    },
    Progress {
        #[serde(default, deserialize_with = "lenient_default")]
        value: u64,
        #[serde(default, deserialize_with = "lenient_opt")]
        label: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    Alert {
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
        #[serde(default, deserialize_with = "lenient_opt")]
        title: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        text: String,
    },
    Metric {
        #[serde(default, deserialize_with = "lenient_default")]
        label: String,
        #[serde(default, deserialize_with = "lenient_default")]
        value: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        delta: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        tone: Option<ToneWire>,
    },
    Details {
        #[serde(default, deserialize_with = "lenient_default")]
        rows: Vec<OrIgnore<DetailRowWire>>,
    },
    Disclosure {
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_default")]
        open: bool,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Chart {
        #[serde(default, deserialize_with = "lenient_opt")]
        title: Option<String>,
        #[serde(default, deserialize_with = "lenient_opt")]
        unit: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        series: Vec<OrIgnore<ChartPointWire>>,
    },
    Timeline {
        #[serde(default, deserialize_with = "lenient_default")]
        items: Vec<OrIgnore<TimelineItemWire>>,
    },
    Drawer {
        #[serde(default, deserialize_with = "lenient_default")]
        trigger: String,
        #[serde(default, deserialize_with = "lenient_default")]
        title: String,
        #[serde(default, deserialize_with = "lenient_opt")]
        kind: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        children: Vec<Value>,
    },
    Bars {
        #[serde(default, deserialize_with = "present_lenient_u64")]
        lit: Option<u64>,
        #[serde(default, deserialize_with = "lenient_opt")]
        total: Option<u64>,
        #[serde(default, deserialize_with = "lenient_opt")]
        look: Option<String>,
        #[serde(default, deserialize_with = "lenient_default")]
        bars: Vec<OrIgnore<BarWire>>,
    },
    Gap,
    Spacer,
}
