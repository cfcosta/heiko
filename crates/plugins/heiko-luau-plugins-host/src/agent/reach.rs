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
use serde_json::{Value, json};

use super::{Dispatch, mailbox::Asks};
use crate::{Record, infer::Refused, runtime::Reach};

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
    /// The run's project and its home: where a chat starts, and the
    /// agent a call is about, when it names none.
    pub(super) place: crate::place::Place,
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
            "allow" => {
                use heiko_luau_plugins::Outcome;
                let ask = crate::chats::AllowRequest::parse(&call.args)?;
                let dispatch = self
                    .dispatch
                    .as_ref()
                    .ok_or("this host asks the person nothing")?;
                let call_id = self.ctx.call_id().to_owned();
                let waiting =
                    dispatch.allows.wait(&self.ctx.run.0, &call_id, ());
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
            _ => {}
        }
        let agents = self.dispatch.as_ref().and_then(|d| d.registry.agents());
        if let Some(reply) = crate::runtime::dispatch_host_command(
            &call,
            self.dispatch.as_ref().and_then(|d| d.chats.as_deref()),
            agents.as_deref(),
            &self.place,
            self.dispatch.as_ref().map(|d| &d.registry),
        )
        .await
        {
            return reply;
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
    /// The run's project and its home: where a chat starts, and the
    /// agent a call is about, when it names none.
    pub(super) place: crate::place::Place,
    /// What says which repositories another project has.
    pub(super) listed: Option<crate::registry::Registry>,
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
                crate::archive::write(&self.archive, path, text).await?;
                return Ok(ToolReply::success(Value::Null));
            }
            _ => {}
        }
        if let Some(reply) = crate::runtime::dispatch_host_command(
            &call,
            self.chats.as_deref(),
            self.agents.as_deref(),
            &self.place,
            self.listed.as_ref(),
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
