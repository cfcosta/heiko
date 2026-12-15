//! Host service boundary for confirmed local plugin effects.

use std::sync::Arc;

use heiko_ui_client::{
    PackageId,
    operation::create::{
        Frozen,
        Outcome,
        Status,
        confirmation::{Approved, GrantRevision, Summary},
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

pub struct EffectAuthority {
    pub pin: PublicPin,
    pub revision: GrantRevision,
    pub summary: Summary,
}

pub trait ClientServices: Send + Sync {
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
        _request: &Frozen,
    ) -> Result<EffectAuthority, Error> {
        Err(Error::Unavailable)
    }

    /// The implementation rechecks the current grant when admitting a side effect.
    fn create_approved(
        &self,
        _approval: Approved,
    ) -> HostFuture<'_, Result<Outcome, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn effect_status(
        &self,
        _origin: Origin,
        _request: Frozen,
    ) -> HostFuture<'_, Result<Status, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }
}

pub type Port = Arc<dyn ClientServices>;

pub fn port(services: &Services) -> Result<&Port, Error> {
    services.get::<Port>().ok_or(Error::Unavailable)
}
