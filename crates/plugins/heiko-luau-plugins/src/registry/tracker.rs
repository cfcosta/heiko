//! The host addresses one tracker by stable recipient id. The plugin
//! sees just the request and its brief, with the recipient's own store.

use std::sync::Arc;

use heiko_ui_plugin::{
    OwnerId,
    agents::{
        AgentId,
        work::{Brief, IssueId, Request, Tracker, Update, WorkIssue},
    },
    points::IssueHead,
    registry::HostFuture,
};
use serde_json::Value;

use super::{Registry, WeakRegistry};
use crate::{
    names::{ISSUES, MEMORY},
    runtime::Hook,
};

impl Registry {
    pub fn tracker(&self) -> Arc<dyn Tracker> {
        Arc::new(self.downgrade())
    }
}

impl WeakRegistry {
    async fn plugin_hook(
        &self,
        plugin_name: &str,
        owner: &OwnerId,
        hook: Hook,
        input: Value,
    ) -> anyhow::Result<Value> {
        let host = self
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("Plugin host has closed"))?;
        let plugin = host
            .plugin(plugin_name, (*owner).into())
            .filter(|active| hook.declared_in(&active.loaded.declaration))
            .ok_or_else(|| {
                anyhow::anyhow!("Plugin '{plugin_name}' is unavailable")
            })?;
        let result =
            host.call_owner_hook(&plugin, *owner, &hook, input).await?;
        if !matches!(hook, Hook::OwnerData | Hook::WorkIssue)
            && !matches!(
                (&hook, &result),
                (Hook::RunPublished, Value::Bool(false))
            )
        {
            host.invalidate_views();
        }
        Ok(result)
    }

    async fn issue_hook(
        &self,
        owner: &OwnerId,
        hook: Hook,
        input: Value,
    ) -> anyhow::Result<Value> {
        self.plugin_hook(ISSUES, owner, hook, input).await
    }
}

impl Tracker for WeakRegistry {
    fn record<'a>(
        &'a self,
        owner: &'a OwnerId,
        update: Update,
    ) -> HostFuture<'a, anyhow::Result<bool>> {
        Box::pin(async move {
            let input = serde_json::json!(update);
            match update {
                Update::Assigned { issue, .. } => {
                    let assigned =
                        self.issue_hook(owner, Hook::RunStarted, input).await?;
                    anyhow::ensure!(
                        assigned.as_str() == Some(issue.as_str()),
                        "Tracker did not confirm assignment to {}",
                        issue.as_str()
                    );
                    Ok(true)
                }
                Update::Published { .. } => {
                    let changed = self
                        .issue_hook(owner, Hook::RunPublished, input)
                        .await?;
                    Ok(serde_json::from_value(changed)?)
                }
            }
        })
    }

    fn work_issue<'a>(
        &'a self,
        owner: &'a OwnerId,
        issue: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<WorkIssue>>> {
        Box::pin(async move {
            let data = self
                .issue_hook(
                    owner,
                    Hook::WorkIssue,
                    serde_json::json!({"id": issue}),
                )
                .await?;
            let snapshot: Option<WorkIssue> = serde_json::from_value(data)?;
            anyhow::ensure!(
                snapshot.as_ref().is_none_or(|found| &found.id == issue),
                "Local tracker returned a different issue"
            );
            Ok(snapshot)
        })
    }

    fn lookup<'a>(
        &'a self,
        owner: &'a OwnerId,
        issue: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<IssueHead>>> {
        Box::pin(async move {
            let data =
                self.issue_hook(owner, Hook::OwnerData, Value::Null).await?;
            let book =
                crate::issue_book::parse(&data["issues"]).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Local tracker returned an invalid issue book"
                    )
                })?;
            Ok(book
                .issues
                .into_iter()
                .find(|entry| entry.id == issue.as_str()))
        })
    }

    fn file<'a>(
        &'a self,
        recipient: AgentId,
        request: &'a Request,
        brief: &'a Brief,
    ) -> HostFuture<'a, anyhow::Result<IssueId>> {
        Box::pin(async move {
            let result = self
                .issue_hook(
                    &recipient.scope(),
                    Hook::ReceiveWork,
                    serde_json::json!({"request":request,"brief":brief}),
                )
                .await?;
            Ok(serde_json::from_value(result)?)
        })
    }

    fn list<'a>(
        &'a self,
        owner: &'a OwnerId,
    ) -> HostFuture<'a, anyhow::Result<Vec<IssueHead>>> {
        Box::pin(async move {
            let data =
                self.issue_hook(owner, Hook::OwnerData, Value::Null).await?;
            let book =
                crate::issue_book::parse(&data["issues"]).ok_or_else(|| {
                    anyhow::anyhow!(
                        "Local tracker returned an invalid issue book"
                    )
                })?;
            Ok(book.issues)
        })
    }

    fn create_issue<'a>(
        &'a self,
        owner: &'a OwnerId,
        title: &'a str,
        description: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.issue_hook(
                owner,
                Hook::Action("save".to_owned()),
                serde_json::json!({
                    "title": title,
                    "description": description,
                }),
            )
            .await?;
            Ok(())
        })
    }

    fn triage_issue<'a>(
        &'a self,
        owner: &'a OwnerId,
        issue: &'a IssueId,
        status: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.issue_hook(
                owner,
                Hook::Action("triage".to_owned()),
                serde_json::json!({
                    "issue": issue,
                    "to": status,
                }),
            )
            .await?;
            Ok(())
        })
    }

    fn memory_summary<'a>(
        &'a self,
        owner: &'a OwnerId,
    ) -> HostFuture<'a, anyhow::Result<Value>> {
        Box::pin(async move {
            self.plugin_hook(MEMORY, owner, Hook::OwnerData, Value::Null)
                .await
        })
    }

    fn memory_note<'a>(
        &'a self,
        owner: &'a OwnerId,
        text: &'a str,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            self.plugin_hook(
                MEMORY,
                owner,
                Hook::Action("remember".to_owned()),
                serde_json::json!({ "text": text }),
            )
            .await?;
            Ok(())
        })
    }
}
