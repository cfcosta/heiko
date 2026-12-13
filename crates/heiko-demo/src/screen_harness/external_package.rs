//! Generic disposable-home installer and desktop layout harness for Luau UI tests.
//!
//! Loads arbitrary external packages through the real `packages::install` flow,
//! real `Registry` approval state, real SQLite `Stores`, and real desktop layout
//! controls with no package-name branches.

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

use heiko_luau_plugins::Standing;
use heiko_luau_plugins_host::{
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    packages,
    registry::Registry,
    runtime::{Files, PLUGIN},
    store::Stores,
};
use heiko_ui_client::{
    PackageId,
    operation::Outcome,
    read::{Failure as ReadFailure, ReadState},
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_plugin::{
    ProjectCtx,
    client_services::{Error as ServiceError, Port, Submission},
    vcs::Open,
};
use heiko_ui_rune::shell::client_page::CommandReport;
use heiko_vcs::{Identity, JjVcs};
use serde_json::{Value, json};

use super::RuneSession;

pub(super) struct Harness {
    home: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    registry: Option<Registry>,
    stores: Arc<Stores>,
    host_id: String,
    projects: Vec<ProjectCtx>,
    staged: BTreeMap<String, PathBuf>,
    repository: Option<PathBuf>,
    last_commit: Option<String>,
}

fn error(err: impl std::fmt::Display) -> String {
    err.to_string()
}

fn workspace_root() -> Result<PathBuf, String> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .ok_or_else(|| "could not locate repository root".to_owned())
}

fn resolve_repo_path(relative: &str) -> Result<PathBuf, String> {
    let rel = Path::new(relative);
    if rel.is_absolute()
        || rel
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
    {
        return Err(format!(
            "package path must stay inside repo: {relative:?}"
        ));
    }
    let full = workspace_root()?.join(rel);
    if !full.is_dir() {
        return Err(format!("package directory not found: {relative:?}"));
    }
    Ok(full)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(error)?;
    for entry in std::fs::read_dir(src).map_err(error)? {
        let entry = entry.map_err(error)?;
        let file_type = entry.file_type().map_err(error)?;
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to).map_err(error)?;
        }
    }
    Ok(())
}

fn standing_label(standing: &Standing) -> &'static str {
    match standing {
        Standing::Active => "active",
        Standing::Waiting { .. } => "waiting",
        Standing::Failing => "failing",
        Standing::Disabled => "disabled",
        Standing::Broken { .. } => "broken",
    }
}

fn standing_grown(standing: &Standing) -> Vec<String> {
    match standing {
        Standing::Waiting { grown } => grown.clone(),
        _ => Vec::new(),
    }
}

fn standing_detail(standing: &Standing) -> Option<String> {
    match standing {
        Standing::Broken { error } => Some(error.clone()),
        _ => None,
    }
}

fn service_error_name(err: ServiceError) -> &'static str {
    match err {
        ServiceError::Unavailable => "Unavailable",
        ServiceError::Denied => "Denied",
        ServiceError::Invalid => "Invalid",
        ServiceError::Overflow { .. } => "Overflow",
        ServiceError::RefreshRequired => "RefreshRequired",
        ServiceError::ChangedPayload => "ChangedPayload",
        ServiceError::Storage => "Storage",
    }
}

fn outcome_label(outcome: &Outcome) -> &'static str {
    match outcome {
        Outcome::Accepted => "accepted",
        Outcome::Applied { .. } => "applied",
        Outcome::Conflict { .. } => "conflict",
        Outcome::Denied => "denied",
        Outcome::Invalid => "invalid",
        Outcome::Unsupported => "unsupported",
        Outcome::NeedsReview => "needs_review",
    }
}

impl Harness {
    fn new(projects: Vec<ProjectCtx>) -> Result<Self, String> {
        let home = tempfile::tempdir().map_err(error)?;
        let data = home.path().join("xdg_data").join("heiko");
        let stores_dir = home.path().join("stores");
        std::fs::create_dir_all(&data).map_err(error)?;
        std::fs::create_dir_all(&stores_dir).map_err(error)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(error)?;
        let stores = Arc::new(Stores::at(stores_dir));
        Ok(Self {
            home,
            runtime,
            registry: None,
            stores,
            host_id: "disposable-home-host".to_owned(),
            projects,
            staged: BTreeMap::new(),
            repository: None,
            last_commit: None,
        })
    }

    fn xdg_data_home(&self) -> PathBuf {
        self.home.path().join("xdg_data")
    }

    fn data_dir(&self) -> PathBuf {
        self.xdg_data_home().join("heiko")
    }

    fn allowed_path(&self) -> PathBuf {
        self.data_dir().join("allowed.json")
    }

    fn ensure_registry(&mut self, repo_path: PathBuf) -> &Registry {
        self.repository = Some(repo_path.clone());
        let projects = self.projects.clone();
        let allowed = self.allowed_path();
        let stores = self.stores.clone();
        self.registry.get_or_insert_with(|| {
            let registry =
                Registry::at(repo_path, allowed, || {}).with_stores(stores);
            registry.lists_projects(&projects);
            registry
        })
    }

    fn reload_registry(&mut self, commit: &str) -> Result<(), String> {
        let repo_path = self.repository.clone().ok_or_else(|| {
            "no package repository initialized yet".to_owned()
        })?;
        let registry = self
            .registry
            .as_ref()
            .ok_or_else(|| "no registry initialized yet".to_owned())?;
        self.runtime.block_on(async {
            let vcs = JjVcs {
                identity: Identity::default(),
            };
            let repo = heiko_ui_plugin::vcs::Vcs::open(
                &vcs,
                &repo_path,
                Open::Existing,
            )
            .await
            .map_err(error)?;
            registry.reload(&*repo, commit).await;
            Ok::<_, String>(())
        })?;
        self.last_commit = Some(commit.to_owned());
        Ok(())
    }

    fn pin_against_provider(
        &self,
        client_dir: &Path,
        provider_dir: &Path,
    ) -> Result<(), String> {
        let provider_files = packages::read(provider_dir).map_err(error)?;
        let provider_name = provider_files.manifest.name.clone();
        let contract = provider_files
            .public_contract()
            .map_err(error)?
            .ok_or_else(|| {
                format!("provider {provider_name:?} has no public contract")
            })?;
        let published: Vec<PublishedService> = contract
            .schema
            .0
            .into_iter()
            .map(|(service, schema)| PublishedService {
                provider: PackageId::new(provider_name.clone()),
                name: format!("{provider_name}.{service}"),
                schema,
            })
            .collect();
        let client_files = Files::read(client_dir, PLUGIN)?;
        let client_name = client_files.manifest.name.clone();
        let imports = client_files
            .manifest
            .client
            .ok_or_else(|| {
                format!("package {client_name:?} has no [client] section")
            })?
            .imports;
        let pins = resolve(
            &PackageId::new(client_name),
            &[],
            &published,
            &BTreeMap::new(),
            imports,
            &Resolutions::new(),
        )
        .map_err(error)?;
        let encoded =
            serde_json::to_vec_pretty(&SchemaPins::from_resolutions(&pins))
                .map_err(error)?;
        std::fs::write(client_dir.join(PIN_FILE), encoded).map_err(error)
    }

    fn install_dir(
        &mut self,
        dir: &Path,
        approve: Option<ApproveMode>,
    ) -> Value {
        let xdg_data = self.xdg_data_home();
        if let Err(err) = std::fs::create_dir_all(&xdg_data) {
            return json!({ "ok": false, "error": err.to_string() });
        }
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                return json!({ "ok": false, "error": err.to_string() });
            }
        };
        let output = std::process::Command::new(exe)
            .arg("install")
            .arg(dir)
            .arg("--json")
            .env("XDG_DATA_HOME", &xdg_data)
            .env("HOME", self.home.path())
            .output();
        let output = match output {
            Ok(output) => output,
            Err(err) => {
                return json!({ "ok": false, "error": err.to_string() });
            }
        };
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let message = if !stderr.trim().is_empty() {
                stderr.trim().to_owned()
            } else if !stdout.trim().is_empty() {
                stdout.trim().to_owned()
            } else {
                format!("installer exited with {}", output.status)
            };
            return json!({
                "ok": false,
                "error": message,
            });
        }
        let parsed: Value = match serde_json::from_slice(&output.stdout) {
            Ok(val) => val,
            Err(err) => {
                return json!({
                    "ok": false,
                    "error": format!("invalid installer json: {err}"),
                });
            }
        };
        let Some(package_name) = parsed["name"].as_str().map(str::to_owned)
        else {
            return json!({ "ok": false, "error": "installer output missing name" });
        };
        let Some(commit) = parsed["commit"].as_str().map(str::to_owned) else {
            return json!({ "ok": false, "error": "installer output missing commit" });
        };
        let Some(repository) = parsed["repository"].as_str().map(PathBuf::from)
        else {
            return json!({ "ok": false, "error": "installer output missing repository" });
        };
        self.staged.insert(package_name.clone(), dir.to_path_buf());
        self.ensure_registry(repository);
        if let Err(err) = self.reload_registry(&commit) {
            return json!({
                "ok": false,
                "name": package_name,
                "error": err,
            });
        }

        let summary = self.inspect_package(&package_name);
        if let Some(mode) = approve {
            let to_allow = match mode {
                ApproveMode::All => summary.grown.clone(),
                ApproveMode::Exact(list) => list,
            };
            if !to_allow.is_empty() {
                let registry =
                    self.registry.as_ref().expect("registry initialized");
                if let Err(err) = self
                    .runtime
                    .block_on(registry.allow(&package_name, &to_allow))
                {
                    return json!({
                        "ok": false,
                        "name": package_name,
                        "standing": summary.standing,
                        "grown": summary.grown,
                        "error": err.to_string(),
                    });
                }
                if let Err(err) = self.reload_registry(&commit) {
                    return json!({
                        "ok": false,
                        "name": package_name,
                        "error": err,
                    });
                }
            }
        }

        let final_summary = self.inspect_package(&package_name);
        json!({
            "ok": true,
            "name": package_name,
            "commit": commit,
            "standing": final_summary.standing,
            "grown": final_summary.grown,
            "detail": final_summary.detail,
            "installed": final_summary.digest.is_some(),
            "digest": final_summary.digest,
        })
    }

    fn inspect_package(&self, name: &str) -> PackageSummary {
        let Some(registry) = self.registry.as_ref() else {
            return PackageSummary {
                standing: "missing",
                grown: Vec::new(),
                detail: None,
                digest: None,
            };
        };
        let overview = self.runtime.block_on(registry.overview());
        let entry = overview.plugins.into_iter().find(|p| p.name == name);
        let digest = registry
            .installed_presentations()
            .into_iter()
            .find(|p| p.archive.metadata().package.as_str() == name)
            .map(|p| p.archive.digest().to_owned());
        match entry {
            Some(entry) => PackageSummary {
                standing: standing_label(&entry.standing),
                grown: standing_grown(&entry.standing),
                detail: standing_detail(&entry.standing),
                digest,
            },
            None => PackageSummary {
                standing: "missing",
                grown: Vec::new(),
                detail: None,
                digest,
            },
        }
    }

    fn revoke_grants(
        &mut self,
        package: &str,
        remaining: &[String],
    ) -> Result<Value, String> {
        let allowed_path = self.allowed_path();
        if allowed_path.exists() {
            let bytes = std::fs::read(&allowed_path).map_err(error)?;
            let mut root: Value =
                serde_json::from_slice(&bytes).map_err(error)?;
            if let Some(obj) = root.as_object_mut() {
                if remaining.is_empty() {
                    obj.remove(package);
                } else if let Some(entry) = obj.get_mut(package) {
                    if let Some(entry_obj) = entry.as_object_mut() {
                        entry_obj.insert("may".to_owned(), json!(remaining));
                    } else {
                        *entry = json!(remaining);
                    }
                }
            }
            std::fs::write(
                &allowed_path,
                serde_json::to_vec_pretty(&root).map_err(error)?,
            )
            .map_err(error)?;
        }

        let repo_path = self
            .repository
            .clone()
            .ok_or_else(|| "no package repository initialized".to_owned())?;
        let commit = self
            .last_commit
            .clone()
            .ok_or_else(|| "no installed commit recorded".to_owned())?;
        // Rebuild Registry from the updated disposable allowed.json so no
        // cached approval remains in memory.
        self.registry = None;
        self.ensure_registry(repo_path);
        self.reload_registry(&commit)?;
        let summary = self.inspect_package(package);
        Ok(json!({
            "name": package,
            "standing": summary.standing,
            "grown": summary.grown,
            "detail": summary.detail,
            "installed": summary.digest.is_some(),
            "digest": summary.digest,
        }))
    }

    fn port(&self) -> Option<Port> {
        self.registry.as_ref().map(Registry::client_service_port)
    }

    fn installed_presentations(
        &self,
    ) -> Vec<heiko_ui_plugin::client_services::InstalledPresentation> {
        self.registry
            .as_ref()
            .map(Registry::installed_presentations)
            .unwrap_or_default()
    }
}

struct PackageSummary {
    standing: &'static str,
    grown: Vec<String>,
    detail: Option<String>,
    digest: Option<String>,
}

enum ApproveMode {
    All,
    Exact(Vec<String>),
}

fn parse_approve(value: Option<&Value>) -> Result<Option<ApproveMode>, String> {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => Ok(None),
        Some(Value::Bool(true)) => Ok(Some(ApproveMode::All)),
        Some(Value::Array(items)) => {
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                let text = item.as_str().ok_or_else(|| {
                    "approve array must contain strings".to_owned()
                })?;
                list.push(text.to_owned());
            }
            Ok(Some(ApproveMode::Exact(list)))
        }
        Some(_) => {
            Err("approve must be boolean or array of strings".to_owned())
        }
    }
}

impl RuneSession {
    pub(super) fn handle_external_package(
        &mut self,
        args: &Value,
    ) -> Result<Value, String> {
        let action = args["action"]
            .as_str()
            .ok_or_else(|| "external_package requires `action`".to_owned())?;
        match action {
            "init" => {
                let mut projects = Vec::new();
                if let Some(list) = args["projects"].as_array() {
                    for p in list {
                        let id = p["id"]
                            .as_str()
                            .or_else(|| p.as_str())
                            .unwrap_or_default();
                        let name = p["name"].as_str().unwrap_or(id);
                        if !id.is_empty() {
                            projects.push(ProjectCtx {
                                id: id.into(),
                                name: name.to_owned(),
                                repos: Vec::new(),
                            });
                        }
                    }
                } else if let Some(project) = args["project"].as_str() {
                    projects.push(ProjectCtx {
                        id: project.into(),
                        name: project.to_owned(),
                        repos: Vec::new(),
                    });
                }
                let harness = Harness::new(projects)?;
                self.runner
                    .state_mut()
                    .configure_desktop_layouts(
                        harness.home.path(),
                        harness.host_id.clone(),
                    )
                    .map_err(error)?;
                let home = harness.home.path().display().to_string();
                self.external_package = Some(harness);
                self.settle();
                Ok(json!({ "ok": true, "home": home }))
            }
            "install" => {
                let source_rel = args["path"]
                    .as_str()
                    .ok_or_else(|| "install requires `path`".to_owned())?;
                let source = resolve_repo_path(source_rel)?;
                let approve = parse_approve(args.get("approve"))?;
                let pin_provider = args["pin_provider"]
                    .as_str()
                    .map(resolve_repo_path)
                    .transpose()?;
                let harness =
                    self.external_package.as_mut().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                let folder_name = args["copy_as"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| {
                        source
                            .file_name()
                            .and_then(|n| n.to_str())
                            .map(str::to_owned)
                    })
                    .unwrap_or_else(|| "package".to_owned());
                let dest = harness.home.path().join("staged").join(folder_name);
                if dest.exists() {
                    std::fs::remove_dir_all(&dest).map_err(error)?;
                }
                copy_dir_recursive(&source, &dest)?;
                if let Some(provider_dir) = pin_provider {
                    if let Err(err) =
                        harness.pin_against_provider(&dest, &provider_dir)
                    {
                        return Ok(json!({ "ok": false, "error": err }));
                    }
                }
                let report = harness.install_dir(&dest, approve);
                let presentations = harness.installed_presentations();
                self.runner
                    .state_mut()
                    .update_installed_presentations(presentations);
                self.settle();
                Ok(report)
            }
            "edit_file" => {
                let package = args["package"]
                    .as_str()
                    .ok_or_else(|| "edit_file requires `package`".to_owned())?;
                let file = args["file"]
                    .as_str()
                    .ok_or_else(|| "edit_file requires `file`".to_owned())?;
                let rel = Path::new(file);
                if rel.is_absolute()
                    || rel.components().any(|c| {
                        matches!(c, Component::ParentDir | Component::Prefix(_))
                    })
                {
                    return Err(format!(
                        "invalid relative file path: {file:?}"
                    ));
                }
                let approve = parse_approve(args.get("approve"))?;
                let harness =
                    self.external_package.as_mut().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                let staged_dir =
                    harness.staged.get(package).cloned().ok_or_else(|| {
                        format!("package {package:?} has not been installed")
                    })?;
                let target = staged_dir.join(rel);
                if let Some(content) = args["content"].as_str() {
                    std::fs::write(&target, content).map_err(error)?;
                } else {
                    let find = args["find"].as_str().ok_or_else(|| {
                        "edit_file requires `content` or `find`/`replace`"
                            .to_owned()
                    })?;
                    let replace =
                        args["replace"].as_str().ok_or_else(|| {
                            "edit_file requires `replace` with `find`"
                                .to_owned()
                        })?;
                    let existing =
                        std::fs::read_to_string(&target).map_err(error)?;
                    if !existing.contains(find) {
                        return Err(format!(
                            "pattern {find:?} not found in {file:?}"
                        ));
                    }
                    std::fs::write(&target, existing.replace(find, replace))
                        .map_err(error)?;
                }
                let report = harness.install_dir(&staged_dir, approve);
                let presentations = harness.installed_presentations();
                self.runner
                    .state_mut()
                    .update_installed_presentations(presentations);
                self.settle();
                Ok(report)
            }
            "revoke_grants" => {
                let package = args["package"].as_str().ok_or_else(|| {
                    "revoke_grants requires `package`".to_owned()
                })?;
                let remaining = match args.get("allow") {
                    None | Some(Value::Null) => Vec::new(),
                    Some(Value::Object(map)) if map.is_empty() => Vec::new(),
                    Some(Value::Array(items)) => items
                        .iter()
                        .map(|v| {
                            v.as_str().map(str::to_owned).ok_or_else(|| {
                                "allow entries must be strings".to_owned()
                            })
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    Some(_) => {
                        return Err(
                            "allow must be an array of strings".to_owned()
                        );
                    }
                };
                let harness =
                    self.external_package.as_mut().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                let report = harness.revoke_grants(package, &remaining)?;
                let presentations = harness.installed_presentations();
                self.runner
                    .state_mut()
                    .update_installed_presentations(presentations);
                self.settle();
                Ok(report)
            }
            "seed_store" => {
                let provider = args["provider"].as_str().ok_or_else(|| {
                    "seed_store requires `provider`".to_owned()
                })?;
                let project = args["project"].as_str().ok_or_else(|| {
                    "seed_store requires `project`".to_owned()
                })?;
                let records = args["records"].as_object().ok_or_else(|| {
                    "seed_store requires `records` object".to_owned()
                })?;
                let harness =
                    self.external_package.as_ref().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                harness.runtime.block_on(async {
                    let store = harness
                        .stores
                        .of(provider, project)
                        .await
                        .map_err(error)?;
                    let mut tx = store.session().await;
                    for (key, value) in records {
                        tx.put(key, value.clone());
                    }
                    tx.commit().await.map_err(error)
                })?;
                Ok(json!({ "ok": true }))
            }
            "read_store" => {
                let provider = args["provider"].as_str().ok_or_else(|| {
                    "read_store requires `provider`".to_owned()
                })?;
                let project = args["project"].as_str().ok_or_else(|| {
                    "read_store requires `project`".to_owned()
                })?;
                let key = args["key"]
                    .as_str()
                    .ok_or_else(|| "read_store requires `key`".to_owned())?;
                let harness =
                    self.external_package.as_ref().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                let value = harness.runtime.block_on(async {
                    let store = harness
                        .stores
                        .of(provider, project)
                        .await
                        .map_err(error)?;
                    let tx = store.session().await;
                    tx.get(key).await
                })?;
                Ok(value.unwrap_or(Value::Null))
            }
            "pump" => {
                let harness =
                    self.external_package.as_ref().ok_or_else(|| {
                        "call external_package('init') first".to_owned()
                    })?;
                let port = harness
                    .port()
                    .ok_or_else(|| "no registry initialized yet".to_owned())?;
                let mut reads = 0usize;
                let mut read_statuses = Vec::new();
                if let Some((mount, origin, call)) =
                    self.runner.state().active_installed_client_read()
                {
                    let (label, read_state) = harness.runtime.block_on(async {
                        match port.read_installed(origin, call).await {
                            Ok(page) => ("ready", ReadState::Ready(page)),
                            Err(ServiceError::Denied) => {
                                ("denied", ReadState::Denied)
                            }
                            Err(ServiceError::Unavailable) => {
                                ("unavailable", ReadState::Unavailable)
                            }
                            Err(err) => (
                                "error",
                                ReadState::Error(ReadFailure::ReadFailed(
                                    service_error_name(err).to_owned(),
                                )),
                            ),
                        }
                    });
                    self.runner
                        .state()
                        .apply_installed_client_read(mount, &read_state);
                    reads += 1;
                    read_statuses.push(label);
                }

                let pending = self.runner.state_mut().take_client_submissions();
                let mut submissions = Vec::new();
                for sub in pending {
                    let key = sub.key();
                    let req = sub.operation.request().clone();
                    let status = harness.runtime.block_on(async {
                        match port
                            .submit_installed(sub.origin.clone(), sub.operation)
                            .await
                        {
                            Ok(Submission::Accepted(future)) => {
                                self.runner.state().report_client_command(
                                    &key,
                                    CommandReport::Admitted,
                                );
                                match future.await {
                                    Ok(outcome) => {
                                        let label = outcome_label(&outcome);
                                        self.runner
                                            .state()
                                            .report_client_command(
                                                &key,
                                                CommandReport::Outcome(outcome),
                                            );
                                        label.to_owned()
                                    }
                                    Err(err) => {
                                        self.runner
                                            .state()
                                            .report_client_command(
                                                &key,
                                                CommandReport::Unknown,
                                            );
                                        service_error_name(err).to_owned()
                                    }
                                }
                            }
                            Ok(Submission::Refused(outcome)) => {
                                let label = outcome_label(&outcome);
                                self.runner.state().report_client_command(
                                    &key,
                                    CommandReport::Refused,
                                );
                                self.runner.state().report_client_command(
                                    &key,
                                    CommandReport::Outcome(outcome),
                                );
                                label.to_owned()
                            }
                            Err(err) => {
                                self.runner.state().report_client_command(
                                    &key,
                                    CommandReport::Refused,
                                );
                                service_error_name(err).to_owned()
                            }
                        }
                    });
                    submissions.push(json!({
                        "project": req.project,
                        "target": req.target.id.as_str(),
                        "revision": req.target.revision.as_str(),
                        "status": status,
                    }));
                }

                if !submissions.is_empty()
                    && let Some((mount, origin, call)) =
                        self.runner.state().active_installed_client_read()
                {
                    let read_state = harness.runtime.block_on(async {
                        match port.read_installed(origin, call).await {
                            Ok(page) => ReadState::Ready(page),
                            Err(ServiceError::Denied) => ReadState::Denied,
                            Err(ServiceError::Unavailable) => {
                                ReadState::Unavailable
                            }
                            Err(err) => {
                                ReadState::Error(ReadFailure::ReadFailed(
                                    service_error_name(err).to_owned(),
                                ))
                            }
                        }
                    });
                    self.runner
                        .state()
                        .apply_installed_client_read(mount, &read_state);
                    reads += 1;
                }

                self.runner.invalidate();
                self.settle();
                Ok(json!({
                    "reads": reads,
                    "read_statuses": read_statuses,
                    "submissions": submissions,
                }))
            }
            "use_bundled_root" => {
                self.ensure_packaged_fixture_root()?;
                self.settle();
                Ok(json!({ "ok": true }))
            }
            "composer_owner" => {
                let owner = self.runner.state().active_composer_owner();
                Ok(json!(owner))
            }
            other => Err(format!("unknown external_package action {other:?}")),
        }
    }
}
