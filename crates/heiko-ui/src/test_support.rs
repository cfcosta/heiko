//! Shared `#[cfg(test)]` fixture builders for `heiko-ui` unit tests.

use std::{path::Path, sync::Arc};

use heiko_agent::agent::Agent;
use heiko_testing::scripted::ScriptedModel;

use crate::{
    accounts::Credentials,
    host::{Host, HostConfig},
};

/// Builds a [`HostConfig`] rooted at `root` with default test paths and model.
pub(crate) fn test_host_config(root: &Path) -> HostConfig {
    HostConfig {
        credentials: Credentials::new(root.join("config")),
        model: Some("gpt-6-luna".into()),
        store: root.join("runs.db"),
        repos: root.join("repos"),
        settings: HostConfig::settings_in(root),
        repository_list: root.join("repositories.json"),
        home: Some(root.join("home")),
        services: Default::default(),
    }
}

/// Builds a two-worker multi-threaded tokio runtime for host tests.
pub(crate) fn multi_thread_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

/// Builds an in-memory [`Host`] on a single-threaded tokio runtime.
pub(crate) fn test_host() -> (tempfile::TempDir, Arc<Host>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    test_host_on(runtime)
}

/// Builds an in-memory [`Host`] on `runtime` backed by a fresh temp directory.
pub(crate) fn test_host_on(
    runtime: tokio::runtime::Runtime,
) -> (tempfile::TempDir, Arc<Host>) {
    let dir = tempfile::tempdir().unwrap();
    let config = test_host_config(dir.path());
    let host = test_host_with_config(runtime, config);
    (dir, host)
}

/// Builds an in-memory [`Host`] on a two-worker multi-threaded tokio runtime.
pub(crate) fn test_host_multi_thread() -> (tempfile::TempDir, Arc<Host>) {
    test_host_on(multi_thread_runtime())
}

/// Builds an in-memory [`Host`] with an explicit `runtime` and [`HostConfig`].
#[allow(clippy::disallowed_methods, reason = "in-memory host for tests")]
pub(crate) fn test_host_with_config(
    runtime: tokio::runtime::Runtime,
    config: HostConfig,
) -> Arc<Host> {
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let (host, _events) = Host::with_agent(
        runtime,
        Agent::new(ScriptedModel::new()).name("coder"),
        store,
        config,
    )
    .unwrap();
    Arc::new(host)
}
