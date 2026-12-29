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
use heiko_ui_plugin::{
    Conversations,
    agents::{Actor, github::Caller},
};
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
    fn inbox(&self) -> Result<(Actor, &dyn Conversations), String> {
        let actor = self
            .run
            .place
            .actor()
            .ok_or("Only a named agent can use cmd.agents")?;
        let chats = self
            .run
            .dispatch
            .as_ref()
            .and_then(|dispatch| dispatch.chats.as_deref())
            .ok_or("Repository access is unavailable")?;
        Ok((*actor, chats))
    }
}

#[async_trait]
impl Reach for ToolReach {
    async fn call(&self, call: ScriptCall) -> Result<ToolReply, String> {
        if let Some(files) = &self.files
            && crate::files::Files::handles(&call.name)
        {
            return files.call(&call.name, &call.args).await;
        }
        match call.name.as_str() {
            "agents_repositories" => {
                let (actor, chats) = self.inbox()?;
                crate::agents_bridge::repositories(&call.args)?;
                let access = chats
                    .agent_repositories(actor.id, self.ctx.run.clone())
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                return Ok(ToolReply::success(json!(access)));
            }
            "agents_github" => {
                let (actor, chats) = self.inbox()?;
                let caller = Caller::Inbox {
                    agent: actor.id,
                    run: self.ctx.run.clone(),
                };
                let read = crate::agents_bridge::github(call.args)?;
                let result = chats
                    .github(caller, read)
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                return Ok(ToolReply::success(result));
            }
            "agents_change" => {
                let (actor, chats) = self.inbox()?;
                let change = crate::agents_bridge::change(call.args)?;
                let run = chats
                    .agent_change(actor, self.ctx.run.clone(), change.clone())
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                return Ok(ToolReply::success(json!({
                    "run": run, "issue": change.issue, "repository": change.repository,
                })));
            }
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
        let agents = self.dispatch.as_ref().and_then(|d| d.registry.agents());
        if let Some(reply) = crate::runtime::dispatch_host_command(
            &call,
            self.dispatch.as_ref().and_then(|d| d.chats.as_deref()),
            agents.as_deref(),
            &self.place,
        )
        .await
        {
            return reply;
        }
        if call.name != "infer" && call.name != "infer_turn" {
            return Err(format!(
                "`{}` cannot be called from this hook",
                call.name
            ));
        }
        Ok(crate::infer::execute(self, &call.name, call.args).await)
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
        if let Some(dispatch) = &self.dispatch {
            let reg = &dispatch.registry;
            match reg.policy_of(&self.plugin_name) {
                heiko_ui_plugin::model::PluginModelPolicy::Off => {
                    return Err(
                        "model requests are turned off for this plugin".into(),
                    );
                }
                heiko_ui_plugin::model::PluginModelPolicy::Model(id) => {
                    return Ok(id);
                }
                heiko_ui_plugin::model::PluginModelPolicy::Auto => {
                    let named = requested.or(self.named.as_deref());
                    let offered = reg.live_models();
                    return Ok(crate::slots::model_named_in(
                        named,
                        Some(&self.run_model),
                        &offered,
                    )
                    .unwrap_or_default());
                }
            }
        }
        let named = requested.or(self.named.as_deref());
        Ok(crate::slots::model_named(named, Some(&self.run_model))
            .unwrap_or_default())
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
