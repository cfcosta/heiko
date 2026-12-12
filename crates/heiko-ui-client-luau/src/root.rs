//! Loads a Luau root into a plan with sealed navigation and body bindings.

use std::collections::BTreeMap;

use heiko_ui_client::{
    ClientContribution,
    ContributionId,
    activation::Effect,
    binding::LocalControl,
    plan::{BindingRef, Limits, MountToken, Node, NodeKey, Plan},
    points::{Availability, Contribution, Point, Registry},
    route::{Route, Tab},
};
use mlua::{
    AnyUserData,
    Error,
    FromLua,
    Function,
    Lua,
    LuaSerdeExt,
    Table,
    UserData,
    Value,
};
use serde_json::Value as Data;

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    Phase,
    Program,
    component::{output, snapshot},
    composer::Lower,
    require,
};

#[derive(Clone)]
pub struct Root {
    program: Program,
    module: String,
    identity: ClientContribution,
}

pub struct Frame {
    pub plan: Plan,
    pub body: Option<MountToken>,
    pub bindings: BTreeMap<BindingRef, LocalControl>,
    pub targets: BTreeMap<LocalControl, Effect>,
}

#[derive(Clone)]
struct Navigation {
    key: String,
    effect: Effect,
}

impl UserData for Navigation {}

impl Root {
    pub fn load(program: Program, module: String) -> Result<Self, Failure> {
        let mut vm = ClientVm::new(program.clone())?;
        let source = format!("src/{module}.luau");
        let identity = vm.evaluate(
            &source,
            Phase::Load,
            Cancellation::default(),
            |lua| {
                let (id, _) = declaration(lua, &module)?;
                let identity = ClientContribution {
                    api: program.api,
                    package: program.package.clone(),
                    contribution: ContributionId::new(id),
                };
                Registry::new(vec![Contribution {
                    id: identity.clone(),
                    point: Point::Root,
                    availability: Availability::Ready,
                }])
                .map_err(|error| Error::runtime(format!("{error:?}")))?;
                Ok(identity)
            },
        )?;
        Ok(Self {
            program,
            module,
            identity,
        })
    }

    pub fn identity(&self) -> &ClientContribution {
        &self.identity
    }

    pub fn render(&self, view: &Data) -> Result<Frame, Failure> {
        let source = format!(
            "src/{}.luau contribution {:?}",
            self.module,
            self.identity.contribution.as_str()
        );
        let mut vm = ClientVm::new(self.program.clone())?;
        vm.evaluate(&source, Phase::View, Cancellation::default(), |lua| {
            let (id, render) = declaration(lua, &self.module)?;
            if id != self.identity.contribution.as_str() {
                return Err(Error::runtime("root changed its identity"));
            }
            let (sealed, mut lower) = Lower::seal(lua)?;
            let value = render.call((snapshot(lua, view)?, navigation(lua)?, sealed))?;
            let mut bindings = BTreeMap::new();
            let mut targets = BTreeMap::new();
            let value = lower.with_buttons(lua, value, 1, &mut |node| {
                if !matches!(node.raw_get::<Value>("piece")?, Value::String(piece) if piece == "button") {
                    return Ok(None);
                }
                let raw: AnyUserData = node.raw_get("binding")?;
                let action = raw.borrow::<Navigation>()?;
                let label: String = node.raw_get("label")?;
                let key = node.raw_get::<Option<String>>("key")?.unwrap_or_else(|| action.key.clone());
                let key = NodeKey(key);
                let local = LocalControl { entity: None, key: key.clone() };
                if targets.insert(local.clone(), action.effect.clone()).is_some() {
                    return Err(Error::runtime("root repeats a navigation control key"));
                }
                let binding = BindingRef(bindings.len() as u64 + 1);
                bindings.insert(binding, local);
                lua.to_value(&Node::Button { key, label, binding }).map(Some)
            })?;
            let root_node = serde_json::from_value(output(lua, value)?).map_err(Error::external)?;
            let plan = Plan::new(root_node, Limits::default()).map_err(Error::external)?;
            Ok(Frame { plan, body: lower.used_token(), bindings, targets })
        })
    }
}

fn declaration(lua: &Lua, module: &str) -> mlua::Result<(String, Function)> {
    let value = Table::from_lua(require(lua, module)?, lua)?;
    let point: String = value.raw_get("point")?;
    let id: String = value.raw_get("id")?;
    if point != "root" || value.pairs::<Value, Value>().count() != 3 {
        return Err(Error::runtime(format!(
            "contribution {id:?}: expected a window root"
        )));
    }
    Ok((id, value.raw_get("render")?))
}

fn navigation(lua: &Lua) -> mlua::Result<Table> {
    let nav = lua.create_table()?;
    nav.raw_set(
        "back",
        lua.create_function(|lua, ()| {
            lua.create_userdata(Navigation {
                key: "back".to_owned(),
                effect: Effect::Back,
            })
        })?,
    )?;
    nav.raw_set(
        "run",
        lua.create_function(|lua, run: String| {
            let key = format!("run:{run}");
            lua.create_userdata(Navigation {
                key,
                effect: Effect::Navigate(Route::Run { run }),
            })
        })?,
    )?;
    nav.raw_set(
        "project",
        lua.create_function(|lua, project: String| {
            let key = format!("project:{project}");
            lua.create_userdata(Navigation {
                key,
                effect: Effect::SelectProject(project),
            })
        })?,
    )?;
    nav.raw_set(
        "tab",
        lua.create_function(|lua, raw: Value| {
            let tab: Tab = serde_json::from_value(output(lua, raw)?)
                .map_err(Error::external)?;
            lua.create_userdata(Navigation {
                key: format!("tab:{tab:?}"),
                effect: Effect::SwitchTab(tab),
            })
        })?,
    )?;
    nav.raw_set(
        "go",
        lua.create_function(|lua, value: Value| {
            let route = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            lua.create_userdata(Navigation {
                key: "navigate".to_owned(),
                effect: Effect::Navigate(route),
            })
        })?,
    )?;
    nav.set_readonly(true);
    Ok(nav)
}
