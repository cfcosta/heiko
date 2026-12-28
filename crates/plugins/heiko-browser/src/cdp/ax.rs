//! Formatter for CDP `Accessibility.getFullAXTree` snapshots.
//!
//! Converts raw CDP accessibility nodes into a compact, indented tree similar
//! to `chrome-cdp snap`: skips ignored and structural-noise nodes (while
//! preserving their visible descendants), retains roles, names, values, and
//! interactive states, and caps huge trees cleanly.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A single interactive/addressable node captured in an indexed AX snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AxRef {
    /// Short reference ID shown in the snapshot (e.g. `"e1"`, `"e2"`).
    pub id: String,
    /// CDP `backendDOMNodeId` used for direct DOM resolution (`DOM.getBoxModel`,
    /// `DOM.scrollIntoViewIfNeeded`, `DOM.getOuterHTML`).
    pub backend_node_id: i64,
    /// Accessibility role (e.g. `"button"`, `"textbox"`, `"link"`).
    pub role: String,
    /// Accessible name, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Current value, if present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// Interactive states (e.g. `focused`, `disabled`, `checked`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub states: Vec<String>,
}

impl AxRef {
    /// Compact one-line description suitable for display or decider choice criteria.
    pub fn describe(&self) -> String {
        render_line(
            0,
            None,
            &self.role,
            self.name.as_deref(),
            self.value.as_deref(),
            &self.states,
        )
    }
}

/// An indexed accessibility tree snapshot with `[ref=eN]` annotations and the
/// corresponding ref-to-`backendDOMNodeId` table.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AxSnapshot {
    pub tree: String,
    pub refs: Vec<AxRef>,
}

/// Default maximum number of output lines before truncating a large AX tree.
pub const DEFAULT_MAX_LINES: usize = 500;

/// Maximum characters kept for a single node's name or value before elision.
const MAX_TEXT_LEN: usize = 200;

/// Structural roles that add indentation noise when they carry no name, value,
/// or interactive state. Their children are hoisted without extra indentation.
const NOISE_ROLES: &[&str] = &[
    "none",
    "generic",
    "GenericContainer",
    "InlineTextBox",
    "LineBreak",
    "LayoutTable",
    "LayoutTableRow",
    "LayoutTableCell",
    "Ignored",
    "Unknown",
    "paragraph",
    "Section",
    "div",
];

/// Formats a CDP `Accessibility.getFullAXTree` result into a compact, indented
/// accessibility tree using [`DEFAULT_MAX_LINES`].
pub fn format_ax_tree(raw: &Value) -> String {
    format_ax_tree_with_limit(raw, DEFAULT_MAX_LINES)
}

/// Formats a CDP `Accessibility.getFullAXTree` result with an explicit line cap.
pub fn format_ax_tree_with_limit(raw: &Value, max_lines: usize) -> String {
    format_ax_tree_impl(raw, max_lines, false).tree
}

/// Formats a CDP `Accessibility.getFullAXTree` result with `[ref=eN]` tags on
/// addressable DOM nodes and returns both the formatted tree and the ref table.
pub fn format_ax_tree_indexed(raw: &Value) -> AxSnapshot {
    format_ax_tree_indexed_with_limit(raw, DEFAULT_MAX_LINES)
}

/// Indexed AX tree formatter with an explicit line cap.
pub fn format_ax_tree_indexed_with_limit(
    raw: &Value,
    max_lines: usize,
) -> AxSnapshot {
    format_ax_tree_impl(raw, max_lines, true)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AxTreeInput {
    Wrapped(AxTreeResponse),
    Array(Vec<AxNode>),
}

#[derive(Deserialize)]
struct AxTreeResponse {
    nodes: Vec<AxNode>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AxNode {
    #[serde(default)]
    node_id: Option<String>,
    #[serde(default)]
    ignored: bool,
    #[serde(default)]
    role: Option<AxFieldValue>,
    #[serde(default)]
    name: Option<AxFieldValue>,
    #[serde(default)]
    value: Option<AxFieldValue>,
    #[serde(rename = "backendDOMNodeId", default)]
    backend_dom_node_id: Option<i64>,
    #[serde(default)]
    child_ids: Vec<String>,
    #[serde(default)]
    properties: Vec<AxProperty>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AxFieldValue {
    Plain(String),
    Wrapped(AxValue),
    Other(#[allow(dead_code)] Value),
}

impl AxFieldValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Plain(s) => Some(s.as_str()),
            Self::Wrapped(AxValue {
                value: Some(AxScalar::Str(s)),
            }) => Some(s.as_str()),
            Self::Wrapped(_) | Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
struct AxValue {
    #[serde(default)]
    value: Option<AxScalar>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum AxScalar {
    Bool(bool),
    Int(i64),
    Str(String),
    Other(#[allow(dead_code)] Value),
}

#[derive(Deserialize)]
struct AxProperty {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    value: Option<AxValue>,
}

fn format_ax_tree_impl(
    raw: &Value,
    max_lines: usize,
    assign_refs: bool,
) -> AxSnapshot {
    let Ok(input) = AxTreeInput::deserialize(raw) else {
        return AxSnapshot::default();
    };
    let nodes = match input {
        AxTreeInput::Wrapped(resp) => resp.nodes,
        AxTreeInput::Array(nodes) => nodes,
    };

    if nodes.is_empty() {
        return AxSnapshot::default();
    }

    let mut by_id: HashMap<&str, &AxNode> = HashMap::with_capacity(nodes.len());
    let mut referenced_children: HashSet<&str> = HashSet::new();

    for node in &nodes {
        if let Some(id) = node.node_id.as_deref() {
            by_id.insert(id, node);
        }
        for cid in &node.child_ids {
            referenced_children.insert(cid.as_str());
        }
    }

    // Roots are nodes never referenced as another node's child, preserving input order.
    let mut roots: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.node_id.as_deref())
        .filter(|id| !referenced_children.contains(id))
        .collect();

    if roots.is_empty()
        && let Some(first_id) = nodes[0].node_id.as_deref()
    {
        roots.push(first_id);
    }

    let mut lines = Vec::new();
    let mut refs = Vec::new();
    let mut visited = HashSet::new();
    let mut truncated = false;

    for root_id in roots {
        walk(
            root_id,
            0,
            None,
            &by_id,
            &mut visited,
            &mut lines,
            assign_refs.then_some(&mut refs),
            max_lines,
            &mut truncated,
        );
        if truncated {
            break;
        }
    }

    if truncated {
        lines.push(format!(
            "... (truncated after {} lines; {} total AX nodes)",
            max_lines,
            nodes.len()
        ));
    }

    AxSnapshot {
        tree: lines.join("\n"),
        refs,
    }
}

fn is_ref_eligible(role: &str) -> bool {
    !matches!(
        role,
        "RootWebArea" | "WebArea" | "StaticText" | "InlineTextBox"
    )
}

#[allow(clippy::too_many_arguments)]
fn walk<'a>(
    node_id: &'a str,
    depth: usize,
    parent_name: Option<&str>,
    by_id: &HashMap<&'a str, &'a AxNode>,
    visited: &mut HashSet<&'a str>,
    lines: &mut Vec<String>,
    mut refs: Option<&mut Vec<AxRef>>,
    max_lines: usize,
    truncated: &mut bool,
) {
    if *truncated || !visited.insert(node_id) {
        return;
    }

    let Some(node) = by_id.get(node_id).copied() else {
        return;
    };

    let ignored = node.ignored;
    let role = node
        .role
        .as_ref()
        .and_then(AxFieldValue::as_str)
        .unwrap_or_default();
    let name = node
        .name
        .as_ref()
        .and_then(AxFieldValue::as_str)
        .map(collapse_whitespace)
        .filter(|s| !s.is_empty());
    let value = node
        .value
        .as_ref()
        .and_then(AxFieldValue::as_str)
        .map(collapse_whitespace)
        .filter(|s| !s.is_empty());
    let states = collect_states(node);

    // Skip StaticText nodes that merely repeat their parent's accessible name.
    let redundant_text = role == "StaticText"
        && value.is_none()
        && states.is_empty()
        && name.as_deref().is_some()
        && name.as_deref() == parent_name;

    let is_noise = ignored
        || redundant_text
        || role.is_empty()
        || (NOISE_ROLES.contains(&role)
            && name.is_none()
            && value.is_none()
            && states.is_empty());

    let next_depth = if is_noise {
        depth
    } else {
        if lines.len() >= max_lines {
            *truncated = true;
            return;
        }
        let assigned_ref = if let (Some(ref_vec), Some(backend_node_id)) =
            (refs.as_deref_mut(), node.backend_dom_node_id)
            && is_ref_eligible(role)
        {
            let id = format!("e{}", ref_vec.len() + 1);
            ref_vec.push(AxRef {
                id: id.clone(),
                backend_node_id,
                role: role.to_owned(),
                name: name.clone(),
                value: value.clone(),
                states: states.clone(),
            });
            Some(id)
        } else {
            None
        };
        lines.push(render_line(
            depth,
            assigned_ref.as_deref(),
            role,
            name.as_deref(),
            value.as_deref(),
            &states,
        ));
        depth + 1
    };

    let child_parent_name = if is_noise {
        parent_name
    } else {
        name.as_deref()
    };

    for cid in &node.child_ids {
        walk(
            cid.as_str(),
            next_depth,
            child_parent_name,
            by_id,
            visited,
            lines,
            refs.as_deref_mut(),
            max_lines,
            truncated,
        );
        if *truncated {
            return;
        }
    }
}

fn collect_states(node: &AxNode) -> Vec<String> {
    let mut out = Vec::new();
    for prop in &node.properties {
        let Some(prop_name) = prop.name.as_deref() else {
            continue;
        };
        let Some(val) = prop.value.as_ref().and_then(|v| v.value.as_ref())
        else {
            continue;
        };

        match prop_name {
            "focused" | "disabled" | "selected" | "required" | "readonly"
            | "multiselectable" | "modal" => {
                if matches!(val, AxScalar::Bool(true)) {
                    out.push(prop_name.to_string());
                }
            }
            "expanded" => match val {
                AxScalar::Bool(true) => out.push("expanded".to_string()),
                AxScalar::Bool(false) => out.push("collapsed".to_string()),
                _ => {}
            },
            "checked" | "pressed" => match val {
                AxScalar::Bool(true) => out.push(prop_name.to_string()),
                AxScalar::Str(s) if s == "true" => {
                    out.push(prop_name.to_string())
                }
                AxScalar::Str(s) if s == "mixed" => {
                    out.push(format!("{prop_name}=mixed"))
                }
                _ => {}
            },
            "level" => {
                if let AxScalar::Int(n) = val {
                    out.push(format!("level={n}"));
                }
            }
            _ => {}
        }
    }
    out
}

fn render_line(
    depth: usize,
    ref_id: Option<&str>,
    role: &str,
    name: Option<&str>,
    value: Option<&str>,
    states: &[String],
) -> String {
    let mut line = String::new();
    for _ in 0..depth {
        line.push_str("  ");
    }
    if let Some(id) = ref_id {
        line.push_str("[ref=");
        line.push_str(id);
        line.push_str("] ");
    }
    line.push_str(role);

    if let Some(n) = name {
        line.push_str(" \"");
        line.push_str(&truncate_text(n, MAX_TEXT_LEN));
        line.push('"');
    }

    if let Some(v) = value {
        line.push_str(" val=\"");
        line.push_str(&truncate_text(v, MAX_TEXT_LEN));
        line.push('"');
    }

    if !states.is_empty() {
        line.push_str(" [");
        line.push_str(&states.join(", "));
        line.push(']');
    }

    line
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_text(s: &str, max_chars: usize) -> String {
    let escaped = s.replace('"', "\\\"");
    let mut chars = escaped.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn formats_tree_skipping_ignored_and_noise_while_hoisting_children() {
        let raw = json!({
            "nodes": [
                {
                    "nodeId": "1",
                    "ignored": false,
                    "role": { "type": "role", "value": "RootWebArea" },
                    "name": { "type": "computedString", "value": "Login Page" },
                    "childIds": ["2", "5"]
                },
                {
                    "nodeId": "2",
                    "ignored": true,
                    "role": { "type": "role", "value": "generic" },
                    "childIds": ["3"]
                },
                {
                    "nodeId": "3",
                    "ignored": false,
                    "role": { "type": "role", "value": "textbox" },
                    "name": { "type": "computedString", "value": "Email" },
                    "value": { "type": "string", "value": "alice@example.com" },
                    "properties": [
                        { "name": "focused", "value": { "type": "boolean", "value": true } },
                        { "name": "required", "value": { "type": "boolean", "value": true } }
                    ],
                    "childIds": []
                },
                {
                    "nodeId": "5",
                    "ignored": false,
                    "role": { "type": "role", "value": "generic" },
                    "childIds": ["6", "7"]
                },
                {
                    "nodeId": "6",
                    "ignored": false,
                    "role": { "type": "role", "value": "checkbox" },
                    "name": { "type": "computedString", "value": "Remember me" },
                    "properties": [
                        { "name": "checked", "value": { "type": "tristate", "value": "true" } },
                        { "name": "disabled", "value": { "type": "boolean", "value": true } }
                    ],
                    "childIds": []
                },
                {
                    "nodeId": "7",
                    "ignored": false,
                    "role": { "type": "role", "value": "button" },
                    "name": { "type": "computedString", "value": "Sign in" },
                    "childIds": ["8"]
                },
                {
                    "nodeId": "8",
                    "ignored": false,
                    "role": { "type": "role", "value": "StaticText" },
                    "name": { "type": "computedString", "value": "Sign in" },
                    "childIds": []
                }
            ]
        });

        let formatted = format_ax_tree(&raw);
        let expected = [
            r#"RootWebArea "Login Page""#,
            r#"  textbox "Email" val="alice@example.com" [focused, required]"#,
            r#"  checkbox "Remember me" [checked, disabled]"#,
            r#"  button "Sign in""#,
        ]
        .join("\n");
        assert_eq!(formatted, expected);
    }

    #[test]
    fn caps_huge_trees_and_handles_cycles_safely() {
        let mut nodes = vec![json!({
            "nodeId": "root",
            "ignored": false,
            "role": { "value": "RootWebArea" },
            "name": { "value": "Big" },
            "childIds": ["1", "2", "3", "4", "5"]
        })];
        for i in 1..=5 {
            nodes.push(json!({
                "nodeId": i.to_string(),
                "ignored": false,
                "role": { "value": "button" },
                "name": { "value": format!("Btn {i}") },
                // Cycle back to root to verify visited guard.
                "childIds": ["root"]
            }));
        }

        let formatted =
            format_ax_tree_with_limit(&json!({ "nodes": nodes }), 3);
        let lines: Vec<&str> = formatted.lines().collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0], r#"RootWebArea "Big""#);
        assert_eq!(lines[1], r#"  button "Btn 1""#);
        assert_eq!(lines[2], r#"  button "Btn 2""#);
        assert!(lines[3].contains("truncated after 3 lines; 6 total AX nodes"));
    }

    #[test]
    fn empty_or_invalid_input_returns_empty_string() {
        assert_eq!(format_ax_tree(&json!({ "nodes": [] })), "");
        assert_eq!(format_ax_tree(&json!({})), "");
        assert_eq!(format_ax_tree(&Value::Null), "");
    }
}
