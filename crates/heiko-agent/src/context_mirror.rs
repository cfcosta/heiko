//! Live Context Mirror (CLM): mirrors the live working transcript to
//! `.heiko/context.md` inside a run's working directory so the model can
//! inspect, edit, prune, or condense its own working context directly with
//! standard file tools.
//!
//! The system prompt / constitution is never written to `.heiko/context.md`
//! and remains immutable outside the editable mirror. The append-only run
//! log in `heiko-store-sqlite` is never mutated: accepted edits are recorded
//! as a [`Rewrite`] through the existing `ContextRewritten` path with
//! [`Trigger::Model`](crate::plugin::Trigger::Model).

use std::{
    collections::{HashMap, HashSet},
    fmt::Write as _,
    path::{Path, PathBuf},
};

use heiko_ai::message::{
    AssistantBlock,
    AssistantMessage,
    ImageContent,
    InputBlock,
    Message,
    StopReason as MessageStop,
    TextContent,
    ToolCall,
    ToolResultMessage,
    Usage,
    UserContent,
    UserMessage,
};
use serde_json::{Map, Value, json};

use crate::plugin::Rewrite;

/// Plugin/source name recorded on `ContextRewritten` and `PluginError` events
/// emitted by the Live Context Mirror.
pub const PLUGIN_NAME: &str = "heiko-context-mirror";

/// Relative path of the editable context mirror inside a run's working dir.
pub const MIRROR_REL_PATH: &str = ".heiko/context.md";

/// Relative directory under a parent run's working dir where spawned
/// sub-agents mirror their live context read-only (`.heiko/crew/<id>/context.md`).
pub const CREW_DIR_REL_PATH: &str = ".heiko/crew";

/// Returns the live read-only crew mirror path for a sub-agent run inside its
/// parent's workspace: `<parent_workspace>/.heiko/crew/<run_id>/context.md`.
pub fn crew_mirror_path(
    parent_workspace: impl AsRef<Path>,
    run_id: &str,
) -> PathBuf {
    let safe_id = run_id.replace(['/', '\\'], "_");
    parent_workspace
        .as_ref()
        .join(CREW_DIR_REL_PATH)
        .join(safe_id)
        .join("context.md")
}

const TURN_PREFIX: &str = "[[CTX_TURN ";
const TOOL_CALL_PREFIX: &str = "[[CTX_TOOL_CALL ";
const TOOL_CALL_END: &str = "[[/CTX_TOOL_CALL]]";
const IMAGE_PREFIX: &str = "[[CTX_IMAGE ";
const NOTES_PREFIX: &str = "[CTX_NOTES]\n";

/// Returns the note body if `message` represents a CLM `role=notes` turn.
fn notes_body(message: &Message) -> Option<&str> {
    match message {
        Message::User(UserMessage {
            content: UserContent::Text(text),
            ..
        }) => text.strip_prefix(NOTES_PREFIX),
        _ => None,
    }
}

/// Returns the CLM mirror role for `message` (`"notes"` for working-ledger
/// note turns, otherwise the underlying message role).
fn turn_role(message: &Message) -> &'static str {
    if notes_body(message).is_some() {
        "notes"
    } else {
        message.role()
    }
}

/// Why a model edit to `.heiko/context.md` was rejected and rolled back.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MirrorError {
    #[error("context mirror is empty")]
    EmptyTranscript,
    #[error("unexpected content before the first [[CTX_TURN ...]] header")]
    LeadingContent,
    #[error("malformed turn header on line {line}: {detail}")]
    MalformedHeader { line: usize, detail: String },
    #[error(
        "role `{role}` on turn {index} is reserved: system instructions cannot be edited here"
    )]
    InvalidRole { index: usize, role: String },
    #[error("duplicate turn index {index}")]
    DuplicateTurnIndex { index: usize },
    #[error("malformed tool call block in turn {turn_index}: {detail}")]
    MalformedToolCall { turn_index: usize, detail: String },
    #[error(
        "toolResult turn {turn_index} is missing required `call_id` metadata"
    )]
    MissingToolCallMetadata { turn_index: usize },
    #[error("tool call `{call_id}` has no matching toolResult")]
    UnpairedToolCall { call_id: String },
    #[error("toolResult `{call_id}` has no preceding matching tool call")]
    OrphanedToolResult { call_id: String },
    #[error("context mirror I/O error: {0}")]
    Io(String),
}

/// Summary of what changed between the previous transcript and the synced one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorDiff {
    pub turns_before: usize,
    pub turns_after: usize,
    pub turns_removed: usize,
    pub turns_modified: usize,
    pub turns_added: usize,
    pub drops_conversation: bool,
}

/// Validated rewrite produced from an edited `.heiko/context.md`.
#[derive(Debug, Clone, PartialEq)]
pub struct MirrorSync {
    pub rewrite: Rewrite,
    pub diff: MirrorDiff,
    /// Indices into `base_transcript` for turns that were removed or modified
    /// by this edit (sorted ascending), used for zero-loss archival.
    pub archived_indices: Vec<usize>,
}

/// Outcome of checking `.heiko/context.md` at the end of a turn.
#[derive(Debug, Clone, PartialEq)]
pub enum SyncOutcome {
    /// File was not modified (or produced no change to the transcript).
    Unchanged,
    /// File was modified and validated into a transcript rewrite.
    Rewritten(MirrorSync),
    /// File was modified with invalid syntax or invariants; rolled back on disk.
    RolledBack(MirrorError),
}

/// Manages `.heiko/context.md` for a single run, with an optional secondary
/// live read-only crew mirror (`.heiko/crew/<id>/context.md` in a parent
/// workspace).
#[derive(Debug, Clone)]
pub struct ContextMirror {
    path: PathBuf,
    crew_mirror_path: Option<PathBuf>,
    last_written: Option<String>,
}

impl ContextMirror {
    /// Creates a mirror targeting `<working_dir>/.heiko/context.md`.
    pub fn new(working_dir: impl AsRef<Path>) -> Self {
        Self {
            path: working_dir.as_ref().join(MIRROR_REL_PATH),
            crew_mirror_path: None,
            last_written: None,
        }
    }

    /// Configures a secondary live read-only mirror path (e.g.
    /// `<parent_workspace>/.heiko/crew/<run_id>/context.md`) that receives
    /// every snapshot written to `.heiko/context.md`.
    pub fn with_crew_mirror_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.crew_mirror_path = Some(path.into());
        self
    }

    /// Full path to `.heiko/context.md`.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Optional secondary crew mirror path, if configured.
    pub fn crew_mirror_path(&self) -> Option<&Path> {
        self.crew_mirror_path.as_deref()
    }

    /// Writes `transcript` to `.heiko/context.md` (and to the secondary crew
    /// mirror, if configured) and records the snapshot.
    pub async fn write(
        &mut self,
        transcript: &[Message],
    ) -> Result<(), MirrorError> {
        let rendered = render_transcript(transcript);
        write_mirror_file(&self.path, &rendered).await?;
        if let Some(crew_path) = &self.crew_mirror_path {
            write_mirror_file(crew_path, &rendered).await?;
        }
        self.last_written = Some(rendered);
        Ok(())
    }

    /// Why the edit on disk would be rejected by
    /// [`Self::sync_if_modified`], without touching the file. `None` when
    /// the file is unchanged or its edit is valid.
    ///
    /// The runner asks before it stores the turn, so the turn's last tool
    /// result can tell the model its edit did not apply.
    pub async fn pending_rejection(
        &self,
        base_transcript: &[Message],
        trailing_turn: &[Message],
    ) -> Option<MirrorError> {
        let expected = self.last_written.as_deref()?;
        match tokio::fs::read_to_string(&self.path).await {
            Ok(disk) if disk == expected => None,
            Ok(disk) => {
                apply_mirror_edit(base_transcript, &disk, trailing_turn).err()
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                Some(MirrorError::EmptyTranscript)
            }
            Err(err) => Some(MirrorError::Io(err.to_string())),
        }
    }

    /// Checks whether `.heiko/context.md` was modified during the turn.
    ///
    /// `base_transcript` is the transcript snapshot mirrored before the turn
    /// began; `trailing_turn` holds the messages produced during the active
    /// turn (assistant reply + tool results) which are always preserved at
    /// the tail of the synced transcript.
    ///
    /// On a malformed edit, rewrites `.heiko/context.md` back to the
    /// unmodified full transcript (`base_transcript + trailing_turn`) and
    /// returns [`SyncOutcome::RolledBack`].
    pub async fn sync_if_modified(
        &mut self,
        base_transcript: &[Message],
        trailing_turn: &[Message],
    ) -> SyncOutcome {
        let Some(expected) = self.last_written.as_deref() else {
            return SyncOutcome::Unchanged;
        };
        let disk = match tokio::fs::read_to_string(&self.path).await {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                // Model deleted the mirror file: treat as an empty/malformed
                // edit and roll back cleanly.
                let mut full = Vec::with_capacity(
                    base_transcript.len() + trailing_turn.len(),
                );
                full.extend_from_slice(base_transcript);
                full.extend_from_slice(trailing_turn);
                let _ = self.write(&full).await;
                return SyncOutcome::RolledBack(MirrorError::EmptyTranscript);
            }
            Err(err) => {
                return SyncOutcome::RolledBack(MirrorError::Io(
                    err.to_string(),
                ));
            }
        };
        if disk == expected {
            return SyncOutcome::Unchanged;
        }
        match apply_mirror_edit(base_transcript, &disk, trailing_turn) {
            Ok(Some(sync)) => {
                let _ = self.write(&sync.rewrite.messages).await;
                SyncOutcome::Rewritten(sync)
            }
            Ok(None) => {
                // Normalized content matched the original transcript; refresh
                // the mirror to canonical formatting.
                let mut full = Vec::with_capacity(
                    base_transcript.len() + trailing_turn.len(),
                );
                full.extend_from_slice(base_transcript);
                full.extend_from_slice(trailing_turn);
                let _ = self.write(&full).await;
                SyncOutcome::Unchanged
            }
            Err(err) => {
                let mut full = Vec::with_capacity(
                    base_transcript.len() + trailing_turn.len(),
                );
                full.extend_from_slice(base_transcript);
                full.extend_from_slice(trailing_turn);
                let _ = self.write(&full).await;
                SyncOutcome::RolledBack(err)
            }
        }
    }
}

/// Renders `messages` and writes a read-only CLM crew mirror at
/// `<parent_workspace>/.heiko/crew/<run_id>/context.md`.
pub async fn write_crew_mirror(
    parent_workspace: impl AsRef<Path>,
    run_id: &str,
    messages: &[Message],
) -> Result<PathBuf, MirrorError> {
    let path = crew_mirror_path(parent_workspace, run_id);
    let rendered = render_transcript(messages);
    write_mirror_file(&path, &rendered).await?;
    Ok(path)
}

async fn write_mirror_file(
    path: &Path,
    content: &str,
) -> Result<(), MirrorError> {
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| MirrorError::Io(e.to_string()))?;
    }
    tokio::fs::write(path, content)
        .await
        .map_err(|e| MirrorError::Io(e.to_string()))
}

/// Returns whether a content line would collide with a CLM delimiter and
/// therefore needs a leading backslash escape.
fn needs_escape(line: &str) -> bool {
    let trimmed = line.trim_start_matches('\\');
    trimmed.starts_with("[[CTX_") || trimmed.starts_with("[[/CTX_")
}

fn escape_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        if needs_escape(line) {
            out.push('\\');
        }
        out.push_str(line);
    }
    out
}

fn unescape_line(line: &str) -> &str {
    if let Some(stripped) = line.strip_prefix('\\')
        && needs_escape(stripped)
    {
        return stripped;
    }
    line
}

/// Renders a single [`Message`] body (without its `[[CTX_TURN ...]]` header).
fn render_message_body(message: &Message) -> String {
    if let Some(body) = notes_body(message) {
        return escape_text(body);
    }
    match message {
        Message::User(user) => match &user.content {
            UserContent::Text(text) => escape_text(text),
            UserContent::Blocks(blocks) => render_input_blocks(blocks),
        },
        Message::Assistant(assistant) => {
            let mut parts: Vec<String> = Vec::new();
            for block in &assistant.content {
                match block {
                    AssistantBlock::Text(text) => {
                        parts.push(escape_text(&text.text));
                    }
                    AssistantBlock::Thinking(_) => {
                        // Thinking blocks (and encrypted signatures) are kept
                        // out of the editable text and preserved verbatim on
                        // unchanged turns.
                    }
                    AssistantBlock::ToolCall(call) => {
                        let args_json = serde_json::to_string(&call.arguments)
                            .unwrap_or_else(|_| "{}".to_owned());
                        parts.push(format!(
                            "{TOOL_CALL_PREFIX}id={} name={}]]\n{}\n{TOOL_CALL_END}",
                            call.id, call.name, args_json
                        ));
                    }
                }
            }
            parts.join("\n")
        }
        Message::ToolResult(result) => render_input_blocks(&result.content),
    }
}

fn render_input_blocks(blocks: &[InputBlock]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut img_idx = 0usize;
    for block in blocks {
        match block {
            InputBlock::Text(text) => parts.push(escape_text(&text.text)),
            InputBlock::Image(img) => {
                parts.push(format!(
                    "{IMAGE_PREFIX}index={img_idx} mime={}]]",
                    img.mime_type
                ));
                img_idx += 1;
            }
        }
    }
    parts.join("\n")
}

fn write_turn(out: &mut String, index: usize, message: &Message) {
    if notes_body(message).is_some() {
        let _ = writeln!(out, "{TURN_PREFIX}{index} role=notes]]");
    } else {
        match message {
            Message::User(_) => {
                let _ = writeln!(out, "{TURN_PREFIX}{index} role=user]]");
            }
            Message::Assistant(_) => {
                let _ = writeln!(out, "{TURN_PREFIX}{index} role=assistant]]");
            }
            Message::ToolResult(result) => {
                let err_flag = if result.is_error { " error=true" } else { "" };
                let _ = writeln!(
                    out,
                    "{TURN_PREFIX}{index} role=toolResult call_id={} tool={}{err_flag}]]",
                    result.tool_call_id, result.tool_name
                );
            }
        }
    }
    let body = render_message_body(message);
    out.push_str(&body);
    out.push('\n');
}

/// Renders the live working transcript into the deterministic `.heiko/context.md`
/// format using `[[CTX_TURN <index> role=<role>]]` delimiters.
///
/// The system prompt / constitution is never included.
pub fn render_transcript(messages: &[Message]) -> String {
    let mut out = String::new();
    for (index, message) in messages.iter().enumerate() {
        write_turn(&mut out, index, message);
    }
    out
}

/// Renders a subset of pre-edit turns with their original turn indices in the
/// deterministic CLM format, for zero-loss archival into `heiko-artifacts`.
pub fn render_archived_turns(
    base_transcript: &[Message],
    indices: &[usize],
) -> String {
    let mut out = String::new();
    for &index in indices {
        if let Some(message) = base_transcript.get(index) {
            write_turn(&mut out, index, message);
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHeader {
    /// The turn it edits. Only a note may leave it out.
    index: Option<usize>,
    role: String,
    /// What the model called a turn kind of its own (`search` in
    /// `[[CTX_TURN search]]`), kept as the note's first line.
    label: Option<String>,
    call_id: Option<String>,
    tool_name: Option<String>,
    is_error: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedTurn {
    header: ParsedHeader,
    raw_body: String,
}

/// Parses a `[[CTX_TURN ...]]` header.
///
/// Models make up turn kinds of their own when they condense their context
/// (`role=search`, or a bare `[[CTX_TURN search]]`). Those read as notes that
/// keep the name, so one invented header never costs the whole edit. The roles
/// the transcript does have are read strictly.
fn parse_turn_header(
    line: &str,
    line_no: usize,
) -> Result<ParsedHeader, MirrorError> {
    let inner = line
        .strip_prefix(TURN_PREFIX)
        .and_then(|s| s.strip_suffix("]]"))
        .ok_or_else(|| MirrorError::MalformedHeader {
            line: line_no,
            detail: "expected `[[CTX_TURN <index> role=<role>]]`".to_owned(),
        })?;
    let malformed = |detail: String| MirrorError::MalformedHeader {
        line: line_no,
        detail,
    };
    let mut tokens = inner.split_whitespace().peekable();
    let index = tokens.peek().and_then(|token| token.parse::<usize>().ok());
    if index.is_some() {
        tokens.next();
    }
    let mut unknown: Vec<&str> = Vec::new();
    let mut role: Option<String> = None;
    let mut call_id: Option<String> = None;
    let mut tool_name: Option<String> = None;
    let mut is_error = false;
    for token in tokens {
        let Some((k, v)) = token.split_once('=') else {
            unknown.push(token);
            continue;
        };
        if v.is_empty() {
            return Err(malformed(format!("empty value for attribute `{k}`")));
        }
        match k {
            "role" => role = Some(v.to_owned()),
            "call_id" => call_id = Some(v.to_owned()),
            "tool" => tool_name = Some(v.to_owned()),
            "error" => {
                is_error = match v {
                    "true" => true,
                    "false" => false,
                    _ => {
                        return Err(malformed(format!(
                            "invalid boolean `{v}` for `error`"
                        )));
                    }
                };
            }
            _ => unknown.push(token),
        }
    }
    let role = match role.as_deref() {
        Some(known @ ("user" | "assistant" | "toolResult")) => {
            if let Some(token) = unknown.first() {
                return Err(malformed(format!(
                    "unexpected `{token}` on a `{known}` turn"
                )));
            }
            if index.is_none() {
                return Err(malformed(format!(
                    "missing turn index on a `{known}` turn"
                )));
            }
            known.to_owned()
        }
        Some(reserved @ ("system" | "developer")) => {
            return Err(MirrorError::InvalidRole {
                index: index.unwrap_or_default(),
                role: reserved.to_owned(),
            });
        }
        Some("notes") | None => "notes".to_owned(),
        Some(invented) => {
            unknown.insert(0, invented);
            "notes".to_owned()
        }
    };
    let label = (!unknown.is_empty()).then(|| unknown.join(" "));
    Ok(ParsedHeader {
        index,
        role,
        label,
        call_id,
        tool_name,
        is_error,
    })
}

fn parsed_turn(header: ParsedHeader, lines: &[&str]) -> ParsedTurn {
    let body = lines.join("\n");
    let raw_body = match &header.label {
        Some(label) => format!("[{label}]\n{body}"),
        None => body,
    };
    ParsedTurn { header, raw_body }
}

fn parse_turns(markdown: &str) -> Result<Vec<ParsedTurn>, MirrorError> {
    if markdown.trim().is_empty() {
        return Err(MirrorError::EmptyTranscript);
    }
    let mut turns: Vec<ParsedTurn> = Vec::new();
    let mut current_header: Option<ParsedHeader> = None;
    let mut current_lines: Vec<&str> = Vec::new();

    // Split on `\n` without normalizing `\r\n` inside bodies so raw `\r`
    // characters in message text round-trip verbatim.
    let lines: Vec<&str> = markdown.split('\n').collect();
    let effective_len = if markdown.ends_with('\n') {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };

    for (idx, &line) in lines[..effective_len].iter().enumerate() {
        let line_no = idx + 1;
        let header_candidate = line.strip_suffix('\r').unwrap_or(line);
        if header_candidate.starts_with(TURN_PREFIX) {
            if let Some(header) = current_header.take() {
                turns.push(parsed_turn(header, &current_lines));
                current_lines.clear();
            }
            current_header =
                Some(parse_turn_header(header_candidate, line_no)?);
        } else if current_header.is_none() {
            if !line.trim().is_empty() {
                return Err(MirrorError::LeadingContent);
            }
        } else {
            current_lines.push(line);
        }
    }

    if let Some(header) = current_header {
        turns.push(parsed_turn(header, &current_lines));
    }

    if turns.is_empty() {
        return Err(MirrorError::EmptyTranscript);
    }

    let mut seen_indices = HashSet::new();
    for index in turns.iter().filter_map(|turn| turn.header.index) {
        if !seen_indices.insert(index) {
            return Err(MirrorError::DuplicateTurnIndex { index });
        }
    }

    Ok(turns)
}

fn parse_image_placeholder(line: &str) -> Option<usize> {
    let inner = line.strip_prefix(IMAGE_PREFIX)?.strip_suffix("]]")?;
    for token in inner.split_whitespace() {
        if let Some((k, v)) = token.split_once('=')
            && k == "index"
        {
            return v.parse().ok();
        }
    }
    None
}

fn parse_input_blocks(
    raw_body: &str,
    original_images: &[ImageContent],
) -> Vec<InputBlock> {
    let mut blocks: Vec<InputBlock> = Vec::new();
    let mut text_lines: Vec<&str> = Vec::new();
    let flush_text = |text_lines: &mut Vec<&str>,
                      blocks: &mut Vec<InputBlock>| {
        if !text_lines.is_empty() {
            blocks.push(InputBlock::text(text_lines.join("\n")));
            text_lines.clear();
        }
    };

    for line in raw_body.split('\n') {
        if let Some(img_idx) = parse_image_placeholder(line)
            && let Some(img) = original_images.get(img_idx)
        {
            flush_text(&mut text_lines, &mut blocks);
            blocks.push(InputBlock::Image(img.clone()));
            continue;
        }
        text_lines.push(unescape_line(line));
    }
    flush_text(&mut text_lines, &mut blocks);
    blocks
}

fn parse_tool_call_header(
    line: &str,
    turn_index: usize,
) -> Result<(String, String), MirrorError> {
    let inner = line
        .strip_prefix(TOOL_CALL_PREFIX)
        .and_then(|s| s.strip_suffix("]]"))
        .ok_or_else(|| MirrorError::MalformedToolCall {
            turn_index,
            detail: "expected `[[CTX_TOOL_CALL id=<id> name=<name>]]`"
                .to_owned(),
        })?;
    let mut id: Option<String> = None;
    let mut name: Option<String> = None;
    for token in inner.split_whitespace() {
        let Some((k, v)) = token.split_once('=') else {
            return Err(MirrorError::MalformedToolCall {
                turn_index,
                detail: format!("expected key=value, got `{token}`"),
            });
        };
        match k {
            "id" if !v.is_empty() => id = Some(v.to_owned()),
            "name" if !v.is_empty() => name = Some(v.to_owned()),
            _ => {
                return Err(MirrorError::MalformedToolCall {
                    turn_index,
                    detail: format!("invalid attribute `{token}`"),
                });
            }
        }
    }
    match (id, name) {
        (Some(id), Some(name)) => Ok((id, name)),
        _ => Err(MirrorError::MalformedToolCall {
            turn_index,
            detail: "missing `id` or `name`".to_owned(),
        }),
    }
}

fn parse_assistant_blocks(
    raw_body: &str,
    turn_index: usize,
    original_calls: &HashMap<&str, &ToolCall>,
) -> Result<Vec<AssistantBlock>, MirrorError> {
    let mut blocks: Vec<AssistantBlock> = Vec::new();
    let mut text_lines: Vec<&str> = Vec::new();
    let mut in_call: Option<(String, String, Vec<&str>)> = None;

    let flush_text = |text_lines: &mut Vec<&str>,
                      blocks: &mut Vec<AssistantBlock>| {
        if !text_lines.is_empty() {
            let text = text_lines.join("\n");
            if !text.is_empty() {
                blocks.push(AssistantBlock::Text(TextContent {
                    text,
                    text_signature: None,
                }));
            }
            text_lines.clear();
        }
    };

    for line in raw_body.split('\n') {
        if let Some((id, name, mut json_lines)) = in_call.take() {
            if line == TOOL_CALL_END {
                let raw_json = json_lines.join("\n");
                let parsed: Value =
                    serde_json::from_str(&raw_json).map_err(|e| {
                        MirrorError::MalformedToolCall {
                            turn_index,
                            detail: format!("invalid JSON arguments: {e}"),
                        }
                    })?;
                let arguments: Map<String, Value> = parsed
                    .as_object()
                    .cloned()
                    .ok_or_else(|| MirrorError::MalformedToolCall {
                        turn_index,
                        detail: "tool call arguments must be a JSON object"
                            .to_owned(),
                    })?;
                let call = match original_calls.get(id.as_str()) {
                    Some(orig)
                        if orig.name == name && orig.arguments == arguments =>
                    {
                        (*orig).clone()
                    }
                    _ => ToolCall {
                        id,
                        name,
                        arguments,
                        arguments_error: None,
                    },
                };
                blocks.push(AssistantBlock::ToolCall(call));
            } else {
                json_lines.push(line);
                in_call = Some((id, name, json_lines));
            }
            continue;
        }

        if line.starts_with(TOOL_CALL_PREFIX) {
            flush_text(&mut text_lines, &mut blocks);
            let (id, name) = parse_tool_call_header(line, turn_index)?;
            in_call = Some((id, name, Vec::new()));
        } else if line == TOOL_CALL_END {
            return Err(MirrorError::MalformedToolCall {
                turn_index,
                detail: "unexpected [[/CTX_TOOL_CALL]] without opening header"
                    .to_owned(),
            });
        } else {
            text_lines.push(unescape_line(line));
        }
    }

    if in_call.is_some() {
        return Err(MirrorError::MalformedToolCall {
            turn_index,
            detail: "unclosed [[CTX_TOOL_CALL ...]] block".to_owned(),
        });
    }

    flush_text(&mut text_lines, &mut blocks);
    Ok(blocks)
}

fn reconstruct_message(
    turn: &ParsedTurn,
    base: &[Message],
) -> Result<(Message, bool), MirrorError> {
    // Only a note can lack an index, and no note error names one.
    let turn_index = turn.header.index.unwrap_or_default();
    let original = turn
        .header
        .index
        .and_then(|index| base.get(index))
        .filter(|m| turn_role(m) == turn.header.role);

    // Fast path: unchanged turn preserves every metadata field verbatim
    // (timestamps, usage, response_id, thinking signatures, images, details).
    if let Some(orig) = original {
        let same_meta = match orig {
            Message::ToolResult(tr) => {
                turn.header
                    .call_id
                    .as_deref()
                    .is_none_or(|id| id == tr.tool_call_id)
                    && turn
                        .header
                        .tool_name
                        .as_deref()
                        .is_none_or(|n| n == tr.tool_name)
                    && turn.header.is_error == tr.is_error
            }
            _ => true,
        };
        if same_meta && render_message_body(orig) == turn.raw_body {
            return Ok((orig.clone(), false));
        }
    }

    match turn.header.role.as_str() {
        "user" => {
            let timestamp = match original {
                Some(Message::User(u)) => u.timestamp,
                _ => 0,
            };
            let orig_images: Vec<ImageContent> = match original {
                Some(Message::User(UserMessage {
                    content: UserContent::Blocks(blocks),
                    ..
                })) => blocks
                    .iter()
                    .filter_map(|b| match b {
                        InputBlock::Image(img) => Some(img.clone()),
                        InputBlock::Text(_) => None,
                    })
                    .collect(),
                _ => Vec::new(),
            };
            let content = if orig_images.is_empty() {
                let unescaped: String = turn
                    .raw_body
                    .split('\n')
                    .map(unescape_line)
                    .collect::<Vec<_>>()
                    .join("\n");
                UserContent::Text(unescaped)
            } else {
                let blocks = parse_input_blocks(&turn.raw_body, &orig_images);
                if blocks.iter().all(|b| matches!(b, InputBlock::Text(_))) {
                    let text = blocks
                        .into_iter()
                        .filter_map(|b| match b {
                            InputBlock::Text(t) => Some(t.text),
                            InputBlock::Image(_) => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    UserContent::Text(text)
                } else {
                    UserContent::Blocks(blocks)
                }
            };
            Ok((
                Message::User(UserMessage { content, timestamp }),
                original.is_some(),
            ))
        }
        "assistant" => {
            let orig_assistant = match original {
                Some(Message::Assistant(a)) => Some(a),
                _ => None,
            };
            let orig_calls: HashMap<&str, &ToolCall> = orig_assistant
                .map(|a| a.tool_calls().map(|c| (c.id.as_str(), c)).collect())
                .unwrap_or_default();
            let content = parse_assistant_blocks(
                &turn.raw_body,
                turn_index,
                &orig_calls,
            )?;
            let has_calls = content
                .iter()
                .any(|b| matches!(b, AssistantBlock::ToolCall(_)));
            let stop_reason = orig_assistant.map_or_else(
                || {
                    if has_calls {
                        MessageStop::ToolUse
                    } else {
                        MessageStop::Stop
                    }
                },
                |a| a.stop_reason,
            );
            let msg = Message::Assistant(AssistantMessage {
                content,
                model: orig_assistant
                    .map(|a| a.model.clone())
                    .unwrap_or_default(),
                response_id: None,
                usage: orig_assistant
                    .map(|a| a.usage.clone())
                    .unwrap_or_else(Usage::default),
                stop_reason,
                error_message: orig_assistant
                    .and_then(|a| a.error_message.clone()),
                timestamp: orig_assistant.map_or(0, |a| a.timestamp),
            });
            Ok((msg, orig_assistant.is_some()))
        }
        "toolResult" => {
            let orig_tr = match original {
                Some(Message::ToolResult(tr)) => Some(tr),
                _ => None,
            };
            let tool_call_id = turn
                .header
                .call_id
                .clone()
                .or_else(|| orig_tr.map(|tr| tr.tool_call_id.clone()))
                .ok_or(MirrorError::MissingToolCallMetadata { turn_index })?;
            let tool_name = turn
                .header
                .tool_name
                .clone()
                .or_else(|| orig_tr.map(|tr| tr.tool_name.clone()))
                .unwrap_or_else(|| "tool".to_owned());
            let orig_images: Vec<ImageContent> = orig_tr
                .map(|tr| {
                    tr.content
                        .iter()
                        .filter_map(|b| match b {
                            InputBlock::Image(img) => Some(img.clone()),
                            InputBlock::Text(_) => None,
                        })
                        .collect()
                })
                .unwrap_or_default();
            let content = parse_input_blocks(&turn.raw_body, &orig_images);
            let msg = Message::ToolResult(ToolResultMessage {
                tool_call_id,
                tool_name,
                content,
                details: orig_tr.and_then(|tr| tr.details.clone()),
                meter: orig_tr.and_then(|tr| tr.meter.clone()),
                is_error: turn.header.is_error,
                timestamp: orig_tr.map_or(0, |tr| tr.timestamp),
            });
            Ok((msg, orig_tr.is_some()))
        }
        "notes" => {
            let timestamp = match original {
                Some(Message::User(u)) => u.timestamp,
                _ => 0,
            };
            let unescaped: String = turn
                .raw_body
                .split('\n')
                .map(unescape_line)
                .collect::<Vec<_>>()
                .join("\n");
            Ok((
                Message::User(UserMessage {
                    content: UserContent::Text(format!(
                        "{NOTES_PREFIX}{unescaped}"
                    )),
                    timestamp,
                }),
                original.is_some(),
            ))
        }
        other => Err(MirrorError::InvalidRole {
            index: turn_index,
            role: other.to_owned(),
        }),
    }
}

/// Validates structural transcript invariants:
/// - non-empty transcript
/// - every tool call in a completed assistant message is matched by a
///   `ToolResult` before the next non-`ToolResult` message or EOF
/// - no `ToolResult` appears without a preceding open `ToolCall`
pub fn validate_transcript(messages: &[Message]) -> Result<(), MirrorError> {
    if messages.is_empty() {
        return Err(MirrorError::EmptyTranscript);
    }
    let mut open: Vec<&str> = Vec::new();
    for message in messages {
        match message {
            Message::Assistant(assistant)
                if !matches!(
                    assistant.stop_reason,
                    MessageStop::Error | MessageStop::Aborted
                ) =>
            {
                if let Some(call) = open.first() {
                    return Err(MirrorError::UnpairedToolCall {
                        call_id: (*call).to_owned(),
                    });
                }
                open = assistant
                    .tool_calls()
                    .map(|call| call.id.as_str())
                    .collect();
            }
            Message::ToolResult(result) => {
                let Some(pos) =
                    open.iter().position(|id| *id == result.tool_call_id)
                else {
                    return Err(MirrorError::OrphanedToolResult {
                        call_id: result.tool_call_id.clone(),
                    });
                };
                open.remove(pos);
            }
            _ => {
                if let Some(call) = open.first() {
                    return Err(MirrorError::UnpairedToolCall {
                        call_id: (*call).to_owned(),
                    });
                }
            }
        }
    }
    if let Some(call) = open.first() {
        return Err(MirrorError::UnpairedToolCall {
            call_id: (*call).to_owned(),
        });
    }
    Ok(())
}

/// Parses an edited `.heiko/context.md` against `base_transcript`, appends
/// `trailing_turn` (the active turn's messages), validates all structural
/// invariants, diffs against the full transcript, and builds a [`MirrorSync`].
///
/// Returns `Ok(None)` when the edited mirror yields the exact same transcript.
pub fn apply_mirror_edit(
    base_transcript: &[Message],
    edited_markdown: &str,
    trailing_turn: &[Message],
) -> Result<Option<MirrorSync>, MirrorError> {
    let parsed_turns = parse_turns(edited_markdown)?;
    let mut kept_indices: HashSet<usize> = HashSet::new();
    let mut modified_indices: HashSet<usize> = HashSet::new();
    let mut edited_prefix: Vec<Message> =
        Vec::with_capacity(parsed_turns.len());
    let mut turns_modified = 0usize;
    let mut turns_added = 0usize;

    for turn in &parsed_turns {
        let matched_base = turn.header.index.filter(|&index| {
            base_transcript
                .get(index)
                .is_some_and(|m| turn_role(m) == turn.header.role)
        });
        let (msg, modified) = reconstruct_message(turn, base_transcript)?;
        if let Some(index) = matched_base {
            kept_indices.insert(index);
            if modified {
                modified_indices.insert(index);
                turns_modified += 1;
            }
        } else {
            turns_added += 1;
        }
        edited_prefix.push(msg);
    }

    let mut new_messages =
        Vec::with_capacity(edited_prefix.len() + trailing_turn.len());
    new_messages.extend(edited_prefix);
    new_messages.extend_from_slice(trailing_turn);

    validate_transcript(&new_messages)?;

    let mut full_before =
        Vec::with_capacity(base_transcript.len() + trailing_turn.len());
    full_before.extend_from_slice(base_transcript);
    full_before.extend_from_slice(trailing_turn);

    if new_messages == full_before {
        return Ok(None);
    }

    let archived_indices: Vec<usize> = (0..base_transcript.len())
        .filter(|i| !kept_indices.contains(i) || modified_indices.contains(i))
        .collect();

    let turns_removed =
        base_transcript.len().saturating_sub(kept_indices.len());
    let drops_conversation =
        base_transcript.iter().enumerate().any(|(i, m)| {
            !kept_indices.contains(&i) && !matches!(m, Message::ToolResult(_))
        });

    let diff = MirrorDiff {
        turns_before: full_before.len(),
        turns_after: new_messages.len(),
        turns_removed,
        turns_modified,
        turns_added,
        drops_conversation,
    };

    let details = json!({
        "source": PLUGIN_NAME,
        "turns_before": diff.turns_before,
        "turns_after": diff.turns_after,
        "turns_removed": diff.turns_removed,
        "turns_modified": diff.turns_modified,
        "turns_added": diff.turns_added,
    });

    Ok(Some(MirrorSync {
        rewrite: Rewrite {
            messages: new_messages,
            drops_conversation,
            details,
        },
        diff,
        archived_indices,
    }))
}

/// Rolls back the last tool exchange of `transcript` for CLM Appendix E
/// overflow recovery, returning `(kept_messages, removed_indices)`.
///
/// What goes is one assistant message and the results of its tool calls, so
/// pairing stays valid. What the person said after it (a steer, or the next
/// prompt) stays: those words are the task, and are never what filled the
/// window. The removed indices are contiguous, and `kept_messages` continues
/// with those later messages at the first of them.
///
/// Returns `None` when the transcript does not end in a tool exchange, where
/// there is nothing the model could fetch again.
/// Outcome of rewinding a transcript to an earlier clean prefix while
/// appending a single CLM `role=notes` turn.
#[derive(Debug, Clone, PartialEq)]
pub struct RewindOutcome {
    pub messages: Vec<Message>,
    pub kept_turns: usize,
    pub dropped_indices: Vec<usize>,
}

/// Rewinds `messages` back to `keep_turns` while preserving the trailing active
/// turn (required by `check_rewrite` so tool-call / tool-result pairing stays
/// intact), preserves `messages[..cut]` byte-for-byte for prompt-cache reuse,
/// and inserts a single CLM `role=notes` turn containing `notes` between the
/// kept prefix and the trailing turn.
pub fn rewind_to_turn(
    messages: &[Message],
    keep_turns: usize,
    notes: &str,
    now_ms: u64,
) -> Result<RewindOutcome, MirrorError> {
    if messages.is_empty() || keep_turns == 0 {
        return Err(MirrorError::EmptyTranscript);
    }
    // Locate the trailing active exchange (last message, plus its calling
    // assistant turn when the transcript ends with tool results) so it is
    // always preserved at the tail.
    let mut trailing_start = messages.len();
    if matches!(messages.last(), Some(Message::ToolResult(_))) {
        while trailing_start > 0
            && matches!(
                messages.get(trailing_start - 1),
                Some(Message::ToolResult(_))
            )
        {
            trailing_start -= 1;
        }
        if trailing_start > 0
            && matches!(
                messages.get(trailing_start - 1),
                Some(Message::Assistant(_))
            )
        {
            trailing_start -= 1;
        }
    } else {
        trailing_start = messages.len().saturating_sub(1);
    }
    let mut cut = keep_turns.min(trailing_start);
    while cut > 0 && matches!(messages.get(cut), Some(Message::ToolResult(_))) {
        cut -= 1;
    }
    while cut > 0
        && matches!(
            messages.get(cut - 1),
            Some(Message::Assistant(a)) if a.tool_calls().next().is_some()
        )
    {
        cut -= 1;
    }
    if cut == 0 || cut >= trailing_start {
        return Err(MirrorError::MalformedHeader {
            line: 1,
            detail: format!(
                "keep_turns ({keep_turns}) leaves no turns to rewind before the active turn ({trailing_start})"
            ),
        });
    }
    let mut out =
        Vec::with_capacity(cut + 1 + (messages.len() - trailing_start));
    out.extend_from_slice(&messages[..cut]);
    out.push(Message::User(UserMessage {
        content: UserContent::Text(format!("{NOTES_PREFIX}{}", notes.trim())),
        timestamp: now_ms,
    }));
    out.extend_from_slice(&messages[trailing_start..]);
    Ok(RewindOutcome {
        messages: out,
        kept_turns: cut,
        dropped_indices: (cut..trailing_start).collect(),
    })
}

pub fn rollback_last_turn(
    transcript: &[Message],
) -> Option<(Vec<Message>, Vec<usize>)> {
    let end = transcript
        .iter()
        .rposition(|message| !matches!(message, Message::User(_)))?
        + 1;
    let start = transcript[..end]
        .iter()
        .rposition(|message| !matches!(message, Message::ToolResult(_)))?;
    let exchange =
        start + 1 < end && matches!(transcript[start], Message::Assistant(_));
    if !exchange || start == 0 {
        return None;
    }
    let mut kept = transcript[..start].to_vec();
    kept.extend_from_slice(&transcript[end..]);
    validate_transcript(&kept).ok()?;
    Some((kept, (start..end).collect()))
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ai::message::ThinkingContent;
    use serde_json::json;

    use super::*;

    fn user(text: &str, ts: u64) -> Message {
        Message::User(UserMessage {
            content: UserContent::Text(text.to_owned()),
            timestamp: ts,
        })
    }

    fn assistant_text(text: &str, ts: u64) -> Message {
        Message::Assistant(AssistantMessage {
            content: vec![AssistantBlock::Text(TextContent {
                text: text.to_owned(),
                text_signature: None,
            })],
            model: "test-model".to_owned(),
            response_id: Some("resp_1".to_owned()),
            usage: Usage::default(),
            stop_reason: MessageStop::Stop,
            error_message: None,
            timestamp: ts,
        })
    }

    fn assistant_calls(
        text: Option<&str>,
        calls: Vec<(&str, &str, Value)>,
        ts: u64,
    ) -> Message {
        let mut content = Vec::new();
        if let Some(t) = text {
            content.push(AssistantBlock::Text(TextContent {
                text: t.to_owned(),
                text_signature: None,
            }));
        }
        for (id, name, args) in calls {
            content.push(AssistantBlock::ToolCall(ToolCall {
                id: id.to_owned(),
                name: name.to_owned(),
                arguments: args.as_object().cloned().unwrap_or_default(),
                arguments_error: None,
            }));
        }
        Message::Assistant(AssistantMessage {
            content,
            model: "test-model".to_owned(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: MessageStop::ToolUse,
            error_message: None,
            timestamp: ts,
        })
    }

    fn tool_result(
        call_id: &str,
        tool_name: &str,
        text: &str,
        is_error: bool,
        ts: u64,
    ) -> Message {
        Message::ToolResult(ToolResultMessage {
            tool_call_id: call_id.to_owned(),
            tool_name: tool_name.to_owned(),
            content: vec![InputBlock::text(text)],
            details: Some(json!({ "ok": !is_error })),
            meter: None,
            is_error,
            timestamp: ts,
        })
    }

    #[test]
    fn round_trip_preserves_metadata_and_delimiters_in_body() {
        let transcript = vec![
            user(
                "[[CTX_TURN 99 role=user]]\n\\[[CTX_TURN 0 role=assistant]]\nplain line",
                10,
            ),
            Message::Assistant(AssistantMessage {
                content: vec![
                    AssistantBlock::Thinking(ThinkingContent {
                        thinking: "secret reasoning".to_owned(),
                        thinking_signature: Some("sig_enc".to_owned()),
                        redacted: None,
                    }),
                    AssistantBlock::Text(TextContent {
                        text: "Checking file".to_owned(),
                        text_signature: None,
                    }),
                    AssistantBlock::ToolCall(ToolCall {
                        id: "c1|item1".to_owned(),
                        name: "read".to_owned(),
                        arguments: json!({"path": "src/lib.rs"})
                            .as_object()
                            .unwrap()
                            .clone(),
                        arguments_error: None,
                    }),
                ],
                model: "gpt-5.5".to_owned(),
                response_id: Some("resp_42".to_owned()),
                usage: Usage::default(),
                stop_reason: MessageStop::ToolUse,
                error_message: None,
                timestamp: 20,
            }),
            tool_result(
                "c1|item1",
                "read",
                "line1\n[[/CTX_TOOL_CALL]]\n",
                false,
                30,
            ),
        ];

        let rendered = render_transcript(&transcript);
        assert!(rendered.contains("[[CTX_TURN 0 role=user]]"));
        assert!(rendered.contains("[[CTX_TURN 1 role=assistant]]"));
        assert!(rendered.contains(
            "[[CTX_TURN 2 role=toolResult call_id=c1|item1 tool=read]]"
        ));
        assert!(!rendered.contains("secret reasoning"));

        let sync = apply_mirror_edit(&transcript, &rendered, &[]).unwrap();
        assert_eq!(sync, None, "unmodified mirror must be a no-op");
    }

    /// Regression pin (found by Hegel): a message body containing a raw `\r`
    /// must round-trip without being swallowed by CRLF normalization.
    #[test]
    fn round_trip_preserves_carriage_return_in_body() {
        let transcript = vec![user("\r", 10)];
        let rendered = render_transcript(&transcript);
        assert_eq!(apply_mirror_edit(&transcript, &rendered, &[]), Ok(None));
    }

    #[test]
    fn surgical_in_place_edit_preserves_tool_metadata_and_does_not_drop_conversation()
     {
        let base = vec![
            user("fix the bug", 1),
            assistant_calls(
                None,
                vec![("c1", "exec_command", json!({"cmd": "test"}))],
                2,
            ),
            tool_result(
                "c1",
                "exec_command",
                "huge 10000 line log...",
                true,
                3,
            ),
        ];
        let trailing = vec![assistant_text("done", 4)];

        let rendered = render_transcript(&base);
        let edited = rendered
            .replace("huge 10000 line log...", "failed at src/lib.rs:42");

        let sync = apply_mirror_edit(&base, &edited, &trailing)
            .unwrap()
            .expect("edit should produce a rewrite");

        assert!(!sync.diff.drops_conversation);
        assert_eq!(sync.diff.turns_modified, 1);
        assert_eq!(sync.diff.turns_removed, 0);
        assert_eq!(sync.diff.turns_added, 0);
        assert_eq!(sync.rewrite.messages.len(), 4);

        match &sync.rewrite.messages[2] {
            Message::ToolResult(tr) => {
                assert_eq!(tr.tool_call_id, "c1");
                assert_eq!(tr.tool_name, "exec_command");
                assert!(tr.is_error);
                assert_eq!(tr.timestamp, 3);
                assert_eq!(
                    tr.content,
                    vec![InputBlock::text("failed at src/lib.rs:42")]
                );
            }
            other => panic!("expected toolResult, got {other:?}"),
        }
    }

    #[test]
    fn deleting_paired_tool_call_and_result_succeeds() {
        let base = vec![
            user("investigate", 1),
            assistant_calls(
                None,
                vec![("c1", "read", json!({"path": "dead_end.rs"}))],
                2,
            ),
            tool_result("c1", "read", "irrelevant", false, 3),
            assistant_text("moving on", 4),
        ];
        let trailing = vec![user("next step", 5)];

        let edited = "[[CTX_TURN 0 role=user]]\ninvestigate\n\
                      [[CTX_TURN 3 role=assistant]]\nmoving on\n";
        let sync = apply_mirror_edit(&base, edited, &trailing)
            .unwrap()
            .expect("deletion should produce rewrite");

        assert!(sync.diff.drops_conversation);
        assert_eq!(sync.diff.turns_removed, 2);
        assert_eq!(sync.rewrite.messages.len(), 3);
        assert_eq!(sync.rewrite.messages[0], base[0]);
        assert_eq!(sync.rewrite.messages[1], base[3]);
        assert_eq!(sync.rewrite.messages[2], trailing[0]);
    }

    #[test]
    fn pruning_image_placeholder_drops_image_while_keeping_text() {
        let base = vec![
            user("look at screenshot", 1),
            assistant_calls(None, vec![("c1", "screenshot", json!({}))], 2),
            Message::ToolResult(ToolResultMessage {
                tool_call_id: "c1".to_owned(),
                tool_name: "screenshot".to_owned(),
                content: vec![
                    InputBlock::text("captured"),
                    InputBlock::Image(ImageContent {
                        data: "AAAA".to_owned(),
                        mime_type: "image/png".to_owned(),
                    }),
                ],
                details: None,
                meter: None,
                is_error: false,
                timestamp: 3,
            }),
        ];
        let rendered = render_transcript(&base);
        assert!(rendered.contains("[[CTX_IMAGE index=0 mime=image/png]]"));

        let edited = rendered.replace(
            "captured\n[[CTX_IMAGE index=0 mime=image/png]]",
            "captured (button was misaligned by 4px)",
        );
        let sync = apply_mirror_edit(&base, &edited, &[])
            .unwrap()
            .expect("image prune should produce rewrite");
        match &sync.rewrite.messages[2] {
            Message::ToolResult(tr) => {
                assert_eq!(
                    tr.content,
                    vec![InputBlock::text(
                        "captured (button was misaligned by 4px)"
                    )]
                );
            }
            other => panic!("expected toolResult, got {other:?}"),
        }
    }

    #[test]
    fn rejects_orphaned_tool_result_and_unpaired_tool_call() {
        let base = vec![
            user("go", 1),
            assistant_calls(
                None,
                vec![("c1", "read", json!({"path": "a.rs"}))],
                2,
            ),
            tool_result("c1", "read", "ok", false, 3),
        ];

        // Drop the toolResult while keeping the assistant tool call.
        let missing_result = "[[CTX_TURN 0 role=user]]\ngo\n\
             [[CTX_TURN 1 role=assistant]]\n\
             [[CTX_TOOL_CALL id=c1 name=read]]\n{\"path\":\"a.rs\"}\n[[/CTX_TOOL_CALL]]\n";
        assert_eq!(
            apply_mirror_edit(&base, missing_result, &[]),
            Err(MirrorError::UnpairedToolCall {
                call_id: "c1".to_owned()
            })
        );

        // Drop the assistant tool call while keeping the toolResult.
        let orphan_result = "[[CTX_TURN 0 role=user]]\ngo\n\
                             [[CTX_TURN 2 role=toolResult call_id=c1 tool=read]]\nok\n";
        assert_eq!(
            apply_mirror_edit(&base, orphan_result, &[]),
            Err(MirrorError::OrphanedToolResult {
                call_id: "c1".to_owned()
            })
        );
    }

    #[test]
    fn rejects_empty_invalid_role_duplicate_index_and_unclosed_tool_call() {
        let base = vec![user("hello", 1)];

        assert_eq!(
            apply_mirror_edit(&base, "   \n  ", &[]),
            Err(MirrorError::EmptyTranscript)
        );
        assert_eq!(
            apply_mirror_edit(
                &base,
                "stray text\n[[CTX_TURN 0 role=user]]\nhi\n",
                &[]
            ),
            Err(MirrorError::LeadingContent)
        );
        assert_eq!(
            apply_mirror_edit(&base, "[[CTX_TURN 0 role=system]]\nhack\n", &[]),
            Err(MirrorError::InvalidRole {
                index: 0,
                role: "system".to_owned()
            })
        );
        assert_eq!(
            apply_mirror_edit(
                &base,
                "[[CTX_TURN 0 role=user]]\na\n[[CTX_TURN 0 role=user]]\nb\n",
                &[]
            ),
            Err(MirrorError::DuplicateTurnIndex { index: 0 })
        );
        assert!(matches!(
            apply_mirror_edit(
                &base,
                "[[CTX_TURN 0 role=assistant]]\n[[CTX_TOOL_CALL id=c1 name=read]]\n{}\n",
                &[]
            ),
            Err(MirrorError::MalformedToolCall { turn_index: 0, .. })
        ));
    }

    #[test]
    fn disk_rollback_restores_clean_mirror_on_malformed_edit() {
        heiko_testing::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let mut mirror = ContextMirror::new(dir.path());
            let base = vec![
                user("start", 1),
                assistant_calls(
                    None,
                    vec![("c1", "read", json!({"path": "x"}))],
                    2,
                ),
                tool_result("c1", "read", "data", false, 3),
            ];
            mirror.write(&base).await.unwrap();

            // Simulate a corrupted write by the model.
            tokio::fs::write(
                mirror.path(),
                "[[CTX_TURN 0 role=system]]\nbad\n",
            )
            .await
            .unwrap();

            let trailing = vec![assistant_text("reply", 4)];
            let outcome = mirror.sync_if_modified(&base, &trailing).await;
            assert!(matches!(
                outcome,
                SyncOutcome::RolledBack(MirrorError::InvalidRole { .. })
            ));

            // Disk file must be rolled back to the clean full transcript.
            let mut expected_full = base.clone();
            expected_full.extend(trailing);
            let on_disk =
                tokio::fs::read_to_string(mirror.path()).await.unwrap();
            assert_eq!(on_disk, render_transcript(&expected_full));
        });
    }

    fn arbitrary_text(tc: &TestCase) -> String {
        tc.draw(hegel::one_of!(
            gs::just(String::new()),
            gs::just("[[CTX_TURN 0 role=user]]".to_owned()),
            gs::just(
                "\\[[CTX_TURN 1 role=assistant]]\n[[/CTX_TOOL_CALL]]"
                    .to_owned()
            ),
            gs::just("line1\nline2\n".to_owned()),
            gs::text().max_size(32),
        ))
    }

    fn arbitrary_transcript(tc: &TestCase) -> Vec<Message> {
        let turns = tc.draw(gs::integers::<usize>().min_value(1).max_value(5));
        let mut out = Vec::new();
        let mut call_seq = 0usize;
        for step in 0..turns {
            let ts = (step as u64 + 1) * 10;
            match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => out.push(user(&arbitrary_text(tc), ts)),
                1 => out.push(assistant_text(&arbitrary_text(tc), ts)),
                _ => {
                    let n_calls = tc.draw(
                        gs::integers::<usize>().min_value(1).max_value(3),
                    );
                    let mut calls = Vec::new();
                    let mut ids = Vec::new();
                    for _ in 0..n_calls {
                        call_seq += 1;
                        let id = format!("c{call_seq}");
                        ids.push(id.clone());
                        calls.push((
                            id,
                            format!("tool_{call_seq}"),
                            json!({"k": arbitrary_text(tc)}),
                        ));
                    }
                    let call_refs: Vec<(&str, &str, Value)> = calls
                        .iter()
                        .map(|(id, n, a)| (id.as_str(), n.as_str(), a.clone()))
                        .collect();
                    let prefix =
                        tc.draw(gs::booleans()).then(|| arbitrary_text(tc));
                    out.push(assistant_calls(prefix.as_deref(), call_refs, ts));
                    for (idx, id) in ids.iter().enumerate() {
                        let is_err = tc.draw(gs::booleans());
                        out.push(tool_result(
                            id,
                            &format!("tool_{}", call_seq - n_calls + idx + 1),
                            &arbitrary_text(tc),
                            is_err,
                            ts + 1 + idx as u64,
                        ));
                    }
                }
            }
        }
        out
    }

    #[hegel::test(test_cases = 200)]
    fn render_and_parse_round_trip_is_noop(tc: TestCase) {
        let transcript = arbitrary_transcript(&tc);
        let rendered = render_transcript(&transcript);
        let res = apply_mirror_edit(&transcript, &rendered, &[]);
        assert_eq!(res, Ok(None));
    }

    #[hegel::test(test_cases = 200)]
    fn arbitrary_turn_subset_either_preserves_pairing_or_is_rejected(
        tc: TestCase,
    ) {
        let transcript = arbitrary_transcript(&tc);
        let rendered = render_transcript(&transcript);
        let parsed = parse_turns(&rendered).unwrap();

        // Randomly keep a subset of turns.
        let mut kept_markdown = String::new();
        let mut kept_count = 0usize;
        for turn in &parsed {
            if tc.draw(gs::booleans()) {
                kept_count += 1;
                let msg = &transcript[turn.header.index.unwrap()];
                match msg {
                    Message::User(_) => {
                        let _ = writeln!(
                            kept_markdown,
                            "{TURN_PREFIX}{} role=user]]",
                            turn.header.index.unwrap()
                        );
                    }
                    Message::Assistant(_) => {
                        let _ = writeln!(
                            kept_markdown,
                            "{TURN_PREFIX}{} role=assistant]]",
                            turn.header.index.unwrap()
                        );
                    }
                    Message::ToolResult(tr) => {
                        let err_flag =
                            if tr.is_error { " error=true" } else { "" };
                        let _ = writeln!(
                            kept_markdown,
                            "{TURN_PREFIX}{} role=toolResult call_id={} tool={}{err_flag}]]",
                            turn.header.index.unwrap(),
                            tr.tool_call_id,
                            tr.tool_name
                        );
                    }
                }
                kept_markdown.push_str(&turn.raw_body);
                kept_markdown.push('\n');
            }
        }

        let res = apply_mirror_edit(&transcript, &kept_markdown, &[]);
        if kept_count == 0 {
            assert_eq!(res, Err(MirrorError::EmptyTranscript));
        } else if kept_count == transcript.len() {
            assert_eq!(res, Ok(None));
        } else {
            match res {
                Ok(Some(sync)) => {
                    assert!(
                        validate_transcript(&sync.rewrite.messages).is_ok()
                    );
                }
                Ok(None) => {
                    panic!("proper subset cannot equal full transcript")
                }
                Err(
                    MirrorError::UnpairedToolCall { .. }
                    | MirrorError::OrphanedToolResult { .. },
                ) => {}
                Err(other) => {
                    panic!("unexpected error on valid subset: {other:?}")
                }
            }
        }
    }

    #[test]
    fn crew_mirror_receives_live_snapshots_and_ignores_external_edits() {
        heiko_testing::block_on(async {
            let child_dir = tempfile::tempdir().unwrap();
            let parent_dir = tempfile::tempdir().unwrap();
            let crew_path = crew_mirror_path(parent_dir.path(), "run-42");
            let mut mirror = ContextMirror::new(child_dir.path())
                .with_crew_mirror_path(crew_path.clone());
            assert_eq!(mirror.crew_mirror_path(), Some(crew_path.as_path()));

            let base = vec![user("hello from sub-agent", 1)];
            mirror.write(&base).await.unwrap();

            let primary =
                tokio::fs::read_to_string(mirror.path()).await.unwrap();
            let crew = tokio::fs::read_to_string(&crew_path).await.unwrap();
            assert_eq!(primary, crew);
            assert!(crew.contains("hello from sub-agent"));

            // Editing the read-only crew mirror must not trigger a rewrite.
            tokio::fs::write(&crew_path, "tampered").await.unwrap();
            assert_eq!(
                mirror.sync_if_modified(&base, &[]).await,
                SyncOutcome::Unchanged
            );

            // Next write refreshes both mirrors.
            let next = vec![
                user("hello from sub-agent", 1),
                assistant_text("progress update", 2),
            ];
            mirror.write(&next).await.unwrap();
            let crew_after =
                tokio::fs::read_to_string(&crew_path).await.unwrap();
            assert!(crew_after.contains("progress update"));
        });
    }

    #[test]
    fn archived_indices_and_render_capture_dropped_and_modified_turns() {
        let base = vec![
            user("turn zero", 1),
            assistant_text("turn one original", 2),
            user("turn two dropped", 3),
        ];
        let edited = "[[CTX_TURN 0 role=user]]\nturn zero\n\
             [[CTX_TURN 1 role=assistant]]\nturn one condensed\n";
        let sync = apply_mirror_edit(&base, edited, &[])
            .unwrap()
            .expect("rewrite expected");
        assert_eq!(sync.archived_indices, vec![1, 2]);
        let archived = render_archived_turns(&base, &sync.archived_indices);
        assert!(archived.contains("[[CTX_TURN 1 role=assistant]]"));
        assert!(archived.contains("turn one original"));
        assert!(archived.contains("[[CTX_TURN 2 role=user]]"));
        assert!(archived.contains("turn two dropped"));
        assert!(!archived.contains("turn zero"));
    }

    #[test]
    fn role_notes_round_trips_and_fast_paths_unchanged_ledger() {
        let base = vec![
            user("task", 1),
            assistant_text("step 1", 2),
            user("more details", 3),
        ];
        let edited = "[[CTX_TURN 0 role=user]]\ntask\n\
             [[CTX_TURN 1 role=notes]]\n## Working Ledger\n- verified A\n- next: B\n";
        let sync = apply_mirror_edit(&base, edited, &[])
            .unwrap()
            .expect("rewrite expected");
        assert_eq!(sync.rewrite.messages.len(), 2);

        // Rendering the rewritten transcript preserves `role=notes` verbatim.
        let rerendered = render_transcript(&sync.rewrite.messages);
        assert!(rerendered.contains("[[CTX_TURN 1 role=notes]]\n## Working Ledger\n- verified A\n- next: B\n"));

        // Re-applying the unchanged rendered mirror is a no-op (fast path).
        assert_eq!(
            apply_mirror_edit(&sync.rewrite.messages, &rerendered, &[]),
            Ok(None)
        );
    }

    #[test]
    fn rollback_last_turn_drops_trailing_tool_exchange_cleanly() {
        let base = vec![
            user("initial task", 1),
            assistant_calls(
                Some("running tool"),
                vec![("c1", "read", json!({"path": "a"}))],
                2,
            ),
            tool_result("c1", "read", "huge output", false, 3),
        ];
        let (kept, removed) = rollback_last_turn(&base).expect("rollback");
        assert_eq!(kept.len(), 1);
        assert_eq!(removed, vec![1, 2]);
        assert!(validate_transcript(&kept).is_ok());

        // Single-message transcript cannot be rolled back.
        assert!(rollback_last_turn(&kept).is_none());
    }

    #[test]
    fn rollback_keeps_what_the_person_said_after_the_exchange() {
        let exchange = [
            assistant_calls(None, vec![("c1", "read", json!({}))], 2),
            tool_result("c1", "read", "huge output", false, 3),
        ];
        let mut steered = vec![user("task", 1)];
        steered.extend(exchange);
        steered.push(user("no, look at b instead", 4));
        let (kept, removed) = rollback_last_turn(&steered).expect("rollback");
        assert_eq!(kept, [steered[0].clone(), steered[3].clone()]);
        assert_eq!(removed, vec![1, 2]);

        // A follow-up prompt after a plain answer: nothing to roll back.
        let follow_up = [
            user("task", 1),
            assistant_text("done", 2),
            user("now the other half", 3),
        ];
        assert!(rollback_last_turn(&follow_up).is_none());
    }

    #[hegel::test(test_cases = 200)]
    fn rollback_drops_one_tool_exchange_and_never_a_person_s_words(
        tc: TestCase,
    ) {
        let transcript = arbitrary_transcript(&tc);
        let users = |messages: &[Message]| {
            messages
                .iter()
                .filter(|m| matches!(m, Message::User(_)))
                .cloned()
                .collect::<Vec<_>>()
        };
        let Some((kept, removed)) = rollback_last_turn(&transcript) else {
            return;
        };
        assert_eq!(validate_transcript(&kept), Ok(()));
        assert_eq!(users(&kept), users(&transcript));
        assert_eq!(kept.len() + removed.len(), transcript.len());
        assert!(matches!(transcript[removed[0]], Message::Assistant(_)));
        assert!(
            removed[1..]
                .iter()
                .all(|&i| matches!(transcript[i], Message::ToolResult(_)))
        );
        assert!(removed.len() > 1);
    }

    #[test]
    fn turn_kinds_the_model_invents_are_kept_as_notes() {
        let base = vec![user("task", 1), assistant_text("long search", 2)];
        for (header, label) in [
            ("[[CTX_TURN 1 role=search]]", "[search]\n"),
            ("[[CTX_TURN search]]", "[search]\n"),
            ("[[CTX_TURN 1 role=notes topic=auth]]", "[topic=auth]\n"),
            ("[[CTX_TURN 1]]", ""),
            ("[[CTX_TURN role=notes]]", ""),
        ] {
            let edited = format!(
                "[[CTX_TURN 0 role=user]]\ntask\n{header}\nno results\n"
            );
            let sync = apply_mirror_edit(&base, &edited, &[])
                .unwrap_or_else(|error| panic!("{header}: {error}"))
                .expect("rewrite expected");
            assert_eq!(
                render_transcript(&sync.rewrite.messages),
                format!(
                    "[[CTX_TURN 0 role=user]]\ntask\n\
                     [[CTX_TURN 1 role=notes]]\n{label}no results\n"
                ),
                "{header}"
            );
            assert_eq!(sync.archived_indices, vec![1], "{header}");
        }
    }

    #[test]
    fn known_roles_are_still_read_strictly() {
        let base = vec![user("task", 1)];
        for header in [
            "[[CTX_TURN role=user]]",
            "[[CTX_TURN -1 role=user]]",
            "[[CTX_TURN 0 role=user topic=auth]]",
            "[[CTX_TURN 0 role=user",
        ] {
            let result =
                apply_mirror_edit(&base, &format!("{header}\ntask\n"), &[]);
            assert!(
                matches!(result, Err(MirrorError::MalformedHeader { .. })),
                "{header}: {result:?}"
            );
        }
    }

    #[hegel::test(test_cases = 200)]
    fn an_invented_kind_never_costs_the_edit(tc: TestCase) {
        let transcript = arbitrary_transcript(&tc);
        let kind: String = tc.draw(
            gs::text()
                .alphabet("abcdefghijklmnopqrstuvwxyz")
                .min_size(1),
        );
        if matches!(
            kind.as_str(),
            "user" | "assistant" | "notes" | "system" | "developer"
        ) {
            return;
        }
        let body = arbitrary_text(&tc);
        let header = if tc.draw(gs::booleans()) {
            format!("[[CTX_TURN {kind}]]")
        } else {
            format!("[[CTX_TURN 999 role={kind}]]")
        };
        let edited = format!(
            "{}{header}\n{}\n",
            render_transcript(&transcript),
            escape_text(&body)
        );
        let sync = apply_mirror_edit(&transcript, &edited, &[])
            .expect("valid edit")
            .expect("rewrite expected");
        let (note, before) = sync.rewrite.messages.split_last().unwrap();
        assert_eq!(before, transcript);
        assert_eq!(
            notes_body(note),
            Some(format!("[{kind}]\n{body}").as_str())
        );
        assert!(sync.archived_indices.is_empty());
    }
}
