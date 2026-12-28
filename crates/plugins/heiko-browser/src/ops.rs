//! High-level `chrome-cdp`-parity browser operations over [`crate::backend::CdpClient`].

use std::{collections::HashMap, sync::Mutex};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    backend::{CdpClient, Screenshot, TargetInfo},
    cdp::ax::{AxSnapshot, format_ax_tree_indexed},
};

/// Per-target cache mapping short AX ref IDs (`"e1"`, `"e2"`, ...) from the
/// latest `browser_snap` to their CDP `backendDOMNodeId`.
#[derive(Debug, Default)]
pub struct RefStore {
    by_target: Mutex<HashMap<String, HashMap<String, i64>>>,
}

impl RefStore {
    /// Replaces the cached ref map for `target_id` with `snapshot`'s refs.
    pub fn store(&self, target_id: &str, snapshot: &AxSnapshot) {
        let map: HashMap<String, i64> = snapshot
            .refs
            .iter()
            .map(|r| (r.id.clone(), r.backend_node_id))
            .collect();
        self.by_target
            .lock()
            .expect("RefStore lock poisoned")
            .insert(target_id.to_owned(), map);
    }

    /// Looks up a `backendDOMNodeId` by `(target_id, ref_id)`.
    pub fn resolve(&self, target_id: &str, ref_id: &str) -> Option<i64> {
        let key = ref_id.trim();
        self.by_target
            .lock()
            .expect("RefStore lock poisoned")
            .get(target_id)
            .and_then(|map| map.get(key).copied())
    }

    /// Clears all cached refs (e.g. when the browser closes).
    pub fn clear(&self) {
        self.by_target
            .lock()
            .expect("RefStore lock poisoned")
            .clear();
    }
}

/// Result of navigating a browser target via [`nav`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NavResult {
    pub target_id: String,
    pub url: String,
    pub frame_id: Option<String>,
}

/// Lists open browser targets.
pub async fn list(client: &dyn CdpClient) -> Result<Vec<TargetInfo>> {
    client.list_targets().await
}

/// Resolves a target by unique ID prefix (case-insensitive).
///
/// When `prefix` is `None` or empty/whitespace, returns the first `"page"`
/// target (or the first target of any type if none are marked `"page"`).
/// Errors if no targets are open, no target matches the prefix, or multiple
/// targets match the prefix.
pub async fn resolve_target(
    client: &dyn CdpClient,
    prefix: Option<&str>,
) -> Result<TargetInfo> {
    let targets = client.list_targets().await?;
    resolve_target_from_list(&targets, prefix)
}

/// Pure target-resolution helper over an already-fetched target list.
pub fn resolve_target_from_list(
    targets: &[TargetInfo],
    prefix: Option<&str>,
) -> Result<TargetInfo> {
    let trimmed = prefix.map(str::trim).filter(|s| !s.is_empty());
    let Some(needle) = trimmed else {
        if let Some(page) = targets.iter().find(|t| t.target_type == "page") {
            return Ok(page.clone());
        }
        if let Some(first) = targets.first() {
            return Ok(first.clone());
        }
        bail!("no open browser targets; call open(url) first");
    };

    // Exact match wins immediately even if another target shares it as a prefix.
    if let Some(exact) =
        targets.iter().find(|t| t.id.eq_ignore_ascii_case(needle))
    {
        return Ok(exact.clone());
    }

    let needle_upper = needle.to_ascii_uppercase();
    let matches: Vec<&TargetInfo> = targets
        .iter()
        .filter(|t| t.id.to_ascii_uppercase().starts_with(&needle_upper))
        .collect();

    match matches.as_slice() {
        [] => {
            let available = if targets.is_empty() {
                "none".to_owned()
            } else {
                targets
                    .iter()
                    .map(|t| format!("{} ({})", short_id(&t.id), t.url))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            bail!(
                "no browser target matching prefix `{needle}` (available: {available})"
            );
        }
        [only] => Ok((*only).clone()),
        many => {
            let listing = many
                .iter()
                .map(|t| format!("{} ({})", t.id, t.title))
                .collect::<Vec<_>>()
                .join(", ");
            bail!(
                "ambiguous target prefix `{needle}` matches {} targets: {listing}",
                many.len()
            );
        }
    }
}

#[derive(Serialize)]
struct EmptyParams {}

#[derive(Serialize)]
struct CreateTargetParams<'a> {
    url: &'a str,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateTargetResponse {
    #[serde(default)]
    target_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CloseTargetParams<'a> {
    target_id: &'a str,
}

#[derive(Default, Deserialize)]
struct CloseTargetResponse {
    #[serde(default)]
    success: Option<bool>,
}

#[derive(Serialize)]
struct NavigateParams<'a> {
    url: &'a str,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NavigateResponse {
    #[serde(default)]
    frame_id: Option<String>,
    #[serde(default)]
    error_text: Option<String>,
}

#[derive(Default, Deserialize)]
struct ReadyState {
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    href: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BackendNodeParams {
    backend_node_id: i64,
}

#[derive(Deserialize)]
struct OuterHtmlResponse {
    #[serde(rename = "outerHTML")]
    outer_html: String,
}

#[derive(Deserialize)]
struct BoxModelResponse {
    model: BoxModel,
}

#[derive(Deserialize)]
struct BoxModel {
    #[serde(default)]
    content: Option<Vec<f64>>,
    #[serde(default)]
    border: Option<Vec<f64>>,
}

#[derive(Deserialize)]
struct ResolveNodeResponse {
    object: RemoteObjectRef,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoteObjectRef {
    object_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CallFunctionOnParams<'a> {
    object_id: &'a str,
    function_declaration: &'a str,
    return_by_value: bool,
}

#[derive(Default, Deserialize)]
struct CallFunctionOnResponse {
    #[serde(default)]
    result: Option<CallFunctionOnResult>,
}

#[derive(Default, Deserialize)]
struct CallFunctionOnResult {
    #[serde(default)]
    value: Option<PointResult>,
}

#[derive(Default, Deserialize)]
struct PointResult {
    #[serde(default)]
    x: Option<f64>,
    #[serde(default)]
    y: Option<f64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CaptureScreenshotParams<'a> {
    format: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_beyond_viewport: Option<bool>,
}

#[derive(Deserialize)]
struct ScreenshotResponse {
    data: String,
}

#[derive(Default, Deserialize)]
struct ViewportMetrics {
    #[serde(default)]
    width: Option<f64>,
    #[serde(default)]
    height: Option<f64>,
    #[serde(default)]
    dpr: Option<f64>,
}

#[derive(Default, Deserialize)]
struct ClickTargetResult {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    x: Option<f64>,
    #[serde(default)]
    y: Option<f64>,
}

#[derive(Serialize)]
struct InsertTextParams<'a> {
    text: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DispatchMouseEventParams<'a> {
    #[serde(rename = "type")]
    event_type: &'a str,
    x: f64,
    y: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    button: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    click_count: Option<u32>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EvaluateParams<'a> {
    expression: &'a str,
    return_by_value: bool,
    await_promise: bool,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvalResponse {
    #[serde(default)]
    result: Option<EvalRemoteObject>,
    #[serde(default)]
    exception_details: Option<ExceptionDetails>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExceptionDetails {
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    exception: Option<ExceptionObject>,
}

#[derive(Deserialize)]
struct ExceptionObject {
    #[serde(default)]
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EvalRemoteObject {
    #[serde(rename = "type", default)]
    value_type: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some_value")]
    value: Option<Value>,
    #[serde(default)]
    unserializable_value: Option<Value>,
    #[serde(default)]
    description: Option<Value>,
}

fn deserialize_some_value<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Value::deserialize(deserializer).map(Some)
}

async fn send_typed<P: Serialize>(
    client: &dyn CdpClient,
    session_id: Option<&str>,
    method: &str,
    params: &P,
) -> Result<Value> {
    let val = serde_json::to_value(params)
        .with_context(|| format!("serializing `{method}` params"))?;
    client.send(session_id, method, val).await
}

/// Opens a new browser tab at `url` (defaults to `"about:blank"` when omitted
/// or empty) and returns its target ID.
pub async fn open(client: &dyn CdpClient, url: Option<&str>) -> Result<String> {
    let target_url = url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or("about:blank");
    let res = send_typed(
        client,
        None,
        "Target.createTarget",
        &CreateTargetParams { url: target_url },
    )
    .await
    .context("Target.createTarget failed")?;
    let resp: CreateTargetResponse =
        serde_json::from_value(res).unwrap_or_default();
    let target_id =
        resp.target_id.filter(|s| !s.is_empty()).ok_or_else(|| {
            anyhow!("Target.createTarget response missing targetId")
        })?;
    if target_url != "about:blank"
        && let Ok(session_id) = client.attach_target(&target_id).await
    {
        wait_for_document_ready(client, &session_id).await;
    }
    Ok(target_id)
}

/// Closes a browser tab resolved by `target` prefix (or the default page
/// target when omitted) and returns the closed target ID.
pub async fn close_tab(
    client: &dyn CdpClient,
    target: Option<&str>,
) -> Result<String> {
    let info = resolve_target(client, target).await?;
    let res = send_typed(
        client,
        None,
        "Target.closeTarget",
        &CloseTargetParams {
            target_id: &info.id,
        },
    )
    .await
    .with_context(|| format!("Target.closeTarget failed for {}", info.id))?;
    let resp: CloseTargetResponse =
        serde_json::from_value(res).unwrap_or_default();
    if resp.success == Some(false) {
        bail!("browser refused to close target `{}`", info.id);
    }
    Ok(info.id)
}

/// Navigates the resolved target to `url`.
pub async fn nav(
    client: &dyn CdpClient,
    target: Option<&str>,
    url: &str,
) -> Result<NavResult> {
    let (info, session_id) = attach_resolved(client, target).await?;
    let res = send_typed(
        client,
        Some(&session_id),
        "Page.navigate",
        &NavigateParams { url },
    )
    .await
    .with_context(|| format!("Page.navigate to `{url}` failed"))?;
    let resp: NavigateResponse =
        serde_json::from_value(res).unwrap_or_default();
    if let Some(err_text) = resp.error_text.filter(|s| !s.is_empty()) {
        bail!("navigation to `{url}` failed: {err_text}");
    }
    let frame_id = resp.frame_id;
    if url != "about:blank" {
        wait_for_document_ready(client, &session_id).await;
    }
    Ok(NavResult {
        target_id: info.id,
        url: url.to_owned(),
        frame_id,
    })
}

/// Polls `document.readyState` briefly after `open`/`nav` so immediate
/// follow-up `eval`/`snap` calls do not race with initial navigation context
/// destruction (`Execution context was destroyed`).
async fn wait_for_document_ready(client: &dyn CdpClient, session_id: &str) {
    let deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Ok(val) = eval_in_session(
            client,
            session_id,
            "({ state: document.readyState, href: location.href })",
            false,
        )
        .await
        {
            let parsed: ReadyState =
                serde_json::from_value(val).unwrap_or_default();
            let still_blank = parsed.href.as_deref() == Some("about:blank");
            let ready = matches!(
                parsed.state.as_deref(),
                Some("interactive" | "complete")
            );
            // Fake clients in unit tests return non-object/empty values;
            // exit immediately unless we see a real in-progress load.
            if parsed.state.is_none() || (ready && !still_blank) {
                return;
            }
        }
        if tokio::time::Instant::now() >= deadline {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
}

/// Captures a compact, indented accessibility tree snapshot of the resolved
/// target (`Accessibility.enable` + `Accessibility.getFullAXTree`).
pub async fn snap(
    client: &dyn CdpClient,
    target: Option<&str>,
) -> Result<String> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    send_typed(
        client,
        Some(&session_id),
        "Accessibility.enable",
        &EmptyParams {},
    )
    .await
    .context("Accessibility.enable failed")?;
    let raw = send_typed(
        client,
        Some(&session_id),
        "Accessibility.getFullAXTree",
        &EmptyParams {},
    )
    .await
    .context("Accessibility.getFullAXTree failed")?;
    Ok(format_ax_tree(&raw))
}

/// Captures an indexed accessibility tree with `[ref=eN]` tags on addressable
/// DOM nodes, updating `refs` (when provided) so follow-up `click_ref`,
/// `type_text`, and `html_ref` calls can target elements directly without CSS
/// selectors.
pub async fn snap_indexed(
    client: &dyn CdpClient,
    target: Option<&str>,
    refs: Option<&RefStore>,
) -> Result<(TargetInfo, AxSnapshot)> {
    let (info, session_id) = attach_resolved(client, target).await?;
    send_typed(
        client,
        Some(&session_id),
        "Accessibility.enable",
        &EmptyParams {},
    )
    .await
    .context("Accessibility.enable failed")?;
    let raw = send_typed(
        client,
        Some(&session_id),
        "Accessibility.getFullAXTree",
        &EmptyParams {},
    )
    .await
    .context("Accessibility.getFullAXTree failed")?;
    let snapshot = format_ax_tree_indexed(&raw);
    if let Some(store) = refs {
        store.store(&info.id, &snapshot);
    }
    Ok((info, snapshot))
}

/// Scrolls the element identified by an AX `ref_id` (e.g. `"e5"` from
/// `browser_snap`) into view, computes its viewport center `(x, y)` via CDP
/// `DOM.getBoxModel` (with `DOM.resolveNode` fallback), and dispatches mouse
/// click events there.
pub async fn click_ref(
    client: &dyn CdpClient,
    target: Option<&str>,
    ref_id: &str,
    refs: &RefStore,
) -> Result<(f64, f64)> {
    let (info, session_id) = attach_resolved(client, target).await?;
    let backend_node_id = refs.resolve(&info.id, ref_id).ok_or_else(|| {
        anyhow!(
            "unknown ref `{ref_id}` for target `{}` — call browser_snap first",
            info.id
        )
    })?;

    let _ = send_typed(
        client,
        Some(&session_id),
        "DOM.scrollIntoViewIfNeeded",
        &BackendNodeParams { backend_node_id },
    )
    .await;

    let (x, y) = resolve_node_center(client, &session_id, backend_node_id)
        .await
        .with_context(|| format!("failed to locate ref `{ref_id}`"))?;

    dispatch_click(client, &session_id, x, y).await?;
    Ok((x, y))
}

/// Returns the outer HTML of an element identified by an AX `ref_id`.
pub async fn html_ref(
    client: &dyn CdpClient,
    target: Option<&str>,
    ref_id: &str,
    refs: &RefStore,
) -> Result<String> {
    let (info, session_id) = attach_resolved(client, target).await?;
    let backend_node_id = refs.resolve(&info.id, ref_id).ok_or_else(|| {
        anyhow!(
            "unknown ref `{ref_id}` for target `{}` — call browser_snap first",
            info.id
        )
    })?;
    let res = send_typed(
        client,
        Some(&session_id),
        "DOM.getOuterHTML",
        &BackendNodeParams { backend_node_id },
    )
    .await
    .with_context(|| format!("DOM.getOuterHTML failed for `{ref_id}`"))?;
    let resp: OuterHtmlResponse = serde_json::from_value(res)
        .context("DOM.getOuterHTML missing outerHTML")?;
    Ok(resp.outer_html)
}

async fn resolve_node_center(
    client: &dyn CdpClient,
    session_id: &str,
    backend_node_id: i64,
) -> Result<(f64, f64)> {
    if let Ok(box_res) = send_typed(
        client,
        Some(session_id),
        "DOM.getBoxModel",
        &BackendNodeParams { backend_node_id },
    )
    .await
        && let Ok(parsed) = serde_json::from_value::<BoxModelResponse>(box_res)
        && let Some(coords) = parsed.model.content.or(parsed.model.border)
        && coords.len() >= 8
    {
        let cx = (coords[0] + coords[2] + coords[4] + coords[6]) / 4.0;
        let cy = (coords[1] + coords[3] + coords[5] + coords[7]) / 4.0;
        if cx.is_finite() && cy.is_finite() {
            return Ok((cx, cy));
        }
    }

    // Fallback: resolve to RemoteObject and read getBoundingClientRect().
    let resolved = send_typed(
        client,
        Some(session_id),
        "DOM.resolveNode",
        &BackendNodeParams { backend_node_id },
    )
    .await
    .context("DOM.resolveNode failed")?;
    let resolved_resp: ResolveNodeResponse =
        serde_json::from_value(resolved)
            .context("DOM.resolveNode missing objectId")?;
    let call_res = send_typed(
        client,
        Some(session_id),
        "Runtime.callFunctionOn",
        &CallFunctionOnParams {
            object_id: &resolved_resp.object.object_id,
            function_declaration: "function() { this.scrollIntoView({ block: 'center', inline: 'center' }); const r = this.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; }",
            return_by_value: true,
        },
    )
    .await
    .context("Runtime.callFunctionOn failed")?;
    let call_resp: CallFunctionOnResponse =
        serde_json::from_value(call_res).unwrap_or_default();
    let val = call_resp
        .result
        .and_then(|r| r.value)
        .ok_or_else(|| anyhow!("Runtime.callFunctionOn missing value"))?;
    let x = val.x.ok_or_else(|| anyhow!("bounding rect missing x"))?;
    let y = val.y.ok_or_else(|| anyhow!("bounding rect missing y"))?;
    Ok((x, y))
}

/// Captures a PNG screenshot and viewport metadata (`width`, `height`, `dpr`)
/// of the resolved target.
pub async fn shot(
    client: &dyn CdpClient,
    target: Option<&str>,
    full_page: bool,
) -> Result<Screenshot> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    let params = CaptureScreenshotParams {
        format: "png",
        capture_beyond_viewport: full_page.then_some(true),
    };
    let shot_res = send_typed(
        client,
        Some(&session_id),
        "Page.captureScreenshot",
        &params,
    )
    .await
    .context("Page.captureScreenshot failed")?;
    let resp: ScreenshotResponse = serde_json::from_value(shot_res)
        .context("Page.captureScreenshot response missing data")?;
    let png_base64 = resp.data;

    let metrics = eval_in_session(
        client,
        &session_id,
        "({ width: window.innerWidth, height: window.innerHeight, dpr: window.devicePixelRatio || 1 })",
        false,
    )
    .await
    .ok()
    .and_then(|v| serde_json::from_value::<ViewportMetrics>(v).ok())
    .unwrap_or_default();

    let width = f64_to_u32(metrics.width);
    let height = f64_to_u32(metrics.height);
    let dpr = metrics
        .dpr
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0);

    Ok(Screenshot {
        png_base64,
        width,
        height,
        dpr,
    })
}

/// Scrolls the first element matching CSS `selector` into view, computes its
/// viewport center `(x, y)`, and dispatches CDP mouse move/press/release
/// events there.
pub async fn click(
    client: &dyn CdpClient,
    target: Option<&str>,
    selector: &str,
) -> Result<(f64, f64)> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    let selector_js = serde_json::to_string(selector)?;
    let expr = format!(
        "(() => {{\
            const el = document.querySelector({selector_js});\
            if (!el) return {{ error: 'element not found' }};\
            el.scrollIntoView({{ block: 'center', inline: 'center' }});\
            const r = el.getBoundingClientRect();\
            if (r.width === 0 && r.height === 0) return {{ error: 'element has zero size' }};\
            return {{ x: r.left + r.width / 2, y: r.top + r.height / 2 }};\
        }})()"
    );
    let val = eval_in_session(client, &session_id, &expr, false).await?;
    let parsed: ClickTargetResult =
        serde_json::from_value(val).unwrap_or_default();
    if let Some(err) = parsed.error {
        bail!("click `{selector}` failed: {err}");
    }
    let x = parsed.x.ok_or_else(|| {
        anyhow!("click `{selector}` did not return x coordinate")
    })?;
    let y = parsed.y.ok_or_else(|| {
        anyhow!("click `{selector}` did not return y coordinate")
    })?;
    dispatch_click(client, &session_id, x, y).await?;
    Ok((x, y))
}

/// Dispatches CDP mouse move/press/release events at viewport coordinates
/// `(x, y)`.
pub async fn clickxy(
    client: &dyn CdpClient,
    target: Option<&str>,
    x: f64,
    y: f64,
) -> Result<()> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    dispatch_click(client, &session_id, x, y).await
}

/// Inserts `text` into the currently focused element via `Input.insertText`.
pub async fn type_text(
    client: &dyn CdpClient,
    target: Option<&str>,
    text: &str,
) -> Result<()> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    send_typed(
        client,
        Some(&session_id),
        "Input.insertText",
        &InsertTextParams { text },
    )
    .await
    .context("Input.insertText failed")?;
    Ok(())
}

/// Evaluates a JavaScript `expression` in the resolved target with
/// `returnByValue: true` and `awaitPromise: true`.
pub async fn eval(
    client: &dyn CdpClient,
    target: Option<&str>,
    expression: &str,
) -> Result<Value> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    eval_in_session(client, &session_id, expression, true).await
}

/// Returns the outer HTML of the element matching `selector`, or the entire
/// document's `document.documentElement.outerHTML` when `selector` is omitted
/// or empty.
pub async fn html(
    client: &dyn CdpClient,
    target: Option<&str>,
    selector: Option<&str>,
) -> Result<String> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    let trimmed = selector.map(str::trim).filter(|s| !s.is_empty());
    let expr = match trimmed {
        Some(sel) => {
            let sel_js = serde_json::to_string(sel)?;
            format!(
                "(() => {{ const el = document.querySelector({sel_js}); return el ? el.outerHTML : null; }})()"
            )
        }
        None => {
            "document.documentElement ? document.documentElement.outerHTML : ''"
                .to_owned()
        }
    };
    let val = eval_in_session(client, &session_id, &expr, false).await?;
    match val {
        Value::String(markup) => Ok(markup),
        Value::Null if trimmed.is_some() => {
            bail!(
                "element not found for selector `{}`",
                trimmed.unwrap_or_default()
            );
        }
        other => Ok(other.to_string()),
    }
}

/// Returns resource timing entries from
/// `performance.getEntriesByType('resource')` for the resolved target.
pub async fn net(
    client: &dyn CdpClient,
    target: Option<&str>,
) -> Result<Value> {
    let (_info, session_id) = attach_resolved(client, target).await?;
    let expr = "performance.getEntriesByType('resource').map(e => ({\
        name: e.name,\
        initiatorType: e.initiatorType || '',\
        duration: Math.round((e.duration || 0) * 100) / 100,\
        transferSize: e.transferSize || 0,\
        responseStatus: e.responseStatus || 0\
    }))";
    eval_in_session(client, &session_id, expr, false).await
}

/// Sends an arbitrary CDP command (`method` + `params`).
///
/// When `target` is `None`, sends the command at the browser level
/// (`session_id = None`). When `target` is `Some(prefix)` (including
/// `Some("")` for the default page target), resolves and attaches to that
/// target first.
pub async fn raw(
    client: &dyn CdpClient,
    target: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value> {
    match target {
        None => client
            .send(None, method, params)
            .await
            .with_context(|| format!("CDP `{method}` failed")),
        Some(prefix) => {
            let (_info, session_id) =
                attach_resolved(client, Some(prefix)).await?;
            client
                .send(Some(&session_id), method, params)
                .await
                .with_context(|| format!("CDP `{method}` failed"))
        }
    }
}

/// Formats CDP `Accessibility.getFullAXTree` JSON into a compact indented tree.
pub fn format_ax_tree(raw: &Value) -> String {
    crate::cdp::ax::format_ax_tree(raw)
}

/// Formats resource timing entries from [`net`] into a concise line-per-entry
/// summary.
pub fn format_net_entries(raw: &Value) -> String {
    crate::cdp::net::format_net_entries(raw)
}

async fn attach_resolved(
    client: &dyn CdpClient,
    target: Option<&str>,
) -> Result<(TargetInfo, String)> {
    let info = resolve_target(client, target).await?;
    let session_id = client
        .attach_target(&info.id)
        .await
        .with_context(|| format!("failed to attach to target `{}`", info.id))?;
    Ok((info, session_id))
}

async fn dispatch_click(
    client: &dyn CdpClient,
    session_id: &str,
    x: f64,
    y: f64,
) -> Result<()> {
    send_typed(
        client,
        Some(session_id),
        "Input.dispatchMouseEvent",
        &DispatchMouseEventParams {
            event_type: "mouseMoved",
            x,
            y,
            button: None,
            click_count: None,
        },
    )
    .await
    .context("Input.dispatchMouseEvent(mouseMoved) failed")?;
    send_typed(
        client,
        Some(session_id),
        "Input.dispatchMouseEvent",
        &DispatchMouseEventParams {
            event_type: "mousePressed",
            x,
            y,
            button: Some("left"),
            click_count: Some(1),
        },
    )
    .await
    .context("Input.dispatchMouseEvent(mousePressed) failed")?;
    send_typed(
        client,
        Some(session_id),
        "Input.dispatchMouseEvent",
        &DispatchMouseEventParams {
            event_type: "mouseReleased",
            x,
            y,
            button: Some("left"),
            click_count: Some(1),
        },
    )
    .await
    .context("Input.dispatchMouseEvent(mouseReleased) failed")?;
    Ok(())
}

async fn eval_in_session(
    client: &dyn CdpClient,
    session_id: &str,
    expression: &str,
    await_promise: bool,
) -> Result<Value> {
    let res = send_typed(
        client,
        Some(session_id),
        "Runtime.evaluate",
        &EvaluateParams {
            expression,
            return_by_value: true,
            await_promise,
        },
    )
    .await
    .context("Runtime.evaluate failed")?;

    let resp: EvalResponse = serde_json::from_value(res).unwrap_or_default();

    if let Some(exc) = resp.exception_details {
        let msg = exc
            .exception
            .and_then(|e| e.description)
            .or(exc.text)
            .unwrap_or_else(|| "JavaScript exception".to_owned());
        bail!("JS exception: {msg}");
    }

    let Some(result) = resp.result else {
        return Ok(Value::Null);
    };
    if let Some(val) = result.value {
        return Ok(val);
    }
    if result.value_type.as_deref() == Some("undefined") {
        return Ok(Value::Null);
    }
    if let Some(unserializable) = result.unserializable_value {
        return Ok(unserializable);
    }
    if let Some(desc) = result.description {
        return Ok(desc);
    }
    Ok(Value::Null)
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn f64_to_u32(v: Option<f64>) -> u32 {
    match v {
        Some(f) if f.is_finite() && f >= 0.0 && f <= f64::from(u32::MAX) => {
            f.round() as u32
        }
        _ => 0,
    }
}
