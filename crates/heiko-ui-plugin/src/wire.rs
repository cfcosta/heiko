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

macro_rules! wired {
    (boxed $($variant:ident => $out:ty),* $(,)?) => {$(
        impl Wired for $out {
            fn to_wire(&self) -> Option<WireOut> {
                Some(WireOut::$variant(Box::new(self.clone())))
            }

            fn from_wire(value: WireOut) -> Option<Self> {
                match value {
                    WireOut::$variant(out) => Some(*out),
                    _ => None,
                }
            }
        }
    )*};
    ($($variant:ident => $out:ty),* $(,)?) => {$(
        impl Wired for $out {
            fn to_wire(&self) -> Option<WireOut> {
                Some(WireOut::$variant(self.clone()))
            }

            fn from_wire(value: WireOut) -> Option<Self> {
                match value {
                    WireOut::$variant(out) => Some(out),
                    _ => None,
                }
            }
        }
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

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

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
