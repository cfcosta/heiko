//! Owner-local app snapshots through the real app and program tools.
use heiko_agents::{AgentAction, DeliveryControl, NoticeKind, Settings};
use heiko_testing::block_on_io;
use serde_json::{Value, json};

use super::{Fixture, QUIET, call_as, common, heard_data, script};

fn customers() -> Fixture {
    let f = Fixture::with(QUIET);
    script::<Value>(
        &f,
        "greet",
        r#"
local example = tools.skill_example({name="heiko-apps", example="customers"})
local draft = tools.workspace_read({app="customers"})
draft.files = example.files
return tools.app_publish(tools.workspace_save(draft).revision).target
"#,
    );
    f
}

fn add_customer(f: &Fixture, company: &str, date: &str) {
    let fields =
        format!("{{company={}, date={}}}", json!(company), json!(date));
    script::<Value>(
        f,
        "greet",
        &format!(
            r#"
local app = tools.app_read({{app="customers"}}).app
local editor = tools.app_press({{target=app.target, page=1, button=1}})
return tools.app_press({{target=editor.target, page=1, button=1, fields={fields}}}).target
"#
        ),
    );
}

fn with_follow_ups() -> Fixture {
    let f = customers();
    script::<Value>(
        &f,
        "greet",
        r#"
local example = tools.skill_example({name="heiko-agents",example="due-follow-ups"})
local draft = tools.workspace_read({})
draft.files = example.files
local change = tools.workspace_save(draft).revision
tools.program_test(change)
return tools.program_publish(change)
"#,
    );
    f
}

const ONE_DUE: &str =
    "1 customer needs a follow-up. Open Customers and choose Follow-ups.";

#[test]
fn the_starter_command_and_customer_reminder_work_together() {
    let f = customers();
    script::<Value>(
        &f,
        "greet",
        r#"
local starter = tools.workspace_read({})
starter.files = tools.program_guide({}).example
tools.program_publish(tools.workspace_save(starter).revision)
local draft = tools.workspace_read({})
local files = draft.files
local poll = tools.skill_example({name = "heiko-agents", example = "due-follow-ups"}).files
files["programs/due-follow-ups.luau"] = poll["programs/follow-up-reminder.luau"]
files["tests/follow-ups.luau"] = assert(poll["tests/follow-ups.luau"])
files["agent.luau"] = files["agent.luau"]:gsub("triggers = {", 'triggers = { followup = require("due-follow-ups"),', 1)
local saved = tools.workspace_save(draft)
tools.program_test(saved.revision)
return tools.program_publish(saved.revision)
"#,
    );
    add_customer(&f, "Orbit", "2026-10-12");
    f.tick();
    let agent = f.agent();
    assert!(agent.commands().any(|(name, _)| name == "followup"));
    assert_eq!(agent.notices[0].text.as_str(), ONE_DUE);
    assert!(f.turns().is_empty());
}

#[test]
fn a_quiet_first_poll_leaves_room_for_a_follow_up_later_today() {
    let f = with_follow_ups();
    let writes = f.agents.kept_writes();
    f.tick();
    assert_eq!(f.agents.kept_writes(), writes);
    assert_eq!(
        f.trigger("followup").next(),
        Some(super::MONDAY_EIGHT + 900)
    );
    assert_eq!(f.trigger("followup").error(), None);
    assert!(f.agent().notices.is_empty());
    assert_eq!(f.agent().queued, 0);
    assert!(f.turns().is_empty());

    add_customer(&f, "Orbit", "2026-10-12");
    f.clock.advance(900);
    f.tick();
    assert_eq!(f.agents.kept_writes(), writes + 1);
    let agent = f.agent();
    assert_eq!(agent.notices.len(), 1);
    assert_eq!(agent.notices[0].text.as_str(), ONE_DUE);
    f.clock.advance(900);
    f.tick();
    assert_eq!(f.agents.kept_writes(), writes + 1);
    assert_eq!(
        f.trigger("followup").next(),
        Some(super::MONDAY_EIGHT + 2700)
    );
    assert_eq!(f.agent().notices, agent.notices);
    assert_eq!(agent.queued, 0);
    assert!(f.turns().is_empty());
}

#[test]
fn follow_ups_remind_once_per_day_even_after_dismissal_and_restart() {
    let mut f = with_follow_ups();
    add_customer(&f, "Orbit", "2026-10-12");
    add_customer(&f, "Luna", "2026-10-13");
    let agent = f.id();
    f.tick();
    let notices = f.agent().notices;
    assert_eq!(notices.len(), 1);
    assert!(matches!(notices[0].kind, NoticeKind::Reminder { .. }));
    assert_eq!(notices[0].text.as_str(), ONE_DUE);
    block_on_io(
        f.agents
            .act(AgentAction::Dismiss(notices[0].id).for_agent(agent)),
    )
    .unwrap();

    f.agents = f.restarted();
    f.clock.advance(900);
    f.tick();
    assert_eq!(f.trigger("followup").error(), None);
    assert!(f.agent().notices.is_empty());

    block_on_io(
        f.agents.act(
            AgentAction::Delivery(DeliveryControl::Pause).for_agent(agent),
        ),
    )
    .unwrap();
    f.clock.advance(86400);
    f.tick();
    assert!(f.agent().notices.is_empty());
    block_on_io(
        f.agents.act(
            AgentAction::Delivery(DeliveryControl::Resume).for_agent(agent),
        ),
    )
    .unwrap();
    f.clock.advance(900);
    f.tick();
    let notices = f.agent().notices;
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0].text.as_str(),
        "2 customers need a follow-up. Open Customers and choose Follow-ups."
    );
    assert_eq!(f.agent().queued, 0);
    assert!(f.turns().is_empty());
    assert!(f.host.called.lock().unwrap().is_empty());
}

#[test]
fn program_tests_require_one_poll_source_and_a_published_app() {
    let f = customers();
    block_on_io(common::register(
        &f.agents,
        "other",
        QUIET,
        Settings::default(),
    ));
    let test = |owner, poll: &str, mode: &str| {
        let source = format!(
            r#"
return require("heiko").agent {{triggers={{watch={{every="15m", poll={{{poll}}}, {mode}}}}}}}
"#
        );
        let revision: Value = script(
            &f,
            owner,
            &format!(
                r#"local draft = tools.workspace_read({{}})
            draft.files = {{["agent.luau"]={}}}
            return tools.workspace_save(draft).revision"#,
                json!(source)
            ),
        );
        call_as(&f, owner, "program_test", revision)
    };
    let app = "app='customers'";
    let notify = "notify=function(snapshot) return nil end";
    test("greet", app, notify).unwrap();
    // Apps belong to no agent, so any program can watch one.
    test("other", app, notify).unwrap();
    for (poll, mode) in [
        ("app='missing'", notify),
        ("app='customers', owner='other'", notify),
        (
            "app='customers', tool='mcp__github__list_pull_requests'",
            notify,
        ),
        (app, "notify=function() end, key='id'"),
        (
            app,
            "notify=function() end, key='id', items=function(s) return s.data.records end",
        ),
        (app, "items=function(s) return s.data.records end"),
    ] {
        assert!(test("greet", poll, mode).is_err(), "{poll}, {mode}");
    }
}

#[test]
fn testing_and_publishing_probe_the_current_app_without_changing_the_live_poll()
{
    let f = with_follow_ups();
    f.tick();
    let program =
        || script::<Value>(&f, "greet", "return tools.program_read({})");
    let active = program();
    let triggers = f.agent().triggers;
    let changes = [
        ("notify=inspect", "notice", "nil"),
        ("items=inspect, key='id'", "poll", "{}"),
    ].map(|(mode, method, empty)| {
        let source = format!(r#"
local function inspect(snapshot)
    for _, row in snapshot.data.records do assert(row.missing.name) end
    return {empty}
end
return require("heiko").agent {{triggers={{review={{every="15m", poll={{app="customers"}}, {mode}}}}}}}
"#);
        let test = format!(r#"
local t = require("heiko").test
t.case("empty list", function()
    t.equal(t.agent({{}}):{method}("review", {{data={{records={{}}}}}}), {empty})
end)
"#);
        let files = json!({"agent.luau":source,"tests/empty.luau":test});
        let revision = block_on_io(common::save(&f.agents, f.id(), None, &files)).unwrap();
        call_as(&f, "greet", "program_test", revision).unwrap();
        files
    });

    // Both candidates still pass their own tests after a real record arrives.
    add_customer(&f, "Orbit", "2026-10-12");
    let writes = f.agents.kept_writes();
    for files in changes {
        let change =
            block_on_io(common::save(&f.agents, f.id(), None, &files)).unwrap();
        for tool in ["program_test", "program_publish"] {
            let why = call_as(&f, "greet", tool, change.clone()).unwrap_err();
            assert!(
                why.contains("review") && why.contains("customers"),
                "{why}"
            );
        }
    }
    assert_eq!(program(), active);
    assert_eq!(f.agents.kept_writes(), writes);
    let agent = f.agent();
    assert_eq!(agent.triggers, triggers);
    assert!(agent.notices.is_empty());
    assert_eq!(agent.queued, 0);
    assert!(f.turns().is_empty());
}

#[test]
fn an_app_poll_can_wake_on_just_the_new_records_after_its_baseline() {
    let f = customers();
    add_customer(&f, "Orbit", "2026-10-12");
    script::<Value>(
        &f,
        "greet",
        r#"
local source = [[
return require("heiko").agent {
    triggers = {
        added = {every="15m", poll={app="customers"}, key="id", items=function(snapshot)
            assert(snapshot.today == "2026-10-12")
            for name in snapshot do assert(name == "today" or name == "data") end
            local rows = {}
            for _, record in snapshot.data.records do
                table.insert(rows, {id=record.id, company=record.company})
            end
            return rows
        end},
    },
}
]]
local draft = tools.workspace_read({})
draft.files = {["agent.luau"]=source}
return tools.program_publish(tools.workspace_save(draft).revision)
"#,
    );
    f.tick();
    assert_eq!(f.trigger("added").error(), None);
    assert_eq!(f.agent().queued, 0);
    add_customer(&f, "Luna", "2026-10-13");
    f.clock.advance(900);
    f.tick();
    f.clock.advance(30);
    f.tick();
    let turns = f.turns();
    assert_eq!(turns.len(), 1);
    assert_eq!(
        heard_data(&turns[0]),
        [("added".to_owned(), json!({"id":2, "company":"Luna"}))]
    );
}
