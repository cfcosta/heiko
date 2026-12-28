//! Tool traits (`heiko_agent::tool`).

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{
        AgentTool,
        ExecutionMode,
        Exposure,
        ToolCtx,
        ToolOutput,
        TypedTool,
        typed,
    },
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Debug, Deserialize, JsonSchema)]
struct SearchArgs {
    /// What to look for.
    query: String,
    limit: Option<u32>,
}

struct Search;

#[async_trait]
impl TypedTool for Search {
    type Args = SearchArgs;
    const NAME: &'static str = "search";
    const DESCRIPTION: &'static str = "Search the index.";

    async fn call(
        &self,
        args: SearchArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput::text(format!(
            "{}:{}",
            args.query,
            args.limit.unwrap_or(10)
        )))
    }
}

/// A typed tool's schema is generated from its argument type (an
/// `Option` field optional, the rest required), and it runs with the
/// arguments parsed into that type.
#[test]
fn typed_tool_adapts() {
    let tool = typed(Search);
    let schema = tool.parameters();
    assert_eq!(schema["type"], "object");
    assert_eq!(schema["properties"]["query"]["type"], "string");
    assert_eq!(schema["required"], json!(["query"]));

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let output =
        runtime
            .block_on(tool.call(
                json!({"query": "tokio", "limit": 3}),
                ToolCtx::detached(),
            ))
            .unwrap();
    assert_eq!(output, ToolOutput::text("tokio:3"));
    // Arguments that do not match the type are an error, not a panic.
    let err = runtime
        .block_on(tool.call(json!({"query": 5}), ToolCtx::detached()))
        .unwrap_err();
    assert!(
        err.to_string().contains("invalid type"),
        "expected clear type error, got: {err}"
    );
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StrictArgs {
    /// Target identifier.
    id: String,
    count: Option<u32>,
}

struct NestedSequentialTool;

#[async_trait]
impl TypedTool for NestedSequentialTool {
    type Args = StrictArgs;
    const NAME: &'static str = "nested_seq";
    const DESCRIPTION: &'static str = "A nested sequential tool.";

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    fn output_schema(&self) -> Option<Value> {
        Some(json!({
            "type": "object",
            "properties": { "ok": { "type": "boolean" } },
            "required": ["ok"]
        }))
    }

    async fn call(
        &self,
        args: StrictArgs,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Ok(ToolOutput {
            content: vec![],
            details: None,
            structured: Some(json!({
                "ok": true,
                "id": args.id,
                "count": args.count,
            })),
        })
    }
}

#[test]
fn typed_tool_forwards_metadata_and_rejects_missing_or_unknown_fields() {
    let tool = typed(NestedSequentialTool);
    assert_eq!(tool.name(), "nested_seq");
    assert_eq!(tool.description(), "A nested sequential tool.");
    assert_eq!(tool.execution_mode(), ExecutionMode::Sequential);
    assert_eq!(tool.exposure(), Exposure::Nested);
    assert_eq!(
        tool.output_schema(),
        Some(&json!({
            "type": "object",
            "properties": { "ok": { "type": "boolean" } },
            "required": ["ok"]
        }))
    );

    let schema = tool.parameters();
    assert_eq!(schema["additionalProperties"], json!(false));
    assert_eq!(schema["required"], json!(["id"]));
    assert_eq!(
        schema["properties"]["id"]["description"],
        json!("Target identifier.")
    );

    // Builder overrides on TypedAdapter take precedence over trait defaults.
    let overridden = typed(Search)
        .with_execution_mode(ExecutionMode::Sequential)
        .with_exposure(Exposure::Nested);
    assert_eq!(overridden.execution_mode(), ExecutionMode::Sequential);
    assert_eq!(overridden.exposure(), Exposure::Nested);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();

    // Missing required field produces a clear error naming the field.
    let missing_err = runtime
        .block_on(tool.call(json!({}), ToolCtx::detached()))
        .unwrap_err();
    assert!(
        missing_err.to_string().contains("missing field `id`"),
        "unexpected error: {missing_err}"
    );

    // Unknown field is rejected when `deny_unknown_fields` is set.
    let unknown_err = runtime
        .block_on(
            tool.call(json!({"id": "a", "extra": 1}), ToolCtx::detached()),
        )
        .unwrap_err();
    assert!(
        unknown_err.to_string().contains("unknown field `extra`"),
        "unexpected error: {unknown_err}"
    );
}
