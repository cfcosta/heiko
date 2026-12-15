//! Luau bytecode compilation helpers and caches for content-addressed modules,
//! per-program bundles, and static engine preludes.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
};

use mlua::chunk::Compiler;

/// Maximum number of distinct module versions kept in the process-wide cache.
const MAX_CACHED_MODULES: usize = 2048;

/// Returns the shared Luau bytecode [`Compiler`], with `pairs` and `tostring`
/// builtins disabled so Luau's `FORGPREP_NEXT` / fastcall optimizations never
/// bypass the deterministic global wrappers installed by [`crate::vm::VmConfig`].
pub fn compiler() -> Compiler {
    Compiler::default()
        .set_mutable_globals(["pairs", "tostring"])
        .set_disabled_builtins(["pairs", "tostring"])
}

/// Compiles Luau `source` text into Luau bytecode.
///
/// Returns `None` when `source` does not compile so callers can fall back to
/// `ChunkMode::Text` and surface the VM's exact syntax error.
pub fn compile(source: &str) -> Option<Arc<[u8]>> {
    compiler().compile(source).ok().map(Arc::from)
}

fn cache() -> &'static RwLock<HashMap<String, Arc<[u8]>>> {
    static CACHE: OnceLock<RwLock<HashMap<String, Arc<[u8]>>>> =
        OnceLock::new();
    CACHE.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Compiles `source` to Luau bytecode, caching the result by its content
/// digest `version` in a process-wide cache.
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
    let bytes = compile(source)?;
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

/// Scoped lazy bytecode cache keyed by module name or content key.
///
/// Unlike [`compile_module`], entries live only as long as this cache (for
/// example, attached to a single bundle or program and shared across VM
/// restarts). Failed compilations are also memoized as `None` so broken
/// sources are not recompiled on every lookup.
#[derive(Default)]
pub struct BytecodeCache {
    entries: RwLock<HashMap<String, Option<Arc<[u8]>>>>,
}

impl BytecodeCache {
    /// Creates an empty bytecode cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts precompiled `bytecode` under `key`.
    pub fn insert_precompiled(
        &self,
        key: impl Into<String>,
        bytecode: Arc<[u8]>,
    ) {
        self.entries
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(key.into(), Some(bytecode));
    }

    /// Returns cached bytecode for `key` if it has already been compiled and
    /// succeeded.
    pub fn get(&self, key: &str) -> Option<Arc<[u8]>> {
        self.entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .and_then(|entry| entry.as_ref().map(Arc::clone))
    }

    /// Returns cached bytecode for `key`, compiling and memoizing `source` on
    /// first access.
    pub fn get_or_compile(&self, key: &str, source: &str) -> Option<Arc<[u8]>> {
        if let Some(cached) = self
            .entries
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
        {
            return cached.as_ref().map(Arc::clone);
        }
        let compiled = compile(source);
        let mut map = self.entries.write().unwrap_or_else(|e| e.into_inner());
        map.entry(key.to_owned())
            .or_insert(compiled)
            .as_ref()
            .map(Arc::clone)
    }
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
        let second =
            compile_module("test-version-valid-1", source).expect("cached hit");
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

    #[test]
    fn bytecode_cache_compiles_caches_and_supports_precompiled_entries() {
        let cache = BytecodeCache::new();
        assert!(cache.get("mod_a").is_none());

        let first = cache
            .get_or_compile("mod_a", "return 42")
            .expect("valid Luau compiles");
        let second = cache
            .get_or_compile("mod_a", "return 999")
            .expect("cached entry returned");
        assert!(Arc::ptr_eq(&first, &second));
        assert!(Arc::ptr_eq(&first, &cache.get("mod_a").expect("present")));

        assert!(cache.get_or_compile("bad", "local = ").is_none());
        assert!(cache.get("bad").is_none());

        let pre = compile("return 'sdk'").expect("sdk compiles");
        cache.insert_precompiled("heiko", Arc::clone(&pre));
        assert!(Arc::ptr_eq(&pre, &cache.get("heiko").expect("precompiled")));
    }
}
