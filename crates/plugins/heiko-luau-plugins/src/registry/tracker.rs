//! The host addresses one tracker by stable recipient id. The plugin
//! sees just the request and its brief, with the recipient's own store.

use std::sync::Arc;

use heiko_ui_plugin::{
    ProjectId,
    agents::{
        AgentId,
        work::{Brief, IssueId, Request, Tracker, Update},
    },
    points::{IssueBook, IssueHead},
    registry::HostFuture,
};
use serde_json::Value;

use super::{Registry, WeakRegistry};
use crate::{names::ISSUES, runtime::Hook};

impl Registry {
    pub fn tracker(&self) -> Arc<dyn Tracker> {
        Arc::new(self.downgrade())
    }
}

impl WeakRegistry {
    async fn issue_hook(
        &self,
        owner: &ProjectId,
        hook: Hook,
        input: Value,
    ) -> anyhow::Result<Value> {
        let host = self
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("Tracker has closed"))?;
        let tracker = host
            .plugin(ISSUES)
            .await
            .filter(|active| hook.declared_in(&active.loaded.declaration))
            .ok_or_else(|| {
                anyhow::anyhow!("Local issue tracker is unavailable")
            })?;
        let result = host
            .call_project_hook(&tracker, owner.as_str(), &hook, input)
            .await?;
        if !matches!(hook, Hook::ProjectData) {
            host.project_changed(owner.as_str());
        }
        Ok(result)
    }
}

impl Tracker for WeakRegistry {
    fn record<'a>(
        &'a self,
        owner: &'a ProjectId,
        update: Update,
    ) -> HostFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            let hook = match update {
                Update::Assigned { .. } => Hook::RunStarted,
                Update::Published { .. } => Hook::RunLanded,
            };
            self.issue_hook(owner, hook, serde_json::json!(update))
                .await?;
            Ok(())
        })
    }

    fn lookup<'a>(
        &'a self,
        owner: &'a ProjectId,
        issue: &'a IssueId,
    ) -> HostFuture<'a, anyhow::Result<Option<IssueHead>>> {
        Box::pin(async move {
            // Never authorize work from the UI's cached board.
            let data = self
                .issue_hook(owner, Hook::ProjectData, Value::Null)
                .await?;
            let (book, _) = parse_book(&data["issues"]).ok_or_else(|| {
                anyhow::anyhow!("Local tracker returned an invalid issue book")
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
}

/// The board and the tracker share a single Luau decoding boundary.
/// View links need their plugin and scope, and are bound by the UI.
pub(crate) fn parse_book(issues: &Value) -> Option<(IssueBook, Value)> {
    let mut table = issues.as_object()?.clone();
    let views = table.remove("views").unwrap_or_default();
    // An empty Luau table reads as no list.
    as_lists(&mut table, &["columns", "issues", "moves", "filters"]);
    for issue in table.get_mut("issues")?.as_array_mut()? {
        as_lists(
            issue.as_object_mut()?,
            &[
                "runs",
                "waits_on",
                "blocks",
                "tags",
                "prs",
                "github_issues",
                "triage",
            ],
        );
    }
    let book: IssueBook = serde_json::from_value(Value::Object(table)).ok()?;
    Some((book, views))
}

/// Makes each of `table`'s `keys` a list: one left out, or an empty
/// table, is an empty one.
fn as_lists(table: &mut serde_json::Map<String, Value>, keys: &[&str]) {
    for key in keys {
        let value = table.entry(*key).or_insert(Value::Null);
        if value
            .as_object()
            .map_or(value.is_null(), |map| map.is_empty())
        {
            *value = Value::Array(Vec::new());
        }
    }
}
