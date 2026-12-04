//! Live [`RunEvent`] folding into [`RunView`] and tool output completion.

use heiko_agent::{
    event::RunEvent,
    plugin::Trigger,
    tool::{RunId, ToolOutput},
};
use heiko_ai::message::Usage;
use heiko_ui_plugin::vcs::LAND;
use serde_json::Value;

use super::{
    CallData,
    CallResult,
    ChildKind,
    ChildRun,
    Item,
    LOG_LIMIT,
    LogLine,
    PluginNote,
    RunStatus,
    RunView,
    Tone,
    ToolCard,
    ToolState,
    first_line,
    line_count,
    summarize_args,
    tokens,
};

impl RunView {
    /// Folds one run event into the view. Events of other runs are
    /// ignored, except a child's start and end, which update
    /// [`RunView::children`].
    pub fn apply(&mut self, event: &RunEvent) {
        let _ = self.apply_with_plugins(event, true);
    }

    /// Like [`RunView::apply`], optionally running plugin folds and
    /// returning the resulting `(plugin, state, effects)` for a
    /// [`RunEvent::PluginReport`]. A phone with remote views passes
    /// `fold_plugins = false` so it never reads the local plugin
    /// registry and applies the host's [`HostUpdate::PluginFolded`]
    /// instead.
    pub(crate) fn apply_with_plugins(
        &mut self,
        event: &RunEvent,
        fold_plugins: bool,
    ) -> Option<(
        String,
        Option<heiko_ui_plugin::PluginValue>,
        Vec<super::FoldEffect>,
    )> {
        if !self.owns(event) {
            self.apply_child(event);
            return None;
        }
        self.log(event);
        match event {
            RunEvent::RunStart { agent, .. } => {
                self.agent = agent.to_string();
                self.status = RunStatus::Running;
                // What it would land changes with what it does next.
                self.forecast = None;
                // A resumed chat starts again with what it cost so far.
                self.cost_before = self.usage.cost;
            }
            RunEvent::TurnStart { turn, .. } => {
                self.status = RunStatus::Running;
                self.turn = *turn;
            }
            RunEvent::TextDelta { delta, .. } => match self.items.last_mut() {
                Some(Item::Text(text)) => text.push_str(delta),
                _ => self.items.push(Item::Text(delta.clone())),
            },
            RunEvent::ThinkingDelta { delta, .. } => {
                match self.items.last_mut() {
                    Some(Item::Thinking { text, secs: None }) => {
                        text.push_str(delta)
                    }
                    _ => self.items.push(Item::Thinking {
                        text: delta.clone(),
                        secs: None,
                    }),
                }
            }
            RunEvent::ToolCallDelta { .. } => {}
            // A call a tool made through the loop: it folds into the
            // card of the model's call it came from, and gets none of
            // its own (ADR 0018).
            RunEvent::ToolStart {
                call_id,
                tool,
                args,
                parent: Some(parent),
                ..
            } => {
                if let Some(card) = self.card_of_mut(parent) {
                    std::sync::Arc::make_mut(&mut card.data)
                        .nested_start(call_id, parent, tool, args);
                }
            }
            RunEvent::ToolUpdate {
                call_id,
                partial,
                parent: Some(_),
                ..
            } => {
                if let Some(card) = self.card_of_mut(call_id) {
                    std::sync::Arc::make_mut(&mut card.data)
                        .nested_update(call_id, partial);
                }
            }
            RunEvent::ToolEnd {
                call_id,
                output,
                is_error,
                parent: Some(_),
                ..
            } => {
                if let Some(card) = self.card_of_mut(call_id) {
                    std::sync::Arc::make_mut(&mut card.data)
                        .nested_end(call_id, output, *is_error);
                }
            }
            RunEvent::ToolStart {
                call_id,
                tool,
                args,
                ..
            } => self.items.push(Item::Tool(Box::new(ToolCard {
                call_id: call_id.clone(),
                tool: tool.to_string(),
                summary: summarize_args(args),
                state: ToolState::Running,
                data: std::sync::Arc::new(CallData {
                    args: args.clone(),
                    ..CallData::default()
                }),
                from_plugin: None,
                dropped: None,
                cut: None,
                anchors: Vec::new(),
                size: 0,
            }))),
            // What the call reports while it runs, for its plugin to
            // draw: a command's screen, the output so far.
            RunEvent::ToolUpdate {
                call_id, partial, ..
            } => {
                if let Some(card) = self.tool_mut(call_id) {
                    let data = std::sync::Arc::make_mut(&mut card.data);
                    if let Some(details) = &partial.details {
                        data.updates.push(details.clone());
                    }
                    data.partial = Some(partial.text_content());
                }
            }
            RunEvent::ToolEnd {
                call_id,
                output,
                is_error,
                ..
            } => {
                if let Some(card) = self.tool_mut(call_id) {
                    // A plugin's verdict on the call outlasts its end: a
                    // blocked call stays blocked, a flagged one flagged.
                    match card.state.clone() {
                        ToolState::Blocked { .. } => {}
                        flagged @ ToolState::Flagged { .. } => {
                            finish_tool(card, output, *is_error);
                            card.state = flagged;
                        }
                        _ => finish_tool(card, output, *is_error),
                    }
                }
            }
            RunEvent::TurnEnd { turn, usage, .. } => {
                self.turn = *turn;
                self.add_usage(usage);
                self.items.push(Item::TurnEnd { turn: *turn });
            }
            RunEvent::ContextRewritten {
                plugin,
                tokens_before,
                tokens_after,
                trigger,
                ..
            } => {
                self.context.before = Some(*tokens_before);
                self.context.used = *tokens_after;
                self.items.push(Item::Rewrite {
                    plugin: plugin.to_string(),
                    tokens: Some((*tokens_before, *tokens_after)),
                    key: self.pending_rewrites.remove(&**plugin),
                    idle: *trigger == Trigger::Idle,
                });
            }
            RunEvent::Retry {
                attempt,
                delay,
                error,
                ..
            } => self.items.push(Item::Retry {
                attempt: *attempt,
                delay: *delay,
                error: error.clone(),
            }),
            // heiko's word of a call's later end is the call's row's.
            RunEvent::Steered { text, .. } if self.read_end(text) => {}
            // What the person steered with, read by the run.
            RunEvent::Steered { text, .. } => self.push_user(text.clone()),
            // A plugin with its UI says it in what it publishes.
            RunEvent::Continued { plugin, .. }
                if crate::plugins::has_ui(plugin) => {}
            // The run's issue, once it has one (ADR 0075): one its agent
            // opened as it works shows as soon as the run says it.
            RunEvent::PluginReport { plugin, body, .. }
                if &**plugin == heiko_ui_plugin::HOST_RECORD =>
            {
                if let Some(issue) = heiko_ui_plugin::IssueRecord::of(
                    &body.to_string(),
                ) {
                    self.issue = Some(issue);
                }
            }
            RunEvent::PluginReport { plugin, body, .. } => {
                if fold_plugins {
                    return self.fold_collecting(plugin, body).map(
                        |(state, effects)| (plugin.to_string(), state, effects),
                    );
                }
            }
            RunEvent::Continued {
                plugin, message, ..
            } => self.push_note(PluginNote {
                plugin: plugin.to_string(),
                text: format!("held the stop: {message}"),
                detail: Some("before_stop".into()),
                tone: Tone::Warn,
            }),
            RunEvent::PluginCharged { usage, .. } => {
                self.usage.plugin_cost += usage.cost.total;
            }
            RunEvent::PluginError {
                plugin, message, ..
            } => self.push_note(PluginNote {
                plugin: plugin.to_string(),
                text: message.clone(),
                detail: Some("error".into()),
                tone: Tone::Danger,
            }),
            RunEvent::RunEnd { stop, cost, .. } => {
                self.usage.cost = self.cost_before + cost;
                self.status = RunStatus::Finished(stop.clone());
                self.items.push(Item::Stop {
                    stop: stop.clone(),
                    turns: self.turn,
                    tokens: self.usage.tokens,
                    cost: self.usage.cost,
                    plugin_cost: self.usage.plugin_cost,
                });
            }
        }
        None
    }

    fn log(&mut self, event: &RunEvent) {
        let (kind, text) = match event {
            RunEvent::RunStart { agent, .. } => ("RunStart", agent.to_string()),
            RunEvent::TurnStart { turn, .. } => {
                ("TurnStart", format!("turn {turn}"))
            }
            // A call a tool made is listed apart from the model's own.
            RunEvent::ToolStart {
                call_id,
                tool,
                args,
                parent: Some(_),
                ..
            } => (
                "NestedStart",
                format!("{call_id} {tool} {}", summarize_args(args)),
            ),
            RunEvent::ToolEnd {
                call_id,
                is_error,
                parent: Some(_),
                ..
            } => (
                "NestedEnd",
                format!("{call_id} {}", if *is_error { "error" } else { "ok" }),
            ),
            RunEvent::ToolStart { tool, args, .. } => {
                ("ToolStart", format!("{tool} {}", summarize_args(args)))
            }
            RunEvent::ToolEnd {
                call_id, is_error, ..
            } => (
                "ToolEnd",
                format!("{call_id} {}", if *is_error { "error" } else { "ok" }),
            ),
            RunEvent::TurnEnd { usage, .. } => (
                "Usage",
                format!(
                    "in {} out {}",
                    tokens(usage.input),
                    tokens(usage.output)
                ),
            ),
            RunEvent::ContextRewritten {
                plugin,
                tokens_before,
                tokens_after,
                ..
            } => (
                "Rewrite",
                format!(
                    "{plugin} {} → {}",
                    tokens(*tokens_before),
                    tokens(*tokens_after)
                ),
            ),
            RunEvent::Retry { attempt, error, .. } => {
                ("Retry", format!("attempt {attempt}: {error}"))
            }
            RunEvent::Continued { plugin, .. } => {
                ("Continued", plugin.to_string())
            }
            RunEvent::PluginReport { plugin, body, .. } => {
                ("Report", format!("{plugin} {body}"))
            }
            RunEvent::PluginError {
                plugin, message, ..
            } => ("PluginError", format!("{plugin}: {message}")),
            RunEvent::RunEnd { stop, .. } => ("RunEnd", format!("{stop:?}")),
            // Deltas are too many to list.
            _ => return,
        };
        self.log.push(LogLine {
            turn: self.turn,
            kind: kind.into(),
            text,
        });
        if self.log.len() > LOG_LIMIT {
            self.log.remove(0);
        }
    }

    fn owns(&self, event: &RunEvent) -> bool {
        event_run(event) == &self.id
    }

    fn apply_child(&mut self, event: &RunEvent) {
        match event {
            RunEvent::RunStart {
                run,
                parent: Some(parent),
                agent,
                call,
            } if parent == &self.id => {
                self.children.push(ChildRun {
                    id: run.clone(),
                    title: agent.to_string(),
                    kind: ChildKind::SubAgent,
                    status: RunStatus::Running,
                    call: call.as_deref().map(str::to_owned),
                });
            }
            // A fork's events name no parent; its entry is found by id.
            RunEvent::RunEnd { run, stop, .. } => {
                if let Some(child) =
                    self.children.iter_mut().find(|child| &child.id == run)
                {
                    child.status = RunStatus::Finished(stop.clone());
                }
            }
            _ => {}
        }
    }

    pub(super) fn add_usage(&mut self, usage: &Usage) {
        self.usage.tokens += usage.total_tokens;
        self.usage.cost += usage.cost.total;
        // The last request's input is the best measure of the context.
        self.context.used = usage.input + usage.cache_read;
    }
}

fn event_run(event: &RunEvent) -> &RunId {
    event.run()
}

/// Whether a result's `details.calls`, the calls a tool made through
/// the loop as it lists them (`plugins.md`, "In heiko-ui"), hold a
/// `vcs_land` that succeeded.
pub(super) fn lists_landing(details: &Value) -> bool {
    details
        .get("calls")
        .and_then(Value::as_array)
        .is_some_and(|calls| {
            calls.iter().any(|call| {
                call.get("name").and_then(Value::as_str) == Some(LAND)
                    && call.get("status").and_then(Value::as_str) == Some("ok")
            })
        })
}

pub(super) fn finish_tool(
    card: &mut ToolCard,
    output: &ToolOutput,
    is_error: bool,
) {
    let text = output.text_content();
    card.size = card.args().to_string().len() + text.len();
    let reported = output
        .details
        .as_ref()
        .and_then(|details| details.get("summary"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let data = std::sync::Arc::make_mut(&mut card.data);
    data.result = Some(CallResult {
        text: text.clone(),
        details: output.details.clone(),
        error: is_error,
    });
    // What its nested calls left is in its result now, as in a stored
    // run.
    data.end();
    // The tool's plugin says more of the result when it draws the card.
    card.state = if is_error {
        ToolState::Failed(first_line(&text))
    } else {
        // A tool may say how to sum up its result ("5 matches · 9 ms").
        ToolState::Done {
            summary: reported.or_else(|| line_count(&text)),
        }
    };
}
