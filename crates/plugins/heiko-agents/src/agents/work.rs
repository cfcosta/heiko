//! Durable work and its return path (ADR 0092). The tracker, sessions
//! and Inboxes have their own commits. Only pass receipts between them.

use std::path::Path;

use anyhow::{Result, ensure};
use heiko_ui_plugin::agents::{
    AgentId,
    Hop,
    apps::AppId,
    work::{Answer, IssueId, Request, RequestKey},
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{
    SqliteConnection,
    SqlitePool,
    sqlite::{
        SqliteConnectOptions,
        SqliteJournalMode,
        SqlitePoolOptions,
        SqliteSynchronous,
    },
    types::Json,
};

use super::Agents;
use crate::{
    event::{Event, Kind},
    state::Kept,
};

mod handoffs;

pub(super) struct WorkStore(SqlitePool);

impl WorkStore {
    pub(super) async fn open(dir: &Path) -> Result<Self> {
        heiko_ai::files::create_private_dir_async(dir).await?;
        let db = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(dir.join("work.sqlite"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal)
                    .synchronous(SqliteSynchronous::Full),
            )
            .await?;
        sqlx::raw_sql(include_str!("work/schema.sql"))
            .execute(&db)
            .await?;
        Ok(Self(db))
    }
}

/// An authored trigger and its payload are selected together. Only the
/// host-supplied peer chain can authorize another automatic delivery.
#[derive(Debug, Serialize, Deserialize)]
enum Notice {
    Assignment {
        request: Request,
        issue: IssueId,
        title: String,
        app: Option<AppId>,
        trigger: String,
        hop: Hop,
    },
    Answer {
        key: RequestKey,
        from: AgentId,
        title: String,
        answer: Answer,
        hop: Hop,
    },
}

impl Notice {
    async fn enqueue(
        self,
        tx: &mut SqliteConnection,
        to: AgentId,
        at: i64,
    ) -> Result<()> {
        let recipient = to.to_string();
        let number: i64 = sqlx::query_scalar(
            "INSERT INTO mailbox VALUES (?, 1)
             ON CONFLICT(recipient) DO UPDATE SET issued = issued + 1 RETURNING issued"
        ).bind(&recipient).fetch_one(&mut *tx).await?;
        sqlx::query(
            "INSERT INTO pending (recipient,number,at,notice) VALUES (?,?,?,?)",
        )
        .bind(recipient)
        .bind(number)
        .bind(at)
        .bind(Json(self))
        .execute(tx)
        .await?;
        Ok(())
    }

    fn event(self, at: i64) -> Event {
        match self {
            Self::Assignment {
                request,
                issue,
                title,
                app,
                trigger,
                hop,
            } => {
                let mut data = json!({ "request": request, "issue": issue, "title": title });
                if let Some(app) = app {
                    data["app"] = json!(app);
                }
                Event {
                    trigger,
                    kind: Kind::Message(hop),
                    id: format!(
                        "handoff:{}:{}",
                        request.sender,
                        request.key.as_str()
                    ),
                    at,
                    data,
                }
            }
            Self::Answer {
                key,
                from,
                title,
                answer,
                hop,
            } => Event {
                trigger: match answer {
                    Answer::Reply(_) => "handoff_reply",
                    Answer::Proposal(_) => "app_proposal",
                }
                .into(),
                kind: Kind::Message(hop),
                id: format!("answer:{}", key.as_str()),
                at,
                data: json!({"key":key, "from":from, "title":title, "answer":answer}),
            },
        }
    }
}

type Pending = (i64, i64, Json<Notice>);

impl Kept {
    /// Save the prefix and its contents in the same atomic Inbox write.
    /// A delayed retry can arrive even after a model has consumed the event.
    fn receive(&mut self, pending: Vec<Pending>) -> Result<()> {
        for (number, at, Json(notice)) in pending {
            if number <= self.delivered_work {
                continue;
            }
            ensure!(number - self.delivered_work == 1, "Missing work delivery");
            self.enqueue(notice.event(at));
            self.delivered_work = number;
        }
        Ok(())
    }
}

impl Agents {
    pub(super) async fn deliver_work(&self, agent: AgentId) -> Result<bool> {
        let recipient = agent.to_string();
        let db = &self.0.work.0;
        let pending: Vec<Pending> = sqlx::query_as(
            "SELECT number,at,notice FROM pending WHERE recipient=? ORDER BY number LIMIT 64"
        ).bind(&recipient).fetch_all(db).await?;
        let Some(&(last, _, _)) = pending.last() else {
            return Ok(false);
        };
        let (_, changed) = self
            .0
            .store
            .commit(agent, |kept| kept.receive(pending))
            .await?;
        sqlx::query("DELETE FROM pending WHERE recipient=? AND number<=?")
            .bind(recipient)
            .bind(last)
            .execute(db)
            .await?;
        Ok(changed)
    }
}
