#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_luau_plugins_host::{
    registry::{Registry, client_authority::Policy},
    runtime::Loaded,
    store::Stores,
};
use heiko_ui::{accounts::Credentials, host::HostConfig};
use heiko_ui_plugin::ProjectCtx;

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
        settings: root.join("models.json"),
        project_list: root.join("projects.json"),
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
    Registry::at(root.join(dir), root.join("allowed.json"), || {})
}

pub async fn open_service_registry(
    root: &Path,
    stores: Stores,
    loaded: Loaded,
    project_id: &str,
    project_name: &str,
    policy: Policy,
) -> Registry {
    let registry = registry_at(root, "plugins")
        .with_stores(Arc::new(stores))
        .with_built_in(vec![loaded]);
    registry.load_built_in().await;
    registry.lists_projects(&[ProjectCtx {
        id: project_id.into(),
        name: project_name.into(),
        repos: Vec::new(),
    }]);
    registry.set_client_service_policy(policy);
    registry
}
