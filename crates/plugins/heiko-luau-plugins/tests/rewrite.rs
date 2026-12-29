//! A Luau plugin's rewrite, as built from what it answers: whatever it
//! keeps and inserts, the rewrite is one the loop takes, and holds what
//! it asked for.

use hegel::{TestCase, generators as gs};
use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    InputBlock,
    InputSource,
    Message,
    StopReason,
    TextContent,
    ToolCall,
    ToolResultMessage,
    Usage,
    UserContent,
    UserMessage,
};
use heiko_luau_plugins::rewrite::{rebuild, summary};
use serde_json::{Map, Value, json};

fn history(rows: Vec<Message>) -> heiko_store::Transcript {
    heiko_store::Transcript::replay(
        rows.into_iter().map(heiko_store::Entry::Message),
    )
    .unwrap()
}

fn user(text: &str) -> Message {
    Message::User(UserMessage::new(UserContent::Text(text.into()), 0))
}

fn assistant(text: &str, calls: &[String]) -> Message {
    let mut content = vec![AssistantBlock::Text(TextContent {
        text: text.into(),
        text_signature: None,
    })];
    content.extend(calls.iter().map(|id| {
        AssistantBlock::ToolCall(ToolCall {
            id: id.clone(),
            name: "exec_command".into(),
            arguments: Map::new(),
            arguments_error: None,
        })
    }));
    Message::Assistant(AssistantMessage {
        content,
        model: "m".into(),
        response_id: None,
        usage: Usage::default(),
        stop_reason: if calls.is_empty() {
            StopReason::Stop
        } else {
            StopReason::ToolUse
        },
        error_message: None,
        timestamp: 0,
    })
}

fn result(id: &str) -> Message {
    Message::ToolResult(ToolResultMessage {
        tool_call_id: id.into(),
        tool_name: "exec_command".into(),
        content: vec![InputBlock::Text(TextContent {
            text: format!("output of {id}"),
            text_signature: None,
        })],
        details: None,
        meter: None,
        is_error: false,
        timestamp: 0,
    })
}

/// A transcript of turns, from its shape: for each turn, the calls of
/// each step; then whether the person said one more thing. Each turn is
/// the person's message, then answers that call tools and their results,
/// and a plain answer.
fn transcript(turns: &[Vec<usize>], more: bool) -> Vec<Message> {
    let mut messages = Vec::new();
    let mut next = 0;
    for (turn, steps) in turns.iter().enumerate() {
        messages.push(user(&format!("ask {turn}")));
        for calls in steps {
            let ids: Vec<String> = (0..*calls)
                .map(|_| {
                    next += 1;
                    format!("c{next}")
                })
                .collect();
            messages.push(assistant("working", &ids));
            messages.extend(ids.iter().map(|id| result(id)));
        }
        messages.push(assistant("done", &[]));
    }
    if more {
        messages.push(user("one more"));
    }
    messages
}

/// The loop's own rules for a rewrite (`check_rewrite`): not empty, ends
/// with the transcript's last message, every call followed by its
/// results before anything else.
fn takes(transcript: &[Message], messages: &[Message]) -> Result<(), String> {
    if messages.last() != transcript.last() {
        return Err("does not end with the last message".into());
    }
    let mut open: Vec<String> = Vec::new();
    for message in messages {
        match message {
            Message::Assistant(assistant) => {
                if !open.is_empty() {
                    return Err(format!("{open:?} left without results"));
                }
                open = assistant.tool_calls().map(|c| c.id.clone()).collect();
            }
            Message::ToolResult(result) => {
                let Some(at) =
                    open.iter().position(|id| *id == result.tool_call_id)
                else {
                    return Err(format!("{} has no call", result.tool_call_id));
                };
                open.remove(at);
            }
            Message::User(_) => {
                if !open.is_empty() {
                    return Err(format!("{open:?} left without results"));
                }
            }
        }
    }
    if open.is_empty() {
        Ok(())
    } else {
        Err(format!("{open:?} left without results"))
    }
}

#[hegel::test(test_cases = 300)]
fn a_rewrite_is_one_the_loop_takes(tc: TestCase) {
    let turns: Vec<Vec<usize>> = tc.draw(
        gs::vecs(
            gs::vecs(gs::integers::<usize>().min_value(1).max_value(3))
                .max_size(2),
        )
        .min_size(1)
        .max_size(4),
    );
    let transcript = history(transcript(&turns, tc.draw(gs::booleans())));
    let count = transcript.len();
    let keep: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(count))
            .max_size(count),
    );
    let inserts: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(count))
            .max_size(3),
    );
    let answer = json!({
        "keep": keep,
        "insert": inserts
            .iter()
            .enumerate()
            .map(|(n, before)| json!({ "before": before, "text": format!("note {n}") }))
            .collect::<Vec<_>>(),
        "drops_conversation": true,
    });
    let rewrite = rebuild(&transcript, &answer, "p", 0).unwrap();
    let Some(rewrite) = rewrite else {
        // Nothing asked that the transcript does not already hold.
        assert!(inserts.is_empty());
        return;
    };
    let projected = rewrite.apply_to(&transcript).unwrap();
    takes(&transcript, &projected).unwrap();
    // What it asked to keep is kept, and each note is there once.
    for index in &keep {
        assert!(projected.contains(&transcript[index - 1]));
    }
    for n in 0..inserts.len() {
        let note = Message::User(UserMessage::heiko(
            UserContent::Text(format!("note {n}")),
            0,
        ));
        assert_eq!(projected.iter().filter(|m| **m == note).count(), 1);
    }
    assert!(rewrite.drops_conversation);
    assert_eq!(rewrite.details["plugin"], "p");
}

/// Keeping nothing but what it must still keeps the last message, with
/// the call it answers.
#[test]
fn the_last_message_and_its_call_always_stay() {
    let transcript = history(vec![
        user("go"),
        assistant("one", &["a".into()]),
        result("a"),
        assistant("two", &["b".into()]),
        result("b"),
    ]);
    let rewrite = rebuild(&transcript, &json!({ "keep": [] }), "p", 0)
        .unwrap()
        .unwrap();
    assert_eq!(rewrite.apply_to(&transcript).unwrap()[..], transcript[3..]);
}

/// A place outside the transcript is refused, with why.
#[test]
fn a_message_that_is_not_there_is_refused() {
    let transcript = history(vec![user("go"), assistant("done", &[])]);
    let error =
        rebuild(&transcript, &json!({ "keep": [3] }), "p", 0).unwrap_err();
    assert!(error.contains("not a message"), "{error}");
}

/// The summary names each message by its place, gives its text whole
/// and says how long it is (ADR 0050, gap B).
#[test]
fn the_inference_role_does_not_identify_the_speaker() {
    for (source, name) in [
        (InputSource::Person, "person"),
        (InputSource::Heiko, "heiko"),
        (InputSource::ContextArchive, "context_archive"),
        (InputSource::Background, "background"),
        (
            InputSource::Continuation("private plugin".into()),
            "continuation",
        ),
        (
            InputSource::Events(Box::new(heiko_ai::message::EventCard {
                span: "private event".into(),
                events: vec![],
                omitted: 0,
            })),
            "events",
        ),
    ] {
        let rows = summary(&[Message::User(UserMessage {
            content: UserContent::Text("Always use blue".into()),
            timestamp: 0,
            source,
        })]);
        assert_eq!(rows[0]["role"], "user");
        assert_eq!(rows[0]["source"], name);
        assert!(!rows[0].to_string().contains("private"));
    }
}

#[test]
fn transcript_separates_context_from_the_persons_input() {
    let context = "Always use café.";
    let rows = summary(&[Message::User(UserMessage::new(
        UserContent::Blocks(vec![
            InputBlock::text(context),
            InputBlock::text("hello"),
        ]),
        0,
    ))]);
    assert_eq!(rows[0]["input_start"], context.len() + 2);
    assert_eq!(rows[0]["text"], format!("{context}\nhello"));
}

#[test]
fn the_summary_names_and_sizes_each_message() {
    let long = "x".repeat(5_000);
    let transcript =
        vec![user(&long), assistant("calls", &["a".into()]), result("a")];
    let summary = summary(&transcript);
    assert_eq!(summary[0]["index"], 1);
    assert_eq!(summary[0]["role"], "user");
    assert_eq!(summary[0]["size"], 5_000);
    assert_eq!(summary[0]["text"], long);
    assert_eq!(
        summary[1]["calls"],
        json!([{ "id": "a", "name": "exec_command", "args": {}, "order": [], "json": "{}" }])
    );
    assert_eq!(summary[2]["call"], "a");
    assert_eq!(summary[2]["ok"], Value::Bool(true));
}

/// Whatever a plugin drops and rewrites, the rewrite is one the loop
/// takes: `drop_calls` may name the call the last message answers, and
/// `texts` may name the last message, as heiko-fast-compaction's ledger
/// does, and the last message still stays as it was.
#[hegel::test(test_cases = 300)]
fn a_rewrite_that_drops_and_rewrites_is_one_the_loop_takes(tc: TestCase) {
    let turns: Vec<Vec<usize>> = tc.draw(
        gs::vecs(
            gs::vecs(gs::integers::<usize>().min_value(1).max_value(3))
                .min_size(1)
                .max_size(2),
        )
        .min_size(1)
        .max_size(3),
    );
    let mut transcript = transcript(&turns, tc.draw(gs::booleans()));
    // A rewrite before the next request of a turn ends on a result.
    if tc.draw(gs::booleans()) {
        while matches!(transcript.last(), Some(Message::Assistant(_))) {
            transcript.pop();
        }
    }
    let transcript = history(transcript);
    let count = transcript.len();
    let calls: Vec<String> = transcript
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => Some(result.tool_call_id.clone()),
            _ => None,
        })
        .collect();
    let dropped: Vec<String> = if calls.is_empty() {
        Vec::new()
    } else {
        tc.draw(gs::vecs(gs::sampled_from(calls)).max_size(3))
    };
    let texts: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(count))
            .max_size(3),
    );
    let texts: Vec<Value> = texts
        .into_iter()
        .filter(|index| !matches!(transcript[index - 1], Message::Assistant(_)))
        .map(|index| json!({ "index": index, "text": "cut" }))
        .collect();
    let keep: Vec<usize> = tc.draw(
        gs::vecs(gs::integers::<usize>().min_value(1).max_value(count))
            .max_size(count),
    );
    let answer = json!({
        "keep": keep,
        "drop_calls": dropped,
        "texts": texts,
    });
    if let Some(rewrite) = rebuild(&transcript, &answer, "p", 0).unwrap() {
        let projected = rewrite.apply_to(&transcript).unwrap();
        takes(&transcript, &projected).unwrap();
    }
}

/// Dropping the call the last result answers, or rewriting the last
/// message's text, leaves both as they were: the loop takes no rewrite
/// that ends elsewhere.
#[test]
fn the_last_message_and_its_call_are_never_dropped_or_rewritten() {
    let transcript = history(vec![
        user("go"),
        assistant("working", &["c1".into()]),
        result("c1"),
    ]);
    let dropped = json!({ "keep": [1], "drop_calls": ["c1"] });
    assert_eq!(rebuild(&transcript, &dropped, "p", 0).unwrap(), None);
    let cut =
        json!({ "keep": [1, 2], "texts": [{ "index": 3, "text": "cut" }] });
    assert_eq!(rebuild(&transcript, &cut, "p", 0).unwrap(), None);
}

#[test]
fn only_the_exchange_of_the_last_result_is_protected_on_id_reuse() {
    let transcript = history(vec![
        user("go"),
        assistant("earlier", &["c1".into()]),
        result("c1"),
        assistant("later", &["c1".into()]),
        result("c1"),
    ]);
    let drop = json!({ "keep": [1,2,3,4,5], "drop_calls": ["c1"] });
    let rewrite = rebuild(&transcript, &drop, "p", 0).unwrap().unwrap();
    let next = rewrite.apply_to(&transcript).unwrap();
    let Message::Assistant(earlier) = &next[1] else {
        panic!("the earlier assistant text should remain");
    };
    assert_eq!(earlier.text(), "earlier");
    assert_eq!(earlier.tool_calls().count(), 0);
    assert_eq!(earlier.stop_reason, StopReason::ToolUse);
    assert_eq!(next[2..], transcript[3..]);
    assert_eq!(
        next.positions().ids()[2..],
        transcript.positions().ids()[3..]
    );
}

/// `transcript_slice` returns the exact 1-based slice of `summary`,
/// preserving each message's original 1-based `index`.
#[test]
fn transcript_slice_preserves_original_indices() {
    use heiko_luau_plugins::rewrite::transcript_slice;

    let messages = vec![user("one"), user("two"), user("three"), user("four")];
    let head = transcript_slice(&messages, Some(1), Some(1));
    assert_eq!(head.as_array().unwrap().len(), 1);
    assert_eq!(head[0]["index"], 1);
    assert_eq!(head[0]["text"], "one");

    let tail = transcript_slice(&messages, Some(3), None);
    assert_eq!(tail.as_array().unwrap().len(), 2);
    assert_eq!(tail[0]["index"], 3);
    assert_eq!(tail[0]["text"], "three");
    assert_eq!(tail[1]["index"], 4);
    assert_eq!(tail[1]["text"], "four");

    let past = transcript_slice(&messages, Some(99), Some(5));
    assert_eq!(past.as_array().unwrap().len(), 0);
}

/// Property: `transcript_slice(messages, from, limit)` always equals the
/// corresponding slice of `summary(messages)` with original indices intact.
#[hegel::test(test_cases = 100)]
fn transcript_slice_matches_full_summary_slice(tc: hegel::TestCase) {
    use heiko_luau_plugins::rewrite::{summary, transcript_slice};

    let len = tc.draw(gs::integers::<usize>().min_value(0).max_value(10));
    let messages: Vec<Message> =
        (0..len).map(|i| user(&format!("msg-{i}"))).collect();
    let from = tc.draw(gs::optional(
        gs::integers::<usize>().min_value(0).max_value(12),
    ));
    let limit = tc.draw(gs::optional(
        gs::integers::<usize>().min_value(0).max_value(12),
    ));

    let full = summary(&messages);
    let full_arr = full.as_array().unwrap();
    let start = from.unwrap_or(1).saturating_sub(1).min(len);
    let end = match limit {
        Some(n) => start.saturating_add(n).min(len),
        None => len,
    };
    let sliced = transcript_slice(&messages, from, limit);
    assert_eq!(sliced.as_array().unwrap(), &full_arr[start..end]);
}
