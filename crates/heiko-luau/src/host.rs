//! What a script reaches outside its VM: the [`Host`].
//!
//! The plugin implements it over `ToolCtx::call` and the run's tools;
//! tests implement it with fakes. Every global that reaches out of the
//! VM goes through it.

use std::sync::Arc;

use async_trait::async_trait;
use heiko_ai::message::Usage;
use heiko_artifacts::Artifact;
use heiko_decide::Decider;
use serde_json::Value;

use crate::{module::Definition, result::Returned};

/// A callable tool, as scripts see it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolEntry {
    /// Its key in `tools`: already a Luau identifier.
    pub name: String,
    pub description: String,
    /// The JSON Schema of its arguments.
    pub input_schema: Value,
    /// The JSON Schema of its structured output, if it has one.
    pub output_schema: Option<Value>,
    /// The namespace it belongs to, such as `mcp__linear`.
    pub namespace: Option<String>,
    /// Its calls run one at a time, as the loop runs a `Sequential`
    /// tool.
    pub sequential: bool,
}

/// A group of tools, such as an MCP server's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Namespace {
    pub name: String,
    pub description: Option<String>,
    /// How to use its tools (an MCP server's `instructions`).
    pub instructions: Option<String>,
}

/// One nested tool call.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// `<parent>/<n>`, numbered from 1 in the order calls start.
    pub id: String,
    pub name: String,
    pub args: Value,
}

/// A readable nested-call value and its independent execution status.
/// A structured error is returned to the script without raising, but
/// `error: Some(..)` keeps its call row failed, including an empty message.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolReply {
    pub value: Value,
    pub error: Option<String>,
    /// Authoritative usage from the reserved inference tool. The engine
    /// includes it in display totals; the agent loop charged it already.
    pub usage: Option<Usage>,
    /// Whether every admitted inference attempt has final SDK usage.
    pub usage_complete: Option<bool>,
    /// What the call returned, for its row on the card: its tool's
    /// plugin draws the row from it, as a top-level call's.
    pub returned: Option<Returned>,
}

/// A successful write also reports the observed line count. Reopening a
/// grant requires only its metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Published {
    pub artifact: Artifact,
    pub lines: usize,
}

impl Published {
    pub fn to_json(&self) -> Value {
        let mut reply = serde_json::json!(self.artifact.reference());
        reply["lines"] = serde_json::json!(self.lines);
        reply
    }
}

impl ToolReply {
    pub fn success(value: Value) -> Self {
        Self {
            value,
            error: None,
            usage: None,
            usage_complete: None,
            returned: None,
        }
    }
}

/// The run a script belongs to.
#[async_trait]
pub trait Host: Send + Sync + 'static {
    /// Maximum bytes retained from script output. Tests use a smaller bound.
    fn output_byte_limit(&self) -> usize {
        crate::MAX_OUTPUT_BYTES
    }

    /// The tools scripts may call. Read once per script.
    fn tools(&self) -> Vec<ToolEntry>;

    /// The namespaces those tools belong to.
    fn namespaces(&self) -> Vec<Namespace> {
        Vec::new()
    }

    /// Finds a registered module by selected version or exact digest.
    /// The default host has no module library.
    async fn module(
        &self,
        _name: &str,
        _version: Option<&str>,
    ) -> Result<Option<Definition>, String> {
        Ok(None)
    }

    /// Whether `require(name)` resolves plain workspace `.luau` files via
    /// [`Host::workspace_module`] instead of pinned [`Definition`]s.
    fn has_workspace_modules(&self) -> bool {
        false
    }

    /// Resolves and reads a plain workspace `.luau` module by name (e.g.
    /// `"foo"` or `"sub/bar"` from `<workspace>/.heiko/lib/<name>.luau`).
    async fn workspace_module(
        &self,
        _name: &str,
    ) -> Result<Option<String>, String> {
        Ok(None)
    }

    /// Runs a tool. `Ok` carries the readable value: structured output
    /// when the tool has one, else successful text as a JSON string.
    /// A failed call with structured output returns `Ok` with `error`
    /// set; its value remains readable while its call row stays failed.
    /// `Err` is a failure without a readable value and raises a Lua error.
    ///
    /// The future is dropped when the script ends, times out or is
    /// cancelled before the call finishes.
    async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String>;

    /// The decider the `decide` global asks, if the run has one.
    fn decide(&self) -> Option<Arc<dyn Decider>> {
        None
    }

    /// Charges one decider request's usage to the run.
    fn charge(&self, _usage: &Usage) {}

    /// Reports what the script is doing while it runs, as the details
    /// of a partial result ([`crate::live`]): the plugin sends them as
    /// the codemode call's `ToolUpdate`s.
    fn update(&self, _details: Value) {}

    /// Whether this host has an artifact store backing `artifacts.*`,
    /// `final_artifact`, and transparent `store`/`load` spilling.
    fn has_artifact_store(&self) -> bool {
        false
    }

    /// Inline JSON byte threshold for `store(key, value)` before spilling into
    /// `heiko-artifacts`. Defaults to `heiko_codemode::store::INLINE_VALUE_BYTES`.
    fn store_inline_threshold(&self) -> usize {
        crate::store::INLINE_VALUE_BYTES
    }

    /// Publishes `bytes` to `heiko-artifacts` and grants it to the current run.
    async fn write_artifact(
        &self,
        _bytes: Vec<u8>,
        _source: &str,
    ) -> Result<Published, String> {
        Err("artifact storage is not configured for this run".into())
    }

    /// Reads a bounded byte range from an authorized artifact (`art:<id>` or `<id>`).
    async fn read_artifact_range(
        &self,
        _handle: &str,
        _offset: u64,
        _limit: u32,
        _encoding: &str,
    ) -> Result<Value, String> {
        Err("artifact storage is not configured for this run".into())
    }

    /// BM25 full-text search across authorized UTF-8 artifacts (`handles` or
    /// all artifacts granted to this run when `None`).
    async fn search_artifacts(
        &self,
        _query: &str,
        _handles: Option<Vec<String>>,
        _limit: usize,
    ) -> Result<Value, String> {
        Err("artifact search is not configured for this run".into())
    }

    /// Reads the full bytes of an authorized artifact from stored immutable
    /// metadata (used by artifact-backed `store`/`load`).
    async fn read_artifact_bytes(
        &self,
        _artifact: &Artifact,
    ) -> Result<Vec<u8>, String> {
        Err("artifact storage is not configured for this run".into())
    }

    /// Resolves and verifies that `handle` (`art:<id>` or `<id>`) is granted
    /// to this run (used by `final_artifact`).
    async fn resolve_artifact(
        &self,
        _handle: &str,
    ) -> Result<Artifact, String> {
        Err("artifact storage is not configured for this run".into())
    }
}
