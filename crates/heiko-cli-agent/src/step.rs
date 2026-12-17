//! First-class Spine [`Step`] presenters (ADR 0060 / ADR 0064) for external
//! CLI tools emitted by Claude Code and Antigravity CLI.

use heiko_ui_data::theme::ToolKind;
use heiko_ui_plugin::{
    CallData,
    step::{Body, Name, Receipt, Step},
    tree::{KeyValue, Tone},
};
use serde_json::Value;

/// Builds a Spine [`Step`] for a Claude Code tool call (`Read`, `Edit`,
/// `Write`, `Bash`, `Grep`, `Glob`, `WebFetch`, `WebSearch`, `Agent`, etc.).
/// Returns `None` if `tool` is not a Claude Code tool.
pub fn claude_code_step(tool: &str, data: &CallData) -> Option<Step> {
    match tool {
        "Read" => Some(read_step(data, &["file_path", "path"], &["offset"])),
        "Edit" => Some(edit_step(
            data,
            &["file_path", "path"],
            "old_string",
            "new_string",
        )),
        "Write" => Some(write_step(data, &["file_path", "path"], &["content"])),
        "Bash" | "PowerShell" => {
            Some(command_step(data, &["command", "cmd"], &["description"]))
        }
        "Grep" => Some(search_step(data, &["pattern"], &["path"])),
        "Glob" => Some(names_step(
            ToolKind::Search,
            data,
            &["pattern"],
            &["path"],
            "file",
        )),
        "WebFetch" | "WebSearch" => Some(reach_step(data, &["url", "query"])),
        "Agent" | "Task" => Some(people_step(
            data,
            &["description", "subagent_type", "prompt"],
        )),
        "AskUserQuestion" => Some(ask_step(data)),
        "TodoWrite" => Some(todo_step(data)),
        "NotebookEdit" => {
            Some(write_step(data, &["notebook_path"], &["new_source"]))
        }
        "Skill" => {
            Some(simple_output_step(ToolKind::Look, data, &["skill", "name"]))
        }
        name if name.starts_with("mcp__") => Some(mcp_step(name, data)),
        _ => None,
    }
}

/// Builds a Spine [`Step`] for an Antigravity (`agy`) CLI tool call
/// (`read_file`, `view_file`, `edit_file`, `replace_file_content`,
/// `multi_replace_file_content`, `write_file`, `write_to_file`, `run_command`,
/// `grep_search`, `find_by_name`, `list_dir`, `search_web`, `invoke_subagent`,
/// etc.). Returns `None` if `tool` is not an Antigravity tool.
pub fn antigravity_step(tool: &str, data: &CallData) -> Option<Step> {
    match tool {
        "read_file" | "view_file" => Some(read_step(
            data,
            &["Path", "AbsolutePath", "file_path", "path"],
            &["StartLine", "offset"],
        )),
        "edit_file" | "replace_file_content" => Some(edit_step(
            data,
            &["Path", "TargetFile", "file_path", "path"],
            if data.args.get("Target").is_some() {
                "Target"
            } else {
                "TargetContent"
            },
            if data.args.get("Replacement").is_some() {
                "Replacement"
            } else {
                "ReplacementContent"
            },
        )),
        "multi_replace_file_content" | "sed_file" => {
            Some(multi_edit_step(data))
        }
        "write_file" | "write_to_file" => Some(write_step(
            data,
            &["Path", "TargetFile", "file_path", "path"],
            &["Content", "CodeContent", "content"],
        )),
        "run_command" => Some(command_step(
            data,
            &["CommandLine", "command", "cmd"],
            &["toolSummary"],
        )),
        "send_command_input" | "command_status" | "manage_task" => {
            Some(command_step(data, &["TaskId", "CommandId", "Action"], &[]))
        }
        "grep_search" => Some(search_step(
            data,
            &["Query", "pattern"],
            &["SearchPath", "path"],
        )),
        "find_by_name" => Some(names_step(
            ToolKind::Search,
            data,
            &["Pattern", "pattern"],
            &["SearchDirectory", "path"],
            "file",
        )),
        "list_dir" => Some(names_step(
            ToolKind::Look,
            data,
            &["DirectoryPath", "path"],
            &[],
            "entry",
        )),
        "search_web"
        | "read_url_content"
        | "open_browser_url"
        | "read_browser_page"
        | "capture_browser_screenshot"
        | "browser_subagent" => {
            Some(reach_step(data, &["query", "Url", "url"]))
        }
        "invoke_subagent" | "define_subagent" | "manage_subagents"
        | "send_message" | "run_workflow" => Some(people_step(
            data,
            &["Role", "Name", "Description", "Action", "Prompt"],
        )),
        "ask_question" | "ask_permission" | "ask_custom_permission" => {
            Some(ask_step(data))
        }
        "call_mcp_tool" | "read_resource" | "list_resources" => {
            Some(reach_step(data, &["ToolName", "Uri", "ServerName"]))
        }
        "update_steps" | "schedule" => Some(simple_record_step(
            ToolKind::Change,
            data,
            &["Prompt", "CronExpression"],
        )),
        _ => None,
    }
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|key| {
        args.get(*key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn u32_arg(args: &Value, keys: &[&str]) -> Option<u32> {
    keys.iter()
        .find_map(|key| args.get(*key).and_then(Value::as_u64))
        .and_then(|n| u32::try_from(n).ok())
}

fn failed_text(data: &CallData) -> Option<String> {
    let result = data.result.as_ref()?;
    if !result.error {
        return None;
    }
    let first = result
        .text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("failed");
    Some(first.to_owned())
}

fn guess_lang(path: &str) -> Option<String> {
    let ext = path.rsplit('.').next()?.to_ascii_lowercase();
    let lang = match ext.as_str() {
        "rs" => "rust",
        "ts" | "tsx" => "typescript",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" => "python",
        "go" => "go",
        "json" => "json",
        "toml" => "toml",
        "nix" => "nix",
        "luau" | "lua" => "luau",
        "sh" | "bash" | "zsh" => "bash",
        "md" | "markdown" => "markdown",
        _ => return None,
    };
    Some(lang.to_owned())
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count()
    }
}

fn read_step(data: &CallData, path_keys: &[&str], line_keys: &[&str]) -> Step {
    let path = str_arg(&data.args, path_keys).map(str::to_owned);
    let first_line = u32_arg(&data.args, line_keys).or(Some(1));
    let mut step = Step {
        kind: Some(ToolKind::Look),
        subject: path.clone(),
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let raw_content = result
            .details
            .as_ref()
            .and_then(|d| d.pointer("/file/content"))
            .and_then(Value::as_str)
            .unwrap_or(&result.text);
        let lines = result
            .details
            .as_ref()
            .and_then(|d| d.pointer("/file/numLines"))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
            .unwrap_or_else(|| count_lines(raw_content));
        if lines > 0 {
            step.receipt.push(Receipt::count(lines, "line"));
        } else if !result.text.trim().is_empty() {
            step.receipt.push(Receipt::measure(result.text.trim()));
        }
        if !raw_content.is_empty() {
            step.body = Some(Body::Code {
                lang: path.as_deref().and_then(guess_lang),
                text: raw_content.to_owned(),
                first_line,
            });
        }
    }
    step
}

fn edit_step(
    data: &CallData,
    path_keys: &[&str],
    old_key: &str,
    new_key: &str,
) -> Step {
    let path = str_arg(&data.args, path_keys).map(str::to_owned);
    let old = data.args.get(old_key).and_then(Value::as_str).unwrap_or("");
    let new = data.args.get(new_key).and_then(Value::as_str).unwrap_or("");
    let (diff_text, added, removed) = build_simple_diff(old, new);

    let mut step = Step {
        kind: Some(ToolKind::Change),
        subject: path.clone(),
        failed: failed_text(data),
        ..Step::default()
    };
    if added > 0 || removed > 0 {
        step.receipt.push(Receipt::Diff {
            added,
            removed,
            new: false,
        });
    }
    if !diff_text.is_empty() {
        step.body = Some(Body::Diff {
            text: diff_text,
            path,
        });
    } else if let Some(result) = &data.result
        && !result.text.is_empty()
    {
        step.body = Some(output_body(&result.text, result.error));
    }
    step
}

fn multi_edit_step(data: &CallData) -> Step {
    let path = str_arg(&data.args, &["TargetFile", "Path", "file_path"])
        .map(str::to_owned);
    let chunks = data
        .args
        .get("ReplacementChunks")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    let mut step = Step {
        kind: Some(ToolKind::Change),
        subject: path,
        failed: failed_text(data),
        ..Step::default()
    };
    if chunks > 0 {
        step.receipt.push(Receipt::count(chunks, "edit"));
    }
    if let Some(result) = &data.result
        && !result.text.is_empty()
    {
        step.body = Some(output_body(&result.text, result.error));
    }
    step
}

fn write_step(
    data: &CallData,
    path_keys: &[&str],
    content_keys: &[&str],
) -> Step {
    let path = str_arg(&data.args, path_keys).map(str::to_owned);
    let content = content_keys
        .iter()
        .find_map(|key| data.args.get(*key).and_then(Value::as_str))
        .unwrap_or("");
    let added = count_lines(content) as u64;
    let mut step = Step {
        kind: Some(ToolKind::Change),
        subject: path.clone(),
        failed: failed_text(data),
        ..Step::default()
    };
    if added > 0 {
        step.receipt.push(Receipt::Diff {
            added,
            removed: 0,
            new: true,
        });
    }
    if !content.is_empty() {
        step.body = Some(Body::Code {
            lang: path.as_deref().and_then(guess_lang),
            text: content.to_owned(),
            first_line: Some(1),
        });
    }
    step
}

fn command_step(
    data: &CallData,
    cmd_keys: &[&str],
    fallback_keys: &[&str],
) -> Step {
    let subject = str_arg(&data.args, cmd_keys)
        .or_else(|| str_arg(&data.args, fallback_keys))
        .map(str::to_owned);
    let mut step = Step {
        kind: Some(ToolKind::Run),
        subject,
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        if let Some(code) = result
            .details
            .as_ref()
            .and_then(|d| d.get("exit_code").or_else(|| d.get("exitCode")))
            .and_then(Value::as_i64)
        {
            let tone = if code == 0 { Tone::Good } else { Tone::Bad };
            step.receipt
                .push(Receipt::stamp(format!("exit {code}"), tone));
        }
        let lines = count_lines(&result.text);
        if lines > 0 {
            step.receipt.push(Receipt::count(lines, "line"));
            step.body = Some(output_body(&result.text, result.error));
        }
    }
    step
}

fn search_step(
    data: &CallData,
    pattern_keys: &[&str],
    path_keys: &[&str],
) -> Step {
    let pattern = str_arg(&data.args, pattern_keys);
    let path = str_arg(&data.args, path_keys);
    let subject = match (pattern, path) {
        (Some(p), Some(dir)) => Some(format!("\"{p}\" {dir}")),
        (Some(p), None) => Some(format!("\"{p}\"")),
        (None, Some(dir)) => Some(dir.to_owned()),
        (None, None) => None,
    };
    let mut step = Step {
        kind: Some(ToolKind::Search),
        subject,
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let lines = count_lines(&result.text);
        if lines > 0 {
            step.receipt.push(Receipt::count(lines, "line"));
            step.body = Some(output_body(&result.text, result.error));
        } else {
            step.receipt.push(Receipt::count(0, "match"));
        }
    }
    step
}

fn names_step(
    kind: ToolKind,
    data: &CallData,
    primary_keys: &[&str],
    secondary_keys: &[&str],
    noun: &str,
) -> Step {
    let primary = str_arg(&data.args, primary_keys);
    let secondary = str_arg(&data.args, secondary_keys);
    let subject = match (primary, secondary) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (Some(a), None) => Some(a.to_owned()),
        (None, Some(b)) => Some(b.to_owned()),
        (None, None) => None,
    };
    let mut step = Step {
        kind: Some(kind),
        subject,
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let names: Vec<Name> = result
            .text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| Name {
                text: l.to_owned(),
                tone: Some(Tone::Neutral),
            })
            .collect();
        step.receipt.push(Receipt::count(names.len(), noun));
        if !names.is_empty() {
            step.body = Some(Body::Names {
                names,
                noun: noun.to_owned(),
            });
        }
    }
    step
}

fn reach_step(data: &CallData, subject_keys: &[&str]) -> Step {
    simple_output_step(ToolKind::Reach, data, subject_keys)
}

fn people_step(data: &CallData, subject_keys: &[&str]) -> Step {
    simple_output_step(ToolKind::People, data, subject_keys)
}

fn simple_output_step(
    kind: ToolKind,
    data: &CallData,
    subject_keys: &[&str],
) -> Step {
    let subject = str_arg(&data.args, subject_keys).map(str::to_owned);
    let mut step = Step {
        kind: Some(kind),
        subject,
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let lines = count_lines(&result.text);
        if lines > 0 {
            step.receipt.push(Receipt::count(lines, "line"));
            step.body = Some(output_body(&result.text, result.error));
        }
    }
    step
}

fn simple_record_step(
    kind: ToolKind,
    data: &CallData,
    subject_keys: &[&str],
) -> Step {
    let subject = str_arg(&data.args, subject_keys).map(str::to_owned);
    let mut pairs = Vec::new();
    if let Some(obj) = data.args.as_object() {
        for (k, v) in obj {
            let val = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            pairs.push(KeyValue {
                key: k.clone(),
                value: val,
            });
        }
    }
    Step {
        kind: Some(kind),
        subject,
        failed: failed_text(data),
        body: (!pairs.is_empty()).then_some(Body::Record { pairs }),
        ..Step::default()
    }
}

fn ask_step(data: &CallData) -> Step {
    let first_q = data
        .args
        .get("questions")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|q| q.get("question"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut step = Step {
        kind: Some(ToolKind::People),
        subject: first_q,
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result
        && !result.text.is_empty()
    {
        step.body = Some(output_body(&result.text, result.error));
    }
    step
}

fn todo_step(data: &CallData) -> Step {
    let items: Vec<Name> = data
        .args
        .get("todos")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| {
                    let content =
                        item.get("content").and_then(Value::as_str)?;
                    let status = item
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("pending");
                    let tone = match status {
                        "completed" => Tone::Good,
                        "in_progress" => Tone::Info,
                        _ => Tone::Neutral,
                    };
                    Some(Name {
                        text: content.to_owned(),
                        tone: Some(tone),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Step {
        kind: Some(ToolKind::Change),
        subject: None,
        receipt: vec![Receipt::count(items.len(), "todo")],
        body: (!items.is_empty()).then_some(Body::Names {
            names: items,
            noun: "todo".to_owned(),
        }),
        failed: failed_text(data),
        ..Step::default()
    }
}

fn mcp_step(name: &str, data: &CallData) -> Step {
    let rest = name.strip_prefix("mcp__").unwrap_or(name);
    let subject = rest.replacen("__", " · ", 1);
    let mut step = Step {
        kind: Some(ToolKind::Reach),
        subject: Some(subject),
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let lines = count_lines(&result.text);
        if lines > 0 {
            step.receipt.push(Receipt::count(lines, "line"));
            step.body = Some(output_body(&result.text, result.error));
        }
    }
    step
}

fn output_body(text: &str, is_error: bool) -> Body {
    let lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let bad = if is_error {
        Some((0..lines.len()).collect())
    } else {
        None
    };
    Body::Output {
        lines,
        bad,
        quiet: Vec::new(),
        foot: Vec::new(),
        copy: true,
    }
}

fn build_simple_diff(old: &str, new: &str) -> (String, u64, u64) {
    if old.is_empty() && new.is_empty() {
        return (String::new(), 0, 0);
    }
    let mut out = String::new();
    let mut removed = 0u64;
    let mut added = 0u64;
    for line in old.lines() {
        out.push('-');
        out.push_str(line);
        out.push('\n');
        removed += 1;
    }
    for line in new.lines() {
        out.push('+');
        out.push_str(line);
        out.push('\n');
        added += 1;
    }
    (out, added, removed)
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::CallResult;
    use serde_json::json;

    use super::*;

    #[test]
    fn claude_code_read_and_edit_produce_structured_steps() {
        let read_data = CallData {
            args: json!({ "file_path": "src/main.rs", "offset": 10 }),
            result: Some(CallResult {
                text: "fn main() {}\n".into(),
                details: None,
                error: false,
            }),
            ..CallData::default()
        };
        let step = claude_code_step("Read", &read_data).expect("Read step");
        assert_eq!(step.kind, Some(ToolKind::Look));
        assert_eq!(step.subject.as_deref(), Some("src/main.rs"));
        assert!(matches!(
            step.body,
            Some(Body::Code {
                lang: Some(ref l),
                first_line: Some(10),
                ..
            }) if l == "rust"
        ));

        let edit_data = CallData {
            args: json!({
                "file_path": "src/lib.rs",
                "old_string": "let a = 1;",
                "new_string": "let a = 2;\nlet b = 3;"
            }),
            ..CallData::default()
        };
        let step = claude_code_step("Edit", &edit_data).expect("Edit step");
        assert_eq!(step.kind, Some(ToolKind::Change));
        assert_eq!(
            step.receipt,
            vec![Receipt::Diff {
                added: 2,
                removed: 1,
                new: false
            }]
        );
    }

    #[test]
    fn antigravity_run_command_and_read_file_produce_structured_steps() {
        let cmd_data = CallData {
            args: json!({ "CommandLine": "cargo test" }),
            result: Some(CallResult {
                text: "ok\n".into(),
                details: Some(json!({ "exit_code": 0 })),
                error: false,
            }),
            ..CallData::default()
        };
        let step = antigravity_step("run_command", &cmd_data)
            .expect("run_command step");
        assert_eq!(step.kind, Some(ToolKind::Run));
        assert_eq!(step.subject.as_deref(), Some("cargo test"));
        assert!(step.receipt.iter().any(
            |r| matches!(r, Receipt::Stamp { text, .. } if text == "exit 0")
        ));

        let read_data = CallData {
            args: json!({ "Path": "/tmp/sample.txt" }),
            result: Some(CallResult {
                text: "1 lines, 12 bytes".into(),
                details: None,
                error: false,
            }),
            ..CallData::default()
        };
        let step =
            antigravity_step("read_file", &read_data).expect("read_file step");
        assert_eq!(step.kind, Some(ToolKind::Look));
        assert_eq!(step.subject.as_deref(), Some("/tmp/sample.txt"));
    }
}
