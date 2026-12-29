// Native projection and scoped plugin mounts for transcript tool steps while
// retaining plugin ownership of `points::CARD`, `points::CARD_BADGE`,
// `points::CARD_BODY`, and `points::CARD_STAT`.
use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    binding::MountId,
    bridge::state::run::{FallbackSummary, TranscriptToolRow},
};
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
    RunInfo,
    points::{self, AtCard},
    step::{Body, Receipt, Step},
    tree::{Node, Tone as TreeTone},
};
use heiko_ui_state::{
    plugins::Origin,
    view::{ToolCard, ToolState},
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
const MAX_PLUGIN_SLOTS_PER_POINT: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::shell::luau_root) enum BodyDisplay {
    /// No inline step body (no plugin `Step::body` and no fallback summary).
    None,
    /// Inline step body rendered always open (`Body::Tree { folds: false }`).
    AlwaysOpen,
    /// Inline step body that toggles open/closed via user expansion state.
    Collapsible { expanded: bool },
}

impl BodyDisplay {
    pub(in crate::shell::luau_root) fn has_body(self) -> bool {
        !matches!(self, Self::None)
    }

    pub(in crate::shell::luau_root) fn always_open(self) -> bool {
        matches!(self, Self::AlwaysOpen)
    }

    pub(in crate::shell::luau_root) fn is_expanded(self) -> bool {
        matches!(
            self,
            Self::AlwaysOpen | Self::Collapsible { expanded: true }
        )
    }

    pub(in crate::shell::luau_root) fn is_collapsible(self) -> bool {
        matches!(self, Self::Collapsible { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell::luau_root) enum StepBody {
    /// Plugin-contributed `Step::body` owned by `owner`.
    Plugin { owner: &'static str, body: Body },
    /// Default fallback summary when no plugin body or `CARD_BODY` slot exists.
    Fallback(FallbackSummary),
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell::luau_root) enum ResolvedBody {
    /// No inline step body.
    None,
    /// Inline plugin body rendered always open (`Body::Tree { folds: false }`).
    AlwaysOpen { owner: &'static str, body: Body },
    /// Inline body (plugin `Step::body` or `FallbackSummary`) that toggles.
    Collapsible { content: StepBody, expanded: bool },
}

impl ResolvedBody {
    pub(in crate::shell::luau_root) fn display(&self) -> BodyDisplay {
        match self {
            Self::None => BodyDisplay::None,
            Self::AlwaysOpen { .. } => BodyDisplay::AlwaysOpen,
            Self::Collapsible { expanded, .. } => BodyDisplay::Collapsible {
                expanded: *expanded,
            },
        }
    }

    pub(in crate::shell::luau_root) fn into_expanded_content(
        self,
    ) -> Option<StepBody> {
        match self {
            Self::None
            | Self::Collapsible {
                expanded: false, ..
            } => None,
            Self::AlwaysOpen { owner, body } => {
                Some(StepBody::Plugin { owner, body })
            }
            Self::Collapsible {
                content,
                expanded: true,
            } => Some(content),
        }
    }

    #[cfg(test)]
    fn into_fallback(self) -> Option<FallbackSummary> {
        match self {
            Self::Collapsible {
                content: StepBody::Fallback(summary),
                ..
            } => Some(summary),
            Self::None
            | Self::AlwaysOpen { .. }
            | Self::Collapsible {
                content: StepBody::Plugin { .. },
                ..
            } => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell::luau_root) struct PluginAction {
    pub(in crate::shell::luau_root) owner: &'static str,
    pub(in crate::shell::luau_root) node: Node,
}

/// Resolve each contribution once. The row only names mounts actually installed
/// for this call. Virtual rows keep their text and tool-specific client views.
pub(crate) fn project_tool(
    state: &RuneShellState,
    run: &RunInfo,
    card: &ToolCard,
    native: Option<&mut TranscriptTools>,
) -> TranscriptToolRow {
    let at = AtCard {
        run: run.clone(),
        call_id: card.call_id.clone(),
        tool: card.tool.clone(),
        keys: card.anchors.iter().map(|(_, k)| k.clone()).collect(),
        data: card.data.clone(),
        summary: card.summary.clone(),
        cut: card.cut.as_deref().cloned(),
    };
    let plugin_card = if card.dropped.is_none() {
        contributions_by(state, points::CARD, &at)
            .into_iter()
            .next()
    } else {
        None
    };
    let (step, action, step_body) = match plugin_card {
        Some((owner, mut step)) => {
            let action =
                step.action.take().map(|node| PluginAction { owner, node });
            let step_body = step.body.take().map(|body| (owner, body));
            (step, action, step_body)
        }
        None => (Step::default(), None, None),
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

    let bodies = contributions_by(state, points::CARD_BODY, &at);
    let expanded = state
        .expanded_cards
        .contains(&(run.id.0.to_string(), card.call_id.clone()));
    let body = match step_body {
        Some((owner, body @ Body::Tree { folds: false, .. })) => {
            ResolvedBody::AlwaysOpen { owner, body }
        }
        Some((owner, body)) => ResolvedBody::Collapsible {
            content: StepBody::Plugin { owner, body },
            expanded,
        },
        None => {
            let has_card_body = !bodies.is_empty();
            if has_card_body {
                ResolvedBody::None
            } else {
                match fallback_summary(card) {
                    Some(summary) => ResolvedBody::Collapsible {
                        content: StepBody::Fallback(summary),
                        expanded,
                    },
                    None => ResolvedBody::None,
                }
            }
        }
    };

    let body_display = body.display();
    let content = body.into_expanded_content();
    let call_id = &card.call_id;
    let mut row = TranscriptToolRow {
        call_id: call_id.clone(),
        tool: capped(&card.tool, MAX_LABEL_BYTES),
        subject: capped(
            step.subject.as_deref().unwrap_or(&card.summary),
            MAX_LABEL_BYTES,
        ),
        receipt,
        mark,
        expanded: body_display.is_expanded(),
        has_body: body_display.has_body(),
        always_open: body_display.always_open(),
        mark_slot: None,
        receipt_slot: None,
        body_slot: None,
        action_slot: None,
        badge_slots: vec![],
        card_body_slots: vec![],
        stat_slots: vec![],
        fallback: match &content {
            Some(StepBody::Fallback(summary)) => Some(summary.clone()),
            _ => None,
        },
    };
    let Some(native) = native else {
        return row;
    };
    let mut mount = |suffix: String, slot| {
        let name = format!("native/tool-{suffix}");
        native.slots.insert(name.clone(), slot);
        name
    };
    row.mark_slot = Some(mount(
        format!("mark/{call_id}"),
        ToolSlot::Mark {
            call_id: call_id.clone(),
            tool: card.tool.clone(),
            mark_text: row.mark.clone(),
            kind: step.kind,
        },
    ));
    if !row.receipt.is_empty() || body_display.is_collapsible() {
        row.receipt_slot = Some(mount(
            format!("receipt/{call_id}"),
            ToolSlot::Receipt {
                call_id: call_id.clone(),
                text: row.receipt.clone(),
                body_display,
            },
        ));
    }
    if let Some(content) = content {
        row.body_slot = Some(mount(
            format!("body/{call_id}"),
            ToolSlot::StepBody {
                call_id: call_id.clone(),
                card: card.clone(),
                content,
            },
        ));
    }
    if let Some(PluginAction { owner, node }) = action {
        row.action_slot = Some(mount(
            format!("action/{call_id}"),
            ToolSlot::PluginNode {
                dom_suffix: format!("{owner}-card-{call_id}-action"),
                owner,
                node,
            },
        ));
    }
    for (entries, kind, suffix, dest) in [
        (
            contributions_by(state, points::CARD_BADGE, &at),
            "badge",
            "badge",
            &mut row.badge_slots,
        ),
        (bodies, "card-body", "body", &mut row.card_body_slots),
    ] {
        for (index, (owner, node)) in entries
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
        {
            dest.push(mount(
                format!("{kind}/{call_id}/{index}"),
                ToolSlot::PluginNode {
                    dom_suffix: format!(
                        "{owner}-card-{call_id}-{suffix}-{index}"
                    ),
                    owner,
                    node,
                },
            ));
        }
    }
    for (index, (owner, stat)) in
        contributions_by(state, points::CARD_STAT, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
    {
        row.stat_slots.push(mount(
            format!("stat/{call_id}/{index}"),
            ToolSlot::CardStat {
                call_id: call_id.clone(),
                index,
                owner,
                stat,
            },
        ));
    }
    row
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
        body_display: BodyDisplay,
    },
    StepBody {
        call_id: String,
        card: ToolCard,
        content: StepBody,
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
            Self::StepBody {
                content: StepBody::Plugin { owner, .. },
                ..
            }
            | Self::PluginNode { owner, .. } => Some(*owner),
            Self::StepBody {
                content: StepBody::Fallback(_),
                ..
            }
            | Self::Mark { .. }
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
    pub(crate) fn new(scope: scoped_plugin::Scope, run_id: RunId) -> Self {
        Self {
            run_id,
            scope,
            slots: BTreeMap::new(),
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.slots.len()
    }

    pub(crate) fn reconcile(
        &self,
        state: &RuneShellState,
        installation: u64,
        mounts: &mut Mounts,
        rendered: &BTreeSet<MountId>,
    ) {
        // A specialized card can replace a generic tool even in the same run.
        // Only mounts used by the installed frame may keep outstanding fetches.
        let mut previous = std::mem::take(&mut mounts.plugins);
        for (name, slot) in &self.slots {
            let Some(owner) = slot.plugin_owner() else {
                continue;
            };
            if !mounts
                .slot_ids
                .get(name)
                .is_some_and(|id| rendered.contains(id))
            {
                continue;
            }
            let mounted = previous
                .remove(name)
                .filter(|m| m.matches(&self.scope, owner))
                .or_else(|| {
                    scoped_plugin::Mounted::new(
                        state,
                        self.scope.clone(),
                        owner,
                        installation,
                        FETCH_PREFIX,
                    )
                });
            if let Some(mounted) = mounted {
                mounts.plugins.insert(name.clone(), mounted);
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
                body_display,
            } => Some(draw_receipt_slot(
                call_id,
                receipt_text,
                body_display.is_collapsible(),
                body_display.is_expanded(),
                &t,
            )),
            ToolSlot::StepBody {
                call_id,
                card,
                content,
            } => {
                let hang = if is_phone { Hang::Phone } else { Hang::Feed };
                let body_w = (thread_w - hang.left()).max(160.0);
                let body_el = match content {
                    StepBody::Plugin { owner, body } => {
                        render_step_body_scoped(
                            state,
                            &self.run_id,
                            card,
                            owner,
                            mounts.plugins.get(slot_name),
                            body,
                            body_w,
                            &t,
                        )
                    }
                    StepBody::Fallback(fb) => render_fallback_summary(fb, &t),
                };
                Some(
                    col()
                        .key(format!("tool-body-{call_id}"))
                        .w_full()
                        .min_w(0.0)
                        .pl(hang.left())
                        .pt(sp(1.5))
                        .pb(sp(1.5))
                        .child(body_el),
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
    owner: &'static str,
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
        Body::Tree { node, .. } => match mounted {
            Some(mounted) => draw_card_plugin_node(
                state,
                run_id,
                owner,
                &format!("{}{owner}-card-{}-body", mounted.key(), card.call_id),
                node,
                body_w,
                mounted,
            ),
            None => caption_text("This card body is unavailable.", t.muted),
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

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::run::Dropped;
    use heiko_ui_state::view::RunView;
    use serde_json::json;

    use super::*;

    fn sample_fallback() -> FallbackSummary {
        FallbackSummary {
            args: Some("{\"path\":\"src/lib.rs\"}".into()),
            output: Some("ok".into()),
            output_is_error: false,
            error: None,
        }
    }

    fn sample_code_body() -> Body {
        Body::Code {
            lang: Some("rust".into()),
            text: "fn main() {}".into(),
            first_line: Some(1),
        }
    }

    fn sample_tree_body(folds: bool) -> Body {
        Body::Tree {
            node: Box::new(Node::text("tree body")),
            inset: false,
            folds,
        }
    }

    #[test]
    fn body_display_variants_enforce_invariants() {
        assert!(!BodyDisplay::None.has_body());
        assert!(!BodyDisplay::None.always_open());
        assert!(!BodyDisplay::None.is_expanded());
        assert!(!BodyDisplay::None.is_collapsible());

        assert!(BodyDisplay::AlwaysOpen.has_body());
        assert!(BodyDisplay::AlwaysOpen.always_open());
        assert!(BodyDisplay::AlwaysOpen.is_expanded());
        assert!(!BodyDisplay::AlwaysOpen.is_collapsible());

        let collapsed = BodyDisplay::Collapsible { expanded: false };
        assert!(collapsed.has_body());
        assert!(!collapsed.always_open());
        assert!(!collapsed.is_expanded());
        assert!(collapsed.is_collapsible());

        let expanded = BodyDisplay::Collapsible { expanded: true };
        assert!(expanded.has_body());
        assert!(!expanded.always_open());
        assert!(expanded.is_expanded());
        assert!(expanded.is_collapsible());
    }

    #[test]
    fn resolved_body_variants_project_display_content_and_fallback() {
        assert_eq!(ResolvedBody::None.display(), BodyDisplay::None);
        assert_eq!(ResolvedBody::None.into_expanded_content(), None);
        assert_eq!(ResolvedBody::None.into_fallback(), None);

        let always_open = ResolvedBody::AlwaysOpen {
            owner: "demo",
            body: sample_tree_body(false),
        };
        assert_eq!(always_open.display(), BodyDisplay::AlwaysOpen);
        assert_eq!(always_open.clone().into_fallback(), None);
        assert_eq!(
            always_open.into_expanded_content(),
            Some(StepBody::Plugin {
                owner: "demo",
                body: sample_tree_body(false),
            })
        );

        let plugin_collapsed = ResolvedBody::Collapsible {
            content: StepBody::Plugin {
                owner: "demo",
                body: sample_code_body(),
            },
            expanded: false,
        };
        assert_eq!(
            plugin_collapsed.display(),
            BodyDisplay::Collapsible { expanded: false }
        );
        assert_eq!(plugin_collapsed.clone().into_expanded_content(), None);
        assert_eq!(plugin_collapsed.into_fallback(), None);

        let plugin_expanded = ResolvedBody::Collapsible {
            content: StepBody::Plugin {
                owner: "demo",
                body: sample_code_body(),
            },
            expanded: true,
        };
        assert_eq!(
            plugin_expanded.display(),
            BodyDisplay::Collapsible { expanded: true }
        );
        assert_eq!(plugin_expanded.clone().into_fallback(), None);
        assert_eq!(
            plugin_expanded.into_expanded_content(),
            Some(StepBody::Plugin {
                owner: "demo",
                body: sample_code_body(),
            })
        );

        let fallback_collapsed = ResolvedBody::Collapsible {
            content: StepBody::Fallback(sample_fallback()),
            expanded: false,
        };
        assert_eq!(
            fallback_collapsed.display(),
            BodyDisplay::Collapsible { expanded: false }
        );
        assert_eq!(fallback_collapsed.clone().into_expanded_content(), None);
        assert_eq!(fallback_collapsed.into_fallback(), Some(sample_fallback()));

        let fallback_expanded = ResolvedBody::Collapsible {
            content: StepBody::Fallback(sample_fallback()),
            expanded: true,
        };
        assert_eq!(
            fallback_expanded.display(),
            BodyDisplay::Collapsible { expanded: true }
        );
        assert_eq!(
            fallback_expanded.clone().into_fallback(),
            Some(sample_fallback())
        );
        assert_eq!(
            fallback_expanded.into_expanded_content(),
            Some(StepBody::Fallback(sample_fallback()))
        );
    }

    #[test]
    fn tool_slot_plugin_owner_only_tracks_plugin_owned_slots() {
        let card = ToolCard::new("call-1", "read", json!({}));

        let plugin_body = ToolSlot::StepBody {
            call_id: "call-1".into(),
            card: card.clone(),
            content: StepBody::Plugin {
                owner: "demo",
                body: sample_code_body(),
            },
        };
        assert_eq!(plugin_body.plugin_owner(), Some("demo"));

        let fallback_body = ToolSlot::StepBody {
            call_id: "call-1".into(),
            card,
            content: StepBody::Fallback(sample_fallback()),
        };
        assert_eq!(fallback_body.plugin_owner(), None);

        let plugin_node = ToolSlot::PluginNode {
            dom_suffix: "demo-action".into(),
            owner: "demo",
            node: Node::text("open"),
        };
        assert_eq!(plugin_node.plugin_owner(), Some("demo"));

        let receipt = ToolSlot::Receipt {
            call_id: "call-1".into(),
            text: "ok".into(),
            body_display: BodyDisplay::Collapsible { expanded: false },
        };
        assert_eq!(receipt.plugin_owner(), None);
    }

    fn project(
        state: &RuneShellState,
        card: &ToolCard,
    ) -> (TranscriptToolRow, BTreeMap<String, ToolSlot>) {
        let run = RunView::new(RunId("run-1".into()), "test", "coder", "m");
        let scope = state.with_workspace(|ws| {
            scoped_plugin::Scope::new(state, ws.route().clone(), ws.owner)
        });
        let mut tools = TranscriptTools::new(scope, run.id.clone());
        let row = project_tool(state, &run.info(), card, Some(&mut tools));
        (row, tools.slots)
    }

    #[test]
    fn resolve_tool_step_ignores_stale_expansion_when_card_has_no_body() {
        let mut state = RuneShellState::new_workspace(1280.0);
        let mut card = ToolCard::new("call-empty", "unknown_tool", json!({}));
        card.state = ToolState::Done { summary: None };
        state
            .expanded_cards
            .insert(("run-1".into(), "call-empty".into()));

        let (row, slots) = project(&state, &card);
        assert!(!row.has_body && !row.expanded && row.action_slot.is_none());
        assert!(slots.contains_key("native/tool-mark/call-empty"));
        assert!(!slots.contains_key("native/tool-receipt/call-empty"));
        assert!(!slots.contains_key("native/tool-body/call-empty"));
    }

    #[test]
    fn resolve_tool_step_uses_collapsible_fallback_and_populates_slots() {
        let mut state = RuneShellState::new_workspace(1280.0);
        let mut card = ToolCard::new(
            "call-fb",
            "custom_tool",
            json!({ "query": "heiko" }),
        );
        card.state = ToolState::Done {
            summary: Some("1 match".into()),
        };

        let (collapsed, collapsed_slots) = project(&state, &card);
        assert!(
            collapsed.has_body
                && !collapsed.expanded
                && collapsed.fallback.is_none()
        );
        assert!(matches!(
            collapsed_slots.get("native/tool-receipt/call-fb"),
            Some(ToolSlot::Receipt {
                body_display: BodyDisplay::Collapsible { expanded: false },
                ..
            })
        ));
        assert!(!collapsed_slots.contains_key("native/tool-body/call-fb"));

        state
            .expanded_cards
            .insert(("run-1".into(), "call-fb".into()));
        let (expanded, expanded_slots) = project(&state, &card);
        assert!(expanded.expanded && expanded.fallback.is_some());
        assert!(matches!(
            expanded_slots.get("native/tool-body/call-fb"),
            Some(ToolSlot::StepBody {
                content: StepBody::Fallback(_),
                ..
            })
        ));
    }

    #[test]
    fn resolve_tool_step_dropped_card_produces_no_body_or_action() {
        let mut state = RuneShellState::new_workspace(1280.0);
        let mut card = ToolCard::new(
            "call-drop",
            "custom_tool",
            json!({ "query": "heiko" }),
        );
        card.dropped = Some(Dropped::Call);
        state
            .expanded_cards
            .insert(("run-1".into(), "call-drop".into()));

        let (row, _) = project(&state, &card);
        assert!(!row.has_body && row.action_slot.is_none());
    }
}

#[test]
fn hidden_tool_cannot_receive_a_late_reply_after_remount() {
    let state = RuneShellState::default();
    let scope = state.with_workspace(|ws| {
        scoped_plugin::Scope::new(&state, ws.route().clone(), ws.owner)
    });
    let mut tools = TranscriptTools::new(scope, RunId("review".into()));
    let slot = "native/tool-action/check";
    tools.slots.insert(
        slot.into(),
        ToolSlot::PluginNode {
            dom_suffix: "action".into(),
            owner: "checks",
            node: Node::text("Status"),
        },
    );
    let mut mounts = Mounts::default();
    mounts.sync_slots(Some(&tools));
    let visible = BTreeSet::from([*mounts.slot_ids.get(slot).unwrap()]);
    tools.reconcile(&state, 1, &mut mounts, &visible);
    let key = format!("{}result", mounts.plugins[slot].key());
    state
        .fetched_trees
        .lock()
        .unwrap()
        .insert(("checks".into(), key.clone()), None);
    tools.reconcile(&state, 1, &mut mounts, &visible);
    assert!(mounts.accepts(&state, "checks", &key));
    tools.reconcile(&state, 1, &mut mounts, &BTreeSet::new());
    assert!(!mounts.accepts(&state, "checks", &key));
    assert!(state.fetched_trees.lock().unwrap().is_empty());
    tools.reconcile(&state, 1, &mut mounts, &visible);
    assert!(!key.starts_with(mounts.plugins[slot].key()));
}
