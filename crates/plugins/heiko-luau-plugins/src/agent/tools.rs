//! Tool adapters exposing Luau-declared tools to the model and code mode.

use std::sync::Arc;

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ToolCtx, ToolOutput, ToolSource},
};
use serde_json::{Value, json};

use super::{
    LuauPlugins,
    MAX_FAILURES,
    failures_of,
    reach::{RunReach, ToolReach},
};
use crate::{
    Record,
    ToolSpec,
    runtime::{Hook, NoReach, Outcome, Reach},
};

impl LuauPlugins {
    /// The tools of the versions active now.
    pub(super) fn tools_now(&self) -> Vec<Arc<dyn AgentTool>> {
        self.0
            .active()
            .iter()
            .flat_map(|active| {
                active
                    .loaded
                    .declaration
                    .tools
                    .iter()
                    .filter(|spec| spec.offered(&active.settings))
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

    /// A tool that waits for the person is the model's alone: a script's
    /// call would end with the script, the person still answering.
    fn exposure(&self) -> heiko_agent::tool::Exposure {
        if self.spec.model_only {
            heiko_agent::tool::Exposure::ModelOnly
        } else if self.spec.nested {
            heiko_agent::tool::Exposure::Nested
        } else {
            heiko_agent::tool::Exposure::default()
        }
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
                spec.name == self.spec.name && spec.offered(&active.settings)
            })
        }) else {
            return Err(format!(
                "{} has no tool {} any more",
                self.plugin, self.spec.name
            )
            .into());
        };
        let files = inner.files_of(&active);
        let uses = &active.loaded.declaration.uses;
        let run = (uses.infer || uses.chats || uses.agents).then(|| RunReach {
            plugin_name: self.plugin.clone(),
            plugin: plugin.clone(),
            decide: inner.decide.clone(),
            named: uses.model.clone(),
            run_model: inner.run["model"].as_str().unwrap_or_default().into(),
            transcript: None,
            conversation: None,
            chats: inner.dispatch.as_ref().and_then(|d| d.chats.clone()),
            agents: inner.dispatch.as_ref().and_then(|d| d.registry.agents()),
            place: inner.place(),
            listed: inner
                .dispatch
                .as_ref()
                .map(|dispatch| dispatch.registry.clone()),
        });
        let reach: Arc<dyn Reach> = Arc::new(ToolReach {
            plugin_name: self.plugin.clone(),
            ctx: ctx.clone(),
            plugin: plugin.clone(),
            decide: inner.decide.clone(),
            files,
            run,
            dispatch: inner.dispatch.clone(),
            place: inner.place(),
        });
        let shared = inner.run_state(&ctx.run);
        let failures_map =
            shared.lock().expect("not poisoned").failures.clone();
        let failures_before = failures_of(&failures_map, &self.plugin);
        let ready = inner
            .ready_hook(
                &active,
                &tool,
                args.clone(),
                &shared,
                &plugin,
                reach,
                Some(ctx.call_id()),
            )
            .await;
        let outcome = match ready {
            Some((ready, _)) => Some(ready.run(&active, &tool).await),
            None => None,
        };
        let value = match outcome {
            // An error the tool raised is its answer, as a value is: the
            // model reads it, and its plugin is not at fault (ADR 0027).
            Some(Outcome {
                error: Some(error),
                raised: true,
                ..
            }) => {
                plugin
                    .publish(&Record::Log {
                        plugin: self.plugin.clone(),
                        lines: vec![format!("{}: {error}", self.spec.name)],
                    })
                    .await;
                return Err(error.into());
            }
            Some(outcome) => {
                inner
                    .apply(&active, &tool, outcome, &failures_map, &plugin)
                    .await
            }
            None => None,
        };
        let Some(value) = value else {
            if inner.off(&failures_map, &self.plugin)
                && failures_before >= MAX_FAILURES
            {
                return Err(format!(
                    "{} is off for this run: {MAX_FAILURES} of its hooks failed",
                    self.plugin
                )
                .into());
            }
            return Err(format!(
                "{} failed; its plugin's page says why",
                self.spec.name
            )
            .into());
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
            inner
                .call_unlocked(
                    &active,
                    Hook::Step(self.spec.name.clone()),
                    input,
                    &shared,
                    &plugin,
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
