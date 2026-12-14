//! Typed host-save contract for `heiko-outputs` (GitHub issue #307).
//!
//! Binds a user-approved save action to an exact `(project, run, path, version,
//! host, destination)` tuple and a pinned `ServiceContract` so the host never
//! writes an older or different output version, never writes outside the
//! original `~/Downloads` grant, and never streams blob bytes to a phone.

use std::{collections::BTreeMap, fmt, sync::LazyLock};

use heiko_ui_client::{
    ContractError,
    PackageId,
    contract::ServiceContract,
    imports::ServiceImport,
    operation::{
        OperationId,
        create::{Frozen, Outcome, RepositoryRef},
    },
    resolve::{
        PublicPin,
        PublishedService,
        Resolution as Resolved,
        Resolutions,
        resolve,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Provider package name for handed-over run outputs.
pub const PROVIDER: &str = "heiko-outputs";

/// Public host-scoped service name for saving an output on the computer.
pub const SERVICE: &str = "heiko-outputs.save";

/// Command method name in [`output_save_pin`].
pub const METHOD: &str = "save_output";

/// The only folder authorized by `heiko-outputs`'s original file write grant.
pub const DOWNLOADS_FOLDER: &str = "~/Downloads";

/// Provider revision recorded in the durable external-effect ledger.
pub const PROVIDER_REVISION: &str = "native-outputs-save-v1";

const MAX_PROJECT_BYTES: usize = 128;
const MAX_RUN_BYTES: usize = 256;
const MAX_PATH_BYTES: usize = 1024;
const MAX_HOST_BYTES: usize = 256;

/// Returns the resolved, pinned `ServiceContract` for host-side output saves.
pub fn output_save_pin() -> &'static PublicPin {
    static PIN: LazyLock<PublicPin> = LazyLock::new(|| {
        let contract = ServiceContract::parse_json(
            r#"{
                "save": {
                    "version": 1,
                    "scope": "host",
                    "row": {},
                    "commands": {
                        "save_output": {
                            "target": "create",
                            "returns": "repository",
                            "handler": "effect",
                            "offline": "online_only",
                            "arguments": {
                                "project_key": "nonempty_string",
                                "run": "nonempty_string",
                                "output_path": "nonempty_string",
                                "output_version": "nonempty_string",
                                "computer": "nonempty_string",
                                "destination": "nonempty_string"
                            }
                        }
                    }
                }
            }"#,
        )
        .expect("native outputs save schema");
        let schema = &contract.0["save"];
        let pins = resolve(
            &PackageId::new("heiko"),
            &[],
            &[PublishedService {
                provider: PackageId::new(PROVIDER),
                name: SERVICE.into(),
                schema: schema.clone(),
            }],
            &Default::default(),
            [(
                "outputs_save".into(),
                ServiceImport {
                    service: SERVICE.into(),
                    version: schema.version,
                    queries: Default::default(),
                    commands: [METHOD.into()].into(),
                    optional: false,
                },
            )],
            &Resolutions::new(),
        )
        .expect("native outputs save pin");
        let Resolved::Available(pin) = &pins["outputs_save"] else {
            unreachable!("native outputs save provider is available")
        };
        pin.public.clone()
    });
    &PIN
}

/// Validation failure for an output save request or receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveValidationError {
    PinMismatch,
    MethodMismatch,
    InvalidProject,
    InvalidRun,
    InvalidPath,
    InvalidVersion,
    InvalidHost,
    UntrustedDestination,
    MalformedPayload,
    ReceiptMismatch,
}

impl fmt::Display for SaveValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::PinMismatch => "output save pin does not match host contract",
            Self::MethodMismatch => {
                "output save method does not match host contract"
            }
            Self::InvalidProject => "invalid project identifier",
            Self::InvalidRun => "invalid run identifier",
            Self::InvalidPath => "invalid workspace-relative output path",
            Self::InvalidVersion => "output version must be a positive integer",
            Self::InvalidHost => "invalid target host identifier",
            Self::UntrustedDestination => {
                "destination must be the original ~/Downloads folder"
            }
            Self::MalformedPayload => "malformed output save payload",
            Self::ReceiptMismatch => {
                "save receipt does not match the operation"
            }
        };
        f.write_str(message)
    }
}

impl std::error::Error for SaveValidationError {}

/// Exact handed-over output save request bound to one version and computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRequest {
    pub project: String,
    pub run: String,
    pub path: String,
    pub version: u64,
    pub host: String,
    pub destination: String,
}

impl SaveRequest {
    /// Validates every field before freezing or executing on the host.
    pub fn validate(&self) -> Result<(), SaveValidationError> {
        check_segment(&self.project, MAX_PROJECT_BYTES)
            .map_err(|_| SaveValidationError::InvalidProject)?;
        check_segment(&self.run, MAX_RUN_BYTES)
            .map_err(|_| SaveValidationError::InvalidRun)?;
        check_workspace_path(&self.path)?;
        if self.version == 0 {
            return Err(SaveValidationError::InvalidVersion);
        }
        check_host(&self.host)?;
        if self.destination != DOWNLOADS_FOLDER {
            return Err(SaveValidationError::UntrustedDestination);
        }
        let _ = self.safe_filename()?;
        Ok(())
    }

    /// Store key used by `heiko-outputs`: `output/<run>/<path>`.
    pub fn store_key(&self) -> String {
        format!("output/{}/{}", self.run, self.path)
    }

    /// Safe final file name derived strictly from the validated workspace path.
    pub fn safe_filename(&self) -> Result<&str, SaveValidationError> {
        check_workspace_path(&self.path)?;
        let name = self
            .path
            .rsplit('/')
            .next()
            .ok_or(SaveValidationError::InvalidPath)?;
        if name.is_empty()
            || matches!(name, "." | "..")
            || name.contains(['/', '\\', '\0'])
            || name.chars().any(char::is_control)
        {
            return Err(SaveValidationError::InvalidPath);
        }
        Ok(name)
    }

    /// Freezes this validated request under [`output_save_pin`] for one
    /// [`OperationId`].
    pub fn freeze(&self, id: OperationId) -> Result<Frozen, ContractError> {
        self.validate().map_err(|err| ContractError {
            path: "outputs_save".to_owned(),
            message: err.to_string(),
        })?;
        let arguments = BTreeMap::from([
            ("project_key".to_owned(), json!(self.project)),
            ("run".to_owned(), json!(self.run)),
            ("output_path".to_owned(), json!(self.path)),
            ("output_version".to_owned(), json!(self.version.to_string())),
            ("computer".to_owned(), json!(self.host)),
            ("destination".to_owned(), json!(self.destination)),
        ]);
        Frozen::submit(
            id,
            output_save_pin(),
            METHOD,
            &arguments,
            &BTreeMap::new(),
        )
    }

    /// Decodes and validates a [`SaveRequest`] from a frozen host operation.
    pub fn from_frozen(frozen: &Frozen) -> Result<Self, SaveValidationError> {
        let checked = frozen.request();
        if &checked.pin != output_save_pin() {
            return Err(SaveValidationError::PinMismatch);
        }
        if checked.method != METHOD {
            return Err(SaveValidationError::MethodMismatch);
        }
        let string = |key: &str| -> Result<String, SaveValidationError> {
            checked
                .arguments
                .get(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or(SaveValidationError::MalformedPayload)
        };
        let version_raw = string("output_version")?;
        let version = parse_positive_decimal(&version_raw)?;
        let request = Self {
            project: string("project_key")?,
            run: string("run")?,
            path: string("output_path")?,
            version,
            host: string("computer")?,
            destination: string("destination")?,
        };
        request.validate()?;
        Ok(request)
    }
}

/// Terminal receipt carrying the exact computer, version, and saved label.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveReceipt {
    pub operation_id: OperationId,
    pub host: String,
    pub version: u64,
    pub saved_label: String,
}

impl SaveReceipt {
    /// Human-readable label matching `heiko-outputs`: `~/Downloads/<file>`.
    pub fn saved_label(filename: &str) -> String {
        format!("{DOWNLOADS_FOLDER}/{filename}")
    }

    /// Encodes this receipt into the `RepositoryRef` carried by
    /// `external_effects::Resolution::Applied`.
    pub fn encode_repository_ref(
        &self,
    ) -> Result<RepositoryRef, ContractError> {
        self.validate().map_err(|err| ContractError {
            path: "outputs_save.receipt".to_owned(),
            message: err.to_string(),
        })?;
        let encoded =
            serde_json::to_string(self).map_err(|err| ContractError {
                path: "outputs_save.receipt".to_owned(),
                message: err.to_string(),
            })?;
        RepositoryRef::try_from(encoded)
    }

    /// Decodes a [`SaveReceipt`] from a terminal [`RepositoryRef`].
    pub fn from_repository_ref(
        reference: &RepositoryRef,
    ) -> Result<Self, SaveValidationError> {
        let receipt: Self = serde_json::from_str(reference.as_str())
            .map_err(|_| SaveValidationError::MalformedPayload)?;
        receipt.validate()?;
        Ok(receipt)
    }

    fn validate(&self) -> Result<(), SaveValidationError> {
        check_host(&self.host)?;
        if self.version == 0 {
            return Err(SaveValidationError::InvalidVersion);
        }
        let Some(filename) = self
            .saved_label
            .strip_prefix(&format!("{DOWNLOADS_FOLDER}/"))
        else {
            return Err(SaveValidationError::UntrustedDestination);
        };
        if filename.is_empty()
            || matches!(filename, "." | "..")
            || filename.contains(['/', '\\', '\0'])
            || filename.chars().any(char::is_control)
        {
            return Err(SaveValidationError::UntrustedDestination);
        }
        Ok(())
    }
}

/// Typed host-save resolution mapped from `operation::create::Outcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum SaveResolution {
    Saved(SaveReceipt),
    Rejected,
    NeedsReview,
}

impl SaveResolution {
    /// Converts a terminal external-effect [`Outcome`] into a typed
    /// [`SaveResolution`], verifying that any receipt belongs to `operation_id`.
    pub fn from_outcome(
        operation_id: OperationId,
        outcome: &Outcome,
    ) -> Result<Self, SaveValidationError> {
        match outcome {
            Outcome::Created { repository } => {
                let receipt = SaveReceipt::from_repository_ref(repository)?;
                if receipt.operation_id != operation_id {
                    return Err(SaveValidationError::ReceiptMismatch);
                }
                Ok(Self::Saved(receipt))
            }
            Outcome::Rejected => Ok(Self::Rejected),
            Outcome::NeedsReview => Ok(Self::NeedsReview),
        }
    }
}

fn check_segment(value: &str, max_bytes: usize) -> Result<(), ()> {
    if value.is_empty()
        || value.len() > max_bytes
        || value.trim() != value
        || matches!(value, "." | "..")
        || value.contains(['/', '\\', '\0'])
        || value.chars().any(char::is_control)
    {
        Err(())
    } else {
        Ok(())
    }
}

fn check_host(host: &str) -> Result<(), SaveValidationError> {
    if host.is_empty()
        || host.len() > MAX_HOST_BYTES
        || host.trim() != host
        || host.chars().any(char::is_control)
    {
        Err(SaveValidationError::InvalidHost)
    } else {
        Ok(())
    }
}

fn check_workspace_path(path: &str) -> Result<(), SaveValidationError> {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.trim() != path
        || path.starts_with('/')
        || path.starts_with('~')
        || path.ends_with('/')
        || path.contains(['\\', '\0'])
        || path.chars().any(char::is_control)
    {
        return Err(SaveValidationError::InvalidPath);
    }
    for segment in path.split('/') {
        if segment.is_empty() || matches!(segment, "." | "..") {
            return Err(SaveValidationError::InvalidPath);
        }
    }
    Ok(())
}

fn parse_positive_decimal(raw: &str) -> Result<u64, SaveValidationError> {
    if raw.is_empty()
        || raw.len() > 20
        || raw.starts_with('0')
        || !raw.bytes().all(|byte| byte.is_ascii_digit())
    {
        return Err(SaveValidationError::InvalidVersion);
    }
    raw.parse::<u64>()
        .ok()
        .filter(|version| *version >= 1)
        .ok_or(SaveValidationError::InvalidVersion)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_request() -> SaveRequest {
        SaveRequest {
            project: "proj-1".into(),
            run: "run-1".into(),
            path: "reports/latency.md".into(),
            version: 2,
            host: "workstation".into(),
            destination: DOWNLOADS_FOLDER.into(),
        }
    }

    #[test]
    fn output_save_pin_and_request_roundtrip() {
        let req = sample_request();
        let id = OperationId::new();
        let frozen = req.freeze(id).unwrap();
        let decoded = SaveRequest::from_frozen(&frozen).unwrap();
        assert_eq!(decoded, req);
        assert_eq!(decoded.store_key(), "output/run-1/reports/latency.md");
        assert_eq!(decoded.safe_filename().unwrap(), "latency.md");
    }

    #[test]
    fn rejects_untrusted_destination_traversal_and_zero_version() {
        let id = OperationId::new();

        let mut bad_dest = sample_request();
        bad_dest.destination = "/tmp".into();
        assert_eq!(
            bad_dest.validate(),
            Err(SaveValidationError::UntrustedDestination)
        );
        assert!(bad_dest.freeze(id).is_err());

        let mut traversal = sample_request();
        traversal.path = "../secrets.txt".into();
        assert_eq!(traversal.validate(), Err(SaveValidationError::InvalidPath));

        let mut zero_version = sample_request();
        zero_version.version = 0;
        assert_eq!(
            zero_version.validate(),
            Err(SaveValidationError::InvalidVersion)
        );
    }

    #[test]
    fn receipt_and_resolution_roundtrip_and_check_operation_id() {
        let id = OperationId::new();
        let receipt = SaveReceipt {
            operation_id: id,
            host: "workstation".into(),
            version: 3,
            saved_label: SaveReceipt::saved_label("latency (2).md"),
        };
        let repo_ref = receipt.encode_repository_ref().unwrap();
        let outcome = Outcome::Created {
            repository: repo_ref,
        };
        assert_eq!(
            SaveResolution::from_outcome(id, &outcome).unwrap(),
            SaveResolution::Saved(receipt)
        );
        assert_eq!(
            SaveResolution::from_outcome(OperationId::new(), &outcome),
            Err(SaveValidationError::ReceiptMismatch)
        );
        assert_eq!(
            SaveResolution::from_outcome(id, &Outcome::Rejected).unwrap(),
            SaveResolution::Rejected
        );
        assert_eq!(
            SaveResolution::from_outcome(id, &Outcome::NeedsReview).unwrap(),
            SaveResolution::NeedsReview
        );
    }
}
