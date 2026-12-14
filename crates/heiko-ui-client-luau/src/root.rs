//! Loads a Luau root into a plan with sealed navigation and body bindings.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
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
use serde::Deserialize;
use serde_json::Value as Data;

use crate::{
    Cancellation,
    Failure,
    Program,
    component::{output, snapshot},
    composer::{Lower, replace_table_field},
    contributions::Collection,
};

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

    pub fn render(&self, view: &Data) -> Result<Frame, Failure> {
        self.render_with_children(view, &BTreeMap::new())
    }

    /// Positions already authenticated instances, retaining native ownership.
    pub fn render_with_children(
        &self,
        view: &Data,
        children: &BTreeMap<String, MountId>,
    ) -> Result<Frame, Failure> {
        self.render_window(view, children, &BTreeMap::new(), None)
    }

    pub fn render_window(
        &self,
        view: &Data,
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
            let mut bind = |raw: AnyUserData, local: LocalControl| {
                let action = raw.borrow::<Navigation>()?;
                if !Arc::ptr_eq(&action.frame, &frame) {
                    return Err(Error::runtime(
                        "navigation control uses an expired frame",
                    ));
                }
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
                            return lower_graph(lua, node, scope, &mut bind)
                                .map(Some);
                        }
                        if piece == "input" && scope.is_some() {
                            let key: String = node.raw_get("key")?;
                            let key = scoped_key(scope, key);
                            return replace_table_field(
                                lua,
                                node,
                                "key",
                                lua.to_value(&key)?,
                            )
                            .map(|value| Some(Value::Table(value)));
                        }
                        if piece != "button" {
                            return Ok(None);
                        }
                        let raw: AnyUserData = node.raw_get("binding")?;
                        let label: String = node.raw_get("label")?;
                        let key = node
                            .raw_get::<Option<String>>("key")?
                            .unwrap_or(raw.borrow::<Navigation>()?.key.clone());
                        let key = scoped_key(scope, key);
                        let binding = bind(
                            raw,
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
                    } else if spec.id.0 == heiko_ui_client::inspector::DRAWER {
                        Some(heiko_ui_client::inspector::PANEL_SLOT)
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
    let spec: OverlaySpec =
        serde_json::from_value(output(lua, Value::Table(fields))?)
            .map_err(Error::external)?;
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
            Node::Button { binding, .. } => found.push((*binding, revision)),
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
    crate::composer::discard_disabled(plan, bindings, targets);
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

fn snapshot_window_props(
    lua: &Lua,
    view: &Data,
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

    let Data::Object(map) = view else {
        return snapshot(lua, view);
    };

    struct WindowProps<'a> {
        view: &'a serde_json::Map<String, Data>,
        virtual_lists: &'a BTreeMap<NodeKey, VirtualViewport>,
        secret_entry: Option<&'a secret_entry::View>,
    }

    impl serde::Serialize for WindowProps<'_> {
        fn serialize<S: serde::Serializer>(
            &self,
            serializer: S,
        ) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeMap;
            let mut map = serializer.serialize_map(None)?;
            for (key, value) in self.view {
                if key != "virtual_lists" && key != "secret_entry" {
                    map.serialize_entry(key, value)?;
                }
            }
            map.serialize_entry("virtual_lists", self.virtual_lists)?;
            if let Some(secret_entry) = self.secret_entry {
                map.serialize_entry("secret_entry", secret_entry)?;
            }
            map.end()
        }
    }

    let props = WindowProps {
        view: map,
        virtual_lists: viewports,
        secret_entry: secret.map(|offer| &offer.view),
    };
    let value = lua.to_value(&props)?;
    freeze(&value)?;
    Ok(value)
}

fn parse_view_prop<T: serde::de::DeserializeOwned>(
    view: &Data,
    key: &str,
) -> mlua::Result<Option<T>> {
    view.get(key)
        .filter(|value| !value.is_null())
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
            let action: A = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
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
    view: &Data,
) -> mlua::Result<()> {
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

macro_rules! for_each_manual_prop_action {
    ($cb:ident) => {
        $cb!(
            "repository_add",
            "repository_add",
            "repository-add",
            "this repository add action is unavailable",
            heiko_ui_client::repository_add::View,
            Effect::RepositoryAdd
        );
        $cb!(
            "repository_rows",
            "repository_rows",
            "repository-rows",
            "this repository action is unavailable",
            heiko_ui_client::repository_rows::View,
            Effect::RepositoryRows
        );
        $cb!(
            "inbox",
            "inbox",
            "inbox",
            "this Inbox action is unavailable",
            heiko_ui_client::inbox_list::View,
            Effect::InboxList
        );
        $cb!(
            "inbox_preview",
            "inbox_preview",
            "inbox-preview",
            "this Inbox preview action is unavailable",
            heiko_ui_client::inbox_preview::View,
            Effect::InboxPreview
        );
        $cb!(
            "run_chrome",
            "run_header",
            "run-header",
            "this run header action is unavailable",
            heiko_ui_client::run_header::Chrome,
            Effect::RunHeader
        );
        $cb!(
            "transcript_page",
            "transcript_page",
            "transcript-page",
            "this transcript page action is unavailable",
            heiko_ui_client::transcript_page::Page,
            Effect::TranscriptPage
        );
        $cb!(
            "inspector",
            "inspector",
            "inspector",
            "this inspector action is unavailable",
            heiko_ui_client::inspector::View,
            Effect::Inspector
        );
        $cb!(
            "setup",
            "setup",
            "setup",
            "this setup action is unavailable",
            heiko_ui_client::setup::View,
            Effect::Setup
        );
        $cb!(
            "setup_repos",
            "setup_repos",
            "setup-repos",
            "this repository picker action is unavailable",
            heiko_ui_client::setup_repos::View,
            Effect::SetupRepos
        );
        $cb!(
            "setup_ready",
            "setup_ready",
            "setup-ready",
            "this first task action is unavailable",
            heiko_ui_client::setup_ready::View,
            Effect::SetupReady
        );
        $cb!(
            "agent_form",
            "agent_form",
            "agent-form",
            "this Agent form action is unavailable",
            heiko_ui_client::agent_form::View,
            Effect::AgentForm
        );
        $cb!(
            "issue_form",
            "issue_form",
            "issue-form",
            "this issue editor action is unavailable",
            heiko_ui_client::issue_form::View,
            Effect::IssueForm
        );
        $cb!(
            "plugin_directory",
            "plugin_directory",
            "plugin-directory",
            "this plugin directory action is unavailable",
            heiko_ui_client::plugin_directory::View,
            Effect::PluginDirectory
        );
    };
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

    macro_rules! check_manual_prop_action {
        ($prop:expr, $nav:expr, $prefix:expr, $err:expr, $view_ty:ty, $effect:path) => {
            if name == $nav {
                return Some($err);
            }
        };
    }
    for_each_manual_prop_action!(check_manual_prop_action);

    match name {
        "workspace_repository" => {
            Some("repository is not available to this workspace filter")
        }
        "workspace_terminal" => {
            Some("this workspace terminal action is unavailable")
        }
        "secret_entry" => Some("this credential prompt action is unavailable"),
        "sidebar" => Some("this sidebar action is unavailable"),
        "project_picker" => Some("project creation is not available"),
        "phone" => Some("this phone navigation action is unavailable"),
        "phone_list" => Some("this phone list row is unavailable"),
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
    view: &Data,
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
            let tab: Tab = serde_json::from_value(output(lua, raw)?)
                .map_err(Error::external)?;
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
            let route = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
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

    macro_rules! bind_prop_action {
        ($prop:expr, $nav:expr, $prefix:expr, $err:expr, $view_ty:ty, $effect:path) => {
            bind_view_action::<$view_ty, _>(
                lua,
                &nav,
                frame,
                parse_view_prop(view, $prop)?,
                $nav,
                $err,
                |view, action| {
                    let binding = view.bind(action)?;
                    Some((
                        format!("{}:{:?}", $prefix, binding.action),
                        $effect(binding),
                    ))
                },
            )?;
        };
    }
    for_each_manual_prop_action!(bind_prop_action);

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

    let sidebar: Option<heiko_ui_client::sidebar::Sidebar> = view
        .get("sidebar")
        .filter(|value| !value.is_null())
        .or_else(|| view.get("phone_drawer").filter(|value| !value.is_null()))
        .map(heiko_ui_client::sidebar::Sidebar::deserialize)
        .transpose()
        .map_err(Error::external)?;
    bind_view_action(
        lua,
        &nav,
        frame,
        sidebar,
        "sidebar",
        "this sidebar action is unavailable",
        |view, action| {
            let binding = view.bind(action)?;
            Some((
                format!("sidebar:{:?}", binding.action),
                Effect::Sidebar(binding),
            ))
        },
    )?;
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
    bind_view_action::<heiko_ui_client::phone_navigation::View, _>(
        lua,
        &nav,
        frame,
        parse_view_prop(view, "phone_navigation")?,
        "phone",
        "this phone navigation action is unavailable",
        |view, action| {
            let key = format!("phone:{action:?}");
            Some((key, Effect::PhoneNavigation(view.bind(action)?)))
        },
    )?;
    bind_view_action::<heiko_ui_client::phone_navigation::List, _>(
        lua,
        &nav,
        frame,
        parse_view_prop(view, "phone_list")?,
        "phone_list",
        "this phone list row is unavailable",
        |list, action| {
            let binding = list.page.bind(action)?;
            Some((
                format!("phone-list:{:?}", binding.action),
                Effect::PhoneList(binding),
            ))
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

    #[test]
    fn absent_and_null_slices_skip_deserialization_and_reject_lazily() {
        let script = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    assert(nav.nonexistent_slice == nil, "unknown nav key must be nil")
    assert(type(nav.active_work) == "function", "absent registered slice stays callable")
    assert(type(nav.inbox) == "function", "absent manual slice stays callable")
    assert(type(nav.sidebar) == "function", "absent custom slice stays callable")
    assert(type(nav.secret_entry) == "function", "absent secret_entry stays callable")
    if window.call_absent == "active_work" then
        nav.active_work({ kind = "close", run = "r1" })
    elseif window.call_absent == "inbox" then
        nav.inbox({ kind = "new_run" })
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
            "active_work": null,
            "inbox": null,
            "sidebar": null,
            "phone_drawer": null,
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
            ("active_work", "this Active work action is unavailable"),
            ("inbox", "this Inbox action is unavailable"),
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
}
