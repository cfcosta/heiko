//! A command's card (`.card` of `.ol` lines): what the model got of its
//! output, line by line, the lines it wrote in red as failures, and a
//! foot that says how it ended. A test run's row says what its summary
//! does: `2 failed`, or `4,391 passed, 88.5 s`.

use heiko_ui_data::format::grouped;
use heiko_ui_plugin::{
    CallData,
    step::{Body, Receipt},
    tree::Tone,
};
use serde_json::Value;

use super::term::{SeenLine, TermOutput};

/// A command's call, as its step says it.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub receipt: Vec<Receipt>,
    pub body: Option<Body>,
    /// `exit 100`: the command failed.
    pub failed: Option<String>,
    /// The call left the command running, to be told of its end: its row
    /// has the working mark until the end comes ([`CallData::later`]).
    pub going: bool,
}

/// The card of an `exec_command` or `write_stdin` call. `cut` says a
/// plugin cut what the model got: its marks read back, and the full
/// output is the host's to open.
pub fn card(tool: &str, data: &CallData, cut: bool) -> Card {
    if let Some(end) = data
        .later
        .as_ref()
        .and_then(heiko_ui_plugin::Later::ended)
        .and_then(LaterEnd::of)
    {
        return end.card();
    }
    let term = TermOutput::of(data, cut);
    let ended = data.result.is_some()
        && term.as_ref().is_none_or(|term| {
            term.end.is_some_and(|end| {
                end.status == super::term::TermStatus::Exited
            })
        });
    let lines = super::output_lines(data);
    if !ended {
        // Going on: how it stands, and its output so far.
        let receipt = super::outcome(data)
            .into_iter()
            .chain(super::command_label(tool, data))
            .collect();
        // Left running with `notify`, its end comes later, unless heiko
        // started again since (`Later::Unseen`).
        let going = tool == "exec_command"
            && data.result.is_some()
            && data.later.is_none()
            && data.args.get("notify").and_then(Value::as_bool) == Some(true);
        return Card {
            receipt,
            body: (!lines.is_empty()).then(|| Body::output(lines)),
            failed: None,
            going,
        };
    }
    let seen: Vec<SeenLine> = match &term {
        Some(term) => term.seen_lines(),
        None => lines.into_iter().map(SeenLine::Text).collect(),
    };
    let red = term.as_ref().map(|term| red_lines(&term.bytes));
    let mut shown = Vec::new();
    let mut bad = Vec::new();
    let mut quiet = Vec::new();
    for line in seen {
        match line {
            SeenLine::Text(text) => {
                if red.as_ref().is_some_and(|red| {
                    red.iter().any(|line| line == text.trim())
                }) {
                    bad.push(shown.len());
                }
                shown.push(text);
            }
            SeenLine::Omitted(count) => {
                quiet.push(shown.len());
                shown.push(format!("[{count} lines omitted]"));
            }
            SeenLine::Note(_) => {}
        }
    }
    // The line heiko adds to say how it ended is the foot's to say.
    while shown.last().is_some_and(|line| {
        line.trim().is_empty()
            || line.starts_with("Command exited with code ")
            || (line.starts_with("[process ") && line.contains(" exited "))
    }) {
        shown.pop();
    }
    bad.retain(|at| *at < shown.len());
    quiet.retain(|at| *at < shown.len());
    let code = term
        .as_ref()
        .and_then(|term| term.end?.exit_code)
        .map(i64::from)
        .or_else(|| match super::outcome(data)? {
            Receipt::Stamp { text, .. } => {
                text.strip_prefix("exit ")?.parse().ok()
            }
            _ => None,
        });
    let summary = Summary::of(&shown);
    let elapsed = data
        .result
        .as_ref()
        .and_then(|result| {
            result.details.as_ref()?.get("term")?.get("elapsedMs")
        })
        .and_then(Value::as_u64)
        .map(|ms| ms as f64 / 1000.0);
    let failed = code
        .filter(|code| *code != 0)
        .map(|code| format!("exit {code}"));
    // The row says the summary; else how it ended, when it failed, or
    // how much it wrote. A duration is said once: beside a passing
    // summary, else in the foot.
    let (receipt, said_time) = match &summary {
        Some(summary) if summary.failed > 0 => (
            Receipt::stamp(
                format!("{} failed", grouped(summary.failed)),
                Tone::Bad,
            ),
            false,
        ),
        Some(summary) => match summary.secs {
            Some(secs) => (
                Receipt::measure(format!(
                    "{} passed, {}",
                    grouped(summary.passed),
                    seconds(secs)
                )),
                true,
            ),
            None => (
                Receipt::measure(format!("{} passed", grouped(summary.passed))),
                false,
            ),
        },
        None => match &failed {
            Some(failed) => (Receipt::stamp(failed.clone(), Tone::Bad), false),
            None => (Receipt::count(shown.len(), "line"), false),
        },
    };
    let time = summary
        .as_ref()
        .and_then(|summary| summary.secs)
        .or(elapsed);
    let foot = code
        .map(|code| format!("exit {code}"))
        .into_iter()
        .chain(time.filter(|_| !said_time).map(seconds))
        .collect();
    let body = (!shown.is_empty()).then(|| Body::Output {
        lines: shown,
        bad: red.map(|_| bad),
        quiet,
        foot,
        copy: !cut,
    });
    Card {
        receipt: vec![receipt],
        body,
        failed,
        going: false,
    }
}

/// `4.4 s`.
fn seconds(secs: f64) -> String {
    format!("{secs:.1} s")
}

/// The end of a command its call left running, as it came after the
/// call (`heiko_tools_host`'s `later_end`): how it exited and how long it
/// ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaterEnd {
    pub code: i64,
    pub elapsed_ms: Option<u64>,
}

impl LaterEnd {
    /// From a call's later details; none unless they say it exited.
    pub fn of(details: &Value) -> Option<Self> {
        let term = details.get("term")?;
        if term.get("status").and_then(Value::as_str) != Some("exited") {
            return None;
        }
        Some(Self {
            code: term.get("exitCode").and_then(Value::as_i64)?,
            elapsed_ms: term.get("elapsedMs").and_then(Value::as_u64),
        })
    }

    /// Its row: `exit 0 · 12 s`, red with the failed mark when it exited
    /// with another code. Its output is `write_stdin`'s to read: the end
    /// carries none.
    pub fn card(self) -> Card {
        let failed = (self.code != 0).then(|| format!("exit {}", self.code));
        let tone = if failed.is_some() {
            Tone::Bad
        } else {
            Tone::Good
        };
        let receipt = std::iter::once(Receipt::stamp(
            format!("exit {}", self.code),
            tone,
        ))
        .chain(self.elapsed_ms.map(|ms| Receipt::measure(took(ms))))
        .collect();
        Card {
            receipt,
            body: None,
            failed,
            going: false,
        }
    }
}

/// How long a command ran: `4.4 s`, `12 s`, `2 m 05 s`.
pub fn took(ms: u64) -> String {
    match ms / 1000 {
        0..10 => seconds(ms as f64 / 1000.0),
        secs @ 10..60 => format!("{secs} s"),
        secs => format!("{} m {:02} s", secs / 60, secs % 60),
    }
}

/// What a test run's summary line says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub passed: usize,
    pub failed: usize,
    pub secs: Option<f64>,
}

impl Summary {
    /// The last summary in `lines`: nextest's (`Summary [ 4.400s] 52
    /// tests run: 50 passed, 2 failed`), the standard test harness's
    /// (`test result: FAILED. 50 passed; 2 failed; … finished in
    /// 4.40s`) or pytest's (`=== 10 passed, 2 failed in 1.23s ===`).
    pub fn of(lines: &[String]) -> Option<Self> {
        lines.iter().rev().find_map(|line| Self::line(line))
    }

    fn line(line: &str) -> Option<Self> {
        let line = line.trim();
        let counted = |word: &str| count_before(line, word);
        if let Some((head, tail)) = line.split_once(" tests run: ") {
            let secs = head
                .split_once('[')
                .and_then(|(_, rest)| rest.split_once("s]"))
                .and_then(|(secs, _)| secs.trim().parse().ok());
            return Some(Self {
                passed: count_before(tail, "passed").unwrap_or(0),
                failed: count_before(tail, "failed").unwrap_or(0),
                secs,
            });
        }
        if line.starts_with("test result:") {
            let secs = line
                .split_once("finished in ")
                .and_then(|(_, rest)| rest.strip_suffix('s'))
                .and_then(|secs| secs.parse().ok());
            return Some(Self {
                passed: counted("passed")?,
                failed: counted("failed").unwrap_or(0),
                secs,
            });
        }
        if line.starts_with('=') && line.ends_with('=') {
            let inner = line.trim_matches('=').trim();
            let (counts, secs) = match inner.rsplit_once(" in ") {
                Some((counts, secs)) => {
                    (counts, secs.trim_end_matches('s').parse::<f64>().ok())
                }
                None => (inner, None),
            };
            let passed = count_before(counts, "passed");
            let failed = count_before(counts, "failed");
            if passed.is_none() && failed.is_none() {
                return None;
            }
            return Some(Self {
                passed: passed.unwrap_or(0),
                failed: failed.unwrap_or(0),
                secs,
            });
        }
        None
    }
}

/// The number written just before `word` in `text`, commas aside:
/// `4,391 passed` → 4391.
fn count_before(text: &str, word: &str) -> Option<usize> {
    let at = text.find(&format!(" {word}"))?;
    let digits: String = text[..at]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit() || *c == ',')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .filter(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// The lines of a terminal's output that start in red, as a program
/// marks what failed (`FAIL`, `error:`), without their colors and
/// trimmed. A line a carriage return went back over starts again.
pub fn red_lines(bytes: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut lines = Vec::new();
    let (mut line, mut red, mut led_red) = (String::new(), false, None);
    let mut end = |line: &mut String, led_red: &mut Option<bool>| {
        if *led_red == Some(true) {
            lines.push(line.trim().to_owned());
        }
        line.clear();
        *led_red = None;
    };
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                if chars.peek() != Some(&'[') {
                    chars.next();
                    continue;
                }
                chars.next();
                let mut params = String::new();
                let mut last = None;
                for c in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&c) {
                        last = Some(c);
                        break;
                    }
                    params.push(c);
                }
                if last == Some('m') {
                    for param in params.split(';') {
                        match param.parse::<u16>().unwrap_or(0) {
                            0 | 39 => red = false,
                            31 | 91 => red = true,
                            30..=37 | 90..=97 => red = false,
                            _ => {}
                        }
                    }
                }
            }
            '\n' => end(&mut line, &mut led_red),
            // A line a terminal ends with "\r\n" ends there; a lone
            // "\r" goes back to its start, to be written over.
            '\r' if chars.peek() == Some(&'\n') => {}
            '\r' => {
                line.clear();
                led_red = None;
            }
            c => {
                if led_red.is_none() && !c.is_whitespace() {
                    led_red = Some(red);
                }
                line.push(c);
            }
        }
    }
    end(&mut line, &mut led_red);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<String> {
        text.lines().map(str::to_owned).collect()
    }

    /// A summary is read from each harness's own line.
    #[test]
    fn a_summary_reads_each_harness() {
        let nextest =
            lines("     Summary [   4.400s] 52 tests run: 50 passed, 2 failed");
        assert_eq!(
            Summary::of(&nextest),
            Some(Summary {
                passed: 50,
                failed: 2,
                secs: Some(4.4)
            })
        );
        let grouped = lines(
            "     Summary [  88.514s] 4,391 tests run: 4,391 passed, 12 skipped",
        );
        assert_eq!(Summary::of(&grouped).unwrap().passed, 4391);
        let libtest = lines(
            "test result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.52s",
        );
        assert_eq!(
            Summary::of(&libtest),
            Some(Summary {
                passed: 3,
                failed: 1,
                secs: Some(0.52)
            })
        );
        let pytest = lines("===== 10 passed, 2 failed in 1.23s =====");
        assert_eq!(
            Summary::of(&pytest),
            Some(Summary {
                passed: 10,
                failed: 2,
                secs: Some(1.23)
            })
        );
        assert_eq!(Summary::of(&lines("FAIL [ 0.1s] a::b\nok")), None);
    }

    /// Whatever the counts and the time, nextest's summary line reads
    /// back as it was written, its numbers grouped by thousands.
    #[hegel::test(test_cases = 200)]
    fn a_nextest_summary_reads_back(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let passed: usize = tc.draw(gs::integers().max_value(2_000_000));
        let failed: usize = tc.draw(gs::integers().max_value(2_000_000));
        let ms: u32 = tc.draw(gs::integers().max_value(10_000_000));
        let secs = f64::from(ms) / 1000.0;
        let mut tail = format!("{} passed", grouped(passed));
        if failed > 0 {
            tail.push_str(&format!(", {} failed", grouped(failed)));
        }
        let line = format!(
            "     Summary [{secs:>8.3}s] {} tests run: {tail}, 3 skipped",
            grouped(passed + failed)
        );
        let read = Summary::of(&[line]).expect("a summary");
        assert_eq!((read.passed, read.failed), (passed, failed));
        assert!((read.secs.unwrap() - secs).abs() < 0.0005);
    }

    /// A failed test run (the board `tool-states`): its row says how
    /// many failed, its red lines are the failures, and its foot says
    /// the exit code and the time, with Copy.
    #[test]
    fn a_failed_test_run_is_the_boards_card() {
        use base64::Engine as _;
        let raw = "\x1b[1;31m        FAIL\x1b[0m [   0.031s] a::b\n\
                   \x20 lane 3 resumed\n\
                   \x1b[1;35m     Summary\x1b[0m [   4.400s] 52 tests run: 50 passed, 2 \x1b[1;31mfailed\x1b[0m\n";
        let text = "        FAIL [   0.031s] a::b\n  lane 3 resumed\n     \
                    Summary [   4.400s] 52 tests run: 50 passed, 2 failed\n\n\
                    Command exited with code 100";
        let data = CallData {
            result: Some(heiko_ui_plugin::CallResult {
                text: text.into(),
                details: Some(serde_json::json!({ "term": {
                    "cols": 120, "rows": 40, "status": "exited",
                    "exitCode": 100, "chunks": 1,
                    "bytes": base64::engine::general_purpose::STANDARD
                        .encode(raw),
                }})),
                error: true,
            }),
            ..CallData::default()
        };
        let card = card("exec_command", &data, false);
        assert_eq!(card.receipt, [Receipt::stamp("2 failed", Tone::Bad)]);
        assert_eq!(card.failed.as_deref(), Some("exit 100"));
        let Some(Body::Output {
            lines,
            bad,
            foot,
            copy,
            ..
        }) = card.body
        else {
            panic!("an output");
        };
        assert_eq!(lines.len(), 3);
        assert_eq!(bad, Some(vec![0]));
        assert_eq!(foot, ["exit 100", "4.4 s"]);
        assert!(copy);
    }

    /// A background `exec_command` (`notify`) and its end: while it runs
    /// its row has the working mark and says `process 5`, never the word
    /// `running`; once its end comes after the call, the same row says
    /// `exit 0 · 12 s`, or, red with the failed mark, `exit 1 · 2 m 05
    /// s`, with no output of its own. A row heiko started again under
    /// (`Later::Unseen`) stops going.
    #[test]
    fn a_background_command_ends_in_its_own_row() {
        let running = CallData {
            args: serde_json::json!({"cmd": "nix build", "notify": true}),
            result: Some(heiko_ui_plugin::CallResult {
                text: "building…\n\nprocess 5 is still running: …".into(),
                details: Some(serde_json::json!({"term": {
                    "cols": 120, "rows": 40, "status": "running",
                    "exitCode": null, "elapsedMs": 10_000, "process": 5,
                    "chunks": 0, "outputBytes": 0, "replay": "stream",
                    "bytes": ""}})),
                error: false,
            }),
            ..CallData::default()
        };
        let going = card("exec_command", &running, false);
        assert!(going.going);
        assert_eq!(going.receipt, [Receipt::measure("process 5")]);
        assert_eq!(going.failed, None);
        let end = |code: i64, ms: u64| CallData {
            later: Some(heiko_ui_plugin::Later::Ended(serde_json::json!({
                "term": {"status": "exited", "exitCode": code,
                    "elapsedMs": ms, "process": 5}}))),
            ..running.clone()
        };
        let passed = card("exec_command", &end(0, 12_400), false);
        assert_eq!(
            passed,
            Card {
                receipt: vec![
                    Receipt::stamp("exit 0", Tone::Good),
                    Receipt::measure("12 s"),
                ],
                body: None,
                failed: None,
                going: false,
            }
        );
        let failed = card("exec_command", &end(1, 125_000), false);
        assert_eq!(
            failed.receipt,
            [
                Receipt::stamp("exit 1", Tone::Bad),
                Receipt::measure("2 m 05 s")
            ]
        );
        assert_eq!(failed.failed.as_deref(), Some("exit 1"));
        assert!(!failed.going);
        let unseen = CallData {
            later: Some(heiko_ui_plugin::Later::Unseen),
            ..running.clone()
        };
        let gone = card("exec_command", &unseen, false);
        assert!(!gone.going);
        assert_eq!(gone.receipt, [Receipt::measure("process 5")]);
        // Without `notify` nothing tells of its end: it never goes.
        let quiet = CallData {
            args: serde_json::json!({"cmd": "nix build"}),
            ..running
        };
        assert!(!card("exec_command", &quiet, false).going);
    }

    /// How long a command ran reads as a person says it.
    #[test]
    fn a_run_time_reads_as_said() {
        assert_eq!(took(400), "0.4 s");
        assert_eq!(took(9_950), "9.9 s");
        assert_eq!(took(12_400), "12 s");
        assert_eq!(took(60_000), "1 m 00 s");
        assert_eq!(took(3_725_000), "62 m 05 s");
    }

    /// A line is red when its first letters are, whatever comes after.
    #[test]
    fn red_lines_are_those_that_start_red() {
        let bytes = "\x1b[1;31m        FAIL\x1b[0m [ 0.031s] a::b\n\
                     \x20 lane 3 resumed\n\
                     \x1b[1;35m     Summary\x1b[0m [ 4.4s] 2 \x1b[1;31mfailed\x1b[0m\n\
                     \x1b[1;36m  Building\x1b[0m [==>] 1/2\r\x1b[K\x1b[31merror\x1b[0m: x\n";
        assert_eq!(
            red_lines(bytes.as_bytes()),
            ["FAIL [ 0.031s] a::b", "error: x"]
        );
    }

    /// Pinned: a terminal ends its lines with "\r\n", and the "\r" took
    /// the red line back to its start before it ended, so no line of a
    /// real run was ever red.
    #[test]
    fn red_lines_end_at_a_terminals_line_ends() {
        let bytes = "\x1b[1;31m        FAIL\x1b[0m [ 0.031s] a::b\r\n\
                     \x20 lane 3 resumed\r\n";
        assert_eq!(red_lines(bytes.as_bytes()), ["FAIL [ 0.031s] a::b"]);
    }

    /// For any output, its lines ended with "\r\n" are as red as ended
    /// with "\n".
    #[hegel::test(test_cases = 300)]
    fn red_lines_read_any_line_end_alike(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let n = tc.draw(gs::integers::<usize>().max_value(8));
        let lines: Vec<String> = (0..n)
            .map(|_| {
                let lead = tc.draw(gs::sampled_from(vec![
                    "",
                    "\x1b[1;31m",
                    "\x1b[31m",
                    "\x1b[1;35m",
                    "\x1b[0m",
                ]));
                let word = tc.draw(gs::sampled_from(vec![
                    "  FAIL",
                    "ok",
                    "error",
                    "  Summary",
                    "",
                ]));
                format!("{lead}{word}\x1b[0m tail")
            })
            .collect();
        let lf: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let crlf: String =
            lines.iter().map(|line| format!("{line}\r\n")).collect();
        assert_eq!(red_lines(crlf.as_bytes()), red_lines(lf.as_bytes()));
    }
}
