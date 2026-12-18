//! Generic host bridge for plugin-owned [`ClientSurface`] projections,
//! native slot mounts, client dispatch, and plugin-action completions
//! (ADR 0089).

use std::collections::BTreeMap;

use base64::Engine as _;
use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::{
    diff::unified_diff,
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::{
    client_surface::{
        ClientActionHost,
        ClientSurfaceHost,
        FetchedTreeState,
        MountedNativeSlot,
        NativeSlot,
        PluginActionFinished,
        SurfaceConnection,
        SurfaceLandedCard,
        SurfaceProjectRow,
        SurfaceRepoLanding,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
        SurfaceToolCard,
        SurfaceToolState,
    },
    points::{self, AtCard},
    step::Step,
};
use heiko_ui_state::{
    WorkspaceEvent,
    plugins::registry,
    route::Route,
    view::{Item, ToolState},
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, Pixels, SurfaceFit, col, el, row, text};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::{
    RuneShellState,
    format::resolve_run_repository_names,
    plugins::{contributions_by, is_plugin_disabled},
    shell::luau_root::{
        ContentFrame,
        native_slots::transcript_tools::{draw_mark_slot, draw_receipt_slot},
        plugin_helpers::{
            catalog_plugin_data_raw,
            emit_plugin_act,
            emit_plugin_act_with_request,
            merged_plugin_ui,
            plugin_input_set,
            plugin_input_text,
            plugin_scope_denied,
        },
        slot_mounts::SlotTable,
    },
};

const MAX_IMAGE_WIDTH: u32 = 8192;
const MAX_IMAGE_HEIGHT: u32 = 8192;
const MAX_IMAGE_ALLOC: u64 = 32 * 1024 * 1024;
const THUMBNAIL_W: u32 = 320;
const THUMBNAIL_H: u32 = 200;

fn convert_route(route: &Route) -> SurfaceRoute {
    match route {
        Route::Run(id) => SurfaceRoute::Run(id.clone()),
        Route::PullRequest(id) => SurfaceRoute::PullRequest(id.clone()),
        Route::Plugin {
            plugin,
            page,
            params,
        } => SurfaceRoute::Plugin {
            plugin: plugin.clone(),
            page: page.clone(),
            params: params.clone(),
        },
        _ => SurfaceRoute::Other,
    }
}

fn convert_tool_state(state: &ToolState) -> SurfaceToolState {
    match state {
        ToolState::Running => SurfaceToolState::Running,
        ToolState::Done { summary } => SurfaceToolState::Done {
            summary: summary.clone(),
        },
        ToolState::Failed(msg) => SurfaceToolState::Failed(msg.clone()),
        ToolState::Blocked { plugin, reason } => SurfaceToolState::Blocked {
            plugin: plugin.clone(),
            reason: reason.clone(),
        },
        ToolState::Flagged { plugin } => SurfaceToolState::Flagged {
            plugin: plugin.clone(),
        },
    }
}

fn build_surface_run(
    workspace: &HeadlessWorkspace,
    run_id: &RunId,
) -> Option<SurfaceRun> {
    let run = workspace.synced.runs.iter().find(|r| r.id == *run_id)?;
    let resolved = resolve_run_repository_names(
        &run.repos,
        &workspace.synced.catalog.repos,
    );
    let mut repo_names = BTreeMap::new();
    for (repo_id, name) in run.repos.iter().zip(resolved) {
        repo_names.insert(repo_id.0.clone(), name);
    }
    let mut tool_cards = Vec::new();
    let mut landed_cards = Vec::new();
    for item in &run.items {
        match item {
            Item::Tool(card) => {
                tool_cards.push(SurfaceToolCard {
                    call_id: card.call_id.clone(),
                    tool: card.tool.clone(),
                    summary: card.summary.clone(),
                    state: convert_tool_state(&card.state),
                    dropped: card.dropped,
                    cut: card.cut.as_deref().cloned(),
                    data: card.data.as_ref().clone(),
                });
            }
            Item::Landed(card) => {
                landed_cards.push(SurfaceLandedCard {
                    from: card.from.clone(),
                    title: card.title.clone(),
                    changes: card.changes.clone(),
                    conflicts: card.conflicts.clone(),
                    recovered: card.recovered,
                    kept: card.kept,
                });
            }
            _ => {}
        }
    }
    let repo_landings = run
        .landings
        .iter()
        .map(|entry| SurfaceRepoLanding {
            repo: entry.repo.clone(),
            added: entry.added,
            removed: entry.removed,
            landed: entry.landed,
            failed: entry.failed.clone(),
        })
        .collect();
    let plugin_states = run
        .plugin_states
        .iter()
        .map(|(k, v)| (k.clone(), v.json().clone()))
        .collect();

    Some(SurfaceRun {
        id: run.id.clone(),
        project: run.project.as_str().to_owned(),
        is_live: run.status.is_live(),
        title: run.title.clone(),
        repo_ids: run.repos.clone(),
        repo_names,
        heads: run.heads.clone(),
        tool_cards,
        landed_cards,
        repo_landings,
        plugin_states,
    })
}

fn read_connection(state: &RuneShellState) -> SurfaceConnection {
    state.with_workspace(|workspace| SurfaceConnection {
        client_scope_host: state
            .client_scope
            .as_ref()
            .map(|s| s.host.to_string()),
        client_scope_pairing: state
            .client_scope
            .as_ref()
            .map(|s| s.pairing.clone()),
        paired_computer_name: workspace
            .pairing
            .computer
            .as_ref()
            .map(|c| c.name.clone()),
        replica_id: workspace.replica().to_string(),
        offline: state
            .remote_connection()
            .is_some_and(|connected| !connected),
    })
}

struct RuneSurfaceHost<'a> {
    state: &'a RuneShellState,
}

impl ClientSurfaceHost for RuneSurfaceHost<'_> {
    fn route(&self) -> SurfaceRoute {
        self.state.with_workspace(|ws| convert_route(ws.route()))
    }

    fn run(&self, run_id: &RunId) -> Option<SurfaceRun> {
        self.state
            .with_workspace(|ws| build_surface_run(ws, run_id))
    }

    fn transcript_follow_tail(&self) -> bool {
        self.state.transcript_follow_tail
    }

    fn is_card_expanded(&self, run_id: &RunId, call_id: &str) -> bool {
        self.state
            .expanded_cards
            .contains(&(run_id.0.to_string(), call_id.to_owned()))
    }

    fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value> {
        self.state
            .local_plugin_ui
            .get(namespace)
            .and_then(|ns| ns.get(key))
            .cloned()
    }

    fn merged_plugin_ui(&self, plugin: &str) -> BTreeMap<String, Value> {
        self.state
            .with_workspace(|ws| merged_plugin_ui(self.state, ws, plugin))
    }

    fn fetched_tree(
        &self,
        plugin: &str,
        key: &str,
    ) -> Option<FetchedTreeState> {
        let cache = self.state.fetched_trees.lock().ok()?;
        let entry = cache.get(&(plugin.to_owned(), key.to_owned()))?;
        Some(match entry {
            None => FetchedTreeState::Pending,
            Some(Ok(node)) => FetchedTreeState::Loaded(node.clone()),
            Some(Err(err)) => FetchedTreeState::Failed(err.clone()),
        })
    }

    fn step_contribution(&self, run_id: &RunId, call_id: &str) -> Option<Step> {
        let at = self.state.with_workspace(|ws| {
            let run = ws.synced.runs.iter().find(|r| r.id == *run_id)?;
            let card = run.items.iter().find_map(|item| match item {
                Item::Tool(c) if c.call_id == call_id => Some(c),
                _ => None,
            })?;
            Some(AtCard {
                run: run.info(),
                call_id: card.call_id.clone(),
                tool: card.tool.clone(),
                keys: card.anchors.iter().map(|(_, k)| k.clone()).collect(),
                data: card.data.clone(),
                summary: card.summary.clone(),
                cut: card.cut.as_deref().cloned(),
            })
        })?;
        contributions_by(self.state, points::CARD, &at)
            .into_iter()
            .next()
            .map(|(_, step)| step)
    }

    fn resolve_repo_name(&self, repo_id: &str) -> String {
        self.state.with_workspace(|ws| {
            ws.synced
                .catalog
                .repos
                .iter()
                .find(|r| r.id.0 == repo_id)
                .map(|r| r.name.clone())
                .unwrap_or_else(|| repo_id.to_owned())
        })
    }

    fn active_project_id(&self) -> Option<String> {
        self.state.with_workspace(|ws| {
            ws.active_project_id().map(|p| p.0.to_string())
        })
    }

    fn project_row(&self, project_id: &str) -> Option<SurfaceProjectRow> {
        self.state.with_workspace(|ws| {
            let row = ws
                .synced
                .catalog
                .listed_projects()
                .find(|row| row.id.as_str() == project_id)?;
            Some(SurfaceProjectRow {
                id: row.id.as_str().to_owned(),
                plugins: row
                    .plugins
                    .iter()
                    .map(|(k, v)| (k.clone(), v.json().clone()))
                    .collect(),
            })
        })
    }

    fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
        self.state.with_workspace(|ws| {
            let active = ws.active_project_id();
            ws.synced
                .runs
                .iter()
                .map(|run| SurfaceRunSummary {
                    id: run.id.clone(),
                    project: run.project.as_str().to_owned(),
                    is_live: run.status.is_live(),
                    title: run.title.clone(),
                    in_active_project: active
                        .as_ref()
                        .is_some_and(|p| *p == run.project),
                    plugin_states: run
                        .plugin_states
                        .iter()
                        .map(|(k, v)| (k.clone(), v.json().clone()))
                        .collect(),
                })
                .collect()
        })
    }

    fn connection(&self) -> SurfaceConnection {
        read_connection(self.state)
    }

    fn plugin_scope_denied(&self, plugin: &str) -> bool {
        self.state
            .with_workspace(|ws| plugin_scope_denied(self.state, ws, plugin))
    }

    fn is_plugin_disabled(&self, plugin: &str) -> bool {
        self.state
            .with_workspace(|ws| is_plugin_disabled(&ws.synced.catalog, plugin))
    }

    fn catalog_plugin_data(&self, plugin: &str) -> Option<Value> {
        self.state
            .with_workspace(|ws| catalog_plugin_data_raw(ws, plugin).cloned())
    }

    fn catalog_plugin_settings(
        &self,
        plugin: &str,
        project: Option<&str>,
    ) -> Option<Value> {
        self.state.with_workspace(|ws| {
            ws.synced
                .catalog
                .settings_in(plugin, project)
                .map(|value| value.json().clone())
        })
    }

    fn catalog_projects(&self) -> Vec<SurfaceProjectRow> {
        self.state.with_workspace(|ws| {
            ws.synced
                .catalog
                .projects
                .iter()
                .map(|row| SurfaceProjectRow {
                    id: row.id.as_str().to_owned(),
                    plugins: row
                        .plugins
                        .iter()
                        .map(|(k, v)| (k.clone(), v.json().clone()))
                        .collect(),
                })
                .collect()
        })
    }

    fn resolve_project_repo_name(
        &self,
        project_id: &str,
        repo_id: &str,
    ) -> Option<String> {
        self.state.with_workspace(|ws| {
            ws.synced
                .catalog
                .repos
                .iter()
                .find(|r| {
                    r.project.0 == project_id
                        && r.id.0 == repo_id
                        && !r.name.trim().is_empty()
                })
                .map(|r| r.name.trim().to_owned())
        })
    }

    fn plugin_input_text(&self, key: &str) -> String {
        plugin_input_text(self.state, key)
    }

    fn local_ui_namespace(&self, namespace: &str) -> BTreeMap<String, Value> {
        self.state
            .local_plugin_ui
            .get(namespace)
            .cloned()
            .unwrap_or_default()
    }

    fn manage_available(&self) -> bool {
        !self.state.phone_preview
            && !cfg!(any(target_os = "android", target_os = "ios"))
            && self.state.remote_connection().is_none()
    }

    fn selected_run_id(&self) -> Option<RunId> {
        self.state.with_workspace(|ws| {
            ws.selected_client_run().run().map(|r| r.id.clone())
        })
    }
}

struct RuneActionHost<'a> {
    state: &'a mut RuneShellState,
}

impl ClientSurfaceHost for RuneActionHost<'_> {
    fn route(&self) -> SurfaceRoute {
        RuneSurfaceHost { state: self.state }.route()
    }

    fn run(&self, run_id: &RunId) -> Option<SurfaceRun> {
        RuneSurfaceHost { state: self.state }.run(run_id)
    }

    fn transcript_follow_tail(&self) -> bool {
        self.state.transcript_follow_tail
    }

    fn is_card_expanded(&self, run_id: &RunId, call_id: &str) -> bool {
        RuneSurfaceHost { state: self.state }.is_card_expanded(run_id, call_id)
    }

    fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value> {
        RuneSurfaceHost { state: self.state }.local_ui_raw(namespace, key)
    }

    fn merged_plugin_ui(&self, plugin: &str) -> BTreeMap<String, Value> {
        RuneSurfaceHost { state: self.state }.merged_plugin_ui(plugin)
    }

    fn fetched_tree(
        &self,
        plugin: &str,
        key: &str,
    ) -> Option<FetchedTreeState> {
        RuneSurfaceHost { state: self.state }.fetched_tree(plugin, key)
    }

    fn step_contribution(&self, run_id: &RunId, call_id: &str) -> Option<Step> {
        RuneSurfaceHost { state: self.state }.step_contribution(run_id, call_id)
    }

    fn resolve_repo_name(&self, repo_id: &str) -> String {
        RuneSurfaceHost { state: self.state }.resolve_repo_name(repo_id)
    }

    fn active_project_id(&self) -> Option<String> {
        RuneSurfaceHost { state: self.state }.active_project_id()
    }

    fn project_row(&self, project_id: &str) -> Option<SurfaceProjectRow> {
        RuneSurfaceHost { state: self.state }.project_row(project_id)
    }

    fn synced_runs(&self) -> Vec<SurfaceRunSummary> {
        RuneSurfaceHost { state: self.state }.synced_runs()
    }

    fn connection(&self) -> SurfaceConnection {
        read_connection(self.state)
    }

    fn plugin_scope_denied(&self, plugin: &str) -> bool {
        RuneSurfaceHost { state: self.state }.plugin_scope_denied(plugin)
    }

    fn is_plugin_disabled(&self, plugin: &str) -> bool {
        RuneSurfaceHost { state: self.state }.is_plugin_disabled(plugin)
    }

    fn catalog_plugin_data(&self, plugin: &str) -> Option<Value> {
        RuneSurfaceHost { state: self.state }.catalog_plugin_data(plugin)
    }

    fn catalog_plugin_settings(
        &self,
        plugin: &str,
        project: Option<&str>,
    ) -> Option<Value> {
        RuneSurfaceHost { state: self.state }
            .catalog_plugin_settings(plugin, project)
    }

    fn catalog_projects(&self) -> Vec<SurfaceProjectRow> {
        RuneSurfaceHost { state: self.state }.catalog_projects()
    }

    fn resolve_project_repo_name(
        &self,
        project_id: &str,
        repo_id: &str,
    ) -> Option<String> {
        RuneSurfaceHost { state: self.state }
            .resolve_project_repo_name(project_id, repo_id)
    }

    fn plugin_input_text(&self, key: &str) -> String {
        RuneSurfaceHost { state: self.state }.plugin_input_text(key)
    }

    fn local_ui_namespace(&self, namespace: &str) -> BTreeMap<String, Value> {
        RuneSurfaceHost { state: self.state }.local_ui_namespace(namespace)
    }

    fn manage_available(&self) -> bool {
        RuneSurfaceHost { state: self.state }.manage_available()
    }

    fn selected_run_id(&self) -> Option<RunId> {
        RuneSurfaceHost { state: self.state }.selected_run_id()
    }
}

impl ClientActionHost for RuneActionHost<'_> {
    fn toggle_card(&mut self, run_id: &RunId, call_id: &str) {
        self.state.toggle_card(&run_id.0, call_id);
    }

    fn local_ui_set_raw(
        &mut self,
        namespace: &'static str,
        key: &str,
        value: Value,
    ) {
        self.state
            .local_plugin_ui
            .entry(namespace)
            .or_default()
            .insert(key.to_owned(), value);
    }

    fn local_ui_remove(&mut self, namespace: &'static str, key: &str) {
        if let Some(ns) = self.state.local_plugin_ui.get_mut(namespace) {
            ns.remove(key);
        }
    }

    fn set_plugin_ui(&mut self, plugin: &str, key: &str, value: Option<Value>) {
        let now = heiko_ui_state::class_a::now_nanos();
        self.state.update_workspace(|ws| {
            (
                (),
                vec![ws.set_plugin_ui(plugin, key.to_owned(), value, now)],
            )
        });
    }

    fn emit_plugin_act(&mut self, plugin: &str, payload: Value) {
        emit_plugin_act(self.state, plugin, payload);
    }

    fn emit_plugin_act_with_request(
        &mut self,
        plugin: &str,
        payload: Value,
        request_id: Option<String>,
    ) {
        emit_plugin_act_with_request(self.state, plugin, payload, request_id);
    }

    fn request_fetched_tree(
        &mut self,
        plugin: &str,
        key: String,
        action: Value,
    ) {
        let should_fetch =
            self.state
                .fetched_trees
                .lock()
                .ok()
                .is_some_and(|mut cache| {
                    use std::collections::hash_map::Entry;
                    match cache.entry((plugin.to_owned(), key.clone())) {
                        Entry::Vacant(slot) => {
                            slot.insert(None);
                            true
                        }
                        Entry::Occupied(_) => false,
                    }
                });
        if should_fetch {
            self.state.pending_workspace_events.push(
                WorkspaceEvent::PluginFetch {
                    plugin: plugin.to_owned(),
                    key,
                    action,
                },
            );
        }
    }

    fn navigate_run(&mut self, run_id: RunId) {
        self.state.navigate_workspace(Route::Run(run_id));
    }

    fn navigate_plugin(
        &mut self,
        plugin: &str,
        page: &str,
        params: BTreeMap<String, String>,
    ) {
        self.state.navigate_workspace(Route::Plugin {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            params,
        });
    }

    fn set_plugin_input(&mut self, key: String, text: String, multiline: bool) {
        plugin_input_set(self.state, key, text, multiline);
    }

    fn remove_plugin_input(&mut self, key: &str) {
        self.state.plugin_inputs.remove(key);
    }

    fn emit_plugin_settings(
        &mut self,
        plugin: &str,
        project: Option<String>,
        settings: Option<Value>,
    ) {
        self.state.pending_workspace_events.push(
            WorkspaceEvent::PluginSettings {
                plugin: plugin.to_owned(),
                project,
                settings,
            },
        );
    }

    fn next_request_id(&mut self) -> String {
        Uuid::new_v4().to_string()
    }
}

/// Single-pass capture of all registered plugin [`ClientSurface`]s.
#[derive(Default, PartialEq)]
pub(crate) struct CapturedClientSurfaces {
    pub(crate) views: BTreeMap<&'static str, Value>,
    pub(crate) slots: BTreeMap<String, MountedNativeSlot>,
}

impl CapturedClientSurfaces {
    pub(crate) fn capture(state: &RuneShellState) -> Self {
        let host = RuneSurfaceHost { state };
        let captured = registry().capture_client_surfaces(&host);
        let mut views = BTreeMap::new();
        let mut slots = BTreeMap::new();
        for (key, output) in captured {
            views.insert(key, output.view);
            for slot in output.slots {
                slots.insert(slot.slot_id.clone(), slot);
            }
        }
        Self { views, slots }
    }

    pub(crate) fn populate_state(&self, map: &mut Map<String, Value>) {
        for (&key, view) in &self.views {
            map.insert(key.to_owned(), view.clone());
        }
    }

    pub(crate) fn has_dedicated_plugin_route(&self) -> bool {
        registry()
            .dedicated_surface_keys()
            .into_iter()
            .any(|key| self.views.contains_key(key))
    }
}

/// Generic mount table for all native slots produced by plugin client surfaces.
#[derive(Default)]
pub(crate) struct ClientSurfaceMounts {
    table: SlotTable<(String, String)>,
}

impl ClientSurfaceMounts {
    pub(crate) fn clear(&mut self) {
        self.table.clear();
    }

    pub(crate) fn sync_mounts(
        &mut self,
        captured: &CapturedClientSurfaces,
    ) -> BTreeMap<String, MountId> {
        self.table.sync_entries(
            captured.slots.iter().map(|(slot_id, mounted)| {
                (
                    slot_id.clone(),
                    (slot_id.clone(), mounted.mount_key.clone()),
                )
            }),
            "client surface native slot",
        )
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        captured: &CapturedClientSurfaces,
        frame: &ContentFrame<'_>,
        child_frame: &ContentFrame<'_>,
    ) -> Option<El> {
        let (slot_id, _) = self.table.get(mount)?;
        let mounted = captured.slots.get(slot_id)?;
        Some(draw_native_slot(&mounted.slot, frame, child_frame))
    }
}

fn draw_native_slot(
    slot: &NativeSlot,
    frame: &ContentFrame<'_>,
    child_frame: &ContentFrame<'_>,
) -> El {
    match slot {
        NativeSlot::Mark {
            call_id,
            tool,
            mark_text,
            kind,
        } => draw_mark_slot(call_id, tool, mark_text, *kind, child_frame.theme),
        NativeSlot::Receipt {
            call_id,
            text,
            has_body,
            expanded,
        } => draw_receipt_slot(
            call_id,
            text,
            *has_body,
            *expanded,
            child_frame.theme,
        ),
        NativeSlot::Diff {
            dom_key,
            label,
            path,
            unified,
            horizontal_scroll,
        } => diff_scroll_box(
            dom_key.clone(),
            label.clone(),
            *horizontal_scroll,
            unified,
            path,
            frame.theme,
        ),
        NativeSlot::ImageBase64 {
            artifact_id,
            title,
            base64,
            error,
        } => draw_image_slot(
            artifact_id,
            title,
            base64.as_deref(),
            error.as_deref(),
            frame.theme,
        ),
        NativeSlot::ReviewPrompt(prompt) => {
            let decision_btn =
                |label: &str, kind: BtnKind, key: &str, action: Value| {
                    pieces::btn(label, kind, BtnSize::Medium, frame.theme)
                        .key(key.to_owned())
                        .on_press(move |state: &mut RuneShellState| {
                            try_dispatch(state, &action);
                        })
                };
            let code = col()
                .key(prompt.body_key.clone())
                .w_full()
                .padding(sp(2.0))
                .fill(frame.theme.well)
                .radius(radius::CARD)
                .border(size::LINE, frame.theme.border)
                .gap(sp(1.0))
                .child(
                    text(prompt.file_label.clone())
                        .font(mono_style(12.0, Weight::SEMIBOLD))
                        .color(frame.theme.muted),
                )
                .child(
                    text(prompt.body.trim_end().to_owned())
                        .font(mono_style(13.0, Weight::NORMAL))
                        .color(frame.theme.text),
                );
            let buttons = row()
                .gap(sp(2.0))
                .child(decision_btn(
                    &prompt.approve_label,
                    BtnKind::Primary,
                    &prompt.approve_key,
                    prompt.approve_action.clone(),
                ))
                .child(decision_btn(
                    &prompt.decline_label,
                    BtnKind::Secondary,
                    &prompt.decline_key,
                    prompt.decline_action.clone(),
                ));
            col()
                .key(prompt.container_key.clone())
                .w_full()
                .padding(sp(3.0))
                .fill(frame.theme.card)
                .radius(radius::CARD)
                .border(size::LINE, frame.theme.border)
                .gap(sp(2.0))
                .child(
                    row()
                        .gap(sp(2.0))
                        .child(
                            text(prompt.title.clone())
                                .font(text_style_weighted(
                                    Type::BODY,
                                    Weight::SEMIBOLD,
                                ))
                                .color(frame.theme.text),
                        )
                        .child(
                            text(prompt.badge.clone())
                                .font(text_style(Type::CAPTION))
                                .color(frame.theme.muted),
                        ),
                )
                .child(code)
                .child(buttons)
        }
    }
}

fn diff_scroll_box(
    key: String,
    label: String,
    focusable: bool,
    diff_text: &str,
    path: &str,
    theme: &Theme,
) -> El {
    let mut box_el = col()
        .key(key)
        .role("region")
        .label(label)
        .w_full()
        .min_w(0.0)
        .max_h(sp(96.0))
        .scroll(Default::default());
    if focusable {
        box_el = box_el.focusable(true).selection_group(true);
    }
    box_el.child(unified_diff(diff_text, Some(path), theme))
}

fn draw_image_slot(
    artifact_id: &str,
    title: &str,
    encoded: Option<&str>,
    error: Option<&str>,
    theme: &Theme,
) -> El {
    let key = format!("tool-artifact-image-{artifact_id}");
    if let Some((width, height, rgba)) = encoded.and_then(decode_image_preview)
    {
        let pixels = Pixels::from_rgba(width, height, rgba);
        el().key(key)
            .role("img")
            .label(format!("Image preview for {title}"))
            .w_full()
            .max_w(320.0)
            .h(160.0)
            .radius(radius::CONTROL)
            .pixels_fit(&pixels, SurfaceFit::Fit)
    } else {
        let caption = if error.is_some() {
            "Image preview unavailable"
        } else {
            "Preview image to view"
        };
        text(caption)
            .key(key)
            .font(text_style(Type::CAPTION))
            .color(theme.dim)
    }
}

fn decode_image_preview(encoded: &str) -> Option<(u32, u32, Vec<u8>)> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&raw))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_WIDTH);
    limits.max_image_height = Some(MAX_IMAGE_HEIGHT);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(THUMBNAIL_W, THUMBNAIL_H)
        .into_rgba8();
    Some((rgba.width(), rgba.height(), rgba.into_raw()))
}

/// Forwards a client dispatch payload to registered plugin client surfaces.
pub(crate) fn try_dispatch(state: &mut RuneShellState, value: &Value) -> bool {
    let Some(kind) = value.get("kind").and_then(Value::as_str) else {
        return false;
    };
    let mut host = RuneActionHost { state };
    registry().dispatch_client_surface(kind, value, &mut host)
}

/// Broadcasts a completed host plugin action to registered plugin client surfaces.
pub(crate) fn notify_plugin_action_finished(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) {
    let event = PluginActionFinished {
        plugin: plugin.to_owned(),
        request: request.to_owned(),
        error: error.map(str::to_owned),
    };
    let mut host = RuneActionHost { state };
    registry().notify_plugin_action_finished(&event, &mut host);
}
