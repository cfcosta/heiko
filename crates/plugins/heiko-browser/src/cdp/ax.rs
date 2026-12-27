//! Formatter for CDP `Accessibility.getFullAXTree` snapshots.
//!
//! Converts raw CDP accessibility nodes into a compact, indented tree similar
//! to `chrome-cdp snap`: skips ignored and structural-noise nodes (while
//! preserving their visible descendants), retains roles, names, values, and
//! interactive states, and caps huge trees cleanly.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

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
    let nodes = match raw.get("nodes").and_then(Value::as_array) {
        Some(arr) => arr,
        None => match raw.as_array() {
            Some(arr) => arr,
            None => return String::new(),
        },
    };

    if nodes.is_empty() {
        return String::new();
    }

    let mut by_id: HashMap<&str, &Value> = HashMap::with_capacity(nodes.len());
    let mut referenced_children: HashSet<&str> = HashSet::new();

    for node in nodes {
        if let Some(id) = node.get("nodeId").and_then(Value::as_str) {
            by_id.insert(id, node);
        }
        if let Some(children) = node.get("childIds").and_then(Value::as_array) {
            for cid in children.iter().filter_map(Value::as_str) {
                referenced_children.insert(cid);
            }
        }
    }

    // Roots are nodes never referenced as another node's child, preserving input order.
    let mut roots: Vec<&str> = nodes
        .iter()
        .filter_map(|n| n.get("nodeId").and_then(Value::as_str))
        .filter(|id| !referenced_children.contains(id))
        .collect();

    if roots.is_empty()
        && let Some(first_id) = nodes[0].get("nodeId").and_then(Value::as_str)
    {
        roots.push(first_id);
    }

    let mut lines = Vec::new();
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

    lines.join("\n")
}

#[allow(clippy::too_many_arguments)]
fn walk<'a>(
    node_id: &'a str,
    depth: usize,
    parent_name: Option<&str>,
    by_id: &HashMap<&'a str, &'a Value>,
    visited: &mut HashSet<&'a str>,
    lines: &mut Vec<String>,
    max_lines: usize,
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
    let role = ax_str(node.get("role")).unwrap_or_default();
    let name = ax_str(node.get("name"))
        .map(collapse_whitespace)
        .filter(|s| !s.is_empty());
    let value = ax_str(node.get("value"))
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
        lines.push(render_line(
            depth,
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

    if let Some(children) = node.get("childIds").and_then(Value::as_array) {
        for cid in children.iter().filter_map(Value::as_str) {
            walk(
                cid,
                next_depth,
                child_parent_name,
                by_id,
                visited,
                lines,
                max_lines,
                truncated,
            );
            if *truncated {
                return;
            }
        }
    }
}

fn ax_str(field: Option<&Value>) -> Option<&str> {
    let field = field?;
    if let Some(s) = field.as_str() {
        return Some(s);
    }
    field.get("value").and_then(Value::as_str)
}

fn collect_states(node: &Value) -> Vec<String> {
    let Some(props) = node.get("properties").and_then(Value::as_array) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for prop in props {
        let Some(prop_name) = prop.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(val) = prop.get("value").and_then(|v| v.get("value")) else {
            continue;
        };

        match prop_name {
            "focused" | "disabled" | "selected" | "required" | "readonly"
            | "multiselectable" | "modal" => {
                if val.as_bool() == Some(true) {
                    out.push(prop_name.to_string());
                }
            }
            "expanded" => match val.as_bool() {
                Some(true) => out.push("expanded".to_string()),
                Some(false) => out.push("collapsed".to_string()),
                None => {}
            },
            "checked" | "pressed" => match val {
                Value::Bool(true) => out.push(prop_name.to_string()),
                Value::String(s) if s == "true" => {
                    out.push(prop_name.to_string())
                }
                Value::String(s) if s == "mixed" => {
                    out.push(format!("{prop_name}=mixed"))
                }
                _ => {}
            },
            "level" => {
                if let Some(n) = val.as_i64() {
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
    role: &str,
    name: Option<&str>,
    value: Option<&str>,
    states: &[String],
) -> String {
    let mut line = String::new();
    for _ in 0..depth {
        line.push_str("  ");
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
