//! Runs one script: a fresh Luau VM, its globals, and a synchronous
//! coroutine-yield scheduler driven by tokio for host I/O.
//!
//! - **The VM**: every safe library, the globals, then `sandbox(true)`,
//!   with a 256 MiB memory limit.
//! - **The interrupt** fails the script once the deadline passes, the
//!   run is cancelled, or `exit()` ran. CPU-bound steps run on
//!   `tokio::task::spawn_blocking`, so tight loops neither starve tokio
//!   workers nor outlive cancellation.
//! - **Globals that reach out** are synchronous Rust functions that return
//!   `(true, ...)`, `(false, message)`, or `(tag, PendingOp)` when host I/O
//!   or child threads are needed. A small Luau prelude yields on `tag` and
//!   turns `(false, message)` into a Lua error with a string message, so
//!   `pcall` gets the message and not a userdata.
//! - **Host I/O** runs as pure-Rust tokio futures outside the VM (never
//!   capturing `&Lua`), so dropping `in_flight` on exit/cancel/timeout
//!   cancels all pending host calls cleanly with no reference cycles.

use std::{
    collections::{HashMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        Mutex,
        OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{FutureExt, StreamExt, stream::FuturesUnordered};
use heiko_ai::message::Usage;
use heiko_decide::Decider;
use mlua::{
    AnyUserData,
    Function,
    Lua,
    LuaSerdeExt,
    MultiValue,
    RegistryKey,
    Table,
    Thread,
    UserData,
    Value as LuaValue,
    VmState,
    chunk::ChunkMode,
    thread::ThreadStatus,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::{
    decide,
    host::{Host, Namespace, ToolCall, ToolEntry},
    image,
    live::DecideUpdate,
    module::{self, Definition},
    options::Source,
    result::{
        CallRow,
        CallStatus,
        Failure,
        FinalArtifact,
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
    vm::{
        Budget,
        BudgetGuard,
        MonotonicClock,
        TripReason,
        VmConfig,
        load_chunk,
    },
};

/// The VM's memory limit.
pub const MEMORY_LIMIT: usize = crate::vm::DEFAULT_MEMORY_LIMIT;

/// The most output text a script may make, in bytes. The VM's memory
/// limit does not cover output, which lives outside it.
pub const MAX_OUTPUT_BYTES: usize = 64 * 1024 * 1024;

/// The chunk name errors carry: `codemode:3: ...`.
const CHUNK: &str = "codemode";

const RUNNING: u8 = 0;
const TIMED_OUT: u8 = 1;
const CANCELLED: u8 = 2;
const EXITED: u8 = 3;

/// Unforgeable userdata sentinel used by the Luau prelude to mark host-op yields.
struct YieldTag;
impl UserData for YieldTag {}

/// Carries one pending host or scheduler operation across a Luau `coroutine.yield`.
struct PendingOp(Mutex<Option<Op>>);
impl UserData for PendingOp {}

impl PendingOp {
    fn new(op: Op) -> Self {
        Self(Mutex::new(Some(op)))
    }

    fn take(&self) -> Option<Op> {
        self.0.lock().expect("not poisoned").take()
    }
}

#[derive(Clone, Copy)]
enum ParallelMode {
    Parallel,
    ParallelSettled,
    Map,
}

struct ThreadItem {
    index: usize,
    function: RegistryKey,
    arg: Option<(RegistryKey, usize)>,
}

enum Op {
    Tool {
        index: usize,
        args: Value,
    },
    Decide {
        function: &'static str,
        args: Value,
    },
    StoreSpill {
        key: String,
        bytes: Vec<u8>,
    },
    LoadArtifact {
        meta_json: Value,
    },
    ArtifactWrite {
        bytes: Vec<u8>,
        source: String,
    },
    ArtifactReadRange {
        handle: String,
        offset: u64,
        limit: u32,
        encoding: String,
    },
    ArtifactSearch {
        query: String,
        handles: Option<Vec<String>>,
        limit: usize,
    },
    FinalArtifact {
        handle: String,
    },
    FetchWorkspaceModule {
        name: String,
    },
    FetchModules {
        name: String,
        version: Option<String>,
    },
    RunThreads {
        items: Vec<ThreadItem>,
        concurrency: usize,
        mode: ParallelMode,
    },
}

type ResolvedModules = (String, Vec<String>, HashMap<String, Definition>);
type OpFuture = Pin<Box<dyn Future<Output = (u64, OpResult)> + Send>>;

enum OpResult {
    Values(Result<Vec<Value>, String>),
    WorkspaceModule {
        name: String,
        result: Result<String, String>,
    },
    RegisteredModules {
        name: String,
        version: Option<String>,
        result: Result<ResolvedModules, String>,
    },
}

fn yield_op(lua: &Lua, tag: &AnyUserData, op: Op) -> mlua::Result<MultiValue> {
    let mut out = MultiValue::new();
    out.push_back(LuaValue::UserData(tag.clone()));
    out.push_back(LuaValue::UserData(lua.create_userdata(PendingOp::new(op))?));
    Ok(out)
}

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
local pack, unpack, error, yield = table.pack, table.unpack, error, coroutine.yield
return function(tag)
    return function(f, level)
        return function(...)
            local r = pack(f(...))
            if r[1] == tag then
                r = pack(yield(tag, r[2]))
            end
            if r[1] then
                return unpack(r, 2, r.n)
            end
            error(r[2], level)
        end
    end
end
"#;

fn prelude_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Arc<[u8]>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            crate::bytecode::compile(PRELUDE).expect("static PRELUDE compiles")
        })
        .as_ref()
}

fn http_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Arc<[u8]>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            crate::bytecode::compile(HTTP)
                .expect("static HTTP prelude compiles")
        })
        .as_ref()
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
    let timeout = request.source.options.timeout_ms.map(Duration::from_millis);
    let deadline = timeout.map(|d| started + d);
    let state = Arc::new(State::new(
        host,
        request.call_id,
        request.store,
        request.cancel,
        timeout,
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

/// Derives a deterministic 64-bit PRNG seed from `call_id` (FNV-1a).
fn rng_seed_for_call(call_id: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in call_id.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

const ROOT_TID: u64 = 0;

enum ReadyArgs {
    Empty,
    Single(RegistryKey, usize),
    Multi(MultiValue),
}

enum ThreadKind {
    Root,
    ParallelChild {
        group_id: u64,
        index: usize,
    },
    WorkspaceModule {
        name: String,
        parent_tid: u64,
    },
    RegisteredModule {
        parent_tid: u64,
        key: String,
        name: String,
        version: Option<String>,
        current_version: String,
        remaining: VecDeque<String>,
        definitions: HashMap<String, Definition>,
    },
}

struct ThreadEntry {
    thread: Thread,
    kind: ThreadKind,
}

struct ParallelGroup {
    parent_tid: u64,
    mode: ParallelMode,
    queued: VecDeque<ThreadItem>,
    results: Vec<Option<Result<Vec<RegistryKey>, String>>>,
    remaining: usize,
}

enum Turn {
    Finished(Result<Vec<Item>, Failure>),
    Pending(Vec<(u64, Op)>),
}

struct Scheduler {
    lua: Lua,
    state: Arc<State>,
    tag: AnyUserData,
    next_tid: u64,
    next_group: u64,
    threads: HashMap<u64, ThreadEntry>,
    groups: HashMap<u64, ParallelGroup>,
    ready: VecDeque<(u64, ReadyArgs)>,
    aliases: HashMap<String, String>,
}

impl Scheduler {
    fn new(
        lua: Lua,
        state: Arc<State>,
        tag: AnyUserData,
        root_thread: Thread,
    ) -> Self {
        let mut threads = HashMap::new();
        threads.insert(
            ROOT_TID,
            ThreadEntry {
                thread: root_thread,
                kind: ThreadKind::Root,
            },
        );
        let mut ready = VecDeque::new();
        ready.push_back((ROOT_TID, ReadyArgs::Empty));
        Self {
            lua,
            state,
            tag,
            next_tid: 1,
            next_group: 1,
            threads,
            groups: HashMap::new(),
            ready,
            aliases: HashMap::new(),
        }
    }

    fn alloc_tid(&mut self) -> u64 {
        let id = self.next_tid;
        self.next_tid += 1;
        id
    }

    fn resume_args(&self, args: ReadyArgs) -> mlua::Result<MultiValue> {
        match args {
            ReadyArgs::Empty => Ok(MultiValue::new()),
            ReadyArgs::Single(item_key, one_based_index) => {
                let item: LuaValue = self.lua.registry_value(&item_key)?;
                let _ = self.lua.remove_registry_value(item_key);
                let mut mv = MultiValue::new();
                mv.push_back(item);
                mv.push_back(LuaValue::Integer(one_based_index as i64));
                Ok(mv)
            }
            ReadyArgs::Multi(mv) => Ok(mv),
        }
    }

    fn push_fail(&mut self, tid: u64, message: impl AsRef<str>) {
        if let Ok(mv) = fail(&self.lua, message) {
            self.ready.push_back((tid, ReadyArgs::Multi(mv)));
        }
    }

    fn push_ok(
        &mut self,
        tid: u64,
        values: impl IntoIterator<Item = LuaValue>,
    ) {
        self.ready.push_back((tid, ReadyArgs::Multi(ok(values))));
    }

    fn spawn_parallel_item(&mut self, group_id: u64, item: ThreadItem) {
        let fn_res: mlua::Result<Function> =
            self.lua.registry_value(&item.function);
        let _ = self.lua.remove_registry_value(item.function);
        let thread = match fn_res.and_then(|f| self.lua.create_thread(f)) {
            Ok(thread) => thread,
            Err(error) => {
                if let Some((arg_key, _)) = item.arg {
                    let _ = self.lua.remove_registry_value(arg_key);
                }
                self.finish_parallel_child(
                    group_id,
                    item.index,
                    Err(error_text(&error)),
                );
                return;
            }
        };
        let tid = self.alloc_tid();
        self.threads.insert(
            tid,
            ThreadEntry {
                thread,
                kind: ThreadKind::ParallelChild {
                    group_id,
                    index: item.index,
                },
            },
        );
        let args = match item.arg {
            Some((key, idx)) => ReadyArgs::Single(key, idx),
            None => ReadyArgs::Empty,
        };
        self.ready.push_back((tid, args));
    }

    fn start_parallel_group(
        &mut self,
        parent_tid: u64,
        items: Vec<ThreadItem>,
        concurrency: usize,
        mode: ParallelMode,
    ) {
        let count = items.len();
        if count == 0 {
            match mode {
                ParallelMode::Parallel => self.push_ok(parent_tid, []),
                ParallelMode::ParallelSettled | ParallelMode::Map => {
                    match self.lua.create_table() {
                        Ok(list) => {
                            let _ = list.set_metatable(Some(
                                self.lua.array_metatable(),
                            ));
                            self.push_ok(parent_tid, [LuaValue::Table(list)]);
                        }
                        Err(e) => self.push_fail(parent_tid, error_text(&e)),
                    }
                }
            }
            return;
        }
        let group_id = self.next_group;
        self.next_group += 1;
        let mut queued: VecDeque<ThreadItem> = items.into();
        let initial = concurrency.max(1).min(count);
        let mut to_spawn = Vec::with_capacity(initial);
        for _ in 0..initial {
            if let Some(item) = queued.pop_front() {
                to_spawn.push(item);
            }
        }
        self.groups.insert(
            group_id,
            ParallelGroup {
                parent_tid,
                mode,
                queued,
                results: (0..count).map(|_| None).collect(),
                remaining: count,
            },
        );
        for item in to_spawn {
            self.spawn_parallel_item(group_id, item);
        }
    }

    fn finish_parallel_child(
        &mut self,
        group_id: u64,
        index: usize,
        result: Result<MultiValue, String>,
    ) {
        let stored = match result {
            Ok(values) => {
                let mut keys = Vec::with_capacity(values.len());
                for val in values {
                    match self.lua.create_registry_value(val) {
                        Ok(key) => keys.push(key),
                        Err(e) => {
                            for k in keys {
                                let _ = self.lua.remove_registry_value(k);
                            }
                            return self.finish_parallel_child(
                                group_id,
                                index,
                                Err(error_text(&e)),
                            );
                        }
                    }
                }
                Ok(keys)
            }
            Err(err) => Err(err),
        };
        let next_item = {
            let Some(group) = self.groups.get_mut(&group_id) else {
                if let Ok(keys) = stored {
                    for k in keys {
                        let _ = self.lua.remove_registry_value(k);
                    }
                }
                return;
            };
            group.results[index] = Some(stored);
            group.remaining -= 1;
            group.queued.pop_front()
        };
        if let Some(item) = next_item {
            self.spawn_parallel_item(group_id, item);
            return;
        }
        let done = self
            .groups
            .get(&group_id)
            .is_some_and(|group| group.remaining == 0);
        if !done {
            return;
        }
        let Some(group) = self.groups.remove(&group_id) else {
            return;
        };
        let mut unpacked: Vec<Result<MultiValue, String>> =
            Vec::with_capacity(group.results.len());
        for slot in group.results.into_iter().flatten() {
            match slot {
                Ok(keys) => {
                    let mut mv = MultiValue::new();
                    for k in keys {
                        if let Ok(v) = self.lua.registry_value::<LuaValue>(&k) {
                            mv.push_back(v);
                        }
                        let _ = self.lua.remove_registry_value(k);
                    }
                    unpacked.push(Ok(mv));
                }
                Err(err) => unpacked.push(Err(err)),
            }
        }
        match group.mode {
            ParallelMode::Parallel => {
                let mut values = Vec::with_capacity(unpacked.len());
                for res in unpacked {
                    match res {
                        Ok(mut mv) => {
                            values.push(mv.pop_front().unwrap_or(LuaValue::Nil))
                        }
                        Err(err) => {
                            self.push_fail(group.parent_tid, err);
                            return;
                        }
                    }
                }
                self.push_ok(group.parent_tid, values);
            }
            ParallelMode::ParallelSettled => {
                match settled_table(&self.lua, unpacked, false) {
                    Ok(list) => {
                        self.push_ok(group.parent_tid, [LuaValue::Table(list)])
                    }
                    Err(e) => self.push_fail(group.parent_tid, error_text(&e)),
                }
            }
            ParallelMode::Map => match settled_table(&self.lua, unpacked, true)
            {
                Ok(list) => {
                    self.push_ok(group.parent_tid, [LuaValue::Table(list)])
                }
                Err(e) => self.push_fail(group.parent_tid, error_text(&e)),
            },
        }
    }

    fn start_next_registered_module(
        &mut self,
        parent_tid: u64,
        key: String,
        name: String,
        version: Option<String>,
        mut remaining: VecDeque<String>,
        definitions: HashMap<String, Definition>,
    ) {
        while let Some(ver) = remaining.pop_front() {
            if self
                .state
                .modules
                .lock()
                .expect("not poisoned")
                .contains_key(&ver)
            {
                continue;
            }
            let Some(definition) = definitions.get(&ver) else {
                self.push_fail(
                    parent_tid,
                    format!("missing definition for {ver}"),
                );
                return;
            };
            match build_registered_module_thread(
                &self.lua,
                &self.state,
                &self.tag,
                definition,
            ) {
                Ok(thread) => {
                    let tid = self.alloc_tid();
                    self.threads.insert(
                        tid,
                        ThreadEntry {
                            thread,
                            kind: ThreadKind::RegisteredModule {
                                parent_tid,
                                key,
                                name,
                                version,
                                current_version: ver,
                                remaining,
                                definitions,
                            },
                        },
                    );
                    self.ready.push_back((tid, ReadyArgs::Empty));
                    return;
                }
                Err(err) => {
                    self.push_fail(parent_tid, err);
                    return;
                }
            }
        }
        if version.is_none() {
            self.aliases.insert(name, key.clone());
        }
        let cached = self
            .state
            .modules
            .lock()
            .expect("not poisoned")
            .get(&key)
            .cloned();
        match cached {
            Some(val) => self.push_ok(parent_tid, [val]),
            None => self
                .push_fail(parent_tid, format!("module {key} failed to cache")),
        }
    }

    fn deliver_op_result(&mut self, tid: u64, result: OpResult) {
        match result {
            OpResult::Values(Ok(values)) => {
                let mut lua_vals = Vec::with_capacity(values.len());
                for val in values {
                    match to_lua(&self.lua, &val) {
                        Ok(v) => lua_vals.push(v),
                        Err(e) => {
                            self.push_fail(tid, error_text(&e));
                            return;
                        }
                    }
                }
                self.push_ok(tid, lua_vals);
            }
            OpResult::Values(Err(error)) => self.push_fail(tid, error),
            OpResult::WorkspaceModule { name, result } => {
                let source = match result {
                    Ok(source) => source,
                    Err(error) => {
                        pop_workspace_loading(&self.state, &name);
                        self.push_fail(tid, error);
                        return;
                    }
                };
                if let Some(message) = stopped(&self.state) {
                    pop_workspace_loading(&self.state, &name);
                    self.push_fail(tid, message);
                    return;
                }
                match build_workspace_module_thread(&self.lua, &name, &source) {
                    Ok(thread) => {
                        let child_tid = self.alloc_tid();
                        self.threads.insert(
                            child_tid,
                            ThreadEntry {
                                thread,
                                kind: ThreadKind::WorkspaceModule {
                                    name,
                                    parent_tid: tid,
                                },
                            },
                        );
                        self.ready.push_back((child_tid, ReadyArgs::Empty));
                    }
                    Err(error) => {
                        pop_workspace_loading(&self.state, &name);
                        self.push_fail(tid, error);
                    }
                }
            }
            OpResult::RegisteredModules {
                name,
                version,
                result,
            } => match result {
                Ok((key, order, definitions)) => {
                    self.start_next_registered_module(
                        tid,
                        key,
                        name,
                        version,
                        order.into(),
                        definitions,
                    );
                }
                Err(error) => self.push_fail(tid, error),
            },
        }
    }

    fn drain_ready(&mut self) -> Turn {
        let mut pending_ops = Vec::new();
        while let Some((tid, args)) = self.ready.pop_front() {
            if self.state.stop.load(Ordering::SeqCst) != RUNNING {
                break;
            }
            let Some(thread) =
                self.threads.get(&tid).map(|entry| entry.thread.clone())
            else {
                continue;
            };
            let resume_args = match self.resume_args(args) {
                Ok(mv) => mv,
                Err(error) => {
                    if let Some(done) = self.finish_thread(tid, Err(error)) {
                        return Turn::Finished(done);
                    }
                    continue;
                }
            };
            let result = thread.resume::<MultiValue>(resume_args);
            if thread.status() == ThreadStatus::Resumable
                && let Ok(mut values) = result
            {
                let first = values.pop_front();
                let second = values.pop_front();
                if let (
                    Some(LuaValue::UserData(tag)),
                    Some(LuaValue::UserData(op_ud)),
                ) = (first, second)
                    && tag == self.tag
                    && let Ok(pending) = op_ud.borrow::<PendingOp>()
                    && let Some(op) = pending.take()
                {
                    match op {
                        Op::RunThreads {
                            items,
                            concurrency,
                            mode,
                        } => {
                            self.start_parallel_group(
                                tid,
                                items,
                                concurrency,
                                mode,
                            );
                        }
                        Op::FetchModules { name, version }
                            if version.is_none()
                                && self.aliases.contains_key(&name) =>
                        {
                            let pin = self.aliases[&name].clone();
                            let cached = self
                                .state
                                .modules
                                .lock()
                                .expect("not poisoned")
                                .get(&pin)
                                .cloned();
                            if let Some(val) = cached {
                                self.push_ok(tid, [val]);
                            } else {
                                pending_ops.push((
                                    tid,
                                    Op::FetchModules { name, version },
                                ));
                            }
                        }
                        other => pending_ops.push((tid, other)),
                    }
                    continue;
                }
                let err = mlua::Error::runtime(
                    "cannot yield across top-level script boundary",
                );
                if let Some(done) = self.finish_thread(tid, Err(err)) {
                    return Turn::Finished(done);
                }
                continue;
            }
            if let Some(done) = self.finish_thread(tid, result) {
                return Turn::Finished(done);
            }
        }
        Turn::Pending(pending_ops)
    }

    fn finish_thread(
        &mut self,
        tid: u64,
        result: mlua::Result<MultiValue>,
    ) -> Option<Result<Vec<Item>, Failure>> {
        let entry = self.threads.remove(&tid)?;
        match entry.kind {
            ThreadKind::Root => {
                let outcome = match result {
                    Ok(values) => returned(&self.lua, values),
                    Err(error) => Err(Failure::Error(error_text(&error))),
                };
                Some(outcome)
            }
            ThreadKind::ParallelChild { group_id, index } => {
                let mapped = result.map_err(|error| error_text(&error));
                self.finish_parallel_child(group_id, index, mapped);
                None
            }
            ThreadKind::WorkspaceModule { name, parent_tid } => {
                pop_workspace_loading(&self.state, &name);
                match result {
                    Ok(values) => {
                        if values.len() != 1 {
                            self.push_fail(
                                parent_tid,
                                format!(
                                    "module `{name}` must return exactly one value"
                                ),
                            );
                        } else {
                            let value =
                                values.into_iter().next().expect("one value");
                            if matches!(value, LuaValue::Nil) {
                                self.push_fail(
                                    parent_tid,
                                    format!(
                                        "module `{name}` must return a non-nil value"
                                    ),
                                );
                            } else {
                                self.state
                                    .modules
                                    .lock()
                                    .expect("not poisoned")
                                    .insert(name, value.clone());
                                self.push_ok(parent_tid, [value]);
                            }
                        }
                    }
                    Err(error) => {
                        self.push_fail(parent_tid, error_text(&error));
                    }
                }
                None
            }
            ThreadKind::RegisteredModule {
                parent_tid,
                key,
                name,
                version,
                current_version,
                remaining,
                definitions,
            } => {
                let def_name = definitions
                    .get(&current_version)
                    .map(|d| d.name().to_owned())
                    .unwrap_or_else(|| name.clone());
                match result {
                    Ok(values) => {
                        if values.len() != 1 {
                            self.push_fail(
                                parent_tid,
                                format!(
                                    "module {def_name} must return exactly one value"
                                ),
                            );
                            return None;
                        }
                        let value =
                            values.into_iter().next().expect("one value");
                        if !matches!(
                            value,
                            LuaValue::Function(_) | LuaValue::Table(_)
                        ) {
                            self.push_fail(
                                parent_tid,
                                format!(
                                    "module {def_name} must return a function or table"
                                ),
                            );
                            return None;
                        }
                        self.state
                            .modules
                            .lock()
                            .expect("not poisoned")
                            .insert(current_version, value);
                        self.start_next_registered_module(
                            parent_tid,
                            key,
                            name,
                            version,
                            remaining,
                            definitions,
                        );
                    }
                    Err(error) => {
                        self.push_fail(parent_tid, error_text(&error));
                    }
                }
                None
            }
        }
    }
}

async fn execute_op(state: Arc<State>, op: Op) -> OpResult {
    match op {
        Op::Tool { index, args } => {
            let tool = &state.tools[index];
            if let Some(message) = stopped(&state) {
                return OpResult::Values(Err(message.to_owned()));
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
                    OpResult::Values(Ok(vec![reply.value]))
                }
                Err(error) => {
                    guard.end(CallStatus::Error, Some(&error), None, false);
                    OpResult::Values(Err(error))
                }
            }
        }
        Op::Decide { function, args } => {
            let Some(client) = state.decide.clone() else {
                return OpResult::Values(Err(
                    "The decider is not available in this run".to_owned(),
                ));
            };
            let (request, shape) = match decide::request(function, &args) {
                Ok(parsed) => parsed,
                Err(error) => return OpResult::Values(Err(error)),
            };
            if let Some(message) = stopped(&state) {
                return OpResult::Values(Err(message.to_owned()));
            }
            let Ok(_slot) = state.decide_slots.acquire().await else {
                return OpResult::Values(Err(
                    "The decider is closed".to_owned()
                ));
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
                    OpResult::Values(Ok(vec![value, json!(cost)]))
                }
                Err((error, cost)) => {
                    let text = error.to_string();
                    guard.end(CallStatus::Error, Some(&text), cost, false);
                    OpResult::Values(Err(text))
                }
            }
        }
        Op::StoreSpill { key, bytes } => {
            let handle = match state
                .host
                .write_artifact(bytes, &format!("store:{key}"))
                .await
            {
                Ok(handle) => handle,
                Err(error) => {
                    return OpResult::Values(Err(format!("store(): {error}")));
                }
            };
            let meta = crate::store::ArtifactMeta {
                id: handle.id,
                digest: handle.digest,
                size_bytes: handle.size_bytes,
            };
            let ref_val = crate::store::make_artifact_ref(&meta);
            state
                .store
                .lock()
                .expect("not poisoned")
                .store_artifact_ref(&key, ref_val);
            OpResult::Values(Ok(Vec::new()))
        }
        Op::LoadArtifact { meta_json } => {
            let bytes = match state.host.read_artifact_bytes(&meta_json).await {
                Ok(bytes) => bytes,
                Err(error) => {
                    return OpResult::Values(Err(format!("load(): {error}")));
                }
            };
            match serde_json::from_slice(&bytes) {
                Ok(parsed) => OpResult::Values(Ok(vec![parsed])),
                Err(error) => OpResult::Values(Err(format!(
                    "load(): stored artifact is not valid JSON: {error}"
                ))),
            }
        }
        Op::ArtifactWrite { bytes, source } => {
            match state.host.write_artifact(bytes, &source).await {
                Ok(handle) => OpResult::Values(Ok(vec![json!({
                    "handle": handle.handle,
                    "id": handle.id,
                    "digest": handle.digest,
                    "size_bytes": handle.size_bytes,
                    "lines": handle.lines,
                })])),
                Err(error) => {
                    OpResult::Values(Err(format!("artifacts.write(): {error}")))
                }
            }
        }
        Op::ArtifactReadRange {
            handle,
            offset,
            limit,
            encoding,
        } => match state
            .host
            .read_artifact_range(&handle, offset, limit, &encoding)
            .await
        {
            Ok(range) => OpResult::Values(Ok(vec![range])),
            Err(error) => OpResult::Values(Err(format!(
                "artifacts.read_range(): {error}"
            ))),
        },
        Op::ArtifactSearch {
            query,
            handles,
            limit,
        } => match state.host.search_artifacts(&query, handles, limit).await {
            Ok(hits) => OpResult::Values(Ok(vec![hits])),
            Err(error) => {
                OpResult::Values(Err(format!("artifacts.search(): {error}")))
            }
        },
        Op::FinalArtifact { handle } => {
            let resolved = match state.host.resolve_artifact(&handle).await {
                Ok(resolved) => resolved,
                Err(error) => {
                    return OpResult::Values(Err(format!(
                        "final_artifact(): {error}"
                    )));
                }
            };
            let final_art = FinalArtifact {
                handle: resolved.handle.clone(),
                id: resolved.id.clone(),
                digest: resolved.digest.clone(),
                size_bytes: resolved.size_bytes,
            };
            *state.final_artifact.lock().expect("not poisoned") =
                Some(final_art.clone());
            OpResult::Values(Ok(vec![json!({
                "handle": final_art.handle,
                "id": final_art.id,
                "digest": final_art.digest,
                "size_bytes": final_art.size_bytes,
            })]))
        }
        Op::FetchWorkspaceModule { name } => {
            let result = match state.host.workspace_module(&name).await {
                Ok(Some(source)) => Ok(source),
                Ok(None) => {
                    Err(format!("module `{name}` not found in .heiko/lib"))
                }
                Err(error) => Err(error),
            };
            OpResult::WorkspaceModule { name, result }
        }
        Op::FetchModules { name, version } => {
            let mut definitions = HashMap::new();
            let mut order = Vec::new();
            let result = visit_module(
                &state,
                &name,
                version.as_deref(),
                &mut Vec::new(),
                &mut definitions,
                &mut order,
            )
            .await
            .map(|key| (key, order, definitions));
            OpResult::RegisteredModules {
                name,
                version,
                result,
            }
        }
        Op::RunThreads { .. } => {
            unreachable!("RunThreads is handled synchronously in Scheduler")
        }
    }
}

/// Runs the script; `Ok` holds the items its return values make.
async fn drive(
    state: &Arc<State>,
    code: &str,
    inputs: &[(String, Value)],
) -> Result<Vec<Item>, Failure> {
    let mut tag_slot: Option<AnyUserData> = None;
    let lua = VmConfig::new()
        .with_clock(Arc::new(MonotonicClock::new()))
        .with_rng_seed(rng_seed_for_call(&state.call_id))
        .with_memory_limit(None)
        .build_with(|lua| {
            let tag = lua.create_userdata(YieldTag)?;
            tag_slot = Some(tag.clone());
            install(lua, state, &tag)
        })
        .map_err(|error| Failure::Sandbox(error_text(&error)))?;
    let tag = tag_slot.expect("install ran");
    let setup = (|| -> mlua::Result<Thread> {
        // After the sandbox, which freezes the tables it finds among the
        // globals: an input is the script's to change.
        for (name, value) in inputs {
            lua.globals()
                .set(name.as_str(), crate::value::to_lua(&lua, value)?)?;
        }
        lua.set_memory_limit(MEMORY_LIMIT)?;
        set_interrupt(&lua, state);
        let function = lua
            .load(code)
            .set_name(format!("={CHUNK}"))
            .set_mode(ChunkMode::Text)
            .into_function()?;
        lua.create_thread(function)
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

    let mut sched = Some(Scheduler::new(lua, Arc::clone(state), tag, thread));
    let mut in_flight: FuturesUnordered<OpFuture> = FuturesUnordered::new();
    let mut completed_ops: Vec<(u64, OpResult)> = Vec::new();
    let deadline = state.deadline;
    let timer = async move {
        match deadline {
            Some(at) => tokio::time::sleep_until(at.into()).await,
            None => std::future::pending().await,
        }
    };
    tokio::pin!(timer);

    let ended = loop {
        let mut s = sched.take().expect("scheduler present");
        let batch = std::mem::take(&mut completed_ops);
        let mut step_task = tokio::task::spawn_blocking(move || {
            for (tid, op_res) in batch {
                s.deliver_op_result(tid, op_res);
            }
            let turn = s.drain_ready();
            (s, turn)
        });
        let (s, turn) = tokio::select! {
            biased;
            res = &mut step_task => match res {
                Ok(pair) => pair,
                Err(join_err) => break Ended::Finished(Err(Failure::Sandbox(join_err.to_string()))),
            },
            () = state.exit.notified() => {
                state
                    .stop
                    .compare_exchange(RUNNING, EXITED, Ordering::SeqCst, Ordering::SeqCst)
                    .ok();
                let _ = step_task.await;
                break Ended::Exited;
            }
            () = state.cancel.cancelled() => {
                state.stop.store(CANCELLED, Ordering::SeqCst);
                state.budget.trip(TripReason::Cancelled);
                let _ = step_task.await;
                break Ended::Cancelled;
            }
            () = &mut timer => {
                state.stop.store(TIMED_OUT, Ordering::SeqCst);
                state.budget.trip(TripReason::Timeout);
                let _ = step_task.await;
                break Ended::TimedOut;
            }
        };
        sched = Some(s);
        match turn {
            Turn::Finished(result) => break Ended::Finished(result),
            Turn::Pending(ops) => {
                for (tid, op) in ops {
                    let st = Arc::clone(state);
                    in_flight.push(Box::pin(async move {
                        let res = execute_op(st, op).await;
                        (tid, res)
                    }));
                }
            }
        }
        if in_flight.is_empty() {
            break Ended::Exited;
        }
        tokio::select! {
            biased;
            Some(done) = in_flight.next() => {
                completed_ops.push(done);
                while let Some(Some(done)) = in_flight.next().now_or_never() {
                    completed_ops.push(done);
                }
            }
            () = state.exit.notified() => break Ended::Exited,
            () = state.cancel.cancelled() => break Ended::Cancelled,
            () = &mut timer => break Ended::TimedOut,
        }
    };

    if matches!(ended, Ended::Cancelled) {
        state.stop.store(CANCELLED, Ordering::SeqCst);
        state.budget.trip(TripReason::Cancelled);
    }
    if matches!(ended, Ended::TimedOut) {
        state.stop.store(TIMED_OUT, Ordering::SeqCst);
        state.budget.trip(TripReason::Timeout);
    }
    drop(in_flight);
    state.budget.disarm();
    state
        .modules
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
    drop(sched);

    match (state.stop.load(Ordering::SeqCst), ended) {
        (TIMED_OUT, _) => Err(Failure::TimedOut { timeout_ms: 0 }),
        (CANCELLED, _) => Err(Failure::Cancelled),
        (EXITED, _) | (_, Ended::Exited) => Ok(Vec::new()),
        (_, Ended::Finished(result)) => result,
        (_, Ended::Cancelled | Ended::TimedOut) => unreachable!("stop is set"),
    }
}

enum Ended {
    Finished(Result<Vec<Item>, Failure>),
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
    final_artifact: Mutex<Option<FinalArtifact>>,
    usage: Mutex<Usage>,
    stop: AtomicU8,
    exit: Notify,
    cancel: CancellationToken,
    deadline: Option<Instant>,
    budget: Arc<BudgetGuard>,
    modules: Mutex<HashMap<String, LuaValue>>,
    workspace_loading: Mutex<Vec<String>>,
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
        timeout: Option<Duration>,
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
        let budget = Arc::new(BudgetGuard::new());
        budget.arm(Budget {
            timeout,
            instructions: None,
            cancel: Some(cancel.clone()),
        });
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
            final_artifact: Mutex::default(),
            usage: Mutex::default(),
            stop: AtomicU8::new(RUNNING),
            exit: Notify::new(),
            cancel,
            deadline,
            budget,
            modules: Mutex::default(),
            workspace_loading: Mutex::default(),
        }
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
        let final_artifact = if failure.is_none() {
            self.final_artifact.lock().expect("not poisoned").take()
        } else {
            None
        };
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
            final_artifact,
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
    lua.set_interrupt(move |_| {
        match state.stop.load(Ordering::Relaxed) {
            RUNNING => {}
            TIMED_OUT => return Err(mlua::Error::runtime("Script timed out")),
            CANCELLED => return Err(mlua::Error::runtime("Script cancelled")),
            _ => return Err(mlua::Error::runtime("exit")),
        }
        if state.budget.check().is_err() {
            return match state.budget.tripped() {
                Some(TripReason::Cancelled) => {
                    state.stop.store(CANCELLED, Ordering::SeqCst);
                    Err(mlua::Error::runtime("Script cancelled"))
                }
                _ => {
                    state.stop.store(TIMED_OUT, Ordering::SeqCst);
                    Err(mlua::Error::runtime("Script timed out"))
                }
            };
        }
        Ok(VmState::Continue)
    });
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

fn load_lifter(lua: &Lua, tag: &AnyUserData) -> mlua::Result<Function> {
    let factory: Function = lua
        .load(prelude_bytecode())
        .set_name("=prelude")
        .set_mode(ChunkMode::Binary)
        .call(())?;
    factory.call(tag.clone())
}

fn install(
    lua: &Lua,
    state: &Arc<State>,
    tag: &AnyUserData,
) -> mlua::Result<()> {
    let lift = load_lifter(lua, tag)?;
    let lifted = |f: Function, level: u32| -> mlua::Result<Function> {
        lift.call((f, level))
    };
    let globals = lua.globals();
    // mlua's `require` loads modules from files.
    globals.raw_remove("require")?;
    let s = Arc::clone(state);
    let t = tag.clone();
    globals.set(
        "require",
        lifted(
            lua.create_function(move |lua, args: MultiValue| {
                if let Some(message) = stopped(&s) {
                    return fail(lua, message);
                }
                if s.host.has_workspace_modules() {
                    let name = match workspace_require_arg(args) {
                        Ok(name) => name,
                        Err(message) => return fail(lua, message),
                    };
                    if let Some(cached) = s
                        .modules
                        .lock()
                        .expect("not poisoned")
                        .get(&name)
                        .cloned()
                    {
                        return Ok(ok([cached]));
                    }
                    {
                        let mut loading =
                            s.workspace_loading.lock().expect("not poisoned");
                        if let Some(pos) =
                            loading.iter().position(|item| item == &name)
                        {
                            let mut chain = loading[pos..].to_vec();
                            chain.push(name);
                            return fail(
                                lua,
                                format!(
                                    "circular require: {}",
                                    chain.join(" -> ")
                                ),
                            );
                        }
                        loading.push(name.clone());
                    }
                    return yield_op(
                        lua,
                        &t,
                        Op::FetchWorkspaceModule { name },
                    );
                }
                let (name, version) = match require_args(args) {
                    Ok(args) => args,
                    Err(message) => return fail(lua, message),
                };
                yield_op(lua, &t, Op::FetchModules { name, version })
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

    // The store (artifact-backed spill for large values when configured).
    let s = Arc::clone(state);
    let t = tag.clone();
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
                    let Some(json) = value else {
                        return match s
                            .store
                            .lock()
                            .expect("not poisoned")
                            .store(&key, None)
                        {
                            Ok(()) => Ok(ok([])),
                            Err(error) => fail(lua, error),
                        };
                    };
                    if s.host.has_artifact_store() {
                        let bytes = match serde_json::to_vec(&json) {
                            Ok(bytes) => bytes,
                            Err(error) => {
                                return fail(lua, format!("store(): {error}"));
                            }
                        };
                        let should_spill = bytes.len()
                            > s.host.store_inline_threshold()
                            || s.store
                                .lock()
                                .expect("not poisoned")
                                .would_exceed_total(&key, bytes.len());
                        if should_spill {
                            return yield_op(
                                lua,
                                &t,
                                Op::StoreSpill { key, bytes },
                            );
                        }
                    }
                    match s
                        .store
                        .lock()
                        .expect("not poisoned")
                        .store(&key, Some(json))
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
    let t = tag.clone();
    globals.set(
        "load",
        lifted(
            lua.create_function(move |lua, key: LuaValue| {
                let LuaValue::String(key) = key else {
                    return fail(lua, "load(): the key must be a string");
                };
                let key_str = key.to_string_lossy();
                let value = s
                    .store
                    .lock()
                    .expect("not poisoned")
                    .load(&key_str)
                    .cloned();
                let Some(value) = value else {
                    return Ok(ok([LuaValue::Nil]));
                };
                if let Some(meta) = crate::store::parse_artifact_ref(&value) {
                    let meta_json = match serde_json::to_value(&meta) {
                        Ok(v) => v,
                        Err(error) => {
                            return fail(lua, format!("load(): {error}"));
                        }
                    };
                    return yield_op(lua, &t, Op::LoadArtifact { meta_json });
                }
                Ok(ok([to_lua(lua, &value)?]))
            })?,
            AT_CALLER,
        )?,
    )?;

    // Artifacts (`artifacts.write`, `artifacts.read_range`) and `final_artifact`.
    let artifacts_table = lua.create_table()?;
    let t = tag.clone();
    artifacts_table.set(
        "write",
        lifted(
            lua.create_function(
                move |lua, (data, label): (LuaValue, LuaValue)| {
                    let bytes = match data {
                        LuaValue::String(text) => text.as_bytes().to_vec(),
                        other => match from_lua(lua, &other) {
                            Ok(json) => match serde_json::to_vec(&json) {
                                Ok(bytes) => bytes,
                                Err(error) => {
                                    return fail(
                                        lua,
                                        format!("artifacts.write(): {error}"),
                                    );
                                }
                            },
                            Err(error) => {
                                return fail(
                                    lua,
                                    format!("artifacts.write(): {error}"),
                                );
                            }
                        },
                    };
                    let source = match label {
                        LuaValue::Nil => "codemode_script".to_owned(),
                        LuaValue::String(text) => text.to_string_lossy(),
                        _ => {
                            return fail(
                                lua,
                                "artifacts.write(): label must be a string",
                            );
                        }
                    };
                    yield_op(lua, &t, Op::ArtifactWrite { bytes, source })
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    let t = tag.clone();
    artifacts_table.set(
        "read_range",
        lifted(
            lua.create_function(
                move |lua,
                      (handle, offset, limit, encoding): (
                    LuaValue,
                    LuaValue,
                    LuaValue,
                    LuaValue,
                )| {
                    let handle = match extract_artifact_handle(&handle) {
                        Ok(h) => h,
                        Err(msg) => {
                            return fail(
                                lua,
                                format!("artifacts.read_range(): {msg}"),
                            );
                        }
                    };
                    let offset = match offset {
                        LuaValue::Nil => 0_u64,
                        LuaValue::Integer(n) if n >= 0 => n as u64,
                        LuaValue::Number(n)
                            if n.is_finite()
                                && n >= 0.0
                                && n.fract() == 0.0 =>
                        {
                            n as u64
                        }
                        _ => {
                            return fail(
                                lua,
                                "artifacts.read_range(): offset must be a non-negative integer",
                            );
                        }
                    };
                    let limit = match limit {
                        LuaValue::Nil => 32_768_u32,
                        LuaValue::Integer(n)
                            if n > 0 && n <= u32::MAX as i64 =>
                        {
                            n as u32
                        }
                        LuaValue::Number(n)
                            if n.is_finite()
                                && n >= 1.0
                                && n <= f64::from(u32::MAX)
                                && n.fract() == 0.0 =>
                        {
                            n as u32
                        }
                        _ => {
                            return fail(
                                lua,
                                "artifacts.read_range(): limit must be a positive integer",
                            );
                        }
                    };
                    let encoding = match encoding {
                        LuaValue::Nil => "utf8".to_owned(),
                        LuaValue::String(text) => text.to_string_lossy(),
                        _ => {
                            return fail(
                                lua,
                                "artifacts.read_range(): encoding must be \"utf8\" or \"base64\"",
                            );
                        }
                    };
                    yield_op(
                        lua,
                        &t,
                        Op::ArtifactReadRange {
                            handle,
                            offset,
                            limit,
                            encoding,
                        },
                    )
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    let t = tag.clone();
    artifacts_table.set(
        "search",
        lifted(
            lua.create_function(
                move |lua, (query, opts): (LuaValue, LuaValue)| {
                    let query = match query {
                        LuaValue::String(text) => text.to_string_lossy(),
                        _ => {
                            return fail(
                                lua,
                                "artifacts.search(): query must be a string",
                            );
                        }
                    };
                    let mut handles: Option<Vec<String>> = None;
                    let mut limit: usize = 10;
                    match opts {
                        LuaValue::Nil => {}
                        LuaValue::Table(tbl) => {
                            if let Ok(raw_handles) =
                                tbl.get::<LuaValue>("handles")
                                && !matches!(raw_handles, LuaValue::Nil)
                            {
                                match raw_handles {
                                    LuaValue::Table(list) => {
                                        let mut parsed = Vec::new();
                                        for item in
                                            list.sequence_values::<LuaValue>()
                                        {
                                            let item = item.map_err(|e| {
                                                mlua::Error::external(e)
                                            })?;
                                            match extract_artifact_handle(&item)
                                            {
                                                Ok(h) => parsed.push(h),
                                                Err(msg) => {
                                                    return fail(
                                                        lua,
                                                        format!(
                                                            "artifacts.search(): {msg}"
                                                        ),
                                                    );
                                                }
                                            }
                                        }
                                        handles = Some(parsed);
                                    }
                                    _ => {
                                        return fail(
                                            lua,
                                            "artifacts.search(): opts.handles must be an array of handles",
                                        );
                                    }
                                }
                            }
                            if let Ok(raw_limit) = tbl.get::<LuaValue>("limit")
                                && !matches!(raw_limit, LuaValue::Nil)
                            {
                                match raw_limit {
                                    LuaValue::Integer(n) if n > 0 => {
                                        limit = n as usize;
                                    }
                                    LuaValue::Number(n)
                                        if n.is_finite()
                                            && n >= 1.0
                                            && n.fract() == 0.0 =>
                                    {
                                        limit = n as usize;
                                    }
                                    _ => {
                                        return fail(
                                            lua,
                                            "artifacts.search(): opts.limit must be a positive integer",
                                        );
                                    }
                                }
                            }
                        }
                        _ => {
                            return fail(
                                lua,
                                "artifacts.search(): opts must be a table or nil",
                            );
                        }
                    }
                    yield_op(
                        lua,
                        &t,
                        Op::ArtifactSearch {
                            query,
                            handles,
                            limit,
                        },
                    )
                },
            )?,
            AT_CALLER,
        )?,
    )?;
    artifacts_table.set_readonly(true);
    globals.set("artifacts", artifacts_table)?;

    let t = tag.clone();
    globals.set(
        "final_artifact",
        lifted(
            lua.create_function(move |lua, handle: LuaValue| {
                let handle = match extract_artifact_handle(&handle) {
                    Ok(h) => h,
                    Err(msg) => {
                        return fail(lua, format!("final_artifact(): {msg}"));
                    }
                };
                yield_op(lua, &t, Op::FinalArtifact { handle })
            })?,
            AT_CALLER,
        )?,
    )?;

    // Tools.
    let tools = lua.create_table()?;
    for (i, tool) in state.tools.iter().enumerate() {
        tools.set(
            tool.name.as_str(),
            lifted(tool_function(lua, state, tag, i)?, AS_IS)?,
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
    let t = tag.clone();
    globals.set(
        "parallel",
        lifted(
            lua.create_function(move |lua, functions: MultiValue| {
                match prepare_parallel(lua, functions)? {
                    Ok(items) => yield_op(
                        lua,
                        &t,
                        Op::RunThreads {
                            items,
                            concurrency: MAX_PARALLEL_CONCURRENCY,
                            mode: ParallelMode::Parallel,
                        },
                    ),
                    Err(message) => fail(lua, message),
                }
            })?,
            AS_IS,
        )?,
    )?;
    let t = tag.clone();
    globals.set(
        "parallel_settled",
        lifted(
            lua.create_function(move |lua, functions: MultiValue| {
                match prepare_parallel(lua, functions)? {
                    Ok(items) => yield_op(
                        lua,
                        &t,
                        Op::RunThreads {
                            items,
                            concurrency: MAX_PARALLEL_CONCURRENCY,
                            mode: ParallelMode::ParallelSettled,
                        },
                    ),
                    Err(message) => fail(lua, message),
                }
            })?,
            AS_IS,
        )?,
    )?;
    let t = tag.clone();
    globals.set(
        "map",
        lifted(
            lua.create_function(
                move |lua, args: MultiValue| match prepare_map(lua, args)? {
                    Ok((items, concurrency)) => yield_op(
                        lua,
                        &t,
                        Op::RunThreads {
                            items,
                            concurrency,
                            mode: ParallelMode::Map,
                        },
                    ),
                    Err(message) => fail(lua, message),
                },
            )?,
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
                lifted(decide_function(lua, state, tag, function)?, AS_IS)?,
            )?;
        }
        globals.set("decide", table)?;
    }
    Ok(())
}

fn set_lifted<A, F>(
    lua: &Lua,
    table: &Table,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
    name: &str,
    func: F,
) -> mlua::Result<()>
where
    A: mlua::FromLuaMulti,
    F: Fn(&Lua, A) -> mlua::Result<MultiValue> + Send + 'static,
{
    table.set(name, lifted(lua.create_function(func)?, AT_CALLER)?)
}

fn ok_string<B: AsRef<[u8]>>(
    lua: &Lua,
    result: Result<B, String>,
    label: &str,
) -> mlua::Result<MultiValue> {
    match result {
        Ok(bytes) => Ok(ok([LuaValue::String(lua.create_string(bytes)?)])),
        Err(error) => fail(lua, format!("{label}(): {error}")),
    }
}

fn set_encode_fn(
    lua: &Lua,
    table: &Table,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
    label: &'static str,
    encode: fn(&Lua, &LuaValue) -> Result<String, String>,
) -> mlua::Result<()> {
    set_lifted(lua, table, lifted, "encode", move |lua, value: LuaValue| {
        ok_string(lua, encode(lua, &value), label)
    })
}

type DecodeLuaFn = fn(&Lua, &[u8]) -> mlua::Result<Result<LuaValue, String>>;

fn set_decode_lua_fn(
    lua: &Lua,
    table: &Table,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
    label: &'static str,
    decode: DecodeLuaFn,
) -> mlua::Result<()> {
    set_lifted(lua, table, lifted, "decode", move |lua, text: LuaValue| {
        let LuaValue::String(text) = text else {
            return fail(lua, format!("{label}(): the text must be a string"));
        };
        match decode(lua, &text.as_bytes())? {
            Ok(value) => Ok(ok([value])),
            Err(error) => fail(lua, format!("{label}(): {error}")),
        }
    })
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
    set_encode_fn(lua, &json, lifted, "json.encode", crate::json::encode)?;
    set_lifted(lua, &json, lifted, "decode", |lua, text: LuaValue| {
        let LuaValue::String(text) = text else {
            return fail(lua, "json.decode(): the text must be a string");
        };
        match crate::json::decode(&text.as_bytes()) {
            Ok(value) => Ok(ok([to_lua(lua, &value)?])),
            Err(error) => fail(lua, format!("json.decode(): {error}")),
        }
    })?;
    globals.set("json", json)?;
    let toml = lua.create_table()?;
    set_encode_fn(lua, &toml, lifted, "toml.encode", crate::toml::encode)?;
    set_decode_lua_fn(lua, &toml, lifted, "toml.decode", crate::toml::decode)?;
    globals.set("toml", toml)?;
    install_extra_pure_globals(lua, &globals, lifted)?;
    set_lifted(lua, &globals, lifted, "array", |lua, value: LuaValue| {
        let table = match value {
            LuaValue::Nil => lua.create_table()?,
            LuaValue::Table(table) => table,
            _ => return fail(lua, "array() takes a table"),
        };
        table.set_metatable(Some(lua.array_metatable()))?;
        Ok(ok([LuaValue::Table(table)]))
    })?;

    Ok(())
}

/// [`install_pure`] on a VM of its own, with the engine's error lifting.
pub fn install_pure_globals(lua: &Lua) -> mlua::Result<()> {
    let tag = lua.create_userdata(YieldTag)?;
    let lift = load_lifter(lua, &tag)?;
    let lifted = |f: Function, level: u32| -> mlua::Result<Function> {
        lift.call((f, level))
    };
    install_pure(lua, &lifted)
}

fn lua_utf8_arg(
    lua: &Lua,
    value: LuaValue,
    label: &str,
) -> mlua::Result<Result<String, MultiValue>> {
    let LuaValue::String(text) = value else {
        return Ok(Err(fail(
            lua,
            format!("{label}(): input must be a string"),
        )?));
    };
    match text.to_str() {
        Ok(text) => Ok(Ok(text.to_owned())),
        Err(_) => {
            Ok(Err(fail(lua, format!("{label}(): input must be UTF-8"))?))
        }
    }
}

fn lua_utf8_pair(
    lua: &Lua,
    pattern: LuaValue,
    text: LuaValue,
    label: &str,
) -> mlua::Result<Result<(String, String), MultiValue>> {
    let (LuaValue::String(pattern), LuaValue::String(text)) = (pattern, text)
    else {
        return Ok(Err(fail(
            lua,
            format!("{label}(): pattern and text must be strings"),
        )?));
    };
    match (pattern.to_str(), text.to_str()) {
        (Ok(pattern), Ok(text)) => {
            Ok(Ok((pattern.to_owned(), text.to_owned())))
        }
        _ => Ok(Err(fail(
            lua,
            format!("{label}(): pattern and text must be UTF-8"),
        )?)),
    }
}

fn lua_non_neg_u32(value: &LuaValue) -> Option<Option<u32>> {
    match value {
        LuaValue::Integer(n) if *n >= 0 => Some(u32::try_from(*n).ok()),
        LuaValue::Number(n)
            if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 =>
        {
            Some(u32::try_from(*n as u64).ok())
        }
        _ => None,
    }
}

fn rfc3339_opt(secs: Option<i64>) -> MultiValue {
    ok([secs.map_or(LuaValue::Nil, |secs| LuaValue::Number(secs as f64))])
}

fn install_extra_pure_globals(
    lua: &Lua,
    globals: &Table,
    lifted: &dyn Fn(Function, u32) -> mlua::Result<Function>,
) -> mlua::Result<()> {
    let yaml = lua.create_table()?;
    set_decode_lua_fn(
        lua,
        &yaml,
        lifted,
        "yaml.decode",
        crate::pure::yaml_decode,
    )?;
    globals.set("yaml", yaml)?;

    let regex = lua.create_table()?;
    set_lifted(
        lua,
        &regex,
        lifted,
        "is_match",
        |lua, (pattern, text): (LuaValue, LuaValue)| {
            let (pattern, text) =
                match lua_utf8_pair(lua, pattern, text, "regex.is_match")? {
                    Ok(pair) => pair,
                    Err(err) => return Ok(err),
                };
            match crate::pure::regex_is_match(&pattern, &text) {
                Ok(matched) => Ok(ok([LuaValue::Boolean(matched)])),
                Err(error) => fail(lua, format!("regex.is_match(): {error}")),
            }
        },
    )?;
    set_lifted(
        lua,
        &regex,
        lifted,
        "find",
        |lua, (pattern, text, start): (LuaValue, LuaValue, LuaValue)| {
            let (pattern, text) =
                match lua_utf8_pair(lua, pattern, text, "regex.find")? {
                    Ok(pair) => pair,
                    Err(err) => return Ok(err),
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
                Err(error) => fail(lua, format!("regex.find(): {error}")),
            }
        },
    )?;
    set_lifted(
        lua,
        &regex,
        lifted,
        "replace_all",
        |lua, (pattern, text, replacement): (LuaValue, LuaValue, LuaValue)| {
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
            match crate::pure::regex_replace_all(&pattern, &text, &replacement)
            {
                Ok((out, count)) => Ok(ok([
                    LuaValue::String(lua.create_string(out)?),
                    LuaValue::Number(count as f64),
                ])),
                Err(error) => {
                    fail(lua, format!("regex.replace_all(): {error}"))
                }
            }
        },
    )?;
    set_lifted(
        lua,
        &regex,
        lifted,
        "replace_many",
        |lua, (patterns, text, replacement): (LuaValue, LuaValue, LuaValue)| {
            let (
                LuaValue::Table(patterns),
                LuaValue::String(text),
                LuaValue::String(replacement),
            ) = (patterns, text, replacement)
            else {
                return fail(
                    lua,
                    "regex.replace_many(): patterns must be a table of strings, and text/replacement must be strings",
                );
            };
            let (Ok(text), Ok(replacement)) =
                (text.to_str(), replacement.to_str())
            else {
                return fail(
                    lua,
                    "regex.replace_many(): arguments must be UTF-8",
                );
            };
            let mut list = Vec::new();
            for item in patterns.sequence_values::<LuaValue>() {
                let Ok(LuaValue::String(s)) = item else {
                    return fail(
                        lua,
                        "regex.replace_many(): every pattern must be a string",
                    );
                };
                let Ok(s) = s.to_str() else {
                    return fail(
                        lua,
                        "regex.replace_many(): every pattern must be UTF-8",
                    );
                };
                list.push(s.to_owned());
            }
            match crate::pure::regex_replace_many(&list, &text, &replacement) {
                Ok((out, count)) => Ok(ok([
                    LuaValue::String(lua.create_string(out)?),
                    LuaValue::Number(count as f64),
                ])),
                Err(error) => {
                    fail(lua, format!("regex.replace_many(): {error}"))
                }
            }
        },
    )?;
    globals.set("regex", regex)?;

    let b64 = lua.create_table()?;
    set_lifted(lua, &b64, lifted, "encode", |lua, value: LuaValue| {
        let LuaValue::String(bytes) = value else {
            return fail(lua, "base64.encode(): input must be a string");
        };
        ok_string(
            lua,
            crate::pure::base64_encode(&bytes.as_bytes()),
            "base64.encode",
        )
    })?;
    set_lifted(lua, &b64, lifted, "decode", |lua, value: LuaValue| {
        let LuaValue::String(text) = value else {
            return fail(lua, "base64.decode(): input must be a string");
        };
        ok_string(
            lua,
            crate::pure::base64_decode(&text.as_bytes()),
            "base64.decode",
        )
    })?;
    globals.set("base64", b64)?;

    let unicode = lua.create_table()?;
    for (name, label, func) in [
        (
            "lowercase",
            "unicode.lowercase",
            crate::pure::unicode_lowercase
                as fn(&str) -> Result<String, String>,
        ),
        (
            "debug_quote",
            "unicode.debug_quote",
            crate::pure::unicode_debug_quote
                as fn(&str) -> Result<String, String>,
        ),
        (
            "trim",
            "unicode.trim",
            crate::pure::unicode_trim as fn(&str) -> Result<String, String>,
        ),
        (
            "one_line",
            "unicode.one_line",
            crate::pure::unicode_one_line as fn(&str) -> Result<String, String>,
        ),
    ] {
        set_lifted(
            lua,
            &unicode,
            lifted,
            name,
            move |lua, value: LuaValue| {
                let text = match lua_utf8_arg(lua, value, label)? {
                    Ok(text) => text,
                    Err(err) => return Ok(err),
                };
                ok_string(lua, func(&text), label)
            },
        )?;
    }
    set_lifted(lua, &unicode, lifted, "words", |lua, value: LuaValue| {
        let text = match lua_utf8_arg(lua, value, "unicode.words")? {
            Ok(text) => text,
            Err(err) => return Ok(err),
        };
        match crate::pure::unicode_words(&text) {
            Ok(words) => {
                let table = lua.create_table_with_capacity(words.len(), 0)?;
                for (index, word) in words.into_iter().enumerate() {
                    table.raw_set(index + 1, word)?;
                }
                table.set_metatable(Some(lua.array_metatable()))?;
                Ok(ok([LuaValue::Table(table)]))
            }
            Err(error) => fail(lua, format!("unicode.words(): {error}")),
        }
    })?;
    for (name, label, pred) in [
        (
            "is_alnum",
            "unicode.is_alnum",
            char::is_alphanumeric as fn(char) -> bool,
        ),
        (
            "is_space",
            "unicode.is_space",
            char::is_whitespace as fn(char) -> bool,
        ),
    ] {
        set_lifted(
            lua,
            &unicode,
            lifted,
            name,
            move |lua, value: LuaValue| {
                let Some(code) = lua_non_neg_u32(&value) else {
                    return fail(
                        lua,
                        format!(
                            "{label}(): code must be a non-negative integer"
                        ),
                    );
                };
                Ok(ok([LuaValue::Boolean(
                    code.and_then(char::from_u32).is_some_and(pred),
                )]))
            },
        )?;
    }
    globals.set("unicode", unicode)?;

    let rfc3339 = lua.create_table()?;
    set_lifted(lua, &rfc3339, lifted, "format", |lua, value: LuaValue| {
        let Some(secs) = lua_i64(&value) else {
            return fail(
                lua,
                "rfc3339.format(): unix seconds must be a finite number",
            );
        };
        ok_string(lua, crate::pure::rfc3339_format(secs), "rfc3339.format")
    })?;
    set_lifted(lua, &rfc3339, lifted, "parse", |_lua, value: LuaValue| {
        let LuaValue::String(text) = value else {
            return Ok(ok([LuaValue::Nil]));
        };
        let Ok(text) = text.to_str() else {
            return Ok(ok([LuaValue::Nil]));
        };
        Ok(rfc3339_opt(crate::pure::rfc3339_parse(&text)))
    })?;
    set_lifted(
        lua,
        &rfc3339,
        lifted,
        "parse_duration",
        |_lua, value: LuaValue| {
            let LuaValue::String(text) = value else {
                return Ok(ok([LuaValue::Nil]));
            };
            let Ok(text) = text.to_str() else {
                return Ok(ok([LuaValue::Nil]));
            };
            Ok(rfc3339_opt(crate::pure::parse_duration(&text)))
        },
    )?;
    set_lifted(
        lua,
        &rfc3339,
        lifted,
        "format_local",
        |lua, (unix, offset): (LuaValue, LuaValue)| {
            let (Some(secs), Some(offset)) = (
                lua_i64(&unix),
                lua_i64(&offset).and_then(|v| i32::try_from(v).ok()),
            ) else {
                return fail(
                    lua,
                    "rfc3339.format_local(): unix and offset must be numbers",
                );
            };
            ok_string(
                lua,
                crate::pure::rfc3339_format_local(secs, offset),
                "rfc3339.format_local",
            )
        },
    )?;
    set_lifted(
        lua,
        &rfc3339,
        lifted,
        "parse_local",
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
            Ok(rfc3339_opt(crate::pure::rfc3339_parse_local(&text, offset)))
        },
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
    tag: &AnyUserData,
    i: usize,
) -> mlua::Result<Function> {
    let state = Arc::clone(state);
    let tag = tag.clone();
    lua.create_function(move |lua, args: LuaValue| {
        let tool = &state.tools[i];
        let args = match args {
            LuaValue::Nil => json!({}),
            other => match from_lua(lua, &other) {
                Ok(json) => json,
                Err(error) => {
                    return fail(
                        lua,
                        format!("tools.{}: the arguments: {error}", tool.name),
                    );
                }
            },
        };
        if let Some(message) = stopped(&state) {
            return fail(lua, message);
        }
        yield_op(lua, &tag, Op::Tool { index: i, args })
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

fn workspace_require_arg(args: MultiValue) -> Result<String, String> {
    if args.len() != 1 {
        return Err("require() expects a single module name".into());
    }
    let Some(LuaValue::String(name)) = args.into_iter().next() else {
        return Err("require(): the name must be a string".into());
    };
    name.to_str()
        .map(|s| s.to_string())
        .map_err(|_| "require(): invalid UTF-8 name".into())
}

fn pop_workspace_loading(state: &State, name: &str) {
    let mut loading = state
        .workspace_loading
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = loading.iter().rposition(|item| item == name) {
        loading.remove(pos);
    }
}

fn build_workspace_module_thread(
    lua: &Lua,
    name: &str,
    source: &str,
) -> Result<Thread, String> {
    let environment = lua.create_table().map_err(|e| e.to_string())?;
    let meta = lua.create_table().map_err(|e| e.to_string())?;
    let globals = lua.globals();
    let inherit = lua
        .create_function(move |_, (_environment, key): (Table, LuaValue)| {
            globals.get::<LuaValue>(key)
        })
        .map_err(|e| e.to_string())?;
    meta.set("__index", inherit).map_err(|e| e.to_string())?;
    meta.set("__metatable", "locked")
        .map_err(|e| e.to_string())?;
    environment
        .set_metatable(Some(meta))
        .map_err(|e| e.to_string())?;
    environment
        .set("_G", environment.clone())
        .map_err(|e| e.to_string())?;
    let chunk_name = format!("=@.heiko/lib/{name}.luau");
    let function = lua
        .load(source)
        .set_name(chunk_name)
        .set_mode(ChunkMode::Text)
        .set_environment(environment)
        .into_function()
        .map_err(|error| error_text(&error))?;
    lua.create_thread(function).map_err(|e| e.to_string())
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
    let raw_name =
        name.to_str().map_err(|_| "require(): invalid UTF-8 name")?;
    let name = crate::vm::normalize_module_name(&raw_name).to_owned();
    module::validate_name(&name)
        .map_err(|error| format!("require(): {error}"))?;
    let version = match args.next() {
        None | Some(LuaValue::Nil) => None,
        Some(LuaValue::String(version)) => {
            let version = version
                .to_str()
                .map_err(|_| "require(): invalid UTF-8 version")?
                .to_string();
            if !module::valid_version(&version) {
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

fn build_registered_module_thread(
    lua: &Lua,
    state: &Arc<State>,
    tag: &AnyUserData,
    definition: &Definition,
) -> Result<Thread, String> {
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
    let lift = load_lifter(lua, tag).map_err(|e| e.to_string())?;
    let dependency_require: Function = lift
        .call((dependency_require, AT_CALLER))
        .map_err(|e| e.to_string())?;
    environment
        .set("require", dependency_require)
        .map_err(|e| e.to_string())?;
    let chunk_name =
        format!("=module:{}@{}", definition.name(), definition.version());
    let bytecode = crate::bytecode::compile_module(
        definition.version(),
        definition.source(),
    );
    let function = load_chunk(
        lua,
        definition.source(),
        bytecode.as_deref(),
        &chunk_name,
        Some(environment),
    )
    .map_err(|error| error_text(&error))?;
    lua.create_thread(function).map_err(|e| e.to_string())
}

/// `decide.<function>`.
fn decide_function(
    lua: &Lua,
    state: &Arc<State>,
    tag: &AnyUserData,
    function: &'static str,
) -> mlua::Result<Function> {
    let state = Arc::clone(state);
    let tag = tag.clone();
    lua.create_function(move |lua, args: LuaValue| {
        if state.decide.is_none() {
            return fail(lua, "The decider is not available in this run");
        }
        let args = match from_lua(lua, &args) {
            Ok(json) => json,
            Err(error) => {
                return fail(lua, format!("decide.{function}: {error}"));
            }
        };
        if let Some(message) = stopped(&state) {
            return fail(lua, message);
        }
        yield_op(lua, &tag, Op::Decide { function, args })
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

fn settled_table(
    lua: &Lua,
    results: Vec<Result<MultiValue, String>>,
    nil_as_null: bool,
) -> mlua::Result<Table> {
    let list = lua.create_table_with_capacity(results.len(), 0)?;
    for result in results {
        let entry = lua.create_table()?;
        match result {
            Ok(mut returned) => {
                entry.set("ok", true)?;
                let value = match returned.pop_front() {
                    Some(value) if !nil_as_null || !value.is_nil() => value,
                    _ if nil_as_null => lua.null(),
                    _ => LuaValue::Nil,
                };
                entry.set("value", value)?;
            }
            Err(error) => {
                entry.set("ok", false)?;
                entry.set("error", error)?;
            }
        }
        list.push(entry)?;
    }
    list.set_metatable(Some(lua.array_metatable()))?;
    Ok(list)
}

/// Validates `parallel(...)` / `parallel_settled(...)` arguments and registers
/// their callbacks for the scheduler.
fn prepare_parallel(
    lua: &Lua,
    functions: MultiValue,
) -> mlua::Result<Result<Vec<ThreadItem>, String>> {
    let count = functions.len();
    if count > MAX_PARALLEL {
        return Ok(Err(format!(
            "parallel: at most {MAX_PARALLEL} functions (got {count})"
        )));
    }
    let mut items: Vec<ThreadItem> = Vec::with_capacity(count);
    for (i, value) in functions.into_iter().enumerate() {
        let LuaValue::Function(function) = value else {
            for item in items {
                let _ = lua.remove_registry_value(item.function);
            }
            return Ok(Err(format!(
                "parallel: argument {} is a {}, not a function",
                i + 1,
                type_name(&value)
            )));
        };
        items.push(ThreadItem {
            index: i,
            function: lua.create_registry_value(function)?,
            arg: None,
        });
    }
    Ok(Ok(items))
}

/// Validates `map(items, fn, concurrency?)` arguments and registers the items
/// and callback for the scheduler.
fn prepare_map(
    lua: &Lua,
    args: MultiValue,
) -> mlua::Result<Result<(Vec<ThreadItem>, usize), String>> {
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
    let mut out: Vec<ThreadItem> = Vec::with_capacity(count);
    for index in 1..=count {
        let item = items.raw_get::<LuaValue>(index)?;
        if item.is_nil() {
            for entry in out {
                let _ = lua.remove_registry_value(entry.function);
                if let Some((k, _)) = entry.arg {
                    let _ = lua.remove_registry_value(k);
                }
            }
            return Ok(Err("map: items must be a dense array".into()));
        }
        out.push(ThreadItem {
            index: index - 1,
            function: lua.create_registry_value(callback.clone())?,
            arg: Some((lua.create_registry_value(item)?, index)),
        });
    }
    Ok(Ok((out, concurrency)))
}

fn extract_artifact_handle(value: &LuaValue) -> Result<String, &'static str> {
    match value {
        LuaValue::String(text) => {
            let s = text.to_string_lossy();
            if s.is_empty() {
                Err("artifact handle must not be empty")
            } else {
                Ok(s)
            }
        }
        LuaValue::Table(table) => {
            if let Ok(LuaValue::String(h)) = table.get::<LuaValue>("handle") {
                let s = h.to_string_lossy();
                if !s.is_empty() {
                    return Ok(s);
                }
            }
            if let Ok(LuaValue::String(id)) = table.get::<LuaValue>("id") {
                let s = id.to_string_lossy();
                if !s.is_empty() {
                    return Ok(s);
                }
            }
            Err("expected an artifact handle string or { handle / id } table")
        }
        _ => Err("expected an artifact handle string or { handle / id } table"),
    }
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
