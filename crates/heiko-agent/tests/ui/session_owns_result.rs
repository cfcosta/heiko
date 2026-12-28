// A finished receipt from a longer-lived run cannot end this one.
use heiko_agent::runner::{RunResult, driver::LoopRun};

fn swap<'a, 'b: 'a>(_: LoopRun<'a>, other: RunResult<'b>) -> RunResult<'a> {
    other
}

fn main() {
    let _ = swap;
}
