//! Stages one component frame and publishes it only when all phases succeed.

use std::{
    collections::BTreeMap,
    num::{NonZeroU32, NonZeroU64},
};

use heiko_ui_client::{
    PackageId,
    activation::{Effect, Target},
    binding::{LocalControl, MountId},
    plan::{BindingRef, Limits as PlanLimits, Node, NodeKey, Plan},
    read::QueryKey,
    resolve::PublicPin,
    route::Route,
};
use mlua::{
    Error,
    FromLua,
    Function,
    Lua,
    LuaSerdeExt,
    MultiValue,
    Table,
    Value,
};
use serde::{Deserialize, Serialize};
use serde_json::Value as Data;

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    FailureKind,
    Phase,
    Program,
    require,
};

pub mod actions;

type Pins = BTreeMap<String, PublicPin>;

const MAX_VALUE_DEPTH: usize = 40;
const MAX_VALUE_ITEMS: usize = 8192;
const MAX_VALUE_BYTES: usize = 128 * 1024;
const MAX_SELECTIONS: usize = 64;
const MAX_INTENTS: usize = 64;

/// Candidate outputs have no execution authority. Their caller validates
/// the active point, service, owner, policy and scope before dispatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "intent", rename_all = "snake_case", deny_unknown_fields)]
pub enum Intent {
    Emit { name: String, args: Data },
    Navigate { route: Route },
    Back,
    SelectProject { project: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub model: Data,
    pub subscriptions: Vec<QueryKey>,
    pub plan: Plan,
    pub bindings: BTreeMap<BindingRef, LocalControl>,
    pub targets: BTreeMap<LocalControl, Target>,
}

/// Stable per-device name of one mounted instance and its approved generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Installation {
    pub instance: NodeKey,
    pub generation: NonZeroU64,
}

/// Native persistence for private component presentation state. Query
/// subscriptions, shared fields and operation state are managed elsewhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    package: PackageId,
    module: String,
    installation: Installation,
    schema: Option<NonZeroU32>,
    model: Data,
}

pub struct Component {
    program: Program,
    module: String,
    props: Data,
    frame: Frame,
    schema: Option<NonZeroU32>,
    installation: Option<Installation>,
    pins: Option<Pins>,
}

impl Component {
    pub fn mount(
        program: Program,
        module: String,
        props: Data,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        Self::prepare(program, module, props, inputs, None, None, None, cancel)
    }

    /// Opens a specific native instance using a device-local checkpoint
    /// only when its owner, module and instance are compatible.
    pub fn install(
        program: Program,
        module: String,
        props: Data,
        inputs: &Data,
        installation: Installation,
        saved: Option<&Checkpoint>,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        Self::prepare(
            program,
            module,
            props,
            inputs,
            Some(installation),
            saved,
            None,
            cancel,
        )
    }

    pub(crate) fn install_scoped(
        program: Program,
        module: String,
        props: Data,
        inputs: &Data,
        pins: Pins,
        installation: Option<Installation>,
        saved: Option<&Checkpoint>,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        Self::prepare(
            program,
            module,
            props,
            inputs,
            installation,
            saved,
            Some(pins),
            cancel,
        )
    }

    fn prepare(
        program: Program,
        module: String,
        props: Data,
        inputs: &Data,
        installation: Option<Installation>,
        saved: Option<&Checkpoint>,
        pins: Option<Pins>,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        if installation.as_ref().is_some_and(|installation| {
            installation.instance.0.trim().is_empty()
                || installation.instance.0.chars().any(char::is_control)
        }) {
            return Err(Failure {
                package: program.package.clone(),
                source: format!("src/{module}.luau"),
                phase: Phase::Load,
                kind: FailureKind::Runtime,
                message: "invalid component instance key".into(),
            });
        }
        let previous = saved.zip(installation.as_ref()).filter(|(old, new)| {
            old.package == program.package
                && old.module == module
                && old.installation.instance == new.instance
        });
        let source = format!("src/{module}.luau");
        if previous.is_some_and(|(old, new)| {
            old.installation.generation > new.generation
        }) {
            return Err(Failure {
                package: program.package.clone(),
                source,
                phase: Phase::Load,
                kind: FailureKind::Runtime,
                message: "component installation generation is stale".into(),
            });
        }
        let mut vm = new_vm(&program, pins.as_ref())?;
        let (schema, has_migration) =
            vm.evaluate(&source, Phase::Load, cancel.clone(), |lua| {
                let component = Table::from_lua(require(lua, &module)?, lua)?;
                let schema = match component
                    .raw_get::<Value>("schema_version")?
                {
                    Value::Nil => None,
                    Value::Integer(version) => Some(
                        NonZeroU32::try_from(
                            u32::try_from(version).map_err(Error::external)?,
                        )
                        .map_err(Error::external)?,
                    ),
                    _ => {
                        return Err(Error::runtime(
                            "schema_version must be a positive integer",
                        ));
                    }
                };
                let migrate =
                    component.raw_get::<Option<Function>>("migrate")?.is_some();
                Ok((schema, migrate))
            })?;
        let model = match previous {
            Some((old, _)) if old.schema == schema => old.model.clone(),
            Some((old, new))
                if old.installation.generation == new.generation =>
            {
                return Err(Failure {
                    package: program.package.clone(),
                    source,
                    phase: Phase::Migrate,
                    kind: FailureKind::Runtime,
                    message: "component schema changed within one approved generation".into(),
                });
            }
            Some((old, _)) if has_migration => {
                vm.evaluate(&source, Phase::Migrate, cancel.clone(), |lua| {
                    let component =
                        Table::from_lua(require(lua, &module)?, lua)?;
                    let migrate: Function = component.raw_get("migrate")?;
                    let mut results: MultiValue = migrate.call((
                        snapshot(lua, &old.model)?,
                        old.schema.map(NonZeroU32::get),
                    ))?;
                    if results.len() != 1 {
                        return Err(Error::runtime(
                            "migration must return only the private model",
                        ));
                    }
                    output(
                        lua,
                        results.pop_front().expect("one migration result"),
                    )
                })?
            }
            // With no hook, an incompatible instance starts from init.
            _ => vm.evaluate(&source, Phase::Init, cancel.clone(), |lua| {
                let component = Table::from_lua(require(lua, &module)?, lua)?;
                let init: Function = component.raw_get("init")?;
                let result = init.call(snapshot(lua, &props)?)?;
                output(lua, result)
            })?,
        };
        let frame = candidate(
            &mut vm,
            &module,
            model,
            &props,
            inputs,
            pins.is_some(),
            cancel,
        )?;
        Ok(Self {
            program,
            module,
            props,
            frame,
            schema,
            installation,
            pins,
        })
    }

    /// Previews a newer installation, then swaps all private state and its
    /// first successful frame together.
    pub fn reload(
        &mut self,
        program: Program,
        generation: NonZeroU64,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<(), Failure> {
        let saved = self.checkpoint().ok_or_else(|| Failure {
            package: self.program.package.clone(),
            source: format!("src/{}.luau", self.module),
            phase: Phase::Load,
            kind: FailureKind::Runtime,
            message: "reload requires a named component installation".into(),
        })?;
        if generation <= saved.installation.generation {
            return Err(Failure {
                package: program.package.clone(),
                source: format!("src/{}.luau", self.module),
                phase: Phase::Load,
                kind: FailureKind::Runtime,
                message: "component installation generation is stale".into(),
            });
        }
        let installation = Installation {
            instance: saved.installation.instance.clone(),
            generation,
        };
        let next = Self::prepare(
            program,
            self.module.clone(),
            self.props.clone(),
            inputs,
            Some(installation),
            Some(&saved),
            self.pins.clone(),
            cancel,
        )?;
        *self = next;
        Ok(())
    }

    pub fn checkpoint(&self) -> Option<Checkpoint> {
        Some(Checkpoint {
            package: self.program.package.clone(),
            module: self.module.clone(),
            installation: self.installation.clone()?,
            schema: self.schema,
            model: self.frame.model.clone(),
        })
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn redraw(
        &mut self,
        props: Data,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<&Frame, Failure> {
        let next = self.prepare_redraw(&props, inputs, cancel)?;
        self.props = props;
        self.frame = next;
        Ok(&self.frame)
    }

    fn prepare_redraw(
        &self,
        props: &Data,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<Frame, Failure> {
        let mut vm = new_vm(&self.program, self.pins.as_ref())?;
        candidate(
            &mut vm,
            &self.module,
            self.frame.model.clone(),
            props,
            inputs,
            self.pins.is_some(),
            cancel,
        )
    }

    pub fn activate(
        &mut self,
        event: &Data,
        inputs: &Data,
        cancel: &Cancellation,
    ) -> Result<Vec<Intent>, Failure> {
        // Fresh candidate VMs keep closure or global side effects from
        // surviving a failed evaluation or influencing the next redraw.
        let mut vm = new_vm(&self.program, self.pins.as_ref())?;
        let source = format!("src/{}.luau", self.module);
        let (model, intents) =
            vm.evaluate(&source, Phase::Update, cancel.clone(), |lua| {
                let component =
                    Table::from_lua(require(lua, &self.module)?, lua)?;
                let update: Function = component.raw_get("update")?;
                let (model, intents) = update.call((
                    snapshot(lua, &self.frame.model)?,
                    snapshot(lua, event)?,
                    snapshot(lua, inputs)?,
                ))?;
                Ok((output(lua, model)?, list(lua, intents, MAX_INTENTS)?))
            })?;
        let next = candidate(
            &mut vm,
            &self.module,
            model,
            &self.props,
            inputs,
            self.pins.is_some(),
            cancel,
        )?;
        self.frame = next;
        Ok(intents)
    }

    fn scoped_step(
        &self,
        mount: MountId,
        event: &Data,
        inputs: &Data,
        edits: &BTreeMap<String, actions::Edit>,
        allow_submit: bool,
        cancel: &Cancellation,
    ) -> Result<(Frame, Option<Effect>), Failure> {
        let mut vm = new_vm(&self.program, self.pins.as_ref())?;
        let source = format!("src/{}.luau", self.module);
        let (model, intent) =
            vm.evaluate(&source, Phase::Update, cancel.clone(), |lua| {
                let component =
                    Table::from_lua(require(lua, &self.module)?, lua)?;
                let update: Function = component.raw_get("update")?;
                let edit_inputs = actions::edit_inputs(lua, edits)?;
                let model = snapshot(lua, &self.frame.model)?;
                let event = snapshot(lua, event)?;
                let inputs = snapshot(lua, inputs)?;
                if allow_submit {
                    lua.set_app_data(actions::Updating { mount });
                }
                let result = update.call::<(Value, Value)>((
                    model,
                    event,
                    inputs,
                    edit_inputs,
                ));
                lua.remove_app_data::<actions::Updating>();
                let (model, intent) = result?;
                Ok((
                    output(lua, model)?,
                    actions::submitted(intent, allow_submit)?,
                ))
            })?;
        let frame = candidate(
            &mut vm,
            &self.module,
            model,
            &self.props,
            inputs,
            true,
            cancel,
        )?;
        Ok((frame, intent))
    }
}

fn new_vm(program: &Program, pins: Option<&Pins>) -> Result<ClientVm, Failure> {
    let vm = ClientVm::new(program.clone())?;
    if let Some(pins) = pins {
        crate::list_page::install_pins(&vm.lua, pins.clone());
    }
    Ok(vm)
}

fn candidate(
    vm: &mut ClientVm,
    module: &str,
    model: Data,
    props: &Data,
    inputs: &Data,
    scoped: bool,
    cancel: &Cancellation,
) -> Result<Frame, Failure> {
    let source = format!("src/{module}.luau");
    let subscriptions =
        vm.evaluate(&source, Phase::Select, cancel.clone(), |lua| {
            let component = Table::from_lua(require(lua, module)?, lua)?;
            let Some(select): Option<Function> = component.raw_get("select")?
            else {
                return Ok(Vec::new());
            };
            let selected =
                select.call((snapshot(lua, &model)?, snapshot(lua, props)?))?;
            list(lua, selected, MAX_SELECTIONS)
        })?;
    let (plan, bindings, targets) =
        vm.evaluate(&source, Phase::View, cancel.clone(), |lua| {
            let component = Table::from_lua(require(lua, module)?, lua)?;
            let view: Function = component.raw_get("view")?;
            let args = (snapshot(lua, &model)?, snapshot(lua, inputs)?);
            if scoped {
                lua.set_app_data(actions::Drawing);
            }
            let data = view.call(args);
            lua.remove_app_data::<actions::Drawing>();
            let data = data?;
            let (data, mut bindings, mut targets) = if scoped {
                let (data, controls) = actions::lower(lua, data)?;
                (data, controls.bindings, controls.targets)
            } else {
                (data, BTreeMap::new(), BTreeMap::new())
            };
            let root: Node =
                Node::decode(output(lua, data)?).map_err(Error::external)?;
            let plan = Plan::new(root, PlanLimits::default())
                .map_err(Error::external)?;
            crate::composer::discard_disabled(
                &plan,
                &mut bindings,
                &mut targets,
            );
            Ok((plan, bindings, targets))
        })?;
    Ok(Frame {
        model,
        subscriptions,
        plan,
        bindings,
        targets,
    })
}

pub(crate) fn list<T: serde::de::DeserializeOwned>(
    lua: &Lua,
    value: Value,
    max: usize,
) -> mlua::Result<Vec<T>> {
    match value {
        Value::Nil => Ok(Vec::new()),
        Value::Table(table) if table.is_empty() => Ok(Vec::new()),
        value => {
            let data = output(lua, value)?;
            if data.as_array().is_none_or(|values| values.len() > max) {
                return Err(Error::runtime(format!(
                    "expected an array with at most {max} entries"
                )));
            }
            serde_json::from_value(data).map_err(Error::external)
        }
    }
}

#[derive(Default)]
struct Budget {
    items: usize,
    bytes: usize,
}

impl Budget {
    fn entry(&mut self, depth: usize) -> mlua::Result<()> {
        if depth > MAX_VALUE_DEPTH || self.items == MAX_VALUE_ITEMS {
            return Err(Error::runtime(
                "client data exceeds its depth or item limit",
            ));
        }
        self.items += 1;
        Ok(())
    }

    fn text(&mut self, length: usize) -> mlua::Result<()> {
        if length > MAX_VALUE_BYTES - self.bytes {
            return Err(Error::runtime("client data exceeds its byte limit"));
        }
        self.bytes += length;
        Ok(())
    }

    fn lua_value(&mut self, value: &Value, depth: usize) -> mlua::Result<()> {
        self.entry(depth)?;
        match value {
            Value::Nil
            | Value::Boolean(_)
            | Value::Integer(_)
            | Value::LightUserData(_) => Ok(()),
            Value::Number(number) if number.is_finite() => Ok(()),
            Value::String(text) => self.text(text.as_bytes().len()),
            Value::Table(table) => {
                let sequence = table.raw_len();
                let mut items = 0;
                for pair in table.pairs::<Value, Value>() {
                    let (key, child) = pair?;
                    items += 1;
                    match key {
                        Value::Integer(index)
                            if index > 0 && (index as usize) <= sequence => {}
                        Value::String(text) if sequence == 0 => {
                            self.text(text.as_bytes().len())?
                        }
                        _ => {
                            return Err(Error::runtime(
                                "client data requires string map keys or a dense array",
                            ));
                        }
                    }
                    self.lua_value(&child, depth + 1)?;
                }
                if sequence != 0 && sequence != items {
                    return Err(Error::runtime(
                        "client data requires a dense array",
                    ));
                }
                Ok(())
            }
            _ => Err(Error::runtime(
                "client data must contain only plain values",
            )),
        }
    }

    fn json_value(&mut self, value: &Data, depth: usize) -> mlua::Result<()> {
        self.entry(depth)?;
        match value {
            Data::Array(items) => {
                for item in items {
                    self.json_value(item, depth + 1)?;
                }
            }
            Data::Object(items) => {
                for (key, item) in items {
                    self.text(key.len())?;
                    self.json_value(item, depth + 1)?;
                }
            }
            Data::String(text) => self.text(text.len())?,
            _ => {}
        }
        Ok(())
    }
}

pub(crate) fn output(lua: &Lua, value: Value) -> mlua::Result<Data> {
    Budget::default().lua_value(&value, 1)?;
    lua.from_value(value)
}

pub(crate) fn snapshot(lua: &Lua, value: &Data) -> mlua::Result<Value> {
    fn freeze(value: &Value) -> mlua::Result<()> {
        if let Value::Table(table) = value {
            for pair in table.pairs::<Value, Value>() {
                freeze(&pair?.1)?;
            }
            table.set_readonly(true);
        }
        Ok(())
    }
    Budget::default().json_value(value, 1)?;
    let value = lua.to_value(value)?;
    freeze(&value)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::PackageId;
    use serde_json::json;

    use super::*;

    const COUNTER: &str = r#"
local ui = require("heiko").ui
return {
    init = function(props) return { n = props.n } end,
    select = function(model, props)
        if props.bad_select then
            local result = {}
            for i = 1, 65 do result[i] = {} end
            return result
        end
        return {}
    end,
    view = function(model, inputs)
        if inputs.mutate then model.n = 99 end
        if model.n < 0 then
            return {piece="stack", children = {
                {piece="text", key="row", text="a"},
                {piece="text", key="row", text="b"},
            }}
        end
        return ui.text(model.n)
    end,
    update = function(model, event, inputs)
        return {n = model.n + event.delta}, {{intent = "emit", name = "count", args = model.n}}
    end,
}
"#;

    fn mount() -> Component {
        Component::mount(
            Program::v1(
                PackageId::new("counter"),
                BTreeMap::from([("client".to_owned(), COUNTER.to_owned())]),
            ),
            "client".to_owned(),
            json!({ "n": 0 }),
            &json!({}),
            &Cancellation::default(),
        )
        .unwrap()
    }

    #[test]
    fn client_component_step_rejects_an_entire_candidate_and_recovers() {
        let mut component = mount();
        let before = component.frame().clone();
        let cancel = Cancellation::default();
        let rejected = component
            .activate(&json!({"delta": -1}), &json!({}), &cancel)
            .unwrap_err();
        assert_eq!(rejected.phase, Phase::View);
        assert!(
            rejected.message.contains("duplicate sibling key"),
            "{rejected}"
        );
        assert_eq!(component.frame(), &before);
        let reject = component
            .redraw(json!({"n": 0, "bad_select": true}), &json!({}), &cancel)
            .unwrap_err();
        assert_eq!(reject.phase, Phase::Select);
        assert_eq!(component.frame(), &before);
        let rejected = component
            .redraw(json!({"n": 0}), &json!({"mutate": true}), &cancel)
            .unwrap_err();
        assert_eq!(rejected.phase, Phase::View);
        assert_eq!(component.frame(), &before);
        assert_eq!(
            component
                .activate(&json!({"delta": 1}), &json!({}), &cancel)
                .unwrap(),
            [Intent::Emit {
                name: "count".to_owned(),
                args: json!(0)
            }]
        );
        assert_eq!(component.frame().model, json!({"n": 1}));
    }

    #[test]
    fn client_component_step_matches_sequences_of_counter_transitions() {
        let cancel = Cancellation::default();
        for schedule in 0u16..81 {
            let mut schedule = schedule;
            let mut component = mount();
            let mut expected = 0;
            let mut delivered = Vec::new();
            for _ in 0..4 {
                let action = schedule % 3;
                schedule /= 3;
                let before = component.frame().clone();
                match action {
                    0 => {
                        component
                            .redraw(json!({"n": 0}), &json!({}), &cancel)
                            .unwrap();
                        assert_eq!(component.frame(), &before);
                    }
                    1 => {
                        delivered.extend(
                            component
                                .activate(
                                    &json!({"delta": 1}),
                                    &json!({}),
                                    &cancel,
                                )
                                .unwrap(),
                        );
                        expected += 1;
                    }
                    _ => {
                        assert!(
                            component
                                .activate(
                                    &json!({"delta": -10}),
                                    &json!({}),
                                    &cancel
                                )
                                .is_err()
                        );
                        assert_eq!(component.frame(), &before);
                    }
                }
                assert_eq!(component.frame().model, json!({"n": expected}));
                assert_eq!(delivered.len(), expected);
            }
        }
    }
}
