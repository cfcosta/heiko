//! `edit`: exact text replacement (`docs/reference/tools.md`, "edit"),
//! ported from pi's `edit.ts` and `edit-diff.ts`.
//!
//! **Deliberate difference from pi:** uniqueness is checked in the same
//! space a match was found in. pi always re-normalizes for the
//! occurrence count (`edit-diff.ts:328`), which rejects a match that is
//! unique exactly but has a near-duplicate elsewhere. Here, an edit
//! matched exactly is checked for uniqueness among exact matches; an
//! edit that needed fuzzy matching is checked among fuzzy matches.

use std::io;

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ToolCtx, ToolOutput},
};
use heiko_ai::message::{InputBlock, TextContent};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};
use unicode_normalization::UnicodeNormalization;

use crate::{ABORTED, beneath, lock, path::Root};

const DESCRIPTION: &str = "Edit a single file using exact text replacement. Every edits[].oldText must match a unique, non-overlapping region of the original file. If two changes affect the same block or nearby lines, merge them into one edit instead of emitting overlapping edits. Do not include large unchanged regions just to connect distant changes.";

/// One targeted replacement (`{ oldText, newText }`).
#[derive(Debug, Clone, Deserialize, JsonSchema)]
pub struct EditEntry {
    /// Exact text for one targeted replacement. It must be unique in the original file and must not overlap with any other edits[].oldText in the same call.
    #[serde(rename = "oldText")]
    pub old_text: String,
    /// Replacement text for this targeted edit.
    #[serde(rename = "newText")]
    pub new_text: String,
}

/// Arguments of the `edit` tool.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditArgs {
    /// Path to the file to edit (relative or absolute)
    pub path: String,
    /// One or more targeted replacements. Each edit is matched against the original file, not incrementally. Do not include overlapping or nested edits. If two changes touch the same block or nearby lines, merge them into one edit instead.
    pub edits: Vec<EditEntry>,
}

/// The `edit` tool: exact (falling back to fuzzy) text replacement,
/// under the per-path lock shared with `write`.
pub struct Edit {
    root: Root,
    parameters: Value,
}

impl Edit {
    pub fn new(root: Root) -> Self {
        let parameters = serde_json::to_value(schemars::schema_for!(EditArgs))
            .expect("a generated schema is valid JSON");
        Self { root, parameters }
    }
}

#[async_trait]
impl AgentTool for Edit {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        DESCRIPTION
    }

    fn parameters(&self) -> &Value {
        &self.parameters
    }

    /// Declared directly to the model and blocked inside scripts so
    /// multi-line replacements never pass through double Luau + JSON
    /// string escaping.
    fn exposure(&self) -> heiko_agent::tool::Exposure {
        heiko_agent::tool::Exposure::ModelOnly
    }

    fn prepare_arguments(&self, raw: Value) -> Value {
        prepare_edit_arguments(raw)
    }

    /// The file it changes, as its path resolves: calls on one file run
    /// in the order the model made them.
    fn mutates(&self, args: &Value) -> Option<std::path::PathBuf> {
        self.root.resolve_checked(args.get("path")?.as_str()?).ok()
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if let Value::Object(map) = &args
            && map.contains_key("edits")
            && (map.contains_key("oldText") || map.contains_key("newText"))
        {
            return Err(ToolError::from(
                "Edit tool input is invalid: do not mix 'edits' with top-level 'oldText'/'newText'.",
            ));
        }
        let args: EditArgs = serde_json::from_value(args)?;
        if args.edits.is_empty() {
            return Err(ToolError::from(
                "Edit tool input is invalid. edits must contain at least one replacement.",
            ));
        }

        let resolved = self.root.resolve_checked_async(&args.path).await?;
        let _guard = lock::lock(&resolved).await;

        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let place = std::sync::Arc::new(
            self.root
                .place(&resolved)
                .map_err(|err| edit_io_error(&args.path, &err))?,
        );
        let raw = {
            let place = place.clone();
            beneath::blocking(move || place.read())
                .await
                .map_err(|err| edit_io_error(&args.path, &err))?
        };
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let raw_text = String::from_utf8(raw).map_err(|_| {
            ToolError::from(format!(
                "Could not edit file: {}. File is not valid UTF-8.",
                args.path
            ))
        })?;
        let (bom, content) = split_bom(&raw_text);

        let applied = apply_edits_to_content(content, &args.edits, &args.path)?;
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let final_content = format!("{bom}{}", applied.new_content);
        beneath::blocking(move || place.write(final_content.as_bytes()))
            .await
            .map_err(|err| edit_io_error(&args.path, &err))?;
        if ctx.cancel.is_cancelled() {
            return Err(ToolError::from(ABORTED));
        }

        let (diff, first_changed_line) =
            generate_diff(&args.path, &applied.base_lf, &applied.new_lf);

        Ok(ToolOutput {
            content: vec![InputBlock::Text(TextContent {
                text: format!(
                    "Successfully replaced {} block(s) in {}.",
                    args.edits.len(),
                    args.path
                ),
                text_signature: None,
            })],
            details: Some(json!({
                "diff": diff,
                "firstChangedLine": first_changed_line,
            })),
            structured: None,
        })
    }
}

/// Normalizes accepted `edit` tool argument representations without ever
/// discarding an explicitly supplied `edits` field or merging competing forms:
///
/// 1. **Canonical**: `{ path, edits: [{ oldText, newText }, ...] }` (no
///    top-level `oldText`/`newText`).
/// 2. **Compatibility `edits` forms** (only when top-level `oldText` and
///    `newText` are absent): a single `{ oldText, newText }` object or a JSON
///    string decoding to an array or single `{ oldText, newText }` object is
///    normalized to an `edits` array.
/// 3. **Legacy-only** (only when `edits` is absent): top-level string
///    `oldText` + `newText` is normalized to `edits: [{ oldText, newText }]`.
///
/// Mixed forms (`edits` alongside top-level `oldText` or `newText`) and
/// malformed `edits` values are left untouched so schema validation and
/// `Edit::call` reject them without writing to disk.
fn prepare_edit_arguments(raw: Value) -> Value {
    let Value::Object(mut map) = raw else {
        return raw;
    };

    let has_edits = map.contains_key("edits");
    let has_legacy_key =
        map.contains_key("oldText") || map.contains_key("newText");

    if has_edits && has_legacy_key {
        return Value::Object(map);
    }

    if has_edits {
        if let Some(edits_value) = map.get("edits").cloned() {
            match edits_value {
                Value::String(s) => {
                    if let Ok(parsed) = serde_json::from_str::<Value>(&s) {
                        if parsed.is_array() {
                            map.insert("edits".to_owned(), parsed);
                        } else if is_single_edit_input(&parsed) {
                            map.insert(
                                "edits".to_owned(),
                                Value::Array(vec![parsed]),
                            );
                        }
                    }
                }
                other if is_single_edit_input(&other) => {
                    map.insert("edits".to_owned(), Value::Array(vec![other]));
                }
                _ => {}
            }
        }
        return Value::Object(map);
    }

    let old_text = map
        .get("oldText")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let new_text = map
        .get("newText")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let (Some(old_text), Some(new_text)) = (old_text, new_text) {
        map.remove("oldText");
        map.remove("newText");
        map.insert(
            "edits".to_owned(),
            Value::Array(vec![
                json!({"oldText": old_text, "newText": new_text}),
            ]),
        );
    }

    Value::Object(map)
}

/// A `{ oldText: string, newText: string }` object, as a single edit
/// mistakenly sent instead of a one-element `edits` array.
fn is_single_edit_input(value: &Value) -> bool {
    matches!(
        value,
        Value::Object(o)
            if o.len() == 2
                && matches!(o.get("oldText"), Some(Value::String(_)))
                && matches!(o.get("newText"), Some(Value::String(_)))
    )
}

fn edit_io_error(path: &str, err: &io::Error) -> String {
    format!(
        "Could not edit file: {path}. Error code: {}.",
        crate::errno::code(err)
    )
}

/// Splits a leading UTF-8 byte order mark from decoded text.
fn split_bom(content: &str) -> (&'static str, &str) {
    match content.strip_prefix('\u{FEFF}') {
        Some(rest) => ("\u{FEFF}", rest),
        None => ("", content),
    }
}

/// `"\r\n"` if the file's first line ending is CRLF, else `"\n"`.
fn detect_line_ending(content: &str) -> &'static str {
    match content.find('\n') {
        Some(lf) if content[..lf].ends_with('\r') => "\r\n",
        _ => "\n",
    }
}

fn normalize_to_lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn restore_line_endings(text: &str, ending: &str) -> String {
    if ending == "\r\n" {
        text.replace('\n', "\r\n")
    } else {
        text.to_owned()
    }
}

/// Whitespace that JavaScript's `String.prototype.trimEnd` strips:
/// Unicode whitespace, plus NBSP and the BOM, which Rust's
/// `char::is_whitespace` does not count as whitespace.
fn is_js_trim_whitespace(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{00A0}' | '\u{FEFF}')
}

/// Smart quotes, Unicode dashes and special spaces mapped to their
/// ASCII equivalents, as pi's `normalizeForFuzzyMatch` does.
fn map_fuzzy_char(c: char) -> char {
    match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' => '\'',
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' => '"',
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{00A0}'
        | '\u{2002}'..='\u{200A}'
        | '\u{202F}'
        | '\u{205F}'
        | '\u{3000}' => ' ',
        other => other,
    }
}

/// Normalizes text for fuzzy matching: NFKC, trailing whitespace stripped
/// per line, smart quotes and dashes mapped to ASCII, and special spaces
/// mapped to a normal space.
fn normalize_for_fuzzy_match(text: &str) -> String {
    let nfkc: String = text.nfkc().collect();
    let trimmed = nfkc
        .split('\n')
        .map(|line| line.trim_end_matches(is_js_trim_whitespace))
        .collect::<Vec<_>>()
        .join("\n");
    trimmed.chars().map(map_fuzzy_char).collect()
}

/// LF-normalized view of `original` with a 1-to-1 char-boundary mapping back
/// to original byte offsets. Untouched bytes outside matched spans (including
/// mixed line endings) are never rewritten.
struct LfView {
    text: String,
    /// For every char boundary `b` in `0..=text.len()`, `orig_offsets[b]` is
    /// the corresponding byte offset in the original `content`.
    orig_offsets: Vec<usize>,
}

impl LfView {
    fn new(content: &str) -> Self {
        let mut text = String::with_capacity(content.len());
        let mut orig_offsets = Vec::with_capacity(content.len() + 1);
        let bytes = content.as_bytes();
        let mut pos = 0usize;
        while pos < bytes.len() {
            if bytes[pos] == b'\r' {
                orig_offsets.push(pos);
                text.push('\n');
                if bytes.get(pos + 1) == Some(&b'\n') {
                    pos += 2;
                } else {
                    pos += 1;
                }
            } else {
                let ch = content[pos..].chars().next().expect("non-empty");
                let len = ch.len_utf8();
                orig_offsets.push(pos);
                orig_offsets.resize(orig_offsets.len() + len - 1, 0);
                text.push(ch);
                pos += len;
            }
        }
        orig_offsets.push(content.len());
        Self { text, orig_offsets }
    }

    fn orig_span(&self, lf_start: usize, lf_end: usize) -> (usize, usize) {
        (self.orig_offsets[lf_start], self.orig_offsets[lf_end])
    }
}

/// Returns whether `ch` continues the preceding NFKC normalization cluster
/// (a non-starter combining mark or Hangul V/T jamo).
fn continues_nfkc_cluster(ch: char) -> bool {
    unicode_normalization::char::canonical_combining_class(ch) != 0
        || ('\u{1160}'..='\u{11FF}').contains(&ch)
}

/// Fuzzy-normalized projection of an LF-normalized text that tracks which
/// original LF byte cluster produced each normalized character, allowing
/// unambiguous mapping of fuzzy spans back to original bytes.
struct FuzzyView {
    text: String,
    /// For each `char` in `text`, the `(lf_start, lf_end)` byte span of the
    /// NFKC cluster in `lf_text` that produced it.
    char_spans: Vec<(usize, usize)>,
    /// For every char boundary `b` in `0..=text.len()`, the index into
    /// `char_spans` (`char_spans.len()` at `b == text.len()`).
    byte_to_char: Vec<usize>,
}

impl FuzzyView {
    fn new(lf_text: &str) -> Self {
        let mut text = String::with_capacity(lf_text.len());
        let mut char_spans = Vec::with_capacity(lf_text.len());
        let mut byte_to_char = Vec::with_capacity(lf_text.len() + 1);

        let push_char = |text: &mut String,
                         char_spans: &mut Vec<(usize, usize)>,
                         byte_to_char: &mut Vec<usize>,
                         ch: char,
                         span: (usize, usize)| {
            let idx = char_spans.len();
            let len = ch.len_utf8();
            byte_to_char.push(idx);
            byte_to_char.resize(byte_to_char.len() + len - 1, 0);
            text.push(ch);
            char_spans.push(span);
        };

        let mut line_start = 0usize;
        for segment in lf_text.split_inclusive('\n') {
            let (line, has_nl) = match segment.strip_suffix('\n') {
                Some(line) => (line, true),
                None => (segment, false),
            };
            let mut line_chars: Vec<(char, usize, usize)> = Vec::new();
            let mut iter = line.char_indices().peekable();
            while let Some((rel_start, _)) = iter.next() {
                let mut rel_end = line.len();
                while let Some(&(next_rel, next_ch)) = iter.peek() {
                    if continues_nfkc_cluster(next_ch) {
                        iter.next();
                    } else {
                        rel_end = next_rel;
                        break;
                    }
                }
                let cluster = &line[rel_start..rel_end];
                let abs_start = line_start + rel_start;
                let abs_end = line_start + rel_end;
                for ch in cluster.nfkc() {
                    line_chars.push((ch, abs_start, abs_end));
                }
            }
            while line_chars
                .last()
                .is_some_and(|(ch, _, _)| is_js_trim_whitespace(*ch))
            {
                line_chars.pop();
            }
            for (ch, s, e) in line_chars {
                push_char(
                    &mut text,
                    &mut char_spans,
                    &mut byte_to_char,
                    map_fuzzy_char(ch),
                    (s, e),
                );
            }
            if has_nl {
                let nl_pos = line_start + line.len();
                push_char(
                    &mut text,
                    &mut char_spans,
                    &mut byte_to_char,
                    '\n',
                    (nl_pos, nl_pos + 1),
                );
            }
            line_start += segment.len();
        }
        byte_to_char.push(char_spans.len());

        Self {
            text,
            char_spans,
            byte_to_char,
        }
    }

    /// Maps a non-empty fuzzy byte range `[f_start, f_end)` to an original LF
    /// byte range `(lf_start, lf_end)`, returning `None` if either boundary
    /// splits an expanded NFKC cluster (such as matching half of a ligature).
    fn map_to_lf_span(
        &self,
        f_start: usize,
        f_end: usize,
    ) -> Option<(usize, usize)> {
        let first_char = self.byte_to_char[f_start];
        let end_char = self.byte_to_char[f_end];
        if first_char >= end_char {
            return None;
        }
        let last_char = end_char - 1;
        if first_char > 0
            && self.char_spans[first_char - 1] == self.char_spans[first_char]
        {
            return None;
        }
        if end_char < self.char_spans.len()
            && self.char_spans[last_char] == self.char_spans[end_char]
        {
            return None;
        }
        Some((self.char_spans[first_char].0, self.char_spans[last_char].1))
    }
}

fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.matches(needle).count()
}

fn empty_old_text_error(path: &str, index: usize, total: usize) -> String {
    if total == 1 {
        format!("oldText must not be empty in {path}.")
    } else {
        format!("edits[{index}].oldText must not be empty in {path}.")
    }
}

fn not_found_error(path: &str, index: usize, total: usize) -> String {
    if total == 1 {
        format!(
            "Could not find the exact text in {path}. The old text must match exactly including all whitespace and newlines."
        )
    } else {
        format!(
            "Could not find edits[{index}] in {path}. The oldText must match exactly including all whitespace and newlines."
        )
    }
}

fn ambiguous_fuzzy_span_error(
    path: &str,
    index: usize,
    total: usize,
) -> String {
    if total == 1 {
        format!(
            "Could not map fuzzy match unambiguously to original bytes in {path}. Provide exact text or expand the match boundary."
        )
    } else {
        format!(
            "Could not map fuzzy match for edits[{index}] unambiguously to original bytes in {path}. Provide exact text or expand the match boundary."
        )
    }
}

fn duplicate_error(
    path: &str,
    index: usize,
    total: usize,
    occurrences: usize,
) -> String {
    if total == 1 {
        format!(
            "Found {occurrences} occurrences of the text in {path}. The text must be unique. Please provide more context to make it unique."
        )
    } else {
        format!(
            "Found {occurrences} occurrences of edits[{index}] in {path}. Each oldText must be unique. Please provide more context to make it unique."
        )
    }
}

fn overlap_error(path: &str, first: usize, second: usize) -> String {
    format!(
        "edits[{first}] and edits[{second}] overlap in {path}. Merge them into one edit or target disjoint regions."
    )
}

fn no_change_error(path: &str, total: usize) -> String {
    if total == 1 {
        format!(
            "No changes made to {path}. The replacement produced identical content. This might indicate an issue with special characters or the text not existing as expected."
        )
    } else {
        format!(
            "No changes made to {path}. The replacements produced identical content."
        )
    }
}

/// A matched edit resolved to exact byte coordinates in the original file.
#[derive(Clone)]
struct MatchedEdit {
    edit_index: usize,
    orig_start: usize,
    orig_end: usize,
    replacement: String,
}

struct AppliedEdits {
    new_content: String,
    base_lf: String,
    new_lf: String,
}

/// Resolves each edit independently (exact first, then fuzzy) to an
/// unambiguous byte span of `content`, verifies non-overlap in original byte
/// coordinates, and splices replacements directly into `content` so every
/// byte outside the matched spans stays untouched.
fn apply_edits_to_content(
    content: &str,
    edits: &[EditEntry],
    path: &str,
) -> Result<AppliedEdits, ToolError> {
    let normalized_edits: Vec<(String, String)> = edits
        .iter()
        .map(|e| (normalize_to_lf(&e.old_text), normalize_to_lf(&e.new_text)))
        .collect();
    let total = normalized_edits.len();

    for (i, (old, _)) in normalized_edits.iter().enumerate() {
        if old.is_empty() {
            return Err(ToolError::from(empty_old_text_error(path, i, total)));
        }
    }

    let default_ending = detect_line_ending(content);
    let lf = LfView::new(content);
    let mut fuzzy_view: Option<FuzzyView> = None;

    let mut matched: Vec<MatchedEdit> = Vec::with_capacity(total);
    for (i, (lf_old, lf_new)) in normalized_edits.iter().enumerate() {
        let exact_count = count_occurrences(&lf.text, lf_old);
        let (orig_start, orig_end) = if exact_count == 1 {
            let lf_start = lf.text.find(lf_old.as_str()).expect("count == 1");
            lf.orig_span(lf_start, lf_start + lf_old.len())
        } else if exact_count > 1 {
            return Err(ToolError::from(duplicate_error(
                path,
                i,
                total,
                exact_count,
            )));
        } else {
            let fuzzy_old = normalize_for_fuzzy_match(lf_old);
            if fuzzy_old.is_empty() {
                return Err(ToolError::from(not_found_error(path, i, total)));
            }
            let view =
                fuzzy_view.get_or_insert_with(|| FuzzyView::new(&lf.text));
            let fuzzy_count = count_occurrences(&view.text, &fuzzy_old);
            if fuzzy_count == 0 {
                return Err(ToolError::from(not_found_error(path, i, total)));
            }
            if fuzzy_count > 1 {
                return Err(ToolError::from(duplicate_error(
                    path,
                    i,
                    total,
                    fuzzy_count,
                )));
            }
            let f_start =
                view.text.find(fuzzy_old.as_str()).expect("count == 1");
            let (lf_start, lf_end) = view
                .map_to_lf_span(f_start, f_start + fuzzy_old.len())
                .ok_or_else(|| {
                    ToolError::from(ambiguous_fuzzy_span_error(path, i, total))
                })?;
            lf.orig_span(lf_start, lf_end)
        };

        let matched_slice = &content[orig_start..orig_end];
        let span_ending = if matched_slice.contains("\r\n") {
            "\r\n"
        } else if matched_slice.contains('\n') {
            "\n"
        } else {
            default_ending
        };
        let replacement = restore_line_endings(lf_new, span_ending);

        matched.push(MatchedEdit {
            edit_index: i,
            orig_start,
            orig_end,
            replacement,
        });
    }

    matched.sort_by_key(|m| m.orig_start);
    for pair in matched.windows(2) {
        let (previous, current) = (&pair[0], &pair[1]);
        if previous.orig_end > current.orig_start {
            return Err(ToolError::from(overlap_error(
                path,
                previous.edit_index,
                current.edit_index,
            )));
        }
    }

    let new_content = apply_replacements(content, &matched);
    if content == new_content {
        return Err(ToolError::from(no_change_error(path, total)));
    }

    let new_lf = normalize_to_lf(&new_content);
    Ok(AppliedEdits {
        new_content,
        base_lf: lf.text,
        new_lf,
    })
}

/// Splices `replacements` (sorted by `orig_start`, non-overlapping) into
/// `content` in reverse order, keeping every byte outside matched spans
/// verbatim.
fn apply_replacements(content: &str, replacements: &[MatchedEdit]) -> String {
    let mut result = content.to_owned();
    for replacement in replacements.iter().rev() {
        result.replace_range(
            replacement.orig_start..replacement.orig_end,
            &replacement.replacement,
        );
    }
    result
}

/// A unified diff (`similar`) of the change, and the first changed line
/// number in `new` (`tools.md`, "edit", "Result details"). Lines end at
/// `\n` only, as `read` numbers them: `similar`'s own split also ends
/// one at a lone `\r`.
pub(crate) fn generate_diff(
    path: &str,
    old: &str,
    new: &str,
) -> (String, usize) {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let new: Vec<&str> = new.split_inclusive('\n').collect();
    let diff = TextDiff::from_slices(&old, &new);
    // The lines are written here, not by `similar`: over slices it ends
    // each line it writes with another `\n`, and told the slices end in
    // newlines, it takes a lone `\r` for one.
    let mut text = String::new();
    for (i, hunk) in diff
        .unified_diff()
        .context_radius(4)
        .iter_hunks()
        .enumerate()
    {
        if i == 0 {
            text.push_str(&format!("--- {path}\n+++ {path}\n"));
        }
        text.push_str(&format!("{}\n", hunk.header()));
        for change in hunk.iter_changes() {
            text.push(match change.tag() {
                ChangeTag::Equal => ' ',
                ChangeTag::Delete => '-',
                ChangeTag::Insert => '+',
            });
            let line = change.value();
            text.push_str(line);
            if !line.ends_with('\n') {
                text.push_str("\n\\ No newline at end of file\n");
            }
        }
    }

    let mut new_line = 1usize;
    let mut first_changed = None;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Equal => new_line += 1,
            ChangeTag::Insert | ChangeTag::Delete => {
                first_changed = Some(new_line);
                break;
            }
        }
    }
    (text, first_changed.unwrap_or(1))
}
