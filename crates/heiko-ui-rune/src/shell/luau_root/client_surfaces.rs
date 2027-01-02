//! Generic host bridge for plugin-owned [`ClientSurface`] projections,
//! native slot mounts, client dispatch, and plugin-action completions
//! (ADR 0089).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_plugin::{
    OwnerId,
    PluginValue,
    agents::apps::read_about,
    client_surface::{
        ChatLine,
        ClientActionHost,
        ClientSurfaceHost,
        MountedNativeSlot,
        NativeSlot,
        OperationId,
        RecentChat,
        SurfaceConnection,
        SurfaceRoute,
        SurfaceRun,
        SurfaceRunSummary,
        display_multiline_capped,
    },
    points::{self, AtCard},
    step::Step,
};
use heiko_ui_state::{
    HostCommand,
    WorkspaceEvent,
    plugins::registry,
    route::Route,
    view::Item,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::Value;

use crate::{
    RuneShellState,
    plugins::contributions_by,
    shell::luau_root::{
        plugin_helpers::{
            emit_plugin_act_with_request,
            merged_plugin_ui,
            plugin_input_set,
            plugin_scope_denied,
        },
        slot_mounts::SlotTable,
    },
};

fn convert_route(route: &Route) -> SurfaceRoute {
    match route {
        Route::Home => SurfaceRoute::Home,
        Route::Issue { .. } | Route::Issues { .. } => SurfaceRoute::Issues,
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
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> Option<SurfaceRun> {
    let run = workspace.selected_client_run()?;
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
        change: state.run_changes.get(&run.id).cloned(),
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
        offline: state.mode.is_remote_offline(),
    })
}

impl ClientSurfaceHost for RuneShellState {
    fn route(&self) -> SurfaceRoute {
        self.with_workspace(|ws| convert_route(ws.route()))
    }

    fn selected_run(&self) -> Option<SurfaceRun> {
        self.with_workspace(|ws| build_surface_run(self, ws))
    }

    fn open_run_owner(&self, id: &RunId) -> Option<OwnerId> {
        self.with_workspace(|ws| {
            let run = ws.synced.runs.iter().find(|run| &run.id == id)?;
            ws.synced.catalog.owner(run.owner)?;
            (!ws.synced.is_closed(id)).then_some(run.owner)
        })
    }

    fn can_go_back(&self) -> bool {
        self.with_workspace(HeadlessWorkspace::can_go_back)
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
            let run = ws.selected_client_run()?;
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

    fn active_owner(&self) -> OwnerId {
        RuneShellState::active_owner(self)
    }

    fn active_owner_data(&self, plugin: &str) -> Option<Value> {
        self.with_workspace(|ws| {
            ws.synced
                .catalog
                .owner(ws.owner)?
                .data
                .0
                .get(plugin)
                .cloned()
        })
    }

    fn active_runs(&self, plugin: &str) -> Vec<SurfaceRunSummary> {
        self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|r| ws.run_in_active_owner(r))
                .map(|run| SurfaceRunSummary {
                    id: run.id.clone(),
                    is_live: run.status.is_live(),
                    state: run.plugin_states.get(plugin).cloned(),
                })
                .collect()
        })
    }

    fn recent_chat(&self, id: &RunId) -> Option<RecentChat> {
        self.with_workspace(|ws| {
            let run = ws.owned_run(id)?;
            if ws.synced.is_closed(id) || run.ending.is_some() {
                return None;
            }
            let mut messages: Vec<_> = run
                .items
                .iter()
                .rev()
                .filter_map(|item| {
                    let (line, text): (fn(String) -> ChatLine, &str) =
                        match item {
                            Item::User(text) => {
                                (ChatLine::Person, read_about(text).0)
                            }
                            Item::Text(text) => (ChatLine::Assistant, text),
                            _ => return None,
                        };
                    (!text.trim().is_empty())
                        .then(|| line(display_multiline_capped(text, 1024)))
                })
                .take(8)
                .collect();
            messages.reverse();
            Some(RecentChat {
                running: run.status.is_live(),
                messages,
            })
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

    fn catalog_plugin_settings(&self, plugin: &str) -> Option<PluginValue> {
        self.with_workspace(|ws| {
            ws.synced.catalog.settings.defaults.get(plugin).cloned()
        })
    }

    fn plugin_input_draft(&self, key: &str) -> Option<&str> {
        self.plugin_inputs.get(key).map(|edit| edit.text.as_str())
    }

    fn manage_available(&self) -> bool {
        !self.phone_preview()
            && !cfg!(any(target_os = "android", target_os = "ios"))
            && self.mode.is_desktop()
    }

    fn agent_repositories(
        &self,
        agent: heiko_ui_plugin::agents::AgentId,
        input: &str,
    ) -> heiko_ui_plugin::client_surface::AgentRepositories {
        use heiko_ui_plugin::client_surface::{
            AgentRepositories,
            AgentRepository,
        };
        self.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let local = catalog
                .registrations()
                .map(|(repo, access)| {
                    AgentRepository::new(
                        agent,
                        &repo.id,
                        &repo.name,
                        access,
                        repo.origin.as_ref().and_then(|origin| origin.github()),
                    )
                })
                .collect();
            AgentRepositories::new(agent, local, &catalog.github_reads, input)
        })
    }

    fn agent_folder_available(&self) -> bool {
        self.agent_folder.is_some()
            && !self.is_compact()
            && super::plugin_helpers::is_desktop_local(self, true)
    }
}

impl ClientActionHost for RuneShellState {
    fn set_agent_repository(
        &mut self,
        change: heiko_ui_plugin::agents::work::RepositoryChange,
    ) {
        self.pending_workspace_events.push(WorkspaceEvent::Command(
            HostCommand::AgentRepository(change),
        ));
    }

    fn open_agent_folder(
        &mut self,
        agent: heiko_ui_plugin::agents::AgentId,
    ) -> bool {
        if self.agent_folder_available()
            && let Some(resolve) = &self.agent_folder
            && let Some(folder) = resolve(agent)
        {
            self.push_desktop_action(crate::DesktopAction::OpenPath(folder));
            return true;
        }
        false
    }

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
        request_id: Option<OperationId>,
    ) {
        emit_plugin_act_with_request(self, plugin, payload, request_id);
    }

    fn go_back(&mut self) {
        self.workspace_back();
    }

    fn navigate_run(&mut self, run_id: RunId) {
        self.navigate_workspace(Route::Run(run_id));
    }

    fn show_step(&mut self, run: &RunId, call: &str) {
        RuneShellState::show_step(self, run, call);
    }

    fn show_thing(&mut self) {
        self.show_half(heiko_ui_state::tabs::TabSize::Thing);
    }

    fn show_session(&mut self) {
        self.show_half(heiko_ui_state::tabs::TabSize::Session);
    }

    fn navigate_owner(&mut self, owner: OwnerId) {
        if self.with_workspace(|ws| ws.synced.catalog.owner(owner).is_some()) {
            self.select_owner(owner);
        } else {
            self.pending_owner = Some((self.route(), owner));
        }
    }

    fn navigate_place(
        &mut self,
        place: &heiko_ui_plugin::agents::apps::Destination,
    ) {
        match super::ui_state::nav::place(self, place) {
            Some(super::ui_state::nav::Place::Owner(owner)) => {
                self.select_owner(owner)
            }
            Some(super::ui_state::nav::Place::Route(route)) => {
                self.navigate_workspace(route)
            }
            None => (),
        }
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

    fn save_document(
        &mut self,
        document: heiko_ui_plugin::client_surface::SaveDocument,
    ) -> Result<(), &'static str> {
        self.documents.queue(document)
    }

    fn set_plugin_input(&mut self, key: String, text: String, secure: bool) {
        plugin_input_set(self, key, text, secure);
    }

    fn remove_plugin_input(&mut self, key: &str) {
        self.plugin_inputs.remove(key);
    }
}

/// Single-pass capture of all registered plugin [`ClientSurface`]s.
#[derive(Default, PartialEq)]
pub(crate) struct CapturedClientSurfaces {
    pub(crate) dedicated: bool,
    pub(crate) views: BTreeMap<&'static str, Value>,
    pub(crate) slots: BTreeMap<String, MountedNativeSlot>,
}

impl CapturedClientSurfaces {
    pub(super) fn capture(
        state: &RuneShellState,
        plugins: &heiko_ui_plugin::Registry,
    ) -> Self {
        let mut captured = Self::default();
        for surface in plugins.client_surfaces() {
            let Some(output) = surface.capture(state) else {
                continue;
            };
            captured.dedicated |= surface.dedicated_plugin_route();
            captured.views.insert(surface.key(), output.view);
            for slot in output.slots {
                captured.slots.insert(slot.slot_id.clone(), slot);
            }
        }
        captured
    }

    pub(crate) fn populate_state(
        &self,
        state: &mut heiko_ui_client::bridge::UiStateSnapshot,
    ) {
        for (&key, view) in &self.views {
            state.insert_domain(key.to_owned(), view.clone());
        }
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
#[cfg(test)]
#[test]
fn native_surfaces_only_see_the_selected_owners_sessions() {
    use heiko_ui_plugin::agents::AgentId;
    use heiko_ui_state::view::RunView;
    let peer = AgentId::allocate().scope();
    let mut state = RuneShellState::new_workspace(1280.);
    let id = RunId("mine".into());
    state.update_workspace(|ws| {
        ws.owner = heiko_ui_plugin::sample::CEO;
        for (name, owner) in
            [("mine", heiko_ui_plugin::sample::CEO), ("other", peer)]
        {
            let mut run = RunView::new(RunId(name.into()), name, "coder", "m");
            run.owner = owner;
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
        ws.owner = peer;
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
