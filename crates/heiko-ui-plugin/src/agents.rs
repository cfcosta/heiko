//! The `heiko.agents` host service (ADR 0071): exposes autonomous-agent
//! runtime operations (overview, notices, async asks, agent-to-agent messages,
//! schedules, hop checks, and UI actions) to Luau plugins with `uses.agents`
//! while keeping OS sandboxing, streams, polls, and secrets in Rust.

use std::sync::Arc;

use heiko_ui_client::operation::create::Frozen;
use serde_json::Value;

use crate::{
    RepoId,
    client_services::{Error, Origin},
    registry::HostFuture,
};

/// Rechecks the live native grant at a non-repeatable handoff.
pub type CreationGuard = Arc<dyn Fn() -> bool + Send + Sync>;

pub enum CreationEvidence {
    NotStarted,
    Complete(RepoId),
    Uncertain,
}

/// Host control bridge for autonomous agents (`heiko.agents`).
pub trait AgentsControl: Send + Sync {
    /// Snapshot of all autonomous agents, triggers, notices, schedules, and settings.
    fn overview<'a>(&'a self) -> HostFuture<'a, Value>;

    /// Leave a notice for the person from `agent`.
    fn notify<'a>(
        &'a self,
        agent: &'a str,
        text: &'a str,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Return the id of an already-waiting identical question, if any.
    fn asked<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
    ) -> HostFuture<'a, Option<String>>;

    /// Record an async question from `agent` and return its id.
    fn ask<'a>(
        &'a self,
        agent: &'a str,
        question: &'a str,
        choices: Vec<String>,
    ) -> HostFuture<'a, Result<String, String>>;

    /// Unanswered questions and undismissed notes waiting for the person.
    fn waiting<'a>(&'a self, agent: &'a str) -> HostFuture<'a, Value>;

    /// Compute the next hop count for a run woken by `input`.
    fn hops_of<'a>(
        &'a self,
        input: &'a str,
    ) -> HostFuture<'a, Result<u64, String>>;

    /// Enqueue a message from `from` to `to` at `hops`.
    fn send_message<'a>(
        &'a self,
        from: &'a str,
        to: &'a str,
        text: &'a str,
        hops: u64,
    ) -> HostFuture<'a, Result<(), String>>;

    /// Create or replace an agent-created schedule from JSON plan arguments.
    /// Returns `{ replaced, name, label, next_local }`.
    fn schedule<'a>(
        &'a self,
        agent: &'a str,
        plan: Value,
    ) -> HostFuture<'a, Result<Value, String>>;

    /// List upcoming agent-created schedules and host local time.
    /// Returns `{ now_local, max_scheduled, items: [{ name, label, next_local, note }] }`.
    fn scheduled<'a>(&'a self, agent: &'a str) -> HostFuture<'a, Value>;

    /// Cancel an agent-created schedule by `name`; returns whether one existed.
    fn unschedule<'a>(
        &'a self,
        agent: &'a str,
        name: &'a str,
    ) -> HostFuture<'a, bool>;

    /// Checks the native argument constraints before requesting confirmation.
    fn validate_creation(&self, _request: &Frozen) -> Result<(), Error> {
        Err(Error::Unavailable)
    }

    fn create_confirmed<'a>(
        &'a self,
        _origin: &'a Origin,
        _request: &'a Frozen,
        _guard: CreationGuard,
    ) -> HostFuture<'a, Result<RepoId, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn reconcile_confirmed_creation<'a>(
        &'a self,
        _origin: &'a Origin,
        _request: &'a Frozen,
        _guard: CreationGuard,
    ) -> HostFuture<'a, Result<CreationEvidence, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    /// Carry out a UI/control action (`heiko_agents::Act` JSON).
    fn act<'a>(
        &'a self,
        action: Value,
    ) -> HostFuture<'a, Result<Option<Value>, String>>;
}
