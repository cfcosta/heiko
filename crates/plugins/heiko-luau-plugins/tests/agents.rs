//! The `heiko` module's half for agents (ADR 0037): what an agent's
//! `agent.luau` declares, and its tests, run by the runtime Luau
//! plugins share.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{sync::Arc, time::Duration};

use heiko_luau_plugins::runtime::{Files, evaluate, run_tests};
use heiko_ui_plugin::agents::authored::{Entry, Program};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

const TRIAGE: &str = r#"
local heiko = require("heiko")

return heiko.agent { triggers = {
    pull_requests = {
      poll = { tool = "mcp__github__list_pull_requests", args = { state = "open" } },
      every = "10m",
      key = function(pr) return pr.number end,
    },
    releases = {
      poll = { tool = "mcp__github__releases" },
      every = "1h",
      key = "id",
    },
    ci_status = { mcp = { server = "ci", uri = "ci://heiko-agent/main" } },
    evening = { at = "18:00", days = { "Mon", "Fri" } },
    hourly = { every = "1h" },
    triage = { command = "pr-triage", hint = "<number>" },
    inbox = { message = true },
  },
}
"#;

fn agent(source: &str) -> Files {
    Files {
        root: Program::ROOT,
        source: source.into(),
        ..Files::named("pr-triage")
    }
}

async fn describe(files: &Files) -> Result<Value, String> {
    let modules = Arc::new(files.modules()?);
    evaluate(
        "pr-triage",
        modules,
        "local heiko = require(\"heiko\")\n\
         return heiko._describe_agent(require(\"agent\"))\n"
            .into(),
        Duration::from_secs(2),
        CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn an_agent_declares_what_wakes_it() {
    let described = describe(&agent(TRIAGE)).await.unwrap();
    assert_eq!(
        described["triggers"],
        json!([
            { "name": "ci_status", "kind": { "kind": "mcp", "server": "ci", "uri": "ci://heiko-agent/main" } },
            { "name": "evening", "kind": { "kind": "schedule", "cadence": "daily_at", "at": "18:00", "days": ["Mon", "Fri"] } },
            { "name": "hourly", "kind": { "kind": "schedule", "cadence": "every", "every": "1h" } },
            { "name": "inbox", "kind": { "kind": "message" } },
            { "name": "pull_requests", "kind": {
                "kind": "poll", "action":"wake", "every": "10m",
                "poll": {"tool": {"name": "mcp__github__list_pull_requests", "args": { "state": "open" }}},
            } },
            { "name": "releases", "kind": {
                "kind":"poll", "action":"wake", "every":"1h",
                "poll":{"tool":{"name":"mcp__github__releases","args":{}}}
            } },
            { "name": "triage", "kind": { "kind": "command", "command": "pr-triage", "hint": "<number>" } },
        ])
    );
}

#[tokio::test]
async fn a_trigger_that_is_not_one_says_why() {
    let cases = [
        ("{ every = \"1h\", at = \"09:00\" }", "not both"),
        ("{ every = \"1h\", command = \"x\" }", "must be one of"),
        ("{}", "must be one of"),
        (r#"{ command = "followup:milo" }"#, "must start with"),
        (r#"{ command = "/followup" }"#, "must start with"),
        (r#"{ command = "follow up" }"#, "must start with"),
        (
            r#"{ command = "followup" }, u = { command = "followup" }"#,
            "same command",
        ),
        ("{ poll = { tool = \"t\" }, every = \"1m\" }", "needs `key`"),
        (
            "{ poll = { tool = \"t\" }, every = \"1m\", key = 1 }",
            "needs `key`",
        ),
        (
            "{ poll = { tool = \"t\", args = 1 }, every = \"1m\", key = \"id\" }",
            "`args` is a table",
        ),
        (
            "{ poll = { http = {} }, every = \"1m\", key = \"id\" }",
            "choose one poll source",
        ),
        (
            "{ poll = { tool = \"t\" }, every = \"1m\", key = \"id\", items = 1 }",
            "`items` is a function",
        ),
        ("{ at = \"09:00\", days = { \"Funday\" } }", "not a day"),
        (
            r#"{ stream = { sse = "https://u" }, parse = print }"#,
            "must be one of",
        ),
    ];
    for (trigger, why) in cases {
        let source = format!(
            "local heiko = require(\"heiko\")\n\
             return heiko.agent {{ triggers = {{ t = {trigger} }} }}\n"
        );
        let error = describe(&agent(&source)).await.unwrap_err();
        assert!(error.contains(why), "{trigger}: {error}");
    }
    let named = "local heiko = require(\"heiko\")\n\
                 return heiko.agent { name = \"a\", triggers = {} }\n";
    let error = describe(&agent(named)).await.unwrap_err();
    assert!(error.contains("in Agent settings"), "{error}");
}

const TESTS: &str = r#"
local heiko = require("heiko")
local t = heiko.test

t.case("a poll fires only for keys it has not seen", function()
  local agent = t.agent { state = { pull_requests = { seen = { 412 } } } }
  local events = agent:poll("pull_requests", { { number = 412 }, { number = 413 } })
  t.equal(#events, 1)
  t.equal(events[1].id, "pull_requests:413")
end)

t.case("the first poll only records keys", function()
  local agent = t.agent {}
  t.equal(#agent:poll("releases", { { id = 1 }, { id = 2 } }), 0)
  t.equal(#agent:poll("releases", { { id = 2 }, { id = 3 } }), 1)
end)

t.case("it declares an evening schedule", function()
  local agent = t.agent {}
  t.equal(agent:describe().triggers[2].name, "evening")
end)

t.case("this one fails", function()
  t.equal(1, 2)
end)
"#;

#[tokio::test]
async fn an_agents_tests_run_against_a_fake_agent() {
    let mut files = agent(TRIAGE);
    files.tests.insert("triage".into(), TESTS.into());
    let modules = Arc::new(files.modules().unwrap());
    let results =
        run_tests("pr-triage", modules, &files, CancellationToken::new()).await;
    let outcome: Vec<(&str, bool)> = results
        .iter()
        .map(|result| (result.name.as_str(), result.passed))
        .collect();
    assert_eq!(
        outcome,
        [
            ("a poll fires only for keys it has not seen", true),
            ("the first poll only records keys", true),
            ("it declares an evening schedule", true),
            ("this one fails", false),
        ],
        "{results:?}"
    );
}

async fn poll_items(
    source: &str,
    name: &str,
    result: Value,
) -> Result<Value, String> {
    let modules = Arc::new(agent(source).modules()?);
    let script = format!(
        "local heiko = require(\"heiko\")\n\
         return heiko._poll_items(require(\"agent\"), {name:?}, json.decode({result:?}))\n",
        result = result.to_string(),
    );
    evaluate(
        "pr-triage",
        modules,
        script,
        Duration::from_secs(2),
        CancellationToken::new(),
    )
    .await
}

#[tokio::test]
async fn a_poll_s_items_carry_their_keys_as_text() {
    let found = poll_items(
        TRIAGE,
        "pull_requests",
        json!([{ "number": 412 }, { "title": "no number" }, { "number": 413 }]),
    )
    .await
    .unwrap();
    assert_eq!(
        found,
        json!([
            { "key": "412", "item": { "number": 412 } },
            { "key": "413", "item": { "number": 413 } },
        ])
    );
    let none = poll_items(TRIAGE, "releases", json!([])).await.unwrap();
    assert_eq!(none, json!([]));
}

#[tokio::test]
async fn a_poll_s_items_may_be_picked_from_its_result() {
    let source = r#"
local heiko = require("heiko")
return heiko.agent { triggers = {
    issues = {
      poll = { tool = "mcp__github__issues" },
      every = "1h",
      key = "id",
      items = function(result) return result.items end,
    },
  },
}
"#;
    let found =
        poll_items(source, "issues", json!({ "items": [{ "id": "a" }] }))
            .await
            .unwrap();
    assert_eq!(found, json!([{ "key": "a", "item": { "id": "a" } }]));
    let wrong = poll_items(source, "issues", json!({ "items": 3 }))
        .await
        .unwrap_err();
    assert!(wrong.contains("a list"), "{wrong}");
}
