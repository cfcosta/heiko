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
    bridge::search,
    plan::{
        BindingRef,
        Limits,
        MountToken,
        Node,
        NodeKey,
        Plan,
        VirtualViewport,
    },
    route::{Route, Tab},
};
use mlua::{AnyUserData, Error, Lua, LuaSerdeExt, Table, UserData, Value};
use serde_json::Value as Data;

use crate::{Cancellation, Failure, Program, contributions::Collection};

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
const MAX_DECLARED_OVERLAYS: usize = 128;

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
        let collection =
            Collection::load(program, module, &Cancellation::default())?;
        Self::from_collection(collection, None)
    }

    pub fn from_collection(
        collection: Collection,
        id: Option<&str>,
    ) -> Result<Self, Failure> {
        let identity = collection.identity(id)?;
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

    pub fn render(
        &self,
        view: &impl serde::Serialize,
    ) -> Result<Frame, Failure> {
        self.frame(view, None, &BTreeMap::new(), &BTreeMap::new())
    }

    /// Search actions are bound to the exact snapshot shown by this frame.
    pub fn render_window(
        &self,
        window: &heiko_ui_client::bridge::Window<'_>,
        children: &BTreeMap<String, MountId>,
        viewports: &BTreeMap<NodeKey, VirtualViewport>,
    ) -> Result<Frame, Failure> {
        self.frame(window, window.state.search.as_ref(), children, viewports)
    }

    fn frame(
        &self,
        view: &impl serde::Serialize,
        search_view: Option<&search::View>,
        children: &BTreeMap<String, MountId>,
        viewports: &BTreeMap<NodeKey, VirtualViewport>,
    ) -> Result<Frame, Failure> {
        let id = self.identity.contribution.as_str();
        self.collection.render(id, Cancellation::default(), |lua| {
            let (render, _) = self.collection.root(id);
            let (sealed, mut lower) = Lower::seal(lua)?;
            // A mounted child consumes one plan node. Rows can have multiple
            // native children alongside the window's own controls.
            if children.len() > Limits::default().nodes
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
            let value = render.call((
                snapshot_window_props(lua, view, viewports)?,
                navigation(lua, &frame, search_view.cloned())?,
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
                                &mut |value, local| match value {
                                    Value::UserData(raw) => {
                                        let action =
                                            raw.borrow::<Navigation>()?;
                                        if !Arc::ptr_eq(&action.frame, &frame) {
                                            return Err(Error::runtime(
                                                "navigation control uses an expired frame",
                                            ));
                                        }
                                        register_effect(
                                            action.effect.clone(),
                                            local,
                                        )
                                    }
                                    Value::Table(table) => {
                                        let payload =
                                            output(lua, Value::Table(table))?;
                                        register_effect(
                                            Effect::Dispatch(payload),
                                            local,
                                        )
                                    }
                                    _ => Err(Error::runtime(
                                        "graph node needs a native action binding or dispatch table",
                                    )),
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
                                    editor:heiko_ui_client::plan::Editor::Line,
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
                                    let effect = if let Some(id) =
                                        heiko_ui_client::bridge::open_overlay_id(
                                            &payload,
                                        )
                                    {
                                        Effect::OpenOverlay(NodeKey(
                                            id.to_owned(),
                                        ))
                                    } else if let Some(id) =
                                        heiko_ui_client::bridge::dismiss_overlay_id(
                                            &payload,
                                        )
                                    {
                                        Effect::DismissOverlay(NodeKey(
                                            id.to_owned(),
                                        ))
                                    } else {
                                        Effect::Dispatch(payload)
                                    };
                                    let key = explicit_key.unwrap_or_else(|| {
                                        let idx = dispatch_index;
                                        dispatch_index += 1;
                                        format!("dispatch:{idx}")
                                    });
                                    (key, effect)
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
            let mut overlays = BTreeMap::new();
            let mut list_keys: BTreeSet<_> = plan.virtual_lists().into_iter().cloned().collect();
            for definition in definitions {
                let spec = parse_overlay(lua, &definition)?;
                let content = definition.raw_get("content")?;
                let (_, mut overlay_lower) = Lower::seal(lua)?;
                // Only the inspector drawer may borrow its native panel.
                let lent_slot=(spec.id.0=="inspector-drawer").then_some("native/inspector-panel");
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
                let view = search_view.ok_or_else(|| {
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
                matches!(effect,Effect::Search(_))
                    != search
                        .as_ref()
                        .is_some_and(|search| search.controls.contains(local))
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
    use heiko_ui_client::plan::Control;
    let mut found = BTreeSet::new();
    for control in plan.controls() {
        match control {
            Control::Disabled(binding) => {
                if let Some(local) = bindings.remove(binding) {
                    targets.remove(&local);
                }
            }
            Control::Enabled {
                binding, revision, ..
            } => {
                if let Some(local) = bindings.get(binding) {
                    if let Some(revision) = revision {
                        revisions.insert(local.clone(), revision.to_string());
                    }
                    found.insert(local.clone());
                }
            }
        }
    }
    found
}

fn lower_graph(
    lua: &Lua,
    graph: &Table,
    scope: Option<(&str, &str)>,
    bind: &mut impl FnMut(Value, LocalControl) -> mlua::Result<BindingRef>,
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
                let local = LocalControl {
                    entity: Some(RecordId::new(id.0.clone())),
                    key: graph_control_key(&key, &id),
                };
                copy.raw_set(field, bind(value, local)?.0)?;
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

fn snapshot_window_props<V: serde::Serialize>(
    lua: &Lua,
    view: &V,
    viewports: &BTreeMap<NodeKey, VirtualViewport>,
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

    // The SDK types an absent field as `nil`. A `null` here is a userdata,
    // which is true in a condition and fails when it is indexed.
    let value = lua.to_value_with(
        view,
        mlua::serde::SerializeOptions::new()
            .serialize_none_to_null(false)
            .serialize_unit_to_null(false),
    )?;
    if let Value::Table(ref table) = value {
        table.raw_set("virtual_lists", lua.to_value(viewports)?)?;
    }
    freeze(&value)?;
    Ok(value)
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

fn navigation(
    lua: &Lua,
    frame: &Arc<()>,
    search: Option<search::View>,
) -> mlua::Result<Table> {
    let nav = lua.create_table()?;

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
        "owner",
        lua.create_function(move |lua, raw: String| {
            let owner = raw.parse().map_err(Error::runtime)?;
            nav_effect(
                lua,
                &current,
                format!("owner:{owner}"),
                Effect::SelectOwner(owner),
            )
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

    if let Some(view) = search {
        let current = frame.clone();
        nav.raw_set(
            "search",
            lua.create_function(move |lua, value: Value| {
                let binding =
                    view.bind(decode_output(lua, value)?).ok_or_else(|| {
                        Error::runtime("search result is unavailable")
                    })?;
                nav_effect(
                    lua,
                    &current,
                    format!("search:{:?}", binding.action),
                    Effect::Search(binding),
                )
            })?,
        )?;
    }
    nav.set_readonly(true);
    Ok(nav)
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

const MAX_VALUE_DEPTH: usize = 40;
const MAX_VALUE_ITEMS: usize = 8192;
const MAX_VALUE_BYTES: usize = 128 * 1024;

fn client_budget() -> heiko_luau::value::Budget {
    heiko_luau::value::Budget::with_limits(
        MAX_VALUE_DEPTH,
        MAX_VALUE_ITEMS,
        MAX_VALUE_BYTES,
    )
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
    client_budget().check_lua_plain(&value)?;
    heiko_luau::value::from_lua(lua, &value).map_err(Error::runtime)
}

fn decode_output<T: serde::de::DeserializeOwned>(
    lua: &Lua,
    value: Value,
) -> mlua::Result<T> {
    client_budget().check_lua_plain(&value)?;
    lua.from_value(value)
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
    use hegel::generators as gs;
    use heiko_ui_client::PackageId;
    use serde_json::json;

    use super::*;

    #[test]
    fn navigation_parses_stable_owner_ids_at_the_luau_boundary() {
        let lua = Lua::new();
        let nav = navigation(&lua, &Arc::new(()), None).unwrap();
        let select = nav.get::<mlua::Function>("owner").unwrap();
        assert!(
            select
                .call::<Value>("agent-0199b283-f06a-722b-8c75-476700ee1000")
                .is_ok()
        );
        assert!(
            select
                .call::<Value>("agent-0199b283-f06a-722b-8c75-476700ee1002")
                .is_ok()
        );
        assert!(select.call::<Value>("triage").is_err());
        assert!(select.call::<Value>("").is_err());
    }

    /// Window state: a list in it never holds a null, a field may.
    fn state(tc: &hegel::TestCase, depth: usize, null: bool) -> Data {
        let kinds = if depth == 0 { 2 } else { 4 };
        let kind = tc.draw(gs::integers::<u8>().max_value(kinds));
        match kind {
            0 if null => Data::Null,
            0 | 1 => json!(tc.draw(gs::booleans())),
            2 => json!(tc.draw(gs::text().max_size(4))),
            3 => {
                let len = tc.draw(gs::integers::<usize>().max_value(3));
                (0..len).map(|_| state(tc, depth - 1, false)).collect()
            }
            _ => ["a", "b", "c"]
                .into_iter()
                .filter(|_| tc.draw(gs::booleans()))
                .map(|key| (key.to_owned(), state(tc, depth - 1, true)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
        }
    }

    fn without_nulls(value: &Data) -> Data {
        match value {
            Data::Array(items) => items.iter().map(without_nulls).collect(),
            Data::Object(fields) => fields
                .iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key.clone(), without_nulls(value)))
                .collect::<serde_json::Map<_, _>>()
                .into(),
            other => other.clone(),
        }
    }

    /// A page reads window state as it was sent, less the fields that
    /// were null, at any depth.
    #[hegel::test(test_cases = 200)]
    fn window_state_reaches_a_page_without_nulls(tc: hegel::TestCase) {
        let sent = json!({ "state": state(&tc, 3, true) });
        let lua = Lua::new();
        let read = snapshot_window_props(&lua, &sent, &BTreeMap::new());
        let mut read: Data = lua.from_value(read.unwrap()).unwrap();
        read.as_object_mut().unwrap().remove("virtual_lists");
        assert_eq!(read, without_nulls(&sent));
    }

    /// The Handoffs page tested an answer that had not come yet, which
    /// was a null, and then failed to read its kind.
    #[test]
    fn a_null_field_of_window_state_is_nil_in_a_page() {
        let lua = Lua::new();
        let sent = json!({ "orders": [{ "issue": "is-1", "answer": null }] });
        let props =
            snapshot_window_props(&lua, &sent, &BTreeMap::new()).unwrap();
        let absent: bool = lua
            .load("return (...).orders[1].answer == nil")
            .call(props)
            .unwrap();
        assert!(absent);
    }

    #[test]
    fn an_absent_search_has_no_navigation_capability() {
        let script = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    assert(nav.nonexistent_slice == nil, "unknown nav key must be nil")
    assert(nav.search == nil, "a closed search has no actions")
    if window.call_absent == "mutate_nav" then
        nav.back = function() end
    end
    local has_vl = window.virtual_lists ~= nil and window.virtual_lists.list1 ~= nil
    return ui.text(tostring(has_vl))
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

        let view = json!({
            "search": null,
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
            .frame(&view, None, &BTreeMap::new(), &viewports)
            .unwrap();
        assert!(
            matches!(frame.plan.root(), Node::Text { text, .. } if text == "true"),
            "unexpected root: {:?}",
            frame.plan.root()
        );

        assert!(
            root.render(&json!({ "call_absent": "mutate_nav" }))
                .is_err()
        );
    }

    #[test]
    fn buttons_accept_dispatch_tables_and_navigation_bindings() {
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
}
