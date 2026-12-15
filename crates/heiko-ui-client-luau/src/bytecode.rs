//! Precompiled Luau bytecode caching for client bundles and the local SDK.

use std::{
    collections::HashMap,
    sync::{Arc, OnceLock, RwLock},
};

use mlua::chunk::Compiler;

/// Compiles Luau source text into Luau bytecode.
///
/// Returns `None` when `source` does not compile so callers can fall back to
/// `ChunkMode::Text` and surface the VM's exact syntax error.
pub(crate) fn compile_luau(source: &str) -> Option<Arc<[u8]>> {
    Compiler::new().compile(source).ok().map(Arc::from)
}

/// Returns the bundled v1 client SDK source text.
pub(crate) fn v1_sdk_source() -> &'static str {
    const ROLE: &str = include_str!("sdk.luau");
    const SOURCE: [u8; heiko_ui_client::luau_sdk::PURE.len() + ROLE.len()] =
        heiko_ui_client::luau_sdk::with_prelude(ROLE);
    std::str::from_utf8(&SOURCE).expect("the client SDK is UTF-8")
}

/// Returns precompiled Luau bytecode for the bundled v1 client SDK, compiled
/// once per process.
pub(crate) fn v1_sdk_bytecode() -> Arc<[u8]> {
    static BYTECODE: OnceLock<Arc<[u8]>> = OnceLock::new();
    Arc::clone(BYTECODE.get_or_init(|| {
        compile_luau(v1_sdk_source())
            .expect("the bundled client SDK compiles to Luau bytecode")
    }))
}

/// Shared lazy bytecode cache attached to a [`crate::Program`] (and shared
/// across VM restarts and clones of that program, or across verified bundles
/// with the same SHA-256 digest).
#[derive(Default)]
pub(crate) struct BytecodeCache {
    sdk: OnceLock<Option<Arc<[u8]>>>,
    modules: RwLock<HashMap<String, Option<Arc<[u8]>>>>,
}

impl BytecodeCache {
    #[cfg(test)]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn with_v1_sdk() -> Self {
        let sdk = OnceLock::new();
        let _ = sdk.set(Some(v1_sdk_bytecode()));
        Self {
            sdk,
            modules: RwLock::new(HashMap::new()),
        }
    }

    pub(crate) fn sdk(&self, source: &str) -> Option<Arc<[u8]>> {
        self.sdk
            .get_or_init(|| compile_luau(source))
            .as_ref()
            .map(Arc::clone)
    }

    pub(crate) fn module(&self, name: &str, source: &str) -> Option<Arc<[u8]>> {
        if let Some(cached) = self
            .modules
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
        {
            return cached.as_ref().map(Arc::clone);
        }
        let compiled = compile_luau(source);
        let mut map = self.modules.write().unwrap_or_else(|e| e.into_inner());
        map.entry(name.to_owned())
            .or_insert(compiled)
            .as_ref()
            .map(Arc::clone)
    }

    #[cfg(test)]
    pub(crate) fn cached_module(&self, name: &str) -> Option<Arc<[u8]>> {
        self.modules
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .and_then(|entry| entry.as_ref().map(Arc::clone))
    }
}
