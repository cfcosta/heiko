//! heiko-agents' interface (ADR 0037): the Agents page and the New agent
//! form, what an agent's conversation shows around it (a banner, a
//! panel in the inspector, its events as cards), its settings, and its
//! commands in every composer.
//!
//! What it shows comes from the host as the [`Overview`]; what the
//! person asks goes back as an [`Act`]. Each drawn one is a view tree
//! (ADR 0045): the form's fields and choices are the interface's UI
//! state.

mod notices;
mod page;
mod pane;
mod run;

use std::sync::Arc;

use heiko_agent::tool::RunId;
use heiko_ui_data::{assets::Icon, theme::Tone};
use heiko_ui_plugin::{
    Handle,
    KindPlace,
    Link,
    ListedCommand,
    Manifest,
    NavEntry,
    Page,
    PluginStatus,
    RepoKind,
    SlashCommand,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtProject, AtRun, InboxItem, InboxMark, InboxOpen},
    tree::{self, Node, draft_key},
    view::PageUpdate,
};
use serde_json::{Value, json};

use crate::{Act, Agent, COMMAND, KIND, NAME, Overview, Settings, Status};

/// The Agents page.
pub const OVERVIEW: &str = "agents";

/// The New agent form.
pub const NEW: &str = "new-agent";

/// The plugin whose data lists the person's MCP servers: the form reads
/// their names from it, as JSON, without depending on its crate.
const MCP: &str = "heiko-mcp";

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
/// The fields of a secret to save from an agent's panel.
pub const SECRET_NAME_INPUT: &str = "agent-secret-name";
pub const SECRET_VALUE_INPUT: &str = "agent-secret-value";

/// The UI state keys of the form's choices: its model (none for the
/// default), cap, window and MCP servers; the agent the host made,
/// until its conversation opens; and why the host could not make it.
pub const MODEL: &str = "new-agent.model";
pub const CAP: &str = "new-agent.cap";
pub const WINDOW: &str = "new-agent.window";
pub const SERVERS: &str = "new-agent.servers";
pub const MAKING: &str = "new-agent.making";
pub const ERROR: &str = "new-agent.error";

/// The trees' actions. [`ACT`] carries out the [`Act`] its arguments
/// hold.
pub(crate) const ACT: &str = "act";
/// Opens the page its arguments name.
pub(crate) const GO: &str = "go";
/// Opens the run its arguments name: `{ "run": id }`.
pub(crate) const OPEN: &str = "open";
/// Opens the run's details, where a phone keeps the panel.
pub(crate) const DETAILS: &str = "details";
/// Sets a key of the UI state: `{ "key", "value" }`, a null value
/// forgetting it.
pub(crate) const SET: &str = "set";
/// Asks the host to make the agent the form describes.
pub(crate) const START: &str = "start";
/// Saves the secret the panel's fields hold: Enter in its value sends
/// `save-secret:<agent>`, the name coming from its field's draft.
pub(crate) const SAVE_SECRET: &str = "save-secret";
/// Sets one of its settings: `{ "field", "value" }`, the field by its
/// name in [`Settings`].
pub(crate) const SETTINGS: &str = "settings";
/// Answers a question with its field's draft: `{ "agent", "notice",
/// "answer" }`; Enter in the field sends `answer:<agent>/<notice>`.
pub(crate) const ANSWER: &str = "answer";

/// The input of the answer to `agent`'s question `notice`.
pub(crate) fn answer_input(agent: &str, notice: &str) -> String {
    format!("agent-answer-{agent}-{notice}")
}

/// A button that carries out `act`.
pub(crate) fn act_button(
    label: &str,
    kind: tree::Kind,
    act: &Act,
) -> tree::Node {
    tree::Node::button(
        label,
        kind,
        tree::ButtonSize::default(),
        ACT,
        serde_json::to_value(act).unwrap_or(Value::Null),
    )
}

/// `button` at the size of a row's or a list's actions.
pub(crate) fn small(mut button: tree::Node) -> tree::Node {
    if let tree::Node::Button { size, .. } = &mut button {
        *size = tree::ButtonSize::Small;
    }
    button
}

/// A sentence the person should read, after the icon of the `state`
/// it tells of.
pub(crate) fn told(state: tree::State, text: &str) -> tree::Node {
    tree::Node::row([
        tree::Node::Status {
            state,
            count: None,
            label: None,
        },
        tree::Node::text(text),
    ])
}

/// A choice among `choices`, each what it says and its value, the one
/// whose value is `picked` raised: a click carries out `action` with
/// `args` and the choice's `value`.
pub(crate) fn segments(
    choices: impl IntoIterator<Item = (String, Value)>,
    picked: Value,
    action: &str,
    args: Value,
) -> tree::Node {
    tree::Node::Segments {
        choices: choices
            .into_iter()
            .map(|(label, value)| tree::Segment { label, value })
            .collect(),
        picked,
        action: action.to_owned(),
        args,
    }
}

/// The New agent form as the UI state holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Form {
    /// The name typed; empty takes the one from the purpose.
    pub name: String,
    pub purpose: String,
    /// Its model; `None` is the default.
    pub model: Option<String>,
    /// The most it may use a day, in tokens.
    pub daily_cap: u64,
    pub window_secs: u64,
    /// The person's MCP servers it starts with.
    pub servers: std::collections::BTreeSet<String>,
    /// The agent Start asked the host to make, from then until its
    /// conversation opens; or until the host says why it could not.
    pub making: Option<String>,
    /// Why the host could not make it.
    pub error: Option<String>,
}

impl Form {
    /// The form in `view`'s UI state.
    pub fn of(view: &ViewCx<'_, AgentsUi>) -> Self {
        let defaults = Settings::default();
        let text = |key: &str| {
            view.ui_value(key)
                .and_then(Value::as_str)
                .map(str::to_owned)
        };
        Self {
            name: text(&draft_key(NAME_INPUT)).unwrap_or_default(),
            purpose: text(&draft_key(PURPOSE_INPUT)).unwrap_or_default(),
            model: text(MODEL),
            daily_cap: view
                .ui_value(CAP)
                .and_then(Value::as_u64)
                .unwrap_or(defaults.daily_cap),
            window_secs: view
                .ui_value(WINDOW)
                .and_then(Value::as_u64)
                .unwrap_or(defaults.window_secs),
            servers: view
                .ui_value(SERVERS)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|server| server.as_str().map(str::to_owned))
                .collect(),
            making: view
                .transient_ui_value(MAKING)
                .and_then(|pending| pending["data"]["name"].as_str())
                .map(str::to_owned),
            error: view
                .transient_ui_value(ERROR)
                .and_then(Value::as_str)
                .map(str::to_owned),
        }
    }

    fn draft(&self) -> Value {
        json!({
            "name": self.name,
            "purpose": self.purpose,
            "model": self.model,
            "daily_cap": self.daily_cap,
            "window_secs": self.window_secs,
            "servers": self.servers,
        })
    }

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

    /// What Start asks of the host, `taken` when an agent has the name
    /// already: nothing while it is making one, as its answer comes only
    /// once it made the agent and started its first turn.
    pub fn start(&self, taken: bool) -> Option<Result<Act, String>> {
        if self.making.is_some() {
            return None;
        }
        if taken {
            return Some(Err("An agent has this name already.".into()));
        }
        Some(self.act())
    }

    /// The form, as what the host is asked to make.
    pub fn act(&self) -> Result<Act, String> {
        let name = self.chosen_name();
        let purpose = self.purpose.trim().to_owned();
        if !crate::valid_name(&name) {
            return Err("A name is lower-case letters, digits and dashes, \
                        starting with a letter."
                .to_owned());
        }
        if purpose.is_empty() {
            return Err("Say what it should do.".to_owned());
        }
        Ok(Act::Create {
            name,
            purpose,
            model: self.model.clone(),
            daily_cap: Some(self.daily_cap),
            window_secs: Some(self.window_secs),
            servers: self.servers.iter().cloned().collect(),
        })
    }
}

/// Clears the form once its agent's conversation opened.
pub(crate) fn reset(handle: &Handle) {
    for key in [
        draft_key(NAME_INPUT),
        draft_key(PURPOSE_INPUT),
        MODEL.into(),
        CAP.into(),
        WINDOW.into(),
        SERVERS.into(),
    ] {
        handle.set_ui(key, None);
    }
}

/// What the trees' buttons and inputs do: the form and the panel's
/// secret name are read again from `view`'s UI state.
pub(crate) fn on_action(
    action: &str,
    args: &Value,
    view: &mut ViewCx<'_, AgentsUi>,
) {
    let handle = &view.handle;
    let text =
        |key: &str| args.get(key).and_then(Value::as_str).map(str::to_owned);
    if let Some(at) = action.strip_prefix(&format!("{ANSWER}:")) {
        // Enter in a question's field: `<agent>/<notice>`, a name having
        // no slash.
        let answer = text("text").unwrap_or_default().trim().to_owned();
        if let Some((agent, notice)) = at.split_once('/')
            && !answer.is_empty()
        {
            handle.act(Act::Answer {
                agent: agent.to_owned(),
                notice: notice.to_owned(),
                answer,
            });
        }
        return;
    }
    // Enter in the secret's value: the agent comes with the action, the
    // name from its field, the value only from the input.
    if let Some(agent) = action.strip_prefix(&format!("{SAVE_SECRET}:")) {
        let name = view
            .ui_value(&draft_key(SECRET_NAME_INPUT))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let Some(value) = text("text") else { return };
        if name.is_empty() || value.is_empty() {
            return;
        }
        handle.act(Act::SetSecret {
            agent: agent.to_owned(),
            name,
            value,
        });
        handle.set_ui(draft_key(SECRET_NAME_INPUT), None);
        return;
    }
    match action {
        ACT => {
            if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
                handle.act(act);
            }
        }
        GO => {
            if let Some(page) = text("page") {
                handle.navigate(Link::page(page));
            }
        }
        OPEN => {
            if let Some(run) = text("run") {
                handle.open_run(&RunId(Arc::from(run.as_str())));
            }
        }
        DETAILS => handle.run_details(),
        SET => {
            if let Some(key) = text("key") {
                let value = args.get("value").filter(|value| !value.is_null());
                handle.set_ui(key, value.cloned());
            }
        }
        START => {
            let form = Form::of(view);
            let taken = view.data.agent(&form.chosen_name()).is_some();
            match form.start(taken) {
                Some(Ok(act)) => {
                    handle.set_page_ui(ERROR, None);
                    handle.track_action(
                        act,
                        MAKING,
                        json!({
                            "name": form.chosen_name(),
                            "draft": form.draft(),
                        }),
                    );
                }
                Some(Err(error)) => {
                    handle.set_page_ui(ERROR, Some(Value::String(error)))
                }
                None => {}
            }
        }
        SETTINGS => {
            let (Some(field), Some(value)) = (text("field"), args.get("value"))
            else {
                return;
            };
            if let Some(settings) = with_setting(view.settings, &field, value) {
                view.save_settings(&settings);
            }
        }
        ANSWER => {
            let (Some(agent), Some(notice), Some(answer)) =
                (text("agent"), text("notice"), text("answer"))
            else {
                return;
            };
            let answer = answer.trim().to_owned();
            if answer.is_empty() {
                return;
            }
            handle.set_ui(draft_key(&answer_input(&agent, &notice)), None);
            handle.act(Act::Answer {
                agent,
                notice,
                answer,
            });
        }
        _ => {}
    }
}

impl UiPlugin for AgentsUi {
    type State = ();
    type Data = Overview;
    type ProjectData = crate::OfProject;
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn page_updated(
        &self,
        page: &str,
        event: PageUpdate<'_>,
        view: &mut ViewCx<'_, Self>,
    ) {
        if page != NEW {
            return;
        }
        let Some(mut pending) = view.transient_ui_value(MAKING).cloned() else {
            return;
        };
        let handle = &view.handle;
        if let PageUpdate::ActionFinished { request, error } = event {
            if pending["request"].as_str() != Some(request)
                || pending["data"]["accepted"] == true
            {
                return;
            }
            if let Some(error) = error {
                handle.set_page_ui(MAKING, None);
                handle.set_page_ui(ERROR, Some(json!(error)));
                return;
            }
            pending["data"]["accepted"] = Value::Bool(true);
        } else if !matches!(event, PageUpdate::DataChanged) {
            return;
        }
        if pending["data"]["accepted"] != true {
            return;
        }
        let Some(name) = pending["data"]["name"].as_str() else {
            return;
        };
        let run = view.data.agent(name).and_then(|agent| {
            match agent.chat.as_deref() {
                Some(chat) => view
                    .runs()
                    .into_iter()
                    .map(|(run, _)| run.id)
                    .find(|id| id.0.as_ref() == chat),
                None => conversation_of(name, view),
            }
        });
        let Some(run) = run else {
            handle.set_page_ui(MAKING, Some(pending));
            return;
        };

        handle.set_page_ui(MAKING, None);
        handle.set_page_ui(ERROR, None);
        if Form::of(view).draft() == pending["data"]["draft"] {
            reset(handle);
        }
        handle.open_run(&run);
    }

    /// Every button, switch and input of its trees.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        on_action(action, args, view);
    }

    fn read_prompt(&self, prompt: &str) -> Option<String> {
        prompt
            .strip_prefix(&format!("/{} ", crate::SKILL))
            .map(|purpose| purpose.trim().to_owned())
    }

    fn bound_phone_page_action(
        &self,
        page: &str,
        action: &str,
        args: &Value,
    ) -> Option<Value> {
        (page == OVERVIEW
            && action == ACT
            && self.requires_phone_page_binding(args))
        .then(|| args.clone())
    }

    fn requires_phone_page_binding(&self, intent: &Value) -> bool {
        matches!(
            serde_json::from_value::<Act>(intent.clone()),
            Ok(Act::Dismiss { .. })
        )
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .provides(&[heiko_ui_plugin::services::names::AGENTS])
            .services(&[
                heiko_ui_plugin::services::names::CONVERSATIONS,
                heiko_ui_plugin::services::names::MODEL,
                heiko_ui_plugin::services::names::OUTSIDE_TOOLS,
                heiko_ui_plugin::services::names::OUTSIDE_RESOURCES,
                heiko_ui_plugin::services::names::UNATTENDED,
                heiko_ui_plugin::services::names::VCS,
                heiko_ui_plugin::services::names::LUAU_PACKAGES,
                heiko_ui_plugin::services::names::AGENT_POLICY,
                heiko_tools::artifact_grant::SERVICE,
            ])
    }

    /// Agents' repositories (ADR 0037): one per agent, kept in: their
    /// commands start only through heiko-agents' sandbox, and they ask
    /// and schedule through heiko-agents' own `ask` and `schedule`, not
    /// heiko-ask's and heiko-schedule's.
    fn repo_kinds(&self) -> Vec<heiko_ui_plugin::kinds::KindHost> {
        vec![heiko_ui_plugin::kinds::KindHost {
            kind: crate::KIND,
            root: crate::ROOT,
            list: heiko_ui_plugin::kinds::KindList::Each {
                valid: crate::valid_name,
            },
            first_files: crate::repository::first_files,
            sandboxed: true,
            without: &[
                heiko_luau_plugins::names::ASK,
                heiko_luau_plugins::names::SCHEDULE,
            ],
        }]
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .page(
                Page::new(OVERVIEW, page::overview)
                    .phone_read(|params| {
                        params.keys().all(|key| key == "project")
                    })
                    .framed()
                    .title(page::title),
            )
            .page(
                Page::new(NEW, page::new_agent)
                    .framed()
                    .title(|_| "New agent".into()),
            )
            .settings(pane::render)
            .command(
                SlashCommand::new(
                    COMMAND,
                    "Make an agent that keeps going on its own",
                    new_agent,
                )
                .args("<what it should do>")
                .icon(Icon::SubAgent),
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
            .contribute(points::REPO_KIND, |_: &AtApp, _| {
                Some(RepoKind {
                    kind: KIND.into(),
                    title: "Agents".into(),
                    page: Link::page(OVERVIEW),
                    new: Some(Link::page(NEW)),
                    empty: "None yet. /agent and what it should do makes one."
                        .into(),
                    place: KindPlace::Section,
                })
            })
            .contribute(points::KIND_ROW_END, |at: &AtProject, view| {
                row_end(agent_of(at.project.as_str(), view)?)
            })
            .contribute(points::KIND_ROW_LINE, |at: &AtProject, view| {
                let last =
                    agent_of(at.project.as_str(), view)?.last.as_ref()?;
                Some(Node::row([
                    Node::text(last.line.clone()),
                    Node::Spacer,
                    Node::Ago {
                        id: format!("last-{}", at.project),
                        at: last.at * 1000,
                    },
                ]))
            })
            // In an agent's tree, and wherever its project's entries
            // are listed: what wakes it, and the keys it needs.
            .contribute(points::SIDEBAR_PROJECT, |at: &AtProject, view| {
                let project = at.project.as_str();
                Some(wakes_entry(agent_of(project, view)?, project))
            })
            .contribute(points::SIDEBAR_PROJECT, |at: &AtProject, view| {
                let project = at.project.as_str();
                keys_entry(agent_of(project, view)?, project)
            })
            // What of the agent itself waits on the person, in its own
            // project's inbox. What it left them is under WAITING.
            .contribute_many(points::INBOX, inbox)
            .contribute(points::WAITING, |_: &AtApp, view| {
                Some(crate::alert::waiting(view.data))
            })
            .contribute(points::RUN_BANNER, run::banner)
            .contribute_at(points::INSPECTOR, -200, run::panel)
            .contribute(points::USER_MESSAGE, run::event_card)
    }
}

/// `settings` with `field`, by its name there, set to `value`; none for
/// a field it has not, or a value the field cannot hold.
pub fn with_setting(
    settings: &Settings,
    field: &str,
    value: &Value,
) -> Option<Settings> {
    let mut all = serde_json::to_value(settings).ok()?;
    let slot = all.as_object_mut()?.get_mut(field)?;
    *slot = value.clone();
    serde_json::from_value(all).ok()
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
    view.data.agent(view.project(project)?.agent.as_deref()?)
}

/// The agent whose conversation `run` is: the chat the agent its
/// project is talks in, not a chat or sub-agent beside it.
pub(crate) fn agent_of_run<'a>(
    run: &heiko_ui_plugin::RunInfo,
    view: &ViewCx<'a, AgentsUi>,
) -> Option<&'a Agent> {
    let name = view.project(run.project.as_str())?.agent.as_deref()?;
    view.data.agent_of_chat(name, &run.id.to_string())
}

/// The Agents page, opened for `section` of the agent whose project
/// has the id `project`.
fn section_link(project: &str, section: &str) -> Link {
    Link::page(OVERVIEW)
        .param("project", project)
        .param(SECTION, section)
}

/// An agent's entry for what wakes it: how many triggers its live
/// version declares and schedules it made itself.
pub fn wakes_entry(agent: &Agent, project: &str) -> NavEntry {
    NavEntry::new("What wakes it", Icon::Clock, section_link(project, WAKES))
        .detail((agent.triggers.len() + agent.scheduled.len()).to_string())
}

/// An agent's entry for the keys its triggers name, with how many
/// they are; none for an agent that names no key. The keys the store
/// lacks are an item of its inbox ([`inbox_items`]).
pub fn keys_entry(agent: &Agent, project: &str) -> Option<NavEntry> {
    if agent.secrets.is_empty() {
        return None;
    }
    Some(
        NavEntry::new("Keys", Icon::Key, section_link(project, KEYS))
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
    agent_of(project, view)
        .map(|agent| inbox_items(agent, project))
        .unwrap_or_default()
}

/// What of `agent` waits on the person, for the inbox of the project
/// with the id `project`, which is its own: the keys its triggers name
/// that the store lacks, as one item that leads to where they are set;
/// and that nothing wakes it, with why. Neither has an answer to give
/// in place: the first goes once the keys are saved, the second once a
/// version of the agent loads. Its notes, its questions and its spent
/// day are [`points::WAITING`]'s.
pub fn inbox_items(agent: &Agent, project: &str) -> Vec<InboxItem> {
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
        let rows = missing.iter().map(|name| {
            Node::row([
                Node::status(tree::State::Ask, "Not set"),
                Node::mono(*name),
            ])
        });
        items.push(item(
            KEYS_ITEM,
            InboxMark::Icon(Icon::Key),
            line,
            Node::Card {
                children: Node::ruled(rows),
            },
            InboxOpen {
                label: "Keys".into(),
                link: section_link(project, KEYS),
            },
        ));
    }
    if let Status::Broken { error } = &agent.status {
        items.push(item(
            BROKEN_ITEM,
            InboxMark::Status(tree::State::Stopped),
            "Nothing wakes it".into(),
            Node::Code {
                lang: None,
                text: error.clone(),
                first_line: None,
            },
            InboxOpen {
                label: "All agents".into(),
                link: Link::page(OVERVIEW),
            },
        ));
    }
    items
}

/// Where an agent stands, on its row's end: how many things it left
/// the person first, then whether it works or is paused, else when it
/// wakes next.
fn row_end(agent: &Agent) -> Option<Node> {
    let waits = agent.waits_on_you();
    Some(match agent.status {
        _ if waits > 0 => Node::Badge {
            text: waits.to_string(),
            hot: true,
        },
        Status::Working => Node::status(tree::State::Working, "Working"),
        Status::Paused => Node::status(tree::State::Held, "Paused"),
        _ => Node::Due {
            id: format!("next-{}", agent.name),
            at: agent.next()? * 1000,
        },
    })
}

/// `/agent <purpose>`: the New agent form, filled in from what follows.
fn new_agent(args: &str, view: &mut ViewCx<'_, AgentsUi>) {
    let purpose = args.trim().to_owned();
    view.handle.set_ui(ERROR, None);
    view.handle.set_ui(
        draft_key(PURPOSE_INPUT),
        (!purpose.is_empty()).then(|| json!(purpose)),
    );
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
                icon: Icon::SubAgent,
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
        agent: agent.name.clone(),
        command: command.to_owned(),
        args: args.to_owned(),
        from: view.run.map(|run| run.id.to_string()),
    };
    let sent = format!("/{command} sent to {}", agent.name);
    view.handle.act(act);
    view.handle.note(sent);
}

/// The first run the window knows of the project that is the agent
/// `name`'s.
pub(crate) fn conversation_of(
    name: &str,
    view: &ViewCx<'_, AgentsUi>,
) -> Option<RunId> {
    let (project, _) = view
        .projects()
        .find(|(_, of)| of.agent.as_deref() == Some(name))?;
    view.runs()
        .into_iter()
        .map(|(run, _)| run)
        .find(|run| run.project.as_str() == project)
        .map(|run| run.id)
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

/// An agent's state, as its icon: at work, waiting for what wakes it,
/// paused, stopped at its cap or stopped because nothing loads.
pub(crate) fn state_mark(status: &Status) -> tree::Node {
    tree::Node::status(
        match status {
            Status::Working => tree::State::Working,
            Status::Waiting => tree::State::Idle,
            Status::Paused => tree::State::Held,
            Status::AtCap | Status::Broken { .. } => tree::State::Stopped,
        },
        status.label(),
    )
}

/// `n events`, said as a count.
pub(crate) fn events(count: usize) -> String {
    match count {
        0 => "no events".to_owned(),
        n => heiko_ui_data::format::counted(n, "event"),
    }
}

/// What lets an agent at its cap use as much again today.
pub(crate) const ALLOW_MORE: &str = "Allow as much again today";

/// A day's cap as its choice reads: `250k`, `1M`.
pub fn cap_label(tokens: u64) -> String {
    if tokens >= 1_000_000 && tokens.is_multiple_of(1_000_000) {
        format!("{}M", tokens / 1_000_000)
    } else {
        heiko_ui_data::format::tokens(tokens)
    }
}

/// How many bars a day's allowance is drawn with.
const ALLOWANCE_BARS: u32 = 25;

/// How much of the day's allowance `agent` used, as a percentage: `41%`.
pub(crate) fn allowance_share(agent: &Agent) -> String {
    format!("{:.0}%", agent.used_share() * 100.)
}

/// The day's allowance as a row of bars, those `agent` used lit, as a
/// measure that warns once it is all used.
pub(crate) fn allowance_bars(agent: &Agent) -> tree::Node {
    let share = agent.used_share();
    let lit = (share * ALLOWANCE_BARS as f32).round() as u32;
    tree::Node::Bars {
        lit: if share > 0. { lit.max(1) } else { 0 },
        total: ALLOWANCE_BARS,
        look: if agent.status == Status::AtCap {
            tree::BarsLook::Hot
        } else {
            tree::BarsLook::Calm
        },
        marks: vec![],
        labels: Vec::new(),
    }
}

/// How much of the day's allowance `agent` used: the share as a
/// percentage, over its row of bars.
pub(crate) fn allowance(agent: &Agent) -> [tree::Node; 2] {
    [
        tree::Node::row([
            tree::Node::rich(format!("**{}**", allowance_share(agent))),
            tree::Node::quiet("of today's allowance"),
        ]),
        allowance_bars(agent),
    ]
}

/// An empty line: the room between two sections of a tree.
pub(crate) fn gap() -> tree::Node {
    tree::Node::text("\u{a0}")
}
