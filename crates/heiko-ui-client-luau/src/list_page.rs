//! Project pages derived from one resolved list and a pure row renderer.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_client::{
    ClientContribution,
    RecordId,
    binding::{LocalControl, MountId},
    contract::{
        ArgumentType,
        Command,
        CommandTarget,
        MAX_COMMAND_ARGUMENT_BYTES,
        MAX_SERVER_NAME_BYTES,
        MAX_SERVER_NAMES,
        QueryResult,
    },
    diagnostic::SourceSpan,
    operation::{OperationId, SubmittedFields, create},
    plan::{BindingRef, Limits, MountToken, Node, NodeKey, Plan},
    points::Point,
    read::{FieldValue, QueryKey, QueryScope, ReadState},
    resolve::{PublicPin, Resolution, Resolutions},
    route::PageAddress,
};
use mlua::{
    AnyUserData,
    Error,
    Function,
    Lua,
    LuaSerdeExt,
    MultiValue,
    Table,
    UserData,
    UserDataMethods,
    Value,
};

use crate::{
    Cancellation,
    Failure,
    Program,
    component::output,
    composer::Lower,
    contributions::Collection,
    rows::{Binding, Rows},
};

type Pins = BTreeMap<String, PublicPin>;

mod editor;
pub use editor::{EditorInstance, RowEditor, RowEditorIssue};

pub(crate) fn install_pins(lua: &Lua, pins: Pins) {
    lua.set_app_data(Imports(pins));
}

struct Imports(Pins);

#[derive(Clone, PartialEq, Eq)]
struct Query {
    alias: String,
    method: String,
    arguments: BTreeMap<String, FieldValue>,
}

impl UserData for Query {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("each", |lua, this, render: Function| {
            lua.create_userdata(List {
                query: this.clone(),
                render,
                editors: Vec::new(),
            })
        });
    }
}

pub(crate) struct List {
    query: Query,
    render: Function,
    editors: Vec<RowEditor>,
}

impl UserData for List {}

/// The package can construct a draft. Native activation owns the operation ID.
pub struct CreateDraft {
    pin: PublicPin,
    method: String,
    arguments: BTreeMap<String, serde_json::Value>,
}

impl UserData for CreateDraft {}

impl CreateDraft {
    pub fn freeze(
        &self,
        id: OperationId,
        submitted: &SubmittedFields,
    ) -> Result<create::Frozen, heiko_ui_client::ContractError> {
        create::Frozen::submit(
            id,
            &self.pin,
            &self.method,
            &self.arguments,
            submitted,
        )
    }
}

struct FrameBinding {
    frame: Arc<()>,
    target: Binding,
}

impl UserData for FrameBinding {}

struct Rendering {
    frame: Arc<()>,
    mount: MountId,
    scope: QueryScope,
    rows: Rows,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub contribution: ClientContribution,
    pub title: String,
}

impl Page {
    pub fn address(&self) -> PageAddress {
        PageAddress {
            package: self.contribution.package.clone(),
            page: self.contribution.contribution.clone(),
            params: BTreeMap::new(),
        }
    }
}

#[derive(Clone)]
pub struct ListPage {
    collection: Collection,
    page: Page,
    query: Query,
}

#[derive(Debug, Clone, Copy)]
pub enum Layout {
    Stack,
    Row,
}

pub struct Frame {
    pub plan: Plan,
    pub bindings: BTreeMap<BindingRef, LocalControl>,
    pub targets: BTreeMap<LocalControl, Binding>,
    pub source: SourceSpan,
    pub editor_rows: BTreeMap<MountToken, RecordId>,
    pub sources: BTreeMap<LocalControl, SourceSpan>,
}

struct NativeSpan(SourceSpan);

impl UserData for NativeSpan {}

pub(crate) fn button_source(lua: &Lua) -> mlua::Result<Function> {
    lua.create_function(|lua, button: Table| {
        let span = (1..=8).find_map(|depth| {
            lua.inspect_stack(depth, |frame| {
                let file = frame.source().source?;
                let file = file.trim_start_matches(['=', '@']);
                let module =
                    file.strip_prefix("src/")?.strip_suffix(".luau")?;
                if module == "heiko" || !crate::module_name(module) {
                    return None;
                }
                Some(SourceSpan {
                    file: file.to_owned(),
                    line: frame.current_line()?.max(1),
                })
            })
            .flatten()
        });
        if let Some(span) = span {
            button.raw_set(
                "__heiko_captured_source",
                lua.create_userdata(NativeSpan(span))?,
            )?;
        }
        Ok(())
    })
}

impl ListPage {
    /// Validated stateful editor recipes, bound to this page's list query.
    pub fn editors(&self) -> &[RowEditor] {
        &self
            .collection
            .page(self.page.contribution.contribution.as_str())
            .1
            .editors
    }

    pub fn load(
        program: Program,
        module: String,
        resolutions: &Resolutions,
    ) -> Result<Self, Failure> {
        let pins = resolutions
            .iter()
            .filter_map(|(alias, resolved)| match resolved {
                Resolution::Available(available) => {
                    Some((alias.clone(), available.public.clone()))
                }
                Resolution::OptionalUnavailable(_) => None,
            })
            .collect::<Pins>();
        Self::load_public(program, module, pins)
    }

    /// Uses pins already verified by a bundle or an offline authoring tool.
    pub fn load_public(
        program: Program,
        module: String,
        pins: BTreeMap<String, PublicPin>,
    ) -> Result<Self, Failure> {
        let collection =
            Collection::load(program, module, pins, &Cancellation::default())?;
        Self::from_collection(collection, None)
    }

    pub fn from_collection(
        collection: Collection,
        id: Option<&str>,
    ) -> Result<Self, Failure> {
        let identity = collection.identity(Point::ProjectPage, id)?;
        let (page, list) = collection.page(identity.contribution.as_str());
        Ok(Self {
            page: page.clone(),
            query: list.query.clone(),
            collection,
        })
    }

    pub fn validation_summary(&self) -> String {
        format!(
            "{} src/{}.luau contribution {:?} (Validate) · invalid project page",
            self.page.contribution.package.as_str(),
            self.collection.module(),
            self.page.contribution.contribution.as_str(),
        )
    }

    pub fn page(&self) -> &Page {
        &self.page
    }

    pub fn query_pin(&self) -> &PublicPin {
        &self.collection.pins()[&self.query.alias]
    }

    pub fn query(
        &self,
        host: String,
        principal: String,
        project: String,
    ) -> QueryKey {
        let pin = self.query_pin();
        QueryKey {
            scope: QueryScope {
                host,
                principal,
                project,
                provider: pin.provider.clone(),
                service: pin.name.clone(),
                version: pin.version,
                query: self.query.method.clone(),
                arguments: self.query.arguments.clone(),
            },
            cursor: None,
        }
    }

    pub fn render(
        &self,
        mount: MountId,
        query: &QueryKey,
        read: &ReadState,
        layout: Layout,
        cancellation: Cancellation,
    ) -> Result<Frame, Failure> {
        let id = self.page.contribution.contribution.as_str();
        self.collection.render(id, cancellation, |lua| {
            let scope = &query.scope;
            if *query != self.query(scope.host.clone(), scope.principal.clone(), scope.project.clone()) {
                return Err(Error::runtime("list page received a different query"));
            }
            if matches!(read, ReadState::Ready(page) | ReadState::Stale(page) if page.key() != query) {
                return Err(Error::runtime("list page received rows from a different query"));
            }
            let (page, list) = self.collection.page(id);
            let mut bindings = BTreeMap::new();
            let mut targets = BTreeMap::new();
            let mut sources = BTreeMap::new();
            let mut editor_rows = BTreeMap::new();
            let mut children = vec![Node::Text { key: None, text: page.title.clone() }];
            match read {
                ReadState::Ready(page) if !read.is_empty() => {
                    let mut rows = Rows::new(mount);
                    let tables = rows.issue(lua, page)?;
                    lua.set_app_data(Rendering { frame: Arc::new(()), mount, scope: scope.clone(), rows });
                    let rows = (|| -> mlua::Result<()> {
                        let (_, mut lower) = Lower::seal(lua)?;
                        for (record, table) in page.rows().iter().zip(tables) {
                            let value = list.render.call(table)?;
                            let value = lower.with_buttons(lua, value, 1, &mut |table| {
                                lower_button(
                                    lua, table, &record.reference.id, &mut bindings,
                                    &mut targets, &mut sources,
                                )
                            })?;
                            let child = Node::decode(output(lua, value)?)
                                .map_err(Error::external)?;
                            let mut row = vec![child];
                            if !list.editors.is_empty() {
                                let token = MountToken(editor_rows.len() as u64);
                                editor_rows.insert(token, record.reference.id.clone());
                                row.push(Node::Mount {
                                    key: NodeKey("row-editor".to_owned()),
                                    token,
                                });
                            }
                            children.push(Node::Row {
                                key: Some(NodeKey(format!("row:{}", record.reference.id.as_str()))),
                                children: row,
                            });
                        }
                        Ok(())
                    })();
                    lua.remove_app_data::<Rendering>();
                    rows?;
                }
                state => children.push(Node::Text {
                    key: Some(NodeKey("read-state".to_owned())),
                    text: match state {
                        ReadState::Loading => "Loading records…",
                        ReadState::Ready(_) => "No records",
                        ReadState::Stale(_) => "Records are out of date",
                        ReadState::Unavailable => "Records are unavailable",
                        ReadState::Denied => "Access to records was denied",
                        ReadState::Error(heiko_ui_client::read::Failure::RefreshRequired) => "Records changed. Refresh to continue.",
                        ReadState::Error(_) => "Could not read records",
                    }.to_owned(),
                }),
            }
            let node = match layout {
                Layout::Stack => Node::Stack { key: None, children },
                Layout::Row => Node::Row { key: None, children },
            };
            let plan = Plan::new(node, Limits::default()).map_err(Error::external)?;
            crate::composer::discard_disabled(&plan, &mut bindings, &mut targets);
            let info = list.render.info();
            let file = info.source.and_then(|source| {
                let relative = source.trim_start_matches(['=', '@']);
                let module = relative.strip_prefix("src/")?.strip_suffix(".luau")?;
                self.collection.program().modules.contains_key(module).then(|| relative.to_owned())
            }).unwrap_or_else(|| format!("src/{}.luau", self.collection.module()));
            let source = SourceSpan { file, line: info.line_defined.unwrap_or(1).max(1) };
            Ok(Frame { plan, bindings, targets, source, sources, editor_rows })
        })
    }
}

pub(crate) fn services(lua: &Lua) -> mlua::Result<Table> {
    let services = lua.create_table()?;
    let Some(imports) = lua.app_data_ref::<Imports>() else {
        services.set_readonly(true);
        return Ok(services);
    };
    for (alias, pin) in &imports.0 {
        let service = lua.create_table()?;
        for (method, descriptor) in &pin.queries {
            let query = Query {
                alias: alias.clone(),
                method: method.clone(),
                arguments: BTreeMap::new(),
            };
            let descriptor = descriptor.clone();
            let fields = pin.row.clone();
            service.raw_set(
                method.as_str(),
                lua.create_function(move |lua, mut values: MultiValue| {
                    let mut query = query.clone();
                    if matches!(descriptor.returns, QueryResult::Record(_)) {
                        let Some(Value::String(id)) = values.pop_front() else {
                            return Err(Error::runtime(
                                "a record read needs one ID",
                            ));
                        };
                        query.arguments.insert(
                            "id".to_owned(),
                            FieldValue::String(id.to_str()?.to_owned()),
                        );
                        if !values.is_empty()
                            || !descriptor.accepts_arguments(&query.arguments, &fields)
                        {
                            return Err(Error::runtime(
                                "a record read needs one valid ID",
                            ));
                        }
                    } else if let QueryResult::Paged(page) = &descriptor.returns {
                        if let Some(field) = &page.filter_by {
                            let value = match values.pop_front() {
                                Some(Value::String(value)) => FieldValue::String(value.to_str()?.to_owned()),
                                Some(Value::Boolean(value)) => FieldValue::Boolean(value),
                                _ => return Err(Error::runtime("paged query needs its declared filter value")),
                            };
                            query.arguments.insert(field.clone(), value);
                        }
                        if !values.is_empty() || !descriptor.accepts_arguments(&query.arguments, &fields) {
                            return Err(Error::runtime("paged query arguments do not match the declared filter"));
                        }
                    }
                    lua.create_userdata(query)
                })?,
            )?;
        }
        for method in pin.commands.keys() {
            let pin = pin.clone();
            let command = method.clone();
            service.raw_set(
                method.as_str(),
                lua.create_function(move |lua, mut values: MultiValue| {
                    let descriptor = &pin.commands[&command];
                    if descriptor.target == CommandTarget::Create {
                        return lua.create_userdata(CreateDraft {
                            arguments: command_arguments(descriptor, values)?,
                            method: command.clone(),
                            pin: pin.clone(),
                        });
                    }
                    let subject = values.pop_front();
                    let arguments = command_arguments(descriptor, values)?;
                    let row = match subject {
                        Some(Value::Table(row)) => row,
                        Some(Value::UserData(edit)) => {
                            return crate::component::actions::bind_edit(
                                lua, &edit, &pin, &command, arguments,
                            );
                        }
                        _ => {
                            return Err(Error::runtime(
                                "a command needs an issued row or edit base",
                            ));
                        }
                    };
                    let rendering =
                        lua.app_data_ref::<Rendering>().ok_or_else(|| {
                            Error::runtime("a command needs a current page row")
                        })?;
                    let mut binding = rendering
                        .rows
                        .bind(
                            rendering.mount,
                            &row,
                            &rendering.scope,
                            &pin,
                            &command,
                        )
                        .map_err(|error| {
                            Error::runtime(format!(
                                "invalid command row: {error:?}"
                            ))
                        })?;
                    binding.arguments = arguments;
                    lua.create_userdata(FrameBinding {
                        frame: rendering.frame.clone(),
                        target: binding,
                    })
                })?,
            )?;
        }
        service.set_readonly(true);
        services.raw_set(alias.as_str(), service)?;
    }
    services.set_readonly(true);
    Ok(services)
}

fn command_arguments(
    command: &Command,
    mut values: MultiValue,
) -> mlua::Result<BTreeMap<String, serde_json::Value>> {
    use serde_json::Value as Json;

    let mut arguments = BTreeMap::new();
    if !command.arguments.is_empty() {
        let Some(Value::Table(table)) = values.pop_front() else {
            return Err(Error::runtime(
                "the command needs a named argument table",
            ));
        };
        for pair in table.pairs::<Value, Value>() {
            let (name, value) = pair?;
            let Value::String(name) = name else {
                return Err(Error::runtime(
                    "command argument names must be strings",
                ));
            };
            let name = name.to_str()?;
            let kind = command
                .arguments
                .get(name.as_ref())
                .ok_or_else(|| Error::runtime("unexpected command argument"))?;
            let value = match value {
                Value::Table(list) if *kind == ArgumentType::ServerNames => {
                    Json::Array(server_names(&list)?)
                }
                Value::Boolean(value) => Json::Bool(value),
                Value::String(value)
                    if value.as_bytes().len() <= MAX_COMMAND_ARGUMENT_BYTES =>
                {
                    Json::String(value.to_str()?.to_owned())
                }
                Value::String(_) => {
                    return Err(Error::runtime(
                        "command argument exceeds the byte limit",
                    ));
                }
                _ => {
                    return Err(Error::runtime(
                        "command arguments must be strings or booleans",
                    ));
                }
            };
            arguments.insert(name.to_owned(), value);
        }
    }
    if !values.is_empty() {
        return Err(Error::runtime("unexpected trailing command arguments"));
    }
    command
        .validate_arguments(&arguments)
        .map_err(Error::external)?;
    Ok(arguments)
}

fn server_names(list: &Table) -> mlua::Result<Vec<serde_json::Value>> {
    let count = list.raw_len();
    if count > MAX_SERVER_NAMES {
        return Err(Error::runtime("too many server names"));
    }
    let mut values = Vec::with_capacity(count);
    for index in 1..=count {
        let Value::String(name) = list.raw_get::<Value>(index)? else {
            return Err(Error::runtime("server name must be a string"));
        };
        if name.as_bytes().len() > MAX_SERVER_NAME_BYTES {
            return Err(Error::runtime("invalid server name"));
        }
        values.push(serde_json::Value::String(name.to_str()?.to_owned()));
    }
    if list.clone().pairs::<Value, Value>().take(count + 1).count() != count {
        return Err(Error::runtime("server names must be a dense list"));
    }
    Ok(values)
}

pub(crate) fn declaration(
    lua: &Lua,
    value: &Table,
    contribution: ClientContribution,
) -> mlua::Result<(Page, List)> {
    let id = contribution.contribution.as_str();
    let title: String = value.raw_get("title")?;
    if title.trim().is_empty()
        || title.len() > 256
        || title.chars().any(char::is_control)
    {
        return Err(Error::runtime(format!(
            "contribution {id:?}: expected a project list page"
        )));
    }
    let raw: AnyUserData = value.raw_get("body")?;
    let list = raw.borrow::<List>()?;
    Ok((
        Page {
            contribution,
            title,
        },
        List {
            query: list.query.clone(),
            render: list.render.clone(),
            editors: editor::editors(lua, value, &list.query)?,
        },
    ))
}

fn lower_button(
    lua: &Lua,
    table: &Table,
    record: &RecordId,
    bindings: &mut BTreeMap<BindingRef, LocalControl>,
    targets: &mut BTreeMap<LocalControl, Binding>,
    sources: &mut BTreeMap<LocalControl, SourceSpan>,
) -> mlua::Result<Option<Value>> {
    if !matches!(table.raw_get::<Value>("piece")?, Value::String(piece) if piece == "button")
    {
        return Ok(None);
    }
    let binding = table.raw_get::<AnyUserData>("binding")?;
    let binding = binding.borrow::<FrameBinding>()?;
    let active = lua
        .app_data_ref::<Rendering>()
        .ok_or_else(|| Error::runtime("no current page frame"))?;
    if !Arc::ptr_eq(&binding.frame, &active.frame) {
        return Err(Error::runtime("row control uses an expired frame"));
    }
    let target = &binding.target;
    if &target.record.id != record {
        return Err(Error::external(crate::budget::WrongRow));
    }
    let key = NodeKey(
        table
            .raw_get::<Option<String>>("key")?
            .unwrap_or_else(|| target.command.clone()),
    );
    let label = table.raw_get("label")?;
    let local = LocalControl {
        key: key.clone(),
        entity: Some(record.clone()),
    };
    if targets.insert(local.clone(), target.clone()).is_some() {
        return Err(Error::runtime("row repeats a control key"));
    }
    if let Value::UserData(span) =
        table.raw_get::<Value>("__heiko_captured_source")?
        && let Ok(span) = span.borrow::<NativeSpan>()
    {
        sources.insert(local.clone(), span.0.clone());
    }
    let binding = BindingRef(bindings.len() as u64 + 1);
    bindings.insert(binding, local);
    lua.to_value(&Node::Button {
        key,
        label,
        binding,
    })
    .map(Some)
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{
        PackageId,
        Revision,
        binding::{Owner, Registry as Bindings},
        contract::ServiceContract,
        imports::ServiceImport,
        points::{Availability, Contribution, Preference, Registry},
        read::{Failure as ReadFailure, Page as ReadPage, RawPage, RawRecord},
        resolve::{PublishedService, resolve},
    };
    use serde_json::json;

    use super::*;

    #[test]
    fn client_effect_shape_constructs_only_typed_luau_create_drafts() {
        let contract = ServiceContract::parse_json(r#"{
            "new": {"version":1,"scope":"host","row":{},"commands":{
                "create":{"target":"create","returns":"repository","handler":"effect",
                    "arguments":{"name":"nonempty_string","servers":"server_names","cap":"optional_decimal"}}
            }}
        }"#).unwrap();
        let schema = &contract.0["new"];
        let published = PublishedService {
            provider: PackageId::new("agents-provider"),
            name: "agents.new".into(),
            schema: schema.clone(),
        };
        let import = ServiceImport {
            service: published.name.clone(),
            version: schema.version,
            queries: Default::default(),
            commands: ["create".into()].into(),
            optional: false,
        };
        let pins = resolve(
            &PackageId::new("layout"),
            &[],
            &[published],
            &BTreeMap::new(),
            [("agents".to_owned(), import)],
            &Resolutions::new(),
        )
        .unwrap();
        let Resolution::Available(pin) = &pins["agents"] else {
            panic!("expected an available host service");
        };
        let lua = Lua::new();
        install_pins(&lua, [("agents".to_owned(), pin.public.clone())].into());
        lua.globals()
            .set("services", services(&lua).unwrap())
            .unwrap();
        let draft: AnyUserData = lua
            .load(
                r#"return services.agents.create {
            name = "new-agent", servers = {"notes"}, cap = "9007199254740993",
        }"#,
            )
            .eval()
            .unwrap();
        let draft = draft.borrow::<CreateDraft>().unwrap();
        let id = OperationId::new();
        let frozen = draft.freeze(id, &SubmittedFields::new()).unwrap();
        assert_eq!(frozen.request().id, id);
        assert_eq!(
            frozen.request().arguments["cap"],
            json!("9007199254740993")
        );
        assert_eq!(frozen.request().arguments["servers"], json!(["notes"]));
        for input in [
            "{name='new-agent', servers={9007}}",
            "{name='new-agent', servers={[2]='notes'}}",
            "{name='new-agent', servers={'notes', token='canary'}}",
            "{name='new-agent', servers={{token='canary'}}}",
            "{name='new-agent', servers={}, cap=9007}",
            "{name='new-agent', servers={}, operation_id='spoof'}",
            "{name='new-agent', servers={}, target='row'}",
        ] {
            assert!(
                lua.load(format!("return services.agents.create {input}"))
                    .eval::<AnyUserData>()
                    .is_err(),
                "{input}"
            );
        }
    }

    const CHECKLIST: &str = r#"
local h = require("heiko")
local ui = h.ui
local tasks = h.services.tasks
return ui.project_page {
    id = "checklist", title = "Checklist",
    body = tasks.list():each(function(task)
        if task.done then return ui.text("Completed " .. task.title) end
        return ui.button("Finish " .. task.title, tasks.finish(task))
    end),
}
"#;

    fn fixture(source: &str) -> ListPage {
        fixture_with_contract(source, FIXTURE_CONTRACT)
    }

    const FIXTURE_CONTRACT: &str = r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string","done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#;

    fn fixture_with_contract(source: &str, contract: &str) -> ListPage {
        let package = PackageId::new("my-layout");
        let service = ServiceContract::parse_json(contract)
            .unwrap()
            .0
            .remove("tasks")
            .unwrap();
        let inventory = [PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".to_owned(),
            schema: service.clone(),
        }];
        let request = ServiceImport {
            service: "tracker.tasks".to_owned(),
            version: service.version,
            queries: ["list".to_owned()].into(),
            commands: ["finish".to_owned()].into(),
            optional: false,
        };
        let resolutions = resolve(
            &package,
            &[],
            &inventory,
            &BTreeMap::new(),
            [("tasks".to_owned(), request)],
            &BTreeMap::new(),
        )
        .unwrap();
        ListPage::load(
            Program::v1(
                package,
                [("layout".to_owned(), source.to_owned())].into(),
            ),
            "layout".to_owned(),
            &resolutions,
        )
        .unwrap()
    }

    #[test]
    fn client_multi_contribution_places_one_generation_and_preserves_native_owners()
     {
        use heiko_ui_client::{ContributionId, activation::Effect};

        use crate::{
            component::Component,
            composer::{Base, Props, Wrapper},
            root::Root,
            status::{RunStatus, StatusSet},
        };

        const ENTRY: &str = r#"
local h = require("heiko")
local ui, tasks = h.ui, h.services.tasks
local counter = require("counter")
counter.initialized += 1
assert(counter.initialized == 1)
local contribution = {
    ui.run_status { id = "status", render = function() return ui.status_line(counter.trace) end },
    ui.project_page { id = "checklist", title = "Checklist", body = tasks.list():each(function(task)
        counter.trace ..= ":page"
        return ui.button(task.title, tasks.finish(task), "same")
    end) },
    ui.replace.composer { id = "outer", wraps = "inside", render = function(_, base)
        counter.trace ..= ":outer"
        return ui.row({ ui.text("Outer"), base })
    end },
    ui.replace.composer { id = "inside", render = function(_, base)
        counter.trace ..= ":inside"
        return ui.stack({ ui.text("Inside"), base })
    end },
}
if require("config") then
    table.insert(contribution, ui.root { id = "window", render = function(_, nav, _, children)
        counter.trace ..= ":root"
        return ui.stack({ children.right, ui.button("Back", nav.back(), "same"), children.left })
    end })
end
return ui.contributions(contribution)
"#;
        const INSTANCE: &str = r#"
local ui = require("heiko").ui
return {
    init = function(props) return { count = props.seed } end,
    select = function() return {} end,
    update = function(model, event) return { count = model.count + event.delta } end,
    view = function(model) return ui.text(tostring(model.count)) end,
}
"#;
        let pins = fixture(CHECKLIST).collection.pins().clone();
        let package = PackageId::new("multi");
        let cancel = Cancellation::default();
        let load = |with_root| {
            let program = Program::v1(
                package.clone(),
                BTreeMap::from([
                    ("client".into(), ENTRY.into()),
                    (
                        "counter".into(),
                        "return { initialized = 0, trace = 'init' }".into(),
                    ),
                    (
                        "config".into(),
                        if with_root {
                            "return true"
                        } else {
                            "return false"
                        }
                        .into(),
                    ),
                ]),
            );
            Collection::load(program, "client".into(), pins.clone(), &cancel)
                .unwrap()
        };
        assert_eq!(load(false).contributions().len(), 4);
        let generation = load(true);
        assert_eq!(
            generation
                .contributions()
                .iter()
                .map(|item| (item.point, item.id.contribution.as_str()))
                .collect::<Vec<_>>(),
            [
                (Point::RunStatus, "status"),
                (Point::ProjectPage, "checklist"),
                (Point::Composer, "outer"),
                (Point::Composer, "inside"),
                (Point::Root, "window")
            ]
        );

        let owner = |surface: &str, contribution| Owner {
            window: 14,
            surface: surface.into(),
            package: package.clone(),
            contribution: ContributionId::new(contribution),
            project: Some("project".into()),
        };
        let program = Program::v1(
            package.clone(),
            [("instance".into(), INSTANCE.into())].into(),
        );
        let make = |seed| {
            Component::mount(
                program.clone(),
                "instance".into(),
                json!({"seed":seed}),
                &json!({}),
                &cancel,
            )
            .unwrap()
        };
        let (mut left, right) = (make(1), make(10));
        let mut actions = Bindings::default();
        let left_owner = owner("left", "counter");
        let right_owner = owner("right", "counter");
        let left_mount = actions.mount(left_owner.clone()).unwrap();
        let right_mount = actions.mount(right_owner.clone()).unwrap();
        let same = LocalControl {
            key: NodeKey("same".into()),
            entity: None,
        };
        let left_action = actions
            .paint(left_mount, [(same.clone(), json!({"delta":2}))])
            .unwrap()[&same];
        actions
            .paint(right_mount, [(same.clone(), json!({"delta":5}))])
            .unwrap();

        let root =
            Root::from_collection(generation.clone(), Some("window")).unwrap();
        let slots =
            [("left".into(), left_mount), ("right".into(), right_mount)].into();
        let frame = root.render_with_children(&json!({}), &slots).unwrap();
        let Node::Stack { children, .. } = frame.plan.root() else {
            panic!("root stack")
        };
        assert!(
            matches!(&children[..], [Node::Mount { token: right, .. }, Node::Button {..}, Node::Mount { token: left, .. }]
            if frame.children[right] == right_mount && frame.children[left] == left_mount)
        );
        assert_eq!(frame.targets[&same], Effect::Back);
        assert!(actions.resolve(&right_owner, left_action).is_none());
        left.activate(
            actions.resolve(&left_owner, left_action).unwrap(),
            &json!({}),
            &cancel,
        )
        .unwrap();
        assert_eq!(left.frame().model, json!({"count": 3}));
        assert_eq!(right.frame().model, json!({"count": 10}));

        let base = Base {
            owner: owner("native", "native-composer"),
            control: same.clone(),
        };
        let wrapper =
            Wrapper::from_collection(generation.clone(), Some("outer"))
                .unwrap();
        let frame = wrapper
            .compose(Props { compact: false }, &base, &[], &cancel)
            .unwrap();
        assert!(std::ptr::eq(frame.mounted.unwrap().1, &base));
        let Node::Row { children, .. } = frame.plan.root() else {
            panic!("outer row")
        };
        assert!(matches!(&children[1], Node::Stack {children, ..}
            if matches!(&children[0], Node::Text {text, ..} if text == "Inside")
            && matches!(&children[1], Node::Mount {token, ..} if *token == frame.mounted.unwrap().0)));

        let list =
            ListPage::from_collection(generation.clone(), Some("checklist"))
                .unwrap();
        let mut pages = Bindings::default();
        let page_owner = owner("project-page", "checklist");
        let list_mount = pages.mount(page_owner.clone()).unwrap();
        let read = ReadState::Ready(page(&list, [("record", "Task", false)]));
        let frame = render(&list, list_mount, &read, Layout::Stack).unwrap();
        let bindings = pages.paint(list_mount, frame.targets.clone()).unwrap();
        let action = *bindings.values().next().unwrap();
        assert_eq!(
            pages
                .resolve(&page_owner, action)
                .unwrap()
                .record
                .id
                .as_str(),
            "record"
        );
        assert!(pages.resolve(&owner("window", "window"), action).is_none());

        let status = StatusSet::from_collection(generation);
        let lines = status.render(&RunStatus { issue: None }, &cancel);
        assert_eq!(
            lines[0].1.as_ref().unwrap().as_ref().unwrap().text,
            "init:root:outer:inside:page"
        );
        assert_eq!(
            root.render_with_children(&json!({}), &slots)
                .unwrap()
                .children
                .len(),
            2
        );
        let aliases =
            [("a".into(), left_mount), ("b".into(), left_mount)].into();
        assert!(root.render_with_children(&json!({}), &aliases).is_err());
        assert_eq!(
            actions.resolve(&left_owner, left_action),
            Some(&json!({"delta":2}))
        );
    }

    #[test]
    fn client_multi_contribution_rejects_the_whole_invalid_generation() {
        use crate::status::{RunStatus, StatusSet};

        let cancel = Cancellation::default();
        let load = |tail: &str| {
            let source = format!(
                r#"
local ui = require("heiko").ui
return {{
    ui.run_status {{ id = "first", render = function() return ui.status_line("active") end }},
    {tail}
}}
"#
            );
            Collection::load(
                Program::v1(
                    PackageId::new("multi"),
                    [("client".into(), source)].into(),
                ),
                "client".into(),
                BTreeMap::new(),
                &cancel,
            )
        };
        let active = StatusSet::from_collection(load("").unwrap());
        for (tail, context) in [
            (
                r#"{ point = "root", id = "first", render = function() end }"#,
                "DuplicateIdentity",
            ),
            (
                r#"ui.replace.composer { id = "a", wraps = "b", render = function() end },
                ui.replace.composer { id = "b", wraps = "a", render = function() end }"#,
                "recursive composer",
            ),
            (
                r#"ui.root { id = "typo", redner = function() end }"#,
                "contribution typo",
            ),
            (
                r#"{ point = "project_page", id = "late", title = "Late", body = "invalid" }"#,
                "contribution \"late\"",
            ),
        ] {
            let error = load(tail).err().expect("candidate refused");
            assert_eq!(error.phase, crate::Phase::Load);
            assert!(error.to_string().contains("src/client.luau"), "{error}");
            assert!(error.message.contains(context), "{error}");
            let unchanged = active.render(&RunStatus { issue: None }, &cancel);
            assert_eq!(unchanged.len(), 1);
            assert_eq!(
                unchanged[0].1.as_ref().unwrap().as_ref().unwrap().text,
                "active"
            );
        }
    }

    #[test]
    fn client_multi_contribution_does_not_republish_previous_frame_actions() {
        use crate::root::Root;

        let source = CHECKLIST.replace("return ui.project_page", "local previous
return ui.project_page").replace(
            r#"return ui.button("Finish " .. task.title, tasks.finish(task))"#,
            r#"
        local next = tasks.finish(task)
        local action = previous or next
        previous = next
        return ui.button(task.title, action)
"#,
        );
        let list = fixture(&source);
        let mount = mount(&list);
        let read = ReadState::Ready(page(&list, [("record", "Task", false)]));
        assert!(render(&list, mount, &read, Layout::Stack).is_ok());
        let error = render(&list, mount, &read, Layout::Stack).err().unwrap();
        assert!(error.message.contains("expired frame"), "{error}");

        let root = Root::load(
            Program::v1(
                PackageId::new("layout"),
                [(
                    "client".into(),
                    r#"
local ui = require("heiko").ui
local previous
return ui.root { id="window", render=function(_, nav)
    local next = nav.back
    local action = (previous or next)()
    previous = next
    return ui.button("Back", action)
end }
"#
                    .into(),
                )]
                .into(),
            ),
            "client".into(),
        )
        .unwrap();
        assert!(root.render(&json!({})).is_ok());
        let error = root.render(&json!({})).err().unwrap();
        assert!(error.message.contains("expired frame"), "{error}");
    }

    #[test]
    fn client_issue_service_binds_one_read_id_from_luau() {
        let contract = FIXTURE_CONTRACT
            .replace(r#""returns":"rows","limit":50"#, r#""returns":{"record":{"edit":"finish"}},"limit":1"#)
            .replace(r#""returns":"row""#, r#""returns":"row","handler":"transaction","row_revision":"project""#);
        let source =
            CHECKLIST.replace("tasks.list()", r#"tasks.list("original")"#);
        let list = fixture_with_contract(&source, &contract);
        let query = key(&list);
        assert_eq!(
            query.scope.arguments,
            BTreeMap::from([(
                "id".into(),
                FieldValue::String("original".into())
            )])
        );
        let pin = list.query_pin();
        let revision = Revision::new("r-1");
        let raw = RawPage {
            snapshot: revision.clone(),
            rows: vec![RawRecord {
                id: RecordId::new("original"),
                revision,
                fields: BTreeMap::from([
                    ("title".into(), json!("Issue")),
                    ("done".into(), json!(false)),
                ]),
            }],
            next: None,
        };
        let read = ReadPage::validate(
            query.clone(),
            raw.clone(),
            &pin.queries["list"],
            &pin.row,
        )
        .unwrap();
        let frame =
            render(&list, mount(&list), &ReadState::Ready(read), Layout::Stack)
                .unwrap();
        assert_eq!(
            frame.targets.values().next().unwrap().record.id,
            RecordId::new("original")
        );

        let mut forged = raw;
        forged.rows[0].id = RecordId::new("foreign");
        assert!(
            ReadPage::validate(query, forged, &pin.queries["list"], &pin.row)
                .is_err()
        );
    }

    #[test]
    fn client_command_arguments_snapshot_luau_tables_and_keep_native_target() {
        let contract = FIXTURE_CONTRACT.replace(
            r#""returns":"row""#,
            r#""returns":"row","arguments":{"title":"string","description":"string"}"#,
        );
        let source = CHECKLIST.replace(
            r#"return ui.button("Finish " .. task.title, tasks.finish(task))"#,
            r#"
        local input = { title = "Before", description = "First\nline" }
        local action = tasks.finish(task, input)
        input.title = "After"
        input.description = "Different"
        return ui.button("Finish " .. task.title, action)
"#,
        );
        let frame = |source: &str| {
            let list = fixture_with_contract(source, &contract);
            let read =
                ReadState::Ready(page(&list, [("original", "Task", false)]));
            render(&list, mount(&list), &read, Layout::Stack)
        };
        let drawn = frame(&source).unwrap();
        let binding = drawn.targets.values().next().unwrap();
        assert_eq!(binding.record.id.as_str(), "original");
        assert_eq!(binding.record.revision.as_str(), "r-1");
        assert_eq!(
            binding.arguments,
            [
                ("title".into(), json!("Before")),
                ("description".into(), json!("First\nline"))
            ]
            .into()
        );
        for input in [
            "task",
            "task, { title = 'A' }",
            "task, { title = 1, description = 'B' }",
            "task, { title = 'A', description = 'B', id = 'other' }",
            "task, { title = 'A', description = 'B', expected_revision = 'r-2' }",
            "task, { title = string.rep('x', 16385), description = 'B' }",
            "task, { title = 'A', description = 'B' }, 'other'",
            "{ id = 'other', revision = 'r-3' }, input",
        ] {
            let hostile = source.replace("task, input", input);
            assert!(frame(&hostile).is_err(), "{input}");
        }
    }

    fn key(list: &ListPage) -> QueryKey {
        list.query(
            "host".to_owned(),
            "principal".to_owned(),
            "project".to_owned(),
        )
    }

    fn mount(list: &ListPage) -> MountId {
        let contribution = &list.page().contribution;
        Bindings::<Binding>::default()
            .mount(Owner {
                window: 1,
                surface: "page".to_owned(),
                package: contribution.package.clone(),
                contribution: contribution.contribution.clone(),
                project: Some("project".to_owned()),
            })
            .unwrap()
    }

    fn page(
        list: &ListPage,
        rows: impl IntoIterator<Item = (&'static str, &'static str, bool)>,
    ) -> ReadPage {
        let pin = list.query_pin();
        ReadPage::validate(
            key(list),
            RawPage {
                snapshot: Revision::new("p-1"),
                rows: rows
                    .into_iter()
                    .map(|(id, title, done)| RawRecord {
                        id: RecordId::new(id),
                        revision: Revision::new(if done {
                            "r-2"
                        } else {
                            "r-1"
                        }),
                        fields: [
                            ("title".to_owned(), json!(title)),
                            ("done".to_owned(), json!(done)),
                        ]
                        .into(),
                    })
                    .collect(),
                next: None,
            },
            &pin.queries["list"],
            &pin.row,
        )
        .unwrap()
    }

    fn render(
        list: &ListPage,
        mount: MountId,
        read: &ReadState,
        layout: Layout,
    ) -> Result<Frame, Failure> {
        list.render(mount, &key(list), read, layout, Cancellation::default())
    }

    fn keys(frame: &Frame) -> Vec<&str> {
        let (Node::Stack { children, .. } | Node::Row { children, .. }) =
            frame.plan.root()
        else {
            panic!("expected list container")
        };
        children
            .iter()
            .filter_map(Node::key)
            .map(|key| key.0.as_str())
            .collect()
    }

    #[test]
    fn client_list_page_derives_the_documented_query_and_stable_rows() {
        let list = fixture(CHECKLIST);
        let mount = mount(&list);
        let query = key(&list);
        assert_eq!(query.scope.query, "list");
        assert_eq!(query.scope.provider.as_str(), "tracker");
        let registry = Registry::new(vec![Contribution {
            id: list.page().contribution.clone(),
            point: Point::ProjectPage,
            availability: Availability::Ready,
        }])
        .unwrap();
        let pages = registry
            .resolve(Point::ProjectPage, Preference::default())
            .unwrap();
        assert_eq!(pages.len(), 1);
        assert_eq!(pages[0].id, list.page().contribution);
        let address = list.page().address();
        assert_eq!(address.package.as_str(), "my-layout");
        assert_eq!(address.page.as_str(), "checklist");

        let mail = ("mail", "Mail", false);
        let invoice = ("invoice", "Invoice", false);
        let first = ReadState::Ready(page(&list, [mail, invoice]));
        let swapped = ReadState::Ready(page(&list, [invoice, mail]));
        let start = render(&list, mount, &first, Layout::Stack).unwrap();
        let repeat = render(&list, mount, &first, Layout::Stack).unwrap();
        let moved = render(&list, mount, &swapped, Layout::Row).unwrap();
        assert_eq!(start.plan, repeat.plan);
        assert_eq!(start.targets, repeat.targets);
        assert_eq!(start.bindings, repeat.bindings);
        assert_eq!(keys(&start), ["row:mail", "row:invoice"]);
        assert_eq!(keys(&moved), ["row:invoice", "row:mail"]);
        assert_ne!(start.plan, moved.plan);
        assert_eq!(start.targets, moved.targets);
        assert!(
            start
                .targets
                .values()
                .all(|action| action.scope == query.scope)
        );

        let completed =
            ReadState::Ready(page(&list, [("invoice", "Invoice", true), mail]));
        let completed =
            render(&list, mount, &completed, Layout::Stack).unwrap();
        assert_eq!(keys(&completed), ["row:invoice", "row:mail"]);
        assert_eq!(completed.targets.len(), 1);
        let (control, action) = completed.targets.iter().next().unwrap();
        assert_eq!(control.entity.as_ref().unwrap().as_str(), "mail");
        assert_eq!(&start.targets[control], action);
        let value = serde_json::to_value(completed.plan.root()).unwrap();
        assert_eq!(
            value["children"][1]["children"][0]["text"],
            "Completed Invoice"
        );
    }

    #[test]
    fn client_list_page_rejects_forged_rows_and_distinguishes_read_outcomes() {
        let list = fixture(CHECKLIST);
        let mount_id = mount(&list);
        let empty = page(&list, []);
        let read = ReadState::Ready(page(&list, [("mail", "Mail", false)]));
        let states = [
            (ReadState::Loading, "Loading records…"),
            (ReadState::Ready(empty.clone()), "No records"),
            (ReadState::Stale(empty), "Records are out of date"),
            (ReadState::Unavailable, "Records are unavailable"),
            (ReadState::Denied, "Access to records was denied"),
            (
                ReadState::Error(ReadFailure::ReadFailed(
                    "internal".to_owned(),
                )),
                "Could not read records",
            ),
        ];
        for (state, expected) in states {
            let frame = render(&list, mount_id, &state, Layout::Stack).unwrap();
            assert!(frame.bindings.is_empty());
            assert!(frame.targets.is_empty());
            let value = serde_json::to_value(frame.plan.root()).unwrap();
            assert_eq!(value["children"][1]["text"], expected);
        }
        for (old, new) in [
            ("tasks.finish(task)", "\"finish\""),
            ("tasks.finish(task)", "tasks.finish(table.clone(task))"),
            (
                "ui.button(\"Finish \" .. task.title, tasks.finish(task))",
                "42",
            ),
            (
                "ui.button(\"Finish \" .. task.title, tasks.finish(task))",
                "{ piece = \"mount\", token = 1 }",
            ),
        ] {
            let bad = fixture(&CHECKLIST.replace(old, new));
            assert!(
                render(&bad, mount_id, &read, Layout::Stack).is_err(),
                "{new}"
            );
        }
        let wrong = list.query(
            "host".to_owned(),
            "principal".to_owned(),
            "wrong".to_owned(),
        );
        assert!(
            list.render(
                mount_id,
                &wrong,
                &read,
                Layout::Stack,
                Cancellation::default()
            )
            .is_err()
        );
    }
}
