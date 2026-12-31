//! The admission guard covers the gap between the intent and the host
//! storing the first input. Only the latter is proof of a real checkout.

use anyhow::{Context, Result, ensure};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    agents::{
        AgentId,
        work::{
            Assignment,
            CheckoutResult,
            CheckoutStatus,
            Decision,
            Execute,
            ReviewId,
            Snapshot,
            Submission,
            Supervise,
        },
    },
    registry::HostFuture,
};
use sqlx::{SqliteConnection, types::Json};

use self::machine::{Attempt, Input, Write};
use super::{Agents, Notice};
use crate::{NAME, clock};

mod machine;

type Row = (Json<Assignment>, Json<Attempt>);

/// Never expose the table or a general command port to a worker.
struct Bound<T> {
    agents: Agents,
    agent: AgentId,
    run: RunId,
    role: T,
}

struct Pending {
    assignment: Assignment,
    attempt: Attempt,
}

struct Worker;
struct Inbox(RunId);

trait Scope {
    fn owns(&self, assignment: &Assignment) -> bool;
}

impl Scope for Worker {
    fn owns(&self, _: &Assignment) -> bool {
        true
    }
}

impl Scope for Inbox {
    fn owns(&self, assignment: &Assignment) -> bool {
        self.0 == assignment.inbox
    }
}

impl<T: Scope> Bound<T> {
    async fn load(&self, db: &mut SqliteConnection) -> Result<Pending> {
        let (Json(assignment), Json(attempt)): Row = sqlx::query_as(
            "SELECT assignment,attempt FROM checkout WHERE agent=? AND run=?",
        )
        .bind(self.agent.to_string())
        .bind(self.run.0.as_ref())
        .fetch_optional(db)
        .await?
        .context("No such checkout assignment")?;
        ensure!(
            self.role.owns(&assignment),
            "This assignment belongs to a different Inbox"
        );
        Ok(Pending {
            assignment,
            attempt,
        })
    }

    /// Repeat the reduction under the write lock. A status read before
    /// a concurrent resume cannot overwrite the saved first outcome.
    async fn advance(&self, input: Input<'_>) -> Result<()> {
        let mut tx = self.agents.0.work.write().await?;
        let Pending {
            assignment,
            mut attempt,
        } = self.load(&mut tx).await?;
        let Some(write) =
            machine::step(&mut attempt, &assignment.brief, &input)?
        else {
            tx.rollback().await?;
            return Ok(());
        };
        let state = attempt.state();
        sqlx::query("UPDATE checkout SET attempt=?, watching=? WHERE run=?")
            .bind(Json(&attempt))
            .bind(state.watching())
            .bind(self.run.0.as_ref())
            .execute(&mut *tx)
            .await?;
        let effect = match write {
            Write::Finished(result) => Some(Notice::Change {
                inbox: assignment.inbox,
                checkout: assignment.checkout,
                result,
            }),
            Write::Reply(text) => Some(Notice::Outcome {
                inbox: assignment.inbox,
                text,
            }),
            Write::Save => None,
        };
        if let Some(effect) = effect {
            effect
                .enqueue(&mut tx, self.agent, self.agents.0.clock.now())
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }
}

impl Execute for Bound<Worker> {
    fn submit(&self, report: Submission) -> HostFuture<'_, Result<()>> {
        Box::pin(async move { self.advance(Input::Submit(&report)).await })
    }
}

impl Supervise for Bound<Inbox> {
    fn inspect(&self) -> HostFuture<'_, Result<Snapshot>> {
        Box::pin(async move {
            let mut db = self.agents.0.work.db.acquire().await?;
            let Pending {
                assignment,
                attempt,
            } = self.load(&mut db).await?;
            Ok(Snapshot {
                assignment,
                progress: attempt.state().progress(),
            })
        })
    }

    fn decide(
        &self,
        receipt: ReviewId,
        decision: Decision,
    ) -> HostFuture<'_, Result<()>> {
        Box::pin(async move {
            self.advance(Input::Decide(receipt, &decision)).await?;
            self.agents.deliver_work(self.agent).await?;
            self.agents.0.env.refresh();
            Ok(())
        })
    }
}

impl Agents {
    pub(crate) fn executor(
        &self,
        agent: AgentId,
        run: RunId,
    ) -> Box<dyn Execute> {
        Box::new(self.bind_change(agent, run, Worker))
    }

    pub(crate) fn supervisor(
        &self,
        agent: AgentId,
        run: RunId,
        inbox: RunId,
    ) -> Box<dyn Supervise> {
        Box::new(self.bind_change(agent, run, Inbox(inbox)))
    }

    fn bind_change<T: Scope>(
        &self,
        agent: AgentId,
        run: RunId,
        role: T,
    ) -> Bound<T> {
        Bound {
            agents: self.clone(),
            agent,
            run,
            role,
        }
    }

    pub(crate) async fn admit_change(
        &self,
        agent: AgentId,
        work: Assignment,
    ) -> Result<()> {
        let now = self.0.clock.now();
        let since = clock::midnight(self.0.clock.as_ref(), now);
        let used = self
            .measure_usage(agent, now, since)
            .await
            .count
            .map_err(anyhow::Error::msg)?;
        let mut tx = self.0.work.write().await?;
        let inserted = sqlx::query(
            "INSERT INTO checkout(run,agent,assignment,attempt,watching)
             VALUES (?,?,?,?,1) ON CONFLICT(run) DO NOTHING",
        )
        .bind(work.checkout.run.0.as_ref())
        .bind(agent.to_string())
        .bind(Json(&work))
        .bind(Json(Attempt::default()))
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            let old = self
                .bind_change(agent, work.checkout.run.clone(), Worker)
                .load(&mut tx)
                .await?;
            ensure!(old.assignment == work, "Checkout assignment changed");
        } else {
            self.0
                .store
                .read(agent, |kept| -> Result<()> {
                    let settings = self
                        .0
                        .roster
                        .settings(agent)
                        .context("Unknown agent")?;
                    ensure!(
                        kept.chat.as_deref() == Some(work.inbox.0.as_ref()),
                        "The issuing Inbox changed"
                    );
                    ensure!(!kept.paused(), "This agent is paused");
                    ensure!(
                        used < kept
                            .allowance(since, settings.daily_cap)
                            .limit(),
                        "This agent has reached today's limit"
                    );
                    Ok(())
                })
                .await??;
        }
        tx.commit().await?;
        Ok(())
    }

    pub(in crate::agents) async fn collect_changes(
        &self,
        agent: AgentId,
    ) -> Result<()> {
        let Some(chats) = self.0.env.conversations() else {
            return Ok(());
        };
        let pending: Vec<Json<Assignment>> = sqlx::query_scalar(
            "SELECT assignment FROM checkout WHERE agent=? AND watching=1 ORDER BY rowid"
        )
        .bind(agent.to_string())
        .fetch_all(&self.0.work.db).await?;
        for Json(assignment) in pending {
            let work = assignment.checkout;
            let bound = self.bind_change(agent, work.run.clone(), Worker);
            match chats.checkout_status(agent, &work).await {
                Ok(CheckoutStatus::Running) => {}
                Ok(CheckoutStatus::Finished(result)) => {
                    bound.advance(machine::finish(&result)).await?
                }
                Ok(CheckoutStatus::Absent) => bound.absent().await?,
                Err(error) => {
                    eprintln!("{NAME}: {agent}: checkout status: {error:#}")
                }
            }
        }
        Ok(())
    }

    /// The host owns the exclusive claim on the session. Its next turn
    /// replaces the stored completion and cannot submit a new report.
    pub(crate) async fn before_resume(
        &self,
        agent: AgentId,
        run: &RunId,
    ) -> Result<()> {
        let bound = self.bind_change(agent, run.clone(), Worker);
        let Pending {
            assignment,
            attempt,
        } = {
            let mut db = self.0.work.db.acquire().await?;
            bound.load(&mut db).await?
        };
        if attempt.state().watching() {
            let chats =
                self.0.env.conversations().context("Inbox unavailable")?;
            let CheckoutStatus::Finished(result) =
                chats.checkout_status(agent, &assignment.checkout).await?
            else {
                anyhow::bail!("The checkout result is not available yet");
            };
            bound.advance(machine::finish(&result)).await?;
        }
        bound.advance(Input::Resume).await?;
        self.deliver_work(agent).await?;
        Ok(())
    }
}

impl Bound<Worker> {
    /// An uncommitted start has no output. A durable submission is evidence
    /// of a real launch even if its host session has since disappeared.
    async fn absent(&self) -> Result<()> {
        let mut tx = self.agents.0.work.write().await?;
        let Pending { attempt, .. } = self.load(&mut tx).await?;
        if matches!(attempt.state(), machine::State::Running {}) {
            sqlx::query("DELETE FROM checkout WHERE run=?")
                .bind(self.run.0.as_ref())
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            return Ok(());
        }
        tx.rollback().await?;
        self.advance(machine::finish(&CheckoutResult::Interrupted))
            .await
    }
}

/// Records a change nobody delegated, already past its first turn, in the
/// files at `dir`. The person can write to it as to any other.
#[cfg(feature = "testing")]
pub async fn adopt_change(
    dir: &std::path::Path,
    agent: AgentId,
    work: &Assignment,
) -> Result<()> {
    let mut attempt = Attempt::default();
    let done = CheckoutResult::Interrupted;
    machine::step(&mut attempt, &work.brief, &machine::finish(&done))?;
    let store = super::WorkStore::open(&dir.join("work")).await?;
    sqlx::query(
        "INSERT INTO checkout(run,agent,assignment,attempt,watching)
         VALUES (?,?,?,?,0)",
    )
    .bind(work.checkout.run.0.as_ref())
    .bind(agent.to_string())
    .bind(Json(work))
    .bind(Json(attempt))
    .execute(&store.db)
    .await?;
    store.db.close().await;
    Ok(())
}
