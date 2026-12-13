//! Owns stateful row editors under the current project page and route.

use std::{collections::BTreeMap, rc::Rc, sync::Arc};

use heiko_ui_client::{
    RecordId,
    activation::{Effect, Event, Source},
    binding::{ControlKey, LocalControl, MountId},
    operation::{OperationId, Outcome, SubmittedFields},
    plan::NodeKey,
    read::Page,
};
use heiko_ui_client_luau::{
    Cancellation,
    component::actions::ActionError,
    list_page::EditorInstance,
};
use heiko_ui_tree_rune::client::{Draw, control_id};
use rune::{El, col, text};

use super::{
    BtnKind,
    BtnSize,
    Handle,
    Live,
    Mounted,
    Palette,
    RuneShellState,
    Theme,
    pieces,
    refreshing,
};

type Permits = Rc<dyn Fn(&RuneShellState) -> bool>;

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    editor: String,
    record: RecordId,
}

impl Key {
    fn control(&self, page: &Mounted) -> String {
        control_id(&ControlKey {
            owner: page.owner.clone(),
            local: LocalControl {
                entity: Some(self.record.clone()),
                key: NodeKey(format!("row-editor:{}", self.editor)),
            },
        })
    }
}

enum Instance {
    Mounted(Box<EditorInstance>),
    Failed(String),
}

impl Instance {
    fn mount(&self) -> Option<MountId> {
        match self {
            Self::Mounted(instance) => Some(instance.action.id()),
            Self::Failed(_) => None,
        }
    }
}

#[derive(Default)]
pub(super) struct Editors {
    rows: Option<Arc<Page>>,
    generation: Arc<()>,
    instances: BTreeMap<Key, Instance>,
    submissions: BTreeMap<OperationId, (Key, MountId)>,
}

impl Live {
    pub(super) fn update_editors(&mut self, rows: Option<&Page>) {
        if rows == self.editors.rows.as_deref() {
            return;
        }
        if let Some(page) = rows {
            let mut retired = Vec::new();
            for key in self.editors.instances.keys() {
                if !page.rows().iter().any(|row| row.reference.id == key.record)
                {
                    retired.push(key.clone());
                }
            }
            for key in retired {
                self.unmount_editor(&key);
            }
        } else {
            self.unmount_editors();
        }
        self.editors.rows = rows.map(|page| Arc::new(page.clone()));
    }

    pub(super) fn unmount_editors(&mut self) {
        for (_, instance) in std::mem::take(&mut self.editors.instances) {
            if let Some(mount) = instance.mount() {
                self.bindings.unmount(mount);
            }
        }
        self.editors.submissions.clear();
        self.editors.generation = Arc::new(());
    }

    fn unmount_editor(&mut self, key: &Key) {
        if let Some(instance) = self.editors.instances.remove(key)
            && let Some(mount) = instance.mount()
        {
            self.bindings.unmount(mount);
            self.editors
                .submissions
                .retain(|_, (_, owner)| *owner != mount);
        }
    }

    fn fail_editor(&mut self, key: Key, error: ActionError) {
        self.unmount_editor(&key);
        let message = match error {
            ActionError::Component(error) => error.safe_summary(),
            _ => "The row editor could not be opened".to_owned(),
        };
        self.editors
            .instances
            .insert(key, Instance::Failed(message));
    }

    pub(super) fn deliver_editor(
        &mut self,
        id: OperationId,
        outcome: &Outcome,
    ) {
        if let Some((key, mount)) = self.editors.submissions.remove(&id)
            && let Some(Instance::Mounted(instance)) =
                self.editors.instances.get_mut(&key)
            && instance.action.id() == mount
            && let Err(error) = instance.action.deliver(
                &mut self.bindings,
                &mut self.dispatcher,
                id,
                outcome,
                &instance.inputs,
                &Cancellation::default(),
            )
        {
            self.fail_editor(key, error);
        }
    }
}

impl Mounted {
    pub(super) fn hide_editors(
        &self,
        route: &super::Route,
        project: Option<&str>,
    ) {
        if self.source.editors().is_empty() {
            return;
        }
        let address = self.address();
        if !matches!(route, super::Route::Plugin { plugin, page, .. }
            if plugin == address.package.as_str() && page == address.page.as_str())
            || self.owner.project.as_deref() != project
        {
            let mut live = self.live.lock().expect("mounted project page");
            if !live.editors.instances.is_empty()
                || Arc::strong_count(&live.editors.generation) > 1
            {
                live.unmount_editors();
            }
        }
    }

    pub(super) fn draw_editors(
        self: &Arc<Self>,
        live: &Live,
        record: &RecordId,
        compact: bool,
        width: f32,
        permits: Option<&Permits>,
    ) -> El {
        let mut view = col();
        for declaration in self.source.editors() {
            let key = Key {
                record: record.clone(),
                editor: declaration.id.clone(),
            };
            let control = key.control(self);
            let mounted = live.editors.instances.get(&key);
            let size = if compact {
                BtnSize::Touch
            } else {
                BtnSize::Small
            };
            match mounted {
                Some(Instance::Mounted(instance)) => {
                    let action = &instance.action;
                    let mount = action.id();
                    let frame = action.frame();
                    let owner = Arc::downgrade(self);
                    let activate = key.clone();
                    let press_permits = permits.cloned();
                    let drawn = Draw {
                        preserve_focus: None,
                        palette: &Palette::HEIKO,
                        registry: &live.bindings,
                        mount,
                        bindings: &frame.bindings,
                        on_press: Rc::new(move |state, handle| {
                            if press_permits
                                .as_ref()
                                .is_none_or(|allows| allows(state))
                                && let Some(page) = owner.upgrade()
                            {
                                page.press_editor(
                                    state, &activate, mount, handle,
                                );
                            }
                        }),
                        child: &|_| None,
                        compact,
                        width,
                    }
                    .render(&frame.plan);
                    let owner = Arc::downgrade(self);
                    let close_permits = permits.cloned();
                    view = view.child(
                        col()
                            .key(control.clone())
                            .child(drawn.map_or_else(
                                |_| {
                                    text("The row editor could not be rendered")
                                },
                                |frame| frame.view,
                            ))
                            .child(
                                pieces::btn(
                                    "Close editor",
                                    BtnKind::Ghost,
                                    size,
                                    &Theme::heiko(),
                                )
                                .key(format!("{control}-close"))
                                .on_press(
                                    move |state: &mut RuneShellState| {
                                        if close_permits
                                            .as_ref()
                                            .is_none_or(|allows| allows(state))
                                            && let Some(page) = owner.upgrade()
                                            && page.is_visible(state)
                                        {
                                            let mut live = page
                                                .live
                                                .lock()
                                                .expect("mounted project page");
                                            if live
                                                .editors
                                                .instances
                                                .get(&key)
                                                .and_then(Instance::mount)
                                                == Some(mount)
                                            {
                                                live.unmount_editor(&key);
                                            }
                                        }
                                    },
                                ),
                            ),
                    );
                }
                other => {
                    let Some(rows) = live.editors.rows.as_ref().map(Arc::clone)
                    else {
                        continue;
                    };
                    let owner = Arc::downgrade(self);
                    let generation = Arc::clone(&live.editors.generation);
                    let permits = permits.cloned();
                    let mut branch = col().key(control.clone());
                    let label = if let Some(Instance::Failed(message)) = other {
                        branch = branch.child(text(message.clone()));
                        "Retry editor"
                    } else {
                        "Edit"
                    };
                    view = view.child(
                        branch.child(
                            pieces::btn(
                                label,
                                BtnKind::Secondary,
                                size,
                                &Theme::heiko(),
                            )
                            .key(format!("{control}-open"))
                            .on_press(
                                move |state: &mut RuneShellState| {
                                    if permits
                                        .as_ref()
                                        .is_none_or(|allows| allows(state))
                                        && let Some(page) = owner.upgrade()
                                    {
                                        page.open_editor(
                                            state,
                                            &key,
                                            &rows,
                                            &generation,
                                        );
                                    }
                                },
                            ),
                        ),
                    );
                }
            }
        }
        view.into()
    }

    fn open_editor(
        self: &Arc<Self>,
        state: &RuneShellState,
        key: &Key,
        rows: &Arc<Page>,
        generation: &Arc<()>,
    ) {
        if !self.is_visible(state) {
            return;
        }
        let mut live = self.live.lock().expect("mounted project page");
        let current = &live.editors;
        if !live.active
            || !Arc::ptr_eq(&current.generation, generation)
            || !current
                .rows
                .as_ref()
                .is_some_and(|read| Arc::ptr_eq(rows, read))
            || matches!(current.instances.get(key), Some(Instance::Mounted(_)))
        {
            return;
        }
        // Stage only explicitly opened rows. Bound the number of live VMs per page.
        if current
            .instances
            .values()
            .filter_map(Instance::mount)
            .count()
            >= 16
        {
            live.editors.instances.insert(
                key.clone(),
                Instance::Failed(
                    "Close an editor before opening another one".to_owned(),
                ),
            );
            return;
        }
        let mut owner = self.owner.clone();
        owner.surface = format!(
            "{}:editor:{}:{}",
            owner.surface,
            key.editor,
            key.record.as_str()
        );
        match self.source.mount_editor(
            owner,
            &self.query,
            rows,
            &key.record,
            &key.editor,
            &mut live.bindings,
            &Cancellation::default(),
        ) {
            Ok(instance) => {
                live.editors
                    .instances
                    .insert(key.clone(), Instance::Mounted(Box::new(instance)));
            }
            Err(error) => live.fail_editor(key.clone(), error),
        }
    }

    fn press_editor(
        self: &Arc<Self>,
        state: &mut RuneShellState,
        key: &Key,
        mount: MountId,
        handle: Handle,
    ) {
        if !self.is_visible(state) {
            return;
        }
        let mut live = self.live.lock().expect("mounted project page");
        if !live.active {
            return;
        }
        let Live {
            bindings,
            dispatcher,
            operations,
            editors,
            ..
        } = &mut *live;
        let Some(Instance::Mounted(instance)) = editors.instances.get_mut(key)
        else {
            return;
        };
        if instance.action.id() != mount {
            return;
        }
        let result = instance.action.activate(
            bindings,
            dispatcher,
            &Event::capture(handle, Source::Pointer),
            &instance.inputs,
            &instance.edits,
            &SubmittedFields::new(),
            |effect| {
                matches!(effect, Effect::Service(proposal)
                if proposal.scope == self.query.scope
                && proposal.record.id == key.record
                && !refreshing(operations, proposal))
            },
            &Cancellation::default(),
        );
        match result {
            Ok(Some(operation)) => {
                editors
                    .submissions
                    .insert(operation.request().id, (key.clone(), mount));
                self.submit(state, &mut live, operation);
            }
            Ok(None) | Err(ActionError::Dispatch(_)) => {}
            Err(error) => live.fail_editor(key.clone(), error),
        }
    }
}

#[cfg(test)]
mod tests;
