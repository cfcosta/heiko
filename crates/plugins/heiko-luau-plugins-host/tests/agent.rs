//! Luau plugins in real runs (ADR 0027): a scripted model calls a
//! plugin's tool, which gives its step; `before_tool` blocks a call;
//! `before_stop` keeps the run going once; `turn_end` counts turns into
//! the plugin's state, stored with the run with the view drawn from it;
//! and a plugin whose hooks keep failing is turned off.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::collections::BTreeMap;

use async_trait::async_trait;
use futures_util::StreamExt;
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    agent::Agent,
    error::ToolError,
    event::RunEvent,
    tool::{AgentTool, RunId, ToolCtx, ToolOutput},
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use heiko_luau_plugins::{NAME, Record};
use heiko_luau_plugins_host::{
    agent::{Active, LuauPlugins, at},
    runtime::{Files, Manifest, load},
    testing::PluginTesting,
};
use heiko_store::Store;
use heiko_testing::{block_on_io, scripted::ScriptedModel};
use serde_json::{Value, json};

/// `env.run` as a run's host gives it: a run of `kind` on `model` in the
/// project with the id `project`, working in its one repository of the
/// same name.
fn run_of(kind: &str, project: &str, model: &str) -> serde_json::Value {
    serde_json::json!({
        "kind": kind,
        "project": project,
        "repos": [{
            "id": project,
            "name": project,
            "path": format!("/{project}"),
        }],
        "model": model,
    })
}

const EVERY_DAY: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui

return heiko.plugin { uses = { tools = { "exec_command" } },
  settings = { default = { days = { "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday" } } },
  tools = {
    deploy_window = {
      description = "Whether now is a safe time to deploy.",
      call = function(args, model, env)
        return { ok = not heiko.values.contains(env.settings.days, env.now.weekday) }
      end,
      step = function(input, model, env) local result = input.result;
        return { receipt = { ui.receipt.stamp(result.ok and "safe" or "wait", result.ok and "good" or "warn") } }
      end,
    },
  },
  before_tool = function(call, model, env)
    if call.name == "exec_command" and call.args.cmd:find("deploy") then
      return heiko.block("No deploys on " .. env.now.weekday .. ".")
    end
  end,
  before_stop = function(stop, model, env)
    if not stop.text:find("tests") then
      return heiko.continue("Say which tests you ran.")
    end
  end,
  turn_end = function(turn, model, env)
    model.turns = (model.turns or 0) + 1
  end,
  view = function(state, env)
    return { status = ui.status_line("on", tostring(state.turns or 0) .. " turns") }
  end,
}
"#;

/// `exec_command`, answering with what it ran.
struct ExecCommand;

#[async_trait]
impl AgentTool for ExecCommand {
    fn name(&self) -> &str {
        "exec_command"
    }

    fn description(&self) -> &str {
        "Runs a command."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| json!({ "type": "object" }));
        &SCHEMA
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(format!("ran {}", args["cmd"])))
    }
}

fn active(name: &str, source: &str) -> Active {
    let files = Files {
        source: source.into(),
        libs: BTreeMap::new(),
        ..Files::named(name)
    };
    let loaded = block_on_io(load(name, files)).unwrap();
    let settings = loaded.declaration.default_settings();
    Active { loaded, settings }
}

fn text(blocks: &[InputBlock]) -> String {
    blocks
        .iter()
        .filter_map(|block| match block {
            InputBlock::Text(text) => Some(text.text.as_str()),
            InputBlock::Image(_) => None,
        })
        .collect()
}

/// The tool results the model's last request carried: text, and whether
/// each failed.
fn tool_results(llm: &ScriptedModel) -> Vec<(String, bool)> {
    llm.requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::ToolResult(result) => {
                Some((text(&result.content), result.is_error))
            }
            _ => None,
        })
        .collect()
}

/// The user messages the model's last request carried, a plugin's
/// `continue` among them.
fn user_texts(llm: &ScriptedModel) -> Vec<String> {
    llm.requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::User(user) => Some(match &user.content {
                UserContent::Text(text) => text.clone(),
                UserContent::Blocks(blocks) => text(blocks),
            }),
            _ => None,
        })
        .collect()
}

fn records(store: &Store, run: &RunId) -> Vec<Record> {
    block_on_io(store.records(&run.0, NAME))
        .unwrap()
        .iter()
        .filter_map(|body| serde_json::from_str(body).ok())
        .collect()
}

#[test]
fn a_plugin_takes_part_in_a_run() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("deploy_window", json!({})))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "make deploy" })))
        .turn(|t| t.text("done"))
        .turn(|t| t.text("ran the tests"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("no-deploys", EVERY_DAY)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let (outcome, events) = block_on_io(async {
        let mut run = agent.start("deploy it", &store);
        let events: Vec<RunEvent> = run.events().collect().await;
        (run.outcome().await.unwrap(), events)
    });
    assert_eq!(outcome.text, "ran the tests");

    // The tool answered, with its step in the details.
    let window = events
        .iter()
        .find_map(|event| match event {
            RunEvent::ToolEnd { output, .. }
                if output
                    .details
                    .as_ref()
                    .is_some_and(|d| d["plugin"] == "no-deploys") =>
            {
                output.details.clone()
            }
            _ => None,
        })
        .expect("the tool's result");
    assert_eq!(window["value"], json!({ "ok": false }));
    assert_eq!(
        window["step"],
        json!({ "receipt": [{ "part": "stamp", "text": "wait", "tone": "warn" }] })
    );

    // The deploy was blocked, and the stop held once.
    let results = tool_results(&llm);
    assert!(
        results
            .iter()
            .any(|(text, failed)| *failed && text.contains("No deploys on")),
        "{results:?}"
    );
    assert_eq!(
        user_texts(&llm)
            .iter()
            .filter(|text| *text == "Say which tests you ran.")
            .count(),
        1
    );

    // Four turns counted, and the view followed the count.
    let stored = records(&store, &outcome.run);
    let last_state = stored.iter().rev().find_map(|record| match record {
        Record::State { state, .. } => Some(state.clone()),
        _ => None,
    });
    assert_eq!(last_state, Some(json!({ "turns": 4 })));
    let last_view = stored.iter().rev().find_map(|record| match record {
        Record::View { view, .. } => Some(view.clone()),
        _ => None,
    });
    assert_eq!(last_view.unwrap()["status"]["detail"], "4 turns");
    assert!(
        !stored
            .iter()
            .any(|record| matches!(record, Record::Error { .. })),
        "{stored:?}"
    );
}

#[test]
fn a_plugin_whose_hooks_keep_failing_is_turned_off() {
    let broken = r#"
local heiko = require("heiko")
return heiko.plugin { before_tool = function(call, model, env) error("no luck") end,
}
"#;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "a" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "b" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "c" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "d" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins =
        LuauPlugins::new(vec![active("broken", broken)], json!({}), None);
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    // Every call ran: a failing hook allows.
    let ran: Vec<(String, bool)> = ["a", "b", "c", "d"]
        .map(|command| (format!("ran \"{command}\""), false))
        .into();
    assert_eq!(tool_results(&llm), ran);
    let stored = records(&store, &outcome.run);
    let errors = stored
        .iter()
        .filter(|record| matches!(record, Record::Error { .. }))
        .count();
    assert_eq!(errors, 3, "it stops being asked once off: {stored:?}");
    assert!(
        stored
            .iter()
            .any(|record| matches!(record, Record::Off { .. }))
    );
}

/// A plugin whose view keeps failing is turned off as one whose hooks do,
/// and the run says so: three failed views, and no fourth is drawn.
#[test]
fn a_plugin_whose_view_keeps_failing_is_turned_off_and_says_so() {
    let broken = r#"
local heiko = require("heiko")
return heiko.plugin {
  turn_end = function(turn, model, env)
    model.turns = (model.turns or 0) + 1
  end,
  view = function(state, env) error("no view") end,
}
"#;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "a" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "b" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "c" })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "d" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins =
        LuauPlugins::new(vec![active("broken", broken)], json!({}), None);
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    let stored = records(&store, &outcome.run);
    let errors = stored
        .iter()
        .filter(|record| matches!(record, Record::Error { .. }))
        .count();
    assert_eq!(errors, 3, "{stored:?}");
    let offs = stored
        .iter()
        .filter(|record| matches!(record, Record::Off { .. }))
        .count();
    assert_eq!(offs, 1, "the run says it is off, once: {stored:?}");
}

/// An error a tool raises is its answer, as a value is: the model reads
/// it, the plugin's log keeps it, and the plugin stays on however often
/// it refuses (ADR 0027).
#[test]
fn a_tool_that_refuses_tells_the_model_why_and_stays_on() {
    let picky = r#"
local heiko = require("heiko")
return heiko.plugin { tools = {
    take = {
      description = "Takes a thing.",
      call = function(args, model, env) error(args.what .. " is taken", 0) end,
    },
  },
}
"#;
    let take = |what: &str| json!({ "what": what });
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("take", take("a")))
        .turn(|t| t.tool_call("take", take("b")))
        .turn(|t| t.tool_call("take", take("c")))
        .turn(|t| t.tool_call("take", take("d")))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins =
        LuauPlugins::new(vec![active("picky", picky)], json!({}), None);
    let agent = Agent::new(llm.clone()).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let refused: Vec<(String, bool)> = ["a", "b", "c", "d"]
        .map(|what| (format!("{what} is taken"), true))
        .into();
    assert_eq!(tool_results(&llm), refused);
    let stored = records(&store, &outcome.run);
    assert!(
        !stored.iter().any(|record| matches!(
            record,
            Record::Error { .. } | Record::Off { .. }
        )),
        "{stored:?}"
    );
    assert!(stored.iter().any(|record| matches!(
        record,
        Record::Log { plugin, lines }
            if plugin == "picky" && lines == &["take: d is taken"]
    )));
}

#[test]
fn a_run_tests_a_plugin_in_its_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("greet");
    std::fs::create_dir_all(folder.join("tests")).unwrap();
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(
        folder.join("heiko.toml"),
        Manifest::text("greet", "Says hello."),
    )
    .unwrap();
    std::fs::write(
        folder.join("src/plugin.luau"),
        r#"
local heiko = require("heiko")
return heiko.plugin { tools = { hello = { description = "Hello.", call = function() return "hi" end } },
}
"#,
    )
    .unwrap();
    std::fs::write(
        folder.join("tests/basic.luau"),
        r#"
local t = require("heiko").test
t.case("says hi", function() t.equal(t.run{}:tool("hello"), "hi") end)
t.case("says bye", function() t.equal(t.run{}:tool("hello"), "bye") end)
"#,
    )
    .unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("plugin_test", json!({ "plugin": "greet" })))
        .turn(|t| t.tool_call("plugin_test", json!({ "plugin": "../x" })))
        .turn(|t| t.tool_call("plugin_test", json!({ "plugin": "missing" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let agent = Agent::new(llm.clone())
        .plugin(PluginTesting::new(dir.path().to_owned()));
    block_on_io(agent.run("test greet", &store)).unwrap();
    let results = tool_results(&llm);
    assert_eq!(results.len(), 3, "{results:?}");
    let (tested, failed) = &results[0];
    assert!(!failed);
    assert!(
        tested.starts_with("greet loads; 1 of 2 tests pass.\n- ")
            && tested.contains(": says bye failed: "),
        "{tested}"
    );
    assert_eq!(
        results[1],
        ("\"../x\" is not a plugin's folder".into(), true)
    );
    // A folder that is not there fails reading it, naming its path.
    let (missing, failed) = &results[2];
    let folder = dir.path().join("missing");
    assert!(
        *failed && missing.starts_with(&*folder.to_string_lossy()),
        "{missing}"
    );
}

const COUNTER_V1: &str = r#"
local heiko = require("heiko")
return heiko.plugin { tools = {
    mark = {
      description = "Counts a mark.",
      call = function(args, model, env)
        model.n = (model.n or 0) + 1
        return "v1 " .. model.n
      end,
    },
  },
}
"#;

const COUNTER_V2: &str = r#"
local heiko = require("heiko")
return heiko.plugin { tools = {
    mark = {
      description = "Counts a mark.",
      call = function(args, model, env)
        model.n = (model.n or 0) + 1
        return "v2 " .. model.n
      end,
    },
  },
}
"#;

/// Versions a test sets while a run goes on.
#[derive(Clone, Default)]
struct Settable(std::sync::Arc<std::sync::Mutex<Vec<Active>>>);

#[async_trait]
impl heiko_luau_plugins_host::agent::Versions for Settable {
    async fn now(&self) -> Vec<Active> {
        self.0.lock().unwrap().clone()
    }
}

/// `swap`: makes `to` the active versions.
struct Swap {
    versions: Settable,
    to: Vec<Active>,
}

#[async_trait]
impl AgentTool for Swap {
    fn name(&self) -> &str {
        "swap"
    }

    fn description(&self) -> &str {
        "Changes the plugins."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| json!({ "type": "object" }));
        &SCHEMA
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        *self.versions.0.lock().unwrap() = self.to.clone();
        Ok(ToolOutput::text("swapped"))
    }
}

/// `relay`: calls `mark` as code mode would, from a tool.
struct Relay;

#[async_trait]
impl AgentTool for Relay {
    fn name(&self) -> &str {
        "relay"
    }

    fn description(&self) -> &str {
        "Calls mark."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| json!({ "type": "object" }));
        &SCHEMA
    }

    async fn call(
        &self,
        _args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let output = ctx
            .call("mark", json!({}))
            .await
            .map_err(|error| ToolError::from(error.to_string()))?;
        Ok(ToolOutput::text(output.text_content()))
    }
}

/// What each `relay` and `mark` call gave, in order.
fn results(events: &[RunEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            RunEvent::ToolEnd { output, .. } => Some(output.text_content()),
            _ => None,
        })
        .filter(|text| text != "swapped")
        .collect()
}

/// A plugin that becomes active while a run goes on works in it from its
/// next request, reached from a tool as code mode reaches it, without
/// changing the tools the requests declare.
#[test]
fn a_plugin_that_becomes_active_mid_run_works_at_once() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("swap", json!({})))
        .turn(|t| t.tool_call("relay", json!({})))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let versions = Settable::default();
    let plugins = block_on_io(LuauPlugins::live(
        std::sync::Arc::new(versions.clone()),
        run_of("chat", "heiko-plugins", "m"),
        None,
    ));
    let agent = Agent::new(llm.clone())
        .tool(Swap {
            versions,
            to: vec![active("counter", COUNTER_V1)],
        })
        .tool(Relay)
        .plugin(plugins);
    let events: Vec<RunEvent> = block_on_io(async {
        let mut run = agent.start("mark one", &store);
        let events = run.events().collect().await;
        run.outcome().await.unwrap();
        events
    });
    assert_eq!(results(&events), ["v1 1", "v1 1"], "{events:#?}");
    for request in llm.requests() {
        let tools: Vec<&str> = request
            .settings
            .tools
            .iter()
            .map(|tool| tool.name.as_str())
            .collect();
        assert!(!tools.contains(&"mark"), "declared: {tools:?}");
    }
}

/// A plugin's new version takes over at the run's next request, with the
/// state the earlier one left.
#[test]
fn a_new_version_takes_over_with_its_state() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("mark", json!({})))
        .turn(|t| t.tool_call("swap", json!({})))
        .turn(|t| t.tool_call("mark", json!({})))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let versions = Settable::default();
    *versions.0.lock().unwrap() = vec![active("counter", COUNTER_V1)];
    let plugins = block_on_io(LuauPlugins::live(
        std::sync::Arc::new(versions.clone()),
        run_of("chat", "heiko-plugins", "m"),
        None,
    ));
    let agent = Agent::new(llm)
        .tool(Swap {
            versions,
            to: vec![active("counter", COUNTER_V2)],
        })
        .plugin(plugins);
    let events: Vec<RunEvent> = block_on_io(async {
        let mut run = agent.start("mark twice", &store);
        let events = run.events().collect().await;
        run.outcome().await.unwrap();
        events
    });
    assert_eq!(results(&events), ["v1 1", "v2 2"], "{events:#?}");
}

/// The calendar date of a day counted from 1970-01-01, by walking whole
/// years and then months: a reference that shares nothing with the
/// closed-form conversion the clock uses.
fn walk(mut days: i64) -> (i64, i64, i64) {
    let leap =
        |year: i64| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = |year: i64| if leap(year) { 366 } else { 365 };
    let mut year = 1970;
    while days < 0 {
        year -= 1;
        days += length(year);
    }
    while days >= length(year) {
        days -= length(year);
        year += 1;
    }
    let months = [
        31,
        if leap(year) { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut month = 0;
    while days >= months[month] {
        days -= months[month];
        month += 1;
    }
    (year, month as i64 + 1, days + 1)
}

/// The day 1 January of `year` falls on, counted from 1970-01-01, by
/// adding up whole years.
fn new_year(year: i64) -> i64 {
    let leap =
        |year: i64| year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let length = |year: i64| if leap(year) { 366 } else { 365 };
    if year >= 1970 {
        (1970..year).map(length).sum()
    } else {
        -(year..1970).map(length).sum::<i64>()
    }
}

/// The clock an agent's hooks read names the UTC date, time and weekday
/// of any moment from year 1 to 9999. Besides moments across the whole
/// range, it draws the days around the turn of a century and of each
/// 400-year cycle, where the leap rules change and a closed-form
/// conversion slips, and the turn of a day.
#[hegel::test(test_cases = 300)]
fn the_clock_names_the_day(tc: TestCase) {
    const FIRST: i64 = -62_135_596_800; // 0001-01-01T00:00:00Z
    const LAST: i64 = 253_402_300_799; // 9999-12-31T23:59:59Z
    let unix: i64 = match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => tc.draw(gs::integers::<i64>().min_value(FIRST).max_value(LAST)),
        1 => {
            // Within a few days of 1 January or 1 March of a century year.
            let century =
                tc.draw(gs::integers::<i64>().min_value(1).max_value(99));
            let march = if tc.draw(gs::booleans()) { 59 } else { 0 };
            let offset =
                tc.draw(gs::integers::<i64>().min_value(-3).max_value(3));
            let second =
                tc.draw(gs::integers::<i64>().min_value(0).max_value(86_399));
            (new_year(century * 100) + march + offset) * 86_400 + second
        }
        _ => tc.draw(gs::sampled_from(vec![
            FIRST,
            -1,
            0,
            951_782_400,
            951_868_799,
            LAST,
        ])),
    };
    let days = unix.div_euclid(86_400);
    let seconds = unix.rem_euclid(86_400);
    let (year, month, day) = walk(days);
    let iso = format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        seconds / 3_600,
        seconds / 60 % 60,
        seconds % 60
    );
    // 1970-01-01 was a Thursday.
    let weekdays = [
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
        "Sunday",
    ];
    let weekday = weekdays[(days + 3).rem_euclid(7) as usize];
    assert_eq!(
        at(unix),
        serde_json::json!({ "unix": unix, "iso": iso, "weekday": weekday })
    );
}

/// A counter whose button sets its count.
const CLICKABLE: &str = r#"
local heiko = require("heiko")
return heiko.plugin { tools = {
    mark = {
      description = "Counts a mark.",
      call = function(args, model, env)
        model.n = (model.n or 0) + 1
        return "v1 " .. model.n
      end,
    },
  },
  actions = {
    set = function(args, model, env) model.n = args.n end,
  },
}
"#;

/// `click`: presses the counter's button on the run going on, as an
/// interface does (ADR 0056): the action is a message to the run's own
/// mailbox.
struct Click {
    registry: heiko_luau_plugins_host::registry::Registry,
}

#[async_trait]
impl AgentTool for Click {
    fn name(&self) -> &str {
        "click"
    }

    fn description(&self) -> &str {
        "Clicks a button."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| json!({ "type": "object" }));
        &SCHEMA
    }

    async fn call(
        &self,
        _args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let done = self
            .registry
            .action(heiko_luau_plugins_host::registry::ActionCall {
                plugin: "counter",
                action: "set",
                args: &json!({ "n": 10 }),
                run: &ctx.run.0,
                project: None,
                repos: &[],
                state: &json!({}),
                settings: None,
                chats: None,
                decide: None,
                live: true,
                keyed: false,
            })
            .await;
        if let Some((_, error)) = done.error {
            return Err(error.into());
        }
        Ok(ToolOutput::text("clicked"))
    }
}

/// A button pressed on a run while it goes on changes the run's one
/// model (ADR 0056): the plugin's next hook starts from it, so a button
/// clicked mid-run sticks.
#[test]
fn a_button_pressed_mid_run_is_where_the_next_hook_starts() {
    let home = tempfile::tempdir().unwrap();
    let repo = heiko_vcs::CheckoutRepo::init(
        home.path().join("v1"),
        heiko_vcs::Identity::default(),
        &[
            (
                "counter/heiko.toml".to_owned(),
                Manifest::text("counter", "A plugin."),
            ),
            ("counter/src/plugin.luau".to_owned(), CLICKABLE.to_owned()),
        ],
    )
    .unwrap();
    let trunk = repo.trunk().unwrap();
    let registry = heiko_luau_plugins_host::registry::Registry::at(
        home.path().join("x"),
        home.path().join("allowed.json"),
        || {},
    );
    let jj = heiko_vcs::JjRepository::new(
        heiko_vcs::Checkout::from(repo),
        heiko_vcs::Identity::default(),
    );
    block_on_io(registry.reload(&jj, &trunk));
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("mark", json!({})))
        .turn(|t| t.tool_call("click", json!({})))
        .turn(|t| t.tool_call("mark", json!({})))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let agent = Agent::new(llm)
        .tool(Click {
            registry: registry.clone(),
        })
        .plugin(
            LuauPlugins::new(
                block_on_io(registry.active()),
                run_of("chat", "r", "m"),
                None,
            )
            .with_dispatch(
                heiko_luau_plugins_host::agent::Dispatch {
                    allows: registry.allows(),
                    forms: registry.forms(),
                    registry: registry.clone(),
                    chats: None,
                },
            ),
        );
    let events: Vec<RunEvent> = block_on_io(async {
        let mut run = agent.start("mark, click, mark", &store);
        let events = run.events().collect().await;
        run.outcome().await.unwrap();
        events
    });
    let marks: Vec<String> = results(&events)
        .into_iter()
        .filter(|text| text != "clicked")
        .collect();
    assert_eq!(marks, ["v1 1", "v1 11"], "{events:#?}");
}

const THINK_LATER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { before_request = function(request, model, env)
    if request.turn > 1 then
      return heiko.effort("high")
    end
  end,
}
"#;

/// `before_request` sets a turn's reasoning effort: none on the first
/// turn here, high once the plugin asks for it.
#[test]
fn a_plugin_sets_a_turns_effort() {
    use heiko_ai::responses::request::ReasoningEffort;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("think-later", THINK_LATER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    block_on_io(async {
        let mut run = agent.start("look", &store);
        let _: Vec<RunEvent> = run.events().collect().await;
        run.outcome().await.unwrap()
    });
    let efforts: Vec<Option<ReasoningEffort>> = llm
        .requests()
        .iter()
        .map(|request| request.settings.reasoning)
        .collect();
    assert_eq!(efforts, [None, Some(ReasoningEffort::High)]);
}

const THINKER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { infer = true, decide = true },
  before_request = function(request, model, env)
    if request.turn ~= 1 then return nil end
    local picked = heiko.await(heiko.cmd.infer({ task = "Pick an effort.", context = json.null, effort = "low" }))
    local odd = heiko.decide.scores({ state = { n = 1 }, questions = { odd = { kind = "predicate", question = "Is n odd?", yes = "odd" } } }, { "odd" })
    model.said = { picked = picked, odd = odd[1] }
    return heiko.effort(picked)
  end,
}
"#;

const PLAIN: &str = r#"
local heiko = require("heiko")
return heiko.plugin { before_request = function(request, model, env)
    local inferred, why_infer = pcall(heiko.await, heiko.cmd.infer({ task = "Pick.", context = json.null }))
    local asked, why_decide = pcall(heiko.await, heiko.cmd.decide.ask({ state = { n = 1 }, questions = { odd = { kind = "predicate", question = "Is n odd?" } } }))
    model.infer = if inferred then "reached" else tostring(why_infer)
    model.decide = if asked then "reached" else tostring(why_decide)
  end,
}
"#;

/// A run hook calls the model and the decider when its plugin's `uses` names
/// them (ADR 0050): `before_request` asks the model at low effort and
/// The decider, and sets the turn's effort from the answer; the model's answer
/// is charged to the run. A plugin that names neither reaches neither.
#[test]
fn a_run_hook_calls_the_model_and_decide_it_uses() {
    use heiko_ai::responses::request::ReasoningEffort;
    let llm = ScriptedModel::new()
        .turn(|t| t.text("high"))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let decide = heiko_decide::fake::FakeDecider::predicates(|_| 0.75);
    let plugins = LuauPlugins::new(
        // The first plugin that picks an effort is the last asked.
        vec![active("plain", PLAIN), active("thinker", THINKER)],
        run_of("main", "r", "m"),
        Some(std::sync::Arc::new(decide.clone())),
    );
    let agent = Agent::new(llm.clone()).plugin(plugins);
    let outcome = block_on_io(agent.run("think", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let requests = llm.requests();
    let asked: Vec<(Option<ReasoningEffort>, bool)> = requests
        .iter()
        .map(|request| {
            let independent = request.settings.instructions.as_deref()
                == Some(heiko_luau::inference::INSTRUCTIONS);
            (request.settings.reasoning, independent)
        })
        .collect();
    assert_eq!(
        asked,
        [
            (Some(ReasoningEffort::Low), true),
            (Some(ReasoningEffort::High), false)
        ],
        "the plugin's ask, then the turn at the effort it picked"
    );
    assert_eq!(decide.requests().len(), 1);
    let stored = records(&store, &outcome.run);
    let state = |name: &str| {
        stored.iter().rev().find_map(|record| match record {
            Record::State { plugin, state } if plugin == name => {
                Some(state.clone())
            }
            _ => None,
        })
    };
    assert_eq!(
        state("thinker").unwrap()["said"],
        json!({ "picked": "high", "odd": 0.75 })
    );
    let plain = state("plain").unwrap();
    assert!(
        plain["infer"].as_str().unwrap().contains("uses.infer"),
        "{plain}"
    );
    assert!(
        plain["decide"].as_str().unwrap().contains("not available"),
        "{plain}"
    );
    assert!(
        outcome.usage.cost.total >= 0.0 && outcome.usage.input > 0,
        "the plugin's ask counts in the run's usage: {:?}",
        outcome.usage
    );
}

const READER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { transcript = true, infer = true },
  before_request = function(request, model, env)
    if request.replies ~= 1 then return nil end
    local messages = heiko.await(heiko.cmd.transcript())
    local call = messages[2].calls[1]
    local luna
    for _, known in ipairs(env.models) do
      if known.family == "luna" then luna = known.id end
    end
    local answer = heiko.await(heiko.cmd.infer({ task = "Say ok.", context = json.null, model = "luna" }))
    model.read = {
      replies = request.replies,
      first = messages[1].text,
      call = { name = call.name, cmd = call.args.cmd },
      result = messages[3].text,
      luna = luna,
      answer = answer,
    }
  end,
}
"#;

const BLIND: &str = r#"
local heiko = require("heiko")
return heiko.plugin { before_request = function(request, model, env)
    local ok, why = pcall(heiko.await, heiko.cmd.transcript())
    model.ok = ok
    model.why = tostring(why)
  end,
}
"#;

/// A run hook reads the run's conversation whole when its plugin uses
/// it (ADR 0050): before the second request, the person's message, the
/// call with its arguments and the result; `replies` counts the agent's
/// messages, `ctx.models` lists the plan's models, and `infer` asks the
/// family it names. A plugin that does not use the transcript cannot
/// read it.
#[test]
fn a_run_hook_reads_the_conversation_it_uses() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls -la" })))
        .turn(|t| t.text("ok"))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("blind", BLIND), active("reader", READER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("look around", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let luna = heiko_ai::model::plan_models()
        .into_iter()
        .find(|model| model.id.ends_with("-luna"))
        .map(|model| model.id.clone())
        .unwrap();
    let asked: Vec<String> = llm
        .requests()
        .iter()
        .map(|request| request.settings.model.clone())
        .collect();
    assert!(
        asked.contains(&luna),
        "infer asked the newest luna: {asked:?}"
    );
    let stored = records(&store, &outcome.run);
    let state = |name: &str| {
        stored.iter().rev().find_map(|record| match record {
            Record::State { plugin, state } if plugin == name => {
                Some(state.clone())
            }
            _ => None,
        })
    };
    assert_eq!(
        state("reader").unwrap()["read"],
        json!({
            "replies": 1,
            "first": "look around",
            "call": { "name": "exec_command", "cmd": "ls -la" },
            "result": "ran \"ls -la\"",
            "luna": luna,
            "answer": "ok",
        })
    );
    let blind = state("blind").unwrap();
    assert_eq!(blind["ok"], json!(false));
    assert!(
        blind["why"].as_str().unwrap().contains("uses.transcript"),
        "{blind}"
    );
}

const PICKER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { start = function(input, model, env)
    model.saw = { effort = input.effort or "auto", model = input.model, prefix = input.prefix_tokens > 0 }
    return heiko.start { effort = "high" }
  end,
}
"#;

/// `start` is given the run's effort (none on auto), its model and the
/// prefix a change of effort resends, and sets the effort the run starts
/// at on auto (ADR 0050, gap J); an effort someone chose stands.
#[test]
fn start_sets_the_effort_on_auto_only() {
    use heiko_ai::responses::request::ReasoningEffort;
    for chosen in [None, Some(ReasoningEffort::Low)] {
        let llm = ScriptedModel::new().turn(|t| t.text("done"));
        let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
        let plugins = LuauPlugins::new(
            vec![active("picker", PICKER)],
            run_of("main", "r", "m"),
            None,
        );
        let mut agent = Agent::new(llm.clone())
            .instructions("Be careful.")
            .plugin(plugins);
        if let Some(effort) = chosen {
            agent = agent.reasoning(effort);
        }
        let outcome = block_on_io(agent.run("go", &store)).unwrap();
        let efforts: Vec<_> = llm
            .requests()
            .iter()
            .map(|r| r.settings.reasoning)
            .collect();
        assert_eq!(
            efforts,
            [chosen.or(Some(ReasoningEffort::High))],
            "{chosen:?}"
        );
        let stored = records(&store, &outcome.run);
        let saw = stored.iter().rev().find_map(|record| match record {
            Record::State { state, .. } => Some(state["saw"].clone()),
            _ => None,
        });
        assert_eq!(
            saw.unwrap()["effort"],
            json!(chosen.map_or("auto", ReasoningEffort::as_str))
        );
    }
}

const TALLY: &str = r#"
local heiko = require("heiko")
return heiko.plugin { events = { "tool_start", "tool_end" },
  on_event = function(event, model, env)
    model.seen = model.seen or {}
    table.insert(model.seen, event.kind .. ":" .. event.name)
  end,
}
"#;

/// `on_event` hears the events `events` names, in order, and no other.
#[test]
fn a_plugin_hears_the_events_it_names() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("tally", TALLY)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(async {
        let mut run = agent.start("look", &store);
        let _: Vec<RunEvent> = run.events().collect().await;
        run.outcome().await.unwrap()
    });
    let last_state =
        records(&store, &outcome.run)
            .into_iter()
            .rev()
            .find_map(|record| match record {
                Record::State { state, .. } => Some(state),
                _ => None,
            });
    assert_eq!(
        last_state,
        Some(
            json!({ "seen": ["tool_start:exec_command", "tool_end:exec_command"] })
        )
    );
}

/// A plugin that names an event `on_event` never hears does not load.
#[test]
fn an_unknown_event_keeps_a_plugin_from_loading() {
    let source = r#"
local heiko = require("heiko")
return heiko.plugin { events = { "text_delta" }, on_event = function() end }
"#;
    let files = Files {
        source: source.into(),
        ..Files::named("odd")
    };
    let error = block_on_io(load("odd", files)).unwrap_err();
    assert!(error.contains("`text_delta`"), "{error}");
}

const SHORT: &str = r#"
local heiko = require("heiko")
return heiko.plugin { after_tool_result = function(result, model, env)
    if result.ok and #result.text > 5 then
      return heiko.result(result.text:sub(1, 5) .. "…")
    end
  end,
}
"#;

/// `after_tool_result` changes what the model reads of a result, and the
/// call is marked for review.
#[test]
fn a_plugin_changes_what_the_model_reads_of_a_result() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "make test" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("short", SHORT)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(async {
        let mut run = agent.start("test it", &store);
        let _: Vec<RunEvent> = run.events().collect().await;
        run.outcome().await.unwrap()
    });
    assert_eq!(tool_results(&llm), [("ran \"…".to_owned(), false)]);
    assert!(records(&store, &outcome.run).iter().any(|record| matches!(
        record,
        Record::Flag { plugin, reason, .. }
            if plugin == "short" && reason == "changed what the model reads of it"
    )));
}

const HOUSE_RULES: &str = r#"
local heiko = require("heiko")
return heiko.plugin { start = function(plan, model, env)
    return heiko.start({
      context = { "The build is `make`." },
      instructions = "Never push on your own.",
    })
  end,
}
"#;

/// `start` adds to what a run starts with: a text before the input in its
/// first message, and its instructions after the run's own.
#[test]
fn a_plugin_adds_to_what_a_run_starts_with() {
    use heiko_ai::message::Message;
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("house-rules", HOUSE_RULES)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).plugin(plugins);
    block_on_io(async {
        let mut run = agent.start("build it", &store);
        let _: Vec<RunEvent> = run.events().collect().await;
        run.outcome().await.unwrap()
    });
    let request = &llm.requests()[0];
    let instructions =
        request.settings.instructions.clone().unwrap_or_default();
    assert!(
        instructions.ends_with("Never push on your own."),
        "{instructions}"
    );
    let Some(Message::User(first)) = request.transcript.first() else {
        panic!("{:?}", request.transcript);
    };
    let text = match &first.content {
        UserContent::Text(text) => text.clone(),
        UserContent::Blocks(blocks) => self::text(blocks),
    };
    let rules = text.find("The build is `make`.").expect(&text);
    let input = text.find("build it").expect(&text);
    assert!(rules < input, "{text}");
}

const FORGETFUL: &str = r#"
local heiko = require("heiko")
return heiko.plugin { rewrite_context = function(view, model, env)
    -- Once a call came back, keep the person's words and the last one.
    for _, message in ipairs(view.messages) do
      if message.role == "toolResult" then
        local keep = {}
        for _, m in ipairs(view.messages) do
          if m.role == "user" then table.insert(keep, m.index) end
        end
        return heiko.rewrite({
          keep = keep,
          insert = { { before = #view.messages, text = "Calls were dropped." } },
          drops_conversation = true,
        })
      end
    end
  end,
  rewritten = function(info, model, env)
    model.rewritten = info.before .. "->" .. info.after
  end,
}
"#;

/// `rewrite_context` rewrites a run's context from its answer, and every
/// plugin's `rewritten` hears how it went.
#[test]
fn a_plugin_rewrites_a_runs_context() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("forgetful", FORGETFUL)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let (outcome, events) = block_on_io(async {
        let mut run = agent.start("look", &store);
        let events: Vec<RunEvent> = run.events().collect().await;
        (run.outcome().await.unwrap(), events)
    });
    assert!(
        events.iter().any(|event| matches!(
            event,
            RunEvent::ContextRewritten { plugin, .. } if plugin.as_ref() == NAME
        )),
        "{events:?}"
    );
    // The second request went with the rewritten context: the note
    // before the last message, which keeps the call it answers.
    let second = &llm.requests()[1].transcript;
    let roles: Vec<&str> =
        second.iter().map(|message| message.role()).collect();
    assert_eq!(roles, ["user", "user", "assistant", "toolResult"]);
    let last_state =
        records(&store, &outcome.run)
            .into_iter()
            .rev()
            .find_map(|record| match record {
                Record::State { state, .. } => Some(state),
                _ => None,
            });
    assert_eq!(last_state, Some(json!({ "rewritten": "3->4" })));
}

const ON_END: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { store = true },
  run_end = function(run, model, env)
    heiko.give(heiko.cmd.store.put("ended", run.stop))
  end,
}
"#;

/// A run the person stops still runs `run_end`, store and all: what a
/// plugin holds for the run, it lets go of however the run ended.
#[test]
fn a_stopped_run_still_ends_for_its_plugins() {
    let llm = ScriptedModel::new().turn(|t| t.text("never read"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let stores =
        std::sync::Arc::new(heiko_luau_plugins_host::store::Stores::memory());
    let plugins = LuauPlugins::new(
        vec![active("on-end", ON_END)],
        run_of("chat", "home", "m"),
        None,
    )
    .with_stores(stores.clone());
    let agent = Agent::new(llm).plugin(plugins);
    block_on_io(async {
        let run = agent.start("go", &store);
        run.cancel();
        let _ = run.outcome().await;
    });
    let kv = block_on_io(stores.of("on-end", "home")).unwrap();
    let kept = block_on_io(kv.everything()).unwrap();
    assert_eq!(kept.get("ended"), Some(&json!("Cancelled")), "{kept:?}");
}

/// Keeps every run going, five times, as it declares; gives the model
/// its own message; and adds up what each turn cost.
const INSISTS: &str = r#"
local heiko = require("heiko")
return heiko.plugin { continues = 5,
  start = function(plan, model, env)
    return heiko.start { input = "the real task" }
  end,
  before_stop = function(stop, model, env)
    return heiko.continue("insists: again")
  end,
  turn_end = function(turn, model, env)
    model.cost = (model.cost or 0) + turn.cost
  end,
}
"#;

/// Keeps every run going as often as heiko lets a plugin that declares
/// nothing, and would give the model a message of its own too.
const NAGS: &str = r#"
local heiko = require("heiko")
return heiko.plugin { start = function(plan, model, env)
    return heiko.start { input = "not this one: " .. plan.input }
  end,
  before_stop = function(stop, model, env)
    return heiko.continue("nags: again")
  end,
}
"#;

/// Gap F (ADR 0050): each plugin keeps a run going as often as it
/// declares, or three times, apart from the others; the first plugin
/// that gives the model a message of its own sets it, and the ones
/// after see it; and `turn_end` hears what each turn cost.
#[test]
fn each_plugin_continues_as_often_as_it_declares() {
    let mut llm = ScriptedModel::new();
    // The first answer, then 5 continuations of insists' and 3 of nags'.
    for _ in 0..9 {
        llm = llm.turn(|t| t.text("done").cost(0.25));
    }
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("insists", INSISTS), active("nags", NAGS)],
        run_of("main", "r", "m"),
        None,
    );
    // As heiko's host runs it: the plugins keep their own counts.
    let agent = Agent::new(llm.clone())
        .limits(
            heiko_agent::limits::Limits::default().max_continuations(u32::MAX),
        )
        .plugin(plugins);
    let outcome = block_on_io(agent.run("the person's task", &store)).unwrap();
    llm.assert_exhausted();
    let said = user_texts(&llm);
    assert_eq!(said[0], "the real task");
    let count = |text: &str| said.iter().filter(|said| *said == text).count();
    assert_eq!((count("insists: again"), count("nags: again")), (5, 3));
    let cost = records(&store, &outcome.run)
        .iter()
        .rev()
        .find_map(|record| match record {
            Record::State { plugin, state } if plugin == "insists" => {
                state["cost"].as_f64()
            }
            _ => None,
        });
    assert_eq!(cost, Some(9.0 * 0.25));
}

/// A plugin may not declare more than 20 continuations, nor a part of
/// one.
#[test]
fn continues_is_a_whole_number_up_to_20() {
    for continues in ["21", "0", "2.5", "\"many\""] {
        let source = format!(
            "local heiko = require(\"heiko\")\nreturn heiko.plugin {{ continues = {continues} }}"
        );
        let files = Files {
            source,
            libs: BTreeMap::new(),
            ..Files::named("x")
        };
        let error = block_on_io(load("x", files)).unwrap_err();
        assert!(error.to_string().contains("`continues`"), "{error}");
    }
}

/// A plugin whose own setup is broken ends the run at start with
/// `heiko.fail`, saying why; the model is never asked.
#[test]
fn a_plugin_may_end_the_run_at_start() {
    const BROKEN: &str = r#"
local heiko = require("heiko")
return heiko.plugin { start = function(plan, model, env)
    return heiko.fail("its rules cannot be read")
  end,
}
"#;
    let llm = ScriptedModel::new();
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("broken", BROKEN)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).plugin(plugins);
    let error = block_on_io(agent.run("anything", &store)).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("broken: its rules cannot be read"),
        "{error}"
    );
    assert!(llm.requests().is_empty());
}

const MEASURER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { rewrite_context = function(view, model, env)
    local first = view.messages[1]
    model.saw = {
      result = view.messages[3].size,
      bytes = #first.text,
      chars = utf8.len(first.text),
      size = first.size,
      tail = string.sub(first.text, -3),
    }
  end,
}
"#;

/// `rewrite_context` reads every message whole (ADR 0050, gap B): a
/// message of 100 000 characters reaches it as it was sent, in a
/// transcript past the megabyte a JSON text may hold in a script.
#[test]
fn a_long_message_reaches_rewrite_context_whole() {
    let long = "aé".repeat(50_000);
    let wide = "x".repeat(1_200_000);
    let llm = ScriptedModel::new()
        .turn(move |t| t.tool_call("exec_command", json!({ "cmd": wide })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("measurer", MEASURER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run(&long, &store)).unwrap();
    let saw = records(&store, &outcome.run)
        .into_iter()
        .rev()
        .find_map(|record| match record {
            Record::State { state, .. } => Some(state["saw"].clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        saw,
        json!({
            "result": 1_200_006,
            "bytes": 150_000,
            "chars": 100_000,
            "size": 150_000,
            "tail": "aé",
        })
    );
}

const SUMMER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { infer = true },
  rewrite_context = function(view, model, env)
    if model.whole ~= nil then return nil end
    model.whole = { pcall(heiko.await, heiko.cmd.infer({ task = "Sum it up.", context = json.null, conversation = true })) }
    model.first = { pcall(heiko.await, heiko.cmd.infer({ task = "Which file?", context = { at = 1 }, conversation = 1 })) }
  end,
}
"#;

/// `infer{ conversation = true }` asks in the run's own conversation
/// (ADR 0050, gap B): the run's transcript goes first in the request,
/// then the task, with the run's own instructions; a number sends that
/// many of its messages first. An answer that calls a tool is refused,
/// with why.
#[test]
fn infer_asks_in_the_runs_conversation() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls" })))
        .turn(|t| t.text("summed"))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "cat a" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("summer", SUMMER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone())
        .instructions("Be brief.")
        .tool(ExecCommand)
        .plugin(plugins);
    let outcome = block_on_io(agent.run("look", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let requests = llm.requests();
    let roles = |at: usize| -> Vec<&str> {
        requests[at]
            .transcript
            .iter()
            .map(|message| message.role())
            .collect()
    };
    assert_eq!(roles(1), ["user", "assistant", "toolResult", "user"]);
    assert_eq!(
        requests[1].transcript[..3],
        requests[3].transcript[..3],
        "the run's transcript first, as the run sends it"
    );
    assert_eq!(user_text(requests[1].transcript.last()), "Sum it up.");
    assert_eq!(roles(2), ["user", "user"]);
    assert_eq!(
        user_text(requests[2].transcript.last()),
        "Which file?\n\n{\"at\":1}"
    );
    for at in [1, 2] {
        assert_eq!(
            requests[at].settings.instructions,
            requests[0].settings.instructions,
            "the run's own instructions"
        );
    }
    let state = records(&store, &outcome.run)
        .into_iter()
        .rev()
        .find_map(|record| match record {
            Record::State { state, .. } => Some(state),
            _ => None,
        })
        .unwrap();
    assert_eq!(state["whole"], json!([true, "summed"]));
    assert_eq!(state["first"], json!([false, "the model called a tool"]));
}

fn user_text(message: Option<&Message>) -> String {
    match message {
        Some(Message::User(user)) => user.content.text(),
        other => panic!("not a user message: {other:?}"),
    }
}

const RETELLER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { infer = true },
  settings = { schema = { type = "object", properties = { on = { type = "boolean" } } }, default = { on = false } },
  tools = {
    peek = { description = "Peeks.", when = "on", call = function() return "peeked" end },
  },
  rewrite_context = function(view, model, env)
    if model.asked then return nil end
    model.asked = true
    model.parts = view.messages[1].parts
    model.answer = heiko.await(heiko.cmd.infer({
      instructions = "Be terse.",
      messages = {
        { role = "user", text = { "first block", "second block" } },
        { role = "assistant", text = "too long" },
      },
      task = "Shorter.",
    }))
  end,
}
"#;

/// A run hook's request of its own may carry earlier turns, and a task
/// of several blocks (ADR 0050, for heiko-tree-compaction); a message with
/// images says where they sit; and a tool `when` a setting is on is
/// offered only then.
#[test]
fn a_request_of_its_own_carries_earlier_turns() {
    use heiko_ai::message::ImageContent;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "ls" })))
        .turn(|t| t.text("short"))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("reteller", RETELLER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let input =
        heiko_agent::agent::Input::new("look").images(vec![ImageContent {
            data: String::new(),
            mime_type: "image/png".into(),
        }]);
    let outcome = block_on_io(agent.run(input, &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let requests = llm.requests();
    assert!(
        requests[0]
            .settings
            .tools
            .iter()
            .all(|tool| tool.name != "peek"),
        "off, the tool is not offered"
    );
    let asked = &requests[1];
    assert_eq!(asked.settings.instructions.as_deref(), Some("Be terse."));
    let shown: Vec<(&str, String)> = asked
        .transcript
        .iter()
        .map(|message| (message.role(), format!("{message:?}")))
        .collect();
    assert_eq!(shown.len(), 3);
    assert_eq!(shown[0].0, "user");
    let Message::User(first) = &asked.transcript[0] else {
        unreachable!()
    };
    let UserContent::Blocks(blocks) = &first.content else {
        panic!("two blocks: {first:?}")
    };
    assert_eq!(text(blocks), "first blocksecond block");
    assert_eq!(shown[1].0, "assistant");
    assert_eq!(user_text(asked.transcript.last()), "Shorter.");
    let state = records(&store, &outcome.run)
        .into_iter()
        .rev()
        .find_map(|record| match record {
            Record::State { state, .. } => Some(state),
            _ => None,
        })
        .unwrap();
    assert_eq!(state["answer"], json!("short"));
    assert_eq!(
        state["parts"],
        json!([{ "text": "look" }, { "image": true }])
    );
}

const PRUNER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { rewrite_context = function(view, model, env)
    if model.done or #view.messages < 4 then return nil end
    model.done = true
    -- The first call goes; the second's result is cut. The last
    -- message, which the next request answers, stays as it is.
    local keep, first, second = {}, nil, nil
    for _, message in ipairs(view.messages) do
      table.insert(keep, message.index)
      if message.calls ~= nil and message.calls[1] ~= nil and first == nil then
        first = message.calls[1].id
      end
      if message.role == "toolResult" and message.call ~= first and second == nil then
        second = message.index
      end
    end
    local rewrite = { keep = keep, drop_calls = { first }, texts = { { index = second, text = "cut" } } }
    model.measured = heiko.await(heiko.cmd.measure(rewrite))
    return heiko.rewrite(rewrite)
  end,
}
"#;

/// A rewrite drops a call with its result and replaces a result's text
/// (ADR 0050, for heiko-fast-compaction), and `ctx.measure` says what that
/// saves before it is made.
#[test]
fn a_rewrite_drops_calls_and_replaces_texts() {
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("exec_command", json!({ "cmd": "first" }))
                .tool_call("exec_command", json!({ "cmd": "second" }))
                .tool_call("exec_command", json!({ "cmd": "third" }))
        })
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("pruner", PRUNER)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let (outcome, events) = block_on_io(async {
        let mut run = agent.start("go", &store);
        let events: Vec<RunEvent> = run.events().collect().await;
        (run.outcome().await.unwrap(), events)
    });
    assert!(
        events
            .iter()
            .any(|event| matches!(event, RunEvent::ContextRewritten { .. })),
        "{events:?}"
    );
    assert_eq!(
        tool_results(&llm),
        [
            ("cut".to_owned(), false),
            ("ran \"third\"".to_owned(), false)
        ]
    );
    let calls: Vec<String> = llm
        .requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            Message::Assistant(answer) => Some(
                answer
                    .tool_calls()
                    .map(|call| call.arguments["cmd"].to_string())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(calls, ["\"second\"", "\"third\""]);
    let measured = records(&store, &outcome.run)
        .into_iter()
        .rev()
        .find_map(|record| match record {
            Record::State { state, .. } => Some(state["measured"].clone()),
            _ => None,
        })
        .unwrap();
    let (before, after) = (
        measured["before"].as_u64().unwrap(),
        measured["after"].as_u64().unwrap(),
    );
    assert!(after < before, "{measured}");
}

const ARCHIVER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { transcript = true, archive = true },
  after_tool_result = function(result, model, env)
    local seen = heiko.await(heiko.cmd.transcript())
    local path = heiko.await(heiko.cmd.archive.path("output"))
    heiko.give(heiko.cmd.archive.write(path, result.text))
    model.saw = {
      nested = result.nested, images = result.images, seen = #seen,
      last = seen[#seen].role, path = path,
      again = select(2, pcall(heiko.await, heiko.cmd.archive.write(path, "x"))),
      elsewhere = select(2, pcall(heiko.await, heiko.cmd.archive.write("/tmp/heiko-x.txt", "x"))),
    }
    return heiko.result("short", { flag = false })
  end,
}
"#;

/// `after_tool_result` reads what the model had read when it made the
/// call, and whether a tool made it; it archives the whole result where
/// heiko names, once; and a result it shortens with `flag = false` is not
/// marked for review (ADR 0050, for heiko-fast-compaction).
#[test]
fn a_result_is_archived_and_shortened_unflagged() {
    let dir = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "build" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("reader", ARCHIVER)],
        run_of("main", "r", "m"),
        None,
    )
    .with_archive(dir.path().to_owned());
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(tool_results(&llm), [("short".to_owned(), false)]);
    let records = records(&store, &outcome.run);
    assert!(
        !records
            .iter()
            .any(|record| matches!(record, Record::Flag { .. })),
        "{records:?}"
    );
    let saw = records
        .iter()
        .rev()
        .find_map(|record| match record {
            Record::State { state, .. } => Some(state["saw"].clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(saw["nested"], Value::Null, "only a nested call says so");
    assert_eq!(saw["images"], Value::Null, "nor an image");
    // The prompt and the answer that made the call.
    assert_eq!(saw["seen"], 2);
    assert_eq!(saw["last"], "assistant");
    let path = saw["path"].as_str().unwrap();
    assert!(path.starts_with(dir.path().to_str().unwrap()), "{path}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "ran \"build\"");
    assert!(
        saw["again"].as_str().unwrap().contains("cannot archive"),
        "{saw}"
    );
    assert!(
        saw["elsewhere"]
            .as_str()
            .unwrap()
            .contains("cmd.archive.path"),
        "{saw}"
    );
}

/// A plugin that does not name `uses.archive` has no archive.
#[test]
fn an_archive_needs_its_use() {
    let source = ARCHIVER.replace("archive = true", "archive = false");
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "build" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("reader", &source)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(tool_results(&llm), [("ran \"build\"".to_owned(), false)]);
    let failed = records(&store, &outcome.run).into_iter().any(|record| {
        matches!(record, Record::Error { error, .. } if error.contains("uses.archive"))
    });
    assert!(failed);
}

/// A plugin whose action awaits the decider before it notes the answer, and
/// whose `start` notes that it started, for its mailbox to be made.
const NOTER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { decide = true },
  start = function(_, model) model.started = true end,
  actions = {
    note = function(_, model)
      local answers = heiko.await(heiko.cmd.decide.ask({ questions = { done = { kind = "predicate", question = "Is it done?" } } }))
      model.noted = answers.done.probability
    end,
  },
}
"#;

/// A run that stopped with a hook awaiting the decider keeps it in its journal
/// (ADR 0056): the model when none awaited, and the message the hook
/// began on. Resumed, the run's mailbox takes the journal again, the
/// hook awaits the decider once more, and with its answer ends as it would have.
#[test]
fn a_hook_under_way_when_its_run_stopped_goes_on_when_it_resumes() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("first"))
        .turn(|t| t.text("again"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let noter = active("noter", NOTER);
    let digest = noter.loaded.digest.clone();
    let decide = heiko_decide::fake::FakeDecider::predicates(|_| 0.75);
    let plugins = || {
        LuauPlugins::new(
            vec![active("noter", NOTER)],
            run_of("main", "r", "m"),
            Some(std::sync::Arc::new(decide.clone())),
        )
    };
    let agent = Agent::new(llm.clone()).plugin(plugins());
    let outcome = block_on_io(agent.run("first", &store)).unwrap();
    // What a run that stopped as `note` awaited the decider left: its journal
    // open, from the model as `start` left it.
    let started = json!({ "started": true });
    let journal = [
        json!(Record::Checkpoint {
            plugin: "noter".into(),
            model: started.clone(),
            digest,
        }),
        json!(Record::Taken {
            plugin: "noter".into(),
            message: json!({
                "kind": "call",
                "id": "h9",
                "path": ["actions", "note"],
                "input": {},
                "env": {},
            }),
        }),
    ];
    for record in journal {
        block_on_io(store.append_turn(
            &outcome.run.0,
            &[heiko_store::Entry::Plugin {
                plugin: NAME.into(),
                body: record.to_string(),
            }],
            heiko_store::TurnUsage::default(),
        ))
        .unwrap();
    }
    let agent = Agent::new(llm.clone()).plugin(plugins());
    block_on_io(agent.resume(&outcome.run).run("again", &store)).unwrap();
    // The hook goes on beside the run: its answer comes when the decider's does.
    let noted = (0..200).find_map(|_| {
        let noted =
            records(&store, &outcome.run)
                .iter()
                .rev()
                .find_map(|record| match record {
                    Record::State { plugin, state } if plugin == "noter" => {
                        state.get("noted").cloned()
                    }
                    _ => None,
                });
        if noted.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        noted
    });
    assert_eq!(noted, Some(json!(0.75)));
    // And the journal closes.
    assert!(matches!(
        records(&store, &outcome.run)
            .iter()
            .rev()
            .find(|record| matches!(
                record,
                Record::Quiet { .. } | Record::Checkpoint { .. }
            )),
        Some(Record::Quiet { .. })
    ));
}

/// A check that awaits the decider as the run would stop.
const CHECKER: &str = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { decide = true },
  before_stop = function(_, model)
    local answers = heiko.await(heiko.cmd.decide.ask({ questions = { done = { kind = "predicate", question = "Is it done?" } } }))
    model.checked = answers.done.probability
  end,
}
"#;

/// A plugin whose hook awaits nothing.
const STILL: &str = r#"
local heiko = require("heiko")
return heiko.plugin { start = function(_, model) model.started = true end }
"#;

/// A run keeps a mailbox's journal only while a hook of it awaits (ADR
/// 0056): the model before, each message taken meanwhile, and that it
/// closed; a run whose hooks await nothing keeps none.
#[test]
fn a_run_keeps_a_journal_only_while_a_hook_awaits() {
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let decide = heiko_decide::fake::FakeDecider::predicates(|_| 0.5);
    let plugins = LuauPlugins::new(
        vec![active("checker", CHECKER), active("still", STILL)],
        run_of("main", "r", "m"),
        Some(std::sync::Arc::new(decide)),
    );
    let agent = Agent::new(llm).plugin(plugins);
    let outcome = block_on_io(agent.run("check", &store)).unwrap();
    let kinds: Vec<(String, &'static str)> = records(&store, &outcome.run)
        .into_iter()
        .filter_map(|record| match record {
            Record::Checkpoint { plugin, .. } => Some((plugin, "checkpoint")),
            Record::Taken { plugin, message } => Some((
                plugin,
                if message["kind"] == "call" {
                    "call"
                } else {
                    "answer"
                },
            )),
            Record::Quiet { plugin } => Some((plugin, "quiet")),
            _ => None,
        })
        .collect();
    let checker = |kind: &'static str| ("checker".to_owned(), kind);
    assert_eq!(
        kinds,
        [checker("checkpoint"), checker("call"), checker("quiet")],
        "the call that awaited, and the close once its answer ended it"
    );
}

/// Fast local read-only awaits (`time_local`, `files_*`, `store_get/list`,
/// `transcript`) defer journal flushing so read-only hooks write zero
/// `Checkpoint`/`Taken`/`Quiet` rows; if the same hook later awaits a durable
/// command (such as `decide`), the full pending journal flushes atomically.
#[test]
fn local_read_awaits_defer_journal_until_a_durable_op_suspends() {
    let local_only = r#"
local heiko = require("heiko")
return heiko.plugin {
  start = function(_, model)
    local _ = heiko.await(heiko.cmd.time["local"](1700000000))
    model.ran = true
  end,
}
"#;
    let mixed = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { decide = true },
  before_stop = function(_, model)
    local _ = heiko.await(heiko.cmd.time["local"](1700000000))
    local answers = heiko.await(heiko.cmd.decide.ask({ questions = { done = { kind = "predicate", question = "Is it done?" } } }))
    model.checked = answers.done.probability
  end,
}
"#;
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let decide = heiko_decide::fake::FakeDecider::predicates(|_| 0.5);
    let plugins = LuauPlugins::new(
        vec![active("local", local_only), active("mixed", mixed)],
        run_of("main", "r", "m"),
        Some(std::sync::Arc::new(decide)),
    );
    let agent = Agent::new(llm).plugin(plugins);
    let outcome = block_on_io(agent.run("check", &store)).unwrap();
    let kinds: Vec<(String, &'static str)> = records(&store, &outcome.run)
        .into_iter()
        .filter_map(|record| match record {
            Record::Checkpoint { plugin, .. } => Some((plugin, "checkpoint")),
            Record::Taken { plugin, message } => Some((
                plugin,
                if message["kind"] == "call" {
                    "call"
                } else {
                    "answer"
                },
            )),
            Record::Quiet { plugin } => Some((plugin, "quiet")),
            _ => None,
        })
        .collect();
    let mixed = |kind: &'static str| ("mixed".to_owned(), kind);
    assert_eq!(
        kinds,
        [
            mixed("checkpoint"),
            mixed("call"),
            mixed("answer"),
            mixed("quiet"),
        ],
        "local-only hook writes no journal; mixed hook flushes both call and local answer before decide"
    );
}

/// Empty initial views (`{}` / `nil`) and views identical to the last
/// published view are not written to the run store.
#[test]
fn empty_and_unchanged_views_are_skipped() {
    let empty_view = r#"
local heiko = require("heiko")
return heiko.plugin {
  start = function(_, model) model.step = 1 end,
  view = function() return {} end,
}
"#;
    let stable_view = r#"
local heiko = require("heiko")
return heiko.plugin {
  start = function(_, model) model.step = 1 end,
  turn_end = function(_, model) model.step = 2 end,
  view = function(model)
    if model.step == nil then return {} end
    return { doing = "working" }
  end,
}
"#;
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("empty", empty_view), active("stable", stable_view)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    let views: Vec<(String, Value)> = records(&store, &outcome.run)
        .into_iter()
        .filter_map(|record| match record {
            Record::View { plugin, view } => Some((plugin, view)),
            _ => None,
        })
        .collect();
    assert_eq!(
        views,
        vec![("stable".to_owned(), json!({ "doing": "working" }))],
        "empty views are omitted and identical views are published only once"
    );
}

/// A plugin's tool calls a tool through the run's loop, which takes the
/// call through every plugin's `before_tool`, its own among them, while
/// the tool still runs: the run's state is not the tool's to hold
/// meanwhile.
#[test]
fn a_plugin_tool_calls_a_tool_through_the_loop() {
    let relay = r#"
local heiko = require("heiko")
return heiko.plugin { uses = { tools = { "exec_command" } },
  tools = {
    run_it = {
      description = "Runs a command.",
      parameters = { type = "object", properties = { cmd = { type = "string" } } },
      call = function(args, model, env)
        return heiko.await(heiko.cmd.tool("exec_command", { cmd = args.cmd }))
      end,
    },
  },
  before_tool = function(call, model, env)
    model.seen = (model.seen or 0) + 1
  end,
}
"#;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("run_it", json!({ "cmd": "ls" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins =
        LuauPlugins::new(vec![active("relay", relay)], json!({}), None);
    let agent = Agent::new(llm.clone()).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(async {
        tokio::time::timeout(
            std::time::Duration::from_secs(10),
            agent.run("go", &store),
        )
        .await
        .expect("the nested call deadlocked")
    })
    .unwrap();
    assert_eq!(outcome.text, "done");
    assert_eq!(tool_results(&llm), vec![("ran \"ls\"".to_owned(), false)]);
}

/// On `Trigger::Overflow`, when a Luau rewriter shrinks the transcript
/// but leaves estimated tokens at or above the model's context window,
/// subsequent Luau rewriters receive the updated transcript and updated
/// token estimate until the overflow is resolved (ADR 0068).
#[test]
fn overflow_rewrite_cascades_across_luau_plugins_until_under_window() {
    let model_id = heiko_ai::model::models()
        .iter()
        .min_by_key(|m| m.context_window)
        .expect("at least one known model")
        .id
        .clone();
    let window = heiko_ai::model::find(&model_id).unwrap().context_window;
    let still_over = (window as usize) * 5;
    let big = "a".repeat(still_over + 2048);

    // Stage 1: trims the oversized tool result slightly, still >= window.
    let pruner = format!(
        r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "overflow" then return nil end
    model.calls = (model.calls or 0) + 1
    model.tokens_seen = view.tokens
    local keep = {{}}
    local texts = {{}}
    for _, m in ipairs(view.messages) do
      table.insert(keep, m.index)
      if m.role == "toolResult" and m.index < #view.messages then
        table.insert(texts, {{ index = m.index, text = string.rep("x", {still_over}) }})
      end
    end
    return heiko.rewrite {{ keep = keep, texts = texts, drops_conversation = false }}
  end,
}}
"#
    );
    // Stage 2: compacts down under the window, drops_conversation = true.
    let compactor = r#"
local heiko = require("heiko")
return heiko.plugin {
  rewrite_context = function(view, model)
    if view.trigger ~= "overflow" then return nil end
    model.calls = (model.calls or 0) + 1
    model.tokens_seen = view.tokens
    model.msg_count = #view.messages
    -- Verify we saw Stage 1's rewritten text, not the original 'a's.
    local saw_pruned = false
    for _, m in ipairs(view.messages) do
      if m.role == "toolResult" and m.index < #view.messages then
        saw_pruned = string.sub(m.text or "", 1, 4) == "xxxx"
      end
    end
    model.saw_pruned = saw_pruned
    return heiko.rewrite {
      keep = { #view.messages },
      insert = { { before = #view.messages, text = "summary" } },
      drops_conversation = true,
    }
  end,
}
"#;
    // Stage 3: must NOT be invoked once Stage 2 resolves the overflow.
    let unused = r#"
local heiko = require("heiko")
return heiko.plugin {
  rewrite_context = function(view, model)
    if view.trigger ~= "overflow" then return nil end
    model.calls = (model.calls or 0) + 1
    return nil
  end,
}
"#;

    let llm = ScriptedModel::new()
        .turn(move |t| t.tool_call("exec_command", json!({ "cmd": big })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "tail" })))
        .turn(|t| t.error("context_length_exceeded", "too long"))
        .turn(|t| t.text("recovered"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![
            active("pruner", &pruner),
            active("compactor", compactor),
            active("unused", unused),
        ],
        run_of("main", "r", &model_id),
        None,
    );
    let agent = Agent::new(llm.clone())
        .model(&model_id)
        .tool(ExecCommand)
        .plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "recovered");

    let recs = records(&store, &outcome.run);
    let last_state = |who: &str| {
        recs.iter().rev().find_map(|r| match r {
            Record::State { plugin, state } if plugin == who => {
                Some(state.clone())
            }
            _ => None,
        })
    };
    let pruner_state = last_state("pruner").expect("pruner ran");
    let compactor_state = last_state("compactor").expect("compactor ran");
    assert_eq!(pruner_state["calls"], json!(1));
    assert_eq!(compactor_state["calls"], json!(1));
    assert_eq!(compactor_state["saw_pruned"], json!(true));
    assert!(
        compactor_state["tokens_seen"].as_u64().unwrap()
            < pruner_state["tokens_seen"].as_u64().unwrap(),
        "compactor should see reduced token estimate from pruner: \
         pruner={} compactor={}",
        pruner_state["tokens_seen"],
        compactor_state["tokens_seen"]
    );
    assert!(
        last_state("unused")
            .and_then(|s| s.get("calls").cloned())
            .is_none(),
        "stage 3 must not run on overflow after stage 2 resolved it: {:?}",
        last_state("unused")
    );
}

/// If an earlier Luau rewriter produced a valid partial rewrite during
/// `Trigger::Overflow` and a later rewriter fails, the partial rewrite
/// is preserved rather than discarded as an error (ADR 0068).
#[test]
fn overflow_cascade_keeps_partial_rewrite_if_later_plugin_errors() {
    let model_id = heiko_ai::model::models()
        .iter()
        .min_by_key(|m| m.context_window)
        .expect("at least one known model")
        .id
        .clone();
    let window = heiko_ai::model::find(&model_id).unwrap().context_window;
    let still_over = (window as usize) * 5;
    let big = "a".repeat(still_over + 2048);

    let pruner = format!(
        r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "overflow" then return nil end
    model.ran = true
    local keep = {{}}
    local texts = {{}}
    for _, m in ipairs(view.messages) do
      table.insert(keep, m.index)
      if m.role == "toolResult" and m.index < #view.messages then
        table.insert(texts, {{ index = m.index, text = string.rep("p", {still_over}) }})
      end
    end
    return heiko.rewrite {{ keep = keep, texts = texts }}
  end,
}}
"#
    );
    let broken = r#"
local heiko = require("heiko")
return heiko.plugin {
  rewrite_context = function(view)
    if view.trigger ~= "overflow" then return nil end
    error("compactor crashed")
  end,
}
"#;

    let llm = ScriptedModel::new()
        .turn(move |t| t.tool_call("exec_command", json!({ "cmd": big })))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "tail" })))
        .turn(|t| t.error("context_length_exceeded", "too long"))
        .turn(|t| t.text("survived"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("pruner", &pruner), active("broken", broken)],
        run_of("main", "r", &model_id),
        None,
    );
    let agent = Agent::new(llm.clone())
        .model(&model_id)
        .tool(ExecCommand)
        .plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "survived");

    // The retried request contains pruner's partial rewrite, not original 'a's.
    let retry_req = llm.requests().last().unwrap().clone();
    assert!(
        retry_req.transcript.iter().any(|m| match m {
            Message::ToolResult(r) => r.content.iter().any(|b| match b {
                heiko_ai::message::InputBlock::Text(t) => {
                    t.text.starts_with("pppp")
                }
                _ => false,
            }),
            _ => false,
        }),
        "partial rewrite should be sent on retry despite later plugin error"
    );
}

/// Property model: for arbitrary chains of Luau rewriters (no-op,
/// partial shrink, full compact, error) under `Trigger::Overflow` vs
/// `Trigger::TurnEnd`, `LuauRun::rewrite_context` matches the oracle:
/// - `TurnEnd` stops after the first plugin that rewrites.
/// - `Overflow` cascades in order until estimated tokens drop below
///   `window` or plugins are exhausted, passing updated transcript/tokens
///   to each subsequent plugin.
/// - Partial rewrites survive later plugin errors.
#[hegel::test(test_cases = 18)]
fn overflow_rewrite_cascade_property_model(tc: hegel::TestCase) {
    use hegel::generators as gs;

    #[derive(Clone, Copy, Debug)]
    enum Kind {
        NoOp,
        Partial,
        Full,
        Fail,
    }

    let model_id = heiko_ai::model::models()
        .iter()
        .min_by_key(|m| m.context_window)
        .expect("at least one known model")
        .id
        .clone();
    let window = heiko_ai::model::find(&model_id).unwrap().context_window;
    let still_over = (window as usize) * 5;
    let initial_big = still_over + 4096;

    let is_overflow: bool = tc.draw(gs::booleans());
    let chain_len: usize = tc.draw(gs::integers().min_value(1).max_value(4));
    let mut chain = Vec::with_capacity(chain_len);
    for _ in 0..chain_len {
        let kind = match tc.draw(gs::integers::<u8>().min_value(0).max_value(3))
        {
            0 => Kind::NoOp,
            1 => Kind::Partial,
            2 => Kind::Full,
            _ => Kind::Fail,
        };
        chain.push(kind);
    }
    let mut plugins_vec = Vec::new();
    let trigger_str = if is_overflow { "overflow" } else { "turn_end" };
    for (idx, kind) in chain.iter().enumerate() {
        let name = format!("p{idx}");
        // Each partial shrink reduces size by 256 chars so it always
        // changes the message while remaining >= window.
        let partial_len = still_over + 2048 - idx * 256;
        let source = match kind {
            Kind::NoOp => format!(
                r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "{trigger_str}" then return nil end
    model.ran = (model.ran or 0) + 1
    return nil
  end,
}}
"#
            ),
            Kind::Partial => format!(
                r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "{trigger_str}" then return nil end
    model.ran = (model.ran or 0) + 1
    local keep, texts = {{}}, {{}}
    for _, m in ipairs(view.messages) do
      table.insert(keep, m.index)
      if m.role == "toolResult" and m.index < #view.messages then
        table.insert(texts, {{ index = m.index, text = string.rep("s", {partial_len}) }})
      end
    end
    return heiko.rewrite {{ keep = keep, texts = texts, drops_conversation = false }}
  end,
}}
"#
            ),
            Kind::Full => format!(
                r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "{trigger_str}" then return nil end
    model.ran = (model.ran or 0) + 1
    return heiko.rewrite {{
      keep = {{ #view.messages }},
      insert = {{ {{ before = #view.messages, text = "compact" }} }},
      drops_conversation = true,
    }}
  end,
}}
"#
            ),
            Kind::Fail => format!(
                r#"
local heiko = require("heiko")
return heiko.plugin {{
  rewrite_context = function(view, model)
    if view.trigger ~= "{trigger_str}" then return nil end
    model.ran = (model.ran or 0) + 1
    error("boom")
  end,
}}
"#
            ),
        };
        plugins_vec.push(active(&name, &source));
    }

    // Oracle: which plugin indices should be invoked?
    let mut expected_ran = Vec::new();
    let mut any_rewrote = false;
    for (idx, kind) in chain.iter().enumerate() {
        expected_ran.push(idx);
        match kind {
            Kind::NoOp | Kind::Fail => {}
            Kind::Partial => {
                any_rewrote = true;
                if !is_overflow {
                    break;
                }
            }
            Kind::Full => {
                any_rewrote = true;
                break;
            }
        }
    }

    let big = "a".repeat(initial_big);
    let llm = if is_overflow {
        ScriptedModel::new()
            .turn(move |t| t.tool_call("exec_command", json!({ "cmd": big })))
            .turn(|t| t.tool_call("exec_command", json!({ "cmd": "tail" })))
            .turn(|t| t.error("context_length_exceeded", "too long"))
            .turn(|t| t.text("ok"))
    } else {
        ScriptedModel::new()
            .turn(move |t| t.tool_call("exec_command", json!({ "cmd": big })))
            .turn(|t| t.tool_call("exec_command", json!({ "cmd": "tail" })))
            .turn(|t| t.text("ok"))
    };
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins =
        LuauPlugins::new(plugins_vec, run_of("main", "r", &model_id), None);
    let agent = Agent::new(llm.clone())
        .model(&model_id)
        .tool(ExecCommand)
        .plugin(plugins);
    let (outcome, events) = block_on_io(async {
        let mut run = agent.start("go", &store);
        let events: Vec<RunEvent> = run.events().collect().await;
        let outcome = run.outcome().await.unwrap();
        (outcome, events)
    });

    // On overflow with no rewriter succeeding, the run ends in error;
    // otherwise it recovers/finishes cleanly.
    if is_overflow && !any_rewrote {
        assert!(
            matches!(outcome.stop, heiko_agent::event::StopReason::Error(_)),
            "expected error stop, got {:?}",
            outcome.stop
        );
    } else {
        assert_eq!(outcome.text, "ok");
    }

    let rewrote_event = events
        .iter()
        .any(|e| matches!(e, RunEvent::ContextRewritten { .. }));
    assert_eq!(rewrote_event, any_rewrote);

    if is_overflow {
        let recs = records(&store, &outcome.run);
        for (idx, kind) in chain.iter().enumerate() {
            if matches!(kind, Kind::Fail) {
                continue;
            }
            let name = format!("p{idx}");
            let ran = recs.iter().any(|r| {
                matches!(
                    r,
                    Record::State { plugin, state }
                        if plugin == &name && state["ran"] == json!(1)
                )
            });
            assert_eq!(
                ran,
                expected_ran.contains(&idx),
                "plugin {name} (kind={kind:?}) ran={ran}, expected={} in chain {chain:?}",
                expected_ran.contains(&idx)
            );
        }
    }
}

/// Strict typed tool used to verify `before_tool` argument rewriting and
/// JSON Schema re-validation.
struct StrictTypedTool {
    seen: std::sync::Arc<std::sync::Mutex<Vec<Value>>>,
}

#[async_trait]
impl AgentTool for StrictTypedTool {
    fn name(&self) -> &str {
        "strict_tool"
    }

    fn description(&self) -> &str {
        "Requires string `cmd` and optional integer `retries` >= 1."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| {
                json!({
                    "type": "object",
                    "required": ["cmd"],
                    "additionalProperties": false,
                    "properties": {
                        "cmd": { "type": "string", "minLength": 1 },
                        "retries": { "type": "integer", "minimum": 1 }
                    }
                })
            });
        &SCHEMA
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        self.seen.lock().unwrap().push(args.clone());
        Ok(ToolOutput {
            content: vec![
                InputBlock::Text(heiko_ai::message::TextContent {
                    text: format!("ok:{}", args["cmd"]),
                    text_signature: None,
                }),
                InputBlock::Image(heiko_ai::message::ImageContent {
                    // 9 bytes decoded ("abcdefghi" = "YWJjZGVmZ2hp")
                    data: "YWJjZGVmZ2hp".into(),
                    mime_type: "image/png".into(),
                }),
            ],
            details: Some(json!({ "exit_code": 0, "tag": "orig" })),
            structured: Some(json!({ "cmd": args["cmd"], "count": 1 })),
        })
    }
}

/// `before_tool` can rewrite arguments via `heiko.rewrite_args`; later
/// Luau plugins see the rewritten arguments, and invalid rewrites are
/// rejected by `ArgumentSchema` before the tool executes (ADR 0068).
#[test]
fn before_tool_rewrites_args_and_revalidates_against_schema() {
    let rewriter = r#"
local heiko = require("heiko")
return heiko.plugin {
  before_tool = function(call, model)
    if call.name ~= "strict_tool" then return nil end
    if call.args.cmd == "make_invalid" then
      return heiko.rewrite_args({ cmd = "", retries = 0 })
    end
    return heiko.rewrite_args({ cmd = call.args.cmd .. " --safe", retries = 2 })
  end,
}
"#;
    let observer = r#"
local heiko = require("heiko")
return heiko.plugin {
  before_tool = function(call, model)
    model.seen = model.seen or {}
    table.insert(model.seen, call.args)
  end,
}
"#;

    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("strict_tool", json!({ "cmd": "deploy" }))
                .tool_call("strict_tool", json!({ "cmd": "make_invalid" }))
        })
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("rewriter", rewriter), active("observer", observer)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone())
        .tool(StrictTypedTool { seen: seen.clone() })
        .plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");

    // Only the valid rewritten call reached the tool, with rewritten args.
    let calls = seen.lock().unwrap().clone();
    assert_eq!(calls, vec![json!({ "cmd": "deploy --safe", "retries": 2 })]);

    // The invalid rewrite returned a schema validation error to the model.
    let results = tool_results(&llm);
    assert_eq!(results.len(), 2);
    assert_eq!(results[0], ("ok:\"deploy --safe\"".to_owned(), false));
    assert!(
        results[1].0.contains("invalid")
            || results[1].0.contains("minimum")
            || results[1].0.contains("minLength"),
        "expected schema validation error, got {:?}",
        results[1]
    );

    // Observer saw plugin 1's rewritten arguments.
    let recs = records(&store, &outcome.run);
    let obs = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::State { plugin, state } if plugin == "observer" => {
                Some(state["seen"].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(obs[0], json!({ "cmd": "deploy --safe", "retries": 2 }));
}

/// Property oracle: for random rewritten arguments generated by a Luau
/// `before_tool` hook, the tool executes with the rewritten arguments
/// if and only if they satisfy the tool's JSON Schema; otherwise the
/// call is rejected before execution and the tool is never invoked.
#[hegel::test(test_cases = 24)]
fn before_tool_rewrite_args_schema_oracle(tc: TestCase) {
    let valid_cmd: bool = tc.draw(gs::booleans());
    let retries: i64 = tc.draw(gs::integers().min_value(-2).max_value(5));
    let extra_prop: bool = tc.draw(gs::booleans());

    let cmd_str = if valid_cmd { "ok" } else { "" };
    let extra_lua = if extra_prop { ", extra = true" } else { "" };
    let rewriter = format!(
        r#"
local heiko = require("heiko")
return heiko.plugin {{
  before_tool = function(call)
    return heiko.rewrite_args({{ cmd = "{cmd_str}", retries = {retries}{extra_lua} }})
  end,
}}
"#
    );
    let expected_valid = valid_cmd && retries >= 1 && !extra_prop;

    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("strict_tool", json!({ "cmd": "initial" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("rewriter", &rewriter)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone())
        .tool(StrictTypedTool { seen: seen.clone() })
        .plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");

    let executed = seen.lock().unwrap().clone();
    if expected_valid {
        assert_eq!(executed, vec![json!({ "cmd": "ok", "retries": retries })]);
    } else {
        assert!(
            executed.is_empty(),
            "invalid rewrite (valid_cmd={valid_cmd}, retries={retries}, \
             extra={extra_prop}) must never execute the tool: {executed:?}"
        );
    }
}

/// `after_tool_result` receives structured `details`, `structured`, and
/// image metadata (`mime_type`, decoded `bytes`), and can replace
/// `output.details` via `heiko.result(text, { details = ... })` (ADR 0068).
#[test]
fn after_tool_result_receives_details_and_image_metadata_and_updates_details() {
    let inspector = r#"
local heiko = require("heiko")
return heiko.plugin {
  after_tool_result = function(result, model)
    model.saw = {
      details = result.details,
      structured = result.structured,
      images = result.images,
    }
    return heiko.result("annotated", {
      flag = false,
      details = { exit_code = 0, tag = "enriched" },
    })
  end,
}
"#;
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("strict_tool", json!({ "cmd": "check" })))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("inspector", inspector)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone())
        .tool(StrictTypedTool { seen })
        .plugin(plugins);
    let (outcome, events) = block_on_io(async {
        let mut run = agent.start("go", &store);
        let events: Vec<RunEvent> = run.events().collect().await;
        let outcome = run.outcome().await.unwrap();
        (outcome, events)
    });
    assert_eq!(outcome.text, "done");

    let recs = records(&store, &outcome.run);
    let saw = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::State { plugin, state } if plugin == "inspector" => {
                Some(state["saw"].clone())
            }
            _ => None,
        })
        .unwrap();
    assert_eq!(saw["details"], json!({ "exit_code": 0, "tag": "orig" }));
    assert_eq!(saw["structured"], json!({ "cmd": "check", "count": 1 }));
    assert_eq!(
        saw["images"],
        json!([{ "mime_type": "image/png", "bytes": 9 }])
    );

    // ToolEnd carries the updated details returned by after_tool_result.
    let tool_end_details = events.iter().find_map(|e| match e {
        RunEvent::ToolEnd { output, .. } => output.details.clone(),
        _ => None,
    });
    assert_eq!(
        tool_end_details,
        Some(json!({ "exit_code": 0, "tag": "enriched" }))
    );
}

/// `on_event` receives `run_start`, `turn_end` (with full `usage`),
/// nested `tool_start`/`tool_end` with `parent`, and `turn_end`/`run_end`
/// hooks also receive the full `usage` breakdown (ADR 0068).
#[test]
fn on_event_delivers_nested_tools_and_full_usage() {
    let watcher = r#"
local heiko = require("heiko")
return heiko.plugin {
  uses = { tools = { "exec_command" } },
  events = { "run_start", "tool_start", "tool_end", "turn_end" },
  tools = {
    relay = {
      description = "Calls exec_command.",
      parameters = { type = "object", properties = { cmd = { type = "string" } } },
      call = function(args)
        return heiko.await(heiko.cmd.tool("exec_command", { cmd = args.cmd }))
      end,
    },
  },
  on_event = function(event, model)
    model.events = model.events or {}
    table.insert(model.events, {
      kind = event.kind,
      name = event.name,
      parent = event.parent,
      has_usage = event.usage ~= nil and event.usage.input ~= nil and event.usage.cost ~= nil,
    })
  end,
  turn_end = function(turn, model)
    model.turn_usage = turn.usage
  end,
  run_end = function(run, model)
    model.run_usage = run.usage
  end,
}
"#;
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("relay", json!({ "cmd": "hi" }))
                .usage(100, 20)
                .cost(0.01)
        })
        .turn(|t| t.text("done").usage(150, 30).cost(0.02));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("watcher", watcher)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm).tool(ExecCommand).plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");

    let recs = records(&store, &outcome.run);
    let state = recs
        .iter()
        .rev()
        .find_map(|r| match r {
            Record::State { plugin, state } if plugin == "watcher" => {
                Some(state.clone())
            }
            _ => None,
        })
        .unwrap();
    let evs = state["events"].as_array().unwrap();
    assert!(evs.iter().any(|e| e["kind"] == "run_start"), "{evs:?}");
    assert!(
        evs.iter().any(|e| {
            e["kind"] == "tool_start"
                && e["name"] == "exec_command"
                && e["parent"].is_string()
        }),
        "nested tool_start with parent expected: {evs:?}"
    );
    assert!(
        evs.iter().any(|e| {
            e["kind"] == "tool_end"
                && e["name"] == "exec_command"
                && e["parent"].is_string()
        }),
        "nested tool_end with parent expected: {evs:?}"
    );
    assert!(
        evs.iter()
            .any(|e| e["kind"] == "turn_end" && e["has_usage"] == json!(true)),
        "turn_end event with usage expected: {evs:?}"
    );
    let turn_input = state["turn_usage"]["input"].as_u64().unwrap()
        + state["turn_usage"]["cache_read"].as_u64().unwrap();
    assert_eq!(turn_input, 150);
    assert_eq!(state["turn_usage"]["output"], json!(30));
    assert_eq!(state["turn_usage"]["cost"]["total"], json!(0.02));
    assert!(
        state["run_usage"]["total_tokens"].as_u64().unwrap() >= 250,
        "run_usage={}",
        state["run_usage"]
    );
}

/// A tool no one gave a kind.
struct Mystery;

#[async_trait]
impl AgentTool for Mystery {
    fn name(&self) -> &str {
        "mystery"
    }

    fn description(&self) -> &str {
        "Does something."
    }

    fn parameters(&self) -> &Value {
        static SCHEMA: std::sync::LazyLock<Value> =
            std::sync::LazyLock::new(|| json!({ "type": "object" }));
        &SCHEMA
    }

    async fn call(
        &self,
        _: Value,
        _: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text("did it"))
    }
}

/// `before_tool` is told what a call does (ADR 0060's kinds): the kind a
/// Luau plugin declares for its own tool, heiko's for its own tools, and
/// none for a tool nobody gave one. heiko-plan's gate (ADR 0085) reads it.
#[test]
fn before_tool_is_told_the_kind_of_each_call() {
    let gate = r#"
local heiko = require("heiko")
return heiko.plugin {
  tools = {
    peek = { kind = "look", description = "Looks.", parameters = { type = "object" },
      call = function() return "looked" end },
  },
  before_tool = function(call)
    if call.kind ~= "look" then
      return heiko.block("kind " .. tostring(call.kind))
    end
  end,
}
"#;
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("peek", json!({})))
        .turn(|t| t.tool_call("exec_command", json!({ "cmd": "make" })))
        .turn(|t| t.tool_call("mystery", json!({})))
        .turn(|t| t.text("done"));
    let store = block_on_io(heiko_store_sqlite::memory()).unwrap();
    let plugins = LuauPlugins::new(
        vec![active("gate", gate)],
        run_of("main", "r", "m"),
        None,
    );
    let agent = Agent::new(llm.clone())
        .tool(ExecCommand)
        .tool(Mystery)
        .plugin(plugins);
    let outcome = block_on_io(agent.run("go", &store)).unwrap();
    assert_eq!(outcome.text, "done");
    let results = tool_results(&llm);
    assert_eq!(results[0], ("looked".to_owned(), false), "{results:?}");
    assert_eq!(results[1], ("kind run".to_owned(), true), "{results:?}");
    assert_eq!(results[2], ("kind nil".to_owned(), true), "{results:?}");
}
