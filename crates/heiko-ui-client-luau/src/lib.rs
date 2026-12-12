//! Runs approved client modules in an isolated Luau VM.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_ui_client::ApiVersion;
use mlua::{
    Error,
    FromLua,
    Lua,
    LuaOptions,
    RegistryKey,
    Result,
    StdLib,
    Value,
};

/// Sources already selected for one client bundle and its local SDK.
pub struct Program {
    pub api: ApiVersion,
    pub modules: BTreeMap<String, String>,
    pub sdk: String,
}

/// A new VM owns its globals and module cache.
pub struct ClientVm {
    lua: Lua,
}

#[derive(Default)]
struct Imports {
    sources: BTreeMap<String, Arc<str>>,
    loaded: BTreeMap<String, RegistryKey>,
    loading: BTreeSet<String>,
}

impl ClientVm {
    pub fn new(program: Program) -> Result<Self> {
        let ApiVersion::V1 = program.api;
        let libraries = StdLib::TABLE
            | StdLib::STRING
            | StdLib::UTF8
            | StdLib::MATH
            | StdLib::BIT;
        let lua = Lua::new_with(libraries, LuaOptions::default())?;
        let mut sources = BTreeMap::new();
        for (name, source) in program.modules {
            if !module_name(&name)
                || matches!(name.as_str(), "heiko" | "plugin" | "agent")
                || name.starts_with("heiko_")
            {
                return Err(Error::runtime(format!(
                    "invalid client module name {name:?}"
                )));
            }
            sources.insert(name, Arc::from(source));
        }
        sources.insert("heiko".to_owned(), Arc::from(program.sdk));
        lua.set_app_data(Imports {
            sources,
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
        lua.sandbox(true)?;
        Ok(Self { lua })
    }

    /// Loads a module once and returns its value in this VM.
    pub fn load<T: FromLua>(&self, name: &str) -> Result<T> {
        T::from_lua(require(&self.lua, name)?, &self.lua)
    }
}

fn module_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
        })
}

fn require(lua: &Lua, name: &str) -> Result<Value> {
    let source = {
        let mut imports = lua.app_data_mut::<Imports>().expect("VM imports");
        if let Some(key) = imports.loaded.get(name) {
            return lua.registry_value(key);
        }
        let source = imports.sources.get(name).cloned().ok_or_else(|| {
            Error::runtime(format!("client module {name:?} is unavailable"))
        })?;
        if !imports.loading.insert(name.to_owned()) {
            return Err(Error::runtime(format!(
                "cyclic client module {name:?}"
            )));
        }
        source
    };
    let result = lua
        .load(source.as_bytes())
        .set_name(format!("=src/{name}.luau"))
        .set_mode(mlua::chunk::ChunkMode::Text)
        .eval::<Value>();
    lua.app_data_mut::<Imports>()
        .expect("VM imports")
        .loading
        .remove(name);
    let value = result?;
    let key = lua.create_registry_value(value.clone())?;
    lua.app_data_mut::<Imports>()
        .expect("VM imports")
        .loaded
        .insert(name.to_owned(), key);
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(formatter: &str, entry: &str) -> Program {
        Program {
            api: ApiVersion::V1,
            modules: BTreeMap::from([
                ("client".into(), entry.into()),
                ("left".into(), "return require('formatter')".into()),
                ("right".into(), "return require('formatter')".into()),
                ("formatter".into(), formatter.into()),
            ]),
            sdk: "return table.freeze({ api = 1 })".into(),
        }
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
        let a =
            ClientVm::new(fixture("return { calls = 0, label = 'A' }", entry))
                .unwrap();
        let b =
            ClientVm::new(fixture("return { calls = 0, label = 'B' }", entry))
                .unwrap();
        assert_eq!(a.load::<String>("client").unwrap(), "A");
        assert_eq!(b.load::<String>("client").unwrap(), "B");
        assert_eq!(a.load::<String>("client").unwrap(), "A");
    }

    #[test]
    fn client_vm_imports_have_no_host_or_disk_fallback() {
        for (entry, denied) in [
            ("return require('missing')", "missing"),
            ("return require('plugin')", "plugin"),
            ("return require('test-helper')", "test-helper"),
            ("return require('../../private.luau')", "../../private.luau"),
            ("return require('heiko').store.read()", "index nil with 'read'"),
        ] {
            let vm = ClientVm::new(fixture("return {}", entry)).unwrap();
            let error = vm.load::<Value>("client").unwrap_err().to_string();
            assert!(error.contains("src/client.luau:1"), "{error}");
            assert!(error.contains(denied), "{error}");
            let fresh =
                ClientVm::new(fixture("return {}", "return 'ready'")).unwrap();
            assert_eq!(fresh.load::<String>("client").unwrap(), "ready");
        }
    }
}
