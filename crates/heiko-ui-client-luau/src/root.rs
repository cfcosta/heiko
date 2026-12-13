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
            let workspace_repositories = view
                .get("workspace_repositories")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;

            let workspace_terminal = view
                .get("workspace_terminal")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let setup_ready = view.get("setup_ready")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let setup_repos = view.get("setup_repos")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let repository_add = view.get("repository_add")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let repository_rows = view.get("repository_rows")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let inbox = view.get("inbox")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let inbox_preview = view.get("inbox_preview")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let models_page = view.get("models_page")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let pair_flow = view.get("pair_flow")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let setup = view
                .get("setup")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let agent_form = view
                .get("agent_form")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let issue_form = view
                .get("issue_form")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let sidebar = view
                .get("sidebar")
                .or_else(|| view.get("phone_drawer"))
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let project_picker = view
                .get("project_picker")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()
                .map_err(Error::external)?;
            let phone_navigation = view.get("phone_navigation")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let phone_list = view.get("phone_list")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let search_view: Option<search::View> = view.get("search")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let plugin_directory = view.get("plugin_directory")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let run_chrome = view.get("run_chrome")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let transcript_page = view.get("transcript_page")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let issues_board = view.get("issues_board")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let inspector = view.get("inspector")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let workspace_rail = view.get("workspace_rail")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let review_status = view.get("review_status")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let active_work = view.get("active_work")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let history = view.get("history")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose().map_err(Error::external)?;
            let mut props = view.clone();
            if let Some(props) = props.as_object_mut() {
                props.insert(
                    "virtual_lists".into(),
                    serde_json::to_value(viewports).map_err(Error::external)?,
                );
                props.remove("secret_entry");
                if let Some(secret) = secret {
                    props.insert(
                        "secret_entry".into(),
                        serde_json::to_value(&secret.view)
                            .map_err(Error::external)?,
                    );
                }
            }
            let value = render.call((
                snapshot(lua, &props)?,
                navigation(
                    lua,
                    &frame,
                    workspace_repositories,
                    workspace_terminal,
                    models_page,
                    inbox,
                    inbox_preview,
                    repository_rows,
                    repository_add,
                    pair_flow,
                    setup,
                    setup_repos,
                    setup_ready,
                    agent_form,
                    issue_form,
                    secret.cloned(),
                    sidebar,
                    project_picker,
                    phone_navigation,
                    phone_list,
                    search_view.clone(),
                    plugin_directory,
                    run_chrome,
                    transcript_page,
                    issues_board,
                    inspector,
                    workspace_rail,
                    review_status,
                    active_work,
                    history,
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
                let create =
                    spec.id.0 == heiko_ui_client::project_picker::OVERLAY;
                let inspector_drawer =
                    spec.id.0 == heiko_ui_client::inspector::DRAWER;
                let inspector_slot = heiko_ui_client::inspector::PANEL_SLOT;
                // The create dialog can place its sealed name editor, and the
                // inspector drawer can place its scoped panel slot. The base
                // body and other named native children remain unavailable.
                if create {
                    lower.lend_editor(&mut overlay_lower, editor);
                }
                if inspector_drawer {
                    lower.lend_editor(&mut overlay_lower, inspector_slot);
                }
                let overlay_plan = decode(&mut overlay_lower, content)?;
                if create {
                    lower.record_editor(&overlay_lower, editor);
                }
                if inspector_drawer {
                    lower.record_editor(&overlay_lower, inspector_slot);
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

#[allow(clippy::too_many_arguments)]
fn navigation(
    lua: &Lua,
    frame: &Arc<()>,
    workspace_repositories: Option<heiko_ui_client::workspace_filter::View>,
    workspace_terminal: Option<heiko_ui_client::workspace_terminal::View>,
    models_page: Option<heiko_ui_client::models_page::View>,
    inbox: Option<heiko_ui_client::inbox_list::View>,
    inbox_preview: Option<heiko_ui_client::inbox_preview::View>,
    repository_rows: Option<heiko_ui_client::repository_rows::View>,
    repository_add: Option<heiko_ui_client::repository_add::View>,
    pair_flow: Option<heiko_ui_client::pair_flow::View>,
    setup: Option<heiko_ui_client::setup::View>,
    setup_repos: Option<heiko_ui_client::setup_repos::View>,
    setup_ready: Option<heiko_ui_client::setup_ready::View>,
    agent_form: Option<heiko_ui_client::agent_form::View>,
    issue_form: Option<heiko_ui_client::issue_form::View>,
    secret: Option<secret_entry::Offer>,
    sidebar: Option<heiko_ui_client::sidebar::Sidebar>,
    project_picker: Option<heiko_ui_client::project_picker::View>,
    phone_navigation: Option<heiko_ui_client::phone_navigation::View>,
    phone_list: Option<heiko_ui_client::phone_navigation::List>,
    search: Option<search::View>,
    plugin_directory: Option<heiko_ui_client::plugin_directory::View>,
    run_chrome: Option<heiko_ui_client::run_header::Chrome>,
    transcript_page: Option<heiko_ui_client::transcript_page::Page>,
    issues_board: Option<heiko_ui_client::issues_board::View>,
    inspector: Option<heiko_ui_client::inspector::View>,
    workspace_rail: Option<heiko_ui_client::workspace_rail::View>,
    review_status: Option<heiko_ui_client::review_status::View>,
    active_work: Option<heiko_ui_client::active_work::View>,
    history: Option<heiko_ui_client::history::View>,
) -> mlua::Result<Table> {
    let nav = lua.create_table()?;
    let current = frame.clone();
    nav.raw_set(
        "back",
        lua.create_function(move |lua, ()| {
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: "back".to_owned(),
                effect: Effect::Back,
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "run",
        lua.create_function(move |lua, run: String| {
            let key = format!("run:{run}");
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key,
                effect: Effect::Navigate(Route::Run { run }),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "project",
        lua.create_function(move |lua, project: String| {
            let key = format!("project:{project}");
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key,
                effect: Effect::SelectProject(project),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "tab",
        lua.create_function(move |lua, raw: Value| {
            let tab: Tab = serde_json::from_value(output(lua, raw)?)
                .map_err(Error::external)?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("tab:{tab:?}"),
                effect: Effect::SwitchTab(tab),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "go",
        lua.create_function(move |lua, value: Value| {
            let route = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: "navigate".to_owned(),
                effect: Effect::Navigate(route),
            })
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
                lua.create_userdata(Navigation {
                    frame: current.clone(),
                    key,
                    effect: effect(NodeKey(id)),
                })
            })?,
        )?;
    }
    let current = frame.clone();
    nav.raw_set(
        "workspace_repository",
        lua.create_function(move |lua, repository: Option<String>| {
            let binding = workspace_repositories
                .as_ref()
                .and_then(|view| view.select(repository))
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
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key,
                effect: Effect::LocalWorkspace(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "workspace_terminal",
        lua.create_function(move |lua, action: Value| {
            use heiko_ui_client::workspace_terminal::Action;

            let action: Action = serde_json::from_value(output(lua, action)?)
                .map_err(Error::external)?;
            let binding = workspace_terminal
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime(
                        "this workspace terminal action is unavailable",
                    )
                })?;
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
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key,
                effect: Effect::DesktopWorkspaceTerminal(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "repository_add",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = repository_add
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this repository add action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("repository-add:{:?}", binding.action),
                effect: Effect::RepositoryAdd(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "repository_rows",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = repository_rows
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this repository action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("repository-rows:{:?}", binding.action),
                effect: Effect::RepositoryRows(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "inbox",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = inbox
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Inbox action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("inbox:{:?}", binding.action),
                effect: Effect::InboxList(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "inbox_preview",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = inbox_preview
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Inbox preview action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("inbox-preview:{:?}", binding.action),
                effect: Effect::InboxPreview(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "run_header",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = run_chrome
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this run header action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("run-header:{:?}", binding.action),
                effect: Effect::RunHeader(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "transcript_page",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = transcript_page
                .as_ref()
                .and_then(|page| page.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this transcript page action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("transcript-page:{:?}", binding.action),
                effect: Effect::TranscriptPage(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "issues_board",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = issues_board
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Issues action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("issues-board:{:?}", binding.action),
                effect: Effect::IssuesBoard(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "inspector",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = inspector
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this inspector action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("inspector:{:?}", binding.action),
                effect: Effect::Inspector(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "workspace_rail",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = workspace_rail
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Workspace action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("workspace-rail:{:?}", binding.action),
                effect: Effect::WorkspaceRail(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "review_status",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = review_status
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Review & ship action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("review-status:{:?}", binding.action),
                effect: Effect::ReviewStatus(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "active_work",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = active_work
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Active work action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("active-work:{:?}", binding.action),
                effect: Effect::ActiveWork(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "history",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = history
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                Error::runtime("this History action is unavailable")
            })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("history:{:?}", binding.action),
                effect: Effect::History(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "models_page",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = models_page
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Models page action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("models-page:{:?}", binding.action),
                effect: Effect::ModelsPage(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "pair_flow",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = pair_flow
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this pairing action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("pair-flow:{:?}", binding.action),
                effect: Effect::PairFlow(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "setup",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = setup
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this setup action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("setup:{:?}", binding.action),
                effect: Effect::Setup(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "setup_repos",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = setup_repos
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime(
                        "this repository picker action is unavailable",
                    )
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("setup-repos:{:?}", binding.action),
                effect: Effect::SetupRepos(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "setup_ready",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = setup_ready
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this first task action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("setup-ready:{:?}", binding.action),
                effect: Effect::SetupReady(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "agent_form",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = agent_form
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this Agent form action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("agent-form:{:?}", binding.action),
                effect: Effect::AgentForm(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "issue_form",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = issue_form
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this issue editor action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("issue-form:{:?}", binding.action),
                effect: Effect::IssueForm(binding),
            })
        })?,
    )?;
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
            let binding = secret
                .as_ref()
                .and_then(|offer| offer.bind(action))
                .ok_or_else(|| {
                    Error::runtime(
                        "this credential prompt action is unavailable",
                    )
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("secret-entry:{action:?}"),
                effect: Effect::SecretEntry(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "sidebar",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = sidebar
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                Error::runtime("this sidebar action is unavailable")
            })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("sidebar:{:?}", binding.action),
                effect: Effect::Sidebar(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "project_picker",
        lua.create_function(move |lua, action: Value| {
            let action = serde_json::from_value(output(lua, action)?)
                .map_err(Error::external)?;
            let binding = project_picker
                .as_ref()
                .map(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("project creation is not available")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("project-picker:{action:?}"),
                effect: Effect::ProjectPicker(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "phone",
        lua.create_function(move |lua, action: Value| {
            let action = serde_json::from_value(output(lua, action)?)
                .map_err(Error::external)?;
            let binding = phone_navigation
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime(
                        "this phone navigation action is unavailable",
                    )
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("phone:{action:?}"),
                effect: Effect::PhoneNavigation(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "phone_list",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = phone_list
                .as_ref()
                .and_then(|list| list.page.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this phone list row is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("phone-list:{:?}", binding.action),
                effect: Effect::PhoneList(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "search",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = search
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime("this search action is unavailable")
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("search:{:?}", binding.action),
                effect: Effect::Search(binding),
            })
        })?,
    )?;
    let current = frame.clone();
    nav.raw_set(
        "plugin_directory",
        lua.create_function(move |lua, value: Value| {
            let action = serde_json::from_value(output(lua, value)?)
                .map_err(Error::external)?;
            let binding = plugin_directory
                .as_ref()
                .and_then(|view| view.bind(action))
                .ok_or_else(|| {
                    Error::runtime(
                        "this plugin directory action is unavailable",
                    )
                })?;
            lua.create_userdata(Navigation {
                frame: current.clone(),
                key: format!("plugin-directory:{:?}", binding.action),
                effect: Effect::PluginDirectory(binding),
            })
        })?,
    )?;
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
}
