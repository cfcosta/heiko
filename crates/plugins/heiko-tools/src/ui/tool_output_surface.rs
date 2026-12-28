//! Plugin-owned `tool_output` client surface for `heiko-tools` (ADR 0089).
//!
//! Projects bounded output/search cards, pagination state, and native
//! mark/receipt slot descriptors into `window.state.tool_output`.

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_ui_data::{format::size as format_bytes, theme::ToolKind};
use heiko_ui_plugin::{
    CallData,
    Later,
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_LABEL_BYTES,
        MAX_LINE_BYTES,
        MountedNativeSlot,
        NativeSlot,
        SurfaceRun,
        ToolCard,
        ToolState,
        display_capped as capped,
        first_line_or,
        paginate,
        unique_tool_cards,
    },
    step::{Body, Match as StepMatch, Name as StepName, Receipt, Step},
    tree::Tone as TreeTone,
};
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

use super::{
    NAME as OWNER,
    decode::{
        GrepLine,
        Needles,
        ReadView,
        artifact_range,
        found,
        grep_lines,
        output_lines as fallback_output_lines,
    },
    listing::DirListing,
};

const UI_NAMESPACE: &str = "heiko-tool-output";
const PAGE_PREFIX: &str = "page:";

const MAX_CARDS: usize = 128;
const PAGE_SIZE: usize = 64;
const MAX_SPANS_PER_MATCH: usize = 32;
const MAX_RECEIPT_PARTS: usize = 8;
const MAX_FOOT_ITEMS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SupportedTool {
    ExecCommand,
    WriteStdin,
    Read,
    Ls,
    Find,
    Grep,
    ArtifactRead,
}

impl SupportedTool {
    const ALL: [Self; 7] = [
        Self::ExecCommand,
        Self::WriteStdin,
        Self::Read,
        Self::Ls,
        Self::Find,
        Self::Grep,
        Self::ArtifactRead,
    ];

    fn parse(name: &str) -> Option<Self> {
        match name {
            "exec_command" => Some(Self::ExecCommand),
            "write_stdin" => Some(Self::WriteStdin),
            "read" => Some(Self::Read),
            "ls" => Some(Self::Ls),
            "find" => Some(Self::Find),
            "grep" => Some(Self::Grep),
            "artifact_read" => Some(Self::ArtifactRead),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::ExecCommand => "exec_command",
            Self::WriteStdin => "write_stdin",
            Self::Read => "read",
            Self::Ls => "ls",
            Self::Find => "find",
            Self::Grep => "grep",
            Self::ArtifactRead => "artifact_read",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CardFamily {
    Command,
    Read,
    Listing,
    Find,
    Grep,
    ArtifactRead,
    Unavailable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReceiptTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ReceiptPart {
    text: String,
    tone: ReceiptTone,
}

impl ReceiptPart {
    fn toned(text: impl Into<String>, tone: ReceiptTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
struct OutputLine {
    #[serde(skip_serializing_if = "Option::is_none")]
    number: Option<u32>,
    text: String,
    bad: bool,
    quiet: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct SearchMatch {
    path: String,
    number: usize,
    text: String,
    matched: bool,
    spans: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ToolOutputCard {
    call_id: String,
    tool: String,
    subject: String,
    owner: String,
    family: CardFamily,
    mark: String,
    going: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    process_id: Option<u64>,
    receipt: Vec<ReceiptPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    failed: Option<String>,
    lines: Vec<OutputLine>,
    matches: Vec<SearchMatch>,
    names: Vec<String>,
    foot: Vec<String>,
    clipped: bool,
    total_lines: usize,
    page: usize,
    expanded: bool,
    copy_allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mark_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    receipt_slot: Option<String>,
}

impl ToolOutputCard {
    fn page_count(&self) -> usize {
        self.total_lines.div_ceil(PAGE_SIZE).max(1)
    }

    fn has_body(&self) -> bool {
        !self.lines.is_empty()
            || !self.matches.is_empty()
            || !self.names.is_empty()
            || !self.foot.is_empty()
            || self.total_lines > 0
            || self.unavailable_reason.is_some()
            || self.family == CardFamily::Unavailable
    }

    fn receipt_text(&self) -> String {
        self.receipt
            .iter()
            .map(|p| p.text.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }

    fn paginate_field<T: Clone>(
        &mut self,
        items: &[T],
        requested_page: usize,
    ) -> Vec<T> {
        self.total_lines = items.len();
        self.clipped = self.total_lines > PAGE_SIZE;
        let (paged, page, _) = paginate(items, PAGE_SIZE, requested_page);
        self.page = page;
        paged
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    page_size: usize,
    supported_tools: Vec<String>,
    cards: Vec<ToolOutputCard>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ToolOutputAction {
    ToolOutputToggleExpand { call_id: String },
    ToolOutputSetPage { call_id: String, page: usize },
}

/// Plugin-owned `tool_output` client surface.
pub struct ToolOutputSurface;

impl ClientSurface for ToolOutputSurface {
    fn key(&self) -> &'static str {
        "tool_output"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (_, view, slots) = capture_view(host)?;
        let value = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::with_slots(value, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "tool_output_toggle_expand" | "tool_output_set_page" => {}
            _ => return false,
        }
        let Ok(action) =
            serde_json::from_value::<ToolOutputAction>(payload.clone())
        else {
            return false;
        };

        match action {
            ToolOutputAction::ToolOutputToggleExpand { call_id } => {
                if !call_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view
                        .cards
                        .iter()
                        .any(|c| c.call_id == call_id && c.has_body())
                {
                    host.toggle_card(&run_id, &call_id);
                }
            }
            ToolOutputAction::ToolOutputSetPage { call_id, page } => {
                if !call_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view.cards.iter().any(|c| {
                        c.call_id == call_id
                            && c.expanded
                            && c.page_count() > 1
                            && page < c.page_count()
                    })
                {
                    host.local_ui_set_raw(
                        UI_NAMESPACE,
                        &format!("{PAGE_PREFIX}{}\u{1f}{call_id}", run_id.0),
                        Value::from(page as u64),
                    );
                }
            }
        }

        true
    }
}

fn capture_view(
    host: &dyn ClientSurfaceHost,
) -> Option<(RunId, View, Vec<MountedNativeSlot>)> {
    let run = host.active_run()?;
    let mut slots = Vec::new();
    let cards = unique_tool_cards(&run, MAX_CARDS, |card| {
        card.dropped.is_none() && SupportedTool::parse(&card.tool).is_some()
    })
    .into_iter()
    .filter_map(|card| {
        let tool = SupportedTool::parse(&card.tool)?;
        Some(project_card(host, &run, card, tool, &mut slots))
    })
    .collect();

    let view = View {
        run: run.id.0.to_string(),
        page_size: PAGE_SIZE,
        supported_tools: SupportedTool::ALL
            .iter()
            .map(|tool| tool.as_str().to_owned())
            .collect(),
        cards,
    };
    Some((run.id, view, slots))
}

// ---------------------------------------------------------------------------
// Boundary parsing (parse, don't validate)
// ---------------------------------------------------------------------------

mod lossy {
    use serde::{Deserialize, Deserializer};
    use serde_json::{Number, Value};

    pub fn opt_string<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::String(s) => Some(s),
            _ => None,
        })
    }

    pub fn opt_u64<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Number(n) => n.as_u64(),
            _ => None,
        })
    }

    pub fn opt_number<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<Number>, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Number(n) => Some(n),
            _ => None,
        })
    }

    pub fn bool_or_false<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<bool, D::Error> {
        Ok(match Value::deserialize(deserializer)? {
            Value::Bool(b) => b,
            _ => false,
        })
    }
}

fn parse_args<T: for<'de> Deserialize<'de> + Default>(args: &Value) -> T {
    T::deserialize(args).unwrap_or_default()
}

#[derive(Debug, Default, Deserialize)]
struct ExecCommandArgs {
    #[serde(default, deserialize_with = "lossy::opt_string")]
    cmd: Option<String>,
    #[serde(default, deserialize_with = "lossy::opt_u64")]
    process_id: Option<u64>,
    #[serde(default, deserialize_with = "lossy::bool_or_false")]
    notify: bool,
}

#[derive(Debug, Default, Deserialize)]
struct WriteStdinArgs {
    #[serde(default, deserialize_with = "lossy::opt_number")]
    process_id: Option<Number>,
    #[serde(default, deserialize_with = "lossy::opt_string")]
    chars: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct PathArgs {
    #[serde(default, deserialize_with = "lossy::opt_string")]
    path: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct SearchArgs {
    #[serde(default, deserialize_with = "lossy::opt_string")]
    pattern: Option<String>,
    #[serde(default, deserialize_with = "lossy::opt_string")]
    path: Option<String>,
    #[serde(default, deserialize_with = "lossy::bool_or_false")]
    literal: bool,
    #[serde(
        default,
        rename = "ignoreCase",
        deserialize_with = "lossy::bool_or_false"
    )]
    ignore_case: bool,
}

impl SearchArgs {
    fn subject(&self) -> Option<String> {
        match (self.pattern.as_deref(), self.path.as_deref()) {
            (Some(pat), Some(path)) => Some(format!("\"{pat}\" {path}")),
            (Some(pat), None) => Some(format!("\"{pat}\"")),
            (None, path) => path.map(str::to_owned),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
struct ArtifactReadArgs {
    #[serde(default, deserialize_with = "lossy::opt_string")]
    id: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CommandKind {
    ExecCommand,
    WriteStdin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TermStatus {
    Running,
    Exited,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct TermDetails {
    status: Option<TermStatus>,
    exit_code: Option<i64>,
    process: Option<u64>,
    elapsed_ms: Option<u64>,
}

impl TermDetails {
    fn parse(term: &Value) -> Result<Self, &'static str> {
        let Some(obj) = term.as_object() else {
            return Err("Command terminal details are malformed");
        };
        let status = match obj.get("status") {
            None => None,
            Some(v) => match v.as_str() {
                Some("running") => Some(TermStatus::Running),
                Some("exited") => Some(TermStatus::Exited),
                Some(_) => return Err("Command terminal status is unknown"),
                None => return Err("Command terminal status is malformed"),
            },
        };
        let exit_code = match obj.get("exitCode") {
            None | Some(Value::Null) => None,
            Some(v) => {
                Some(v.as_i64().ok_or("Command exit code is malformed")?)
            }
        };
        let process = match obj.get("process") {
            None | Some(Value::Null) => None,
            Some(v) => {
                Some(v.as_u64().ok_or("Command process id is malformed")?)
            }
        };
        let elapsed_ms = match obj.get("elapsedMs") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64().ok_or("Command elapsed duration is malformed")?,
            ),
        };
        Ok(Self {
            status,
            exit_code,
            process,
            elapsed_ms,
        })
    }
}

#[derive(Debug, Default)]
struct ReadDetails {
    offset: Option<usize>,
    total_lines: Option<usize>,
    returned_lines: Option<usize>,
}

impl ReadDetails {
    fn parse(details: &Value) -> Result<Self, &'static str> {
        let Some(obj) = details.as_object() else {
            return Err("File read details are malformed");
        };
        let parse_count = |key: &str| match obj.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_u64()
                .map(|n| Some(n as usize))
                .ok_or("File read line metadata is malformed"),
        };
        let offset = parse_count("offset")?;
        let total_lines = parse_count("total_lines")?;
        let returned_lines = parse_count("returned_lines")?;
        if obj.get("kind").is_some_and(|k| k.as_str() != Some("text")) {
            return Err("Unsupported file read payload kind");
        }
        Ok(Self {
            offset,
            total_lines,
            returned_lines,
        })
    }
}

struct ParsedCommand {
    kind: CommandKind,
    subject: Option<String>,
    process_id: Option<u64>,
    notify: bool,
    has_later: bool,
    result_term: Option<TermDetails>,
    ended_term: Option<TermDetails>,
    result_text: Option<String>,
    output_lines: Vec<String>,
}

struct ParsedRead {
    subject: Option<String>,
    view: Option<ReadView>,
}

struct ParsedListing {
    subject: Option<String>,
    listing: Option<DirListing>,
}

struct ParsedFind {
    subject: Option<String>,
    paths: Option<Vec<String>>,
}

struct ParsedGrep {
    subject: Option<String>,
    lines: Option<Vec<GrepLine>>,
    needles: Option<Needles>,
}

struct ParsedArtifactRead {
    subject: Option<String>,
    byte_len: Option<u64>,
}

enum ParsedTool {
    Command(ParsedCommand),
    Read(ParsedRead),
    Listing(ParsedListing),
    Find(ParsedFind),
    Grep(ParsedGrep),
    ArtifactRead(ParsedArtifactRead),
}

enum ParsedCall {
    Ready(ParsedTool),
    Unavailable {
        subject: Option<String>,
        process_id: Option<u64>,
        reason: &'static str,
    },
}

#[derive(Default, Deserialize)]
struct TermProcessField {
    #[serde(default, deserialize_with = "lossy::opt_u64")]
    process: Option<u64>,
}

#[derive(Default, Deserialize)]
struct TermEnvelopeProcess {
    #[serde(default)]
    term: Option<TermProcessField>,
}

fn best_effort_term_process(details: Option<&Value>) -> Option<u64> {
    details
        .and_then(|d| TermEnvelopeProcess::deserialize(d).ok())
        .and_then(|env| env.term)
        .and_then(|t| t.process)
}

impl ParsedCall {
    fn parse(tool: SupportedTool, data: &CallData) -> Self {
        match tool {
            SupportedTool::ExecCommand => {
                Self::parse_command(CommandKind::ExecCommand, data)
            }
            SupportedTool::WriteStdin => {
                Self::parse_command(CommandKind::WriteStdin, data)
            }
            SupportedTool::Read => Self::parse_read(data),
            SupportedTool::Ls => Self::parse_listing(data),
            SupportedTool::Find => Self::parse_find(data),
            SupportedTool::Grep => Self::parse_grep(data),
            SupportedTool::ArtifactRead => Self::parse_artifact_read(data),
        }
    }

    fn parse_command(kind: CommandKind, data: &CallData) -> Self {
        let (subject, arg_pid, notify) = match kind {
            CommandKind::ExecCommand => {
                let args: ExecCommandArgs = parse_args(&data.args);
                (args.cmd, args.process_id, args.notify)
            }
            CommandKind::WriteStdin => {
                let args: WriteStdinArgs = parse_args(&data.args);
                let subject = args
                    .process_id
                    .as_ref()
                    .and_then(Number::as_i64)
                    .map(|p| {
                        match args.chars.as_deref().filter(|c| !c.is_empty()) {
                            Some(chars) => {
                                format!("#{p} ← {}", chars.escape_debug())
                            }
                            None => format!("#{p}"),
                        }
                    });
                let pid = args.process_id.as_ref().and_then(Number::as_u64);
                (subject, pid, false)
            }
        };

        let result_details =
            data.result.as_ref().and_then(|r| r.details.as_ref());
        let ended_details = data.later.as_ref().and_then(Later::ended);
        let fallback_pid = best_effort_term_process(result_details)
            .or_else(|| best_effort_term_process(ended_details))
            .or(arg_pid);

        let ended_term = if let Some(later_details) = ended_details {
            let Some(raw_term) = later_details.get("term") else {
                return Self::Unavailable {
                    subject,
                    process_id: fallback_pid,
                    reason: "Background command end details are missing",
                };
            };
            match TermDetails::parse(raw_term) {
                Ok(term) => Some(term),
                Err(reason) => {
                    return Self::Unavailable {
                        subject,
                        process_id: fallback_pid,
                        reason,
                    };
                }
            }
        } else {
            None
        };

        let result_term = match data.result.as_ref() {
            Some(result) if !result.error => match result.details.as_ref() {
                None => None,
                Some(details) if !details.is_object() => {
                    return Self::Unavailable {
                        subject,
                        process_id: fallback_pid,
                        reason: "Command details are malformed",
                    };
                }
                Some(details) => match details.get("term") {
                    None => None,
                    Some(raw_term) => match TermDetails::parse(raw_term) {
                        Ok(term) => Some(term),
                        Err(reason) => {
                            return Self::Unavailable {
                                subject,
                                process_id: fallback_pid,
                                reason,
                            };
                        }
                    },
                },
            },
            Some(result) => result
                .details
                .as_ref()
                .and_then(|d| d.get("term"))
                .and_then(|t| TermDetails::parse(t).ok()),
            None => None,
        };

        let process_id = result_term
            .and_then(|t| t.process)
            .or_else(|| ended_term.and_then(|t| t.process))
            .or(arg_pid);

        Self::Ready(ParsedTool::Command(ParsedCommand {
            kind,
            subject,
            process_id,
            notify,
            has_later: data.later.is_some(),
            result_term,
            ended_term,
            result_text: data.result.as_ref().map(|r| r.text.clone()),
            output_lines: fallback_output_lines(data),
        }))
    }

    fn parse_read(data: &CallData) -> Self {
        let args: PathArgs = parse_args(&data.args);
        let view = match data.result.as_ref().filter(|r| !r.error) {
            None => None,
            Some(result) => {
                let details = match result.details.as_ref() {
                    None => ReadDetails::default(),
                    Some(raw) => match ReadDetails::parse(raw) {
                        Ok(parsed) => parsed,
                        Err(reason) => {
                            return Self::Unavailable {
                                subject: args.path,
                                process_id: None,
                                reason,
                            };
                        }
                    },
                };
                Some(ReadView::from_text(
                    &result.text,
                    details.offset,
                    details.total_lines,
                    details.returned_lines,
                ))
            }
        };
        Self::Ready(ParsedTool::Read(ParsedRead {
            subject: args.path,
            view,
        }))
    }

    fn parse_listing(data: &CallData) -> Self {
        let args: PathArgs = parse_args(&data.args);
        let listing = match data.result.as_ref().filter(|r| !r.error) {
            None => None,
            Some(result) => {
                let Some(details) = result.details.as_ref() else {
                    return Self::Unavailable {
                        subject: args.path,
                        process_id: None,
                        reason: "Directory listing details are missing",
                    };
                };
                let Some(parsed) = DirListing::parse(details) else {
                    return Self::Unavailable {
                        subject: args.path,
                        process_id: None,
                        reason: "Directory listing details are malformed",
                    };
                };
                Some(parsed)
            }
        };
        Self::Ready(ParsedTool::Listing(ParsedListing {
            subject: args.path,
            listing,
        }))
    }

    fn parse_find(data: &CallData) -> Self {
        let args: SearchArgs = parse_args(&data.args);
        let subject = args.subject();
        let paths = match data.result.as_ref().filter(|r| !r.error) {
            None => None,
            Some(result) => {
                if result.details.as_ref().is_some_and(|d| !d.is_object()) {
                    return Self::Unavailable {
                        subject,
                        process_id: None,
                        reason: "Find result details are malformed",
                    };
                }
                found(data)
            }
        };
        Self::Ready(ParsedTool::Find(ParsedFind { subject, paths }))
    }

    fn parse_grep(data: &CallData) -> Self {
        let args: SearchArgs = parse_args(&data.args);
        let subject = args.subject();
        let needles = args.pattern.as_deref().and_then(|pat| {
            Needles::from_pattern(pat, args.literal, args.ignore_case)
        });
        let lines = match data.result.as_ref().filter(|r| !r.error) {
            None => None,
            Some(result) => {
                let parsed = grep_lines(data).unwrap_or_default();
                let trimmed = result.text.trim();
                if !trimmed.is_empty()
                    && trimmed != "No matches found"
                    && parsed.is_empty()
                {
                    return Self::Unavailable {
                        subject,
                        process_id: None,
                        reason: "Search match output is malformed",
                    };
                }
                Some(parsed)
            }
        };
        Self::Ready(ParsedTool::Grep(ParsedGrep {
            subject,
            lines,
            needles,
        }))
    }

    fn parse_artifact_read(data: &CallData) -> Self {
        let args: ArtifactReadArgs = parse_args(&data.args);
        let byte_len = match data.result.as_ref().filter(|r| !r.error) {
            None => None,
            Some(_) => match artifact_range(data) {
                Some((_, start, end)) => Some(end.saturating_sub(start)),
                None => {
                    return Self::Unavailable {
                        subject: args.id,
                        process_id: None,
                        reason: "Artifact range details are malformed",
                    };
                }
            },
        };
        Self::Ready(ParsedTool::ArtifactRead(ParsedArtifactRead {
            subject: args.id,
            byte_len,
        }))
    }
}

impl ParsedTool {
    fn family(&self) -> CardFamily {
        match self {
            Self::Command(_) => CardFamily::Command,
            Self::Read(_) => CardFamily::Read,
            Self::Listing(_) => CardFamily::Listing,
            Self::Find(_) => CardFamily::Find,
            Self::Grep(_) => CardFamily::Grep,
            Self::ArtifactRead(_) => CardFamily::ArtifactRead,
        }
    }

    fn process_id(&self) -> Option<u64> {
        match self {
            Self::Command(cmd) => cmd.process_id,
            _ => None,
        }
    }

    fn into_fallback_step(self, cut: bool) -> Step {
        match self {
            Self::Command(cmd) => cmd.into_fallback_step(cut),
            Self::Read(read) => {
                let base = Step {
                    subject: read.subject,
                    ..Step::default()
                };
                read.view.map_or(base.clone(), |v| Step {
                    receipt: vec![Receipt::measure(v.label())],
                    body: (!v.lines.is_empty()).then(|| Body::Code {
                        lang: None,
                        text: v.lines.join("\n"),
                        first_line: Some(v.first as u32),
                    }),
                    ..base
                })
            }
            Self::Listing(ls) => {
                let base = Step {
                    subject: ls.subject,
                    ..Step::default()
                };
                let Some(listing) = ls.listing else {
                    return base;
                };
                let names: Vec<StepName> = listing
                    .entries
                    .iter()
                    .map(|e| {
                        StepName::plain(if e.is_dir() {
                            format!("{}/", e.entry.name)
                        } else {
                            e.entry.name.clone()
                        })
                    })
                    .collect();
                Step {
                    receipt: vec![Receipt::measure(listing.summary())],
                    body: (!names.is_empty()).then(|| Body::Names {
                        names,
                        noun: "entry".into(),
                    }),
                    ..base
                }
            }
            Self::Find(find) => {
                let base = Step {
                    subject: find.subject,
                    ..Step::default()
                };
                find.paths.map_or(base.clone(), |paths| Step {
                    receipt: vec![if paths.is_empty() {
                        Receipt::measure("no files")
                    } else {
                        Receipt::count(paths.len(), "file")
                    }],
                    body: (!paths.is_empty()).then(|| Body::Names {
                        names: paths.into_iter().map(StepName::plain).collect(),
                        noun: "file".into(),
                    }),
                    ..base
                })
            }
            Self::Grep(grep) => {
                let base = Step {
                    subject: grep.subject,
                    ..Step::default()
                };
                let Some(lines) = grep.lines else {
                    return base;
                };
                let matched = lines.iter().filter(|l| l.matched).count();
                let receipt = if matched == 0 {
                    vec![Receipt::measure("no matches")]
                } else {
                    let mut files: Vec<&str> =
                        lines.iter().map(|l| l.path.as_str()).collect();
                    files.sort_unstable();
                    files.dedup();
                    vec![
                        Receipt::count(matched, "match"),
                        Receipt::count(files.len(), "file"),
                    ]
                };
                Step {
                    receipt,
                    body: (!lines.is_empty()).then(|| Body::Matches {
                        lines: lines
                            .into_iter()
                            .map(|l| {
                                let text = l.text.replace('\t', "    ");
                                let spans = grep
                                    .needles
                                    .as_ref()
                                    .filter(|_| l.matched)
                                    .map(|n| n.spans(&text))
                                    .unwrap_or_default();
                                StepMatch {
                                    path: l.path,
                                    number: l.number,
                                    text,
                                    matched: l.matched,
                                    spans,
                                }
                            })
                            .collect(),
                    }),
                    ..base
                }
            }
            Self::ArtifactRead(art) => {
                let base = Step {
                    subject: art.subject,
                    ..Step::default()
                };
                art.byte_len.map_or(base.clone(), |len| Step {
                    receipt: vec![Receipt::measure(format_bytes(len))],
                    ..base
                })
            }
        }
    }
}

impl ParsedCommand {
    fn into_fallback_step(self, cut: bool) -> Step {
        let base = Step {
            subject: self.subject,
            ..Step::default()
        };

        if let Some(TermDetails {
            status: Some(TermStatus::Exited),
            exit_code: Some(code),
            elapsed_ms,
            ..
        }) = self.ended_term
        {
            let failed = (code != 0).then(|| format!("exit {code}"));
            let tone = if failed.is_some() {
                TreeTone::Bad
            } else {
                TreeTone::Good
            };
            let mut receipt =
                vec![Receipt::stamp(format!("exit {code}"), tone)];
            if let Some(ms) = elapsed_ms {
                receipt.push(Receipt::measure(took(ms)));
            }
            return Step {
                receipt,
                failed,
                ..base
            };
        }

        let status = self.result_term.and_then(|t| t.status);
        let mut lines = self.output_lines;

        if self.result_text.is_none() || status == Some(TermStatus::Running) {
            let mut receipt = Vec::new();
            match self.kind {
                CommandKind::WriteStdin => {
                    if let Some(res_text) = self.result_text.as_deref() {
                        let out = res_text
                            .split_once("\n\n[process")
                            .map_or(res_text, |(o, _)| o);
                        let n = match out {
                            "(no new output)" | "(no output)" => 0,
                            o => o.lines().count(),
                        };
                        receipt.push(Receipt::count(n, "new line"));
                    }
                }
                CommandKind::ExecCommand => {
                    if status == Some(TermStatus::Running)
                        && let Some(pid) =
                            self.result_term.and_then(|t| t.process)
                    {
                        receipt
                            .push(Receipt::measure(format!("process {pid}")));
                    }
                }
            }
            return Step {
                receipt,
                body: (!lines.is_empty()).then(|| Body::output(lines)),
                going: self.kind == CommandKind::ExecCommand
                    && self.result_text.is_some()
                    && !self.has_later
                    && (self.notify || status == Some(TermStatus::Running)),
                ..base
            };
        }

        while lines.last().is_some_and(|l| {
            l.trim().is_empty()
                || l.starts_with("Command exited with code ")
                || (l.starts_with("[process ") && l.contains(" exited "))
        }) {
            lines.pop();
        }

        let code = self.result_term.and_then(|t| t.exit_code).or_else(|| {
            self.result_text.as_deref()?.lines().rev().find_map(|l| {
                l.strip_prefix("Command exited with code ")?
                    .trim()
                    .parse()
                    .ok()
            })
        });
        let failed = code.filter(|c| *c != 0).map(|c| format!("exit {c}"));
        let receipt = match &failed {
            Some(f) => vec![Receipt::stamp(f.clone(), TreeTone::Bad)],
            None => vec![Receipt::count(lines.len(), "line")],
        };
        let mut foot = Vec::new();
        if let Some(c) = code {
            foot.push(format!("exit {c}"));
        }
        if let Some(ms) = self.result_term.and_then(|t| t.elapsed_ms) {
            foot.push(format!("{:.1} s", ms as f64 / 1000.0));
        }

        Step {
            receipt,
            body: (!lines.is_empty()).then(|| Body::Output {
                lines,
                bad: None,
                quiet: Vec::new(),
                foot,
                copy: !cut,
            }),
            failed,
            ..base
        }
    }
}

fn took(ms: u64) -> String {
    match ms / 1000 {
        0..10 => format!("{:.1} s", ms as f64 / 1000.0),
        s @ 10..60 => format!("{s} s"),
        s => format!("{} m {:02} s", s / 60, s % 60),
    }
}

// ---------------------------------------------------------------------------
// Card projection
// ---------------------------------------------------------------------------

fn receipt_parts_from_step(receipt: &[Receipt]) -> Vec<ReceiptPart> {
    receipt
        .iter()
        .take(MAX_RECEIPT_PARTS)
        .map(|part| match part {
            Receipt::Stamp { text, tone } => ReceiptPart::toned(
                capped(text, MAX_LABEL_BYTES),
                match tone {
                    TreeTone::Good => ReceiptTone::Good,
                    TreeTone::Warn => ReceiptTone::Warn,
                    TreeTone::Bad => ReceiptTone::Bad,
                    TreeTone::Info => ReceiptTone::Info,
                    TreeTone::Neutral => ReceiptTone::Neutral,
                },
            ),
            other => ReceiptPart::toned(
                capped(&other.text(), MAX_LABEL_BYTES),
                ReceiptTone::Neutral,
            ),
        })
        .collect()
}

fn sanitize_spans(
    text: &str,
    raw_spans: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    raw_spans
        .iter()
        .copied()
        .filter(|&(s, e)| {
            s >= 1
                && s <= e
                && e <= text.len()
                && text.is_char_boundary(s - 1)
                && text.is_char_boundary(e)
        })
        .take(MAX_SPANS_PER_MATCH)
        .collect()
}

fn project_card(
    host: &dyn ClientSurfaceHost,
    run: &SurfaceRun,
    card: &ToolCard,
    tool: SupportedTool,
    slots: &mut Vec<MountedNativeSlot>,
) -> ToolOutputCard {
    let expanded = host.is_card_expanded(&run.id, &card.call_id);
    let requested_page = host
        .local_ui_u64(
            UI_NAMESPACE,
            &format!("{PAGE_PREFIX}{}\u{1f}{}", run.id.0, card.call_id),
        )
        .map_or(0, |n| n as usize);
    let mark_slot = Some(format!("native/tool-output-mark/{}", card.call_id));
    let receipt_slot_name =
        format!("native/tool-output-receipt/{}", card.call_id);

    let parsed = match ParsedCall::parse(tool, &card.data) {
        ParsedCall::Ready(parsed) => parsed,
        ParsedCall::Unavailable {
            subject,
            process_id,
            reason,
        } => {
            let out = ToolOutputCard {
                call_id: card.call_id.clone(),
                tool: card.tool.clone(),
                subject: capped(
                    subject.as_deref().unwrap_or(card.summary.as_str()),
                    MAX_LABEL_BYTES,
                ),
                owner: OWNER.to_owned(),
                family: CardFamily::Unavailable,
                mark: "failing".to_owned(),
                going: false,
                process_id,
                receipt: vec![ReceiptPart::toned(
                    "unavailable",
                    ReceiptTone::Bad,
                )],
                failed: Some(reason.to_owned()),
                lines: Vec::new(),
                matches: Vec::new(),
                names: Vec::new(),
                foot: Vec::new(),
                clipped: false,
                total_lines: 0,
                page: 0,
                expanded,
                copy_allowed: false,
                unavailable_reason: Some(reason.to_owned()),
                mark_slot,
                receipt_slot: Some(receipt_slot_name),
            };
            register_slots(&out, None, slots);
            return out;
        }
    };

    let family = parsed.family();
    let process_id = parsed.process_id();
    let (step, step_kind) = match host.step_contribution(&card.call_id) {
        Some(step) => {
            let kind = step.kind;
            (step, kind)
        }
        None => (parsed.into_fallback_step(card.cut.is_some()), None),
    };

    let mut receipt = receipt_parts_from_step(&step.receipt);
    if receipt.is_empty() {
        let (fb, tone) = match &card.state {
            ToolState::Done { summary } => (
                summary
                    .as_deref()
                    .map(|s| capped(s, MAX_LABEL_BYTES))
                    .unwrap_or_default(),
                ReceiptTone::Neutral,
            ),
            ToolState::Failed(err) => {
                (first_line_or(err, MAX_LABEL_BYTES), ReceiptTone::Bad)
            }
            ToolState::Blocked { reason, .. } => {
                (first_line_or(reason, MAX_LABEL_BYTES), ReceiptTone::Bad)
            }
            ToolState::Running | ToolState::Flagged { .. } => {
                (String::new(), ReceiptTone::Neutral)
            }
        };
        if !fb.is_empty() {
            receipt.push(ReceiptPart::toned(fb, tone));
        }
    }

    let failed = step.failed.clone().or_else(|| match &card.state {
        ToolState::Failed(e) => Some(first_line_or(e, MAX_LABEL_BYTES)),
        ToolState::Blocked { reason, .. } => {
            Some(first_line_or(reason, MAX_LABEL_BYTES))
        }
        _ => card.data.result.as_ref().filter(|r| r.error).map(|r| {
            capped(r.text.lines().next().unwrap_or("failed"), MAX_LABEL_BYTES)
        }),
    });

    let mark = if failed.is_some() {
        "failing"
    } else if step.going || matches!(card.state, ToolState::Running) {
        "working"
    } else {
        "none"
    }
    .to_owned();

    let has_receipt = !receipt.is_empty();
    let mut out = ToolOutputCard {
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        subject: capped(
            step.subject.as_deref().unwrap_or(card.summary.as_str()),
            MAX_LABEL_BYTES,
        ),
        owner: OWNER.to_owned(),
        family,
        mark,
        going: step.going,
        process_id,
        receipt,
        failed,
        lines: Vec::new(),
        matches: Vec::new(),
        names: Vec::new(),
        foot: Vec::new(),
        clipped: false,
        total_lines: 0,
        page: 0,
        expanded,
        copy_allowed: false,
        unavailable_reason: None,
        mark_slot,
        receipt_slot: None,
    };

    match step.body {
        Some(Body::Output {
            lines: raw_lines,
            bad,
            quiet,
            foot: raw_foot,
            copy,
        }) => {
            let bad_all = bad.is_none() && out.failed.is_some();
            let bad_set: BTreeSet<usize> =
                bad.unwrap_or_default().into_iter().collect();
            let quiet_set: BTreeSet<usize> = quiet.into_iter().collect();
            let all: Vec<OutputLine> = raw_lines
                .into_iter()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    text: capped(&line, MAX_LINE_BYTES),
                    bad: bad_all || bad_set.contains(&idx),
                    quiet: quiet_set.contains(&idx),
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
            out.foot = raw_foot
                .into_iter()
                .take(MAX_FOOT_ITEMS)
                .map(|f| capped(&f, MAX_LABEL_BYTES))
                .collect();
            out.copy_allowed = copy;
        }
        Some(Body::Code {
            text: code_text,
            first_line,
            ..
        }) => {
            let start = first_line.unwrap_or(1);
            let all: Vec<OutputLine> = code_text
                .lines()
                .enumerate()
                .map(|(idx, line)| OutputLine {
                    number: Some(start.saturating_add(idx as u32)),
                    text: capped(line, MAX_LINE_BYTES),
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
            out.copy_allowed = true;
        }
        Some(Body::Matches { lines: raw_matches }) => {
            let all: Vec<SearchMatch> = raw_matches
                .into_iter()
                .map(|m| {
                    let text = capped(&m.text, MAX_LINE_BYTES);
                    let raw: Vec<(usize, usize)> = m
                        .spans
                        .into_iter()
                        .map(|(s, e)| (s as usize, e as usize))
                        .collect();
                    SearchMatch {
                        path: capped(&m.path, MAX_LABEL_BYTES),
                        number: m.number,
                        spans: sanitize_spans(&text, &raw),
                        text,
                        matched: m.matched,
                    }
                })
                .collect();
            out.matches = out.paginate_field(&all, requested_page);
        }
        Some(Body::Names {
            names: raw_names, ..
        }) => {
            let all: Vec<String> = raw_names
                .into_iter()
                .map(|n| capped(&n.text, MAX_LABEL_BYTES))
                .collect();
            out.names = out.paginate_field(&all, requested_page);
        }
        Some(Body::Tree { node, .. }) => {
            let mut extracted = Vec::new();
            if let Some((root, _, _)) = node.plan_parts()
                && let Ok(root_json) = serde_json::to_value(root)
                && let Ok(piece) =
                    serde_json::from_value::<PlanPiece>(root_json)
            {
                collect_plan_lines(&piece, false, &mut extracted);
            }
            let all: Vec<OutputLine> = extracted
                .into_iter()
                .map(|(text, bad)| OutputLine {
                    text: capped(&text, MAX_LINE_BYTES),
                    bad,
                    ..OutputLine::default()
                })
                .collect();
            out.lines = out.paginate_field(&all, requested_page);
        }
        _ => {}
    }

    if has_receipt || out.has_body() {
        out.receipt_slot = Some(receipt_slot_name);
    }
    register_slots(&out, step_kind, slots);
    out
}

fn register_slots(
    card: &ToolOutputCard,
    kind: Option<ToolKind>,
    slots: &mut Vec<MountedNativeSlot>,
) {
    if let Some(slot) = &card.mark_slot {
        slots.push(MountedNativeSlot::keyed(
            slot.clone(),
            NativeSlot::Mark {
                call_id: card.call_id.clone(),
                tool: card.tool.clone(),
                mark_text: card.mark.clone(),
                kind,
            },
        ));
    }
    if let Some(slot) = &card.receipt_slot {
        slots.push(MountedNativeSlot::keyed(
            slot.clone(),
            NativeSlot::Receipt {
                call_id: card.call_id.clone(),
                text: card.receipt_text(),
                has_body: card.has_body(),
                expanded: card.expanded,
            },
        ));
    }
}

#[derive(Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
enum PlanPiece {
    Styled {
        #[serde(default)]
        style: PlanStyle,
        #[serde(default)]
        content: Option<Box<PlanPiece>>,
    },
    Text {
        #[serde(default)]
        text: Option<String>,
    },
    Prose {
        #[serde(default)]
        markdown: Option<String>,
    },
    Code {
        #[serde(default)]
        text: Option<String>,
    },
    Stack {
        #[serde(default)]
        children: Vec<PlanPiece>,
    },
    Row {
        #[serde(default)]
        children: Vec<PlanPiece>,
    },
    #[serde(other)]
    Other,
}

#[derive(Default, Deserialize)]
struct PlanStyle {
    #[serde(default)]
    tone: Option<String>,
}

fn collect_plan_lines(
    piece: &PlanPiece,
    bad: bool,
    out: &mut Vec<(String, bool)>,
) {
    match piece {
        PlanPiece::Styled { style, content } => {
            let is_bad = bad || style.tone.as_deref() == Some("bad");
            if let Some(content) = content {
                collect_plan_lines(content, is_bad, out);
            }
        }
        PlanPiece::Text { text } => {
            if let Some(text) = text {
                out.extend(text.lines().map(|l| (l.to_owned(), bad)));
            }
        }
        PlanPiece::Prose { markdown } => {
            if let Some(markdown) = markdown {
                out.extend(markdown.lines().map(|l| (l.to_owned(), bad)));
            }
        }
        PlanPiece::Code { text } => {
            if let Some(text) = text {
                out.extend(text.lines().map(|l| (l.to_owned(), false)));
            }
        }
        PlanPiece::Stack { children } | PlanPiece::Row { children } => {
            for child in children {
                collect_plan_lines(child, bad, out);
            }
        }
        PlanPiece::Other => {}
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use heiko_ui_plugin::{
        CallResult,
        OwnerId,
        PluginValue,
        client_surface::{
            OperationId,
            SurfaceConnection,
            SurfaceRoute,
            SurfaceRunSummary,
        },
        tree::Node,
    };
    use serde_json::json;

    use super::*;

    struct FakeHost {
        run: SurfaceRun,
        expanded: BTreeSet<(RunId, String)>,
        local_ui: BTreeMap<(String, String), Value>,
        steps: BTreeMap<String, Step>,
    }

    impl FakeHost {
        fn new(cards: Vec<ToolCard>) -> Self {
            Self {
                run: SurfaceRun {
                    id: RunId(std::sync::Arc::from("42")),
                    is_live: true,
                    checkout: None,
                    tool_cards: cards,
                    plugin_states: BTreeMap::new(),
                },
                expanded: BTreeSet::new(),
                local_ui: BTreeMap::new(),
                steps: BTreeMap::new(),
            }
        }

        fn with_step(mut self, call_id: &str, step: Step) -> Self {
            self.steps.insert(call_id.to_owned(), step);
            self
        }
    }

    impl ClientSurfaceHost for FakeHost {
        fn route(&self) -> SurfaceRoute {
            SurfaceRoute::Run(self.run.id.clone())
        }

        fn selected_run(&self) -> Option<SurfaceRun> {
            Some(self.run.clone())
        }

        fn is_card_expanded(&self, run_id: &RunId, call_id: &str) -> bool {
            self.expanded
                .contains(&(run_id.clone(), call_id.to_owned()))
        }

        fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value> {
            self.local_ui
                .get(&(namespace.to_owned(), key.to_owned()))
                .cloned()
        }

        fn merged_plugin_ui(&self, _plugin: &str) -> BTreeMap<String, Value> {
            BTreeMap::new()
        }

        fn step_contribution(&self, call_id: &str) -> Option<Step> {
            self.steps.get(call_id).cloned()
        }

        fn active_owner_data(
            &self,
            _plugin: &str,
        ) -> (OwnerId, Option<PluginValue>) {
            (OwnerId::Personal, None)
        }

        fn active_runs(&self, _plugin: &str) -> Vec<SurfaceRunSummary> {
            Vec::new()
        }

        fn connection(&self) -> SurfaceConnection {
            SurfaceConnection::default()
        }
    }

    impl ClientActionHost for FakeHost {
        fn toggle_card(&mut self, run_id: &RunId, call_id: &str) {
            let key = (run_id.clone(), call_id.to_owned());
            if !self.expanded.remove(&key) {
                self.expanded.insert(key);
            }
        }

        fn local_ui_set_raw(
            &mut self,
            namespace: &'static str,
            key: &str,
            value: Value,
        ) {
            self.local_ui
                .insert((namespace.to_owned(), key.to_owned()), value);
        }

        fn local_ui_remove(&mut self, namespace: &'static str, key: &str) {
            self.local_ui
                .remove(&(namespace.to_owned(), key.to_owned()));
        }

        fn set_plugin_ui(
            &mut self,
            _plugin: &str,
            _key: &str,
            _value: Option<Value>,
        ) {
        }

        fn emit_plugin_act_with_request(
            &mut self,
            _plugin: &str,
            _payload: Value,
            _request_id: Option<OperationId>,
        ) {
        }

        fn navigate_run(&mut self, _run_id: RunId) {}
    }

    fn make_card(
        call_id: &str,
        tool: &str,
        args: Value,
        result: Option<CallResult>,
    ) -> ToolCard {
        ToolCard {
            call_id: call_id.to_owned(),
            tool: tool.to_owned(),
            summary: format!("{tool} summary"),
            state: ToolState::Done { summary: None },
            data: std::sync::Arc::new(CallData {
                args,
                result,
                ..CallData::default()
            }),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }
    }

    fn ok_result(text: &str, details: Option<Value>) -> Option<CallResult> {
        Some(CallResult {
            text: text.to_owned(),
            details,
            error: false,
        })
    }

    #[test]
    fn projects_all_six_tool_families_with_expected_wire_shape() {
        let cards = vec![
            make_card(
                "c-cmd",
                "exec_command",
                json!({"cmd": "cargo test"}),
                ok_result(
                    "ok line 1\nok line 2\nCommand exited with code 0\n",
                    Some(json!({
                        "term": {
                            "status": "exited",
                            "exitCode": 0,
                            "process": 77,
                            "elapsedMs": 1500
                        }
                    })),
                ),
            ),
            make_card(
                "c-read",
                "read",
                json!({"path": "src/lib.rs"}),
                ok_result(
                    "fn main() {}\n\tprintln!(\"hi\");",
                    Some(json!({
                        "kind": "text",
                        "offset": 10,
                        "total_lines": 50,
                        "returned_lines": 2
                    })),
                ),
            ),
            make_card(
                "c-ls",
                "ls",
                json!({"path": "crates"}),
                ok_result(
                    "",
                    Some(json!({
                        "entries": [
                            {"name": "a.rs", "kind": "file", "size": 100},
                            {"name": "sub", "kind": "dir", "items": 2}
                        ],
                        "truncated": false
                    })),
                ),
            ),
            make_card(
                "c-find",
                "find",
                json!({"pattern": "*.rs", "path": "src"}),
                ok_result("src/a.rs\nsrc/b.rs\n\n[truncated]", Some(json!({}))),
            ),
            make_card(
                "c-grep",
                "grep",
                json!({"pattern": "foo|bar", "path": "src", "ignoreCase": true}),
                ok_result("src/a.rs:3: FOO and bar\nsrc/a.rs-4- context", None),
            ),
            make_card(
                "c-art",
                "artifact_read",
                json!({"id": "art-1"}),
                ok_result("Read artifact art-1 at bytes 10..42", None),
            ),
            // Unsupported tool is filtered out.
            make_card("c-other", "edit", json!({}), ok_result("ok", None)),
        ];

        let host = FakeHost::new(cards);
        let output = ToolOutputSurface.capture(&host).expect("captured");
        let view = &output.view;

        assert_eq!(view["run"], "42");
        assert_eq!(view["page_size"], 64);
        assert_eq!(
            view["supported_tools"],
            json!([
                "exec_command",
                "write_stdin",
                "read",
                "ls",
                "find",
                "grep",
                "artifact_read"
            ])
        );

        let cards_json = view["cards"].as_array().expect("cards array");
        assert_eq!(cards_json.len(), 6);

        // Command
        assert_eq!(cards_json[0]["family"], "command");
        assert_eq!(cards_json[0]["subject"], "cargo test");
        assert_eq!(cards_json[0]["process_id"], 77);
        assert_eq!(cards_json[0]["lines"].as_array().unwrap().len(), 2);
        assert_eq!(cards_json[0]["foot"], json!(["exit 0", "1.5 s"]));
        assert_eq!(cards_json[0]["copy_allowed"], true);
        assert!(cards_json[0].get("unavailable_reason").is_none());

        // Read
        assert_eq!(cards_json[1]["family"], "read");
        assert_eq!(cards_json[1]["subject"], "src/lib.rs");
        assert_eq!(cards_json[1]["lines"][0]["number"], 10);
        assert_eq!(cards_json[1]["lines"][1]["number"], 11);
        assert_eq!(cards_json[1]["lines"][1]["text"], "println!(\"hi\");");
        assert_eq!(cards_json[1]["receipt"][0]["text"], "2 of 50 lines");

        // Listing (dirs before files)
        assert_eq!(cards_json[2]["family"], "listing");
        assert_eq!(cards_json[2]["names"], json!(["sub/", "a.rs"]));

        // Find
        assert_eq!(cards_json[3]["family"], "find");
        assert_eq!(cards_json[3]["subject"], "\"*.rs\" src");
        assert_eq!(cards_json[3]["names"], json!(["src/a.rs", "src/b.rs"]));

        // Grep
        assert_eq!(cards_json[4]["family"], "grep");
        assert_eq!(cards_json[4]["matches"][0]["matched"], true);
        assert_eq!(
            cards_json[4]["matches"][0]["spans"],
            json!([[1, 3], [9, 11]])
        );
        assert_eq!(cards_json[4]["matches"][1]["matched"], false);
        assert_eq!(cards_json[4]["matches"][1]["spans"], json!([]));

        // ArtifactRead
        assert_eq!(cards_json[5]["family"], "artifact_read");
        assert_eq!(cards_json[5]["subject"], "art-1");
        assert_eq!(cards_json[5]["receipt"][0]["text"], "32 B");
        assert!(cards_json[5].get("process_id").is_none());
    }

    #[test]
    fn write_stdin_and_running_command_and_background_later_project_cleanly() {
        let mut bg_ended = make_card(
            "c-bg",
            "exec_command",
            json!({"cmd": "sleep 5", "notify": true}),
            ok_result(
                "started",
                Some(json!({"term": {"status": "running", "process": 9}})),
            ),
        );
        std::sync::Arc::make_mut(&mut bg_ended.data).later =
            Some(Later::Ended(json!({
                "term": {
                    "status": "exited",
                    "exitCode": 2,
                    "elapsedMs": 12_000
                }
            })));

        let running_cmd = make_card(
            "c-run",
            "exec_command",
            json!({"cmd": "tail -f log", "notify": true}),
            ok_result(
                "line 1",
                Some(json!({"term": {"status": "running", "process": 12}})),
            ),
        );

        let stdin_card = make_card(
            "c-stdin",
            "write_stdin",
            json!({"process_id": 12, "chars": "hi\n"}),
            ok_result(
                "a\nb\n\n[process 12 still running]",
                Some(json!({"term": {"status": "running", "process": 12}})),
            ),
        );

        let host = FakeHost::new(vec![bg_ended, running_cmd, stdin_card]);
        let output = ToolOutputSurface.capture(&host).unwrap();
        let cards = output.view["cards"].as_array().unwrap();

        assert_eq!(cards[0]["mark"], "failing");
        assert_eq!(cards[0]["failed"], "exit 2");
        assert_eq!(cards[0]["receipt"][0]["text"], "exit 2");
        assert_eq!(cards[0]["receipt"][0]["tone"], "bad");
        assert_eq!(cards[0]["receipt"][1]["text"], "12 s");
        assert_eq!(cards[0]["process_id"], 9);

        assert_eq!(cards[1]["going"], true);
        assert_eq!(cards[1]["mark"], "working");
        assert_eq!(cards[1]["receipt"][0]["text"], "process 12");

        assert_eq!(cards[2]["subject"], "#12 ← hi\\n");
        assert_eq!(cards[2]["process_id"], 12);
        assert_eq!(cards[2]["receipt"][0]["text"], "2 new lines");
    }

    #[test]
    fn malformed_details_produce_unavailable_cards_with_exact_reasons() {
        let mut missing_later_term = make_card(
            "u-later",
            "exec_command",
            json!({"cmd": "run", "process_id": 55}),
            None,
        );
        std::sync::Arc::make_mut(&mut missing_later_term.data).later =
            Some(Later::Ended(json!({})));

        let cards = vec![
            missing_later_term,
            make_card(
                "u-term-status",
                "exec_command",
                json!({"cmd": "bad"}),
                ok_result(
                    "",
                    Some(json!({"term": {"status": "paused", "process": 88}})),
                ),
            ),
            make_card(
                "u-read-kind",
                "read",
                json!({"path": "img.png"}),
                ok_result("", Some(json!({"kind": "image"}))),
            ),
            make_card(
                "u-read-meta",
                "read",
                json!({"path": "a.rs"}),
                ok_result("", Some(json!({"offset": "nope"}))),
            ),
            make_card(
                "u-ls-missing",
                "ls",
                json!({"path": "."}),
                ok_result("", None),
            ),
            make_card(
                "u-find-details",
                "find",
                json!({"pattern": "*"}),
                ok_result("a.rs", Some(json!(["not-an-object"]))),
            ),
            make_card(
                "u-grep-bad",
                "grep",
                json!({"pattern": "x"}),
                ok_result("unparseable garbage line", None),
            ),
            make_card(
                "u-art-bad",
                "artifact_read",
                json!({"id": "art-1"}),
                ok_result("not a range", None),
            ),
        ];

        let host = FakeHost::new(cards);
        let output = ToolOutputSurface.capture(&host).unwrap();
        let cards_json = output.view["cards"].as_array().unwrap();

        let expected = [
            ("Background command end details are missing", Some(55)),
            ("Command terminal status is unknown", Some(88)),
            ("Unsupported file read payload kind", None),
            ("File read line metadata is malformed", None),
            ("Directory listing details are missing", None),
            ("Find result details are malformed", None),
            ("Search match output is malformed", None),
            ("Artifact range details are malformed", None),
        ];

        for (card, (reason, pid)) in cards_json.iter().zip(expected) {
            assert_eq!(card["family"], "unavailable");
            assert_eq!(card["mark"], "failing");
            assert_eq!(card["unavailable_reason"], reason);
            assert_eq!(card["failed"], reason);
            assert_eq!(card["receipt"][0]["text"], "unavailable");
            assert_eq!(card["receipt"][0]["tone"], "bad");
            assert_eq!(card.get("process_id").and_then(Value::as_u64), pid);
        }
    }

    #[test]
    fn tree_body_and_pagination_dispatch_work() {
        let many_lines: String = (1..=70)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let cmd = make_card(
            "c-paged",
            "exec_command",
            json!({"cmd": "seq 70"}),
            ok_result(
                &many_lines,
                Some(json!({"term": {"status": "exited", "exitCode": 0}})),
            ),
        );
        let tree_card = make_card(
            "c-tree",
            "read",
            json!({"path": "doc.md"}),
            ok_result("ignored", None),
        );
        let tree_step = Step {
            subject: Some("custom subject".into()),
            body: Some(Body::Tree {
                node: Box::new(Node::stack(vec![
                    Node::text("plain"),
                    Node::toned("error line", TreeTone::Bad, false),
                ])),
                folds: false,
                inset: false,
            }),
            ..Step::default()
        };

        let mut host =
            FakeHost::new(vec![cmd, tree_card]).with_step("c-tree", tree_step);

        // Toggle expand and switch to page 1 on the 70-line card.
        assert!(ToolOutputSurface.dispatch(
            "tool_output_toggle_expand",
            &json!({"kind": "tool_output_toggle_expand", "call_id": "c-paged"}),
            &mut host,
        ));
        assert!(ToolOutputSurface.dispatch(
            "tool_output_set_page",
            &json!({"kind": "tool_output_set_page", "call_id": "c-paged", "page": 1}),
            &mut host,
        ));

        let output = ToolOutputSurface.capture(&host).unwrap();
        let cards = output.view["cards"].as_array().unwrap();

        assert_eq!(cards[0]["expanded"], true);
        assert_eq!(cards[0]["clipped"], true);
        assert_eq!(cards[0]["total_lines"], 70);
        assert_eq!(cards[0]["page"], 1);
        assert_eq!(cards[0]["lines"].as_array().unwrap().len(), 6);
        assert_eq!(cards[0]["lines"][0]["text"], "line 65");

        assert_eq!(cards[1]["subject"], "custom subject");
        assert_eq!(cards[1]["lines"][0]["text"], "plain");
        assert_eq!(cards[1]["lines"][0]["bad"], false);
        assert_eq!(cards[1]["lines"][1]["text"], "error line");
        assert_eq!(cards[1]["lines"][1]["bad"], true);
    }

    #[test]
    fn error_results_bypass_malformed_details_check() {
        let card = make_card(
            "c-err",
            "ls",
            json!({"path": "/nope"}),
            Some(CallResult {
                text: "No such file or directory".into(),
                details: None,
                error: true,
            }),
        );
        let host = FakeHost::new(vec![card]);
        let output = ToolOutputSurface.capture(&host).unwrap();
        let c = &output.view["cards"][0];
        assert_eq!(c["family"], "listing");
        assert_eq!(c["mark"], "failing");
        assert_eq!(c["failed"], "No such file or directory");
        assert!(c.get("unavailable_reason").is_none());
    }
}
