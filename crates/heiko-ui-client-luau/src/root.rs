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
            let value = render.call((
                snapshot(lua, view)?,
                navigation(lua)?,
                sealed,
            ))?;
            let mut bindings = BTreeMap::new();
            let mut targets = BTreeMap::new();
            let mut bind = |raw: AnyUserData, local: LocalControl| {
                let action = raw.borrow::<Navigation>()?;
                if targets
                    .insert(local.clone(), action.effect.clone())
                    .is_some()
                {
                    return Err(Error::runtime(
                        "root repeats a navigation control key",
                    ));
                }
                let binding = BindingRef(bindings.len() as u64 + 1);
                bindings.insert(binding, local);
                Ok(binding)
            };
            let value = lower.with_buttons(lua, value, 1, &mut |node| {
                let Value::String(piece) = node.raw_get::<Value>("piece")?
                else {
                    return Ok(None);
                };
                if piece == "graph" {
                    return lower_graph(lua, node, &mut bind).map(Some);
                }
                if piece != "button" {
                    return Ok(None);
                }
                let raw: AnyUserData = node.raw_get("binding")?;
                let label: String = node.raw_get("label")?;
                let key = node
                    .raw_get::<Option<String>>("key")?
                    .unwrap_or(raw.borrow::<Navigation>()?.key.clone());
                let key = NodeKey(key);
                let binding = bind(
                    raw,
                    LocalControl {
                        entity: None,
                        key: key.clone(),
                    },
                )?;
                lua.to_value(&Node::Button {
                    key,
                    label,
                    binding,
                })
                .map(Some)
            })?;
            let root_node = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let plan = Plan::new(root_node, Limits::default())
                .map_err(Error::external)?;
            Ok(Frame {
                plan,
                body: lower.used_token(),
                bindings,
                targets,
            })
        })
    }
}

fn lower_graph(
    lua: &Lua,
    graph: &Table,
    bind: &mut impl FnMut(AnyUserData, LocalControl) -> mlua::Result<BindingRef>,
) -> mlua::Result<Value> {
    use heiko_ui_client::{RecordId, plan::graph_control_key};

    let key = NodeKey(graph.raw_get("key")?);
    let actual: Table = graph.raw_get("nodes")?;
    let length = actual.raw_len();
    if length > Limits::default().children
        || actual.clone().pairs::<Value, Value>().count() != length
    {
        return Err(Error::runtime("graph nodes must be a bounded list"));
    }
    let nodes = lua.create_table()?;
    nodes.set_metatable(Some(lua.array_metatable()))?;
    for (index, node) in actual.sequence_values::<Table>().enumerate() {
        let node = node?;
        let id = NodeKey(node.raw_get("id")?);
        let copy = lua.create_table()?;
        for entry in node.pairs::<String, Value>() {
            let (field, value) = entry?;
            if field == "binding" {
                let Value::UserData(raw) = value else {
                    return Err(Error::runtime(
                        "graph node needs a native action binding",
                    ));
                };
                let local = LocalControl {
                    entity: Some(RecordId::new(id.0.clone())),
                    key: graph_control_key(&key, &id),
                };
                copy.raw_set(field, bind(raw, local)?.0)?;
            } else {
                copy.raw_set(field, value)?;
            }
        }
        nodes.raw_set(index + 1, copy)?;
    }
    let copy = lua.create_table()?;
    for entry in graph.clone().pairs::<String, Value>() {
        let (field, value) = entry?;
        if field == "nodes" {
            copy.raw_set(field, nodes.clone())?;
        } else {
            copy.raw_set(field, value)?;
        }
    }
    Ok(Value::Table(copy))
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

#[cfg(test)]
mod graph_tests {
    use heiko_ui_client::{
        PackageId,
        plan::{GraphNode, graph_control_key},
    };

    use super::*;

    const ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(state, nav)
    local a = { id = "a", label = "Open issue", x = 0.2, y = 0.5, binding = nav.run("run-a") }
    local b = { id = "b", label = "Open issue", x = 0.8, y = 0.5, tone = "good" }
    if state.invalid == "position" then a.x = math.huge end
    if state.invalid == "raw" then a.binding = 1 end
    if state.invalid == "duplicate" then a.id = "b" end
    local edges = state.invalid == "endpoint" and { { "a", "missing" } } or { { "a", "b" } }
    return ui.graph { key = "issues", nodes = state.reverse and { b, a } or { a, b }, edges = edges }
end }
"#;

    #[test]
    fn client_graph_widget_sdk_lowers_only_native_stable_actions() {
        let root = Root::load(
            Program::v1(
                PackageId::new("layout"),
                BTreeMap::from([("main".into(), ROOT.into())]),
            ),
            "main".into(),
        )
        .unwrap();
        for reverse in [false, true] {
            let frame = root
                .render(&serde_json::json!({ "reverse": reverse }))
                .unwrap();
            let Node::Graph {
                key, nodes, edges, ..
            } = frame.plan.root()
            else {
                panic!("graph plan")
            };
            assert_eq!(key, &NodeKey("issues".into()));
            assert_eq!(edges, &[[NodeKey("a".into()), NodeKey("b".into())]]);
            let a = nodes.iter().find(|node| node.id.0 == "a").unwrap();
            let GraphNode {
                binding: Some(reference),
                ..
            } = a
            else {
                panic!("native graph action")
            };
            let local = &frame.bindings[reference];
            assert_eq!(local.key, graph_control_key(key, &a.id));
            assert_eq!(local.entity.as_ref().unwrap().as_str(), "a");
            assert_eq!(
                frame.targets[local],
                Effect::Navigate(Route::Run {
                    run: "run-a".into()
                })
            );
            assert_eq!(frame.bindings.len(), 1);
        }
        for mode in ["position", "raw", "duplicate", "endpoint"] {
            assert!(
                root.render(&serde_json::json!({ "invalid": mode }))
                    .is_err(),
                "{mode} published an invalid graph"
            );
        }
    }
}

#[cfg(test)]
mod route_type_tests {
    use heiko_ui_client::{
        PackageId,
        route::{IssuesView, PageAddress, PairStep, SetupStep},
    };
    use serde_json::json;

    use super::*;

    const SPECIMENS: &str = include_str!("../tests/fixtures/route-types.luau");

    #[test]
    fn client_route_types_bind_every_documented_variant_to_the_exact_native_route()
     {
        let page = Root::load(
            Program::v1(
                PackageId::new("route-layout"),
                BTreeMap::from([("client".into(), SPECIMENS.into())]),
            ),
            "client".into(),
        )
        .unwrap();
        let input = json!({"navigation": {"route": {"route": "compare", "main": "left", "fork": "right"}}});
        let frame = page.render(&input).unwrap();
        let expected = BTreeMap::from([
            (
                "inbox",
                Route::Inbox {
                    done: false,
                    item: None,
                },
            ),
            (
                "done",
                Route::Inbox {
                    done: true,
                    item: Some("entry".into()),
                },
            ),
            (
                "run",
                Route::Run {
                    run: "9007199254740993".into(),
                },
            ),
            ("new_run", Route::NewRun),
            ("runs", Route::Runs),
            ("more", Route::More),
            (
                "compare",
                Route::Compare {
                    main: "A".into(),
                    fork: "B".into(),
                },
            ),
            ("history", Route::History),
            ("plugins", Route::Plugins),
            ("plan", Route::Plan { run: "P".into() }),
            (
                "setup_welcome",
                Route::Setup {
                    step: SetupStep::Welcome,
                },
            ),
            (
                "setup_repos",
                Route::Setup {
                    step: SetupStep::Repos,
                },
            ),
            (
                "setup_plugin",
                Route::Setup {
                    step: SetupStep::Plugin {
                        package: PackageId::new("config"),
                        step: "ready".into(),
                    },
                },
            ),
            (
                "setup_ready",
                Route::Setup {
                    step: SetupStep::Ready,
                },
            ),
            (
                "pair_welcome",
                Route::Pair {
                    step: PairStep::Welcome,
                },
            ),
            (
                "pair_scan",
                Route::Pair {
                    step: PairStep::Scan,
                },
            ),
            (
                "pair_address",
                Route::Pair {
                    step: PairStep::Address,
                },
            ),
            (
                "pair_paired",
                Route::Pair {
                    step: PairStep::Paired,
                },
            ),
            (
                "pair_unreachable",
                Route::Pair {
                    step: PairStep::Unreachable,
                },
            ),
            ("pull_request", Route::PullRequest { run: "PR".into() }),
            ("models", Route::Models),
            ("repositories", Route::Repositories),
            ("active", Route::Active),
            ("workspace", Route::Workspace),
            (
                "issues_board",
                Route::Issues {
                    view: IssuesView::Board,
                    column: None,
                    filters: ["ready".to_owned()].into(),
                },
            ),
            (
                "issues_list",
                Route::Issues {
                    view: IssuesView::List,
                    column: Some("ready".into()),
                    filters: ["bugs".to_owned()].into(),
                },
            ),
            (
                "issues_page",
                Route::Issues {
                    view: IssuesView::Page { index: 2 },
                    column: None,
                    filters: ["done".to_owned()].into(),
                },
            ),
            (
                "issue",
                Route::Issue {
                    issue: "ISS-71".into(),
                },
            ),
            (
                "plugin",
                Route::Plugin {
                    address: PageAddress {
                        package: PackageId::new("calendar"),
                        page: ContributionId::new("agenda"),
                        params: [("day".into(), "Monday".into())].into(),
                    },
                },
            ),
        ]);
        assert_eq!(frame.targets.len(), expected.len());
        for (control, effect) in frame.targets {
            assert_eq!(
                effect,
                Effect::Navigate(expected[control.key.0.as_str()].clone()),
                "{}",
                control.key.0
            );
        }
        let Node::Stack { children, .. } = frame.plan.root() else {
            panic!("root stack")
        };
        assert!(
            matches!(&children[0], Node::Text { text, .. } if text == "left:right")
        );
    }
}
