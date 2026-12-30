//! Project the selected transcript window together with its native controls.

use std::collections::BTreeSet;

use heiko_ui_client::bridge::state::run::{
    InspectorDetailsView,
    InspectorEventRow,
    InspectorLimitView,
    InspectorState,
    TranscriptPageItem,
    TranscriptPageRow,
    TranscriptPageState,
};
use heiko_ui_plugin::RunInfo;
use heiko_ui_state::{
    route::Route,
    run_display::RunDisplay,
    view::{Item, RunStatus as ViewRunStatus, RunView, ToolState},
};
use serde_json::{Map, Value};

use super::{
    super::insert_view,
    DETAILS_SECTION,
    RICH_TRANSCRIPT_LIMIT,
    TranscriptPosition,
    display_owner,
    inspector_tabs,
    logical_item_id,
};
use crate::{
    RuneShellState,
    format::{format_retry_label, format_stop_notice, format_tokens},
    shell::luau_root::{
        MAX_LABEL_BYTES,
        canonical_digest as digest,
        display_capped as capped,
        native_slots::{
            inspector::Inspector,
            transcript_text::TranscriptText,
            transcript_tools::{TranscriptTools, project_tool},
        },
        scoped_plugin::Scope,
    },
};

#[derive(PartialEq)]
pub(crate) struct Native {
    pub text: TranscriptText,
    pub tools: TranscriptTools,
}

const MAX_TEXT_BYTES: usize = 4096;
const MAX_EVENTS: usize = 64;
const METER_TICKS: usize = 24;

pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    allows_inspector: bool,
    inspector_drawer_open: bool,
    position: TranscriptPosition,
) -> (Option<Native>, Option<Inspector>) {
    let Some((run, checkout)) = state.with_workspace(|workspace| {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let run = workspace.selected_client_run()?.clone();
        let checkout = run
            .checkout
            .as_ref()
            .map(|id| capped(workspace.synced.catalog.checkout_name(id), 128));
        Some((run, checkout))
    }) else {
        return (None, None);
    };
    let mut native = (run.items.len() <= RICH_TRANSCRIPT_LIMIT).then(|| {
        let scope = Scope::new(state, Route::Run(run.id.clone()), run.owner);
        Native {
            text: TranscriptText::new(scope.clone()),
            tools: TranscriptTools::new(scope, run.id.clone()),
        }
    });
    let page = capture_transcript_page(state, &run, position, &mut native);
    insert_view(map, "transcript_page", page);
    let (inspector, panel) = capture_inspector(
        state,
        &run,
        checkout,
        allows_inspector,
        inspector_drawer_open,
    );
    insert_view(map, "inspector", inspector);
    (native, panel)
}

fn retry_parts(
    attempt: u32,
    delay: std::time::Duration,
    error: &str,
) -> (String, Option<String>) {
    (
        capped(&format_retry_label(attempt, delay), MAX_LABEL_BYTES),
        (!error.trim().is_empty()).then(|| capped(error, MAX_TEXT_BYTES)),
    )
}

fn stop_notice_parts(
    stop: &heiko_agent::event::StopReason,
    ended: bool,
) -> Option<(String, Option<String>, bool)> {
    let (label, detail, is_error) = format_stop_notice(stop)?;
    let detail = detail
        .filter(|_| is_error || !ended)
        .map(|d| capped(&d, MAX_TEXT_BYTES));
    Some((capped(&label, MAX_LABEL_BYTES), detail, is_error))
}

fn capture_transcript_page(
    state: &RuneShellState,
    run: &RunView,
    position: TranscriptPosition,
    native: &mut Option<Native>,
) -> TranscriptPageState {
    let range = position.window(run.items.len());
    let info = run.info();
    let mut calls = BTreeSet::new();
    let count = run.items.len();
    let ended = run.ending.is_some();
    let follow_tail = position == TranscriptPosition::Tail;
    let selected_item = state
        .transcript_selected
        .as_ref()
        .filter(|(rid, _)| rid == &run.id)
        .map(|(_, item)| item.as_str());
    let start = range.start;
    let mut rows = Vec::with_capacity(range.len());
    // Each event adds a stack and up to three captions. Share the detail
    // budget across batches, preserving a sample and total for every card.
    let batches = run.items[range.clone()]
        .iter()
        .filter(|item| matches!(item, Item::Events(_)))
        .count();
    let events_per_batch = (MAX_EVENTS / batches.max(1)).max(1);
    let mut preview_bytes = 0;
    let mut preview_fields = 0;
    for idx in range {
        let item = &run.items[idx];
        let id = logical_item_id(&run.id, idx, item);
        let row_selected = selected_item == Some(id.as_str());
        let mut item = match item {
            Item::Tool(card) if calls.insert(card.call_id.as_str()) => {
                TranscriptPageItem::Tool(Box::new(project_tool(
                    state,
                    &info,
                    card,
                    native.as_mut().map(|n| &mut n.tools),
                )))
            }
            _ => project_item(
                item,
                ended,
                state,
                &info,
                (idx, &id),
                events_per_batch,
                native.as_mut().map(|n| &mut n.text),
            ),
        };
        for text in previews(&mut item) {
            preview_fields += 1;
            preview_bytes += text.len();
        }
        rows.push(TranscriptPageRow {
            id,
            selected: row_selected,
            item,
        });
    }

    let context_slot =
        native.as_mut().and_then(|n| n.text.context(state, info));
    // Reserve space for layout, composer and inspector controls. A tool may
    // supply several mounts, so the row count alone cannot bound this cost.
    if native.as_ref().is_some_and(|n| {
        n.text.len() + n.tools.len()
            > heiko_ui_client::plan::Limits::default().nodes / 2
    }) {
        *native = None;
    }
    // Leave room for controls and screen-reader labels. Native markdown
    // still renders the original body, even on a page of long messages.
    let preview_limit = heiko_ui_client::plan::Limits::default().bytes / 3;
    if preview_bytes > preview_limit {
        let per_field = preview_limit / preview_fields;
        for text in rows.iter_mut().flat_map(|row| previews(&mut row.item)) {
            if text.len() > per_field {
                text.truncate(
                    text.floor_char_boundary(per_field - '…'.len_utf8()),
                );
                text.push('…');
            }
        }
    }
    let revision = digest((
        run.owner,
        run.id.0.as_ref(),
        count,
        start,
        &rows,
        follow_tail,
        selected_item,
        ended,
    ));

    TranscriptPageState {
        run: run.id.0.to_string(),
        revision,
        count,
        start,
        follow_tail,
        inline: native.is_some(),
        context_slot: context_slot.filter(|_| native.is_some()),
        rows,
    }
}

fn previews(
    item: &mut TranscriptPageItem,
) -> impl Iterator<Item = &mut String> {
    let fields = match item {
        TranscriptPageItem::User { text, .. }
        | TranscriptPageItem::Assistant { text, .. } => {
            [Some(text), None, None]
        }
        TranscriptPageItem::Notice { detail, .. } => {
            [detail.as_mut(), None, None]
        }
        TranscriptPageItem::Tool(tool) => {
            tool.fallback.as_mut().map_or([None, None, None], |body| {
                [
                    body.args.as_mut(),
                    body.output.as_mut(),
                    body.error.as_mut(),
                ]
            })
        }
        _ => [None, None, None],
    };
    fields.into_iter().flatten()
}

fn project_item(
    item: &Item,
    ended: bool,
    state: &RuneShellState,
    run: &RunInfo,
    (idx, id): (usize, &str),
    events_per_batch: usize,
    native: Option<&mut TranscriptText>,
) -> TranscriptPageItem {
    match item {
        Item::Events(card) => {
            let events = card
                .events
                .iter()
                .take(events_per_batch)
                .map(|event| {
                    use heiko_ai::message::EventKind;
                    let label = match event.kind {
                        EventKind::Schedule => "Scheduled check",
                        EventKind::Command => "Command",
                        EventKind::Poll => "Update",
                        EventKind::Mcp => "Connected tool",
                        EventKind::Scheduled => "Reminder",
                        EventKind::Answer => return "Your reply".to_owned(),
                        EventKind::Change => {
                            return "Change finished".to_owned();
                        }
                        EventKind::Message => {
                            return "Message from a teammate".to_owned();
                        }
                    };
                    capped(
                        &format!("{label} · {}", event.trigger),
                        MAX_LABEL_BYTES,
                    )
                })
                .collect::<Vec<_>>();
            TranscriptPageItem::Events {
                span: capped(&card.span, MAX_LABEL_BYTES),
                omitted: card.count() - events.len(),
                events,
            }
        }

        Item::User(body) => TranscriptPageItem::User {
            slot: native.and_then(|n| n.user(state, run, id, idx, body)),
            text: capped(body, MAX_TEXT_BYTES),
        },
        Item::Text(body) | Item::Heiko(body) => TranscriptPageItem::Assistant {
            slot: native.map(|n| n.assistant(id, idx, body)),
            text: capped(body, MAX_TEXT_BYTES),
        },
        Item::Plugin(note) => TranscriptPageItem::Assistant {
            slot: native.map(|n| n.assistant(id, idx, &note.text)),
            text: capped(&note.text, MAX_TEXT_BYTES),
        },
        Item::Tool(card) => {
            let (receipt, status) = match &card.state {
                ToolState::Running => (String::new(), "running"),
                ToolState::Done { summary } => {
                    (summary.clone().unwrap_or_default(), "done")
                }
                ToolState::Failed(error) => (error.clone(), "failed"),
                ToolState::Blocked { reason, .. } => {
                    (reason.clone(), "refused")
                }
                ToolState::Flagged { plugin } => {
                    (format!("flagged by {plugin}"), "waits_on_you")
                }
            };
            TranscriptPageItem::DuplicateTool {
                verb: capped(&card.tool, MAX_LABEL_BYTES),
                subject: capped(&card.summary, MAX_LABEL_BYTES),
                receipt: capped(&receipt, MAX_LABEL_BYTES),
                status,
            }
        }
        Item::Retry {
            attempt,
            delay,
            error,
        } => {
            let (label, detail) = retry_parts(*attempt, *delay, error);
            TranscriptPageItem::Notice {
                label,
                detail,
                error: false,
                retry: true,
            }
        }
        Item::Stop { stop, .. } => {
            if let Some((label, detail, error)) = stop_notice_parts(stop, ended)
            {
                TranscriptPageItem::Notice {
                    label,
                    detail,
                    error,
                    retry: false,
                }
            } else {
                TranscriptPageItem::Other {
                    label: "Stopped".to_owned(),
                }
            }
        }
        Item::TurnEnd { turn } => TranscriptPageItem::TurnEnd { turn: *turn },
        Item::Pictures(pictures) => TranscriptPageItem::Pictures {
            count: pictures.len(),
        },
        Item::Anchor { plugin, key, by } => TranscriptPageItem::Anchor {
            source_label: display_owner(
                by.as_deref().unwrap_or(plugin),
                "Plugin",
                MAX_LABEL_BYTES,
            ),
            slot: native.and_then(|n| n.anchor(state, run, id, idx, key)),
            key: capped(key, MAX_LABEL_BYTES),
        },
        Item::Thinking { secs, .. } => TranscriptPageItem::Other {
            label: secs.map_or_else(
                || "Thinking".to_owned(),
                |s| format!("Thought for {s}s"),
            ),
        },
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
            TranscriptPageItem::Other {
                label: capped(&label, MAX_LABEL_BYTES),
            }
        }
    }
}

fn capture_inspector(
    state: &RuneShellState,
    live_run: &RunView,
    checkout: Option<String>,
    allows_inspector: bool,
    inspector_drawer_open: bool,
) -> (InspectorState, Option<Inspector>) {
    let placement = if allows_inspector { "pane" } else { "drawer" };
    let open = if allows_inspector {
        state.inspector_open
    } else {
        inspector_drawer_open
    };
    let event_count = live_run.items.len();
    let events_open = state.inspector_events_open;

    let selected_section = state
        .inspector_selected
        .as_ref()
        .filter(|(rid, _)| rid == &live_run.id)
        .map(|(_, sec)| sec.as_str());

    let mut tabs = Vec::new();
    let mut details = None;
    let mut events = Vec::new();
    let mut panel = None;
    let mut active_selected = DETAILS_SECTION.to_owned();

    if open {
        for (tab, body) in inspector_tabs(state, live_run) {
            if selected_section == Some(tab.id.as_str()) {
                active_selected = tab.id.clone();
                panel = Some(Inspector::new(
                    state,
                    live_run,
                    allows_inspector,
                    &tab,
                    body,
                ));
            }
            tabs.push(tab);
        }

        if panel.is_none() {
            let status = RunDisplay::of(live_run).word();
            let turns = live_run
                .items
                .iter()
                .filter(|i| {
                    matches!(
                        i,
                        Item::Text(_) | Item::Heiko(_) | Item::Plugin(_)
                    )
                })
                .count();
            let model = live_run.model.as_str();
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
            let tokens_used = live_run.context.used.max(live_run.usage.tokens);
            let limits = live_run
                .meters()
                .into_iter()
                .map(|m| InspectorLimitView {
                    label: m.label.to_owned(),
                    value: capped(&m.value, 64),
                    meter: format_meter_ratio(m.share),
                })
                .collect();
            details = Some(InspectorDetailsView {
                status,
                turns,
                model: capped(model, 128),
                mode: live_run
                    .plan
                    .iter()
                    .find(|field| field.name == "reasoning")
                    .map(|field| capped(&field.value, 64)),
                agent: capped(agent, 64),
                error: terminal_error,
                checkout,
                tokens: format_tokens(tokens_used),
                limits,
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
                            Item::Events(card) => {
                                heiko_ui_data::format::counted(
                                    card.count(),
                                    "event",
                                )
                            }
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
                                heiko_ui_data::format::counted(
                                    pics.len(),
                                    "image",
                                )
                            }
                            Item::Anchor { plugin, key, .. } => {
                                format!("{plugin}: {key}")
                            }
                            _ => "Event".to_owned(),
                        };
                        InspectorEventRow {
                            id: format!("ev-{index}"),
                            text: capped(&summary, 160),
                        }
                    })
                    .collect();
            }
        }
    }

    let run_str = live_run.id.0.as_ref();
    (
        InspectorState {
            revision: digest((
                live_run.owner,
                run_str,
                placement,
                open,
                &active_selected,
                tabs.len(),
                events_open,
                event_count,
                events.len(),
            )),
            run: run_str.to_owned(),
            placement,
            open,
            selected: active_selected,
            tabs,
            details,
            events_open,
            event_count,
            events,
        },
        panel,
    )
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
