//! Real program tools and poll delivery against a local, revocable GitHub grant.
use std::sync::atomic::Ordering;

use serde_json::{Value, json};

use super::{Fixture, QUIET, call, github, heard_data, script};

#[test]
fn a_pr_notice_checks_access_on_edit_and_each_read_even_after_restart() {
    let mut f = Fixture::with(QUIET);
    let change: Value = script(
        &f,
        "greet",
        r#"
local example = tools.skill_example({name="heiko-agents", example="pr-checks"})
return {base=tools.program_read({}).version, files=example.files}
"#,
    );
    let forge = &f.host.conversation.github;
    forge
        .lock()
        .unwrap()
        .grants
        .push("acme/other".parse().unwrap());
    for tool in ["program_test", "program_publish"] {
        let why = call(&f, tool, change.clone()).unwrap_err();
        assert!(why.contains("acme/widgets"), "{why}");
    }
    f.host.conversation.no_chat.store(true, Ordering::SeqCst);
    {
        let mut forge = forge.lock().unwrap();
        forge.grants.push("acme/widgets".parse().unwrap());
        forge.answer = json!({"repo":"acme/widgets", "number":42, "state":"open", "head_sha":"abc", "checks":"failed"});
    }
    call(&f, "program_test", change.clone()).unwrap();
    call(&f, "program_publish", change).unwrap();
    f.agents = f.restarted();
    {
        let forge = forge.lock().unwrap();
        assert_eq!(forge.checks, 4);
        assert!(forge.reads.is_empty());
    }
    f.tick();
    let notices = f.agent().notices;
    assert_eq!(
        notices[0].text.as_str(),
        "Checks failed for acme/widgets#42."
    );
    {
        let mut forge = forge.lock().unwrap();
        assert_eq!(forge.reads[0].kind, github::Kind::Pull);
        assert_eq!(forge.reads[0].number.get(), 42);
        forge.grants.clear();
        forge.answer["checks"] = json!("passed");
    }
    f.clock.advance(900);
    f.tick();
    assert_eq!(f.trigger("checks").error(), Some("GitHub read revoked"));
    assert_eq!(f.agent().notices, notices);
    forge
        .lock()
        .unwrap()
        .grants
        .push("acme/widgets".parse().unwrap());
    f.clock.advance(900);
    f.tick();
    assert_eq!(f.trigger("checks").error(), None);
    assert_eq!(
        f.agent().notices[0].text.as_str(),
        "Checks passed for acme/widgets#42."
    );
    assert!(f.turns().is_empty());
}

#[test]
fn an_issue_snapshot_primes_then_wakes_on_a_new_state() {
    let f = Fixture::with(QUIET);
    let forge = &f.host.conversation.github;
    {
        let mut forge = forge.lock().unwrap();
        forge.grants.push("acme/widgets".parse().unwrap());
        forge.answer =
            json!({"number":7, "state":"open", "body":"private text"});
    }
    script::<Value>(
        &f,
        "greet",
        r#"
local source = [[
return require("heiko").agent {triggers={
    changed = {
        every="15m", poll={github={repo="acme/widgets",kind="issue",number=7}},
        key="state", items=function(issue)
            return {{state=issue.state, number=issue.number}}
        end,
    },
}}
]]
return tools.program_publish({base=tools.program_read({}).version, files={["agent.luau"]=source}})
"#,
    );
    f.tick();
    assert_eq!(f.agent().queued, 0);
    {
        let mut forge = forge.lock().unwrap();
        assert_eq!(forge.reads[0].kind, github::Kind::Issue);
        assert_eq!(forge.reads[0].number.get(), 7);
        forge.answer["state"] = json!("closed");
    }
    f.clock.advance(900);
    f.tick();
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard_data(&turns[0]),
        [("changed".to_owned(), json!({"state":"closed", "number":7}))]
    );
}

#[test]
fn malformed_github_requests_fail_before_grant_lookup() {
    let f = Fixture::with(QUIET);
    for request in [
        "repo='acme/widgets', kind='pull', number=0",
        "repo='acme/widgets', kind='merge', number=42",
        "repo='acme/widgets', kind='issue', number=42, token='extra'",
        "repo='invalid', kind='pull', number=42",
    ] {
        let source = format!(
            r#"
return require("heiko").agent {{triggers={{
    checks={{every="15m", poll={{github={{{request}}}}}, notify=function() return nil end}},
}}}}
"#
        );
        call(&f, "program_test", json!({"files":{"agent.luau":source}}))
            .unwrap_err();
    }
    assert_eq!(f.host.conversation.github.lock().unwrap().checks, 0);
}
