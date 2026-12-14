//! Helpers shared by the tests that drive whole runs: heiko-agent's own
//! ([`heiko_agent::testing::support`]) plus lightweight test doubles.

#![allow(unused_imports, dead_code)]

use std::{future::Future, pin::Pin};

use async_trait::async_trait;
use futures_util::StreamExt;
pub use heiko_agent::testing::support::*;
use heiko_agent::{
    agent::{Agent, Input, Outcome, Run},
    error::{PluginError, ToolError},
    event::RunEvent,
    plugin::{Plugin, PluginCtx, PluginRun, RunPlan},
    tool::{AgentTool, ExecutionMode, Exposure, ToolCtx, ToolOutput},
};
use heiko_ai::message::{InputBlock, Message, UserContent};
use heiko_store::Store;
use serde_json::{Value, json};

/// Opens a fresh in-memory SQLite store.
pub async fn memory_store() -> Store {
    heiko_store_sqlite::memory().await.unwrap()
}

/// Drains a run's event stream and returns `(events, outcome)`.
pub async fn drain_run(mut run: Run) -> (Vec<RunEvent>, Outcome) {
    let events = run.events().collect().await;
    (events, run.outcome().await.unwrap())
}

/// Starts a run, drains its events, and returns `(events, outcome)`.
pub async fn run_to_end(
    agent: &Agent,
    store: &Store,
    input: impl Into<Input>,
) -> (Vec<RunEvent>, Outcome) {
    drain_run(agent.start(input, store)).await
}

/// Wraps any cloneable [`PluginRun`] as a [`Plugin`] with no `start` logic.
#[derive(Clone)]
pub struct RunPlugin<R> {
    name: String,
    run: R,
}

impl<R> RunPlugin<R> {
    pub fn new(name: impl Into<String>, run: R) -> Self {
        Self {
            name: name.into(),
            run,
        }
    }
}

#[async_trait]
impl<R: PluginRun + Clone + Sync + 'static> Plugin for RunPlugin<R> {
    fn name(&self) -> &str {
        &self.name
    }

    async fn start(
        &self,
        _plan: &mut RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        Ok(Box::new(self.run.clone()))
    }
}

type BoxToolFuture =
    Pin<Box<dyn Future<Output = Result<ToolOutput, ToolError>> + Send>>;
type ToolFn = Box<dyn Fn(Value, ToolCtx) -> BoxToolFuture + Send + Sync>;

/// A lightweight closure-backed [`AgentTool`] for tests.
pub struct FnTool {
    name: String,
    description: String,
    schema: Value,
    exposure: Exposure,
    mode: ExecutionMode,
    call: ToolFn,
}

impl FnTool {
    pub fn new<F, Fut>(name: impl Into<String>, schema: Value, f: F) -> Self
    where
        F: Fn(Value, ToolCtx) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<ToolOutput, ToolError>> + Send + 'static,
    {
        let name = name.into();
        let description = format!("Test tool {name}.");
        Self {
            name,
            description,
            schema,
            exposure: Exposure::Direct,
            mode: ExecutionMode::Parallel,
            call: Box::new(move |args, ctx| Box::pin(f(args, ctx))),
        }
    }

    pub fn sync<F>(name: impl Into<String>, schema: Value, f: F) -> Self
    where
        F: Fn(Value, ToolCtx) -> Result<ToolOutput, ToolError>
            + Send
            + Sync
            + 'static,
    {
        Self::new(name, schema, move |args, ctx| {
            let result = f(args, ctx);
            async move { result }
        })
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn exposure(mut self, exposure: Exposure) -> Self {
        self.exposure = exposure;
        self
    }

    pub fn mode(mut self, mode: ExecutionMode) -> Self {
        self.mode = mode;
        self
    }
}

#[async_trait]
impl AgentTool for FnTool {
    fn name(&self) -> &str {
        &self.name
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> &Value {
        &self.schema
    }

    fn execution_mode(&self) -> ExecutionMode {
        self.mode
    }

    fn exposure(&self) -> Exposure {
        self.exposure
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        (self.call)(args, ctx).await
    }
}

/// Echoes its required `text` string argument.
pub fn echo_text_tool() -> FnTool {
    FnTool::sync(
        "echo",
        json!({
            "type": "object",
            "properties": {"text": {"type": "string"}},
            "required": ["text"],
        }),
        |args, _| {
            Ok(ToolOutput::text(args["text"].as_str().unwrap_or_default()))
        },
    )
    .description("Echoes its text.")
}

/// Echoes its raw JSON arguments as text.
pub fn echo_args_tool() -> FnTool {
    FnTool::sync("echo", json!({"type": "object"}), |args, _| {
        Ok(ToolOutput::text(args.to_string()))
    })
    .description("Echoes.")
}

/// Returns the text blocks (or `"<image>"`) of a user message.
pub fn user_texts(message: &Message) -> Vec<String> {
    match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => vec![text.clone()],
            UserContent::Blocks(blocks) => blocks
                .iter()
                .map(|block| match block {
                    InputBlock::Text(text) => text.text.clone(),
                    InputBlock::Image(_) => "<image>".into(),
                })
                .collect(),
        },
        other => panic!("expected a user message, got {other:?}"),
    }
}

/// Returns the text of the first content block of a tool result message.
pub fn tool_result_text(message: &Message) -> String {
    match message {
        Message::ToolResult(result) => match &result.content[0] {
            InputBlock::Text(text) => text.text.clone(),
            InputBlock::Image(_) => "<image>".into(),
        },
        other => panic!("expected a tool result, got {other:?}"),
    }
}
