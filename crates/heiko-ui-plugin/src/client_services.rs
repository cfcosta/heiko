//! Host service boundary for validated client commands and private reads.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::{
    PackageId,
    bundle::Verified,
    operation::{Frozen, OperationId, Outcome, Status},
    read::{Cursor, FieldValue, Page},
    release::{
        Notice,
        chunks::{ChunkAnswer, ChunkRequest},
    },
    resolve::PublicPin,
};

use crate::{Services, registry::HostFuture};

/// Reserved for the host's installed client operation ledger.
pub const INSTALLED_PRINCIPAL: &str = "heiko-local-install";

/// Set by an authenticated connection or trusted local caller. It is not
/// part of any client-serialized input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub host: String,
    pub principal: String,
    pub package: PackageId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read {
    pub project: String,
    pub pin: PublicPin,
    pub method: String,
    pub arguments: BTreeMap<String, FieldValue>,
    pub cursor: Option<Cursor>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    Denied,
    Invalid,
    Overflow { limit: usize },
    RefreshRequired,
    ChangedPayload,
    Storage,
}

/// The pending future may be driven only after durable admission. A caller
/// can acknowledge delivery before awaiting the result.
pub enum Submission {
    Accepted(HostFuture<'static, Result<Outcome, Error>>),
    Refused(Outcome),
}

/// Verified client code from the local host's installed package registry.
#[derive(Clone)]
pub struct InstalledPresentation {
    pub archive: Verified,
    pub byte_len: u64,
    pub pins: BTreeMap<String, PublicPin>,
}

/// Exact installed archive reviewed for publication at the native window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseBuild {
    pub package: PackageId,
    pub version: String,
    pub digest: String,
    pub bytes: u64,
}

impl ReleaseBuild {
    pub fn from_archive(archive: &Verified) -> Self {
        Self {
            package: archive.metadata().package.clone(),
            version: archive.metadata().version.clone(),
            digest: archive.digest().to_owned(),
            bytes: archive.as_bytes().len() as u64,
        }
    }
}

/// Identity of the last source revision rendered by the local authoring window.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreviewedRelease {
    pub package: PackageId,
    pub version: String,
    pub source_digest: String,
}

impl PreviewedRelease {
    const FILE: &str = "client-preview.json";
    const MAX_BYTES: usize = 4096;

    pub fn load(dir: &std::path::Path) -> std::io::Result<Option<Self>> {
        use std::io::{self, Read as _};

        let file = match std::fs::File::open(dir.join(Self::FILE)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let mut bytes = Vec::new();
        file.take(Self::MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() > Self::MAX_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid preview identity size",
            ));
        }
        let preview: Self = serde_json::from_slice(&bytes)?;
        if preview.source_digest.len() != 64
            || !preview
                .source_digest
                .bytes()
                .all(|ch| ch.is_ascii_hexdigit())
            || preview.version.is_empty()
            || preview.version.len() > 128
            || preview.version.chars().any(char::is_control)
            || !heiko_ui_client::bundle::normalized_path(
                preview.package.as_str(),
            )
            || preview.package.as_str().starts_with('.')
            || preview.package.as_str().contains('/')
            || preview.package.as_str().chars().any(char::is_control)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid preview identity",
            ));
        }
        Ok(Some(preview))
    }

    pub fn store(&self, dir: &std::path::Path) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(self)?;
        if bytes.len() > Self::MAX_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "invalid preview identity size",
            ));
        }
        heiko_ai::files::write_private(&dir.join(Self::FILE), &bytes)
    }
}

pub struct EffectAuthority {
    pub pin: heiko_ui_client::resolve::PublicPin,
    pub revision:
        heiko_ui_client::operation::create::confirmation::GrantRevision,
    pub summary: heiko_ui_client::operation::create::confirmation::Summary,
}

pub trait ClientServices: Send + Sync {
    /// Returns the installed built-in issue editor's narrow record contract.
    fn bundled_issue_edit_pin(&self) -> Option<PublicPin> {
        None
    }

    /// Local native windows bind this capability to the activated bundled form.
    fn enable_bundled_agent_form(
        &self,
        _host: &str,
    ) -> Option<(Origin, PublicPin)> {
        None
    }
    fn effect_authority(
        &self,
        _origin: &Origin,
        _request: &heiko_ui_client::operation::create::Frozen,
    ) -> Result<EffectAuthority, Error> {
        Err(Error::Unavailable)
    }

    /// The implementation rechecks the current grant when admitting a side effect.
    fn create_approved(
        &self,
        _approval: heiko_ui_client::operation::create::confirmation::Approved,
    ) -> HostFuture<
        '_,
        Result<heiko_ui_client::operation::create::Outcome, Error>,
    > {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn effect_status(
        &self,
        _origin: Origin,
        _request: heiko_ui_client::operation::create::Frozen,
    ) -> HostFuture<'_, Result<heiko_ui_client::operation::create::Status, Error>>
    {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn installed_presentations(&self) -> Vec<InstalledPresentation> {
        Vec::new()
    }

    fn release_builds(&self) -> Vec<ReleaseBuild> {
        Vec::new()
    }

    /// Commits an exact archive reviewed in the trusted desktop window.
    fn publish_installed_release(
        &self,
        _host: String,
        _reviewed: ReleaseBuild,
    ) -> HostFuture<'_, Result<Notice, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    /// Observes committed changes to the authorized installed query's records.
    fn watch_installed_read(
        &self,
        _origin: &Origin,
        _read: &Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        None
    }

    /// Observes changes under the published client's regular host grants.
    fn watch_read(
        &self,
        _origin: &Origin,
        _read: &Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        None
    }

    /// Reads for a selected installed desktop package through the trusted host.
    fn read_installed(
        &self,
        _origin: Origin,
        _call: Read,
    ) -> HostFuture<'_, Result<Page, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    /// Admits an operation from a mounted local package through the trusted host.
    fn submit_installed(
        &self,
        _origin: Origin,
        _operation: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn status_installed(
        &self,
        _origin: Origin,
        _project: String,
        _operation: OperationId,
    ) -> HostFuture<'_, Result<Status, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn recover_installed(
        &self,
        _host: String,
    ) -> HostFuture<'_, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }

    fn release_chunk(
        &self,
        _origin: Origin,
        _request: ChunkRequest,
    ) -> HostFuture<'_, ChunkAnswer> {
        Box::pin(async { ChunkAnswer::Unavailable })
    }

    fn release_notice(
        &self,
        _host: String,
    ) -> HostFuture<'_, Result<Option<Notice>, Error>> {
        Box::pin(async { Ok(None) })
    }

    fn shared_graphs(
        &self,
        _host: String,
    ) -> HostFuture<'_, Vec<heiko_ui_client::graph::shared::Published>> {
        Box::pin(async { Vec::new() })
    }

    /// Reads a graph for this authorized caller only.
    fn read_graph(
        &self,
        _origin: Origin,
        _call: Read,
    ) -> HostFuture<'_, Result<heiko_ui_client::graph::GraphResult, Error>>
    {
        Box::pin(async { Err(Error::Unavailable) })
    }

    /// Resumes work durable at the previous shutdown.
    fn recover(&self) -> HostFuture<'_, Result<(), Error>> {
        Box::pin(async { Ok(()) })
    }

    fn read<'a>(
        &'a self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'a, Result<Page, Error>>;

    fn submit<'a>(
        &'a self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>>;

    fn status<'a>(
        &'a self,
        origin: Origin,
        project: String,
        operation: OperationId,
    ) -> HostFuture<'a, Result<Status, Error>>;

    fn consume<'a>(
        &'a self,
        _origin: Origin,
        _project: String,
        _operation: OperationId,
        _status: Status,
    ) -> HostFuture<'a, Result<bool, Error>> {
        Box::pin(async { Ok(false) })
    }
}

pub type Port = Arc<dyn ClientServices>;

pub fn port(services: &Services) -> Result<&Port, Error> {
    services.get::<Port>().ok_or(Error::Unavailable)
}
