//! Deliver work to one peer's local tracker. Never hold either inbox
//! lock during a plugin call or while waiting on the other inbox.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use anyhow::{Context, ensure};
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
use serde_json::json;

use super::Agents;
use crate::{
    event::{Event, Kind},
    registry::{Proposal, SharedApp},
    state::Kept,
};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Transfers {
    sent: BTreeMap<RequestKey, Order>,
    received: BTreeSet<Request>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Order {
    recipient: AgentId,
    brief: Brief,
    hop: Hop,
    trigger: String,
    status: Status,
    assignment: Assignment,
}

/// An issue gets a written result. A code assignment can only return
/// a tested proposal for its original source.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Assignment {
    Issue(Option<MessageText>),
    App {
        source: SharedApp,
        proposal: Option<Proposal>,
    },
}

impl Assignment {
    fn source(&self) -> Option<&SharedApp> {
        match self {
            Self::Issue(_) => None,
            Self::App { source, .. } => Some(source),
        }
    }

    fn answer(&self) -> Option<Answer> {
        Some(match self {
            Self::Issue(report) => Answer::Reply(report.clone()?),
            Self::App { proposal, .. } => {
                Answer::Proposal(proposal.as_ref()?.summary.clone())
            }
        })
    }

    fn accept(&mut self, answer: Answer<Proposal>) -> anyhow::Result<bool> {
        fn record<T: PartialEq>(
            slot: &mut Option<T>,
            value: T,
        ) -> anyhow::Result<bool> {
            if let Some(previous) = slot {
                ensure!(
                    *previous == value,
                    "This handoff already has a different answer"
                );
                return Ok(false);
            }
            *slot = Some(value);
            Ok(true)
        }
        match (self, answer) {
            (Self::Issue(slot), Answer::Reply(report)) => record(slot, report),
            (Self::App { proposal, .. }, Answer::Proposal(change)) => {
                record(proposal, change)
            }
            (Self::App { .. }, _) => {
                anyhow::bail!("Use app_propose for a shared app")
            }
            (Self::Issue(_), _) => anyhow::bail!("No app in this handoff"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Status {
    Queued,
    Retrying { at: i64, error: String },
    Filed { issue: IssueId },
}

impl Status {
    fn due(&self, now: i64) -> bool {
        match self {
            Self::Queued => true,
            Self::Retrying { at, .. } => now >= *at,
            Self::Filed { .. } => false,
        }
    }
}

/// The sender can query its own receipt after the original session ends.
#[derive(Serialize)]
pub(crate) struct Receipt {
    recipient: AgentId,
    status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
}

impl Transfers {
    pub(super) fn handoffs(
        &self,
        sender: AgentId,
    ) -> impl Iterator<Item = Handoff> {
        self.sent.values().map(move |order| Handoff {
            sender,
            recipient: order.recipient,
            title: order.brief.title().to_owned(),
            delivery: match &order.status {
                Status::Queued => Delivery::Waiting,
                Status::Retrying { .. } => Delivery::Retrying,
                Status::Filed { issue } => Delivery::Assigned {
                    issue: issue.clone(),
                    answer: order.assignment.answer(),
                },
            },
        })
    }
}

impl Order {
    fn receipt(&self) -> Receipt {
        Receipt {
            recipient: self.recipient,
            status: self.status.clone(),
            answer: self.assignment.answer(),
        }
    }

    fn replay(
        &self,
        recipient: AgentId,
        brief: &Brief,
        app: Option<&Target>,
    ) -> anyhow::Result<Receipt> {
        ensure!(
            self.recipient == recipient
                && &self.brief == brief
                && self.assignment.source().map(|a| &a.target) == app,
            "Request key already used for another handoff"
        );
        Ok(self.receipt())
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
    ) -> anyhow::Result<Receipt> {
        let (recipient, trigger) =
            self.peer(actor.id, to).map_err(anyhow::Error::msg)?;
        let store = &self.0.store;
        // A retry for the same request remains valid even if the app
        // has changed since the original handoff.
        if let Some(replay) = store
            .read(actor.id, |kept| {
                kept.transfers.sent.get(&key).map(|order| {
                    order.replay(recipient, &brief, target.as_ref())
                })
            })
            .await?
        {
            return replay;
        }
        let assignment = match target.clone() {
            Some(target) => Assignment::App {
                source: self.registry().share_app(actor.id, target).await?,
                proposal: None,
            },
            None => Assignment::Issue(None),
        };
        let receipt = store
            .transact(actor.id, move |kept| {
                match kept.transfers.sent.entry(key) {
                    Entry::Occupied(entry) => {
                        entry.get().replay(recipient, &brief, target.as_ref())
                    }
                    Entry::Vacant(entry) => Ok(entry
                        .insert(Order {
                            recipient,
                            brief,
                            trigger,
                            hop: actor.forward().map_err(anyhow::Error::msg)?,
                            status: Status::Queued,
                            assignment,
                        })
                        .receipt()),
                }
            })
            .await?;
        self.0.env.refresh();
        Ok(receipt)
    }

    pub(crate) async fn receipt(
        &self,
        agent: AgentId,
        key: &RequestKey,
    ) -> anyhow::Result<Receipt> {
        self.0
            .store
            .read(agent, |kept| {
                kept.transfers.sent.get(key).map(Order::receipt)
            })
            .await?
            .ok_or_else(|| anyhow::anyhow!("No such handoff"))
    }

    /// An undelivered or guessed request cannot be checked out or answered.
    async fn received(
        &self,
        recipient: AgentId,
        request: &Request,
    ) -> anyhow::Result<()> {
        let received = self
            .0
            .store
            .read(recipient, |kept| kept.transfers.received.contains(request))
            .await?;
        ensure!(received, "No such assignment in your tracker");
        Ok(())
    }

    pub(super) async fn assignment(
        &self,
        actor: AgentId,
        request: &Request,
    ) -> anyhow::Result<SharedApp> {
        self.received(actor, request).await?;
        self.0
            .store
            .read(request.sender, |kept| {
                kept.transfers
                    .sent
                    .get(&request.key)
                    .filter(|order| order.recipient == actor)
                    .and_then(|order| order.assignment.source())
                    .cloned()
            })
            .await?
            .context("No app shared with you for that request")
    }

    pub(crate) async fn send_answer(
        &self,
        actor: Actor,
        request: Request,
        answer: Answer<Proposal>,
    ) -> anyhow::Result<()> {
        self.received(actor.id, &request).await?;
        let store = &self.0.store;
        let (_, changed) = store
            .commit(request.sender, |kept| {
                let order = kept
                    .transfers
                    .sent
                    .get_mut(&request.key)
                    .filter(|order| order.recipient == actor.id)
                    .context("No such assignment")?;
                if !order.assignment.accept(answer)? {
                    return Ok(());
                }
                // Opening another session cannot reset the message depth.
                let reply = Actor {
                    via: actor.via.max(Some(order.hop)),
                    ..actor
                };
                let hop = reply.forward().map_err(anyhow::Error::msg)?;
                let trigger = match &order.assignment {
                    Assignment::Issue(_) => "handoff_reply",
                    Assignment::App { .. } => "app_proposal",
                };
                let data = json!({
                    "key": request.key,
                    "from": actor.id,
                    "title": order.brief.title(),
                    "answer": order.assignment.answer(),
                });
                kept.enqueue(Event {
                    trigger: trigger.into(),
                    kind: Kind::Message(hop),
                    id: format!("answer:{}", request.key.as_str()),
                    at: self.0.clock.now(),
                    data,
                });
                Ok(())
            })
            .await?;
        if changed {
            self.0.env.refresh();
        }
        Ok(())
    }

    pub(super) async fn proposal(
        &self,
        owner: AgentId,
        key: &RequestKey,
    ) -> anyhow::Result<(SharedApp, Proposal)> {
        self.0
            .store
            .read(owner, |kept| {
                match &kept.transfers.sent.get(key)?.assignment {
                    Assignment::App {
                        source,
                        proposal: Some(change),
                    } => Some((source.clone(), change.clone())),
                    _ => None,
                }
            })
            .await?
            .context("No proposal for that handoff")
    }

    /// Attempt at most one eligible request per tick. Paused recipients
    /// keep their place without delaying work addressed to other peers.
    pub(super) async fn dispatch_work(
        &self,
        sender: AgentId,
        now: i64,
    ) -> anyhow::Result<bool> {
        let due = self
            .0
            .store
            .read(sender, |kept| {
                kept.transfers
                    .sent
                    .iter()
                    .filter(|(_, order)| {
                        !kept.paused() && order.status.due(now)
                    })
                    .map(|(key, order)| (key.clone(), order.clone()))
                    .collect::<Vec<_>>()
            })
            .await?;
        for (key, order) in due {
            let request = Request { sender, key };
            let status = match self.file(&request, &order, now).await {
                Ok(Some(issue)) => Status::Filed { issue },
                Ok(None) => continue,
                Err(error) => Status::Retrying {
                    at: now.saturating_add(30),
                    error: format!("{error:#}"),
                },
            };
            self.0
                .store
                .transact(sender, |kept| {
                    let sent =
                        kept.transfers.sent.get_mut(&request.key).ok_or_else(
                            || anyhow::anyhow!("Missing handoff"),
                        )?;
                    sent.status = status;
                    Ok(())
                })
                .await?;
            return Ok(true);
        }
        Ok(false)
    }

    async fn file(
        &self,
        request: &Request,
        order: &Order,
        now: i64,
    ) -> anyhow::Result<Option<IssueId>> {
        let to = order.recipient;
        if self.0.store.read(to, Kept::paused).await? {
            return Ok(None);
        }
        let tracker = self
            .0
            .env
            .tracker()
            .ok_or_else(|| anyhow::anyhow!("Tracker unavailable"))?;
        let issue = tracker.file(to, request, &order.brief).await?;
        // The sender can crash after either of the two commits here. A
        // receipt in each store makes both operations independently replayable.
        self.0
            .store
            .update(to, |kept| {
                if kept.transfers.received.insert(request.clone()) {
                    let mut data = json!({
                        "request": request,
                        "issue": issue,
                        "title": order.brief.title(),
                    });
                    if let Some(app) = order.assignment.source() {
                        data["app"] = json!(app.target.app);
                    }
                    kept.enqueue(Event {
                        trigger: order.trigger.clone(),
                        kind: Kind::Message(order.hop),
                        id: format!(
                            "handoff:{}:{}",
                            request.sender,
                            request.key.as_str(),
                        ),
                        at: now,
                        data,
                    });
                }
            })
            .await?;
        Ok(Some(issue))
    }
}
