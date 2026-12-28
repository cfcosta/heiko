#![allow(dead_code)]

use std::path::{Path, PathBuf};

use heiko_luau_plugins::registry::Registry;
use heiko_ui::{accounts::Credentials, host::HostConfig};

pub fn host_config(
    root: &Path,
    model: Option<String>,
    home: Option<PathBuf>,
) -> HostConfig {
    HostConfig {
        credentials: Credentials::new(root.join("config")),
        model,
        store: root.join("runs.db"),
        repos: root.join("repos"),
        settings: HostConfig::settings_in(root),
        repository_list: root.join("repositories.json"),
        home,
        services: Default::default(),
    }
}

#[allow(
    clippy::disallowed_methods,
    reason = "test helper building a single-threaded tokio runtime"
)]
pub fn current_thread_runtime(enable_all: bool) -> tokio::runtime::Runtime {
    let mut builder = tokio::runtime::Builder::new_current_thread();
    if enable_all {
        builder.enable_all();
    } else {
        builder.enable_time();
    }
    builder.build().unwrap()
}

pub fn registry_at(root: &Path, dir: &str) -> Registry {
    Registry::at(
        root.join(dir),
        root.join("disabled.json"),
        || {},
        Default::default(),
    )
}

#[allow(
    clippy::disallowed_methods,
    reason = "test helper driving async futures from a sync test (ADR 0028)"
)]
pub fn block_on<F: std::future::Future>(
    runtime: &tokio::runtime::Runtime,
    future: F,
) -> F::Output {
    runtime.block_on(future)
}

#[allow(
    clippy::disallowed_methods,
    reason = "test helper driving a Host future from a sync test (ADR 0028)"
)]
pub fn host_block_on<F: std::future::Future>(
    host: &heiko_ui::host::Host,
    future: F,
) -> F::Output {
    host.block_on(future)
}
