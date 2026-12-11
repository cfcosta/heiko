//! Faithful baseline arm for VictorTaelin's OptMem (`memo`):
//! - Chronological log of 1-line `<= 280`-char entries + aligned power-of-two
//!   binary summary tree (`RAW_MAX = 16`, `WAKE_LINES = 256`).
//! - Turn-1 `optmem_wake` tool call required at session start (no harness
//!   `start` injection), failing if required cover blocks have not been
//!   compressed yet.
//! - Foreground `optmem_nap` prompts returned by `optmem_note` whenever
//!   `pending(T)` is non-empty, requiring the main coding agent to spend turns
//!   compressing blocks synchronously.
//! - No automatic post-run or pre-compaction extraction, and no VCS file-edit
//!   or commit staleness tracking.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
};

use async_trait::async_trait;
use heiko_agent::{
    error::PluginError,
    plugin::{Plugin, PluginCtx, PluginRun, RunPlan},
    tool::{AgentTool, ExecutionMode, ToolCtx, ToolError, ToolOutput},
};
use regex::RegexBuilder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const ENTRY_CHARS: usize = 280;
pub const RAW_MAX: usize = 16;
pub const WAKE_LINES: usize = 256;

pub const OPTMEM_INSTRUCTIONS: &str = "\
You have persistent memory across runs via the OptMem tools (`optmem_wake`, \
`optmem_note`, `optmem_nap`, `optmem_zoom`, `optmem_recall`). \
At the start of every task, call `optmem_wake` first to load prior knowledge \
about this repository. Whenever you discover a non-obvious durable fact, \
build/test command, or gotcha, record it as one dense line (<= 280 chars) \
with `optmem_note`; when `optmem_note` reports pending summary blocks, call \
`optmem_nap` to compress them so future `optmem_wake` calls succeed.";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct StoreData {
    entries: Vec<LogEntry>,
    /// Keyed by `"<size>:<k>"` -> 1-line summary.
    tree: BTreeMap<String, String>,
    /// Keyed by `size` -> contiguous count built so far (`0..have`).
    levels: BTreeMap<usize, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LogEntry {
    id: usize,
    date: String,
    text: String,
}

fn tree_key(lo: usize, hi: usize) -> String {
    let size = hi - lo;
    format!("{size}:{}", lo / size)
}

fn format_range(lo: usize, hi: usize) -> String {
    if hi - lo == 1 {
        lo.to_string()
    } else {
        format!("{lo}-{}", hi - 1)
    }
}

fn is_block(lo: usize, hi: usize) -> bool {
    let n = hi.saturating_sub(lo);
    n >= 2 && n.is_power_of_two() && lo.is_multiple_of(n)
}

fn parse_target(raw: &str, block_only: bool) -> Result<(usize, usize), String> {
    let s = raw.trim().trim_start_matches('#');
    if let Ok(id) = s.parse::<usize>() {
        if block_only {
            return Err(format!(
                "{raw:?} is a single entry, not a block range like `0-1`"
            ));
        }
        return Ok((id, id + 1));
    }
    let Some((a, b)) = s.split_once('-') else {
        return Err(format!(
            "{raw:?} is not a valid OptMem id; pass `42` or `16-31`"
        ));
    };
    let lo = a
        .parse::<usize>()
        .map_err(|_| format!("{raw:?} is not a valid block range"))?;
    let hi_inc = b
        .parse::<usize>()
        .map_err(|_| format!("{raw:?} is not a valid block range"))?;
    if hi_inc < lo {
        return Err(format!("{raw:?} has end before start"));
    }
    let hi = hi_inc + 1;
    if !is_block(lo, hi) {
        return Err(format!(
            "{s} is not an aligned power-of-two block (like `0-1` or `16-31`)"
        ));
    }
    Ok((lo, hi))
}

fn cover_alpha(total: usize, alpha: f64) -> Vec<(usize, usize)> {
    let mut root = 1usize;
    while root < total {
        root *= 2;
    }
    let mut out = Vec::new();
    let mut stack = vec![(0usize, root)];
    while let Some((lo, hi)) = stack.pop() {
        if lo >= total {
            continue;
        }
        let size = hi - lo;
        if size > 1
            && (hi > total || (size as f64) > alpha * ((total - lo) as f64))
        {
            let mid = (lo + hi) / 2;
            stack.push((mid, hi));
            stack.push((lo, mid));
        } else {
            out.push((lo, hi));
        }
    }
    out.sort_by_key(|&(lo, _)| lo);
    out
}

/// Exact OptMem `cover(T, budget)`.
pub fn cover(total: usize, budget: usize) -> Vec<(usize, usize)> {
    if total == 0 || budget == 0 {
        return Vec::new();
    }
    if total <= budget {
        return (0..total).map(|i| (i, i + 1)).collect();
    }
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for _ in 0..60 {
        let mid = 0.5 * (lo + hi);
        if cover_alpha(total, mid).len() > budget {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let mut out = cover_alpha(total, hi);
    while out.len() < budget {
        let Some(idx) = out.iter().rposition(|&(a, b)| b - a > 1) else {
            break;
        };
        let (a, b) = out[idx];
        let mid = (a + b) / 2;
        out[idx] = (a, mid);
        out.insert(idx + 1, (mid, b));
    }
    out
}

fn pending(data: &StoreData) -> Vec<(usize, usize)> {
    let total = data.entries.len();
    let mut out = Vec::new();
    let mut size = 2usize;
    while size <= total {
        let have = data.levels.get(&size).copied().unwrap_or(0);
        for k in have..(total / size) {
            out.push((k * size, (k + 1) * size));
        }
        size *= 2;
    }
    out
}

fn validate_one_line(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("entry must be a non-empty single line".into());
    }
    if trimmed.contains('\n') || trimmed.contains('\r') {
        return Err("entry must be a single line (no newlines)".into());
    }
    let chars = trimmed.chars().count();
    if chars > ENTRY_CHARS {
        return Err(format!(
            "too long: {chars} chars, limit {ENTRY_CHARS} chars"
        ));
    }
    Ok(trimmed.to_owned())
}

fn load_data(dir: &Path) -> Result<StoreData, ToolError> {
    let path = dir.join("store.json");
    if !path.exists() {
        return Ok(StoreData::default());
    }
    let bytes = std::fs::read(&path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn save_data(dir: &Path, data: &StoreData) -> Result<(), ToolError> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join("store.json");
    let bytes = serde_json::to_vec_pretty(data)?;
    std::fs::write(&path, bytes)?;
    Ok(())
}

/// Number of raw entries saved in `dir`'s OptMem store.
pub fn entry_count(dir: &Path) -> usize {
    load_data(&dir.join("optmem"))
        .map(|d| d.entries.len())
        .unwrap_or(0)
}

fn render_pending_prompt(data: &StoreData, lo: usize, hi: usize) -> String {
    let size = hi - lo;
    let mut lines = Vec::new();
    if size <= RAW_MAX {
        for e in &data.entries[lo..hi] {
            lines.push(format!("  #{} {} {}", e.id, e.date, e.text));
        }
    } else {
        let mid = (lo + hi) / 2;
        let left = data
            .tree
            .get(&tree_key(lo, mid))
            .map_or("(missing)", String::as_str);
        let right = data
            .tree
            .get(&tree_key(mid, hi))
            .map_or("(missing)", String::as_str);
        lines.push(format!("  #{} {left}", format_range(lo, mid)));
        lines.push(format!("  #{} {right}", format_range(mid, hi)));
    }
    format!(
        "Next pending block is #{}; call `optmem_nap` with `block = \"{}\"` and a \
         1-line `summary` (<= {ENTRY_CHARS} chars) compressing:\n{}",
        format_range(lo, hi),
        format_range(lo, hi),
        lines.join("\n")
    )
}

pub struct OptMemPlugin {
    dir: PathBuf,
    wake_lines: usize,
}

impl OptMemPlugin {
    pub fn new(base_dir: &Path) -> Self {
        Self {
            dir: base_dir.join("optmem"),
            wake_lines: WAKE_LINES,
        }
    }

    pub fn with_wake_lines(mut self, wake_lines: usize) -> Self {
        self.wake_lines = wake_lines;
        self
    }
}

struct OptMemRun;

#[async_trait]
impl PluginRun for OptMemRun {}

#[async_trait]
impl Plugin for OptMemPlugin {
    fn name(&self) -> &str {
        "optmem-baseline"
    }

    async fn start(
        &self,
        plan: &mut RunPlan,
        _: &PluginCtx,
    ) -> Result<Box<dyn PluginRun>, PluginError> {
        let dir = self.dir.clone();
        let wake_lines = self.wake_lines;
        plan.add_tool(Arc::new(WakeTool {
            dir: dir.clone(),
            wake_lines,
        }));
        plan.add_tool(Arc::new(NoteTool { dir: dir.clone() }));
        plan.add_tool(Arc::new(NapTool { dir: dir.clone() }));
        plan.add_tool(Arc::new(ZoomTool { dir: dir.clone() }));
        plan.add_tool(Arc::new(RecallTool { dir }));
        Ok(Box::new(OptMemRun))
    }
}

static WAKE_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "type": "object",
        "properties": {},
    })
});

static NOTE_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "type": "object",
        "properties": {
            "text": {
                "type": "string",
                "description": "Single-line memory entry (at most 280 characters)"
            }
        },
        "required": ["text"]
    })
});

static NAP_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "type": "object",
        "properties": {
            "block": {
                "type": "string",
                "description": "Pending block range such as \"0-1\" or \"0-3\""
            },
            "summary": {
                "type": "string",
                "description": "Single-line compressed summary (at most 280 characters)"
            }
        },
        "required": ["block", "summary"]
    })
});

static ZOOM_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "type": "object",
        "properties": {
            "target": {
                "type": "string",
                "description": "Block range (\"16-31\") or single entry id (\"42\")"
            }
        },
        "required": ["target"]
    })
});

static RECALL_SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    json!({
        "type": "object",
        "properties": {
            "query": {
                "type": "string",
                "description": "Substring or regular expression to match"
            },
            "regex": {
                "type": "boolean",
                "description": "Treat query as a regular expression (default false)"
            }
        },
        "required": ["query"]
    })
});

struct WakeTool {
    dir: PathBuf,
    wake_lines: usize,
}

#[async_trait]
impl AgentTool for WakeTool {
    fn name(&self) -> &str {
        "optmem_wake"
    }

    fn description(&self) -> &str {
        "Load the hierarchical age-decayed view of persistent memories. Call at the start of every task."
    }

    fn parameters(&self) -> &Value {
        &WAKE_SCHEMA
    }

    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let data = load_data(&self.dir)?;
        let total = data.entries.len();
        if total == 0 {
            return Ok(ToolOutput::text(
                "Memory is empty. Use `optmem_note` to record durable findings.",
            ));
        }
        let blocks = cover(total, self.wake_lines);
        let mut lines = Vec::with_capacity(blocks.len());
        for (lo, hi) in blocks {
            if hi - lo == 1 {
                let e = &data.entries[lo];
                lines.push(format!("#{} {} {}", e.id, e.date, e.text));
            } else {
                let Some(summary) = data.tree.get(&tree_key(lo, hi)) else {
                    let todo = pending(&data);
                    let hint = todo
                        .first()
                        .map(|&(a, b)| render_pending_prompt(&data, a, b))
                        .unwrap_or_default();
                    return Err(ToolError::Message(format!(
                        "Cannot wake: block #{} is not compressed yet. {hint}",
                        format_range(lo, hi)
                    )));
                };
                lines.push(format!("#{} {summary}", format_range(lo, hi)));
            }
        }
        Ok(ToolOutput::text(lines.join("\n")))
    }
}

struct NoteTool {
    dir: PathBuf,
}

#[async_trait]
impl AgentTool for NoteTool {
    fn name(&self) -> &str {
        "optmem_note"
    }

    fn description(&self) -> &str {
        "Append one durable 1-line memory (at most 280 characters, no newlines) to the chronological log."
    }

    fn parameters(&self) -> &Value {
        &NOTE_SCHEMA
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let raw = args
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::Message("missing `text`".into()))?;
        let text = validate_one_line(raw).map_err(ToolError::Message)?;
        let mut data = load_data(&self.dir)?;
        let id = data.entries.len();
        data.entries.push(LogEntry {
            id,
            date: "2026-12-11".into(),
            text,
        });
        save_data(&self.dir, &data)?;
        let todo = pending(&data);
        if let Some(&(lo, hi)) = todo.first() {
            Ok(ToolOutput::text(format!(
                "Noted as #{id}.\n{} summary block(s) pending. {}",
                todo.len(),
                render_pending_prompt(&data, lo, hi)
            )))
        } else {
            Ok(ToolOutput::text(format!("Noted as #{id}.")))
        }
    }
}

struct NapTool {
    dir: PathBuf,
}

#[async_trait]
impl AgentTool for NapTool {
    fn name(&self) -> &str {
        "optmem_nap"
    }

    fn description(&self) -> &str {
        "Store a 1-line (<= 280 chars) compressed summary for the next pending power-of-two memory block."
    }

    fn parameters(&self) -> &Value {
        &NAP_SCHEMA
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let block_str = args
            .get("block")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::Message("missing `block`".into()))?;
        let summary_raw = args
            .get("summary")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::Message("missing `summary`".into()))?;
        let (lo, hi) =
            parse_target(block_str, true).map_err(ToolError::Message)?;
        let summary =
            validate_one_line(summary_raw).map_err(ToolError::Message)?;
        let mut data = load_data(&self.dir)?;
        let size = hi - lo;
        if hi > data.entries.len() {
            return Err(ToolError::Message(format!(
                "block #{} exceeds log length {}",
                format_range(lo, hi),
                data.entries.len()
            )));
        }
        let have = data.levels.get(&size).copied().unwrap_or(0);
        if lo / size != have {
            let todo = pending(&data);
            let next_msg = todo
                .first()
                .map(|&(a, b)| {
                    format!(" Next pending block is #{}.", format_range(a, b))
                })
                .unwrap_or_default();
            return Err(ToolError::Message(format!(
                "block #{} is not next at level {size}.{next_msg}",
                format_range(lo, hi)
            )));
        }
        if size > RAW_MAX {
            let mid = (lo + hi) / 2;
            if !data.tree.contains_key(&tree_key(lo, mid))
                || !data.tree.contains_key(&tree_key(mid, hi))
            {
                return Err(ToolError::Message(format!(
                    "child halves of #{} must be compressed first",
                    format_range(lo, hi)
                )));
            }
        }
        data.tree.insert(tree_key(lo, hi), summary);
        data.levels.insert(size, have + 1);
        save_data(&self.dir, &data)?;
        let todo = pending(&data);
        if let Some(&(n_lo, n_hi)) = todo.first() {
            Ok(ToolOutput::text(format!(
                "Compressed #{}. {} block(s) still pending. {}",
                format_range(lo, hi),
                todo.len(),
                render_pending_prompt(&data, n_lo, n_hi)
            )))
        } else {
            Ok(ToolOutput::text(format!(
                "Compressed #{}. All summary blocks up to date.",
                format_range(lo, hi)
            )))
        }
    }
}

struct ZoomTool {
    dir: PathBuf,
}

#[async_trait]
impl AgentTool for ZoomTool {
    fn name(&self) -> &str {
        "optmem_zoom"
    }

    fn description(&self) -> &str {
        "Expand a block range (like \"16-31\") into its two child halves or inspect a single entry (\"42\")."
    }

    fn parameters(&self) -> &Value {
        &ZOOM_SCHEMA
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let target = args
            .get("target")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::Message("missing `target`".into()))?;
        let (lo, hi) =
            parse_target(target, false).map_err(ToolError::Message)?;
        let data = load_data(&self.dir)?;
        let total = data.entries.len();
        if lo >= total {
            return Err(ToolError::Message(format!(
                "#{} is beyond log length {total}",
                format_range(lo, hi)
            )));
        }
        if hi - lo == 1 {
            let e = &data.entries[lo];
            return Ok(ToolOutput::text(format!(
                "#{} {} {}",
                e.id, e.date, e.text
            )));
        }
        let mid = (lo + hi) / 2;
        let mut lines = Vec::new();
        for (a, b) in [(lo, mid), (mid, hi)] {
            if a < total {
                if b - a == 1 {
                    let e = &data.entries[a];
                    lines.push(format!("#{} {} {}", e.id, e.date, e.text));
                } else {
                    let summary = data
                        .tree
                        .get(&tree_key(a, b))
                        .map_or("not compressed yet", String::as_str);
                    lines.push(format!("#{} {summary}", format_range(a, b)));
                }
            }
        }
        Ok(ToolOutput::text(lines.join("\n")))
    }
}

struct RecallTool {
    dir: PathBuf,
}

#[async_trait]
impl AgentTool for RecallTool {
    fn name(&self) -> &str {
        "optmem_recall"
    }

    fn description(&self) -> &str {
        "Search all raw memory lines by case-insensitive pattern or regex."
    }

    fn parameters(&self) -> &Value {
        &RECALL_SCHEMA
    }

    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .ok_or_else(|| ToolError::Message("missing `query`".into()))?;
        let use_regex =
            args.get("regex").and_then(Value::as_bool).unwrap_or(false);
        let data = load_data(&self.dir)?;
        let mut hits = Vec::new();
        if use_regex {
            let rx = RegexBuilder::new(query)
                .case_insensitive(true)
                .build()
                .map_err(|e| ToolError::Message(e.to_string()))?;
            for e in data.entries.iter().rev() {
                let line = format!("#{} {} {}", e.id, e.date, e.text);
                if rx.is_match(&line) {
                    hits.push(line);
                }
            }
        } else {
            let needle = query.to_lowercase();
            for e in data.entries.iter().rev() {
                let line = format!("#{} {} {}", e.id, e.date, e.text);
                if line.to_lowercase().contains(&needle) {
                    hits.push(line);
                }
            }
        }
        if hits.is_empty() {
            Ok(ToolOutput::text("No memories match."))
        } else {
            Ok(ToolOutput::text(hits.join("\n")))
        }
    }
}
