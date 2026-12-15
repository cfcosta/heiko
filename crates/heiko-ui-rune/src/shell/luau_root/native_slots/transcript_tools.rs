#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Typed transcript tool-step projection and expansion actions keyed by run,
    // revision, and `call_id` while preserving plugin ownership of card slots.

    use heiko_ui_client::common::bind_run;
    use serde::{Deserialize, Serialize};

    heiko_ui_client::define_slot_prefix!(
        mark_slot(call_id) = "native/tool-mark/"
    );
    heiko_ui_client::define_slot_prefix!(
        receipt_slot(call_id) = "native/tool-receipt/"
    );
    heiko_ui_client::define_slot_prefix!(
        body_slot(call_id) = "native/tool-body/"
    );
    heiko_ui_client::define_slot_prefix!(
        action_slot(call_id) = "native/tool-action/"
    );

    pub fn badge_slot(call_id: &str, index: usize) -> String {
        format!("native/tool-badge/{call_id}/{index}")
    }

    pub fn card_body_slot(call_id: &str, index: usize) -> String {
        format!("native/tool-card-body/{call_id}/{index}")
    }

    pub fn stat_slot(call_id: &str, index: usize) -> String {
        format!("native/tool-stat/{call_id}/{index}")
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct FallbackSummary {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub args: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub output: Option<String>,
        #[serde(default)]
        pub output_is_error: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct ToolStepRow {
        pub id: String,
        pub call_id: String,
        pub tool: String,
        pub subject: String,
        pub receipt: String,
        pub mark: String,
        pub loading: bool,
        pub has_body: bool,
        pub always_open: bool,
        pub expanded: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub card_owner: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mark_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub receipt_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub body_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub action_slot: Option<String>,
        #[serde(default)]
        pub badge_slots: Vec<String>,
        #[serde(default)]
        pub card_body_slots: Vec<String>,
        #[serde(default)]
        pub stat_slots: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub fallback: Option<FallbackSummary>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub run: String,
        pub revision: String,
        pub rows: Vec<ToolStepRow>,
    }
}
// Native projection, scoped plugin mounts, and expansion state for transcript
// tool steps and background command rows while retaining plugin ownership of
// `points::CARD`, `points::CARD_BADGE`, `points::CARD_BODY`, and
// `points::CARD_STAT`.
use std::{
    collections::{BTreeMap, BTreeSet},
    panic::{AssertUnwindSafe, catch_unwind},
};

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
    route::Route,
    view::{Item, RunView, ToolCard, ToolState},
};
use rune::{El, col, row, text};
pub(crate) use types::*;

use crate::{
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{
        ContentFrame,
        canonical_digest as digest,
        display_capped as capped,
        plugin_helpers::draw_scoped_plugin_node,
        scoped_plugin,
        ui_state::run::{logical_item_id, unique_item_id},
    },
};

pub(crate) const FETCH_PREFIX: &str = "heiko-transcript-tools/";

const MAX_LABEL_BYTES: usize = 256;
const MAX_SUMMARY_BYTES: usize = 2048;
const MAX_ROWS: usize = 128;
const MAX_PLUGIN_SLOTS_PER_POINT: usize = 8;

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
    StepAction {
        call_id: String,
        owner: &'static str,
        node: Node,
    },
    CardBadge {
        call_id: String,
        index: usize,
        owner: &'static str,
        node: Node,
    },
    CardBody {
        call_id: String,
        index: usize,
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
            Self::StepAction { owner, .. }
            | Self::CardBadge { owner, .. }
            | Self::CardBody { owner, .. } => Some(*owner),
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
    pub(crate) view: View,
    pub(crate) run_id: RunId,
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

        let mut rows = Vec::new();
        let mut slots = BTreeMap::new();
        let mut seen_ids = BTreeSet::new();
        let mut seen_calls = BTreeSet::new();

        for item in &run.items {
            if rows.len() >= MAX_ROWS {
                break;
            }
            let Item::Tool(card) = item else {
                continue;
            };
            if !seen_calls.insert(card.call_id.clone()) {
                continue;
            }
            let base_id = logical_item_id(&run.id, item);
            let id = unique_item_id(base_id, &mut seen_ids);
            let row = project_tool_row(state, &run, card, id, &mut slots);
            rows.push(row);
        }

        let run_str = run.id.0.to_string();
        let revision =
            digest((project.as_ref().map(|id| id.as_str()), &run_str, &rows));
        Some(Self {
            view: View {
                run: run_str,
                revision,
                rows,
            },
            run_id: run.id.clone(),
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
                        frame,
                        &t,
                    )
                } else if let Some(fb) = fallback.as_ref() {
                    render_fallback_summary(fb, &t)
                } else {
                    return None;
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
            ToolSlot::StepAction {
                call_id,
                owner,
                node,
            } => {
                let mounted = mounts.plugins.get(slot_name)?;
                Some(draw_card_plugin_node(
                    state,
                    &self.run_id,
                    owner,
                    &format!("{}{owner}-card-{call_id}-action", mounted.key()),
                    node,
                    thread_w,
                    frame,
                    mounted,
                ))
            }
            ToolSlot::CardBadge {
                call_id,
                index,
                owner,
                node,
            } => {
                let mounted = mounts.plugins.get(slot_name)?;
                Some(draw_card_plugin_node(
                    state,
                    &self.run_id,
                    owner,
                    &format!(
                        "{}{owner}-card-{call_id}-badge-{index}",
                        mounted.key()
                    ),
                    node,
                    thread_w,
                    frame,
                    mounted,
                ))
            }
            ToolSlot::CardBody {
                call_id,
                index,
                owner,
                node,
            } => {
                let mounted = mounts.plugins.get(slot_name)?;
                Some(draw_card_plugin_node(
                    state,
                    &self.run_id,
                    owner,
                    &format!(
                        "{}{owner}-card-{call_id}-body-{index}",
                        mounted.key()
                    ),
                    node,
                    thread_w,
                    frame,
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

fn project_tool_row(
    state: &RuneShellState,
    run: &RunView,
    card: &ToolCard,
    id: String,
    slots: &mut BTreeMap<String, ToolSlot>,
) -> ToolStepRow {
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

    let mark_slot_name = mark_slot(&card.call_id);
    slots.insert(
        mark_slot_name.clone(),
        ToolSlot::Mark {
            call_id: card.call_id.clone(),
            tool: card.tool.clone(),
            mark_text: mark.clone(),
            kind: step.kind,
        },
    );

    let receipt_slot_name = (!receipt.is_empty() || (has_body && !always_open))
        .then(|| {
            let name = receipt_slot(&card.call_id);
            slots.insert(
                name.clone(),
                ToolSlot::Receipt {
                    call_id: card.call_id.clone(),
                    text: receipt.clone(),
                    has_body,
                    always_open,
                    expanded,
                },
            );
            name
        });

    let body_slot_name = (expanded && has_body).then(|| {
        let name = body_slot(&card.call_id);
        slots.insert(
            name.clone(),
            ToolSlot::StepBody {
                call_id: card.call_id.clone(),
                card: card.clone(),
                owner: card_owner,
                body: step.body.clone(),
                fallback: fallback.clone(),
            },
        );
        name
    });

    let action_slot_name =
        card_owner.zip(step.action.as_ref()).map(|(owner, node)| {
            let name = action_slot(&card.call_id);
            slots.insert(
                name.clone(),
                ToolSlot::StepAction {
                    call_id: card.call_id.clone(),
                    owner,
                    node: node.clone(),
                },
            );
            name
        });

    let mut badge_slots = Vec::new();
    for (index, (owner, node)) in
        safe_contributions_by(state, points::CARD_BADGE, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
    {
        let name = badge_slot(&card.call_id, index);
        slots.insert(
            name.clone(),
            ToolSlot::CardBadge {
                call_id: card.call_id.clone(),
                index,
                owner,
                node,
            },
        );
        badge_slots.push(name);
    }

    let mut card_body_slots = Vec::new();
    for (index, (owner, node)) in
        safe_contributions_by(state, points::CARD_BODY, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
    {
        let name = card_body_slot(&card.call_id, index);
        slots.insert(
            name.clone(),
            ToolSlot::CardBody {
                call_id: card.call_id.clone(),
                index,
                owner,
                node,
            },
        );
        card_body_slots.push(name);
    }

    let mut stat_slots = Vec::new();
    for (index, (owner, stat)) in
        safe_contributions_by(state, points::CARD_STAT, &at)
            .into_iter()
            .take(MAX_PLUGIN_SLOTS_PER_POINT)
            .enumerate()
    {
        let name = stat_slot(&card.call_id, index);
        slots.insert(
            name.clone(),
            ToolSlot::CardStat {
                call_id: card.call_id.clone(),
                index,
                owner,
                stat,
            },
        );
        stat_slots.push(name);
    }

    ToolStepRow {
        id,
        call_id: card.call_id.clone(),
        tool: capped(&card.tool, MAX_LABEL_BYTES),
        subject,
        receipt,
        mark,
        loading,
        has_body,
        always_open,
        expanded,
        card_owner: card_owner.map(str::to_owned),
        mark_slot: Some(mark_slot_name),
        receipt_slot: receipt_slot_name,
        body_slot: body_slot_name,
        action_slot: action_slot_name,
        badge_slots,
        card_body_slots,
        stat_slots,
        fallback,
    }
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
            if expanded { Icon::Down } else { Icon::Chevron },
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
    frame: &ContentFrame<'_>,
    mounted: &scoped_plugin::Mounted,
) -> El {
    draw_scoped_plugin_node(
        state,
        Some(run_id.clone()),
        BTreeMap::new(),
        owner,
        id,
        node,
        width,
        frame,
        mounted,
        "This card section could not be displayed.",
    )
}

fn well_box(child: El, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .fill(t.well)
        .border(size::LINE, t.border)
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
    frame: &ContentFrame<'_>,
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
            let mut list = col().w_full().min_w(0.0).gap(sp(0.5));
            for (idx, line) in lines.iter().enumerate() {
                let is_bad = bad
                    .as_ref()
                    .map_or(matches!(card.state, ToolState::Failed(_)), |b| {
                        b.contains(&idx)
                    });
                let is_quiet = quiet.contains(&idx);
                let color = if is_bad {
                    t.red
                } else if is_quiet {
                    t.dim
                } else {
                    t.text_soft
                };
                list = list.child(
                    text(line)
                        .font(text_style(Type::CODE))
                        .color(color)
                        .wrap_anywhere()
                        .selectable(true)
                        .shrink(),
                );
            }
            if !foot.is_empty() {
                list = list.child(
                    text(foot.join(" · "))
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
            }
            well_box(list, t)
        }
        Body::Record { pairs } => {
            let mut list = col().w_full().min_w(0.0).gap(sp(1.0));
            for kv in pairs {
                list = list.child(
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
                        .child(
                            text(&kv.value)
                                .font(text_style(Type::CODE))
                                .color(t.text_soft)
                                .wrap_anywhere()
                                .selectable(true)
                                .shrink(),
                        ),
                );
            }
            well_box(list, t)
        }
        Body::Matches { lines } => {
            let mut list = col().w_full().min_w(0.0).gap(sp(0.75));
            for m in lines {
                list = list.child(
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_start()
                        .gap(sp(2.0))
                        .child(
                            text(format!("{}:{}", m.path, m.number))
                                .font(text_style(Type::CAPTION))
                                .color(t.dim)
                                .shrink_by(0.0),
                        )
                        .child(heiko_ui_tree_rune::prose::draw_marked(
                            &m.text, &m.spans, palette,
                        )),
                );
            }
            well_box(list, t)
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
            let mut stack = col().w_full().min_w(0.0).gap(sp(1.5));
            for inner in calls {
                let inner_card = ToolCard::inner(inner);
                let label = if inner_card.summary.is_empty() {
                    inner_card.tool.clone()
                } else {
                    format!("{} {}", inner_card.tool, inner_card.summary)
                };
                stack = stack.child(
                    text(capped(&label, MAX_LABEL_BYTES))
                        .font(text_style(Type::CODE))
                        .color(t.text_soft)
                        .wrap_anywhere()
                        .shrink(),
                );
            }
            for extra in after {
                stack = stack.child(render_step_body_scoped(
                    state, run_id, card, owner, mounted, extra, body_w, frame,
                    t,
                ));
            }
            if !foot.is_empty() {
                stack = stack.child(
                    text(foot.join(" · "))
                        .font(text_style(Type::CAPTION))
                        .color(t.dim),
                );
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
                frame,
                mounted,
            ),
            _ => text("This card body is unavailable.")
                .font(text_style(Type::CAPTION))
                .color(t.muted),
        },
    }
}

fn render_fallback_summary(fb: &FallbackSummary, t: &Theme) -> El {
    let palette = &Palette::HEIKO;
    let mut sections = col().w_full().min_w(0.0).gap(sp(2.0));
    if let Some(args) = &fb.args {
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(
                    text("Arguments")
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.dim),
                )
                .child(heiko_ui_tree_rune::prose::draw_code_block(
                    Some("json"),
                    args,
                    None,
                    palette,
                )),
        );
    }
    if let Some(out) = &fb.output {
        let is_err = fb.output_is_error;
        let heading = if is_err { "Error" } else { "Output" };
        let mut box_el = col()
            .w_full()
            .min_w(0.0)
            .px(sp(3.0))
            .py(sp(2.0))
            .fill(t.well)
            .border(size::LINE, if is_err { t.red } else { t.border })
            .radius(radius::CONTROL)
            .child(
                text(out)
                    .font(text_style(Type::CODE))
                    .color(if is_err { t.red } else { t.text_soft })
                    .wrap_anywhere()
                    .selectable(true)
                    .shrink(),
            );
        if is_err {
            box_el = box_el.border_sides([0.0, 0.0, 0.0, 2.0], t.red);
        }
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.0))
                .child(
                    text(heading)
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(if is_err { t.red } else { t.dim }),
                )
                .child(box_el),
        );
    }
    if let Some(err) = &fb.error {
        sections = sections.child(
            col()
                .w_full()
                .min_w(0.0)
                .pl(sp(2.5))
                .py(sp(1.0))
                .gap(sp(0.5))
                .border_sides([0.0, 0.0, 0.0, 2.0], t.red)
                .child(
                    text("Error")
                        .font(text_style_weighted(
                            Type::CAPTION,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.red),
                )
                .child(
                    text(err)
                        .font(text_style(Type::CODE))
                        .color(t.red)
                        .wrap_anywhere()
                        .selectable(true)
                        .shrink(),
                ),
        );
    }
    sections
}
