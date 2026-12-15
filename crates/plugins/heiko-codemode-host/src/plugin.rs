//! The plugin: the `codemode` tool, wired to the run through
//! `ToolCtx::call`, `ToolCtx::catalog` and `ToolCtx::plugin`.
//!
//! - [`Codemode`] is the plugin. Its `start` puts the Luau signatures
//!   of the run's `Direct` tools in the run's context.
//! - [`CodemodeTool`] is the tool. Each call parses the options line,
//!   waits for the tool sources the script needs, folds the store from
//!   the plugin's records, runs the script against a [`Host`] over the
//!   call's `ToolCtx`, and keeps a successful script's store writes.
//!
//! Sequential tools: the loop runs a caller's nested calls so that a
//! `Sequential` tool's call waits for that caller's other calls and runs
//! alone (`docs/reference/plugins.md`, "Scheduling"). A script is one
//! caller, so among one script's calls the rule holds; the engine also
//! queues a script's sequential calls behind one another, so they reach
//! the loop in the order the script made them. Across scripts nothing
//! is serialized: two codemode calls in one batch are two callers, and a
//! `Sequential` tool called by both may run alongside the other
//! script's calls, as two tools that call tools would.

use std::{collections::BTreeSet, path::PathBuf, sync::Arc, time::Duration};

use async_trait::async_trait;
use heiko_agent::{
    error::{PluginError, ToolError},
    plugin::{Plugin, PluginCtx, PluginRun, RunPlan},
    tool::{AgentTool, Catalog, ExecutionMode, Exposure, ToolCtx, ToolOutput},
};
use heiko_ai::message::{ImageContent, InputBlock, Usage};
use heiko_decide::Decider;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Host,
    Item,
    Namespace,
    PLUGIN,
    Request,
    ToolCall,
    ToolEntry,
    ToolReply,
    description::{self, NAME},
    inference_budget::{Budget, Limits},
    inference_trace,
    options,
    run,
    signature::{self, CATALOG_BUDGET_TOKENS},
    store,
    workspace_modules::WorkspaceModules,
};

/// Why a codemode call that no plugin added cannot run.
pub const NOT_A_PLUGIN: &str = "codemode runs only as its plugin's tool: \
add it with `Agent::plugin(Codemode::new(..))`";

/// The heading of the signatures `start` puts in the run's context.
pub const CONTEXT_HEADING: &str = "Tools a `codemode` script can call, as \
Luau signatures (types write `{ key: T }`, but table literals MUST use `=`, \
as in `{ key = [=[raw]=] }`, never `:` or backticks). Others may be callable \
too: find them with `search_tools(query)`.";

/// The Codemode plugin: adds the `codemode` tool, and lists the run's
/// direct tools' signatures in its context.
pub struct Codemode {
    tool: Arc<CodemodeTool>,
    inference_limits: Limits,
    inference_model: Option<String>,
    fast_model: Option<String>,
    keep_direct: Vec<String>,
    repo_tree: Option<Arc<dyn heiko_ui_plugin::vcs::RepoTreeReader>>,
    workspace_dir: Option<PathBuf>,
}

impl Codemode {
    /// A plugin whose scripts ask `decide`, when given one; without one,
    /// `decide` is nil and the description says so.
    pub fn new(decide: Option<Arc<dyn Decider>>) -> Self {
        Self {
            tool: Arc::new(CodemodeTool::new(decide, None)),
            inference_limits: Limits::default(),
            inference_model: None,
            fast_model: None,
            keep_direct: Vec::new(),
            repo_tree: None,
            workspace_dir: None,
        }
    }

    /// Expose zero-copy read-only VCS tree reads (`tools.repo_list`,
    /// `tools.repo_read`) inside recursive (`depth > 0`) `tools.infer` runs.
    pub fn with_repo_tree(
        mut self,
        reader: Arc<dyn heiko_ui_plugin::vcs::RepoTreeReader>,
    ) -> Self {
        self.repo_tree = Some(reader);
        self
    }

    /// Keep the named [`Exposure::Direct`] tools declared to the model
    /// alongside `codemode` instead of converting them to `Nested`.
    pub fn with_direct_tools<I, S>(mut self, names: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keep_direct = names.into_iter().map(Into::into).collect();
        self
    }

    /// Set the limits shared by inference calls in each agent run.
    pub fn with_inference_limits(mut self, limits: Limits) -> Self {
        self.inference_limits = limits;
        self
    }

    /// Override the host model for inference calls.
    pub fn with_inference_model(mut self, model: impl Into<String>) -> Self {
        self.inference_model = Some(model.into());
        self
    }

    /// Set the default fast-tier model used for leaf (`depth = 0`) inference
    /// calls when neither a per-call `model` nor `with_inference_model` is set.
    pub fn with_fast_model(mut self, model: impl Into<String>) -> Self {
        self.fast_model = Some(model.into());
        self
    }

    /// Resolve `require(name)` from `<workspace>/.heiko/lib/<name>.luau`, and
    /// mirror recursive (`depth > 0`) `tools.infer` transcripts to
    /// `<workspace>/.heiko/crew/<trace_id>/context.md`.
    pub fn with_workspace(mut self, path: impl Into<PathBuf>) -> Self {
        let dir = path.into();
        self.workspace_dir = Some(dir.clone());
        self.tool = Arc::new(CodemodeTool::new_with(
            self.tool.decide.clone(),
            Some(WorkspaceModules::new(dir)),
            self.tool.artifacts.clone(),
            self.tool.store_inline_threshold,
        ));
        self
    }

    /// Back codemode spills, large `store`/`load` values, `artifacts.*`, and
    /// `final_artifact` with `bytes`.
    pub fn with_artifacts(mut self, bytes: heiko_artifacts::Bytes) -> Self {
        self.tool = Arc::new(CodemodeTool::new_with(
            self.tool.decide.clone(),
            self.tool.workspace.clone(),
            Some(bytes),
            self.tool.store_inline_threshold,
        ));
        self
    }

    /// Override the inline JSON byte threshold above which `store(key, value)`
    /// spills into `heiko-artifacts`.
    pub fn with_store_inline_threshold(mut self, bytes: usize) -> Self {
        self.tool = Arc::new(CodemodeTool::new_with(
            self.tool.decide.clone(),
            self.tool.workspace.clone(),
            self.tool.artifacts.clone(),
            bytes,
        ));
        self
    }

    /// The tool the plugin adds.
    pub fn tool(&self) -> Arc<CodemodeTool> {
        self.tool.clone()
    }
}

impl Default for Codemode {
    fn default() -> Self {
        Self::new(None)
    }
}

#[async_trait]
impl Plugin for Codemode {
    fn name(&self) -> &str {
        PLUGIN
    }

    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        vec![self.tool.clone()]
    }

    /// Lists the signatures of the run's `Direct` tools that fit
    /// [`CATALOG_BUDGET_TOKENS`]. Only tools in the plan when this runs
    /// are listed, so a plugin that adds tools (heiko-mcp) goes before
    /// this one.
    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        if plan.tools().iter().any(|tool| tool.name() == "infer") {
            return Err("codemode cannot add infer: a tool with that name already exists".into());
        }
        let records = ctx.records().await.map_err(PluginError::from)?;
        let restored = inference_trace::restore_budget(&records, &ctx.run)
            .map_err(PluginError::from)?;
        let budget = Budget::restored(self.inference_limits, restored);
        let infer = Arc::new(crate::infer_recursive::InferTool::new(
            crate::infer_recursive::InferToolConfig {
                budget,
                host_model: plan.model().to_owned(),
                inference_model: self.inference_model.clone(),
                fast_model: self.fast_model.clone(),
                reasoning: plan.reasoning,
                artifacts: self.tool.artifacts.clone(),
                repo_tree: self.repo_tree.clone(),
                workspace_dir: self.workspace_dir.clone(),
            },
        ));
        plan.add_tool(infer);
        let tools: Vec<ToolEntry> = plan
            .tools()
            .iter()
            .filter(|tool| {
                tool.exposure() == Exposure::Direct && tool.name() != NAME
            })
            .map(|tool| entry(tool.as_ref(), &[]))
            .collect();
        plan.nest_direct_tools_except(&self.keep_direct);
        if let Some(text) = context(&tools) {
            let digest = context_digest(&text);
            if last_context_digest(&records).as_deref() != Some(digest.as_str())
            {
                plan.context.push(text);
                let _ = ctx
                    .record(&json!({ "kind": "context", "digest": digest }))
                    .await;
            }
        }
        Ok(Box::new(CodemodeRun))
    }

    async fn start_idle(
        &self,
        _plan: &RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError> {
        Ok(Some(Box::new(CodemodeRun)))
    }
}

/// Resets the recorded context digest after a conversation-dropping
/// compaction so the next turn re-injects the `codemode` tool catalog.
struct CodemodeRun;

#[async_trait]
impl PluginRun for CodemodeRun {
    async fn rewritten(
        &mut self,
        _before: &[heiko_ai::message::Message],
        rewrite: &heiko_agent::plugin::Rewrite,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        if rewrite.drops_conversation {
            let _ = ctx
                .record(&json!({ "kind": "context", "digest": Value::Null }))
                .await;
        }
        Ok(())
    }
}

fn context_digest(text: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("fnv1a64:{hash:016x}:{}", text.len())
}

fn last_context_digest(records: &[Value]) -> Option<String> {
    records.iter().rev().find_map(|record| {
        if record.get("kind").and_then(Value::as_str) != Some("context") {
            return None;
        }
        Some(
            record
                .get("digest")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    })?
}

/// The run context listing `tools`' signatures within the budget, or
/// `None` when none fits.
pub fn context(tools: &[ToolEntry]) -> Option<String> {
    let catalog = signature::catalog(tools, CATALOG_BUDGET_TOKENS);
    if catalog.listed.is_empty() {
        return None;
    }
    let mut body = format!(
        "-- Call example: return tools.exec_command({{ cmd = [=[ls -la]=] }}).output\n\n{}",
        catalog.text
    );
    if !catalog.omitted.is_empty() {
        let mut omitted = catalog.omitted;
        omitted.sort();
        body.push_str(&format!(
            "\n\n-- Also on tools (use describe_tool(name)): {}",
            omitted.join(", ")
        ));
    }
    Some(format!("{CONTEXT_HEADING}\n\n```luau\n{body}\n```"))
}

/// The `codemode` tool. Made by [`Codemode`]; it needs the plugin's
/// context, so it runs only as the plugin's tool.
pub struct CodemodeTool {
    decide: Option<Arc<dyn Decider>>,
    description: String,
    parameters: Value,
    workspace: Option<WorkspaceModules>,
    artifacts: Option<heiko_artifacts::Bytes>,
    store_inline_threshold: usize,
}

impl CodemodeTool {
    fn new(
        decide: Option<Arc<dyn Decider>>,
        workspace: Option<WorkspaceModules>,
    ) -> Self {
        Self::new_with(decide, workspace, None, store::INLINE_VALUE_BYTES)
    }

    fn new_with(
        decide: Option<Arc<dyn Decider>>,
        workspace: Option<WorkspaceModules>,
        artifacts: Option<heiko_artifacts::Bytes>,
        store_inline_threshold: usize,
    ) -> Self {
        Self {
            description: description::description(decide.is_some()),
            decide,
            workspace,
            artifacts,
            store_inline_threshold,
            parameters: json!({
                "type": "object",
                "properties": {
                    "code": {
                        "type": "string",
                        "description": description::CODE_DESCRIPTION,
                    }
                },
                "required": ["code"],
                "additionalProperties": false,
            }),
        }
    }
}

#[async_trait]
impl AgentTool for CodemodeTool {
    fn name(&self) -> &str {
        NAME
    }

    fn description(&self) -> &str {
        &self.description
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn exposure(&self) -> Exposure {
        Exposure::ModelOnly
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let code = args
            .get("code")
            .and_then(Value::as_str)
            .ok_or("The code is empty: pass Luau source in `code`.")?;
        let source = options::parse(code).map_err(|error| error.0)?;
        let Some(plugin) = ctx.plugin().cloned() else {
            return Err(NOT_A_PLUGIN.into());
        };
        let before = ctx.catalog();
        let wait = ready(&before, &source.code, &ctx);
        match source.options.timeout_ms {
            Some(ms) => {
                let _ =
                    tokio::time::timeout(Duration::from_millis(ms), wait).await;
            }
            None => wait.await,
        }
        let records = plugin.records().await.map_err(|error| {
            format!("codemode could not read its store: {error}")
        })?;
        let snapshot = store::fold(&records);
        let max_output_tokens = source.options.max_output_tokens();
        let bytes = match self.artifacts.clone() {
            Some(bytes) => bytes,
            None => crate::artifact_bridge::default_store()?,
        };
        let bridge = crate::artifact_bridge::ArtifactBridge::new(
            bytes,
            plugin.clone(),
            ctx.cancel.clone(),
            self.store_inline_threshold,
        );
        let host = Arc::new(LoopHost {
            catalog: ctx.catalog(),
            ctx: ctx.clone(),
            decide: self.decide.clone(),
            plugin: plugin.clone(),
            workspace: self.workspace.clone(),
            artifacts: bridge.clone(),
        });
        let mut outcome = run(
            host,
            Request {
                call_id: ctx.call_id().to_owned(),
                source,
                store: snapshot,
                cancel: ctx.cancel.clone(),
                inputs: Vec::new(),
            },
        )
        .await;
        let store_writes = outcome.store.take();
        let rendered = crate::artifact_bridge::render_outcome(
            &outcome,
            max_output_tokens,
            &bridge,
        )
        .await;
        let mut is_error = rendered.is_error;
        let mut content: Vec<InputBlock> =
            rendered.content.into_iter().map(block).collect();
        if let Some(writes) = store_writes.filter(|writes| !writes.is_empty())
            && let Err(error) =
                plugin.try_publish(&store::Record::Store(writes)).await
        {
            is_error = true;
            content.push(InputBlock::text(format!(
                "The script's store writes could not be kept: {error}"
            )));
        }
        let output = ToolOutput {
            content,
            details: Some(rendered.details),
            structured: None,
        };
        if is_error {
            Err(ToolError::output(output))
        } else {
            Ok(output)
        }
    }
}

/// Waits until the tool sources have the namespaces `code` needs: all
/// of them when it searches or lists tools, else those it names, else
/// none.
async fn ready(catalog: &Catalog, code: &str, ctx: &ToolCtx) {
    match wanted(code) {
        Wanted::Nothing => {}
        Wanted::All => catalog.ready(None, &ctx.cancel).await,
        Wanted::Namespaces(names) => {
            catalog.ready(Some(&names), &ctx.cancel).await
        }
    }
}

/// The namespaces a script needs ready before it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wanted {
    Nothing,
    /// `mcp__<server>` for each server whose tool it names.
    Namespaces(Vec<String>),
    /// It uses `search_tools`, `describe_namespace` or `ALL_TOOLS`.
    All,
}

/// The globals that see every tool.
const DISCOVERY: [&str; 3] =
    ["search_tools", "describe_namespace", "ALL_TOOLS"];

/// What `code` needs ready. A name `mcp__a__b__c` may be server `a`
/// with tool `b__c`, or server `a__b` with tool `c`: each reading's
/// server is waited for.
pub fn wanted(code: &str) -> Wanted {
    if DISCOVERY.iter().any(|global| code.contains(global)) {
        return Wanted::All;
    }
    let mut names = BTreeSet::new();
    for (at, _) in code.match_indices("mcp__") {
        let before = code[..at].chars().next_back();
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let rest = &code[at + "mcp__".len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let ident = &rest[..end];
        let splits: Vec<usize> = ident
            .match_indices("__")
            .map(|(split, _)| split)
            .filter(|split| *split > 0)
            .collect();
        if splits.is_empty() {
            if !ident.is_empty() {
                names.insert(format!("mcp__{ident}"));
            }
        } else {
            for split in splits {
                names.insert(format!("mcp__{}", &ident[..split]));
            }
        }
    }
    if names.is_empty() {
        Wanted::Nothing
    } else {
        Wanted::Namespaces(names.into_iter().collect())
    }
}

/// A nested call's readable value and independent failure diagnostic:
///
/// - structured output with a schema stays readable even on failure;
/// - otherwise a success returns its text blocks joined;
/// - otherwise `Err` raises the error's text in the script.
///
/// No JSON field, including MCP's `isError`, overrides the loop's status.
pub fn script_reply(
    has_output_schema: bool,
    result: Result<ToolOutput, ToolError>,
) -> Result<ToolReply, String> {
    script_reply_with_usage(has_output_schema, false, result)
}

#[derive(Deserialize)]
struct InferDetails {
    usage: Usage,
    usage_complete: bool,
}

/// Only the reserved infer tool may supply display usage. Neither the
/// readable JSON value nor another tool's details can set it.
pub(crate) fn script_reply_with_usage(
    has_output_schema: bool,
    infer: bool,
    result: Result<ToolOutput, ToolError>,
) -> Result<ToolReply, String> {
    let usage_of = |output: &ToolOutput| {
        if !infer {
            return None;
        }
        output.details.as_ref().and_then(|details| {
            serde_json::from_value::<InferDetails>(details.clone()).ok()
        })
    };
    match result {
        Ok(output) => {
            let details = usage_of(&output);
            let value = match &output.structured {
                Some(value) if has_output_schema => value.clone(),
                _ => Value::String(output.text_content()),
            };
            Ok(ToolReply {
                usage: details.as_ref().map(|details| details.usage.clone()),
                usage_complete: details.map(|details| details.usage_complete),
                // As heiko-ui keeps the nested call while it runs.
                returned: Some(heiko_codemode::result::Returned::new(
                    &heiko_ui_plugin::nested_text(&output),
                    output.details.as_ref(),
                    &value,
                )),
                value,
                error: None,
            })
        }
        Err(ToolError::Output(output)) => {
            let error = output.text_content();
            let details = usage_of(&output);
            match output.structured {
                Some(value) if has_output_schema => Ok(ToolReply {
                    value,
                    error: Some(error),
                    usage: details
                        .as_ref()
                        .map(|details| details.usage.clone()),
                    usage_complete: details
                        .map(|details| details.usage_complete),
                    returned: None,
                }),
                _ => Err(error),
            }
        }
        Err(error) => Err(error.to_string()),
    }
}

fn block(item: Item) -> InputBlock {
    match item {
        Item::Text(text) | Item::Json(text) => InputBlock::text(text),
        Item::Image(image) => InputBlock::Image(ImageContent {
            data: image.data,
            mime_type: image.mime_type.to_owned(),
        }),
    }
}

/// `tool` as scripts see it, in the namespace that lists it, else the
/// one its `mcp__<server>__` prefix names.
fn entry(
    tool: &dyn AgentTool,
    namespaces: &[heiko_agent::tool::Namespace],
) -> ToolEntry {
    let name = tool.name();
    let namespace = namespaces
        .iter()
        .find(|space| space.tools.iter().any(|t| t == name))
        .map(|space| space.name.clone())
        .or_else(|| {
            let server = name.strip_prefix("mcp__")?;
            let split = server.find("__").filter(|split| *split > 0)?;
            Some(format!("mcp__{}", &server[..split]))
        });
    ToolEntry {
        name: name.to_owned(),
        description: tool.description().to_owned(),
        input_schema: tool.parameters().clone(),
        output_schema: tool.output_schema().cloned(),
        namespace,
        sequential: tool.execution_mode() == ExecutionMode::Sequential,
    }
}

/// A script's way into its run.
struct LoopHost {
    ctx: ToolCtx,
    /// The callable tools when the script started.
    catalog: Catalog,
    decide: Option<Arc<dyn Decider>>,
    plugin: PluginCtx,
    workspace: Option<WorkspaceModules>,
    artifacts: crate::artifact_bridge::ArtifactBridge,
}

#[async_trait]
impl Host for LoopHost {
    fn has_workspace_modules(&self) -> bool {
        true
    }

    async fn workspace_module(
        &self,
        name: &str,
    ) -> Result<Option<String>, String> {
        let Some(workspace) = &self.workspace else {
            WorkspaceModules::validate_name(name)?;
            return Ok(None);
        };
        workspace.load(name).await
    }
    fn tools(&self) -> Vec<ToolEntry> {
        let namespaces = self.catalog.namespaces();
        self.catalog
            .tools()
            .iter()
            .map(|tool| entry(tool.as_ref(), namespaces))
            .collect()
    }

    fn namespaces(&self) -> Vec<Namespace> {
        self.catalog
            .namespaces()
            .iter()
            .map(|space| Namespace {
                name: space.name.clone(),
                description: Some(space.description.clone())
                    .filter(|text| !text.is_empty()),
                instructions: space.instructions.clone(),
            })
            .collect()
    }

    /// Goes through `ToolCtx::call`. It sends the call before its first
    /// await, so the loop numbers calls in the order the engine starts
    /// them and the two agree on ids.
    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
        let has_output_schema = self
            .catalog
            .get(&call.name)
            .is_some_and(|tool| tool.output_schema().is_some());
        let result = self.ctx.call(&call.name, call.args).await;
        script_reply_with_usage(has_output_schema, call.name == "infer", result)
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.decide.clone()
    }

    fn charge(&self, usage: &Usage) {
        self.plugin.charge(usage);
    }

    /// A partial result with no content: the details are for the card.
    fn update(&self, details: Value) {
        self.ctx.updates.send(ToolOutput {
            content: Vec::new(),
            details: Some(details),
            structured: None,
        });
    }

    fn has_artifact_store(&self) -> bool {
        true
    }

    fn store_inline_threshold(&self) -> usize {
        self.artifacts.store_inline_threshold()
    }

    async fn write_artifact(
        &self,
        bytes: Vec<u8>,
        source: &str,
    ) -> Result<crate::ArtifactHandle, String> {
        self.artifacts.write_artifact(bytes, source).await
    }

    async fn read_artifact_range(
        &self,
        handle: &str,
        offset: u64,
        limit: u32,
        encoding: &str,
    ) -> Result<Value, String> {
        self.artifacts
            .read_range(handle, offset, limit, encoding)
            .await
    }

    async fn search_artifacts(
        &self,
        query: &str,
        handles: Option<Vec<String>>,
        limit: usize,
    ) -> Result<Value, String> {
        self.artifacts.search_artifacts(query, handles, limit).await
    }

    async fn read_artifact_bytes(
        &self,
        artifact: &Value,
    ) -> Result<Vec<u8>, String> {
        self.artifacts.read_bytes(artifact).await
    }

    async fn resolve_artifact(
        &self,
        handle: &str,
    ) -> Result<crate::ArtifactHandle, String> {
        self.artifacts.resolve_handle(handle).await
    }
}
