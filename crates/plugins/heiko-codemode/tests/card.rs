//! The `codemode` row (ADR 0075): one row, whose receipt counts the
//! script's calls, or says how many failed; open, a card holding each
//! call once, in order, as its tool draws it; the script and what it
//! printed behind buttons at its foot; and never a result's raw fields.
//!
//! Generator: a script's calls, each a tool, how it went, whether a
//! plugin refused it, and the value it returned (a read's result with
//! its fields), stored as a finished script's details are, with the
//! script giving each ok call's value back and, sometimes, printing
//! words of its own.

use hegel::{
    TestCase,
    generators::{self as gs, Generator as _},
};
use heiko_codemode::{
    result::digest,
    ui::{self, OPEN, Opened, calls_key, code_key, printed_key},
};
use heiko_ui_plugin::{
    CallData,
    CallResult,
    CardMark,
    NestedMark,
    step::{Body, Receipt, Step, Went},
    tree::{Node, open_key},
};
use serde_json::{Value, json};

const CALL: &str = "call_1";

/// One call a generated script made.
#[derive(Debug, Clone)]
struct Made {
    tool: &'static str,
    status: &'static str,
    refused: bool,
    path: String,
}

#[hegel::composite]
fn made(tc: &TestCase) -> Made {
    Made {
        tool: tc.draw(gs::sampled_from(vec![
            "read",
            "ls",
            "grep",
            "vcs_status",
            "exec_command",
            "decide.predicate",
        ])),
        status: tc.draw(gs::sampled_from(vec![
            "ok",
            "ok",
            "ok",
            "error",
            "cancelled",
        ])),
        refused: tc.draw(gs::integers::<u8>().max_value(9)) == 0,
        path: tc.draw(gs::text().alphabet("abc/._").max_size(30)),
    }
}

/// The value a call gave the script: a result with the fields a read's
/// has.
fn value(made: &Made) -> Value {
    json!({
        "complete": true, "kind": "text", "path": made.path,
        "returned_lines": 3, "text": "a\nb\nc",
    })
}

/// A finished script's data: its calls' rows, each ok one's value given
/// back, `own` printed after them, `wall_ms` long.
fn finished(calls: &[Made], own: Option<&str>, wall_ms: u64) -> CallData {
    let rows: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(n, made)| {
            let ok = made.status == "ok";
            json!({
                "id": format!("{CALL}/{}", n + 1), "name": made.tool,
                "args": json!({ "path": made.path }).to_string(),
                "status": made.status, "ms": 4,
                "error": (made.status == "error").then_some("boom"),
                "cost": null, "usage_uncertain": false,
                "result": ok.then(|| json!({
                    "text": "a\nb\nc",
                    "details": { "complete": true, "kind": "text",
                                 "returned_lines": 3, "total_lines": 3 },
                    "value": digest(&value(made)),
                })),
            })
        })
        .collect();
    let mut output: Vec<Value> = calls
        .iter()
        .filter(|made| made.status == "ok")
        .map(|made| json!({ "kind": "json", "value": value(made) }))
        .collect();
    output.extend(own.map(|own| json!({ "kind": "text", "text": own })));
    CallData {
        args: json!({ "code": "text(tools.read({ path = 'a' }))" }),
        result: Some(CallResult {
            text: "Script completed\nWall time 0.0 seconds\nOutput:\n".into(),
            details: Some(json!({
                "calls": rows, "complete": true, "output": output,
                "store": null, "wall_ms": wall_ms,
            })),
            error: false,
        }),
        nested_marks: calls
            .iter()
            .enumerate()
            .filter(|(_, made)| made.refused)
            .map(|(n, _)| NestedMark {
                id: format!("{CALL}/{}", n + 1),
                plugin: "heiko-constitution".into(),
                mark: CardMark::Blocked {
                    reason: "rule R1".into(),
                    by: None,
                },
            })
            .collect(),
        ..CallData::default()
    }
}

/// Every text the step draws itself: its subject, receipt, failure,
/// foot and buttons, its calls' subjects and what it shows under them.
/// Its calls' results are their tools' to draw.
fn drawn(step: &Step) -> Vec<String> {
    let mut texts: Vec<String> = step.subject.iter().cloned().collect();
    texts.extend(step.receipt.iter().map(Receipt::text));
    texts.extend(step.failed.iter().cloned());
    let Some(Body::Calls {
        calls,
        after,
        foot,
        actions,
        ..
    }) = &step.body
    else {
        panic!("not a card of calls: {:?}", step.body);
    };
    texts.extend(foot.iter().cloned());
    texts.extend(calls.iter().map(|call| call.subject.clone()));
    for action in actions {
        let Node::Button { label, .. } = action else {
            panic!("not a button: {action:?}");
        };
        texts.push(label.clone());
    }
    for body in after {
        match body {
            Body::Output { lines, .. } => texts.extend(lines.iter().cloned()),
            Body::Code { text, .. } => texts.push(text.clone()),
            other => panic!("unexpected under the calls: {other:?}"),
        }
    }
    texts
}

/// The fields of a result the card must never show raw.
const RAW: [&str; 5] = [
    "returned_lines",
    "\"complete\"",
    "complete:",
    "\"kind\"",
    "kind:",
];

#[hegel::test(test_cases = 300)]
fn the_row_counts_and_the_card_holds_each_call_once(tc: TestCase) {
    let calls: Vec<Made> =
        tc.draw(gs::vecs(made().print_as_debug()).max_size(12));
    let own: Option<String> =
        tc.draw(gs::optional(gs::text().alphabet("qrs \n").max_size(30)));
    let open: bool = tc.draw(gs::booleans());
    let code_open: bool = tc.draw(gs::booleans());
    let printed_open: bool = tc.draw(gs::booleans());
    let data = finished(&calls, own.as_deref(), 35);
    let opened = Opened {
        calls: open,
        code: code_open,
        printed: printed_open,
    };
    let step = ui::step(CALL, &data, opened);
    let n = calls.len();
    let bad = calls
        .iter()
        .filter(|made| made.status != "ok" || made.refused)
        .count();

    // The receipt counts the calls, or says how many of them failed.
    let receipt: Vec<String> = step.receipt.iter().map(Receipt::text).collect();
    match (n, bad) {
        (0, _) => assert!(receipt.is_empty() && step.failed.is_none()),
        (n, 0) => {
            assert_eq!(receipt, [heiko_ui_plugin::step::counted(n, "call")]);
            assert_eq!(step.failed, None);
        }
        (n, bad) => {
            assert!(receipt.is_empty(), "{receipt:?}");
            assert_eq!(step.failed, Some(format!("{bad} of {n} failed")));
        }
    }

    // Open, each call is in the card once, in order, as it went.
    let Some(Body::Calls {
        calls: listed,
        open: shown,
        key,
        after,
        actions,
        foot,
    }) = &step.body
    else {
        panic!("not a card of calls");
    };
    let ids: Vec<String> = listed.iter().map(|call| call.id.clone()).collect();
    let expected: Vec<String> =
        (1..=n).map(|at| format!("{CALL}/{at}")).collect();
    assert_eq!(ids, expected);
    for (call, made) in listed.iter().zip(&calls) {
        assert_eq!(call.tool, made.tool);
        assert_eq!(call.went.bad(), made.status != "ok" || made.refused);
        if made.refused {
            assert!(matches!(call.went, Went::Refused { .. }));
        }
    }
    assert_eq!(foot, &["35 ms"]);

    // Closed, the row is all there is: its body folds under it, open
    // only as the plugin's UI state says, and nothing under its calls
    // shows until a button opens it.
    assert!(step.body.as_ref().unwrap().folds() && !step.lineless);
    assert_eq!(*shown, open);
    assert_eq!(key, &open_key(&calls_key(CALL)));
    let printed = own
        .as_deref()
        .is_some_and(|own| own.lines().next().is_some());
    assert_eq!(
        after.iter().any(|body| matches!(body, Body::Code { .. })),
        code_open
    );
    assert_eq!(
        after.iter().any(|body| matches!(body, Body::Output { .. })),
        printed_open && printed
    );
    let labels: Vec<&str> = actions
        .iter()
        .filter_map(|action| match action {
            Node::Button { label, action, .. } if action == OPEN => {
                Some(label.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(labels.len(), 1 + usize::from(printed), "{labels:?}");

    // No raw field of a result anywhere it draws.
    for text in drawn(&step) {
        for raw in RAW {
            assert!(!text.contains(raw), "{raw} drawn in {text:?}");
        }
    }
}

/// The demo's script (the board `Folded`): four calls, all fine, each
/// value given back, so nothing printed of its own.
#[test]
fn the_demos_script_is_one_row_of_four_calls() {
    let made = |tool, path: &str| Made {
        tool,
        status: "ok",
        refused: false,
        path: path.into(),
    };
    let mut data = finished(
        &[
            made("read", "README.md"),
            made("read", "Cargo.toml"),
            made("ls", "docs"),
            made("vcs_status", ""),
        ],
        None,
        35,
    );
    // vcs_status takes no arguments.
    let details = data.result.as_mut().unwrap().details.as_mut().unwrap();
    details["calls"][3]["args"] = json!("{}");
    let step = ui::step(CALL, &data, Opened::default());
    assert_eq!(step.subject.as_deref(), Some("read ×2, ls, vcs_status"));
    assert_eq!(step.receipt, [Receipt::count(4, "call")]);
    assert_eq!(step.failed, None);
    let Some(Body::Calls {
        calls,
        open,
        after,
        foot,
        actions,
        ..
    }) = &step.body
    else {
        panic!("not a card of calls");
    };
    let rows: Vec<(&str, &str)> = calls
        .iter()
        .map(|call| (call.tool.as_str(), call.subject.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            ("read", "README.md"),
            ("read", "Cargo.toml"),
            ("ls", "docs"),
            ("vcs_status", "")
        ]
    );
    assert!(calls.iter().all(|call| call.went == Went::Done));
    // Closed until the person opens it.
    assert!(!open);
    // Each read's row is drawn from what it returned.
    assert!(calls[0].result.as_ref().is_some_and(|result| {
        result.text == "a\nb\nc" && result.details.is_some()
    }));
    assert!(after.is_empty());
    assert_eq!(foot, &["35 ms"]);
    assert_eq!(
        actions,
        &[Node::Button {
            label: "Show the script".into(),
            action: OPEN.into(),
            args: json!({ "key": open_key(&code_key(CALL)), "open": true }),
            kind: heiko_ui_plugin::tree::Kind::Ghost,
            icon: None,
            size: heiko_ui_plugin::tree::ButtonSize::Small,
            wide: false,
        }]
    );
}

/// What the script printed of its own is behind its button, as plain
/// lines, and never the values its calls returned.
#[test]
fn what_it_printed_shows_behind_its_button() {
    let read = Made {
        tool: "read",
        status: "ok",
        refused: false,
        path: "a".into(),
    };
    let data = finished(&[read], Some("found 2\nsee a"), 1500);
    let step = ui::step(
        CALL,
        &data,
        Opened {
            printed: true,
            ..Opened::default()
        },
    );
    let Some(Body::Calls {
        after,
        foot,
        actions,
        ..
    }) = &step.body
    else {
        panic!("not a card of calls");
    };
    assert_eq!(foot, &["1.5 s"]);
    assert!(matches!(&after[..], [Body::Output { lines, .. }]
        if lines == &["found 2", "see a"]));
    let Node::Button { label, args, .. } = &actions[0] else {
        panic!("not a button");
    };
    assert_eq!(label, "Hide what it printed");
    assert_eq!(
        args,
        &json!({ "key": open_key(&printed_key(CALL)), "open": false })
    );
}

/// A whole number that went through Luau as a float, and keys in
/// another order, are the same value.
#[test]
fn a_value_back_from_luau_has_the_same_digest() {
    assert_eq!(
        digest(&json!({ "a": 1, "b": [2, { "c": 3 }] })),
        digest(&json!({ "b": [2.0, { "c": 3.0 }], "a": 1.0 }))
    );
    assert_ne!(digest(&json!({ "a": 1 })), digest(&json!({ "a": 1.5 })));
}
