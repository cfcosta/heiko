//! Runs approved client modules in an isolated Luau VM.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, OnceLock},
};

use heiko_luau::{
    bytecode::{BytecodeCache, compile},
    vm::{
        ModuleEntry,
        MonotonicClock,
        RequireOptions,
        VmConfig,
        install_require,
    },
};
use heiko_ui_client::{ApiVersion, PackageId};
use mlua::{
    Error,
    FromLua,
    Function,
    Lua,
    LuaSerdeExt,
    Result,
    StdLib,
    Table,
    Value,
};

mod budget;
pub mod bundle;
pub mod contributions;
pub mod imports;
pub mod root;
pub use budget::{Cancellation, Failure, FailureKind, Limits, Phase};
pub use heiko_luau::vm::Clock;

/// Returns the bundled v1 client SDK source text.
fn v1_sdk_source() -> &'static str {
    const ROLE: &str = include_str!("sdk.luau");
    static SOURCE: [u8; heiko_ui_client::luau_sdk::PURE.len() + ROLE.len()] =
        heiko_ui_client::luau_sdk::with_prelude(ROLE);
    std::str::from_utf8(&SOURCE).expect("the client SDK is UTF-8")
}

/// Returns precompiled Luau bytecode for the bundled v1 client SDK, compiled
/// once per process.
fn v1_sdk_bytecode() -> Arc<[u8]> {
    static BYTECODE: OnceLock<Arc<[u8]>> = OnceLock::new();
    Arc::clone(BYTECODE.get_or_init(|| {
        compile(v1_sdk_source())
            .expect("the bundled client SDK compiles to Luau bytecode")
    }))
}

pub(crate) fn v1_bytecode_cache() -> BytecodeCache {
    let cache = BytecodeCache::new();
    cache.insert_precompiled("heiko", v1_sdk_bytecode());
    cache
}

/// Sources already selected for one client bundle and its local SDK.
#[derive(Clone)]
pub struct Program {
    pub package: PackageId,
    pub api: ApiVersion,
    pub modules: Arc<BTreeMap<String, String>>,
    pub sdk: String,
    bytecode: Arc<BytecodeCache>,
}

impl Program {
    pub fn v1(package: PackageId, modules: BTreeMap<String, String>) -> Self {
        Self::v1_with_bytecode(package, modules, Arc::new(v1_bytecode_cache()))
    }

    pub(crate) fn v1_with_bytecode(
        package: PackageId,
        modules: BTreeMap<String, String>,
        bytecode: Arc<BytecodeCache>,
    ) -> Self {
        Self {
            package,
            api: ApiVersion::V1,
            modules: Arc::new(modules),
            sdk: v1_sdk_source().to_owned(),
            bytecode,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_sdk(
        package: PackageId,
        modules: BTreeMap<String, String>,
        sdk: String,
    ) -> Self {
        Self {
            package,
            api: ApiVersion::V1,
            modules: Arc::new(modules),
            sdk,
            bytecode: Arc::new(BytecodeCache::new()),
        }
    }

    /// Precompiles the SDK and every module in this program into cached Luau
    /// bytecode so subsequent `require()` calls and VM restarts load binary
    /// chunks without parsing Luau source text.
    pub fn precompile(&self) {
        let _ = self.bytecode.get_or_compile("heiko", &self.sdk);
        for (name, source) in self.modules.iter() {
            let _ = self.bytecode.get_or_compile(name, source);
        }
    }
}

/// A new VM owns its globals and module cache.
pub struct ClientVm {
    lua: Lua,
    package: PackageId,
}

impl ClientVm {
    pub fn new(program: Program) -> std::result::Result<Self, Failure> {
        Self::with_limits(
            program,
            Limits::default(),
            Arc::new(MonotonicClock::new()),
        )
    }

    fn with_limits(
        program: Program,
        limits: Limits,
        clock: Arc<dyn Clock>,
    ) -> std::result::Result<Self, Failure> {
        let package = program.package.clone();
        Self::build(program, limits, clock)
            .map_err(|error| budget::initialization_failure(package, error))
    }

    fn build(
        program: Program,
        limits: Limits,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let ApiVersion::V1 = program.api;
        if limits.memory_bytes == 0 {
            return Err(Error::runtime("a client VM requires a memory limit"));
        }
        let mut modules = BTreeMap::new();
        let mut known = BTreeSet::new();
        modules.insert(
            "heiko".to_owned(),
            ModuleEntry::from_source("heiko", program.sdk.clone())
                .with_chunk_name("=src/heiko.luau")
                .with_bytecode(
                    program.bytecode.get_or_compile("heiko", &program.sdk),
                ),
        );
        known.insert("heiko".to_owned());
        for (name, source) in program.modules.iter() {
            if !client_module_name(name) {
                return Err(Error::runtime(format!(
                    "invalid client module name {name:?}"
                )));
            }
            modules.insert(
                name.clone(),
                ModuleEntry::from_source(name, source.clone())
                    .with_chunk_name(format!("=src/{name}.luau"))
                    .with_bytecode(
                        program.bytecode.get_or_compile(name, source),
                    ),
            );
            known.insert(name.clone());
        }

        let lua = VmConfig::new()
            .with_stdlib(
                StdLib::TABLE
                    | StdLib::STRING
                    | StdLib::UTF8
                    | StdLib::MATH
                    | StdLib::BIT,
            )
            .deny_global("debug")
            .deny_global("print")
            .deny_global("warn")
            .deny_global("xpcall")
            .with_memory_limit(Some(limits.memory_bytes))
            .with_sandbox(true)
            .build_with(|lua| {
                install_require(lua, modules, RequireOptions::default())?;
                let inner: Function = lua.globals().raw_get("require")?;
                lua.globals().raw_set(
                    "require",
                    lua.create_function(move |lua, name: String| {
                        if !known.contains(&name) {
                            return inner.call::<Value>(name.as_str());
                        }
                        budget::entering_import(lua, &name);
                        let result = inner.call::<Value>(name.as_str());
                        budget::leaving_import(lua, &result);
                        result
                    })?,
                )?;
                lua.globals().raw_set(
                    "array",
                    lua.create_function(|lua, table: Table| {
                        table.set_metatable(Some(lua.array_metatable()))?;
                        Ok(table)
                    })?,
                )?;
                budget::install(lua, limits, clock)?;
                Ok(())
            })?;
        Ok(Self {
            lua,
            package: program.package,
        })
    }

    /// Loads a module once and reads a string without returning an executable value.
    pub fn load_string(
        &mut self,
        name: &str,
        cancellation: Cancellation,
    ) -> std::result::Result<String, Failure> {
        self.load(name, cancellation)
    }

    fn load<T: FromLua>(
        &mut self,
        name: &str,
        cancellation: Cancellation,
    ) -> std::result::Result<T, Failure> {
        self.evaluate(
            &format!("src/{name}.luau"),
            Phase::Load,
            cancellation,
            |lua| T::from_lua(require(lua, name)?, lua),
        )
    }

    pub(crate) fn evaluate<T>(
        &mut self,
        source: &str,
        phase: Phase,
        cancellation: Cancellation,
        run: impl FnOnce(&Lua) -> Result<T>,
    ) -> std::result::Result<T, Failure> {
        budget::evaluate(
            &self.lua,
            &self.package,
            source,
            phase,
            cancellation,
            run,
        )
    }
}

fn client_module_name(name: &str) -> bool {
    module_name(name)
        && !matches!(name, "heiko" | "plugin" | "agent")
        && !name.starts_with("heiko_")
}

fn module_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
        })
}

pub(crate) fn require(lua: &Lua, name: &str) -> Result<Value> {
    let func: Function = lua.globals().get("require")?;
    func.call(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(formatter: &str, entry: &str) -> Program {
        Program::with_sdk(
            PackageId::new("fixture"),
            BTreeMap::from([
                ("client".into(), entry.into()),
                ("left".into(), "return require('formatter')".into()),
                ("right".into(), "return require('formatter')".into()),
                ("formatter".into(), formatter.into()),
            ]),
            "return table.freeze({ api = 1 })".into(),
        )
    }

    #[test]
    fn client_vm_strips_non_deterministic_globals() {
        let program = fixture(
            "return ''",
            "if os ~= nil or math.random ~= nil or math.randomseed ~= nil then error('non-deterministic') end\nreturn 'pure'",
        );
        let mut vm = ClientVm::new(program).expect("vm builds");
        let out = vm
            .load_string("client", Cancellation::default())
            .expect("client loads cleanly");
        assert_eq!(out, "pure");
    }

    #[test]
    fn client_pure_sdk_produces_a_plan_with_only_the_closed_sdk() {
        use heiko_ui_client::plan::{Limits, Node, Plan};

        let source = r#"
local heiko = require("heiko")
for _, name in ipairs({"actor", "store", "test", "http", "network", "command", "files"}) do
    assert(heiko[name] == nil, name)
end
assert(os == nil and io == nil)
return heiko.ui.stack({heiko.ui.row({"ready", heiko.ui.badge(2, true)}), heiko.ui.stack()})
"#;
        let mut vm = ClientVm::new(Program::v1(
            PackageId::new("layout"),
            BTreeMap::from([("client".to_owned(), source.to_owned())]),
        ))
        .unwrap();
        let plan = vm
            .evaluate(
                "src/client.luau",
                Phase::View,
                Cancellation::default(),
                |lua| {
                    let root: Node = lua.from_value(require(lua, "client")?)?;
                    Plan::new(root, Limits::default()).map_err(Error::external)
                },
            )
            .unwrap();
        let Node::Stack { children, .. } = plan.root() else {
            panic!("stack")
        };
        assert!(
            matches!(&children[0], Node::Row { children, .. } if matches!(&children[1], Node::Badge { text, hot: true, .. } if text == "2"))
        );
        assert!(
            matches!(&children[1], Node::Stack { children, .. } if children.is_empty())
        );
    }

    #[test]
    fn client_vm_imports_caches_are_private() {
        let entry = r#"
local left = require("left")
local right = require("right")
assert(rawequal(left, right))
assert(rawequal(left, require("formatter")))
assert(require("heiko").api == 1)
left.calls += 1
assert(left.calls == 1)
return left.label
"#;
        let mut a =
            ClientVm::new(fixture("return { calls = 0, label = 'A' }", entry))
                .unwrap();
        let mut b =
            ClientVm::new(fixture("return { calls = 0, label = 'B' }", entry))
                .unwrap();
        assert_eq!(
            a.load_string("client", Cancellation::default()).unwrap(),
            "A"
        );
        assert_eq!(
            b.load_string("client", Cancellation::default()).unwrap(),
            "B"
        );
        assert_eq!(
            a.load_string("client", Cancellation::default()).unwrap(),
            "A"
        );
    }

    #[test]
    fn client_vm_imports_have_no_host_or_disk_fallback() {
        for (entry, denied) in [
            ("return require('missing')", "missing"),
            ("return require('plugin')", "plugin"),
            ("return require('test-helper')", "test-helper"),
            ("return require('../../private.luau')", "../../private.luau"),
            (
                "return require('heiko').store.read()",
                "index nil with 'read'",
            ),
        ] {
            let mut vm = ClientVm::new(fixture("return {}", entry)).unwrap();
            let error = vm
                .load::<Value>("client", Cancellation::default())
                .unwrap_err()
                .to_string();
            assert!(error.contains("src/client.luau:1"), "{error}");
            assert!(error.contains(denied), "{error}");
            let mut fresh =
                ClientVm::new(fixture("return {}", "return 'ready'")).unwrap();
            assert_eq!(
                fresh
                    .load_string("client", Cancellation::default())
                    .unwrap(),
                "ready"
            );
        }
    }

    #[test]
    fn bytecode_cache_reuses_compiled_chunks_across_vms_and_preserves_errors() {
        let program = Program::v1(
            PackageId::new("cached"),
            BTreeMap::from([
                (
                    "client".to_owned(),
                    "local h = require('heiko')\nlocal helper = require('helper')\nreturn helper.label .. ':' .. tostring(type(h.ui.text))\n"
                        .to_owned(),
                ),
                (
                    "helper".to_owned(),
                    "return { label = 'compiled' }".to_owned(),
                ),
                (
                    "boom".to_owned(),
                    "local function fail()\n    error('kaboom')\nend\nfail()\n"
                        .to_owned(),
                ),
                ("broken".to_owned(), "local =".to_owned()),
            ]),
        );

        assert!(program.bytecode.get("client").is_none());
        let mut first = ClientVm::new(program.clone()).unwrap();
        assert_eq!(
            first
                .load_string("client", Cancellation::default())
                .unwrap(),
            "compiled:function"
        );
        let client_bc = program
            .bytecode
            .get("client")
            .expect("client bytecode cached after first VM");
        let helper_bc = program
            .bytecode
            .get("helper")
            .expect("helper bytecode cached after first VM");

        // A restarted VM reuses the exact same Arc<[u8]> bytecode buffers.
        let mut second = ClientVm::new(program.clone()).unwrap();
        assert_eq!(
            second
                .load_string("client", Cancellation::default())
                .unwrap(),
            "compiled:function"
        );
        assert!(Arc::ptr_eq(
            &client_bc,
            &program.bytecode.get("client").unwrap()
        ));
        assert!(Arc::ptr_eq(
            &helper_bc,
            &program.bytecode.get("helper").unwrap()
        ));

        // Runtime errors from binary chunks preserve chunk name and line number.
        let runtime_err = second
            .load::<Value>("boom", Cancellation::default())
            .unwrap_err()
            .to_string();
        assert!(
            runtime_err.contains("src/boom.luau:2"),
            "expected chunk name and line in runtime error: {runtime_err}"
        );
        assert!(runtime_err.contains("kaboom"), "{runtime_err}");

        // Syntax errors fall back to ChunkMode::Text and report the exact error.
        let syntax_err = second
            .load::<Value>("broken", Cancellation::default())
            .unwrap_err()
            .to_string();
        assert!(
            syntax_err.contains("src/broken.luau:1"),
            "expected chunk name and line in syntax error: {syntax_err}"
        );
        assert!(program.bytecode.get("broken").is_none());
    }

    #[test]
    fn precompile_populates_module_bytecode_before_first_vm() {
        let program = Program::v1(
            PackageId::new("precompiled"),
            BTreeMap::from([(
                "client".to_owned(),
                "return 'precompiled'".to_owned(),
            )]),
        );
        assert!(program.bytecode.get("client").is_none());
        program.precompile();
        let precompiled = program
            .bytecode
            .get("client")
            .expect("precompile populated bytecode");
        let mut vm = ClientVm::new(program.clone()).unwrap();
        assert_eq!(
            vm.load_string("client", Cancellation::default()).unwrap(),
            "precompiled"
        );
        assert!(Arc::ptr_eq(
            &precompiled,
            &program.bytecode.get("client").unwrap()
        ));
    }

    #[test]
    fn sdk_settings_reads_merges_and_builds_patch_and_reset_actions() {
        let program = Program::v1(
            PackageId::new("settings-sdk-test"),
            BTreeMap::from([(
                "client".to_owned(),
                r#"
                local heiko = require("heiko")
                local window = {
                    state = {
                        settings_store = {
                            global = {
                                app = { density = "normal", wake_lines = 96 },
                            },
                            projects = {
                                alpha = {
                                    app = { wake_lines = 160 },
                                },
                            },
                        },
                    },
                }
                assert(heiko.settings.get(window, "app", "density") == "normal")
                assert(heiko.settings.get(window, "app", "wake_lines") == 96)
                assert(heiko.settings.get(window, "app", "wake_lines", 0, "alpha") == 160)
                assert(heiko.settings.get(window, "app", "missing", "fallback") == "fallback")
                local set_act = heiko.settings.set("app", { density = "compact" }, "alpha")
                assert(set_act.kind == "settings_patch")
                assert(set_act.namespace == "app")
                assert(set_act.project == "alpha")
                assert(set_act.patch.density == "compact")
                local reset_act = heiko.settings.reset("app", "wake_lines", "alpha")
                assert(reset_act.kind == "settings_patch")
                assert(reset_act.unset[1] == "wake_lines")
                return "ok"
                "#
                .to_owned(),
            )]),
        );
        let mut vm = ClientVm::new(program).unwrap();
        assert_eq!(
            vm.load_string("client", Cancellation::default()).unwrap(),
            "ok"
        );
    }

    #[test]
    fn sdk_strict_bytecode_compiles_and_runs_machine_and_layout() {
        assert!(!v1_sdk_bytecode().is_empty());
        let program = Program::v1(
            PackageId::new("strict-sdk-test"),
            BTreeMap::from([(
                "client".to_owned(),
                r#"
                local heiko = require("heiko")
                local m = heiko.machine({
                    states = {
                        idle = { "count" },
                        done = { "count", "note?" },
                    },
                    initial = { state = "idle", count = 0 },
                    effects = { "notify" },
                    on = {
                        finish = {
                            idle = function(s, ev)
                                return { state = "done", count = s.count + 1, note = ev.note }, { "notify" }
                            end,
                        },
                    },
                })
                local next_state, effects = m:step(nil, { event = "finish", note = "hi" })
                assert(m:is(next_state, "done"))
                assert(next_state.count == 1)
                assert(next_state.note == "hi")
                assert(#effects == 1 and effects[1] == "notify")
                local layout = heiko.ui.dependency_layout(
                    { "a", "b" },
                    function(id) return if id == "b" then { "a" } else {} end,
                    function(id) return id == "a" end
                )
                assert(layout.done == 1 and layout.total == 2)
                assert(#layout.nodes == 2 and #layout.edges == 1)
                local row = heiko.ui.row({ "hello", heiko.ui.badge("1", true) })
                assert(row.piece == "row" and #row.children == 2)
                return "ok"
                "#
                .to_owned(),
            )]),
        );
        let mut vm = ClientVm::new(program).unwrap();
        assert_eq!(
            vm.load_string("client", Cancellation::default()).unwrap(),
            "ok"
        );
    }
}
