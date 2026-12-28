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
    plugins::contributions_by,
    shell::luau_root::{
        plugin_helpers::{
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

fn build_surface_run(workspace: &HeadlessWorkspace) -> Option<SurfaceRun> {
    let run = workspace.selected_client_run().run()?;
    let tool_cards = run
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Tool(card) => Some((**card).clone()),
            _ => None,
        })
        .collect();
    Some(SurfaceRun {
        id: run.id.clone(),
        is_live: run.status.is_live(),
        checkout: run
            .checkout
            .as_ref()
            .map(|id| workspace.synced.catalog.checkout_name(id).to_owned()),
        tool_cards,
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

impl ClientSurfaceHost for RuneShellState {
    fn route(&self) -> SurfaceRoute {
        self.with_workspace(|ws| convert_route(ws.route()))
    }

    fn selected_run(&self) -> Option<SurfaceRun> {
        self.with_workspace(build_surface_run)
    }

    fn is_card_expanded(&self, run_id: &RunId, call_id: &str) -> bool {
        self.expanded_cards
            .contains(&(run_id.0.to_string(), call_id.to_owned()))
    }

    fn local_ui_raw(&self, namespace: &str, key: &str) -> Option<Value> {
        self.local_plugin_ui
            .get(namespace)
            .and_then(|ns| ns.get(key))
            .cloned()
    }

    fn merged_plugin_ui(&self, plugin: &str) -> BTreeMap<String, Value> {
        self.with_workspace(|ws| merged_plugin_ui(self, ws, plugin))
    }

    fn step_contribution(&self, call_id: &str) -> Option<Step> {
        let at = self.with_workspace(|ws| {
            let run = ws.selected_client_run().run()?;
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
        contributions_by(self, points::CARD, &at)
            .into_iter()
            .next()
            .map(|(_, step)| step)
    }

    fn active_project_id(&self) -> Option<String> {
        self.with_workspace(|ws| Some(ws.project.to_string()))
    }

    fn project_row(&self, project_id: &str) -> Option<Project> {
        self.with_workspace(|ws| {
            ws.synced
                .catalog
                .listed_projects()
                .find(|row| row.id.to_string() == project_id)
                .cloned()
        })
    }

    fn active_runs(&self, plugin: &str) -> Vec<SurfaceRunSummary> {
        self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|r| ws.run_in_active_project(r))
                .map(|run| SurfaceRunSummary {
                    id: run.id.clone(),
                    is_live: run.status.is_live(),
                    state: run.plugin_states.get(plugin).cloned(),
                })
                .collect()
        })
    }

    fn connection(&self) -> SurfaceConnection {
        read_connection(self)
    }

    fn plugin_scope_denied(&self, plugin: &str) -> bool {
        self.with_workspace(|ws| plugin_scope_denied(self, ws, plugin))
    }

    fn catalog_plugin_data(&self, plugin: &str) -> Option<PluginValue> {
        self.with_workspace(|ws| {
            ws.synced.catalog.plugin_data.get(plugin).cloned()
        })
    }

    fn catalog_plugin_settings(
        &self,
        plugin: &str,
        project: Option<&str>,
    ) -> Option<PluginValue> {
        self.with_workspace(|ws| {
            ws.synced.catalog.settings_in(plugin, project).cloned()
        })
    }

    fn plugin_input_text(&self, key: &str) -> String {
        plugin_input_text(self, key)
    }

    fn manage_available(&self) -> bool {
        !self.phone_preview
            && !cfg!(any(target_os = "android", target_os = "ios"))
            && self.remote_connection().is_none()
    }
}

impl ClientActionHost for RuneShellState {
    fn toggle_card(&mut self, run_id: &RunId, call_id: &str) {
        self.toggle_card(&run_id.0, call_id);
    }

    fn local_ui_set_raw(
        &mut self,
        namespace: &'static str,
        key: &str,
        value: Value,
    ) {
        self.local_plugin_ui
            .entry(namespace)
            .or_default()
            .insert(key.to_owned(), value);
    }

    fn local_ui_remove(&mut self, namespace: &'static str, key: &str) {
        if let Some(ns) = self.local_plugin_ui.get_mut(namespace) {
            ns.remove(key);
        }
    }

    fn set_plugin_ui(&mut self, plugin: &str, key: &str, value: Option<Value>) {
        let now = heiko_ui_state::class_a::now_nanos();
        self.update_workspace(|ws| {
            (
                (),
                vec![ws.set_plugin_ui(plugin, key.to_owned(), value, now)],
            )
        });
    }

    fn emit_plugin_act_with_request(
        &mut self,
        plugin: &str,
        payload: Value,
        request_id: Option<String>,
    ) {
        emit_plugin_act_with_request(self, plugin, payload, request_id);
    }

    fn navigate_run(&mut self, run_id: RunId) {
        self.navigate_workspace(Route::Run(run_id));
    }

    fn navigate_plugin(
        &mut self,
        plugin: &str,
        page: &str,
        params: BTreeMap<String, String>,
    ) {
        self.navigate_workspace(Route::Plugin {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            params,
        });
    }

    fn set_plugin_input(&mut self, key: String, text: String, secure: bool) {
        plugin_input_set(self, key, text, secure);
    }

    fn remove_plugin_input(&mut self, key: &str) {
        self.plugin_inputs.remove(key);
    }

    fn emit_plugin_settings(
        &mut self,
        plugin: &str,
        project: Option<String>,
        settings: Option<Value>,
    ) {
        self.pending_workspace_events
            .push(WorkspaceEvent::PluginSettings {
                plugin: plugin.to_owned(),
                project,
                settings,
            });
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
        let captured = registry().capture_client_surfaces(state);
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
    registry().dispatch_client_surface(kind, value, state)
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
    registry().notify_plugin_action_finished(&event, state);
}

#[cfg(test)]
#[test]
fn native_surfaces_only_see_the_selected_owners_sessions() {
    use heiko_ui_plugin::{OwnerId, agents::AgentId};
    use heiko_ui_state::view::RunView;
    let peer = AgentId::allocate().scope();
    let mut state = RuneShellState::new_workspace(1280.);
    let id = RunId("mine".into());
    state.update_workspace(|ws| {
        for (name, owner) in [("mine", OwnerId::Personal), ("other", peer)] {
            let mut run = RunView::new(RunId(name.into()), name, "coder", "m");
            run.project = owner;
            run.plugin_states.insert(
                "test".into(),
                PluginValue::from_json(serde_json::json!(name)),
            );
            ws.synced.runs.push(run);
        }
        ((), Vec::new())
    });
    state.navigate_workspace(Route::Run(id.clone()));
    assert_eq!(state.active_run().unwrap().id, id);
    // Force a stale route while the active owner changes.
    state.update_workspace(|ws| {
        ws.project = peer;
        ((), Vec::new())
    });
    assert!(state.selected_run().is_none());
    let rows = state.active_runs("test");
    assert_eq!(rows.len(), 1);
    assert_eq!(&*rows[0].id.0, "other");
    assert_eq!(
        rows[0].state.as_ref().unwrap().json(),
        &serde_json::json!("other")
    );
    assert!(state.active_runs("unknown")[0].state.is_none());
}
