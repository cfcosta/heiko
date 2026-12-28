// Drivers cannot finish one session with a different session's turns.
use heiko_agent::{event::StopReason, runner::driver::RunningSession};

async fn swap(a: RunningSession, b: RunningSession) {
    let _ = a.end(b, StopReason::Stop).await;
}

fn main() {
    let _ = swap;
}
