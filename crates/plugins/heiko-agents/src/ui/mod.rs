//! heiko-agents' interface (ADR 0037): the Agents page, its commands
//! in every composer, and its sidebar/inbox/status contributions.
//!
//! What it shows comes from the host as the [`Overview`]; what the
//! person asks goes back as an [`Act`].

pub mod client_surface;

use heiko_agent::tool::RunId;
use heiko_ui_data::{assets::Icon, theme::Tone};
use heiko_ui_plugin::{
    Handle,
    Link,
    ListedCommand,
    Manifest,
    NavEntry,
    PluginStatus,
    SlashCommand,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtProject, AtRun, InboxItem, InboxMark, InboxOpen},
    tree::{self, Node},
};
use serde_json::Value;

use crate::{Act, Agent, COMMAND, NAME, Overview, Settings, Status};

/// The Agents page.
pub const OVERVIEW: &str = "agents";

/// The New agent form.
pub const NEW: &str = "new-agent";

/// The person's MCP servers, by name, from heiko-mcp's data: `servers`,
/// each with its `name`, and `enabled` unless it is off.
pub fn mcp_servers(data: Option<&Value>) -> Vec<String> {
    data.and_then(|data| data.get("servers"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|server| {
            server.get("enabled").and_then(Value::as_bool) != Some(false)
        })
        .filter_map(|server| server.get("name")?.as_str().map(str::to_owned))
        .collect()
}

/// heiko-agents' interface half.
#[derive(Debug, Default, Clone, Copy)]
pub struct AgentsUi;

/// The New agent form's inputs, by id: their drafts are its name and
/// what it should do.
pub const NAME_INPUT: &str = "new-agent-name";
pub const PURPOSE_INPUT: &str = "new-agent-purpose";
/// The New agent form as the UI state holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// The name typed; empty takes the one from the purpose.
    pub name: String,
    pub purpose: String,
    pub settings: Settings,
    /// The person's MCP servers it starts with.
    pub servers: std::collections::BTreeSet<String>,
}

impl Form {
    /// The name the purpose gives, for a form whose name is left empty.
    pub fn suggested(&self) -> String {
        if self.purpose.trim().is_empty() {
            String::new()
        } else {
            crate::shown::suggest_name(&self.purpose)
        }
    }

    /// The name it makes the agent with: the one typed, or else the
    /// purpose's.
    pub fn chosen_name(&self) -> String {
        match self.name.trim() {
            "" => self.suggested(),
            name => name.to_owned(),
        }
    }

    /// The form, as what the host is asked to make.
    pub fn act(&self) -> Result<Act, String> {
        let name = self.chosen_name();
        let purpose = self.purpose.trim().to_owned();
        Ok(Act::Create {
            name: crate::AgentName::try_from(name)?,
            purpose: crate::Purpose::try_from(purpose)?,
            settings: Some(self.settings.clone()),
            servers: self.servers.clone(),
        })
    }
}

impl UiPlugin for AgentsUi {
    type State = ();
    type Data = Overview;
    type ProjectData = ();
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    /// Only an explicit chat request opens a session.
    fn reply(&self, reply: Value, handle: &Handle) {
        if let Some(run) = reply["run"].as_str() {
            handle.open_run(&RunId(run.into()));
        }
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .provides(&[
                heiko_ui_plugin::services::names::AGENTS,
                heiko_ui_plugin::services::names::AGENT_DIRECTORY,
            ])
            .services(&[
                heiko_ui_plugin::services::names::CONVERSATIONS,
                heiko_ui_plugin::services::names::MODEL,
                heiko_ui_plugin::services::names::OUTSIDE_TOOLS,
                heiko_ui_plugin::services::names::OUTSIDE_RESOURCES,
                heiko_ui_plugin::services::names::ISSUE_TRACKER,
                heiko_ui_plugin::services::names::LUAU_PACKAGES,
                heiko_tools::artifact_grant::SERVICE,
            ])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .command(
                SlashCommand::new(
                    COMMAND,
                    "Make an agent that keeps going on its own",
                    new_agent,
                )
                .args("<what it should do>")
                .icon(Icon::Agent),
            )
            .listed_commands(|overview, _| commands(overview), fire)
            .contribute(points::STATUS, |at: &AtRun, view| {
                let agent = agent_of_run(&at.run, view)?;
                Some(PluginStatus {
                    name: NAME.into(),
                    state: agent.status.label().into(),
                    tone: tone(&agent.status),
                })
            })
            .contribute(points::SIDEBAR_PROJECT, |at: &AtProject, view| {
                let project = at.project.as_str();
                Some(wakes_entry(agent_of(project, view)?))
            })
            .contribute(points::SIDEBAR_PROJECT, |at: &AtProject, view| {
                let project = at.project.as_str();
                keys_entry(agent_of(project, view)?)
            })
            // What of the agent itself waits on the person, in its own
            // project's inbox. What it left them is under WAITING.
            .contribute_many(points::INBOX, inbox)
            .contribute(points::WAITING, |_: &AtApp, view| {
                Some(crate::alert::waiting(view.data))
            })
            .client_surface(client_surface::AgentSettingsSurface)
    }
}

/// The page parameter naming which part of an agent the Agents page is
/// opened for: [`WAKES`] or [`KEYS`], of the agent whose project its
/// `project` names, by id.
pub const SECTION: &str = "section";
pub const WAKES: &str = "wakes";
pub const KEYS: &str = "keys";

/// The agent the project with the id `project` is, when it is one's.
pub(crate) fn agent_of<'a>(
    project: &str,
    view: &ViewCx<'a, AgentsUi>,
) -> Option<&'a Agent> {
    view.data.owner(project)
}

/// Every work session has the same owner as the inbox it was opened from.
pub(crate) fn agent_of_run<'a>(
    run: &heiko_ui_plugin::RunInfo,
    view: &ViewCx<'a, AgentsUi>,
) -> Option<&'a Agent> {
    view.data.owner(run.project.as_str())
}

/// The Agents page, opened for `section` of the agent whose project
/// has the id `project`.
fn section_link(agent: &Agent, section: &str) -> Link {
    Link::page(OVERVIEW)
        .param("project", agent.id.scope().0)
        .param(SECTION, section)
}

/// An agent's entry for what wakes it: how many triggers its live
/// version declares and schedules it made itself.
pub fn wakes_entry(agent: &Agent) -> NavEntry {
    NavEntry::new("What wakes it", Icon::Clock, section_link(agent, WAKES))
        .detail((agent.triggers.len() + agent.scheduled.len()).to_string())
}

/// An agent's entry for the keys its triggers name, with how many
/// they are; none for an agent that names no key. The keys the store
/// lacks are an item of its inbox ([`inbox_items`]).
pub fn keys_entry(agent: &Agent) -> Option<NavEntry> {
    if agent.secrets.is_empty() {
        return None;
    }
    Some(
        NavEntry::new("Keys", Icon::Key, section_link(agent, KEYS))
            .detail(agent.secrets.len().to_string()),
    )
}

/// The id of an agent's missing keys among its project's inbox items.
pub const KEYS_ITEM: &str = "keys";
/// The id of an agent nothing wakes among its project's inbox items.
pub const BROKEN_ITEM: &str = "broken";

/// What the inbox of an agent's own project holds of the agent
/// ([`inbox_items`]); nothing in a project that is no agent's.
pub fn inbox(
    at: &AtProject,
    view: &mut ViewCx<'_, AgentsUi>,
) -> Vec<InboxItem> {
    let project = at.project.as_str();
    agent_of(project, view).map(inbox_items).unwrap_or_default()
}

/// The inbox lists the keys its triggers name
/// that the store lacks, as one item that leads to where they are set;
/// and that nothing wakes it, with why. Neither has an answer to give
/// in place: the first goes once the keys are saved, the second once a
/// version of the agent loads. Its notes, its questions and its spent
/// day are [`points::WAITING`]'s.
pub fn inbox_items(agent: &Agent) -> Vec<InboxItem> {
    let item = |id: &str, mark, line: String, detail, open| InboxItem {
        id: id.to_owned(),
        mark,
        title: agent.name.clone(),
        line,
        at: None,
        run: None,
        issue: None,
        detail,
        prompt: String::new(),
        actions: Vec::new(),
        open: Some(open),
    };
    let mut items = Vec::new();
    let missing: Vec<&str> = agent
        .secrets
        .iter()
        .filter(|key| !key.set)
        .map(|key| key.name.as_str())
        .collect();
    if !missing.is_empty() {
        let line = match missing.len() {
            1 => "1 key is not set".to_owned(),
            n => format!("{n} keys are not set"),
        };
        let mut rows = Vec::new();
        for (idx, name) in missing.iter().enumerate() {
            if idx > 0 {
                rows.push(Node::rule());
            }
            rows.push(Node::row([
                Node::toned("Not set", tree::Tone::Warn, false),
                Node::mono(*name),
            ]));
        }
        items.push(item(
            KEYS_ITEM,
            InboxMark::Icon(Icon::Key),
            line,
            Node::card(rows),
            InboxOpen {
                label: "Keys".into(),
                link: section_link(agent, KEYS),
            },
        ));
    }
    if let Status::Broken { error } = &agent.status {
        items.push(item(
            BROKEN_ITEM,
            InboxMark::Status(tree::State::Stopped),
            "Nothing wakes it".into(),
            Node::code(None, error.clone()),
            InboxOpen {
                label: "All agents".into(),
                link: Link::page(OVERVIEW),
            },
        ));
    }
    items
}

/// `/agent <purpose>`: the New agent form, filled in from what follows.
fn new_agent(args: &str, view: &mut ViewCx<'_, AgentsUi>) {
    if !args.trim().is_empty() {
        view.handle.request(heiko_ui_plugin::Request::Prefill {
            field: PURPOSE_INPUT.into(),
            text: args.trim().to_owned(),
        });
    }
    view.handle.navigate(Link::page(NEW));
}

/// Every agent's command triggers, as composer commands.
pub fn commands(overview: &Overview) -> Vec<ListedCommand> {
    overview
        .agents
        .iter()
        .flat_map(|agent| {
            agent.commands().map(|(command, hint)| ListedCommand {
                name: command.to_owned(),
                hint: format!("Tell {}", agent.name),
                args: hint.unwrap_or_default().to_owned(),
                icon: Icon::Agent,
                popover: false,
            })
        })
        .collect()
}

/// `/command args`: the event goes to the agent whose command it is,
/// and nothing starts where it was typed.
fn fire(
    command: &str,
    args: &str,
    _repo: Option<&str>,
    view: &mut ViewCx<'_, AgentsUi>,
) {
    let Some(agent) = view
        .data
        .agents
        .iter()
        .find(|agent| agent.commands().any(|(name, _)| name == command))
    else {
        return;
    };
    let act = Act::Command {
        agent: agent.id,
        command: command.to_owned(),
        args: args.to_owned(),
        from: view.run.map(|run| run.id.to_string()),
    };
    let sent = format!("/{command} sent to {}", agent.name);
    view.handle.act(act);
    view.handle.note(sent);
}

/// The tone of an agent's state.
pub(crate) fn tone(status: &Status) -> Tone {
    match status {
        Status::Working => Tone::Info,
        Status::Waiting => Tone::Quiet,
        Status::Paused => Tone::Warn,
        Status::AtCap => Tone::Warn,
        Status::Broken { .. } => Tone::Danger,
    }
}

/// A day's cap as its choice reads: `250k`, `1M`.
pub fn cap_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else {
        heiko_ui_data::format::tokens(tokens)
    }
}
