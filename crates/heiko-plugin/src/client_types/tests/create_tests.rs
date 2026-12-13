use super::*;

#[test]
fn client_effect_shape_generates_client_and_provider_types_for_host_create() {
    let contract = ServiceContract::parse_json(
        r#"{
            "manage": {
                "version": 1, "scope": "host", "row": {},
                "commands": { "create": {
                    "target": "create", "returns": "repository", "handler": "effect",
                    "arguments": {
                        "name": "nonempty_string", "purpose": "nonempty_string",
                        "servers": "server_names", "window_secs": "optional_decimal"
                    }
                }}
            }
        }"#,
    )
    .unwrap();
    let schema = &contract.0["manage"];
    let resolutions = resolve(
        &PackageId::new("layout"),
        &[],
        &[PublishedService {
            provider: PackageId::new("heiko-agents"),
            name: "agents.manage".into(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "agents".into(),
            ServiceImport {
                service: "agents.manage".into(),
                version: schema.version,
                queries: Default::default(),
                commands: ["create".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let directory = tempfile::tempdir().unwrap();
    write_modules(directory.path(), emit(&contract, &resolutions));
    let client = r#"
local h = require("./client")
local draft: h.CreateDraft = h.services.agents.create {
    name = "new-agent", purpose = "Review the release",
    servers = {"search"}, window_secs = "9007199254740993",
}
return draft
"#;
    check(directory.path(), client, true);
    check(
        directory.path(),
        &client.replace(" window_secs = \"9007199254740993\",", ""),
        true,
    );
    for (old, new) in [
        ("window_secs = \"9007199254740993\"", "window_secs = 1000"),
        (
            "servers = {\"search\"}",
            "servers = {{ token = \"canary\" }}",
        ),
        (
            "servers = {\"search\"}",
            "servers = {}, operation_id = \"spoof\"",
        ),
        ("servers = {\"search\"}", "servers = {}, target = \"row\""),
    ] {
        check(directory.path(), &client.replace(old, new), false);
    }
    let provider = r#"
local h = require("./provider")
return h.plugin {
    services = { manage = { commands = {
        create = function(args)
            local timeout: string? = args.window_secs
            local server: string = args.servers[1]
            return { repository = args.name .. server .. (timeout or "") }
        end,
    }}},
}
"#;
    check(directory.path(), provider, true);
    check(
        directory.path(),
        &provider.replace("repository = args.name", "row = args.name"),
        false,
    );
    check(
        directory.path(),
        &provider.replace("args.servers[1]", "args.id"),
        false,
    );
}
