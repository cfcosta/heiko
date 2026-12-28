use heiko_messages::{AssistantBlock, InputBlock, Usage};
use serde_json::{Value, json};

use super::*;
use crate::{ContextEdit, Entry, Revision, Slot, Transcript, Trigger};

fn answer(ids: &[&str], stop_reason: StopReason) -> AssistantMessage {
    AssistantMessage {
        content: ids
            .iter()
            .map(|&id| {
                AssistantBlock::ToolCall(ToolCall {
                    id: id.into(),
                    name: "echo".into(),
                    arguments: [("word".into(), json!(id))]
                        .into_iter()
                        .collect(),
                    arguments_error: None,
                })
            })
            .collect(),
        model: "test".into(),
        response_id: None,
        usage: Usage::default(),
        stop_reason,
        error_message: None,
        timestamp: 0,
    }
}

fn output(text: &str) -> ToolOutcome {
    ToolOutcome {
        content: vec![InputBlock::text(text)],
        details: None,
        is_error: false,
        timestamp: 0,
    }
}

fn entries(view: &Transcript) -> impl Iterator<Item = Entry> + '_ {
    view.iter().cloned().map(Entry::Message)
}

fn edit(base: usize, slots: Vec<Slot>) -> Entry {
    Entry::Context {
        plugin: "edit".into(),
        edit: ContextEdit {
            base: Revision(base),
            slots,
            details: Value::Null,
            tokens_before: 0,
            tokens_after: 0,
            trigger: Trigger::TurnEnd,
        },
    }
}

#[test]
fn outcomes_belong_to_one_batch_before_and_after_replay() {
    let mut view = Transcript::default();
    let batch = || {
        let Turn::Tools(batch) =
            Turn::from_response(answer(&["a", "b"], StopReason::ToolUse))
        else {
            panic!("a nonempty batch")
        };
        batch
    };
    for bad in [
        vec![output("A")],
        vec![output("A"), output("B"), output("C")],
    ] {
        assert!(matches!(
            batch().close(bad),
            Err(ExchangeError::Outcomes { .. })
        ));
    }
    view.append_turn(batch().close(vec![output("A"), output("B")]).unwrap());
    let replayed = Transcript::replay(entries(&view)).unwrap();
    assert_eq!(replayed, view);
    // Keep the second result, removing only the first call and its output.
    let select = |head| [Slot::insert(Message::Assistant(head)), Slot::Keep(2)];
    let mut head = answer(&["b"], StopReason::ToolUse);
    let trimmed = view.projected(&select(head.clone())).unwrap();
    assert_eq!(trimmed.positions().ids()[1], view.positions().ids()[2]);
    let pair = trimmed.exchanges().next().unwrap().calls().next().unwrap();
    assert_eq!(pair.call().id, "b");
    assert_eq!(pair.result().content, output("B").content);
    // Keeping the result while changing the original arguments is unsafe.
    let AssistantBlock::ToolCall(call) = &mut head.content[0] else {
        unreachable!()
    };
    call.arguments.insert("word".into(), json!("other"));
    let slots = select(head).to_vec();
    assert!(view.projected(&slots).is_err());
    assert!(
        Transcript::replay(entries(&view).chain([edit(3, slots)])).is_err()
    );
}

#[test]
fn interrupted_streams_have_all_or_none_of_their_outcomes() {
    for reason in [StopReason::Aborted, StopReason::Error] {
        let response = answer(&["a", "b"], reason);
        let Turn::Closed(partial) = Turn::from_response(response.clone())
        else {
            panic!("an interruption must not dispatch tools")
        };
        assert_eq!(partial.exchange().calls().count(), 0);
        let mut results: Vec<_> = response
            .tool_calls()
            .map(|call| output(&call.id).for_call(call))
            .collect();
        results.reverse();
        assert!(matches!(
            ClosedTurn::close(response.clone(), results[..1].to_vec()),
            Err(ExchangeError::Missing(_))
        ));
        let finished = ClosedTurn::close(response, results).unwrap();
        let mut view = Transcript::default();
        view.append_turn(partial);
        view.append_turn(finished);
        let replayed = Transcript::replay(entries(&view)).unwrap();
        assert_eq!(replayed, view);
        assert_eq!(
            replayed
                .exchanges()
                .map(|e| e.calls().count())
                .collect::<Vec<_>>(),
            [0, 2]
        );
        let last = replayed.exchanges().next_back().unwrap();
        assert_eq!(last.kind(), ExchangeKind::Interrupted);
        assert_eq!(last.calls().next().unwrap().result().tool_call_id, "a");
        let prune = |stop| {
            vec![
                Slot::insert(Message::Assistant(answer(&["a"], stop))),
                Slot::Keep(3),
            ]
        };
        let pruned = view.projected(&prune(reason)).unwrap();
        assert_eq!(
            pruned.exchanges().next().unwrap().kind(),
            ExchangeKind::Interrupted
        );
        // A retained result cannot move to an indistinguishable earlier
        // fragment or become provider input by replacing the assistant.
        for invalid in [
            vec![Slot::Keep(1)],
            vec![Slot::Keep(0), Slot::Keep(2), Slot::Keep(3)],
            prune(StopReason::ToolUse),
        ] {
            assert!(view.projected(&invalid).is_err(), "{invalid:?}");
            assert!(
                Transcript::replay(entries(&view).chain([edit(4, invalid)]))
                    .is_err()
            );
        }
    }
}

#[test]
fn a_later_edit_cannot_hide_a_broken_exchange_in_the_log() {
    let response = answer(&["a"], StopReason::ToolUse);
    let orphan = output("A").for_call(response.tool_calls().next().unwrap());
    for invalid in [Message::Assistant(response), Message::ToolResult(orphan)] {
        assert!(
            Transcript::replay([Entry::Message(invalid), edit(1, Vec::new())])
                .is_err()
        );
    }
}

/// For a deletion without replacements, the valid row selections are
/// exactly the unions of whole exchanges. Exercise every subset, including
/// splices whose call IDs and arguments match across different exchanges.
#[test]
fn deletions_cannot_break_an_exchange_or_splice_reused_ids() {
    let mut view = Transcript::default();
    for reason in [StopReason::ToolUse, StopReason::Aborted] {
        let response = answer(&["a", "b"], reason);
        let mut results: Vec<_> = response
            .tool_calls()
            .map(|call| output(&call.id).for_call(call))
            .collect();
        results.reverse();
        view.append_turn(ClosedTurn::close(response, results).unwrap());
    }
    let fragment = answer(&["a", "b"], StopReason::Aborted);
    view.append_turn(ClosedTurn::close(fragment, vec![]).unwrap());
    for mask in 0..128u8 {
        let kept = |i: usize| mask & (1 << i) != 0;
        let slots: Vec<_> =
            (0..7).filter(|&i| kept(i)).map(Slot::Keep).collect();
        let whole = [0..3, 3..6, 6..7].into_iter().all(|range| {
            let first = kept(range.start);
            range.into_iter().all(|row| kept(row) == first)
        });
        let projected = view.projected(&slots);
        let replayed =
            Transcript::replay(entries(&view).chain([edit(7, slots)]));
        assert_eq!(projected.is_ok(), whole, "live selection {mask:07b}");
        assert_eq!(replayed.is_ok(), whole, "stored selection {mask:07b}");
        if let (Ok(live), Ok(replay)) = (projected, replayed) {
            assert_eq!(live.positions(), replay.positions());
            assert_eq!(live[..], replay[..]);
        }
    }
}
