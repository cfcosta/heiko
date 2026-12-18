//! Generic host bridge for plugin-owned [`ClientSurface`] projections,
//! native slot mounts, client dispatch, and plugin-action completions
//! (ADR 0089).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_plugin::{
    PluginValue,
    Project,
    client_surface::{
        ClientActionHost,
        ClientSurfaceHost,
        FetchedTreeState,
        MountedNativeSlot,
        NativeSlot,
        PluginActionFinished,
        SurfaceConnection,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
    },
    points::{self, AtCard},
    step::Step,
};
use heiko_ui_state::{
    WorkspaceEvent,
    plugins::registry,
    route::Route,
    view::Item,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::Value;
use uuid::Uuid;

use crate::{
    RuneShellState,
    format::resolve_run_repository_names,
    plugins::{contributions_by, is_plugin_disabled},
    shell::luau_root::{
        plugin_helpers::{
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
            Item::Tool(card) => tool_cards.push((**card).clone()),
            Item::Landed(card) => landed_cards.push(card.clone()),
            _ => {}
        }
    }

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
        repo_landings: run.landings.clone(),
        plugin_states: run.plugin_states.clone(),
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

    fn project_row(&self, project_id: &str) -> Option<Project> {
        self.state.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed_projects()
                .find(|row| row.id.as_str() == project_id)
                .cloned()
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
                    plugin_states: run.plugin_states.clone(),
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

    fn catalog_plugin_data(&self, plugin: &str) -> Option<PluginValue> {
        self.state.with_workspace(|ws| {
            ws.synced.catalog.plugin_data.get(plugin).cloned()
        })
    }

    fn catalog_plugin_settings(
        &self,
        plugin: &str,
        project: Option<&str>,
    ) -> Option<PluginValue> {
        self.state.with_workspace(|ws| {
            ws.synced.catalog.settings_in(plugin, project).cloned()
        })
    }

    fn catalog_projects(&self) -> Vec<Project> {
        self.state
            .with_workspace(|ws| ws.synced.catalog.projects.clone())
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

    fn project_row(&self, project_id: &str) -> Option<Project> {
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

    fn catalog_plugin_data(&self, plugin: &str) -> Option<PluginValue> {
        RuneSurfaceHost { state: self.state }.catalog_plugin_data(plugin)
    }

    fn catalog_plugin_settings(
        &self,
        plugin: &str,
        project: Option<&str>,
    ) -> Option<PluginValue> {
        RuneSurfaceHost { state: self.state }
            .catalog_plugin_settings(plugin, project)
    }

    fn catalog_projects(&self) -> Vec<Project> {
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

    pub(crate) fn populate_state(
        &self,
        state: &mut heiko_ui_client::bridge::UiStateSnapshot,
    ) {
        for (&key, view) in &self.views {
            state.insert_domain(key.to_owned(), view.clone());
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

    pub(crate) fn mounted_slot<'a>(
        &self,
        mount: MountId,
        captured: &'a CapturedClientSurfaces,
    ) -> Option<&'a NativeSlot> {
        let (slot_id, _) = self.table.get(mount)?;
        Some(&captured.slots.get(slot_id)?.slot)
    }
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
