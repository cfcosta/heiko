//! A tool call as a step on the spine (ADR 0060, ADR 0064): what only
//! the tool's plugin knows of it, the subject, the receipt and the body,
//! as data. The host draws the verb, the square, the number, folding and
//! `+ N more`.

use serde::{Deserialize, Serialize};

use crate::{
    CallResult,
    tree::{KeyValue, Node, Tone},
};

/// How a tool's own plugin describes a call.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(default)]
pub struct Step {
    /// The one argument the call is about: a path, a pattern, a command,
    /// `server · tool`, a title. Never JSON.
    #[n(0)]
    pub subject: Option<String>,
    /// What came back, its parts joined with ` · `.
    #[n(1)]
    pub receipt: Vec<Receipt>,
    /// Under the line, once the person opens it (or always, for a tree
    /// that does not fold).
    #[n(2)]
    pub body: Option<Body>,
    /// The call failed, as its result tells, though the tool returned.
    #[n(3)]
    pub failed: Option<String>,
    /// The call returned, and the work it started goes on: a command it
    /// left running, whose end comes later ([`crate::LaterEnd`]). Its
    /// row has the working mark until then.
    #[n(4)]
    pub going: bool,
    /// The call waits on the person: it leaves the spine, under an
    /// orange rule, and shows while its stretch is folded.
    #[n(5)]
    pub waits: bool,
    /// One button at the line's end: todo's undo.
    #[n(6)]
    pub action: Option<Node>,
    /// What the tool does, when its plugin says it here: its verb's
    /// color.
    #[n(7)]
    pub kind: Option<heiko_ui_data::theme::ToolKind>,
    /// The call has no line: only its body shows, a note in its place,
    /// or nothing.
    #[n(8)]
    pub lineless: bool,
}

/// One part of a receipt.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "part", rename_all = "lowercase")]
pub enum Receipt {
    /// `29 lines`, `5 matches`: the noun is written in the singular.
    #[n(0)]
    Count {
        #[n(0)]
        n: u64,
        #[n(1)]
        noun: String,
    },
    /// `+3 −1`, or `new · +12`, with its diffstat.
    #[n(1)]
    Diff {
        #[n(0)]
        added: u64,
        #[n(1)]
        removed: u64,
        #[n(2)]
        #[serde(default)]
        new: bool,
    },
    /// `exit 100`, `worked`, `relates`, in its tone.
    #[n(2)]
    Stamp {
        #[n(0)]
        text: String,
        #[n(1)]
        #[serde(default)]
        tone: Tone,
    },
    /// What is not a count: `4.0 KB of 18 KB`, `12 of 29 lines`.
    #[n(3)]
    Measure {
        #[n(0)]
        text: String,
    },
}

impl Receipt {
    pub fn count(n: usize, noun: impl Into<String>) -> Self {
        Self::Count {
            n: n as u64,
            noun: noun.into(),
        }
    }

    pub fn stamp(text: impl Into<String>, tone: Tone) -> Self {
        Self::Stamp {
            text: text.into(),
            tone,
        }
    }

    pub fn measure(text: impl Into<String>) -> Self {
        Self::Measure { text: text.into() }
    }

    /// As the line writes it; a diffstat's squares aside.
    pub fn text(&self) -> String {
        match self {
            Self::Count { n, noun } => counted(*n as usize, noun),
            Self::Diff {
                added, new: true, ..
            } => format!("new · +{added}"),
            Self::Diff { added, removed, .. } => format!("+{added} −{removed}"),
            Self::Stamp { text, .. } | Self::Measure { text } => text.clone(),
        }
    }
}

pub use heiko_ui_data::format::{counted, plural};

/// A step's body: one of the forms, which the host draws, folds and
/// cuts short, or a tree the plugin draws itself.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "form", rename_all = "lowercase")]
pub enum Body {
    /// Code, its lines numbered from `first_line`, highlighted as `lang`.
    #[n(0)]
    Code {
        #[n(0)]
        #[serde(default)]
        lang: Option<String>,
        #[n(1)]
        text: String,
        #[n(2)]
        #[serde(default)]
        first_line: Option<u32>,
    },
    /// Lines a search found, each under its path, numbered.
    #[n(1)]
    Matches {
        #[n(0)]
        lines: Vec<Match>,
    },
    /// A unified diff: its added and removed lines.
    #[n(2)]
    Diff {
        #[n(0)]
        text: String,
        #[n(1)]
        #[serde(default)]
        path: Option<String>,
    },
    /// Names in columns, each in its tone; `noun` is what one is.
    #[n(3)]
    Names {
        #[n(0)]
        names: Vec<Name>,
        #[n(1)]
        #[serde(default = "Body::name_noun")]
        noun: String,
    },
    /// A program's lines, as the model got them (`.ol`). `bad` are the
    /// indexes of those that say a failure (`.ol.bad`), when the plugin
    /// knows them; else a failed call's lines all do. `quiet` are those
    /// that are not the program's own: how many lines were left out
    /// (`.ol.dim`). `foot` says how it ended (`exit 100`, `4.4 s`), and
    /// `copy` puts a button there that copies the lines.
    #[n(4)]
    Output {
        #[n(0)]
        lines: Vec<String>,
        #[n(1)]
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bad: Option<Vec<usize>>,
        #[n(2)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        quiet: Vec<usize>,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        foot: Vec<String>,
        #[n(4)]
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        copy: bool,
    },
    /// Keys and their values.
    #[n(5)]
    Record {
        #[n(0)]
        pairs: Vec<KeyValue>,
    },
    /// The calls the call made (a script's), each drawn as the feed
    /// draws a call of its tool, by that tool's plugin (ADR 0075). Under
    /// them `after`, each drawn as a body is: the script, what it
    /// printed. At the card's foot, the `foot` facts at the left in the
    /// numbers face and the plugin's `actions` at the right. Whether it
    /// is `open` is its plugin's UI state, under `key` (ADR 0045): the
    /// row opens and closes it there, so a phone shows the same.
    #[n(6)]
    Calls {
        #[n(0)]
        calls: Vec<Call>,
        #[n(1)]
        #[serde(default)]
        open: bool,
        #[n(2)]
        #[serde(default)]
        key: String,
        #[n(3)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        after: Vec<Body>,
        #[n(4)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        foot: Vec<String>,
        #[n(5)]
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<Node>,
    },
    /// A body the person works in, drawn by the plugin: it folds only
    /// when it says so; an `inset` one sits under the line and says
    /// itself what was cut.
    #[n(7)]
    Tree {
        #[n(0)]
        node: Box<Node>,
        #[n(1)]
        #[serde(default)]
        folds: bool,
        #[n(2)]
        #[serde(default)]
        inset: bool,
    },
}

/// A call a call made, as the feed draws a call: its tool's plugin
/// describes it from its arguments and result.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Call {
    /// `<parent>/<n>`: what the interface keeps of it, open or not,
    /// goes by it.
    #[n(0)]
    pub id: String,
    #[n(1)]
    pub tool: String,
    #[cbor(n(2), with = "heiko_ai::cbor_json")]
    #[serde(default)]
    pub args: serde_json::Value,
    /// What its line says when its tool's plugin says nothing: the
    /// argument worth reading, or the arguments as far as they read.
    #[n(3)]
    #[serde(default)]
    pub subject: String,
    #[n(4)]
    #[serde(default)]
    pub went: Went,
    /// What it returned, once it ended.
    #[n(5)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<CallResult>,
    /// What came of work it left going, after it returned.
    #[n(6)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<crate::Later>,
}

/// How a call a call made went.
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
#[serde(tag = "went", rename_all = "lowercase")]
pub enum Went {
    #[n(0)]
    Running,
    #[default]
    #[n(1)]
    Done,
    #[n(2)]
    Failed {
        #[n(0)]
        error: String,
    },
    /// Its caller ended first.
    #[n(3)]
    Stopped,
    /// A plugin refused it.
    #[n(4)]
    Refused {
        #[n(0)]
        by: String,
        #[n(1)]
        reason: String,
    },
    /// A plugin wants a person to look at it.
    #[n(5)]
    Flagged {
        #[n(0)]
        by: String,
    },
}

impl Went {
    /// It failed, stopped or was refused.
    pub fn bad(&self) -> bool {
        matches!(
            self,
            Self::Failed { .. } | Self::Stopped | Self::Refused { .. }
        )
    }
}

/// One line a search found.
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
pub struct Match {
    #[n(0)]
    pub path: String,
    #[n(1)]
    pub number: usize,
    #[n(2)]
    pub text: String,
    /// It matched; else it is context around a match, drawn quiet.
    #[n(3)]
    #[serde(default)]
    pub matched: bool,
    /// Where in `text` it matched: the first and last byte, from 1.
    #[n(4)]
    #[serde(default)]
    pub spans: Vec<(u32, u32)>,
}

/// One name of a [`Body::Names`].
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
pub struct Name {
    #[n(0)]
    pub text: String,
    #[n(1)]
    #[serde(default)]
    pub tone: Option<Tone>,
}

impl Name {
    pub fn plain(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: None,
        }
    }
}

/// How much of a form shows before the person asks for all of it.
pub mod peek {
    pub const CODE: usize = 4;
    pub const MATCHES: usize = 8;
    pub const DIFF: usize = 12;
    pub const NAMES: usize = 9;
    /// A program's last lines.
    pub const OUTPUT: usize = 6;
}

/// What a form left out until the person asks for all of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rest {
    pub n: usize,
    pub noun: String,
}

impl Rest {
    /// `+ 12 more lines`.
    pub fn label(&self) -> String {
        format!("+ {}", counted(self.n, &format!("more {}", self.noun)))
    }
}

/// A form's items, down to its `peek` unless `whole`: how many show,
/// and what is left.
pub fn cut(
    len: usize,
    peek: usize,
    whole: bool,
    noun: &str,
) -> (usize, Option<Rest>) {
    let rest = len.saturating_sub(peek);
    if whole || rest == 0 {
        (len, None)
    } else {
        (
            len - rest,
            Some(Rest {
                n: rest,
                noun: noun.to_owned(),
            }),
        )
    }
}

impl Body {
    fn name_noun() -> String {
        "name".into()
    }

    /// A program's lines and nothing more said of them.
    pub fn output(lines: Vec<String>) -> Self {
        Self::Output {
            lines,
            bad: None,
            quiet: Vec::new(),
            foot: Vec::new(),
            copy: false,
        }
    }

    /// Whether it starts closed, its line opening it.
    pub fn folds(&self) -> bool {
        match self {
            Self::Tree { folds, .. } => *folds,
            _ => true,
        }
    }

    /// Whether it sits under the line and says itself what was cut.
    pub fn inset(&self) -> bool {
        matches!(self, Self::Tree { inset: true, .. })
    }
}

/// Space between two columns of names.
const GUTTER: usize = 3;

/// Names down `count` columns.
pub fn columns(names: &[Name], count: usize) -> Node {
    let column = |at: usize| {
        let cells = || names.iter().skip(at).step_by(count);
        // Every column but the last is padded, so the next starts clear
        // of its longest name.
        let width = cells()
            .map(|name| name.text.chars().count())
            .max()
            .filter(|_| at + 1 < count)
            .map_or(0, |widest| widest + GUTTER);
        Node::stack(cells().map(|name| {
            let text = format!("{:<width$}", name.text);
            match name.tone {
                Some(tone) => Node::toned(text, tone, true),
                None => Node::mono(text),
            }
        }))
    };
    Node::stack([Node::row((0..count.min(names.len())).map(column))])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last word takes the plural, by the regular rules.
    #[test]
    fn a_count_writes_its_noun_in_the_plural() {
        assert_eq!(counted(1, "line"), "1 line");
        assert_eq!(counted(0, "line"), "0 lines");
        assert_eq!(counted(1204, "line"), "1,204 lines");
        assert_eq!(counted(2, "match"), "2 matches");
        assert_eq!(counted(4, "entry"), "4 entries");
        assert_eq!(counted(2, "key"), "2 keys");
        assert_eq!(counted(3, "new line"), "3 new lines");
        assert_eq!(counted(2, "more line"), "2 more lines");
    }

    /// A diff receipt says a new file as new.
    #[test]
    fn a_diff_receipt_says_what_changed() {
        let diff = |added, removed, new| Receipt::Diff {
            added,
            removed,
            new,
        };
        assert_eq!(diff(3, 1, false).text(), "+3 −1");
        assert_eq!(diff(12, 0, true).text(), "new · +12");
    }

    /// A form longer than its peek shows its peek and says the rest, and
    /// all of it once whole.
    #[test]
    fn a_form_shows_its_peek_until_whole() {
        let (shown, rest) = cut(10, peek::CODE, false, "line");
        assert_eq!(shown, peek::CODE);
        assert_eq!(
            rest,
            Some(Rest {
                n: 6,
                noun: "line".into()
            })
        );
        assert_eq!(rest.unwrap().label(), "+ 6 more lines");
        assert_eq!(cut(10, peek::CODE, true, "line"), (10, None));
        assert_eq!(
            cut(peek::CODE, peek::CODE, false, "line"),
            (peek::CODE, None)
        );
    }

    /// The texts of each column of drawn names, and what follows them.
    fn column_texts(body: &Node) -> Vec<Vec<String>> {
        use heiko_ui_client::plan::Node as PlanNode;
        let Some((PlanNode::Stack { children, .. }, _, _)) = body.plan_parts()
        else {
            panic!("a stack: {body:?}");
        };
        let PlanNode::Row {
            children: columns, ..
        } = &children[0]
        else {
            panic!("a row of columns: {:?}", children[0]);
        };
        columns
            .iter()
            .map(|column| match column {
                PlanNode::Stack { children, .. } => children
                    .iter()
                    .map(|cell| match cell {
                        PlanNode::Text { text, .. } => text.clone(),
                        PlanNode::Styled { content, .. } => {
                            if let PlanNode::Text { text, .. } =
                                content.as_ref()
                            {
                                text.clone()
                            } else {
                                panic!("a styled name: {content:?}")
                            }
                        }
                        other => panic!("a name: {other:?}"),
                    })
                    .collect(),
                other => panic!("a column: {other:?}"),
            })
            .collect()
    }

    /// Names read across three columns, two on a phone; a column's names
    /// are as wide as each other, so the next column lines up, and the
    /// last is not padded. Past the peek, the rest is counted.
    #[test]
    fn names_read_across_plain_columns() {
        let names = |n: usize| -> Vec<Name> {
            std::iter::once(Name::plain("src/"))
                .chain((0..n).map(|n| Name::plain(format!("file-{n}.rs"))))
                .collect()
        };
        let list = names(4);
        let wide = column_texts(&columns(&list, 3));
        assert_eq!(wide.len(), 3);
        assert_eq!(wide[0].len(), 2);
        assert_eq!(wide[0][0].trim_end(), "src/");
        assert_eq!(wide[0][1].trim_end(), "file-2.rs");
        assert_eq!(wide[1], ["file-0.rs   ", "file-3.rs   "]);
        assert_eq!(wide[0][0].len(), wide[0][1].len());
        assert_eq!(wide[2], ["file-1.rs"]);
        assert_eq!(column_texts(&columns(&list, 2)).len(), 2);
        let long = names(peek::NAMES + 2);
        let (shown, rest) = cut(long.len(), peek::NAMES, false, "entry");
        let drawn = column_texts(&columns(&long[..shown], 3));
        assert_eq!(drawn.iter().map(Vec::len).sum::<usize>(), peek::NAMES);
        assert_eq!(rest.unwrap().label(), "+ 3 more entries");
    }

    /// A step goes over the wire and comes back the same.
    #[test]
    fn a_step_reads_back() {
        let step = Step {
            subject: Some("src/a.rs".into()),
            receipt: vec![
                Receipt::count(2, "match"),
                Receipt::Diff {
                    added: 1,
                    removed: 2,
                    new: false,
                },
                Receipt::stamp("exit 1", Tone::Bad),
                Receipt::measure("4.0 KB of 18 KB"),
            ],
            body: Some(Body::Names {
                names: vec![
                    Name::plain("a"),
                    Name {
                        text: "b/".into(),
                        tone: Some(Tone::Info),
                    },
                ],
                noun: "entry".into(),
            }),
            failed: None,
            going: true,
            waits: true,
            action: None,
            kind: Some(heiko_ui_data::theme::ToolKind::Search),
            lineless: false,
        };
        let json = serde_json::to_value(&step).unwrap();
        assert_eq!(serde_json::from_value::<Step>(json).unwrap(), step);
    }
}
