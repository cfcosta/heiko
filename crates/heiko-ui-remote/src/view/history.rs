//! Constructing and hydrating [`RunView`] from stored messages and timelines.

use heiko_agent::{
    event::StopReason,
    tool::{RunId, ToolOutput},
};
use heiko_ai::message::{AssistantBlock, Message};
use serde_json::Value;

use super::{
    CallData,
    ContextWindow,
    HEIKO_MESSAGE_RECORD,
    Item,
    LANDING_RECORD,
    LandedCard,
    LandingRecord,
    Limits,
    Origin,
    PlanField,
    PluginStatus,
    RunStatus,
    RunView,
    Stored,
    ToolCard,
    ToolState,
    Totals,
    events::finish_tool,
    pictures,
    summarize_args,
    user_words,
};

impl RunView {
    pub fn new(
        id: RunId,
        title: impl Into<String>,
        agent: impl Into<String>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            id,
            title: title.into(),
            agent: agent.into(),
            model: model.into(),
            project: Default::default(),
            repos: Vec::new(),
            issue: None,
            status: RunStatus::Planning,
            turn: 0,
            items: Vec::new(),
            plan: Vec::new(),
            limits: Limits::default(),
            usage: Totals::default(),
            context: ContextWindow::default(),
            plugins: Vec::new(),
            children: Vec::new(),
            origin: Origin::Root,
            started: String::new(),
            log: Vec::new(),
            cost_before: 0.0,
            plugin_states: Default::default(),
            pending_rewrites: Default::default(),
            ending: None,
            landing_queue: Vec::new(),
            main_conflicts: None,
            forecast: None,
            landings: Vec::new(),
            unread_ends: Vec::new(),
        }
    }

    /// A stored run, rebuilt from its transcript: the user's messages,
    /// the model's text and tool calls with their results. The caller
    /// sets the status and adds the stop.
    pub fn from_messages(
        id: RunId,
        title: impl Into<String>,
        agent: impl Into<String>,
        model: impl Into<String>,
        messages: &[Message],
    ) -> Self {
        let mut view = Self::new(id, title, agent, model);
        for message in messages {
            view.push_message(message);
        }
        view.end_stored_turn();
        view
    }

    /// [`Self::from_messages`], with the plugins' records shown where
    /// they happened. The store writes a turn's messages when the turn
    /// ends, after what plugins recorded during it, so a record shows
    /// after the turn that follows it, once its tool cards exist, unless
    /// it says otherwise (`heiko_ui_plugin::PLACE`).
    pub fn from_timeline(
        id: RunId,
        title: impl Into<String>,
        agent: impl Into<String>,
        model: impl Into<String>,
        timeline: &[Stored],
    ) -> Self {
        let mut view = Self::new(id, title, agent, model);
        // A rewrite's details mark the cards that follow it, so they come
        // last.
        let mut rewrites: Vec<(&str, &Value)> = Vec::new();
        let mut starting: Vec<(&str, &Value)> = Vec::new();
        let mut during: Vec<(&str, &Value)> = Vec::new();
        // Whether the turn the records in `during` belong to has begun.
        let mut begun = false;
        // The words of the messages heiko is about to send, as it said
        // them, each with whether it told of a call's later end, which
        // the call's row says in its place.
        let mut heiko_prompts: Vec<(String, bool)> = Vec::new();
        // The later ends of calls, folded once their cards are in.
        let mut ended: Vec<heiko_ui_plugin::LaterEnd> = Vec::new();
        let flush = |view: &mut Self, during: &mut Vec<(&str, &Value)>| {
            for (plugin, body) in during.drain(..) {
                view.report(plugin, body);
            }
        };
        for entry in timeline {
            match entry {
                Stored::Rewrite {
                    plugin,
                    body,
                    tokens,
                    idle,
                } => {
                    view.items.push(Item::Rewrite {
                        plugin: plugin.clone(),
                        tokens: *tokens,
                        key: None,
                        idle: *idle,
                    });
                    rewrites.push((plugin, body));
                }
                // What a plugin published as the run started shows after
                // the message it started on; what it says shows now,
                // where it was stored.
                Stored::Record { plugin, body }
                    if body[heiko_ui_plugin::PLACE]
                        == heiko_ui_plugin::PLACE_MESSAGE =>
                {
                    starting.push((plugin, body));
                }
                Stored::Record { plugin, body }
                    if body[heiko_ui_plugin::PLACE]
                        == heiko_ui_plugin::PLACE_NOW =>
                {
                    flush(&mut view, &mut during);
                    view.report(plugin, body);
                }
                Stored::Record { plugin, body }
                    if plugin == HEIKO_MESSAGE_RECORD =>
                {
                    let end = body.get("ended").and_then(|end| {
                        serde_json::from_value::<heiko_ui_plugin::LaterEnd>(
                            end.clone(),
                        )
                        .ok()
                    });
                    if let Some(prompt) = body["prompt"].as_str() {
                        heiko_prompts.push((prompt.to_owned(), end.is_some()));
                    }
                    if let Some(end) = end
                        && !view.call_ended(&end, None)
                    {
                        ended.push(end);
                    }
                }
                // A child landed between turns: its card follows the
                // turn it came after.
                Stored::Record { plugin, body } if plugin == LANDING_RECORD => {
                    flush(&mut view, &mut during);
                    if let Ok(record) =
                        serde_json::from_value::<LandingRecord>(body.clone())
                    {
                        view.end_turn();
                        view.items.push(Item::Landed(LandedCard::from_record(
                            record,
                        )));
                    }
                }
                Stored::Record { plugin, body } => {
                    if during.is_empty() {
                        begun = false;
                    }
                    during.push((plugin, body));
                }
                Stored::Message(message) => {
                    match message {
                        Message::User(_) => flush(&mut view, &mut during),
                        Message::Assistant(_) if begun => {
                            flush(&mut view, &mut during)
                        }
                        Message::Assistant(_) => begun = true,
                        Message::ToolResult(_) => {}
                    }
                    let heiko = match message {
                        Message::User(user) => {
                            let words = user_words(&user.content);
                            heiko_prompts
                                .iter()
                                .position(|(said, _)| *said == words)
                                .map(|at| heiko_prompts.remove(at))
                        }
                        _ => None,
                    };
                    match heiko {
                        // A call's later end: its row says it.
                        Some((_, true)) => {}
                        Some((words, false)) => {
                            view.items.push(Item::Heiko(words));
                        }
                        None => view.push_message(message),
                    }
                    if matches!(message, Message::User(_)) {
                        for (plugin, body) in starting.drain(..) {
                            view.report(plugin, body);
                        }
                    }
                    ended.retain(|end| !view.call_ended(end, None));
                }
            }
        }
        flush(&mut view, &mut during);
        for (plugin, body) in starting {
            view.report(plugin, body);
        }
        for end in &ended {
            view.call_ended(end, None);
        }
        for (plugin, details) in rewrites {
            view.fold(
                plugin,
                &serde_json::json!({ heiko_ui_plugin::REWRITE: details }),
            );
        }
        view.end_stored_turn();
        view
    }

    fn end_stored_turn(&mut self) {
        self.end_turn();
    }

    /// Marks the end of the current turn, once.
    pub(super) fn end_turn(&mut self) {
        let ended = self.items.iter().rev().find_map(|item| match item {
            Item::TurnEnd { turn } => Some(*turn),
            _ => None,
        });
        if self.turn > 0 && ended != Some(self.turn) {
            self.items.push(Item::TurnEnd { turn: self.turn });
        }
    }

    fn push_message(&mut self, message: &Message) {
        let view = self;
        match message {
            Message::User(user) => {
                view.push_user(user_words(&user.content));
                view.push_pictures(pictures(&user.content));
            }
            Message::Assistant(reply) => {
                // A turn is a reply and the results of its calls; the
                // next reply starts the next one.
                view.end_turn();
                view.turn += 1;
                view.add_usage(&reply.usage);
                for block in &reply.content {
                    match block {
                        AssistantBlock::Text(text) => {
                            view.items.push(Item::Text(text.text.clone()))
                        }
                        AssistantBlock::Thinking(thinking) => {
                            view.items.push(Item::Thinking {
                                text: thinking.thinking.clone(),
                                secs: None,
                            })
                        }
                        AssistantBlock::ToolCall(call) => {
                            let args = Value::Object(call.arguments.clone());
                            view.items.push(Item::Tool(Box::new(ToolCard {
                                call_id: call.id.clone(),
                                tool: call.name.clone(),
                                summary: summarize_args(&args),
                                state: ToolState::Running,
                                data: std::sync::Arc::new(CallData {
                                    args,
                                    ..CallData::default()
                                }),
                                from_plugin: None,
                                dropped: None,
                                cut: None,
                                anchors: Vec::new(),
                                size: 0,
                            })))
                        }
                    }
                }
            }
            Message::ToolResult(result) => {
                let output = ToolOutput {
                    content: result.content.clone(),
                    details: result.details.clone(),
                    structured: None,
                };
                if let Some(card) = view.tool_mut(&result.tool_call_id) {
                    finish_tool(card, &output, result.is_error);
                }
            }
        }
    }

    /// A finished fork of this run waits in its chat, to land or be
    /// dropped: once, and not when it landed already.
    pub fn fork_finished(&mut self, fork: &RunId) {
        let shown = self.items.iter().any(|item| match item {
            Item::ForkReady { fork: ready } => ready == fork,
            Item::Landed(card) => &card.from == fork,
            _ => false,
        });
        if !shown {
            self.items.push(Item::ForkReady { fork: fork.clone() });
        }
    }

    /// The plan a run starts with: its model and effort, what it reaches
    /// models through, and the workspace it works in, which also gets a
    /// line in the plugin list. A live run and its stored view both show
    /// it.
    pub fn set_base_plan(
        &mut self,
        model: &str,
        effort: &str,
        access: &str,
        workspace: Option<&str>,
    ) {
        let field = |name: &str, value: &str, set_by: Option<&str>| PlanField {
            name: name.into(),
            value: value.into(),
            set_by: set_by.map(str::to_owned),
        };
        self.plan = vec![
            field("model", model, None),
            field("reasoning", effort, None),
            field("access", access, None),
            field(
                "workspace",
                workspace.unwrap_or_default(),
                workspace.map(|_| "workspace"),
            ),
        ];
        self.plugins.retain(|status| status.name != "workspace");
        if workspace.is_some() {
            self.plugins.push(PluginStatus {
                name: "workspace".into(),
                state: "a commit per turn".into(),
                tone: heiko_ui_kit::theme::Tone::Quiet,
            });
        }
    }

    /// Goes on on `model` at `effort`: the plan says so, and the context
    /// window is the new model's. A chat can change model between
    /// messages; the conversation carries over.
    pub fn switch_model(&mut self, model: &str, effort: &str) {
        self.model = model.to_owned();
        // A run read back from the store has no plan yet: its fields are
        // added, so the choice is still there for the next message.
        for (name, value) in [("reasoning", effort), ("model", model)] {
            match self.plan.iter_mut().find(|field| field.name == name) {
                Some(field) => {
                    field.value = value.to_owned();
                    field.set_by = None;
                }
                None => self.plan.insert(
                    0,
                    PlanField {
                        name: name.into(),
                        value: value.to_owned(),
                        set_by: None,
                    },
                ),
            }
        }
        if let Some(found) = heiko_ai::model::find(model) {
            self.context.window = Some(found.context_window);
        }
    }

    /// Ends a rebuilt run: its status, and the stop line.
    /// A stored run's end: `cost` in all, `plugin_cost` of it charged by
    /// plugins.
    pub fn finish_stored(
        &mut self,
        stop: StopReason,
        cost: f64,
        plugin_cost: f64,
    ) {
        self.usage.cost = cost;
        self.usage.plugin_cost = plugin_cost;
        self.status = RunStatus::Finished(stop.clone());
        self.items.push(Item::Stop {
            stop,
            turns: self.turn,
            tokens: self.usage.tokens,
            cost,
            plugin_cost: self.usage.plugin_cost,
        });
    }

    /// Sets a stored run that heiko closed while it ran: its costs, and
    /// [`RunStatus::Interrupted`], with no stop in its transcript.
    pub fn interrupted_stored(&mut self, cost: f64, plugin_cost: f64) {
        self.usage.cost = cost;
        self.usage.plugin_cost = plugin_cost;
        self.status = RunStatus::Interrupted;
    }

    pub fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = origin;
        self
    }

    /// The run, in the repository with the id `repo`, the one
    /// repository of the project with the same id: what
    /// [`crate::catalog::Repo::new`] makes of a name.
    pub fn in_repo(self, repo: impl Into<String>) -> Self {
        let repo = repo.into();
        self.in_project(repo.clone(), repo)
    }

    /// The run, of the project and in the repositories `other` is.
    pub fn in_run_of(mut self, other: &Self) -> Self {
        self.project = other.project.clone();
        self.repos = other.repos.clone();
        self
    }

    /// The run, of the project `project`, at home in its repository
    /// with the id `repo`.
    pub fn in_project(
        mut self,
        project: impl Into<String>,
        repo: impl Into<String>,
    ) -> Self {
        self.project = heiko_ui_plugin::ProjectId(project.into());
        self.repos = vec![heiko_ui_plugin::RepoId(repo.into())];
        self
    }

    /// The run, working on the issue with the id `issue`.
    pub fn on_issue(mut self, issue: impl Into<String>) -> Self {
        self.issue = Some(issue.into());
        self
    }

    pub fn started(mut self, started: impl Into<String>) -> Self {
        self.started = started.into();
        self
    }
}
