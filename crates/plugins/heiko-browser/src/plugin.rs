//! `heiko_agent::plugin::Plugin` implementation for `heiko-browser`.

use std::sync::Arc;

use async_trait::async_trait;
use heiko_agent::{
    error::PluginError,
    plugin::{
        Plugin,
        PluginCtx,
        PluginRun,
        Rewrite,
        RunPlan,
        context_digest,
        last_context_digest,
    },
    tool::ToolSource,
};
use heiko_decide::Decider;
use serde_json::{Value, json};

use crate::tools::{BrowserFactory, BrowserToolSource, LazyBrowser};

/// Concise instructions block added to a run's context describing the
/// `tools.browser_*` Luau API (normal mode, without a configured decider).
pub const BROWSER_INSTRUCTIONS: &str = r#"<browser>
Headless Chromium automation is available inside `codemode` Luau scripts via `tools.browser_*` (namespace `"browser"`). The browser launches lazily on the first call; `target` accepts any unique target ID prefix and defaults to the first page tab when omitted. Prefer `tools.browser_snap({})` to get `[ref=eN]` element IDs, then pass `ref` to `browser_click`, `browser_type`, or `browser_html`.

- `tools.browser_list({})` -> `{ targets: [{ id, target_type, title, url }] }`
- `tools.browser_open({ url? })` -> `{ target_id, url }`
- `tools.browser_close({ target?, browser? })` -> closes a tab, or shuts down the browser when `browser = true`
- `tools.browser_nav({ url, target? })` -> `{ target_id, url, frame_id }`
- `tools.browser_snap({ target? })` -> compact indented accessibility tree with `[ref=eN]` IDs
- `tools.browser_shot({ target?, full_page? })` -> `{ png_base64, mime_type, width, height, dpr }`
- `tools.browser_click({ ref?, selector?, target? })` -> scrolls element into view and clicks its center `{ ref, selector, x, y }`
- `tools.browser_clickxy({ x, y, target? })` -> clicks viewport coordinates `{ x, y }`
- `tools.browser_type({ text, ref?, selector?, target? })` -> focuses optional ref/selector and inserts text `{ typed }`
- `tools.browser_eval({ expression, target? })` -> evaluates JS (`returnByValue`, `awaitPromise`) `{ value }`
- `tools.browser_html({ ref?, selector?, target? })` -> outerHTML string of ref, selector, or document
- `tools.browser_net({ target? })` -> resource timing entries `{ entries }`
- `tools.browser_raw({ method, params?, target? })` -> raw CDP call `{ result }`
</browser>"#;

/// Instructions block used automatically when `heiko.decide` is configured,
/// adding fast System-1 element location, action, and goal verification.
pub const BROWSER_DECIDE_INSTRUCTIONS: &str = r#"<browser>
Headless Chromium automation is available inside `codemode` Luau scripts via `tools.browser_*` (namespace `"browser"`), with automatic decision-model acceleration active. The browser launches lazily on the first call; `target` accepts any unique target ID prefix and defaults to the first page tab when omitted.

Fast System-1 helpers (powered by `heiko.decide`):
- `tools.browser_find({ intent, target? })` -> `{ status: "matched"|"ambiguous"|"not_found", ref?, candidates?, ... }`
- `tools.browser_act({ intent, text?, target? })` -> locates by intent and clicks (and optionally types `text`) only when high-confidence `{ status: "acted"|"ambiguous"|"not_found", ... }`
- `tools.browser_verify({ goal, target? })` -> `{ status: "verified"|"failed"|"blocked"|"uncertain", probabilities: { achieved, has_error, blocked }, url, title }`

Core CDP tools (prefer `[ref=eN]` from `browser_snap` over CSS selectors):
- `tools.browser_list({})`, `tools.browser_open({ url? })`, `tools.browser_close({ target?, browser? })`, `tools.browser_nav({ url, target? })`
- `tools.browser_snap({ target? })`, `tools.browser_shot({ target?, full_page? })`
- `tools.browser_click({ ref?, selector?, target? })`, `tools.browser_clickxy({ x, y, target? })`, `tools.browser_type({ text, ref?, selector?, target? })`
- `tools.browser_eval({ expression, target? })`, `tools.browser_html({ ref?, selector?, target? })`, `tools.browser_net({ target? })`, `tools.browser_raw({ method, params?, target? })`
</browser>"#;

/// Agent plugin that exposes headless Chromium CDP tools under the `"browser"`
/// namespace and injects concise `<browser>` instructions into each run.
pub struct BrowserPlugin {
    browser: Arc<LazyBrowser>,
    source: Arc<BrowserToolSource>,
}

impl BrowserPlugin {
    /// Creates a [`BrowserPlugin`] backed by a shared [`LazyBrowser`] in normal mode.
    pub fn new(browser: Arc<LazyBrowser>) -> Self {
        Self::with_decider(browser, None)
    }

    /// Creates a [`BrowserPlugin`] with an optional [`Decider`].
    pub fn with_decider(
        browser: Arc<LazyBrowser>,
        decider: Option<Arc<dyn Decider>>,
    ) -> Self {
        let source = Arc::new(BrowserToolSource::with_decider(
            Arc::clone(&browser),
            decider,
        ));
        Self { browser, source }
    }

    /// Creates a [`BrowserPlugin`] from a boxed [`BrowserFactory`] in normal mode.
    pub fn from_factory(factory: BrowserFactory) -> Self {
        Self::from_factory_with_decider(factory, None)
    }

    /// Creates a [`BrowserPlugin`] from a boxed [`BrowserFactory`] and an optional [`Decider`].
    pub fn from_factory_with_decider(
        factory: BrowserFactory,
        decider: Option<Arc<dyn Decider>>,
    ) -> Self {
        Self::with_decider(
            Arc::new(LazyBrowser::from_factory(factory)),
            decider,
        )
    }

    /// Returns the shared [`LazyBrowser`].
    pub fn browser(&self) -> &Arc<LazyBrowser> {
        &self.browser
    }

    /// Returns the underlying [`BrowserToolSource`].
    pub fn source(&self) -> &Arc<BrowserToolSource> {
        &self.source
    }
}

#[async_trait]
impl Plugin for BrowserPlugin {
    fn name(&self) -> &str {
        crate::NAME
    }

    fn tool_source(&self) -> Option<Arc<dyn ToolSource>> {
        Some(Arc::clone(&self.source) as Arc<dyn ToolSource>)
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        ctx: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let instructions = if self.source.has_decider() {
            BROWSER_DECIDE_INSTRUCTIONS
        } else {
            BROWSER_INSTRUCTIONS
        };
        let digest = context_digest(instructions);
        if last_context_digest(plan.records()).as_deref()
            != Some(digest.as_str())
        {
            plan.context.push(instructions.to_owned());
            let _ = ctx
                .record(&json!({
                    "kind": "context",
                    "digest": digest,
                }))
                .await;
        }
        Ok(Box::new(BrowserRun))
    }

    async fn start_idle(
        &self,
        _plan: &RunPlan,
        _ctx: &PluginCtx,
    ) -> Result<Option<Box<dyn PluginRun>>, PluginError> {
        Ok(Some(Box::new(BrowserRun)))
    }
}

struct BrowserRun;

#[async_trait]
impl PluginRun for BrowserRun {
    async fn rewritten(
        &mut self,
        _before: &[heiko_ai::message::Message],
        rewrite: &Rewrite,
        ctx: &PluginCtx,
    ) -> Result<(), PluginError> {
        if rewrite.drops_conversation {
            let _ = ctx
                .record(&json!({
                    "kind": "context",
                    "digest": Value::Null,
                }))
                .await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_plugin_exposes_tool_source_and_instructions() {
        let plugin = BrowserPlugin::new(Arc::new(LazyBrowser::new(|| async {
            anyhow::bail!("not launched in unit test")
        })));
        assert_eq!(plugin.name(), crate::NAME);
        let source = plugin.tool_source().expect("plugin exposes tool_source");
        assert_eq!(source.tools().len(), 13);
        assert_eq!(source.namespaces()[0].name, "browser");
        assert!(BROWSER_INSTRUCTIONS.contains("<browser>"));
        assert!(BROWSER_INSTRUCTIONS.contains("tools.browser_open"));
        assert!(BROWSER_INSTRUCTIONS.contains("tools.browser_shot"));
        assert!(BROWSER_INSTRUCTIONS.contains("</browser>"));
    }
}
