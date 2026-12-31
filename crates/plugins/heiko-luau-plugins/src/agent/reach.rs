//! `Reach` capability bridges for Luau tools (`ToolReach`) and lifecycle hooks (`RunReach`).

use std::sync::Arc;

use async_trait::async_trait;
use heiko_agent::{
    plugin::PluginCtx,
    tool::{ToolCtx, ToolOutput},
};
use heiko_ai::message::{Message, Usage};
use heiko_decide::Decider;
use heiko_luau::{ToolCall as ScriptCall, ToolReply};
use heiko_ui_plugin::agents::{AgentSession, github::Caller, work::Operation};
use serde_json::{Value, json};

use super::{Dispatch, mailbox::Asks};
use crate::{Record, infer::Refused, runtime::Reach};

/// What a plugin's tool handler reaches: the run's tools, the decider,
/// files, model/archive/chats, and human approval/form commands (`allow`,
/// `ask`) (ADR 0067).
pub(super) struct ToolReach {
    pub(super) ctx: ToolCtx,
    pub(super) files: Option<Arc<crate::files::Files>>,
    pub(super) run: RunReach,
}

impl ToolReach {
    async fn agent_work(
        &self,
        request: crate::agents_bridge::Live,
    ) -> Result<ToolReply, String> {
        use crate::{
            agents_bridge::{InboxCommand as Request, Live},
            place::Place,
        };
        let chats = self
            .run
            .dispatch
            .as_ref()
            .and_then(|dispatch| dispatch.chats.as_deref())
            .ok_or("Agent work is unavailable")?;
        let run = self.ctx.run.clone();
        let result = match (self.run.place, request) {
            (Place::Agent(AgentSession::Assigned(actor)), Live::Worker(report)) => {
                chats.agent_work(actor.id, run, Operation::Report(report)).await
            }
            (Place::Agent(AgentSession::Inbox(actor)), Live::Inbox(command)) => {
                match command {
                    Request::Repositories => chats.agent_repositories(actor.id, run).await.map(|access| json!(access)),
                    Request::RequestRepository { repo } => chats.request_repository(actor, run, repo).await.map(|id| json!({"id":id})),
                    Request::Github(read) => chats.github(Caller::Inbox { agent: actor.id, run }, read).await,
                    Request::Pull(request) => chats.agent_work(actor.id, run, Operation::Pull(request)).await,
                    Request::Inspect(issue) => chats.agent_work(actor.id, run, Operation::Inspect(issue)).await,
                    Request::Review(decision) => chats.agent_work(actor.id, run, Operation::Decide(decision)).await,
                    Request::Change(change) => chats.agent_change(actor, run, change.clone()).await.map(|run| json!({
                        "run":run, "issue":change.issue, "repository":change.repository,
                    })),
                }
            }
            (_, Live::Worker(_)) => return Err("Only the assigned worker can report".into()),
            (_, Live::Inbox(_)) => return Err("Repository access requires an agent Inbox".into()),
        };
        result
            .map(ToolReply::success)
            .map_err(|error| format!("{error:#}"))
    }
}

#[async_trait]
impl Reach for ToolReach {
    async fn call(&self, mut call: ScriptCall) -> Result<ToolReply, String> {
        if let Some(files) = &self.files
            && crate::files::Files::handles(&call.name)
        {
            return files.call(&call.name, &call.args).await;
        }
        if let Some(op) = crate::agents_bridge::operation(&call.name) {
            if let Some(request) =
                crate::agents_bridge::live(op, &mut call.args)?
            {
                return self.agent_work(request).await;
            }
            let agents = self
                .run
                .dispatch
                .as_ref()
                .and_then(|dispatch| dispatch.registry.agents());
            let step = heiko_ui_plugin::agents::apps::Step {
                run: self.ctx.run.clone(),
                call: self.ctx.call_id().to_owned(),
            };
            return crate::agents_bridge::call(
                agents.as_deref(),
                self.run.place.actor(),
                Some(step),
                op,
                call.args,
            )
            .await
            .map(ToolReply::success);
        }
        match call.name.as_str() {
            "allow" => {
                use crate::Outcome;
                let ask = crate::chats::AllowRequest::parse(&call.args)?;
                let dispatch = self
                    .run
                    .dispatch
                    .as_ref()
                    .ok_or("this host asks the person nothing")?;
                let call_id = self.ctx.call_id().to_owned();
                let waiting = dispatch.registry.allows().wait(
                    &self.ctx.run.0,
                    &call_id,
                    (),
                );
                self.run
                    .plugin
                    .publish(&Record::Asked {
                        plugin: self.run.plugin_name.clone(),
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
                self.run
                    .plugin
                    .publish(&Record::Answered {
                        plugin: self.run.plugin_name.clone(),
                        call_id,
                        outcome,
                    })
                    .await;
                let answer =
                    answer.ok_or("the run ended before the person answered")?;
                return Ok(ToolReply::success(json!({
                    "allowed": answer.allowed,
                    "reason": answer.reason,
                })));
            }
            "ask" => {
                let form = crate::forms::parse_form(&call.args)?;
                let dispatch = self
                    .run
                    .dispatch
                    .as_ref()
                    .ok_or("this host asks the person nothing")?;
                let call_id = self.ctx.call_id().to_owned();
                let waiting = dispatch.registry.forms().wait(
                    &self.ctx.run.0,
                    &call_id,
                    crate::forms::Asked {
                        plugin: self.run.plugin_name.clone(),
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
            _ => {}
        }
        self.run.call(call).await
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
        self.run.decide()
    }

    fn charge(&self, usage: &Usage) {
        self.run.charge(usage);
    }
}

/// What a run hook reaches besides a tool's call (ADR 0050): the model,
/// as `infer`, and the decider, both charged to the run and cancelled with it.
pub(super) struct RunReach {
    pub(super) plugin_name: String,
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
    pub(super) dispatch: Option<Dispatch>,
    pub(super) place: crate::place::Place,
}

#[async_trait]
impl Reach for RunReach {
    async fn call(&self, call: ScriptCall) -> Result<ToolReply, String> {
        if let ("transcript", Some(transcript)) =
            (call.name.as_str(), &self.transcript)
        {
            let from = call
                .args
                .get("from")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            let limit = call
                .args
                .get("limit")
                .and_then(Value::as_u64)
                .map(|n| n as usize);
            return Ok(ToolReply::success(crate::rewrite::transcript_slice(
                transcript, from, limit,
            )));
        }
        if matches!(call.name.as_str(), "infer" | "infer_turn") {
            return Ok(crate::infer::execute(self, &call.name, call.args).await);
        }
        let dispatch = self.dispatch.as_ref();
        let agents = dispatch.and_then(|d| d.registry.agents());
        crate::runtime::dispatch_host_command(
            call,
            dispatch.and_then(|d| d.chats.as_deref()),
            agents.as_deref(),
            &self.place,
            "from this hook",
        )
        .await
    }

    fn decide(&self) -> Option<Arc<dyn Decider>> {
        self.decide.clone()
    }

    fn charge(&self, usage: &Usage) {
        self.plugin.charge(usage);
    }
}

#[async_trait]
impl crate::infer::InferBackend for RunReach {
    fn now(&self) -> heiko_ai::message::Timestamp {
        self.plugin.now()
    }

    fn resolve_model(
        &self,
        requested: Option<&str>,
    ) -> Result<String, Refused> {
        let named = requested.or(self.named.as_deref());
        let fallback = Some(self.run_model.as_str());
        let Some(model) = self
            .dispatch
            .as_ref()
            .and_then(|dispatch| dispatch.registry.model_of(&self.plugin_name))
        else {
            return Ok(
                crate::slots::model_named(named, fallback).unwrap_or_default()
            );
        };
        crate::slots::resolve_inference(&model, || {
            Ok(
                crate::slots::model_named_in(named, fallback, &model.models())
                    .unwrap_or_default(),
            )
        })
    }

    async fn ask(
        &self,
        settings: heiko_ai::responses::request::Settings,
        input: &[Message],
    ) -> Result<heiko_ai::message::AssistantMessage, Refused> {
        self.plugin
            .ask(settings, input)
            .await
            .map_err(|error| error.to_string().into())
    }

    async fn ask_in_conversation(
        &self,
        first: usize,
        message: Message,
    ) -> Result<heiko_ai::message::AssistantMessage, Refused> {
        let asks = self.conversation.as_ref().ok_or(
            "`conversation` is for rewrite_context, which holds the run's \
             conversation",
        )?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        asks.send((first, message, reply))
            .await
            .map_err(|_| "the run's conversation is gone")?;
        Ok(answer
            .await
            .map_err(|_| "the run's conversation is gone")??)
    }
}
