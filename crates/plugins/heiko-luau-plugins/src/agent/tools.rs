//! Tool adapters exposing Luau-declared tools to the model and code mode.

use std::sync::Arc;

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ToolCtx, ToolOutput, ToolSource},
};
use serde_json::{Value, json};

use super::{LuauPlugins, MAX_FAILURES, reach::ToolReach};
use crate::{
    Record,
    ToolSpec,
    actor::HookError,
    runtime::{Hook, NoReach, Reach},
};

impl LuauPlugins {
    /// The tools of the versions active now.
    pub(super) fn tools_now(&self) -> Vec<Arc<dyn AgentTool>> {
        let owner = &self.0.chat.owner;
        self.0
            .active()
            .iter()
            .flat_map(|active| {
                active
                    .loaded
                    .declaration
                    .tools
                    .iter()
                    .filter(|spec| {
                        spec.offered(
                            &active.settings,
                            owner,
                            &active.loaded.declaration.uses,
                        )
                    })
                    .map(|spec| {
                        Arc::new(LuauTool {
                            plugins: self.clone(),
                            plugin: active.loaded.declaration.name.clone(),
                            spec: spec.clone(),
                        }) as Arc<dyn AgentTool>
                    })
            })
            .collect()
    }
}

/// The plugins' tools as they are now, for code mode: a run's own tools
/// hide those of the same name, so this offers the ones that came after
/// it started.
pub(super) struct LiveTools(pub(super) LuauPlugins);

#[async_trait]
impl ToolSource for LiveTools {
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        self.0.tools_now()
    }
}

/// A tool a Luau plugin adds. A call goes to the plugin's version of the
/// moment.
struct LuauTool {
    plugins: LuauPlugins,
    plugin: String,
    spec: ToolSpec,
}

#[async_trait]
impl AgentTool for LuauTool {
    fn name(&self) -> &str {
        &self.spec.name
    }

    fn description(&self) -> &str {
        &self.spec.description
    }

    fn parameters(&self) -> &Value {
        &self.spec.parameters
    }

    fn exposure(&self) -> heiko_agent::tool::Exposure {
        self.spec.exposure
    }

    fn output_schema(&self) -> Option<&Value> {
        self.spec.output_schema.as_ref()
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let inner = &self.plugins.0;
        let Some(plugin) = ctx.plugin().cloned() else {
            return Err("a Luau plugin's tool runs only in a run".into());
        };
        let tool = Hook::Tool(self.spec.name.clone());
        let Some(active) = inner.plugin(&self.plugin).filter(|active| {
            active.loaded.declaration.tools.iter().any(|spec| {
                spec.name == self.spec.name
                    && spec.offered(
                        &active.settings,
                        &inner.chat.owner,
                        &active.loaded.declaration.uses,
                    )
            })
        }) else {
            return Err(format!(
                "{} has no tool {} any more",
                self.plugin, self.spec.name
            )
            .into());
        };
        let reach: Arc<dyn Reach> = Arc::new(ToolReach {
            ctx: ctx.clone(),
            files: inner.files_of(&active),
            run: inner.run_reach(&active, &plugin, None, None),
        });
        let shared = inner
            .runs
            .lock()
            .expect("not poisoned")
            .get(&ctx.run)
            .and_then(std::sync::Weak::upgrade)
            .ok_or("the plugin session ended")?;
        let hooks = inner.hooks(&active, &shared, &plugin);
        let value = match hooks
            .invoke(&tool, args.clone(), reach, Some(ctx.call_id()))
            .await
        {
            Some(Err(HookError::Raised(error))) => {
                plugin
                    .publish(&Record::Log {
                        plugin: self.plugin.clone(),
                        lines: vec![format!("{}: {error}", self.spec.name)],
                    })
                    .await;
                return Err(error.into());
            }
            Some(Ok(value)) => value,
            Some(Err(HookError::Host(_))) => {
                return Err(format!(
                    "{} failed; its plugin's page says why",
                    self.spec.name
                )
                .into());
            }
            None => return Err(format!(
                "{} is off for this run: {MAX_FAILURES} of its hooks failed",
                self.plugin
            )
            .into()),
        };
        let (text, value) = replied(value);
        if self.plugin == crate::names::ISSUES
            && self.spec.name == "issue_open"
            && let Some(link) = &inner.issue_link
        {
            let id = value["issue"]["id"]
                .as_str()
                .ok_or("issue_open returned no issue id")?;
            link.attach(id.to_owned().try_into()?)?;
        }
        let step = if self.spec.step {
            let input = json!({ "call": args, "result": value });
            hooks
                .call(
                    Hook::Step(self.spec.name.clone()),
                    input,
                    Arc::new(NoReach),
                )
                .await
        } else {
            None
        };
        Ok(ToolOutput {
            details: Some(json!({
                "plugin": self.plugin,
                "value": value,
                "step": step,
                "kind": self.spec.kind,
            })),
            structured: self.output_schema().map(|_| value),
            ..ToolOutput::text(text)
        })
    }
}

/// What a tool answered, as the model reads it and as its step reads it:
/// `heiko.reply(text, data)` splits them; anything else is both, as text
/// or JSON for the model.
fn replied(value: Value) -> (String, Value) {
    match value.get("heiko_reply") {
        Some(reply) => (
            reply["text"].as_str().unwrap_or_default().to_owned(),
            reply["data"].clone(),
        ),
        None => (
            match &value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
            value,
        ),
    }
}
