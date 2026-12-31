//! MCP settings, server status, tool cards and composer prompts.

pub mod client_surface;

use std::collections::BTreeSet;

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Handle,
    Link,
    ListedCommand,
    Manifest,
    NavEntry,
    UiPlugin,
    ViewCx,
    points,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    NAME,
    config::{McpConfig, Off, ServerConfig, Settings, valid_name},
    info::{Annotations, PromptArgument, ResourceInfo, TemplateInfo},
    prompts::{arguments_hint, check_arguments, parse_arguments},
};

/// heiko-mcp with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct McpUi;

/// One server, as the page lists it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerRow {
    pub name: String,
    pub defined: crate::config::Origin,
    /// The command and its arguments, or the URL. Never a header's or a
    /// variable's value.
    pub transport: String,
    /// `direct`, `codemode` or `hidden`.
    pub exposure: String,
    pub enabled: bool,
    pub description: Option<String>,
    /// `connecting`, `connected`, `disconnected`, `failed` or `closed`,
    /// or `disabled`; `None` until it starts.
    pub state: Option<String>,
    /// The page can connect to it. One with a relative working directory
    /// runs only in an agent's own folder.
    pub shared: bool,
    /// Why it is off, when it is.
    pub off: Option<Off>,
    pub error: Option<String>,
    pub tools: Vec<ToolRow>,
    /// Its resources and templates, but MCP apps', and its prompts, as
    /// last listed.
    pub resources: Vec<ResourceInfo>,
    pub templates: Vec<TemplateInfo>,
    pub prompts: Vec<PromptRow>,
    /// The entry, as the page edits it: only a settings server's.
    pub entry: Option<Value>,
    /// Its sign-in, when OAuth applies to it.
    pub auth: Option<AuthRow>,
}

/// A server's sign-in, as the page shows it. Never a token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthRow {
    pub signed_in: bool,
    /// Who signed in, when the authorization server said.
    pub account: Option<String>,
    /// The scopes granted.
    pub scopes: Vec<String>,
    /// Where it signed in: the authorization server's issuer.
    pub issuer: Option<String>,
    /// Unix seconds the access token expires, when known.
    pub expires_at: Option<u64>,
    /// Whether the access token can be refreshed.
    pub refreshes: bool,
    /// The scopes the server asks for beyond those granted.
    pub wants_scope: Option<String>,
}

/// One of a server's prompts, and the composer command that gets it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptRow {
    /// Without the slash: `mcp__<server>__<prompt>`.
    pub command: String,
    /// As the server lists it.
    pub name: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub arguments: Vec<PromptArgument>,
}

impl PromptRow {
    pub fn info(&self) -> crate::info::PromptInfo {
        crate::info::PromptInfo {
            name: self.name.clone(),
            title: self.title.clone(),
            description: self.description.clone(),
            arguments: self.arguments.clone(),
        }
    }

    /// What the composer's menu says it does.
    pub fn hint(&self, server: &str) -> String {
        self.description
            .as_deref()
            .or(self.title.as_deref())
            .and_then(|text| text.lines().next())
            .map_or_else(
                || format!("MCP prompt {} from {server}", self.name),
                str::to_owned,
            )
    }
}

/// One of a server's tools.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolRow {
    /// As tools call it, `mcp__<server>__<tool>`; `None` for a hidden
    /// tool, which nothing calls.
    pub name: Option<String>,
    /// As the server lists it.
    pub tool: String,
    pub description: Option<String>,
    pub exposure: String,
    pub annotations: Annotations,
}

/// Heiko's MCP server definitions and the state of shared connections.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Servers {
    /// At least one shared connection has been started.
    pub started: bool,
    pub servers: Vec<ServerRow>,
    /// Entries and files that were skipped, each with where and why.
    pub errors: Vec<String>,
    /// The names the user's file has, which the page refuses.
    pub user_names: BTreeSet<String>,
    pub user_file: Option<String>,
}

impl Servers {
    /// The prompt whose command is `command`, with its server.
    pub fn prompt(&self, command: &str) -> Option<(&ServerRow, &PromptRow)> {
        self.servers.iter().find_map(|server| {
            server
                .prompts
                .iter()
                .find(|prompt| prompt.command == command)
                .map(|prompt| (server, prompt))
        })
    }

    /// Every prompt of a server that is on, as a composer command.
    pub fn commands(&self) -> Vec<ListedCommand> {
        self.servers
            .iter()
            .filter(|server| server.enabled)
            .flat_map(|server| {
                server.prompts.iter().map(|prompt| ListedCommand {
                    target: heiko_ui_plugin::CommandTarget::Named {
                        popover: false,
                    },
                    name: prompt.command.clone(),
                    hint: prompt.hint(&server.name),
                    args: arguments_hint(&prompt.info()),
                    icon: Icon::Plug,
                })
            })
            .collect()
    }

    pub fn connected(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| server.state.as_deref() == Some("connected"))
            .count()
    }

    /// Servers waiting for a sign-in.
    pub fn needs_sign_in(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| server.state.as_deref() == Some(NEEDS_AUTH))
            .count()
    }

    pub fn failed(&self) -> usize {
        self.servers
            .iter()
            .filter(|server| server.state.as_deref() == Some("failed"))
            .count()
    }

    /// The tool tools call `name`, with its server.
    pub fn tool(&self, name: &str) -> Option<(&ServerRow, &ToolRow)> {
        self.servers.iter().find_map(|server| {
            server
                .tools
                .iter()
                .find(|tool| tool.name.as_deref() == Some(name))
                .map(|tool| (server, tool))
        })
    }

    /// The short server status shown in the plugin list.
    pub fn summary(&self) -> String {
        summary(
            self.servers.len(),
            self.started.then(|| self.connected()),
            self.needs_sign_in(),
        )
    }
}

/// A server's state while it waits for a sign-in.
pub const NEEDS_AUTH: &str = "needs-auth";

pub fn summary(
    servers: usize,
    connected: Option<usize>,
    sign_in: usize,
) -> String {
    let mut parts = vec![match servers {
        0 => "no servers".to_owned(),
        1 => "1 server".to_owned(),
        n => format!("{n} servers"),
    }];
    if let Some(connected) = connected.filter(|_| servers > 0) {
        parts.push(format!("{connected} connected"));
    }
    match sign_in {
        0 => {}
        1 => parts.push("1 needs sign-in".to_owned()),
        n => parts.push(format!("{n} need sign-in")),
    }
    parts.join(" · ")
}

/// What the page asks the host half to do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "act", deny_unknown_fields)]
pub enum Act {
    /// Adds a server to the settings.
    Add {
        name: String,
        entry: Value,
    },
    /// Replaces a settings server's entry.
    Edit {
        name: String,
        expected: String,
        entry: Value,
    },
    /// Removes a settings server if the entry still matches the page.
    Remove {
        name: String,
        expected: String,
    },
    /// Turn a server on or off without editing its configuration.
    Enable {
        name: String,
        enabled: bool,
    },
    Reconnect {
        server: Option<String>,
    },
    SignIn {
        server: String,
    },
    SignOut {
        server: String,
    },
    Prompt {
        command: String,
        #[serde(default)]
        arguments: String,
    },
}

/// What the host half answers the page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "reply")]
pub enum Reply {
    /// The prompt's messages, for the composer.
    Prompt { text: String },
    /// Why the prompt could not be had, and the command as it was
    /// written, for the composer to hold again.
    PromptFailed { error: String, command: String },
    /// The page to open in the browser to sign in to `server`.
    SignIn { server: String, url: String },
}

/// The entry for a server named `name`, checked as the files are and
/// printed as heiko prints it, defaults left out.
pub fn server_entry(name: &str, entry: &Value) -> Result<Value, String> {
    if !valid_name(name) {
        return Err(format!(
            "`{name}` is not a server name: use letters, digits, `-` and `_`."
        ));
    }
    let (config, errors) =
        McpConfig::from_value(&json!({ "mcpServers": { name: entry } }));
    if let Some(error) = errors.first() {
        return Err(error.message.clone());
    }
    config
        .servers
        .first()
        .and_then(ServerConfig::to_entry)
        .ok_or_else(|| format!("`{name}` has no entry"))
}

impl UiPlugin for McpUi {
    type State = ();
    type Data = Servers;
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    /// A prompt goes to the composer; one that failed says why and puts
    /// the command back.
    fn reply(&self, reply: Value, handle: &Handle) {
        if let Ok(reply) = serde_json::from_value::<Reply>(reply) {
            match reply {
                Reply::Prompt { text } => handle.composer(text),
                Reply::PromptFailed { error, command } => {
                    handle.alert("The prompt could not be had", error);
                    handle.composer(command);
                }
                // The browser signs in; the host waits for it to come back.
                Reply::SignIn { url, .. } => handle.open_url(url),
            }
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
            ])
            .services(&[
                heiko_ui_plugin::services::names::OUTSIDE_TOOLS,
                heiko_ui_plugin::services::names::OUTSIDE_RESOURCES,
                heiko_ui_plugin::services::names::AGENT_SERVERS,
                heiko_ui_plugin::services::names::RUN_COMMANDS,
            ])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .listed_commands(|servers, _, _| servers.commands(), run_prompt)
            .contribute(points::SIDEBAR_OWNER, |_, _| {
                Some(NavEntry::new(
                    "MCP servers",
                    Icon::Plug,
                    Link::page("servers"),
                ))
            })
            .client_surface(client_surface::McpEditorSurface)
            .client_surface(client_surface::McpContributionsSurface)
    }
}
/// `/mcp__<server>__<prompt> key=value ...`: checks the arguments here,
/// then asks the host for the prompt, whose messages fill the composer.
/// A mistake says what is wrong and leaves the command to fix.
pub fn run_prompt(
    command: &str,
    arguments: &str,
    view: &mut ViewCx<'_, McpUi>,
) {
    let servers = view.data;
    let written = format!("/{command} {arguments}");
    let checked = servers.prompt(command).map(|(_, prompt)| {
        parse_arguments(arguments)
            .and_then(|pairs| check_arguments(command, &prompt.info(), &pairs))
    });
    match checked {
        Some(Err(error)) => {
            view.handle.alert("The prompt needs fixing", error);
            view.handle.composer(written);
        }
        _ => view.handle.act(Act::Prompt {
            command: command.to_owned(),
            arguments: arguments.to_owned(),
        }),
    }
}
