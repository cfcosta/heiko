//! Executes confirmed host effects with a durable, single handoff.

use std::{collections::BTreeSet, sync::Arc, time::Instant};

use heiko_ui_client::operation::create::{
    Frozen,
    Outcome,
    RepositoryRef,
    confirmation::Approved,
};
use heiko_ui_plugin::{
    client_services::{EffectAuthority, Error},
    registry::HostFuture,
};

use super::{Registry, client_authority::Caller};
pub use crate::store::client_effects::Resolution;
use crate::store::{
    client_effects::{Ledger, State},
    client_receipts,
};

pub struct Grant {
    pub authority: EffectAuthority,
    pub provider_revision: String,
}

/// The provider determines which authenticated origins may make a request.
/// Reconciliation only looks up an effect already started by this host.
pub trait Handler: Send + Sync {
    fn authorize(
        &self,
        caller: &Caller,
        request: &Frozen,
    ) -> Result<Grant, Error>;

    fn invoke<'a>(
        &'a self,
        caller: &'a Caller,
        request: &'a Frozen,
    ) -> HostFuture<'a, Resolution>;

    fn reconcile<'a>(
        &'a self,
        caller: &'a Caller,
        request: &'a Frozen,
    ) -> HostFuture<'a, Option<RepositoryRef>>;
}

pub(super) struct Effects {
    handler: Arc<dyn Handler>,
    recovered: tokio::sync::Mutex<BTreeSet<String>>,
}

impl Effects {
    pub(super) fn new(handler: Arc<dyn Handler>) -> Self {
        Self {
            handler,
            recovered: Default::default(),
        }
    }

    pub(super) fn authority(
        &self,
        caller: &Caller,
        request: &Frozen,
    ) -> Result<EffectAuthority, Error> {
        Ok(self.grant(caller, request)?.authority)
    }

    fn grant(&self, caller: &Caller, request: &Frozen) -> Result<Grant, Error> {
        let grant = self.handler.authorize(caller, request)?;
        if grant.authority.pin != request.request().pin
            || grant.provider_revision.is_empty()
            || grant.provider_revision.len() > 256
        {
            return Err(Error::Unavailable);
        }
        Ok(grant)
    }

    pub(super) async fn execute(
        &self,
        registry: &Registry,
        approved: Approved,
    ) -> Result<Outcome, Error> {
        let context = approved.context();
        let request = approved.request();
        let caller = Caller {
            host: context.host.clone(),
            principal: context.principal.clone(),
            package: context.owner.package.clone(),
        };
        let initial = self.grant(&caller, request)?;
        if !approved.is_current(Instant::now())
            || initial.authority.revision != context.grant_revision
        {
            return Err(Error::Denied);
        }
        let ledger = open(registry).await?;
        self.recover(&caller.host, &ledger).await?;
        let receipt = ledger
            .reserve(&caller, request, &initial.provider_revision)
            .await
            .map_err(storage)?;
        let still_authorized = || {
            approved.is_current(Instant::now())
                && self.grant(&caller, request).is_ok_and(|latest| {
                    latest.authority.revision == context.grant_revision
                        && latest.provider_revision == initial.provider_revision
                })
        };
        if let State::Finished(result) = receipt.state {
            return if still_authorized() {
                Ok(outcome(result))
            } else {
                Err(Error::Denied)
            };
        }
        if !still_authorized() {
            ledger
                .reject_reserved(&caller, request)
                .await
                .map_err(storage)?;
            return Err(Error::Denied);
        }
        let Some(started) =
            ledger.start(&caller, request).await.map_err(storage)?
        else {
            let receipt = ledger
                .read(&caller, request.request().id)
                .await
                .map_err(storage)?;
            return match receipt.map(|receipt| receipt.state) {
                Some(State::Finished(result)) if still_authorized() => {
                    Ok(outcome(result))
                }
                _ => Err(Error::Unavailable),
            };
        };
        let result = if still_authorized() {
            self.handler.invoke(&caller, request).await
        } else {
            Resolution::Rejected
        };
        if !ledger.finish(started, &result).await.map_err(storage)? {
            return Err(Error::Storage);
        }
        Ok(outcome(result))
    }

    pub(super) async fn recover_host(
        &self,
        registry: &Registry,
        host: &str,
    ) -> Result<(), Error> {
        let ledger = open(registry).await?;
        self.recover(host, &ledger).await
    }

    async fn recover(&self, host: &str, ledger: &Ledger) -> Result<(), Error> {
        let mut recovered = self.recovered.lock().await;
        if recovered.contains(host) {
            return Ok(());
        }
        loop {
            let previous = ledger.recoverable(host).await.map_err(storage)?;
            if previous.is_empty() {
                break;
            }
            for (caller, receipt, lease) in previous {
                if let Some(lease) = lease {
                    let result = match self.grant(&caller, &receipt.operation) {
                        Ok(grant)
                            if grant.provider_revision
                                == receipt.provider_revision =>
                        {
                            self.handler
                                .reconcile(&caller, &receipt.operation)
                                .await
                                .map_or(Resolution::NeedsReview, |repository| {
                                    Resolution::Applied { repository }
                                })
                        }
                        _ => Resolution::NeedsReview,
                    };
                    ledger.finish(lease, &result).await.map_err(storage)?;
                } else {
                    ledger
                        .reject_reserved(&caller, &receipt.operation)
                        .await
                        .map_err(storage)?;
                }
            }
        }
        recovered.insert(host.to_owned());
        Ok(())
    }
}

async fn open(registry: &Registry) -> Result<Arc<Ledger>, Error> {
    registry.stores().client_effects().await.map_err(storage)
}

fn storage(error: client_receipts::Error) -> Error {
    match error {
        client_receipts::Error::ChangedPayload => Error::ChangedPayload,
        client_receipts::Error::InvalidOrigin => Error::Denied,
        client_receipts::Error::Busy | client_receipts::Error::Storage(_) => {
            Error::Storage
        }
    }
}

fn outcome(result: Resolution) -> Outcome {
    match result {
        Resolution::Applied { repository } => Outcome::Created { repository },
        Resolution::Rejected => Outcome::Rejected,
        Resolution::NeedsReview => Outcome::NeedsReview,
    }
}

#[cfg(test)]
mod tests;
