//! Runs approved client modules in an isolated Luau VM.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_ui_client::{ApiVersion, PackageId};
use mlua::{
    Error,
    FromLua,
    Lua,
    LuaOptions,
    LuaSerdeExt,
    RegistryKey,
    Result,
    StdLib,
    Table,
    Value,
};

mod budget;
pub mod bundle;
pub mod component;
pub mod composer;
pub mod contributions;
pub mod imports;
pub mod list_page;
pub mod record_patch;
pub mod record_transaction;
pub mod root;
pub mod rows;
pub mod status;
pub use budget::{Cancellation, Clock, Failure, FailureKind, Limits, Phase};

/// Sources already selected for one client bundle and its local SDK.
#[derive(Clone)]
pub struct Program {
    pub package: PackageId,
    pub api: ApiVersion,
    pub modules: Arc<BTreeMap<String, String>>,
    pub sdk: String,
}

impl Program {
    pub fn v1(package: PackageId, modules: BTreeMap<String, String>) -> Self {
        const ROLE: &str = include_str!("sdk.luau");
        const SOURCE: [u8; heiko_ui_client::luau_sdk::PURE.len() + ROLE.len()] =
            heiko_ui_client::luau_sdk::with_prelude(ROLE);
        let sdk =
            std::str::from_utf8(&SOURCE).expect("the client SDK is UTF-8");
        Self {
            package,
            api: ApiVersion::V1,
            modules: Arc::new(modules),
            sdk: sdk.to_owned(),
        }
    }
}

/// A new VM owns its globals and module cache.
pub struct ClientVm {
    lua: Lua,
    package: PackageId,
}

#[derive(Default)]
struct Imports {
    sources: Arc<BTreeMap<String, String>>,
    sdk: Arc<str>,
    loaded: BTreeMap<String, RegistryKey>,
    loading: BTreeSet<String>,
}

impl ClientVm {
    pub fn new(program: Program) -> std::result::Result<Self, Failure> {
        Self::with_limits(program, Limits::default(), budget::monotonic_clock())
    }

    fn with_limits(
        program: Program,
        limits: Limits,
        clock: Clock,
    ) -> std::result::Result<Self, Failure> {
        let package = program.package.clone();
        Self::build(program, limits, clock)
            .map_err(|error| budget::initialization_failure(package, error))
    }

    fn build(program: Program, limits: Limits, clock: Clock) -> Result<Self> {
        let ApiVersion::V1 = program.api;
        let libraries = StdLib::TABLE
            | StdLib::STRING
            | StdLib::UTF8
            | StdLib::MATH
            | StdLib::BIT;
        let lua = Lua::new_with(libraries, LuaOptions::default())?;
        for name in program.modules.keys() {
            if !client_module_name(name) {
                return Err(Error::runtime(format!(
                    "invalid client module name {name:?}"
                )));
            }
        }
        lua.set_app_data(Imports {
            sources: Arc::clone(&program.modules),
            sdk: Arc::from(program.sdk),
            ..Imports::default()
        });
        let globals = lua.globals();
        for name in [
            "debug",
            "dofile",
            "getfenv",
            "load",
            "loadfile",
            "loadstring",
            "print",
            "setfenv",
            "warn",
        ] {
            globals.raw_set(name, Value::Nil)?;
        }
        globals.raw_set(
            "require",
            lua.create_function(|lua, name: String| require(lua, &name))?,
        )?;
        globals.raw_set(
            "array",
            lua.create_function(|lua, table: Table| {
                table.set_metatable(Some(lua.array_metatable()))?;
                Ok(table)
            })?,
        )?;
        budget::install(&lua, limits, clock)?;
        lua.sandbox(true)?;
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

enum ModuleSource {
    Sdk(Arc<str>),
    Module(Arc<BTreeMap<String, String>>),
}

fn require(lua: &Lua, name: &str) -> Result<Value> {
    let source = {
        let mut imports = lua.app_data_mut::<Imports>().expect("VM imports");
        if let Some(key) = imports.loaded.get(name) {
            return lua.registry_value(key);
        }
        let source = if name == "heiko" {
            ModuleSource::Sdk(Arc::clone(&imports.sdk))
        } else if imports.sources.contains_key(name) {
            ModuleSource::Module(Arc::clone(&imports.sources))
        } else {
            return Err(Error::runtime(format!(
                "client module {name:?} is unavailable"
            )));
        };
        if !imports.loading.insert(name.to_owned()) {
            return Err(Error::runtime(format!(
                "cyclic client module {name:?}"
            )));
        }
        source
    };
    budget::entering_import(lua, name);
    let result = (|| {
        let bytes = match &source {
            ModuleSource::Sdk(sdk) => sdk.as_bytes(),
            ModuleSource::Module(sources) => sources[name].as_bytes(),
        };
        let mut chunk = lua
            .load(bytes)
            .set_name(format!("=src/{name}.luau"))
            .set_mode(mlua::chunk::ChunkMode::Text);
        if name == "heiko" {
            let environment = lua.create_table()?;
            environment
                .raw_set("__heiko_services", list_page::services(lua)?)?;
            environment.raw_set(
                "__heiko_button_source",
                list_page::button_source(lua)?,
            )?;
            environment.raw_set(
                "__heiko_local_event",
                component::actions::local_event(lua)?,
            )?;
            environment
                .raw_set("__heiko_submit", component::actions::submit(lua)?)?;
            let meta = lua.create_table()?;
            meta.raw_set("__index", lua.globals())?;
            meta.set_readonly(true);
            environment.set_metatable(Some(meta))?;
            environment.set_readonly(true);
            chunk = chunk.set_environment(environment);
        }
        chunk.call::<Value>(())
    })();
    lua.app_data_mut::<Imports>()
        .expect("VM imports")
        .loading
        .remove(name);
    let result = result.and_then(|value| {
        let key = lua.create_registry_value(value.clone())?;
        lua.app_data_mut::<Imports>()
            .expect("VM imports")
            .loaded
            .insert(name.to_owned(), key);
        Ok(value)
    });
    budget::leaving_import(lua, name, &result);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(formatter: &str, entry: &str) -> Program {
        Program {
            package: PackageId::new("fixture"),
            api: ApiVersion::V1,
            modules: Arc::new(BTreeMap::from([
                ("client".into(), entry.into()),
                ("left".into(), "return require('formatter')".into()),
                ("right".into(), "return require('formatter')".into()),
                ("formatter".into(), formatter.into()),
            ])),
            sdk: "return table.freeze({ api = 1 })".into(),
        }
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
    fn program_modules_are_shared_via_arc_into_client_vm() {
        let program = Program::v1(
            PackageId::new("shared"),
            BTreeMap::from([("client".to_owned(), "return 'ok'".to_owned())]),
        );
        let cloned = program.clone();
        assert!(Arc::ptr_eq(&program.modules, &cloned.modules));
        let vm = ClientVm::new(cloned).unwrap();
        let imports = vm.lua.app_data_ref::<Imports>().expect("VM imports");
        assert!(Arc::ptr_eq(&program.modules, &imports.sources));
    }
}
