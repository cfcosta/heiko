//! Composer wrappers can place a sealed native child without taking its actions.

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

pub use heiko_ui_client::composer::{FieldProps, Mode};
use heiko_ui_client::{
    ClientContribution,
    binding::{LocalControl, Owner},
    plan::{BindingRef, Limits, MountToken, Node, NodeKey, Plan},
    points::Point,
};
use mlua::{AnyUserData, Error, Lua, LuaSerdeExt, Table, UserData, Value};
use serde::Serialize;

use crate::{
    Cancellation,
    Failure,
    FailureKind,
    Phase,
    component::{output, snapshot},
    contributions::Collection,
};

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize)]
pub struct Props {
    pub compact: bool,
}

impl From<Props> for FieldProps {
    fn from(props: Props) -> Self {
        Self {
            compact: props.compact,
            mode: Mode::Run,
            media: None,
            model: None,
            slash: None,
            context: None,
        }
    }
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
    collection: Collection,
    id: ClientContribution,
}

struct Seal;
impl UserData for Seal {}

impl Wrapper {
    pub fn from_collection(
        collection: Collection,
        id: Option<&str>,
    ) -> Result<Self, Failure> {
        let id = collection.identity(Point::Composer, id)?;
        Ok(Self { collection, id })
    }

    pub fn identity(&self) -> &ClientContribution {
        &self.id
    }

    pub fn compose<'a>(
        &self,
        props: impl Into<FieldProps>,
        base: &'a Base,
        ancestry: &[Owner],
        cancel: &Cancellation,
    ) -> Result<Frame<'a>, Failure> {
        let props = props.into();
        let source = format!(
            "src/{}.luau contribution {:?}",
            self.collection.module(),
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

        let id = self.id.contribution.as_str();
        let chain = self.collection.wrappers(id);
        let (plan, token) =
            self.collection.render(id, cancel.clone(), |lua| {
                let props =
                    serde_json::to_value(props).map_err(Error::external)?;
                let mut layers = Vec::new();
                for (wrapper, render) in chain {
                    let (sealed, mut lower) = Lower::seal(lua)?;
                    let (node, token) = (|| -> mlua::Result<_> {
                        let value =
                            render.call((snapshot(lua, &props)?, sealed))?;
                        let decoded = lower.value(lua, value, 1)?;
                        let root: Node = Node::decode(output(lua, decoded)?)
                            .map_err(Error::external)?;
                        Ok((root, lower.used_token()))
                    })()
                    .map_err(|error| {
                        Error::runtime(format!("composer {wrapper:?}: {error}"))
                    })?;
                    layers.push((node, token));
                    if token.is_none() {
                        break;
                    }
                }
                let (mut node, native) =
                    layers.pop().expect("selected wrapper");
                for (parent, token) in layers.into_iter().rev() {
                    node = replace_mount(
                        parent,
                        token.expect("mounted wrapper"),
                        &mut Some(node),
                    );
                }
                let plan = Plan::new(node, Limits::default())
                    .map_err(Error::external)?;
                Ok((plan, native))
            })?;
        Ok(Frame {
            plan,
            mounted: token.map(|token| (token, base)),
        })
    }
}

pub(crate) fn discard_disabled<T>(
    plan: &Plan,
    bindings: &mut BTreeMap<BindingRef, LocalControl>,
    targets: &mut BTreeMap<LocalControl, T>,
) {
    for binding in plan.disabled_bindings() {
        if let Some(local) = bindings.remove(&binding) {
            targets.remove(&local);
        }
    }
}

fn replace_mount(
    node: Node,
    token: MountToken,
    child: &mut Option<Node>,
) -> Node {
    match node {
        Node::Mount { token: actual, .. } if actual == token => {
            child.take().expect("one sealed child")
        }
        Node::Styled { style, content } => Node::Styled {
            style,
            content: Box::new(replace_mount(*content, token, child)),
        },
        Node::Footer { footer, content } => Node::Footer {
            footer: Box::new(replace_mount(*footer, token, child)),
            content: Box::new(replace_mount(*content, token, child)),
        },
        Node::Header { header, content } => Node::Header {
            header: Box::new(replace_mount(*header, token, child)),
            content: Box::new(replace_mount(*content, token, child)),
        },
        Node::Split {
            width,
            rail,
            content,
        } => Node::Split {
            width,
            rail: Box::new(replace_mount(*rail, token, child)),
            content: Box::new(replace_mount(*content, token, child)),
        },
        Node::Stack { key, children } => Node::Stack {
            key,
            children: replace_children(children, token, child),
        },
        Node::Row { key, children } => Node::Row {
            key,
            children: replace_children(children, token, child),
        },
        node => node,
    }
}

fn replace_children(
    children: Vec<Node>,
    token: MountToken,
    child: &mut Option<Node>,
) -> Vec<Node> {
    children
        .into_iter()
        .map(|node| replace_mount(node, token, child))
        .collect()
}

#[derive(Clone)]
struct SealedMount {
    seal: AnyUserData,
    token: MountToken,
    used: bool,
}

impl SealedMount {
    fn new(lua: &Lua) -> mlua::Result<Self> {
        let token = NEXT_TOKEN
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
                value.checked_add(1)
            })
            .map(MountToken)
            .map_err(|_| Error::runtime("mount tokens exhausted"))?;
        Ok(Self {
            seal: lua.create_userdata(Seal)?,
            token,
            used: false,
        })
    }
}

pub(crate) struct Lower {
    base: SealedMount,
    named: BTreeMap<String, SealedMount>,
    remaining: usize,
}

impl Lower {
    pub(crate) fn seal(lua: &Lua) -> mlua::Result<(AnyUserData, Self)> {
        let base = SealedMount::new(lua)?;
        Ok((
            base.seal.clone(),
            Self {
                base,
                named: BTreeMap::new(),
                remaining: 8192,
            },
        ))
    }

    pub(crate) fn named(
        &mut self,
        lua: &Lua,
        name: &str,
    ) -> mlua::Result<AnyUserData> {
        if name.is_empty()
            || name == "base"
            || name.len() > 128
            || name.chars().any(char::is_control)
        {
            return Err(Error::runtime(format!(
                "invalid child mount name {name:?}"
            )));
        }
        let child = SealedMount::new(lua)?;
        let seal = child.seal.clone();
        self.named.insert(name.to_owned(), child);
        Ok(seal)
    }

    pub(crate) fn lend_editor(&self, overlay: &mut Self, name: &str) {
        if let Some(editor) = self.named.get(name) {
            overlay.named.insert(name.to_owned(), editor.clone());
        }
    }

    pub(crate) fn record_editor(&mut self, overlay: &Self, name: &str) {
        if let Some(editor) =
            overlay.named.get(name).filter(|editor| editor.used)
        {
            self.named.insert(name.to_owned(), editor.clone());
        }
    }

    pub(crate) fn used_children(
        &self,
    ) -> impl Iterator<Item = (&str, MountToken)> {
        self.named
            .iter()
            .filter(|(_, seal)| seal.used)
            .map(|(name, seal)| (name.as_str(), seal.token))
    }

    pub(crate) fn used_token(&self) -> Option<MountToken> {
        self.base.used.then_some(self.base.token)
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
        self.with_scoped_buttons(lua, value, depth, None, &mut |table, _| {
            lower_button(table)
        })
    }

    pub(crate) fn with_scoped_buttons(
        &mut self,
        lua: &Lua,
        value: Value,
        depth: usize,
        scope: Option<(&str, &str)>,
        lower_button: &mut impl FnMut(
            &Table,
            Option<(&str, &str)>,
        ) -> mlua::Result<Option<Value>>,
    ) -> mlua::Result<Value> {
        if depth > 40 || self.remaining == 0 {
            return Err(Error::runtime(
                "composer plan exceeds its structural limit",
            ));
        }
        self.remaining -= 1;
        match value {
            Value::UserData(received) => {
                if scope.is_some() {
                    return Err(Error::runtime(
                        "a virtual row cannot mount a native child",
                    ));
                }
                let pointer = received.to_pointer();
                let (key, seal) = if pointer == self.base.seal.to_pointer() {
                    ("base", &mut self.base)
                } else {
                    self.named
                        .iter_mut()
                        .find(|(_, mount)| mount.seal.to_pointer() == pointer)
                        .map(|(key, mount)| (key.as_str(), mount))
                        .ok_or_else(|| {
                            Error::runtime(
                                "invalid or expired composer mount token",
                            )
                        })?
                };
                if seal.used {
                    return Err(Error::runtime(format!(
                        "composer mount was used twice: {key}"
                    )));
                }
                seal.used = true;
                lua.to_value(&Node::Mount {
                    key: NodeKey(key.to_owned()),
                    token: seal.token,
                })
            }
            Value::Table(table) => {
                if matches!(table.raw_get::<Value>("piece")?, Value::String(piece) if piece == "mount")
                {
                    return Err(Error::runtime(
                        "composer mount must use the supplied base",
                    ));
                }
                if let Some(button) = lower_button(&table, scope)? {
                    return Ok(button);
                }
                if matches!(table.raw_get::<Value>("piece")?, Value::String(piece) if piece == "virtual_list")
                {
                    if scope.is_some() {
                        return Err(Error::runtime(
                            "virtual lists cannot be nested in rows",
                        ));
                    }
                    let list_key: String = table.raw_get("key")?;
                    let list: Table = table.raw_get("list")?;
                    let rows: Table = list.raw_get("rows")?;
                    if rows.raw_len() > heiko_ui_client::plan::MAX_VIRTUAL_ROWS
                        || rows.clone().pairs::<Value, Value>().count()
                            != rows.raw_len()
                    {
                        return Err(Error::runtime(
                            "virtual rows must be a bounded array",
                        ));
                    }
                    let lowered = lua.create_table()?;
                    lowered.set_metatable(Some(lua.array_metatable()))?;
                    for (index, row) in
                        rows.sequence_values::<Table>().enumerate()
                    {
                        let row = row?;
                        let row_id: String = row.raw_get("id")?;
                        let row = self.with_scoped_buttons(
                            lua,
                            Value::Table(row),
                            depth + 3,
                            Some((&list_key, &row_id)),
                            lower_button,
                        )?;
                        lowered.raw_set(index + 1, row)?;
                    }
                    let list = replace_table_field(
                        lua,
                        &list,
                        "rows",
                        Value::Table(lowered),
                    )?;
                    let table = replace_table_field(
                        lua,
                        &table,
                        "list",
                        Value::Table(list),
                    )?;
                    return Ok(Value::Table(table));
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
                        self.with_scoped_buttons(
                            lua,
                            child,
                            depth + 1,
                            scope,
                            lower_button,
                        )?,
                    )?;
                }
                Ok(Value::Table(replacement))
            }
            value => Ok(value),
        }
    }
}

pub(crate) fn replace_table_field(
    lua: &Lua,
    table: &Table,
    field: &str,
    replacement: Value,
) -> mlua::Result<Table> {
    let copy = lua.create_table()?;
    for pair in table.clone().pairs::<Value, Value>() {
        let (key, value) = pair?;
        let value = if matches!(&key, Value::String(name) if name == field) {
            replacement.clone()
        } else {
            value
        };
        copy.raw_set(key, value)?;
    }
    Ok(copy)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_client::{
        ContributionId,
        PackageId,
        RecordId,
        binding::Registry,
    };

    use super::*;
    use crate::Program;

    fn declarations(source: &str) -> Result<Collection, Failure> {
        Collection::load(
            Program::v1(
                PackageId::new("layout"),
                BTreeMap::from([("client".to_owned(), source.to_owned())]),
            ),
            "client".to_owned(),
            Default::default(),
            &Cancellation::default(),
        )
    }

    fn fixture(render: &str) -> Wrapper {
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.replace.composer {{ id="review-hint", render=function(props, base)
    {render}
end }}
"#
        );
        Wrapper::from_collection(declarations(&source).unwrap(), None).unwrap()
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
        let wrapper =
            Wrapper::from_collection(declarations(source).unwrap(), None)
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
    fn client_composer_collection_selects_exact_sibling_and_retains_native_owner()
     {
        use crate::status::{RunStatus, StatusLine, StatusSet};

        let valid = r#"ui.replace.composer {
            id = "selected",
            render = function(_, base) return base end,
        }"#;
        let failing = r#"ui.replace.composer {
            id = "faulty",
            render = function() error("fixture failure") end,
        }"#;
        let status = r#"ui.run_status {
            id = "status",
            render = function(run) return ui.status_line("Issue", run.issue) end,
        }"#;
        for (reversed, compact) in
            [(false, false), (false, true), (true, false), (true, true)]
        {
            let items = if reversed {
                [failing, status, valid]
            } else {
                [valid, status, failing]
            };
            let source = format!(
                "local ui = require('heiko').ui; return ui.contributions({{{}}})",
                items.join(", ")
            );
            let collection = declarations(&source).unwrap();
            let cancel = Cancellation::default();
            let base = base();
            assert!(
                Wrapper::from_collection(collection.clone(), None).is_err()
            );
            assert!(
                Wrapper::from_collection(collection.clone(), Some("status"))
                    .is_err()
            );
            let wrapper =
                Wrapper::from_collection(collection.clone(), Some("selected"))
                    .unwrap();
            assert_eq!(wrapper.identity().contribution.as_str(), "selected");
            let result = wrapper
                .compose(Props { compact }, &base, &[], &cancel)
                .unwrap();
            assert!(std::ptr::eq(result.mounted.unwrap().1, &base));
            assert!(
                Wrapper::from_collection(collection.clone(), Some("faulty"))
                    .unwrap()
                    .compose(Props { compact }, &base, &[], &cancel)
                    .is_err()
            );
            let status = StatusSet::from_collection(collection);
            let output = status.render(
                &RunStatus {
                    issue: Some("ISS-71".into()),
                },
                &cancel,
            );
            assert_eq!(output.len(), 1);
            assert_eq!(output[0].0.contribution.as_str(), "status");
            assert_eq!(
                output[0].1.as_ref().unwrap(),
                &Some(StatusLine {
                    text: "Issue".into(),
                    detail: Some("ISS-71".into())
                })
            );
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
        let (_, mut pass) = Lower::seal(&lua).unwrap();
        let failure = pass.value(&lua, Value::UserData(old), 1).unwrap_err();
        assert!(failure.to_string().contains("expired"));
    }

    #[test]
    fn client_composer_field_props_expose_mode_without_draft_for_all_three_surfaces()
     {
        let wrapper = fixture(
            r#"
assert(props.draft == nil and base ~= nil)
return ui.stack({ui.text("mode:" .. props.mode .. ":" .. tostring(props.compact)), base})
"#,
        );
        let base = base();
        let cancel = Cancellation::default();
        for (mode, expected_mode) in [
            (Mode::NewRun, "new_run"),
            (Mode::Run, "run"),
            (Mode::Preview, "preview"),
        ] {
            for compact in [false, true] {
                let frame = wrapper
                    .compose(
                        FieldProps {
                            compact,
                            mode,
                            media: None,
                            model: None,
                            slash: None,
                            context: None,
                        },
                        &base,
                        &[],
                        &cancel,
                    )
                    .unwrap();
                let (token, mounted) = frame.mounted.unwrap();
                assert!(std::ptr::eq(mounted, &base));
                let Node::Stack { children, .. } = frame.plan.root() else {
                    panic!("expected stack");
                };
                assert_eq!(
                    children,
                    &[
                        Node::Text {
                            key: None,
                            text: format!("mode:{expected_mode}:{compact}"),
                        },
                        Node::Mount {
                            key: NodeKey("base".to_owned()),
                            token,
                        },
                    ]
                );
            }
        }
    }
}
