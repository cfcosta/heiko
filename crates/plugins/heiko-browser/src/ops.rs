//! High-level `chrome-cdp`-parity browser operations over [`crate::backend::CdpClient`].

use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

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

/// Maximum number of lines emitted by [`format_ax_tree`] before truncating.
const MAX_AX_LINES: usize = 500;
/// Maximum byte length emitted by [`format_ax_tree`] before truncating.
const MAX_AX_BYTES: usize = 32 * 1024;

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

/// Opens a new browser tab at `url` (defaults to `"about:blank"` when omitted
/// or empty) and returns its target ID.
pub async fn open(client: &dyn CdpClient, url: Option<&str>) -> Result<String> {
    let target_url = url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or("about:blank");
    let res = client
        .send(None, "Target.createTarget", json!({ "url": target_url }))
        .await
        .context("Target.createTarget failed")?;
    let target_id = res
        .get("targetId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow!("Target.createTarget response missing targetId")
        })?
        .to_owned();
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
    let res = client
        .send(None, "Target.closeTarget", json!({ "targetId": info.id }))
        .await
        .with_context(|| {
            format!("Target.closeTarget failed for {}", info.id)
        })?;
    if res.get("success").and_then(Value::as_bool) == Some(false) {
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
    let res = client
        .send(Some(&session_id), "Page.navigate", json!({ "url": url }))
        .await
        .with_context(|| format!("Page.navigate to `{url}` failed"))?;
    if let Some(err_text) = res
        .get("errorText")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    {
        bail!("navigation to `{url}` failed: {err_text}");
    }
    let frame_id = res
        .get("frameId")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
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
            let state = val.get("state").and_then(Value::as_str);
            let href = val.get("href").and_then(Value::as_str);
            let still_blank = href == Some("about:blank");
            let ready = matches!(state, Some("interactive" | "complete"));
            // Fake clients in unit tests return non-object/empty values;
            // exit immediately unless we see a real in-progress load.
            if state.is_none() || (ready && !still_blank) {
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
    client
        .send(Some(&session_id), "Accessibility.enable", json!({}))
        .await
        .context("Accessibility.enable failed")?;
    let raw = client
        .send(Some(&session_id), "Accessibility.getFullAXTree", json!({}))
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
    client
        .send(Some(&session_id), "Accessibility.enable", json!({}))
        .await
        .context("Accessibility.enable failed")?;
    let raw = client
        .send(Some(&session_id), "Accessibility.getFullAXTree", json!({}))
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

    let _ = client
        .send(
            Some(&session_id),
            "DOM.scrollIntoViewIfNeeded",
            json!({ "backendNodeId": backend_node_id }),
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
    let res = client
        .send(
            Some(&session_id),
            "DOM.getOuterHTML",
            json!({ "backendNodeId": backend_node_id }),
        )
        .await
        .with_context(|| format!("DOM.getOuterHTML failed for `{ref_id}`"))?;
    res.get("outerHTML")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("DOM.getOuterHTML missing outerHTML"))
}

async fn resolve_node_center(
    client: &dyn CdpClient,
    session_id: &str,
    backend_node_id: i64,
) -> Result<(f64, f64)> {
    if let Ok(box_res) = client
        .send(
            Some(session_id),
            "DOM.getBoxModel",
            json!({ "backendNodeId": backend_node_id }),
        )
        .await
        && let Some(coords) = box_res
            .get("model")
            .and_then(|m| m.get("content").or_else(|| m.get("border")))
            .and_then(Value::as_array)
        && coords.len() >= 8
    {
        let xs: Vec<f64> = [0, 2, 4, 6]
            .into_iter()
            .filter_map(|i| coords[i].as_f64())
            .collect();
        let ys: Vec<f64> = [1, 3, 5, 7]
            .into_iter()
            .filter_map(|i| coords[i].as_f64())
            .collect();
        if xs.len() == 4 && ys.len() == 4 {
            let cx = xs.iter().sum::<f64>() / 4.0;
            let cy = ys.iter().sum::<f64>() / 4.0;
            if cx.is_finite() && cy.is_finite() {
                return Ok((cx, cy));
            }
        }
    }

    // Fallback: resolve to RemoteObject and read getBoundingClientRect().
    let resolved = client
        .send(
            Some(session_id),
            "DOM.resolveNode",
            json!({ "backendNodeId": backend_node_id }),
        )
        .await
        .context("DOM.resolveNode failed")?;
    let object_id = resolved
        .get("object")
        .and_then(|o| o.get("objectId"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("DOM.resolveNode missing objectId"))?;
    let call_res = client
        .send(
            Some(session_id),
            "Runtime.callFunctionOn",
            json!({
                "objectId": object_id,
                "functionDeclaration": "function() { this.scrollIntoView({ block: 'center', inline: 'center' }); const r = this.getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; }",
                "returnByValue": true
            }),
        )
        .await
        .context("Runtime.callFunctionOn failed")?;
    let val = call_res
        .get("result")
        .and_then(|r| r.get("value"))
        .ok_or_else(|| anyhow!("Runtime.callFunctionOn missing value"))?;
    let x = val
        .get("x")
        .and_then(Value::as_f64)
        .ok_or_else(|| anyhow!("bounding rect missing x"))?;
    let y = val
        .get("y")
        .and_then(Value::as_f64)
        .ok_or_else(|| anyhow!("bounding rect missing y"))?;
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
    let mut params = json!({ "format": "png" });
    if full_page {
        params["captureBeyondViewport"] = json!(true);
    }
    let shot_res = client
        .send(Some(&session_id), "Page.captureScreenshot", params)
        .await
        .context("Page.captureScreenshot failed")?;
    let png_base64 = shot_res
        .get("data")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Page.captureScreenshot response missing data"))?
        .to_owned();

    let metrics_val = eval_in_session(
        client,
        &session_id,
        "({ width: window.innerWidth, height: window.innerHeight, dpr: window.devicePixelRatio || 1 })",
        false,
    )
    .await
    .unwrap_or_else(|_| json!({}));

    let width = json_u32(&metrics_val, "width").unwrap_or(0);
    let height = json_u32(&metrics_val, "height").unwrap_or(0);
    let dpr = metrics_val
        .get("dpr")
        .and_then(Value::as_f64)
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
    if let Some(err) = val.get("error").and_then(Value::as_str) {
        bail!("click `{selector}` failed: {err}");
    }
    let x = val.get("x").and_then(Value::as_f64).ok_or_else(|| {
        anyhow!("click `{selector}` did not return x coordinate")
    })?;
    let y = val.get("y").and_then(Value::as_f64).ok_or_else(|| {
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
    client
        .send(
            Some(&session_id),
            "Input.insertText",
            json!({ "text": text }),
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
    let Some(nodes) = raw.get("nodes").and_then(Value::as_array) else {
        return String::new();
    };
    if nodes.is_empty() {
        return String::new();
    }

    let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(nodes.len());
    let mut referenced: HashSet<&str> = HashSet::with_capacity(nodes.len());

    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, node);
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            for child in children {
                if let Some(cid) = child.as_str() {
                    referenced.insert(cid);
                }
            }
        }
    }

    let mut roots: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.get("nodeId").and_then(Value::as_str))
        .filter(|id| !referenced.contains(id))
        .collect();
    if roots.is_empty()
        && let Some(first_id) = nodes[0].get("nodeId").and_then(Value::as_str)
    {
        roots.push(first_id);
    }

    let mut out = String::new();
    let mut lines = 0usize;
    let mut visited: HashSet<&str> = HashSet::with_capacity(nodes.len());
    let mut truncated = false;

    for root in roots {
        walk_ax_node(
            root,
            0,
            &by_id,
            &mut visited,
            &mut out,
            &mut lines,
            &mut truncated,
        );
        if truncated {
            break;
        }
    }

    if truncated {
        out.push_str("... (truncated)\n");
    }

    out.trim_end().to_owned()
}

/// Formats resource timing entries from [`net`] into a concise line-per-entry
/// summary.
pub fn format_net_entries(raw: &Value) -> String {
    let Some(entries) = raw.as_array() else {
        return String::new();
    };
    if entries.is_empty() {
        return "No network resource entries recorded.".to_owned();
    }

    let mut lines = Vec::with_capacity(entries.len());
    for entry in entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("<unknown>");
        let kind = entry
            .get("initiatorType")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("other");
        let status = entry
            .get("responseStatus")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let duration =
            entry.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
        let size = entry
            .get("transferSize")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        let status_part = if status > 0 {
            format!(" {status}")
        } else {
            String::new()
        };
        lines.push(format!(
            "[{kind}]{status_part} {duration:.1}ms {size}B {name}"
        ));
    }
    lines.join("\n")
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
    client
        .send(
            Some(session_id),
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseMoved", "x": x, "y": y }),
        )
        .await
        .context("Input.dispatchMouseEvent(mouseMoved) failed")?;
    client
        .send(
            Some(session_id),
            "Input.dispatchMouseEvent",
            json!({
                "type": "mousePressed",
                "x": x,
                "y": y,
                "button": "left",
                "clickCount": 1
            }),
        )
        .await
        .context("Input.dispatchMouseEvent(mousePressed) failed")?;
    client
        .send(
            Some(session_id),
            "Input.dispatchMouseEvent",
            json!({
                "type": "mouseReleased",
                "x": x,
                "y": y,
                "button": "left",
                "clickCount": 1
            }),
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
    let res = client
        .send(
            Some(session_id),
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": await_promise,
            }),
        )
        .await
        .context("Runtime.evaluate failed")?;

    if let Some(exc) = res.get("exceptionDetails") {
        let msg = exc
            .pointer("/exception/description")
            .and_then(Value::as_str)
            .or_else(|| exc.get("text").and_then(Value::as_str))
            .unwrap_or("JavaScript exception");
        bail!("JS exception: {msg}");
    }

    let Some(result) = res.get("result") else {
        return Ok(Value::Null);
    };
    if let Some(val) = result.get("value") {
        return Ok(val.clone());
    }
    if result.get("type").and_then(Value::as_str) == Some("undefined") {
        return Ok(Value::Null);
    }
    if let Some(unserializable) = result.get("unserializableValue") {
        return Ok(unserializable.clone());
    }
    if let Some(desc) = result.get("description") {
        return Ok(desc.clone());
    }
    Ok(Value::Null)
}

fn walk_ax_node<'a>(
    node_id: &'a str,
    depth: usize,
    by_id: &HashMap<&'a str, &'a Value>,
    visited: &mut HashSet<&'a str>,
    out: &mut String,
    lines: &mut usize,
    truncated: &mut bool,
) {
    if *truncated || !visited.insert(node_id) {
        return;
    }
    let Some(node) = by_id.get(node_id).copied() else {
        return;
    };

    let ignored = node
        .get("ignored")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let role = ax_str(node.get("role")).unwrap_or("");
    let name = ax_str(node.get("name")).unwrap_or("").trim();
    let value = ax_str(node.get("value")).unwrap_or("").trim();

    let is_noise_role = matches!(
        role,
        "" | "none" | "generic" | "GenericContainer" | "InlineTextBox"
    ) || (role == "StaticText" && name.is_empty());

    let next_depth = if !ignored && !is_noise_role {
        if *lines >= MAX_AX_LINES || out.len() >= MAX_AX_BYTES {
            *truncated = true;
            return;
        }
        for _ in 0..depth {
            out.push_str("  ");
        }
        out.push_str(role);
        if !name.is_empty() {
            out.push_str(" \"");
            out.push_str(&collapse_ws(name));
            out.push('"');
        }
        if !value.is_empty() {
            out.push_str(" value=\"");
            out.push_str(&collapse_ws(value));
            out.push('"');
        }
        append_ax_properties(node, out);
        out.push('\n');
        *lines += 1;
        depth + 1
    } else {
        depth
    };

    if let Some(children) = node.get("childIds").and_then(Value::as_array) {
        for child in children {
            if let Some(cid) = child.as_str() {
                walk_ax_node(
                    cid, next_depth, by_id, visited, out, lines, truncated,
                );
                if *truncated {
                    return;
                }
            }
        }
    }
}

fn ax_str(field: Option<&Value>) -> Option<&str> {
    field?.get("value")?.as_str()
}

fn append_ax_properties(node: &Value, out: &mut String) {
    let Some(props) = node.get("properties").and_then(Value::as_array) else {
        return;
    };
    for prop in props {
        let Some(key) = prop.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(val) = prop.pointer("/value/value") else {
            continue;
        };
        match key {
            "disabled" | "focused" | "selected" | "required" | "readonly" => {
                if val.as_bool() == Some(true) {
                    out.push(' ');
                    out.push_str(key);
                }
            }
            "checked" | "expanded" => match val {
                Value::Bool(true) => {
                    out.push(' ');
                    out.push_str(key);
                }
                Value::String(s) if s != "false" && !s.is_empty() => {
                    out.push(' ');
                    out.push_str(key);
                    out.push('=');
                    out.push_str(s);
                }
                _ => {}
            },
            "level" => {
                if let Some(n) = val.as_u64() {
                    out.push_str(&format!(" level={n}"));
                }
            }
            _ => {}
        }
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn short_id(id: &str) -> &str {
    id.get(..8).unwrap_or(id)
}

fn json_u32(obj: &Value, key: &str) -> Option<u32> {
    let v = obj.get(key)?;
    if let Some(u) = v.as_u64() {
        u32::try_from(u).ok()
    } else if let Some(f) = v.as_f64() {
        if f.is_finite() && f >= 0.0 {
            Some(f.round() as u32)
        } else {
            None
        }
    } else {
        None
    }
}
