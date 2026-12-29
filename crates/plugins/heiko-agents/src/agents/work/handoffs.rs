//! The tracker files a peer issue once. Its receipt and the recipient's
//! pending delivery commit together before the recipient can answer.

use anyhow::{Context, Result, bail, ensure};
use heiko_ui_plugin::agents::{
    Actor,
    AgentId,
    Delivery,
    Handoff,
    Hop,
    MessageText,
    apps::Target,
    work::{Answer, Brief, IssueId, Request, RequestKey},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, types::Json};

use super::{Agents, Notice, WorkStore};
use crate::{
    registry::{Proposal, SharedApp},
    state::Kept,
};

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    recipient: AgentId,
    brief: Brief,
    hop: Hop,
    trigger: String,
    job: Job,
}

#[derive(Debug, Serialize, Deserialize)]
enum Job {
    Issue(Phase<MessageText>),
    App {
        source: SharedApp,
        phase: Phase<Proposal>,
    },
}

/// Only a filed issue has somewhere to put an answer. The job determines
/// its type, including when decoded from storage.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Phase<A> {
    Pending(Pending),
    Filed { issue: IssueId, answer: Option<A> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Pending {
    Queued,
    Retrying { at: i64, error: String },
}

trait Report: PartialEq {
    fn summary(&self) -> Answer;
}

impl Report for MessageText {
    fn summary(&self) -> Answer {
        Answer::Reply(self.clone())
    }
}

impl Report for Proposal {
    fn summary(&self) -> Answer {
        Answer::Proposal(self.summary.clone())
    }
}

impl<A: Report> Phase<A> {
    fn answer(&mut self, incoming: A) -> Result<Option<Answer>> {
        let Self::Filed { answer, .. } = self else {
            bail!("No such assignment in your tracker")
        };
        if let Some(previous) = answer {
            ensure!(
                *previous == incoming,
                "This handoff already has a different answer"
            );
            return Ok(None);
        }
        let summary = incoming.summary();
        *answer = Some(incoming);
        Ok(Some(summary))
    }

    fn progress(&self) -> Phase<Answer> {
        match self {
            Self::Pending(retry) => Phase::Pending(retry.clone()),
            Self::Filed { issue, answer } => Phase::Filed {
                issue: issue.clone(),
                answer: answer.as_ref().map(Report::summary),
            },
        }
    }
}

impl Order {
    fn source(&self) -> Option<&SharedApp> {
        match &self.job {
            Job::Issue(_) => None,
            Job::App { source, .. } => Some(source),
        }
    }

    fn due(&self) -> Option<i64> {
        match self.progress() {
            Phase::Pending(Pending::Queued) => Some(i64::MIN),
            Phase::Pending(Pending::Retrying { at, .. }) => Some(at),
            Phase::Filed { .. } => None,
        }
    }

    fn progress(&self) -> Phase<Answer> {
        match &self.job {
            Job::Issue(phase) => phase.progress(),
            Job::App { phase, .. } => phase.progress(),
        }
    }

    fn handoff(&self, sender: AgentId) -> Handoff {
        Handoff {
            sender,
            recipient: self.recipient,
            title: self.brief.title().to_owned(),
            delivery: match self.progress() {
                Phase::Pending(Pending::Queued) => Delivery::Waiting,
                Phase::Pending(Pending::Retrying { .. }) => Delivery::Retrying,
                Phase::Filed { issue, answer } => {
                    Delivery::Assigned { issue, answer }
                }
            },
        }
    }

    fn receipt(&self) -> Value {
        let (status, answer) = match self.progress() {
            Phase::Pending(status) => (json!(status), None),
            Phase::Filed { issue, answer } => {
                (json!({"kind":"filed", "issue":issue}), answer)
            }
        };
        let mut receipt = json!({"recipient":self.recipient, "status":status});
        if let Some(answer) = answer {
            receipt["answer"] = json!(answer);
        }
        receipt
    }

    fn replay(
        &self,
        recipient: AgentId,
        brief: &Brief,
        app: Option<&Target>,
    ) -> Result<Value> {
        ensure!(
            self.recipient == recipient
                && &self.brief == brief
                && self.source().map(|a| &a.target) == app,
            "Request key already used for another handoff"
        );
        Ok(self.receipt())
    }
}

async fn load(
    db: &mut SqliteConnection,
    request: &Request,
) -> Result<Option<Order>> {
    let order: Option<Json<Order>> =
        sqlx::query_scalar("SELECT body FROM handoff WHERE sender=? AND key=?")
            .bind(request.sender.to_string())
            .bind(request.key.as_str())
            .fetch_optional(db)
            .await?;
    Ok(order.map(|Json(order)| order))
}

impl WorkStore {
    async fn order(&self, request: &Request) -> Result<Option<Order>> {
        load(&mut *self.0.acquire().await?, request).await
    }

    pub(in crate::agents) async fn handoffs(
        &self,
        sender: AgentId,
    ) -> Result<Vec<Handoff>> {
        let rows: Vec<Json<Order>> = sqlx::query_scalar(
            "SELECT body FROM handoff WHERE sender=? ORDER BY key",
        )
        .bind(sender.to_string())
        .fetch_all(&self.0)
        .await?;
        Ok(rows
            .into_iter()
            .map(|Json(order)| order.handoff(sender))
            .collect())
    }

    /// The caller owns a snapshot across the tracker call. A duplicate or
    /// late completion must not overwrite the original filing or an answer.
    async fn filed(
        &self,
        request: Request,
        mut order: Order,
        result: Result<IssueId>,
        now: i64,
    ) -> Result<bool> {
        let phase = result.map_err(|error| Pending::Retrying {
            at: now.saturating_add(30),
            error: format!("{error:#}"),
        });
        fn next<A>(result: Result<IssueId, Pending>) -> Phase<A> {
            match result {
                Ok(issue) => Phase::Filed {
                    issue,
                    answer: None,
                },
                Err(retry) => Phase::Pending(retry),
            }
        }
        match &mut order.job {
            Job::Issue(state) => *state = next(phase),
            Job::App { phase: state, .. } => *state = next(phase),
        }
        let mut tx = self.0.begin().await?;
        let changed = sqlx::query(
            "UPDATE handoff SET body=?, due=?
                WHERE sender=? AND key=? AND due<=?",
        )
        .bind(Json(&order))
        .bind(order.due())
        .bind(request.sender.to_string())
        .bind(request.key.as_str())
        .bind(now)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        if changed && let Phase::Filed { issue, .. } = order.progress() {
            Notice::Assignment {
                request,
                issue,
                title: order.brief.title().to_owned(),
                app: order.source().map(|a| a.target.app.clone()),
                trigger: order.trigger,
                hop: order.hop,
            }
            .enqueue(&mut tx, order.recipient, now)
            .await?;
        }
        tx.commit().await?;
        Ok(changed)
    }
}

impl Agents {
    pub(crate) async fn handoff(
        &self,
        actor: Actor,
        to: &str,
        key: RequestKey,
        brief: Brief,
        target: Option<Target>,
    ) -> Result<Value> {
        let (recipient, trigger) =
            self.peer(actor.id, to).map_err(anyhow::Error::msg)?;
        let request = Request {
            sender: actor.id,
            key,
        };
        let work = &self.0.work;
        if let Some(order) = work.order(&request).await? {
            return order.replay(recipient, &brief, target.as_ref());
        }
        let job = match target.clone() {
            Some(target) => Job::App {
                source: self.registry().share_app(actor.id, target).await?,
                phase: Phase::Pending(Pending::Queued),
            },
            None => Job::Issue(Phase::Pending(Pending::Queued)),
        };
        let order = Order {
            recipient,
            brief,
            hop: actor.forward().map_err(anyhow::Error::msg)?,
            trigger,
            job,
        };
        let inserted = sqlx::query(
            "INSERT INTO handoff (sender,key,body,due) VALUES (?,?,?,?)
                ON CONFLICT(sender,key) DO NOTHING",
        )
        .bind(actor.id.to_string())
        .bind(request.key.as_str())
        .bind(Json(&order))
        .bind(order.due())
        .execute(&work.0)
        .await?
        .rows_affected();
        if inserted == 0 {
            return work
                .order(&request)
                .await?
                .context("Missing handoff")?
                .replay(recipient, &order.brief, target.as_ref());
        }
        self.0.env.refresh();
        Ok(order.receipt())
    }

    pub(crate) async fn receipt(
        &self,
        agent: AgentId,
        key: &RequestKey,
    ) -> Result<Value> {
        Ok(self
            .0
            .work
            .order(&Request {
                sender: agent,
                key: key.clone(),
            })
            .await?
            .context("No such handoff")?
            .receipt())
    }

    pub(in crate::agents) async fn assignment(
        &self,
        actor: AgentId,
        request: &Request,
    ) -> Result<SharedApp> {
        let order = self
            .0
            .work
            .order(request)
            .await?
            .filter(|o| o.recipient == actor)
            .context("No such assignment")?;
        match order.job {
            Job::App {
                source,
                phase: Phase::Filed { .. },
            } => Ok(source),
            _ => bail!("No app shared with you for that request"),
        }
    }

    pub(crate) async fn send_answer(
        &self,
        actor: Actor,
        request: Request,
        answer: Answer<Proposal>,
    ) -> Result<()> {
        let mut tx = self.0.work.0.begin_with("BEGIN IMMEDIATE").await?;
        let mut order = load(&mut tx, &request)
            .await?
            .filter(|o| o.recipient == actor.id)
            .context("No such assignment")?;
        let result = match (&mut order.job, answer) {
            (Job::Issue(phase), Answer::Reply(message)) => {
                phase.answer(message)?
            }
            (Job::App { phase, .. }, Answer::Proposal(proposal)) => {
                phase.answer(proposal)?
            }
            (Job::App { .. }, _) => bail!("Use app_propose for a shared app"),
            _ => bail!("No app in this handoff"),
        };
        let changed = result.is_some();
        if let Some(answer) = result {
            let reply = Actor {
                via: actor.via.max(Some(order.hop)),
                ..actor
            };
            let hop = reply.forward().map_err(anyhow::Error::msg)?;
            sqlx::query("UPDATE handoff SET body=? WHERE sender=? AND key=?")
                .bind(Json(&order))
                .bind(request.sender.to_string())
                .bind(request.key.as_str())
                .execute(&mut *tx)
                .await?;
            Notice::Answer {
                key: request.key,
                from: actor.id,
                title: order.brief.title().to_owned(),
                answer,
                hop,
            }
            .enqueue(&mut tx, request.sender, self.0.clock.now())
            .await?;
        }
        tx.commit().await?;
        if self.deliver_work(request.sender).await? || changed {
            self.0.env.refresh();
        }
        Ok(())
    }

    pub(in crate::agents) async fn proposal(
        &self,
        owner: AgentId,
        key: &RequestKey,
    ) -> Result<(SharedApp, Proposal)> {
        let order = self
            .0
            .work
            .order(&Request {
                sender: owner,
                key: key.clone(),
            })
            .await?
            .context("No such handoff")?;
        match order.job {
            Job::App {
                source,
                phase:
                    Phase::Filed {
                        answer: Some(change),
                        ..
                    },
            } => Ok((source, change)),
            _ => bail!("No proposal for that handoff"),
        }
    }

    pub(in crate::agents) async fn dispatch_work(
        &self,
        sender: AgentId,
        now: i64,
    ) -> Result<bool> {
        if self.0.store.read(sender, Kept::paused).await? {
            return Ok(false);
        }
        let work = &self.0.work;
        let due:Vec<(String,Json<Order>)>=sqlx::query_as(
            "SELECT key,body FROM handoff WHERE sender=? AND due<=? ORDER BY key"
        ).bind(sender.to_string()).bind(now).fetch_all(&work.0).await?;
        for (key, Json(order)) in due {
            let to = order.recipient;
            if self.0.store.read(to, Kept::paused).await? {
                continue;
            }
            let request = Request {
                sender,
                key: key.try_into().map_err(anyhow::Error::msg)?,
            };
            let result = match self.0.env.tracker() {
                Some(tracker) => tracker.file(to, &request, &order.brief).await,
                None => Err(anyhow::anyhow!("Tracker unavailable")),
            };
            let changed = work.filed(request, order, result, now).await?;
            return Ok(self.deliver_work(to).await? || changed);
        }
        Ok(false)
    }
}
