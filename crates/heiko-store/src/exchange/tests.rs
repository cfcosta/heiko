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
        // Neither strip the evidence that an interrupted call ran nor
        // transfer its results onto indistinguishable earlier fragments.
        for invalid in [
            vec![Slot::Keep(1)],
            vec![Slot::Keep(0), Slot::Keep(2), Slot::Keep(3)],
        ] {
            assert!(view.projected(&invalid).is_err());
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
