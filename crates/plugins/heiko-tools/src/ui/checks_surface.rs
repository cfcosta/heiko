//! `window.state.run_checks`: the test commands a session ran, each with
//! its latest result (ADR 0093).

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    CallData,
    client_surface::{
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_LABEL_BYTES,
        MAX_LINE_BYTES,
        SurfaceRun,
        ToolCard,
        display_capped as capped,
        unique_tool_cards,
    },
};
use serde::Serialize;

use super::test_report::{self, Test, TestReport};
use crate::details::CommandStatus;

const MAX_CARDS: usize = 256;
const MAX_CHECKS: usize = 6;
const MAX_FAILED: usize = 32;
const MAX_PASSED: usize = 24;

#[derive(Debug, Clone, Copy, Default)]
pub struct ChecksSurface;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct TestRow {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    time: Option<String>,
    detail: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Check {
    call_id: String,
    command: String,
    /// It runs again. The counts are those of the run before.
    running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    took: Option<String>,
    passed: usize,
    failed: usize,
    failed_tests: Vec<TestRow>,
    passed_tests: Vec<TestRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    /// Newest first.
    checks: Vec<Check>,
}

/// One command, from its `exec_command` to the last `write_stdin` that
/// read from it.
struct Command<'a> {
    call_id: &'a str,
    line: &'a str,
    text: Vec<&'a str>,
    status: Option<CommandStatus>,
}

impl Command<'_> {
    fn report(&self) -> Option<TestReport> {
        // Most commands are no test run, and this runs on every frame.
        let hints = ["passed", "failed", "--- PASS", "--- FAIL"];
        let may = |text: &&str| hints.iter().any(|hint| text.contains(hint));
        self.text.iter().any(may).then_some(())?;
        test_report::read(&self.text.join("\n"))
    }
}

fn status(data: &CallData) -> Option<CommandStatus> {
    let details = data.result.as_ref()?.details.as_ref()?;
    CommandStatus::parse(details).ok()
}

fn commands(run: &SurfaceRun) -> Vec<Command<'_>> {
    let mut commands: Vec<Command<'_>> = Vec::new();
    let cards = unique_tool_cards(run, MAX_CARDS, |card: &ToolCard| {
        matches!(card.tool.as_str(), "exec_command" | "write_stdin")
    });
    for card in cards {
        let text = card.data.result.as_ref().map_or("", |r| r.text.as_str());
        let now = status(&card.data);
        if card.tool == "exec_command" {
            let line = card.data.args.get("cmd").and_then(|cmd| cmd.as_str());
            commands.push(Command {
                call_id: &card.call_id,
                line: line.unwrap_or_default(),
                text: vec![text],
                status: now,
            });
        } else if let Some(process) = now.and_then(CommandStatus::process)
            && let Some(command) = commands.iter_mut().rev().find(|command| {
                matches!(command.status, Some(CommandStatus::Running { .. }))
                    && command.status.and_then(CommandStatus::process)
                        == Some(process)
            })
        {
            command.text.push(text);
            command.status = now;
        }
    }
    commands
}

fn rows(tests: &[Test], passed: bool, most: usize) -> Vec<TestRow> {
    tests
        .iter()
        .filter(|test| test.passed == passed)
        .take(most)
        .map(|test| TestRow {
            name: capped(&test.name, MAX_LABEL_BYTES),
            time: test.time.as_deref().map(|time| capped(time, 32)),
            detail: test
                .detail
                .iter()
                .map(|line| capped(line, MAX_LINE_BYTES))
                .collect(),
        })
        .collect()
}

fn check(command: &Command<'_>, report: &TestReport, running: bool) -> Check {
    Check {
        call_id: command.call_id.to_owned(),
        command: capped(command.line, MAX_LINE_BYTES),
        running,
        took: match command.status {
            Some(CommandStatus::Exited { elapsed_ms, .. }) => {
                Some(super::tool_output_surface::took(elapsed_ms))
            }
            _ => None,
        },
        passed: report.passed,
        failed: report.failed,
        failed_tests: rows(&report.tests, false, MAX_FAILED),
        passed_tests: rows(&report.tests, true, MAX_PASSED),
    }
}

/// The last result of each test command, the newest first. A command that
/// runs again keeps its last result until it ends.
fn checks(run: &SurfaceRun) -> Vec<Check> {
    let mut checks: Vec<Check> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut going = BTreeSet::new();
    for command in commands(run).into_iter().rev() {
        if checks.len() == MAX_CHECKS || seen.contains(command.line) {
            continue;
        }
        let ended =
            matches!(command.status, Some(CommandStatus::Exited { .. }));
        let running = run.is_live && !ended;
        if let Some(report) = command.report() {
            seen.insert(command.line);
            let running = running || going.contains(command.line);
            checks.push(check(&command, &report, running));
        } else if running {
            going.insert(command.line);
        }
    }
    checks
}

impl ClientSurface for ChecksSurface {
    fn key(&self) -> &'static str {
        "run_checks"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let run = host.selected_run()?;
        let view = View {
            run: run.id.0.to_string(),
            checks: checks(&run),
        };
        Some(ClientSurfaceOutput::view_only(
            serde_json::to_value(view).ok()?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Arc};

    use heiko_agent::tool::RunId;
    use heiko_ui_plugin::CallResult;
    use serde_json::{Value, json};

    use super::*;

    fn card(
        id: &str,
        tool: &str,
        args: Value,
        end: Option<(&str, Value)>,
    ) -> ToolCard {
        let mut card = ToolCard::new(id, tool, args.clone());
        card.data = Arc::new(CallData {
            args,
            result: end.map(|(text, term)| CallResult {
                text: text.into(),
                details: Some(json!({ "term": term })),
                error: false,
            }),
            ..CallData::default()
        });
        card
    }

    fn exec(id: &str, cmd: &str, end: Option<(&str, Value)>) -> ToolCard {
        card(id, "exec_command", json!({ "cmd": cmd }), end)
    }

    fn exited(code: i32) -> Value {
        json!({"status": "exited", "exitCode": code, "elapsedMs": 41_200})
    }

    fn seen(is_live: bool, tool_cards: Vec<ToolCard>) -> Vec<Check> {
        checks(&SurfaceRun {
            id: RunId("run".into()),
            is_live,
            checkout: None,
            change: None,
            tool_cards,
            plugin_states: BTreeMap::new(),
        })
    }

    const FAILED: &str =
        "FAIL [ 0.1s] app a\nSummary [ 1s] 2 tests run: 1 passed, 1 failed";
    const PASSED: &str = "Summary [ 1s] 2 tests run: 2 passed, 0 skipped";

    #[test]
    fn a_command_shows_its_last_result_and_others_are_no_checks() {
        let cards = vec![
            exec("1", "test", Some((FAILED, exited(1)))),
            exec("2", "ls", Some(("2 files", exited(0)))),
            exec(
                "3",
                "lint",
                Some(("test result: ok. 1 passed; 0 failed", exited(0))),
            ),
            exec("4", "test", Some((PASSED, exited(0)))),
        ];
        let checks = seen(true, cards);
        let shown: Vec<_> = checks
            .iter()
            .map(|c| (c.command.as_str(), c.passed, c.failed, c.running))
            .collect();
        assert_eq!(shown, [("test", 2, 0, false), ("lint", 1, 0, false)]);
        assert_eq!(checks[0].took.as_deref(), Some("41 s"));
    }

    #[test]
    fn a_check_that_runs_again_keeps_its_result_until_it_ends() {
        let cards = vec![
            exec("1", "test", Some((FAILED, exited(1)))),
            exec("2", "test", None),
        ];
        let going = seen(true, cards.clone());
        assert_eq!((going.len(), going[0].running), (1, true));
        assert_eq!(going[0].failed_tests[0].name, "app a");
        // A stopped session leaves the call without an end.
        assert!(!seen(false, cards)[0].running);
    }

    #[test]
    fn a_long_command_ends_in_the_call_that_read_its_end() {
        let going = json!({"status": "running", "process": 7, "elapsedMs": 9});
        let end = json!({
            "status": "exited", "process": 7, "exitCode": 0, "elapsedMs": 9,
        });
        let cards = vec![
            exec("1", "test", Some(("Compiling", going))),
            card("2", "write_stdin", json!({}), Some((PASSED, end))),
        ];
        let checks = seen(true, cards);
        assert_eq!((checks[0].passed, checks[0].running), (2, false));
        assert_eq!(checks[0].call_id, "1");
    }
}
