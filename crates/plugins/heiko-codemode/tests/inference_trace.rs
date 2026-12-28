//! Interleaved traces must replay exactly once. The generator shrinks
//! toward fewer traces and shorter streams of successful reservations.
//! Examples cover invalid transitions and an interrupted final reservation.
use hegel::{TestCase, generators as gs};
use heiko_agent::plugin::AskReport;
use heiko_ai::message::{Usage, UsageCost};
use heiko_codemode::{
    inference_trace::{
        Attempts,
        MAX_RAW_OUTPUT_BYTES,
        RawOutput,
        Record,
        restore_budget,
    },
    store,
};
use serde_json::{Value, json};
use uuid::Uuid;

fn usage(tokens: u64) -> Usage {
    Usage {
        input: tokens,
        total_tokens: tokens,
        cost: UsageCost {
            total: tokens as f64,
            ..UsageCost::default()
        },
        ..Usage::default()
    }
}

fn stored(record: Record) -> Value {
    serde_json::to_value(store::Record::Inference(record)).unwrap()
}

fn start(trace_id: Uuid) -> Value {
    stored(Record::Started {
        trace_id,
        task: "study".into(),
        context: Value::Null,
        schema: None,
        model: "local".into(),
        effort: None,
    })
}

fn reserve(trace_id: Uuid, number: usize) -> Value {
    stored(Record::Attempt { trace_id, number })
}

fn finish(trace_id: Uuid, attempts: Vec<Option<AskReport>>) -> Value {
    stored(Record::Finished {
        trace_id,
        result: Ok(json!("answer")),
        raw_output: None,
        attempts: Attempts(attempts),
    })
}

#[test]
fn malformed_transitions_cannot_reopen_the_budget() {
    let id = Uuid::from_u128(1);
    let report = Some(AskReport::Finished(usage(5)));
    let mut unknown = start(id);
    unknown["owner"] = json!("foreign");
    for records in [
        vec![unknown],
        vec![start(id), start(id)],
        vec![reserve(id, 1)],
        vec![start(id), reserve(id, 0)],
        vec![start(id), reserve(id, 2)],
        vec![start(id), reserve(id, 1), reserve(id, 1)],
        vec![start(id), reserve(id, 1), finish(id, vec![])],
        vec![start(id), finish(id, vec![report.clone()])],
        vec![start(id), finish(id, vec![None, None])],
        vec![start(id), reserve(id, 1), finish(id, vec![None, report])],
        vec![finish(id, vec![])],
        vec![start(id), finish(id, vec![]), finish(id, vec![])],
        vec![start(id), finish(id, vec![]), reserve(id, 1)],
        vec![start(id), finish(id, vec![]), start(id)],
    ] {
        assert!(restore_budget(&records).is_err(), "{records:?}");
    }
}

#[test]
fn an_attempt_whose_reservation_was_cut_off_counts_and_blocks() {
    let id = Uuid::from_u128(1);
    let records = [
        start(id),
        reserve(id, 1),
        finish(id, vec![Some(AskReport::Finished(usage(7))), None]),
    ];
    let budget = restore_budget(&records).unwrap();
    assert_eq!(budget.calls, 2);
    assert_eq!(budget.usage, usage(7));
    assert!(budget.incomplete_attempt);
}

#[test]
fn raw_output_preserves_whole_utf8_characters_at_the_boundary() {
    let full = "x".repeat(MAX_RAW_OUTPUT_BYTES);
    assert_eq!(RawOutput::capture(&full), RawOutput::Full(full));
    let prefix = "x".repeat(MAX_RAW_OUTPUT_BYTES - 1);
    assert_eq!(
        RawOutput::capture(&format!("{prefix}🌱")),
        RawOutput::Prefix(prefix)
    );
}

#[hegel::composite]
fn trace(tc: &TestCase) -> (Vec<u8>, bool) {
    (
        tc.draw(gs::vecs(gs::integers::<u8>().max_value(24)).max_size(5)),
        tc.draw(gs::booleans()),
    )
}

#[hegel::test(test_cases = 300)]
fn restored_budget_matches_the_reservation_model(tc: TestCase) {
    // Codes 0..=9 are final charges, 10..=19 partial, and the rest
    // interrupt or fail without usage. The terminal can also be absent.
    let traces = tc.draw(gs::vecs(trace()).max_size(6));
    let id = |i: usize| Uuid::from_u128(i as u128 + 1);
    let mut records: Vec<_> = (0..traces.len()).map(|i| start(id(i))).collect();
    let mut calls = 0;
    let mut tokens = 0;
    let mut blocked = false;
    for number in 1..=5 {
        for (i, (charges, _)) in traces.iter().enumerate() {
            if number <= charges.len() {
                records.push(reserve(id(i), number));
                calls += 1;
            }
        }
    }
    records.push(json!({"kind":"store","changes":{}}));
    for (i, (charges, completed)) in traces.iter().enumerate().rev() {
        if !completed {
            blocked |= !charges.is_empty();
            continue;
        }
        let attempts = charges
            .iter()
            .map(|&code| {
                let amount = u64::from(code % 10);
                blocked |= code >= 10;
                if code < 20 {
                    tokens += amount;
                }
                match code {
                    0..=9 => Some(AskReport::Finished(usage(amount))),
                    10..=19 => {
                        Some(AskReport::BrokeGrammar(Some(usage(amount))))
                    }
                    20 => Some(AskReport::Cancelled),
                    21 => Some(AskReport::OpenFailed),
                    22 => Some(AskReport::NoTerminal),
                    23 => Some(AskReport::BrokeGrammar(None)),
                    _ => None,
                }
            })
            .collect();
        records.push(finish(id(i), attempts));
    }

    let restored = restore_budget(&records).unwrap();
    assert_eq!(restored.calls, calls);
    assert_eq!(restored.usage, usage(tokens));
    assert_eq!(restored.incomplete_attempt, blocked);
}
