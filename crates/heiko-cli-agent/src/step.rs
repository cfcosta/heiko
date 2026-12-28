//! First-class Spine [`Step`] presenters (ADR 0060 / ADR 0064) for external
//! CLI tools emitted by Claude Code and Antigravity CLI.

use heiko_ui_data::theme::ToolKind;
use heiko_ui_plugin::{
    CallData,
    step::{Body, Name, Receipt, Step},
    tree::{KeyValue, Tone},
};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::Value;

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeStr<'a> {
    Str(&'a str),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeStr<'_> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<'a> MaybeStr<'a> {
    fn as_str(&self) -> Option<&'a str> {
        match self {
            Self::Str(s) => Some(s),
            Self::Other(_) => None,
        }
    }

    fn trimmed(&self) -> Option<&'a str> {
        self.as_str().map(str::trim).filter(|s| !s.is_empty())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeU64 {
    Num(u64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeU64 {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl MaybeU64 {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) => Some(*n),
            Self::Other(_) => None,
        }
    }

    fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|n| u32::try_from(n).ok())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeI64 {
    Num(i64),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl Default for MaybeI64 {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl MaybeI64 {
    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Num(n) => Some(*n),
            Self::Other(_) => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeList<T> {
    List(Vec<T>),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl<T> Default for MaybeList<T> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<T> MaybeList<T> {
    fn as_slice(&self) -> &[T] {
        match self {
            Self::List(items) => items,
            Self::Other(_) => &[],
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum MaybeObj<T> {
    Obj(T),
    #[allow(dead_code)]
    Other(IgnoredAny),
}

impl<T> Default for MaybeObj<T> {
    fn default() -> Self {
        Self::Other(IgnoredAny)
    }
}

impl<T> MaybeObj<T> {
    fn as_ref(&self) -> Option<&T> {
        match self {
            Self::Obj(value) => Some(value),
            Self::Other(_) => None,
        }
    }
}

fn parse_value<'a, T: Deserialize<'a> + Default>(value: &'a Value) -> T {
    T::deserialize(value).unwrap_or_default()
}

fn first_trimmed<'a>(
    candidates: impl IntoIterator<Item = &'a MaybeStr<'a>>,
) -> Option<&'a str> {
    candidates.into_iter().find_map(MaybeStr::trimmed)
}

#[derive(Deserialize, Default)]
struct ReadArgs<'a> {
    #[serde(default, borrow, rename = "Path")]
    path_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "AbsolutePath")]
    absolute_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    file_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    path: MaybeStr<'a>,
    #[serde(default, rename = "StartLine")]
    start_line: MaybeU64,
    #[serde(default)]
    offset: MaybeU64,
}

#[derive(Deserialize, Default)]
struct ReadDetails<'a> {
    #[serde(default, borrow)]
    file: MaybeObj<ReadFileDetails<'a>>,
}

#[derive(Deserialize, Default)]
struct ReadFileDetails<'a> {
    #[serde(default, borrow)]
    content: MaybeStr<'a>,
    #[serde(default, rename = "numLines")]
    num_lines: MaybeU64,
}

#[derive(Deserialize, Default)]
struct EditArgs<'a> {
    #[serde(default, borrow, rename = "Path")]
    path_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "TargetFile")]
    target_file: MaybeStr<'a>,
    #[serde(default, borrow)]
    file_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    path: MaybeStr<'a>,
    #[serde(default, borrow)]
    old_string: MaybeStr<'a>,
    #[serde(default, borrow)]
    new_string: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Target")]
    target: MaybeStr<'a>,
    #[serde(default, borrow, rename = "TargetContent")]
    target_content: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Replacement")]
    replacement: MaybeStr<'a>,
    #[serde(default, borrow, rename = "ReplacementContent")]
    replacement_content: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct MultiEditArgs<'a> {
    #[serde(default, borrow, rename = "TargetFile")]
    target_file: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Path")]
    path_pascal: MaybeStr<'a>,
    #[serde(default, borrow)]
    file_path: MaybeStr<'a>,
    #[serde(default, rename = "ReplacementChunks")]
    replacement_chunks: MaybeList<IgnoredAny>,
}

#[derive(Deserialize, Default)]
struct WriteArgs<'a> {
    #[serde(default, borrow, rename = "Path")]
    path_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "TargetFile")]
    target_file: MaybeStr<'a>,
    #[serde(default, borrow)]
    file_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    path: MaybeStr<'a>,
    #[serde(default, borrow)]
    notebook_path: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Content")]
    content_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "CodeContent")]
    code_content: MaybeStr<'a>,
    #[serde(default, borrow)]
    content: MaybeStr<'a>,
    #[serde(default, borrow)]
    new_source: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct CommandArgs<'a> {
    #[serde(default, borrow, rename = "CommandLine")]
    command_line: MaybeStr<'a>,
    #[serde(default, borrow)]
    command: MaybeStr<'a>,
    #[serde(default, borrow)]
    cmd: MaybeStr<'a>,
    #[serde(default, borrow)]
    description: MaybeStr<'a>,
    #[serde(default, borrow, rename = "toolSummary")]
    tool_summary: MaybeStr<'a>,
    #[serde(default, borrow, rename = "TaskId")]
    task_id: MaybeStr<'a>,
    #[serde(default, borrow, rename = "CommandId")]
    command_id: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Action")]
    action: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct CommandDetails {
    #[serde(default)]
    exit_code: MaybeI64,
    #[serde(default, rename = "exitCode")]
    exit_code_camel: MaybeI64,
}

#[derive(Deserialize, Default)]
struct SearchArgs<'a> {
    #[serde(default, borrow, rename = "Query")]
    query: MaybeStr<'a>,
    #[serde(default, borrow)]
    pattern: MaybeStr<'a>,
    #[serde(default, borrow, rename = "SearchPath")]
    search_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    path: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct NamesArgs<'a> {
    #[serde(default, borrow, rename = "Pattern")]
    pattern_pascal: MaybeStr<'a>,
    #[serde(default, borrow)]
    pattern: MaybeStr<'a>,
    #[serde(default, borrow, rename = "SearchDirectory")]
    search_directory: MaybeStr<'a>,
    #[serde(default, borrow, rename = "DirectoryPath")]
    directory_path: MaybeStr<'a>,
    #[serde(default, borrow)]
    path: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct SubjectArgs<'a> {
    #[serde(default, borrow)]
    url: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Url")]
    url_pascal: MaybeStr<'a>,
    #[serde(default, borrow)]
    query: MaybeStr<'a>,
    #[serde(default, borrow)]
    description: MaybeStr<'a>,
    #[serde(default, borrow)]
    subagent_type: MaybeStr<'a>,
    #[serde(default, borrow)]
    prompt: MaybeStr<'a>,
    #[serde(default, borrow)]
    skill: MaybeStr<'a>,
    #[serde(default, borrow)]
    name: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Role")]
    role: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Name")]
    name_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Description")]
    description_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Action")]
    action: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Prompt")]
    prompt_pascal: MaybeStr<'a>,
    #[serde(default, borrow, rename = "ToolName")]
    tool_name: MaybeStr<'a>,
    #[serde(default, borrow, rename = "Uri")]
    uri: MaybeStr<'a>,
    #[serde(default, borrow, rename = "ServerName")]
    server_name: MaybeStr<'a>,
    #[serde(default, borrow, rename = "CronExpression")]
    cron_expression: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct AskArgs<'a> {
    #[serde(default, borrow)]
    questions: MaybeList<MaybeObj<AskQuestion<'a>>>,
}

#[derive(Deserialize, Default)]
struct AskQuestion<'a> {
    #[serde(default, borrow)]
    question: MaybeStr<'a>,
}

#[derive(Deserialize, Default)]
struct TodoArgs<'a> {
    #[serde(default, borrow)]
    todos: MaybeList<MaybeObj<TodoItem<'a>>>,
}

#[derive(Deserialize, Default)]
struct TodoItem<'a> {
    #[serde(default, borrow)]
    content: MaybeStr<'a>,
    #[serde(default)]
    status: TodoStatus,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
enum TodoStatus {
    Completed,
    InProgress,
    #[default]
    #[serde(other)]
    Other,
}

/// Builds a Spine [`Step`] for a Claude Code tool call (`Read`, `Edit`,
/// `Write`, `Bash`, `Grep`, `Glob`, `WebFetch`, `WebSearch`, `Agent`, etc.).
/// Returns `None` if `tool` is not a Claude Code tool.
pub fn claude_code_step(tool: &str, data: &CallData) -> Option<Step> {
    match tool {
        "Read" => {
            let args: ReadArgs = parse_value(&data.args);
            let path = first_trimmed([&args.file_path, &args.path]);
            Some(read_step(data, path, args.offset.as_u32()))
        }
        "Edit" => {
            let args: EditArgs = parse_value(&data.args);
            let path = first_trimmed([&args.file_path, &args.path]);
            Some(edit_step(
                data,
                path,
                args.old_string.as_str().unwrap_or(""),
                args.new_string.as_str().unwrap_or(""),
            ))
        }
        "Write" => {
            let args: WriteArgs = parse_value(&data.args);
            let path = first_trimmed([&args.file_path, &args.path]);
            Some(write_step(data, path, args.content.as_str().unwrap_or("")))
        }
        "Bash" | "PowerShell" => {
            let args: CommandArgs = parse_value(&data.args);
            let subject =
                first_trimmed([&args.command, &args.cmd, &args.description]);
            Some(command_step(data, subject))
        }
        "Grep" => {
            let args: SearchArgs = parse_value(&data.args);
            Some(search_step(
                data,
                args.pattern.trimmed(),
                args.path.trimmed(),
            ))
        }
        "Glob" => {
            let args: NamesArgs = parse_value(&data.args);
            Some(names_step(
                ToolKind::Search,
                data,
                args.pattern.trimmed(),
                args.path.trimmed(),
                "file",
            ))
        }
        "WebFetch" | "WebSearch" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::Reach,
                data,
                first_trimmed([&args.url, &args.query]),
            ))
        }
        "Agent" | "Task" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::People,
                data,
                first_trimmed([
                    &args.description,
                    &args.subagent_type,
                    &args.prompt,
                ]),
            ))
        }
        "AskUserQuestion" => Some(ask_step(data)),
        "TodoWrite" => Some(todo_step(data)),
        "NotebookEdit" => {
            let args: WriteArgs = parse_value(&data.args);
            Some(write_step(
                data,
                args.notebook_path.trimmed(),
                args.new_source.as_str().unwrap_or(""),
            ))
        }
        "Skill" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::Look,
                data,
                first_trimmed([&args.skill, &args.name]),
            ))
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
        "read_file" | "view_file" => {
            let args: ReadArgs = parse_value(&data.args);
            let path = first_trimmed([
                &args.path_pascal,
                &args.absolute_path,
                &args.file_path,
                &args.path,
            ]);
            let line =
                args.start_line.as_u32().or_else(|| args.offset.as_u32());
            Some(read_step(data, path, line))
        }
        "edit_file" | "replace_file_content" => {
            let args: EditArgs = parse_value(&data.args);
            let path = first_trimmed([
                &args.path_pascal,
                &args.target_file,
                &args.file_path,
                &args.path,
            ]);
            let old = args
                .target
                .as_str()
                .or_else(|| args.target_content.as_str())
                .unwrap_or("");
            let new = args
                .replacement
                .as_str()
                .or_else(|| args.replacement_content.as_str())
                .unwrap_or("");
            Some(edit_step(data, path, old, new))
        }
        "multi_replace_file_content" | "sed_file" => {
            Some(multi_edit_step(data))
        }
        "write_file" | "write_to_file" => {
            let args: WriteArgs = parse_value(&data.args);
            let path = first_trimmed([
                &args.path_pascal,
                &args.target_file,
                &args.file_path,
                &args.path,
            ]);
            let content = args
                .content_pascal
                .as_str()
                .or_else(|| args.code_content.as_str())
                .or_else(|| args.content.as_str())
                .unwrap_or("");
            Some(write_step(data, path, content))
        }
        "run_command" => {
            let args: CommandArgs = parse_value(&data.args);
            let subject = first_trimmed([
                &args.command_line,
                &args.command,
                &args.cmd,
                &args.tool_summary,
            ]);
            Some(command_step(data, subject))
        }
        "send_command_input" | "command_status" | "manage_task" => {
            let args: CommandArgs = parse_value(&data.args);
            let subject =
                first_trimmed([&args.task_id, &args.command_id, &args.action]);
            Some(command_step(data, subject))
        }
        "grep_search" => {
            let args: SearchArgs = parse_value(&data.args);
            let pattern = first_trimmed([&args.query, &args.pattern]);
            let path = first_trimmed([&args.search_path, &args.path]);
            Some(search_step(data, pattern, path))
        }
        "find_by_name" => {
            let args: NamesArgs = parse_value(&data.args);
            let primary = first_trimmed([&args.pattern_pascal, &args.pattern]);
            let secondary = first_trimmed([&args.search_directory, &args.path]);
            Some(names_step(
                ToolKind::Search,
                data,
                primary,
                secondary,
                "file",
            ))
        }
        "list_dir" => {
            let args: NamesArgs = parse_value(&data.args);
            let primary = first_trimmed([&args.directory_path, &args.path]);
            Some(names_step(ToolKind::Look, data, primary, None, "entry"))
        }
        "search_web"
        | "read_url_content"
        | "open_browser_url"
        | "read_browser_page"
        | "capture_browser_screenshot"
        | "browser_subagent" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::Reach,
                data,
                first_trimmed([&args.query, &args.url_pascal, &args.url]),
            ))
        }
        "invoke_subagent" | "define_subagent" | "manage_subagents"
        | "send_message" | "run_workflow" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::People,
                data,
                first_trimmed([
                    &args.role,
                    &args.name_pascal,
                    &args.description_pascal,
                    &args.action,
                    &args.prompt_pascal,
                ]),
            ))
        }
        "ask_question" | "ask_permission" | "ask_custom_permission" => {
            Some(ask_step(data))
        }
        "call_mcp_tool" | "read_resource" | "list_resources" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_output_step(
                ToolKind::Reach,
                data,
                first_trimmed([&args.tool_name, &args.uri, &args.server_name]),
            ))
        }
        "update_steps" | "schedule" => {
            let args: SubjectArgs = parse_value(&data.args);
            Some(simple_record_step(
                ToolKind::Change,
                data,
                first_trimmed([&args.prompt_pascal, &args.cron_expression]),
            ))
        }
        _ => None,
    }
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

fn read_step(
    data: &CallData,
    path: Option<&str>,
    first_line: Option<u32>,
) -> Step {
    let path = path.map(str::to_owned);
    let first_line = first_line.or(Some(1));
    let mut step = Step {
        kind: Some(ToolKind::Look),
        subject: path.clone(),
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let details: ReadDetails =
            result.details.as_ref().map(parse_value).unwrap_or_default();
        let file = details.file.as_ref();
        let raw_content = file
            .and_then(|f| f.content.as_str())
            .unwrap_or(&result.text);
        let lines = file
            .and_then(|f| f.num_lines.as_u64())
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
    path: Option<&str>,
    old: &str,
    new: &str,
) -> Step {
    let path = path.map(str::to_owned);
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
    let args: MultiEditArgs = parse_value(&data.args);
    let path =
        first_trimmed([&args.target_file, &args.path_pascal, &args.file_path])
            .map(str::to_owned);
    let chunks = args.replacement_chunks.as_slice().len();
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

fn write_step(data: &CallData, path: Option<&str>, content: &str) -> Step {
    let path = path.map(str::to_owned);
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

fn command_step(data: &CallData, subject: Option<&str>) -> Step {
    let mut step = Step {
        kind: Some(ToolKind::Run),
        subject: subject.map(str::to_owned),
        failed: failed_text(data),
        ..Step::default()
    };
    if let Some(result) = &data.result {
        let details: CommandDetails =
            result.details.as_ref().map(parse_value).unwrap_or_default();
        if let Some(code) = details
            .exit_code
            .as_i64()
            .or_else(|| details.exit_code_camel.as_i64())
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
    pattern: Option<&str>,
    path: Option<&str>,
) -> Step {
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
    primary: Option<&str>,
    secondary: Option<&str>,
    noun: &str,
) -> Step {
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

fn simple_output_step(
    kind: ToolKind,
    data: &CallData,
    subject: Option<&str>,
) -> Step {
    let mut step = Step {
        kind: Some(kind),
        subject: subject.map(str::to_owned),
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
    subject: Option<&str>,
) -> Step {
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
        subject: subject.map(str::to_owned),
        failed: failed_text(data),
        body: (!pairs.is_empty()).then_some(Body::Record { pairs }),
        ..Step::default()
    }
}

fn ask_step(data: &CallData) -> Step {
    let args: AskArgs = parse_value(&data.args);
    let first_q = args
        .questions
        .as_slice()
        .first()
        .and_then(MaybeObj::as_ref)
        .and_then(|q| q.question.as_str())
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
    let args: TodoArgs = parse_value(&data.args);
    let items: Vec<Name> = args
        .todos
        .as_slice()
        .iter()
        .filter_map(MaybeObj::as_ref)
        .filter_map(|item| {
            let content = item.content.as_str()?;
            let tone = match item.status {
                TodoStatus::Completed => Tone::Good,
                TodoStatus::InProgress => Tone::Info,
                TodoStatus::Other => Tone::Neutral,
            };
            Some(Name {
                text: content.to_owned(),
                tone: Some(tone),
            })
        })
        .collect();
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
