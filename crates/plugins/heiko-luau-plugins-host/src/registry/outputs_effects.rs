//! Authorized host-side `external_effects::Handler` for saving a specific
//! handed-over output under `heiko-outputs`'s original `~/Downloads` file grant
//! (GitHub issue #307).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, RwLock},
};

use base64::Engine as _;
use heiko_luau_plugins::{
    Uses,
    outputs_save::{
        DOWNLOADS_FOLDER,
        PROVIDER,
        PROVIDER_REVISION,
        SaveReceipt,
        SaveRequest,
        SaveValidationError,
        output_save_pin,
    },
};
use heiko_ui_client::{
    PackageId,
    operation::create::{
        Frozen,
        confirmation::{GrantRevision, Summary},
    },
};
use heiko_ui_plugin::{
    agents::CreationGuard,
    client_services::{EffectAuthority, Error},
    registry::HostFuture,
};
use serde_json::Value;

use super::{
    client_authority::Caller,
    external_effects::{Grant, Handler, Resolution},
};
use crate::store::Stores;

/// Maximum collision-safe filename suffixes tried (`name (2).ext` .. `name (1000).ext`).
const SAVE_TRIES: u32 = 1000;

/// Live host authorization state for `heiko-outputs` saves.
#[derive(Debug, Clone)]
pub struct OutputsPolicy {
    pub host: String,
    pub approved_clients: BTreeSet<(String, PackageId)>,
    pub projects: BTreeMap<String, BTreeSet<String>>,
    /// Whether `heiko-outputs` currently holds its original file write grant
    /// for `~/Downloads` on this host.
    pub downloads_write_grant: bool,
    /// Bumped whenever grants or host policy change so stale approvals fail.
    pub revision: GrantRevision,
}

impl OutputsPolicy {
    pub fn new(host: impl Into<String>, downloads_write_grant: bool) -> Self {
        Self {
            host: host.into(),
            approved_clients: BTreeSet::new(),
            projects: BTreeMap::new(),
            downloads_write_grant,
            revision: GrantRevision::new(),
        }
    }

    /// Authorizes `(principal, package)` to save outputs for `project`.
    pub fn allow_client(
        &mut self,
        principal: impl Into<String>,
        package: PackageId,
        project: impl Into<String>,
    ) {
        let principal = principal.into();
        self.approved_clients.insert((principal.clone(), package));
        self.projects
            .entry(principal)
            .or_default()
            .insert(project.into());
        self.revision = GrantRevision::new();
    }

    /// Revokes `heiko-outputs`'s `~/Downloads` write grant and bumps the
    /// revision so any in-flight or previously approved save is rejected.
    pub fn revoke_downloads_grant(&mut self) {
        self.downloads_write_grant = false;
        self.revision = GrantRevision::new();
    }

    /// Restores `heiko-outputs`'s `~/Downloads` write grant and bumps the
    /// revision.
    pub fn grant_downloads_write(&mut self) {
        self.downloads_write_grant = true;
        self.revision = GrantRevision::new();
    }
}

/// Host-local blob reader used by [`OutputsEffects`]. Blob bytes never leave
/// the host.
pub trait BlobSource: Send + Sync {
    fn read_blob<'a>(
        &'a self,
        project: &'a str,
        blob: &'a Value,
    ) -> HostFuture<'a, Result<Vec<u8>, String>>;
}

/// Default host blob reader backed by `crate::files::blobs_dir` and
/// `crate::files::blob`.
pub struct HostBlobSource {
    blobs_root: PathBuf,
}

impl HostBlobSource {
    pub fn new(blobs_root: PathBuf) -> Self {
        Self { blobs_root }
    }
}

impl BlobSource for HostBlobSource {
    fn read_blob<'a>(
        &'a self,
        project: &'a str,
        blob: &'a Value,
    ) -> HostFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            let dir =
                crate::files::blobs_dir(&self.blobs_root, PROVIDER, project);
            let encoded =
                crate::files::blob(dir, blob).await.map_err(|error| {
                    format!("Cannot read output blob: {error:#}")
                })?;
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|error| format!("Cannot decode output blob: {error}"))
        })
    }
}

/// Host-local collision-safe writer into `~/Downloads`.
pub trait FileSink: Send + Sync {
    /// Writes `bytes` into `~/Downloads` under `filename` (or `stem (2).ext`,
    /// etc.), returning the created file's base name.
    fn write_collision_safe<'a>(
        &'a self,
        filename: &'a str,
        bytes: &'a [u8],
    ) -> HostFuture<'a, Result<String, String>>;
}

/// Production [`FileSink`] writing strictly inside a single `downloads_dir`
/// using `O_CREAT | O_EXCL` (`create_new(true)`) so existing files are never
/// overwritten.
pub struct HostFileSink {
    downloads_dir: PathBuf,
}

impl HostFileSink {
    pub fn new(downloads_dir: PathBuf) -> Self {
        Self { downloads_dir }
    }

    pub fn downloads_dir(&self) -> &Path {
        &self.downloads_dir
    }
}

impl FileSink for HostFileSink {
    fn write_collision_safe<'a>(
        &'a self,
        filename: &'a str,
        bytes: &'a [u8],
    ) -> HostFuture<'a, Result<String, String>> {
        Box::pin(async move {
            use tokio::io::AsyncWriteExt as _;

            if filename.is_empty()
                || matches!(filename, "." | "..")
                || filename.contains(['/', '\\', '\0'])
                || filename.chars().any(char::is_control)
            {
                return Err("invalid output filename".into());
            }
            tokio::fs::create_dir_all(&self.downloads_dir)
                .await
                .map_err(|error| {
                    format!("Cannot create Downloads folder: {error}")
                })?;
            let canon_root =
                tokio::fs::canonicalize(&self.downloads_dir).await.map_err(
                    |error| format!("Cannot resolve Downloads folder: {error}"),
                )?;
            let base = canon_root.join(filename);
            if base.parent() != Some(canon_root.as_path()) {
                return Err("output path escapes Downloads folder".into());
            }
            for n in 1..=SAVE_TRIES {
                let target = numbered(&base, n);
                let opened = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&target)
                    .await;
                let mut file = match opened {
                    Ok(file) => file,
                    Err(error)
                        if error.kind()
                            == std::io::ErrorKind::AlreadyExists =>
                    {
                        continue;
                    }
                    Err(error) => {
                        return Err(format!("Cannot save {filename}: {error}"));
                    }
                };
                let written: std::io::Result<()> = async {
                    file.write_all(bytes).await?;
                    file.sync_all().await
                }
                .await;
                if let Err(error) = written {
                    let _ = tokio::fs::remove_file(&target).await;
                    return Err(format!("Cannot save {filename}: {error}"));
                }
                let created_name = target
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or_else(|| "invalid saved filename".to_owned())?;
                return Ok(created_name.to_owned());
            }
            Err(format!(
                "Cannot save {filename}: {SAVE_TRIES} files of that name already exist"
            ))
        })
    }
}

fn numbered(path: &Path, n: u32) -> PathBuf {
    if n < 2 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({n}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({n})"),
    };
    path.with_file_name(name)
}

/// Host `external_effects::Handler` for `heiko-outputs.save/save_output`.
pub struct OutputsEffects {
    stores: Arc<Stores>,
    policy: Arc<RwLock<OutputsPolicy>>,
    blobs: Arc<dyn BlobSource>,
    sink: Arc<dyn FileSink>,
}

impl OutputsEffects {
    pub fn new(
        stores: Arc<Stores>,
        policy: Arc<RwLock<OutputsPolicy>>,
        blobs_root: PathBuf,
        downloads_dir: PathBuf,
    ) -> Self {
        Self::with_io(
            stores,
            policy,
            Arc::new(HostBlobSource::new(blobs_root)),
            Arc::new(HostFileSink::new(downloads_dir)),
        )
    }

    pub fn with_io(
        stores: Arc<Stores>,
        policy: Arc<RwLock<OutputsPolicy>>,
        blobs: Arc<dyn BlobSource>,
        sink: Arc<dyn FileSink>,
    ) -> Self {
        Self {
            stores,
            policy,
            blobs,
            sink,
        }
    }

    /// Checks whether a plugin's allowed [`Uses`] carries the original file
    /// write grant for `~/Downloads`.
    pub fn has_downloads_grant(uses: &Uses) -> bool {
        uses.files.iter().any(|folder| folder == DOWNLOADS_FOLDER)
            && uses.writes.iter().any(|folder| folder == DOWNLOADS_FOLDER)
    }

    async fn read_matching_record(
        &self,
        req: &SaveRequest,
    ) -> Result<Option<(Value, Value)>, String> {
        let kv = self.stores.of(PROVIDER, &req.project).await?;
        let session = kv.session().await;
        let Some(record) = session.get(&req.store_key()).await? else {
            return Ok(None);
        };
        let matches_run =
            record.get("run").and_then(Value::as_str) == Some(req.run.as_str());
        let matches_path = record.get("path").and_then(Value::as_str)
            == Some(req.path.as_str());
        let matches_version =
            record.get("version").and_then(Value::as_u64) == Some(req.version);
        let Some(blob) = record.get("blob").filter(|value| !value.is_null())
        else {
            return Ok(None);
        };
        if matches_run && matches_path && matches_version {
            Ok(Some((record.clone(), blob.clone())))
        } else {
            Ok(None)
        }
    }

    /// Conditional store commit matching `expect: { [key] = exact_record }`.
    /// Returns `Ok(true)` if the exact record was still current and updated, or
    /// `Ok(false)` if a newer hand-over replaced it while the write was in
    /// flight (in which case the newer row is left untouched).
    async fn commit_saved_marker(
        &self,
        project: &str,
        key: &str,
        expected_record: &Value,
        saved_label: &str,
    ) -> Result<bool, String> {
        let kv = self.stores.of(PROVIDER, project).await?;
        let mut session = kv.session().await;
        let current = session.get(key).await?;
        if current.as_ref() != Some(expected_record) {
            return Ok(false);
        }
        let mut updated = expected_record.clone();
        let Some(map) = updated.as_object_mut() else {
            return Ok(false);
        };
        map.insert("state".into(), Value::String("saved".into()));
        map.insert("saved".into(), Value::String(saved_label.to_owned()));
        session.try_put(key, updated)?;
        session.commit().await?;
        Ok(true)
    }
}

impl Handler for OutputsEffects {
    fn authorize(
        &self,
        caller: &Caller,
        request: &Frozen,
    ) -> Result<Grant, Error> {
        let parsed =
            SaveRequest::from_frozen(request).map_err(|err| match err {
                SaveValidationError::PinMismatch
                | SaveValidationError::MethodMismatch
                | SaveValidationError::UntrustedDestination => Error::Denied,
                _ => Error::Invalid,
            })?;
        let policy = self.policy.read().expect("outputs save policy");
        if policy.host.is_empty()
            || policy.host != caller.host
            || parsed.host != caller.host
            || !policy.downloads_write_grant
            || !policy
                .approved_clients
                .contains(&(caller.principal.clone(), caller.package.clone()))
            || !policy
                .projects
                .get(&caller.principal)
                .is_some_and(|projects| projects.contains(&parsed.project))
        {
            return Err(Error::Denied);
        }
        let filename = parsed.safe_filename().map_err(|_| Error::Invalid)?;
        Ok(Grant {
            authority: EffectAuthority {
                pin: output_save_pin().clone(),
                revision: policy.revision,
                summary: Summary {
                    purpose: "Save output to Downloads",
                    target: format!(
                        "{}/{} on {}",
                        DOWNLOADS_FOLDER,
                        filename.chars().take(64).collect::<String>(),
                        parsed.host.chars().take(64).collect::<String>(),
                    ),
                    options: request.request().arguments.len(),
                },
            },
            provider_revision: PROVIDER_REVISION.into(),
        })
    }

    fn invoke<'a>(
        &'a self,
        _caller: &'a Caller,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        Box::pin(async move {
            let Ok(parsed) = SaveRequest::from_frozen(request) else {
                return Resolution::Rejected;
            };
            let Ok(filename) = parsed.safe_filename().map(str::to_owned) else {
                return Resolution::Rejected;
            };
            if !current() {
                return Resolution::Rejected;
            }
            let (expected_record, blob) =
                match self.read_matching_record(&parsed).await {
                    Ok(Some(found)) => found,
                    Ok(None) => return Resolution::Rejected,
                    Err(_) => return Resolution::NeedsReview,
                };
            if !current() {
                return Resolution::Rejected;
            }
            let bytes = match self.blobs.read_blob(&parsed.project, &blob).await
            {
                Ok(bytes) => bytes,
                Err(_) => return Resolution::Rejected,
            };
            if !current() {
                return Resolution::Rejected;
            }
            let saved_name =
                match self.sink.write_collision_safe(&filename, &bytes).await {
                    Ok(name) => name,
                    Err(_) => return Resolution::NeedsReview,
                };
            let saved_label = SaveReceipt::saved_label(&saved_name);
            let key = parsed.store_key();
            if self
                .commit_saved_marker(
                    &parsed.project,
                    &key,
                    &expected_record,
                    &saved_label,
                )
                .await
                .is_err()
            {
                return Resolution::NeedsReview;
            }
            let receipt = SaveReceipt {
                operation_id: request.request().id,
                host: parsed.host,
                version: parsed.version,
                saved_label,
            };
            match receipt.encode_repository_ref() {
                Ok(repository) => Resolution::Applied { repository },
                Err(_) => Resolution::NeedsReview,
            }
        })
    }

    fn reconcile<'a>(
        &'a self,
        _caller: &'a Caller,
        _request: &'a Frozen,
        _current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        // After a crash while `State::Started`, Downloads files do not carry an
        // OperationId lease, so we cannot distinguish a partial/completed write
        // from another save without risking a duplicate copy or false success.
        Box::pin(async move { Resolution::NeedsReview })
    }
}
