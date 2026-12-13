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
        confirmation::{Context, Gate, GrantRevision, Refusal, Review, Ticket},
    },
};
use heiko_ui_plugin::client_services::{EffectAuthority, Error, Origin, Port};

use super::{Host, HostEventsTx, client::port};

/// A live native mount's entry point for host-scoped effect confirmation.
pub struct LocalEffectSession {
    host: Weak<Host>,
    origin: Origin,
    owner: Owner,
    mount: MountId,
    gate: Mutex<Gate>,
}

impl HostEventsTx {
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
        if !approved.is_current(Instant::now()) {
            return Err(Error::Denied);
        }
        service.create_approved(approved).await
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
        if self.origin.host != host.replica_id().to_string()
            || self.origin.package != self.owner.package
        {
            return Err(Error::Denied);
        }
        let service = port(&host)?;
        Ok((host, service))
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
