//! What a test runner printed, read back: how many tests passed, which
//! failed and why. Knows nextest, `cargo test`, pytest, Jest, Vitest and
//! `go test -v`.

use std::collections::BTreeMap;

/// A failure's own words are cut here. The transcript has the rest.
const MAX_DETAIL_LINES: usize = 12;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TestReport {
    pub passed: usize,
    pub failed: usize,
    /// The tests the output names, in the order they first appear. A
    /// quiet runner names only those that failed.
    pub tests: Vec<Test>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Test {
    pub name: String,
    pub passed: bool,
    /// As the runner wrote it: `0.019s`, `5 ms`.
    pub time: Option<String>,
    /// What it said as it failed.
    pub detail: Vec<String>,
}

/// None for output that no test runner wrote.
pub fn read(text: &str) -> Option<TestReport> {
    let mut reader = Reader::default();
    for line in text.lines() {
        reader.line(&plain(line));
    }
    reader.finish()
}

#[derive(Default)]
struct Reader {
    tests: Vec<Test>,
    by_name: BTreeMap<String, usize>,
    /// `(passed, failed)`, summed: `cargo test` ends each binary with one.
    summary: Option<(usize, usize)>,
    /// nextest shows what a failed test's own `cargo test` harness
    /// printed. That is not a run of its own.
    nextest: bool,
    /// The failed test whose output is being read, and whether its
    /// message began.
    telling: Option<(usize, bool)>,
}

impl Reader {
    fn line(&mut self, line: &str) {
        let trimmed = line.trim();
        self.nextest |= trimmed.starts_with("PASS [")
            || trimmed.starts_with("FAIL [")
            || trimmed.starts_with("Nextest run ID");
        if self.nextest
            && (trimmed.starts_with("test ") || trimmed.starts_with("---- "))
        {
            return;
        }
        if let Some((passed, failed)) = summary(trimmed) {
            let (p, f) = self.summary.unwrap_or_default();
            self.summary = Some((p + passed, f + failed));
            self.telling = None;
        } else if let Some((name, passed, time)) = outcome(trimmed) {
            let at = self.test(name, passed);
            self.tests[at].time =
                time.map(str::to_owned).or(self.tests[at].time.take());
            self.telling = (!passed).then_some((at, false));
        } else if let Some(name) = output_of(trimmed) {
            let at = self.test(name, false);
            self.telling = Some((at, false));
        } else {
            self.tell(line);
        }
    }

    fn test(&mut self, name: &str, passed: bool) -> usize {
        let at = *self.by_name.entry(name.to_owned()).or_insert_with(|| {
            self.tests.push(Test {
                name: name.to_owned(),
                passed,
                time: None,
                detail: Vec::new(),
            });
            self.tests.len() - 1
        });
        self.tests[at].passed = passed;
        at
    }

    fn tell(&mut self, line: &str) {
        let Some((at, began)) = self.telling else {
            return;
        };
        let trimmed = line.trim();
        let detail = &mut self.tests[at].detail;
        if !began {
            let panic = trimmed.starts_with("thread '")
                && trimmed.contains("panicked at");
            let raised = trimmed.starts_with("E  ")
                || trimmed.starts_with("AssertionError")
                || trimmed.starts_with("Error:");
            if (panic || raised) && detail.is_empty() {
                let place = trimmed.split_once("panicked at ");
                let first = match place {
                    Some((_, place)) if panic => place.trim_end_matches(':'),
                    _ => trimmed,
                };
                detail.push(first.to_owned());
                self.telling = Some((at, true));
            }
        } else if trimmed.is_empty()
            || trimmed.starts_with("note: run with")
            || trimmed.starts_with('─')
            || detail.len() >= MAX_DETAIL_LINES
        {
            self.telling = None;
        } else {
            detail.push(line.trim_end().to_owned());
        }
    }

    fn finish(self) -> Option<TestReport> {
        let count = |passed| {
            self.tests
                .iter()
                .filter(|test| test.passed == passed)
                .count()
        };
        let counted = (count(true), count(false));
        // Names alone are not enough: any program can print a check mark.
        let (passed, failed) =
            self.summary.or_else(|| self.go().then_some(counted))?;
        Some(TestReport {
            passed,
            failed,
            tests: self.tests,
        })
    }

    /// `go test -v` prints no totals, and every name begins with `Test`.
    fn go(&self) -> bool {
        !self.tests.is_empty()
            && self.tests.iter().all(|test| test.name.starts_with("Test"))
    }
}

/// `(passed, failed)` of a runner's closing line.
fn summary(line: &str) -> Option<(usize, usize)> {
    let words: Vec<&str> = line
        .split(|c: char| c.is_whitespace() || ";|=()".contains(c))
        .map(|word| word.trim_end_matches(','))
        .filter(|word| !word.is_empty())
        .collect();
    let before = |word: &str| {
        let at = words.windows(2).find(|pair| pair[1] == word)?;
        at[0].replace(',', "").parse::<usize>().ok()
    };
    let nextest = line.starts_with("Summary [") && line.contains(" run: ");
    let cargo = line.starts_with("test result: ");
    let jest = line
        .strip_prefix("Tests")
        .is_some_and(|rest| rest.starts_with([':', ' ']));
    let pytest = line.trim_matches('=').trim().ends_with('s')
        && line.contains(" in ")
        && (line.starts_with('=')
            || line.starts_with(|c: char| c.is_ascii_digit()));
    if !(nextest || cargo || jest || pytest) {
        return None;
    }
    let passed = before("passed");
    let failed = [before("failed"), before("errors"), before("error")];
    let failed = failed.into_iter().flatten().reduce(|a, b| a + b);
    if passed.is_none() && failed.is_none() {
        return None;
    }
    Some((passed.unwrap_or(0), failed.unwrap_or(0)))
}

/// `(name, passed, time)` of a line that says how one test ended.
fn outcome(line: &str) -> Option<(&str, bool, Option<&str>)> {
    // nextest: `PASS [   0.004s] (1/9) crate module::test`.
    for (word, passed) in [("PASS [", true), ("FAIL [", false)] {
        if let Some((time, rest)) = line
            .strip_prefix(word)
            .and_then(|rest| rest.split_once(']'))
        {
            let rest = rest.trim_start();
            let name = match rest.strip_prefix('(') {
                Some(counted) => counted.split_once(')')?.1.trim_start(),
                None => rest,
            };
            return Some((name, passed, Some(time.trim())));
        }
    }
    // cargo test: `test module::test ... ok`.
    if let Some((name, end)) = line
        .strip_prefix("test ")
        .and_then(|l| l.split_once(" ... "))
    {
        return match end.split_whitespace().next()? {
            "ok" => Some((name, true, None)),
            "FAILED" => Some((name, false, None)),
            _ => None,
        };
    }
    // go: `--- FAIL: TestName (0.02s)`.
    for (word, passed) in [("--- PASS: ", true), ("--- FAIL: ", false)] {
        if let Some(rest) = line.strip_prefix(word) {
            let (name, time) = timed(rest);
            return Some((name, passed, time));
        }
    }
    // pytest: `FAILED tests/a.py::test - why`, `tests/a.py::test PASSED`.
    if let Some(rest) = line.strip_prefix("FAILED ") {
        let name = rest.split(" - ").next()?;
        return name.contains("::").then_some((name, false, None));
    }
    for (word, passed) in [(" PASSED", true), (" FAILED", false)] {
        if let Some((name, _)) = line.split_once(word)
            && name.contains("::")
            && !name.contains(' ')
        {
            return Some((name, passed, None));
        }
    }
    // Jest and Vitest: `✓ says why (3 ms)`.
    for (mark, passed) in [('✓', true), ('✕', false), ('×', false)] {
        if let Some(rest) = line.strip_prefix(mark) {
            let (name, time) = timed(rest.trim_start());
            return (!name.is_empty()).then_some((name, passed, time));
        }
    }
    None
}

/// Splits `name (3 ms)`.
fn timed(line: &str) -> (&str, Option<&str>) {
    match line
        .strip_suffix(')')
        .and_then(|line| line.rsplit_once(" ("))
    {
        Some((name, time))
            if time.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (name, Some(time))
        }
        _ => (line, None),
    }
}

/// The failed test whose output follows: `--- STDERR: crate test ---`,
/// `---- module::test stdout ----`, `● suite › test`.
fn output_of(line: &str) -> Option<&str> {
    if let Some(name) = line
        .strip_prefix("--- STDERR: ")
        .or_else(|| line.strip_prefix("--- STDOUT: "))
    {
        return Some(name.trim_end_matches('-').trim());
    }
    line.strip_prefix("---- ")?
        .strip_suffix(" stdout ----")
        .filter(|name| !name.contains(' '))
}

/// `line` without its terminal colours.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            chars.by_ref().find(|c| ('@'..='~').contains(c));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn counts(text: &str) -> Option<(usize, usize)> {
        read(text).map(|report| (report.passed, report.failed))
    }

    #[test]
    fn each_known_runner_gives_its_counts() {
        for (text, want) in [
            (
                "Summary [ 4.200s] 12 tests run: 11 passed, 1 failed",
                (11, 1),
            ),
            (
                "Summary [ 88.5s] 4,391 tests run: 4,391 passed, 2 skipped",
                (4391, 0),
            ),
            (
                "test result: ok. 18 passed; 0 failed; 1 ignored\n\
                 test result: FAILED. 15 passed; 3 failed; 0 ignored",
                (33, 3),
            ),
            ("===== 10 passed, 2 failed in 1.42s =====", (10, 2)),
            ("3 passed, 1 failed, 2 errors in 0.5s", (3, 3)),
            ("Tests:       2 failed, 10 passed, 12 total", (10, 2)),
            (" Tests  1 failed | 9 passed (10)", (9, 1)),
            ("--- PASS: TestA (0.00s)\n--- FAIL: TestB (0.02s)", (1, 1)),
        ] {
            assert_eq!(counts(text), Some(want), "{text}");
        }
    }

    #[test]
    fn other_output_is_not_a_test_run() {
        for text in [
            "",
            "Finished in 3s",
            "\u{2713} built the site (3 ms)",
            "12 files passed the filter",
            "Tests are in tests/",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }

    /// nextest prints a failure twice, with the inner harness's report
    /// between.
    #[test]
    fn a_nextest_failure_counts_once_and_keeps_its_message() {
        let report = read(
            "\u{1b}[1;32m        PASS\u{1b}[0m [   0.293s] (1/2) app a::one\n\
             \u{1b}[1;31m        FAIL\u{1b}[0m [   0.019s] (2/2) app a::two\n\
             \x20 stdout \u{2500}\u{2500}\n\
             \x20   running 1 test\n\
             \x20   test a::two ... FAILED\n\
             \x20   test result: FAILED. 0 passed; 1 failed; 0 ignored\n\
             \x20 stderr \u{2500}\u{2500}\n\
             \x20   thread 'a::two' (2) panicked at src/a.rs:14:9:\n\
             \x20   assertion failed\n\
             \x20     left: 1\n\
             \n\
             \x20   later words\n\
             \x20    Summary [   0.3s] 2 tests run: 1 passed, 1 failed\n\
             \x20       FAIL [   0.019s] (2/2) app a::two\n",
        )
        .unwrap();
        assert_eq!((report.passed, report.failed), (1, 1));
        let [one, two] = &report.tests[..] else {
            panic!("{report:?}")
        };
        assert_eq!((one.name.as_str(), one.passed), ("app a::one", true));
        assert_eq!((two.name.as_str(), two.passed), ("app a::two", false));
        assert_eq!(two.time.as_deref(), Some("0.019s"));
        assert_eq!(
            two.detail,
            ["src/a.rs:14:9", "    assertion failed", "      left: 1"]
        );
    }

    #[test]
    fn a_cargo_failure_takes_the_output_printed_after_the_list() {
        let report = read(
            "test a::one ... ok\ntest a::two ... FAILED\n\
             test a::three ... ignored\n\nfailures:\n\n\
             ---- a::two stdout ----\n\
             thread 'a::two' panicked at src/a.rs:14:9:\nboom\n\
             note: run with `RUST_BACKTRACE=1`\n\
             test result: FAILED. 1 passed; 1 failed; 1 ignored\n",
        )
        .unwrap();
        assert_eq!(report.tests.len(), 2);
        assert_eq!(report.tests[1].detail, ["src/a.rs:14:9", "boom"]);
    }

    /// Whatever ran, the report names it with its end, once, in order.
    #[hegel::test(test_cases = 200)]
    fn a_report_says_what_the_runner_ran(tc: TestCase) {
        let count = tc.draw(gs::integers::<usize>().max_value(12));
        let ran: Vec<_> = (0..count).map(|_| tc.draw(gs::booleans())).collect();
        let failed = ran.iter().filter(|passed| !**passed).count();
        let passed = count - failed;
        let nextest = tc.draw(gs::booleans());
        let mut text = String::from("Compiling app\n");
        for (n, ok) in ran.iter().enumerate() {
            text += &match (nextest, ok) {
                (true, true) => format!("  PASS [ 0.0{n}s] app t{n}\n"),
                (true, false) => format!(
                    "  FAIL [ 0.0{n}s] app t{n}\n    test t{n} ... FAILED\n\
                     \x20   thread 't{n}' panicked at a.rs:{n}:1:\n    no\n"
                ),
                (false, true) => format!("test t{n} ... ok\n"),
                (false, false) => format!("test t{n} ... FAILED\n"),
            };
        }
        text += &if nextest {
            format!(
                "Summary [ 1s] {count} tests run: {passed} passed, {failed} failed\n"
            )
        } else {
            format!("test result: ok. {passed} passed; {failed} failed\n")
        };
        let report = read(&text).unwrap();
        assert_eq!((report.passed, report.failed), (passed, failed));
        let named: Vec<_> =
            report.tests.iter().map(|test| test.passed).collect();
        assert_eq!(named, ran);
        for test in report.tests.iter().filter(|t| nextest && !t.passed) {
            assert_eq!(test.detail.len(), 2, "{test:?}");
        }
    }
}
