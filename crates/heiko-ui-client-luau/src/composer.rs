//! Composer wrappers can place a sealed native child without taking its actions.

use std::sync::atomic::{AtomicU64, Ordering};

use heiko_ui_client::{
    ClientContribution,
    ContributionId,
    binding::{LocalControl, Owner},
    plan::{Limits, MountToken, Node, NodeKey, Plan},
    points::{Availability, Contribution, Point, Registry},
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
use serde::Serialize;

use crate::{
    Cancellation,
    ClientVm,
    Failure,
    FailureKind,
    Phase,
    Program,
    component::{output, snapshot},
    require,
};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Props {
    pub compact: bool,
}

/// The bundled composer keeps this identity across wrapper frames.
pub struct Base {
    pub owner: Owner,
    pub control: LocalControl,
}

pub struct Frame<'a> {
    pub plan: Plan,
    pub mounted: Option<(MountToken, &'a Base)>,
}

pub struct Wrapper {
    program: Program,
    module: String,
    id: ClientContribution,
}

struct Seal;
impl UserData for Seal {}

impl Wrapper {
    pub fn load(
        program: Program,
        module: String,
        cancel: &Cancellation,
    ) -> Result<Self, Failure> {
        let source = format!("src/{module}.luau");
        let mut vm = ClientVm::new(program.clone())?;
        let id = vm.evaluate(&source, Phase::Load, cancel.clone(), |lua| {
            let (id, _) = declaration(lua, &module)?;
            let id = ClientContribution {
                api: program.api,
                package: program.package.clone(),
                contribution: ContributionId::new(id),
            };
            Registry::new(vec![Contribution {
                id: id.clone(),
                point: Point::Composer,
                availability: Availability::Ready,
            }])
            .map_err(|error| Error::runtime(format!("{error:?}")))?;
            Ok(id)
        })?;
        Ok(Self {
            program,
            module,
            id,
        })
    }

    pub fn identity(&self) -> &ClientContribution {
        &self.id
    }

    pub fn compose<'a>(
        &self,
        props: Props,
        base: &'a Base,
        ancestry: &[Owner],
        cancel: &Cancellation,
    ) -> Result<Frame<'a>, Failure> {
        let source = format!(
            "src/{}.luau contribution {:?}",
            self.module,
            self.id.contribution.as_str()
        );
        if ancestry.contains(&base.owner)
            || (self.id.package == base.owner.package
                && self.id.contribution == base.owner.contribution)
        {
            return Err(Failure {
                package: self.id.package.clone(),
                source,
                phase: Phase::View,
                kind: FailureKind::Runtime,
                message: "recursive composer mount".to_owned(),
            });
        }

        let mut vm = ClientVm::new(self.program.clone())?;
        let (plan, mounted) =
            vm.evaluate(&source, Phase::View, cancel.clone(), |lua| {
                let (id, render) = declaration(lua, &self.module)?;
                if id != self.id.contribution.as_str() {
                    return Err(Error::runtime(
                        "composer replacement changed its identity",
                    ));
                }
                let (sealed, mut pass) = Lower::seal(lua)?;
                let props =
                    serde_json::to_value(props).map_err(Error::external)?;
                let result = render.call((snapshot(lua, &props)?, sealed))?;
                let decoded = pass.value(lua, result, 1)?;
                let root: Node = serde_json::from_value(output(lua, decoded)?)
                    .map_err(Error::external)?;
                let plan = Plan::new(root, Limits::default())
                    .map_err(Error::external)?;
                Ok((plan, pass.used_token().map(|token| (token, base))))
            })?;
        Ok(Frame { plan, mounted })
    }
}

fn declaration(lua: &Lua, module: &str) -> mlua::Result<(String, Function)> {
    let value = Table::from_lua(require(lua, module)?, lua)?;
    let point: String = value.raw_get("point")?;
    let id: String = value.raw_get("id")?;
    if point != "composer" || value.pairs::<Value, Value>().count() != 3 {
        return Err(Error::runtime(format!(
            "contribution {id:?}: expected a composer replacement"
        )));
    }
    Ok((id, value.raw_get("render")?))
}

pub(crate) struct Lower {
    sealed: AnyUserData,
    token: MountToken,
    used: bool,
    remaining: usize,
}

impl Lower {
    pub(crate) fn seal(lua: &Lua) -> mlua::Result<(AnyUserData, Self)> {
        let token = NEXT_TOKEN
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map(MountToken)
            .map_err(|_| Error::runtime("mount tokens exhausted"))?;
        let sealed = lua.create_userdata(Seal)?;
        Ok((
            sealed.clone(),
            Self {
                sealed,
                token,
                used: false,
                remaining: 8192,
            },
        ))
    }

    pub(crate) fn used_token(&self) -> Option<MountToken> {
        self.used.then_some(self.token)
    }

    fn value(
        &mut self,
        lua: &Lua,
        value: Value,
        depth: usize,
    ) -> mlua::Result<Value> {
        self.with_buttons(lua, value, depth, &mut |_| Ok(None))
    }

    pub(crate) fn with_buttons(
        &mut self,
        lua: &Lua,
        value: Value,
        depth: usize,
        lower_button: &mut impl FnMut(&Table) -> mlua::Result<Option<Value>>,
    ) -> mlua::Result<Value> {
        if depth > 40 || self.remaining == 0 {
            return Err(Error::runtime(
                "composer plan exceeds its structural limit",
            ));
        }
        self.remaining -= 1;
        match value {
            Value::UserData(received) => {
                if received.to_pointer() != self.sealed.to_pointer() {
                    return Err(Error::runtime(
                        "invalid or expired composer mount token",
                    ));
                }
                if self.used {
                    return Err(Error::runtime(
                        "composer mount was used twice",
                    ));
                }
                self.used = true;
                lua.to_value(&Node::Mount {
                    key: NodeKey("base".to_owned()),
                    token: self.token,
                })
            }
            Value::Table(table) => {
                if matches!(table.raw_get::<Value>("piece")?, Value::String(piece) if piece == "mount")
                {
                    return Err(Error::runtime(
                        "composer mount must use the supplied base",
                    ));
                }
                if let Some(button) = lower_button(&table)? {
                    return Ok(button);
                }
                let replacement = lua.create_table()?;
                if table
                    .metatable()
                    .is_some_and(|meta| meta == lua.array_metatable())
                {
                    replacement.set_metatable(Some(lua.array_metatable()))?;
                }
                for pair in table.pairs::<Value, Value>() {
                    let (key, child) = pair?;
                    replacement.raw_set(
                        key,
                        self.with_buttons(lua, child, depth + 1, lower_button)?,
                    )?;
                }
                Ok(Value::Table(replacement))
            }
            value => Ok(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::{PackageId, RecordId, binding::Registry};

    use super::*;

    fn fixture(render: &str) -> Wrapper {
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.replace.composer {{ id="review-hint", render=function(props, base)
    {render}
end }}
"#
        );
        Wrapper::load(
            Program::v1(
                PackageId::new("layout"),
                BTreeMap::from([("client".to_owned(), source)]),
            ),
            "client".to_owned(),
            &Cancellation::default(),
        )
        .unwrap()
    }

    fn base() -> Base {
        Base {
            owner: Owner {
                window: 1,
                surface: "run-composer".to_owned(),
                package: PackageId::new("heiko"),
                contribution: ContributionId::new("composer"),
                project: Some("work".to_owned()),
            },
            control: LocalControl {
                entity: Some(RecordId::new("r-71")),
                key: NodeKey("send".to_owned()),
            },
        }
    }

    #[test]
    fn client_composer_types_load_the_documented_wrapper_and_keep_its_native_child()
     {
        let source =
            include_str!("../../../docs/research/luau-plugin-authoring.md")
                .split_once("## Wrap a component")
                .unwrap()
                .1
                .split_once("```luau\n")
                .unwrap()
                .1
                .split_once("```")
                .unwrap()
                .0;
        let cancel = Cancellation::default();
        let wrapper = Wrapper::load(
            Program::v1(
                PackageId::new("example"),
                BTreeMap::from([("client".into(), source.to_owned())]),
            ),
            "client".into(),
            &cancel,
        )
        .unwrap();
        let base = base();
        for compact in [true, false] {
            let frame = wrapper
                .compose(Props { compact }, &base, &[], &cancel)
                .unwrap();
            let (token, mounted) = frame.mounted.unwrap();
            assert!(std::ptr::eq(mounted, &base));
            let child = Node::Mount {
                key: NodeKey("base".to_owned()),
                token,
            };
            if compact {
                assert_eq!(frame.plan.root(), &child);
            } else {
                let Node::Stack { children, .. } = frame.plan.root() else {
                    panic!("wide wrapper must decorate a stack");
                };
                assert_eq!(
                    children,
                    &[
                        Node::Text {
                            key: None,
                            text: "Check the selected project before sending."
                                .into()
                        },
                        child,
                    ]
                );
            }
        }
    }

    #[test]
    fn client_base_mount_retains_bundled_owner_and_binding_with_or_without_a_hint()
     {
        let wrapper = fixture(
            r#"
assert(props.draft == nil and base ~= nil)
if props.compact then return base end
return ui.stack({ui.text("Check project"), base})
"#,
        );
        let base = base();
        let mut native = Registry::default();
        let id = native.mount(base.owner.clone()).unwrap();
        let handle = native
            .paint(id, [(base.control.clone(), "send:r-71")])
            .unwrap()[&base.control];
        let stable = native.control_key(id, &base.control).unwrap();
        let cancel = Cancellation::default();
        for compact in [false, true, false] {
            let frame = wrapper
                .compose(Props { compact }, &base, &[], &cancel)
                .unwrap();
            let (token, mounted) = frame.mounted.unwrap();
            let button = Node::Mount {
                key: NodeKey("base".to_owned()),
                token,
            };
            if compact {
                assert_eq!(frame.plan.root(), &button);
            } else {
                let Node::Stack { children, .. } = frame.plan.root() else {
                    panic!("stack")
                };
                assert_eq!(
                    children,
                    &[
                        Node::Text {
                            key: None,
                            text: "Check project".to_owned()
                        },
                        button
                    ]
                );
            }
            assert_eq!(mounted.owner, stable.owner);
            assert_eq!(mounted.control, stable.local);
            assert_eq!(
                native.resolve(&mounted.owner, handle),
                Some(&"send:r-71")
            );
        }
        let replace = fixture("return ui.text('replacement')");
        assert!(
            replace
                .compose(Props { compact: false }, &base, &[], &cancel)
                .unwrap()
                .mounted
                .is_none()
        );
    }

    #[test]
    fn client_base_mount_rejects_forged_repeated_expired_and_recursive_mounts()
    {
        let base = base();
        let cancel = Cancellation::default();
        for (script, reason) in [
            ("return ui.stack({base, base})", "twice"),
            (
                "return {piece='mount', key='base',token=1}",
                "supplied base",
            ),
            ("return base.draft", "index"),
        ] {
            let result = fixture(script).compose(
                Props { compact: false },
                &base,
                &[],
                &cancel,
            );
            let failure = result.err().unwrap();
            assert!(failure.message.contains(reason), "{failure}");
        }
        let recursive = fixture("return base")
            .compose(
                Props { compact: false },
                &base,
                std::slice::from_ref(&base.owner),
                &cancel,
            )
            .err()
            .unwrap();
        assert!(recursive.message.contains("recursive"));

        let lua = Lua::new();
        let old = lua.create_userdata(Seal).unwrap();
        let issued = lua.create_userdata(Seal).unwrap();
        let mut pass = Lower {
            sealed: issued,
            token: MountToken(2),
            used: false,
            remaining: 12,
        };
        let failure = pass.value(&lua, Value::UserData(old), 1).unwrap_err();
        assert!(failure.to_string().contains("expired"));
    }
}
