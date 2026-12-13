//! An MCP tool's step (ADR 0064): `server · tool` for its subject, the
//! tool's hints as stamps in its receipt, and for its body what it
//! returned, as structured JSON when the server gave some, else as
//! text; before it returns, what it sent.

use heiko_ui_plugin::{
    CallData,
    ViewCx,
    points::AtCard,
    step::{Body, Receipt, Step},
    tree::{KeyValue, Tone},
};
use serde_json::Value;

pub use super::model::{Shown, shown};
use super::{McpUi, model::hints};

/// The step of a call to an MCP tool: any tool named `mcp__…`.
pub fn card(at: &AtCard, view: &mut ViewCx<'_, McpUi>) -> Option<Step> {
    if !at.tool.starts_with("mcp__") {
        return None;
    }
    let servers = view.project(at.run.project.as_str()).unwrap_or(view.data);
    let listed = servers.tool(&at.tool).map(|(server, tool)| {
        (server.name.clone(), tool.tool.clone(), tool.annotations)
    });
    let shown = shown(&at.data, listed);
    let subject = match (&shown.server, &shown.tool) {
        (Some(server), Some(tool)) => Some(format!("{server} · {tool}")),
        (server, tool) => server.clone().or_else(|| tool.clone()),
    };
    Some(Step {
        subject,
        receipt: hints(&shown.annotations).into_iter().map(hint).collect(),
        failed: shown.failed.clone(),
        body: body(&at.data, &shown),
        kind: Some(heiko_ui_data::theme::ToolKind::Reach),
        ..Step::default()
    })
}

/// A hint's stamp: destructive in red, read-only in green.
fn hint(hint: &'static str) -> Receipt {
    Receipt::stamp(
        hint,
        match hint {
            "destructive" => Tone::Bad,
            "read-only" => Tone::Good,
            _ => Tone::Neutral,
        },
    )
}

/// What the call returned, or has said so far; before it, what it sent,
/// each argument by its name.
pub fn body(data: &CallData, shown: &Shown) -> Option<Body> {
    if let Some(structured) = &shown.structured {
        return Some(Body::Code {
            lang: Some("json".into()),
            text: structured.clone(),
            first_line: None,
        });
    }
    if let Some(text) = &shown.text {
        return Some(Body::Code {
            lang: None,
            text: text.clone(),
            first_line: None,
        });
    }
    if data.result.is_none()
        && let Some(partial) = &data.partial
    {
        return Some(Body::output(
            partial.lines().map(str::to_owned).collect(),
        ));
    }
    let pairs: Vec<KeyValue> = data
        .args
        .as_object()?
        .iter()
        .map(|(key, value)| KeyValue {
            key: key.clone(),
            value: match value {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            },
        })
        .collect();
    (!pairs.is_empty()).then_some(Body::Record { pairs })
}
