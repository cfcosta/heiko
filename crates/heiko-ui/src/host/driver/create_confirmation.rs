//! The local host rechecks the mounted package's authority at confirmation.

use std::{
    sync::{Arc, Mutex, Weak},
    time::Instant,
};

use heiko_ui_client::{
    binding::{MountId, Owner},
    operation::create::{
        Frozen,
        Outcome,
        Receipt,
        Status,
        confirmation::{Context, Gate, GrantRevision, Refusal, Review, Ticket},
    },
};
use heiko_ui_plugin::{
    Services,
    client_services::{
        self,
        EffectAuthority,
        Error,
        INSTALLED_PRINCIPAL,
        Origin,
        Port,
    },
};

use super::{Host, HostEventsTx};

fn port(host: &Host) -> Result<Port, Error> {
    client_services::port(&host.provided(Services::default())).cloned()
}

/// A live native mount's entry point for host-scoped effect confirmation.
pub struct LocalEffectSession {
    host: Weak<Host>,
    origin: Origin,
    owner: Owner,
    mount: MountId,
    gate: Mutex<Gate>,
}

impl HostEventsTx {
    pub fn enable_bundled_agent_form(
        &self,
    ) -> Option<(Origin, heiko_ui_client::resolve::PublicPin)> {
        let host = self.host.upgrade()?;
        port(&host)
            .ok()?
            .enable_bundled_agent_form(&host.effect_host.to_string())
    }

    pub fn effect_session(
        &self,
        origin: Origin,
        owner: Owner,
        mount: MountId,
    ) -> LocalEffectSession {
        LocalEffectSession {
            host: self.host.clone(),
            origin,
            owner,
            mount,
            gate: Mutex::new(Gate::default()),
        }
    }
}

impl LocalEffectSession {
    pub fn review(&self, request: Frozen) -> Result<Review, Error> {
        let (_, service) = self.current_port()?;
        let authority = service.effect_authority(&self.origin, &request)?;
        self.gate
            .lock()
            .expect("confirmation gate not poisoned")
            .review(
                self.context(authority.revision),
                &authority.pin,
                request,
                authority.summary,
                Instant::now(),
            )
            .map_err(error)
    }

    pub async fn confirm(
        &self,
        ticket: Ticket,
        request: Frozen,
    ) -> Result<Outcome, Error> {
        self.confirm_correlated(ticket, request)
            .await
            .map(|receipt| receipt.outcome)
    }

    pub async fn confirm_correlated(
        &self,
        ticket: Ticket,
        request: Frozen,
    ) -> Result<Receipt, Error> {
        let id = request.request().id;
        let (host, service) = self.current_port()?;
        let _active = host.job();
        let EffectAuthority { pin, revision, .. } =
            service.effect_authority(&self.origin, &request)?;
        let approved = self
            .gate
            .lock()
            .expect("confirmation gate not poisoned")
            .approve(
                ticket,
                &self.context(revision),
                &pin,
                &request,
                Instant::now(),
            )
            .map_err(error)?;
        // The durable effect is scoped to this replica. Persist its identity
        // before the first handoff so a fresh profile can recover the result.
        host.save_crdt().await.map_err(|_| Error::Unavailable)?;
        if !approved.is_current(Instant::now()) {
            return Err(Error::Denied);
        }
        let outcome = service.create_approved(approved).await?;
        Ok(Receipt { id, outcome })
    }

    pub async fn status(&self, request: Frozen) -> Result<Status, Error> {
        self.require_connected()?;
        let (host, service) = self.current_port()?;
        let _active = host.job();
        let outcome =
            service.effect_status(self.origin.clone(), request).await?;
        self.require_connected()?;
        Ok(outcome)
    }

    pub fn cancel(
        &self,
        ticket: Ticket,
        request: &Frozen,
    ) -> Result<(), Error> {
        if !ticket.matches_request(request) {
            return Err(Error::ChangedPayload);
        }
        let (_, service) = self.current_port()?;
        let authority = service.effect_authority(&self.origin, request)?;
        self.gate
            .lock()
            .expect("confirmation gate not poisoned")
            .decline(ticket, &self.context(authority.revision), Instant::now())
            .map_err(error)
    }

    pub fn disconnect(&self) {
        self.gate
            .lock()
            .expect("confirmation gate not poisoned")
            .disconnect();
    }

    fn current_port(&self) -> Result<(Arc<Host>, Port), Error> {
        let host = self.host.upgrade().ok_or(Error::Unavailable)?;
        let expected_host = if self.origin.principal == INSTALLED_PRINCIPAL
            && self.origin.package.as_str()
                == heiko_ui_client::agent_form::BUNDLED_PACKAGE
        {
            host.effect_host
        } else {
            host.replica_id()
        };
        if self.origin.host != expected_host.to_string()
            || self.origin.package != self.owner.package
        {
            return Err(Error::Denied);
        }
        let service = port(&host)?;
        Ok((host, service))
    }

    fn require_connected(&self) -> Result<(), Error> {
        self.gate
            .lock()
            .expect("confirmation gate not poisoned")
            .is_connected()
            .then_some(())
            .ok_or(Error::Unavailable)
    }

    fn context(&self, grant_revision: GrantRevision) -> Context {
        Context {
            host: self.origin.host.clone(),
            principal: self.origin.principal.clone(),
            owner: self.owner.clone(),
            mount: self.mount,
            grant_revision,
        }
    }
}

fn error(refusal: Refusal) -> Error {
    match refusal {
        Refusal::Unavailable => Error::Unavailable,
        Refusal::ScopeChanged => Error::Denied,
        Refusal::ChangedPayload => Error::ChangedPayload,
        Refusal::Retired => Error::Invalid,
    }
}
