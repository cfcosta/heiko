//! Analyzer modules derived from public service contracts and resolved imports.

use std::fmt::Write;

use heiko_ui_client::{
    contract::{
        ArgumentType,
        Command,
        CommandHandler,
        CommandTarget,
        FieldType,
        GraphShape,
        QueryResult,
        RowRevision,
        Scope,
        ServiceContract,
    },
    resolve::{PublicPin, Resolution, Resolutions},
    type_names::{string_literal, table_key, type_symbol},
};

pub struct Modules {
    pub client: String,
    pub provider: String,
    pub test: String,
}

pub(crate) fn ui_members() -> impl Iterator<Item = &'static str> {
    CLIENT
        .split_once("\ntype UI = {\n")
        .expect("client UI declaration")
        .1
        .lines()
        .take_while(|line| *line != "}")
        .filter_map(|line| line.trim().strip_prefix("read ")?.split_once(':'))
        .map(|(name, _)| name)
}

pub fn emit(contract: &ServiceContract, resolutions: &Resolutions) -> Modules {
    emit_public(
        contract,
        resolutions.iter().filter_map(|(alias, value)| match value {
            Resolution::Available(service) => {
                Some((alias.as_str(), &service.public))
            }
            Resolution::OptionalUnavailable(_) => None,
        }),
    )
}

pub fn emit_public<'a>(
    contract: &ServiceContract,
    pins: impl IntoIterator<Item = (&'a str, &'a PublicPin)>,
) -> Modules {
    Modules {
        client: client(pins.into_iter().collect()),
        provider: provider(contract),
        test: test(),
    }
}

const CLIENT: &str = include_str!("client_types.luau");

// Luau's structural table subtyping otherwise accepts declared fields alongside
// extra fields. The generic argument preserves the caller's inferred shape.
const EXACT_COMMAND_ARGUMENTS: &str = r#"
type function ExactClientArguments(actual, contract)
    local allowed = contract:properties()
    local function check(shape)
        if shape:is("union") or shape:is("intersection") then
            for _, member in shape:components() do
                check(member)
            end
        elseif shape:is("table") then
            for key, _ in shape:properties() do
                local known = false
                for field, _ in allowed do
                    if key:value() == field:value() then
                        known = true
                        break
                    end
                end
                if not known then
                    error("unknown client command argument " .. tostring(key:value()))
                end
            end
        end
    end
    check(actual)
    return actual
end
"#;

fn client(pins: std::collections::BTreeMap<&str, &PublicPin>) -> String {
    let mut window_fields = String::new();
    let mut nav_methods = String::new();
    let mut slice_types = String::new();
    macro_rules! emit_client_slice {
        ($slice:ty) => {
            if !<$slice as heiko_ui_client::slice::ClientSlice>::EMIT_IN_CLIENT
            {
                // Window/Navigation declarations remain inline in CLIENT.
            } else {
                if !<$slice as heiko_ui_client::slice::ClientSlice>::LUAU_TYPES
                    .is_empty()
                {
                    slice_types.push_str(
                        <$slice as heiko_ui_client::slice::ClientSlice>::LUAU_TYPES,
                    );
                }
                writeln!(
                    window_fields,
                    "    read {}: {}?,",
                    <$slice as heiko_ui_client::slice::ClientSlice>::PROP,
                    <$slice as heiko_ui_client::slice::ClientSlice>::VIEW_TYPE,
                )
                .unwrap();
                writeln!(
                    nav_methods,
                    "    read {}: ({}) -> Action,",
                    <$slice as heiko_ui_client::slice::ClientSlice>::NAV,
                    <$slice as heiko_ui_client::slice::ClientSlice>::ACTION_TYPE,
                )
                .unwrap();
            }
        };
    }
    heiko_ui_client::for_each_client_slice!(emit_client_slice);

    let mut source = CLIENT
        .replace("    -- __CLIENT_SLICE_WINDOW_FIELDS__\n", &window_fields)
        .replace("    -- __CLIENT_SLICE_NAV_METHODS__\n", &nav_methods);
    for definition in heiko_ui_client::route::LUAU_TYPES {
        source.push_str(definition);
    }
    source.push_str(heiko_ui_client::run_header::LUAU_TYPES);
    source.push_str(heiko_ui_client::transcript_page::LUAU_TYPES);
    source.push_str(heiko_ui_client::inspector::LUAU_TYPES);
    source.push_str(heiko_ui_client::composer_media::LUAU_TYPES);
    source.push_str(heiko_ui_client::composer_model::LUAU_TYPES);
    source.push_str(heiko_ui_client::composer_slash::LUAU_TYPES);
    source.push_str(heiko_ui_client::composer_context::LUAU_TYPES);
    source.push_str(&slice_types);
    if pins.values().any(|pin| {
        pin.commands
            .values()
            .any(|command| !command.arguments.is_empty())
    }) {
        source.push_str(EXACT_COMMAND_ARGUMENTS);
    }
    let mut aliases = String::new();
    let mut rows = String::new();
    for (alias, service) in pins {
        let identity = format!(
            "{}:{}@{}",
            service.provider.as_str(),
            service.name,
            service.version
        );
        let row = type_symbol("client-row", alias);
        let query_type = type_symbol("client-query", alias);
        let api = type_symbol("client-service", alias);
        if service.scope == Scope::Project
            && (service.queries.is_empty()
                || !service.commands.is_empty()
                || service.queries.values().any(|query| {
                    !matches!(query.returns, QueryResult::Graph(_))
                }))
        {
            write_row(&mut source, &row, &identity, &service.row);
            writeln!(rows, "    read {}: {row},", table_key(alias)).unwrap();
        }
        if service
            .queries
            .values()
            .any(|query| !matches!(query.returns, QueryResult::Graph(_)))
        {
            writeln!(source, "type {query_type} = {{ read __heiko_query: \"native\", read each: (self: {query_type}, render: ({row}) -> Piece) -> List }}").unwrap();
        }
        let mut methods = String::new();
        for (name, query) in &service.queries {
            let result = match &query.returns {
                QueryResult::Rows
                | QueryResult::Record(_)
                | QueryResult::Paged(_) => query_type.clone(),
                QueryResult::Graph(shape) => {
                    let graph =
                        type_symbol(&format!("client-graph-{}", name), alias);
                    write_graph(
                        &mut source,
                        &graph,
                        &service.row,
                        shape,
                        u32::from(query.limit),
                    );
                    graph
                }
            };
            let arguments = match &query.returns {
                QueryResult::Record(_) => "string",
                QueryResult::Paged(page) => match page
                    .filter_by
                    .as_ref()
                    .and_then(|field| service.row.get(field))
                {
                    Some(FieldType::String) => "string",
                    Some(FieldType::Boolean) => "boolean",
                    None => "",
                },
                _ => "",
            };
            writeln!(
                methods,
                "    read {}: ({arguments}) -> {result}, -- services.{alias}.queries.{name}",
                table_key(name)
            )
            .unwrap();
        }
        write!(source, "type {api} = {{\n{methods}").unwrap();
        for (name, command) in &service.commands {
            let arguments = command_arguments(command);
            if command.target == CommandTarget::Create {
                let (parameters, generics) = match arguments.strip_prefix(", ")
                {
                    Some(shape) => (
                        format!(
                            "Arguments & {shape} & ExactClientArguments<Arguments, {shape}>"
                        ),
                        "<Arguments>",
                    ),
                    None => (String::new(), ""),
                };
                writeln!(
                    source,
                    "    read {}: {generics}({parameters}) -> CreateDraft, -- services.{alias}.commands.{name}",
                    table_key(name),
                ).unwrap();
                continue;
            }
            let (generics, arguments) = match arguments.strip_prefix(", ") {
                Some(shape) => (
                    "<Arguments>",
                    format!(
                        ", Arguments & {shape} & ExactClientArguments<Arguments, {shape}>"
                    ),
                ),
                None => ("", arguments),
            };
            writeln!(
                source,
                "    read {}: {generics}({row} | EditBase{arguments}) -> Action, -- services.{alias}.commands.{name}",
                table_key(name),
            )
            .unwrap();
        }
        writeln!(source, "}}\n").unwrap();
        writeln!(aliases, "    read {}: {api},", table_key(alias)).unwrap();
    }
    writeln!(source, "type Services = {{\n{aliases}}}").unwrap();
    writeln!(source, "export type ServiceRows = {{\n{rows}}}").unwrap();
    source.push_str(
        "type SDK = { read ui: UI, read api: number, read services: Services }\n",
    );
    return_module(&mut source, "SDK");
    source
}

fn write_graph(
    source: &mut String,
    name: &str,
    fields: &std::collections::BTreeMap<String, FieldType>,
    shape: &GraphShape,
    max_records: u32,
) {
    let record = format!("{name}_record");
    let kinds = shape
        .links
        .kinds
        .iter()
        .map(|kind| string_literal(kind.as_str()))
        .collect::<Vec<_>>()
        .join(" | ");
    writeln!(source, "type {record} = {{\n    read fields: {{").unwrap();
    for (field, ty) in fields {
        writeln!(
            source,
            "        read {}: {},",
            table_key(field),
            field_type(*ty)
        )
        .unwrap();
    }
    writeln!(source, "    }},\n    read links: {{ read [number]: {{ read kind: {kinds}, read id: string }} }},\n}}").unwrap();
    writeln!(source, "-- At most {max_records} picker IDs and records, with {} links per record.", u32::from(shape.links.limit)).unwrap();
    writeln!(source, "export type {name} = {{\n    read status: \"complete\",\n    read project: string,\n    read snapshot: string,\n    read epic: string?,\n    read picker: {{ read [number]: string }},\n    read records: {{ read [string]: {record} }},\n}} | {{\n    read status: \"incomplete\",\n    read project: string,\n    read snapshot: string,\n    read reason: \"bounds\" | \"link_closure\",\n}}").unwrap();
}

fn write_row(
    source: &mut String,
    row: &str,
    identity: &str,
    fields: &std::collections::BTreeMap<String, FieldType>,
) {
    writeln!(source, "export type {row} = {{").unwrap();
    source.push_str("    read id: string,\n    read revision: string,\n");
    writeln!(
        source,
        "    read [\"$heiko.service\"]: {},",
        string_literal(identity)
    )
    .unwrap();
    for (name, field) in fields {
        writeln!(
            source,
            "    read {}: {},",
            table_key(name),
            field_type(*field)
        )
        .unwrap();
    }
    source.push_str("}\n");
}

fn field_type(field: FieldType) -> &'static str {
    match field {
        FieldType::String => "string",
        FieldType::Boolean => "boolean",
    }
}

fn command_arguments(command: &Command) -> String {
    if command.arguments.is_empty() {
        return String::new();
    }
    let mut source = String::from(", {");
    for (name, field) in &command.arguments {
        let kind = match field {
            ArgumentType::Boolean => "boolean",
            ArgumentType::String | ArgumentType::NonemptyString => "string",
            ArgumentType::OptionalString | ArgumentType::OptionalDecimal => {
                "string?"
            }
            ArgumentType::ServerNames => "{ read [number]: string }",
        };
        write!(source, " read {}: {kind},", table_key(name)).unwrap();
    }
    source.push_str(" }");
    source
}

// The legacy declaration file remains unchanged. Analyzer modules reuse the
// type aliases that precede its global declarations.
fn legacy_aliases() -> &'static str {
    heiko_luau_plugins::HEIKO_TYPES
        .split_once("\ndeclare ")
        .expect("legacy definitions contain global declarations")
        .0
}

fn provider(contract: &ServiceContract) -> String {
    let mut source = String::from(
        "--!strict\n-- Generated by heiko-plugin types for provider sources.\n",
    );
    let (before, sdk) = legacy_aliases()
        .split_once("type Heiko = {\n")
        .expect("legacy SDK alias");
    source.push_str(before);
    let mut services = String::new();
    for (name, service) in &contract.0 {
        let row = type_symbol("provider-row", name);
        let patch = type_symbol("provider-patch", name);
        let registration = type_symbol("provider-service", name);
        if service.scope == Scope::Project {
            write_row(&mut source, &row, name, &service.row);
        }
        for mode in [RowRevision::Record, RowRevision::Project] {
            if service.commands.values().any(|command| {
                command.handler == CommandHandler::Transaction
                    && command.row_revision == mode
            }) {
                write_transaction(&mut source, name, mode, &service.row);
            }
        }
        if service.scope == Scope::Project {
            writeln!(source, "export type {patch} = {{").unwrap();
            for (field, kind) in &service.row {
                writeln!(
                    source,
                    "    {}: {}?,",
                    table_key(field),
                    field_type(*kind)
                )
                .unwrap();
            }
            writeln!(source, "}}").unwrap();
        }
        writeln!(source, "type {registration} = {{").unwrap();
        if service.scope == Scope::Project {
            source.push_str("    records: { prefix: string },\n");
        }
        if !service.queries.is_empty() {
            source.push_str("    queries: {\n");
            for query in service.queries.keys() {
                writeln!(source, "        {}: () -> never,", table_key(query))
                    .unwrap();
            }
            source.push_str("    },\n");
        }
        if !service.commands.is_empty() {
            source.push_str("    commands: {\n");
            for (method, command) in &service.commands {
                let arguments = command_arguments(command);
                let (parameters, result) = match command.handler {
                    CommandHandler::Patch => {
                        (format!("{row}{arguments}"), patch.clone())
                    }
                    CommandHandler::Effect => (
                        arguments.strip_prefix(", ").unwrap_or("").to_owned(),
                        "{ repository: string }".to_owned(),
                    ),
                    CommandHandler::Transaction => {
                        let arguments = if arguments.is_empty() {
                            ", {}"
                        } else {
                            &arguments
                        };
                        let (transaction_row, transaction) =
                            transaction_types(name, command.row_revision);
                        (
                            format!("{row}{arguments}, {transaction}"),
                            transaction_row,
                        )
                    }
                };
                let kind = if command.handler == CommandHandler::Transaction {
                    " | { read __heiko_transaction_module: string }"
                } else {
                    ""
                };
                writeln!(
                    source,
                    "        {}: (({parameters}) -> {result}){kind},",
                    table_key(method),
                )
                .unwrap();
            }
            source.push_str("    },\n");
        }
        source.push_str("}\n");
        writeln!(services, "    {}: {registration},", table_key(name)).unwrap();
    }
    writeln!(source, "type Registrations = {{\n{services}}}").unwrap();
    source.push_str(
        "type PluginSpec = { services: Registrations, [string]: unknown }\n",
    );
    source.push_str("type SDK = {\n    plugin: (PluginSpec) -> PluginSpec,\n");
    for line in sdk.lines().filter(|line| {
        let line = line.trim_start();
        !line.starts_with("plugin:") && !line.starts_with("test:")
    }) {
        writeln!(source, "{line}").unwrap();
    }
    return_module(&mut source, "SDK");
    source
}

fn transaction_types(service: &str, mode: RowRevision) -> (String, String) {
    let domain = match mode {
        RowRevision::Record => "provider-transaction",
        RowRevision::Project => "provider-project-transaction",
    };
    let transaction = type_symbol(domain, service);
    (format!("{transaction}_row"), transaction)
}

fn write_transaction(
    source: &mut String,
    name: &str,
    mode: RowRevision,
    fields: &std::collections::BTreeMap<String, FieldType>,
) {
    let (row, transaction) = transaction_types(name, mode);
    writeln!(source, "type {row} = {{\n    id: string,").unwrap();
    if mode == RowRevision::Record {
        source.push_str("    revision: string,\n");
    }
    for (field, kind) in fields {
        writeln!(source, "    {}: {},", table_key(field), field_type(*kind))
            .unwrap();
    }
    writeln!(source, "}}\ntype {transaction} = {{\n    read now: number,\n    read trim_text: (string) -> string,\n    read get: (string) -> ({row} | number)?,\n    read list: (string) -> {{ read [number]: {{ read key: string, read value: {row} }} }},\n    read put: (string, {row}) -> (),\n    read bump: () -> number,\n}}").unwrap();
}

fn test() -> String {
    let mut source = String::from(
        "--!strict\n-- Generated by heiko-plugin types for test sources.\n",
    );
    source.push_str(legacy_aliases());
    source.push_str(heiko_ui_client::luau_sdk::FIXTURE_TEST_TYPES);
    return_module(&mut source, "SDK");
    source
}

pub fn shared() -> String {
    let mut source = String::from(
        "--!strict\n-- Generated by heiko-plugin types for shared sources.\n",
    );
    source.push_str(legacy_aliases());
    source.push_str(
        r#"
type Pure = {
    read ui: {
        read text: (string) -> UiPiece,
        read badge: (string, boolean?) -> UiPiece,
        read stack: ({ UiChild }) -> UiPiece,
        read row: ({ UiChild }) -> UiPiece,
    },
    read machine: (HeikoMachineSpec) -> HeikoMachine,
}
"#,
    );
    return_module(&mut source, "Pure");
    source
}

fn return_module(source: &mut String, result: &str) {
    writeln!(source, "return (nil :: unknown) :: {result}").unwrap();
}

#[cfg(test)]
mod tests {
    mod create_tests;
    use std::{
        collections::BTreeMap,
        fs,
        path::Path,
        process::{Command, Output},
    };

    use heiko_ui_client::{
        PackageId,
        imports::ServiceImport,
        resolve::{PublishedService, resolve},
    };

    use super::*;

    const CONTRACT: &str = r#"{
        "tasks": {
            "version": 1, "scope": "project", "row": {"title": "string", "done": "boolean"},
            "queries": {"list": {"returns": "rows", "limit": 50}},
            "commands": {"finish": {"target": "row", "returns": "row"}}
        }
    }"#;

    const LAYOUT: &str = r#"
local h = require("./client")
local tasks = h.services.tasks
return h.ui.project_page {
    id = "checklist", title = "Checklist",
    body = tasks.list():each(function(task)
        local label: string = task.title
        local finished: boolean = task.done
        if finished then return h.ui.text(label) end
        return h.ui.button("Finish " .. label, tasks.finish(task))
    end),
}
"#;

    const PROVIDER: &str = r#"
local h = require("./provider")
return h.plugin {
    uses = {store = true},
    services = {tasks = {
        records = {prefix = "task/"},
        queries = {list = h.records.list},
        commands = {finish = function(task)
            local title: string = task.title
            assert(title ~= "")
            return {done = true}
        end},
    }},
}
"#;

    fn inputs(
        contract: &ServiceContract,
        layout: &str,
        writing: bool,
    ) -> Resolutions {
        let tasks = &contract.0["tasks"];
        let mut inventory = Vec::new();
        let mut requests = Vec::new();
        for alias in ["tasks", "other"] {
            let name = format!("tracker.{alias}");
            inventory.push(PublishedService {
                provider: PackageId::new("tracker"),
                name: name.clone(),
                schema: tasks.clone(),
            });
            requests.push((
                alias.to_owned(),
                ServiceImport {
                    service: name,
                    version: tasks.version,
                    queries: ["list".to_owned()].into(),
                    commands: if writing {
                        ["finish".to_owned()].into()
                    } else {
                        Default::default()
                    },
                    optional: false,
                },
            ));
        }
        resolve(
            &PackageId::new(layout),
            &[],
            &inventory,
            &BTreeMap::new(),
            requests,
            &Resolutions::new(),
        )
        .unwrap()
    }

    fn write_modules(dir: &Path, modules: Modules) {
        for (name, source) in [
            ("client", modules.client),
            ("provider", modules.provider),
            ("test", modules.test),
        ] {
            fs::write(dir.join(format!("{name}.luau")), source).unwrap();
        }
    }

    fn analyze(dir: &Path, source: &str) -> Output {
        fs::write(dir.join("entry.luau"), ["--!strict\n", source].concat())
            .unwrap();
        let program = std::env::var_os("HEIKO_LUAU_ANALYZE")
            .unwrap_or_else(|| "luau-analyze".into());
        Command::new(program)
            .arg("--mode=strict")
            .arg("entry.luau")
            .current_dir(dir)
            .output()
            .expect(
                "luau-analyze from the development shell or HEIKO_LUAU_ANALYZE",
            )
    }

    fn check(dir: &Path, source: &str, expected: bool) {
        let result = analyze(dir, source);
        assert_eq!(
            result.status.success(),
            expected,
            "{source}\n{}\n{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr),
        );
    }

    #[test]
    fn client_theme_tokens_are_checked_by_the_role_sdk() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local ui = require("./client").ui
return ui.style(ui.stack({ ui.style(ui.text("Changes"), { text = "heading", tone = "good" }) }), {
    spacing = "small", align = "end",
})
"#;
        check(dir.path(), source, true);
        check(dir.path(), &source.replace("heading", "enormous"), false);
        check(
            dir.path(),
            &source.replace("spacing = \"small\"", "spacing = 1000000"),
            false,
        );
    }

    #[test]
    fn client_overlay_focus_sdk_checks_the_anchor_and_overlay_kind() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local ui = require("./client").ui
return ui.root { id = "root", render = function(_, nav, body)
    return ui.window(ui.stack({ui.button("Options", nav.open_overlay("options"), "opener"), body}), {
        ui.overlay {
            id = "options", anchor = "opener", kind = "popover", label = "Options",
            content = ui.button("Close", nav.dismiss_overlay("options"), "close"),
        },
    })
end }
"#;
        check(dir.path(), source, true);
        check(dir.path(), &source.replace("popover", "floating"), false);
        check(dir.path(), &source.replace("anchor = ", "layer = "), false);
    }

    #[test]
    fn client_shortcut_sdk_requires_a_chord_and_a_control_key() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local h = require("./client")
local shortcuts: {h.Shortcut} = { { chord = "mod+shift+j", control = "history" } }
return h.ui.root { id = "root", shortcuts = shortcuts, render = function(_, nav)
    return h.ui.button("History", nav.go({route="history"}), "history")
end }
"#;
        check(dir.path(), source, true);
        check(
            dir.path(),
            &source.replace("control = \"history\"", "control = false"),
            false,
        );
        check(dir.path(), &source.replace("chord = ", "chrod = "), false);
    }

    #[test]
    fn client_page_registration_sdk_carries_the_qualified_project_address() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local h = require("./client")
return h.ui.root { id = "root", render = function(window, nav, body)
    local page = window.project_pages[1]
    if page == nil then return body end
    return h.ui.button(page.title, nav.go({route="plugin", address=page.address}))
end }
"#;
        check(dir.path(), source, true);
        check(
            dir.path(),
            &source.replace("page.title", "page.mount"),
            false,
        );
    }

    #[test]
    fn client_workspace_intent_sdk_only_accepts_a_repository_name() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local ui = require("./client").ui
return ui.root { id = "root", render = function(window, nav, body)
    local filter = window.workspace_repositories
    if not filter then return body end
    return ui.button("Filter", nav.workspace_repository(filter.repositories[1]), "filter")
end }
"#;
        check(dir.path(), source, true);
        check(
            dir.path(),
            &source
                .replace("filter.repositories[1]", "{kind = 'open_terminal'}"),
            false,
        );
    }

    #[test]
    fn client_terminal_launch_sdk_describes_only_desktop_picker_actions() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local ui = require("./client").ui
return ui.root { id = "root", render = function(window, nav, body)
    local terminal = window.workspace_terminal
    if not terminal then return body end
    return ui.button("Terminal", nav.workspace_terminal({kind = "launch", repository = terminal.repositories[1]}), "terminal")
end }
"#;
        check(dir.path(), source, true);
        check(dir.path(), &source.replace("launch", "execute"), false);
        check(
            dir.path(),
            &source.replace("terminal.repositories[1]", "11"),
            false,
        );
    }

    #[test]
    fn client_workspace_snapshot_sdk_uses_the_typed_closed_header() {
        let dir = tempfile::tempdir().unwrap();
        write_modules(
            dir.path(),
            emit(&ServiceContract(BTreeMap::new()), &Resolutions::new()),
        );
        let source = r#"
local h = require("./client")
return h.ui.root { id = "root", render = function(context)
    local read = context.run_header
    if not read or read.state == "unavailable" then return h.ui.text("None") end
    local header: h.RunHeader = read.header
    local state: h.RunHeaderStatus = header.status
    return h.ui.text(header.project .. header.id .. header.title .. header.revision .. state)
end }
"#;
        check(dir.path(), source, true);
        for (before, after) in [
            ("header.revision", "header.transcript"),
            ("context.run_header", "context.workspace"),
            ("context.run_header", "context.registry"),
            ("= header.status", "= 'unknown'"),
        ] {
            check(dir.path(), &source.replace(before, after), false);
        }
    }

    #[test]
    fn client_update_submit_checks_the_published_client_sdk_examples_component()
    {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let contract = ServiceContract::parse_json(&CONTRACT.replace(
            r#""returns": "row""#,
            r#""returns": "row", "arguments": {"note":"string"}"#,
        ))
        .unwrap();
        write_modules(
            path,
            emit(&contract, &inputs(&contract, "layout", true)),
        );
        let source = include_str!("../examples/client-sdk/stateful-edit.luau")
            .replace(r#"require("heiko")"#, r#"require("./client")"#);
        check(path, &source, true);
        check(
            path,
            &source.replace("note = inputs.note", "note = true"),
            false,
        );
        check(path, &source.replace("edits.task", "inputs.title"), false);
        check(path, &source.replace("ui.submit(action)", "action"), false);
    }

    #[test]
    fn client_multi_contribution_checks_the_documented_mixed_entry() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let contract = ServiceContract::parse_json(CONTRACT).unwrap();
        write_modules(
            path,
            emit(&contract, &inputs(&contract, "layout", true)),
        );
        let source = include_str!("../examples/client-sdk/contributions.luau")
            .replace(r#"require("heiko")"#, r#"require("./client")"#);
        check(path, &source, true);
        check(
            path,
            &source.replace("wraps = \"compact-label\"", "wraps = true"),
            false,
        );
        check(
            path,
            &source.replace("render = function(run)", "redner = function(run)"),
            false,
        );
        check(
            path,
            &source.replace("id = \"linked-issue\"", "id = 12"),
            false,
        );

        let root = r#"
local h = require("./client")
local root = h.ui.root { id = "root", render = function(window, _, body, children)
    local slot = window.slots[1]
    if slot and slot.point == "run_status" then
        return h.ui.stack({children[slot.name] or body})
    end
    return body
end }
local entry: h.ClientEntry = h.ui.contributions({root})
return entry
"#;
        check(path, root, true);
        check(
            path,
            &root.replace(
                "children[slot.name] or body",
                "children[slot.name].private",
            ),
            false,
        );
    }

    #[test]
    fn client_command_arguments_emit_required_client_and_provider_fields() {
        let contract = ServiceContract::parse_json(&CONTRACT.replace(
            r#""returns": "row""#,
            r#""returns": "row", "arguments": {"title":"string","description":"string"}"#,
        )).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        write_modules(
            path,
            emit(&contract, &inputs(&contract, "layout", true)),
        );
        let client = LAYOUT.replace(
            "tasks.finish(task)",
            "tasks.finish(task, {title = task.title, description = 'Updated description'})",
        );
        check(path, &client, true);
        check(path, LAYOUT, false);
        check(
            path,
            &client.replace(", description = 'Updated description'", ""),
            false,
        );
        check(
            path,
            &client.replace("task.title, description", "true, description"),
            false,
        );

        check(
            path,
            &client.replace(
                "description = 'Updated description'",
                "description = 'Updated description', unexpected = true",
            ),
            false,
        );

        let provider = PROVIDER
            .replace("function(task)", "function(task, args)")
            .replace(
                "local title: string = task.title",
                "local title: string = args.title .. args.description",
            );
        check(path, &provider, true);
        check(
            path,
            &provider.replace("args.description", "args.expected_revision"),
            false,
        );
        check(
            path,
            &provider.replace("args.description", "args.id"),
            false,
        );
    }

    #[test]
    fn client_custom_transaction_emits_only_scoped_store_methods() {
        let contract = ServiceContract::parse_json(&CONTRACT.replace(
            r#""returns": "row""#,
            r#""returns": "row", "handler": "transaction", "arguments": {"title":"string"}"#,
        )).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        write_modules(
            path,
            emit(&contract, &inputs(&contract, "layout", true)),
        );
        let provider = PROVIDER.replace(
            "function(task)\n            local title: string = task.title\n            assert(title ~= \"\")\n            return {done = true}\n        end",
            r#"function(task, args, tx)
            local record = {id = task.id, revision = task.revision, title = args.title, done = true}
            tx.put("task/" .. task.id, record)
            tx.bump()
            return record
        end"#,
        );
        assert_ne!(provider, PROVIDER);
        check(path, &provider, true);
        check(path, &provider.replace("tx.bump()", "tx.commit()"), false);
        check(
            path,
            &provider.replace("return record", "return {done = false}"),
            false,
        );
    }

    #[test]
    fn client_type_modules_infer_rows_patch_and_role_boundaries() {
        let contract = ServiceContract::parse_json(CONTRACT).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        write_modules(
            path,
            emit(&contract, &inputs(&contract, "checklist", true)),
        );
        check(path, LAYOUT, true);
        check(path, PROVIDER, true);
        check(
            path,
            r#"
local h = require("./test")
h.test.screen("checks controls", function(app)
    app:assert_visible("checklist")
end)
"#,
            true,
        );

        for (old, new) in [
            ("tasks.finish(task)", "tasks.finsh(task)"),
            ("task.title", "task.titl"),
            (
                "local label: string = task.title",
                "task.done = true\nlocal label = task.title",
            ),
            ("tasks.finish(task)", "tasks.finish(task.id)"),
            ("tasks.finish(task)", "h.services.other.finish(task)"),
            ("tasks.finish(task)", "\"finish\""),
            (
                "local tasks = h.services.tasks",
                "h.store.put(\"row\", \"value\")\nlocal tasks = h.services.tasks",
            ),
        ] {
            let bad = LAYOUT.replace(old, new);
            assert_ne!(bad, LAYOUT);
            check(path, &bad, false);
        }
        check(
            path,
            &PROVIDER.replace(
                "commands = {finish = function(task)",
                "commands = {missed = function(task)",
            ),
            false,
        );
        check(
            path,
            &PROVIDER.replace("done = true", "done = \"yes\""),
            false,
        );
        check(
            path,
            &LAYOUT.replace("local label: string", "local label: number"),
            false,
        );

        let second = emit(&contract, &inputs(&contract, "second-layout", true));
        write_modules(path, second);
        check(path, &LAYOUT.replace("Checklist", "Second layout"), true);
        let read_only = emit(&contract, &inputs(&contract, "read-only", false));
        write_modules(path, read_only);
        check(
            path,
            &LAYOUT.replace(
                "h.ui.button(\"Finish \" .. label, tasks.finish(task))",
                "h.ui.text(label)",
            ),
            true,
        );
        check(path, LAYOUT, false);
    }

    #[test]
    fn client_graph_shape_declarations_expose_scoped_read_only_graphs() {
        let contract = ServiceContract::parse_json(
            r#"{"graph":{"version":1,"scope":"project","row":{"title":"string","type":"string","column":"string"},"queries":{"read":{"returns":{"graph":{"links":{"kinds":["blocks","parent"],"limit":2}}},"limit":4}}}}"#,
        ).unwrap();
        let schema = &contract.0["graph"];
        let inventory = [PublishedService {
            provider: PackageId::new("heiko-issues"),
            name: "issues.graph".into(),
            schema: schema.clone(),
        }];
        let pin = resolve(
            &PackageId::new("layout"),
            &[],
            &inventory,
            &BTreeMap::new(),
            [(
                "issues".into(),
                ServiceImport {
                    service: "issues.graph".into(),
                    version: schema.version,
                    queries: ["read".into()].into(),
                    commands: Default::default(),
                    optional: false,
                },
            )],
            &Resolutions::new(),
        )
        .unwrap();
        let modules = emit(&contract, &pin);
        assert!(modules.client.contains(
            "At most 4 picker IDs and records, with 2 links per record"
        ));
        assert!(!modules.client.contains("$heiko.service"));
        let dir = tempfile::tempdir().unwrap();
        write_modules(dir.path(), modules);
        let consumer = r#"
local h = require("./client")
local projection = h.services.issues.read()
local revision: string = projection.snapshot
if projection.status == "incomplete" then
    local reason: "bounds" | "link_closure" = projection.reason
    return tostring(reason)
end
local selected: string? = projection.epic
local first: string = projection.picker[1]
local epic = projection.records["E"]
local blocker = projection.records["A"]
local blocked = projection.records["B"]
local relation: "blocks" | "parent" = blocked.links[2].kind
local target: string = blocked.links[2].id
return epic.fields.title .. blocker.fields.title .. target
"#;
        check(dir.path(), consumer, true);
        for (before, after) in [
            ("blocked.links[2].kind", "blocked.links[2].missing"),
            (
                "\"blocks\" | \"parent\" = blocked.links[2].kind",
                "\"related\" = blocked.links[2].kind",
            ),
            (
                "local target: string",
                "blocked.links[2].id = \"other\"\nlocal target: string",
            ),
            ("epic.fields.title ..", "h.services.issues.finish(epic) .."),
            ("projection.reason", "projection.records[\"E\"]"),
        ] {
            let mutated = consumer.replace(before, after);
            assert_ne!(mutated, consumer);
            check(dir.path(), &mutated, false);
        }
    }

    #[test]
    fn client_type_modules_are_stable_when_declarations_are_reordered() {
        let a = ServiceContract::parse_json(CONTRACT).unwrap();
        let b = ServiceContract::parse_json(
            r#"{"tasks":{"commands":{"finish":{"returns":"row","target":"row"}},"queries":{"list":{"limit":50,"returns":"rows"}},"row":{"done":"boolean","title":"string"},"scope":"project","version":1}}"#,
        ).unwrap();
        let a = emit(&a, &inputs(&a, "layout", true));
        let b = emit(&b, &inputs(&b, "layout", true));
        assert_eq!(a.client, b.client);
        assert_eq!(a.provider, b.provider);
        assert_eq!(a.test, b.test);
        assert!(a.client.contains("read title: string"));
        assert!(a.client.contains("read done: boolean"));
    }
}
