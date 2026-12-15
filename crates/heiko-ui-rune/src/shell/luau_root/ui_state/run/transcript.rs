//! Direct-bridge `window.state` projections for `transcript_page`,
//! `transcript_text`, `transcript_tools`, and `inspector`.

use std::{
    collections::BTreeSet,
    panic::{AssertUnwindSafe, catch_unwind},
};

use heiko_ui_data::markdown::{self, Block, Span as MdSpan};
use heiko_ui_kit_rune::assets::State;
use heiko_ui_plugin::{
    points::{self, AtAnchor, AtCard, AtMessage, AtRun},
    step::{Body, Receipt, Step},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunStatus as ViewRunStatus, RunView, ToolCard, ToolState},
};
use serde_json::{Map, Value, json};

use super::{
    DETAILS_SECTION,
    inspector_tab_ids,
    is_permitted_url,
    logical_item_id,
    unique_item_id,
};
use crate::{
    RuneShellState,
    bridge::{
        format_retry_label,
        format_stop_notice,
        project_tool_card,
        resolve_run_repository_names,
    },
    format::{format_tokens, status_display_label},
    plugins::contributions_by,
    shell::luau_root::{canonical_digest as digest, display_capped as capped},
    state::SpineStepState,
};

const MAX_TEXT_BYTES: usize = 4096;
const MAX_PREVIEW_BYTES: usize = 512;
const MAX_LABEL_BYTES: usize = 256;
const MAX_URL_BYTES: usize = 2048;
const MAX_SUMMARY_BYTES: usize = 2048;
const MAX_TEXT_ROWS: usize = 64;
const MAX_TOOL_ROWS: usize = 128;
const MAX_PLUGIN_SLOTS_PER_POINT: usize = 8;
const MAX_EVENTS: usize = 64;
const MAX_REPOS: usize = 16;
const METER_TICKS: usize = 24;
const CONTEXT_SLOT: &str = "native/transcript-context";

pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    allows_inspector: bool,
) {
    if let Some(val) = capture_transcript_page(state) {
        map.insert("transcript_page".into(), val);
    }
    if let Some(val) = capture_transcript_text(state) {
        map.insert("transcript_text".into(), val);
    }
    if let Some(val) = capture_transcript_tools(state) {
        map.insert("transcript_tools".into(), val);
    }
    if let Some(val) = capture_inspector(state, allows_inspector) {
        map.insert("inspector".into(), val);
    }
}

fn capture_transcript_page(state: &RuneShellState) -> Option<Value> {
    state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
        let project = workspace.active_project_id();
        let project_id = project.as_ref().map(|id| id.as_str());
        let count = run.items.len();
        let fork_status = state.fork_action_status(run.id.0.as_ref());
        let ended = run.ending.is_some();
        let follow_tail = state.transcript_follow_tail;
        let selected_item = state
            .transcript_selected
            .as_ref()
            .filter(|(rid, _)| rid == &run.id)
            .map(|(_, item)| item.as_str());

        let start = if count > 128 && follow_tail {
            count.saturating_sub(128)
        } else {
            0
        };
        let end = count.min(start.saturating_add(128));
        let mut seen_ids = BTreeSet::new();
        let mut rows = Vec::with_capacity(end - start);
        let mut row_ids = Vec::with_capacity(end - start);

        for (idx, item) in run.items[start..end].iter().enumerate() {
            let abs_idx = start + idx;
            let id =
                unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
            let row_selected = selected_item == Some(id.as_str());
            row_ids.push(id.clone());
            rows.push(json!({
                "id": id,
                "revision": "",
                "selected": row_selected,
                "item": project_page_row_kind(item, abs_idx, ended, fork_status),
            }));
        }

        let revision = digest((
            project_id,
            run.id.0.as_ref(),
            count,
            start,
            &row_ids,
            follow_tail,
            selected_item,
            fork_status,
            ended,
        ));
        for row in &mut rows {
            if let Some(obj) = row.as_object_mut() {
                obj.insert("revision".into(), json!(revision));
            }
        }

        Some(json!({
            "run": run.id.0.as_ref(),
            "revision": revision,
            "count": count,
            "start": start,
            "anchor_index": Value::Null,
            "follow_tail": follow_tail,
            "complete": true,
            "missing_count": 0,
            "rows": rows,
        }))
    })
}

fn project_page_row_kind(
    item: &Item,
    index: usize,
    ended: bool,
    fork_status: Option<&str>,
) -> Value {
    match item {
        Item::User(body) => json!({
            "kind": "user",
            "text": capped(body, MAX_TEXT_BYTES),
        }),
        Item::Text(body) | Item::Heiko(body) => json!({
            "kind": "assistant",
            "text": capped(body, MAX_TEXT_BYTES),
        }),
        Item::Plugin(note) => json!({
            "kind": "assistant",
            "text": capped(&note.text, MAX_TEXT_BYTES),
        }),
        Item::Tool(card) => {
            let step = project_tool_card(index + 1, card);
            let status = match step.state {
                SpineStepState::Running => "running",
                SpineStepState::Done => "done",
                SpineStepState::Failed => "failed",
                SpineStepState::Refused => "refused",
                SpineStepState::Stopped => "stopped",
                SpineStepState::WaitsOnYou => "waits_on_you",
            };
            json!({
                "kind": "tool",
                "verb": capped(&step.verb, MAX_LABEL_BYTES),
                "subject": capped(&step.subject, MAX_LABEL_BYTES),
                "receipt": capped(&step.receipt, MAX_LABEL_BYTES),
                "status": status,
            })
        }
        Item::Retry {
            attempt,
            delay,
            error,
        } => json!({
            "kind": "notice",
            "label": capped(&format_retry_label(*attempt, *delay), MAX_LABEL_BYTES),
            "detail": (!error.trim().is_empty()).then(|| capped(error, MAX_TEXT_BYTES)),
            "error": false,
        }),
        Item::Stop { stop, .. } => {
            if let Some((label, detail, is_error)) = format_stop_notice(stop) {
                let detail = detail
                    .filter(|_| is_error || !ended)
                    .map(|d| capped(&d, MAX_TEXT_BYTES));
                json!({
                    "kind": "notice",
                    "label": capped(&label, MAX_LABEL_BYTES),
                    "detail": detail,
                    "error": is_error,
                })
            } else {
                json!({ "kind": "other", "label": "Stopped" })
            }
        }
        Item::TurnEnd { turn } => json!({
            "kind": "turn_end",
            "turn": turn,
            "can_fork": fork_status.is_none(),
            "fork_label": fork_status.unwrap_or("Fork here"),
        }),
        Item::Pictures(pictures) => json!({
            "kind": "pictures",
            "count": pictures.len(),
        }),
        Item::Anchor { plugin, key, .. } => json!({
            "kind": "anchor",
            "plugin": capped(plugin, MAX_LABEL_BYTES),
            "key": capped(key, MAX_LABEL_BYTES),
        }),
        Item::Thinking { secs, .. } => json!({
            "kind": "other",
            "label": secs.map_or_else(|| "Thinking".to_owned(), |s| format!("Thought for {s}s")),
        }),
        Item::Landed(card) => json!({
            "kind": "other",
            "label": capped(&format!("Landed {} changes", card.changes.len()), MAX_LABEL_BYTES),
        }),
        Item::ForkReady { fork } => json!({
            "kind": "other",
            "label": capped(&format!("Fork ready: {}", fork.0), MAX_LABEL_BYTES),
        }),
        Item::Rewrite {
            tokens,
            idle,
            model_edited,
            ..
        } => {
            let head = if *model_edited {
                "Context edited"
            } else if *idle {
                "Context compacted while idle"
            } else {
                "Context compacted"
            };
            let label = match tokens {
                Some((before, after)) if *before > *after => {
                    let saved = before - after;
                    if saved >= 1_000 {
                        format!("{head} · −{:.1}K tok", saved as f64 / 1_000.0)
                    } else {
                        format!("{head} · −{saved} tok")
                    }
                }
                _ => head.to_owned(),
            };
            json!({
                "kind": "other",
                "label": capped(&label, MAX_LABEL_BYTES),
            })
        }
    }
}

fn capture_transcript_text(state: &RuneShellState) -> Option<Value> {
    let (project_id, run) = state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?;
        if run.items.len() > MAX_TEXT_ROWS {
            return None;
        }
        let project_id = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        Some((project_id, run.clone()))
    })?;

    let run_info = run.info();
    let ended = run.ending.is_some();
    let mut rows = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut row_ids = Vec::new();

    for (idx, item) in run.items.iter().enumerate() {
        let id = unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
        match item {
            Item::User(body) if !body.trim().is_empty() => {
                let at_msg = AtMessage {
                    run: run_info.clone(),
                    index: idx,
                    text: body.clone(),
                };
                let has_mount =
                    !contributions_by(state, points::USER_MESSAGE, &at_msg)
                        .is_empty();
                let mount_slot =
                    has_mount.then(|| format!("native/transcript-user/{id}"));
                row_ids.push(id.clone());
                rows.push(json!({
                    "id": id,
                    "revision": "",
                    "kind": {
                        "kind": "user",
                        "text": capped(body, MAX_TEXT_BYTES),
                        "mount_slot": mount_slot,
                    },
                }));
            }
            Item::Text(body) | Item::Heiko(body) => {
                push_assistant_text_row(id, body, &mut row_ids, &mut rows);
            }
            Item::Plugin(note) => {
                push_assistant_text_row(
                    id,
                    &note.text,
                    &mut row_ids,
                    &mut rows,
                );
            }
            Item::Retry {
                attempt,
                delay,
                error,
            } => {
                row_ids.push(id.clone());
                rows.push(json!({
                    "id": id,
                    "revision": "",
                    "kind": {
                        "kind": "notice",
                        "label": capped(&format_retry_label(*attempt, *delay), MAX_LABEL_BYTES),
                        "detail": (!error.trim().is_empty()).then(|| capped(error, MAX_TEXT_BYTES)),
                        "error": false,
                        "retry": true,
                    },
                }));
            }
            Item::Stop { stop, .. } => {
                if let Some((label, detail, is_error)) =
                    format_stop_notice(stop)
                {
                    let detail = detail
                        .filter(|_| is_error || !ended)
                        .map(|d| capped(&d, MAX_TEXT_BYTES));
                    row_ids.push(id.clone());
                    rows.push(json!({
                        "id": id,
                        "revision": "",
                        "kind": {
                            "kind": "notice",
                            "label": capped(&label, MAX_LABEL_BYTES),
                            "detail": detail,
                            "error": is_error,
                            "retry": false,
                        },
                    }));
                }
            }
            Item::Anchor { plugin, key, by } => {
                let at_anchor = AtAnchor {
                    run: run_info.clone(),
                    key: key.clone(),
                    index: idx,
                };
                let entries =
                    contributions_by(state, points::TRANSCRIPT, &at_anchor);
                let anchor_revision =
                    digest((&id, idx, plugin, key, by, &entries));
                let slot = format!("native/transcript-anchor/{id}");
                let label = source_label(by.as_deref().unwrap_or(plugin));
                row_ids.push(anchor_revision.clone());
                rows.push(json!({
                    "id": id,
                    "revision": "",
                    "kind": {
                        "kind": "anchor",
                        "plugin": capped(plugin, MAX_LABEL_BYTES),
                        "key": capped(key, MAX_LABEL_BYTES),
                        "source_label": label,
                        "mount_slot": slot,
                        "anchor_revision": anchor_revision,
                    },
                }));
            }
            _ => {}
        }
    }

    if matches!(run.status, ViewRunStatus::Interrupted)
        && !matches!(run.items.last(), Some(Item::Stop { .. }))
    {
        let id = format!("notice:interrupted:{}", run.id.0);
        row_ids.push(id.clone());
        rows.push(json!({
            "id": id,
            "revision": "",
            "kind": {
                "kind": "notice",
                "label": "Run interrupted",
                "detail": "Send a message to continue.",
                "error": false,
                "retry": false,
            },
        }));
    }

    let at_run = AtRun { run: run_info };
    let has_context =
        !contributions_by(state, points::CONTEXT, &at_run).is_empty();
    let context_slot = has_context.then(|| CONTEXT_SLOT.to_owned());

    let revision = digest((
        project_id.as_deref(),
        run.id.0.as_ref(),
        ended,
        &row_ids,
        has_context,
    ));
    for row in &mut rows {
        if let Some(obj) = row.as_object_mut() {
            obj.insert("revision".into(), json!(revision));
        }
    }

    Some(json!({
        "run": run.id.0.as_ref(),
        "revision": revision,
        "rows": rows,
        "context_slot": context_slot,
        "has_context": has_context,
    }))
}

fn push_assistant_text_row(
    id: String,
    body: &str,
    row_ids: &mut Vec<String>,
    rows: &mut Vec<Value>,
) {
    let blocks = markdown::blocks(body);
    let preview = plain_preview(&blocks);
    let links = extract_links(&blocks, &id);
    let slot = format!("native/transcript-rich/{id}");
    row_ids.push(id.clone());
    rows.push(json!({
        "id": id,
        "revision": "",
        "kind": {
            "kind": "assistant",
            "preview": preview,
            "rich_slot": slot,
            "links": links,
        },
    }));
}

fn collect_inline_links(inline: &[MdSpan], out: &mut Vec<String>) {
    for part in inline {
        if let Some(url) = part.link.as_deref() {
            let trimmed = url.trim();
            if !trimmed.is_empty()
                && out.last().map(String::as_str) != Some(trimmed)
            {
                out.push(capped(trimmed, MAX_URL_BYTES));
            }
        }
    }
}

fn collect_block_links(blocks: &[Block], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                collect_inline_links(inline, out);
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_block_links(item, out);
                }
            }
            Block::Quote(quoted) => collect_block_links(quoted, out),
            Block::Table { head, rows, .. } => {
                for cell in head {
                    collect_inline_links(cell, out);
                }
                for row in rows {
                    for cell in row {
                        collect_inline_links(cell, out);
                    }
                }
            }
            Block::Code { .. } | Block::Rule => {}
        }
    }
}

fn extract_links(blocks: &[Block], row_id: &str) -> Vec<Value> {
    let mut urls = Vec::new();
    collect_block_links(blocks, &mut urls);
    urls.into_iter()
        .enumerate()
        .map(|(index, url)| {
            let permitted = is_permitted_url(&url);
            let id = digest((row_id, index, &url));
            json!({
                "id": id,
                "url": url,
                "permitted": permitted,
            })
        })
        .collect()
}

fn push_preview_chunk(out: &mut String, raw: &str) {
    let trimmed = raw.trim();
    if !trimmed.is_empty() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
}

fn collect_plain_preview(blocks: &[Block], out: &mut String) {
    for block in blocks {
        if out.len() >= MAX_PREVIEW_BYTES {
            break;
        }
        match block {
            Block::Paragraph(inline) | Block::Heading(_, inline) => {
                push_preview_chunk(out, &markdown::plain(inline));
            }
            Block::Code { text, .. } => push_preview_chunk(out, text),
            Block::List { items, .. } => {
                for item in items {
                    collect_plain_preview(item, out);
                }
            }
            Block::Quote(quoted) => collect_plain_preview(quoted, out),
            Block::Table { head, rows, .. } => {
                for cell in head {
                    push_preview_chunk(out, &markdown::plain(cell));
                }
                for row in rows {
                    for cell in row {
                        push_preview_chunk(out, &markdown::plain(cell));
                    }
                }
            }
            Block::Rule => {}
        }
    }
}

fn plain_preview(blocks: &[Block]) -> String {
    let mut out = String::new();
    collect_plain_preview(blocks, &mut out);
    capped(&out, MAX_PREVIEW_BYTES)
}

fn source_label(raw: &str) -> String {
    let stripped = raw.strip_prefix("heiko-").unwrap_or(raw).trim();
    if stripped.is_empty() {
        return "Plugin".to_owned();
    }
    let mut chars = stripped.chars();
    let Some(first) = chars.next() else {
        return "Plugin".to_owned();
    };
    let mut label = String::new();
    for ch in first.to_uppercase() {
        label.push(ch);
    }
    label.push_str(chars.as_str());
    capped(&label, MAX_LABEL_BYTES)
}

fn capture_transcript_tools(state: &RuneShellState) -> Option<Value> {
    let (project, run) = state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run().run()?.clone();
        let project = workspace.active_project_id();
        Some((project, run))
    })?;

    let mut rows = Vec::new();
    let mut seen_ids = BTreeSet::new();
    let mut seen_calls = BTreeSet::new();
    let mut row_digests = Vec::new();

    for item in &run.items {
        if rows.len() >= MAX_TOOL_ROWS {
            break;
        }
        let Item::Tool(card) = item else {
            continue;
        };
        if !seen_calls.insert(card.call_id.clone()) {
            continue;
        }
        let id = unique_item_id(logical_item_id(&run.id, item), &mut seen_ids);
        let row = project_tool_row(state, &run, card, &id);
        row_digests.push((id, card.call_id.clone()));
        rows.push(row);
    }

    let run_str = run.id.0.to_string();
    let revision = digest((
        project.as_ref().map(|id| id.as_str()),
        &run_str,
        &row_digests,
    ));
    Some(json!({
        "run": run_str,
        "revision": revision,
        "rows": rows,
    }))
}

fn safe_contributions_by<Cx, Out>(
    state: &RuneShellState,
    point: heiko_ui_plugin::Point<Cx, Out>,
    at: &Cx,
) -> Vec<(&'static str, Out)>
where
    Cx: heiko_ui_plugin::PointCx,
    Out: 'static,
{
    catch_unwind(AssertUnwindSafe(|| contributions_by(state, point, at)))
        .unwrap_or_default()
}

fn fallback_summary(card: &ToolCard) -> Option<Value> {
    if card.dropped.is_some() {
        return None;
    }
    let args = match &card.data.args {
        serde_json::Value::Null => None,
        serde_json::Value::Object(map) if map.is_empty() => None,
        other => serde_json::to_string_pretty(other)
            .ok()
            .map(|text| capped(&text, MAX_SUMMARY_BYTES)),
    };
    let (output, output_is_error) = if let Some(res) = card.data.result.as_ref()
    {
        if !res.text.is_empty() {
            (Some(capped(&res.text, MAX_SUMMARY_BYTES)), res.error)
        } else {
            (None, false)
        }
    } else if let Some(partial) =
        card.data.partial.as_ref().filter(|p| !p.is_empty())
    {
        (Some(capped(partial, MAX_SUMMARY_BYTES)), false)
    } else {
        (None, false)
    };
    let error = match &card.state {
        ToolState::Failed(err) if !err.trim().is_empty() => {
            let already_shown = output
                .as_ref()
                .is_some_and(|text| text.contains(err.as_str()));
            (!already_shown).then(|| capped(err, MAX_SUMMARY_BYTES))
        }
        ToolState::Blocked { plugin, reason } if !reason.trim().is_empty() => {
            let msg = if reason.starts_with("Blocked by") {
                reason.clone()
            } else {
                format!("Blocked by {plugin}: {reason}")
            };
            Some(capped(&msg, MAX_SUMMARY_BYTES))
        }
        _ => None,
    };
    if args.is_none() && output.is_none() && error.is_none() {
        return None;
    }
    Some(json!({
        "args": args,
        "output": output,
        "output_is_error": output_is_error,
        "error": error,
    }))
}

fn project_tool_row(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    id: &str,
) -> Value {
    let at = AtCard {
        run: run.info(),
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        keys: card.anchors.iter().map(|(_, k)| k.clone()).collect(),
        data: card.data.clone(),
        summary: card.summary.clone(),
        cut: card.cut.as_deref().cloned(),
    };

    let (card_owner, step) = if card.dropped.is_none() {
        safe_contributions_by(state, points::CARD, &at)
            .into_iter()
            .next()
            .map_or((None, Step::default()), |(owner, st)| (Some(owner), st))
    } else {
        (None, Step::default())
    };

    let mark_state: Option<State> = if step.waits {
        Some(State::Asks)
    } else if step.failed.is_some() {
        Some(State::Failing)
    } else if step.going {
        Some(State::Working)
    } else {
        match &card.state {
            ToolState::Running => Some(State::Working),
            ToolState::Failed(_) | ToolState::Blocked { .. } => {
                Some(State::Failing)
            }
            ToolState::Flagged { .. } => Some(State::Asks),
            ToolState::Done { .. } => None,
        }
    };
    let mark = mark_state.map_or_else(
        || "none".to_owned(),
        |st| format!("{st:?}").to_lowercase(),
    );
    let loading = matches!(mark_state, Some(State::Working));

    let subject = capped(
        step.subject.as_deref().unwrap_or(card.summary.as_str()),
        MAX_LABEL_BYTES,
    );
    let said = step
        .receipt
        .iter()
        .map(Receipt::text)
        .collect::<Vec<_>>()
        .join(" · ");
    let raw_receipt = if !said.is_empty() {
        said
    } else {
        match &card.state {
            ToolState::Done { summary } => summary.clone().unwrap_or_default(),
            ToolState::Failed(err) => {
                err.lines().next().unwrap_or(err.as_str()).to_owned()
            }
            ToolState::Blocked { reason, .. } => {
                reason.lines().next().unwrap_or(reason.as_str()).to_owned()
            }
            ToolState::Running | ToolState::Flagged { .. } => String::new(),
        }
    };
    let receipt = capped(&raw_receipt, MAX_LABEL_BYTES);

    let fallback = step
        .body
        .is_none()
        .then(|| fallback_summary(card))
        .flatten();
    let always_open =
        matches!(step.body, Some(Body::Tree { folds: false, .. }));
    let has_body = step.body.is_some() || fallback.is_some();
    let expanded = always_open
        || state
            .expanded_cards
            .contains(&(run.id.0.to_string(), card.call_id.clone()));

    let mark_slot_name = format!("native/tool-mark/{}", card.call_id);
    let receipt_slot_name = (!receipt.is_empty() || (has_body && !always_open))
        .then(|| format!("native/tool-receipt/{}", card.call_id));
    let body_slot_name = (expanded && has_body)
        .then(|| format!("native/tool-body/{}", card.call_id));
    let action_slot_name = card_owner
        .zip(step.action.as_ref())
        .map(|_| format!("native/tool-action/{}", card.call_id));

    let badge_count = safe_contributions_by(state, points::CARD_BADGE, &at)
        .len()
        .min(MAX_PLUGIN_SLOTS_PER_POINT);
    let badge_slots: Vec<String> = (0..badge_count)
        .map(|i| format!("native/tool-badge/{}/{i}", card.call_id))
        .collect();

    let card_body_count = safe_contributions_by(state, points::CARD_BODY, &at)
        .len()
        .min(MAX_PLUGIN_SLOTS_PER_POINT);
    let card_body_slots: Vec<String> = (0..card_body_count)
        .map(|i| format!("native/tool-card-body/{}/{i}", card.call_id))
        .collect();

    let stat_count = safe_contributions_by(state, points::CARD_STAT, &at)
        .len()
        .min(MAX_PLUGIN_SLOTS_PER_POINT);
    let stat_slots: Vec<String> = (0..stat_count)
        .map(|i| format!("native/tool-stat/{}/{i}", card.call_id))
        .collect();

    json!({
        "id": id,
        "call_id": card.call_id,
        "tool": capped(&card.tool, MAX_LABEL_BYTES),
        "subject": subject,
        "receipt": receipt,
        "mark": mark,
        "loading": loading,
        "expanded": expanded,
        "has_body": has_body,
        "always_open": always_open,
        "mark_slot": mark_slot_name,
        "receipt_slot": receipt_slot_name,
        "body_slot": body_slot_name,
        "action_slot": action_slot_name,
        "badge_slots": badge_slots,
        "card_body_slots": card_body_slots,
        "stat_slots": stat_slots,
        "fallback": fallback,
    })
}

fn capture_inspector(
    state: &RuneShellState,
    allows_inspector: bool,
) -> Option<Value> {
    let (project, live_run, repositories) =
        state.with_workspace(|workspace| {
            let Route::Run(_) = workspace.route() else {
                return None;
            };
            let live_run = workspace.selected_client_run().run()?.clone();
            let mut repositories = resolve_run_repository_names(
                &live_run.repos,
                &workspace.synced.catalog.repos,
            );
            repositories.truncate(MAX_REPOS);
            Some((
                workspace.active_project_id().map(|id| id.0),
                live_run,
                repositories,
            ))
        })?;

    let placement = if allows_inspector { "pane" } else { "drawer" };
    let open = if allows_inspector {
        state.inspector_open
    } else {
        state.inspector_drawer_open
    };
    let active_ui_run = state
        .runs
        .iter()
        .find(|entry| entry.id == live_run.id.0.as_ref());
    let event_count = live_run.items.len();
    let events_open = state.inspector_events_open;

    let selected_section = state
        .inspector_selected
        .as_ref()
        .filter(|(rid, _)| rid == &live_run.id)
        .map(|(_, sec)| sec.as_str());

    let mut tabs = Vec::new();
    let mut details = Value::Null;
    let mut events = Vec::new();
    let mut has_panel_body = false;
    let active_selected;

    if open {
        let candidates = inspector_tab_ids(state, &live_run);
        let resolved = selected_section
            .filter(|sec| candidates.iter().any(|(id, _, _, _)| id == *sec))
            .unwrap_or(DETAILS_SECTION);
        active_selected = resolved.to_owned();
        for (id, title, owner, point) in candidates {
            if id == active_selected {
                has_panel_body = true;
            }
            tabs.push(json!({
                "id": id,
                "title": title,
                "owner": owner,
                "point": point,
            }));
        }

        if active_selected == DETAILS_SECTION {
            let status = active_ui_run
                .map(|run| status_display_label(run.status).to_owned())
                .unwrap_or_else(|| {
                    live_status_label(&live_run.status).to_owned()
                });
            let turns = live_run
                .items
                .iter()
                .filter(|item| {
                    matches!(
                        item,
                        Item::Text(_) | Item::Heiko(_) | Item::Plugin(_)
                    )
                })
                .count();
            let model = active_ui_run
                .map(|run| run.model.as_str())
                .filter(|model| !model.is_empty())
                .unwrap_or(live_run.model.as_str());
            let agent = if live_run.agent.is_empty() {
                "coder"
            } else {
                live_run.agent.as_str()
            };
            let terminal_error = match &live_run.status {
                ViewRunStatus::Finished(
                    heiko_agent::event::StopReason::Error(err),
                ) if !err.trim().is_empty() => Some(capped(err.trim(), 512)),
                _ => live_run.items.iter().rev().find_map(|item| match item {
                    Item::Stop {
                        stop: heiko_agent::event::StopReason::Error(err),
                        ..
                    } if !err.trim().is_empty() => {
                        Some(capped(err.trim(), 512))
                    }
                    _ => None,
                }),
            };
            let tokens_used = active_ui_run
                .map(|run| run.tokens_used)
                .unwrap_or(live_run.usage.tokens);
            let limits: Vec<Value> = live_run
                .meters()
                .into_iter()
                .map(|meter| {
                    json!({
                        "label": meter.label,
                        "value": capped(&meter.value, 64),
                        "meter": format_meter_ratio(meter.share),
                    })
                })
                .collect();
            let repos: Vec<String> = repositories
                .into_iter()
                .map(|repo| capped(&repo, 128))
                .collect();
            details = json!({
                "status": status,
                "turns": turns,
                "model": capped(model, 128),
                "mode": state.selected_effort.label(),
                "agent": capped(agent, 64),
                "error": terminal_error,
                "repositories": repos,
                "tokens": format_tokens(tokens_used),
                "limits": limits,
            });

            if events_open {
                events = live_run
                    .items
                    .iter()
                    .enumerate()
                    .rev()
                    .take(MAX_EVENTS)
                    .map(|(index, item)| {
                        let summary = match item {
                            Item::User(text) => format!("User: {text}"),
                            Item::Text(text) => format!("Assistant: {text}"),
                            Item::Thinking { .. } => "Thinking".to_owned(),
                            Item::Tool(card) => format!("Tool: {}", card.tool),
                            Item::Plugin(note) => note.text.clone(),
                            Item::TurnEnd { turn, .. } => {
                                format!("Turn {turn} ended")
                            }
                            Item::Stop { stop, .. } => {
                                format!("Stop: {stop:?}")
                            }
                            Item::Pictures(pics) => {
                                format!("{} image(s)", pics.len())
                            }
                            Item::Anchor { plugin, key, .. } => {
                                format!("{plugin}: {key}")
                            }
                            _ => "Event".to_owned(),
                        };
                        json!({
                            "id": format!("ev-{index}"),
                            "text": capped(&summary, 160),
                        })
                    })
                    .collect();
            }
        }
    } else {
        active_selected = DETAILS_SECTION.to_owned();
    }

    let run_str = live_run.id.0.to_string();
    let revision = digest((
        project.as_deref(),
        &run_str,
        placement,
        open,
        &active_selected,
        tabs.len(),
        events_open,
        event_count,
        events.len(),
        has_panel_body,
    ));

    Some(json!({
        "revision": revision,
        "run": run_str,
        "placement": placement,
        "open": open,
        "selected": active_selected,
        "tabs": tabs,
        "details": details,
        "events_open": events_open,
        "event_count": event_count,
        "events": events,
        "has_panel_body": has_panel_body,
    }))
}

fn format_meter_ratio(share: f32) -> String {
    let clamped = if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let filled = if clamped <= 0.0 {
        0
    } else {
        ((clamped * METER_TICKS as f32).round() as usize).clamp(1, METER_TICKS)
    };
    format!("{filled}/{METER_TICKS}")
}

fn live_status_label(status: &ViewRunStatus) -> &'static str {
    match status {
        ViewRunStatus::Planning | ViewRunStatus::Running => "Working",
        ViewRunStatus::Interrupted => "Stopped",
        ViewRunStatus::Finished(heiko_agent::event::StopReason::Error(_)) => {
            "Failed"
        }
        ViewRunStatus::Finished(heiko_agent::event::StopReason::Cancelled) => {
            "Stopped"
        }
        ViewRunStatus::Finished(_) => "Done",
    }
}
