//! Plugin test, property (Hegel), screen (headless Rune), and loop runner.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use heiko_codemode::result::{Failure, Item};
use heiko_luau::{
    Definition,
    Host,
    Options,
    Request,
    Source,
    ToolCall,
    ToolEntry,
    ToolReply,
};
use heiko_luau_plugins::TestKind;
use heiko_ui_plugin::luau::Root;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio_util::sync::CancellationToken;

use super::{Files, Loaded, Modules};
use crate::TestResult;

const TEST_LIMIT: Duration = Duration::from_secs(30);

impl Loaded {
    /// Runs the plugin's tests, each file in a fresh VM against fake
    /// runs, reaching nothing. A file that fails outside its cases is one
    /// failed result, named after the file.
    pub async fn test(&self, cancel: CancellationToken) -> Vec<TestResult> {
        self.tested(cancel, &Progress::default()).await.results
    }

    /// [`Self::test`], with the fixtures its files made (ADR 0053),
    /// telling `progress` how it goes.
    pub async fn tested(
        &self,
        cancel: CancellationToken,
        progress: &Progress,
    ) -> Tested {
        self.tested_with(cancel, progress, &TestOptions::default())
            .await
    }

    /// [`Self::tested`], configured by `options` (`--filter`, `--seed`,
    /// `--cases`, `--reproduce`, `--timeout`).
    pub async fn tested_with(
        &self,
        cancel: CancellationToken,
        progress: &Progress,
        options: &TestOptions,
    ) -> Tested {
        run_all_with(
            &self.declaration.name,
            self.modules.clone(),
            &self.files,
            cancel,
            progress,
            options,
        )
        .await
    }
}

/// How a package's tests go as they run, for a runner to show.
#[derive(Debug, Clone, Copy)]
pub enum Step<'a> {
    /// A test began: a file's cases, named after the file, or a
    /// property, machine or loop; a property says the cases it asks for.
    Began {
        file: &'a str,
        name: &'a str,
        kind: TestKind,
        cases: Option<u64>,
    },
    /// The property `name` of `file` began a case: the cases begun, and
    /// the case its first failure was found in. Several go on at once.
    Case {
        file: &'a str,
        name: &'a str,
        ran: u64,
        failed_at: Option<u64>,
    },
    /// A test ended.
    Ended(&'a TestResult),
}

/// Where [`Step`]s go: nowhere, unless made [`Progress::to`] a runner.
#[derive(Clone, Default)]
pub struct Progress(Option<Arc<Tell>>);

/// What a runner does with a [`Step`].
type Tell = dyn Fn(Step<'_>) + Send + Sync;

impl Progress {
    pub fn to(tell: impl Fn(Step<'_>) + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(tell)))
    }

    pub fn tell(&self, step: Step<'_>) {
        if let Some(tell) = &self.0 {
            tell(step);
        }
    }

    /// Tells that `result` ended, and gives it back.
    fn ended(&self, result: TestResult) -> TestResult {
        self.tell(Step::Ended(&result));
        result
    }
}

/// What a package's tests came to: each case's and property's result,
/// a fixture that failed to be made among them, and the fixtures made.
#[derive(Debug, Clone, Default)]
pub struct Tested {
    pub results: Vec<TestResult>,
    pub fixtures: Vec<Made>,
}

/// A fixture a test file made with `t.fixture`.
#[derive(Debug, Clone, PartialEq)]
pub struct Made {
    /// The file under `tests/` that made it, without `.luau`.
    pub file: String,
    pub name: String,
    pub value: Value,
}

/// One active headless Rune screen-test session driven by `t.screen` Luau
/// tests through the `tools.ui` bridge.
pub trait ScreenSession: Send {
    /// Handles a single synchronous `tools.ui(args)` call from Luau.
    fn call(&mut self, args: Value) -> Result<Value, String>;

    fn preview_checkpoint(
        &mut self,
    ) -> Option<heiko_ui_client::diagnostic::Inspection> {
        None
    }

    /// Builds an agent-friendly diagnostic block (screen snapshot, recent
    /// events/actions, and a saved PNG screenshot path) after a test fails.
    ///
    /// Called once per failed `t.screen` or `t.screen_property` test (after
    /// Hegel finishes shrinking), never on passing runs.
    fn failure_context(&mut self, _label: &str) -> Option<String> {
        None
    }
}

/// Identifies a diagnostic or fixture without putting its payload in a replay token.
pub fn preview_digest(value: &impl Serialize) -> String {
    Sha256::digest(serde_json::to_vec(value).expect("preview metadata is JSON"))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Factory injected into [`TestOptions`] by callers that link Rune (such as
/// `heiko-plugin` and `heiko-built-in-tests`), keeping `heiko-luau-plugins-host`
/// UI-toolkit-free.
pub trait ScreenRunner: Send + Sync {
    /// Starts a fresh headless Rune session for one `t.screen` test.
    fn start(&self) -> Result<Box<dyn ScreenSession>, String>;
}

/// Options controlling which tests run and how Hegel properties are configured
/// (`heiko-plugin test`).
#[derive(Clone, Default)]
pub struct TestOptions {
    /// Only run tests whose file or name contains this substring.
    pub filter: Option<String>,
    /// Exact file and test name for a scoped preview replay.
    pub exact: Option<(String, String)>,
    /// Override the deterministic per-property Hegel seed.
    pub seed: Option<u64>,
    /// Override the per-property case count (clamped to `1..=MOST_CASES`).
    pub cases: Option<u64>,
    /// Replay a Hegel reproduce blob without editing `.luau` files.
    pub reproduce: Option<String>,
    /// Override the per-property timeout (defaults to `PROPERTY_LIMIT`).
    pub timeout: Option<Duration>,
    /// Optional headless Rune runner for `t.screen` UI tests.
    pub screen_runner: Option<Arc<dyn ScreenRunner>>,
}

impl std::fmt::Debug for TestOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestOptions")
            .field("filter", &self.filter)
            .field("exact", &self.exact)
            .field("seed", &self.seed)
            .field("cases", &self.cases)
            .field("reproduce", &self.reproduce)
            .field("timeout", &self.timeout)
            .field("screen_runner", &self.screen_runner.is_some())
            .finish()
    }
}

impl TestOptions {
    /// Whether `file` or `name` matches `self.filter` (always true when no
    /// filter is set).
    pub fn matches(&self, file: &str, name: &str) -> bool {
        self.exact
            .as_ref()
            .is_none_or(|(expected_file, expected_name)| {
                expected_file == file && expected_name == name
            })
            && self.filter.as_deref().is_none_or(|filter| {
                file.contains(filter) || name.contains(filter)
            })
    }
}

/// Runs `files`' tests against `modules`, each file in a fresh VM,
/// reaching nothing; `name` names the folder. A file that fails outside
/// its cases is one failed result, named after the file.
pub async fn run_tests(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
) -> Vec<TestResult> {
    run_all(name, modules, files, cancel, &Progress::default())
        .await
        .results
}

/// [`run_tests`], with the fixtures the files made, telling `progress`
/// how it goes.
///
/// Its tests run in the [`crate::pool`], at once: each file's cases
/// first, which register what else runs, then each property and loop,
/// the costliest first. Results come in the order the files declare
/// them, as when they ran one by one, and a property's seed is its own,
/// so what they come to does not depend on the order they ran in.
pub async fn run_all(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
    progress: &Progress,
) -> Tested {
    run_all_with(
        name,
        modules,
        files,
        cancel,
        progress,
        &TestOptions::default(),
    )
    .await
}

/// [`run_all`], configured by `options` so filtered runs skip unselected
/// properties and loops and CLI overrides apply to every property.
pub async fn run_all_with(
    name: &str,
    modules: Arc<Modules>,
    files: &Files,
    cancel: CancellationToken,
    progress: &Progress,
    options: &TestOptions,
) -> Tested {
    use futures_util::future::{BoxFuture, join_all};

    let Root {
        module, subject, ..
    } = files.root;
    let digest = files.digest();
    let shared = Arc::new(files.clone());
    // Each file's cases, all at once: a file runs as a function, from the
    // script's first line, so its errors keep their line numbers.
    let ran = join_all(files.tests.iter().map(|(file, source)| {
        let script = format!(
            "local __test = function() {source}\nend\n\
             require(\"heiko_test\")\n\
             require(\"heiko\").test.{subject} = require(\"{module}\")\n\
             __test()\n\
             return {{ cases = require(\"heiko\")._run_tests(), \
             properties = require(\"heiko\")._properties(), \
             fixtures = require(\"heiko\")._run_fixtures(), \
             loops = require(\"heiko\")._loops(), \
             screens = require(\"heiko\")._screens() }}\n"
        );
        let (modules, cancel, progress) =
            (modules.clone(), cancel.clone(), progress.clone());
        let (name, file) = (name.to_owned(), file.clone());
        // What every other test waits on goes first.
        async move {
            crate::pool::run(u64::MAX, move || async move {
                let whole = format!("tests/{file}.luau");
                progress.tell(Step::Began {
                    file: &file,
                    name: &whole,
                    kind: TestKind::Case,
                    cases: None,
                });
                run(
                    &name,
                    modules,
                    None,
                    script,
                    Vec::new(),
                    TEST_LIMIT,
                    cancel,
                )
                .await
            })
            .await
            .unwrap_or_else(|why| (Value::Null, Some(Failed { why })))
        }
    }))
    .await;
    // What each file came to, in order: its cases' results, then the
    // properties and loops it registered, each a job of the pool.
    enum Slot {
        Done(Box<TestResult>),
        Pending(usize),
    }
    let mut slots = Vec::new();
    let mut pending: Vec<BoxFuture<'static, TestResult>> = Vec::new();
    let mut fixtures: Vec<Made> = Vec::new();
    for ((file, source), (value, error)) in files.tests.iter().zip(ran) {
        let whole = format!("tests/{file}.luau");
        if let Some(failed) = error {
            slots.push(Slot::Done(Box::new(progress.ended(TestResult {
                file: file.clone(),
                name: whole,
                passed: false,
                error: Some(failed.why),
                kind: TestKind::File,
                ..TestResult::default()
            }))));
            continue;
        }
        for case in value["cases"].as_array().into_iter().flatten() {
            let case_name =
                case["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &case_name) {
                continue;
            }
            slots.push(Slot::Done(Box::new(progress.ended(TestResult {
                file: file.clone(),
                name: case_name,
                passed: case["passed"] == true,
                error: case["error"].as_str().map(str::to_owned),
                millis: case["millis"].as_u64(),
                kind: TestKind::Case,
                ..TestResult::default()
            }))));
        }
        for fixture in value["fixtures"].as_array().into_iter().flatten() {
            let name = fixture["name"].as_str().unwrap_or_default().to_owned();
            let error = match fixture["error"].as_str() {
                Some(error) => Some(error.to_owned()),
                None if fixtures.iter().any(|made| made.name == name) => {
                    Some(format!("the fixture {name} is made twice"))
                }
                None => None,
            };
            match error {
                Some(error) => {
                    if options.matches(file, &format!("fixture {name}")) {
                        slots.push(Slot::Done(Box::new(progress.ended(
                            TestResult {
                                file: file.clone(),
                                name: format!("fixture {name}"),
                                passed: false,
                                error: Some(error),
                                kind: TestKind::Fixture,
                                ..TestResult::default()
                            },
                        ))));
                    }
                }
                None => fixtures.push(Made {
                    file: file.clone(),
                    name,
                    value: fixture["value"].clone(),
                }),
            }
        }
        for property in value["properties"].as_array().into_iter().flatten() {
            let property = Property {
                name: property["name"].as_str().unwrap_or_default().to_owned(),
                cases: property["cases"].as_u64(),
                reproduce: property["reproduce"].as_str().map(str::to_owned),
                kind: if property["machine"] == true {
                    TestKind::Machine
                } else {
                    TestKind::Property
                },
                screen: property["screen"] == true,
            };
            if !options.matches(file, &property.name) {
                continue;
            }
            // What it took the last time, or the cases it asks for, a
            // machine's each a run of steps.
            let asks = options.cases.or(property.cases).unwrap_or(CASES)
                * if property.kind == TestKind::Machine {
                    10
                } else {
                    1
                };
            let cost =
                crate::pool::took(name, file, &property.name).unwrap_or(asks);
            let source = PropertySource {
                name: name.to_owned(),
                modules: modules.clone(),
                digest: digest.clone(),
                file: file.clone(),
                script: property_script(source, module, subject),
            };
            let (cancel, progress, prop_opts) =
                (cancel.clone(), progress.clone(), options.clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let prop_file = source.file.clone();
                let prop_name = property.name.clone();
                let result = crate::pool::run(cost, move || async move {
                    run_property(
                        &source, property, &cancel, &telling, &prop_opts,
                    )
                    .await
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: prop_file,
                    name: prop_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Property,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
        for each in value["loops"].as_array().into_iter().flatten() {
            let loop_name =
                each["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &loop_name) {
                continue;
            }
            let cost = crate::pool::took(name, file, &loop_name).unwrap_or(300);
            let script = loop_script(source, module, subject);
            let (modules, shared, cancel, progress) = (
                modules.clone(),
                shared.clone(),
                cancel.clone(),
                progress.clone(),
            );
            let (name, file, spec) =
                (name.to_owned(), file.clone(), each["spec"].clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let fail_file = file.clone();
                let fail_name = loop_name.clone();
                let result = crate::pool::run(cost, move || async move {
                    telling.tell(Step::Began {
                        file: &file,
                        name: &loop_name,
                        kind: TestKind::Loop,
                        cases: None,
                    });
                    let began = std::time::Instant::now();
                    let mut result = run_loop(
                        &name, &modules, &shared, &file, &loop_name, &spec,
                        script, &cancel,
                    )
                    .await;
                    result.millis = Some(millis(began.elapsed()));
                    result
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: fail_file,
                    name: fail_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Loop,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
        for each in value["screens"].as_array().into_iter().flatten() {
            let screen_name =
                each["name"].as_str().unwrap_or_default().to_owned();
            if !options.matches(file, &screen_name) {
                continue;
            }
            let Some(runner) = options.screen_runner.clone() else {
                slots.push(Slot::Done(Box::new(
                    progress.ended(TestResult {
                        file: file.clone(),
                        name: screen_name,
                        passed: false,
                        error: Some(
                            "screen tests require a Rune harness (run via \
                         heiko-plugin test)"
                                .into(),
                        ),
                        kind: TestKind::Screen,
                        ..TestResult::default()
                    }),
                )));
                continue;
            };
            let cost =
                crate::pool::took(name, file, &screen_name).unwrap_or(200);
            let script = screen_script(source, module, subject);
            let (modules, cancel, progress) =
                (modules.clone(), cancel.clone(), progress.clone());
            let (name, file) = (name.to_owned(), file.clone());
            slots.push(Slot::Pending(pending.len()));
            pending.push(Box::pin(async move {
                let telling = progress.clone();
                let fail_file = file.clone();
                let fail_name = screen_name.clone();
                let result = crate::pool::run(cost, move || async move {
                    telling.tell(Step::Began {
                        file: &file,
                        name: &screen_name,
                        kind: TestKind::Screen,
                        cases: None,
                    });
                    let began = std::time::Instant::now();
                    let mut result = run_screen(
                        &name,
                        modules,
                        runner,
                        &file,
                        &screen_name,
                        script,
                        cancel,
                    )
                    .await;
                    result.millis = Some(millis(began.elapsed()));
                    result
                })
                .await
                .unwrap_or_else(|why| TestResult {
                    file: fail_file,
                    name: fail_name,
                    passed: false,
                    error: Some(why),
                    kind: TestKind::Screen,
                    ..TestResult::default()
                });
                progress.ended(result)
            }));
        }
    }
    let mut done: Vec<Option<TestResult>> =
        join_all(pending).await.into_iter().map(Some).collect();
    let results = slots
        .into_iter()
        .map(|slot| match slot {
            Slot::Done(result) => *result,
            Slot::Pending(at) => done[at].take().expect("each job ends once"),
        })
        .collect();
    Tested { results, fixtures }
}

/// The cases a property runs, unless it asks for others, and the most
/// it may ask for (ADR 0049).
const CASES: u64 = 100;
const MOST_CASES: u64 = 1000;

/// How long a property may go on finding and shrinking its failures.
const PROPERTY_LIMIT: Duration = Duration::from_secs(90);

/// A property a test file registered: `t.property(name, check, opts)`.
struct Property {
    name: String,
    cases: Option<u64>,
    reproduce: Option<String>,
    /// A property, or a machine registered as one.
    kind: TestKind,
    /// Whether the property drives a headless Rune screen session.
    screen: bool,
}

/// `elapsed` in whole milliseconds.
fn millis(elapsed: Duration) -> u64 {
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}

/// Where a property comes from: its plugin, the version's digest, and
/// the script each of its cases runs.
struct PropertySource {
    name: String,
    modules: Arc<Modules>,
    digest: String,
    file: String,
    script: String,
}

/// The script a screen test runs: the file, registering its screen tests,
/// then the check of the screen test `__screen` names.
fn screen_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._run_screen(__screen)\n"
    )
}

/// Runs one `t.screen` test against a fresh headless Rune session.
async fn run_screen(
    name: &str,
    modules: Arc<Modules>,
    runner: Arc<dyn ScreenRunner>,
    file: &str,
    screen_name: &str,
    script: String,
    cancel: CancellationToken,
) -> TestResult {
    let session = match runner.start() {
        Ok(session) => Arc::new(tokio::sync::Mutex::new(session)),
        Err(why) => {
            return TestResult {
                file: file.to_owned(),
                name: screen_name.to_owned(),
                passed: false,
                error: Some(why),
                kind: TestKind::Screen,
                ..TestResult::default()
            };
        }
    };
    let inputs = vec![("__screen".into(), json!(screen_name))];
    let (value, error) = run_with_screen(
        name,
        modules,
        None,
        Some(session.clone()),
        script,
        inputs,
        PROPERTY_LIMIT,
        cancel,
    )
    .await;
    let (passed, mut error) = match error {
        Some(failed) => (false, Some(failed.why)),
        None => (
            value["passed"] == true,
            value["error"].as_str().map(str::to_owned),
        ),
    };
    if !passed
        && let Some(context) = session
            .lock()
            .await
            .failure_context(&format!("{name}--{screen_name}"))
    {
        error =
            Some(append_failure_context(error.unwrap_or_default(), &context));
    }
    TestResult {
        file: file.to_owned(),
        name: screen_name.to_owned(),
        passed,
        error,
        kind: TestKind::Screen,
        ..TestResult::default()
    }
}

/// The script a loop's check runs: the file, registering its loops,
/// then the check of the loop `__loop` names on `__run`.
fn loop_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._check_loop(__loop, __run)\n"
    )
}

/// Runs the loop `loop_name` of `file`: its `spec` in a real agent loop,
/// then its check, in a fresh VM, on what the run came to.
#[allow(clippy::too_many_arguments, reason = "one loop of one file")]
async fn run_loop(
    name: &str,
    modules: &Arc<Modules>,
    files: &Files,
    file: &str,
    loop_name: &str,
    spec: &Value,
    script: String,
    cancel: &CancellationToken,
) -> TestResult {
    let result = |error: Option<String>| TestResult {
        file: file.to_owned(),
        name: loop_name.to_owned(),
        passed: error.is_none(),
        error,
        kind: TestKind::Loop,
        ..TestResult::default()
    };
    let ran = match crate::looping::run(files, spec).await {
        Ok(ran) => ran,
        Err(error) => {
            return result(Some(format!("the loop did not run: {error}")));
        }
    };
    let (value, failed) = run(
        name,
        modules.clone(),
        None,
        script,
        vec![
            ("__loop".to_owned(), Value::String(loop_name.to_owned())),
            ("__run".to_owned(), ran),
        ],
        TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    if let Some(failed) = failed {
        return result(Some(failed.why));
    }
    result(match value["passed"].as_bool() {
        Some(true) => None,
        _ => Some(value["error"].as_str().unwrap_or("it failed").to_owned()),
    })
}

/// The script a property runs: the file, registering its cases and
/// properties, then every case of the property `__property` names.
fn property_script(source: &str, module: &str, subject: &str) -> String {
    format!(
        "local __test = function() {source}\nend\n\
         require(\"heiko_test\")\n\
         require(\"heiko\").test.{subject} = require(\"{module}\")\n\
         __test()\n\
         return require(\"heiko\")._run_cases(__property)\n"
    )
}

/// The seed a property runs from: its version's, file's and name's, so
/// a version gives the same result each time heiko tries it.
fn seed(digest: &str, file: &str, name: &str) -> u64 {
    let hash = Sha256::new()
        .chain_update(digest)
        .chain_update([0])
        .chain_update(file)
        .chain_update([0])
        .chain_update(name)
        .finalize();
    u64::from_le_bytes(hash[..8].try_into().expect("eight bytes"))
}

/// Runs one property on hegel's engine, every case it offers in one VM,
/// and gives its one result: passed, or its failure shrunk, with what
/// reproduces it.
async fn run_property(
    source: &PropertySource,
    property: Property,
    cancel: &CancellationToken,
    progress: &Progress,
    options: &TestOptions,
) -> TestResult {
    use crate::hegel::{Driver, Run, Settings};
    let began = std::time::Instant::now();
    let result = |error: Option<String>| TestResult {
        file: source.file.clone(),
        name: property.name.clone(),
        passed: error.is_none(),
        error,
        kind: property.kind,
        millis: Some(millis(began.elapsed())),
        ..TestResult::default()
    };
    let limit = options.timeout.unwrap_or(PROPERTY_LIMIT);
    let settings = Settings {
        cases: options
            .cases
            .or(property.cases)
            .unwrap_or(CASES)
            .clamp(1, MOST_CASES),
        seed: options.seed.unwrap_or_else(|| {
            seed(&source.digest, &source.file, &property.name)
        }),
    };
    progress.tell(Step::Began {
        file: &source.file,
        name: &property.name,
        kind: property.kind,
        cases: Some(settings.cases),
    });
    let reproduce = options
        .reproduce
        .as_deref()
        .or(property.reproduce.as_deref());
    let run = match Run::start(&settings, reproduce) {
        Ok(run) => run,
        Err(error) => {
            return result(Some(format!("hegel could not start: {error}")));
        }
    };
    let telling = progress.clone();
    let (file, name) = (source.file.clone(), property.name.clone());
    let on_case = Box::new(move |ran, failed_at| {
        telling.tell(Step::Case {
            file: &file,
            name: &name,
            ran,
            failed_at,
        });
    });
    let screen_session = if property.screen {
        let Some(runner) = options.screen_runner.as_ref() else {
            return result(Some(
                "screen properties require a Rune harness (run via \
                 heiko-plugin test)"
                    .into(),
            ));
        };
        match runner.start() {
            Ok(session) => Some(Arc::new(tokio::sync::Mutex::new(session))),
            Err(why) => return result(Some(why)),
        }
    } else {
        None
    };
    let driver =
        Arc::new(std::sync::Mutex::new(Driver::telling(run, limit, on_case)));
    let (_, failed) = run_with_screen(
        &source.name,
        source.modules.clone(),
        Some(driver.clone()),
        screen_session.clone(),
        source.script.clone(),
        vec![(
            "__property".to_owned(),
            Value::String(property.name.clone()),
        )],
        limit + TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    let (ran, failed_at, mut failure, blob) = {
        let mut driver = driver.lock().expect("not poisoned");
        let (ran, failed_at) = driver.counts();
        let failure = driver.failure(failed.map(|failed| failed.why));
        (ran, failed_at, failure, driver.replay().map(str::to_owned))
    };
    let mut preview = None;
    if let Some(session) = screen_session.as_ref()
        && let Some(why) = failure.take()
    {
        let checkpoint = session.lock().await.preview_checkpoint();
        if let Some(checkpoint) = checkpoint {
            let selected = if let Some(token) = reproduce {
                Some((token.to_owned(), checkpoint))
            } else if let Some(token) = blob {
                replay_preview_checkpoint(
                    source,
                    &property.name,
                    options,
                    &settings,
                    &token,
                    limit,
                    cancel,
                )
                .await
                .map(|checkpoint| (token, checkpoint))
            } else {
                None
            };
            preview = selected.map(|(hegel, inspection)| {
                use heiko_ui_client::diagnostic::{Failure, Replay};
                let replay = Replay {
                    version: 1,
                    package: inspection.package.clone(),
                    package_digest: source.digest.clone(),
                    fixture_digest: inspection.fixture_digest.clone(),
                    inspection_digest: preview_digest(&inspection),
                    file: source.file.clone(),
                    test: property.name.clone(),
                    hegel,
                };
                Failure { replay, inspection }
            });
        }
        let label = format!("{}--{}", source.name, property.name);
        let mut enriched = match session.lock().await.failure_context(&label) {
            Some(context) => append_failure_context(why, &context),
            None => why,
        };
        if let Some(trace) = &preview {
            let token = serde_json::to_string(&trace.replay)
                .expect("preview replay token");
            enriched = append_failure_context(
                enriched,
                &format!("preview-reproduce: {token}"),
            );
        }
        failure = Some(enriched);
    }
    TestResult {
        cases: Some(failed_at.unwrap_or(ran)),
        shrinks: failed_at.map(|at| ran - at),
        preview,
        ..result(failure)
    }
}

async fn replay_preview_checkpoint(
    source: &PropertySource,
    property: &str,
    options: &TestOptions,
    settings: &crate::hegel::Settings,
    token: &str,
    limit: Duration,
    cancel: &CancellationToken,
) -> Option<heiko_ui_client::diagnostic::Inspection> {
    use crate::hegel::{Driver, Run};
    let session = options.screen_runner.as_ref()?.start().ok()?;
    let session = Arc::new(tokio::sync::Mutex::new(session));
    let run = Run::start(settings, Some(token)).ok()?;
    let driver = Arc::new(std::sync::Mutex::new(Driver::new(run, limit)));
    let (_, failed) = run_with_screen(
        &source.name,
        source.modules.clone(),
        Some(driver.clone()),
        Some(session.clone()),
        source.script.clone(),
        vec![("__property".to_owned(), Value::String(property.to_owned()))],
        limit + TEST_LIMIT,
        cancel.clone(),
    )
    .await;
    driver
        .lock()
        .expect("hegel replay")
        .failure(failed.map(|failed| failed.why))?;
    session.lock().await.preview_checkpoint()
}

/// Inserts a screen `failure_context` block into `error` right before any
/// trailing `\nreproduce:` line so `screenshot:` and `reproduce:` sit
/// together at the end of the failure recap.
fn append_failure_context(error: String, context: &str) -> String {
    if context.is_empty() {
        return error;
    }
    if error.is_empty() {
        return context.to_owned();
    }
    if let Some(pos) = error.rfind("\nreproduce:") {
        let (head, tail) = error.split_at(pos);
        format!("{head}\n\n{context}{tail}")
    } else {
        format!("{error}\n\n{context}")
    }
}

/// Runs `script` against `modules`, reaching nothing, and gives back
/// the value it returned, or why it failed; `name` names the folder.
pub async fn evaluate(
    name: &str,
    modules: Arc<Modules>,
    script: String,
    limit: Duration,
    cancel: CancellationToken,
) -> Result<Value, String> {
    evaluate_with_inputs(name, modules, script, Vec::new(), limit, cancel).await
}

pub(crate) async fn evaluate_with_inputs(
    name: &str,
    modules: Arc<Modules>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> Result<Value, String> {
    let (value, error) =
        run(name, modules, None, script, inputs, limit, cancel).await;
    match error {
        Some(failed) => Err(failed.why),
        None => Ok(value),
    }
}

/// Why a script failed.
struct Failed {
    why: String,
}

/// Minimal `heiko_luau::Host` for plugin test/property/evaluation scripts:
/// loads the plugin's modules, provides RAM-backed Tantivy search indexes for
/// `heiko.search`, and during a property/screen test exposes `hegel`/`ui`.
struct TestHost {
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    screen: Option<Arc<tokio::sync::Mutex<Box<dyn ScreenSession>>>>,
    search: Arc<crate::search::SearchIndexes>,
}

#[async_trait]
impl Host for TestHost {
    fn tools(&self) -> Vec<ToolEntry> {
        let mut entries = vec![ToolEntry {
            name: "search".into(),
            description:
                "RAM-backed Tantivy full-text search for plugin tests.".into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            namespace: None,
            sequential: false,
        }];
        if self.hegel.is_some() {
            entries.push(ToolEntry {
                name: "hegel".into(),
                description: "A draw from the property case going on.".into(),
                input_schema: json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                // Not codemode's sequential lock: a property's VM is one
                // thread, and the driver has its own. Under that lock a
                // long case stalled for good (ADR 0050, "As built").
                sequential: false,
            });
        }
        if self.screen.is_some() {
            entries.push(ToolEntry {
                name: "ui".into(),
                description: "Drive a headless Rune screen test session."
                    .into(),
                input_schema: json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                sequential: false,
            });
        }
        entries
    }

    async fn module(
        &self,
        name: &str,
        version: Option<&str>,
    ) -> Result<Option<Definition>, String> {
        Ok(self
            .modules
            .get(name)
            .filter(|module| {
                version.is_none_or(|version| module.version() == version)
            })
            .cloned())
    }

    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        if call.name == "search" {
            let scope = call.args["scope"]
                .as_str()
                .ok_or("`search` test tool needs `scope`")?;
            let op = call.args["op"]
                .as_str()
                .ok_or("`search` test tool needs `op`")?;
            let args = &call.args["args"];
            let index = self.search.of("test", scope)?;
            let call_name = format!("search_{op}");
            return crate::search::dispatch_op(&index, op, args, &call_name)
                .map(ToolReply::success);
        }
        if let (Some(driver), "hegel") = (&self.hegel, call.name.as_str()) {
            return crate::hegel::call(driver, &call.args)
                .await
                .map(ToolReply::success);
        }
        if let (Some(session), "ui") = (&self.screen, call.name.as_str()) {
            let mut guard = session.lock().await;
            return guard.call(call.args).map(ToolReply::success);
        }
        Err(format!("`{}` cannot be called from this script", call.name))
    }
}

/// Runs `script` (a test file, a property, a loop), with `inputs` as its
/// globals, and gives back the table it returned, or why it failed.
async fn run(
    name: &str,
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> (Value, Option<Failed>) {
    run_with_screen(name, modules, hegel, None, script, inputs, limit, cancel)
        .await
}

#[allow(clippy::too_many_arguments, reason = "internal test runner helper")]
async fn run_with_screen(
    name: &str,
    modules: Arc<Modules>,
    hegel: Option<crate::hegel::Shared>,
    screen: Option<Arc<tokio::sync::Mutex<Box<dyn ScreenSession>>>>,
    script: String,
    inputs: Vec<(String, Value)>,
    limit: Duration,
    cancel: CancellationToken,
) -> (Value, Option<Failed>) {
    let host = Arc::new(TestHost {
        modules,
        hegel,
        screen,
        search: Arc::new(crate::search::SearchIndexes::in_memory()),
    });
    let request = Request {
        call_id: format!("plugin:{name}"),
        source: Source {
            options: Options {
                max_output_tokens: None,
                timeout_ms: Some(limit.as_millis() as u64),
            },
            code: script,
        },
        store: Default::default(),
        cancel,
        inputs,
    };
    let outcome = heiko_luau::run(host, request).await;
    if let Some(failure) = outcome.failure {
        let why = failure_text(&failure);
        return (Value::Null, Some(Failed { why }));
    }
    let returned = outcome.items.iter().rev().find_map(|item| match item {
        Item::Json(text) => serde_json::from_str(text).ok(),
        _ => None,
    });
    match returned {
        Some(value) => (value, None),
        None => (
            Value::Null,
            Some(Failed {
                why: "the script returned nothing".into(),
            }),
        ),
    }
}

fn failure_text(failure: &Failure) -> String {
    match failure {
        Failure::Error(error) => error.clone(),
        Failure::TimedOut { timeout_ms } => {
            format!("it ran past its {timeout_ms} ms")
        }
        Failure::Cancelled => "it was cancelled".into(),
        Failure::Sandbox(error) => {
            format!("the sandbox could not start: {error}")
        }
    }
}
