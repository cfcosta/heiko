//! Deliver work to one peer's local tracker. Never hold either inbox
//! lock during a plugin call or while waiting on the other inbox.

use std::collections::{BTreeMap, BTreeSet, btree_map::Entry};

use heiko_ui_plugin::agents::{
    Actor,
    AgentId,
    Hop,
    work::{Brief, IssueId, Request, RequestKey},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::Agents;
use crate::{
    event::{Event, Kind},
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
}

impl Order {
    fn receipt(&self) -> Receipt {
        Receipt {
            recipient: self.recipient,
            status: self.status.clone(),
        }
    }
}

impl Agents {
    pub(crate) async fn handoff(
        &self,
        actor: Actor,
        to: &str,
        key: RequestKey,
        brief: Brief,
    ) -> anyhow::Result<Receipt> {
        let (recipient, trigger) =
            self.peer(actor.id, to).map_err(anyhow::Error::msg)?;
        let receipt = self
            .0
            .store
            .transact(actor.id, move |kept| {
                let order = match kept.transfers.sent.entry(key) {
                    Entry::Occupied(entry) => {
                        let old = entry.into_mut();
                        anyhow::ensure!(
                            old.recipient == recipient && old.brief == brief,
                            "Request key already used for another handoff"
                        );
                        old
                    }
                    Entry::Vacant(entry) => entry.insert(Order {
                        recipient,
                        brief,
                        trigger,
                        hop: actor.forward().map_err(anyhow::Error::msg)?,
                        status: Status::Queued,
                    }),
                };
                Ok(order.receipt())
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
                kept.enqueue(Event {
                    trigger: order.trigger.clone(), kind: Kind::Message(order.hop),
                    id: format!("handoff:{}:{}", request.sender, request.key.as_str()),
                    at: now,
                    data: json!({"request": request, "issue":issue, "title":order.brief.title()}),
                });
            }
        }).await?;
        Ok(Some(issue))
    }
}
