use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::{
    ContractError,
    activation::{
        Dispatcher,
        Effect,
        Event,
        LocalEvent,
        Proposal,
        Refusal,
        RequestId,
        Target,
    },
    binding::{BindingError, Handle, LocalControl, MountId, Owner, Registry},
    operation::{Frozen, Outcome, Resource, SubmittedFields},
    plan::{BindingRef, NodeKey},
    read::QueryScope,
    resolve::PublicPin,
};
use mlua::{
    AnyUserData,
    Error,
    Function,
    Lua,
    LuaSerdeExt,
    Table,
    UserData,
    Value,
};
use serde_json::{Value as Data, json};

use super::{Component, Frame, output};
use crate::{
    Cancellation,
    Failure,
    composer::Lower,
    rows::{Binding, EditBase, Rows},
};

/// A base captured from an authenticated read for this mount, before refresh.
pub struct Edit {
    pub scope: QueryScope,
    pub base: Arc<EditBase>,
}

pub(crate) struct Updating {
    pub mount: MountId,
}

#[derive(Clone)]
struct UpdateBinding(Binding);
impl UserData for UpdateBinding {}

struct Submit(Binding);
impl UserData for Submit {}

struct Editing(Edit);
impl UserData for Editing {}

#[derive(Clone)]
struct Local(LocalEvent);
impl UserData for Local {}

pub(crate) struct Drawing;

pub(crate) fn local_event(lua: &Lua) -> mlua::Result<Function> {
    lua.create_function(|lua, (name, payload): (String, Value)| {
        if lua.app_data_ref::<Drawing>().is_none()
            || name.is_empty()
            || name.len() > 128
            || name.trim() != name
            || name.chars().any(char::is_control)
        {
            return Err(Error::runtime(
                "a named local event belongs to the active component view",
            ));
        }
        lua.create_userdata(Local(LocalEvent {
            name,
            data: output(lua, payload)?,
        }))
    })
}

pub(crate) fn submit(lua: &Lua) -> mlua::Result<Function> {
    lua.create_function(|lua, binding: Value| {
        if lua.app_data_ref::<Updating>().is_none() {
            return Err(Error::runtime(
                "ui.submit is available only in component update",
            ));
        }
        let Value::UserData(binding) = binding else {
            return Err(Error::runtime(
                "ui.submit needs an action from the edit base",
            ));
        };
        let binding = binding.borrow::<UpdateBinding>()?;
        lua.create_userdata(Submit(binding.0.clone()))
    })
}

pub(crate) fn bind_edit(
    lua: &Lua,
    edit: &AnyUserData,
    pin: &PublicPin,
    method: &str,
    arguments: BTreeMap<String, Data>,
) -> mlua::Result<AnyUserData> {
    let update = lua.app_data_ref::<Updating>().ok_or_else(|| {
        Error::runtime("an edit action belongs to the active update")
    })?;
    let edit = edit.borrow::<Editing>()?;
    let mut binding = Rows::new(update.mount)
        .bind_edit(update.mount, &edit.0.base, &edit.0.scope, pin, method)
        .map_err(|error| {
            Error::runtime(format!("invalid edit base: {error:?}"))
        })?;
    binding.arguments = arguments;
    lua.create_userdata(UpdateBinding(binding))
}

pub(crate) fn edit_inputs(
    lua: &Lua,
    edits: &BTreeMap<String, Edit>,
) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    for (name, edit) in edits {
        table.raw_set(
            name.as_str(),
            lua.create_userdata(Editing(Edit {
                scope: edit.scope.clone(),
                base: edit.base.clone(),
            }))?,
        )?;
    }
    table.set_readonly(true);
    Ok(table)
}

pub(crate) fn submitted(
    intents: Value,
    allow_submit: bool,
) -> mlua::Result<Option<Effect>> {
    match intents {
        Value::Nil => Ok(None),
        Value::Table(table) if table.is_empty() => Ok(None),
        Value::Table(table)
            if allow_submit
                && table.raw_len() == 1
                && table.clone().pairs::<Value, Value>().count() == 1 =>
        {
            let raw: AnyUserData = table.raw_get(1)?;
            let submission = raw.borrow::<Submit>()?;
            let binding = &submission.0;
            Ok(Some(Effect::Service(Box::new(Proposal {
                scope: binding.scope.clone(),
                pin: binding.pin.clone(),
                command: binding.command.clone(),
                record: binding.record.clone(),
                arguments: binding.arguments.clone(),
            }))))
        }
        _ => Err(Error::runtime(
            "a scoped update may return one submitted service action",
        )),
    }
}

pub(crate) struct Controls {
    pub bindings: BTreeMap<BindingRef, LocalControl>,
    pub targets: BTreeMap<LocalControl, Target>,
}

pub(crate) fn lower(
    lua: &Lua,
    result: Value,
) -> mlua::Result<(Value, Controls)> {
    let (_, mut lower) = Lower::seal(lua)?;
    let mut controls = Controls {
        bindings: BTreeMap::new(),
        targets: BTreeMap::new(),
    };
    let result = lower.with_buttons(lua, result, 1, &mut |node| {
        if !matches!(node.raw_get::<Value>("piece")?, Value::String(piece) if piece == "button") {
            return Ok(None);
        }
        for field in node.clone().pairs::<String, Value>() {
            let (name, _) = field?;
            if !matches!(name.as_str(), "piece" | "key" | "label" | "binding" | "__heiko_captured_source") {
                return Err(Error::runtime("a component control must have exactly one binding"));
            }
        }
        let raw: AnyUserData = node.raw_get("binding")?;
        let event = raw.borrow::<Local>()?;
        let key = NodeKey(node.raw_get::<Option<String>>("key")?.unwrap_or_else(|| event.0.name.clone()));
        let control = LocalControl { entity: None, key: key.clone() };
        let binding = BindingRef(controls.bindings.len() as u64 + 1);
        if controls.targets.insert(control.clone(), Target::Local(event.0.clone())).is_some() {
            return Err(Error::runtime("component repeats a local control key"));
        }
        controls.bindings.insert(binding, control);
        lua.to_value(&heiko_ui_client::plan::Node::Button {
            key, label: node.raw_get("label")?, binding,
        }).map(Some)
    })?;
    Ok((result, controls))
}

#[derive(Debug)]
pub enum ActionError {
    Component(Failure),
    Binding(BindingError),
    Dispatch(Refusal),
    Contract(ContractError),
}

pub struct ActionMount {
    component: Component,
    owner: Owner,
    mount: MountId,
    handles: Arc<BTreeMap<LocalControl, Handle>>,
    pending: BTreeMap<RequestId, Proposal>,
}

impl ActionMount {
    pub(crate) fn bind(
        component: Component,
        owner: Owner,
        registry: &mut Registry<Target>,
    ) -> Result<Self, ActionError> {
        if owner.package != component.program.package
            || owner.project.as_ref().is_none_or(String::is_empty)
        {
            return Err(ActionError::Dispatch(Refusal::Invalid));
        }
        let mount = registry
            .mount(owner.clone())
            .map_err(ActionError::Binding)?;
        let handles =
            match registry.paint(mount, component.frame.targets.clone()) {
                Ok(handles) => Arc::clone(handles),
                Err(error) => {
                    registry.unmount(mount);
                    return Err(ActionError::Binding(error));
                }
            };
        Ok(Self {
            component,
            owner,
            mount,
            handles,
            pending: BTreeMap::new(),
        })
    }

    pub fn id(&self) -> MountId {
        self.mount
    }

    pub fn frame(&self) -> &Frame {
        self.component.frame()
    }

    pub fn handle(&self, binding: BindingRef) -> Option<Handle> {
        self.frame()
            .bindings
            .get(&binding)
            .and_then(|key| self.handles.get(key))
            .copied()
    }

    pub fn redraw(
        &mut self,
        registry: &mut Registry<Target>,
        props: Data,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<(), ActionError> {
        let next = self
            .component
            .prepare_redraw(&props, inputs, cancel)
            .map_err(ActionError::Component)?;
        self.publish(registry, next)?;
        self.component.props = props;
        Ok(())
    }

    pub fn checkpoint(&self) -> Option<super::Checkpoint> {
        self.component.checkpoint()
    }

    /// Runs a captured local event through the same gate used by direct actions.
    pub fn activate(
        &mut self,
        registry: &mut Registry<Target>,
        dispatcher: &mut Dispatcher,
        event: &Event,
        inputs: &Data,
        edits: &BTreeMap<String, Edit>,
        submitted_fields: &SubmittedFields,
        authorize: impl FnOnce(&Effect) -> bool,
        cancel: &Cancellation,
    ) -> Result<Option<Frozen>, ActionError> {
        let mut candidate = None;
        let mut failure = None;
        let accepted = dispatcher.activate(registry, &self.owner, event, |effect| {
            matches!(effect, Effect::Service(proposal) if self.owner.project.as_deref() == Some(proposal.scope.project.as_str()))
                && authorize(effect)
        }, |event| {
            let input = json!({ "kind": "local", "name": event.name, "data": event.data });
            match self.component.scoped_step(self.mount, &input, inputs, edits, true, cancel) {
                Ok((frame, effect)) => {
                    candidate = Some(frame);
                    Ok(effect)
                }
                Err(error) => {
                    failure = Some(error);
                    Err(Refusal::Invalid)
                }
            }
        });
        if let Some(error) = failure {
            return Err(ActionError::Component(error));
        }
        match accepted {
            Ok(accepted) => {
                let (Some(frame), Effect::Service(proposal)) =
                    (candidate, accepted.effect)
                else {
                    dispatcher.finish(accepted.request);
                    return Err(ActionError::Dispatch(Refusal::Invalid));
                };
                let frozen = Frozen::submit(
                    accepted.request,
                    &proposal,
                    submitted_fields,
                )
                .map_err(ActionError::Contract)
                .and_then(|frozen| {
                    self.publish(registry, frame)?;
                    Ok(frozen)
                });
                match frozen {
                    Ok(frozen) => {
                        self.pending.insert(accepted.request, *proposal);
                        Ok(Some(frozen))
                    }
                    Err(error) => {
                        dispatcher.finish(accepted.request);
                        Err(error)
                    }
                }
            }
            Err(Refusal::NoEffect) if candidate.is_some() => {
                self.publish(registry, candidate.expect("validated frame"))?;
                Ok(None)
            }
            Err(error) => Err(ActionError::Dispatch(error)),
        }
    }

    /// Delivers a trusted terminal answer to its original mounted component.
    pub fn deliver(
        &mut self,
        registry: &mut Registry<Target>,
        dispatcher: &mut Dispatcher,
        request: RequestId,
        outcome: &Outcome,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<(), ActionError> {
        let proposal = self
            .pending
            .get(&request)
            .ok_or(ActionError::Dispatch(Refusal::Expired))?;
        let matches = |resource: &Resource| {
            resource.provider == proposal.scope.provider
                && resource.service == proposal.scope.service
                && resource.project == proposal.scope.project
                && resource.record.id == proposal.record.id
        };
        let valid = match outcome {
            Outcome::Accepted => false,
            Outcome::Applied { resource } => matches(resource),
            Outcome::Conflict {
                current: Some(resource),
            } => matches(resource),
            _ => true,
        };
        if !valid {
            return Err(ActionError::Dispatch(Refusal::Invalid));
        }
        let event = json!({ "kind": "service_outcome", "request": request, "outcome": outcome });
        let (frame, _) = self
            .component
            .scoped_step(
                self.mount,
                &event,
                inputs,
                &BTreeMap::new(),
                false,
                cancel,
            )
            .map_err(ActionError::Component)?;
        self.publish(registry, frame)?;
        self.pending.remove(&request);
        dispatcher.finish(request);
        Ok(())
    }

    fn publish(
        &mut self,
        registry: &mut Registry<Target>,
        frame: Frame,
    ) -> Result<(), ActionError> {
        let handles = registry
            .paint(self.mount, frame.targets.clone())
            .map(Arc::clone)
            .map_err(ActionError::Binding)?;
        self.component.frame = frame;
        self.handles = handles;
        Ok(())
    }
}
