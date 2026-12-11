//! The agent loop (`docs/reference/agent-loop.md`) against a model of
//! it ([`heiko_agent::testing::loop_model`]), driven by heiko-agent's own
//! loop: what any filler of `heiko.loop` is held to as well.

use std::sync::Arc;

use hegel::TestCase;
use heiko_agent::{
    runner::driver::Kernel,
    testing::{Stepwise, loop_model},
};
use heiko_store::Store;

#[allow(
    clippy::disallowed_methods,
    reason = "synchronous test harness helper (ADR 0028)"
)]
fn memory_store() -> Store {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(heiko_store_sqlite::memory())
        .unwrap()
}

#[hegel::test(test_cases = 300)]
fn the_loop_keeps_to_its_model(tc: TestCase) {
    loop_model::check(tc, Arc::new(Kernel), memory_store(), 30)
}

/// [`the_loop_keeps_to_its_model`] with more cases and longer runs, for
/// the nightly tier.
#[hegel::test(profile = "nightly_slow")]
#[ignore = "nightly"]
fn the_loop_keeps_to_its_model_nightly(tc: TestCase) {
    loop_model::check(tc, Arc::new(Kernel), memory_store(), 60)
}

/// The loop put together from the run's steps keeps to the same model.
#[hegel::test(test_cases = 100)]
fn a_loop_of_the_runs_steps_keeps_to_its_model(tc: TestCase) {
    loop_model::check(tc, Arc::new(Stepwise), memory_store(), 30)
}

/// The histories the model found once, each checked again.
#[test]
fn the_loop_keeps_to_its_regressions() {
    loop_model::regressions(Arc::new(Kernel), memory_store);
    loop_model::regressions(Arc::new(Stepwise), memory_store);
}
