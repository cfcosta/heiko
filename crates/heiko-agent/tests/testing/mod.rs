//! What a loop ([`heiko_agent::runner::driver::Loop`]) is held to, for any
//! filler of `heiko.loop` to check itself against (ADR 0045): the runner's
//! model, and the checks the tests that drive whole runs share.

pub mod loop_model;
pub mod support;

use async_trait::async_trait;
use heiko_agent::{
    agent::Compacted,
    runner::{
        RunResult,
        driver::{IdleRun, Loop, LoopRun, Step},
    },
};
use heiko_ai::message::UserContent;
use heiko_store::StoreError;

/// Every loop heiko-agent checks its run suites against: its own, and one
/// put together from the run's steps.
pub fn fillers() -> [std::sync::Arc<dyn Loop>; 2] {
    [
        std::sync::Arc::new(heiko_agent::runner::driver::Kernel),
        std::sync::Arc::new(Stepwise),
    ]
}

/// One of [`fillers`], drawn: what a property test drives its runs with,
/// so each case holds of any loop.
pub fn filler(tc: &hegel::TestCase) -> std::sync::Arc<dyn Loop> {
    use hegel::generators as gs;
    let [kernel, stepwise] = fillers();
    if tc.draw(gs::booleans()) {
        stepwise
    } else {
        kernel
    }
}

/// An independent driver that also checks the state exposed between steps.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stepwise;

#[async_trait]
impl Loop for Stepwise {
    async fn run(
        &self,
        run: LoopRun,
        input: UserContent,
    ) -> Result<RunResult, StoreError> {
        let mut session = run.begin(input).await?;
        let mut turn = session.turn();
        loop {
            assert!(!session.transcript().is_empty());
            match session.advance().await? {
                Step::Continue(next) => {
                    turn += 1;
                    assert_eq!(next.turn(), turn);
                    session = next;
                }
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
