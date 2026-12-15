//! What names a plugin's view between a phone and the computer (ADR
//! 0046): the phone asks for a view by its [`ViewKey`], and the computer
//! builds it from its own state and sends it back. A point's context
//! crosses as an [`AtKey`], the names the computer rebuilds it from.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

/// Where a point's context is, by name: what the computer rebuilds it
/// from, out of the runs and repositories both sides have.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "at", rename_all = "snake_case")]
pub enum AtKey {
    #[n(0)]
    App,
    #[n(1)]
    Project {
        #[n(0)]
        project: crate::ProjectId,
    },
    #[n(2)]
    Run {
        #[n(0)]
        run: RunId,
    },
    /// A message, by its place among the run's items.
    #[n(3)]
    Message {
        #[n(0)]
        run: RunId,
        #[n(1)]
        index: usize,
    },
    /// A plugin's anchor in the transcript, by its key and place.
    #[n(4)]
    Anchor {
        #[n(0)]
        run: RunId,
        #[n(1)]
        key: String,
        #[n(2)]
        index: usize,
    },
    /// A rewrite a plugin named, by its key and place.
    #[n(5)]
    Rewrite {
        #[n(0)]
        run: RunId,
        #[n(1)]
        key: String,
        #[n(2)]
        index: usize,
    },
    /// A tool call's card.
    #[n(6)]
    Card {
        #[n(0)]
        run: RunId,
        #[n(1)]
        call: String,
    },
    /// Changes on a run's stack: a landing's. They are few, and the
    /// computer may no longer have them, so they cross whole.
    #[n(7)]
    Changes {
        #[n(0)]
        run: RunId,
        #[n(1)]
        changes: Vec<crate::vcs::ChangeInfo>,
    },
}

/// What a view is of.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "view", rename_all = "snake_case")]
pub enum View {
    /// What every plugin contributes at the point named `point`, at `at`.
    #[n(0)]
    Point {
        #[n(0)]
        point: String,
        #[n(1)]
        at: AtKey,
    },
    /// `plugin`'s page `page`, with its parameters.
    #[n(1)]
    Page {
        #[n(0)]
        plugin: String,
        #[n(1)]
        page: String,
        #[n(2)]
        params: BTreeMap<String, String>,
    },
    /// `plugin`'s settings pane, for a repository's copy or everywhere,
    /// and the entry it is of.
    #[n(2)]
    Settings {
        #[n(0)]
        plugin: String,
        #[n(1)]
        scope: Option<String>,
        #[n(2)]
        entry: Option<String>,
    },
    /// The popover of `plugin`'s command while it is written, with what
    /// follows its name, on the run open.
    #[n(3)]
    Popover {
        #[n(0)]
        plugin: String,
        #[n(1)]
        command: String,
        #[n(2)]
        args: String,
        #[n(3)]
        run: Option<RunId>,
    },
    /// The commands every plugin lists where the composer is.
    #[n(4)]
    Commands {
        #[n(0)]
        project: Option<String>,
    },
    /// The title of `plugin`'s page `page`, with its parameters.
    #[n(5)]
    Title {
        #[n(0)]
        plugin: String,
        #[n(1)]
        page: String,
        #[n(2)]
        params: BTreeMap<String, String>,
    },
}

impl View {
    /// The plugin whose view it is, for those of one plugin.
    pub fn plugin(&self) -> Option<&str> {
        match self {
            Self::Page { plugin, .. }
            | Self::Settings { plugin, .. }
            | Self::Popover { plugin, .. }
            | Self::Title { plugin, .. } => Some(plugin),
            Self::Point { .. } | Self::Commands { .. } => None,
        }
    }
}

/// How the window that draws a view is laid out: what a view may read
/// of it.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Default,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Layout {
    /// Whether the window has the phone's layout.
    #[n(0)]
    pub compact: bool,
    /// Its width, in steps of [`Layout::STEP`] pixels, so a view built
    /// for a width is not built again for each pixel.
    #[n(1)]
    pub width: u32,
}

impl Layout {
    /// The pixels of a width's step.
    pub const STEP: f32 = 40.;

    /// The layout of a window `width` pixels wide.
    pub fn of(compact: bool, width: f32) -> Self {
        Self {
            compact,
            width: (width.max(0.) / Self::STEP).round() as u32,
        }
    }

    /// The width a view reads: its step's pixels.
    pub fn width(&self) -> f32 {
        self.width as f32 * Self::STEP
    }
}

/// A view the phone asks for: what it is of, and the layout it is drawn
/// in.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ViewKey {
    #[n(0)]
    pub view: View,
    #[n(1)]
    pub layout: Layout,
}

/// Typed wire representation of any plugin contribution at a remote view point
/// (ADR 0046), avoiding untyped `serde_json::Value` round-trips over CBOR.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum WireOut {
    #[n(0)]
    Node(#[n(0)] Box<crate::tree::Node>),
    #[n(1)]
    NavEntry(#[n(0)] crate::NavEntry),
    #[n(2)]
    RepoKind(#[n(0)] crate::RepoKind),
    #[n(3)]
    Waiting(#[n(0)] crate::Waiting),
    #[n(4)]
    PluginStatus(#[n(0)] crate::PluginStatus),
    #[n(5)]
    PlanField(#[n(0)] crate::PlanField),
    #[n(6)]
    RowNote(#[n(0)] crate::RowNote),
    #[n(7)]
    Step(#[n(0)] Box<crate::step::Step>),
    #[n(8)]
    PaneView(#[n(0)] Box<crate::points::PaneView>),
    #[n(9)]
    ComposerHint(#[n(0)] crate::points::ComposerHint),
    #[n(10)]
    ComposerAnswer(#[n(0)] crate::points::ComposerAnswer),
    #[n(11)]
    InboxItem(#[n(0)] Box<crate::points::InboxItem>),
    #[n(12)]
    IssueBook(#[n(0)] Box<crate::points::IssueBook>),
    #[n(13)]
    Weight(#[n(0)] f32),
    #[n(14)]
    Text(#[n(0)] String),
}

/// One plugin's typed output in a view of a point.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Contributed {
    #[n(0)]
    pub plugin: String,
    #[n(1)]
    pub out: WireOut,
}

/// A point's output as it crosses: what the computer sends of it, and
/// what the phone reads back. Setup's steps stay on the computer.
pub trait Wired: Sized + 'static {
    fn to_wire(&self) -> Option<WireOut>;
    fn from_wire(value: WireOut) -> Option<Self>;
}

fn unbox<T>(value: Box<T>) -> T {
    *value
}

macro_rules! wired {
    (@impl $variant:ident => $out:ty, $to:path, $from:path) => {
        impl Wired for $out {
            fn to_wire(&self) -> Option<WireOut> {
                Some(WireOut::$variant($to(self.clone())))
            }

            fn from_wire(value: WireOut) -> Option<Self> {
                match value {
                    WireOut::$variant(out) => Some($from(out)),
                    _ => None,
                }
            }
        }
    };
    (boxed $($variant:ident => $out:ty),* $(,)?) => {$(
        wired!(@impl $variant => $out, Box::new, unbox);
    )*};
    ($($variant:ident => $out:ty),* $(,)?) => {$(
        wired!(@impl $variant => $out, std::convert::identity, std::convert::identity);
    )*};
}

wired!(boxed
    Node => crate::tree::Node,
    Step => crate::step::Step,
    PaneView => crate::points::PaneView,
    IssueBook => crate::points::IssueBook,
    InboxItem => crate::points::InboxItem,
);

wired!(
    NavEntry => crate::NavEntry,
    RepoKind => crate::RepoKind,
    Waiting => crate::Waiting,
    PluginStatus => crate::PluginStatus,
    PlanField => crate::PlanField,
    RowNote => crate::RowNote,
    ComposerHint => crate::points::ComposerHint,
    ComposerAnswer => crate::points::ComposerAnswer,
    Weight => f32,
    Text => String,
);

impl Wired for crate::points::SetupView {
    fn to_wire(&self) -> Option<WireOut> {
        None
    }

    fn from_wire(_: WireOut) -> Option<Self> {
        None
    }
}

/// A view, built: what the phone draws for its [`ViewKey`].
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "built", rename_all = "snake_case")]
pub enum Built {
    /// Each plugin's output at a point, in order.
    #[n(0)]
    Outs {
        #[n(0)]
        outs: Vec<Contributed>,
    },
    /// A page's tree, and whether the interface frames it.
    #[n(1)]
    Page {
        #[n(0)]
        tree: crate::tree::Node,
        #[n(1)]
        framed: bool,
    },
    /// A settings pane's or a popover's tree.
    #[n(2)]
    Tree {
        #[n(0)]
        tree: crate::tree::Node,
    },
    /// Each plugin's commands where the composer is, by plugin.
    #[n(3)]
    Commands {
        #[n(0)]
        commands: Vec<(String, crate::registry::CommandInfo)>,
    },
    /// A page's title.
    #[n(4)]
    Title {
        #[n(0)]
        title: String,
    },
    /// Nothing is there: no such plugin, page, run or call.
    #[n(5)]
    Nothing,
}

/// Explicit tagged envelope for `Down::ClientReply` frames (Host -> Phone),
/// eliminating speculative try-decoding and correlation-ID range partitioning
/// on the phone.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(
    tag = "reply",
    content = "payload",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ClientReplyBody {
    #[n(0)]
    Read(#[n(0)] Box<heiko_ui_client::remote::ClientReadReply>),
    #[n(1)]
    Status(#[n(0)] heiko_ui_client::remote::ClientStatusReply),
    #[n(2)]
    Consumed(#[n(0)] heiko_ui_client::remote::ClientConsumedReply),
    #[n(3)]
    ReleaseChunk(#[n(0)] Box<heiko_ui_client::release::chunks::ChunkReply>),
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn word(tc: &TestCase) -> String {
        tc.draw(gs::from_regex("[a-z0-9/._-]{0,8}").fullmatch(true))
    }

    fn run(tc: &TestCase) -> RunId {
        RunId(word(tc).into())
    }

    fn at(tc: &TestCase) -> AtKey {
        let index = tc.draw(gs::integers::<usize>().max_value(1_000));
        match tc.draw(gs::integers::<u8>().max_value(7)) {
            0 => AtKey::App,
            1 => AtKey::Project {
                project: crate::ProjectId(word(tc)),
            },
            2 => AtKey::Run { run: run(tc) },
            3 => AtKey::Message {
                run: run(tc),
                index,
            },
            4 => AtKey::Anchor {
                run: run(tc),
                key: word(tc),
                index,
            },
            5 => AtKey::Rewrite {
                run: run(tc),
                key: word(tc),
                index,
            },
            6 => AtKey::Card {
                run: run(tc),
                call: word(tc),
            },
            _ => AtKey::Changes {
                run: run(tc),
                changes: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| change(tc))
                    .collect(),
            },
        }
    }

    fn change(tc: &TestCase) -> crate::vcs::ChangeInfo {
        crate::vcs::ChangeInfo {
            change_id: word(tc),
            commit_id: word(tc),
            description: word(tc),
            empty: tc.draw(gs::booleans()),
            conflict: tc.draw(gs::booleans()),
            immutable: tc.draw(gs::booleans()),
            working_copy: tc.draw(gs::booleans()),
            divergent: tc.draw(gs::booleans()),
            bookmarks: (0..tc.draw(gs::integers::<usize>().max_value(2)))
                .map(|_| word(tc))
                .collect(),
        }
    }

    fn maybe(tc: &TestCase) -> Option<String> {
        tc.draw(gs::booleans()).then(|| word(tc))
    }

    fn view(tc: &TestCase) -> View {
        match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => View::Point {
                point: word(tc),
                at: at(tc),
            },
            1 => View::Page {
                plugin: word(tc),
                page: word(tc),
                params: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| (word(tc), word(tc)))
                    .collect(),
            },
            2 => View::Settings {
                plugin: word(tc),
                scope: maybe(tc),
                entry: maybe(tc),
            },
            3 => View::Popover {
                plugin: word(tc),
                command: word(tc),
                args: word(tc),
                run: tc.draw(gs::booleans()).then(|| run(tc)),
            },
            4 => View::Commands { project: maybe(tc) },
            _ => View::Title {
                plugin: word(tc),
                page: word(tc),
                params: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| (word(tc), word(tc)))
                    .collect(),
            },
        }
    }

    fn icon(tc: &TestCase) -> heiko_ui_data::assets::Icon {
        use heiko_ui_data::assets::Icon;
        let icons = [Icon::Memory, Icon::SubAgent, Icon::Plug];
        icons[tc.draw(gs::integers::<usize>().max_value(icons.len() - 1))]
    }

    fn built(tc: &TestCase) -> Built {
        match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => Built::Outs {
                outs: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| Contributed {
                        plugin: word(tc),
                        out: WireOut::Text(word(tc)),
                    })
                    .collect(),
            },
            1 => Built::Page {
                tree: node(tc),
                framed: tc.draw(gs::booleans()),
            },
            2 => Built::Tree { tree: node(tc) },
            3 => Built::Commands {
                commands: (0..tc.draw(gs::integers::<usize>().max_value(3)))
                    .map(|_| {
                        (
                            word(tc),
                            crate::registry::CommandInfo {
                                name: word(tc),
                                hint: word(tc),
                                args: word(tc),
                                icon: icon(tc),
                                popover: tc.draw(gs::booleans()),
                            },
                        )
                    })
                    .collect(),
            },
            4 => Built::Title { title: word(tc) },
            _ => Built::Nothing,
        }
    }

    /// Every key and built view reads back from JSON as it was written, so
    /// the phone and the computer name and decode the same view.
    #[hegel::test(test_cases = 300)]
    fn a_view_key_reads_back_what_it_wrote(tc: TestCase) {
        let key = ViewKey {
            view: view(&tc),
            layout: Layout {
                compact: tc.draw(gs::booleans()),
                width: tc.draw(gs::integers::<u32>().max_value(200)),
            },
        };
        let json = serde_json::to_value(&key).unwrap();
        assert_eq!(serde_json::from_value::<ViewKey>(json).unwrap(), key);

        let value = built(&tc);
        let built_json = serde_json::to_value(&value).unwrap();
        assert_eq!(serde_json::from_value::<Built>(built_json).unwrap(), value);
    }

    fn tone(tc: &TestCase) -> heiko_ui_data::theme::Tone {
        use heiko_ui_data::theme::Tone;
        let tones = [
            Tone::Quiet,
            Tone::Good,
            Tone::Warn,
            Tone::Danger,
            Tone::Info,
        ];
        tones[tc.draw(gs::integers::<usize>().max_value(tones.len() - 1))]
    }

    fn node(tc: &TestCase) -> crate::tree::Node {
        use crate::tree::{Kind, Node, StepState};
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 => Node::text(word(tc)),
            1 => Node::Mono { text: word(tc) },
            2 => Node::Button {
                label: word(tc),
                action: word(tc),
                args: serde_json::json!({ "n": tc.draw(gs::integers::<i32>()) }),
                kind: Kind::Plain,
                icon: maybe(tc),
                size: Default::default(),
                wide: tc.draw(gs::booleans()),
            },
            3 => Node::Step {
                tool: word(tc),
                kind: tc.draw(gs::booleans()).then(|| {
                    tc.draw_silent(gs::sampled_from(
                        heiko_ui_data::theme::ToolKind::ALL.to_vec(),
                    ))
                }),
                subject: word(tc),
                receipt: word(tc),
                state: tc.draw_silent(gs::sampled_from(vec![
                    StepState::Done,
                    StepState::Running,
                    StepState::Failed,
                    StepState::Waits,
                    StepState::Stopped,
                ])),
                icon: tc.draw(gs::booleans()).then(|| word(tc)),
            },
            _ => Node::stack([Node::text(word(tc)), Node::Rule]),
        }
    }

    /// What a view gives and what an action asks read back from JSON as
    /// they were written: every [`Wired`] output type (and that
    /// [`SetupView`] stays on the computer), and every [`Request`] variant.
    #[hegel::test(test_cases = 200)]
    fn outputs_and_requests_read_back_what_they_wrote(tc: TestCase) {
        use crate::{
            KindPlace,
            NavEntry,
            PlanField,
            PluginStatus,
            RepoKind,
            Request,
            RowNote,
            WaitGroup,
            WaitItem,
            Waiting,
            points::{
                ComposerAnswer,
                ComposerHint,
                InboxAction,
                InboxItem,
                InboxMark,
                InboxOpen,
                IssueBook,
                IssueColumn,
                IssueFilter,
                IssueHead,
                IssueMaker,
                IssueRef,
                IssueView,
                MoveAnswer,
                PaneView,
                ProposedMove,
                SetupView,
            },
            step::{Body, Receipt, Step},
            view::Link,
        };

        fn back<T>(value: &T) -> T
        where
            T: Serialize + serde::de::DeserializeOwned,
        {
            serde_json::from_value(serde_json::to_value(value).unwrap())
                .unwrap()
        }

        fn wired_back<T: Wired + PartialEq + std::fmt::Debug>(value: &T) {
            let wire = value.to_wire().expect("wired output serializes");
            assert_eq!(T::from_wire(wire).as_ref(), Some(value));
        }

        let ic = icon(&tc);
        let entry = NavEntry::new(word(&tc), ic, Link::page(word(&tc)))
            .detail(word(&tc));
        wired_back(&entry);

        let kind = RepoKind {
            kind: word(&tc),
            title: word(&tc),
            page: Link::page(word(&tc)),
            new: tc.draw(gs::booleans()).then(|| Link::page(word(&tc))),
            empty: word(&tc),
            place: if tc.draw(gs::booleans()) {
                KindPlace::Section
            } else {
                KindPlace::Plugins
            },
        };
        wired_back(&kind);

        let wait_item = |tc: &TestCase| WaitItem {
            id: word(tc),
            title: word(tc),
            body: word(tc),
        };
        let waiting = Waiting {
            groups: (0..tc.draw(gs::integers::<usize>().max_value(2)))
                .map(|_| WaitGroup {
                    name: word(&tc),
                    run: tc.draw(gs::booleans()).then(|| run(&tc)),
                    items: (0..tc.draw(gs::integers::<usize>().max_value(2)))
                        .map(|_| wait_item(&tc))
                        .collect(),
                    away: tc.draw(gs::booleans()).then(|| wait_item(&tc)),
                })
                .collect(),
        };
        wired_back(&waiting);

        let status = PluginStatus {
            name: word(&tc),
            state: word(&tc),
            tone: tone(&tc),
        };
        wired_back(&status);

        let field = PlanField {
            name: word(&tc),
            value: word(&tc),
            set_by: maybe(&tc),
        };
        wired_back(&field);

        let note = RowNote {
            line: maybe(&tc),
            phone_line: maybe(&tc),
            count: maybe(&tc),
            icon: ic,
            tone: tone(&tc),
            waits: tc.draw(gs::booleans()).then(|| crate::RowWaits {
                line: word(&tc),
                prompt: word(&tc),
                answer: tc.draw(gs::booleans()).then(|| {
                    crate::points::InboxAction {
                        label: word(&tc),
                        action: word(&tc),
                        args: serde_json::json!({ "n": 2 }),
                        primary: true,
                        said: word(&tc),
                    }
                }),
            }),
        };
        wired_back(&note);

        let receipt =
            |tc: &TestCase| match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => Receipt::count(tc.draw(gs::integers::<usize>()), word(tc)),
                1 => Receipt::Diff {
                    added: tc.draw(gs::integers::<u64>()),
                    removed: tc.draw(gs::integers::<u64>()),
                    new: tc.draw(gs::booleans()),
                },
                2 => Receipt::stamp(word(tc), crate::tree::Tone::Bad),
                _ => Receipt::measure(word(tc)),
            };
        let receipts = tc.draw(gs::integers::<usize>().max_value(3));
        let card = Step {
            subject: maybe(&tc),
            receipt: (0..receipts).map(|_| receipt(&tc)).collect(),
            failed: maybe(&tc),
            going: tc.draw(gs::booleans()),
            body: tc.draw(gs::booleans()).then(|| Body::Tree {
                node: Box::new(node(&tc)),
                folds: tc.draw(gs::booleans()),
                inset: tc.draw(gs::booleans()),
            }),
            action: tc.draw(gs::booleans()).then(|| node(&tc)),
            kind: tc.draw(gs::booleans()).then(|| {
                tc.draw_silent(gs::sampled_from(
                    heiko_ui_data::theme::ToolKind::ALL.to_vec(),
                ))
            }),
            waits: tc.draw(gs::booleans()),
            lineless: tc.draw(gs::booleans()),
        };
        wired_back(&card);

        let pane = PaneView {
            title: word(&tc),
            fresh: tc.draw(gs::integers::<u64>()),
            body: node(&tc),
        };
        wired_back(&pane);

        let hint = ComposerHint {
            placeholder: word(&tc),
            prompt: word(&tc),
        };
        wired_back(&hint);

        let answer = ComposerAnswer {
            placeholder: word(&tc),
            action: word(&tc),
            args: if tc.draw(gs::booleans()) {
                serde_json::json!({ "call": word(&tc) })
            } else {
                serde_json::Value::Null
            },
        };
        wired_back(&answer);

        let item = InboxItem {
            id: word(&tc),
            mark: if tc.draw(gs::booleans()) {
                InboxMark::Icon(heiko_ui_data::assets::Icon::Shield)
            } else {
                InboxMark::Status(crate::tree::State::Ask)
            },
            title: word(&tc),
            line: word(&tc),
            at: tc.draw(gs::booleans()).then(|| {
                tc.draw(gs::integers::<i64>().min_value(0).max_value(1 << 40))
            }),
            run: tc.draw(gs::booleans()).then(|| run(&tc)),
            issue: maybe(&tc),
            detail: node(&tc),
            prompt: word(&tc),
            actions: (0..tc.draw(gs::integers::<usize>().max_value(2)))
                .map(|n| InboxAction {
                    label: word(&tc),
                    action: word(&tc),
                    args: serde_json::json!({ "a": word(&tc) }),
                    primary: n == 0,
                    said: word(&tc),
                })
                .collect(),
            open: tc.draw(gs::booleans()).then(|| InboxOpen {
                label: word(&tc),
                link: Link::page(word(&tc)),
            }),
        };
        wired_back(&item);

        let reference = |tc: &TestCase| IssueRef {
            id: word(tc),
            title: word(tc),
        };
        let answer = |tc: &TestCase| MoveAnswer {
            label: word(tc),
            action: word(tc),
            args: serde_json::json!({ "id": word(tc) }),
        };
        let some =
            |tc: &TestCase| tc.draw(gs::integers::<usize>().max_value(2));
        let book = IssueBook {
            columns: (0..some(&tc))
                .map(|_| IssueColumn {
                    id: word(&tc),
                    title: word(&tc),
                })
                .collect(),
            issues: (0..some(&tc))
                .map(|_| IssueHead {
                    id: word(&tc),
                    title: word(&tc),
                    description: word(&tc),
                    column: word(&tc),
                    priority: word(&tc),
                    maker: if tc.draw(gs::booleans()) {
                        IssueMaker::Person
                    } else {
                        IssueMaker::Agent
                    },
                    made_in: tc.draw(gs::booleans()).then(|| run(&tc)),
                    created: tc
                        .draw(gs::booleans())
                        .then(|| tc.draw(gs::integers::<i64>())),
                    runs: (0..some(&tc)).map(|_| run(&tc)).collect(),
                    waits_on: (0..some(&tc)).map(|_| reference(&tc)).collect(),
                    blocks: (0..some(&tc)).map(|_| reference(&tc)).collect(),
                    tags: (0..some(&tc)).map(|_| word(&tc)).collect(),
                    shown_by: maybe(&tc),
                    prs: (0..some(&tc))
                        .map(|_| crate::points::IssuePr {
                            repo: word(&tc),
                            number: tc.draw(gs::integers::<u64>().min_value(1)),
                            url: word(&tc),
                            state: word(&tc),
                            checks: word(&tc),
                            review: word(&tc),
                        })
                        .collect(),
                    github_issues: (0..some(&tc))
                        .map(|_| crate::points::GithubIssueLink {
                            repo: word(&tc),
                            number: tc.draw(gs::integers::<u64>().min_value(1)),
                            title: word(&tc),
                            url: word(&tc),
                        })
                        .collect(),
                    triage: (0..some(&tc)).map(|_| answer(&tc)).collect(),
                })
                .collect(),
            moves: (0..some(&tc))
                .map(|_| ProposedMove {
                    id: word(&tc),
                    issue: word(&tc),
                    run: tc.draw(gs::booleans()).then(|| run(&tc)),
                    to: word(&tc),
                    title: word(&tc),
                    line: word(&tc),
                    confirm: answer(&tc),
                    refuse: answer(&tc),
                })
                .collect(),
            filters: (0..some(&tc))
                .map(|_| IssueFilter {
                    id: word(&tc),
                    label: word(&tc),
                })
                .collect(),
            views: (0..some(&tc))
                .map(|_| IssueView {
                    label: word(&tc),
                    link: Link::page(word(&tc)).param("project", word(&tc)),
                })
                .collect(),
            save: maybe(&tc),
            link_github: maybe(&tc),
            edit: maybe(&tc),
        };
        wired_back(&book);
        assert_eq!(back(&book), book);
        // The board reads the book: an issue by its id, a column's in
        // order, an issue's waiting moves.
        for issue in &book.issues {
            assert_eq!(
                book.issue(&issue.id).map(|found| &found.id),
                Some(&issue.id)
            );
            assert!(book.in_column(&issue.column).any(|found| found == issue));
        }
        for column in &book.columns {
            assert!(book.in_column(&column.id).all(|i| i.column == column.id));
        }
        for proposed in &book.moves {
            assert!(book.moves_of(&proposed.issue).any(|m| m == proposed));
        }

        wired_back(&node(&tc));
        wired_back(&word(&tc));
        let number = tc.draw(gs::integers::<i16>()) as f32 / 4.0;
        wired_back(&number);
        assert!(SetupView::from_wire(WireOut::Text(String::new())).is_none());

        let request = match tc.draw(gs::integers::<u8>().max_value(22)) {
            0 => Request::Act(serde_json::json!([word(&tc)])),
            1 => Request::Navigate(
                Link::page(word(&tc)).param("project", word(&tc)),
            ),
            2 => Request::Alert {
                title: word(&tc),
                message: word(&tc),
            },
            3 => Request::Settings {
                project: maybe(&tc),
                value: tc
                    .draw(gs::booleans())
                    .then(|| serde_json::json!({ "v": word(&tc) })),
            },
            4 => Request::Record {
                run: run(&tc),
                body: serde_json::json!({ "r": word(&tc) }),
            },
            5 => Request::Steer {
                run: run(&tc),
                text: word(&tc),
            },
            6 => Request::Send {
                run: tc.draw(gs::booleans()).then(|| run(&tc)),
                text: word(&tc),
            },
            7 => Request::Start {
                project: word(&tc),
                repo: maybe(&tc),
                text: word(&tc),
            },
            8 => Request::Composer(word(&tc)),
            9 => Request::RunDetails,
            10 => Request::OpenPane,
            11 => Request::Submit,
            12 => Request::Refresh,
            13 => Request::OpenRun(run(&tc)),
            14 => Request::OpenUrl(word(&tc)),
            15 => Request::Reveal(word(&tc).into()),
            16 => Request::Open(word(&tc).into()),
            17 => Request::Copy(word(&tc)),
            18 => Request::Cancel(run(&tc)),
            19 => Request::Note(word(&tc)),
            20 => Request::SetupDone,
            21 => Request::Ui {
                key: word(&tc),
                value: tc
                    .draw(gs::booleans())
                    .then(|| serde_json::json!(word(&tc))),
            },
            _ => Request::Fetch {
                key: word(&tc),
                action: serde_json::json!({ "k": word(&tc) }),
            },
        };
        assert_eq!(back(&request), request);
    }

    /// A layout keeps the width's step, and widths in one step make one
    /// layout.
    #[hegel::test(test_cases = 200)]
    fn widths_in_a_step_make_one_layout(tc: TestCase) {
        let width = tc.draw(gs::floats::<f32>().min_value(0.).max_value(4000.));
        let layout = Layout::of(true, width);
        assert!((layout.width() - width).abs() <= Layout::STEP / 2. + 0.01);
        assert_eq!(Layout::of(true, layout.width()), layout);
    }
}
