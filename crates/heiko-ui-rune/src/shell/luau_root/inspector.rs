//! Run inspector pane/drawer projection, tabs, collapsed events, and scoped
//! plugin panels (`points::INSPECTOR` and `points::PANE`).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::inspector::{
    Action,
    Binding,
    ContributionPoint,
    DETAILS_SECTION,
    Details,
    EventSummary,
    LimitMeter,
    MAX_EVENTS,
    MAX_PANELS,
    MAX_REPOS,
    PanelTab,
    Placement,
    View,
};
use heiko_ui_kit_rune::theme::sp;
use heiko_ui_plugin::{
    points::{self, AtRun},
    tree::Node,
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunStatus as ViewRunStatus},
};
use rune::{El, ScrollSpec, col};

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as capped,
    plugin_helpers::draw_scoped_plugin_node,
    scoped_plugin,
};
use crate::{
    RuneShellState,
    ShellAction,
    bridge::resolve_run_repository_names,
    format::{format_tokens, status_display_label},
    state::TranscriptItem,
};

pub(super) const PANEL_SLOT: &str = heiko_ui_client::inspector::PANEL_SLOT;
pub(super) const FETCH_PREFIX: &str = "heiko-inspector-panel/";
pub(super) const DRAWER: &str = heiko_ui_client::inspector::DRAWER;

#[derive(PartialEq)]
struct SelectedPanel {
    id: String,
    owner: &'static str,
    point: ContributionPoint,
    body: Node,
}

#[derive(PartialEq)]
pub(super) struct Inspector {
    pub(super) view: View,
    pub(super) run_id: RunId,
    scope: scoped_plugin::Scope,
    selected_panel: Option<SelectedPanel>,
}

impl Inspector {
    /// Captures bounded inspector state for the active run. Hidden sections
    /// (closed inspector, unselected plugin panels, collapsed Events) are
    /// omitted so they are neither serialized nor mounted/fetched.
    pub(super) fn capture(
        state: &RuneShellState,
        allows_inspector: bool,
        drawer_open: bool,
        selected_section: Option<&str>,
    ) -> Option<Self> {
        let (route, project, live_run, repositories) =
            state.with_workspace(|workspace| {
                let Route::Run(_) = workspace.route() else {
                    return None;
                };
                let selected = workspace.selected_client_run();
                let live_run = selected.run()?.clone();
                let mut repositories = resolve_run_repository_names(
                    &live_run.repos,
                    &workspace.synced.catalog.repos,
                );
                repositories.truncate(MAX_REPOS);
                Some((
                    workspace.route().clone(),
                    workspace.active_project_id().map(|id| id.0),
                    live_run,
                    repositories,
                ))
            })?;
        let placement = if allows_inspector {
            Placement::Pane
        } else {
            Placement::Drawer
        };
        let open = if allows_inspector {
            state.inspector_open
        } else {
            drawer_open
        };
        let scope = scoped_plugin::Scope::new(state, route, project.as_deref());
        let active_ui_run = state
            .runs
            .iter()
            .find(|entry| entry.id == live_run.id.0.as_ref());
        let event_count = active_ui_run
            .map(|run| run.transcript.len())
            .unwrap_or_else(|| live_run.items.len());

        let mut tabs = Vec::new();
        let mut selected_panel = None;
        let mut details = None;
        let mut events = Vec::new();
        let active_selected;
        let events_open = state.inspector_events_open;

        if open {
            let at_run = AtRun {
                run: live_run.info(),
            };
            let mut candidates: Vec<(PanelTab, &'static str, Node)> =
                Vec::new();
            let mut counts: BTreeMap<(&'static str, &'static str), usize> =
                BTreeMap::new();
            let mut push_candidate =
                |prefix: &'static str,
                 point: ContributionPoint,
                 owner: &'static str,
                 title: String,
                 body: Node| {
                    if candidates.len() >= MAX_PANELS {
                        return;
                    }
                    let occ = counts.entry((prefix, owner)).or_insert(0);
                    let id = if *occ == 0 {
                        format!("{prefix}:{owner}")
                    } else {
                        format!("{prefix}:{owner}:{}", *occ)
                    };
                    *occ += 1;
                    candidates.push((
                        PanelTab {
                            id,
                            title,
                            owner: owner.to_owned(),
                            point,
                        },
                        owner,
                        body,
                    ));
                };

            for (owner, node) in crate::plugins::contributions_by(
                state,
                points::INSPECTOR,
                &at_run,
            ) {
                let title = inspector_node_title(&node, owner);
                push_candidate(
                    "inspector",
                    ContributionPoint::Inspector,
                    owner,
                    title,
                    node,
                );
            }

            for (owner, pane) in
                crate::plugins::contributions_by(state, points::PANE, &at_run)
            {
                let title = if pane.title.trim().is_empty() {
                    display_owner(owner)
                } else {
                    capped(pane.title.trim(), 64)
                };
                push_candidate(
                    "pane",
                    ContributionPoint::Pane,
                    owner,
                    title,
                    pane.body,
                );
            }

            let resolved = selected_section
                .filter(|sec| {
                    candidates.iter().any(|(tab, _, _)| tab.id == *sec)
                })
                .unwrap_or(DETAILS_SECTION);
            active_selected = resolved.to_owned();

            for (tab, owner, body) in candidates {
                if tab.id == active_selected {
                    selected_panel = Some(SelectedPanel {
                        id: tab.id.clone(),
                        owner,
                        point: tab.point,
                        body,
                    });
                }
                tabs.push(tab);
            }

            if active_selected == DETAILS_SECTION {
                let status = active_ui_run
                    .map(|run| status_display_label(run.status).to_owned())
                    .unwrap_or_else(|| {
                        live_status_label(&live_run.status).to_owned()
                    });
                let turns = active_ui_run
                    .map(|run| {
                        run.transcript
                            .iter()
                            .filter(|item| {
                                matches!(item, TranscriptItem::Assistant { .. })
                            })
                            .count()
                    })
                    .unwrap_or_else(|| {
                        live_run
                            .items
                            .iter()
                            .filter(|item| matches!(item, Item::Text(_)))
                            .count()
                    });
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
                let limits = live_run
                    .meters()
                    .into_iter()
                    .map(|meter| LimitMeter {
                        label: meter.label.to_owned(),
                        value: capped(&meter.value, 64),
                        meter: format_meter_ratio(meter.share),
                    })
                    .collect();
                details = Some(Details {
                    status,
                    turns,
                    model: capped(model, 128),
                    mode: state.selected_effort.label().to_owned(),
                    agent: capped(agent, 64),
                    error: terminal_error,
                    repositories: repositories
                        .into_iter()
                        .map(|repo| capped(&repo, 128))
                        .collect(),
                    tokens: format_tokens(tokens_used),
                    limits,
                });

                if events_open {
                    events = collect_events(active_ui_run, &live_run);
                }
            }
        } else {
            active_selected = DETAILS_SECTION.to_owned();
        }

        let has_panel_body = selected_panel.is_some();
        let run_str = live_run.id.0.to_string();
        let revision = digest((
            project.as_deref(),
            &run_str,
            placement,
            open,
            &active_selected,
            &tabs,
            &details,
            events_open,
            event_count,
            &events,
            has_panel_body,
        ));
        let view = View {
            revision,
            run: run_str,
            placement,
            open,
            selected: active_selected,
            tabs,
            details,
            events_open,
            event_count,
            events,
            has_panel_body,
        };
        Some(Self {
            view,
            run_id: live_run.id.clone(),
            scope,
            selected_panel,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(
        self,
        state: &mut RuneShellState,
        binding: &Binding,
        selected_panel: &mut Option<(RunId, String)>,
    ) {
        match &binding.action {
            Action::Toggle {} => {
                state.apply(ShellAction::ToggleInspector);
            }
            Action::Select { section } => {
                if section == DETAILS_SECTION {
                    *selected_panel = None;
                } else {
                    *selected_panel = Some((self.run_id, section.clone()));
                }
            }
            Action::ToggleEvents {} => {
                state.apply(ShellAction::ToggleInspectorEvents);
            }
        }
    }

    pub(super) fn panel_mount_spec(
        &self,
    ) -> Option<(&str, &'static str, &scoped_plugin::Scope)> {
        self.selected_panel
            .as_ref()
            .map(|panel| (panel.id.as_str(), panel.owner, &self.scope))
    }

    pub(super) fn draw_panel(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        mounted: &scoped_plugin::Mounted,
    ) -> Option<El> {
        let panel = self.selected_panel.as_ref()?;
        let width = if frame.layout.allows_inspector() {
            (heiko_ui_kit_rune::theme::size::PROPS - sp(4.0)).max(160.0)
        } else {
            (frame.viewport.0 * 0.88).clamp(220.0, 320.0)
        };
        let body = draw_scoped_plugin_node(
            state,
            Some(self.run_id.clone()),
            Default::default(),
            panel.owner,
            &format!("{}{}", mounted.key(), panel.id),
            &panel.body,
            width,
            frame,
            mounted,
            "This panel could not be displayed.",
        );
        Some(
            col()
                .key(format!("inspector-panel-body-{}", panel.id))
                .w_full()
                .h_full()
                .min_w(0.0)
                .min_h(0.0)
                .grow(1.0)
                .px(sp(3.0))
                .py(sp(2.0))
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        )
    }
}

fn collect_events(
    ui_run: Option<&crate::state::RunSummary>,
    live_run: &heiko_ui_state::view::RunView,
) -> Vec<EventSummary> {
    if let Some(run) = ui_run {
        return run
            .transcript
            .iter()
            .enumerate()
            .rev()
            .take(MAX_EVENTS)
            .map(|(index, item)| {
                let summary = match item {
                    TranscriptItem::User { body, .. } => {
                        format!("User: {body}")
                    }
                    TranscriptItem::Assistant { body, .. } => {
                        format!("Assistant: {body}")
                    }
                    TranscriptItem::Step { step, .. } => {
                        format!("{} {}", step.verb, step.subject)
                    }
                    TranscriptItem::Notice { label, detail, .. } => {
                        match detail.as_deref().filter(|d| !d.trim().is_empty())
                        {
                            Some(d) => format!("{label}: {d}"),
                            None => label.clone(),
                        }
                    }
                };
                EventSummary {
                    id: format!("ev-{index}"),
                    text: capped(&summary, 160),
                }
            })
            .collect();
    }
    live_run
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
                Item::TurnEnd { turn, .. } => format!("Turn {turn} ended"),
                Item::Stop { stop, .. } => format!("Stop: {stop:?}"),
                Item::Pictures(pics) => format!("{} image(s)", pics.len()),
                Item::Anchor { plugin, key, .. } => format!("{plugin}: {key}"),
                _ => "Event".to_owned(),
            };
            EventSummary {
                id: format!("ev-{index}"),
                text: capped(&summary, 160),
            }
        })
        .collect()
}

const METER_TICKS: usize = 24;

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

fn inspector_node_title(node: &Node, owner: &str) -> String {
    if let Some(title) = extract_node_title(node)
        && !title.trim().is_empty()
    {
        return capped(title.trim(), 64);
    }
    display_owner(owner)
}

fn extract_node_title(node: &Node) -> Option<&str> {
    match node {
        Node::Heading { text } => Some(text.as_str()),
        Node::Header { title, .. } | Node::Section { title, .. } => {
            Some(title.as_str())
        }
        Node::Stack { children, .. }
        | Node::Row { children, .. }
        | Node::Card { children, .. } => {
            children.iter().find_map(extract_node_title)
        }
        _ => None,
    }
}

fn display_owner(owner: &str) -> String {
    let trimmed = owner.strip_prefix("heiko-").unwrap_or(owner);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let mut label = first.to_uppercase().to_string();
            label.push_str(chars.as_str());
            capped(&label, 64)
        }
        None => "Panel".to_owned(),
    }
}
