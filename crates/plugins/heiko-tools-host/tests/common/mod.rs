//! Helpers the tool tests share.

#![allow(dead_code)]

use std::{io::Cursor, path::Path};

use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, RunId, ToolCtx, ToolOutput, ToolUpdates},
    validation::ArgumentSchema,
};
use heiko_ai::message::InputBlock;
use image::{DynamicImage, ImageFormat};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

/// `structured` is a result `tool`'s declared output schema accepts as
/// it is: valid, and with nothing for the lenient coercion to change
/// (`AgentTool::output_schema`).
pub fn assert_matches_output_schema(tool: &dyn AgentTool, structured: &Value) {
    let schema = ArgumentSchema::new(
        tool.output_schema()
            .expect("the tool declares an output schema"),
    )
    .expect("the output schema compiles");
    let accepted = schema
        .validate(structured)
        .unwrap_or_else(|error| panic!("{error}: {structured}"));
    assert_eq!(&accepted, structured, "the schema had to coerce it");
}

/// The text of the first content block in `output`.
pub fn text_of(output: &ToolOutput) -> &str {
    match &output.content[0] {
        InputBlock::Text(text) => &text.text,
        other => panic!("expected a text block, got {other:?}"),
    }
}

/// The structured payload returned by a tool.
pub fn structured_of(output: &ToolOutput) -> &Value {
    output
        .structured
        .as_ref()
        .expect("tool returns structured output")
}

/// A detached tool context whose cancellation token is already cancelled.
pub fn cancelled_ctx() -> ToolCtx {
    let ctx = ToolCtx::detached();
    ctx.cancel.cancel();
    ctx
}

/// A tool context wired to `cancel` and a discarded updates channel.
pub fn tool_ctx(cancel: CancellationToken) -> ToolCtx {
    let (updates, _) = ToolUpdates::channel("call_1");
    ToolCtx::new(cancel, updates, RunId("run_1".into()))
}

/// Calls `tool` with a detached context on the test runtime.
pub fn call_tool(
    tool: &dyn AgentTool,
    args: Value,
) -> Result<ToolOutput, ToolError> {
    heiko_testing::block_on(tool.call(args, ToolCtx::detached()))
}

/// Calls `tool` with a detached context and returns its first text block.
pub fn call_tool_text(
    tool: &dyn AgentTool,
    args: Value,
) -> Result<String, ToolError> {
    call_tool(tool, args).map(|out| text_of(&out).to_owned())
}

/// Makes the process's global Git configuration name an excludes file
/// that lists `global-excluded.txt`, as a person's `core.excludesFile`
/// would. Nextest runs each test in a process of its own, and no other
/// test uses that name.
pub fn exclude_globally(config_dir: &Path) {
    let excludes = config_dir.join("ignore");
    std::fs::write(&excludes, "global-excluded.txt\n").unwrap();
    let config = config_dir.join("gitconfig");
    std::fs::write(
        &config,
        format!("[core]\n\texcludesFile = {}\n", excludes.display()),
    )
    .unwrap();
    // SAFETY: set before this test starts any thread that reads the
    // environment.
    unsafe { std::env::set_var("GIT_CONFIG_GLOBAL", &config) };
}

/// Encodes `image` in `format` into a byte vector.
pub fn encode_image(image: DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image.write_to(&mut out, format).unwrap();
    out.into_inner()
}
