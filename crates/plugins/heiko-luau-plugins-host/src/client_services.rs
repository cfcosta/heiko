//! Matches opted-in provider declarations to their public literal schemas.

use std::collections::BTreeMap;

use heiko_ui_client::contract::{
    CommandHandler,
    QueryResult,
    Scope,
    Service,
    ServiceContract,
};
use serde::Deserialize;

pub(crate) const DESCRIBE: &str = include_str!("client_services.luau");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegisteredService {
    pub schema: Service,
    pub prefix: String,
    pub transaction_modules: BTreeMap<String, String>,
}

pub type Registered = BTreeMap<String, RegisteredService>;

#[derive(Deserialize)]
pub(crate) struct Description {
    pub declaration: serde_json::Value,
    services: BTreeMap<String, Observed>,
    store: bool,
}

#[derive(Deserialize)]
struct Observed {
    prefix: Option<String>,
    queries: BTreeMap<String, String>,
    commands: BTreeMap<String, String>,
}

impl Description {
    pub fn validate(
        &self,
        contract: &ServiceContract,
    ) -> Result<Registered, String> {
        compare("services", &contract.0, &self.services)?;
        if !self.store
            && contract
                .0
                .values()
                .any(|service| service.scope == Scope::Project)
        {
            return Err(
                "uses.store: a records service requires true".to_owned()
            );
        }

        self.services.iter().map(|(name, observed)| {
            let schema = &contract.0[name];
            let root = format!("services.{name}");
            let prefix = match schema.scope {
                Scope::Project => observed.prefix.as_deref().filter(|value| valid_prefix(value))
                    .ok_or_else(|| format!("{root}.records.prefix: expected a nonempty store key prefix ending in /"))?,
                Scope::Host if observed.prefix.is_none() => "",
                Scope::Host => return Err(format!("{root}.records: host-scoped effects do not have a store prefix")),
            };
            compare(&format!("{root}.queries"), &schema.queries, &observed.queries)?;
            compare(&format!("{root}.commands"), &schema.commands, &observed.commands)?;
            for (handler, kind) in &observed.queries {
                let (expected, spelling) = match schema.queries[handler].returns {
                    QueryResult::Rows => ("records_list", "heiko.records.list"),
                    QueryResult::Paged(_) => ("records_page", "heiko.records.page"),
                    QueryResult::Graph(_) => ("function", "a graph projection function"),
                    QueryResult::Record(_) => ("records_record", "heiko.records.record"),
                };
                require_handler(&root, "queries", handler, kind, expected, spelling)?;
            }
            let mut transaction_modules = BTreeMap::new();
            for (handler, kind) in &observed.commands {
                if schema.commands[handler].handler == CommandHandler::Transaction
                    && let Some(module) = kind.strip_prefix("transaction_module:")
                    && valid_module(module)
                {
                    transaction_modules.insert(handler.clone(), module.to_owned());
                    continue;
                }
                let expected = match schema.commands[handler].handler {
                    CommandHandler::Effect => "a declared effect handler",
                    _ => "a declared row handler",
                };
                require_handler(&root, "commands", handler, kind, "function", expected)?;
            }
            Ok((name.clone(), RegisteredService { schema: schema.clone(), prefix: prefix.to_owned(), transaction_modules }))
        }).collect()
    }
}

fn valid_module(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !matches!(name, "heiko" | "plugin" | "agent")
        && !name.starts_with("heiko_")
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
        })
}

fn require_handler(
    root: &str,
    path: &str,
    handler: &str,
    kind: &str,
    expected: &str,
    spelling: &str,
) -> Result<(), String> {
    if kind != expected {
        return Err(format!(
            "{root}.{path}.{handler}: expected {spelling}, got {kind}"
        ));
    }
    Ok(())
}

fn compare<A, B>(
    path: &str,
    expected: &BTreeMap<String, A>,
    declared: &BTreeMap<String, B>,
) -> Result<(), String> {
    let unknown = declared.keys().find(|name| !expected.contains_key(*name));
    let missing = expected.keys().find(|name| !declared.contains_key(*name));
    if let Some(name) = unknown.or(missing) {
        return Err(format!(
            "{path}.{name}: expected exactly [{}], declared [{}]",
            expected
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            declared
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    Ok(())
}

fn valid_prefix(value: &str) -> bool {
    value.strip_suffix('/').is_some_and(|prefix| {
        prefix.split('/').all(|segment| {
            !segment.is_empty()
                && segment.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                })
        })
    })
}

#[cfg(test)]
mod tests {
    use crate::runtime::{Files, PLUGIN, load};

    const HOST: &str = r#"
local h = require("heiko")
local calls = 0
return h.plugin({
    uses = { store = true },
    services = {
        tasks = {
            records = { prefix = "task/" },
            queries = { list = h.records.list },
            commands = { finish = function(task)
                calls += 1
                error("registration ran a handler")
            end },
        },
    },
})
"#;

    const CONTRACT: &str = r#"
return {
    tasks = {
        version = 1, scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 50 } },
        commands = { finish = { target = "row", returns = "row", offline = "queue" } },
    },
}
"#;

    fn files(host: &str) -> Files {
        Files::from_paths(&[
            ("heiko.toml".to_owned(), b"name = \"checklist\"\nversion = \"1.0.0\"\ndescription = \"Pilot\"\ncontract = \"src/contract.luau\"\n".to_vec()),
            ("src/plugin.luau".to_owned(), host.as_bytes().to_vec()),
            ("src/contract.luau".to_owned(), CONTRACT.as_bytes().to_vec()),
        ], PLUGIN).unwrap()
    }

    #[tokio::test]
    async fn client_effect_shape_registers_a_host_effect_without_running_it() {
        let host = r#"
local h = require("heiko")
return h.plugin { services = { manage = { commands = {
    create = function(args) error("registration ran the create handler") end,
} } } }
"#;
        let contract = r#"
return { manage = {
    version = 1, scope = "host", row = {},
    commands = { create = {
        target = "create", returns = "repository", handler = "effect",
        arguments = { name = "nonempty_string", servers = "server_names" },
    } },
} }
"#;
        let candidate = |host: &str| {
            let mut fixture = files(host).to_paths();
            let (_, source) = fixture
                .iter_mut()
                .find(|(name, _)| name == "src/contract.luau")
                .unwrap();
            *source = contract.as_bytes().to_vec();
            Files::from_paths(&fixture, PLUGIN).unwrap()
        };
        let loaded = load("checklist", candidate(host)).await.unwrap();
        let service = &loaded.services["manage"];
        assert!(service.prefix.is_empty());
        assert!(service.schema.row.is_empty());
        assert_eq!(service.schema.scope, super::Scope::Host);
        assert_eq!(
            service.schema.commands["create"].handler,
            super::CommandHandler::Effect
        );
        let with_records = host.replace(
            "manage = { commands",
            "manage = { records = { prefix = 'task/' }, commands",
        );
        let error = load("checklist", candidate(&with_records))
            .await
            .err()
            .unwrap();
        assert!(error.contains("manage.records"), "{error}");
    }

    #[tokio::test]
    async fn client_service_registration_reads_metadata_without_invoking_handlers()
     {
        let loaded = load("checklist", files(HOST)).await.unwrap();
        let names = loaded
            .services
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(names, ["tasks"]);
        let tasks = &loaded.services["tasks"];
        assert_eq!(tasks.prefix, "task/");
        assert_eq!(
            tasks
                .schema
                .queries
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["list"]
        );
        assert_eq!(
            tasks
                .schema
                .commands
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>(),
            ["finish"]
        );
        assert_eq!(
            tasks.schema.commands["finish"].offline,
            heiko_ui_client::contract::OfflinePolicy::Queue
        );
    }

    #[tokio::test]
    async fn client_service_registration_rejects_wrong_handlers_and_scopes() {
        for (old, new, path) in [
            ("finish =", "finsh =", "services.tasks.commands.finsh"),
            (
                "list = h.records.list",
                "list = 0",
                "services.tasks.queries.list",
            ),
            ("store = true", "store = false", "uses.store"),
            (
                "list = h.records.list",
                "list = h.records.list, other = h.records.list",
                "services.tasks.queries.other",
            ),
            (
                "records =",
                "storage = {}, records =",
                "services.tasks.storage",
            ),
            ("uses =", "pagesx = {}, uses =", "plugin.pagesx"),
        ] {
            let error = load("checklist", files(&HOST.replace(old, new)))
                .await
                .unwrap_err();
            for expected in ["checklist", "src/plugin.luau", path] {
                assert!(error.contains(expected), "{error}");
            }
        }
    }
}
