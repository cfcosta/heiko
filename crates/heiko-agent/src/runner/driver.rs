//! What drives a run once the kernel assembled it (ADR 0045's
//! `heiko.loop`): its turns, from the first request to its end, and an
//! idle run's compaction. The kernel opens the run, starts its plugins
//! and its session before, and keeps what came of it after; a [`Loop`]
//! is everything in between. [`Kernel`] is heiko-agent's own, and what an
//! [`crate::agent::Agent`] drives with unless given another
//! ([`crate::agent::Agent::with_loop`]).

use async_trait::async_trait;
use heiko_ai::message::UserContent;
use heiko_store::StoreError;

pub use super::RunningSession;
use super::{History, RunResult, Runner};
use crate::agent::Compacted;

/// A run ready to accept its initial input. A loop takes ownership once.
pub struct LoopRun(pub(crate) Runner, pub(crate) History);

/// An idle run has no input, model turn or completion to drive.
pub struct IdleRun(pub(crate) Runner, pub(crate) History);

/// A turn either yields the same session for the next turn or commits its
/// terminal result. Only the first case can be advanced again.
#[must_use]
pub enum Step {
    Continue(RunningSession),
    Finished(RunResult),
}

impl LoopRun {
    /// Commit the initial input and offer inherited history for a rewrite.
    pub async fn begin(
        self,
        input: UserContent,
    ) -> Result<RunningSession, StoreError> {
        self.0.begin(input, self.1).await
    }
}

impl IdleRun {
    /// Offers the idle run's transcript for a rewrite, and stops.
    pub async fn compact_idle(self) -> Result<Option<Compacted>, StoreError> {
        self.0.compact_idle(self.1).await
    }
}

/// Drives runs. A filler must keep the runner's invariants: one stored
/// write per turn, every tool call answered, nothing asked after a
/// cancel, the run's events in their grammar. `heiko_agent::testing`
/// checks a filler against them.
#[async_trait]
pub trait Loop: Send + Sync {
    /// Drives `run` from `input` to its end.
    async fn run(
        &self,
        run: LoopRun,
        input: UserContent,
    ) -> Result<RunResult, StoreError>;

    /// Offers an idle run's transcript for a rewrite, and stops.
    async fn compact_idle(
        &self,
        run: IdleRun,
    ) -> Result<Option<Compacted>, StoreError>;
}

/// heiko-agent's own loop.
#[derive(Debug, Clone, Copy, Default)]
pub struct Kernel;

#[async_trait]
impl Loop for Kernel {
    async fn run(
        &self,
        run: LoopRun,
        input: UserContent,
    ) -> Result<RunResult, StoreError> {
        let mut session = run.begin(input).await?;
        loop {
            match session.advance().await? {
                Step::Continue(next) => session = next,
                Step::Finished(result) => return Ok(result),
            }
        }
    }

    async fn compact_idle(
        &self,
        run: IdleRun,
    ) -> Result<Option<Compacted>, StoreError> {
        run.compact_idle().await
    }
}
