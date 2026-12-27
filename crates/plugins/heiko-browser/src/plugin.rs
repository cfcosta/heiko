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
use serde_json::{Value, json};

use crate::tools::{BrowserFactory, BrowserToolSource, LazyBrowser};

/// Concise instructions block added to a run's context describing the
/// `tools.browser_*` Luau API.
pub const BROWSER_INSTRUCTIONS: &str = r#"<browser>
Headless Chromium automation is available inside `codemode` Luau scripts via `tools.browser_*` (namespace `"browser"`). The browser launches lazily on the first call; `target` accepts any unique target ID prefix and defaults to the first page tab when omitted.

- `tools.browser_list({})` -> `{ targets: [{ id, target_type, title, url }] }`
- `tools.browser_open({ url? })` -> `{ target_id, url }`
- `tools.browser_close({ target?, browser? })` -> closes a tab, or shuts down the browser when `browser = true`
- `tools.browser_nav({ url, target? })` -> `{ target_id, url, frame_id }`
- `tools.browser_snap({ target? })` -> compact indented accessibility tree string
- `tools.browser_shot({ target?, full_page? })` -> `{ png_base64, mime_type, width, height, dpr }`
- `tools.browser_click({ selector, target? })` -> scrolls selector into view and clicks its center `{ selector, x, y }`
- `tools.browser_clickxy({ x, y, target? })` -> clicks viewport coordinates `{ x, y }`
- `tools.browser_type({ text, target? })` -> inserts text into the focused element `{ typed }`
- `tools.browser_eval({ expression, target? })` -> evaluates JS (`returnByValue`, `awaitPromise`) `{ value }`
- `tools.browser_html({ selector?, target? })` -> outerHTML string of selector or document
- `tools.browser_net({ target? })` -> resource timing entries `{ entries }`
- `tools.browser_raw({ method, params?, target? })` -> raw CDP call (browser-level when `target` omitted, default page when `target = ""`) `{ result }`
</browser>"#;

/// Agent plugin that exposes headless Chromium CDP tools under the `"browser"`
/// namespace and injects concise `<browser>` instructions into each run.
pub struct BrowserPlugin {
    browser: Arc<LazyBrowser>,
    source: Arc<BrowserToolSource>,
}

impl BrowserPlugin {
    /// Creates a [`BrowserPlugin`] backed by a shared [`LazyBrowser`].
    pub fn new(browser: Arc<LazyBrowser>) -> Self {
        let source = Arc::new(BrowserToolSource::new(Arc::clone(&browser)));
        Self { browser, source }
    }

    /// Creates a [`BrowserPlugin`] from a boxed [`BrowserFactory`].
    pub fn from_factory(factory: BrowserFactory) -> Self {
        Self::new(Arc::new(LazyBrowser::from_factory(factory)))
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
        let digest = context_digest(BROWSER_INSTRUCTIONS);
        if last_context_digest(plan.records()).as_deref()
            != Some(digest.as_str())
        {
            plan.context.push(BROWSER_INSTRUCTIONS.to_owned());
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
