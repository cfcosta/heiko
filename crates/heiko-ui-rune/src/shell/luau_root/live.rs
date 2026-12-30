//! Live Luau root state, frame refresh, plugin reconciliation, and installation.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    activation::{Dispatcher, Effect, Target},
    binding::{MountId, Owner, Registry},
    plan::{NodeKey, VirtualViewport},
};
use heiko_ui_client_luau::root::{Frame, Root};

use super::{
    Input,
    PHONE_DRAWER,
    inbox,
    mounts::{NavigationList, SliceMounts, navigation_lists},
    native_slots,
    overlays,
    plugin_helpers,
    scoped_plugin,
    ui_state::{
        self,
        run::{TRANSCRIPT_LIST_KEY, TranscriptPosition},
    },
    ui_state_usize,
};
use crate::{
    RuneShellState,
    shell::{
        root::{Prepared, Render},
        shortcuts::{Binding as ShortcutBinding, Specification},
    },
};

pub(crate) struct Live {
    pub(super) root: Root,
    pub(super) installation: u64,
    pub(super) input: Option<Input>,
    pub(super) mounts: SliceMounts,
    pub(super) navigation: BTreeMap<&'static str, NavigationList>,
    pub(super) rendered: Option<Rendered>,
    pub(super) failure: Option<String>,
    pub(super) registry: Registry<Target>,
    pub(super) dispatcher: Dispatcher,
    pub(super) shortcut_specs: Result<Vec<Specification>, String>,
    pub(super) overlays: overlays::Stack,
    pub(super) overlay_changed: bool,
    pub(super) viewports: BTreeMap<NodeKey, VirtualViewport>,
    pub(super) viewport_changed: bool,
    pub(super) search_selected: Option<String>,
    pub(super) scoped_mounts: BTreeMap<ScopedMountKey, scoped_plugin::Mounted>,
    pub(super) model_accounts: BTreeMap<&'static str, scoped_plugin::Mounted>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ScopedMountKey {
    Settings,
    SetupProvider,
    InboxPreview,
    PluginDetailsSettings,
    InspectorPanel(String),
}

pub(super) struct Rendered {
    pub(super) owner: Owner,
    pub(super) mount: MountId,
    pub(super) frame: Frame,
    pub(super) overlays: overlays::Stack,
    pub(super) shortcuts: Vec<ShortcutBinding>,
    pub(super) children: BTreeMap<MountId, Arc<()>>,
    pub(super) viewport_epoch: Arc<()>,
}

impl Live {
    pub(super) fn new(root: Root, installation: u64) -> Self {
        let shortcut_specs = Specification::parse(root.shortcuts());
        Self {
            root,
            installation,
            input: None,
            mounts: SliceMounts::default(),
            navigation: navigation_lists(),
            rendered: None,
            failure: None,
            registry: Registry::default(),
            dispatcher: Dispatcher::default(),
            shortcut_specs,
            overlays: overlays::Stack::default(),
            overlay_changed: false,
            viewports: BTreeMap::new(),
            viewport_changed: false,
            search_selected: None,
            scoped_mounts: BTreeMap::new(),
            model_accounts: BTreeMap::new(),
        }
    }

    pub(super) fn into_prepared(self) -> Prepared {
        let client = Arc::new(Mutex::new(self));
        Prepared {
            render: Self::renderer(Arc::clone(&client)),
            client: Some(client),
        }
    }

    fn renderer(live: Arc<Mutex<Self>>) -> Render {
        Arc::new(move |state, frame| {
            let mut current = live.lock().expect("client root");
            if crate::shell::shortcuts::has_overlay(state) {
                current.suspend_overlays();
            }
            let switched_run = state.with_workspace(|ws| {
                ws.route().run()
                    != current
                        .input
                        .as_ref()
                        .and_then(|i| i.selected_run_id.as_ref())
            });
            if switched_run {
                current
                    .viewports
                    .remove(&NodeKey(TRANSCRIPT_LIST_KEY.to_owned()));
                current.scoped_mounts.retain(|k, _| {
                    !matches!(k, ScopedMountKey::InspectorPanel(_))
                });
            }
            let drawer =
                current.overlays.contains(native_slots::inspector::DRAWER);
            let position = current.transcript_position();
            let input = Input::capture(
                heiko_ui_state::plugins::registry(),
                state,
                frame.viewport,
                drawer,
                position,
            );
            let _ = current.refresh(state, input);
            current.draw(state, frame, &live)
        })
    }

    pub(super) fn refresh(
        &mut self,
        state: &RuneShellState,
        input: Input,
    ) -> Result<(), String> {
        if !self.overlay_changed
            && !self.viewport_changed
            && self.input.as_ref() == Some(&input)
        {
            return Ok(());
        }
        if let Some(previous) = &self.input {
            let changed_owner =
                previous.ui_state.owner.id != input.ui_state.owner.id;
            if changed_owner || previous.ui_state.route != input.ui_state.route
            {
                self.suspend_overlays();
                self.viewports.retain(|key, _| {
                    !changed_owner
                        && self.navigation.contains_key(key.0.as_str())
                });
            }
            if changed_owner {
                self.navigation = navigation_lists();
                self.expire_frame();
            }
        }
        let result = self.replace(&input);
        if result.is_err() {
            self.overlays.clear();
            self.expire_frame();
        }
        self.input = Some(input);
        self.reconcile_native_plugins(state);
        self.overlay_changed = false;
        self.viewport_changed = false;
        self.failure = result.as_ref().err().cloned();
        result
    }

    pub(super) fn suspend_overlays(&mut self) {
        if self.overlays.top().is_some() {
            self.overlays.clear();
            self.overlay_changed = true;
        }
    }

    pub(super) fn clear_ephemeral_plugins(&mut self) {
        self.scoped_mounts
            .retain(|k, _| matches!(k, ScopedMountKey::Settings));
    }

    pub(super) fn expire_frame(&mut self) {
        self.scoped_mounts.clear();
        self.mounts.clear_ephemeral();
        self.model_accounts.clear();
        self.viewports.clear();
        if let Some(current) = self.rendered.take() {
            self.registry.unmount(current.mount);
        }
    }

    pub(super) fn has_native_slot(&self, slot: &'static str) -> bool {
        self.rendered.as_ref().is_some_and(|rendered| {
            self.mounts.native.contains_any(&rendered.frame, &[slot])
        })
    }

    fn reconcile_native_plugins(&mut self, state: &RuneShellState) {
        let input = self.input.as_ref();
        let inst = self.installation;
        let has_settings = self.has_native_slot(native_slots::settings::SLOT);
        plugin_helpers::reconcile_scoped_mount(
            &mut self.scoped_mounts,
            ScopedMountKey::Settings,
            has_settings,
            input
                .and_then(|i| i.settings_slot.as_ref())
                .map(native_slots::settings::Page::mount_spec),
            state,
            inst,
        );
        if self.has_native_slot(ui_state::models::models_page::ACCOUNTS)
            && let Some(accounts) =
                input.and_then(|i| i.models.accounts.as_ref())
        {
            accounts.reconcile(state, inst, &mut self.model_accounts);
        } else {
            self.model_accounts.clear();
        }
        let has_setup = self.has_native_slot(native_slots::setup::SLOT);
        plugin_helpers::reconcile_scoped_mount(
            &mut self.scoped_mounts,
            ScopedMountKey::SetupProvider,
            has_setup,
            input
                .and_then(|i| i.setup_provider_slot.as_ref())
                .and_then(native_slots::setup::SetupProviderSlot::mount_spec),
            state,
            inst,
        );
        let has_inbox = self.has_native_slot(native_slots::inbox::BODY);
        plugin_helpers::reconcile_scoped_mount(
            &mut self.scoped_mounts,
            ScopedMountKey::InboxPreview,
            has_inbox,
            input
                .and_then(|i| i.inbox_preview_slot.as_ref())
                .and_then(inbox::InboxPreview::mount_spec),
            state,
            inst,
        );
        let has_plugin_details = self.has_native_slot(
            native_slots::plugin_details::PLUGIN_DETAILS_SETTINGS_SLOT,
        );
        plugin_helpers::reconcile_scoped_mount(
            &mut self.scoped_mounts,
            ScopedMountKey::PluginDetailsSettings,
            has_plugin_details,
            input.and_then(|i| i.plugin_details_settings.as_ref()).map(
                native_slots::plugin_details::PluginDetailsSettingsSlot::mount_spec,
            ),
            state,
            inst,
        );
        let has_inspector =
            self.has_native_slot(native_slots::inspector::PANEL_SLOT);
        let drawer_open =
            self.overlays.contains(native_slots::inspector::DRAWER);
        let active_panel = input
            .and_then(|i| i.inspector_slot.as_ref())
            .and_then(|insp| insp.active_panel_spec(drawer_open))
            .filter(|_| has_inspector);
        let active_key = active_panel
            .as_ref()
            .map(|(id, _)| ScopedMountKey::InspectorPanel((*id).to_owned()));
        self.scoped_mounts.retain(|k, _| {
            !matches!(k, ScopedMountKey::InspectorPanel(_))
                || active_key.as_ref() == Some(k)
        });
        if let (Some(key), Some((_, spec))) = (active_key, active_panel) {
            plugin_helpers::reconcile_scoped_mount(
                &mut self.scoped_mounts,
                key,
                true,
                Some(spec),
                state,
                inst,
            );
        }
        let rendered_mounts: BTreeSet<MountId> = self
            .rendered
            .as_ref()
            .map(|rendered| rendered.frame.children.values().copied().collect())
            .unwrap_or_default();
        self.mounts.transcript_text.reconcile_plugins(
            state,
            inst,
            input.and_then(|i| i.transcript.as_ref().map(|n| &n.text)),
            &rendered_mounts,
        );
        if let Some(tools) =
            input.and_then(|i| i.transcript.as_ref().map(|n| &n.tools))
        {
            tools.reconcile(
                state,
                inst,
                &mut self.mounts.transcript_tools,
                &rendered_mounts,
            );
        } else {
            self.mounts.transcript_tools.clear();
        }
    }

    fn replace(&mut self, input: &Input) -> Result<(), String> {
        let mut props = input.window_props();
        let previous_search =
            self.input.as_ref().and_then(|input| input.search.as_ref());
        if input.search.as_ref().zip(previous_search).is_none_or(
            |(next, previous)| next.view.revision != previous.view.revision,
        ) {
            self.search_selected = None;
        }
        if let Some(selected) = &self.search_selected
            && let Some(view) = &mut props.state.to_mut().search
        {
            view.selected = Some(selected.clone());
        }
        if input.ui_state.contains_domain("phone_navigation") {
            let drawer_open = self.overlays.contains(PHONE_DRAWER);
            let ui_state = props.state.to_mut();
            if let Some(phone) = ui_state.domain_mut("phone_navigation") {
                phone["drawer_open"] = serde_json::Value::Bool(drawer_open);
            }
        }
        let mounts = input.mounts(&mut self.mounts);
        let frame = self
            .root
            .render_window(&props, &mounts, &self.viewports)
            .map_err(|error| error.safe_summary())?;
        self.install(input, frame)
    }

    fn install(&mut self, input: &Input, frame: Frame) -> Result<(), String> {
        if (input.ui_state.contains_key("pair_flow")
            && !self.mounts.native.contains_any(
                &frame,
                &[native_slots::widgets::PAIR_FLOW_CONTROLS_SLOT],
            )
            && !frame.targets.values().any(|effect| {
                matches!(
                    effect,
                    Effect::Dispatch(value)
                        if value
                            .get("kind")
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(|k| k.starts_with("pair_flow_"))
                )
            }))
            || (matches!(
                input.ui_state.route,
                heiko_ui_client::route::Route::Setup { .. }
            ) && frame.body.is_some())
        {
            return Err(format!(
                "{} · setup, pairing, models, and repository routes cannot fall back to the legacy body",
                self.root.validation_summary(),
            ));
        }
        let shortcut_failure =
            |error| format!("{} · {error}", self.root.validation_summary());
        let specs = self
            .shortcut_specs
            .as_ref()
            .map_err(|error| shortcut_failure(error.clone()))?;
        let selected =
            Specification::select(specs, &frame).map_err(shortcut_failure)?;
        let id = self.root.identity();
        let owner = Owner {
            window: self.installation,
            surface: "window".to_owned(),
            package: id.package.clone(),
            contribution: id.contribution.clone(),
            workspace: Some(input.ui_state.owner.id),
        };
        self.overlays.reconcile(&frame);
        let visible = self.overlays.visible(&frame);
        let mount = match &self.rendered {
            Some(current)
                if current.overlays == self.overlays
                    && current.frame.search.is_some()
                        == frame.search.is_some()
                    && !self.overlay_changed =>
            {
                current.mount
            }
            _ => self
                .registry
                .mount(owner.clone())
                .map_err(|_| self.root.validation_summary())?,
        };
        let controls = frame
            .base_controls
            .iter()
            .chain(visible.flat_map(|(_, overlay, _)| &overlay.controls))
            .chain(frame.search.iter().flat_map(|search| &search.controls));
        self.registry
            .paint_at_revision(
                mount,
                controls.map(|key| {
                    (
                        key.clone(),
                        Target::Direct(frame.targets[key].clone()),
                        frame.row_revisions.get(key).map(String::as_str),
                    )
                }),
            )
            .map_err(|_| self.root.validation_summary())?;
        let exposed = self.overlays.exposed(&frame);
        let shortcuts = selected
            .into_iter()
            .filter(|(_, control)| exposed.contains(control))
            .filter_map(|(chord, control)| {
                let handle = self.registry.handle(mount, control)?;
                Some(ShortcutBinding {
                    chord,
                    control: control.key.0.clone(),
                    handle,
                })
            })
            .collect();
        let children = frame
            .children
            .values()
            .map(|mount| {
                let placement = self
                    .rendered
                    .as_ref()
                    .and_then(|previous| previous.children.get(mount))
                    .cloned()
                    .unwrap_or_else(|| Arc::new(()));
                (*mount, placement)
            })
            .collect();
        let mut lists = frame.plan.virtual_lists();
        for overlay in frame.overlays.values() {
            lists.extend(overlay.plan.virtual_lists());
        }
        // The sidebar's viewport also supplies its anchor after compact mode
        // removes the list from the plan.
        self.viewports.retain(|key, _| {
            self.navigation.contains_key(key.0.as_str()) || lists.contains(key)
        });
        if let Some(selected) = frame
            .search
            .as_ref()
            .and_then(|search| search.selected.as_ref())
        {
            self.search_selected = Some(selected.clone());
        }
        if let Some(previous) = &self.rendered
            && previous.mount != mount
        {
            self.registry.unmount(previous.mount);
        }
        self.rendered = Some(Rendered {
            owner,
            mount,
            frame,
            overlays: self.overlays.clone(),
            shortcuts,
            children,
            viewport_epoch: Arc::new(()),
        });
        Ok(())
    }

    // Compare the viewport to the count that produced it. Appends must keep
    // an existing reader in place, and a reader at the end following replies.
    fn transcript_position(&self) -> TranscriptPosition {
        let key = NodeKey(TRANSCRIPT_LIST_KEY.to_owned());
        match (
            self.viewports.get(&key),
            ui_state_usize(self.input.as_ref(), "transcript_page", "count"),
        ) {
            (Some(view), Some(count)) if view.end_exclusive < count => {
                TranscriptPosition::Reading { first: view.start }
            }
            _ => TranscriptPosition::Tail,
        }
    }
}
