//! Executes confirmed host effects with a durable, single handoff.

use std::{collections::BTreeSet, sync::Arc, time::Instant};

use heiko_ui_client::operation::create::{
    Frozen,
    Outcome,
    Receipt,
    Status,
    confirmation::Approved,
};
use heiko_ui_plugin::{
    agents::CreationGuard,
    client_services::{ClientServices, EffectAuthority, Error, Origin, Port},
    registry::HostFuture,
};

use super::{Registry, WeakRegistry};
pub use crate::store::client_effects::Resolution;
use crate::store::client_effects::{self, Ledger, State};

struct Provider(WeakRegistry);

impl Registry {
    pub fn client_service_port(&self) -> Port {
        Arc::new(Provider(self.downgrade()))
    }
}

impl ClientServices for Provider {
    fn enable_bundled_agent_form(
        &self,
        host: &str,
    ) -> Option<(Origin, heiko_ui_client::resolve::PublicPin)> {
        let registry = self.0.upgrade()?;
        let origin = registry.enable_bundled_agent_form(host)?;
        Some((origin, super::agent_effects::creation_pin().clone()))
    }

    fn effect_authority(
        &self,
        origin: &Origin,
        request: &Frozen,
    ) -> Result<EffectAuthority, Error> {
        let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
        registry
            .external_effects()
            .ok_or(Error::Unavailable)?
            .authority(origin, request)
    }

    fn create_approved(
        &self,
        approved: Approved,
    ) -> HostFuture<'_, Result<Outcome, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .external_effects()
                .ok_or(Error::Unavailable)?
                .execute(&registry, approved)
                .await
        })
    }

    fn effect_status(
        &self,
        origin: Origin,
        request: Frozen,
    ) -> HostFuture<'_, Result<Status, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .external_effects()
                .ok_or(Error::Unavailable)?
                .status(&registry, &origin, &request)
                .await
        })
    }
}

pub struct Grant {
    pub authority: EffectAuthority,
    pub provider_revision: String,
}

/// The provider determines which authenticated origins may make a request.
/// Reconciliation only looks up an effect already started by this host.
pub trait Handler: Send + Sync {
    fn authorize(
        &self,
        caller: &Origin,
        request: &Frozen,
    ) -> Result<Grant, Error>;

    fn invoke<'a>(
        &'a self,
        caller: &'a Origin,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution>;

    fn reconcile<'a>(
        &'a self,
        caller: &'a Origin,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution>;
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
        caller: &Origin,
        request: &Frozen,
    ) -> Result<EffectAuthority, Error> {
        Ok(self.grant(caller, request)?.authority)
    }

    fn grant(&self, caller: &Origin, request: &Frozen) -> Result<Grant, Error> {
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
        let approved = Arc::new(approved);
        let context = approved.context();
        let request = approved.request();
        let caller = Origin {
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
            let current = self.guard(&caller, request, &initial);
            let approval = Arc::clone(&approved);
            let current = Arc::new(move || {
                approval.is_current(Instant::now()) && current()
            });
            self.handler.invoke(&caller, request, current).await
        } else {
            Resolution::Rejected
        };
        if !ledger.finish(started, &result).await.map_err(storage)? {
            return Err(Error::Storage);
        }
        if !still_authorized() {
            return Err(Error::Denied);
        }
        Ok(outcome(result))
    }

    fn guard(
        &self,
        caller: &Origin,
        request: &Frozen,
        grant: &Grant,
    ) -> CreationGuard {
        let handler = self.handler.clone();
        let caller = caller.clone();
        let request = request.clone();
        let revision = grant.authority.revision;
        let provider = grant.provider_revision.clone();
        Arc::new(move || {
            handler.authorize(&caller, &request).is_ok_and(|latest| {
                latest.authority.revision == revision
                    && latest.authority.pin == request.request().pin
                    && latest.provider_revision == provider
            })
        })
    }

    pub(super) async fn status(
        &self,
        registry: &Registry,
        caller: &Origin,
        request: &Frozen,
    ) -> Result<Status, Error> {
        let grant = self.grant(caller, request)?;
        let ledger = open(registry).await?;
        self.recover(&caller.host, &ledger).await?;
        let id = request.request().id;
        let receipt = ledger.read(caller, id).await.map_err(storage)?;
        if !self.guard(caller, request, &grant)() {
            return Err(Error::Denied);
        }
        let Some(receipt) = receipt else {
            return Ok(Status::Unknown);
        };
        if receipt.operation.bytes() != request.bytes() {
            return Err(Error::ChangedPayload);
        }
        if receipt.provider_revision != grant.provider_revision {
            return Err(Error::Unavailable);
        }
        Ok(match receipt.state {
            State::Reserved | State::Started => Status::Pending,
            State::Finished(result) => Status::Finished(Receipt {
                id,
                outcome: outcome(result),
            }),
        })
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
                            let current =
                                self.guard(&caller, &receipt.operation, &grant);
                            self.handler
                                .reconcile(&caller, &receipt.operation, current)
                                .await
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

fn storage(error: client_effects::Error) -> Error {
    match error {
        client_effects::Error::ChangedPayload => Error::ChangedPayload,
        client_effects::Error::InvalidOrigin => Error::Denied,
        client_effects::Error::Busy | client_effects::Error::Storage(_) => {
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
