//! The agents' shared types: the event message an agent reads and its
//! card reads back, and names. What an agent starts with is checked
//! where it shows: its first turns and its cap, in `heiko-agents-host`.

use hegel::generators::{self as gs, Generator as _};
use heiko_agents::event::{Batch, Event, INLINE_DATA, Kind, clock};
use serde_json::{Value, json};

use crate::message::{KINDS, Message};

/// A name or an id: any short text, mostly of letters, but with line
/// breaks and the line's separator `·` anywhere, beside each other, at
/// either end or alone.
fn field_text(tc: &hegel::TestCase, alphabet: &str) -> String {
    tc.draw(hegel::one_of!(
        gs::text().alphabet("ab:· \n\r").max_size(10),
        gs::text().alphabet(alphabet).min_size(1).max_size(10),
    ))
}

fn event(tc: &hegel::TestCase) -> Event {
    Event {
        trigger: field_text(tc, "abc_"),
        kind: tc.draw(gs::sampled_from(KINDS.to_vec()).print_as_debug()),
        id: field_text(tc, "abc:019"),
        at: tc
            .draw(gs::integers::<i64>().min_value(0).max_value(4_000_000_000)),
        data: match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => Value::Null,
            1 => json!({ "text": tc.draw(gs::text().max_size(40)) }),
            _ => json!([tc.draw(gs::integers::<i64>())]),
        },
    }
}

/// What an event message says of each event reads back from it, at any
/// offset from UTC: the card shows what the agent read. A name or an id
/// stays on its line and never holds the line's separator, whatever it
/// held: line breaks and separators read back as spaces, and nothing
/// else of it is lost. One that held neither reads back as it was.
#[hegel::test(test_cases = 300)]
fn an_event_message_reads_back_as_its_events(tc: hegel::TestCase) {
    let count = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
    let events: Vec<Event> = (0..count).map(|_| event(&tc)).collect();
    let offset = tc.draw(
        gs::integers::<i32>()
            .min_value(-14 * 3600)
            .max_value(14 * 3600),
    );
    let batch = Batch::gather(events.clone()).unwrap();
    let message = Message::parse(&batch.input(offset).text)
        .expect("an event message reads back");
    assert_eq!(message.events.len(), events.len());
    // What is left of a field once spaces and separators are taken out.
    let words = |field: &str| -> String {
        field
            .chars()
            .filter(|c| !matches!(c, ' ' | '\n' | '\r' | '·'))
            .collect()
    };
    for (shown, event) in message.events.iter().zip(&events) {
        for (shown, written) in
            [(&shown.trigger, &event.trigger), (&shown.id, &event.id)]
        {
            if written.contains(['\n', '\r', '·']) {
                tc.event("a field kept on its line");
            } else {
                assert_eq!(shown, written);
            }
            assert!(!shown.contains(['\n', '\r']), "{shown:?}");
            assert!(!format!(" {shown} ").contains(" · "), "{shown:?}");
            assert_eq!(words(shown), words(written), "{written:?}");
        }
        assert_eq!(shown.kind, event.kind.as_str());
        assert_eq!(shown.time, clock(event.at, offset));
        let data: Value = serde_json::from_str(&shown.data).unwrap();
        assert_eq!(data, event.data);
    }
}

#[test]
fn an_empty_delivery_cannot_be_built_or_restored() {
    assert!(Batch::gather(Vec::new()).is_none());
    assert!(serde_json::from_value::<Batch>(json!({"rest":[]})).is_err());
}

#[test]
fn an_event_message_reads_as_the_decision_shows() {
    let batch = Batch::gather(vec![
        Event {
            trigger: "evening".into(),
            kind: Kind::Schedule,
            id: "evening:64800".into(),
            at: 64_800,
            data: json!({ "due": 64_800 }),
        },
        Event {
            trigger: "triage".into(),
            kind: Kind::Command,
            id: "cmd:1".into(),
            at: 64_830,
            data: json!({ "args": "412" }),
        },
    ])
    .unwrap();
    assert_eq!(
        batch.input(3600).text,
        "[events · 2 · 19:00:00–19:00:30]\n\
         - evening · schedule · evening:64800 · 19:00:00\n  {\"due\":64800}\n\
         - triage · command · cmd:1 · 19:00:30\n  {\"args\":\"412\"}"
    );
    let one = Batch::gather(batch.events().take(1).cloned().collect()).unwrap();
    assert!(one.input(0).text.starts_with("[events · 1 · 18:00:00]\n"));
}

/// Data whose JSON fits [`INLINE_DATA`] bytes is held whole; longer data
/// is cut at the last character that ends within the limit, never inside
/// one, followed by how many bytes it had in all. Lengths gather at the
/// limit, and characters of one to four bytes reach the cut.
#[hegel::test(test_cases = 300)]
fn data_past_the_inline_limit_is_cut_at_a_character_and_says_its_size(
    tc: hegel::TestCase,
) {
    let json_bytes = tc.draw(hegel::one_of!(
        gs::sampled_from(vec![
            INLINE_DATA - 1,
            INLINE_DATA,
            INLINE_DATA + 1,
            INLINE_DATA + 2,
            INLINE_DATA + 3,
        ]),
        gs::integers::<usize>()
            .min_value(2)
            .max_value(INLINE_DATA + 40),
    ));
    let pattern: Vec<char> = tc.draw(
        gs::vecs(gs::sampled_from(vec!['a', 'é', '日', '🦀']))
            .min_size(1)
            .max_size(6),
    );
    // A string whose JSON, its quotes included, is `json_bytes` long:
    // the pattern while it fits, then single bytes.
    let mut text = String::new();
    for c in pattern.iter().cycle() {
        if text.len() + c.len_utf8() > json_bytes - 2 {
            break;
        }
        text.push(*c);
    }
    while text.len() < json_bytes - 2 {
        text.push('a');
    }
    let json = format!("\"{text}\"");
    assert_eq!(json.len(), json_bytes);
    let batch = Batch::from(Event {
        trigger: "feed".into(),
        kind: Kind::Poll,
        id: "feed:1".into(),
        at: 0,
        data: json!(text),
    });
    let message = Message::parse(&batch.input(0).text).unwrap();
    let expected = if json_bytes <= INLINE_DATA {
        tc.event("whole");
        json
    } else {
        let mut head = String::new();
        for c in json.chars() {
            if head.len() + c.len_utf8() > INLINE_DATA {
                break;
            }
            head.push(c);
        }
        if head.len() < INLINE_DATA {
            tc.event("cut before a character that crosses the limit");
        }
        format!("{head} … (cut: {json_bytes} bytes in all)")
    };
    assert_eq!(message.events[0].data, expected);
}

/// Text that is not an event message is not read as one.
#[test]
fn other_text_is_not_an_event_message() {
    for text in [
        "",
        "hello",
        "[events · 2 · 10:00:00]\n- a · poll · a:1 · 10:00:00\n  null",
        "[events · 1 · 10:00:00]\n- a · nope · a:1 · 10:00:00\n  null",
        "[events · 1 · 10:00:00]\n- a · poll · a:1 · 10:00:00",
    ] {
        assert_eq!(Message::parse(text), None, "{text:?}");
    }
}

#[test]
fn a_large_delivery_keeps_a_bounded_preview_without_cutting_the_model_input() {
    let events = (0..20)
        .map(|i| Event {
            trigger: "x".repeat(120),
            kind: Kind::Command,
            id: format!("cmd:{i}"),
            at: i,
            data: json!({"title":"ñ".repeat(250)}),
        })
        .collect();
    let input = Batch::gather(events).unwrap().input(0);
    assert_eq!(input.card.events.len(), 16);
    assert_eq!(input.card.omitted, 4);
    assert_eq!(input.card.count(), 20);
    assert_eq!(input.card.span, "00:00:00–00:00:19");
    assert!(input.card.events.iter().all(
        |event| event.trigger.chars().count() == 81
            && event.data_preview.chars().count() == 201
            && event.data_preview.ends_with('…')
    ));
    assert!(input.text.contains("cmd:19"));
    assert!(input.text.contains(&"ñ".repeat(250)));
}
