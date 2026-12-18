//! Property tests' engine (ADR 0049): hegel's, through its C ABI, which
//! every language's frontend drives. The engine offers a test case at a
//! time; the plugin's Luau draws from it through the `hegel` tool
//! ([`Case::call`]), and the host says how the case ended.
//!
//! Every `unsafe` of the plugins' host is here. Each handle is owned by
//! one value and freed when it drops; a call reads the engine's error
//! from the calling thread's context right after it.

use std::{
    ffi::{CStr, CString, c_char, c_void},
    ptr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use hegel_c::{
    HegelCollection,
    HegelContext,
    HegelRun,
    HegelStateMachine,
    HegelStringGenerator,
    HegelTestCase,
    hegel_health_check_t,
    hegel_result_t,
    hegel_run_status_t,
    hegel_status_t,
};
use serde_json::{Value, json};

/// The largest integer a Luau number holds exactly: integers drawn with
/// no bound stay within it.
const EXACT: i64 = 1 << 53;

/// The most a case may ask of the engine. One that asks more is an
/// overrun, as when the engine's choices run out: a property that draws
/// without end then ends, and the VM's own bookkeeping of the calls
/// stays bounded.
const MOST_CALLS: u32 = 50_000;

thread_local! {
    /// The engine's error channel for calls made on this thread.
    static CONTEXT: Context = Context(hegel_c::hegel_context_new());
}

struct Context(*mut HegelContext);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: made by hegel_context_new for this thread, freed once.
        let _ = unsafe { hegel_c::hegel_context_free(self.0) };
    }
}

fn with_context<R>(f: impl FnOnce(*mut HegelContext) -> R) -> R {
    CONTEXT.with(|context| f(context.0))
}

/// The engine's message for the last call on this thread that failed.
fn last_error() -> String {
    with_context(|ctx| {
        // SAFETY: ctx is this thread's live context; the string it gives
        // lives until the next call on it, and is copied at once.
        let text = unsafe { hegel_c::hegel_context_last_error(ctx) };
        if text.is_null() {
            return "hegel failed, and did not say why".to_owned();
        }
        unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned()
    })
}

fn check(rc: hegel_result_t) -> Result<(), String> {
    if rc == hegel_result_t::HEGEL_OK {
        Ok(())
    } else {
        Err(last_error())
    }
}

fn text(value: &str) -> CString {
    CString::new(value.replace('\0', "\u{FFFD}")).expect("no NUL left")
}

/// How a property's run is set: the host's, never the plugin's.
#[derive(Debug, Clone)]
pub struct Settings {
    pub cases: u64,
    pub seed: u64,
}

/// The engine's lines for a run, gathered rather than printed.
type Lines = Mutex<Vec<String>>;

unsafe extern "C" fn gather(
    user_data: *mut c_void,
    line: *const c_char,
    len: usize,
) {
    // SAFETY: user_data is the `Lines` a `Run` keeps alive until the
    // engine's worker is joined; line holds len bytes for this call.
    let lines = unsafe { &*user_data.cast::<Lines>() };
    let bytes = unsafe { std::slice::from_raw_parts(line.cast::<u8>(), len) };
    lines
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(String::from_utf8_lossy(bytes).trim_end().to_owned());
}

/// One property's run: the engine exploring, a case at a time.
pub struct Run {
    raw: *mut HegelRun,
    lines: *mut Lines,
}

// SAFETY: the engine allows a run handle on any thread, one at a time;
// a `Run` is used by one task, its calls one after another.
unsafe impl Send for Run {}

/// What one failure of a property came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub origin: String,
    pub blob: Option<String>,
    pub caveat: Option<String>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Passed,
    Failed(Vec<Failure>),
    /// The run itself failed: a health check, or the engine's own error.
    Broken(String),
}

impl Run {
    /// Starts a run: exploring, or replaying `blob`.
    pub fn start(
        settings: &Settings,
        blob: Option<&str>,
    ) -> Result<Self, String> {
        let mut raw_settings = ptr::null_mut();
        with_context(|ctx| unsafe {
            // SAFETY: ctx is live; each out-parameter is valid.
            check(hegel_c::hegel_settings_new(ctx, &mut raw_settings))?;
            let configured = (|| {
                check(hegel_c::hegel_settings_set_test_cases(
                    ctx,
                    raw_settings,
                    settings.cases,
                ))?;
                check(hegel_c::hegel_settings_set_seed(
                    ctx,
                    raw_settings,
                    settings.seed,
                    true,
                ))?;
                check(hegel_c::hegel_settings_set_derandomize(
                    ctx,
                    raw_settings,
                    true,
                ))?;
                let none = text("");
                check(hegel_c::hegel_settings_set_database(
                    ctx,
                    raw_settings,
                    none.as_ptr(),
                ))?;
                check(hegel_c::hegel_settings_set_suppress_health_check(
                    ctx,
                    raw_settings,
                    hegel_health_check_t::HEGEL_HC_TOO_SLOW as u32,
                ))?;
                check(hegel_c::hegel_settings_set_print_blob(
                    ctx,
                    raw_settings,
                    false,
                ))
            })();
            if let Err(error) = configured {
                let _ = hegel_c::hegel_settings_free(ctx, raw_settings);
                return Err(error);
            }
            let lines: *mut Lines = Box::into_raw(Box::default());
            let mut raw = ptr::null_mut();
            let rc = match blob {
                Some(blob) => {
                    let blob = text(blob);
                    hegel_c::hegel_run_start_blob(
                        ctx,
                        raw_settings,
                        blob.as_ptr(),
                        Some(gather),
                        lines.cast(),
                        &mut raw,
                    )
                }
                None => hegel_c::hegel_run_start(
                    ctx,
                    raw_settings,
                    Some(gather),
                    lines.cast(),
                    &mut raw,
                ),
            };
            let started = check(rc);
            let _ = hegel_c::hegel_settings_free(ctx, raw_settings);
            // Made before the check, so a run that did not start frees
            // its lines too (the engine accepts a null run).
            let run = Self { raw, lines };
            started.map(|()| run)
        })
    }

    /// The next case the engine wants run, or `None` once it is done.
    /// It blocks while the engine works, so it is called off the
    /// runtime's threads.
    pub fn next_case(&mut self) -> Result<Option<Case>, String> {
        let mut raw = ptr::null_mut();
        // SAFETY: self.raw is a live run, used by this call alone.
        check(with_context(|ctx| unsafe {
            hegel_c::hegel_next_test_case(ctx, self.raw, &mut raw)
        }))?;
        Ok((!raw.is_null()).then(|| Case {
            raw,
            collections: Vec::new(),
            machines: Vec::new(),
            overran: false,
            done: false,
            calls: 0,
        }))
    }

    /// What the run came to, once [`Self::next_case`] gave `None`.
    pub fn verdict(&self) -> Result<Verdict, String> {
        with_context(|ctx| unsafe {
            // SAFETY: self.raw is a drained run; every string read is
            // copied before the result it belongs to is freed.
            let mut result = ptr::null_mut();
            check(hegel_c::hegel_run_result(ctx, self.raw, &mut result))?;
            let read = (|| {
                let mut status = hegel_run_status_t::HEGEL_RUN_STATUS_PASSED;
                check(hegel_c::hegel_run_result_status(
                    ctx,
                    result,
                    &mut status,
                ))?;
                match status {
                    hegel_run_status_t::HEGEL_RUN_STATUS_PASSED => {
                        Ok(Verdict::Passed)
                    }
                    hegel_run_status_t::HEGEL_RUN_STATUS_FAILED => {
                        let mut count = 0;
                        check(hegel_c::hegel_run_result_failure_count(
                            ctx, result, &mut count,
                        ))?;
                        let mut failures = Vec::new();
                        for index in 0..count {
                            let mut failure = ptr::null_mut();
                            check(hegel_c::hegel_run_result_failure(
                                ctx,
                                result,
                                index,
                                &mut failure,
                            ))?;
                            let string = |read: unsafe extern "C" fn(
                                *mut HegelContext,
                                *const hegel_c::HegelFailure,
                                *mut *const c_char,
                            )
                                -> hegel_result_t| {
                                let mut out = ptr::null();
                                let rc = read(ctx, failure, &mut out);
                                (rc == hegel_result_t::HEGEL_OK && !out.is_null()).then(
                                    || CStr::from_ptr(out).to_string_lossy().into_owned(),
                                )
                            };
                            failures.push(Failure {
                                origin: string(hegel_c::hegel_failure_origin)
                                    .unwrap_or_default(),
                                blob: string(
                                    hegel_c::hegel_failure_reproduction_blob,
                                ),
                                caveat: string(hegel_c::hegel_failure_caveat),
                            });
                            let _ = hegel_c::hegel_failure_free(ctx, failure);
                        }
                        Ok(Verdict::Failed(failures))
                    }
                    _ => {
                        let mut error = ptr::null();
                        check(hegel_c::hegel_run_result_error(
                            ctx, result, &mut error,
                        ))?;
                        Ok(Verdict::Broken(if error.is_null() {
                            "the run failed".to_owned()
                        } else {
                            CStr::from_ptr(error).to_string_lossy().into_owned()
                        }))
                    }
                }
            })();
            let _ = hegel_c::hegel_run_result_free(ctx, result);
            read
        })
    }

    /// The engine's lines so far.
    pub fn lines(&self) -> Vec<String> {
        // SAFETY: lines lives until this run drops.
        unsafe { &*self.lines }
            .lock()
            .expect("not poisoned")
            .clone()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        with_context(|ctx| unsafe {
            // SAFETY: freeing the run stops and joins the engine's worker,
            // the only other user of `lines`, which is then freed once.
            let _ = hegel_c::hegel_run_free(ctx, self.raw);
            drop(Box::from_raw(self.lines));
        });
    }
}

/// How the plugin's Luau said a case ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Valid,
    /// It assumed something that did not hold.
    Invalid,
    /// It failed: this case is a counterexample.
    Interesting,
}

/// One case the engine offered, and what its draws opened.
pub struct Case {
    raw: *mut HegelTestCase,
    collections: Vec<*mut HegelCollection>,
    machines: Vec<*mut HegelStateMachine>,
    /// Whether a draw ran out of the engine's choices: the case is then
    /// inconclusive, whatever the Luau made of the error.
    overran: bool,
    done: bool,
    /// What it asked of the engine so far.
    calls: u32,
}

// SAFETY: the engine guards each handle with its own lock; a `Case` is
// behind a mutex, so one thread uses it at a time.
unsafe impl Send for Case {}

impl Case {
    /// Whether the engine wants this case's report kept: the replay it
    /// reports a failure from.
    pub fn should_capture(&self) -> bool {
        let mut capture = false;
        // SAFETY: self.raw is live.
        let _ = with_context(|ctx| unsafe {
            hegel_c::hegel_test_case_should_capture(ctx, self.raw, &mut capture)
        });
        capture
    }

    /// Whether a draw ran out of the engine's choices.
    pub fn overran(&self) -> bool {
        self.overran
    }

    /// Ends the case, `origin` naming a failure.
    pub fn complete(
        &mut self,
        ended: Ended,
        origin: &str,
    ) -> Result<(), String> {
        let (status, origin) = match ended {
            _ if self.overran => (hegel_status_t::HEGEL_STATUS_OVERRUN, None),
            Ended::Valid => (hegel_status_t::HEGEL_STATUS_VALID, None),
            Ended::Invalid => (hegel_status_t::HEGEL_STATUS_INVALID, None),
            Ended::Interesting => {
                (hegel_status_t::HEGEL_STATUS_INTERESTING, Some(text(origin)))
            }
        };
        self.done = true;
        // SAFETY: self.raw is live; origin outlives the call.
        check(with_context(|ctx| unsafe {
            hegel_c::hegel_mark_complete(
                ctx,
                self.raw,
                status as u32,
                origin
                    .as_ref()
                    .map_or(ptr::null(), |origin| origin.as_ptr()),
            )
        }))
    }

    /// A draw's code: `Ok`, or the error the Luau reads. Running out of
    /// choices is remembered, so the case ends as an overrun.
    fn drew(&mut self, rc: hegel_result_t) -> Result<(), String> {
        match rc {
            hegel_result_t::HEGEL_OK => Ok(()),
            hegel_result_t::HEGEL_E_STOP_TEST => {
                self.overran = true;
                Err("hegel: this case ran out of choices".to_owned())
            }
            _ => Err(last_error()),
        }
    }

    /// What the plugin's Luau asked of its case, through the `hegel`
    /// tool: `op` names it.
    pub fn call(&mut self, args: &Value) -> Result<Value, String> {
        if self.done {
            return Err("hegel: this case is over".to_owned());
        }
        self.calls += 1;
        if self.calls > MOST_CALLS {
            self.overran = true;
            return Err("hegel: this case ran out of choices".to_owned());
        }
        let number = |name: &str| args[name].as_f64();
        // A count's bounds, rounded inward to whole counts: `max = 2.5` is
        // at most 2, `min = -1` at least none; none between them is an
        // error, naming `what`.
        let counts = |what: &str| -> Result<(u64, u64), String> {
            let min = number("min").map_or(0.0, |n| n.ceil().max(0.0));
            let max = number("max").map_or(u64::MAX as f64, f64::floor);
            if min > max {
                return Err(format!(
                    "{what}: no length from min {min} to max {max}"
                ));
            }
            Ok((min as u64, max as u64))
        };
        let id = |list: usize| -> Result<usize, String> {
            args["id"]
                .as_u64()
                .map(|id| id as usize)
                .filter(|id| (1..=list).contains(id))
                .map(|id| id - 1)
                .ok_or_else(|| "hegel: no such handle".to_owned())
        };
        let raw = self.raw;
        match args["op"].as_str().unwrap_or_default() {
            "integer" => {
                // Bounds rounded inward, to whole numbers a Luau number
                // holds exactly: `min = 0.5` draws from 1.
                let exact = EXACT as f64;
                let min =
                    number("min").map_or(-exact, |n| n.ceil().max(-exact));
                let max = number("max").map_or(exact, |n| n.floor().min(exact));
                if min > max {
                    return Err(format!(
                        "integers: no whole number from min {} to max {}",
                        args["min"], args["max"]
                    ));
                }
                let (min, max) = (min as i64, max as i64);
                let mut out = 0;
                // SAFETY: raw is live; out is valid.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_generate_integer(
                        ctx, raw, min, max, &mut out,
                    )
                });
                self.drew(rc)?;
                Ok(json!(out))
            }
            "boolean" => {
                let p = number("p").unwrap_or(0.5);
                let mut out = false;
                // SAFETY: raw is live; out is valid.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_generate_boolean(
                        ctx, raw, p, false, false, &mut out,
                    )
                });
                self.drew(rc)?;
                Ok(json!(out))
            }
            "float" => {
                let min = number("min").unwrap_or(-f64::MAX);
                let max = number("max").unwrap_or(f64::MAX);
                let mut out = 0.0;
                // SAFETY: raw is live; out is valid. JSON holds no NaN nor
                // infinity, so neither is drawn.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_generate_float(
                        ctx, raw, 64, min, max, false, false, false, false,
                        5e-324, &mut out,
                    )
                });
                self.drew(rc)?;
                Ok(json!(out))
            }
            "text" => {
                let (min, max) = counts("text")?;
                let codec = args["codec"].as_str().map(text);
                let min_codepoint = match &args["min_codepoint"] {
                    Value::Null => 0u32,
                    v => v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            "text: min_codepoint must be a non-negative integer"
                                .to_owned()
                        })?,
                };
                let max_codepoint = match &args["max_codepoint"] {
                    Value::Null => u32::MAX,
                    v => v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            "text: max_codepoint must be a non-negative integer"
                                .to_owned()
                        })?,
                };
                let alphabet = args["alphabet"].as_str();
                if alphabet.is_some() && !args["categories"].is_null() {
                    return Err(
                        "text: cannot pass both `alphabet` and `categories`"
                            .to_owned(),
                    );
                }
                let parse_cats =
                    |field: &str| -> Result<Option<Vec<CString>>, String> {
                        match &args[field] {
                            Value::Null => Ok(None),
                            Value::Array(items) => items
                                .iter()
                                .map(|item| {
                                    item.as_str().map(text).ok_or_else(|| {
                                        format!(
                                            "text: `{field}` entries must be strings"
                                        )
                                    })
                                })
                                .collect::<Result<Vec<_>, _>>()
                                .map(Some),
                            _ => Err(format!(
                                "text: `{field}` must be an array of strings"
                            )),
                        }
                    };
                let categories_c: Option<Vec<CString>> = if alphabet.is_some() {
                    Some(Vec::new())
                } else {
                    parse_cats("categories")?
                };
                let exclude_categories_c = parse_cats("exclude_categories")?;
                let categories_ptrs: Option<Vec<*const c_char>> = categories_c
                    .as_ref()
                    .map(|list| list.iter().map(|s| s.as_ptr()).collect());
                let exclude_categories_ptrs: Option<Vec<*const c_char>> =
                    exclude_categories_c
                        .as_ref()
                        .map(|list| list.iter().map(|s| s.as_ptr()).collect());
                let (cats_ptr, cats_len) = match &categories_ptrs {
                    Some(ptrs) => (ptrs.as_ptr(), ptrs.len()),
                    None => (ptr::null(), 0),
                };
                let (exc_cats_ptr, exc_cats_len) =
                    match &exclude_categories_ptrs {
                        Some(ptrs) => (ptrs.as_ptr(), ptrs.len()),
                        None => (ptr::null(), 0),
                    };
                let include_combined: Option<String> =
                    match (alphabet, args["include_characters"].as_str()) {
                        (Some(a), Some(b)) => Some(format!("{a}{b}")),
                        (Some(a), None) => Some(a.to_owned()),
                        (None, Some(b)) => Some(b.to_owned()),
                        (None, None) => None,
                    };
                let (inc_ptr, inc_len) = match &include_combined {
                    Some(s) => (s.as_ptr(), s.len()),
                    None => (ptr::null(), 0),
                };
                let (exc_ptr, exc_len) =
                    match args["exclude_characters"].as_str() {
                        Some(s) => (s.as_ptr(), s.len()),
                        None => (ptr::null(), 0),
                    };
                let mut generator = ptr::null_mut();
                // SAFETY: every pointer is valid or null, as the engine
                // allows; owned buffers outlive the call.
                check(with_context(|ctx| unsafe {
                    hegel_c::hegel_string_generator_text(
                        ctx,
                        min,
                        max,
                        codec
                            .as_ref()
                            .map_or(ptr::null(), |codec| codec.as_ptr()),
                        min_codepoint,
                        max_codepoint,
                        cats_ptr,
                        cats_len,
                        exc_cats_ptr,
                        exc_cats_len,
                        inc_ptr,
                        inc_len,
                        exc_ptr,
                        exc_len,
                        &mut generator,
                    )
                }))?;
                self.string(generator)
            }
            "regex" => {
                let pattern =
                    text(args["pattern"].as_str().unwrap_or_default());
                let fullmatch = args["fullmatch"].as_bool().unwrap_or(true);
                let mut generator = ptr::null_mut();
                // SAFETY: pattern outlives the call; no alphabet.
                check(with_context(|ctx| unsafe {
                    hegel_c::hegel_string_generator_regex(
                        ctx,
                        pattern.as_ptr(),
                        fullmatch,
                        ptr::null(),
                        &mut generator,
                    )
                }))?;
                self.string(generator)
            }
            "span_start" => {
                let label = text(args["label"].as_str().unwrap_or("value"));
                let mut id = 0;
                // SAFETY: label outlives the call; raw is live.
                check(with_context(|ctx| unsafe {
                    hegel_c::hegel_label_from_name(ctx, label.as_ptr(), &mut id)
                }))?;
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_start_span(ctx, raw, id)
                });
                self.drew(rc)?;
                Ok(Value::Null)
            }
            "span_stop" => {
                let discard = args["discard"].as_bool().unwrap_or(false);
                // SAFETY: raw is live.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_stop_span(ctx, raw, discard)
                });
                self.drew(rc)?;
                Ok(Value::Null)
            }
            "collection" => {
                let (min, max) = counts("lists")?;
                let mut collection = ptr::null_mut();
                // SAFETY: raw is live; the collection is freed with the case.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_new_collection(
                        ctx,
                        raw,
                        min,
                        max,
                        &mut collection,
                    )
                });
                self.drew(rc)?;
                self.collections.push(collection);
                Ok(json!(self.collections.len()))
            }
            "more" => {
                let collection = self.collections[id(self.collections.len())?];
                let mut more = false;
                // SAFETY: both handles are live.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_collection_more(
                        ctx, raw, collection, &mut more,
                    )
                });
                self.drew(rc)?;
                Ok(json!(more))
            }
            "reject" => {
                let collection = self.collections[id(self.collections.len())?];
                let why = text("a duplicate");
                // SAFETY: both handles are live; why outlives the call.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_collection_reject(
                        ctx,
                        raw,
                        collection,
                        why.as_ptr(),
                    )
                });
                self.drew(rc)?;
                Ok(Value::Null)
            }
            "machine" => {
                let names: Vec<CString> = args["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|name| text(name.as_str().unwrap_or("rule")))
                    .collect();
                if names.is_empty() {
                    return Err("a machine needs a rule".to_owned());
                }
                let pointers: Vec<*const c_char> =
                    names.iter().map(|name| name.as_ptr()).collect();
                let groups = vec![0_i64; names.len()];
                let weights: Vec<f64> = (0..names.len())
                    .map(|at| args["weights"][at].as_f64().unwrap_or(1.0))
                    .collect();
                let steps = args["steps"].as_i64().unwrap_or(50).max(1);
                let (mut machine, mut workers) = (ptr::null_mut(), 0);
                // SAFETY: the arrays hold names.len() entries and outlive
                // the call; no invariants; one worker, so a sequential
                // machine.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_new_state_machine(
                        ctx,
                        raw,
                        pointers.as_ptr(),
                        groups.as_ptr(),
                        weights.as_ptr(),
                        names.len(),
                        ptr::null(),
                        ptr::null(),
                        0,
                        1,
                        1,
                        steps,
                        &mut machine,
                        &mut workers,
                    )
                });
                self.drew(rc)?;
                self.machines.push(machine);
                Ok(json!(self.machines.len()))
            }
            "round" => {
                let machine = self.machines[id(self.machines.len())?];
                let mut group = 0;
                // SAFETY: both handles are live.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_state_machine_next_group(
                        ctx, raw, machine, &mut group,
                    )
                });
                self.drew(rc)?;
                Ok(json!(group != hegel_c::HEGEL_STATE_MACHINE_DONE))
            }
            "rule" => {
                let machine = self.machines[id(self.machines.len())?];
                let mut rule = 0;
                // SAFETY: both handles are live; worker 0 of one.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_state_machine_next_rule(
                        ctx, raw, machine, 0, &mut rule,
                    )
                });
                self.drew(rc)?;
                Ok(if rule == hegel_c::HEGEL_STATE_MACHINE_DONE {
                    Value::Null
                } else {
                    json!(rule + 1)
                })
            }
            "rejected" => {
                let machine = self.machines[id(self.machines.len())?];
                // SAFETY: both handles are live; worker 0 of one.
                let rc = with_context(|ctx| unsafe {
                    hegel_c::hegel_state_machine_rule_rejected(
                        ctx, raw, machine, 0,
                    )
                });
                self.drew(rc)?;
                Ok(Value::Null)
            }
            other => Err(format!("hegel has no `{other}`")),
        }
    }

    /// A string drawn from `generator`, which is then freed.
    fn string(
        &mut self,
        generator: *mut HegelStringGenerator,
    ) -> Result<Value, String> {
        let mut result = hegel_c::hegel_generate_string_result_t {
            data: ptr::null_mut(),
            len: 0,
        };
        let raw = self.raw;
        // SAFETY: generator and raw are live; the result's buffer is
        // copied out, then it and the generator are freed once.
        let rc = with_context(|ctx| unsafe {
            hegel_c::hegel_generate_string(ctx, raw, generator, &mut result)
        });
        let drawn = self.drew(rc).map(|()| {
            let bytes = unsafe {
                std::slice::from_raw_parts(result.data.cast::<u8>(), result.len)
            };
            json!(String::from_utf8_lossy(bytes))
        });
        with_context(|ctx| unsafe {
            if drawn.is_ok() {
                let _ = hegel_c::hegel_generate_string_result_free(
                    ctx,
                    &mut result,
                );
            }
            let _ = hegel_c::hegel_string_generator_free(ctx, generator);
        });
        drawn
    }
}

impl Drop for Case {
    fn drop(&mut self) {
        with_context(|ctx| unsafe {
            // SAFETY: each handle came from the engine for this case and
            // is freed once; a case not ended is ended as an overrun, as
            // the engine needs every case it offered ended.
            if !self.done {
                let _ = hegel_c::hegel_mark_complete(
                    ctx,
                    self.raw,
                    hegel_status_t::HEGEL_STATUS_OVERRUN as u32,
                    ptr::null(),
                );
            }
            for collection in self.collections.drain(..) {
                let _ = hegel_c::hegel_collection_free(ctx, collection);
            }
            for machine in self.machines.drain(..) {
                let _ = hegel_c::hegel_state_machine_free(ctx, machine);
            }
            let _ = hegel_c::hegel_test_case_free(ctx, self.raw);
        });
    }
}

/// What tells one failure from another: the source:line it was raised at,
/// when the error says; else its first line with drawn values, quoted
/// literals, and numbers normalized so each shrunk candidate groups as the
/// same failure.
fn origin(error: &str) -> String {
    let first = error.lines().next().unwrap_or_default();
    if let Some(rest) = first.strip_prefix("codemode:") {
        let line: String =
            rest.chars().take_while(char::is_ascii_digit).collect();
        if !line.is_empty() {
            return format!("line {line}");
        }
    }
    if let Some(rest) = first.strip_prefix("module:")
        && let Some((name_part, after_name)) = rest.split_once(':')
    {
        let line: String = after_name
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if !line.is_empty() {
            let mod_name = name_part.split('@').next().unwrap_or(name_part);
            return format!("module:{mod_name}:{line}");
        }
    }
    if let Some((prefix, _)) = first.split_once("expected ") {
        let clean_prefix: String = prefix
            .chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .take(120)
            .collect();
        return format!("{clean_prefix}expected <val>, got <val>");
    }
    let mut normalized = String::with_capacity(first.len().min(200));
    let mut in_quote = false;
    let mut escape = false;
    for ch in first.chars() {
        if normalized.len() >= 200 {
            break;
        }
        if in_quote {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_quote = false;
            }
            continue;
        }
        if ch == '"' {
            in_quote = true;
            normalized.push_str("\"<str>\"");
        } else if ch.is_ascii_digit() {
            normalized.push('#');
        } else {
            normalized.push(ch);
        }
    }
    normalized
}

/// A failed case's report: its error, then what it drew and noted.
fn report(error: &str, notes: &Value) -> String {
    let mut out = error.to_owned();
    for note in notes.as_array().into_iter().flatten() {
        out.push_str("\n  ");
        out.push_str(note.as_str().unwrap_or_default());
    }
    out
}

/// A property's run as its VM drives it, every case in the one VM: the
/// engine's run, the case going on, and the report to keep.
pub struct Driver {
    run: Option<Run>,
    replay: Option<String>,
    /// The case going on, and whether the engine wants its report kept.
    case: Option<(Case, bool)>,
    /// The failing case's report: the one the engine marks to keep, the
    /// last replay of the shrunk failure, or else the latest found.
    kept: Option<String>,
    deadline: Instant,
    limit: Duration,
    /// Whether the run stopped at its deadline.
    ran_out: bool,
    /// Whether the engine said the run is over.
    drained: bool,
    /// The engine's error, which ended the run.
    broken: Option<String>,
    /// The cases begun so far.
    ran: u64,
    /// The case the first failure was found in; every case after it is
    /// hegel shrinking that failure.
    failed_at: Option<u64>,
    /// Told the cases begun and where the first failure was, as each
    /// case begins.
    on_case: Option<OnCase>,
}

/// What a [`Driver`] tells as each case begins: the cases begun, and the
/// case the first failure was found in.
pub type OnCase = Box<dyn Fn(u64, Option<u64>) + Send>;

/// The driver the host gives a property's VM. Its lock is never held
/// across an await: [`next`] takes the run out while the engine works.
pub type Shared = Arc<Mutex<Driver>>;

/// What the property's Luau asked through the `hegel` tool: `next` for
/// the next case (false once there is none), `end` to say how it ended,
/// or a draw from it.
pub async fn call(driver: &Shared, args: &Value) -> Result<Value, String> {
    if args["op"].as_str() == Some("next") {
        return next(driver).await;
    }
    let mut driver = driver.lock().expect("not poisoned");
    match args["op"].as_str().unwrap_or_default() {
        "end" => driver.end(args),
        _ => match &mut driver.case {
            Some((case, _)) => case.call(args),
            None => Err("hegel: no case is going on".to_owned()),
        },
    }
}

/// The next case: the run is taken out of the driver while the engine
/// works, off the runtime's threads, and put back.
async fn next(driver: &Shared) -> Result<Value, String> {
    let mut run = {
        let mut driver = driver.lock().expect("not poisoned");
        if driver.case.is_some() {
            return Err("hegel: the case going on has not ended".to_owned());
        }
        if driver.drained || driver.broken.is_some() {
            return Ok(json!(false));
        }
        if Instant::now() > driver.deadline {
            driver.ran_out = true;
            return Ok(json!(false));
        }
        driver.run.take().ok_or("hegel: the run is over")?
    };
    let (run, next) = tokio::task::spawn_blocking(move || {
        let next = run.next_case();
        (run, next)
    })
    .await
    .map_err(|error| format!("hegel: {error}"))?;
    let mut driver = driver.lock().expect("not poisoned");
    driver.run = Some(run);
    match next {
        Ok(Some(case)) => {
            let capture = case.should_capture();
            driver.case = Some((case, capture));
            driver.ran += 1;
            if let Some(on_case) = &driver.on_case {
                on_case(driver.ran, driver.failed_at);
            }
            Ok(json!(true))
        }
        Ok(None) => {
            driver.drained = true;
            Ok(json!(false))
        }
        Err(error) => {
            driver.broken = Some(error);
            Ok(json!(false))
        }
    }
}

impl Driver {
    /// Drives `run`, stopping after `limit`.
    pub fn new(run: Run, limit: Duration) -> Self {
        Self {
            run: Some(run),
            replay: None,
            case: None,
            kept: None,
            deadline: Instant::now() + limit,
            limit,
            ran_out: false,
            drained: false,
            broken: None,
            ran: 0,
            failed_at: None,
            on_case: None,
        }
    }

    /// [`Self::new`], telling `on_case` as each case begins.
    pub fn telling(run: Run, limit: Duration, on_case: OnCase) -> Self {
        Self {
            on_case: Some(on_case),
            ..Self::new(run, limit)
        }
    }

    /// The cases begun, and the case the first failure was found in.
    pub fn counts(&self) -> (u64, Option<u64>) {
        (self.ran, self.failed_at)
    }

    pub fn replay(&self) -> Option<&str> {
        self.replay.as_deref()
    }

    fn end(&mut self, args: &Value) -> Result<Value, String> {
        let (mut case, capture) =
            self.case.take().ok_or("hegel: no case is going on")?;
        let ended = match args["status"].as_str() {
            Some("valid") => Ended::Valid,
            Some("invalid") => Ended::Invalid,
            _ => Ended::Interesting,
        };
        let error = args["error"].as_str().unwrap_or("it failed");
        let failure_origin = args["origin"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| origin(error));
        let overran = case.overran();
        if let Err(error) = case.complete(ended, &failure_origin) {
            self.broken = Some(error);
        }
        if ended == Ended::Interesting && !overran && self.failed_at.is_none() {
            self.failed_at = Some(self.ran);
        }
        if ended == Ended::Interesting
            && !overran
            && (capture || self.kept.is_none())
        {
            self.kept = Some(report(error, &args["notes"]));
        }
        Ok(Value::Null)
    }

    /// Why the property failed, once its VM is done: `failed` says why
    /// the VM itself did, if it did. `None` when it held.
    pub fn failure(&mut self, failed: Option<String>) -> Option<String> {
        if let Some(why) = failed {
            self.case = None;
            return Some(match self.kept.take() {
                Some(kept) => {
                    format!("{why}\n(before that, it failed so)\n{kept}")
                }
                None => why,
            });
        }
        if let Some(error) = self.broken.take() {
            return Some(format!("hegel: {error}"));
        }
        if self.ran_out || !self.drained {
            let ran_out = format!(
                "property timed out after {} s after {} cases, before hegel finished",
                self.limit.as_secs(),
                self.ran,
            );
            return Some(match self.kept.take() {
                Some(kept) => format!("{kept}\n({ran_out})"),
                None => ran_out,
            });
        }
        let run = self.run.as_ref()?;
        match run.verdict() {
            Ok(Verdict::Passed) => None,
            Ok(Verdict::Failed(failures)) => {
                let mut out =
                    self.kept.take().unwrap_or_else(|| "it failed".to_owned());
                for failure in failures {
                    if let Some(caveat) = failure.caveat {
                        out.push_str(&format!("\n{caveat}"));
                    }
                    if let Some(blob) = failure.blob {
                        if self.replay.is_none() {
                            self.replay = Some(blob.clone());
                        }
                        out.push_str(&format!(
                            "\nreproduce: {{ reproduce = \"{blob}\" }}"
                        ));
                    }
                }
                Some(out)
            }
            Ok(Verdict::Broken(error)) => {
                let lines = run.lines().join("\n");
                Some(if lines.is_empty() {
                    error
                } else {
                    format!("{error}\n{lines}")
                })
            }
            Err(error) => Some(format!("hegel: {error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeout_without_failure_is_reported_as_failure() {
        let run = Run::start(
            &Settings {
                cases: 100,
                seed: 7,
            },
            None,
        )
        .expect("hegel run starts");
        let mut driver = Driver::new(run, Duration::from_secs(0));
        driver.ran_out = true;
        driver.ran = 2;
        let failure = driver.failure(None);
        assert!(
            failure
                .as_deref()
                .is_some_and(|msg| msg.contains("timed out")),
            "expected explicit timeout failure, got: {failure:?}"
        );
    }

    #[test]
    fn origin_groups_drawn_strings_and_module_lines() {
        assert_eq!(
            origin("expected \"alpha\", got \"beta\""),
            origin("expected \"zzzz\", got \"1234\"")
        );
        assert_eq!(
            origin("module:my_mod@deadbeef:42: boom \"x\""),
            "module:my_mod:42"
        );
        assert_eq!(
            origin("bad value \"hello\" at 12"),
            origin("bad value \"world\" at 99")
        );
    }
}
