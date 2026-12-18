// Native projection and scoped plugin mounts for transcript tool steps while
// retaining plugin ownership of `points::CARD`, `points::CARD_BADGE`,
// `points::CARD_BODY`, and `points::CARD_STAT`.
use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::theme::{Palette, ToolKind};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon},
    pieces::{self, Hang},
    theme::{
        IconSize,
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::{
    PluginStatus,
    points::{self, AtCard},
    step::{Body, Receipt, Step},
    tree::{Node, Tone as TreeTone},
};
use heiko_ui_state::{
    plugins::Origin,
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
};
use rune::{El, col, row, text};

use crate::{
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{
        ContentFrame,
        MAX_LABEL_BYTES,
        display_capped as capped,
        plugin_helpers::draw_scoped_plugin_node,
        scoped_plugin,
    },
};

pub(crate) const FETCH_PREFIX: &str = "heiko-transcript-tools/";

const MAX_SUMMARY_BYTES: usize = 2048;
const MAX_ROWS: usize = 128;
const MAX_PLUGIN_SLOTS_PER_POINT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(in crate::shell::luau_root) struct FallbackSummary {
    args: Option<String>,
    output: Option<String>,
    output_is_error: bool,
    error: Option<String>,
}

pub(in crate::shell::luau_root) struct ResolvedToolStep {
    pub(in crate::shell::luau_root) at: AtCard,
    pub(in crate::shell::luau_root) card_owner: Option<&'static str>,
    pub(in crate::shell::luau_root) step: Step,
    pub(in crate::shell::luau_root) mark_state: Option<State>,
    pub(in crate::shell::luau_root) mark: String,
    pub(in crate::shell::luau_root) receipt: String,
    pub(in crate::shell::luau_root) fallback: Option<FallbackSummary>,
    pub(in crate::shell::luau_root) always_open: bool,
    pub(in crate::shell::luau_root) has_body: bool,
    pub(in crate::shell::luau_root) expanded: bool,
}

impl ResolvedToolStep {
    pub(in crate::shell::luau_root) fn is_working(&self) -> bool {
        matches!(self.mark_state, Some(State::Working))
    }
}

pub(in crate::shell::luau_root) fn select_tool_items(
    items: &[Item],
    follow_tail: bool,
) -> Vec<(&Item, &ToolCard)> {
    let mut selected = Vec::new();
    let mut seen_calls = BTreeSet::new();
    let iter: Box<dyn Iterator<Item = &Item>> = if follow_tail {
        Box::new(items.iter().rev())
    } else {
        Box::new(items.iter())
    };
    for item in iter {
        if selected.len() >= MAX_ROWS {
            break;
        }
        if let Item::Tool(card) = item
            && seen_calls.insert(card.call_id.as_str())
        {
            selected.push((item, card.as_ref()));
        }
    }
    if follow_tail {
        selected.reverse();
    }
    selected
}

pub(in crate::shell::luau_root) fn resolve_tool_step(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
) -> ResolvedToolStep {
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
        contributions_by(state, points::CARD, &at)
            .into_iter()
            .next()
            .map_or((None, Step::default()), |(owner, st)| (Some(owner), st))
    } else {
        (None, Step::default())
    };

    let mark_state = if step.waits {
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

    let has_card_body =
        !contributions_by(state, points::CARD_BODY, &at).is_empty();
    let fallback = (step.body.is_none() && !has_card_body)
        .then(|| fallback_summary(card))
        .flatten();
    let always_open =
        matches!(step.body, Some(Body::Tree { folds: false, .. }))
            || (step.body.is_none() && has_card_body);
    let has_body = step.body.is_some() || fallback.is_some();
    let expanded = always_open
        || state
            .expanded_cards
            .contains(&(run.id.0.to_string(), card.call_id.clone()));

    ResolvedToolStep {
        at,
        card_owner,
        step,
        mark_state,
        mark,
        receipt,
        fallback,
        always_open,
        has_body,
        expanded,
    }
}

#[derive(PartialEq)]
enum ToolSlot {
    Mark {
        call_id: String,
        tool: String,
        mark_text: String,
        kind: Option<ToolKind>,
    },
    Receipt {
        call_id: String,
        text: String,
        has_body: bool,
        always_open: bool,
        expanded: bool,
    },
    StepBody {
        call_id: String,
        card: ToolCard,
        owner: Option<&'static str>,
        body: Option<Body>,
        fallback: Option<FallbackSummary>,
    },
    PluginNode {
        dom_suffix: String,
        owner: &'static str,
        node: Node,
    },
    CardStat {
        call_id: String,
        index: usize,
        owner: &'static str,
        stat: PluginStatus,
    },
}

impl ToolSlot {
    fn plugin_owner(&self) -> Option<&'static str> {
        match self {
            Self::StepBody { owner, .. } => *owner,
            Self::PluginNode { owner, .. } => Some(*owner),
            Self::Mark { .. }
            | Self::Receipt { .. }
            | Self::CardStat { .. } => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct Mounts {
    slot_ids: crate::shell::luau_root::slot_mounts::SlotIds,
    plugins: BTreeMap<String, scoped_plugin::Mounted>,
}

impl Mounts {
    pub(crate) fn clear(&mut self) {
        self.slot_ids.clear();
        self.plugins.clear();
    }

    pub(crate) fn sync_slots(&mut self, tools: Option<&TranscriptTools>) {
        match tools {
            Some(tools) => {
                self.slot_ids.sync(tools.slots.keys().map(String::as_str))
            }
            None => self.slot_ids.clear(),
        }
    }

    pub(crate) fn slot_mounts(
        &self,
    ) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.slot_ids.iter()
    }

    pub(crate) fn accepts(
        &self,
        state: &RuneShellState,
        plugin: &str,
        key: &str,
    ) -> bool {
        self.plugins
            .values()
            .any(|mounted| mounted.accepts(state, plugin, key))
    }

    fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.slot_ids.slot_for_mount(mount)
    }
}

#[derive(PartialEq)]
pub(crate) struct TranscriptTools {
    run_id: RunId,
    scope: scoped_plugin::Scope,
    slots: BTreeMap<String, ToolSlot>,
}

impl TranscriptTools {
    pub(crate) fn capture(state: &RuneShellState) -> Option<Self> {
        let (route, project, run) = state.with_workspace(|workspace| {
            let Route::Run(_) = workspace.route() else {
                return None;
            };
            let run = workspace.selected_client_run().run()?.clone();
            let project = workspace.active_project_id();
            Some((workspace.route().clone(), project, run))
        })?;
        let scope = scoped_plugin::Scope::new(
            state,
            route,
            project.as_ref().map(|id| id.as_str()),
        );

        let mut slots = BTreeMap::new();
        for (_, card) in
            select_tool_items(&run.items, state.transcript_follow_tail)
        {
            populate_tool_slots(state, &run, card, &mut slots);
        }

        Some(Self {
            run_id: run.id,
            scope,
            slots,
        })
    }

    pub(crate) fn reconcile(
        &self,
        state: &RuneShellState,
        installation: u64,
        mounts: &mut Mounts,
    ) {
        mounts.sync_slots(Some(self));
        mounts.plugins.retain(|slot_name, mounted| {
            self.slots
                .get(slot_name)
                .and_then(ToolSlot::plugin_owner)
                .is_some_and(|owner| mounted.matches(&self.scope, owner))
        });
        for (slot_name, slot) in &self.slots {
            let Some(owner) = slot.plugin_owner() else {
                continue;
            };
            if !mounts.plugins.contains_key(slot_name)
                && let Some(mounted) = scoped_plugin::Mounted::new(
                    state,
                    self.scope.clone(),
                    owner,
                    installation,
                    FETCH_PREFIX,
                )
            {
                mounts.plugins.insert(slot_name.clone(), mounted);
            }
        }
    }

    pub(crate) fn draw_mount(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounts: &Mounts,
        mount: MountId,
    ) -> Option<El> {
        let slot_name = mounts.slot_for_mount(mount)?;
        let slot = self.slots.get(slot_name)?;
        let t = Theme::heiko();
        let is_phone = frame.layout.is_phone();
        let thread_w = (frame.viewport.0 - sp(8.0)).max(240.0);

        match slot {
            ToolSlot::Mark {
                call_id,
                tool,
                mark_text,
                kind,
            } => Some(draw_mark_slot(call_id, tool, mark_text, *kind, &t)),
            ToolSlot::Receipt {
                call_id,
                text: receipt_text,
                has_body,
                always_open,
                expanded,
            } => Some(draw_receipt_slot(
                call_id,
                receipt_text,
                *has_body && !*always_open,
                *expanded,
                &t,
            )),
            ToolSlot::StepBody {
                call_id,
                card,
                owner,
                body,
                fallback,
            } => {
                let hang = if is_phone { Hang::Phone } else { Hang::Feed };
                let body_w = (thread_w - hang.left()).max(160.0);
                let mounted = mounts.plugins.get(slot_name);
                let content = if let Some(body) = body.as_ref() {
                    render_step_body_scoped(
                        state,
                        &self.run_id,
                        card,
                        *owner,
                        mounted,
                        body,
                        body_w,
                        &t,
                    )
                } else {
                    let fb = fallback.as_ref()?;
                    render_fallback_summary(fb, &t)
                };
                Some(
                    col()
                        .key(format!("tool-body-{call_id}"))
                        .w_full()
                        .min_w(0.0)
                        .pl(hang.left())
                        .pt(sp(1.5))
                        .pb(sp(1.5))
                        .child(content),
                )
            }
            ToolSlot::PluginNode {
                dom_suffix,
                owner,
                node,
            } => {
                let mounted = mounts.plugins.get(slot_name)?;
                Some(draw_card_plugin_node(
                    state,
                    &self.run_id,
                    owner,
                    &format!("{}{dom_suffix}", mounted.key()),
                    node,
                    thread_w,
                    mounted,
                ))
            }
            ToolSlot::CardStat {
                call_id,
                index,
                owner,
                stat,
            } => {
                let label = if stat.name.is_empty() {
                    stat.state.clone()
                } else {
                    format!("{}: {}", stat.name, stat.state)
                };
                Some(
                    row()
                        .key(format!("tool-stat-{call_id}-{index}"))
                        .role("status")
                        .label(format!("{owner} {label}"))
                        .center_y()
                        .gap(sp(1.0))
                        .shrink()
                        .min_w(0.0)
                        .child(
                            text(label)
                                .font(text_style(Type::CAPTION))
                                .color(stat_tone_color(stat.tone, &t))
                                .shrink()
                                .min_w(0.0)
                                .truncate(),
                        ),
                )
            }
        }
    }
}

fn populate_tool_slots(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    slots: &mut BTreeMap<String, ToolSlot>,
) {
    let ResolvedToolStep {
        at,
        card_owner,
        step,
        mark,
        receipt,
        fallback,
        always_open,
        has_body,
        expanded,
        ..
    } = resolve_tool_step(state, run, card);

    let call_id = &card.call_id;
    slots.insert(
        format!("native/tool-mark/{call_id}"),
        ToolSlot::Mark {
            call_id: call_id.clone(),
            tool: card.tool.clone(),
            mark_text: mark,
            kind: step.kind,
        },
    );

    if !receipt.is_empty() || (has_body && !always_open) {
        slots.insert(
            format!("native/tool-receipt/{call_id}"),
            ToolSlot::Receipt {
                call_id: call_id.clone(),
                text: receipt,
                has_body,
                always_open,
                expanded,
            },
        );
    }

    if expanded && has_body {
        slots.insert(
            format!("native/tool-body/{call_id}"),
            ToolSlot::StepBody {
                call_id: call_id.clone(),
                card: card.clone(),
                owner: card_owner,
                body: step.body,
                fallback,
            },
        );
    }

    if let (Some(owner), Some(node)) = (card_owner, step.action) {
        slots.insert(
            format!("native/tool-action/{call_id}"),
            ToolSlot::PluginNode {
                dom_suffix: format!("{owner}-card-{call_id}-action"),
                owner,
                node,
            },
        );
    }

    for (point, slot_kind, dom_kind) in [
        (points::CARD_BADGE, "tool-badge", "badge"),
        (points::CARD_BODY, "tool-card-body", "body"),
    ] {
        for (index, (owner, node)) in contributions_by(state, point, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
        {
            slots.insert(
                format!("native/{slot_kind}/{call_id}/{index}"),
                ToolSlot::PluginNode {
                    dom_suffix: format!(
                        "{owner}-card-{call_id}-{dom_kind}-{index}"
                    ),
                    owner,
                    node,
                },
            );
        }
    }

    for (index, (owner, stat)) in
        contributions_by(state, points::CARD_STAT, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
    {
        slots.insert(
            format!("native/tool-stat/{call_id}/{index}"),
            ToolSlot::CardStat {
                call_id: call_id.clone(),
                index,
                owner,
                stat,
            },
        );
    }
}

fn fallback_summary(card: &ToolCard) -> Option<FallbackSummary> {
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
    (args.is_some() || output.is_some() || error.is_some()).then_some(
        FallbackSummary {
            args,
            output,
            output_is_error,
            error,
        },
    )
}

pub(crate) fn draw_mark_slot(
    call_id: &str,
    tool: &str,
    mark_text: &str,
    kind: Option<ToolKind>,
    t: &Theme,
) -> El {
    let lead_glyph = match parse_mark_state(mark_text) {
        Some(st) => pieces::status_icon(st, t),
        None => pieces::feed_icon(pieces::tool_icon(tool, kind), t),
    };
    row()
        .key(format!("mark-{call_id}"))
        .role("mark")
        .label(mark_text.to_owned())
        .center_y()
        .shrink_by(0.0)
        .child(lead_glyph)
}

pub(crate) fn draw_receipt_slot(
    call_id: &str,
    receipt_text: &str,
    show_chevron: bool,
    expanded: bool,
    t: &Theme,
) -> El {
    let mut r = row()
        .key(format!("receipt-{call_id}"))
        .role("receipt")
        .label(receipt_text.to_owned())
        .center_y()
        .gap(sp(1.5))
        .shrink()
        .min_w(0.0);
    if !receipt_text.is_empty() {
        r = r.child(
            text(receipt_text)
                .font(text_style(Type::CAPTION))
                .color(t.dim)
                .shrink()
                .min_w(0.0)
                .truncate(),
        );
    }
    if show_chevron {
        r = r.child(icon(
            if expanded { Icon::Up } else { Icon::Chevron },
            IconSize::SMALL,
            t.dim,
        ));
    }
    r
}

fn parse_mark_state(mark: &str) -> Option<State> {
    match mark {
        "working" => Some(State::Working),
        "failing" => Some(State::Failing),
        "asks" => Some(State::Asks),
        _ => None,
    }
}

fn stat_tone_color(
    tone: heiko_ui_kit_rune::theme::Tone,
    t: &Theme,
) -> rune::Color {
    use heiko_ui_kit_rune::theme::Tone;
    match tone {
        Tone::Danger => t.red,
        Tone::Warn => t.change,
        Tone::Good => t.green,
        Tone::Info => t.blue,
        Tone::Quiet => t.text_soft,
    }
}

fn tone_color(tone: TreeTone, t: &Theme) -> rune::Color {
    match tone {
        TreeTone::Bad => t.red,
        TreeTone::Warn => t.change,
        TreeTone::Good => t.green,
        TreeTone::Info => t.blue,
        TreeTone::Neutral => t.text_soft,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_card_plugin_node(
    state: &RuneShellState,
    run_id: &RunId,
    owner: &'static str,
    id: &str,
    node: &Node,
    width: f32,
    mounted: &scoped_plugin::Mounted,
) -> El {
    draw_scoped_plugin_node(
        state,
        Origin {
            run: Some(run_id.clone()),
            params: BTreeMap::new(),
        },
        owner,
        id,
        node,
        width,
        mounted,
    )
}

fn caption_text(content: impl Into<String>, color: rune::Color) -> El {
    text(content.into())
        .font(text_style(Type::CAPTION))
        .color(color)
}

fn code_text(content: impl Into<String>, color: rune::Color) -> El {
    text(content.into())
        .font(text_style(Type::CODE))
        .color(color)
        .wrap_anywhere()
        .selectable(true)
        .shrink()
}

fn labeled_section(heading: &str, color: rune::Color, child: El) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(1.0))
        .child(
            text(heading)
                .font(text_style_weighted(Type::CAPTION, Weight::SEMIBOLD))
                .color(color),
        )
        .child(child)
}

fn well_box(child: El, border: rune::Color, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .fill(t.well)
        .border(size::LINE, border)
        .radius(radius::CONTROL)
        .child(child)
}

#[allow(clippy::too_many_arguments)]
fn render_step_body_scoped(
    state: &RuneShellState,
    run_id: &RunId,
    card: &ToolCard,
    owner: Option<&'static str>,
    mounted: Option<&scoped_plugin::Mounted>,
    body: &Body,
    body_w: f32,
    t: &Theme,
) -> El {
    let palette = &Palette::HEIKO;
    match body {
        Body::Code {
            lang,
            text: code,
            first_line,
        } => heiko_ui_tree_rune::prose::draw_code_block(
            lang.as_deref(),
            code,
            *first_line,
            palette,
        ),
        Body::Diff { text: diff, path } => {
            heiko_ui_tree_rune::prose::draw_diff(diff, path.as_deref(), palette)
        }
        Body::Output {
            lines,
            bad,
            quiet,
            foot,
            ..
        } => {
            let failed = matches!(card.state, ToolState::Failed(_));
            let mut list = col().w_full().min_w(0.0).gap(sp(0.5)).children(
                lines.iter().enumerate().map(|(idx, line)| {
                    let color =
                        if bad.as_ref().map_or(failed, |b| b.contains(&idx)) {
                            t.red
                        } else if quiet.contains(&idx) {
                            t.dim
                        } else {
                            t.text_soft
                        };
                    code_text(line, color)
                }),
            );
            if !foot.is_empty() {
                list = list.child(caption_text(foot.join(" · "), t.dim));
            }
            well_box(list, t.border, t)
        }
        Body::Record { pairs } => {
            well_box(
                col().w_full().min_w(0.0).gap(sp(1.0)).children(
                    pairs.iter().map(|kv| {
                        row()
                            .w_full()
                            .min_w(0.0)
                            .items_start()
                            .gap(sp(2.0))
                            .child(
                                text(&kv.key)
                                    .font(text_style_weighted(
                                        Type::CAPTION,
                                        Weight::SEMIBOLD,
                                    ))
                                    .color(t.dim)
                                    .shrink_by(0.0),
                            )
                            .child(code_text(&kv.value, t.text_soft))
                    }),
                ),
                t.border,
                t,
            )
        }
        Body::Matches { lines } => {
            well_box(
                col().w_full().min_w(0.0).gap(sp(0.75)).children(
                    lines.iter().map(|m| {
                        row()
                            .w_full()
                            .min_w(0.0)
                            .items_start()
                            .gap(sp(2.0))
                            .child(
                                caption_text(
                                    format!("{}:{}", m.path, m.number),
                                    t.dim,
                                )
                                .shrink_by(0.0),
                            )
                            .child(heiko_ui_tree_rune::prose::draw_marked(
                                &m.text, &m.spans, palette,
                            ))
                    }),
                ),
                t.border,
                t,
            )
        }
        Body::Names { names, .. } => row()
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(2.0))
            .children(names.iter().map(|n| {
                text(&n.text)
                    .font(text_style(Type::CODE))
                    .color(
                        n.tone.map_or(t.text_soft, |tone| tone_color(tone, t)),
                    )
                    .selectable(true)
            })),
        Body::Calls {
            calls, after, foot, ..
        } => {
            let mut stack = col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.5))
                .children(calls.iter().map(|inner| {
                    let inner_card = ToolCard::inner(inner);
                    let label = if inner_card.summary.is_empty() {
                        inner_card.tool
                    } else {
                        format!("{} {}", inner_card.tool, inner_card.summary)
                    };
                    text(capped(&label, MAX_LABEL_BYTES))
                        .font(text_style(Type::CODE))
                        .color(t.text_soft)
                        .wrap_anywhere()
                        .shrink()
                }))
                .children(after.iter().map(|extra| {
                    render_step_body_scoped(
                        state, run_id, card, owner, mounted, extra, body_w, t,
                    )
                }));
            if !foot.is_empty() {
                stack = stack.child(caption_text(foot.join(" · "), t.dim));
            }
            stack
        }
        Body::Tree { node, .. } => match (owner, mounted) {
            (Some(plugin), Some(mounted)) => draw_card_plugin_node(
                state,
                run_id,
                plugin,
                &format!(
                    "{}{plugin}-card-{}-body",
                    mounted.key(),
                    card.call_id
                ),
                node,
                body_w,
                mounted,
            ),
            _ => caption_text("This card body is unavailable.", t.muted),
        },
    }
}

fn render_fallback_summary(fb: &FallbackSummary, t: &Theme) -> El {
    let mut sections = col().w_full().min_w(0.0).gap(sp(2.0));
    if let Some(args) = &fb.args {
        sections = sections.child(labeled_section(
            "Arguments",
            t.dim,
            heiko_ui_tree_rune::prose::draw_code_block(
                Some("json"),
                args,
                None,
                &Palette::HEIKO,
            ),
        ));
    }
    if let Some(out) = &fb.output {
        let is_err = fb.output_is_error;
        let (heading, accent, fg, border) = if is_err {
            ("Error", t.red, t.red, t.red)
        } else {
            ("Output", t.dim, t.text_soft, t.border)
        };
        let mut box_el = well_box(code_text(out, fg), border, t);
        if is_err {
            box_el = box_el.border_sides([0.0, 0.0, 0.0, 2.0], t.red);
        }
        sections = sections.child(labeled_section(heading, accent, box_el));
    }
    if let Some(err) = &fb.error {
        sections = sections.child(
            labeled_section("Error", t.red, code_text(err, t.red))
                .pl(sp(2.5))
                .py(sp(1.0))
                .gap(sp(0.5))
                .border_sides([0.0, 0.0, 0.0, 2.0], t.red),
        );
    }
    sections
}
