//! The feed's fold rule (ADR 0074): what the chat draws of a run's
//! items. For any transcript the items keep their order, only a stretch
//! of more than four calls folds, a fold shows its first three calls,
//! and a call that failed, was refused or flagged, or is still going
//! (which a call that waits on the person is) is never hidden.

use std::sync::Arc;

use hegel::generators::{self as gs, Generator as _};
use heiko_ui_plugin::CallData;
use heiko_ui_remote::{
    ui::stretch::{SHOWN, Shown, Stretch, loud, shown},
    view::{Item, ToolCard, ToolState},
};

fn call(n: usize, state: ToolState) -> Item {
    Item::Tool(Box::new(ToolCard {
        call_id: format!("c-{n}"),
        tool: "read".into(),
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

fn done(n: usize) -> Item {
    call(n, ToolState::Done { summary: None })
}

/// One item of a transcript: mostly calls, so stretches grow long.
#[hegel::composite]
fn any_item(tc: &hegel::TestCase, n: usize) -> Item {
    match tc.draw(gs::integers::<u8>().max_value(15)) {
        0 => Item::User("go".into()),
        1 => Item::Text("Now the tests.".into()),
        2 => Item::TurnEnd { turn: 1 },
        3 => Item::Thinking {
            text: "hm".into(),
            secs: Some(1),
        },
        4 => call(n, ToolState::Running),
        5 => call(n, ToolState::Failed("exit 1".into())),
        6 => call(
            n,
            ToolState::Blocked {
                plugin: "rules".into(),
                reason: "no".into(),
            },
        ),
        7 => call(
            n,
            ToolState::Flagged {
                plugin: "rules".into(),
            },
        ),
        _ => done(n),
    }
}

fn calls_of(items: &[Item], stretch: Stretch) -> usize {
    stretch.calls(items).count()
}

#[hegel::test(test_cases = 500)]
fn the_feed_folds_only_long_stretches_and_hides_nothing_loud(
    tc: hegel::TestCase,
) {
    let len = tc.draw(gs::integers::<usize>().max_value(40));
    let items: Vec<Item> = (0..len)
        .map(|n| tc.draw(any_item(n).print_as_debug()))
        .collect();
    // The person folds or opens stretches as they like.
    let choice = tc.draw(gs::integers::<u8>().max_value(2));
    let folded = |_: Stretch, default: bool| match choice {
        0 => default,
        1 => true,
        _ => false,
    };
    let drawn = shown(&items, folded);

    // The items keep their order, and none shows twice.
    let indexes: Vec<usize> = drawn
        .iter()
        .filter_map(|part| match part {
            Shown::Item(index) => Some(*index),
            Shown::More { .. } => None,
        })
        .collect();
    assert!(
        indexes.windows(2).all(|pair| pair[0] < pair[1]),
        "{indexes:?}"
    );

    for (index, item) in items.iter().enumerate() {
        let shows = indexes.contains(&index);
        let stretch = Stretch::around(&items, index);
        // What is in no stretch always shows.
        let Some(stretch) = stretch else {
            assert!(shows, "{index} is in no stretch");
            continue;
        };
        // A stretch of four calls or fewer never folds.
        if calls_of(&items, stretch) <= SHOWN + 1 {
            assert!(shows, "{index} is in a short stretch");
        }
        // A loud call is never hidden.
        if let Item::Tool(card) = item
            && loud(card)
        {
            assert!(shows, "{index} is loud");
        }
        // A fold's first calls show.
        let first: Vec<usize> = stretch
            .calls(&items)
            .take(SHOWN)
            .map(|(at, _)| at)
            .collect();
        if first.contains(&index) {
            assert!(shows, "{index} is among its stretch's first calls");
        }
    }

    // The row that stands for the rest follows its stretch's last call,
    // says how many calls the fold hides, and they are in fact hidden
    // while it is folded.
    for (at, part) in drawn.iter().enumerate() {
        let Shown::More {
            stretch,
            hidden,
            folded,
        } = part
        else {
            continue;
        };
        assert!(calls_of(&items, *stretch) > SHOWN + 1);
        assert!(*hidden > 0);
        let before = drawn[..at].iter().rev().find_map(|part| match part {
            Shown::Item(index) => Some(*index),
            Shown::More { .. } => None,
        });
        assert!(before.is_some_and(|before| before <= stretch.last));
        let missing = stretch
            .calls(&items)
            .filter(|(index, _)| !indexes.contains(index))
            .count();
        assert_eq!(missing, if *folded { *hidden } else { 0 });
    }
    // Opened by the person, nothing at all is hidden.
    if choice == 2 {
        assert_eq!(indexes.len(), items.len());
    }
}

/// Pinned: five calls fold to their first three and one row for the
/// other two; four calls do not fold.
#[test]
fn five_calls_fold_to_three_and_a_row_for_the_rest() {
    let mut items = vec![Item::User("go".into())];
    items.extend((0..5).map(done));
    items.push(Item::Text("Done.".into()));
    let drawn = shown(&items, |_, default| default);
    assert_eq!(
        drawn,
        [
            Shown::Item(0),
            Shown::Item(1),
            Shown::Item(2),
            Shown::Item(3),
            Shown::More {
                stretch: Stretch { first: 1, last: 5 },
                hidden: 2,
                folded: true,
            },
            Shown::Item(6),
        ]
    );
    let mut four = vec![Item::User("go".into())];
    four.extend((0..4).map(done));
    four.push(Item::Text("Done.".into()));
    assert_eq!(
        shown(&four, |_, _| true),
        (0..6).map(Shown::Item).collect::<Vec<_>>()
    );
}

/// Pinned: a failed call after the fold's first three still shows, and
/// so does one that is still going; the row counts only what is hidden.
#[test]
fn a_fold_keeps_its_loud_calls() {
    let mut items: Vec<Item> = (0..4).map(done).collect();
    items.push(call(4, ToolState::Failed("exit 1".into())));
    items.push(done(5));
    items.push(call(6, ToolState::Running));
    let drawn = shown(&items, |_, _| true);
    assert_eq!(
        drawn,
        [
            Shown::Item(0),
            Shown::Item(1),
            Shown::Item(2),
            Shown::Item(4),
            Shown::Item(6),
            Shown::More {
                stretch: Stretch { first: 0, last: 6 },
                hidden: 2,
                folded: true,
            },
        ]
    );
    // With a call still going it does not fold unless the person says.
    let by_default = shown(&items, |_, default| default);
    assert_eq!(by_default, (0..7).map(Shown::Item).collect::<Vec<_>>());
}

/// Pinned: a stretch whose later calls are all loud has nothing to
/// hide, so it has no row.
#[test]
fn a_stretch_with_nothing_to_hide_has_no_row() {
    let mut items: Vec<Item> = (0..3).map(done).collect();
    items.push(call(3, ToolState::Failed("x".into())));
    items.push(call(4, ToolState::Failed("y".into())));
    items.push(Item::Text("Hm.".into()));
    assert_eq!(
        shown(&items, |_, _| true),
        (0..6).map(Shown::Item).collect::<Vec<_>>()
    );
}
