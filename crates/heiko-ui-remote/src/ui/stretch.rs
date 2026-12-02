//! Stretches of calls (ADR 0060, ADR 0073): the calls between two
//! things that are not calls, or from one heading of the plan to the
//! next, drawn as a list under one head line that folds them.

use heiko_ui_kit::theme::ToolKind;

use crate::view::{Item, ToolCard, ToolState};

/// Whether `item` keeps a stretch going: a call, or what sits between
/// two of a model's calls (a turn's end, its reasoning).
fn within(item: &Item) -> bool {
    matches!(
        item,
        Item::Tool(_) | Item::TurnEnd { .. } | Item::Thinking { .. }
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
    /// or what sits between two calls of one stretch. A call that
    /// `starts` a step of the plan is its stretch's first.
    pub fn around(
        items: &[Item],
        index: usize,
        starts: &dyn Fn(usize) -> bool,
    ) -> Option<Self> {
        if !within(items.get(index)?) {
            return None;
        }
        let is_call = |at: usize| matches!(items.get(at), Some(Item::Tool(_)));
        let mut first = None;
        let mut at = index;
        loop {
            if is_call(at) {
                first = Some(at);
                if starts(at) {
                    break;
                }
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
                if at > index && starts(at) {
                    break;
                }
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

    /// Whether it has a head line: it holds more than one call.
    pub fn headed(&self, items: &[Item]) -> bool {
        self.calls(items).nth(1).is_some()
    }

    /// Whether it starts folded: something came after it, a call of the
    /// plan's next step or what is not a call, and none of its calls is
    /// still going.
    pub fn folds_by_default(&self, items: &[Item]) -> bool {
        let followed = items[self.last + 1..]
            .iter()
            .any(|item| !within(item) || matches!(item, Item::Tool(_)));
        followed
            && self
                .calls(items)
                .all(|(_, card)| !matches!(card.state, ToolState::Running))
    }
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
            assert_eq!(
                Stretch::around(&items, index, &|_| false),
                Some(first),
                "{index}"
            );
        }
        assert_eq!(Stretch::around(&items, 0, &|_| false), None);
        assert_eq!(Stretch::around(&items, 6, &|_| false), None);
        let lone = Stretch::around(&items, 7, &|_| false).unwrap();
        assert_eq!(lone, Stretch { first: 7, last: 7 });
        assert!(first.headed(&items));
        assert!(!lone.headed(&items));
    }

    /// A turn's end with no call after it is not in a stretch.
    #[test]
    fn what_trails_the_last_call_is_not_in_the_stretch() {
        let items = vec![done("read"), Item::TurnEnd { turn: 1 }];
        assert_eq!(Stretch::around(&items, 1, &|_| false), None);
        assert_eq!(
            Stretch::around(&items, 0, &|_| false),
            Some(Stretch { first: 0, last: 0 })
        );
    }

    /// A call that starts a step of the plan starts a stretch: the
    /// calls before it are one stretch, it and those after another.
    #[test]
    fn a_heading_splits_a_stretch() {
        let items = turn();
        let starts = |at: usize| at == 4;
        let before = Stretch { first: 1, last: 1 };
        let after = Stretch { first: 4, last: 5 };
        assert_eq!(Stretch::around(&items, 1, &starts), Some(before));
        assert_eq!(Stretch::around(&items, 4, &starts), Some(after));
        assert_eq!(Stretch::around(&items, 5, &starts), Some(after));
        // What sits between the two is in neither.
        assert_eq!(Stretch::around(&items, 2, &starts), None);
        assert_eq!(Stretch::around(&items, 3, &starts), None);
        // The first folds once the next step's calls follow it.
        assert!(before.folds_by_default(&items));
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
