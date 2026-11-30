//! Process-wide cache of compiled Luau bytecode for content-addressed modules
//! and static engine preludes.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
};

use mlua::chunk::Compiler;

/// Maximum number of distinct module versions kept in the bytecode cache.
const MAX_CACHED_MODULES: usize = 2048;

fn cache() -> &'static RwLock<HashMap<String, Arc<[u8]>>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Arc<[u8]>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Compiles `source` to Luau bytecode, caching the result by its content
/// digest `version`.
///
/// Returns `None` when `source` does not compile so callers can fall back to
/// `ChunkMode::Text` and surface the VM's exact syntax error.
pub fn compile_module(version: &str, source: &str) -> Option<Arc<[u8]>> {
    if let Some(cached) = cache()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(version)
        .cloned()
    {
        return Some(cached);
    }
    let bytes: Arc<[u8]> = Compiler::default().compile(source).ok()?.into();
    let mut map = cache().write().unwrap_or_else(|e| e.into_inner());
    if map.len() >= MAX_CACHED_MODULES && !map.contains_key(version) {
        map.clear();
    }
    Some(
        map.entry(version.to_owned())
            .or_insert_with(|| Arc::clone(&bytes))
            .clone(),
    )
}

#[cfg(test)]
mod tests {
    use mlua::{Lua, LuaOptions, StdLib, chunk::ChunkMode};

    use super::*;

    #[test]
    fn compile_module_caches_valid_bytecode_and_preserves_chunk_name() {
        let source = "local function boom()\n    error('kaboom')\nend\nreturn { boom = boom }\n";
        let first = compile_module("test-version-valid-1", source)
            .expect("valid Luau compiles");
        let second = compile_module("test-version-valid-1", source)
            .expect("cached hit");
        assert!(Arc::ptr_eq(&first, &second));

        let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default())
            .expect("lua");
        let module: mlua::Table = lua
            .load(first.as_ref())
            .set_name("=module:demo@test-version-valid-1")
            .set_mode(ChunkMode::Binary)
            .call(())
            .expect("load module");
        let boom: mlua::Function = module.get("boom").expect("boom fn");
        let err = boom.call::<()>(()).expect_err("boom errors");
        let text = err.to_string();
        assert!(
            text.contains("module:demo@test-version-valid-1:2"),
            "expected chunk name and line number in error, got: {text}"
        );
    }

    #[test]
    fn compile_module_returns_none_for_syntax_errors() {
        assert!(compile_module("test-version-bad-1", "local = ").is_none());
    }
}
