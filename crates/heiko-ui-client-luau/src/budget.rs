//! Resource accounting shared by all Luau work in one client evaluation.

use std::{
    fmt,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use heiko_ui_client::PackageId;
use mlua::{Error, Lua, MultiValue, Result, Value, VmState};

use crate::Imports;

pub type Clock = Arc<dyn Fn() -> Duration + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Interpreter interrupt checkpoints. Luau calls these at function
    /// boundaries, loop back edges and other points where it can stop.
    pub instructions: u64,
    pub elapsed: Duration,
    pub memory_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            instructions: 100_000,
            elapsed: Duration::from_millis(1_500),
            memory_bytes: 8 * 1024 * 1024,
        }
    }
}

#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);

impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Load,
    Init,
    Migrate,
    Select,
    View,
    Update,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Instructions,
    Elapsed,
    Memory,
    Cancelled,
    WrongRow,
    LayoutChildLimit,
    UnplacedEditor,
    InvalidRowEditor(crate::list_page::RowEditorIssue),
    Runtime,
}

#[derive(Debug)]
pub(crate) struct WrongRow;

impl fmt::Display for WrongRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("row control uses a different row")
    }
}

impl std::error::Error for WrongRow {}

#[derive(Debug)]
pub(crate) struct UnplacedEditor;

impl fmt::Display for UnplacedEditor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("return a ui.project_page with an editors entry created by ui.row_editor")
    }
}

impl std::error::Error for UnplacedEditor {}

#[derive(Debug)]
pub struct Failure {
    pub package: PackageId,
    pub source: String,
    pub phase: Phase,
    pub kind: FailureKind,
    pub message: String,
}

impl Failure {
    pub(crate) fn runtime(
        package: PackageId,
        source: impl Into<String>,
        phase: Phase,
        message: impl Into<String>,
    ) -> Self {
        Self {
            package,
            source: source.into(),
            phase,
            kind: FailureKind::Runtime,
            message: message.into(),
        }
    }

    /// Describes the failure without exposing exception messages or live inputs.
    pub fn safe_summary(&self) -> String {
        let reason = match self.kind {
            FailureKind::Instructions => "instruction limit exceeded",
            FailureKind::Elapsed => "time limit exceeded",
            FailureKind::Memory => "memory limit exceeded",
            FailureKind::Cancelled => "evaluation cancelled",
            FailureKind::WrongRow => "row control uses a different row",
            FailureKind::LayoutChildLimit => {
                heiko_ui_client::plan::LAYOUT_CHILD_LIMIT
            }
            FailureKind::UnplacedEditor => {
                "return a ui.project_page with an editors entry created by ui.row_editor"
            }
            FailureKind::InvalidRowEditor(issue) => issue.reason(),
            FailureKind::Runtime => "evaluation or validation failed",
        };
        format!(
            "{} {} ({:?}) · {reason}",
            self.package.as_str(),
            self.source,
            self.phase,
        )
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} {} ({:?}): {}",
            self.package.as_str(),
            self.source,
            self.phase,
            self.message
        )
    }
}

impl std::error::Error for Failure {}

struct Stop {
    kind: FailureKind,
    source: String,
    message: String,
}

struct Runtime {
    clock: Clock,
    limits: Limits,
    active: Option<Attempt>,
}

struct Attempt {
    started: Duration,
    remaining: u64,
    cancelled: Cancellation,
    fallback_source: String,
    imports: Vec<String>,
    cached: Vec<String>,
    stopped: Option<Stop>,
}

pub(crate) fn monotonic_clock() -> Clock {
    let origin = Instant::now();
    Arc::new(move || origin.elapsed())
}

pub(crate) fn install(lua: &Lua, limits: Limits, clock: Clock) -> Result<()> {
    if limits.memory_bytes == 0 {
        return Err(Error::runtime("a client VM requires a memory limit"));
    }
    lua.set_memory_limit(limits.memory_bytes)?;
    lua.set_app_data(Runtime {
        limits,
        clock,
        active: None,
    });
    lua.set_interrupt(|lua| {
        check(lua, true)?;
        Ok(VmState::Continue)
    });
    let original: mlua::Function = lua.globals().raw_get("pcall")?;
    lua.globals().raw_set(
        "pcall",
        lua.create_function(move |lua, args: MultiValue| {
            let results: MultiValue = original.call(args)?;
            if matches!(results.front(), Some(Value::Boolean(false))) {
                match results.get(1) {
                    Some(Value::Error(error)) => failed(lua, error),
                    Some(Value::String(text)) => {
                        let text = text.to_string_lossy();
                        let kind = if text == "not enough memory" {
                            FailureKind::Memory
                        } else {
                            FailureKind::Runtime
                        };
                        stop(lua, kind, text);
                    }
                    _ => stop(
                        lua,
                        FailureKind::Runtime,
                        "a protected call failed".to_owned(),
                    ),
                }
            }
            Ok(results)
        })?,
    )?;
    // A custom error handler could replace the originating error value.
    lua.globals().raw_set("xpcall", Value::Nil)?;
    Ok(())
}

pub(crate) fn initialization_failure(
    package: PackageId,
    error: Error,
) -> Failure {
    Failure {
        package,
        source: "heiko".to_owned(),
        phase: Phase::Load,
        kind: error_kind(&error),
        message: error.to_string(),
    }
}

const CLOCK_POLL_INTERVAL: u64 = 32;
const CLOCK_THROTTLE_THRESHOLD: Duration = Duration::from_millis(50);

fn check(lua: &Lua, tick: bool) -> Result<()> {
    let mut runtime = lua.app_data_mut::<Runtime>().expect("client budget");
    let Runtime {
        clock,
        limits,
        active,
    } = &mut *runtime;
    let Some(attempt) = active else {
        return Ok(());
    };
    let elapsed = limits.elapsed;
    let check_clock = !tick
        || elapsed < CLOCK_THROTTLE_THRESHOLD
        || attempt.remaining.is_multiple_of(CLOCK_POLL_INTERVAL);
    let reason = if attempt.cancelled.0.load(Ordering::Relaxed) {
        Some((FailureKind::Cancelled, "client evaluation cancelled"))
    } else if check_clock
        && (clock)().saturating_sub(attempt.started) >= elapsed
    {
        Some((
            FailureKind::Elapsed,
            "client evaluation exceeded its time limit",
        ))
    } else if tick && attempt.remaining == 0 {
        Some((
            FailureKind::Instructions,
            "client evaluation exhausted its instruction budget",
        ))
    } else {
        if tick {
            attempt.remaining -= 1;
        }
        None
    };
    if let Some((kind, message)) = reason {
        attempt.record_stop(kind, message.to_owned());
    }
    if let Some(stop) = &attempt.stopped {
        return Err(Error::runtime(stop.message.clone()));
    }
    Ok(())
}

impl Attempt {
    fn record_stop(&mut self, kind: FailureKind, message: String) {
        if self.stopped.is_none() {
            let source =
                self.imports.last().unwrap_or(&self.fallback_source).clone();
            self.stopped = Some(Stop {
                kind,
                source,
                message,
            });
        }
    }
}

fn error_kind(error: &Error) -> FailureKind {
    match error {
        Error::MemoryError(_) => FailureKind::Memory,
        Error::CallbackError { cause, .. }
        | Error::WithContext { cause, .. } => error_kind(cause),
        Error::ExternalError(cause) if cause.is::<UnplacedEditor>() => {
            FailureKind::UnplacedEditor
        }
        Error::ExternalError(cause) if cause.is::<WrongRow>() => {
            FailureKind::WrongRow
        }
        Error::ExternalError(cause)
            if cause
                .downcast_ref::<heiko_ui_client::ContractError>()
                .is_some_and(|error| {
                    error.message == heiko_ui_client::plan::LAYOUT_CHILD_LIMIT
                }) =>
        {
            FailureKind::LayoutChildLimit
        }
        Error::ExternalError(cause) => cause
            .downcast_ref::<crate::list_page::RowEditorIssue>()
            .map_or(FailureKind::Runtime, |issue| {
                FailureKind::InvalidRowEditor(*issue)
            }),
        _ => FailureKind::Runtime,
    }
}

fn stop(lua: &Lua, kind: FailureKind, message: String) {
    let mut runtime = lua.app_data_mut::<Runtime>().expect("client budget");
    if let Some(attempt) = &mut runtime.active {
        attempt.record_stop(kind, message);
    }
}

pub(crate) fn failed(lua: &Lua, error: &Error) {
    stop(lua, error_kind(error), error.to_string());
}

pub(crate) fn entering_import(lua: &Lua, name: &str) {
    let mut runtime = lua.app_data_mut::<Runtime>().expect("client budget");
    let active = runtime.active.as_mut().expect("guarded client evaluation");
    active.imports.push(format!("src/{name}.luau"));
}

pub(crate) fn leaving_import(lua: &Lua, name: &str, result: &Result<Value>) {
    if let Err(error) = result {
        failed(lua, error);
    }
    let mut runtime = lua.app_data_mut::<Runtime>().expect("client budget");
    let active = runtime.active.as_mut().expect("guarded client evaluation");
    active.imports.pop();
    if result.is_ok() {
        active.cached.push(name.to_owned());
    }
}

/// Rolls back imports populated during this evaluation if it failed.
struct Guard<'a> {
    lua: &'a Lua,
    commit: bool,
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        let attempt = self
            .lua
            .app_data_mut::<Runtime>()
            .expect("client budget")
            .active
            .take()
            .expect("evaluation");
        if !self.commit {
            let mut imports =
                self.lua.app_data_mut::<Imports>().expect("VM imports");
            imports.loading.clear();
            for name in attempt.cached {
                imports.loaded.remove(&name);
            }
            drop(imports);
            self.lua.expire_registry_values();
            let _ = self.lua.gc_collect();
        }
    }
}

pub(crate) fn evaluate<T>(
    lua: &Lua,
    package: &PackageId,
    source: &str,
    phase: Phase,
    cancellation: Cancellation,
    run: impl FnOnce(&Lua) -> Result<T>,
) -> std::result::Result<T, Failure> {
    {
        let mut runtime = lua.app_data_mut::<Runtime>().expect("client budget");
        assert!(
            runtime.active.is_none(),
            "a VM evaluation cannot reenter Rust"
        );
        runtime.active = Some(Attempt {
            started: (runtime.clock)(),
            remaining: runtime.limits.instructions,
            cancelled: cancellation,
            fallback_source: source.to_owned(),
            imports: Vec::new(),
            cached: Vec::new(),
            stopped: None,
        });
    }
    let mut guard = Guard { lua, commit: false };
    let result = check(lua, false).and_then(|()| run(lua));
    if let Err(error) = &result {
        failed(lua, error);
    }
    let _ = check(lua, false);
    let stop = lua
        .app_data_mut::<Runtime>()
        .expect("client budget")
        .active
        .as_mut()
        .expect("evaluation")
        .stopped
        .take();
    if let Some(stop) = stop {
        return Err(Failure {
            package: package.clone(),
            phase,
            source: stop.source,
            kind: stop.kind,
            message: stop.message,
        });
    }
    guard.commit = true;
    Ok(result.expect("failed evaluations have a stop"))
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::atomic::AtomicU64};

    use heiko_ui_client::ApiVersion;

    use super::*;
    use crate::{ClientVm, Program};

    fn program(modules: &[(&str, &str)]) -> Program {
        Program {
            package: PackageId::new("checklist"),
            api: ApiVersion::V1,
            modules: Arc::new(
                modules
                    .iter()
                    .map(|(name, source)| {
                        (name.to_string(), source.to_string())
                    })
                    .collect::<BTreeMap<_, _>>(),
            ),
            sdk: "return {}".to_owned(),
        }
    }

    fn limits(instructions: u64) -> Limits {
        Limits {
            instructions,
            elapsed: Duration::from_millis(10),
            memory_bytes: 4 * 1024 * 1024,
        }
    }

    fn constant_clock() -> Clock {
        Arc::new(|| Duration::ZERO)
    }

    #[test]
    fn client_vm_budget_nested_imports_share_one_budget() {
        let helper = "local n = 0; for i = 1, 30 do n += i end; return n";
        let sources = program(&[
            ("healthy", "return 'ready'"),
            ("left", helper),
            ("right", helper),
            (
                "entry",
                "local a = require('left'); local b = require('right'); return tostring(a + b)",
            ),
            ("stuck", "while true do end"),
            (
                "caught",
                "pcall(function() require('stuck') end); return 'must not publish'",
            ),
        ]);
        let mut vm = ClientVm::with_limits(
            sources.clone(),
            limits(45),
            constant_clock(),
        )
        .unwrap();
        let error = vm
            .load_string("entry", Cancellation::default())
            .unwrap_err();
        assert_eq!(error.package, PackageId::new("checklist"));
        assert_eq!(error.phase, Phase::Load);
        assert_eq!(error.source, "src/right.luau", "{error:?}");
        assert_eq!(error.kind, FailureKind::Instructions);
        assert!(
            vm.lua
                .app_data_ref::<crate::Imports>()
                .unwrap()
                .loaded
                .is_empty()
        );
        let caught = vm
            .load_string("caught", Cancellation::default())
            .unwrap_err();
        assert_eq!(caught.kind, FailureKind::Instructions);
        assert_eq!(caught.source, "src/stuck.luau");
        assert_eq!(
            vm.load_string("healthy", Cancellation::default()).unwrap(),
            "ready"
        );
        let mut fresh =
            ClientVm::with_limits(sources, limits(75), constant_clock())
                .unwrap();
        assert_eq!(
            fresh.load_string("entry", Cancellation::default()).unwrap(),
            "930"
        );
    }

    #[test]
    fn client_vm_budget_checks_time_and_cancellation_inside_callbacks() {
        let elapsed = Arc::new(AtomicU64::new(0));
        let clock: Clock = Arc::new({
            let elapsed = Arc::clone(&elapsed);
            move || {
                Duration::from_millis(elapsed.fetch_add(1, Ordering::Relaxed))
            }
        });
        let mut vm =
            ClientVm::with_limits(program(&[]), limits(10_000), clock).unwrap();
        let error = vm
            .evaluate(
                "src/client.luau",
                Phase::View,
                Cancellation::default(),
                |lua| lua.load("while true do end").exec(),
            )
            .unwrap_err();
        assert_eq!(error.kind, FailureKind::Elapsed, "{error:?}");
        assert_eq!(error.phase, Phase::View);
        assert_eq!(error.source, "src/client.luau");
        assert!(elapsed.load(Ordering::Relaxed) < 20);

        let cancellation = Cancellation::default();
        let poll = AtomicU64::new(0);
        let clock: Clock = Arc::new({
            let cancellation = cancellation.clone();
            move || {
                if poll.fetch_add(1, Ordering::Relaxed) == 5 {
                    cancellation.cancel();
                }
                Duration::ZERO
            }
        });
        let mut vm = ClientVm::with_limits(
            program(&[("loop", "while true do end")]),
            limits(10_000),
            clock,
        )
        .unwrap();
        let error = vm.load_string("loop", cancellation).unwrap_err();
        assert_eq!(error.kind, FailureKind::Cancelled);
        assert_eq!(error.source, "src/loop.luau");
        let value = vm
            .evaluate(
                "src/client.luau",
                Phase::View,
                Cancellation::default(),
                |lua| lua.load("return 42").eval::<u32>(),
            )
            .unwrap();
        assert_eq!(value, 42);
    }

    #[test]
    fn client_vm_budget_memory_and_caught_errors_discard_work() {
        let mut vm = ClientVm::with_limits(
            program(&[
                ("big", "return string.rep('x', 32 * 1024 * 1024)"),
                ("wrapped", "pcall(function() return string.rep('x', 32 * 1024 * 1024) end); return 'must not publish'"),
                ("caught", "pcall(function() error('invalid draft') end); return 'must not publish'"),
                ("healthy", "return 'ready'"),
            ]),
            limits(200),
            constant_clock(),
        ).unwrap();
        let baseline = vm.lua.used_memory();
        for _ in 0..16 {
            for name in ["big", "wrapped"] {
                let failure =
                    vm.load_string(name, Cancellation::default()).unwrap_err();
                assert_eq!(failure.kind, FailureKind::Memory, "{failure}");
            }
            let failure = vm
                .load_string("caught", Cancellation::default())
                .unwrap_err();
            assert_eq!(failure.kind, FailureKind::Runtime, "{failure:?}");
            assert!(failure.message.contains("invalid draft"));
        }
        assert!(vm.lua.used_memory() <= baseline + 16 * 1024);
        assert_eq!(
            vm.load_string("healthy", Cancellation::default()).unwrap(),
            "ready"
        );
    }

    #[test]
    fn client_vm_budget_throttles_clock_for_production_elapsed_limits() {
        let polls = Arc::new(AtomicU64::new(0));
        let clock: Clock = Arc::new({
            let polls = Arc::clone(&polls);
            move || {
                polls.fetch_add(1, Ordering::Relaxed);
                Duration::ZERO
            }
        });
        let mut vm = ClientVm::with_limits(
            program(&[(
                "work",
                "local n = 0; for i = 1, 200 do n += i end; return tostring(n)",
            )]),
            Limits {
                instructions: 10_000,
                elapsed: Duration::from_millis(50),
                memory_bytes: 4 * 1024 * 1024,
            },
            clock,
        )
        .unwrap();
        assert_eq!(
            vm.load_string("work", Cancellation::default()).unwrap(),
            "20100"
        );
        let calls = polls.load(Ordering::Relaxed);
        // 1 at start + 1 pre-run + 1 post-run + ~200/32 throttled ticks (< 25).
        assert!(calls < 25, "expected throttled clock polls, got {calls}");

        let elapsed = Arc::new(AtomicU64::new(0));
        let clock: Clock = Arc::new({
            let elapsed = Arc::clone(&elapsed);
            move || {
                Duration::from_millis(
                    elapsed.fetch_add(1, Ordering::Relaxed) * 25,
                )
            }
        });
        let mut vm = ClientVm::with_limits(
            program(&[("spin", "while true do end")]),
            Limits {
                instructions: 10_000,
                elapsed: Duration::from_millis(50),
                memory_bytes: 4 * 1024 * 1024,
            },
            clock,
        )
        .unwrap();
        let error =
            vm.load_string("spin", Cancellation::default()).unwrap_err();
        assert_eq!(error.kind, FailureKind::Elapsed, "{error:?}");
        assert!(elapsed.load(Ordering::Relaxed) < 10);
    }
}
