//! `Reach` capability bridges for Luau tools (`ToolReach`) and lifecycle hooks (`RunReach`).

use std::sync::Arc;

use async_trait::async_trait;
use serde_json::{Value, json};
use heiko_agent::{
    plugin::PluginCtx,
    tool::{ToolCtx, ToolOutput},
};
use heiko_ai::message::{Message, Usage};
use heiko_luau::{ToolCall as ScriptCall, ToolEntry, ToolReply};
use heiko_decide::Decider;

use super::{
    Dispatch,
    mailbox::Asks,
};
use crate::{
    Record,
    infer::Refused,
    runtime::Reach,
};

/// What a plugin's tool handler reaches: the run's tools, the decider,
/// files, model/archive/chats, and human approval/form commands (`allow`,
/// `ask`) (ADR 0067).
pub(super) struct ToolReach {
    pub(super) plugin_name: String,
    pub(super) ctx: ToolCtx,
    pub(super) plugin: PluginCtx,
    pub(super) decide: Option<Arc<dyn Decider>>,
    /// What `ctx.files` and `ctx.blobs` reach, with `uses.files`.
    pub(super) files: Option<Arc<crate::files::Files>>,
    /// Model, archive, and chat reach when declared in `uses.*`.
    pub(super) run: Option<RunReach>,
    /// Host dispatch handles (`allows`, `forms`, `chats`).
    pub(super) dispatch: Option<Dispatch>,
    /// The run's repository name, if any.
    pub(super) repo: Option<String>,
}

#[async_trait]
impl Reach for ToolReach {
    fn tools(&self) -> Vec<ToolEntry> {
        let mut tools: Vec<ToolEntry> = self
            .ctx
            .catalog()
            .tools()
            .iter()
            .map(|tool| ToolEntry {
                name: tool.name().to_owned(),
                description: tool.description().to_owned(),
                input_schema: tool.parameters().clone(),
                output_schema: tool.output_schema().cloned(),
                namespace: None,
                sequential: false,
            })
            .collect();
        if self.files.is_some() {
            tools.extend(crate::files::Files::entries());
        }
        if let Some(run) = &self.run {
            tools.extend(run.tools());
        }
        tools
    }

    async fn call(&self, call: ScriptCall) -> Result<ToolReply, String> {
        if let Some(files) = &self.files
            && crate::files::Files::handles(&call.name)
        {
            return files.call(&call.name, &call.args).await;
        }
        match call.name.as_str() {
            "allow" => {
                use heiko_luau_plugins::Outcome;
                let ask = crate::chats::AllowRequest::parse(&call.args)?;
                let dispatch = self
                    .dispatch
                    .as_ref()
                    .ok_or("this host asks the person nothing")?;
                let call_id = self.ctx.call_id().to_owned();
                let waiting = dispatch.allows.wait(&self.ctx.run.0, &call_id, ());
                self.plugin
                    .publish(&Record::Asked {
                        plugin: self.plugin_name.clone(),
                        call_id: call_id.clone(),
                        title: ask.title.clone(),
                        text: ask.text.clone(),
                    })
                    .await;
                self.ctx.updates.send(ToolOutput::text(format!(
                    "Waiting for the person: {}",
                    ask.title
                )));
                let answer = tokio::select! {
                    biased;
                    () = self.ctx.cancel.cancelled() => None,
                    answer = waiting.answer() => answer,
                }
                .filter(|_| !self.ctx.cancel.is_cancelled());
                let outcome = match &answer {
                    Some(answer) if answer.allowed => Outcome::Allowed,
                    Some(_) => Outcome::Denied,
                    None => Outcome::Withdrawn,
                };
                self.plugin
                    .publish(&Record::Answered {
                        plugin: self.plugin_name.clone(),
                        call_id,
                        outcome,
                    })
                    .await;
                let answer = answer
                    .ok_or("the run ended before the person answered")?;
                return Ok(ToolReply::success(json!({
                    "allowed": answer.allowed,
                    "reason": answer.reason,
                })));
            }
            "ask" => {
                let form = crate::forms::parse_form(&call.args)?;
                let dispatch = self
                    .dispatch
                    .as_ref()
                    .ok_or("this host asks the person nothing")?;
                let call_id = self.ctx.call_id().to_owned();
                let waiting = dispatch.forms.wait(
                    &self.ctx.run.0,
                    &call_id,
                    crate::forms::Asked {
                        plugin: self.plugin_name.clone(),
                        form,
                    },
                );
                self.ctx.updates.send(ToolOutput::text(
                    "Waiting for the person to answer.",
                ));
                let reply = tokio::select! {
                    biased;
                    () = self.ctx.cancel.cancelled() => None,
                    reply = waiting.answer() => reply,
                }
                .filter(|_| !self.ctx.cancel.is_cancelled());
                let reply = reply.ok_or(
                    "The run was cancelled before the person answered.",
                )?;
                let value = serde_json::to_value(&reply)
                    .map_err(|error| error.to_string())?;
                return Ok(ToolReply::success(value));
            }
            "chat_start" => {
                let chats =
                    self.dispatch.as_ref().and_then(|d| d.chats.as_deref());
                return crate::chats::start(
                    chats,
                    self.repo.as_deref(),
                    &call.args,
                )
                .await
                .map(ToolReply::success);
            }
            "chat_steer" => {
                let chats =
                    self.dispatch.as_ref().and_then(|d| d.chats.as_deref());
                return crate::chats::steer(chats, &call.args)
                    .await
                    .map(ToolReply::success);
            }
            name if crate::agents_bridge::handles(name) => {
                let agents =
                    self.dispatch.as_ref().and_then(|d| d.registry.agents());
                return crate::agents_bridge::call(
                    agents.as_deref(),
                    self.repo.as_deref(),
                    name,
                    &call.args,
                )
                .await
                .map(ToolReply::success);
            }
            _ => {}
        }
        if let Some(run) = &self.run
            && matches!(
                call.name.as_str(),
                "infer" | "infer_turn" | "archive_path" | "archive_write"
            )
        {
            return run.call(call).await;
        }
        Err(format!("`{}` cannot be called from this hook", call.name))
    }

    async fn call_tool(&self, call: ScriptCall) -> Result<ToolReply, String> {
        match self.ctx.call(&call.name, call.args).await {
            Ok(output) => Ok(ToolReply::success(
                output
                    .structured
                    .clone()
                    .unwrap_or_else(|| json!(output.text_content())),
            )),
            Err(error) => Err(error.to_string()),
        }
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.decide.clone()
    }

    fn charge(&self, usage: &Usage) {
        self.plugin.charge(usage);
    }
}

/// What a run hook reaches besides a tool's call (ADR 0050): the model,
/// as `infer`, and the decider, both charged to the run and cancelled with it.
pub(super) struct RunReach {
    pub(super) plugin: PluginCtx,
    pub(super) decide: Option<Arc<dyn Decider>>,
    /// The model `uses.model` names, if it names one.
    pub(super) named: Option<String>,
    /// The run's model: what `infer` asks when neither the call nor
    /// `uses.model` names one.
    pub(super) run_model: String,
    /// The run's conversation, when the hook has it and the plugin uses
    /// it.
    pub(super) transcript: Option<Arc<[Message]>>,
    /// Where `infer{ conversation }` asks, in the hook that holds the
    /// run's conversation.
    pub(super) conversation: Option<Asks>,
    /// The transcript `ctx.measure` sizes rewrites of, in
    /// `rewrite_context`.
    pub(super) rewriting: Option<Arc<[Message]>>,
    /// Where `ctx.archive` keeps its files.
    pub(super) archive: std::path::PathBuf,
    /// The host's chats, for `chat_start` / `chat_steer` (`uses.chats`).
    pub(super) chats: Option<Arc<dyn heiko_ui_plugin::Conversations>>,
    /// Autonomous-agent runtime control bridge (`uses.agents`, ADR 0071).
    pub(super) agents: Option<Arc<dyn heiko_ui_plugin::agents::AgentsControl>>,
    /// The run's repository name, if any.
    pub(super) repo: Option<String>,
}

#[async_trait]
impl Reach for RunReach {
    fn tools(&self) -> Vec<ToolEntry> {
        let mut tools = vec![
            ToolEntry {
                name: "infer".into(),
                description: "Asks the model one task.".into(),
                input_schema: crate::infer::parameters(),
                output_schema: None,
                namespace: None,
                sequential: false,
            },
            ToolEntry {
                name: "infer_turn".into(),
                description: "Asks the model one round of a task, offering \
                              the plugin's own tools."
                    .into(),
                input_schema: json!({ "type": "object" }),
                output_schema: None,
                namespace: None,
                sequential: false,
            },
        ];
        let entry = |name: &str, description: &str| ToolEntry {
            name: name.into(),
            description: description.into(),
            input_schema: json!({ "type": "object" }),
            output_schema: None,
            namespace: None,
            sequential: false,
        };
        if self.transcript.is_some() {
            tools.push(entry("transcript", "The run's conversation, whole."));
        }
        if self.rewriting.is_some() {
            tools.push(entry(
                "measure",
                "The transcript's JSON bytes, and a rewrite's.",
            ));
        }
        tools.push(entry("archive_path", "A new archive file's path."));
        tools.push(entry("archive_write", "Writes an archive file."));
        tools
    }

    async fn call(&self, call: ScriptCall) -> Result<ToolReply, String> {
        if let ("transcript", Some(transcript)) =
            (call.name.as_str(), &self.transcript)
        {
            return Ok(ToolReply::success(crate::rewrite::transcript(
                transcript,
            )));
        }
        if let ("measure", Some(transcript)) =
            (call.name.as_str(), &self.rewriting)
        {
            return crate::rewrite::measure(transcript, &call.args)
                .map(ToolReply::success);
        }
        match call.name.as_str() {
            "archive_path" => {
                let kind = call.args["kind"].as_str().unwrap_or("file");
                return Ok(ToolReply::success(json!(
                    crate::archive::new_path(&self.archive, kind)
                        .display()
                        .to_string()
                )));
            }
            "archive_write" => {
                let (Some(path), Some(text)) =
                    (call.args["path"].as_str(), call.args["text"].as_str())
                else {
                    return Err("archive_write needs `path` and `text`".into());
                };
                crate::archive::write_async(&self.archive, path, text).await?;
                return Ok(ToolReply::success(Value::Null));
            }
            "chat_start" => {
                return crate::chats::start(
                    self.chats.as_deref(),
                    self.repo.as_deref(),
                    &call.args,
                )
                .await
                .map(ToolReply::success);
            }
            "chat_steer" => {
                return crate::chats::steer(self.chats.as_deref(), &call.args)
                    .await
                    .map(ToolReply::success);
            }
            name if crate::agents_bridge::handles(name) => {
                return crate::agents_bridge::call(
                    self.agents.as_deref(),
                    self.repo.as_deref(),
                    name,
                    &call.args,
                )
                .await
                .map(ToolReply::success);
            }
            _ => {}
        }
        if call.name != "infer" && call.name != "infer_turn" {
            return Err(format!(
                "`{}` cannot be called from this hook",
                call.name
            ));
        }
        let answered = if call.name == "infer_turn" {
            self.infer_turn(call.args).await
        } else {
            self.infer(call.args).await
        };
        // As `infer` answers in a tool: `{ ok, value }`, or `{ ok, error }`
        // with the `reason` an answer was refused for.
        let reply = match answered {
            Ok(value) => json!({ "ok": true, "value": value }),
            Err(crate::infer::Refused { error, reason }) => {
                let mut reply = json!({ "ok": false, "error": error });
                if let Some(reason) = reason {
                    reply["reason"] = json!(reason);
                }
                reply
            }
        };
        Ok(ToolReply::success(reply))
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.decide.clone()
    }

    fn charge(&self, usage: &Usage) {
        self.plugin.charge(usage);
    }
}

impl RunReach {
    async fn infer(&self, args: Value) -> Result<Value, Refused> {
        use heiko_ai::message::{UserContent, UserMessage};
        use heiko_luau::inference::{INSTRUCTIONS, InferRequest};

        use crate::infer::{Own, answer_text};
        if args.get("conversation").is_some()
            || args.get("instructions").is_some()
        {
            return self.infer_own(Own::parse(args)?).await;
        }
        let request = InferRequest::parse(args)?;
        let named = request.model.as_deref().or(self.named.as_deref());
        let model = crate::slots::model_named(named, Some(&self.run_model))
            .unwrap_or_default();
        let settings = heiko_ai::responses::request::Settings {
            reasoning: crate::slots::effort_for(&model, request.effort),
            model,
            instructions: Some(INSTRUCTIONS.into()),
            text_format: request.text_format(),
            ..Default::default()
        };
        let input = [Message::User(UserMessage {
            content: UserContent::Text(request.input_text()),
            timestamp: self.plugin.now(),
        })];
        let answer = self
            .plugin
            .ask(settings, &input)
            .await
            .map_err(|error| error.to_string())?;
        Ok(request.decode_answer(&answer_text(&answer)?)?)
    }

    /// One round of `infer{ tools }` (ADR 0050, gap L): the task and the
    /// rounds before it, offering the plugin's own tools, with its
    /// instructions or [`crate::infer::TOOL_INSTRUCTIONS`].
    async fn infer_turn(&self, args: Value) -> Result<Value, Refused> {
        let round = crate::infer::Round::parse(args)?;
        let named = round.model.as_deref().or(self.named.as_deref());
        let model = crate::slots::model_named(named, Some(&self.run_model))
            .unwrap_or_default();
        let settings = heiko_ai::responses::request::Settings {
            reasoning: crate::slots::effort_for(&model, round.effort),
            model,
            instructions: Some(round.instructions()),
            tools: round.tools.clone(),
            ..Default::default()
        };
        let answer = self
            .plugin
            .ask(settings, &round.messages(self.plugin.now()))
            .await
            .map_err(|error| error.to_string())?;
        crate::infer::round_answer(&answer)
    }

    /// A request the plugin writes itself: in the run's own conversation
    /// (ADR 0050, gap B), its first messages, then the message, on the
    /// run's connection with its instructions, tools and effort, so the
    /// part the conversation starts with reads the provider's cache; or
    /// with `instructions` of its own, on its own. The answer is its
    /// text.
    async fn infer_own(
        &self,
        own: crate::infer::Own,
    ) -> Result<Value, Refused> {
        use crate::infer::answer_text;
        let now = self.plugin.now();
        let message = crate::infer::said(true, own.blocks, now);
        let answer = match own.conversation {
            Some(first) => {
                let asks = self.conversation.as_ref().ok_or(
                    "`conversation` is for rewrite_context, which holds the \
                     run's conversation",
                )?;
                let (reply, answer) = tokio::sync::oneshot::channel();
                asks.send((first, message, reply))
                    .await
                    .map_err(|_| "the run's conversation is gone")?;
                answer
                    .await
                    .map_err(|_| "the run's conversation is gone")??
            }
            None => {
                let named = own.model.as_deref().or(self.named.as_deref());
                let model =
                    crate::slots::model_named(named, Some(&self.run_model))
                        .unwrap_or_default();
                let settings = heiko_ai::responses::request::Settings {
                    reasoning: crate::slots::effort_for(&model, own.effort),
                    model,
                    instructions: own.instructions,
                    ..Default::default()
                };
                let mut input: Vec<Message> = own
                    .earlier
                    .into_iter()
                    .map(|(person, blocks)| {
                        crate::infer::said(person, blocks, now)
                    })
                    .collect();
                input.push(message);
                self.plugin
                    .ask(settings, &input)
                    .await
                    .map_err(|error| error.to_string())?
            }
        };
        Ok(Value::String(answer_text(&answer)?))
    }
}
