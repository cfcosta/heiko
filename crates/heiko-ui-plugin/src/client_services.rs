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

pub trait ClientServices: Send + Sync {
    fn installed_presentations(&self) -> Vec<InstalledPresentation> {
        Vec::new()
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
