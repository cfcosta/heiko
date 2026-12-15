//! Loads a Luau root into a plan with sealed navigation and body bindings.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use heiko_ui_client::{
    ClientContribution,
    RecordId,
    activation::Effect,
    binding::{LocalControl, MountId},
    plan::{
        BindingRef,
        Limits,
        MountToken,
        Node,
        NodeKey,
        Plan,
        VirtualViewport,
    },
    points::Point,
    route::{Route, Tab},
    search,
    secret_entry,
};
use mlua::{AnyUserData, Error, Lua, LuaSerdeExt, Table, UserData, Value};
use serde_json::Value as Data;

use crate::{Cancellation, Failure, Program, contributions::Collection};

/// Typed window props passed from Rust to the Luau root renderer without
/// round-tripping through a `serde_json::Value` DOM.
pub trait WindowView: serde::Serialize {
    /// Returns a reference to the typed view struct for prop `name`, if
    /// present (e.g. `"issues_board"` -> `&issues_board::View`).
    fn typed_prop(&self, _name: &str) -> Option<&dyn std::any::Any> {
        None
    }

    /// Fallback JSON lookup used only by `serde_json::Value` test fixtures.
    fn json_prop(&self, _name: &str) -> Option<&Data> {
        None
    }
}

impl WindowView for Data {
    fn json_prop(&self, name: &str) -> Option<&Data> {
        self.get(name).filter(|value| !value.is_null())
    }
}

/// A declarative shortcut names a current control. Native code resolves the
/// chord and the live handle before it can dispatch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Shortcut {
    pub chord: String,
    pub control: NodeKey,
}

#[derive(Clone)]
pub struct Root {
    collection: Collection,
    identity: ClientContribution,
}

pub struct Frame {
    pub plan: Plan,
    pub body: Option<MountToken>,
    pub children: BTreeMap<MountToken, MountId>,
    pub bindings: BTreeMap<BindingRef, LocalControl>,
    pub targets: BTreeMap<LocalControl, Effect>,
    pub row_revisions: BTreeMap<LocalControl, String>,
    pub base_controls: BTreeSet<LocalControl>,
    pub overlays: BTreeMap<NodeKey, Overlay>,
    pub search: Option<Search>,
}

pub struct Search {
    pub header: Plan,
    pub results: Plan,
    pub selected: Option<String>,
    pub previous: Option<String>,
    pub next: Option<String>,
    pub controls: BTreeSet<LocalControl>,
}

pub const MAX_OPEN_OVERLAYS: usize = 2;
const MAX_DECLARED_OVERLAYS: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayKind {
    Popover,
    Sheet,
    Drawer,
}

pub struct Overlay {
    pub anchor: LocalControl,
    pub alternate_anchor: Option<LocalControl>,
    pub label: String,
    pub kind: OverlayKind,
    pub plan: Plan,
    pub controls: BTreeSet<LocalControl>,
}

impl Overlay {
    pub fn anchors(&self) -> impl Iterator<Item = &LocalControl> {
        std::iter::once(&self.anchor).chain(self.alternate_anchor.as_ref())
    }
}

impl Frame {
    /// An overlay may open only from the action bound to its live anchor.
    pub fn can_open_from(
        &self,
        id: &NodeKey,
        current: &BTreeSet<LocalControl>,
        anchor: &LocalControl,
    ) -> bool {
        self.overlays.get(id).is_some_and(|overlay| {
            current.contains(anchor)
                && overlay.anchors().any(|candidate| candidate == anchor)
                && self.targets.get(anchor)
                    == Some(&Effect::OpenOverlay(id.clone()))
        })
    }
}

#[derive(Clone)]
struct Navigation {
    frame: Arc<()>,
    key: String,
    effect: Effect,
}

impl UserData for Navigation {}

impl Root {
    pub fn load(program: Program, module: String) -> Result<Self, Failure> {
        let collection = Collection::load(
            program,
            module,
            BTreeMap::new(),
            &Cancellation::default(),
        )?;
        Self::from_collection(collection, None)
    }

    pub fn from_collection(
        collection: Collection,
        id: Option<&str>,
    ) -> Result<Self, Failure> {
        let identity = collection.identity(Point::Root, id)?;
        Ok(Self {
            collection,
            identity,
        })
    }

    pub fn identity(&self) -> &ClientContribution {
        &self.identity
    }

    pub fn shortcuts(&self) -> &[Shortcut] {
        self.collection.root(self.identity.contribution.as_str()).1
    }

    pub fn validation_summary(&self) -> String {
        format!(
            "{} src/{}.luau contribution {:?} (Validate) · invalid window plan",
            self.identity.package.as_str(),
            self.collection.module(),
            self.identity.contribution.as_str(),
        )
    }

    /// Runs the form reducer in the selected package's budgeted client VM.
    pub fn start_agent_form(
        &self,
        instance: &str,
        draft: &Data,
    ) -> Result<Data, Failure> {
        self.collection.render(
            self.identity.contribution.as_str(),
            Cancellation::default(),
            |lua| {
                let module = agent_reducer(lua)?;
                let init: mlua::Function = module.raw_get("init")?;
                let model: Value =
                    init.call((instance, snapshot(lua, draft)?))?;
                output(lua, model)
            },
        )
    }

    pub fn reduce_agent_form(
        &self,
        model: &Data,
        event: &Data,
    ) -> Result<(Data, Option<Data>), Failure> {
        self.collection.render(
            self.identity.contribution.as_str(),
            Cancellation::default(),
            |lua| {
                let module = agent_reducer(lua)?;
                let update: mlua::Function = module.raw_get("update")?;
                let (model, event): (Value, Value) = update
                    .call((snapshot(lua, model)?, snapshot(lua, event)?))?;
                let event = (!matches!(event, Value::Nil))
                    .then(|| output(lua, event))
                    .transpose()?;
                Ok((output(lua, model)?, event))
            },
        )
    }

    pub fn agent_form_name(
        &self,
        name: &str,
        purpose: &str,
    ) -> Result<String, Failure> {
        self.collection.render(
            self.identity.contribution.as_str(),
            Cancellation::default(),
            |lua| {
                let Value::Table(module) =
                    crate::require(lua, "new-agent-form")?
                else {
                    return Err(Error::runtime(
                        "New Agent form has no name rules",
                    ));
                };
                let name_for: mlua::Function = module.raw_get("name_for")?;
                name_for.call((name, purpose))
            },
        )
    }

    pub fn render<V: WindowView>(&self, view: &V) -> Result<Frame, Failure> {
        self.render_with_children(view, &BTreeMap::new())
    }

    /// Positions already authenticated instances, retaining native ownership.
    pub fn render_with_children<V: WindowView>(
        &self,
        view: &V,
        children: &BTreeMap<String, MountId>,
    ) -> Result<Frame, Failure> {
        self.render_window(view, children, &BTreeMap::new(), None)
    }

    pub fn render_window<V: WindowView>(
        &self,
        view: &V,
        children: &BTreeMap<String, MountId>,
        viewports: &BTreeMap<NodeKey, VirtualViewport>,
        secret: Option<&secret_entry::Offer>,
    ) -> Result<Frame, Failure> {
        let id = self.identity.contribution.as_str();
        self.collection.render(id, Cancellation::default(), |lua| {
            let (render, _) = self.collection.root(id);
            let (sealed, mut lower) = Lower::seal(lua)?;
            if children.len() > 64
                || children
                    .values()
                    .collect::<std::collections::BTreeSet<_>>()
                    .len()
                    != children.len()
            {
                return Err(Error::runtime(
                    "invalid or duplicate root child mount",
                ));
            }
            let slots = lua.create_table()?;
            for name in children.keys() {
                slots.raw_set(name.as_str(), lower.named(lua, name)?)?;
            }
            slots.set_readonly(true);
            let frame = Arc::new(());
            let search_view: Option<search::View> =
                parse_view_prop(view, "search")?;
            let value = render.call((
                snapshot_window_props(lua, view, viewports, secret)?,
                navigation(
                    lua,
                    &frame,
                    view,
                    secret.cloned(),
                    search_view.clone(),
                )?,
                sealed,
                slots,
            ))?;
            let mut bindings = BTreeMap::new();
            let mut targets = BTreeMap::new();
            let mut dispatch_index = 0_usize;
            let mut register_effect = |effect: Effect, local: LocalControl| {
                if targets.insert(local.clone(), effect).is_some() {
                    return Err(Error::runtime(
                        "root repeats a navigation control key",
                    ));
                }
                let binding = BindingRef(bindings.len() as u64 + 1);
                bindings.insert(binding, local);
                Ok(binding)
            };
            let mut decode = |lower: &mut Lower, value| {
                let value = lower.with_scoped_buttons(
                    lua,
                    value,
                    1,
                    None,
                    &mut |node, scope| {
                        let Value::String(piece) =
                            node.raw_get::<Value>("piece")?
                        else {
                            return Ok(None);
                        };
                        if piece == "graph" {
                            return lower_graph(
                                lua,
                                node,
                                scope,
                                &mut |raw, local| {
                                    let action = raw.borrow::<Navigation>()?;
                                    if !Arc::ptr_eq(&action.frame, &frame) {
                                        return Err(Error::runtime(
                                            "navigation control uses an expired frame",
                                        ));
                                    }
                                    register_effect(action.effect.clone(), local)
                                },
                            )
                            .map(Some);
                        }
                        if piece == "input" {
                            let submit_value: Value = node.raw_get("submit")?;
                            if scope.is_none()
                                && matches!(submit_value, Value::Nil)
                            {
                                return Ok(None);
                            }
                            let key: String = node.raw_get("key")?;
                            let key = scoped_key(scope, key);
                            let label: String = node.raw_get("label")?;
                            let field: String = node.raw_get("field")?;
                            let secret: bool = node
                                .raw_get::<Option<bool>>("secret")?
                                .unwrap_or(false);
                            let placeholder: Option<String> =
                                node.raw_get("placeholder")?;
                            let submit = match submit_value {
                                Value::Nil => None,
                                Value::UserData(raw) => {
                                    let action = raw.borrow::<Navigation>()?;
                                    if !Arc::ptr_eq(&action.frame, &frame) {
                                        return Err(Error::runtime(
                                            "navigation control uses an expired frame",
                                        ));
                                    }
                                    Some(register_effect(
                                        action.effect.clone(),
                                        LocalControl {
                                            entity: scope.map(|(_, id)| {
                                                RecordId::new(id.to_owned())
                                            }),
                                            key: key.clone(),
                                        },
                                    )?)
                                }
                                Value::Table(table) => {
                                    let payload =
                                        output(lua, Value::Table(table))?;
                                    Some(register_effect(
                                        Effect::Dispatch(payload),
                                        LocalControl {
                                            entity: scope.map(|(_, id)| {
                                                RecordId::new(id.to_owned())
                                            }),
                                            key: key.clone(),
                                        },
                                    )?)
                                }
                                _ => {
                                    return Err(Error::runtime(
                                        "input submit needs a native action binding or dispatch table",
                                    ));
                                }
                            };
                            return lua
                                .to_value(&Node::Input {
                                    key,
                                    label,
                                    field,
                                    secret,
                                    placeholder,
                                    submit,
                                })
                                .map(Some);
                        }
                        if piece != "button" {
                            return Ok(None);
                        }
                        let label: String = node.raw_get("label")?;
                        let explicit_key: Option<String> =
                            node.raw_get("key")?;
                        let (key, effect) =
                            match node.raw_get::<Value>("binding")? {
                                Value::UserData(raw) => {
                                    let action = raw.borrow::<Navigation>()?;
                                    if !Arc::ptr_eq(&action.frame, &frame) {
                                        return Err(Error::runtime(
                                            "navigation control uses an expired frame",
                                        ));
                                    }
                                    let key = explicit_key
                                        .unwrap_or_else(|| action.key.clone());
                                    (key, action.effect.clone())
                                }
                                Value::Table(table) => {
                                    let payload =
                                        output(lua, Value::Table(table))?;
                                    let key = explicit_key.unwrap_or_else(|| {
                                        let idx = dispatch_index;
                                        dispatch_index += 1;
                                        format!("dispatch:{idx}")
                                    });
                                    (key, Effect::Dispatch(payload))
                                }
                                _ => {
                                    return Err(Error::runtime(
                                        "button needs a native action binding or dispatch table",
                                    ));
                                }
                            };
                        let key = scoped_key(scope, key);
                        let binding = register_effect(
                            effect,
                            LocalControl {
                                entity: scope.map(|(_, id)| {
                                    RecordId::new(id.to_owned())
                                }),
                                key: key.clone(),
                            },
                        )?;
                        lua.to_value(&Node::Button {
                            key,
                            label,
                            binding,
                        })
                        .map(Some)
                    },
                )?;
                let root_node = Node::decode(output(lua, value)?)
                    .map_err(Error::external)?;
                Plan::new(root_node, Limits::default()).map_err(Error::external)
            };
            let (value, definitions, search_definition) = window(value)?;
            let plan = decode(&mut lower, value)?;
            let editor = heiko_ui_client::project_picker::NAME_EDITOR_SLOT;
            if lower.used_children().any(|(name, _)| name == editor) {
                return Err(Error::runtime(
                    "the project name editor requires the create dialog",
                ));
            }
            let mut overlays = BTreeMap::new();
            let mut list_keys: BTreeSet<_> = plan.virtual_lists().into_iter().cloned().collect();
            for definition in definitions {
                let spec = parse_overlay(lua, &definition)?;
                let content = definition.raw_get("content")?;
                let (_, mut overlay_lower) = Lower::seal(lua)?;
                // The create dialog can place its sealed name editor, and the
                // inspector drawer can place its scoped panel slot. The base
                // body and other named native children remain unavailable.
                let lent_slot =
                    if spec.id.0 == heiko_ui_client::project_picker::OVERLAY {
                        Some(editor)
                    } else if spec.id.0 == "inspector-drawer" {
                        Some("native/inspector-panel")
                    } else {
                        None
                    };
                if let Some(slot) = lent_slot {
                    lower.lend_editor(&mut overlay_lower, slot);
                }
                let overlay_plan = decode(&mut overlay_lower, content)?;
                if let Some(slot) = lent_slot {
                    lower.record_editor(&overlay_lower, slot);
                }
                let lists = overlay_plan.virtual_lists();
                if !lists.is_empty() && spec.kind != OverlayKind::Drawer {
                    return Err(Error::runtime(
                        "virtual lists require a window body or drawer viewport",
                    ));
                }
                if lists.into_iter().any(|key| !list_keys.insert(key.clone())) {
                    return Err(Error::runtime("window repeats a virtual list key"));
                }
                let old = overlays.insert(
                    spec.id,
                    Overlay {
                        anchor: LocalControl {
                            key: spec.anchor,
                            entity: None,
                        },
                        alternate_anchor: spec.alternate_anchor.map(|key| LocalControl { key, entity: None }),
                        label: spec.label,
                        kind: spec.kind,
                        controls: BTreeSet::new(),
                        plan: overlay_plan,
                    },
                );
                if old.is_some() {
                    return Err(Error::runtime("window repeats an overlay ID"));
                }
            }
            let mut search = search_definition.map(|definition| {
                let view = search_view.as_ref().ok_or_else(|| {
                    Error::runtime("search must be open to render its palette")
                })?;
                for name in definition.clone().pairs::<String, Value>() {
                    match name?.0.as_str() {
                        "header" | "results" | "selected" | "previous" | "next" => {}
                        _ => return Err(Error::runtime("unexpected search palette field")),
                    }
                }
                let position = |key| -> mlua::Result<Option<String>> {
                    let id: Option<String> = definition.raw_get(key)?;
                    if id.as_ref().is_some_and(|id| !view.contains(id)) {
                        return Err(Error::runtime("search selection is outside the current results"));
                    }
                    Ok(id)
                };
                let (_, mut search_lower) = Lower::seal(lua)?;
                let header = decode(&mut search_lower, definition.raw_get("header")?)?;
                let results = decode(&mut search_lower, definition.raw_get("results")?)?;
                if !header.virtual_lists().is_empty() || !results.virtual_lists().is_empty() {
                    return Err(Error::runtime("the search palette already bounds and scrolls its results"));
                }
                Ok(Search {
                    header,
                    results,
                    selected: position("selected")?,
                    previous: position("previous")?,
                    next: position("next")?,
                    controls: BTreeSet::new(),
                })
            }).transpose()?;
            let mut row_revisions = BTreeMap::new();
            let base_controls = collect_controls(
                &plan,
                &mut bindings,
                &mut targets,
                &mut row_revisions,
            );
            for overlay in overlays.values_mut() {
                overlay.controls = collect_controls(
                    &overlay.plan,
                    &mut bindings,
                    &mut targets,
                    &mut row_revisions,
                );
            }
            if let Some(search) = &mut search {
                for plan in [&search.header, &search.results] {
                    search.controls.extend(collect_controls(
                        plan, &mut bindings, &mut targets, &mut row_revisions,
                    ));
                }
            }
            if targets.iter().any(|(local, effect)| {
                matches!(effect, Effect::Search(_))
                    != search.as_ref().is_some_and(|search| search.controls.contains(local))
            }) {
                return Err(Error::runtime("search actions require the active search palette"));
            }
            Ok(Frame {
                plan,
                body: lower.used_token(),
                children: lower
                    .used_children()
                    .map(|(name, token)| (token, children[name]))
                    .collect(),
                bindings,
                targets,
                row_revisions,
                base_controls,
                overlays,
                search,
            })
        })
    }
}

fn scoped_key(scope: Option<(&str, &str)>, key: String) -> NodeKey {
    match scope {
        Some((list, id)) => {
            NodeKey(format!("list:{}:{list}{}:{id}{key}", list.len(), id.len()))
        }
        None => NodeKey(key),
    }
}

fn window(value: Value) -> mlua::Result<(Value, Vec<Table>, Option<Table>)> {
    let Value::Table(table) = &value else {
        return Ok((value, Vec::new(), None));
    };
    if !matches!(table.raw_get::<Value>("piece")?, Value::String(kind) if kind == "window")
    {
        return Ok((value, Vec::new(), None));
    }
    let search: Option<Table> = table.raw_get("search")?;
    if table.pairs::<Value, Value>().count()
        != 3 + usize::from(search.is_some())
    {
        return Err(Error::runtime("unexpected root window fields"));
    }
    let overlays: Table = table.raw_get("overlays")?;
    let len = overlays.raw_len();
    if len > MAX_DECLARED_OVERLAYS
        || overlays.clone().pairs::<Value, Value>().count() != len
    {
        return Err(Error::runtime("expected a bounded list of overlays"));
    }
    let definitions = (1..=len)
        .map(|index| overlays.raw_get(index))
        .collect::<mlua::Result<Vec<_>>>()?;
    Ok((table.raw_get("body")?, definitions, search))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct OverlaySpec {
    id: NodeKey,
    anchor: NodeKey,
    alternate_anchor: Option<NodeKey>,
    label: String,
    kind: OverlayKind,
}

fn parse_overlay(lua: &Lua, table: &Table) -> mlua::Result<OverlaySpec> {
    let fields = lua.create_table()?;
    for item in table.pairs::<Value, Value>() {
        let (key, value) = item?;
        if !matches!(&key, Value::String(name) if name == "content") {
            fields.raw_set(key, value)?;
        }
    }
    let spec: OverlaySpec = decode_output(lua, Value::Table(fields))?;
    for value in [&spec.id.0, &spec.anchor.0, &spec.label]
        .into_iter()
        .chain(spec.alternate_anchor.as_ref().map(|key| &key.0))
    {
        if value.trim().is_empty()
            || value.len() > 256
            || value.chars().any(char::is_control)
        {
            return Err(Error::runtime(
                "invalid overlay ID, anchor or accessible label",
            ));
        }
    }
    if spec.alternate_anchor.as_ref() == Some(&spec.anchor) {
        return Err(Error::runtime("overlay repeats its anchor"));
    }
    Ok(spec)
}

fn collect_controls(
    plan: &Plan,
    bindings: &mut BTreeMap<BindingRef, LocalControl>,
    targets: &mut BTreeMap<LocalControl, Effect>,
    revisions: &mut BTreeMap<LocalControl, String>,
) -> BTreeSet<LocalControl> {
    fn collect<'a>(
        node: &'a Node,
        revision: Option<&'a str>,
        found: &mut Vec<(BindingRef, Option<&'a str>)>,
    ) {
        match node {
            Node::Styled { content, .. } => collect(content, revision, found),
            Node::Split { rail, content, .. }
            | Node::Header {
                header: rail,
                content,
            }
            | Node::Footer {
                footer: rail,
                content,
            } => {
                collect(rail, revision, found);
                collect(content, revision, found);
            }
            Node::Button { binding, .. }
            | Node::Input {
                submit: Some(binding),
                ..
            } => found.push((*binding, revision)),
            Node::Graph { nodes, .. } => found.extend(
                nodes
                    .iter()
                    .filter_map(|item| Some((item.binding?, revision))),
            ),
            Node::Row { children, .. } | Node::Stack { children, .. } => {
                for child in children {
                    collect(child, revision, found);
                }
            }
            Node::VirtualList { list, .. } => {
                for row in &list.rows {
                    collect(&row.content, Some(&list.revision), found);
                }
            }
            _ => {}
        }
    }
    discard_disabled(plan, bindings, targets);
    let mut found = Vec::new();
    collect(plan.root(), None, &mut found);
    found
        .into_iter()
        .filter_map(|(binding, revision)| {
            let local = bindings.get(&binding)?.clone();
            if let Some(revision) = revision {
                revisions.insert(local.clone(), revision.to_owned());
            }
            Some(local)
        })
        .collect()
}

fn lower_graph(
    lua: &Lua,
    graph: &Table,
    scope: Option<(&str, &str)>,
    bind: &mut impl FnMut(AnyUserData, LocalControl) -> mlua::Result<BindingRef>,
) -> mlua::Result<Value> {
    use heiko_ui_client::{RecordId, plan::graph_control_key};

    let key = scoped_key(scope, graph.raw_get("key")?);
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
        } else if field == "key" {
            copy.raw_set(field, key.0.as_str())?;
        } else {
            copy.raw_set(field, value)?;
        }
    }
    Ok(Value::Table(copy))
}

fn snapshot_window_props<V: WindowView>(
    lua: &Lua,
    view: &V,
    viewports: &BTreeMap<NodeKey, VirtualViewport>,
    secret: Option<&secret_entry::Offer>,
) -> mlua::Result<Value> {
    fn freeze(value: &Value) -> mlua::Result<()> {
        if let Value::Table(table) = value {
            for pair in table.pairs::<Value, Value>() {
                freeze(&pair?.1)?;
            }
            table.set_readonly(true);
        }
        Ok(())
    }

    let value = lua.to_value(view)?;
    if let Value::Table(ref table) = value {
        table.raw_set("virtual_lists", lua.to_value(viewports)?)?;
        if let Some(secret) = secret {
            table.raw_set("secret_entry", lua.to_value(&secret.view)?)?;
        } else {
            table.raw_set("secret_entry", Value::Nil)?;
        }
    }
    freeze(&value)?;
    Ok(value)
}

fn parse_view_prop<T: serde::de::DeserializeOwned + Clone + 'static>(
    view: &impl WindowView,
    key: &str,
) -> mlua::Result<Option<T>> {
    if let Some(typed) = view.typed_prop(key) {
        return Ok(typed.downcast_ref::<T>().cloned());
    }
    view.json_prop(key)
        .map(T::deserialize)
        .transpose()
        .map_err(Error::external)
}

fn nav_effect(
    lua: &Lua,
    frame: &Arc<()>,
    key: String,
    effect: Effect,
) -> mlua::Result<AnyUserData> {
    lua.create_userdata(Navigation {
        frame: frame.clone(),
        key,
        effect,
    })
}

fn bind_view_action<V, A>(
    lua: &Lua,
    nav: &Table,
    frame: &Arc<()>,
    parsed: Option<V>,
    nav_name: &str,
    unavailable: &'static str,
    bind: impl Fn(&V, A) -> Option<(String, Effect)> + Send + 'static,
) -> mlua::Result<()>
where
    V: Send + 'static,
    A: serde::de::DeserializeOwned,
{
    let Some(parsed) = parsed else {
        return Ok(());
    };
    let current = frame.clone();
    nav.raw_set(
        nav_name,
        lua.create_function(move |lua, value: Value| {
            let action: A = decode_output(lua, value)?;
            let (key, effect) = bind(&parsed, action)
                .ok_or_else(|| Error::runtime(unavailable))?;
            nav_effect(lua, &current, key, effect)
        })?,
    )
}

fn bind_slice<S: heiko_ui_client::slice::ClientSlice>(
    lua: &Lua,
    nav: &Table,
    frame: &Arc<()>,
    view: &impl WindowView,
) -> mlua::Result<()>
where
    S::View: Clone,
{
    bind_view_action::<S::View, S::Action>(
        lua,
        nav,
        frame,
        parse_view_prop(view, S::PROP)?,
        S::NAV,
        S::UNAVAILABLE,
        |view, action| {
            let binding = S::bind(view, action)?;
            Some((S::key(&binding), S::into_effect(binding)))
        },
    )
}

fn absent_nav_unavailable(name: &str) -> Option<&'static str> {
    macro_rules! check_registered_slice {
        ($slice:ty) => {
            if name == <$slice as heiko_ui_client::slice::ClientSlice>::NAV {
                return Some(
                    <$slice as heiko_ui_client::slice::ClientSlice>::UNAVAILABLE,
                );
            }
        };
    }
    heiko_ui_client::for_each_client_slice!(check_registered_slice);

    match name {
        "workspace_repository" => {
            Some("repository is not available to this workspace filter")
        }
        "workspace_terminal" => {
            Some("this workspace terminal action is unavailable")
        }
        "secret_entry" => Some("this credential prompt action is unavailable"),
        "project_picker" => Some("project creation is not available"),
        "search" => Some("this search action is unavailable"),
        _ => None,
    }
}

const NAV_FALLBACK_MT_KEY: &str = "__heiko_nav_fallback_mt";

fn nav_fallback_metatable(lua: &Lua) -> mlua::Result<Table> {
    if let Ok(mt) = lua.named_registry_value::<Table>(NAV_FALLBACK_MT_KEY) {
        return Ok(mt);
    }
    let mt = lua.create_table()?;
    mt.raw_set(
        "__index",
        lua.create_function(|lua, (_table, key): (Table, Value)| {
            let Value::String(name) = key else {
                return Ok(Value::Nil);
            };
            let Ok(name) = name.to_str() else {
                return Ok(Value::Nil);
            };
            let Some(unavailable) = absent_nav_unavailable(&name) else {
                return Ok(Value::Nil);
            };
            let reject = lua.create_function(
                move |_lua, _value: Value| -> mlua::Result<AnyUserData> {
                    Err(Error::runtime(unavailable))
                },
            )?;
            Ok(Value::Function(reject))
        })?,
    )?;
    mt.set_readonly(true);
    lua.set_named_registry_value(NAV_FALLBACK_MT_KEY, mt.clone())?;
    Ok(mt)
}

fn navigation(
    lua: &Lua,
    frame: &Arc<()>,
    view: &impl WindowView,
    secret: Option<secret_entry::Offer>,
    search: Option<search::View>,
) -> mlua::Result<Table> {
    let nav = lua.create_table()?;
    macro_rules! bind_registered_slice {
        ($slice:ty) => {
            bind_slice::<$slice>(lua, &nav, frame, view)?;
        };
    }
    heiko_ui_client::for_each_client_slice!(bind_registered_slice);

    let current = frame.clone();
    nav.raw_set(
        "back",
        lua.create_function(move |lua, ()| {
            nav_effect(lua, &current, "back".to_owned(), Effect::Back)
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "run",
        lua.create_function(move |lua, run: String| {
            let key = format!("run:{run}");
            nav_effect(lua, &current, key, Effect::Navigate(Route::Run { run }))
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "project",
        lua.create_function(move |lua, project: String| {
            let key = format!("project:{project}");
            nav_effect(lua, &current, key, Effect::SelectProject(project))
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "tab",
        lua.create_function(move |lua, raw: Value| {
            let tab: Tab = decode_output(lua, raw)?;
            nav_effect(
                lua,
                &current,
                format!("tab:{tab:?}"),
                Effect::SwitchTab(tab),
            )
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "go",
        lua.create_function(move |lua, value: Value| {
            let route = decode_output(lua, value)?;
            nav_effect(
                lua,
                &current,
                "navigate".to_owned(),
                Effect::Navigate(route),
            )
        })?,
    )?;
    for (name, effect) in [
        ("open_overlay", Effect::OpenOverlay as fn(NodeKey) -> Effect),
        (
            "dismiss_overlay",
            Effect::DismissOverlay as fn(NodeKey) -> Effect,
        ),
    ] {
        let current = frame.clone();
        nav.raw_set(
            name,
            lua.create_function(move |lua, id: String| {
                let key = format!("{name}:{id}");
                nav_effect(lua, &current, key, effect(NodeKey(id)))
            })?,
        )?;
    }

    if let Some(workspace_repositories) = parse_view_prop::<
        heiko_ui_client::workspace_filter::View,
    >(view, "workspace_repositories")?
    {
        let current = frame.clone();
        nav.raw_set(
            "workspace_repository",
            lua.create_function(move |lua, repository: Option<String>| {
                let binding = workspace_repositories
                    .select(repository)
                    .ok_or_else(|| {
                        Error::runtime(
                            "repository is not available to this workspace filter",
                        )
                    })?;
                let key = match &binding.repository {
                    Some(repository) => {
                        format!("workspace-repository:{repository}")
                    }
                    None => "workspace-repositories:all".to_owned(),
                };
                nav_effect(lua, &current, key, Effect::LocalWorkspace(binding))
            })?,
        )?;
    }

    bind_view_action::<heiko_ui_client::workspace_terminal::View, _>(
        lua,
        &nav,
        frame,
        parse_view_prop(view, "workspace_terminal")?,
        "workspace_terminal",
        "this workspace terminal action is unavailable",
        |view, action| {
            use heiko_ui_client::workspace_terminal::Action;
            let binding = view.bind(action)?;
            let key = match &binding.action {
                Action::Open {} => "workspace-terminal:open".to_owned(),
                Action::Cancel {} => "workspace-terminal:cancel".to_owned(),
                Action::Launch {
                    repository: Some(repo),
                } => format!("workspace-terminal:repo:{repo}"),
                Action::Launch { repository: None } => {
                    "workspace-terminal:root".to_owned()
                }
            };
            Some((key, Effect::DesktopWorkspaceTerminal(binding)))
        },
    )?;

    if let Some(secret) = secret {
        let current = frame.clone();
        nav.raw_set(
            "secret_entry",
            lua.create_function(move |lua, action: String| {
                let action = match action.as_str() {
                    "request" => secret_entry::Action::Request,
                    "cancel" => secret_entry::Action::Cancel,
                    _ => {
                        return Err(Error::runtime(
                            "unknown credential prompt action",
                        ));
                    }
                };
                let binding = secret.bind(action).ok_or_else(|| {
                    Error::runtime(
                        "this credential prompt action is unavailable",
                    )
                })?;
                nav_effect(
                    lua,
                    &current,
                    format!("secret-entry:{action:?}"),
                    Effect::SecretEntry(binding),
                )
            })?,
        )?;
    }

    bind_view_action::<heiko_ui_client::project_picker::View, _>(
        lua,
        &nav,
        frame,
        parse_view_prop(view, "project_picker")?,
        "project_picker",
        "project creation is not available",
        |view, action| {
            let key = format!("project-picker:{action:?}");
            Some((key, Effect::ProjectPicker(view.bind(action))))
        },
    )?;
    bind_view_action(
        lua,
        &nav,
        frame,
        search,
        "search",
        "this search action is unavailable",
        |view, action| {
            let binding = view.bind(action)?;
            Some((
                format!("search:{:?}", binding.action),
                Effect::Search(binding),
            ))
        },
    )?;
    nav.set_metatable(Some(nav_fallback_metatable(lua)?))?;
    nav.set_readonly(true);
    Ok(nav)
}

fn agent_reducer(lua: &Lua) -> mlua::Result<Table> {
    let Value::Table(module) = crate::require(lua, "new-agent-form")? else {
        return Err(Error::runtime("New Agent state did not return a reducer"));
    };
    module.raw_get("state")
}

static NEXT_TOKEN: AtomicU64 = AtomicU64::new(1);

struct Seal;
impl UserData for Seal {}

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

struct Lower {
    base: SealedMount,
    named: BTreeMap<String, SealedMount>,
    remaining: usize,
}

impl Lower {
    fn seal(lua: &Lua) -> mlua::Result<(AnyUserData, Self)> {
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

    fn named(&mut self, lua: &Lua, name: &str) -> mlua::Result<AnyUserData> {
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

    fn lend_editor(&self, overlay: &mut Self, name: &str) {
        if let Some(editor) = self.named.get(name) {
            overlay.named.insert(name.to_owned(), editor.clone());
        }
    }

    fn record_editor(&mut self, overlay: &Self, name: &str) {
        if let Some(editor) =
            overlay.named.get(name).filter(|editor| editor.used)
        {
            self.named.insert(name.to_owned(), editor.clone());
        }
    }

    fn used_children(&self) -> impl Iterator<Item = (&str, MountToken)> {
        self.named
            .iter()
            .filter(|(_, seal)| seal.used)
            .map(|(name, seal)| (name.as_str(), seal.token))
    }

    fn used_token(&self) -> Option<MountToken> {
        self.base.used.then_some(self.base.token)
    }

    fn with_scoped_buttons(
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

fn replace_table_field(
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

fn discard_disabled<T>(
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

const MAX_VALUE_DEPTH: usize = 40;
const MAX_VALUE_ITEMS: usize = 8192;
const MAX_VALUE_BYTES: usize = 128 * 1024;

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

pub(crate) fn list<T: serde::de::DeserializeOwned>(
    lua: &Lua,
    value: Value,
    max: usize,
) -> mlua::Result<Vec<T>> {
    match value {
        Value::Nil => Ok(Vec::new()),
        Value::Table(table) if table.is_empty() => Ok(Vec::new()),
        Value::Table(table) => {
            let values: Vec<T> = decode_output(lua, Value::Table(table))?;
            if values.len() > max {
                return Err(Error::runtime(format!(
                    "expected an array with at most {max} entries"
                )));
            }
            Ok(values)
        }
        _ => Err(Error::runtime(format!(
            "expected an array with at most {max} entries"
        ))),
    }
}

fn output(lua: &Lua, value: Value) -> mlua::Result<Data> {
    Budget::default().lua_value(&value, 1)?;
    heiko_luau::value::from_lua(lua, &value).map_err(Error::runtime)
}

fn decode_output<T: serde::de::DeserializeOwned>(
    lua: &Lua,
    value: Value,
) -> mlua::Result<T> {
    Budget::default().lua_value(&value, 1)?;
    lua.from_value(value)
}

fn snapshot(lua: &Lua, value: &Data) -> mlua::Result<Value> {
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
    let value = heiko_luau::value::to_lua(lua, value)?;
    freeze(&value)?;
    Ok(value)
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
        ContributionId,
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

    #[test]
    fn absent_and_null_slices_skip_deserialization_and_reject_lazily() {
        let script = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    assert(nav.nonexistent_slice == nil, "unknown nav key must be nil")
    assert(type(nav.issue_form) == "function", "absent registered slice stays callable")
    assert(type(nav.agent_form) == "function", "absent manual slice stays callable")
    assert(type(nav.project_picker) == "function", "absent custom slice stays callable")
    assert(type(nav.secret_entry) == "function", "absent secret_entry stays callable")
    if window.call_absent == "issue_form" then
        nav.issue_form({ kind = "cancel" })
    elseif window.call_absent == "agent_form" then
        nav.agent_form({ kind = "cancel" })
    elseif window.call_absent == "secret_entry" then
        nav.secret_entry("request")
    elseif window.call_absent == "mutate_nav" then
        nav.back = function() end
    elseif window.call_absent == "mutate_secret" then
        window.secret_entry.phase = "saved"
    end
    local has_secret = window.secret_entry ~= nil
    local has_vl = window.virtual_lists ~= nil and window.virtual_lists.list1 ~= nil
    return ui.text(tostring(has_secret) .. ":" .. tostring(has_vl))
end }
"#;
        let root = Root::load(
            Program::v1(
                PackageId::new("absent-slices"),
                BTreeMap::from([("main".into(), script.into())]),
            ),
            "main".into(),
        )
        .unwrap();

        // Null slice values in view must not trigger serde deserialization errors,
        // and spoofed `secret_entry` in `view` must be stripped when `secret` is None.
        let view = json!({
            "issue_form": null,
            "agent_form": null,
            "project_picker": null,
            "search": null,
            "secret_entry": { "target": "spoof", "phase": "offered" },
        });
        let mut viewports = BTreeMap::new();
        viewports.insert(
            NodeKey("list1".into()),
            VirtualViewport {
                start: 0,
                end_exclusive: 10,
                anchor: None,
                revision: "rev-1".into(),
            },
        );
        let frame = root
            .render_window(&view, &BTreeMap::new(), &viewports, None)
            .unwrap();
        assert!(
            matches!(frame.plan.root(), Node::Text { text, .. } if text == "false:true"),
            "unexpected root: {:?}",
            frame.plan.root()
        );

        // Calling absent slice actions still rejects with the slice's unavailable error.
        for (mode, expected) in [
            ("issue_form", "this issue editor action is unavailable"),
            ("agent_form", "this Agent form action is unavailable"),
            (
                "secret_entry",
                "this credential prompt action is unavailable",
            ),
        ] {
            let err = root
                .render(&json!({ "call_absent": mode }))
                .err()
                .expect("absent slice call must fail");
            assert!(
                err.to_string().contains(expected),
                "mode={mode} expected {expected:?}, got: {err}"
            );
        }

        // `nav` and injected `window.secret_entry` remain readonly.
        assert!(
            root.render(&json!({ "call_absent": "mutate_nav" }))
                .is_err()
        );
        let offer = secret_entry::Offer {
            ticket: MountId::allocate().unwrap(),
            view: secret_entry::View {
                target: "openai".into(),
                phase: secret_entry::Phase::Offered,
            },
        };
        assert!(
            root.render_window(
                &json!({ "call_absent": "mutate_secret" }),
                &BTreeMap::new(),
                &BTreeMap::new(),
                Some(&offer),
            )
            .is_err()
        );
    }

    #[test]
    fn button_accepts_direct_dispatch_tables_alongside_legacy_bindings() {
        let script = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    if window.bad_binding then
        return ui.button("Bad", "not-a-binding")
    end
    return ui.stack({
        ui.button("Stop", { kind = "run_stop", run = "r1" }),
        ui.button("Retry", { kind = "run_retry", run = "r1" }, "retry-btn"),
        ui.button("Back", nav.back()),
    })
end }
"#;
        let root = Root::load(
            Program::v1(
                PackageId::new("direct-dispatch"),
                BTreeMap::from([("main".into(), script.into())]),
            ),
            "main".into(),
        )
        .unwrap();

        let frame = root.render(&json!({})).unwrap();
        assert_eq!(frame.targets.len(), 3);
        assert_eq!(
            frame.targets.get(&LocalControl {
                entity: None,
                key: NodeKey("dispatch:0".into()),
            }),
            Some(&Effect::Dispatch(json!({
                "kind": "run_stop",
                "run": "r1",
            })))
        );
        assert_eq!(
            frame.targets.get(&LocalControl {
                entity: None,
                key: NodeKey("retry-btn".into()),
            }),
            Some(&Effect::Dispatch(json!({
                "kind": "run_retry",
                "run": "r1",
            })))
        );
        assert_eq!(
            frame.targets.get(&LocalControl {
                entity: None,
                key: NodeKey("back".into()),
            }),
            Some(&Effect::Back)
        );

        assert!(root.render(&json!({ "bad_binding": true })).is_err());
    }

    #[test]
    fn luau_builders_produce_prose_code_rule_switch_and_input_options() {
        use heiko_ui_client::plan::ButtonVariant;

        let script = r###"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    if window.bad_submit then
        return ui.input("k", "Secret", "secret", { submit = 99 })
    end
    return ui.stack({
        ui.prose("## Hello\n\nWorld", "intro"),
        ui.code("let x = 1;", "rust", "snippet"),
        ui.code("plain"),
        ui.rule("divider"),
        ui.rule(),
        ui.style(
            ui.button("Auto-land", { kind = "toggle_auto_land" }, "auto-land"),
            { variant = "switch", selected = true }
        ),
        ui.input("api-key", "API key", "api_key", {
            secret = true,
            placeholder = "sk-...",
            submit = { kind = "save_key" },
        }),
        ui.input("plain-name", "Name", "name"),
    })
end }
"###;
        let root = Root::load(
            Program::v1(
                PackageId::new("plan-ir-builders"),
                BTreeMap::from([("main".into(), script.into())]),
            ),
            "main".into(),
        )
        .unwrap();

        let frame = root.render(&json!({})).unwrap();
        let Node::Stack { children, .. } = frame.plan.root() else {
            panic!("expected stack root");
        };
        assert_eq!(children.len(), 8);
        assert_eq!(
            children[0],
            Node::Prose {
                key: Some(NodeKey("intro".into())),
                markdown: "## Hello\n\nWorld".into(),
            }
        );
        assert_eq!(
            children[1],
            Node::Code {
                key: Some(NodeKey("snippet".into())),
                lang: Some("rust".into()),
                text: "let x = 1;".into(),
            }
        );
        assert_eq!(
            children[2],
            Node::Code {
                key: None,
                lang: None,
                text: "plain".into(),
            }
        );
        assert_eq!(
            children[3],
            Node::Rule {
                key: Some(NodeKey("divider".into())),
            }
        );
        assert_eq!(children[4], Node::Rule { key: None });
        assert!(matches!(
            &children[5],
            Node::Styled { style, content }
                if style.variant == Some(ButtonVariant::Switch)
                    && style.selected == Some(true)
                    && matches!(content.as_ref(), Node::Button { key, .. } if key.0 == "auto-land")
        ));
        assert!(matches!(
            &children[6],
            Node::Input {
                key,
                label,
                field,
                secret: true,
                placeholder: Some(placeholder),
                submit: Some(_),
            } if key.0 == "api-key"
                && label == "API key"
                && field == "api_key"
                && placeholder == "sk-..."
        ));
        assert_eq!(
            children[7],
            Node::Input {
                key: NodeKey("plain-name".into()),
                label: "Name".into(),
                field: "name".into(),
                secret: false,
                placeholder: None,
                submit: None,
            }
        );
        assert_eq!(
            frame.targets.get(&LocalControl {
                entity: None,
                key: NodeKey("api-key".into()),
            }),
            Some(&Effect::Dispatch(json!({ "kind": "save_key" })))
        );

        assert!(root.render(&json!({ "bad_submit": true })).is_err());
    }
}
