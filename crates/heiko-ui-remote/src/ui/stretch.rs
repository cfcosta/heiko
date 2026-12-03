//! Stretches of calls (ADR 0060, ADR 0074): the calls between two
//! things that are not calls. A long one folds to its first calls.

use heiko_ui_kit::theme::ToolKind;

use crate::view::{Item, ToolCard, ToolState};

/// Whether `item` keeps a stretch going: a call, or what sits between
/// two of a model's calls (a turn's end, its reasoning, a rewrite of
/// its context).
fn within(item: &Item) -> bool {
    matches!(
        item,
        Item::Tool(_)
            | Item::TurnEnd { .. }
            | Item::Thinking { .. }
            | Item::Rewrite { .. }
    )
}

/// A stretch: the items from its first call to its last, as indexes
/// into a run's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stretch {
    /// Its first call's index.
    pub first: usize,
    /// Its last call's index.
    pub last: usize,
}

impl Stretch {
    /// The stretch the item at `index` is in, if it is in one: a call,
    /// or what sits between two calls of one stretch.
    pub fn around(items: &[Item], index: usize) -> Option<Self> {
        if !within(items.get(index)?) {
            return None;
        }
        let is_call = |at: usize| matches!(items.get(at), Some(Item::Tool(_)));
        let mut first = None;
        let mut at = index;
        loop {
            if is_call(at) {
                first = Some(at);
            }
            match at.checked_sub(1) {
                Some(before) if within(&items[before]) => at = before,
                _ => break,
            }
        }
        let mut last = None;
        let mut at = index;
        while at < items.len() && within(&items[at]) {
            if is_call(at) {
                last = Some(at);
            }
            at += 1;
        }
        let (first, last) = (first?, last?);
        (first <= index && index <= last).then_some(Self { first, last })
    }

    /// Its calls, with their indexes.
    pub fn calls<'a>(
        self,
        items: &'a [Item],
    ) -> impl Iterator<Item = (usize, &'a ToolCard)> + 'a {
        items[self.first..=self.last].iter().enumerate().filter_map(
            move |(n, item)| match item {
                Item::Tool(card) => Some((self.first + n, &**card)),
                _ => None,
            },
        )
    }

    /// Whether it starts folded: something that is not a call came
    /// after it, and none of its calls is still going. A run that ended
    /// on its calls, stopped among them, leaves them open.
    pub fn folds_by_default(&self, items: &[Item]) -> bool {
        let followed = items[self.last + 1..]
            .iter()
            .any(|item| !within(item) && !matches!(item, Item::Stop { .. }));
        followed
            && self
                .calls(items)
                .all(|(_, card)| !matches!(card.state, ToolState::Running))
    }
}

/// How many calls a folded stretch shows before the row that stands
/// for the rest (ADR 0074).
pub const SHOWN: usize = 3;

/// Whether the call of `card` shows in a folded stretch whatever its
/// place: it failed, was refused or flagged, or is still going, which a
/// call that waits on the person is.
pub fn loud(card: &ToolCard) -> bool {
    failed(card)
        || matches!(card.state, ToolState::Running | ToolState::Flagged { .. })
}

impl Stretch {
    /// How many of its calls a fold hides: those after its first
    /// [`SHOWN`] that are not [`loud`]. None when it has too few calls
    /// to fold, or a fold would hide none.
    pub fn hidden(&self, items: &[Item]) -> Option<usize> {
        let calls = self.calls(items).count();
        let hidden = self
            .calls(items)
            .skip(SHOWN)
            .filter(|(_, card)| !loud(card))
            .count();
        (calls > SHOWN + 1 && hidden > 0).then_some(hidden)
    }

    /// Whether a fold of it hides the item at `index`: it comes after
    /// the last call shown, and is not a loud call.
    pub fn hides(&self, items: &[Item], index: usize) -> bool {
        let shown = self.calls(items).nth(SHOWN - 1);
        shown.is_some_and(|(last_shown, _)| index > last_shown)
            && index <= self.last
            && !matches!(items.get(index), Some(Item::Tool(card)) if loud(card))
    }
}

/// One thing the feed draws of a run's items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The item at this index.
    Item(usize),
    /// The row that ends a long stretch: how many calls its fold hides,
    /// and whether it is folded now.
    More {
        stretch: Stretch,
        hidden: usize,
        folded: bool,
    },
}

/// What the feed draws of the item at `index` (ADR 0074): the item,
/// unless its stretch is folded over it, and after a long stretch's
/// last call the row that opens or folds it. `folded` says whether a
/// stretch is folded, given whether it folds by default.
pub fn shown_at(
    items: &[Item],
    index: usize,
    folded: &impl Fn(Stretch, bool) -> bool,
) -> Vec<Shown> {
    let Some(stretch) = Stretch::around(items, index) else {
        return vec![Shown::Item(index)];
    };
    let Some(hidden) = stretch.hidden(items) else {
        return vec![Shown::Item(index)];
    };
    let default = stretch.folds_by_default(items);
    let is_folded = folded(stretch, default);
    let mut shown = Vec::new();
    if !(is_folded && stretch.hides(items, index)) {
        shown.push(Shown::Item(index));
    }
    if stretch.last == index && (is_folded || default) {
        shown.push(Shown::More {
            stretch,
            hidden,
            folded: is_folded,
        });
    }
    shown
}

/// Everything the feed draws of `items`, in order.
pub fn shown(
    items: &[Item],
    folded: impl Fn(Stretch, bool) -> bool,
) -> Vec<Shown> {
    (0..items.len())
        .flat_map(|index| shown_at(items, index, &folded))
        .collect()
}

/// What the tool of `card` does: as its result says (a Luau plugin's
/// tool), or as heiko knows its own.
pub fn kind(card: &ToolCard) -> Option<ToolKind> {
    card.data
        .result
        .as_ref()
        .and_then(|result| result.details.as_ref())
        .and_then(|details| details.get("kind"))
        .and_then(|kind| kind.as_str())
        .and_then(ToolKind::named)
        .or_else(|| ToolKind::of(&card.tool))
}

/// Whether the call of `card` failed or was refused.
pub fn failed(card: &ToolCard) -> bool {
    matches!(card.state, ToolState::Failed(_) | ToolState::Blocked { .. })
        || card.data.result.as_ref().is_some_and(|result| result.error)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heiko_ui_plugin::{CallData, CallResult};
    use serde_json::json;

    use super::*;

    fn call(tool: &str, state: ToolState) -> Item {
        Item::Tool(Box::new(ToolCard {
            call_id: format!("c-{tool}"),
            tool: tool.into(),
            summary: String::new(),
            state,
            data: Arc::new(CallData::default()),
            from_plugin: None,
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }))
    }

    fn done(tool: &str) -> Item {
        call(tool, ToolState::Done { summary: None })
    }

    /// The person's message, then a stretch of calls over two turns with
    /// reasoning between, then the model's words and one more call.
    fn turn() -> Vec<Item> {
        vec![
            Item::User("go".into()),
            done("read"),
            Item::TurnEnd { turn: 1 },
            Item::Thinking {
                text: "hm".into(),
                secs: Some(1),
            },
            done("grep"),
            done("edit"),
            Item::Text("Now the tests.".into()),
            call("exec_command", ToolState::Running),
        ]
    }

    #[test]
    fn a_stretch_runs_from_its_first_call_to_its_last() {
        let items = turn();
        let first = Stretch { first: 1, last: 5 };
        for index in 1..=5 {
            assert_eq!(Stretch::around(&items, index), Some(first), "{index}");
        }
        assert_eq!(Stretch::around(&items, 0), None);
        assert_eq!(Stretch::around(&items, 6), None);
        let lone = Stretch::around(&items, 7).unwrap();
        assert_eq!(lone, Stretch { first: 7, last: 7 });
    }

    /// A turn's end with no call after it is not in a stretch.
    #[test]
    fn what_trails_the_last_call_is_not_in_the_stretch() {
        let items = vec![done("read"), Item::TurnEnd { turn: 1 }];
        assert_eq!(Stretch::around(&items, 1), None);
        assert_eq!(
            Stretch::around(&items, 0),
            Some(Stretch { first: 0, last: 0 })
        );
    }

    /// A finished stretch the model spoke after folds; the stretch at
    /// the run's end, or one with a call still going, stays open.
    #[test]
    fn a_stretch_folds_once_something_follows_it_and_its_calls_end() {
        let items = turn();
        assert!(Stretch { first: 1, last: 5 }.folds_by_default(&items));
        assert!(!Stretch { first: 7, last: 7 }.folds_by_default(&items));
        let mut going = turn();
        going[4] = call("grep", ToolState::Running);
        assert!(!Stretch { first: 1, last: 5 }.folds_by_default(&going));
    }

    /// A Luau tool's result says its kind; heiko's own tools have theirs
    /// by name.
    #[test]
    fn a_calls_kind_is_its_results_or_its_names() {
        let Item::Tool(mut card) = done("issue_create") else {
            unreachable!()
        };
        assert_eq!(kind(&card), None);
        card.data = Arc::new(CallData {
            result: Some(CallResult {
                text: String::new(),
                details: Some(json!({ "kind": "change" })),
                error: false,
            }),
            ..CallData::default()
        });
        assert_eq!(kind(&card), Some(ToolKind::Change));
        card.tool = "mcp__linear__create_issue".into();
        card.data = Arc::new(CallData::default());
        assert_eq!(kind(&card), Some(ToolKind::Reach));
    }
}
