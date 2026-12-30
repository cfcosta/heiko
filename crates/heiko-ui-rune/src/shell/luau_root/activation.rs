//! Control activation, keyboard shortcuts, search palette, and overlay dismissal.

use heiko_ui_client::{
    activation::{Effect, Event, Source, Target},
    binding::{Handle, LocalControl, MountId, Owner},
    bridge::search as search_contract,
    plan::NodeKey,
};
use heiko_ui_tree_rune::client::control_id;
use rune::{Key, Tx};

use super::{
    Live,
    sync_account_trackers,
    ui_dispatch,
    ui_state::run::TRANSCRIPT_LIST_KEY,
};
use crate::{
    RuneShellState,
    shell::{root::ActiveRoot, search},
};

impl Live {
    pub(super) fn shortcut_for(&self, handle: Handle) -> Option<String> {
        if self.failure.is_some() {
            return None;
        }
        let bindings = &self.rendered.as_ref()?.shortcuts;
        let hints = bindings
            .iter()
            .filter(|item| item.handle == handle)
            .map(|item| item.chord.label())
            .collect::<Vec<_>>();
        (!hints.is_empty()).then(|| hints.join(", "))
    }

    pub(crate) fn shortcut_labels(&self) -> Vec<(String, String)> {
        if self.failure.is_some() {
            return Vec::new();
        }
        self.rendered
            .as_ref()
            .into_iter()
            .flat_map(|rendered| &rendered.shortcuts)
            .map(|binding| (binding.control.clone(), binding.chord.label()))
            .collect()
    }

    pub(crate) fn shortcut(
        &mut self,
        state: &mut RuneShellState,
        event: &rune::KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        let matches = |chord: &rune::Chord| chord.matches_tx(event, tx);
        if self
            .shortcut_specs
            .as_ref()
            .is_ok_and(|specs| specs.iter().any(|spec| matches(&spec.chord)))
        {
            if !tx.key_repeat()
                && self.failure.is_none()
                && self.input.as_ref().is_some_and(|input| {
                    state.with_workspace(|workspace| {
                        heiko_ui_client::route::Route::from(workspace.route())
                            == input.ui_state.route
                    })
                })
                && let Some(handle) = self
                    .rendered
                    .as_ref()
                    .into_iter()
                    .flat_map(|rendered| &rendered.shortcuts)
                    .find(|binding| matches(&binding.chord))
                    .map(|binding| binding.handle)
            {
                self.activate_control(
                    state,
                    handle,
                    Source::Keyboard,
                    Some(tx),
                );
            }
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    pub(super) fn press(&mut self, state: &mut RuneShellState, handle: Handle) {
        self.activate(state, handle, Source::Pointer);
    }

    pub(super) fn press_with_tx(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        tx: &mut Tx,
    ) {
        self.activate_control(state, handle, Source::Pointer, Some(tx));
    }

    pub(super) fn search_control(&self, id: &str) -> Option<&LocalControl> {
        let current = self.rendered.as_ref()?;
        let mut controls = current
            .frame
            .search
            .as_ref()?
            .controls
            .iter()
            .filter(|control| match current.frame.targets.get(*control) {
                Some(Effect::Search(search_contract::Binding {
                    action: search_contract::Action::Open { row },
                    ..
                })) => row == id,
                _ => false,
            });
        let control = controls.next()?;
        controls.next().is_none().then_some(control)
    }

    fn search_live(&self, state: &RuneShellState, mount: MountId) -> bool {
        self.activation_context(state)
            && state.overlay.is_search()
            && self.rendered.as_ref().is_some_and(|current| {
                current.mount == mount && current.frame.search.is_some()
            })
            && self
                .input
                .as_ref()
                .and_then(|input| input.search.as_ref())
                .is_some_and(|search| {
                    search.view.revision == state.search_revision.to_string()
                })
    }

    pub(crate) fn step_search(
        &mut self,
        state: &RuneShellState,
        mount: MountId,
        key: &Key,
        tx: &mut Tx,
    ) {
        if !self.search_live(state, mount) {
            return;
        }
        let Some(palette) = self
            .rendered
            .as_ref()
            .and_then(|current| current.frame.search.as_ref())
        else {
            return;
        };
        let next = match key {
            Key::Up => palette.previous.as_ref(),
            Key::Down => palette.next.as_ref(),
            _ => None,
        };
        if let Some(next) = next
            && self.search_selected.as_ref() != Some(next)
        {
            self.search_selected = Some(next.clone());
            self.viewport_changed = true;
            if let Some(control) = self.search_control(next)
                && let Some(key) = self.registry.control_key(mount, control)
            {
                tx.scroll_into_view_in("search-results", control_id(&key));
            }
            tx.instant();
        }
    }

    pub(crate) fn submit_search(
        &mut self,
        state: &mut RuneShellState,
        mount: MountId,
        tx: &mut Tx,
    ) {
        if let Some(id) = self
            .rendered
            .as_ref()
            .and_then(|current| current.frame.search.as_ref())
            .and_then(|search| search.selected.as_deref())
            && self.search_live(state, mount)
            && let Some(control) = self.search_control(id)
            && let Some(handle) = self.registry.handle(mount, control)
        {
            self.activate_search(state, handle, Source::Keyboard, tx);
        }
    }

    pub(super) fn activate_search(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
        tx: &mut Tx,
    ) {
        let Some(current) = &self.rendered else {
            return;
        };
        if !self.search_live(state, current.mount)
            || !current.frame.search.as_ref().is_some_and(|search| {
                search.controls.iter().any(|control| {
                    self.registry.handle(current.mount, control) == Some(handle)
                })
            })
        {
            return;
        }
        let Some(Target::Direct(resolved_effect)) =
            self.registry.resolve(&current.owner, handle)
        else {
            return;
        };
        let Some(snapshot) =
            self.input.as_ref().and_then(|input| input.search.as_ref())
        else {
            return;
        };
        let Effect::Search(binding) = resolved_effect else {
            return;
        };
        let layout = state.layout();
        let Some(latest) = search::Snapshot::capture(state, layout) else {
            return;
        };
        let Some(target) = snapshot.resolve(binding, &latest) else {
            return;
        };
        if self
            .dispatcher
            .activate(
                &self.registry,
                &current.owner,
                &Event::capture(handle, source),
                |effect| effect == resolved_effect,
                |_| unreachable!("search uses direct bindings"),
            )
            .is_ok()
        {
            if let Some(target) = target {
                target.activate(state, tx);
            } else {
                state.apply(crate::ShellAction::CloseSearch);
            }
        }
    }

    fn activate_direct(
        &mut self,
        owner: &Owner,
        event: &Event,
        expected: &Effect,
    ) -> bool {
        self.dispatcher
            .activate(
                &self.registry,
                owner,
                event,
                |candidate| candidate == expected,
                |_| unreachable!("client control uses direct bindings"),
            )
            .is_ok()
    }

    #[cfg(test)]
    pub(super) fn activate(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
    ) {
        self.activate_control(state, handle, source, None);
    }

    fn activate_control(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
        tx: Option<&mut Tx>,
    ) {
        if !self.activation_allowed(state) {
            return;
        }
        let Some(current) = &self.rendered else {
            return;
        };
        let exposed = current.overlays.exposed(&current.frame);
        if !exposed
            .iter()
            .any(|key| self.registry.handle(current.mount, key) == Some(handle))
        {
            return;
        }
        let event = Event::capture(handle, source);
        let Some(Target::Direct(effect)) =
            self.registry.resolve(&current.owner, handle)
        else {
            return;
        };
        let effect = effect.clone();
        let owner = current.owner.clone();
        match &effect {
            Effect::OpenOverlay(id) => {
                let opened_from = current
                    .frame
                    .overlays
                    .get(id)
                    .and_then(|overlay| {
                        overlay.anchors().find(|anchor| {
                            self.registry.handle(current.mount, anchor)
                                == Some(handle)
                                && current.overlays.can_open_from(
                                    &current.frame,
                                    id,
                                    anchor,
                                )
                        })
                    })
                    .cloned();
                if let Some(anchor) = opened_from
                    && self.activate_direct(&owner, &event, &effect)
                {
                    let overlay = &self
                        .rendered
                        .as_ref()
                        .expect("rendered frame")
                        .frame
                        .overlays[id];
                    self.overlays.open(id.clone(), overlay, anchor);
                    self.overlay_changed = true;
                }
                return;
            }
            Effect::DismissOverlay(id) => {
                if current.overlays.top() == Some(id)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    self.close_top();
                }
                return;
            }
            Effect::Dispatch(value) => {
                if self.activate_direct(&owner, &event, &effect) {
                    let effects = ui_dispatch::apply(state, value.clone());
                    if let Some(tx) = tx {
                        crate::effect::apply_rune_effects(effects, tx);
                    }
                    sync_account_trackers(state);
                    if std::mem::take(&mut state.transcript_jump_to_latest) {
                        self.viewports
                            .remove(&NodeKey(TRANSCRIPT_LIST_KEY.to_owned()));
                        self.viewport_changed = true;
                    }
                }
                return;
            }
            _ => {}
        }
        if self.input.as_ref().is_some_and(|input| {
            input.ui_state.contains_key("setup")
                || input.ui_state.contains_key("pair_flow")
        }) {
            return;
        }
        if let Some(effect) = self.registry.resolve(&owner, handle).cloned() {
            let Target::Direct(effect) = effect else {
                return;
            };
            if self.activate_direct(&owner, &event, &effect) {
                apply_navigation_effect(state, &effect);
            }
        }
        sync_account_trackers(state);
    }

    pub(super) fn activation_allowed(&self, state: &RuneShellState) -> bool {
        self.activation_context(state)
            && !crate::shell::shortcuts::has_overlay(state)
    }

    fn activation_context(&self, state: &RuneShellState) -> bool {
        !self.overlay_changed
            && matches!(&state.window_root, ActiveRoot::Installed { installation, .. } if *installation == self.installation)
            && self.input.as_ref().is_some_and(|input| {
                state.with_workspace(|workspace| {
                    heiko_ui_client::route::Route::from(workspace.route())
                        == input.ui_state.route
                        && input.ui_state.owner.id == workspace.owner
                })
            })
    }

    pub(super) fn dismiss(
        &mut self,
        state: &mut RuneShellState,
        mount: MountId,
        id: &NodeKey,
    ) -> bool {
        if !self.activation_allowed(state)
            || self
                .rendered
                .as_ref()
                .is_none_or(|current| current.mount != mount)
            || self.overlays.top() != Some(id)
        {
            return false;
        }
        self.close_top();
        true
    }

    pub(super) fn close_top(&mut self) {
        self.overlays.pop();
        self.overlay_changed = true;
    }
}

fn apply_navigation_effect(state: &mut RuneShellState, effect: &Effect) {
    match effect {
        Effect::Navigate(route) => ui_dispatch::navigate(state, route.clone()),
        Effect::Back => {
            state.workspace_back();
        }
        Effect::SelectOwner(owner) => state.select_owner(*owner),
        Effect::SwitchTab(tab) => state.switch_workspace_tab(*tab),
        _ => {}
    }
}
