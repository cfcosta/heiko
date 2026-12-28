//! What drives a run once the kernel assembled it (ADR 0045's
//! `heiko.loop`): its turns, from the first request to its end, and an
//! idle run's compaction. The kernel opens the run, starts its plugins
//! and its session before, and keeps what came of it after; a [`Loop`]
//! is everything in between. [`Kernel`] is heiko-agent's own, and what an
//! [`crate::agent::Agent`] drives with unless given another
//! ([`crate::agent::Agent::with_loop`]).

use async_trait::async_trait;
use heiko_store::StoreError;

pub use super::RunningSession;
use super::{History, RunResult, Runner, sink::Start};
use crate::agent::Compacted;

/// A run with its prepared initial input. A loop takes ownership once.
pub struct LoopRun<'run>(pub(crate) Runner, pub(crate) Start<'run>);

/// An idle run has no input, model turn or completion to drive.
pub struct IdleRun(pub(crate) Runner, pub(crate) History, pub(crate) u32);

/// A turn either yields the same session for the next turn or commits its
/// terminal result. Only the first case can be advanced again.
#[must_use]
pub enum Step<'run> {
    Continue(RunningSession<'run>),
    Finished(RunResult<'run>),
}

impl<'run> LoopRun<'run> {
    /// Commit the initial input and offer inherited history for a rewrite.
    pub async fn begin(self) -> Result<RunningSession<'run>, StoreError> {
        self.0.begin(self.1).await
    }
}

impl IdleRun {
    /// Offers the idle run's transcript for a rewrite, and stops.
    pub async fn compact_idle(self) -> Result<Option<Compacted>, StoreError> {
        self.0.compact_idle(self.1, self.2).await
    }
}

/// A driver chooses when to advance. The session owns persistence,
/// cancellation, tool pairing and event ordering. A successful driver
/// must return the result of the run it received.
#[async_trait]
pub trait Loop: Send + Sync {
    /// Drives `run` from its initial input to completion.
    async fn run<'run>(
        &self,
        run: LoopRun<'run>,
    ) -> Result<RunResult<'run>, StoreError>;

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
    async fn run<'run>(
        &self,
        run: LoopRun<'run>,
    ) -> Result<RunResult<'run>, StoreError> {
        let mut session = run.begin().await?;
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
