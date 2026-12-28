// A driver must use the continuation returned by this step.
use heiko_agent::runner::driver::RunningSession;

async fn advance_twice(session: RunningSession<'_>) {
    let _ = session.advance().await;
    let _ = session.advance().await;
}

fn main() {
    let _ = advance_twice;
}
