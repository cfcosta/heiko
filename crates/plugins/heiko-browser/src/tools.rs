//! `AgentTool` and `ToolSource` implementations exposing `tools.browser_*` in Luau codemode.

use std::{future::Future, pin::Pin, sync::Arc};

use async_trait::async_trait;
use heiko_agent::tool::{
    AgentTool,
    ExecutionMode,
    Exposure,
    Namespace,
    ToolCtx,
    ToolError,
    ToolOutput,
    ToolSource,
};
use heiko_ai::message::{ImageContent, InputBlock};
use heiko_decide::Decider;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::{
    backend::CdpClient,
    decide_ops,
    ops::{self, RefStore},
};

/// Async factory producing a connected [`CdpClient`] on demand.
pub type BrowserFactory = Box<
    dyn Fn() -> Pin<
            Box<dyn Future<Output = anyhow::Result<Arc<dyn CdpClient>>> + Send>,
        > + Send
        + Sync,
>;

/// Lazily initialized browser connection shared across all `browser_*` tools.
///
/// The underlying browser is launched or connected on the first [`Self::get`]
/// call, cached for subsequent calls, and torn down on [`Self::close`]. A later
/// [`Self::get`] call after [`Self::close`] launches a fresh connection via the
/// factory.
pub struct LazyBrowser {
    factory: BrowserFactory,
    client: Mutex<Option<Arc<dyn CdpClient>>>,
    refs: Arc<RefStore>,
}

impl LazyBrowser {
    /// Creates a [`LazyBrowser`] from a boxed [`BrowserFactory`].
    pub fn from_factory(factory: BrowserFactory) -> Self {
        Self {
            factory,
            client: Mutex::new(None),
            refs: Arc::new(RefStore::default()),
        }
    }

    /// Returns the shared per-target AX ref store populated by `browser_snap`.
    pub fn refs(&self) -> &Arc<RefStore> {
        &self.refs
    }

    /// Creates a [`LazyBrowser`] from an async closure returning a [`CdpClient`].
    pub fn new<F, Fut>(factory: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<Arc<dyn CdpClient>>>
            + Send
            + 'static,
    {
        Self::from_factory(Box::new(move || Box::pin(factory())))
    }

    /// Returns the active [`CdpClient`], invoking the factory on first use (or
    /// after [`Self::close`]).
    pub async fn get(&self) -> anyhow::Result<Arc<dyn CdpClient>> {
        let mut guard = self.client.lock().await;
        if let Some(client) = guard.as_ref() {
            return Ok(Arc::clone(client));
        }
        let client = (self.factory)().await?;
        *guard = Some(Arc::clone(&client));
        Ok(client)
    }

    /// Closes the active [`CdpClient`] if connected, allowing a future
    /// [`Self::get`] call to open a new browser session.
    pub async fn close(&self) -> anyhow::Result<()> {
        self.refs.clear();
        let existing = self.client.lock().await.take();
        if let Some(client) = existing {
            client.close().await?;
        }
        Ok(())
    }

    /// Whether a client is currently cached.
    pub async fn is_connected(&self) -> bool {
        self.client.lock().await.is_some()
    }
}

/// [`ToolSource`] exposing the `browser_*` tools under the `"browser"`
/// namespace for Luau codemode scripts (13 core tools, plus 3 decision-model
/// tools `browser_find`, `browser_act`, `browser_verify` when a [`Decider`] is
/// configured).
pub struct BrowserToolSource {
    browser: Arc<LazyBrowser>,
    has_decider: bool,
    tools: Vec<Arc<dyn AgentTool>>,
}

impl BrowserToolSource {
    /// Builds a [`BrowserToolSource`] backed by `browser` without a decider.
    pub fn new(browser: Arc<LazyBrowser>) -> Self {
        Self::with_decider(browser, None)
    }

    /// Builds a [`BrowserToolSource`] backed by `browser` and an optional
    /// [`Decider`] for semantic element location, action, and verification.
    pub fn with_decider(
        browser: Arc<LazyBrowser>,
        decider: Option<Arc<dyn Decider>>,
    ) -> Self {
        let has_decider = decider.is_some();
        let tools = build_tools_with_decider(Arc::clone(&browser), decider);
        Self {
            browser,
            has_decider,
            tools,
        }
    }

    /// Returns the shared [`LazyBrowser`] instance.
    pub fn browser(&self) -> &Arc<LazyBrowser> {
        &self.browser
    }

    /// Whether decision-model tools are active on this source.
    pub fn has_decider(&self) -> bool {
        self.has_decider
    }
}

#[async_trait]
impl ToolSource for BrowserToolSource {
    fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
        self.tools.clone()
    }

    fn namespaces(&self) -> Vec<Namespace> {
        let instructions = if self.has_decider {
            crate::plugin::BROWSER_DECIDE_INSTRUCTIONS
        } else {
            crate::plugin::BROWSER_INSTRUCTIONS
        };
        vec![Namespace {
            name: "browser".to_owned(),
            description: "Headless Chromium browser automation over Chrome DevTools Protocol (CDP).".to_owned(),
            instructions: Some(instructions.to_owned()),
            tools: self.tools.iter().map(|t| t.name().to_owned()).collect(),
        }]
    }
}

/// Builds the 13 core `browser_*` tools sharing `browser`.
pub fn build_tools(browser: Arc<LazyBrowser>) -> Vec<Arc<dyn AgentTool>> {
    build_tools_with_decider(browser, None)
}

/// Builds the 13 core `browser_*` tools plus `browser_find`, `browser_act`,
/// and `browser_verify` when `decider` is `Some`.
pub fn build_tools_with_decider(
    browser: Arc<LazyBrowser>,
    decider: Option<Arc<dyn Decider>>,
) -> Vec<Arc<dyn AgentTool>> {
    let mut tools: Vec<Arc<dyn AgentTool>> = vec![
        Arc::new(BrowserListTool::new(Arc::clone(&browser))),
        Arc::new(BrowserOpenTool::new(Arc::clone(&browser))),
        Arc::new(BrowserCloseTool::new(Arc::clone(&browser))),
        Arc::new(BrowserNavTool::new(Arc::clone(&browser))),
        Arc::new(BrowserSnapTool::new(Arc::clone(&browser))),
        Arc::new(BrowserShotTool::new(Arc::clone(&browser))),
        Arc::new(BrowserClickTool::new(Arc::clone(&browser))),
        Arc::new(BrowserClickXyTool::new(Arc::clone(&browser))),
        Arc::new(BrowserTypeTool::new(Arc::clone(&browser))),
        Arc::new(BrowserEvalTool::new(Arc::clone(&browser))),
        Arc::new(BrowserHtmlTool::new(Arc::clone(&browser))),
        Arc::new(BrowserNetTool::new(Arc::clone(&browser))),
        Arc::new(BrowserRawTool::new(Arc::clone(&browser))),
    ];
    if let Some(decider) = decider {
        tools.push(Arc::new(BrowserFindTool::new(
            Arc::clone(&browser),
            Arc::clone(&decider),
        )));
        tools.push(Arc::new(BrowserActTool::new(
            Arc::clone(&browser),
            Arc::clone(&decider),
        )));
        tools.push(Arc::new(BrowserVerifyTool::new(browser, decider)));
    }
    tools
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    opt_str(args, key).filter(|s| !s.is_empty()).ok_or_else(|| {
        ToolError::from(format!("missing required string `{key}`"))
    })
}

fn req_f64(args: &Value, key: &str) -> Result<f64, ToolError> {
    args.get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| {
            ToolError::from(format!("missing required number `{key}`"))
        })
}

fn tool_err(err: anyhow::Error) -> ToolError {
    ToolError::from(format!("{err:#}"))
}

// ---------------------------------------------------------------------------
// 1. browser_list
// ---------------------------------------------------------------------------

struct BrowserListTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserListTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "targets": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": { "type": "string" },
                                "target_type": { "type": "string" },
                                "title": { "type": "string" },
                                "url": { "type": "string" }
                            },
                            "required": ["id", "target_type", "title", "url"]
                        }
                    }
                },
                "required": ["targets"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserListTool {
    fn name(&self) -> &str {
        "browser_list"
    }

    fn description(&self) -> &str {
        "List open browser tabs/targets (id, target_type, title, url)."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let client = self.browser.get().await.map_err(tool_err)?;
        let targets = ops::list(&*client).await.map_err(tool_err)?;
        let text = if targets.is_empty() {
            "No open browser targets.".to_owned()
        } else {
            targets
                .iter()
                .map(|t| {
                    format!(
                        "{} [{}] {} — {}",
                        t.id, t.target_type, t.title, t.url
                    )
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        Ok(ToolOutput {
            content: vec![InputBlock::text(text)],
            details: None,
            structured: Some(json!({ "targets": targets })),
        })
    }
}

// ---------------------------------------------------------------------------
// 2. browser_open
// ---------------------------------------------------------------------------

struct BrowserOpenTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserOpenTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "URL to open (defaults to about:blank)."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "url": { "type": "string" }
                },
                "required": ["target_id", "url"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserOpenTool {
    fn name(&self) -> &str {
        "browser_open"
    }

    fn description(&self) -> &str {
        "Open a new browser tab at url (defaults to about:blank) and return its target_id."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let url = opt_str(&args, "url");
        let resolved_url = url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("about:blank");
        let client = self.browser.get().await.map_err(tool_err)?;
        let target_id = ops::open(&*client, url).await.map_err(tool_err)?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!(
                "Opened target {target_id} ({resolved_url})"
            ))],
            details: None,
            structured: Some(json!({
                "target_id": target_id,
                "url": resolved_url,
            })),
        })
    }
}

// ---------------------------------------------------------------------------
// 3. browser_close
// ---------------------------------------------------------------------------

struct BrowserCloseTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserCloseTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Target ID prefix to close (defaults to first page target)."
                    },
                    "browser": {
                        "type": "boolean",
                        "description": "When true, close the entire browser connection/process instead of a single tab."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "closed_target": { "type": ["string", "null"] },
                    "browser_closed": { "type": "boolean" }
                },
                "required": ["browser_closed"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserCloseTool {
    fn name(&self) -> &str {
        "browser_close"
    }

    fn description(&self) -> &str {
        "Close a browser tab by target prefix (default: first page), or shut down the browser when browser=true."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let close_browser = args
            .get("browser")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if close_browser {
            self.browser.close().await.map_err(tool_err)?;
            return Ok(ToolOutput {
                content: vec![InputBlock::text("Closed browser session.")],
                details: None,
                structured: Some(json!({
                    "closed_target": Value::Null,
                    "browser_closed": true,
                })),
            });
        }
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let closed_id =
            ops::close_tab(&*client, target).await.map_err(tool_err)?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!(
                "Closed target {closed_id}"
            ))],
            details: None,
            structured: Some(json!({
                "closed_target": closed_id,
                "browser_closed": false,
            })),
        })
    }
}

// ---------------------------------------------------------------------------
// 4. browser_nav
// ---------------------------------------------------------------------------

struct BrowserNavTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserNavTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": {
                        "type": "string",
                        "description": "URL to navigate to."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["url"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "target_id": { "type": "string" },
                    "url": { "type": "string" },
                    "frame_id": { "type": ["string", "null"] }
                },
                "required": ["target_id", "url"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserNavTool {
    fn name(&self) -> &str {
        "browser_nav"
    }

    fn description(&self) -> &str {
        "Navigate a browser tab to url."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let url = req_str(&args, "url")?;
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let res = ops::nav(&*client, target, url).await.map_err(tool_err)?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!(
                "Navigated {} to {}",
                res.target_id, res.url
            ))],
            details: None,
            structured: Some(json!({
                "target_id": res.target_id,
                "url": res.url,
                "frame_id": res.frame_id,
            })),
        })
    }
}

// ---------------------------------------------------------------------------
// 5. browser_snap
// ---------------------------------------------------------------------------

struct BrowserSnapTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
}

impl BrowserSnapTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "additionalProperties": false
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserSnapTool {
    fn name(&self) -> &str {
        "browser_snap"
    }

    fn description(&self) -> &str {
        "Capture a compact, indented accessibility tree snapshot with `[ref=eN]` element IDs for `browser_click`, `browser_type`, and `browser_html`."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let (_info, snapshot) =
            ops::snap_indexed(&*client, target, Some(self.browser.refs()))
                .await
                .map_err(tool_err)?;
        Ok(ToolOutput::text(snapshot.tree))
    }
}

// ---------------------------------------------------------------------------
// 6. browser_shot
// ---------------------------------------------------------------------------

struct BrowserShotTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserShotTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    },
                    "full_page": {
                        "type": "boolean",
                        "description": "Capture beyond the viewport when true."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "png_base64": { "type": "string" },
                    "mime_type": { "type": "string" },
                    "width": { "type": "integer" },
                    "height": { "type": "integer" },
                    "dpr": { "type": "number" }
                },
                "required": ["png_base64", "mime_type", "width", "height", "dpr"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserShotTool {
    fn name(&self) -> &str {
        "browser_shot"
    }

    fn description(&self) -> &str {
        "Capture a PNG screenshot of the page and return image data plus viewport width, height, and DPR."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let target = opt_str(&args, "target");
        let full_page = args
            .get("full_page")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let client = self.browser.get().await.map_err(tool_err)?;
        let shot = ops::shot(&*client, target, full_page)
            .await
            .map_err(tool_err)?;
        let summary = format!(
            "Screenshot captured: {}x{} (dpr={})",
            shot.width, shot.height, shot.dpr
        );
        Ok(ToolOutput {
            content: vec![
                InputBlock::Image(ImageContent {
                    data: shot.png_base64.clone(),
                    mime_type: "image/png".to_owned(),
                }),
                InputBlock::text(summary),
            ],
            details: None,
            structured: Some(json!({
                "png_base64": shot.png_base64,
                "mime_type": "image/png",
                "width": shot.width,
                "height": shot.height,
                "dpr": shot.dpr,
            })),
        })
    }
}

// ---------------------------------------------------------------------------
// 7. browser_click
// ---------------------------------------------------------------------------

struct BrowserClickTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserClickTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "ref": {
                        "type": "string",
                        "description": "AX ref ID from `browser_snap` (e.g. `e5`). Preferred over CSS `selector`."
                    },
                    "selector": {
                        "type": "string",
                        "description": "CSS selector for the element to scroll into view and click (used when `ref` is omitted)."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "ref": { "type": ["string", "null"] },
                    "selector": { "type": ["string", "null"] },
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                },
                "required": ["x", "y"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserClickTool {
    fn name(&self) -> &str {
        "browser_click"
    }

    fn description(&self) -> &str {
        "Scroll the element identified by `ref` (from `browser_snap`) or CSS `selector` into view and click its center."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let ref_id = opt_str(&args, "ref").filter(|s| !s.trim().is_empty());
        let selector =
            opt_str(&args, "selector").filter(|s| !s.trim().is_empty());
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let (label, (x, y)) = if let Some(rid) = ref_id {
            let coords =
                ops::click_ref(&*client, target, rid, self.browser.refs())
                    .await
                    .map_err(tool_err)?;
            (rid.to_owned(), coords)
        } else if let Some(sel) = selector {
            let coords =
                ops::click(&*client, target, sel).await.map_err(tool_err)?;
            (sel.to_owned(), coords)
        } else {
            return Err(ToolError::from(
                "browser_click requires either `ref` or `selector`",
            ));
        };
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!(
                "Clicked `{label}` at ({x:.1}, {y:.1})"
            ))],
            details: None,
            structured: Some(json!({
                "ref": ref_id,
                "selector": selector,
                "x": x,
                "y": y,
            })),
        })
    }
}

// ---------------------------------------------------------------------------
// 8. browser_clickxy
// ---------------------------------------------------------------------------

struct BrowserClickXyTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserClickXyTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "x": { "type": "number", "description": "Viewport X coordinate." },
                    "y": { "type": "number", "description": "Viewport Y coordinate." },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["x", "y"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "x": { "type": "number" },
                    "y": { "type": "number" }
                },
                "required": ["x", "y"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserClickXyTool {
    fn name(&self) -> &str {
        "browser_clickxy"
    }

    fn description(&self) -> &str {
        "Click at explicit viewport coordinates (x, y)."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let x = req_f64(&args, "x")?;
        let y = req_f64(&args, "y")?;
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        ops::clickxy(&*client, target, x, y)
            .await
            .map_err(tool_err)?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!(
                "Clicked at ({x:.1}, {y:.1})"
            ))],
            details: None,
            structured: Some(json!({ "x": x, "y": y })),
        })
    }
}

// ---------------------------------------------------------------------------
// 9. browser_type
// ---------------------------------------------------------------------------

struct BrowserTypeTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserTypeTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "text": {
                        "type": "string",
                        "description": "Text to insert into the focused element."
                    },
                    "ref": {
                        "type": "string",
                        "description": "Optional AX ref ID from `browser_snap` to click/focus before typing."
                    },
                    "selector": {
                        "type": "string",
                        "description": "Optional CSS selector to click/focus before typing."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["text"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "typed": { "type": "integer" }
                },
                "required": ["typed"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserTypeTool {
    fn name(&self) -> &str {
        "browser_type"
    }

    fn description(&self) -> &str {
        "Insert text via CDP Input.insertText, optionally clicking/focusing `ref` or `selector` first."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::from("missing required string `text`"))?;
        let ref_id = opt_str(&args, "ref").filter(|s| !s.trim().is_empty());
        let selector =
            opt_str(&args, "selector").filter(|s| !s.trim().is_empty());
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        if let Some(rid) = ref_id {
            ops::click_ref(&*client, target, rid, self.browser.refs())
                .await
                .map_err(tool_err)?;
        } else if let Some(sel) = selector {
            ops::click(&*client, target, sel).await.map_err(tool_err)?;
        }
        ops::type_text(&*client, target, text)
            .await
            .map_err(tool_err)?;
        let count = text.chars().count();
        Ok(ToolOutput {
            content: vec![InputBlock::text(format!("Typed {count} chars"))],
            details: None,
            structured: Some(json!({ "typed": count })),
        })
    }
}

// ---------------------------------------------------------------------------
// 10. browser_eval
// ---------------------------------------------------------------------------

struct BrowserEvalTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserEvalTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "expression": {
                        "type": "string",
                        "description": "JavaScript expression to evaluate (awaited if it returns a Promise)."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["expression"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "value": {}
                },
                "required": ["value"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserEvalTool {
    fn name(&self) -> &str {
        "browser_eval"
    }

    fn description(&self) -> &str {
        "Evaluate a JavaScript expression in the page (returnByValue + awaitPromise)."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let expression = req_str(&args, "expression")?;
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let value = ops::eval(&*client, target, expression)
            .await
            .map_err(tool_err)?;
        let text = match &value {
            Value::String(s) => s.clone(),
            other => other.to_string(),
        };
        Ok(ToolOutput {
            content: vec![InputBlock::text(text)],
            details: None,
            structured: Some(json!({ "value": value })),
        })
    }
}

// ---------------------------------------------------------------------------
// 11. browser_html
// ---------------------------------------------------------------------------

struct BrowserHtmlTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
}

impl BrowserHtmlTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "ref": {
                        "type": "string",
                        "description": "Optional AX ref ID from `browser_snap`."
                    },
                    "selector": {
                        "type": "string",
                        "description": "Optional CSS selector; returns full document outerHTML when both `ref` and `selector` are omitted."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "additionalProperties": false
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserHtmlTool {
    fn name(&self) -> &str {
        "browser_html"
    }

    fn description(&self) -> &str {
        "Return outerHTML for an optional `ref`, CSS `selector`, or the whole document."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let ref_id = opt_str(&args, "ref").filter(|s| !s.trim().is_empty());
        let selector = opt_str(&args, "selector");
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let markup = if let Some(rid) = ref_id {
            ops::html_ref(&*client, target, rid, self.browser.refs())
                .await
                .map_err(tool_err)?
        } else {
            ops::html(&*client, target, selector)
                .await
                .map_err(tool_err)?
        };
        Ok(ToolOutput::text(markup))
    }
}

// ---------------------------------------------------------------------------
// 12. browser_net
// ---------------------------------------------------------------------------

struct BrowserNetTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserNetTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "entries": { "type": "array" }
                },
                "required": ["entries"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserNetTool {
    fn name(&self) -> &str {
        "browser_net"
    }

    fn description(&self) -> &str {
        "List resource timing network entries from performance.getEntriesByType('resource')."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let entries = ops::net(&*client, target).await.map_err(tool_err)?;
        let text = ops::format_net_entries(&entries);
        Ok(ToolOutput {
            content: vec![InputBlock::text(text)],
            details: None,
            structured: Some(json!({ "entries": entries })),
        })
    }
}

// ---------------------------------------------------------------------------
// 13. browser_raw
// ---------------------------------------------------------------------------

struct BrowserRawTool {
    browser: Arc<LazyBrowser>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserRawTool {
    fn new(browser: Arc<LazyBrowser>) -> Self {
        Self {
            browser,
            parameters: json!({
                "type": "object",
                "properties": {
                    "method": {
                        "type": "string",
                        "description": "CDP method name (e.g. 'Page.reload' or 'Browser.getVersion')."
                    },
                    "params": {
                        "type": "object",
                        "description": "Optional JSON object of CDP parameters (defaults to {})."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix. Omit for browser-level commands; pass '' for the default page target."
                    }
                },
                "required": ["method"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "result": {}
                },
                "required": ["result"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserRawTool {
    fn name(&self) -> &str {
        "browser_raw"
    }

    fn description(&self) -> &str {
        "Send an arbitrary CDP method with JSON params (browser-level when target is omitted, or page-scoped when target is provided)."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let method = req_str(&args, "method")?;
        let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let result = ops::raw(&*client, target, method, params)
            .await
            .map_err(tool_err)?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(result.to_string())],
            details: None,
            structured: Some(json!({ "result": result })),
        })
    }
}

// ---------------------------------------------------------------------------
// 14. browser_find (active when `heiko.decide` is configured)
// ---------------------------------------------------------------------------

struct BrowserFindTool {
    browser: Arc<LazyBrowser>,
    decider: Arc<dyn Decider>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserFindTool {
    fn new(browser: Arc<LazyBrowser>, decider: Arc<dyn Decider>) -> Self {
        Self {
            browser,
            decider,
            parameters: json!({
                "type": "object",
                "properties": {
                    "intent": {
                        "type": "string",
                        "description": "Natural-language description of the element to locate (e.g. 'submit login button')."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["intent"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "ref": { "type": "string" },
                    "description": { "type": "string" },
                    "probability": { "type": "number" },
                    "exists_probability": { "type": "number" },
                    "candidates": { "type": "array" },
                    "reason": { "type": "string" }
                },
                "required": ["status"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserFindTool {
    fn name(&self) -> &str {
        "browser_find"
    }

    fn description(&self) -> &str {
        "Use the configured decision model to locate the page element ref matching `intent` with calibrated confidence."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let intent = req_str(&args, "intent")?;
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let outcome = decide_ops::find_element(
            &*client,
            &*self.decider,
            self.browser.refs(),
            target,
            intent,
        )
        .await
        .map_err(tool_err)?;
        let value = serde_json::to_value(&outcome)
            .map_err(|err| ToolError::from(err.to_string()))?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(value.to_string())],
            details: None,
            structured: Some(value),
        })
    }
}

// ---------------------------------------------------------------------------
// 15. browser_act (active when `heiko.decide` is configured)
// ---------------------------------------------------------------------------

struct BrowserActTool {
    browser: Arc<LazyBrowser>,
    decider: Arc<dyn Decider>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserActTool {
    fn new(browser: Arc<LazyBrowser>, decider: Arc<dyn Decider>) -> Self {
        Self {
            browser,
            decider,
            parameters: json!({
                "type": "object",
                "properties": {
                    "intent": {
                        "type": "string",
                        "description": "Natural-language description of the element to click or type into."
                    },
                    "text": {
                        "type": "string",
                        "description": "Optional text to type after clicking the matched element."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["intent"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "ref": { "type": "string" },
                    "description": { "type": "string" },
                    "probability": { "type": "number" },
                    "x": { "type": "number" },
                    "y": { "type": "number" },
                    "typed": { "type": "integer" },
                    "exists_probability": { "type": "number" },
                    "candidates": { "type": "array" },
                    "reason": { "type": "string" }
                },
                "required": ["status"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserActTool {
    fn name(&self) -> &str {
        "browser_act"
    }

    fn description(&self) -> &str {
        "Locate an element by `intent` via the decision model and click (and optionally type `text`) only when confidence passes the threshold."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let intent = req_str(&args, "intent")?;
        let text = opt_str(&args, "text");
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let outcome = decide_ops::act_on_intent(
            &*client,
            &*self.decider,
            self.browser.refs(),
            target,
            intent,
            text,
        )
        .await
        .map_err(tool_err)?;
        let value = serde_json::to_value(&outcome)
            .map_err(|err| ToolError::from(err.to_string()))?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(value.to_string())],
            details: None,
            structured: Some(value),
        })
    }
}

// ---------------------------------------------------------------------------
// 16. browser_verify (active when `heiko.decide` is configured)
// ---------------------------------------------------------------------------

struct BrowserVerifyTool {
    browser: Arc<LazyBrowser>,
    decider: Arc<dyn Decider>,
    parameters: Value,
    output_schema: Value,
}

impl BrowserVerifyTool {
    fn new(browser: Arc<LazyBrowser>, decider: Arc<dyn Decider>) -> Self {
        Self {
            browser,
            decider,
            parameters: json!({
                "type": "object",
                "properties": {
                    "goal": {
                        "type": "string",
                        "description": "Expected outcome to verify against the current page state."
                    },
                    "target": {
                        "type": "string",
                        "description": "Optional target ID prefix (defaults to first page target)."
                    }
                },
                "required": ["goal"],
                "additionalProperties": false
            }),
            output_schema: json!({
                "type": "object",
                "properties": {
                    "status": { "type": "string" },
                    "probabilities": { "type": "object" },
                    "url": { "type": "string" },
                    "title": { "type": "string" }
                },
                "required": ["status", "probabilities", "url", "title"]
            }),
        }
    }
}

#[async_trait]
impl AgentTool for BrowserVerifyTool {
    fn name(&self) -> &str {
        "browser_verify"
    }

    fn description(&self) -> &str {
        "Verify whether `goal` succeeded on the current page using the decision model (checks blocked/error/achieved in one batched call)."
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    fn output_schema(&self) -> Option<&Value> {
        Some(&self.output_schema)
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    fn exposure(&self) -> Exposure {
        Exposure::Nested
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let goal = req_str(&args, "goal")?;
        let target = opt_str(&args, "target");
        let client = self.browser.get().await.map_err(tool_err)?;
        let outcome = decide_ops::verify_goal(
            &*client,
            &*self.decider,
            self.browser.refs(),
            target,
            goal,
        )
        .await
        .map_err(tool_err)?;
        let value = serde_json::to_value(&outcome)
            .map_err(|err| ToolError::from(err.to_string()))?;
        Ok(ToolOutput {
            content: vec![InputBlock::text(value.to_string())],
            details: None,
            structured: Some(value),
        })
    }
}

#[cfg(test)]
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::sync::{
        Mutex as StdMutex,
        atomic::{AtomicUsize, Ordering},
    };

    use heiko_luau::{
        CancellationToken,
        Host,
        Namespace as LuauNamespace,
        Options,
        Request,
        Source,
        ToolCall,
        ToolEntry,
        ToolReply,
        store::Snapshot,
    };

    use super::*;
    use crate::backend::TargetInfo;

    #[derive(Debug, Clone)]
    struct RecordedCall {
        session_id: Option<String>,
        method: String,
        params: Value,
    }

    struct FakeCdpClient {
        targets: StdMutex<Vec<TargetInfo>>,
        calls: StdMutex<Vec<RecordedCall>>,
        closed: AtomicUsize,
        next_target_seq: AtomicUsize,
    }

    impl FakeCdpClient {
        fn new(targets: Vec<TargetInfo>) -> Self {
            Self {
                targets: StdMutex::new(targets),
                calls: StdMutex::new(Vec::new()),
                closed: AtomicUsize::new(0),
                next_target_seq: AtomicUsize::new(1),
            }
        }

        fn recorded_calls(&self) -> Vec<RecordedCall> {
            self.calls.lock().unwrap().clone()
        }

        fn close_count(&self) -> usize {
            self.closed.load(Ordering::SeqCst)
        }
    }

    #[async_trait]
    impl CdpClient for FakeCdpClient {
        async fn send(
            &self,
            session_id: Option<&str>,
            method: &str,
            params: Value,
        ) -> anyhow::Result<Value> {
            self.calls.lock().unwrap().push(RecordedCall {
                session_id: session_id.map(ToOwned::to_owned),
                method: method.to_owned(),
                params: params.clone(),
            });

            match method {
                "Target.createTarget" => {
                    let seq =
                        self.next_target_seq.fetch_add(1, Ordering::SeqCst);
                    let id = format!("NEW{seq:05}ABCDEF");
                    let url = params
                        .get("url")
                        .and_then(Value::as_str)
                        .unwrap_or("about:blank")
                        .to_owned();
                    self.targets.lock().unwrap().push(TargetInfo {
                        id: id.clone(),
                        target_type: "page".to_owned(),
                        title: format!("Tab {seq}"),
                        url,
                    });
                    Ok(json!({ "targetId": id }))
                }
                "Target.closeTarget" => {
                    let id = params
                        .get("targetId")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let mut targets = self.targets.lock().unwrap();
                    let before = targets.len();
                    targets.retain(|t| t.id != id);
                    Ok(json!({ "success": targets.len() < before }))
                }
                "Page.navigate" => {
                    let url =
                        params.get("url").and_then(Value::as_str).unwrap_or("");
                    if url.contains("fail.invalid") {
                        return Ok(
                            json!({ "errorText": "net::ERR_NAME_NOT_RESOLVED" }),
                        );
                    }
                    Ok(json!({ "frameId": "FRAME-1" }))
                }
                "Accessibility.enable" => Ok(json!({})),
                "Accessibility.getFullAXTree" => Ok(json!({
                    "nodes": [
                        {
                            "nodeId": "1",
                            "ignored": false,
                            "role": { "type": "role", "value": "RootWebArea" },
                            "name": { "type": "computedString", "value": "Example Domain" },
                            "childIds": ["2", "3", "4"]
                        },
                        {
                            "nodeId": "2",
                            "ignored": true,
                            "role": { "type": "role", "value": "generic" },
                            "childIds": ["5"]
                        },
                        {
                            "nodeId": "5",
                            "ignored": false,
                            "role": { "type": "role", "value": "button" },
                            "name": { "type": "computedString", "value": "Submit" },
                            "properties": [
                                { "name": "focused", "value": { "type": "boolean", "value": true } }
                            ],
                            "childIds": []
                        },
                        {
                            "nodeId": "3",
                            "ignored": false,
                            "role": { "type": "role", "value": "textbox" },
                            "name": { "type": "computedString", "value": "Email" },
                            "value": { "type": "string", "value": "alice@example.com" },
                            "childIds": []
                        },
                        {
                            "nodeId": "4",
                            "ignored": false,
                            "role": { "type": "role", "value": "heading" },
                            "name": { "type": "computedString", "value": "Welcome" },
                            "properties": [
                                { "name": "level", "value": { "type": "integer", "value": 1 } }
                            ],
                            "childIds": []
                        }
                    ]
                })),
                "Page.captureScreenshot" => Ok(json!({
                    "data": "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
                })),
                "Input.dispatchMouseEvent" | "Input.insertText" => {
                    Ok(json!({}))
                }
                "Runtime.evaluate" => {
                    let expr = params
                        .get("expression")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if expr.contains("window.innerWidth") {
                        Ok(json!({
                            "result": {
                                "type": "object",
                                "value": { "width": 1280, "height": 720, "dpr": 2.0 }
                            }
                        }))
                    } else if expr.contains("scrollIntoView") {
                        if expr.contains("#missing") {
                            Ok(json!({
                                "result": {
                                    "type": "object",
                                    "value": { "error": "element not found" }
                                }
                            }))
                        } else {
                            Ok(json!({
                                "result": {
                                    "type": "object",
                                    "value": { "x": 150.5, "y": 240.0 }
                                }
                            }))
                        }
                    } else if expr.contains("outerHTML") {
                        if expr.contains("#missing") {
                            Ok(json!({
                                "result": { "type": "object", "value": null }
                            }))
                        } else if expr.contains("querySelector") {
                            Ok(json!({
                                "result": {
                                    "type": "string",
                                    "value": "<button id=\"go\">Go</button>"
                                }
                            }))
                        } else {
                            Ok(json!({
                                "result": {
                                    "type": "string",
                                    "value": "<html><body><h1>Hello</h1></body></html>"
                                }
                            }))
                        }
                    } else if expr.contains("getEntriesByType('resource')") {
                        Ok(json!({
                            "result": {
                                "type": "object",
                                "value": [
                                    {
                                        "name": "https://example.com/app.js",
                                        "initiatorType": "script",
                                        "duration": 12.5,
                                        "transferSize": 4096,
                                        "responseStatus": 200
                                    }
                                ]
                            }
                        }))
                    } else if expr == "throw new Error('boom')" {
                        Ok(json!({
                            "result": { "type": "object" },
                            "exceptionDetails": {
                                "text": "Uncaught",
                                "exception": { "description": "Error: boom" }
                            }
                        }))
                    } else if expr == "1 + 2" {
                        Ok(json!({
                            "result": { "type": "number", "value": 3 }
                        }))
                    } else {
                        Ok(json!({
                            "result": { "type": "string", "value": format!("eval:{expr}") }
                        }))
                    }
                }
                "Browser.getVersion" => Ok(json!({
                    "protocolVersion": "1.3",
                    "product": "HeadlessChrome/130.0"
                })),
                "Page.reload" => Ok(json!({ "reloaded": true })),
                other => anyhow::bail!("unexpected CDP method `{other}`"),
            }
        }

        async fn list_targets(&self) -> anyhow::Result<Vec<TargetInfo>> {
            Ok(self.targets.lock().unwrap().clone())
        }

        async fn attach_target(
            &self,
            target_id: &str,
        ) -> anyhow::Result<String> {
            Ok(format!("sid-{target_id}"))
        }

        async fn close(&self) -> anyhow::Result<()> {
            self.closed.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    fn sample_targets() -> Vec<TargetInfo> {
        vec![
            TargetInfo {
                id: "SW0001".to_owned(),
                target_type: "service_worker".to_owned(),
                title: "sw.js".to_owned(),
                url: "https://example.com/sw.js".to_owned(),
            },
            TargetInfo {
                id: "AA1111BBBB".to_owned(),
                target_type: "page".to_owned(),
                title: "Home".to_owned(),
                url: "https://example.com/".to_owned(),
            },
            TargetInfo {
                id: "AA2222CCCC".to_owned(),
                target_type: "page".to_owned(),
                title: "Docs".to_owned(),
                url: "https://example.com/docs".to_owned(),
            },
        ]
    }

    #[tokio::test]
    async fn resolve_target_handles_default_unique_and_ambiguous_prefixes() {
        let fake = FakeCdpClient::new(sample_targets());

        // Default picks first `page` target (skipping service_worker).
        let default_target = ops::resolve_target(&fake, None).await.unwrap();
        assert_eq!(default_target.id, "AA1111BBBB");

        let empty_target =
            ops::resolve_target(&fake, Some("   ")).await.unwrap();
        assert_eq!(empty_target.id, "AA1111BBBB");

        // Unique prefix (case-insensitive) resolves cleanly.
        let docs = ops::resolve_target(&fake, Some("aa22")).await.unwrap();
        assert_eq!(docs.id, "AA2222CCCC");

        // Ambiguous prefix returns a clear error mentioning both matches.
        let err = ops::resolve_target(&fake, Some("AA")).await.unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("ambiguous"), "unexpected error: {msg}");
        assert!(msg.contains("AA1111BBBB"));
        assert!(msg.contains("AA2222CCCC"));

        // Non-matching prefix returns a clear error.
        let err = ops::resolve_target(&fake, Some("ZZ99")).await.unwrap_err();
        assert!(
            err.to_string()
                .contains("no browser target matching prefix")
        );

        // Empty target list returns a clear error.
        let empty = FakeCdpClient::new(vec![]);
        let err = ops::resolve_target(&empty, None).await.unwrap_err();
        assert!(err.to_string().contains("no open browser targets"));
    }

    #[tokio::test]
    async fn all_13_operations_work_against_fake_cdp_client() {
        let fake = FakeCdpClient::new(sample_targets());

        // 1. list
        let listed = ops::list(&fake).await.unwrap();
        assert_eq!(listed.len(), 3);

        // 2. open
        let opened_id =
            ops::open(&fake, Some("https://example.org")).await.unwrap();
        assert!(opened_id.starts_with("NEW00001"));

        // 3. nav
        let nav_res =
            ops::nav(&fake, Some(&opened_id), "https://example.org/next")
                .await
                .unwrap();
        assert_eq!(nav_res.target_id, opened_id);
        assert_eq!(nav_res.frame_id.as_deref(), Some("FRAME-1"));

        // nav errorText surfaces cleanly
        let nav_err = ops::nav(&fake, None, "https://fail.invalid")
            .await
            .unwrap_err();
        assert!(nav_err.to_string().contains("ERR_NAME_NOT_RESOLVED"));

        // 4. snap
        let tree = ops::snap(&fake, None).await.unwrap();
        assert!(tree.contains("RootWebArea \"Example Domain\""));
        assert!(tree.contains("  button \"Submit\" focused"));
        assert!(
            tree.contains("  textbox \"Email\" value=\"alice@example.com\"")
        );
        assert!(tree.contains("  heading \"Welcome\" level=1"));

        // 5. shot
        let shot = ops::shot(&fake, None, true).await.unwrap();
        assert_eq!(shot.width, 1280);
        assert_eq!(shot.height, 720);
        assert_eq!(shot.dpr, 2.0);
        assert!(!shot.png_base64.is_empty());

        // 6. click
        let (x, y) = ops::click(&fake, None, "#submit").await.unwrap();
        assert_eq!((x, y), (150.5, 240.0));
        let click_err = ops::click(&fake, None, "#missing").await.unwrap_err();
        assert!(click_err.to_string().contains("element not found"));

        // 7. clickxy
        ops::clickxy(&fake, None, 10.0, 20.0).await.unwrap();
        let mouse_events: Vec<String> = fake
            .recorded_calls()
            .into_iter()
            .filter(|c| c.method == "Input.dispatchMouseEvent")
            .filter_map(|c| {
                c.params
                    .get("type")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned)
            })
            .collect();
        // 3 events from click + 3 events from clickxy
        assert_eq!(
            mouse_events,
            vec![
                "mouseMoved",
                "mousePressed",
                "mouseReleased",
                "mouseMoved",
                "mousePressed",
                "mouseReleased",
            ]
        );

        // 8. type_text
        ops::type_text(&fake, None, "hello world").await.unwrap();

        // 9. eval
        let val = ops::eval(&fake, None, "1 + 2").await.unwrap();
        assert_eq!(val, json!(3));
        let eval_err = ops::eval(&fake, None, "throw new Error('boom')")
            .await
            .unwrap_err();
        assert!(eval_err.to_string().contains("Error: boom"));

        // 10. html (document & selector)
        let doc_html = ops::html(&fake, None, None).await.unwrap();
        assert!(doc_html.contains("<h1>Hello</h1>"));
        let el_html = ops::html(&fake, None, Some("#go")).await.unwrap();
        assert_eq!(el_html, "<button id=\"go\">Go</button>");
        let missing_html =
            ops::html(&fake, None, Some("#missing")).await.unwrap_err();
        assert!(missing_html.to_string().contains("element not found"));

        // 11. net
        let net_val = ops::net(&fake, None).await.unwrap();
        let formatted = ops::format_net_entries(&net_val);
        assert!(
            formatted.contains(
                "[script] 200 12.5ms 4096B https://example.com/app.js"
            )
        );

        // 12. raw (browser-level and target-scoped)
        let ver = ops::raw(&fake, None, "Browser.getVersion", json!({}))
            .await
            .unwrap();
        assert_eq!(ver["protocolVersion"], json!("1.3"));
        let reloaded = ops::raw(&fake, Some("aa11"), "Page.reload", json!({}))
            .await
            .unwrap();
        assert_eq!(reloaded["reloaded"], json!(true));

        let raw_calls: Vec<RecordedCall> = fake
            .recorded_calls()
            .into_iter()
            .filter(|c| {
                c.method == "Browser.getVersion" || c.method == "Page.reload"
            })
            .collect();
        assert_eq!(raw_calls.len(), 2);
        assert_eq!(raw_calls[0].session_id, None);
        assert_eq!(raw_calls[1].session_id.as_deref(), Some("sid-AA1111BBBB"));

        // 13. close_tab
        let closed_id = ops::close_tab(&fake, Some(&opened_id)).await.unwrap();
        assert_eq!(closed_id, opened_id);
    }

    #[tokio::test]
    async fn browser_close_tool_closes_tab_or_entire_browser() {
        let fake = Arc::new(FakeCdpClient::new(sample_targets()));
        let fake_ref = Arc::clone(&fake);
        let lazy = Arc::new(LazyBrowser::new(move || {
            let fake = Arc::clone(&fake_ref);
            async move { Ok(fake as Arc<dyn CdpClient>) }
        }));
        let source = BrowserToolSource::new(Arc::clone(&lazy));
        let close_tool = source
            .tools()
            .into_iter()
            .find(|t| t.name() == "browser_close")
            .expect("browser_close tool exists");

        // Tab close
        let tab_out = close_tool
            .call(json!({ "target": "aa22" }), ToolCtx::detached())
            .await
            .unwrap();
        assert_eq!(
            tab_out.structured.as_ref().unwrap()["closed_target"],
            json!("AA2222CCCC")
        );
        assert_eq!(
            tab_out.structured.as_ref().unwrap()["browser_closed"],
            json!(false)
        );
        assert!(lazy.is_connected().await);
        assert_eq!(fake.close_count(), 0);

        // Browser close
        let browser_out = close_tool
            .call(json!({ "browser": true }), ToolCtx::detached())
            .await
            .unwrap();
        assert_eq!(
            browser_out.structured.as_ref().unwrap()["browser_closed"],
            json!(true)
        );
        assert!(!lazy.is_connected().await);
        assert_eq!(fake.close_count(), 1);
    }

    #[tokio::test]
    async fn lazy_browser_launches_on_first_call_and_reopens_after_close() {
        let launches = Arc::new(AtomicUsize::new(0));
        let last_client: Arc<StdMutex<Option<Arc<FakeCdpClient>>>> =
            Arc::new(StdMutex::new(None));

        let launches_clone = Arc::clone(&launches);
        let last_clone = Arc::clone(&last_client);
        let lazy = LazyBrowser::new(move || {
            let launches = Arc::clone(&launches_clone);
            let last = Arc::clone(&last_clone);
            async move {
                launches.fetch_add(1, Ordering::SeqCst);
                let client = Arc::new(FakeCdpClient::new(sample_targets()));
                *last.lock().unwrap() = Some(Arc::clone(&client));
                Ok(client as Arc<dyn CdpClient>)
            }
        });

        assert_eq!(launches.load(Ordering::SeqCst), 0);
        assert!(!lazy.is_connected().await);

        let _c1 = lazy.get().await.unwrap();
        let _c2 = lazy.get().await.unwrap();
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(lazy.is_connected().await);

        lazy.close().await.unwrap();
        assert!(!lazy.is_connected().await);
        assert_eq!(
            last_client.lock().unwrap().as_ref().unwrap().close_count(),
            1
        );

        let _c3 = lazy.get().await.unwrap();
        assert_eq!(launches.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn shot_tool_returns_image_block_and_viewport_metadata() {
        let fake = Arc::new(FakeCdpClient::new(sample_targets()));
        let lazy = Arc::new(LazyBrowser::new(move || {
            let fake = Arc::clone(&fake);
            async move { Ok(fake as Arc<dyn CdpClient>) }
        }));
        let source = BrowserToolSource::new(lazy);

        let shot_tool = source
            .tools()
            .into_iter()
            .find(|t| t.name() == "browser_shot")
            .expect("browser_shot tool exists");

        let out = shot_tool
            .call(json!({ "full_page": false }), ToolCtx::detached())
            .await
            .unwrap();

        assert_eq!(out.content.len(), 2);
        match &out.content[0] {
            InputBlock::Image(img) => {
                assert_eq!(img.mime_type, "image/png");
                assert!(!img.data.is_empty());
            }
            other => panic!("expected InputBlock::Image, got {other:?}"),
        }
        let text = out.text_content();
        assert!(text.contains("1280x720"));
        assert!(text.contains("dpr=2"));
        let structured = out.structured.expect("structured shot output");
        assert_eq!(structured["width"], json!(1280));
        assert_eq!(structured["height"], json!(720));
        assert_eq!(structured["dpr"], json!(2.0));
    }

    #[test]
    fn browser_tool_source_exposes_all_13_tools_in_browser_namespace() {
        let lazy = Arc::new(LazyBrowser::new(|| async {
            Ok(Arc::new(FakeCdpClient::new(vec![])) as Arc<dyn CdpClient>)
        }));
        let source = BrowserToolSource::new(lazy);
        let tools = source.tools();
        assert_eq!(tools.len(), 13);
        let namespaces = source.namespaces();
        assert_eq!(namespaces.len(), 1);
        assert_eq!(namespaces[0].name, "browser");
        assert_eq!(namespaces[0].tools.len(), 13);
        for tool in &tools {
            assert_eq!(tool.exposure(), Exposure::Nested);
            assert_eq!(tool.execution_mode(), ExecutionMode::Sequential);
            assert!(namespaces[0].tools.iter().any(|n| n == tool.name()));
        }
    }

    struct SourceHost {
        source: Arc<BrowserToolSource>,
    }

    #[async_trait]
    impl Host for SourceHost {
        fn tools(&self) -> Vec<ToolEntry> {
            self.source
                .tools()
                .into_iter()
                .map(|tool| ToolEntry {
                    name: tool.name().to_owned(),
                    description: tool.description().to_owned(),
                    input_schema: tool.parameters().clone(),
                    output_schema: tool.output_schema().cloned(),
                    namespace: Some("browser".to_owned()),
                    sequential: tool.execution_mode()
                        == ExecutionMode::Sequential,
                })
                .collect()
        }

        fn namespaces(&self) -> Vec<LuauNamespace> {
            self.source
                .namespaces()
                .into_iter()
                .map(|ns| LuauNamespace {
                    name: ns.name,
                    description: Some(ns.description),
                    instructions: ns.instructions,
                })
                .collect()
        }

        async fn call_tool(&self, call: ToolCall) -> Result<ToolReply, String> {
            let tool = self
                .source
                .tools()
                .into_iter()
                .find(|t| t.name() == call.name)
                .ok_or_else(|| format!("unknown tool `{}`", call.name))?;
            let has_output_schema = tool.output_schema().is_some();
            let result = tool.call(call.args, ToolCtx::detached()).await;
            heiko_codemode::plugin::script_reply(has_output_schema, result)
        }
    }

    #[tokio::test]
    async fn luau_script_calls_browser_tools_end_to_end() {
        let fake = Arc::new(FakeCdpClient::new(sample_targets()));
        let lazy = Arc::new(LazyBrowser::new(move || {
            let fake = Arc::clone(&fake);
            async move { Ok(fake as Arc<dyn CdpClient>) }
        }));
        let source = Arc::new(BrowserToolSource::new(lazy));
        let host = Arc::new(SourceHost { source });

        let code = r#"
            local opened = tools.browser_open({ url = "https://example.com/start" })
            local tree = tools.browser_snap({ target = opened.target_id })
            local sum = tools.browser_eval({ target = opened.target_id, expression = "1 + 2" })
            local shot = tools.browser_shot({ target = opened.target_id })
            local ns = describe_namespace("browser")
            return {
                target_id = opened.target_id,
                has_button = string.find(tree, "Submit", 1, true) ~= nil,
                sum = sum.value,
                shot_w = shot.width,
                shot_h = shot.height,
                shot_mime = shot.mime_type,
                ns_name = ns.name,
            }
        "#;

        let outcome = heiko_luau::run(
            host,
            Request {
                call_id: "test-browser-1".to_owned(),
                source: Source {
                    options: Options::default(),
                    code: code.to_owned(),
                },
                store: Snapshot::default(),
                cancel: CancellationToken::new(),
                inputs: Vec::new(),
            },
        )
        .await;

        assert!(
            outcome.failure.is_none(),
            "Luau script failed: {:?}",
            outcome.failure
        );
        let returned_json = outcome
            .items
            .iter()
            .find_map(|item| match item {
                heiko_luau::Item::Json(text) | heiko_luau::Item::Text(text) => {
                    serde_json::from_str::<Value>(text).ok()
                }
                heiko_luau::Item::Image(_) => None,
            })
            .expect("script returned JSON summary");

        assert!(
            returned_json["target_id"]
                .as_str()
                .unwrap()
                .starts_with("NEW00001")
        );
        assert_eq!(returned_json["has_button"], json!(true));
        assert_eq!(returned_json["sum"], json!(3));
        assert_eq!(returned_json["shot_w"], json!(1280));
        assert_eq!(returned_json["shot_h"], json!(720));
        assert_eq!(returned_json["shot_mime"], json!("image/png"));
        assert_eq!(returned_json["ns_name"], json!("browser"));
    }
}
