//! The host addresses one tracker by stable recipient id. The plugin
//! sees just the request and its brief, with the recipient's own store.

use std::sync::Arc;

use heiko_ui_plugin::{
    agents::{
        AgentId,
        work::{Brief, IssueId, Request, Tracker},
    },
    registry::HostFuture,
};

use super::{Registry, WeakRegistry};
use crate::{names::ISSUES, runtime::Hook};

impl Registry {
    pub fn tracker(&self) -> Arc<dyn Tracker> {
        Arc::new(self.downgrade())
    }
}

impl Tracker for WeakRegistry {
    fn file<'a>(
        &'a self,
        recipient: AgentId,
        request: &'a Request,
        brief: &'a Brief,
    ) -> HostFuture<'a, anyhow::Result<IssueId>> {
        Box::pin(async move {
            let host = self
                .upgrade()
                .ok_or_else(|| anyhow::anyhow!("Tracker has closed"))?;
            let tracker = host
                .plugin(ISSUES)
                .await
                .filter(|active| {
                    Hook::ReceiveWork.declared_in(&active.loaded.declaration)
                })
                .ok_or_else(|| {
                    anyhow::anyhow!("Local issue tracker is unavailable")
                })?;
            let scope = recipient.scope();
            let result = host
                .call_project_hook(
                    &tracker,
                    scope.as_str(),
                    &Hook::ReceiveWork,
                    serde_json::json!({"request":request, "brief":brief}),
                )
                .await?;
            let issue = serde_json::from_value(result)?;
            host.project_changed(scope.as_str());
            Ok(issue)
        })
    }
}
