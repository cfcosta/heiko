//! Every prefix of a session’s stored batches must replay to the same map.

use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};
use heiko_codemode::store::{self, Store, Stored, Writes};
use serde_json::{Value, json};

/// `writes` as the record Codemode persists.
fn record(writes: &Writes) -> Value {
    serde_json::to_value(store::Record::Store(writes.clone())).unwrap()
}

#[derive(Debug, Clone)]
enum Op {
    Set(String, i64),
    Delete(String),
}
hegel::pretty_print_as_debug!(Op);

#[hegel::composite]
fn op(tc: &TestCase) -> Op {
    let key = tc
        .draw(gs::sampled_from(vec!["a", "b", "c", "d"]))
        .to_owned();
    if tc.draw(gs::booleans()) {
        Op::Set(key, tc.draw(gs::integers::<i64>()))
    } else {
        Op::Delete(key)
    }
}

fn snapshot(model: &BTreeMap<String, Value>) -> store::Snapshot {
    model
        .iter()
        .map(|(k, v)| (k.clone(), Stored::Inline(v.clone())))
        .collect()
}

#[hegel::test(test_cases = 200)]
fn replay_matches_the_operation_model_at_each_prefix(tc: TestCase) {
    let generated_batches: Vec<Vec<Op>> =
        tc.draw(gs::vecs(gs::vecs(op()).max_size(6)).max_size(6));
    let junk: Vec<String> =
        tc.draw(gs::vecs(gs::text().max_size(16)).max_size(3));
    let mut batches = vec![
        vec![Op::Delete("absent".into()), Op::Set("same".into(), 1)],
        vec![Op::Set("same".into(), 2), Op::Delete("same".into())],
        vec![],
    ];
    batches.extend(generated_batches);

    let mut model: BTreeMap<String, Value> = BTreeMap::new();
    let mut records = Vec::new();

    for (i, batch) in batches.iter().enumerate() {
        // Each batch is one successful script.
        let mut store = Store::new(snapshot(&model));
        for op in batch {
            match op {
                Op::Set(key, n) => {
                    store.store(key, Some(json!(n)), None).unwrap();
                    model.insert(key.clone(), json!(n));
                }
                Op::Delete(key) => {
                    store.store(key, None, None).unwrap();
                    model.remove(key);
                }
            }
        }

        records.push(record(store.writes()));
        assert_eq!(store::fold(&records), snapshot(&model));
        records.push(json!({"kind":"other","value":junk.get(i)}));
        assert_eq!(store::fold(&records), snapshot(&model));
    }
}

#[test]
fn malformed_store_records_are_skipped() {
    let records = [
        json!({ "kind": "store", "changes": { "a": {"inline":1} } }),
        json!({ "kind": "store", "changes": 3 }),
        json!({ "kind": "store", "changes":{"a":{"artifact":{}}} }),
        json!("text"),
        json!({ "kind": "store", "changes": { "b": {"inline":2},"a":null } }),
    ];
    let a = BTreeMap::from([("a".to_owned(), json!(1))]);
    let b = BTreeMap::from([("b".to_owned(), json!(2))]);
    for end in 1..=records.len() {
        let expected = if end == records.len() { &b } else { &a };
        assert_eq!(store::fold(&records[..end]), snapshot(expected));
    }
}
