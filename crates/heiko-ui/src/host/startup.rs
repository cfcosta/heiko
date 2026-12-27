//! Resume an interrupted session with its saved history and files.

use super::*;

/// What heiko tells a run it resumes after heiko closed in its middle, as
/// the message that starts its next turn.
pub const CUT_OFF: &str = "heiko closed while you were working, and cut \
    your last turn off. Your files are as that turn left them, \
    uncommitted changes included, but what it did after its last stored \
    step is not in this conversation. Check where the work stands, then \
    go on.";

impl Host {
    /// Goes on with `run`, which heiko closing cut off: in the workspace
    /// it has, with [`CUT_OFF`] as the message, on the model it was on.
    pub async fn resume_cut_off(&self, run: &RunId) -> anyhow::Result<()> {
        let record = self
            .store
            .run(&run.0)
            .await?
            .ok_or_else(|| anyhow::anyhow!("No run {}", run.0))?;
        if !matches!(record.completion, Some(Completion::Interrupted {})) {
            anyhow::bail!("{} was not cut off by heiko closing", run.0);
        }
        let choice = stored_start(&self.store, &run.0)
            .await
            .and_then(|start| start.plan)
            .ok_or_else(|| anyhow::anyhow!("No saved plan for {run}"))?
            .choice;
        self.resume_by_heiko(run, CUT_OFF, &choice).await
    }
}
