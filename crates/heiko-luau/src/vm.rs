//! Shared Luau VM sandbox builder, interrupt budget guard, and module loader.
//!
//! Provides the common kernel shared across `heiko-luau`'s script engine,
//! `heiko-luau-plugins-host`'s plugin actors, and UI client VMs:
//! - [`VmConfig`]: builds a deterministic, sandboxed `mlua::Lua` VM with
//!   configurable standard libraries, unconditional stripping of native
//!   clock/randomness globals (with opt-in deterministic clock and seeded
//!   PRNG), global deny-list, memory limit, and `sandbox(true)`.
//! - [`BudgetGuard`]: unified interrupt handler enforcing wall-clock deadlines,
//!   optional instruction budgets, and `CancellationToken` checks every
//!   [`CLOCK_EVERY`] ticks, with an injectable [`Clock`] and a sticky
//!   `pcall`-proof trip flag.
//! - [`install_require`] & [`load_chunk`]: shared module loader with cycle
//!   detection, module caching, binary bytecode loading with text fallback, and
//!   an optional per-module environment hook.

use std::{
    collections::BTreeMap,
    fmt,
    sync::{
        Arc,
        Mutex,
        OnceLock,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use mlua::{
    Function,
    Lua,
    LuaOptions,
    MultiValue,
    StdLib,
    Table,
    Value as LuaValue,
    VmState,
    chunk::ChunkMode,
};
use tokio_util::sync::CancellationToken;

use crate::module::Definition;

/// Default memory limit for sandboxed Luau VMs (256 MiB).
pub const DEFAULT_MEMORY_LIMIT: usize = 256 * 1024 * 1024;

/// How often [`BudgetGuard`] polls the clock and cancellation token, in Luau
/// interrupt ticks.
pub const CLOCK_EVERY: u64 = 256;

/// Configuration for constructing a deterministic, sandboxed Luau VM.
///
/// Every VM built by [`VmConfig`] unconditionally strips Luau's native
/// non-deterministic globals (`os.time`, `os.clock`, `os.date`, `math.random`,
/// `math.randomseed`). Callers that need a monotonic clock or reproducible
/// randomness can opt in via [`VmConfig::with_clock`] and
/// [`VmConfig::with_rng_seed`].
#[derive(Clone)]
pub struct VmConfig {
    /// Standard libraries exposed to the VM. Defaults to [`StdLib::ALL_SAFE`].
    pub stdlib: StdLib,
    /// Optional injected clock exposed as `os.clock()` when the `os` library
    /// is loaded. Defaults to `None` (no clock global).
    pub clock: Option<Arc<dyn Clock>>,
    /// Optional PRNG seed that installs deterministic `math.random` and
    /// `math.randomseed` when the `math` library is loaded. Defaults to `None`
    /// (no RNG globals).
    pub rng_seed: Option<u64>,
    /// Global names removed via `raw_remove` before caller setup and sandboxing.
    /// Defaults to `["require"]` so mlua's filesystem `require` is never exposed.
    pub deny_globals: Vec<String>,
    /// Optional VM memory limit in bytes (`Lua::set_memory_limit`).
    /// Defaults to `Some(DEFAULT_MEMORY_LIMIT)`.
    pub memory_limit: Option<usize>,
    /// Whether to seal the VM with `Lua::sandbox(true)` after caller setup.
    /// Defaults to `true`.
    pub sandbox: bool,
}

impl fmt::Debug for VmConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VmConfig")
            .field("stdlib", &self.stdlib)
            .field("clock", &self.clock.is_some())
            .field("rng_seed", &self.rng_seed)
            .field("deny_globals", &self.deny_globals)
            .field("memory_limit", &self.memory_limit)
            .field("sandbox", &self.sandbox)
            .finish()
    }
}

/// Globals stripped by default from every [`VmConfig`] VM so scripts cannot
/// reach filesystem loading or environment manipulation.
pub const DEFAULT_DENY_GLOBALS: &[&str] = &[
    "require",
    "dofile",
    "load",
    "loadfile",
    "loadstring",
    "getfenv",
    "setfenv",
];

impl Default for VmConfig {
    fn default() -> Self {
        Self {
            stdlib: StdLib::ALL_SAFE,
            clock: None,
            rng_seed: None,
            deny_globals: DEFAULT_DENY_GLOBALS
                .iter()
                .map(|name| (*name).to_owned())
                .collect(),
            memory_limit: Some(DEFAULT_MEMORY_LIMIT),
            sandbox: true,
        }
    }
}

impl VmConfig {
    /// Creates a [`VmConfig`] with safe, deterministic defaults
    /// (`StdLib::ALL_SAFE`, no clock or RNG globals, `"require"` denied,
    /// 256 MiB memory limit, `sandbox(true)`).
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the Luau standard libraries to load.
    pub fn with_stdlib(mut self, stdlib: StdLib) -> Self {
        self.stdlib = stdlib;
        self
    }

    /// Installs a deterministic `os.clock()` backed by `clock` when the `os`
    /// standard library is loaded.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.clock = Some(clock);
        self
    }

    /// Installs deterministic `math.random` and `math.randomseed` seeded with
    /// `seed` when the `math` standard library is loaded.
    pub fn with_rng_seed(mut self, seed: u64) -> Self {
        self.rng_seed = Some(seed);
        self
    }

    /// Replaces the global deny-list.
    pub fn with_deny_globals<I, S>(mut self, globals: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.deny_globals = globals.into_iter().map(Into::into).collect();
        self
    }

    /// Adds one global name to the deny-list.
    pub fn deny_global(mut self, name: impl Into<String>) -> Self {
        self.deny_globals.push(name.into());
        self
    }

    /// Sets the VM memory limit in bytes, or `None` to leave it unset during
    /// construction.
    pub fn with_memory_limit(mut self, limit: Option<usize>) -> Self {
        self.memory_limit = limit;
        self
    }

    /// Controls whether `Lua::sandbox(true)` is called after setup.
    pub fn with_sandbox(mut self, sandbox: bool) -> Self {
        self.sandbox = sandbox;
        self
    }

    /// Builds a configured Luau VM with no extra caller globals.
    pub fn build(&self) -> mlua::Result<Lua> {
        self.build_with(|_| Ok(()))
    }

    /// Builds a configured Luau VM, running `setup` after stripping native
    /// non-deterministic / denied globals (and installing any opt-in
    /// deterministic clock or PRNG) and before `sandbox(true)` and
    /// `set_memory_limit`.
    pub fn build_with<F>(&self, setup: F) -> mlua::Result<Lua>
    where
        F: FnOnce(&Lua) -> mlua::Result<()>,
    {
        let lua = Lua::new_with(self.stdlib, LuaOptions::default())?;
        lua.set_compiler(crate::bytecode::compiler());
        let globals = lua.globals();
        if let Some(os) = globals.raw_get::<Option<Table>>("os")? {
            for name in ["time", "clock", "date"] {
                os.raw_remove(name)?;
            }
            if let Some(clock) = self.clock.as_ref() {
                let clock = Arc::clone(clock);
                os.raw_set(
                    "clock",
                    lua.create_function(move |_, ()| {
                        Ok(clock.now().as_secs_f64())
                    })?,
                )?;
            }
        }
        if let Some(math) = globals.raw_get::<Option<Table>>("math")? {
            for name in ["random", "randomseed"] {
                math.raw_remove(name)?;
            }
            if let Some(seed) = self.rng_seed {
                install_seeded_rng(&lua, &math, seed)?;
            }
        }
        for name in &self.deny_globals {
            globals.raw_remove(name.as_str())?;
        }
        install_deterministic_globals(&lua)?;
        setup(&lua)?;
        if self.sandbox {
            lua.sandbox(true)?;
        }
        if let Some(limit) = self.memory_limit {
            lua.set_memory_limit(limit)?;
        }
        Ok(lua)
    }
}

/// Luau prelude that replaces `tostring` (stripping heap pointer addresses from
/// plain reference types while preserving primitives and `__tostring`
/// metamethods) and `pairs` (sorting keys deterministically when `table.sort`
/// is available while preserving `__pairs` metamethods).
const DETERMINISTIC_PRELUDE: &str = r#"
local raw_tostring = tostring
local raw_pairs = pairs
local raw_next = next
local raw_rawget = rawget
local raw_type = type
local raw_getmetatable = getmetatable
local str_sub = string and string.sub
local tbl_sort = table and table.sort

if raw_tostring and str_sub then
    tostring = function(v)
        local t = raw_type(v)
        if t == "nil" or t == "boolean" or t == "number" or t == "string" or t == "vector" then
            return raw_tostring(v)
        end
        local s = raw_tostring(v)
        local prefix = t .. ": 0x"
        if str_sub(s, 1, #prefix) == prefix then
            return t
        end
        return s
    end
end

if raw_pairs and raw_next and raw_rawget and tbl_sort then
    local TYPE_RANK = {
        number = 1,
        string = 2,
        boolean = 3,
        table = 4,
        ["function"] = 5,
        thread = 6,
        userdata = 7,
        buffer = 8,
    }
    local function compare_keys(a, b)
        local ta = raw_type(a)
        local tb = raw_type(b)
        if ta ~= tb then
            return (TYPE_RANK[ta] or 9) < (TYPE_RANK[tb] or 9)
        end
        if ta == "number" then
            if a ~= a then return false end
            if b ~= b then return true end
            return a < b
        elseif ta == "string" then
            return a < b
        elseif ta == "boolean" then
            return (not a) and b
        end
        return false
    end
    pairs = function(t)
        if raw_type(t) == "table" then
            local mt = raw_getmetatable(t)
            if raw_type(mt) == "table" and mt.__pairs ~= nil then
                return raw_pairs(t)
            end
        else
            return raw_pairs(t)
        end
        local keys = {}
        local n = 0
        for k in raw_next, t do
            n += 1
            keys[n] = k
        end
        if n > 1 then
            tbl_sort(keys, compare_keys)
        end
        local i = 0
        return function(tbl)
            while i < n do
                i += 1
                local k = keys[i]
                local v = raw_rawget(tbl, k)
                if v ~= nil then
                    return k, v
                end
            end
            return nil
        end, t, nil
    end
end
"#;

fn deterministic_prelude_bytecode() -> &'static [u8] {
    static BYTES: OnceLock<Arc<[u8]>> = OnceLock::new();
    BYTES
        .get_or_init(|| {
            crate::bytecode::compile(DETERMINISTIC_PRELUDE)
                .expect("static DETERMINISTIC_PRELUDE compiles")
        })
        .as_ref()
}

fn install_deterministic_globals(lua: &Lua) -> mlua::Result<()> {
    lua.load(deterministic_prelude_bytecode())
        .set_name("=deterministic")
        .set_mode(ChunkMode::Binary)
        .exec()
}

/// Deterministic 64-bit SplitMix PRNG used when a VM opts into seeded
/// `math.random` / `math.randomseed`.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    fn next_range(&mut self, low: i64, high: i64) -> i64 {
        let range = (high as u64).wrapping_sub(low as u64);
        if range == u64::MAX {
            return self.next_u64() as i64;
        }
        let n = range + 1;
        let threshold = n.wrapping_neg() % n;
        loop {
            let r = self.next_u64();
            if r >= threshold {
                return low.wrapping_add((r % n) as i64);
            }
        }
    }
}

fn install_seeded_rng(lua: &Lua, math: &Table, seed: u64) -> mlua::Result<()> {
    let state = Arc::new(Mutex::new(SplitMix64(seed)));
    let rand_state = Arc::clone(&state);
    math.raw_set(
        "random",
        lua.create_function(move |_, args: MultiValue| {
            let mut rng = rand_state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            match args.len() {
                0 => Ok(LuaValue::Number(rng.next_f64())),
                1 => {
                    let upper = lua_int_arg(&args[0], 1)?;
                    if upper < 1 {
                        return Err(mlua::Error::runtime(
                            "bad argument #1 to 'random' (interval is empty)",
                        ));
                    }
                    Ok(LuaValue::Number(rng.next_range(1, upper) as f64))
                }
                2 => {
                    let low = lua_int_arg(&args[0], 1)?;
                    let high = lua_int_arg(&args[1], 2)?;
                    if low > high {
                        return Err(mlua::Error::runtime(
                            "bad argument #2 to 'random' (interval is empty)",
                        ));
                    }
                    Ok(LuaValue::Number(rng.next_range(low, high) as f64))
                }
                _ => Err(mlua::Error::runtime(
                    "wrong number of arguments to 'random'",
                )),
            }
        })?,
    )?;
    math.raw_set(
        "randomseed",
        lua.create_function(move |_, seed: f64| {
            let mut rng =
                state.lock().unwrap_or_else(|poison| poison.into_inner());
            rng.0 = (seed as i64) as u64;
            Ok(())
        })?,
    )?;
    Ok(())
}

fn lua_int_arg(value: &LuaValue, index: usize) -> mlua::Result<i64> {
    match *value {
        LuaValue::Integer(n) => Ok(n),
        LuaValue::Number(n) if n.is_finite() => Ok(n.trunc() as i64),
        _ => Err(mlua::Error::runtime(format!(
            "bad argument #{index} to 'random' (number expected)"
        ))),
    }
}

/// Monotonic time source used by [`BudgetGuard`].
pub trait Clock: Send + Sync {
    /// Elapsed monotonic time since an arbitrary fixed origin.
    fn now(&self) -> Duration;
}

/// Default [`Clock`] backed by [`std::time::Instant`].
pub struct MonotonicClock {
    origin: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }
}

/// Why a [`BudgetGuard`] tripped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TripReason {
    Timeout,
    Instructions,
    Cancelled,
}

const TRIP_NONE: u8 = 0;
const TRIP_TIMEOUT: u8 = 1;
const TRIP_INSTRUCTIONS: u8 = 2;
const TRIP_CANCELLED: u8 = 3;
const TRIP_EXITED: u8 = 4;

fn trip_to_u8(reason: TripReason) -> u8 {
    match reason {
        TripReason::Timeout => TRIP_TIMEOUT,
        TripReason::Instructions => TRIP_INSTRUCTIONS,
        TripReason::Cancelled => TRIP_CANCELLED,
    }
}

fn trip_from_u8(code: u8) -> Option<TripReason> {
    match code {
        TRIP_TIMEOUT => Some(TripReason::Timeout),
        TRIP_INSTRUCTIONS => Some(TripReason::Instructions),
        TRIP_CANCELLED => Some(TripReason::Cancelled),
        _ => None,
    }
}

/// Resource limits armed for one VM evaluation window.
#[derive(Debug, Clone, Default)]
pub struct Budget {
    /// Wall-clock time limit for the armed window.
    pub timeout: Option<Duration>,
    /// Maximum interrupt checkpoints (ticks) allowed in the armed window.
    pub instructions: Option<u64>,
    /// Optional external cancellation signal.
    pub cancel: Option<CancellationToken>,
}

struct Window {
    deadline: Option<Duration>,
    timeout_ms: u128,
    cancel: Option<CancellationToken>,
}

/// Sticky, `pcall`-proof VM interrupt budget guard.
///
/// Once armed via [`Self::arm`], [`Self::check`] enforces:
/// - instruction tick limits on every interrupt checkpoint (lock-free atomic),
/// - cancellation and wall-clock deadlines every [`CLOCK_EVERY`] ticks.
///
/// Once tripped, every subsequent interrupt tick continues to fail until
/// [`Self::disarm`] is called, preventing Luau `pcall` / `coroutine.resume`
/// from swallowing or escaping a timeout, instruction limit, or cancellation.
pub struct BudgetGuard {
    clock: Arc<dyn Clock>,
    active: AtomicBool,
    tripped: AtomicU8,
    ticks: AtomicU64,
    instruction_limit: AtomicU64,
    window: Mutex<Option<Window>>,
}

impl Default for BudgetGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl BudgetGuard {
    /// Creates a disarmed guard using [`MonotonicClock`].
    pub fn new() -> Self {
        Self::with_clock(Arc::new(MonotonicClock::new()))
    }

    /// Creates a disarmed guard using a custom [`Clock`].
    pub fn with_clock(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            active: AtomicBool::new(false),
            tripped: AtomicU8::new(TRIP_NONE),
            ticks: AtomicU64::new(0),
            instruction_limit: AtomicU64::new(u64::MAX),
            window: Mutex::new(None),
        }
    }

    /// Installs this guard as the VM's interrupt callback.
    pub fn install(self: &Arc<Self>, lua: &Lua) {
        let watched = Arc::clone(self);
        lua.set_interrupt(move |_| watched.check());
    }

    /// Arms the guard for a new evaluation window with `budget`.
    pub fn arm(&self, budget: Budget) {
        let deadline = budget
            .timeout
            .map(|limit| self.clock.now().saturating_add(limit));
        let timeout_ms = budget.timeout.map_or(0, |limit| limit.as_millis());
        *self.window.lock().unwrap_or_else(|e| e.into_inner()) = Some(Window {
            deadline,
            timeout_ms,
            cancel: budget.cancel,
        });
        self.ticks.store(0, Ordering::Relaxed);
        self.instruction_limit
            .store(budget.instructions.unwrap_or(u64::MAX), Ordering::Relaxed);
        self.tripped.store(TRIP_NONE, Ordering::Release);
        self.active.store(true, Ordering::Release);
    }

    /// Disarms the guard and returns why it tripped during the window, if any.
    pub fn disarm(&self) -> Option<TripReason> {
        self.active.store(false, Ordering::Release);
        let tripped =
            trip_from_u8(self.tripped.swap(TRIP_NONE, Ordering::AcqRel));
        self.instruction_limit.store(u64::MAX, Ordering::Relaxed);
        *self.window.lock().unwrap_or_else(|e| e.into_inner()) = None;
        tripped
    }

    /// Externally trips the guard (first trip wins).
    pub fn trip(&self, reason: TripReason) {
        let _ = self.tripped.compare_exchange(
            TRIP_NONE,
            trip_to_u8(reason),
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Marks the guard as stopped by an explicit `exit()` (first stop wins).
    pub fn exit(&self) {
        let _ = self.tripped.compare_exchange(
            TRIP_NONE,
            TRIP_EXITED,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Whether the guard stopped via [`Self::exit`].
    pub fn is_exited(&self) -> bool {
        self.tripped.load(Ordering::Acquire) == TRIP_EXITED
    }

    /// Whether the guard has tripped or exited.
    pub fn is_stopped(&self) -> bool {
        self.tripped.load(Ordering::Acquire) != TRIP_NONE
    }

    /// Returns the current sticky trip reason, if tripped.
    pub fn tripped(&self) -> Option<TripReason> {
        trip_from_u8(self.tripped.load(Ordering::Acquire))
    }

    /// Returns the number of interrupt ticks observed in the current window.
    pub fn ticks(&self) -> u64 {
        self.ticks.load(Ordering::Relaxed)
    }

    fn timeout_ms(&self) -> u128 {
        self.window
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map_or(0, |w| w.timeout_ms)
    }

    fn error_for(&self, reason: TripReason) -> mlua::Error {
        match reason {
            TripReason::Timeout => mlua::Error::runtime(format!(
                "it ran past its {} ms",
                self.timeout_ms()
            )),
            TripReason::Instructions => {
                mlua::Error::runtime("instruction limit exceeded")
            }
            TripReason::Cancelled => mlua::Error::runtime("it was cancelled"),
        }
    }

    /// Evaluates one VM interrupt tick against the armed budget.
    pub fn check(&self) -> mlua::Result<VmState> {
        if !self.active.load(Ordering::Acquire) {
            return Ok(VmState::Continue);
        }
        // Once tripped or exited, keep failing on every interrupt tick so
        // `pcall` inside Luau can never clear or escape the stop signal.
        let code = self.tripped.load(Ordering::Acquire);
        if code == TRIP_EXITED {
            return Err(mlua::Error::runtime("exit"));
        }
        if let Some(reason) = trip_from_u8(code) {
            return Err(self.error_for(reason));
        }
        let tick = self.ticks.fetch_add(1, Ordering::Relaxed);
        if tick >= self.instruction_limit.load(Ordering::Relaxed) {
            self.trip(TripReason::Instructions);
            return Err(self.error_for(TripReason::Instructions));
        }
        if !tick.is_multiple_of(CLOCK_EVERY) {
            return Ok(VmState::Continue);
        }
        let window = self.window.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ref w) = *window {
            if w.cancel
                .as_ref()
                .is_some_and(CancellationToken::is_cancelled)
            {
                self.trip(TripReason::Cancelled);
                return Err(mlua::Error::runtime("it was cancelled"));
            }
            if w.deadline.is_some_and(|at| self.clock.now() >= at) {
                let ms = w.timeout_ms;
                self.trip(TripReason::Timeout);
                return Err(mlua::Error::runtime(format!(
                    "it ran past its {ms} ms"
                )));
            }
        }
        Ok(VmState::Continue)
    }
}

/// Loads a Luau chunk from precompiled `bytecode` (binary mode) when available,
/// falling back to `source` (text mode) so syntax errors preserve exact source
/// locations.
pub fn load_chunk(
    lua: &Lua,
    source: &str,
    bytecode: Option<&[u8]>,
    chunk_name: &str,
    env: Option<Table>,
) -> mlua::Result<Function> {
    let chunk = match bytecode {
        Some(bytes) => lua.load(bytes).set_mode(ChunkMode::Binary),
        None => lua.load(source).set_mode(ChunkMode::Text),
    }
    .set_name(chunk_name);
    let chunk = match env {
        Some(table) => chunk.set_environment(table),
        None => chunk,
    };
    chunk.into_function()
}

/// A module source entry registered with [`install_require`].
#[derive(Debug, Clone)]
pub struct ModuleEntry {
    /// Luau source text.
    pub source: String,
    /// Chunk name shown in stack traces (e.g. `"=module:foo@<sha256>"`).
    pub chunk_name: String,
    /// Optional content digest used to look up/store compiled bytecode in
    /// [`crate::bytecode::compile_module`] when `bytecode` is `None`.
    pub version: Option<String>,
    /// Optional precompiled Luau bytecode.
    pub bytecode: Option<Arc<[u8]>>,
}

impl ModuleEntry {
    /// Builds a [`ModuleEntry`] from a content-addressed [`Definition`].
    pub fn from_definition(definition: &Definition) -> Self {
        Self {
            source: definition.source().to_owned(),
            chunk_name: format!(
                "=module:{}@{}",
                definition.name(),
                definition.version()
            ),
            version: Some(definition.version().to_owned()),
            bytecode: None,
        }
    }

    /// Builds a [`ModuleEntry`] from plain source text.
    pub fn from_source(name: &str, source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            chunk_name: format!("=module:{name}"),
            version: None,
            bytecode: None,
        }
    }

    /// Overrides the chunk name shown in stack traces.
    pub fn with_chunk_name(mut self, chunk_name: impl Into<String>) -> Self {
        self.chunk_name = chunk_name.into();
        self
    }

    /// Attaches precompiled bytecode for this module.
    pub fn with_bytecode(mut self, bytecode: Option<Arc<[u8]>>) -> Self {
        self.bytecode = bytecode;
        self
    }
}

/// Optional per-module environment hook called immediately before evaluating a
/// module chunk. Returning `Ok(Some(table))` evaluates the module inside that
/// environment; returning `Ok(None)` uses the VM's default globals.
pub type ModuleEnvHook =
    Box<dyn Fn(&Lua, &str) -> mlua::Result<Option<Table>> + Send + Sync>;

/// Options controlling [`install_require`].
#[derive(Default)]
pub struct RequireOptions {
    /// Optional per-module environment hook.
    pub env_hook: Option<ModuleEnvHook>,
}

struct LoadingGuard<'a> {
    loading: &'a Mutex<Vec<String>>,
    name: String,
}

impl Drop for LoadingGuard<'_> {
    fn drop(&mut self) {
        let mut stack = self.loading.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = stack.iter().rposition(|item| item == &self.name) {
            stack.remove(pos);
        }
    }
}

/// Normalizes standard Luau require paths (`@heiko` and `./sibling`) to
/// Heiko's flat virtual module keys (`heiko` and `sibling`) so standard
/// `.luaurc` + `luau-lsp` resolution works out of the box in any editor,
/// while preserving rejection of path traversal (`../`) and nested paths.
pub fn normalize_module_name(name: &str) -> &str {
    if name == "@heiko" {
        return "heiko";
    }
    if let Some(rest) = name.strip_prefix("./")
        && !rest.is_empty()
        && !rest.contains('/')
        && !rest.contains('\\')
        && rest != "."
        && rest != ".."
    {
        return rest;
    }
    name
}

/// Installs a sandboxed `require(name)` global over `modules`.
///
/// Each module is evaluated at most once and cached in a Lua table; circular
/// `require` chains are rejected cleanly. Modules with precompiled bytecode or
/// a content `version` are loaded in binary mode with automatic fallback to
/// text mode so syntax errors still report exact source locations.
pub fn install_require(
    lua: &Lua,
    modules: BTreeMap<String, ModuleEntry>,
    options: RequireOptions,
) -> mlua::Result<()> {
    let loaded = lua.create_table()?;
    let loading: Mutex<Vec<String>> = Mutex::default();
    let require = lua.create_function(move |lua, raw_name: String| {
        let name = normalize_module_name(&raw_name).to_owned();
        if let Some(value) =
            loaded.raw_get::<Option<LuaValue>>(name.as_str())?
        {
            return Ok(value);
        }
        let Some(entry) = modules.get(&name) else {
            return Err(mlua::Error::runtime(format!("no module {raw_name}")));
        };
        {
            let mut stack = loading.lock().unwrap_or_else(|e| e.into_inner());
            if stack.iter().any(|active| active == &name) {
                return Err(mlua::Error::runtime(format!(
                    "circular require of module {name}"
                )));
            }
            stack.push(name.clone());
        }
        let _guard = LoadingGuard {
            loading: &loading,
            name: name.clone(),
        };
        let env = match options.env_hook.as_ref() {
            Some(hook) => hook(lua, &name)?,
            None => None,
        };
        let bytecode = entry.bytecode.clone().or_else(|| {
            entry
                .version
                .as_deref()
                .and_then(|v| crate::bytecode::compile_module(v, &entry.source))
        });
        let func = load_chunk(
            lua,
            &entry.source,
            bytecode.as_deref(),
            &entry.chunk_name,
            env,
        )?;
        let value: LuaValue = func.call(())?;
        loaded.raw_set(name.as_str(), value.clone())?;
        Ok(value)
    })?;
    lua.globals().set("require", require)
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicU64;

    use super::*;

    struct FakeClock {
        ms: AtomicU64,
    }

    impl FakeClock {
        fn new(ms: u64) -> Self {
            Self {
                ms: AtomicU64::new(ms),
            }
        }

        fn advance(&self, ms: u64) {
            self.ms.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for FakeClock {
        fn now(&self) -> Duration {
            Duration::from_millis(self.ms.load(Ordering::SeqCst))
        }
    }

    #[test]
    fn vm_config_is_deterministic_by_default_and_applies_deny_list() {
        let lua = VmConfig::new()
            .deny_global("print")
            .build()
            .expect("vm builds");

        let ok: bool = lua
            .load(
                "return os.time == nil and os.clock == nil and os.date == nil \
                 and math.random == nil and math.randomseed == nil \
                 and require == nil and print == nil and math.abs(-3) == 3",
            )
            .eval()
            .expect("eval");
        assert!(ok);
    }

    #[test]
    fn vm_config_with_clock_injects_deterministic_os_clock() {
        let clock = Arc::new(FakeClock::new(1_250));
        let lua = VmConfig::new()
            .with_clock(Arc::clone(&clock) as Arc<dyn Clock>)
            .build()
            .expect("vm builds");

        let (t0, no_wall): (f64, bool) = lua
            .load("return os.clock(), os.time == nil and os.date == nil")
            .eval()
            .expect("eval");
        assert_eq!(t0, 1.25);
        assert!(no_wall);

        clock.advance(500);
        let t1: f64 = lua.load("return os.clock()").eval().expect("eval");
        assert_eq!(t1, 1.75);
    }

    #[test]
    fn vm_config_with_rng_seed_is_reproducible_and_respects_bounds() {
        let script = r#"
            local a = math.random()
            local b = math.random(10)
            local c = math.random(-5, 5)
            math.randomseed(42)
            local d = math.random(1000)
            math.randomseed(42)
            local e = math.random(1000)
            local bad1 = pcall(math.random, 0)
            local bad2 = pcall(math.random, 5, 3)
            return a, b, c, d, e, bad1, bad2
        "#;

        let run = |seed: u64| {
            let lua = VmConfig::new()
                .with_rng_seed(seed)
                .build()
                .expect("vm builds");
            lua.load(script)
                .eval::<(f64, i64, i64, i64, i64, bool, bool)>()
                .expect("eval")
        };

        let first = run(99);
        let second = run(99);
        assert_eq!(first, second);
        assert!((0.0..1.0).contains(&first.0));
        assert!((1..=10).contains(&first.1));
        assert!((-5..=5).contains(&first.2));
        assert_eq!(first.3, first.4);
        assert!(!first.5);
        assert!(!first.6);
    }

    #[test]
    fn vm_config_tostring_strips_pointer_addresses_and_keeps_metamethods() {
        let lua = VmConfig::new().build().expect("vm builds");
        let (tbl, func, prim, custom, locked): (
            String,
            String,
            String,
            String,
            String,
        ) = lua
            .load(
                r#"
                local custom = setmetatable({}, {
                    __tostring = function() return "custom-repr" end,
                })
                local locked = setmetatable({}, {
                    __metatable = "locked",
                    __tostring = function() return "locked-repr" end,
                })
                return tostring({}), tostring(function() end),
                    tostring(42), tostring(custom), tostring(locked)
                "#,
            )
            .eval()
            .expect("eval");
        assert_eq!(tbl, "table");
        assert_eq!(func, "function");
        assert_eq!(prim, "42");
        assert_eq!(custom, "custom-repr");
        assert_eq!(locked, "locked-repr");
    }

    #[test]
    fn vm_config_pairs_iterates_in_deterministic_sorted_order() {
        let lua = VmConfig::new().build().expect("vm builds");
        let (order_a, order_b, after_delete): (String, String, String) = lua
            .load(
                r#"
                local function collect(t)
                    local out = {}
                    for k, v in pairs(t) do
                        table.insert(out, tostring(k) .. "=" .. tostring(v))
                    end
                    return table.concat(out, ",")
                end
                local a = { z = 1, a = 2, m = 3 }
                a[10] = "ten"
                a[2] = "two"
                local b = {}
                b[2] = "two"
                b.m = 3
                b[10] = "ten"
                b.a = 2
                b.z = 1

                local mut = { c = 3, a = 1, b = 2 }
                local seen = {}
                for k, v in pairs(mut) do
                    if k == "a" then mut.b = nil end
                    table.insert(seen, k .. "=" .. tostring(v))
                end
                return collect(a), collect(b), table.concat(seen, ",")
                "#,
            )
            .eval()
            .expect("eval");
        assert_eq!(order_a, "2=two,10=ten,a=2,m=3,z=1");
        assert_eq!(order_b, order_a);
        assert_eq!(after_delete, "a=1,c=3");
    }

    #[test]
    fn budget_guard_enforces_instructions_and_is_pcall_proof() {
        let lua = VmConfig::new().build().expect("vm builds");
        let guard = Arc::new(BudgetGuard::new());
        guard.install(&lua);

        guard.arm(Budget {
            instructions: Some(50),
            ..Budget::default()
        });
        // Even if Luau wraps the loop in pcall, the sticky trip flag must keep
        // tripping so Luau cannot swallow or escape the budget.
        let res: mlua::Result<()> = lua
            .load(
                "local ok = pcall(function() while true do end end)\n\
                 while true do end",
            )
            .exec();
        let reason = guard.disarm();
        assert!(res.is_err());
        assert_eq!(reason, Some(TripReason::Instructions));
    }

    #[test]
    fn budget_guard_uses_injectable_clock_and_cancel_token() {
        let clock = Arc::new(FakeClock::new(100));
        let guard = Arc::new(BudgetGuard::with_clock(
            Arc::clone(&clock) as Arc<dyn Clock>
        ));
        let cancel = CancellationToken::new();

        guard.arm(Budget {
            timeout: Some(Duration::from_millis(50)),
            instructions: None,
            cancel: Some(cancel.clone()),
        });
        assert!(guard.check().is_ok()); // tick 0: now=100 < 150
        clock.advance(50); // now=150 == deadline
        for _ in 1..CLOCK_EVERY {
            assert!(guard.check().is_ok());
        }
        assert!(guard.check().is_err()); // tick 256: hits deadline
        assert_eq!(guard.disarm(), Some(TripReason::Timeout));

        // Cancellation trips cleanly.
        guard.arm(Budget {
            timeout: Some(Duration::from_secs(60)),
            instructions: None,
            cancel: Some(cancel.clone()),
        });
        cancel.cancel();
        assert!(guard.check().is_err()); // tick 0 checks cancel immediately
        assert_eq!(guard.disarm(), Some(TripReason::Cancelled));
    }

    #[test]
    fn normalize_module_name_supports_luau_lsp_aliases_and_relative_siblings() {
        assert_eq!(normalize_module_name("@heiko"), "heiko");
        assert_eq!(normalize_module_name("./ui-kit"), "ui-kit");
        assert_eq!(normalize_module_name("heiko"), "heiko");
        assert_eq!(normalize_module_name("ui-kit"), "ui-kit");
        // Path traversal and nested paths stay unnormalized so they are rejected.
        assert_eq!(
            normalize_module_name("../../private.luau"),
            "../../private.luau"
        );
        assert_eq!(normalize_module_name("./sub/mod"), "./sub/mod");
        assert_eq!(normalize_module_name("./.."), "./..");
    }

    #[test]
    fn install_require_caches_detects_cycles_and_supports_env_hook() {
        let mut modules = BTreeMap::new();
        modules.insert(
            "counter".into(),
            ModuleEntry::from_source(
                "counter",
                "return { injected = custom_val, id = {} }",
            ),
        );
        modules.insert(
            "a".into(),
            ModuleEntry::from_source("a", "return require('b')"),
        );
        modules.insert(
            "b".into(),
            ModuleEntry::from_source("b", "return require('a')"),
        );

        let lua = VmConfig::new()
            .build_with(|lua| {
                install_require(
                    lua,
                    modules,
                    RequireOptions {
                        env_hook: Some(Box::new(|lua, name| {
                            if name == "counter" {
                                let env = lua.create_table()?;
                                env.set("custom_val", 77)?;
                                return Ok(Some(env));
                            }
                            Ok(None)
                        })),
                    },
                )
            })
            .expect("vm builds");

        let (val, same): (i64, bool) = lua
            .load(
                "local c1 = require('counter')\n\
                 local c2 = require('counter')\n\
                 return c1.injected, c1.id == c2.id",
            )
            .eval()
            .expect("eval");
        assert_eq!(val, 77);
        assert!(same, "module must be cached across requires");

        let cycle_err = lua
            .load("return require('a')")
            .eval::<LuaValue>()
            .expect_err("cycle must fail");
        assert!(
            cycle_err.to_string().contains("circular require"),
            "unexpected cycle error: {cycle_err}"
        );
    }
}
