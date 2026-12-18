//! The tools a run works on its sub-agents with: `spawn`, and inside
//! `codemode` `await_subagents`, `poll_subagents`, `steer_subagent`,
//! `resume_subagent` and `stop_subagent`. Each is a [`SubAgentTool`]: what
//! it declares, and what a call to it does. A [`RefusingTool`] declares
//! the same and refuses every call.

use std::{borrow::Cow, sync::Arc, time::Duration};

use async_trait::async_trait;
use futures_util::future::join_all;
use heiko_agent::{
    error::ToolError,
    tool::{AgentTool, ExecutionMode, Exposure, RunId, ToolCtx, ToolOutput},
};
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_plugin::{
    sub_agent_policy::SubAgentConfig,
    vcs::{RunWorkspace, SPAWN, SpawnNotes},
};
use serde_json::{Value, json};

use crate::{ChildAgent, ChildFuture, ChildModel, Ending, State, SubAgents};

/// Tool name for programmatically awaiting spawned sub-agents inside
/// `codemode`.
pub const AWAIT_SUBAGENTS: &str = "await_subagents";
/// Tool name for non-blocking sub-agent status polling inside `codemode`.
pub const POLL_SUBAGENTS: &str = "poll_subagents";
/// Tool name for mid-flight sub-agent steering inside `codemode`.
pub const STEER_SUBAGENT: &str = "steer_subagent";
/// Tool name for early sub-agent cancellation inside `codemode`.
pub const STOP_SUBAGENT: &str = "stop_subagent";
/// Tool name for resuming a finished or stopped sub-agent inside `codemode`.
pub const RESUME_SUBAGENT: &str = "resume_subagent";

/// What a tool says of itself to the model. A working tool and the
/// refusing one on the other side are made from the same declaration, so
/// both sides' tools stay byte-identical and read one prompt cache
/// (ADR 0022).
pub(crate) struct Declaration {
    pub(crate) name: &'static str,
    pub(crate) description: Cow<'static, str>,
    pub(crate) parameters: Value,
    pub(crate) execution_mode: ExecutionMode,
    pub(crate) exposure: Exposure,
}

impl Declaration {
    /// A tool called from inside `codemode` (`Exposure::Nested`, so it
    /// costs no top-level tool schema tokens).
    fn nested(
        name: &'static str,
        description: &'static str,
        parameters: Value,
    ) -> Self {
        Self {
            name,
            description: Cow::Borrowed(description),
            parameters,
            execution_mode: ExecutionMode::Parallel,
            exposure: Exposure::Nested,
        }
    }

    /// `spawn`, with `notes` the VCS's words for its description,
    /// `models` the ids a call may pick a model from, and `policy` the
    /// wording and limits.
    fn spawn(
        notes: &SpawnNotes,
        models: &[String],
        policy: &SubAgentConfig,
    ) -> Self {
        Self {
            name: SPAWN,
            description: Cow::Owned(policy.spawn_description(notes)),
            parameters: spawn_parameters(notes, models, policy),
            // It reads the caller's working copy: the batch's other
            // tools, a `vcs_commit` among them, run before or after it,
            // never beside.
            execution_mode: ExecutionMode::Grouped,
            exposure: Exposure::Direct,
        }
    }

    /// `await_subagents`.
    pub(crate) fn await_subagents() -> Self {
        Self::nested(
            AWAIT_SUBAGENTS,
            "Wait for one or more spawned sub-agents to finish and return \
             their structured results (`status`, `text`, `changes`, `limit`, \
             `error`, `will_land`, `crew_mirror`). For `land = false` (`kept`) \
             or failed runs, takes ownership of the result so heiko does not \
             fire a duplicate follow-up turn; use `vcs_diff` / `vcs_show` / \
             `vcs_restore` with the returned `changes` to inspect or apply \
             winning work. For `land = true` (`done`) runs, returns the answer \
             while leaving landing to the host when this turn ends.",
            json!({
                "type": "object",
                "properties": {
                    "run_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "Sub-agent run IDs returned by `tools.spawn`."
                    },
                    "timeout_ms": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "Optional maximum milliseconds to wait; omits or 0 waits until all finish or the turn is cancelled."
                    }
                },
                "required": ["run_ids"],
                "additionalProperties": false
            }),
        )
    }

    /// `poll_subagents`.
    pub(crate) fn poll() -> Self {
        Self::nested(
            POLL_SUBAGENTS,
            "Non-blocking status check for spawned sub-agents (`running`, \
             `ending`, `kept`, `done`, `failed`, `stopped`, `retained`, or \
             `unknown`). Omit `run_ids` to poll all known sub-agents. Does not \
             take ownership; pair with reading `.heiko/crew/<id>/context.md`, \
             `tools.steer_subagent`, `tools.resume_subagent`, \
             `tools.stop_subagent`, and `tools.await_subagents`.",
            json!({
                "type": "object",
                "properties": {
                    "run_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of sub-agent run IDs to poll; omits to poll all tracked sub-agents."
                    }
                },
                "additionalProperties": false
            }),
        )
    }

    /// `steer_subagent`.
    pub(crate) fn steer() -> Self {
        Self::nested(
            STEER_SUBAGENT,
            "Send a live steering instruction to a currently running sub-agent \
             owned by this parent run without restarting it. Returns `{ \
             run_id, steered }` on success, or errors if unknown, owned by \
             another parent, or already finished (use `resume_subagent` \
             instead).",
            json!({
                "type": "object",
                "properties": {
                    "run_id": {
                        "type": "string",
                        "description": "Running sub-agent run ID returned by `tools.spawn`."
                    },
                    "message": {
                        "type": "string",
                        "description": "Steering instruction to inject into the sub-agent's active run."
                    }
                },
                "required": ["run_id", "message"],
                "additionalProperties": false
            }),
        )
    }

    /// `resume_subagent`.
    pub(crate) fn resume() -> Self {
        Self::nested(
            RESUME_SUBAGENT,
            "Continue a finished or stopped sub-agent owned by this parent run \
             with a follow-up message, resuming its existing conversation and \
             workspace. Returns `{ run_id, resumed, land, crew_mirror }` on \
             success, or errors if unknown, owned by another parent, or still \
             running (use `steer_subagent` instead).",
            json!({
                "type": "object",
                "properties": {
                    "run_id": {
                        "type": "string",
                        "description": "Finished or stopped sub-agent run ID returned by `tools.spawn`."
                    },
                    "message": {
                        "type": "string",
                        "description": "Follow-up task or instruction to continue the sub-agent's conversation."
                    }
                },
                "required": ["run_id", "message"],
                "additionalProperties": false
            }),
        )
    }

    /// `stop_subagent`.
    pub(crate) fn stop() -> Self {
        Self::nested(
            STOP_SUBAGENT,
            "Stop a running sub-agent early and drop its uncommitted work. \
             Returns `{ run_id, stopped }`. Use to prune doomed branches \
             early.",
            json!({
                "type": "object",
                "properties": {
                    "run_id": {
                        "type": "string",
                        "description": "Sub-agent run ID returned by `tools.spawn`."
                    }
                },
                "required": ["run_id"],
                "additionalProperties": false
            }),
        )
    }
}

/// What a call to a tool does.
#[async_trait]
pub trait Action: Send + Sync + 'static {
    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError>;
}

/// A tool of this crate: its [`Declaration`], and the [`Action`] its
/// calls run.
pub struct SubAgentTool<A> {
    pub(crate) declared: Declaration,
    pub(crate) action: A,
}

#[async_trait]
impl<A: Action> AgentTool for SubAgentTool<A> {
    fn name(&self) -> &str {
        self.declared.name
    }

    fn description(&self) -> &str {
        &self.declared.description
    }

    fn parameters(&self) -> &Value {
        &self.declared.parameters
    }

    fn execution_mode(&self) -> ExecutionMode {
        self.declared.execution_mode
    }

    fn exposure(&self) -> Exposure {
        self.declared.exposure
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        self.action.call(args, ctx).await
    }
}

/// The argument `key` of a call, which must be a string with something
/// in it.
fn required<'a>(args: &'a Value, key: &str) -> Result<&'a str, ToolError> {
    args[key]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            ToolError::from(format!("{key} must be a non-empty string"))
        })
}

/// What becomes of a sub-agent's commits when it finishes, as its caller
/// is told.
fn lands(land: bool) -> &'static str {
    if land {
        "its commits land on yours"
    } else {
        "heiko reports its commits, kept beside yours"
    }
}

/// The `spawn` tool's arguments, with `models` as the ones a call may
/// pick, `notes` the VCS's words, and `policy` the wording/limit config.
fn spawn_parameters(
    notes: &SpawnNotes,
    models: &[String],
    policy: &SubAgentConfig,
) -> Value {
    let efforts: Vec<&str> = ReasoningEffort::ALL
        .iter()
        .map(|effort| effort.as_str())
        .collect();
    json!({
        "type": "object",
        "properties": {
            "title": {
                "type": "string",
                "description": policy.title_description,
            },
            "task": {
                "type": "string",
                "description": policy.task_description,
            },
            "fresh": {
                "type": "boolean",
                "description": policy.fresh_description,
            },
            "land": {
                "type": "boolean",
                "description": policy.land_description(notes),
            },
            "model": {
                "type": "string",
                "enum": models,
                "description": policy.model_description,
            },
            "effort": {
                "type": "string",
                "enum": efforts,
                "description": policy.effort_description,
            },
        },
        "required": ["task"],
        "additionalProperties": false,
    })
}

/// A workspace name for a sub-agent of `parent`: its caller's name and
/// twelve random hex digits, so no process takes over a workspace an
/// earlier one left behind.
fn child_name(parent: &str) -> String {
    // A v7 uuid ends in random bits; its start is the time.
    let id = uuid::Uuid::now_v7().simple().to_string();
    format!("{parent}-sub-{}", &id[20..])
}

/// Starts a sub-agent working on the caller's code. Build one per run,
/// on that run's workspace and the caller's [`SubAgents`].
pub type Spawn = SubAgentTool<SpawnAction>;

pub struct SpawnAction {
    parent: Arc<dyn RunWorkspace>,
    agents: SubAgents,
    child: ChildAgent,
    max_running: usize,
}

impl Spawn {
    /// `notes` are the VCS's words for its description, and `models` the
    /// ids a call may pick a model from, with default [`SubAgentConfig`].
    pub fn new(
        parent: Arc<dyn RunWorkspace>,
        agents: SubAgents,
        notes: &SpawnNotes,
        models: &[String],
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_policy(
            parent,
            agents,
            notes,
            models,
            &SubAgentConfig::default(),
            child,
        )
    }

    /// Build `spawn` with explicit [`SubAgentConfig`] from `heiko.sub-agent-policy`.
    pub fn with_policy(
        parent: Arc<dyn RunWorkspace>,
        agents: SubAgents,
        notes: &SpawnNotes,
        models: &[String],
        policy: &SubAgentConfig,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            declared: Declaration::spawn(notes, models, policy),
            action: SpawnAction {
                parent,
                agents,
                child: Arc::new(child),
                max_running: policy.effective_max_running(),
            },
        }
    }
}

#[async_trait]
impl Action for SpawnAction {
    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let title = args["title"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let task = args["task"].as_str().unwrap_or_default().to_owned();
        let fresh = args["fresh"].as_bool().unwrap_or(false);
        let land = args["land"].as_bool().unwrap_or(true);
        let asked = ChildModel {
            model: args["model"].as_str().map(str::to_owned),
            effort: args["effort"].as_str().and_then(ReasoningEffort::parse),
        };
        // The caller's committed work, as the sub-agent's base. The
        // model makes the commits (ADR 0014): with work not committed,
        // the sub-agent could not see it, so the VCS refuses.
        let child = self
            .parent
            .fork_child(child_name(self.parent.name()))
            .await?;
        let Some(slot) = self.agents.slot() else {
            return Err(format!(
                "{} sub-agents are running already, the most at \
                 once: end your turn, and spawn again when heiko reports one.",
                self.max_running
            )
            .into());
        };
        let agent = (self.child)(child.workspace.clone(), &asked).await?;
        let tool = agent.as_tool(SPAWN, "");
        let tool = if fresh { tool } else { tool.forking() };
        let run = tool
            .spawn(task.clone(), &ctx)
            .map_err(|error| ToolError::from(error.to_string()))?;
        let id = run.id();
        self.agents.follow(
            ctx.run.clone(),
            run,
            title,
            task,
            child.workspace,
            child.base,
            land,
            asked,
            slot,
        );
        let lands = lands(land);
        let crew_mirror = format!(".heiko/crew/{id}/context.md");
        Ok(ToolOutput {
            details: Some(json!({ "run": id.0.as_ref() })),
            structured: Some(json!({
                "run_id": id.0.as_ref(),
                "land": land,
                "crew_mirror": crew_mirror,
            })),
            ..ToolOutput::text(format!(
                "Sub-agent {id} started. It works on its own: when it \
                 finishes, {lands} and heiko starts a turn of yours with what \
                 it did. Spawn the other tasks that can start now, then end \
                 your turn (or await them inside codemode with \
                 `tools.await_subagents`)."
            ))
        })
    }
}

/// Programmatically awaits spawned sub-agents from inside `codemode`.
pub type AwaitSubAgents = SubAgentTool<AwaitAction>;

pub struct AwaitAction {
    agents: SubAgents,
}

impl AwaitSubAgents {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            declared: Declaration::await_subagents(),
            action: AwaitAction { agents },
        }
    }
}

fn crew_mirror_path(run_id: &str) -> String {
    format!(".heiko/crew/{run_id}/context.md")
}

fn ending_result_json(
    agents: &SubAgents,
    run_id: &RunId,
    ending: Ending,
) -> Value {
    let crew_mirror = crew_mirror_path(&run_id.0);
    match ending {
        Ending::Kept {
            text,
            limit,
            changes,
        } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "kept",
                "text": text,
                "changes": changes,
                "limit": limit.map(|l| l.name()),
                "error": Value::Null,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Done { text, limit } => json!({
            "run_id": run_id.0.as_ref(),
            "status": "done",
            "text": text,
            "changes": Vec::<String>::new(),
            "limit": limit.map(|l| l.name()),
            "error": Value::Null,
            "will_land": true,
            "crew_mirror": crew_mirror,
        }),
        Ending::Failed { error } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "failed",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": error,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Stopped => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "stopped",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": Value::Null,
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
        Ending::Retained { error, workspace } => {
            let _ = agents.take(run_id);
            json!({
                "run_id": run_id.0.as_ref(),
                "status": "retained",
                "text": "",
                "changes": Vec::<String>::new(),
                "limit": Value::Null,
                "error": format!(
                    "{error} (workspace retained at {})",
                    workspace.display()
                ),
                "will_land": false,
                "crew_mirror": crew_mirror,
            })
        }
    }
}

#[async_trait]
impl Action for AwaitAction {
    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let Some(raw_ids) = args["run_ids"].as_array() else {
            return Err("run_ids must be a non-empty array of strings".into());
        };
        let run_ids: Vec<RunId> = raw_ids
            .iter()
            .filter_map(|v| v.as_str().map(str::trim))
            .filter(|s| !s.is_empty())
            .map(|s| RunId(s.into()))
            .collect();
        if run_ids.is_empty() {
            return Err(
                "run_ids must contain at least one sub-agent run id".into()
            );
        }
        let deadline = args["timeout_ms"]
            .as_u64()
            .filter(|&ms| ms > 0)
            .map(|ms| tokio::time::Instant::now() + Duration::from_millis(ms));

        let waits = run_ids.iter().map(|id| {
            let agents = self.agents.clone();
            let cancel = ctx.cancel.clone();
            let id = id.clone();
            async move {
                let outcome = match deadline {
                    Some(until) => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(ToolError::from("cancelled while awaiting sub-agents")),
                        ended = agents.ended(&id) => Ok(Some(ended)),
                        _ = tokio::time::sleep_until(until) => Ok(None),
                    },
                    None => tokio::select! {
                        biased;
                        _ = cancel.cancelled() => Err(ToolError::from("cancelled while awaiting sub-agents")),
                        ended = agents.ended(&id) => Ok(Some(ended)),
                    },
                }?;
                let entry = match outcome {
                    None => json!({
                        "run_id": id.0.as_ref(),
                        "status": "timeout",
                        "text": "",
                        "changes": Vec::<String>::new(),
                        "limit": Value::Null,
                        "error": Value::Null,
                        "will_land": false,
                        "crew_mirror": crew_mirror_path(&id.0),
                    }),
                    Some(None) => json!({
                        "run_id": id.0.as_ref(),
                        "status": "unknown",
                        "text": "",
                        "changes": Vec::<String>::new(),
                        "limit": Value::Null,
                        "error": "unknown sub-agent run id",
                        "will_land": false,
                        "crew_mirror": crew_mirror_path(&id.0),
                    }),
                    Some(Some(ending)) => ending_result_json(&agents, &id, ending),
                };
                Ok::<Value, ToolError>(entry)
            }
        });

        let results: Vec<Value> = join_all(waits)
            .await
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        let body = json!({ "results": results });
        let summary = format!(
            "Awaited {} sub-agent(s).",
            body["results"].as_array().map_or(0, Vec::len)
        );
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(summary)
        })
    }
}

fn poll_entry_json(agents: &SubAgents, run_id: &RunId) -> Value {
    let crew_mirror = crew_mirror_path(&run_id.0);
    let title = agents.title(run_id);
    let Some(state) = agents.state(run_id) else {
        return json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "unknown",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        });
    };
    let taken = matches!(state, State::Taken { .. });
    match state {
        State::Reading { .. } => json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "running",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        }),
        State::Ending { .. } | State::Checking { .. } => json!({
            "run_id": run_id.0.as_ref(),
            "title": title,
            "status": "ending",
            "taken": false,
            "will_land": false,
            "crew_mirror": crew_mirror,
        }),
        State::Ended { ending, .. } | State::Taken { ending, .. } => {
            match ending {
                Ending::Kept {
                    text,
                    limit,
                    changes,
                } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "kept",
                    "text": text,
                    "changes": changes,
                    "limit": limit.map(|l| l.name()),
                    "error": Value::Null,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Done { text, limit } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "done",
                    "text": text,
                    "changes": Vec::<String>::new(),
                    "limit": limit.map(|l| l.name()),
                    "error": Value::Null,
                    "will_land": true,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Failed { error } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "failed",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": error,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Stopped => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "stopped",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": Value::Null,
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
                Ending::Retained { error, workspace } => json!({
                    "run_id": run_id.0.as_ref(),
                    "title": title,
                    "status": "retained",
                    "text": "",
                    "changes": Vec::<String>::new(),
                    "limit": Value::Null,
                    "error": format!(
                        "{error} (workspace retained at {})",
                        workspace.display()
                    ),
                    "will_land": false,
                    "taken": taken,
                    "crew_mirror": crew_mirror,
                }),
            }
        }
    }
}

/// Non-blocking sub-agent status polling for `codemode` supervisor loops.
pub type PollSubAgents = SubAgentTool<PollAction>;

pub struct PollAction {
    agents: SubAgents,
}

impl PollSubAgents {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            declared: Declaration::poll(),
            action: PollAction { agents },
        }
    }
}

#[async_trait]
impl Action for PollAction {
    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_ids: Vec<RunId> = match args.get("run_ids") {
            Some(Value::Array(items)) => items
                .iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(|s| RunId(s.into()))
                .collect(),
            Some(Value::Null) | None => self.agents.with(|children| {
                children.iter().map(|c| c.run.clone()).collect()
            }),
            Some(_) => {
                return Err("run_ids must be an array of strings".into());
            }
        };
        let results: Vec<Value> = run_ids
            .iter()
            .map(|id| poll_entry_json(&self.agents, id))
            .collect();
        let running = results
            .iter()
            .filter(|r| {
                matches!(r["status"].as_str(), Some("running" | "ending"))
            })
            .count();
        let body = json!({
            "results": results,
            "running": running,
        });
        let summary = format!(
            "Polled {} sub-agent(s) ({running} running).",
            run_ids.len()
        );
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(summary)
        })
    }
}

/// Mid-flight steering for a running sub-agent inside `codemode`.
pub type SteerSubAgent = SubAgentTool<SteerAction>;

pub struct SteerAction {
    agents: SubAgents,
}

impl SteerSubAgent {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            declared: Declaration::steer(),
            action: SteerAction { agents },
        }
    }
}

#[async_trait]
impl Action for SteerAction {
    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = required(&args, "run_id")?;
        let message = required(&args, "message")?;
        let id = RunId(run_id.into());
        self.agents
            .steer_child(&ctx.run, &id, message)
            .map_err(|err| err.into_tool_error(run_id))?;
        let body = json!({
            "run_id": run_id,
            "steered": true,
        });
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(format!("Steered sub-agent {run_id}."))
        })
    }
}

/// Continues a finished or stopped sub-agent owned by the calling parent run
/// with a follow-up prompt, inside `codemode`.
pub type ResumeSubAgent = SubAgentTool<ResumeAction>;

pub struct ResumeAction {
    agents: SubAgents,
    child: ChildAgent,
    max_running: usize,
}

impl ResumeSubAgent {
    pub fn new(
        agents: SubAgents,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self::with_policy(agents, &SubAgentConfig::default(), child)
    }

    pub fn with_policy(
        agents: SubAgents,
        policy: &SubAgentConfig,
        child: impl Fn(Arc<dyn RunWorkspace>, &ChildModel) -> ChildFuture
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            declared: Declaration::resume(),
            action: ResumeAction {
                agents,
                child: Arc::new(child),
                max_running: policy.effective_max_running(),
            },
        }
    }
}

#[async_trait]
impl Action for ResumeAction {
    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = required(&args, "run_id")?;
        let message = required(&args, "message")?;
        let id = RunId(run_id.into());
        let resume_ctx = self
            .agents
            .prepare_resume(&ctx.run, &id)
            .map_err(|err| err.into_tool_error(run_id))?;
        let Some(slot) = self.agents.slot() else {
            return Err(format!(
                "{} sub-agents are running already, the most at \
                 once: wait for one to finish before resuming `{run_id}`.",
                self.max_running
            )
            .into());
        };
        let agent =
            (self.child)(resume_ctx.workspace.clone(), &resume_ctx.model)
                .await?;
        let run = agent
            .as_tool(RESUME_SUBAGENT, "")
            .resume(&id, message.to_owned(), &ctx)
            .map_err(|error| ToolError::from(error.to_string()))?;
        let land = resume_ctx.land;
        self.agents
            .follow_resumed(&ctx.run, run, resume_ctx, slot)
            .map_err(|err| err.into_tool_error(run_id))?;
        let crew_mirror = crew_mirror_path(run_id);
        let lands = lands(land);
        Ok(ToolOutput {
            details: Some(json!({ "run": run_id })),
            structured: Some(json!({
                "run_id": run_id,
                "resumed": true,
                "land": land,
                "crew_mirror": crew_mirror,
            })),
            ..ToolOutput::text(format!(
                "Resumed sub-agent {run_id}. When it finishes, {lands} and \
                 heiko reports its updated result."
            ))
        })
    }
}

/// Early cancellation for a running sub-agent inside `codemode`.
pub type StopSubAgent = SubAgentTool<StopAction>;

pub struct StopAction {
    agents: SubAgents,
}

impl StopSubAgent {
    pub fn new(agents: SubAgents) -> Self {
        Self {
            declared: Declaration::stop(),
            action: StopAction { agents },
        }
    }
}

#[async_trait]
impl Action for StopAction {
    async fn call(
        &self,
        args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let run_id = required(&args, "run_id")?;
        let id = RunId(run_id.into());
        let stopped = self.agents.stop(&id);
        let body = json!({
            "run_id": run_id,
            "stopped": stopped,
        });
        let text = if stopped {
            format!("Stopped sub-agent {run_id}.")
        } else {
            format!("Sub-agent {run_id} was not running or already checking.")
        };
        Ok(ToolOutput {
            structured: Some(body),
            ..ToolOutput::text(text)
        })
    }
}

/// A tool a run declares and cannot use: every call fails with the
/// refusal. The run declares it as the working tool on the other side
/// does (the main chat's for a sub-agent, a sub-agent's for the main
/// chat).
pub type RefusingTool = SubAgentTool<Refuse>;

/// Fails every call with what it holds.
pub struct Refuse(String);

#[async_trait]
impl Action for Refuse {
    async fn call(
        &self,
        _args: Value,
        _ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        Err(self.0.clone().into())
    }
}

impl RefusingTool {
    pub(crate) fn refusing(
        declared: Declaration,
        refusal: impl Into<String>,
    ) -> Self {
        Self {
            declared,
            action: Refuse(refusal.into()),
        }
    }

    /// `spawn` on a sub-agent: runs nest one level (ADR 0016), so it
    /// fails with the policy's `only_main_spawns`, as the sub-agent's
    /// other tools here do. `notes` and `models` are those the main
    /// chat's `spawn` has.
    pub fn spawn(
        notes: &SpawnNotes,
        models: &[String],
        policy: &SubAgentConfig,
    ) -> Self {
        Self::refusing(
            Declaration::spawn(notes, models, policy),
            &policy.only_main_spawns,
        )
    }

    /// `await_subagents` on a sub-agent.
    pub fn await_subagents(policy: &SubAgentConfig) -> Self {
        Self::refusing(
            Declaration::await_subagents(),
            &policy.only_main_spawns,
        )
    }

    /// `poll_subagents` on a sub-agent.
    pub fn poll(policy: &SubAgentConfig) -> Self {
        Self::refusing(Declaration::poll(), &policy.only_main_spawns)
    }

    /// `steer_subagent` on a sub-agent.
    pub fn steer(policy: &SubAgentConfig) -> Self {
        Self::refusing(Declaration::steer(), &policy.only_main_spawns)
    }

    /// `stop_subagent` on a sub-agent.
    pub fn stop(policy: &SubAgentConfig) -> Self {
        Self::refusing(Declaration::stop(), &policy.only_main_spawns)
    }

    /// `resume_subagent` on a sub-agent.
    pub fn resume(policy: &SubAgentConfig) -> Self {
        Self::refusing(Declaration::resume(), &policy.only_main_spawns)
    }
}

#[cfg(test)]
mod tests {
    use std::{path::PathBuf, sync::Mutex};

    use heiko_agent::agent::Agent;

    use super::*;
    use crate::{
        Event,
        tests::{ctx_for, insert_child},
    };

    #[test]
    fn spawn_and_refusing_spawn_are_direct() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let notes = SpawnNotes {
            commit_first: "commit first".into(),
            kept: "kept".into(),
        };
        let refused =
            RefusingTool::spawn(&notes, &[], &SubAgentConfig::default());
        assert_eq!(refused.name(), SPAWN);
        assert_eq!(refused.execution_mode(), ExecutionMode::Grouped);
        assert_eq!(refused.exposure(), Exposure::Direct);
    }

    #[test]
    fn await_subagents_and_refusing_counterpart_match_schema_and_exposure() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let await_tool = AwaitSubAgents::new(agents);
        let refused =
            RefusingTool::await_subagents(&SubAgentConfig::default());
        assert_eq!(await_tool.name(), refused.name());
        assert_eq!(await_tool.description(), refused.description());
        assert_eq!(await_tool.parameters(), refused.parameters());
        assert_eq!(await_tool.exposure(), Exposure::Nested);
        assert_eq!(refused.exposure(), Exposure::Nested);
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn await_subagents_takes_kept_and_failed_but_leaves_done_for_landing()
    {
        let agents = SubAgents::default();
        let kept_id = insert_child(&agents, "sub-kept");
        let done_id = insert_child(&agents, "sub-done");
        let failed_id = insert_child(&agents, "sub-fail");

        let settle_as = |id: &RunId, ending: Ending| {
            agents.tell(id, &Event::Outcome);
            agents.tell(id, &Event::Settled(ending, None));
            agents.0.changed.send_modify(|n| *n += 1);
        };
        settle_as(
            &kept_id,
            Ending::Kept {
                text: "winner".into(),
                limit: None,
                changes: vec!["kabc123".into()],
            },
        );
        settle_as(
            &done_id,
            Ending::Done {
                text: "land me".into(),
                limit: None,
            },
        );
        settle_as(
            &failed_id,
            Ending::Failed {
                error: "boom".into(),
            },
        );

        let tool = AwaitSubAgents::new(agents.clone());
        let out = tool
            .call(
                json!({ "run_ids": ["sub-kept", "sub-done", "sub-fail", "missing"] }),
                ToolCtx::detached(),
            )
            .await
            .expect("await_subagents succeeds");
        let results = out
            .structured
            .expect("structured output")
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .expect("results array");
        assert_eq!(results.len(), 4);

        assert_eq!(results[0]["run_id"], "sub-kept");
        assert_eq!(results[0]["status"], "kept");
        assert_eq!(results[0]["text"], "winner");
        assert_eq!(results[0]["changes"], json!(["kabc123"]));
        assert_eq!(results[0]["will_land"], false);
        assert_eq!(
            results[0]["crew_mirror"],
            ".heiko/crew/sub-kept/context.md"
        );
        assert_eq!(agents.taken(&kept_id), Some(true));

        assert_eq!(results[1]["run_id"], "sub-done");
        assert_eq!(results[1]["status"], "done");
        assert_eq!(results[1]["text"], "land me");
        assert_eq!(results[1]["will_land"], true);
        assert_eq!(agents.taken(&done_id), Some(false));

        assert_eq!(results[2]["run_id"], "sub-fail");
        assert_eq!(results[2]["status"], "failed");
        assert_eq!(results[2]["error"], "boom");
        assert_eq!(agents.taken(&failed_id), Some(true));

        assert_eq!(results[3]["run_id"], "missing");
        assert_eq!(results[3]["status"], "unknown");
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn await_subagents_respects_timeout_and_refusing_variant_errors() {
        let agents = SubAgents::default();
        let _slow = insert_child(&agents, "sub-slow");
        let tool = AwaitSubAgents::new(agents);
        let out = tool
            .call(
                json!({ "run_ids": ["sub-slow"], "timeout_ms": 15 }),
                ToolCtx::detached(),
            )
            .await
            .expect("timeout returns structured status");
        let results = out.structured.unwrap()["results"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(results[0]["status"], "timeout");

        let refused =
            RefusingTool::await_subagents(&SubAgentConfig::default());
        let err = refused
            .call(json!({ "run_ids": ["sub-slow"] }), ToolCtx::detached())
            .await
            .expect_err("sub-agent cannot await");
        assert!(!err.to_string().is_empty());
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn poll_steer_and_stop_subagents_work_and_match_refusing_schemas() {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let running_id = insert_child(&agents, "sub-run");
        let kept_id = insert_child(&agents, "sub-kept");
        agents.tell(&kept_id, &Event::Outcome);
        agents.tell(
            &kept_id,
            &Event::Settled(
                Ending::Kept {
                    text: "done".into(),
                    limit: None,
                    changes: vec!["k99".into()],
                },
                None,
            ),
        );

        let poll = PollSubAgents::new(agents.clone());
        let steer = SteerSubAgent::new(agents.clone());
        let stop = StopSubAgent::new(agents.clone());
        let policy = SubAgentConfig::default();

        for (live, refused) in [
            (
                &poll as &dyn AgentTool,
                RefusingTool::poll(&policy),
            ),
            (&steer, RefusingTool::steer(&policy)),
            (&stop, RefusingTool::stop(&policy)),
        ] {
            assert_eq!(live.name(), refused.name());
            assert_eq!(live.description(), refused.description());
            assert_eq!(live.parameters(), refused.parameters());
            assert_eq!(live.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(
                refused.call(json!({}), ToolCtx::detached()).await.is_err()
            );
        }

        // Poll all without taking ownership.
        let polled = poll
            .call(json!({}), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(polled["running"], 1);
        assert_eq!(polled["results"][0]["status"], "running");
        assert_eq!(polled["results"][1]["status"], "kept");
        assert_eq!(polled["results"][1]["taken"], false);
        assert_eq!(agents.taken(&kept_id), Some(false));

        // Steer running succeeds for owning parent; finished errors with
        // structured output hinting `resume_subagent`.
        let steered = steer
            .call(
                json!({ "run_id": "sub-run", "message": "focus on perf" }),
                ctx_for("parent-main"),
            )
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(steered["steered"], true);
        let not_steered_err = steer
            .call(
                json!({ "run_id": "sub-kept", "message": "too late" }),
                ctx_for("parent-main"),
            )
            .await
            .expect_err("steering finished child must error");
        assert!(
            not_steered_err.to_string().contains("resume_subagent"),
            "error should hint resume_subagent: {not_steered_err}"
        );
        match not_steered_err {
            ToolError::Output(out) => {
                let body = out.structured.expect("structured error body");
                assert_eq!(body["steered"], false);
                assert_eq!(body["error_code"], "already_finished");
            }
            other => panic!("expected ToolError::Output, got {other:?}"),
        }

        // Stop running succeeds; second stop on checking/ended returns false.
        let stopped = stop
            .call(json!({ "run_id": "sub-run" }), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(stopped["stopped"], true);
        agents.tell(&running_id, &Event::Outcome);
        let stopped_again = stop
            .call(json!({ "run_id": "sub-run" }), ToolCtx::detached())
            .await
            .unwrap()
            .structured
            .unwrap();
        assert_eq!(stopped_again["stopped"], false);
    }

    struct FakeWorkspace {
        name: String,
    }

    impl FakeWorkspace {
        fn new(name: impl Into<String>) -> Arc<Self> {
            Arc::new(Self { name: name.into() })
        }
    }

    type TestHostFuture<'a, T> =
        std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

    impl RunWorkspace for FakeWorkspace {
        fn name(&self) -> &str {
            &self.name
        }

        fn dir(&self) -> PathBuf {
            PathBuf::from(format!("/tmp/fake-ws-{}", self.name))
        }

        fn turns(&self) -> heiko_ui_plugin::host::TurnHooks {
            heiko_ui_plugin::host::TurnHooks::default()
        }

        fn agent_plugins(&self) -> Vec<Box<dyn heiko_agent::plugin::Plugin>> {
            Vec::new()
        }

        fn enter<'a>(
            &'a self,
            _repo: &'a str,
            _name: &'a str,
            _other: Arc<dyn RunWorkspace>,
        ) -> TestHostFuture<'a, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn conflicts(&self) -> TestHostFuture<'_, anyhow::Result<Vec<String>>> {
            Box::pin(async { Ok(Vec::new()) })
        }

        fn fork_child(
            &self,
            name: String,
        ) -> TestHostFuture<
            '_,
            Result<heiko_ui_plugin::vcs::ChildWorkspace, String>,
        > {
            Box::pin(async move {
                Ok(heiko_ui_plugin::vcs::ChildWorkspace {
                    workspace: FakeWorkspace::new(name),
                    base: "base0000".to_owned(),
                })
            })
        }

        fn unlandable(&self) -> TestHostFuture<'_, Option<String>> {
            Box::pin(async { None })
        }

        fn keep_work<'a>(
            &'a self,
            _run: &'a RunId,
            _base: &'a str,
        ) -> TestHostFuture<'a, anyhow::Result<Vec<String>>> {
            Box::pin(async { Ok(vec!["k1".to_owned()]) })
        }

        fn drop_work<'a>(
            &'a self,
            _run: &'a RunId,
            _base: &'a str,
        ) -> TestHostFuture<'a, anyhow::Result<()>> {
            Box::pin(async { Ok(()) })
        }
    }

    #[derive(Clone)]
    enum MockReply {
        Text(String),
        ToolCall {
            id: String,
            name: String,
            args: Value,
        },
    }

    #[derive(Clone)]
    struct MockLlm {
        replies: Arc<Mutex<std::collections::VecDeque<MockReply>>>,
        seen: Arc<Mutex<Vec<Vec<heiko_ai::message::Message>>>>,
    }

    impl MockLlm {
        fn new(replies: Vec<MockReply>) -> Self {
            Self {
                replies: Arc::new(Mutex::new(replies.into())),
                seen: Arc::new(Mutex::new(Vec::new())),
            }
        }
    }

    struct MockSession {
        settings: heiko_ai::llm::Settings,
        replies: Arc<Mutex<std::collections::VecDeque<MockReply>>>,
        seen: Arc<Mutex<Vec<Vec<heiko_ai::message::Message>>>>,
    }

    impl heiko_ai::llm::Llm for MockLlm {
        fn open(
            &self,
            settings: heiko_ai::llm::Settings,
        ) -> futures_util::future::BoxFuture<
            'static,
            Result<Box<dyn heiko_ai::llm::LlmSession>, heiko_ai::llm::LlmError>,
        > {
            let replies = self.replies.clone();
            let seen = self.seen.clone();
            Box::pin(async move {
                Ok(Box::new(MockSession {
                    settings,
                    replies,
                    seen,
                }) as Box<dyn heiko_ai::llm::LlmSession>)
            })
        }
    }

    impl heiko_ai::llm::LlmSession for MockSession {
        fn settings(&self) -> &heiko_ai::llm::Settings {
            &self.settings
        }

        fn set_reasoning(&mut self, _effort: Option<ReasoningEffort>) {}

        fn respond(
            &mut self,
            transcript: &[heiko_ai::message::Message],
            timestamp: heiko_ai::message::Timestamp,
        ) -> heiko_ai::llm::EventStream {
            use heiko_ai::{
                event::{AssistantEvent, DoneReason},
                message::{TextContent, ToolCall, Usage},
            };
            self.seen
                .lock()
                .expect("not poisoned")
                .push(transcript.to_vec());
            let reply = self
                .replies
                .lock()
                .expect("not poisoned")
                .pop_front()
                .unwrap_or_else(|| MockReply::Text("ok".to_owned()));
            let model = self.settings.model.clone();
            let events = match reply {
                MockReply::Text(text) => vec![
                    AssistantEvent::Start {
                        model,
                        response_id: None,
                        timestamp,
                    },
                    AssistantEvent::TextStart { index: 0 },
                    AssistantEvent::TextDelta {
                        index: 0,
                        delta: text.clone(),
                    },
                    AssistantEvent::TextEnd {
                        index: 0,
                        content: TextContent {
                            text,
                            text_signature: None,
                        },
                    },
                    AssistantEvent::Done {
                        reason: DoneReason::Stop,
                        usage: Usage::default(),
                        response_id: None,
                    },
                ],
                MockReply::ToolCall { id, name, args } => vec![
                    AssistantEvent::Start {
                        model,
                        response_id: None,
                        timestamp,
                    },
                    AssistantEvent::ToolCallStart {
                        index: 0,
                        id: id.clone(),
                        name: name.clone(),
                    },
                    AssistantEvent::ToolCallEnd {
                        index: 0,
                        tool_call: ToolCall {
                            id,
                            name,
                            arguments: args
                                .as_object()
                                .cloned()
                                .unwrap_or_default(),
                            arguments_error: None,
                        },
                    },
                    AssistantEvent::Done {
                        reason: DoneReason::ToolUse,
                        usage: Usage::default(),
                        response_id: None,
                    },
                ],
            };
            Box::pin(futures_util::stream::iter(events))
        }
    }

    struct GateTool {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        parameters: Value,
    }

    #[async_trait]
    impl AgentTool for GateTool {
        fn name(&self) -> &str {
            "gate"
        }

        fn description(&self) -> &str {
            "Wait until test releases the gate."
        }

        fn parameters(&self) -> &Value {
            &self.parameters
        }

        async fn call(
            &self,
            _args: Value,
            _ctx: ToolCtx,
        ) -> Result<ToolOutput, ToolError> {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(ToolOutput::text("gate released"))
        }
    }

    type DriveFuture = std::pin::Pin<
        Box<
            dyn std::future::Future<Output = Result<ToolOutput, ToolError>>
                + Send,
        >,
    >;
    type DriveAction = Arc<dyn Fn(ToolCtx) -> DriveFuture + Send + Sync>;

    struct DriveSubAgentsTool {
        action: DriveAction,
        parameters: Value,
    }

    #[async_trait]
    impl AgentTool for DriveSubAgentsTool {
        fn name(&self) -> &str {
            "drive"
        }

        fn description(&self) -> &str {
            "Run test assertions with a real parent ToolCtx."
        }

        fn parameters(&self) -> &Value {
            &self.parameters
        }

        async fn call(
            &self,
            _args: Value,
            ctx: ToolCtx,
        ) -> Result<ToolOutput, ToolError> {
            (self.action)(ctx).await
        }
    }

    /// What a tool that takes no arguments declares.
    fn no_arguments() -> Value {
        json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false
        })
    }

    /// The `error_code` of a refusal a tool gave as output.
    fn error_code(error: ToolError) -> String {
        match error {
            ToolError::Output(out) => out.structured.unwrap()["error_code"]
                .as_str()
                .expect("an error code")
                .to_owned(),
            other => panic!("unexpected error: {other:?}"),
        }
    }

    /// Builds sub-agents on `llm` with a `gate` tool that says it was
    /// `entered` and waits for `release`, and notes the workspace each
    /// is built on in `workspaces`.
    fn gated_child(
        llm: MockLlm,
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        workspaces: Arc<Mutex<Vec<String>>>,
    ) -> ChildAgent {
        Arc::new(move |ws, _model| {
            workspaces
                .lock()
                .expect("not poisoned")
                .push(ws.name().to_owned());
            let llm = llm.clone();
            let entered = entered.clone();
            let release = release.clone();
            Box::pin(async move {
                Ok(Agent::new(llm).model("test-model").tool(GateTool {
                    entered,
                    release,
                    parameters: no_arguments(),
                }))
            })
        })
    }

    /// `spawn` on a fake workspace, building its sub-agents with `child`.
    fn spawn_on_fake(agents: &SubAgents, child: &ChildAgent) -> Spawn {
        let notes = SpawnNotes {
            commit_first: "commit".into(),
            kept: "kept".into(),
        };
        let child = child.clone();
        Spawn::new(
            FakeWorkspace::new("parent-ws"),
            agents.clone(),
            &notes,
            &[],
            move |ws, m| child(ws, m),
        )
    }

    /// Runs a parent on `prompt` whose model calls `drive` once and then
    /// answers.
    async fn run_parent_calling(drive: DriveSubAgentsTool, prompt: &str) {
        let store = heiko_store_sqlite::memory().await.unwrap();
        let parent_llm = MockLlm::new(vec![
            MockReply::ToolCall {
                id: "tc-drive".into(),
                name: "drive".into(),
                args: json!({}),
            },
            MockReply::Text("parent done".into()),
        ]);
        let parent = Agent::new(parent_llm).model("test-model").tool(drive);
        parent
            .start(prompt, &store)
            .outcome()
            .await
            .expect("parent completes");
    }

    fn user_messages_in(
        transcript: &[heiko_ai::message::Message],
    ) -> Vec<String> {
        transcript
            .iter()
            .filter_map(|m| match m {
                heiko_ai::message::Message::User(u) => match &u.content {
                    heiko_ai::message::UserContent::Text(t) => Some(t.clone()),
                    heiko_ai::message::UserContent::Blocks(blocks) => {
                        Some(heiko_ai::message::text_of(blocks))
                    }
                },
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn steer_and_resume_refusing_counterparts_match_schema_and_exposure()
    {
        use heiko_agent::tool::{AgentTool as _, Exposure};
        let agents = SubAgents::default();
        let policy = SubAgentConfig::default();

        let steer = SteerSubAgent::new(agents.clone());
        let refused = RefusingTool::steer(&policy);
        {
            assert_eq!(steer.name(), STEER_SUBAGENT);
            assert_eq!(steer.name(), refused.name());
            assert_eq!(steer.description(), refused.description());
            assert_eq!(steer.parameters(), refused.parameters());
            assert_eq!(steer.execution_mode(), refused.execution_mode());
            assert_eq!(steer.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(refused.call(json!({}), ctx_for("child-1")).await.is_err());
        }

        let resume =
            ResumeSubAgent::with_policy(agents, &policy, |_ws, _model| {
                Box::pin(async {
                    Err(ToolError::from("unused in schema test"))
                })
            });
        let refused = RefusingTool::resume(&policy);
        {
            assert_eq!(resume.name(), RESUME_SUBAGENT);
            assert_eq!(resume.name(), refused.name());
            assert_eq!(resume.description(), refused.description());
            assert_eq!(resume.parameters(), refused.parameters());
            assert_eq!(resume.execution_mode(), refused.execution_mode());
            assert_eq!(resume.exposure(), Exposure::Nested);
            assert_eq!(refused.exposure(), Exposure::Nested);
            assert!(refused.call(json!({}), ctx_for("child-1")).await.is_err());
        }
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn steer_subagent_enforces_ownership_and_delivers_live_message() {
        let agents = SubAgents::default();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let child_llm = MockLlm::new(vec![
            MockReply::ToolCall {
                id: "tc-gate".into(),
                name: "gate".into(),
                args: json!({}),
            },
            MockReply::Text("steered final answer".into()),
        ]);
        let child_seen = child_llm.seen.clone();

        let child_factory = gated_child(
            child_llm,
            entered.clone(),
            release.clone(),
            Arc::default(),
        );

        let spawn_tool = Arc::new(spawn_on_fake(&agents, &child_factory));
        let steer_tool = Arc::new(SteerSubAgent::new(agents.clone()));

        let drive_agents = agents.clone();
        let drive = DriveSubAgentsTool {
            parameters: no_arguments(),
            action: Arc::new(move |ctx| {
                let spawn_tool = spawn_tool.clone();
                let steer_tool = steer_tool.clone();
                let agents = drive_agents.clone();
                let entered = entered.clone();
                let release = release.clone();
                Box::pin(async move {
                    let spawned = spawn_tool
                        .call(
                            json!({
                                "task": "initial task",
                                "fresh": true,
                                "land": false,
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    let child_id =
                        spawned["run_id"].as_str().unwrap().to_owned();
                    let child_run = RunId(child_id.as_str().into());

                    // Wait until child is mid-run inside GateTool.
                    entered.notified().await;

                    // Unknown run_id is rejected.
                    let unknown_err = steer_tool
                        .call(
                            json!({ "run_id": "nonexistent", "message": "hi" }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("unknown run must error");
                    assert_eq!(error_code(unknown_err), "unknown_run");

                    // Cross-parent call is rejected.
                    let cross_err = steer_tool
                        .call(
                            json!({ "run_id": child_id, "message": "hijack" }),
                            ctx_for("other-parent"),
                        )
                        .await
                        .expect_err("cross-parent steer must error");
                    assert_eq!(error_code(cross_err), "not_owner");

                    // Owning parent steers running child.
                    let ok = steer_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "pivot to edge cases"
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    assert_eq!(ok["steered"], true);

                    // Release the gate and wait for child to finish.
                    release.notify_one();
                    let ending =
                        agents.ended(&child_run).await.expect("child settles");
                    assert!(matches!(ending, Ending::Kept { .. }));

                    // Steering after finish errors and hints `resume_subagent`.
                    let finished_err = steer_tool
                        .call(
                            json!({ "run_id": child_id, "message": "too late" }),
                            ctx,
                        )
                        .await
                        .expect_err("finished child must reject steer");
                    assert!(
                        finished_err.to_string().contains("resume_subagent"),
                        "should hint resume_subagent: {finished_err}"
                    );
                    assert_eq!(error_code(finished_err), "already_finished");

                    Ok(ToolOutput::text("done"))
                })
            }),
        };

        run_parent_calling(drive, "run test").await;

        let seen = child_seen.lock().expect("not poisoned");
        assert_eq!(seen.len(), 2, "child should have 2 LLM turns");
        let turn2_users = user_messages_in(&seen[1]);
        assert!(
            turn2_users
                .iter()
                .any(|m| m.contains("pivot to edge cases")),
            "steering message must arrive in child's transcript: {turn2_users:?}"
        );
    }

    #[tokio::test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    async fn resume_subagent_continues_completed_child_and_enforces_ownership_and_state()
     {
        let agents = SubAgents::default();
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());

        let child_llm = MockLlm::new(vec![
            // First run: pause on gate, then answer.
            MockReply::ToolCall {
                id: "tc-gate-1".into(),
                name: "gate".into(),
                args: json!({}),
            },
            MockReply::Text("first pass complete".into()),
            // Resumed run: answer follow-up.
            MockReply::Text("second pass complete".into()),
        ]);
        let child_seen = child_llm.seen.clone();
        let workspaces_seen: Arc<Mutex<Vec<String>>> = Arc::default();

        let child_factory = gated_child(
            child_llm,
            entered.clone(),
            release.clone(),
            workspaces_seen.clone(),
        );

        let spawn_tool = Arc::new(spawn_on_fake(&agents, &child_factory));
        let resume_factory = child_factory.clone();
        let resume_tool =
            Arc::new(ResumeSubAgent::new(agents.clone(), move |ws, m| {
                resume_factory(ws, m)
            }));

        let drive_agents = agents.clone();
        let drive = DriveSubAgentsTool {
            parameters: no_arguments(),
            action: Arc::new(move |ctx| {
                let spawn_tool = spawn_tool.clone();
                let resume_tool = resume_tool.clone();
                let agents = drive_agents.clone();
                let entered = entered.clone();
                let release = release.clone();
                Box::pin(async move {
                    let spawned = spawn_tool
                        .call(
                            json!({
                                "task": "implement feature alpha",
                                "fresh": true,
                                "land": false,
                            }),
                            ctx.clone(),
                        )
                        .await?
                        .structured
                        .unwrap();
                    let child_id =
                        spawned["run_id"].as_str().unwrap().to_owned();
                    let child_run = RunId(child_id.as_str().into());

                    // Wait until child is running inside GateTool.
                    entered.notified().await;

                    // Resuming a still-running child errors and hints `steer_subagent`.
                    let running_err = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "not yet"
                            }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("resuming running child must error");
                    assert!(
                        running_err.to_string().contains("steer_subagent"),
                        "should hint steer_subagent: {running_err}"
                    );
                    assert_eq!(error_code(running_err), "still_running");

                    // Release gate and wait for child to finish.
                    release.notify_one();
                    let first_ending = agents
                        .ended(&child_run)
                        .await
                        .expect("first run settles");
                    assert!(
                        matches!(
                            &first_ending,
                            Ending::Kept { text, .. } if text == "first pass complete"
                        ),
                        "unexpected first ending: {first_ending:?}"
                    );

                    // Unknown run_id is rejected.
                    let unknown_err = resume_tool
                        .call(
                            json!({
                                "run_id": "missing-child",
                                "message": "continue"
                            }),
                            ctx.clone(),
                        )
                        .await
                        .expect_err("unknown child must error");
                    assert_eq!(error_code(unknown_err), "unknown_run");

                    // Cross-parent resume is rejected.
                    let cross_err = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "hijack"
                            }),
                            ctx_for("other-parent"),
                        )
                        .await
                        .expect_err("cross-parent resume must error");
                    assert_eq!(error_code(cross_err), "not_owner");

                    // Owning parent resumes completed child on same run_id.
                    let resumed = resume_tool
                        .call(
                            json!({
                                "run_id": child_id,
                                "message": "now add error handling"
                            }),
                            ctx,
                        )
                        .await?
                        .structured
                        .unwrap();
                    assert_eq!(resumed["resumed"], true);
                    assert_eq!(resumed["run_id"], child_id);
                    assert_eq!(resumed["land"], false);

                    let second_ending = agents
                        .ended(&child_run)
                        .await
                        .expect("resumed run settles");
                    assert!(
                        matches!(
                            &second_ending,
                            Ending::Kept { text, .. } if text == "second pass complete"
                        ),
                        "unexpected second ending: {second_ending:?}"
                    );

                    Ok(ToolOutput::text("done"))
                })
            }),
        };

        run_parent_calling(drive, "run resume test").await;

        // Workspace was reused (not forked anew).
        let ws_seen = workspaces_seen.lock().expect("not poisoned");
        assert_eq!(ws_seen.len(), 2);
        assert_eq!(
            ws_seen[0], ws_seen[1],
            "resumed child must reuse workspace"
        );

        // Resumed turn sees both the original task and the follow-up prompt.
        let seen = child_seen.lock().expect("not poisoned");
        assert_eq!(
            seen.len(),
            3,
            "child should have 2 initial + 1 resumed turn"
        );
        let resumed_users = user_messages_in(&seen[2]);
        assert!(
            resumed_users
                .iter()
                .any(|m| m.contains("implement feature alpha")),
            "resumed transcript must keep original task: {resumed_users:?}"
        );
        assert!(
            resumed_users
                .iter()
                .any(|m| m.contains("now add error handling")),
            "resumed transcript must include follow-up message: {resumed_users:?}"
        );
    }
}
