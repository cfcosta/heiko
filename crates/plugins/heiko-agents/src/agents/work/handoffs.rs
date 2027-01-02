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
    apps::AppId,
    chat::{Said, Steps},
    work::{Brief, IssueId, Request, RequestKey, Sender},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{SqliteConnection, types::Json};

use super::{Agents, Notice, WorkStore};
use crate::state::Kept;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Order {
    recipient: AgentId,
    brief: Brief,
    hop: Hop,
    trigger: String,
    /// The app the work is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<AppId>,
    phase: Phase,
}

/// Only a filed issue has somewhere to put an answer.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
enum Phase {
    Pending(Pending),
    Filed {
        issue: IssueId,
        answer: Option<MessageText>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Pending {
    Queued,
    Retrying { at: i64, error: String },
}

impl Phase {
    /// Whether the answer is new. A retry sends what is already there.
    fn answer(&mut self, incoming: &MessageText) -> Result<bool> {
        let Self::Filed { answer, .. } = self else {
            bail!("No such assignment in your tracker")
        };
        if let Some(previous) = answer {
            ensure!(
                incoming == previous,
                "This handoff already has a different answer"
            );
            return Ok(false);
        }
        *answer = Some(incoming.clone());
        Ok(true)
    }
}

impl Order {
    fn due(&self) -> Option<i64> {
        match &self.phase {
            Phase::Pending(Pending::Queued) => Some(i64::MIN),
            Phase::Pending(Pending::Retrying { at, .. }) => Some(*at),
            Phase::Filed { .. } => None,
        }
    }

    fn handoff(&self, sender: Sender) -> Handoff {
        Handoff {
            sender,
            recipient: self.recipient,
            title: self.brief.title().to_owned(),
            delivery: match &self.phase {
                Phase::Pending(Pending::Queued) => Delivery::Waiting,
                Phase::Pending(Pending::Retrying { .. }) => Delivery::Retrying,
                Phase::Filed { issue, answer } => Delivery::Assigned {
                    issue: issue.clone(),
                    answer: answer.clone(),
                },
            },
        }
    }

    fn receipt(&self) -> Value {
        let (status, answer) = match &self.phase {
            Phase::Pending(status) => (json!(status), None),
            Phase::Filed { issue, answer } => {
                (json!({"kind":"filed", "issue":issue}), answer.as_ref())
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
        app: Option<&AppId>,
    ) -> Result<Value> {
        ensure!(
            self.recipient == recipient
                && &self.brief == brief
                && self.app.as_ref() == app,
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
        load(&mut *self.db.acquire().await?, request).await
    }

    pub(in crate::agents) async fn handoffs(
        &self,
        sender: &Sender,
    ) -> Result<Vec<Handoff>> {
        let rows: Vec<Json<Order>> = sqlx::query_scalar(
            "SELECT body FROM handoff WHERE sender=? ORDER BY key",
        )
        .bind(sender.to_string())
        .fetch_all(&self.db)
        .await?;
        Ok(rows
            .into_iter()
            .map(|Json(order)| order.handoff(sender.clone()))
            .collect())
    }

    /// The work others gave `agent` that it has not answered, oldest
    /// first. A turn that hears a result reads it: the result is often
    /// what such an answer waited for, and the agent that only tells it in
    /// its own chat leaves the one who asked waiting.
    pub(super) async fn owed(&self, agent: AgentId) -> Result<Vec<Value>> {
        let rows: Vec<(String, String, Json<Order>)> = sqlx::query_as(
            "SELECT sender,key,body FROM handoff WHERE due IS NULL
                ORDER BY rowid",
        )
        .fetch_all(&self.db)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(sender, key, Json(order))| match order.phase {
                Phase::Filed {
                    issue,
                    answer: None,
                } if order.recipient == agent => Some(json!({
                    "request": {"sender": sender, "key": key},
                    "issue": issue,
                    "title": order.brief.title(),
                })),
                _ => None,
            })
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
        order.phase = match result {
            Ok(issue) => Phase::Filed {
                issue,
                answer: None,
            },
            Err(error) => Phase::Pending(Pending::Retrying {
                at: now.saturating_add(30),
                error: format!("{error:#}"),
            }),
        };
        let mut tx = self.write().await?;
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
        if changed && let Phase::Filed { issue, .. } = order.phase {
            Notice::Assignment {
                request,
                issue,
                title: order.brief.title().to_owned(),
                app: order.app,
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
        app: Option<AppId>,
    ) -> Result<Value> {
        let (recipient, trigger) =
            self.peer(actor.id, to).map_err(anyhow::Error::msg)?;
        let hop = actor.forward().map_err(anyhow::Error::msg)?;
        let sender = Sender::Agent(actor.id);
        self.order(sender, (recipient, trigger), hop, key, brief, app)
            .await
    }

    /// An app gives work in its own name. The answer goes into its chat.
    pub(in crate::agents) async fn app_handoff(
        &self,
        from: AppId,
        hop: Hop,
        to: &str,
        key: RequestKey,
        brief: Brief,
    ) -> Result<Value> {
        let to = self.hearer(to).map_err(anyhow::Error::msg)?;
        let sender = Sender::App(from.clone());
        self.order(sender, to, hop, key, brief, Some(from)).await
    }

    async fn order(
        &self,
        sender: Sender,
        (recipient, trigger): (AgentId, String),
        hop: Hop,
        key: RequestKey,
        brief: Brief,
        app: Option<AppId>,
    ) -> Result<Value> {
        let request = Request { sender, key };
        let work = &self.0.work;
        if let Some(order) = work.order(&request).await? {
            return order.replay(recipient, &brief, app.as_ref());
        }
        if let Some(app) = &app {
            ensure!(
                self.registry().app(app).await?.is_some(),
                "There is no app {app}"
            );
        }
        let order = Order {
            recipient,
            brief,
            hop,
            trigger,
            app,
            phase: Phase::Pending(Pending::Queued),
        };
        let inserted = sqlx::query(
            "INSERT INTO handoff (sender,key,body,due) VALUES (?,?,?,?)
                ON CONFLICT(sender,key) DO NOTHING",
        )
        .bind(request.sender.to_string())
        .bind(request.key.as_str())
        .bind(Json(&order))
        .bind(order.due())
        .execute(&work.db)
        .await?
        .rows_affected();
        if inserted == 0 {
            return work
                .order(&request)
                .await?
                .context("Missing handoff")?
                .replay(recipient, &order.brief, order.app.as_ref());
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
                sender: agent.into(),
                key: key.clone(),
            })
            .await?
            .context("No such handoff")?
            .receipt())
    }

    pub(crate) async fn send_answer(
        &self,
        actor: Actor,
        request: Request,
        answer: MessageText,
    ) -> Result<()> {
        let mut tx = self.0.work.write().await?;
        let mut order = load(&mut tx, &request)
            .await?
            .filter(|o| o.recipient == actor.id)
            .context("No such assignment")?;
        let changed = order.phase.answer(&answer)?;
        if changed {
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
            let now = self.0.clock.now();
            match &request.sender {
                Sender::Agent(sender) => {
                    Notice::Answer {
                        key: request.key,
                        from: actor.id,
                        title: order.brief.title().to_owned(),
                        answer,
                        hop,
                    }
                    .enqueue(&mut tx, *sender, now)
                    .await?;
                }
                Sender::App(app) => {
                    let said = Said::Agent {
                        agent: actor.id,
                        name: self.name_of(actor.id),
                        text: format!(
                            "**{}**\n\n{}",
                            order.brief.title(),
                            answer.as_str()
                        ),
                        steps: None::<Steps>,
                    };
                    super::super::chat::post(&mut tx, app, now, &said).await?;
                }
            }
        }
        tx.commit().await?;
        let delivered = match request.sender {
            Sender::Agent(sender) => self.deliver_work(sender).await?,
            Sender::App(_) => false,
        };
        if delivered || changed {
            self.0.env.refresh();
        }
        Ok(())
    }

    pub(in crate::agents) async fn dispatch_work(
        &self,
        sender: &Sender,
        now: i64,
    ) -> Result<bool> {
        if let Sender::Agent(sender) = sender
            && self.0.store.read(*sender, Kept::paused).await?
        {
            return Ok(false);
        }
        let work = &self.0.work;
        let due:Vec<(String,Json<Order>)>=sqlx::query_as(
            "SELECT key,body FROM handoff WHERE sender=? AND due<=? ORDER BY key"
        ).bind(sender.to_string()).bind(now).fetch_all(&work.db).await?;
        for (key, Json(order)) in due {
            let to = order.recipient;
            if self.0.store.read(to, Kept::paused).await? {
                continue;
            }
            let request = Request {
                sender: sender.clone(),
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
