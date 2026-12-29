//! A change started from the Inbox owns one watch. Only its first
//! outcome is returned, even if someone immediately reopens the work.

use heiko_agent::tool::RunId;
use heiko_ui_plugin::agents::work::{Checkout, CheckoutResult, CheckoutStatus};

use super::*;

impl Agents {
    pub(crate) async fn admit_change(
        &self,
        id: AgentId,
        work: Checkout,
    ) -> anyhow::Result<()> {
        let now = self.0.clock.now();
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let used = self
            .measure_usage(id, now, since)
            .await
            .count
            .map_err(anyhow::Error::msg)?;
        self.0
            .store
            .transact(id, |kept| {
                let settings =
                    self.0.roster.settings(id).context("Unknown agent")?;
                anyhow::ensure!(!kept.paused(), "This agent is paused");
                let allowance = kept.allowance(since, settings.daily_cap);
                anyhow::ensure!(
                    used < allowance.limit(),
                    "This agent has reached today's limit"
                );
                if let Some(old) =
                    kept.checkouts.iter().find(|c| c.run == work.run)
                {
                    anyhow::ensure!(
                        old == &work,
                        "Checkout assignment changed"
                    );
                } else {
                    kept.checkouts.push(work);
                }
                Ok(())
            })
            .await
    }

    /// Observe without holding the Inbox lock. Retire a watch and queue
    /// its result together, even if delivery is paused or waiting to retry.
    pub(super) async fn collect_changes(
        &self,
        agent: AgentId,
        now: i64,
    ) -> anyhow::Result<bool> {
        let snapshot = self.0.store.snapshot(agent).await?;
        if snapshot.checkouts.is_empty() {
            return Ok(false);
        }
        let Some(chats) = self.0.env.conversations() else {
            return Ok(false);
        };
        let mut ended = Vec::new();
        for work in &snapshot.checkouts {
            match chats.checkout_status(agent, work).await {
                Ok(CheckoutStatus::Running) => {}
                Ok(CheckoutStatus::Absent) => ended.push((work, None)),
                Ok(CheckoutStatus::Finished(result)) => {
                    ended.push((work, Some(result)))
                }
                Err(error) => {
                    eprintln!("{NAME}: {agent}: checkout status: {error:#}")
                }
            }
        }
        if ended.is_empty() {
            return Ok(false);
        }
        self.0
            .store
            .commit(agent, |kept| {
                for (work, result) in ended {
                    kept.retire_change(work, result, now);
                }
                Ok(())
            })
            .await
            .map(|(_, changed)| changed)
    }

    /// The host holds the session claim. Once it resumes the work, the
    /// next answer will replace the completion in the session record.
    pub(crate) async fn before_resume(
        &self,
        agent: AgentId,
        run: &RunId,
    ) -> anyhow::Result<()> {
        let snapshot = self.0.store.snapshot(agent).await?;
        let Some(work) =
            snapshot.checkouts.iter().find(|work| work.run == *run)
        else {
            return Ok(());
        };
        let chats = self.0.env.conversations().context("Inbox unavailable")?;
        let CheckoutStatus::Finished(result) =
            chats.checkout_status(agent, work).await?
        else {
            anyhow::bail!("The checkout result is not available yet");
        };
        let now = self.0.clock.now();
        self.0
            .store
            .update(agent, |kept| {
                kept.retire_change(work, Some(result), now);
            })
            .await
    }
}

impl Kept {
    fn retire_change(
        &mut self,
        work: &Checkout,
        result: Option<CheckoutResult>,
        now: i64,
    ) {
        let Some(index) = self.checkouts.iter().position(|c| c == work) else {
            return;
        };
        self.checkouts.remove(index);
        if let Some(result) = result {
            self.enqueue(Event {
                trigger: "change".into(),
                kind: Kind::Change(work.via),
                id: format!("change:{}", work.run.0),
                at: now,
                data: json!({
                    "run": work.run, "issue": work.issue,
                    "repository": work.repository, "result": result,
                }),
            });
        }
    }
}
