//! Runs one script: a fresh Luau VM, its globals, and the loop that
//! drives it to the end, a timeout or a cancel.
//!
//! - **The VM**: every safe library, the globals, then `sandbox(true)`,
//!   with a 256 MiB memory limit.
//! - **The interrupt** fails the script once the deadline passes, the
//!   run is cancelled or `exit()` ran, and every [`YIELD_EVERY`] ticks
//!   yields the threads the engine runs (the script's and those of
//!   `parallel`), so a loop with no call in it neither holds a tokio
//!   worker nor outlives a cancel. A coroutine the script made is never
//!   yielded: its `resume` would see the yield as its own. Nor is mlua's
//!   wrapper of an async call, which would lose the call's wake-up: the
//!   yield waits for the next point outside it.
//! - **Globals that reach out** are Rust functions that return
//!   `(true, ...)` or `(false, message)`; a small Luau prelude turns the
//!   second into a Lua error with a string message, so `pcall` gets the
//!   message and not a userdata.
//! - **At the end** the engine resets its suspended threads and collects
//!   garbage, which drops the futures of calls still running: they are
//!   cancelled, and their rows say so.

use std::{
    collections::HashMap,
    sync::{
        Arc,
        Mutex,
        OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{StreamExt, stream};
use heiko_ai::message::Usage;
use heiko_decide::Decider;
use mlua::{
    Function,
    Lua,
    LuaOptions,
    LuaSerdeExt,
    MultiValue,
    StdLib,
    Table,
    Thread,
    Value as LuaValue,
    VmState,
    chunk::{ChunkMode, Compiler},
};
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{
    decide,
    host::{Host, Namespace, ToolCall, ToolEntry},
    image,
    live::DecideUpdate,
    modules::{self, Definition},
    options::Source,
    result::{
        CallRow,
        CallStatus,
        Failure,
        Item,
        MAX_ARGS_CHARS,
        MAX_CALL_ROWS,
        MAX_ERROR_CHARS,
        MAX_RESULTS_BYTES,
        Outcome,
        Returned,
        preview,
    },
    search::{self, Index},
    signature,
    store::{Snapshot, Store},
    value::{display, from_lua, item, to_lua},
};

/// The VM's memory limit.
pub const MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// Interrupt ticks between yields of the engine's threads.
pub const YIELD_EVERY: u64 = 4096;

/// Interrupt ticks between deadline checks.
const CLOCK_EVERY: u64 = 256;

/// The most output text a script may make, in bytes. The VM's memory
/// limit does not cover output, which lives outside it.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// The chunk name errors carry: `codemode:3: ...`.
const CHUNK: &str = "codemode";

const RUNNING: u8 = 0;
const TIMED_OUT: u8 = 1;
const CANCELLED: u8 = 2;
const EXITED: u8 = 3;

/// `http`, in a run that has the `http` tool (an agent's, ADR 0037):
/// `http.request` calls it, `http.secret` names a secret for its headers
/// or body. `"Bearer " .. http.secret("github")` is the secret with that
/// text before its value.
const HTTP: &str = r#"
local tools, setmetatable, getmetatable, error, type =
    tools, setmetatable, getmetatable, error, type
local Secret = {}
local function secret(name, prefix)
    if type(name) ~= "string" or name == "" then
        error("http.secret takes a secret's name", 2)
    end
    if prefix ~= nil and type(prefix) ~= "string" then
        error("http.secret's prefix is text", 2)
    end
    return setmetatable({ ["$secret"] = name, prefix = prefix }, Secret)
end
Secret.__concat = function(left, right)
    if type(left) == "string" and getmetatable(right) == Secret then
        return secret(right["$secret"], left .. (right.prefix or ""))
    end
    error('a secret can only follow text, as in "Bearer " .. http.secret("github")', 2)
end
return {
    request = function(request)
        return tools.http(request)
    end,
    secret = secret,
}
"#;

const PRELUDE: &str = r#"
local pack, unpack, error = table.pack, table.unpack, error
return function(f, level)
    return function(...)
        local r = pack(f(...))
        if r[1] then
            return unpack(r, 2, r.n)
        end
        error(r[2], level)
    end
end
"#;

fn prelude_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        Compiler::default()
            .compile(PRELUDE)
            .expect("static PRELUDE compiles")
    })
}

fn http_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| {
        Compiler::default()
            .compile(HTTP)
            .expect("static HTTP prelude compiles")
    })
}

/// One script to run.
pub struct Request {
    /// The codemode call's id: nested calls are `<call_id>/<n>`.
    pub call_id: String,
    pub source: Source,
    /// The store as the run's records fold it.
    pub store: Snapshot,
    pub cancel: CancellationToken,
    /// Values the script reads as globals, by name, as Luau values: what
    /// a caller hands it without the compiler reading it as source, nor
    /// `json.decode`'s bound on a text, only the VM's memory.
    pub inputs: Vec<(String, Value)>,
}

/// Runs `request` against `host` to its end.
pub async fn run(host: Arc<dyn Host>, request: Request) -> Outcome {
    let started = Instant::now();
    let deadline = request
        .source
        .options
        .timeout_ms
        .map(|ms| started + Duration::from_millis(ms));
    let state = Arc::new(State::new(
        host,
        request.call_id,
        request.store,
        request.cancel,
        deadline,
    ));
    let failure =
        match drive(&state, &request.source.code, &request.inputs).await {
            Ok(items) => items
                .into_iter()
                .find_map(|item| state.push(item).err().map(Failure::Error)),
            Err(failure) => Some(failure),
        };
    state.finish(
        failure,
        started.elapsed(),
        request.source.options.timeout_ms,
    )
}

/// Runs the script; `Ok` holds the items its return values make.
async fn drive(
    state: &Arc<State>,
    code: &str,
    inputs: &[(String, Value)],
) -> Result<Vec<Item>, Failure> {
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())
        .map_err(|error| Failure::Sandbox(error.to_string()))?;
    let setup = (|| -> mlua::Result<Thread> {
        install(&lua, state)?;
        lua.sandbox(true)?;
        // After the sandbox, which freezes the tables it finds among the
        // globals: an input is the script's to change.
        for (name, value) in inputs {
            lua.globals()
                .set(name.as_str(), crate::value::to_lua(&lua, value)?)?;
        }
        lua.set_memory_limit(MEMORY_LIMIT)?;
        set_interrupt(&lua, state);
        let function = match lua
            .load(code)
            .set_name(format!("={CHUNK}"))
            .set_mode(ChunkMode::Text)
            .into_function()
        {
            Ok(function) => function,
            Err(error @ mlua::Error::SyntaxError { .. }) => {
                if let Some(repaired) = repair_js_syntax(code)
                    && let Ok(function) = lua
                        .load(&repaired)
                        .set_name(format!("={CHUNK}"))
                        .set_mode(ChunkMode::Text)
                        .into_function()
                {
                    function
                } else {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        };
        let thread = lua.create_thread(function)?;
        state.own(&thread);
        Ok(thread)
    })();
    let thread = match setup {
        Ok(thread) => thread,
        Err(error @ mlua::Error::SyntaxError { .. }) => {
            return Err(Failure::Error(with_syntax_hints(
                code,
                error_text(&error),
            )));
        }
        Err(error) => return Err(Failure::Sandbox(error_text(&error))),
    };
    // Always reset suspended threads and break Lua <-> Rust future cycles on
    // any exit path, including dropping this future on abort or timeout.
    struct CloseGuard<'a> {
        lua: &'a Lua,
        state: &'a State,
        thread: Thread,
    }
    impl Drop for CloseGuard<'_> {
        fn drop(&mut self) {
            close(self.lua, self.state, &self.thread);
        }
    }
    let guard = CloseGuard {
        lua: &lua,
        state,
        thread,
    };
    let ended = {
        let script = match guard.thread.clone().into_async::<MultiValue>(()) {
            Ok(script) => script,
            Err(error) => return Err(Failure::Sandbox(error_text(&error))),
        };
        let deadline = state.deadline;
        let timer = async move {
            match deadline {
                Some(at) => tokio::time::sleep_until(at.into()).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            biased;
            result = script => Ended::Finished(result),
            () = state.exit.notified() => Ended::Exited,
            () = state.cancel.cancelled() => Ended::Cancelled,
            () = timer => Ended::TimedOut,
        }
    };
    if matches!(ended, Ended::Cancelled) {
        state.stop.store(CANCELLED, Ordering::SeqCst);
    }
    if matches!(ended, Ended::TimedOut) {
        state.stop.store(TIMED_OUT, Ordering::SeqCst);
    }
    let outcome = match (state.stop.load(Ordering::SeqCst), ended) {
        (TIMED_OUT, _) => Err(Failure::TimedOut { timeout_ms: 0 }),
        (CANCELLED, _) => Err(Failure::Cancelled),
        (EXITED, _) | (_, Ended::Exited) => Ok(Vec::new()),
        (_, Ended::Finished(Ok(values))) => returned(&lua, values),
        (_, Ended::Finished(Err(error))) => {
            Err(Failure::Error(error_text(&error)))
        }
        (_, Ended::Cancelled | Ended::TimedOut) => unreachable!("stop is set"),
    };
    drop(guard);
    outcome
}

enum Ended {
    Finished(mlua::Result<MultiValue>),
    Exited,
    Cancelled,
    TimedOut,
}

/// The items `return a, b` appends, in order; `nil` appends nothing.
fn returned(lua: &Lua, values: MultiValue) -> Result<Vec<Item>, Failure> {
    let mut items = Vec::new();
    for value in values {
        if value.is_nil() {
            continue;
        }
        items.push(item(lua, &value).map_err(|error| {
            Failure::Error(format!("The script's return value: {error}"))
        })?);
    }
    Ok(items)
}

/// Resets the engine's suspended threads and collects garbage, so the
/// futures of unfinished calls drop now. They hold the VM, so without
/// this the VM and they would keep each other alive.
fn close(lua: &Lua, state: &State, main: &Thread) {
    state
        .stop
        .compare_exchange(RUNNING, EXITED, Ordering::SeqCst, Ordering::SeqCst)
        .ok();
    let threads: Vec<Thread> = state
        .threads
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .drain()
        .map(|(_, thread)| thread)
        .chain(std::iter::once(main.clone()))
        .collect();
    // Cached tables/functions can refer to require closures, so break that
    // Lua -> Rust -> Lua ownership path before collecting the VM.
    state
        .modules
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    lua.remove_interrupt();
    if let Ok(noop) = lua.create_function(|_, ()| Ok(())) {
        for thread in &threads {
            let _ = thread.reset(noop.clone());
        }
    }
    drop(threads);
    let _ = lua.gc_collect();
    let _ = lua.gc_collect();
}

/// The text of a Lua error, without its traceback. A message with no
/// position gets the script line the traceback names, if any.
pub fn error_text(error: &mlua::Error) -> String {
    match error {
        mlua::Error::CallbackError { traceback, cause } => {
            with_line(error_text(cause), traceback)
        }
        mlua::Error::RuntimeError(text) => {
            let (message, traceback) = match text.find("\nstack traceback:") {
                Some(at) => (&text[..at], &text[at..]),
                None => (text.as_str(), ""),
            };
            with_line(message.to_owned(), traceback)
        }
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => "not enough memory".into(),
        mlua::Error::WithContext { context, cause } => {
            format!("{context}: {}", error_text(cause))
        }
        other => other.to_string(),
    }
}

fn with_line(message: String, traceback: &str) -> String {
    let prefix = format!("{CHUNK}:");
    if message.starts_with(&prefix) {
        return message;
    }
    let line = traceback.lines().find_map(|line| {
        let rest = line.trim().strip_prefix(&prefix)?;
        let digits: String =
            rest.chars().take_while(char::is_ascii_digit).collect();
        (!digits.is_empty() && rest[digits.len()..].starts_with(':'))
            .then_some(digits)
    });
    match line {
        Some(line) => format!("{CHUNK}:{line}: {message}"),
        None => message,
    }
}

/// Appends targeted Luau syntax hints when a compile error exhibits a common
/// JavaScript/Python-ism (`{ key: value }`, backtick raw strings, or `!=`).
fn with_syntax_hints(code: &str, mut message: String) -> String {
    let error_line = message
        .split_once(':')
        .and_then(|(_, rest)| rest.split_once(':'))
        .and_then(|(line, _)| line.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1))
        .and_then(|idx| code.lines().nth(idx))
        .unwrap_or("");

    let mut hints = Vec::new();
    if message.contains("Expected identifier when parsing method name")
        || message.contains("got ':'")
        || (error_line.contains('{') && error_line.contains(':'))
    {
        hints.push(
            "Luau table value literals use '=' (`{ key = value }`), not ':' (`:` is method-call / type syntax).",
        );
    }
    if code.contains('`') {
        hints.push(
            "Luau backtick strings (`` `...` ``) interpolate `{expr}` and backslash escapes; use `[=[ ... ]=]` for raw shell commands, regexes, or multi-line text.",
        );
    }
    if message.contains("'!='") || error_line.contains("!=") {
        hints.push("Luau inequality is `~=`, not `!=`.");
    }
    if !hints.is_empty() {
        message.push_str("\nHint: ");
        message.push_str(&hints.join(" "));
    }
    message
}

const LUAU_KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function",
    "if", "in", "local", "nil", "not", "or", "repeat", "return", "then",
    "true", "until", "while",
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum BraceKind {
    Value,
    Type,
}

struct BraceFrame {
    kind: BraceKind,
    parens: usize,
    brackets: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrevSig {
    StartOrStmt,
    Export,
    TypeIntro,
    Other,
}

fn long_bracket_eqs(bytes: &[u8]) -> Option<usize> {
    if bytes.first() != Some(&b'[') {
        return None;
    }
    let eqs = bytes[1..].iter().take_while(|&&b| b == b'=').count();
    (bytes.get(1 + eqs) == Some(&b'[')).then_some(eqs)
}

fn skip_long_bracket(bytes: &[u8], start: usize, eqs: usize) -> usize {
    let mut i = start + 2 + eqs;
    while i < bytes.len() {
        if bytes[i] == b']'
            && bytes[i + 1..].iter().take_while(|&&b| b == b'=').count() == eqs
            && bytes.get(i + 1 + eqs) == Some(&b']')
        {
            return i + 2 + eqs;
        }
        i += 1;
    }
    bytes.len()
}

fn skip_quoted(bytes: &[u8], start: usize) -> usize {
    let quote = bytes[start];
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b if b == quote || b == b'\n' => return (i + 1).min(bytes.len()),
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_backtick(bytes: &[u8], start: usize) -> usize {
    let mut i = start + 1;
    let mut braces = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i = (i + 2).min(bytes.len()),
            b'`' if braces == 0 => return i + 1,
            b'{' => {
                braces += 1;
                i += 1;
            }
            b'}' if braces > 0 => {
                braces -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

fn skip_trivia(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if bytes[i].is_ascii_whitespace() {
            i += 1;
        } else if bytes[i..].starts_with(b"--") {
            if let Some(eqs) = long_bracket_eqs(&bytes[i + 2..]) {
                i = skip_long_bracket(bytes, i + 2, eqs);
            } else {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
        } else {
            break;
        }
    }
    i
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn looks_like_tight_method_call(bytes: &[u8], colon_at: usize) -> bool {
    let after = colon_at + 1;
    if after >= bytes.len() || !is_ident_start(bytes[after]) {
        return false;
    }
    let mut end = after + 1;
    while end < bytes.len() && is_ident_continue(bytes[end]) {
        end += 1;
    }
    let next = skip_trivia(bytes, end);
    matches!(bytes.get(next), Some(b'(' | b'"' | b'\'' | b'{'))
        || bytes.get(next..).and_then(long_bracket_eqs).is_some()
}

fn wrap_long_bracket(body: &str) -> String {
    let mut eqs = 1usize;
    loop {
        let close = format!("]{}]", "=".repeat(eqs));
        if !body.contains(&close) {
            let eq = "=".repeat(eqs);
            let lead_nl = if body.starts_with('\n') || body.starts_with("\r\n")
            {
                "\n"
            } else {
                ""
            };
            return format!("[{eq}[{lead_nl}{body}]{eq}]");
        }
        eqs += 1;
    }
}

/// Fallback lexical repair invoked strictly when unmodified `code` fails
/// `lua.load` with a `SyntaxError`. Rewrites unambiguous JS/JSON table-value
/// colons (`{ key: val }`, `{ "key": val }`) to Luau `=` / `["key"] =`,
/// multi-line `{`-free backtick strings to `[=[...]=]`, and `!=` to `~=`
/// outside strings, comments, and Luau type annotations.
fn repair_js_syntax(code: &str) -> Option<String> {
    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len() + 16);
    let mut braces: Vec<BraceFrame> = Vec::new();
    let mut top_parens = 0usize;
    let mut at_field_start = false;
    let mut in_type_alias_header = false;
    let mut prev_sig = PrevSig::StartOrStmt;
    let mut changed = false;
    let mut i = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push_str(&code[start..i]);
            continue;
        }
        if bytes[i..].starts_with(b"--") {
            let end = if let Some(eqs) = long_bracket_eqs(&bytes[i + 2..]) {
                skip_long_bracket(bytes, i + 2, eqs)
            } else {
                let mut j = i + 2;
                while j < bytes.len() && bytes[j] != b'\n' {
                    j += 1;
                }
                j
            };
            out.push_str(&code[i..end]);
            i = end;
            continue;
        }
        if let Some(eqs) = long_bracket_eqs(&bytes[i..]) {
            let end = skip_long_bracket(bytes, i, eqs);
            out.push_str(&code[i..end]);
            i = end;
            at_field_start = false;
            prev_sig = PrevSig::Other;
            continue;
        }
        if b == b'"' || b == b'\'' {
            let end = skip_quoted(bytes, i);
            let in_value_field = braces.last().is_some_and(|f| {
                f.kind == BraceKind::Value && f.parens == 0 && f.brackets == 0
            }) && at_field_start;
            if in_value_field {
                let after_ws = skip_trivia(bytes, end);
                if bytes.get(after_ws) == Some(&b':')
                    && bytes.get(after_ws + 1) != Some(&b':')
                {
                    out.push('[');
                    out.push_str(&code[i..end]);
                    out.push_str("] =");
                    i = after_ws + 1;
                    at_field_start = false;
                    prev_sig = PrevSig::Other;
                    changed = true;
                    continue;
                }
            }
            out.push_str(&code[i..end]);
            i = end;
            at_field_start = false;
            prev_sig = PrevSig::Other;
            continue;
        }
        if b == b'`' {
            let end = skip_backtick(bytes, i);
            if end <= bytes.len()
                && bytes.get(end.saturating_sub(1)) == Some(&b'`')
                && end >= i + 2
            {
                let inner = &code[i + 1..end - 1];
                if inner.contains('\n')
                    && !inner.contains('{')
                    && !inner.contains("\\`")
                {
                    out.push_str(&wrap_long_bracket(inner));
                    i = end;
                    at_field_start = false;
                    prev_sig = PrevSig::Other;
                    changed = true;
                    continue;
                }
            }
            out.push_str(&code[i..end]);
            i = end;
            at_field_start = false;
            prev_sig = PrevSig::Other;
            continue;
        }
        if is_ident_start(b) {
            let mut end = i + 1;
            while end < bytes.len() && is_ident_continue(bytes[end]) {
                end += 1;
            }
            let ident = &code[i..end];
            let in_value_field = braces.last().is_some_and(|f| {
                f.kind == BraceKind::Value && f.parens == 0 && f.brackets == 0
            }) && at_field_start;
            if in_value_field && !LUAU_KEYWORDS.contains(&ident) {
                let after_ws = skip_trivia(bytes, end);
                if bytes.get(after_ws) == Some(&b':')
                    && bytes.get(after_ws + 1) != Some(&b':')
                    && !(after_ws == end
                        && looks_like_tight_method_call(bytes, after_ws))
                {
                    out.push_str(ident);
                    out.push_str(&code[end..after_ws]);
                    out.push('=');
                    i = after_ws + 1;
                    at_field_start = false;
                    prev_sig = PrevSig::Other;
                    changed = true;
                    continue;
                }
            }
            out.push_str(ident);
            i = end;
            at_field_start = false;
            if braces.is_empty() && top_parens == 0 {
                if ident == "export" && prev_sig == PrevSig::StartOrStmt {
                    prev_sig = PrevSig::Export;
                    continue;
                }
                if ident == "type"
                    && matches!(
                        prev_sig,
                        PrevSig::StartOrStmt | PrevSig::Export
                    )
                {
                    let after_ws = skip_trivia(bytes, i);
                    if bytes.get(after_ws).is_some_and(|&c| is_ident_start(c)) {
                        in_type_alias_header = true;
                        prev_sig = PrevSig::Other;
                        continue;
                    }
                }
            }
            prev_sig = if matches!(
                ident,
                "return"
                    | "do"
                    | "then"
                    | "else"
                    | "elseif"
                    | "repeat"
                    | "local"
            ) {
                in_type_alias_header = false;
                PrevSig::StartOrStmt
            } else {
                PrevSig::Other
            };
            continue;
        }
        if b == b'!' && bytes.get(i + 1) == Some(&b'=') {
            out.push_str("~=");
            i += 2;
            at_field_start = false;
            prev_sig = PrevSig::Other;
            changed = true;
            continue;
        }
        if b == b':' && bytes.get(i + 1) == Some(&b':') {
            out.push_str("::");
            i += 2;
            at_field_start = false;
            prev_sig = PrevSig::TypeIntro;
            continue;
        }
        if b == b'-' && bytes.get(i + 1) == Some(&b'>') {
            out.push_str("->");
            i += 2;
            at_field_start = false;
            prev_sig = PrevSig::TypeIntro;
            continue;
        }
        match b {
            b':' => {
                out.push(':');
                i += 1;
                at_field_start = false;
                prev_sig = PrevSig::TypeIntro;
            }
            b'=' if !matches!(bytes.get(i + 1), Some(b'=')) => {
                out.push('=');
                i += 1;
                at_field_start = false;
                if in_type_alias_header && braces.is_empty() && top_parens == 0
                {
                    in_type_alias_header = false;
                    prev_sig = PrevSig::TypeIntro;
                } else {
                    prev_sig = PrevSig::Other;
                }
            }
            b'{' => {
                out.push('{');
                i += 1;
                let kind =
                    if braces.last().is_some_and(|f| f.kind == BraceKind::Type)
                        || prev_sig == PrevSig::TypeIntro
                    {
                        BraceKind::Type
                    } else {
                        BraceKind::Value
                    };
                braces.push(BraceFrame {
                    kind,
                    parens: 0,
                    brackets: 0,
                });
                at_field_start = kind == BraceKind::Value;
                prev_sig = PrevSig::Other;
            }
            b'}' => {
                out.push('}');
                i += 1;
                braces.pop();
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
            b'(' => {
                out.push('(');
                i += 1;
                match braces.last_mut() {
                    Some(frame) => frame.parens += 1,
                    None => top_parens += 1,
                }
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
            b')' => {
                out.push(')');
                i += 1;
                match braces.last_mut() {
                    Some(frame) => {
                        frame.parens = frame.parens.saturating_sub(1)
                    }
                    None => top_parens = top_parens.saturating_sub(1),
                }
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
            b'[' => {
                out.push('[');
                i += 1;
                if let Some(frame) = braces.last_mut() {
                    frame.brackets += 1;
                }
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
            b']' => {
                out.push(']');
                i += 1;
                if let Some(frame) = braces.last_mut() {
                    frame.brackets = frame.brackets.saturating_sub(1);
                }
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
            b',' | b';' => {
                out.push(b as char);
                i += 1;
                if let Some(frame) = braces.last() {
                    at_field_start = frame.kind == BraceKind::Value
                        && frame.parens == 0
                        && frame.brackets == 0;
                    prev_sig = PrevSig::Other;
                } else {
                    at_field_start = false;
                    if b == b';' {
                        in_type_alias_header = false;
                        prev_sig = PrevSig::StartOrStmt;
                    } else {
                        prev_sig = PrevSig::Other;
                    }
                }
            }
            b'|' | b'&' if prev_sig == PrevSig::TypeIntro => {
                out.push(b as char);
                i += 1;
            }
            _ => {
                let ch = code[i..].chars().next().expect("non-empty slice");
                out.push(ch);
                i += ch.len_utf8();
                at_field_start = false;
                prev_sig = PrevSig::Other;
            }
        }
    }

    changed.then_some(out)
}

/// Everything a script's globals share.
struct State {
    host: Arc<dyn Host>,
    call_id: String,
    tools: Vec<ToolEntry>,
    by_name: HashMap<String, usize>,
    namespaces: Vec<Namespace>,
    index: Index,
    decide: Option<Arc<dyn Decider>>,
    decide_slots: Semaphore,
    sequential: tokio::sync::Mutex<()>,
    items: Mutex<Vec<Item>>,
    output_bytes: AtomicUsize,
    output_byte_limit: usize,
    output_exceeded: AtomicBool,
    calls: Mutex<Calls>,
    store: Mutex<Store>,
    usage: Mutex<Usage>,
    stop: AtomicU8,
    exit: Notify,
    cancel: CancellationToken,
    deadline: Option<Instant>,
    ticks: AtomicU64,
    /// A yield of the engine's threads is due at the next point one may
    /// be taken ([`set_interrupt`]).
    yield_owed: AtomicBool,
    threads: Mutex<HashMap<usize, Thread>>,
    modules: Mutex<HashMap<String, LuaValue>>,
    module_load: tokio::sync::Mutex<HashMap<String, String>>,
}

#[derive(Default)]
struct Calls {
    rows: Vec<CallRow>,
    started: Vec<Instant>,
    /// Bytes the rows' results take ([`MAX_RESULTS_BYTES`]).
    result_bytes: usize,
    total: usize,
    tools: usize,
    decide: usize,
}

impl State {
    fn new(
        host: Arc<dyn Host>,
        call_id: String,
        store: Snapshot,
        cancel: CancellationToken,
        deadline: Option<Instant>,
    ) -> Self {
        let output_byte_limit = host.output_byte_limit();
        let mut tools = host.tools();
        tools.sort_by(|a, b| a.name.cmp(&b.name));
        tools.dedup_by(|a, b| a.name == b.name);
        let namespaces = host.namespaces();
        let by_name = tools
            .iter()
            .enumerate()
            .map(|(i, tool)| (tool.name.clone(), i))
            .collect();
        let index = Index::new(&tools, &namespaces);
        let decide = host.decide();
        Self {
            host,
            call_id,
            tools,
            by_name,
            namespaces,
            index,
            decide,
            decide_slots: Semaphore::new(decide::MAX_IN_FLIGHT),
            sequential: tokio::sync::Mutex::new(()),
            items: Mutex::default(),
            output_bytes: AtomicUsize::new(0),
            output_byte_limit,
            output_exceeded: AtomicBool::new(false),
            calls: Mutex::default(),
            store: Mutex::new(Store::new(store)),
            usage: Mutex::default(),
            stop: AtomicU8::new(RUNNING),
            exit: Notify::new(),
            cancel,
            deadline,
            ticks: AtomicU64::new(0),
            yield_owed: AtomicBool::new(false),
            threads: Mutex::default(),
            modules: Mutex::default(),
            module_load: tokio::sync::Mutex::new(HashMap::new()),
        }
    }

    fn own(&self, thread: &Thread) {
        self.threads
            .lock()
            .expect("not poisoned")
            .insert(thread.to_pointer() as usize, thread.clone());
    }

    fn disown(&self, thread: &Thread) {
        self.threads
            .lock()
            .expect("not poisoned")
            .remove(&(thread.to_pointer() as usize));
    }

    fn owns_current(&self, lua: &Lua) -> bool {
        let current = lua.current_thread().to_pointer() as usize;
        self.threads
            .lock()
            .expect("not poisoned")
            .contains_key(&current)
    }

    fn push(&self, item: Item) -> Result<(), String> {
        let size = match &item {
            Item::Text(text) | Item::Json(text) => text.len(),
            Item::Image(image) => image.data.len(),
        };
        let total = self.output_bytes.fetch_add(size, Ordering::SeqCst) + size;
        if total > self.output_byte_limit {
            self.output_exceeded.store(true, Ordering::SeqCst);
            return Err(format!(
                "the script's output passed {} bytes",
                self.output_byte_limit
            ));
        }
        self.items.lock().expect("not poisoned").push(item);
        Ok(())
    }

    /// Starts a row; `decide` rows have their own numbering. A decider row is
    /// reported to the host as it starts and as it ends ([`DecideUpdate`]):
    /// its request makes no run events, unlike a tool call.
    fn begin(
        &self,
        name: &str,
        args: &Value,
        is_decide: bool,
    ) -> CallGuard<'_> {
        let mut calls = self.calls.lock().expect("not poisoned");
        calls.total += 1;
        let after = calls.tools;
        let id = if is_decide {
            calls.decide += 1;
            format!("{}/decide/{}", self.call_id, calls.decide)
        } else {
            calls.tools += 1;
            format!("{}/{}", self.call_id, calls.tools)
        };
        let row = (calls.rows.len() < MAX_CALL_ROWS).then(|| {
            calls.rows.push(CallRow {
                id: id.clone(),
                name: name.to_owned(),
                args: preview(&args.to_string(), MAX_ARGS_CHARS),
                status: CallStatus::Running,
                ms: 0,
                error: None,
                cost: None,
                usage_uncertain: false,
                result: None,
            });
            calls.started.push(Instant::now());
            calls.rows.len() - 1
        });
        let update = row.and_then(|row| {
            if is_decide {
                Some(DecideUpdate::new(&calls.rows[row], after).to_details())
            } else if name == "infer" {
                Some(
                    crate::live::InferUpdate::new(&calls.rows[row])
                        .to_details(),
                )
            } else {
                None
            }
        });
        drop(calls);
        let guard = CallGuard {
            state: self,
            row,
            id,
            decide_after: is_decide.then_some(after),
            done: false,
        };
        if let Some(update) = update {
            self.host.update(update);
        }
        guard
    }

    fn finish(
        &self,
        failure: Option<Failure>,
        wall: Duration,
        timeout_ms: Option<u64>,
    ) -> Outcome {
        let failure = failure
            .map(|failure| match failure {
                Failure::TimedOut { .. } => Failure::TimedOut {
                    timeout_ms: timeout_ms.unwrap_or(0),
                },
                other => other,
            })
            .or_else(|| {
                self.output_exceeded.load(Ordering::SeqCst).then(|| {
                    Failure::Error(format!(
                        "the script's output passed {} bytes",
                        self.output_byte_limit
                    ))
                })
            });
        let mut calls =
            std::mem::take(&mut *self.calls.lock().expect("not poisoned"));
        for (row, started) in calls.rows.iter_mut().zip(&calls.started) {
            if row.status == CallStatus::Running {
                row.status = CallStatus::Cancelled;
                row.ms = started.elapsed().as_millis() as u64;
            }
        }
        let store = failure
            .is_none()
            .then(|| self.store.lock().expect("not poisoned").writes().clone());
        Outcome {
            failure,
            wall,
            items: std::mem::take(
                &mut *self.items.lock().expect("not poisoned"),
            ),
            calls: calls.rows,
            calls_total: calls.total,
            store,
            usage: self.usage.lock().expect("not poisoned").clone(),
        }
    }
}

/// A started row. Dropped unfinished, it is cancelled.
struct CallGuard<'a> {
    state: &'a State,
    row: Option<usize>,
    id: String,
    /// For a decider row, the tool calls started before it: its row is
    /// reported to the host when it ends.
    decide_after: Option<usize>,
    done: bool,
}

impl CallGuard<'_> {
    fn end(
        mut self,
        status: CallStatus,
        error: Option<&str>,
        cost: Option<f64>,
        usage_uncertain: bool,
    ) {
        self.record(status, error, cost, usage_uncertain);
    }

    /// [`Self::end`] for a call that returned: an ok one keeps what it
    /// returned while the rows' results stay under [`MAX_RESULTS_BYTES`].
    /// A failed one's row draws from its error.
    fn returned(
        mut self,
        status: CallStatus,
        error: Option<&str>,
        cost: Option<f64>,
        usage_uncertain: bool,
        returned: Option<Returned>,
    ) {
        if let (Some(row), Some(returned), CallStatus::Ok) =
            (self.row, returned, status)
        {
            let mut calls = self.state.calls.lock().expect("not poisoned");
            let bytes = returned.bytes();
            if calls.result_bytes + bytes <= MAX_RESULTS_BYTES {
                calls.result_bytes += bytes;
                calls.rows[row].result = Some(returned);
            }
        }
        self.record(status, error, cost, usage_uncertain);
    }

    fn record(
        &mut self,
        status: CallStatus,
        error: Option<&str>,
        cost: Option<f64>,
        usage_uncertain: bool,
    ) {
        self.done = true;
        let Some(row) = self.row else {
            return;
        };
        let mut calls = self.state.calls.lock().expect("not poisoned");
        let ms = calls.started[row].elapsed().as_millis() as u64;
        let row = &mut calls.rows[row];
        row.status = status;
        row.ms = ms;
        row.error = error.map(|e| preview(e, MAX_ERROR_CHARS));
        row.cost = cost;
        row.usage_uncertain = usage_uncertain;
        let update = self
            .decide_after
            .map(|after| DecideUpdate::new(row, after).to_details())
            .or_else(|| {
                (row.name == "infer")
                    .then(|| crate::live::InferUpdate::new(row).to_details())
            });
        drop(calls);
        if let Some(update) = update {
            self.state.host.update(update);
        }
    }
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.record(CallStatus::Cancelled, None, None, false);
        }
    }
}

fn set_interrupt(lua: &Lua, state: &Arc<State>) {
    let state = Arc::clone(state);
    lua.set_interrupt(move |lua| {
        let tick = state.ticks.fetch_add(1, Ordering::Relaxed);
        match state.stop.load(Ordering::Relaxed) {
            RUNNING => {}
            TIMED_OUT => return Err(mlua::Error::runtime("Script timed out")),
            CANCELLED => return Err(mlua::Error::runtime("Script cancelled")),
            _ => return Err(mlua::Error::runtime("exit")),
        }
        if state.cancel.is_cancelled() {
            state.stop.store(CANCELLED, Ordering::SeqCst);
            return Err(mlua::Error::runtime("Script cancelled"));
        }
        if tick.is_multiple_of(CLOCK_EVERY)
            && state.deadline.is_some_and(|at| Instant::now() >= at)
        {
            state.stop.store(TIMED_OUT, Ordering::SeqCst);
            return Err(mlua::Error::runtime("Script timed out"));
        }
        if tick % YIELD_EVERY == YIELD_EVERY - 1 {
            state.yield_owed.store(true, Ordering::Relaxed);
        }
        // A yield owed waits for a point outside mlua's wrapper of an
        // async call: one there, between a poll that left the call
        // pending and the wrapper's own yield, is taken for a yield of no
        // call, so the engine wakes itself at once and the next resume
        // reaches the wrapper's yield without polling the call. A wake-up
        // the call sent in between is spent on that resume, and the
        // script sleeps until its deadline.
        if state.yield_owed.load(Ordering::Relaxed)
            && state.owns_current(lua)
            && !in_async_wrapper(lua)
        {
            state.yield_owed.store(false, Ordering::Relaxed);
            return Ok(VmState::Yield);
        }
        Ok(VmState::Continue)
    });
}

/// Whether the running function is mlua's wrapper of an async
/// function, which polls the call's future and yields while it is
/// pending.
fn in_async_wrapper(lua: &Lua) -> bool {
    lua.inspect_stack(0, |debug| {
        debug.source().source.as_deref() == Some("=__mlua_async_poll")
    })
    .unwrap_or(false)
}

/// `(true, values...)`.
fn ok(values: impl IntoIterator<Item = LuaValue>) -> MultiValue {
    let mut out = MultiValue::new();
    out.push_back(LuaValue::Boolean(true));
    out.extend(values);
    out
}

/// `(false, message)`.
fn fail(lua: &Lua, message: impl AsRef<str>) -> mlua::Result<MultiValue> {
    let mut out = MultiValue::new();
    out.push_back(LuaValue::Boolean(false));
    out.push_back(LuaValue::String(lua.create_string(message.as_ref())?));
    Ok(out)
}

/// Error levels for the prelude: `0` keeps the message as it is, `2`
/// adds the line of the script that called the global.
const AS_IS: u32 = 0;
const AT_CALLER: u32 = 2;

fn install(lua: &Lua, state: &Arc<State>) -> mlua::Result<()> {
    let lift: Function = lua
        .load(prelude_bytecode())
        .set_name("=prelude")
        .set_mode(ChunkMode::Binary)
        .call(())?;
    let lifted = |f: Function, level: u32| -> mlua::Result<Function> {
        lift.call((f, level))
    };
    let globals = lua.globals();
    // mlua's `require` loads modules from files.
    globals.raw_remove("require")?;
    let s = Arc::clone(state);
    globals.set(
        "require",
        lifted(
            lua.create_async_function(move |lua, args: MultiValue| {
                let s = Arc::clone(&s);
                async move {
                    let (name, version) = match require_args(args) {
                        Ok(args) => args,
                        Err(message) => return fail(&lua, message),
                    };
                    match load_module(&lua, &s, &name, version.as_deref()).await
                    {
                        Ok(value) => Ok(ok([value])),
                        Err(message) => fail(&lua, message),
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;

    install_pure(lua, &lifted)?;

    // Output.
    let s = Arc::clone(state);
    globals.set(
        "text",
        lifted(
            lua.create_function(move |lua, value: LuaValue| {
                match item(lua, &value).and_then(|item| s.push(item)) {
                    Ok(()) => Ok(ok([])),
                    Err(error) => fail(lua, format!("text(): {error}")),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "print",
        lifted(
            lua.create_function(move |lua, values: MultiValue| {
                let mut parts = Vec::with_capacity(values.len());
                for value in &values {
                    let part = match value {
                        LuaValue::Nil => Ok("nil".to_owned()),
                        other => display(lua, other),
                    };
                    match part {
                        Ok(part) => parts.push(part),
                        Err(error) => {
                            return fail(lua, format!("print(): {error}"));
                        }
                    }
                }
                match s.push(Item::Text(parts.join("\t"))) {
                    Ok(()) => Ok(ok([])),
                    Err(error) => fail(lua, format!("print(): {error}")),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "image",
        lifted(
            lua.create_function(move |lua, value: LuaValue| {
                let parsed = from_lua(lua, &value)
                    .map_err(|error| format!("image(): {error}"))
                    .and_then(|json| image::parse(&json))
                    .and_then(|image| s.push(Item::Image(image)));
                match parsed {
                    Ok(()) => Ok(ok([])),
                    Err(error) => fail(lua, error),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "exit",
        lifted(
            lua.create_function(move |lua, ()| {
                s.stop
                    .compare_exchange(
                        RUNNING,
                        EXITED,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .ok();
                s.exit.notify_one();
                fail(lua, "exit")
            })?,
            AS_IS,
        )?,
    )?;

    // The store.
    let s = Arc::clone(state);
    globals.set(
        "store",
        lifted(
            lua.create_function(
                move |lua, (key, value): (LuaValue, LuaValue)| {
                    let LuaValue::String(key) = key else {
                        return fail(lua, "store(): the key must be a string");
                    };
                    let key = key.to_string_lossy();
                    let value = match value {
                        LuaValue::Nil => None,
                        other => match from_lua(lua, &other) {
                            Ok(json) => Some(json),
                            Err(error) => {
                                return fail(lua, format!("store(): {error}"));
                            }
                        },
                    };
                    match s
                        .store
                        .lock()
                        .expect("not poisoned")
                        .store(&key, value)
                    {
                        Ok(()) => Ok(ok([])),
                        Err(error) => fail(lua, error),
                    }
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "load",
        lifted(
            lua.create_function(move |lua, key: LuaValue| {
                let LuaValue::String(key) = key else {
                    return fail(lua, "load(): the key must be a string");
                };
                let value = s
                    .store
                    .lock()
                    .expect("not poisoned")
                    .load(&key.to_string_lossy())
                    .cloned();
                match value {
                    Some(value) => Ok(ok([to_lua(lua, &value)?])),
                    None => Ok(ok([LuaValue::Nil])),
                }
            })?,
            AT_CALLER,
        )?,
    )?;

    // Tools.
    let tools = lua.create_table()?;
    for (i, tool) in state.tools.iter().enumerate() {
        tools.set(
            tool.name.as_str(),
            lifted(tool_function(lua, state, i)?, AS_IS)?,
        )?;
    }
    globals.set("tools", tools)?;
    if state.by_name.contains_key("http") {
        let http: Table = lua
            .load(http_bytecode())
            .set_name("=http")
            .set_mode(ChunkMode::Binary)
            .call(())?;
        http.set_readonly(true);
        globals.set("http", http)?;
    }
    let s = Arc::clone(state);
    globals.set(
        "parallel",
        lifted(
            lua.create_async_function(move |lua, functions: MultiValue| {
                let s = Arc::clone(&s);
                async move {
                    let results =
                        match run_parallel(&lua, &s, functions).await? {
                            Ok(results) => results,
                            Err(message) => return fail(&lua, message),
                        };
                    let mut values = Vec::with_capacity(results.len());
                    for result in results {
                        match result {
                            Ok(mut returned) => {
                                values.push(
                                    returned
                                        .pop_front()
                                        .unwrap_or(LuaValue::Nil),
                                );
                            }
                            Err(error) => {
                                return fail(&lua, error_text(&error));
                            }
                        }
                    }
                    Ok(ok(values))
                }
            })?,
            AS_IS,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "parallel_settled",
        lifted(
            lua.create_async_function(move |lua, functions: MultiValue| {
                let s = Arc::clone(&s);
                async move {
                    let results =
                        match run_parallel(&lua, &s, functions).await? {
                            Ok(results) => results,
                            Err(message) => return fail(&lua, message),
                        };
                    let list = lua.create_table()?;
                    for result in results {
                        let entry = lua.create_table()?;
                        match result {
                            Ok(mut returned) => {
                                entry.set("ok", true)?;
                                entry.set(
                                    "value",
                                    returned
                                        .pop_front()
                                        .unwrap_or(LuaValue::Nil),
                                )?;
                            }
                            Err(error) => {
                                entry.set("ok", false)?;
                                entry.set("error", error_text(&error))?;
                            }
                        }
                        list.push(entry)?;
                    }
                    list.set_metatable(Some(lua.array_metatable()))?;
                    Ok(ok([LuaValue::Table(list)]))
                }
            })?,
            AS_IS,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "map",
        lifted(
            lua.create_async_function(move |lua, args: MultiValue| {
                let s = Arc::clone(&s);
                async move {
                    match run_map(&lua, &s, args).await? {
                        Ok(results) => Ok(ok([LuaValue::Table(results)])),
                        Err(message) => fail(&lua, message),
                    }
                }
            })?,
            AS_IS,
        )?,
    )?;

    // Discovery.
    let all = lua.create_table()?;
    for tool in &state.tools {
        all.push(entry_table(lua, tool)?)?;
    }
    all.set_metatable(Some(lua.array_metatable()))?;
    globals.set("ALL_TOOLS", all)?;
    let s = Arc::clone(state);
    globals.set(
        "search_tools",
        lifted(
            lua.create_function(
                move |lua, (query, options): (LuaValue, LuaValue)| {
                    let LuaValue::String(query) = query else {
                        return fail(
                            lua,
                            "search_tools(): the query must be a string",
                        );
                    };
                    let (limit, namespace) = match search_options(lua, &options)
                    {
                        Ok(parsed) => parsed,
                        Err(error) => {
                            return fail(
                                lua,
                                format!("search_tools(): {error}"),
                            );
                        }
                    };
                    let found = s.index.search(
                        &query.to_string_lossy(),
                        limit,
                        namespace.as_deref(),
                    );
                    let list = lua.create_table()?;
                    for i in found {
                        list.push(entry_table(lua, &s.tools[i])?)?;
                    }
                    list.set_metatable(Some(lua.array_metatable()))?;
                    Ok(ok([LuaValue::Table(list)]))
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "describe_tool",
        lifted(
            lua.create_function(move |lua, name: LuaValue| {
                let LuaValue::String(name) = name else {
                    return fail(
                        lua,
                        "describe_tool(): the name must be a string",
                    );
                };
                let Some(&i) = s.by_name.get(&name.to_string_lossy()) else {
                    return Ok(ok([LuaValue::Nil]));
                };
                Ok(ok([LuaValue::String(
                    lua.create_string(signature::describe(&s.tools[i]))?,
                )]))
            })?,
            AT_CALLER,
        )?,
    )?;
    let s = Arc::clone(state);
    globals.set(
        "describe_namespace",
        lifted(
            lua.create_function(move |lua, name: LuaValue| {
                let LuaValue::String(name) = name else {
                    return fail(
                        lua,
                        "describe_namespace(): the name must be a string",
                    );
                };
                let name = name.to_string_lossy();
                match namespace(&s, &name) {
                    Some(value) => Ok(ok([to_lua(lua, &value)?])),
                    None => Ok(ok([LuaValue::Nil])),
                }
            })?,
            AT_CALLER,
        )?,
    )?;

    // The decider.
    if state.decide.is_some() {
        let table = lua.create_table()?;
        for function in ["predicate", "choice", "score", "ask"] {
            table.set(
                function,
                lifted(decide_function(lua, state, function)?, AS_IS)?,
            )?;
        }
        globals.set("decide", table)?;
    }
    Ok(())
}

/// The globals that reach nothing: `json`, `toml`, `yaml`, `regex`,
/// `base64`, `unicode`, `rfc3339`, and `array`. A plugin's actor
/// (ADR 0056), whose VM reaches nothing but through commands, has these
/// alone.
pub fn install_pure(
    lua: &Lua,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
) -> mlua::Result<()> {
    let globals = lua.globals();
    let array_meta = lua.array_metatable();
    array_meta.set_readonly(true);
    let json = lua.create_table()?;
    json.set("null", lua.null())?;
    json.set(
        "encode",
        lifted(
            lua.create_function(
                |lua, value: LuaValue| match crate::json::encode(lua, &value) {
                    Ok(text) => {
                        Ok(ok([LuaValue::String(lua.create_string(text)?)]))
                    }
                    Err(error) => fail(lua, format!("json.encode(): {error}")),
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    json.set(
        "decode",
        lifted(
            lua.create_function(|lua, text: LuaValue| {
                let LuaValue::String(text) = text else {
                    return fail(
                        lua,
                        "json.decode(): the text must be a string",
                    );
                };
                match crate::json::decode(&text.as_bytes()) {
                    Ok(value) => Ok(ok([to_lua(lua, &value)?])),
                    Err(error) => fail(lua, format!("json.decode(): {error}")),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    globals.set("json", json)?;
    let toml = lua.create_table()?;
    toml.set(
        "encode",
        lifted(
            lua.create_function(
                |lua, value: LuaValue| match crate::toml::encode(lua, &value) {
                    Ok(text) => {
                        Ok(ok([LuaValue::String(lua.create_string(text)?)]))
                    }
                    Err(error) => fail(lua, format!("toml.encode(): {error}")),
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    toml.set(
        "decode",
        lifted(
            lua.create_function(|lua, text: LuaValue| {
                let LuaValue::String(text) = text else {
                    return fail(
                        lua,
                        "toml.decode(): the text must be a string",
                    );
                };
                match crate::toml::decode(lua, &text.as_bytes())? {
                    Ok(value) => Ok(ok([value])),
                    Err(error) => fail(lua, format!("toml.decode(): {error}")),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    globals.set("toml", toml)?;
    install_extra_pure_globals(lua, &globals, lifted)?;
    globals.set(
        "array",
        lifted(
            lua.create_function(|lua, value: LuaValue| match value {
                LuaValue::Nil => {
                    let table = lua.create_table()?;
                    table.set_metatable(Some(lua.array_metatable()))?;
                    Ok(ok([LuaValue::Table(table)]))
                }
                LuaValue::Table(table) => {
                    table.set_metatable(Some(lua.array_metatable()))?;
                    Ok(ok([LuaValue::Table(table)]))
                }
                _ => fail(lua, "array() takes a table"),
            })?,
            AT_CALLER,
        )?,
    )?;

    Ok(())
}

/// [`install_pure`] on a VM of its own, with the engine's error lifting.
pub fn install_pure_globals(lua: &Lua) -> mlua::Result<()> {
    let lift: Function = lua
        .load(prelude_bytecode())
        .set_name("=prelude")
        .set_mode(ChunkMode::Binary)
        .call(())?;
    let lifted = |f: Function, level: u32| -> mlua::Result<Function> {
        lift.call((f, level))
    };
    install_pure(lua, &lifted)
}

fn install_extra_pure_globals(
    lua: &Lua,
    globals: &Table,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
) -> mlua::Result<()> {
    let yaml = lua.create_table()?;
    yaml.set(
        "decode",
        lifted(
            lua.create_function(|lua, text: LuaValue| {
                let LuaValue::String(text) = text else {
                    return fail(
                        lua,
                        "yaml.decode(): the text must be a string",
                    );
                };
                match crate::pure::yaml_decode(lua, &text.as_bytes())? {
                    Ok(value) => Ok(ok([value])),
                    Err(error) => fail(lua, format!("yaml.decode(): {error}")),
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    globals.set("yaml", yaml)?;

    let regex = lua.create_table()?;
    regex.set(
        "is_match",
        lifted(
            lua.create_function(|lua, (pattern, text): (LuaValue, LuaValue)| {
                let (LuaValue::String(pattern), LuaValue::String(text)) =
                    (pattern, text)
                else {
                    return fail(
                        lua,
                        "regex.is_match(): pattern and text must be strings",
                    );
                };
                let (Ok(pattern), Ok(text)) = (pattern.to_str(), text.to_str())
                else {
                    return fail(
                        lua,
                        "regex.is_match(): pattern and text must be UTF-8",
                    );
                };
                match crate::pure::regex_is_match(&pattern, &text) {
                    Ok(matched) => Ok(ok([LuaValue::Boolean(matched)])),
                    Err(error) => {
                        fail(lua, format!("regex.is_match(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    regex.set(
        "find",
        lifted(
            lua.create_function(
                |lua, (pattern, text, start): (LuaValue, LuaValue, LuaValue)| {
                    let (LuaValue::String(pattern), LuaValue::String(text)) =
                        (pattern, text)
                    else {
                        return fail(
                            lua,
                            "regex.find(): pattern and text must be strings",
                        );
                    };
                    let (Ok(pattern), Ok(text)) =
                        (pattern.to_str(), text.to_str())
                    else {
                        return fail(
                            lua,
                            "regex.find(): pattern and text must be UTF-8",
                        );
                    };
                    let start = match start {
                        LuaValue::Nil => None,
                        LuaValue::Integer(n) if n >= 1 => Some(n as usize),
                        LuaValue::Number(n)
                            if n.is_finite() && n >= 1.0 && n.fract() == 0.0 =>
                        {
                            Some(n as usize)
                        }
                        _ => {
                            return fail(
                                lua,
                                "regex.find(): start must be a positive integer",
                            );
                        }
                    };
                    match crate::pure::regex_find(&pattern, &text, start) {
                        Ok(Some((matched, s, e))) => Ok(ok([
                            LuaValue::String(lua.create_string(matched)?),
                            LuaValue::Number(s as f64),
                            LuaValue::Number(e as f64),
                        ])),
                        Ok(None) => Ok(ok([LuaValue::Nil])),
                        Err(error) => {
                            fail(lua, format!("regex.find(): {error}"))
                        }
                    }
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    regex.set(
        "replace_all",
        lifted(
            lua.create_function(
                |lua,
                 (pattern, text, replacement): (
                    LuaValue,
                    LuaValue,
                    LuaValue,
                )| {
                    let (
                        LuaValue::String(pattern),
                        LuaValue::String(text),
                        LuaValue::String(replacement),
                    ) = (pattern, text, replacement)
                    else {
                        return fail(
                            lua,
                            "regex.replace_all(): pattern, text, and replacement must be strings",
                        );
                    };
                    let (Ok(pattern), Ok(text), Ok(replacement)) =
                        (pattern.to_str(), text.to_str(), replacement.to_str())
                    else {
                        return fail(
                            lua,
                            "regex.replace_all(): arguments must be UTF-8",
                        );
                    };
                    match crate::pure::regex_replace_all(
                        &pattern,
                        &text,
                        &replacement,
                    ) {
                        Ok((out, count)) => Ok(ok([
                            LuaValue::String(lua.create_string(out)?),
                            LuaValue::Number(count as f64),
                        ])),
                        Err(error) => {
                            fail(lua, format!("regex.replace_all(): {error}"))
                        }
                    }
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    globals.set("regex", regex)?;

    let b64 = lua.create_table()?;
    b64.set(
        "encode",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let LuaValue::String(bytes) = value else {
                    return fail(
                        lua,
                        "base64.encode(): input must be a string",
                    );
                };
                match crate::pure::base64_encode(&bytes.as_bytes()) {
                    Ok(encoded) => {
                        Ok(ok([LuaValue::String(lua.create_string(encoded)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("base64.encode(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    b64.set(
        "decode",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let LuaValue::String(text) = value else {
                    return fail(
                        lua,
                        "base64.decode(): input must be a string",
                    );
                };
                match crate::pure::base64_decode(&text.as_bytes()) {
                    Ok(bytes) => {
                        Ok(ok([LuaValue::String(lua.create_string(bytes)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("base64.decode(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    globals.set("base64", b64)?;

    let unicode = lua.create_table()?;
    unicode.set(
        "lowercase",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let LuaValue::String(text) = value else {
                    return fail(
                        lua,
                        "unicode.lowercase(): input must be a string",
                    );
                };
                let Ok(text) = text.to_str() else {
                    return fail(
                        lua,
                        "unicode.lowercase(): input must be UTF-8",
                    );
                };
                match crate::pure::unicode_lowercase(&text) {
                    Ok(out) => {
                        Ok(ok([LuaValue::String(lua.create_string(out)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("unicode.lowercase(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    unicode.set(
        "words",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let LuaValue::String(text) = value else {
                    return fail(
                        lua,
                        "unicode.words(): input must be a string",
                    );
                };
                let Ok(text) = text.to_str() else {
                    return fail(lua, "unicode.words(): input must be UTF-8");
                };
                match crate::pure::unicode_words(&text) {
                    Ok(words) => {
                        let table =
                            lua.create_table_with_capacity(words.len(), 0)?;
                        for (index, word) in words.into_iter().enumerate() {
                            table.raw_set(index + 1, word)?;
                        }
                        table.set_metatable(Some(lua.array_metatable()))?;
                        Ok(ok([LuaValue::Table(table)]))
                    }
                    Err(error) => {
                        fail(lua, format!("unicode.words(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    unicode.set(
        "is_alnum",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let code = match value {
                    LuaValue::Integer(n) if n >= 0 => u32::try_from(n).ok(),
                    LuaValue::Number(n)
                        if n.is_finite() && n >= 0.0 && n.fract() == 0.0 =>
                    {
                        u32::try_from(n as u64).ok()
                    }
                    _ => {
                        return fail(
                            lua,
                            "unicode.is_alnum(): code must be a non-negative integer",
                        );
                    }
                };
                Ok(ok([LuaValue::Boolean(
                    code.and_then(char::from_u32)
                        .is_some_and(char::is_alphanumeric),
                )]))
            })?,
            AT_CALLER,
        )?,
    )?;
    unicode.set(
        "is_space",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let code = match value {
                    LuaValue::Integer(n) if n >= 0 => u32::try_from(n).ok(),
                    LuaValue::Number(n)
                        if n.is_finite() && n >= 0.0 && n.fract() == 0.0 =>
                    {
                        u32::try_from(n as u64).ok()
                    }
                    _ => {
                        return fail(
                            lua,
                            "unicode.is_space(): code must be a non-negative integer",
                        );
                    }
                };
                Ok(ok([LuaValue::Boolean(
                    code.and_then(char::from_u32)
                        .is_some_and(char::is_whitespace),
                )]))
            })?,
            AT_CALLER,
        )?,
    )?;
    unicode.set(
        "debug_quote",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let LuaValue::String(text) = value else {
                    return fail(
                        lua,
                        "unicode.debug_quote(): input must be a string",
                    );
                };
                let Ok(text) = text.to_str() else {
                    return fail(
                        lua,
                        "unicode.debug_quote(): input must be UTF-8",
                    );
                };
                match crate::pure::unicode_debug_quote(&text) {
                    Ok(out) => {
                        Ok(ok([LuaValue::String(lua.create_string(out)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("unicode.debug_quote(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    globals.set("unicode", unicode)?;

    let rfc3339 = lua.create_table()?;
    rfc3339.set(
        "format",
        lifted(
            lua.create_function(|lua, value: LuaValue| {
                let Some(secs) = lua_i64(&value) else {
                    return fail(
                        lua,
                        "rfc3339.format(): unix seconds must be a finite number",
                    );
                };
                match crate::pure::rfc3339_format(secs) {
                    Ok(out) => {
                        Ok(ok([LuaValue::String(lua.create_string(out)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("rfc3339.format(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    rfc3339.set(
        "parse",
        lifted(
            lua.create_function(|_lua, value: LuaValue| {
                let LuaValue::String(text) = value else {
                    return Ok(ok([LuaValue::Nil]));
                };
                let Ok(text) = text.to_str() else {
                    return Ok(ok([LuaValue::Nil]));
                };
                Ok(ok([match crate::pure::rfc3339_parse(&text) {
                    Some(secs) => LuaValue::Number(secs as f64),
                    None => LuaValue::Nil,
                }]))
            })?,
            AT_CALLER,
        )?,
    )?;
    rfc3339.set(
        "format_local",
        lifted(
            lua.create_function(|lua, (unix, offset): (LuaValue, LuaValue)| {
                let (Some(secs), Some(offset)) =
                    (lua_i64(&unix), lua_i64(&offset).and_then(|v| i32::try_from(v).ok()))
                else {
                    return fail(
                        lua,
                        "rfc3339.format_local(): unix and offset must be numbers",
                    );
                };
                match crate::pure::rfc3339_format_local(secs, offset) {
                    Ok(out) => {
                        Ok(ok([LuaValue::String(lua.create_string(out)?)]))
                    }
                    Err(error) => {
                        fail(lua, format!("rfc3339.format_local(): {error}"))
                    }
                }
            })?,
            AT_CALLER,
        )?,
    )?;
    rfc3339.set(
        "parse_local",
        lifted(
            lua.create_function(
                |lua, (text, offset): (LuaValue, LuaValue)| {
                    let LuaValue::String(text) = text else {
                        return Ok(ok([LuaValue::Nil]));
                    };
                    let Ok(text) = text.to_str() else {
                        return Ok(ok([LuaValue::Nil]));
                    };
                    let Some(offset) =
                        lua_i64(&offset).and_then(|v| i32::try_from(v).ok())
                    else {
                        return fail(
                            lua,
                            "rfc3339.parse_local(): offset must be a number",
                        );
                    };
                    Ok(ok([
                        match crate::pure::rfc3339_parse_local(&text, offset) {
                            Some(secs) => LuaValue::Number(secs as f64),
                            None => LuaValue::Nil,
                        },
                    ]))
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    globals.set("rfc3339", rfc3339)?;

    Ok(())
}

fn lua_i64(value: &LuaValue) -> Option<i64> {
    match value {
        LuaValue::Integer(n) => Some(*n),
        LuaValue::Number(n) if n.is_finite() => Some(n.floor() as i64),
        _ => None,
    }
}

fn entry_table(lua: &Lua, tool: &ToolEntry) -> mlua::Result<Table> {
    let entry = lua.create_table()?;
    entry.set("name", tool.name.as_str())?;
    entry.set("description", tool.description.as_str())?;
    entry.set_readonly(true);
    Ok(entry)
}

fn namespace(state: &State, name: &str) -> Option<Value> {
    let found = state
        .namespaces
        .iter()
        .find(|ns| search::same_namespace(&ns.name, name));
    let space = match found {
        Some(ns) => ns.name.clone(),
        None => state
            .tools
            .iter()
            .filter_map(|t| t.namespace.as_ref())
            .find(|ns| search::same_namespace(ns, name))?
            .clone(),
    };
    let tools: Vec<&str> = state
        .tools
        .iter()
        .filter(|t| t.namespace.as_deref() == Some(space.as_str()))
        .map(|t| t.name.as_str())
        .collect();
    Some(json!({
        "name": space,
        "description": found.and_then(|ns| ns.description.clone()),
        "instructions": found.and_then(|ns| ns.instructions.clone()),
        "tools": tools,
    }))
}

fn search_options(
    lua: &Lua,
    options: &LuaValue,
) -> Result<(usize, Option<String>), String> {
    let options = match options {
        LuaValue::Nil => return Ok((search::DEFAULT_LIMIT, None)),
        other => from_lua(lua, other)?,
    };
    let Value::Object(map) = options else {
        return Err("options must be a table".into());
    };
    let limit = match map.get("limit") {
        None | Some(Value::Null) => search::DEFAULT_LIMIT,
        Some(value) => value
            .as_u64()
            .filter(|n| *n > 0)
            .ok_or("`limit` must be a positive integer")?
            as usize,
    };
    let namespace = match map.get("namespace") {
        None | Some(Value::Null) => None,
        Some(Value::String(name)) => Some(name.clone()),
        Some(_) => return Err("`namespace` must be a string".into()),
    };
    Ok((limit, namespace))
}

/// `tools.<name>`.
fn tool_function(
    lua: &Lua,
    state: &Arc<State>,
    i: usize,
) -> mlua::Result<Function> {
    let state = Arc::clone(state);
    lua.create_async_function(move |lua, args: LuaValue| {
        let state = Arc::clone(&state);
        async move {
            let tool = &state.tools[i];
            let args = match args {
                LuaValue::Nil => json!({}),
                other => match from_lua(&lua, &other) {
                    Ok(json) => json,
                    Err(error) => {
                        return fail(
                            &lua,
                            format!(
                                "tools.{}: the arguments: {error}",
                                tool.name
                            ),
                        );
                    }
                },
            };
            if let Some(message) = stopped(&state) {
                return fail(&lua, message);
            }
            let _turn = if tool.sequential {
                Some(state.sequential.lock().await)
            } else {
                None
            };
            let guard = state.begin(&tool.name, &args, false);
            let call = ToolCall {
                id: guard.id.clone(),
                name: tool.name.clone(),
                args,
            };
            match state.host.call_tool(call).await {
                Ok(reply) => {
                    let status = if reply.error.is_some() {
                        CallStatus::Error
                    } else {
                        CallStatus::Ok
                    };
                    if let Some(usage) =
                        reply.usage.as_ref().filter(|_| tool.name == "infer")
                    {
                        *state.usage.lock().expect("not poisoned") += usage;
                    }
                    let cost = (tool.name == "infer")
                        .then_some(reply.usage.as_ref())
                        .flatten()
                        .map(|usage| usage.cost.total);
                    guard.returned(
                        status,
                        reply.error.as_deref(),
                        cost,
                        tool.name == "infer"
                            && reply.usage_complete == Some(false),
                        reply.returned.clone(),
                    );
                    Ok(ok([to_lua(&lua, &reply.value)?]))
                }
                Err(error) => {
                    guard.end(CallStatus::Error, Some(&error), None, false);
                    fail(&lua, error)
                }
            }
        }
    })
}

/// Why no new call may start, if the script is ending.
fn stopped(state: &State) -> Option<&'static str> {
    match state.stop.load(Ordering::SeqCst) {
        RUNNING => None,
        TIMED_OUT => Some("Script timed out"),
        CANCELLED => Some("Script cancelled"),
        _ => Some("exit"),
    }
}

fn require_args(args: MultiValue) -> Result<(String, Option<String>), String> {
    if args.is_empty() || args.len() > 2 {
        return Err(
            "require() expects a module name and optional version".into()
        );
    }
    let mut args = args.into_iter();
    let Some(LuaValue::String(name)) = args.next() else {
        return Err("require(): the name must be a string".into());
    };
    let name = name
        .to_str()
        .map_err(|_| "require(): invalid UTF-8 name")?
        .to_string();
    modules::validate_name(&name)
        .map_err(|error| format!("require(): {error}"))?;
    let version = match args.next() {
        None | Some(LuaValue::Nil) => None,
        Some(LuaValue::String(version)) => {
            let version = version
                .to_str()
                .map_err(|_| "require(): invalid UTF-8 version")?
                .to_string();
            if !modules::valid_version(&version) {
                return Err(
                    "require(): version must be 64 lowercase hex characters"
                        .into(),
                );
            }
            Some(version)
        }
        Some(_) => return Err("require(): the version must be a string".into()),
    };
    Ok((name, version))
}

/// Resolve the declared graph before evaluating any source. This catches
/// cycles across simultaneous imports without waiting on another importer.
async fn visit_module(
    state: &State,
    name: &str,
    version: Option<&str>,
    path: &mut Vec<String>,
    definitions: &mut HashMap<String, Definition>,
    order: &mut Vec<String>,
) -> Result<String, String> {
    if let Some(message) = stopped(state) {
        return Err(message.into());
    }
    let definition = state.host.module(name, version).await?.ok_or_else(
        || match version {
            Some(version) => {
                format!("module {name}@{version} is not registered")
            }
            None => format!("module {name} is not registered"),
        },
    )?;
    definition.verify()?;
    if definition.name() != name
        || version.is_some_and(|v| v != definition.version())
    {
        return Err(format!("module {name} returned a mismatched version"));
    }
    let key = definition.version().to_owned();
    if path.contains(&key) {
        let mut chain = path.clone();
        chain.push(key);
        return Err(format!("module import cycle: {}", chain.join(" -> ")));
    }
    if definitions.contains_key(&key) {
        return Ok(key);
    }
    path.push(key.clone());
    for (child, pin) in definition.dependencies() {
        Box::pin(visit_module(
            state,
            child,
            Some(pin),
            path,
            definitions,
            order,
        ))
        .await?;
    }
    path.pop();
    order.push(key.clone());
    definitions.insert(key.clone(), definition);
    Ok(key)
}

async fn load_module(
    lua: &Lua,
    state: &Arc<State>,
    name: &str,
    version: Option<&str>,
) -> Result<LuaValue, String> {
    let mut aliases = state.module_load.lock().await;
    if version.is_none()
        && let Some(pin) = aliases.get(name)
    {
        return Ok(state.modules.lock().expect("not poisoned")[pin].clone());
    }
    let mut definitions = HashMap::new();
    let mut order = Vec::new();
    let key = visit_module(
        state,
        name,
        version,
        &mut Vec::new(),
        &mut definitions,
        &mut order,
    )
    .await?;
    let mut loaded_key: Option<LuaValue> = None;
    for version in order {
        if state
            .modules
            .lock()
            .expect("not poisoned")
            .contains_key(&version)
        {
            continue;
        }
        let definition = &definitions[&version];
        let value = evaluate_module(lua, state, definition).await?;
        if version == key {
            loaded_key = Some(value.clone());
        }
        state
            .modules
            .lock()
            .expect("not poisoned")
            .insert(version, value);
    }
    if version.is_none() {
        aliases.insert(name.to_owned(), key.clone());
    }
    Ok(loaded_key.unwrap_or_else(|| {
        state.modules.lock().expect("not poisoned")[&key].clone()
    }))
}

async fn evaluate_module(
    lua: &Lua,
    state: &Arc<State>,
    definition: &Definition,
) -> Result<LuaValue, String> {
    if let Some(message) = stopped(state) {
        return Err(message.into());
    }
    let environment = lua.create_table().map_err(|e| e.to_string())?;
    let meta = lua.create_table().map_err(|e| e.to_string())?;
    let globals = lua.globals();
    let inherit = lua
        .create_function(move |_, (_environment, key): (Table, LuaValue)| {
            if let LuaValue::String(name) = &key
                && matches!(name.to_str()?.as_ref(), "getfenv" | "setfenv")
            {
                return Ok(LuaValue::Boolean(false));
            }
            globals.get::<LuaValue>(key)
        })
        .map_err(|e| e.to_string())?;
    // A module can delete its own fields. Keep introspection blocked in
    // the fallback too, so nil/rawset cannot recover the caller's require.
    meta.set("__index", inherit).map_err(|e| e.to_string())?;
    meta.set("__metatable", "locked")
        .map_err(|e| e.to_string())?;
    environment
        .set_metatable(Some(meta))
        .map_err(|e| e.to_string())?;
    environment
        .set("_G", environment.clone())
        .map_err(|e| e.to_string())?;
    // Environment introspection could recover the caller's unrestricted
    // require and bypass this definition's dependency pins.
    environment
        .set("getfenv", false)
        .map_err(|e| e.to_string())?;
    environment
        .set("setfenv", false)
        .map_err(|e| e.to_string())?;
    let pins = definition.dependencies().clone();
    let cache = Arc::clone(state);
    let dependency_require = lua
        .create_function(move |lua, args: MultiValue| {
            let (name, version) = match require_args(args) {
                Ok(args) => args,
                Err(message) => return fail(lua, message),
            };
            let Some(pin) = pins.get(&name) else {
                return fail(
                    lua,
                    format!("module dependency {name} is not declared"),
                );
            };
            if version.as_deref().is_some_and(|version| version != pin) {
                return fail(
                    lua,
                    format!("module dependency {name} version mismatch"),
                );
            }
            match cache
                .modules
                .lock()
                .expect("not poisoned")
                .get(pin)
                .cloned()
            {
                Some(value) => Ok(ok([value])),
                None => fail(
                    lua,
                    format!("module dependency {name}@{pin} is unavailable"),
                ),
            }
        })
        .map_err(|e| e.to_string())?;
    // Keep the same string-error contract as top-level require.
    let lift: Function = lua
        .load(prelude_bytecode())
        .set_name("=prelude")
        .set_mode(ChunkMode::Binary)
        .call(())
        .map_err(|e| e.to_string())?;
    let dependency_require: Function = lift
        .call((dependency_require, AT_CALLER))
        .map_err(|e| e.to_string())?;
    environment
        .set("require", dependency_require)
        .map_err(|e| e.to_string())?;
    let chunk_name =
        format!("=module:{}@{}", definition.name(), definition.version());
    let function = match crate::bytecode::compile_module(
        definition.version(),
        definition.source(),
    ) {
        Some(bytecode) => lua
            .load(bytecode.as_ref())
            .set_name(chunk_name)
            .set_mode(ChunkMode::Binary)
            .set_environment(environment)
            .into_function(),
        None => lua
            .load(definition.source())
            .set_name(chunk_name)
            .set_mode(ChunkMode::Text)
            .set_environment(environment)
            .into_function(),
    }
    .map_err(|error| error_text(&error))?;
    let thread = lua.create_thread(function).map_err(|e| e.to_string())?;
    state.own(&thread);
    let result = thread
        .clone()
        .into_async::<MultiValue>(())
        .map_err(|error| error_text(&error))?
        .await;
    state.disown(&thread);
    let values = result.map_err(|error| error_text(&error))?;
    if values.len() != 1 {
        return Err(format!(
            "module {} must return exactly one value",
            definition.name()
        ));
    }
    let value = values.into_iter().next().expect("one value");
    if !matches!(value, LuaValue::Function(_) | LuaValue::Table(_)) {
        return Err(format!(
            "module {} must return a function or table",
            definition.name()
        ));
    }
    Ok(value)
}

/// `decide.<function>`.
fn decide_function(
    lua: &Lua,
    state: &Arc<State>,
    function: &'static str,
) -> mlua::Result<Function> {
    let state = Arc::clone(state);
    lua.create_async_function(move |lua, args: LuaValue| {
        let state = Arc::clone(&state);
        async move {
            let Some(client) = state.decide.clone() else {
                return fail(&lua, "The decider is not available in this run");
            };
            let args = match from_lua(&lua, &args) {
                Ok(json) => json,
                Err(error) => {
                    return fail(&lua, format!("decide.{function}: {error}"));
                }
            };
            let (request, shape) = match decide::request(function, &args) {
                Ok(parsed) => parsed,
                Err(error) => return fail(&lua, error),
            };
            if let Some(message) = stopped(&state) {
                return fail(&lua, message);
            }
            let Ok(_slot) = state.decide_slots.acquire().await else {
                return fail(&lua, "The decider is closed");
            };
            let guard = state.begin(&format!("decide.{function}"), &args, true);
            let answer = match client.ask(&request).await {
                Ok(response) => {
                    let usage = response.usage();
                    state.host.charge(&usage);
                    *state.usage.lock().expect("not poisoned") += &usage;
                    let cost = usage.cost.total;
                    decide::answer(&shape, &response)
                        .map(|value| (value, cost))
                        .map_err(|error| (error, Some(cost)))
                }
                Err(error) => Err((error, None)),
            };
            match answer {
                Ok((value, cost)) => {
                    guard.end(CallStatus::Ok, None, Some(cost), false);
                    // The answer, and what it cost in US dollars.
                    Ok(ok([to_lua(&lua, &value)?, LuaValue::Number(cost)]))
                }
                Err((error, cost)) => {
                    let text = error.to_string();
                    guard.end(CallStatus::Error, Some(&text), cost, false);
                    fail(&lua, text)
                }
            }
        }
    })
}

/// A value's type as Luau's `type()` names it.
fn type_name(value: &LuaValue) -> &'static str {
    match value {
        LuaValue::Integer(_) => "number",
        other => other.type_name(),
    }
}

/// Maximum functions accepted by a single `parallel(...)` call.
const MAX_PARALLEL: usize = 64;

/// Maximum concurrent threads polled at once inside `parallel(...)`, matching
/// `map(...)`'s upper concurrency bound.
const MAX_PARALLEL_CONCURRENCY: usize = 32;

/// Runs `items` as concurrent Luau threads bounded by `concurrency`, returning
/// each thread's result in original input order.
async fn run_threads<T>(
    lua: &Lua,
    state: &Arc<State>,
    items: Vec<(usize, Function, T)>,
    concurrency: usize,
) -> mlua::Result<Vec<mlua::Result<MultiValue>>>
where
    T: mlua::IntoLuaMulti,
{
    let count = items.len();
    let tasks =
        stream::iter(items.into_iter().map(|(index, function, args)| {
            let lua = lua.clone();
            let state = Arc::clone(state);
            async move {
                let thread = lua.create_thread(function)?;
                state.own(&thread);
                let result =
                    thread.clone().into_async::<MultiValue>(args)?.await;
                state.disown(&thread);
                Ok::<_, mlua::Error>((index, result))
            }
        }))
        .buffer_unordered(concurrency);
    futures_util::pin_mut!(tasks);
    let mut settled: Vec<Option<mlua::Result<MultiValue>>> =
        (0..count).map(|_| None).collect();
    while let Some(step) = tasks.next().await {
        let (index, result) = step?;
        settled[index] = Some(result);
    }
    Ok(settled.into_iter().flatten().collect())
}

/// Runs `functions` as threads with bounded concurrency and waits for all of
/// them, preserving argument order. `Ok(Err(message))` when an argument is
/// not a function or the count exceeds [`MAX_PARALLEL`].
async fn run_parallel(
    lua: &Lua,
    state: &Arc<State>,
    functions: MultiValue,
) -> mlua::Result<Result<Vec<mlua::Result<MultiValue>>, String>> {
    let count = functions.len();
    if count > MAX_PARALLEL {
        return Ok(Err(format!(
            "parallel: at most {MAX_PARALLEL} functions (got {count})"
        )));
    }
    let mut callbacks = Vec::with_capacity(count);
    for (i, value) in functions.into_iter().enumerate() {
        let LuaValue::Function(function) = value else {
            return Ok(Err(format!(
                "parallel: argument {} is a {}, not a function",
                i + 1,
                type_name(&value)
            )));
        };
        callbacks.push((i, function, ()));
    }
    Ok(Ok(run_threads(
        lua,
        state,
        callbacks,
        MAX_PARALLEL_CONCURRENCY,
    )
    .await?))
}

/// Maps a dense array (plain Luau list or marked `array(...)`) with at
/// most `concurrency` running callbacks. Each callback thread is created
/// only when its buffered future is polled.
async fn run_map(
    lua: &Lua,
    state: &Arc<State>,
    args: MultiValue,
) -> mlua::Result<Result<Table, String>> {
    let mut args = args.into_iter();
    let Some(LuaValue::Table(items)) = args.next() else {
        return Ok(Err("map: items must be an array".into()));
    };
    if let Some(meta) = items.metatable()
        && meta != lua.array_metatable()
    {
        return Ok(Err("map: items must be a plain or marked array".into()));
    }
    let Some(LuaValue::Function(callback)) = args.next() else {
        return Ok(Err("map: fn must be a function".into()));
    };
    let concurrency = match args.next().unwrap_or(LuaValue::Nil) {
        LuaValue::Nil => 4,
        LuaValue::Integer(n) if (1..=32).contains(&n) => n as usize,
        LuaValue::Number(n)
            if n.fract() == 0.0 && (1.0..=32.0).contains(&n) =>
        {
            n as usize
        }
        _ => {
            return Ok(Err(
                "map: concurrency must be an integer from 1 to 32".into()
            ));
        }
    };
    if args.next().is_some() {
        return Ok(Err(
            "map: expected items, fn, and optional concurrency".into()
        ));
    }

    let mut count = 0;
    for pair in items.clone().pairs::<LuaValue, LuaValue>() {
        let (key, _) = pair?;
        count += 1;
        if count > 10_000 {
            return Ok(Err("map: items cannot exceed 10000 elements".into()));
        }
        let index = match key {
            LuaValue::Integer(n) => n,
            LuaValue::Number(n) if n.fract() == 0.0 => n as i64,
            _ => return Ok(Err("map: items must be a dense array".into())),
        };
        if !(1..=10_000).contains(&index) {
            return Ok(Err("map: items must be a dense array".into()));
        }
    }
    // `count` keys all within 1..=count proves there are no holes or
    // mixed keys; Lua tables cannot hold duplicate keys.
    let mut values = Vec::with_capacity(count);
    for index in 1..=count {
        let item = items.raw_get::<LuaValue>(index)?;
        if item.is_nil() {
            return Ok(Err("map: items must be a dense array".into()));
        }
        values.push(item);
    }

    let items: Vec<_> = values
        .into_iter()
        .enumerate()
        .map(|(index, item)| (index, callback.clone(), (item, index + 1)))
        .collect();
    let settled = run_threads(lua, state, items, concurrency).await?;
    let list = lua.create_table_with_capacity(count, 0)?;
    for result in settled {
        let entry = lua.create_table()?;
        match result {
            Ok(mut returned) => {
                entry.set("ok", true)?;
                let value = match returned.pop_front() {
                    None | Some(LuaValue::Nil) => lua.null(),
                    Some(value) => value,
                };
                entry.set("value", value)?;
            }
            Err(error) => {
                entry.set("ok", false)?;
                entry.set("error", error_text(&error))?;
            }
        }
        list.push(entry)?;
    }
    list.set_metatable(Some(lua.array_metatable()))?;
    Ok(Ok(list))
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[test]
    fn a_message_without_a_position_takes_the_traceback_line() {
        let traceback = "stack traceback:\n\t[C]: in function 'error'\n\tprelude:9: in function <prelude:4>\n\tcodemode:3: in function <codemode:1>";
        assert_eq!(with_line("boom".into(), traceback), "codemode:3: boom");
        assert_eq!(
            with_line("codemode:1: boom".into(), traceback),
            "codemode:1: boom"
        );
        assert_eq!(with_line("boom".into(), ""), "boom");
    }

    struct HangingHost {
        started: Arc<tokio::sync::Notify>,
        token: Arc<()>,
    }

    #[async_trait::async_trait]
    impl Host for HangingHost {
        fn tools(&self) -> Vec<crate::ToolEntry> {
            vec![crate::ToolEntry {
                name: "hang".into(),
                description: "never returns".into(),
                input_schema: serde_json::json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                sequential: false,
            }]
        }

        async fn call_tool(
            &self,
            _call: crate::ToolCall,
        ) -> Result<crate::ToolReply, String> {
            let _held = Arc::clone(&self.token);
            self.started.notify_one();
            std::future::pending::<()>().await;
            unreachable!()
        }
    }

    #[tokio::test]
    async fn dropping_run_future_breaks_vm_thread_cycle() {
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        let started = Arc::new(tokio::sync::Notify::new());
        let host = Arc::new(HangingHost {
            started: Arc::clone(&started),
            token,
        });
        let request = Request {
            call_id: "c1".into(),
            source: crate::options::parse("tools.hang({})").unwrap(),
            store: Snapshot::default(),
            cancel: CancellationToken::new(),
            inputs: Vec::new(),
        };
        {
            let fut = run(host, request);
            tokio::pin!(fut);
            tokio::select! {
                _ = &mut fut => panic!("hanging tool must not finish"),
                () = started.notified() => {}
            }
        }
        // Dropping the run future while suspended inside `tools.hang` must
        // execute `CloseGuard`, resetting the coroutine and freeing the
        // suspended host-call future (which holds the only strong `token`).
        assert!(
            weak.upgrade().is_none(),
            "suspended host future / Luau VM leaked after run future dropped"
        );
    }

    struct EmptyHost;

    #[async_trait::async_trait]
    impl Host for EmptyHost {
        fn tools(&self) -> Vec<crate::ToolEntry> {
            Vec::new()
        }

        async fn call_tool(
            &self,
            _call: crate::ToolCall,
        ) -> Result<crate::ToolReply, String> {
            Err("no tools".into())
        }
    }

    #[tokio::test]
    async fn parallel_enforces_argument_limit_and_preserves_order() {
        let host: Arc<dyn Host> = Arc::new(EmptyHost);
        let too_many = format!(
            "local fns = {{}}\n\
             for i = 1, {} do fns[i] = function() return i end end\n\
             return parallel(table.unpack(fns))",
            MAX_PARALLEL + 1
        );
        let outcome = run(
            host.clone(),
            Request {
                call_id: "p1".into(),
                source: crate::options::parse(&too_many).unwrap(),
                store: Snapshot::default(),
                cancel: CancellationToken::new(),
                inputs: Vec::new(),
            },
        )
        .await;
        assert!(
            matches!(
                outcome.failure,
                Some(Failure::Error(ref msg)) if msg.contains("at most 64")
            ),
            "expected parallel limit error, got {:?}",
            outcome.failure
        );

        // Within limit (above concurrency=32) completes and preserves order.
        let ordered = "local fns = {}\n\
            for i = 1, 40 do fns[i] = function() return i * 10 end end\n\
            local r = { parallel(table.unpack(fns)) }\n\
            for i = 1, 40 do\n\
                assert(r[i] == i * 10, 'order mismatch at ' .. i)\n\
            end\n\
            return #r";
        let outcome = run(
            host,
            Request {
                call_id: "p2".into(),
                source: crate::options::parse(ordered).unwrap(),
                store: Snapshot::default(),
                cancel: CancellationToken::new(),
                inputs: Vec::new(),
            },
        )
        .await;
        assert_eq!(outcome.failure, None);
    }
}
