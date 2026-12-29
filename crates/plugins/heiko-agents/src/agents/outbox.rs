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
    apps::{Label, Target},
    work::{Brief, IssueId, Request, RequestKey},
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
    app: Option<Assignment>,
}

/// A proposal is always in reply to a specific share.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assignment {
    source: SharedApp,
    proposal: Option<Proposal>,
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
    proposal: Option<Label>,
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
                    proposal: order.proposal().cloned(),
                },
            },
        })
    }
}

impl Order {
    fn proposal(&self) -> Option<&Label> {
        Some(&self.app.as_ref()?.proposal.as_ref()?.summary)
    }

    fn receipt(&self) -> Receipt {
        Receipt {
            recipient: self.recipient,
            status: self.status.clone(),
            proposal: self.proposal().cloned(),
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
                && self.app.as_ref().map(|a| &a.source.target) == app,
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
        let app = match target.clone() {
            Some(target) => Some(Assignment {
                source: self.registry().share_app(actor.id, target).await?,
                proposal: None,
            }),
            None => None,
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
                            app,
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

    /// The recipient's durable receipt is the read grant. An id from
    /// a guessed, queued or undelivered request grants no access.
    pub(super) async fn assignment(
        &self,
        actor: AgentId,
        request: &Request,
    ) -> anyhow::Result<SharedApp> {
        let received = self
            .0
            .store
            .read(actor, |kept| kept.transfers.received.contains(request))
            .await?;
        ensure!(received, "No app shared with you for that request");
        self.0
            .store
            .read(request.sender, |kept| {
                kept.transfers
                    .sent
                    .get(&request.key)
                    .filter(|order| order.recipient == actor)
                    .and_then(|order| order.app.as_ref())
                    .map(|app| app.source.clone())
            })
            .await?
            .context("No app shared with you for that request")
    }

    pub(super) async fn return_proposal(
        &self,
        actor: Actor,
        request: Request,
        proposal: Proposal,
    ) -> anyhow::Result<()> {
        self.0.store.transact(request.sender, |kept| {
            let order = kept.transfers.sent.get_mut(&request.key)
                .filter(|order| order.recipient == actor.id)
                .context("No such assignment")?;
            let app = order.app.as_mut().context("No app in this handoff")?;
            if let Some(previous) = &app.proposal {
                ensure!(previous == &proposal, "A proposal was already submitted for this handoff");
                return Ok(());
            }
            // A resumed turn cannot reset the depth of the original request.
            let reply = Actor { via: actor.via.max(Some(order.hop)), ..actor };
            let hop = reply.forward().map_err(anyhow::Error::msg)?;
            let data = json!({
                "key": request.key, "from": actor.id, "app": app.source.target.app,
                "proposal":proposal.summary,
            });
            app.proposal = Some(proposal);
            kept.enqueue(Event {
                trigger: "app_proposal".into(), kind: Kind::Message(hop),
                id: format!("proposal:{}", request.key.as_str()),
                at: self.0.clock.now(),
                data,
            });
            Ok(())
        }).await?;
        self.0.env.refresh();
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
                let app = kept.transfers.sent.get(key)?.app.as_ref()?;
                Some((app.source.clone(), app.proposal.clone()?))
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
        self.0.store.update(to, |kept| {
            if kept.transfers.received.insert(request.clone()) {
                let mut data = json!({"request": request, "issue": issue, "title":order.brief.title()});
                if let Some(app) = &order.app {
                    data["app"] = json!(app.source.target.app);
                }
                kept.enqueue(Event {
                    trigger: order.trigger.clone(), kind: Kind::Message(order.hop),
                    id: format!("handoff:{}:{}", request.sender, request.key.as_str()),
                    at: now,
                    data,
                });
            }
        }).await?;
        Ok(Some(issue))
    }
}
