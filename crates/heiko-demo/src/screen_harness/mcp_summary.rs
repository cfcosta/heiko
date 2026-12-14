//! MCP inventory fixtures for the bundled window root.

use std::collections::BTreeMap;

use heiko_crdt::dot::ReplicaId;
use heiko_remote::outbox::ClientScope;
use heiko_ui_plugin::PluginValue;
use heiko_ui_rune::RuneShellState;
use heiko_ui_state::{catalog::Project, route::Route, update::HostUpdate};
use serde_json::{Value, json};

const WORK: &str = "mcp-work";
const OTHER: &str = "mcp-other";
const CANARY: &str = "mcp-config-secret-canary-9031";

#[derive(Clone, Copy)]
pub(super) enum Scenario {
    Global,
    Project,
    Reordered,
    Other,
    Offline,
    LateGlobal,
    Reconnected,
    Denied,
    Loading,
    Empty,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name.strip_prefix("client-mcp-")? {
            "global" => Self::Global,
            "project" => Self::Project,
            "reordered" => Self::Reordered,
            "other-project" => Self::Other,
            "offline" => Self::Offline,
            "late-global" => Self::LateGlobal,
            "reconnected" => Self::Reconnected,
            "denied" => Self::Denied,
            "loading" => Self::Loading,
            "empty" => Self::Empty,
            _ => return None,
        })
    }

    pub(super) fn open(self, state: &mut RuneShellState, phone: bool) {
        let scope = ClientScope {
            host: ReplicaId::from_bytes([86; 16]),
            pairing: "mcp-fixture".into(),
        };
        let offline = matches!(self, Self::Offline | Self::LateGlobal);
        if phone || offline || matches!(self, Self::Reconnected | Self::Denied)
        {
            state.use_remote_legacy_pages();
            state.client_scope = Some(scope.clone());
        }
        state.set_legacy_page_connection(!offline);
        let active = if matches!(
            self,
            Self::Other | Self::Offline | Self::LateGlobal | Self::Reconnected
        ) {
            OTHER
        } else {
            WORK
        };
        state.update_workspace(|workspace| {
            let mut catalog = workspace.synced.catalog.clone();
            let global = if matches!(self, Self::LateGlobal) {
                "failed"
            } else {
                "connected"
            };
            catalog.plugin_data.insert(
                "heiko-mcp".into(),
                servers(vec![row("shared-name", "settings", global)]),
            );
            if !matches!(self, Self::LateGlobal) {
                catalog.projects.retain(|project| {
                    ![WORK, OTHER].contains(&project.id.as_str())
                });
                let mut work = Project::new(WORK, "MCP work", []);
                let mut other = Project::new(OTHER, "MCP other", []);
                if !matches!(self, Self::Loading) {
                    let mut rows = if matches!(self, Self::Empty) {
                        Vec::new()
                    } else {
                        vec![
                            row("inherited-tool", "user", "connected"),
                            row(
                                "shared-name",
                                "repo",
                                if matches!(self, Self::Reordered) {
                                    "failed"
                                } else {
                                    "connecting"
                                },
                            ),
                        ]
                    };
                    if matches!(self, Self::Reordered) {
                        rows.reverse();
                    }
                    work.plugins.insert("heiko-mcp".into(), servers(rows));
                }
                other.plugins.insert(
                    "heiko-mcp".into(),
                    servers(vec![row("shared-name", "repo", "disconnected")]),
                );
                catalog.projects.extend([work, other]);
            }
            workspace.bind_client_graph_peer(
                (!matches!(self, Self::Denied)).then_some(scope),
            );
            let _ = workspace.apply(&HostUpdate::catalog(catalog), 1);
            let _ = workspace.select_project(&active.into());
            ((), Vec::new())
        });
        let mut params = BTreeMap::new();
        params.insert(
            "project".into(),
            if matches!(self, Self::Global) {
                String::new()
            } else {
                active.into()
            },
        );
        state.navigate_workspace(Route::Plugin {
            plugin: "heiko-mcp".into(),
            page: "servers".into(),
            params,
        });
        state.take_workspace_events();
    }
}

fn row(name: &str, defined: &str, state: &str) -> Value {
    json!({
        "name": name, "defined": defined, "enabled": true, "state": state,
        "transport": format!("https://example.invalid/{CANARY}"),
        "description": CANARY,
        "error": CANARY,
        "entry": { "headers": { "Authorization": CANARY }, "env": { "TOKEN": CANARY } },
        "tools": [{ "tool": "read", "description": CANARY }],
    })
}

fn servers(rows: Vec<Value>) -> PluginValue {
    PluginValue::from_json(json!({ "servers": rows, "errors": [CANARY] }))
}
