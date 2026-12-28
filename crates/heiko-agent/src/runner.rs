//! The agent loop for one run (`docs/reference/agent-loop.md`).
//!
//! 1. Store the input, then emit `RunStart`.
//! 2. Each turn: emit `TurnStart`; stream the model's response, emitting
//!    its deltas; on an error or cancel, store it and end the run; fail
//!    tool calls cut off by a `length` stop, or run them; store the turn in
//!    one write; check cancellation and limits; emit `TurnEnd`; take one
//!    steering message; loop while there were tool calls or steering. A
//!    steering message that comes while the response streams cuts it
//!    short: what finished in it is kept and its tool calls run, and the
//!    message is the one the turn's end takes.
//! 3. Emit `RunEnd` and record the run's outcome.
//!
//! Tool calls are prepared one at a time in source order (`ToolStart`,
//! lookup, argument repair, validation, `before_tool` hooks), then run
//! together (or one at a time if any tool is sequential). `ToolEnd` comes
//! in completion order; result messages are stored in source order. A
//! running tool's future is never dropped: on cancel, tools observe the
//! token, and calls that never started get a "cancelled" result, so the
//! transcript never holds a call without a result.
//!
//! A running tool can call other tools (`ToolCtx::call`). Those nested
//! calls come back to the loop on a channel it polls alongside the
//! batch, so they go through the same preparation and plugins, one
//! plugin call at a time, and their futures join the batch's. Their
//! results go back to the calling tool, never into the transcript.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

use futures_util::{StreamExt, stream::FuturesUnordered};
use heiko_ai::{
    call::End,
    llm::LlmSession,
    message::{
        AssistantMessage,
        Message,
        StopReason as MessageStop,
        Timestamp,
        Usage,
        UserContent,
        UserMessage,
    },
    model,
    retry::{AttemptBudget, RetryPolicy},
};
use heiko_store::{
    ClosedTurn,
    ContextEdit,
    Entry,
    PendingTools,
    Slot,
    StoreError,
    ToolOutcome,
    TurnUsage,
};
use serde_json::Value;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
use tokio_util::sync::CancellationToken;

use crate::{
    agent::Compacted,
    context::{
        estimate_context_tokens,
        estimate_message_tokens,
        estimate_tokens_after_rewrite,
        estimate_turn_context_tokens,
    },
    error::describe,
    event::{LimitKind, RunEvent, StopReason},
    limits::Limits,
    plugin::{
        AskError,
        ContextView,
        Conversation,
        Decision,
        PluginCtx,
        PluginRun,
        RequestView,
        Rewrite,
        ToolCall,
        ToolResultView,
        Trigger,
    },
    tool::{
        AgentTool,
        Catalog,
        ENDED,
        ExecutionMode,
        NestedRequest,
        Nesting,
        ToolCtx,
        ToolError,
        ToolOutput,
        ToolSource,
        ToolUpdates,
    },
    validation::ArgumentSchema,
};

mod batch;
pub mod driver;
mod history;
pub(crate) use history::History;
pub(crate) mod respond;

use respond::Reply;
mod seams;
pub(crate) mod sink;
mod toolbox;

use self::sink::{RunSink, Session, Start};
pub(crate) use self::toolbox::{LoopTool, Toolbox};

/// The text of a tool call's result when the response was cut off by the
/// output limit (pi, `agent-loop.ts:489`).
pub const TRUNCATED: &str = "was not executed: the response hit the output token limit, so its arguments may be truncated. Re-issue the tool call with complete arguments.";

/// The text of a tool call's result when the run was cancelled before
/// the call ran.
pub const CANCELLED: &str = "Operation aborted";

/// Milliseconds since the epoch; injected so tests are deterministic.
pub type Clock = Arc<dyn Fn() -> Timestamp + Send + Sync>;

/// The system clock.
pub fn system_clock() -> Clock {
    Arc::new(system_time)
}

pub(crate) fn system_time() -> Timestamp {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as Timestamp)
}

/// A plugin's part in a run, with its context.
pub(crate) struct ActivePlugin {
    pub run: Box<dyn PluginRun>,
    pub ctx: PluginCtx,
}

/// Everything one run needs.
pub(crate) struct Runner {
    pub sink: RunSink,
    pub tools: Arc<Toolbox>,
    pub limits: Limits,
    pub session: Box<dyn LlmSession>,
    pub retry: RetryPolicy,
    pub warmup: bool,
    /// Context window supplied by the provider for the run's model, when
    /// known; falls back to `heiko_ai::model::find` when `None`.
    pub context_window: Option<u64>,
    /// Private, session-local Live Context Mirror.
    pub context_mirror: Option<crate::context_mirror::ContextMirror>,
    /// Optional automatic externalization of oversized user inputs and
    /// top-level tool outputs into `heiko-artifacts`.
    pub symbolic_io: Option<crate::symbolic_io::SymbolicIoConfig>,
    /// Number of leading plugin-injected context blocks in the first user
    /// message that must stay inline (never externalized as user input).
    pub context_blocks: usize,
}

/// An outcome already committed by this run. A driver can inspect it and
/// hand it back, but cannot construct a completion or change its session.
#[derive(Debug)]
pub struct RunResult<'run> {
    pub(crate) outcome: crate::agent::Outcome,
    _receipt: crate::record::Committed<'run>,
}

impl RunResult<'_> {
    pub fn outcome(&self) -> &crate::agent::Outcome {
        &self.outcome
    }
}

/// A live session owns its driver, history, accounting and remaining budget.
/// [`Self::advance`] consumes the only right to perform another turn.
#[must_use]
pub struct RunningSession<'run> {
    runner: Box<Runner>,
    started: Instant,
    started_at: Timestamp,
    state: Session<'run>,
    continuations: u32,
}

impl<'run> RunningSession<'run> {
    /// The last turn taken, counting the turns before this start.
    pub fn turn(&self) -> u32 {
        self.state.turn()
    }

    /// The working transcript as the last step left it.
    pub fn transcript(&self) -> &heiko_store::Transcript {
        &self.state.history
    }
}

impl Runner {
    /// Commits the input before announcing the session. A resumed
    /// transcript can then be shortened before the first model turn.
    async fn begin<'run>(
        mut self,
        mut start: Start<'run>,
    ) -> Result<RunningSession<'run>, StoreError> {
        let started = Instant::now();
        let mut own = Usage::default();
        if let Some(budget) =
            self.warmup.then(|| self.inference_budget(started))
            && !budget.expired()
        {
            // A failed warm-up costs only its request: the first turn
            // then goes in full.
            let warm_up =
                self.session.warm_up_with((self.sink.clock)(), &budget);
            tokio::select! {
                biased;
                _ = self.sink.cancel.cancelled() => {}
                _ = respond::expire(budget.deadline()) => {}
                result = warm_up => {
                    if let Ok(usage) = result {
                        own += &usage;
                    }
                }
            }
        }
        let started_at = (self.sink.clock)();
        let (input, symbolic_handles) = match &self.symbolic_io {
            Some(config) => {
                crate::symbolic_io::externalize_user_content_skipping(
                    config,
                    start.input,
                    self.context_blocks,
                    &self.sink.cancel,
                )
                .await
            }
            None => (start.input, Vec::new()),
        };
        start.input = input;
        let inherited = !start.history.is_empty();
        let mut state = self
            .sink
            .begin(start, started_at, own, &symbolic_handles)
            .await?;
        if inherited {
            // A transcript from another run, or another model, may not
            // fit this one's window. Failures were reported as events.
            let first_turn = state.turn() + 1;
            let _ = self
                .rewrite_context(&mut state.history, Trigger::Start, first_turn)
                .await?;
        }

        Ok(RunningSession {
            runner: Box::new(self),
            started,
            started_at,
            state,
            continuations: 0,
        })
    }
}

impl<'run> RunningSession<'run> {
    /// Take one turn. A terminal decision commits its own history and stop
    /// reason before the driver observes the result.
    pub async fn advance(mut self) -> Result<driver::Step<'run>, StoreError> {
        let Some(stop) = self.perform_turn().await? else {
            return Ok(driver::Step::Continue(self));
        };
        self.runner.mirror_context(&self.state.history).await;
        let request = self.runner.session.settings().clone();
        let result = self
            .runner
            .sink
            .finish_run(self.state, stop, request)
            .await?;
        Ok(driver::Step::Finished(result))
    }

    async fn perform_turn(&mut self) -> Result<Option<StopReason>, StoreError> {
        let (started, started_at) = (self.started, self.started_at);
        let Self {
            runner,
            state,
            continuations,
            ..
        } = self;
        let turn = runner.sink.start_turn(state).await;
        let transcript = &mut state.history;
        runner.choose_effort(transcript.buffer(), turn).await;
        let mut paid = Usage::default();
        let mut rolled_back = false;
        let mut rewritten = false;
        let (mut message, end, preempted, prefix_invalidated) = loop {
            runner.mirror_context(transcript).await;
            let invalidated = transcript.invalidated();
            let Reply {
                answer: mut message,
                end,
                spent,
                steer,
            } = runner.respond(transcript.buffer(), turn, started).await;
            paid += &spent;
            paid += &message.usage;
            // Each repair changes the input. Pay for the previous response
            // and try each repair at most once, under the same deadline.
            if end == End::ContextOverflow && !rewritten {
                if !rolled_back
                    && runner.rollback_clm_overflow(transcript).await?
                {
                    rolled_back = true;
                    continue;
                }
                match runner
                    .rewrite_context(transcript, Trigger::Overflow, turn)
                    .await?
                {
                    Ok(_) => {
                        rewritten = true;
                        continue;
                    }
                    Err(failures) => {
                        for (plugin, error) in failures {
                            let text =
                                message.error_message.get_or_insert_default();
                            text.push_str(&format!(
                                "; {plugin} failed: {error}"
                            ));
                        }
                    }
                }
            }
            break (message, end, steer, invalidated);
        };
        let timed_out = end == End::Deadline
            || (runner
                .limits
                .deadline(started)
                .is_some_and(|at| at <= Instant::now())
                && message.tool_calls().next().is_some()
                && !runner.sink.cancel.is_cancelled());
        if timed_out {
            message.stop_reason = MessageStop::Aborted;
            message.error_message = Some(respond::TIMED_OUT.to_owned());
        }
        transcript.checkpoint();
        let (mut closed, symbolic_handles) =
            match heiko_store::Turn::from_response(message) {
                heiko_store::Turn::Closed(turn) => (turn, Vec::new()),
                heiko_store::Turn::Tools(batch) => {
                    let (outcomes, handles) =
                        if batch.answer().stop_reason == MessageStop::Length {
                            (runner.fail_truncated(&batch).await, Vec::new())
                        } else {
                            if let Some(mirror) = &runner.context_mirror {
                                mirror.begin_batch(batch.count());
                            }
                            runner.execute(&batch, transcript).await
                        };
                    let closed = batch.close(outcomes).map_err(|error| {
                        StoreError::CorruptHistory(error.to_string())
                    })?;
                    (closed, handles)
                }
            };
        let kind = closed.exchange().kind();
        let answer = closed.answer();
        let failure = answer.interrupted().then(|| {
            StopReason::from_message(
                answer.stop_reason,
                answer.error_message.as_deref(),
            )
        });
        let usage = answer.usage.clone();
        let closed = if preempted.is_some() && answer.content.is_empty() {
            None
        } else {
            if preempted.is_none() && kind == heiko_store::ExchangeKind::Tools {
                let mut projected_usage = state.own.clone();
                projected_usage += &paid;
                runner.attach_meter(
                    transcript.buffer(),
                    &mut closed,
                    turn,
                    &projected_usage,
                    (runner.sink.clock)().saturating_sub(started_at),
                    prefix_invalidated,
                );
            }
            Some(closed)
        };
        runner
            .sink
            .commit_turn(state, closed, &paid, &symbolic_handles)
            .await?;
        let transcript = &mut state.history;
        if let Some(edit) = runner
            .context_mirror
            .as_ref()
            .and_then(|mirror| mirror.end_batch(transcript.len()))
            && !runner.sink.cancel.is_cancelled()
        {
            let tokens = estimate_context_tokens(transcript);
            let edit = seams::PreparedRewrite::internal(transcript, edit)?;
            runner
                .apply_rewrite(
                    transcript,
                    Arc::from(crate::context_mirror::PLUGIN_NAME),
                    edit,
                    tokens,
                    Trigger::Model,
                )
                .await?;
        }

        let verdict = if timed_out {
            Some(StopReason::Limit(LimitKind::Time))
        } else if failure.is_some() {
            failure
        } else if runner.sink.cancel.is_cancelled() {
            Some(StopReason::Cancelled)
        } else {
            runner
                .limits
                .reached(
                    state.taken,
                    &runner.sink.total_usage(&state.own),
                    started.elapsed(),
                )
                .map(StopReason::Limit)
        };
        runner.sink.end_turn(state, usage).await;
        let transcript = &mut state.history;
        if let Some(stop) = verdict {
            return Ok(Some(stop));
        }

        // One steering message per drain, after the tool batch: the
        // one that cut the response short first.
        let steered =
            preempted.or_else(|| runner.sink.steering.try_recv().ok());
        // Read once stored: a steer the run could not store stays
        // unread, for the host to hand on.
        if let Some(prompt) = steered {
            let content = crate::agent::Prompt::content(
                vec![prompt.text.clone()],
                prompt.images,
            );
            let timestamp = (runner.sink.clock)();
            let (content, handles) = match &runner.symbolic_io {
                Some(config) => {
                    crate::symbolic_io::externalize_user_content(
                        config,
                        content,
                        &runner.sink.cancel,
                    )
                    .await
                }
                None => (content, Vec::new()),
            };
            runner
                .sink
                .steer(
                    transcript,
                    UserMessage { content, timestamp },
                    prompt.text,
                    prompt.request,
                    &handles,
                )
                .await?;
        } else if kind == heiko_store::ExchangeKind::Reply {
            if *continuations >= runner.limits.max_continuations
                || runner
                    .sink
                    .continue_after_reply(transcript)
                    .await?
                    .is_none()
            {
                return Ok(Some(StopReason::Stop));
            }
            *continuations += 1;
        }
        // Failures were reported as events; the run goes on with the
        // transcript as it is.
        let _ = runner
            .rewrite_context(transcript, Trigger::TurnEnd, turn)
            .await?;
        Ok(None)
    }
}

impl Runner {
    /// Offers the transcript for a rewrite while the run is idle, and
    /// stops: no start, no turn, no end
    /// ([`crate::agent::Resumed::compact_idle`]).
    async fn compact_idle(
        mut self,
        mut transcript: History,
        turn: u32,
    ) -> Result<Option<Compacted>, StoreError> {
        if transcript.is_empty() {
            return Ok(None);
        }
        let rewritten = self
            .rewrite_context(&mut transcript, Trigger::Idle, turn)
            .await?;
        // What plugins charged for a rewrite that did not come still
        // counts, and is said.
        self.sink.save_charged().await?;
        self.sink.flush().await;
        Ok(rewritten.ok())
    }

    async fn emit_update(
        &mut self,
        call_id: Arc<str>,
        partial: ToolOutput,
        parent: Option<Arc<str>>,
    ) {
        self.sink
            .emit(RunEvent::ToolUpdate {
                run: self.sink.run.clone(),
                call_id: call_id.to_string(),
                partial: Arc::new(partial),
                parent: parent.map(|parent| parent.to_string()),
            })
            .await;
    }

    async fn emit_start(
        &mut self,
        call_id: &str,
        tool: &str,
        args: Value,
        parent: Option<String>,
    ) {
        self.sink
            .emit(RunEvent::ToolStart {
                run: self.sink.run.clone(),
                call_id: call_id.to_owned(),
                tool: tool.into(),
                args,
                parent,
            })
            .await;
    }

    async fn emit_end(
        &mut self,
        call_id: &str,
        output: &ToolOutput,
        is_error: bool,
        parent: Option<String>,
    ) {
        self.sink
            .emit(RunEvent::ToolEnd {
                run: self.sink.run.clone(),
                call_id: call_id.to_owned(),
                output: Arc::new(output.clone()),
                is_error,
                parent,
            })
            .await;
    }

    fn outcome(&self, output: ToolOutput, is_error: bool) -> ToolOutcome {
        ToolOutcome {
            content: output.content,
            details: output.details,
            is_error,
            timestamp: (self.sink.clock)(),
        }
    }

    /// Attaches a 1-line resource meter onto the last tool result of `new`,
    /// keeping `content` pure for UI cards while exposing turn, context fill,
    /// cache hit rate, cost, and elapsed time to the model.
    fn attach_meter(
        &self,
        transcript: &[Message],
        new: &mut ClosedTurn,
        turn: u32,
        own: &Usage,
        elapsed_ms: u64,
        prefix_invalidated: Option<u64>,
    ) {
        let ctx_tokens =
            estimate_turn_context_tokens(transcript, new.exchange().messages());
        let window = self.context_window.or_else(|| {
            model::find(&self.session.settings().model)
                .map(|model| model.context_window)
        });
        let cached_pct = new.answer().usage.cache_read_percent();
        let cost_usd = self.sink.total_usage(own).cost.total;
        let meter = format_meter(
            turn,
            ctx_tokens,
            window,
            cached_pct,
            prefix_invalidated,
            cost_usd,
            elapsed_ms,
            self.context_mirror.is_some(),
        );
        new.set_meter(meter);
    }
}

fn symbolic_handle_entry(
    handle: &crate::symbolic_io::ExternalizedHandle,
) -> Entry {
    Entry::Plugin {
        plugin: crate::symbolic_io::RECORD_PLUGIN.to_owned(),
        body: serde_json::to_string(handle)
            .expect("symbolic handle serializes"),
    }
}

/// `usage` as the store takes it, ending `turns` model turns.
pub fn turn_usage(usage: &Usage, turns: u32) -> TurnUsage {
    let input = usage.input_tokens();
    TurnUsage {
        input_tokens: u32::try_from(input).unwrap_or(u32::MAX),
        output_tokens: u32::try_from(usage.output).unwrap_or(u32::MAX),
        cost_usd: usage.cost.total,
        turns,
    }
}

/// Plugins that failed at a seam, and why.
type Failures = Vec<(Arc<str>, String)>;

/// Estimates how many previously cached prefix tokens were invalidated between
/// the previous request's transcript and the current one.
///
/// Returns `0` when `previous` is an exact prefix of `current` (normal
/// append-only progression). When an earlier turn was edited or removed,
/// returns the estimated token count of the invalidated suffix
/// `previous[common_prefix..]`.
pub fn prefix_invalidated_tokens(
    previous: &[Message],
    current: &[Message],
) -> u64 {
    let common = previous
        .iter()
        .zip(current.iter())
        .take_while(|(a, b)| a == b)
        .count();
    previous[common..].iter().map(estimate_message_tokens).sum()
}

/// Formats a compact 1-line resource meter for the model.
#[allow(clippy::too_many_arguments)]
pub fn format_meter(
    turn: u32,
    ctx_tokens: u64,
    window: Option<u64>,
    cached_pct: Option<u64>,
    prefix_invalidated: Option<u64>,
    cost_usd: f64,
    elapsed_ms: u64,
    clm_mirror_active: bool,
) -> String {
    let mut parts = vec![format!("turn {turn}")];
    let mut pct_used = None;
    match window.filter(|&w| w > 0) {
        Some(w) => {
            let divisor = u128::from(w);
            let pct = (u128::from(ctx_tokens) * 100 + divisor / 2) / divisor;
            pct_used = Some(pct);
            parts.push(format!(
                "ctx {}/{} ({pct}%)",
                fmt_meter_tokens(ctx_tokens),
                fmt_meter_tokens(w),
            ));
        }
        None => parts.push(format!("ctx {}", fmt_meter_tokens(ctx_tokens))),
    }
    if let Some(pct) = cached_pct {
        parts.push(format!("cached {pct}%"));
    }
    if let Some(invalidated) = prefix_invalidated.filter(|&n| n > 0) {
        parts.push(format!("re-prefill +{}", fmt_meter_tokens(invalidated)));
    }
    if cost_usd > 0.0 {
        if cost_usd < 0.01 {
            parts.push(format!("${cost_usd:.3}"));
        } else {
            parts.push(format!("${cost_usd:.2}"));
        }
    }
    if elapsed_ms >= 60_000 {
        parts.push(format!("{:.1}m", elapsed_ms as f64 / 60_000.0));
    } else if elapsed_ms >= 1_000 {
        parts.push(format!("{}s", elapsed_ms / 1_000));
    }
    if clm_mirror_active && let Some(pct) = pct_used {
        if pct >= 90 {
            parts.push("near limit — use the context tool now".to_owned());
        } else if pct >= 75 {
            parts.push("high context — use the context tool".to_owned());
        }
    }
    format!("[meter: {}]", parts.join(" | "))
}

fn fmt_meter_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        let text = format!("{:.2}", tokens as f64 / 1_000_000.0);
        format!("{}M", text.trim_end_matches('0').trim_end_matches('.'))
    } else if tokens >= 1_000 {
        let text = format!("{:.1}", tokens as f64 / 1_000.0);
        format!("{}k", text.trim_end_matches('0').trim_end_matches('.'))
    } else {
        tokens.to_string()
    }
}

/// What the model last said in `transcript`; nothing if it said nothing.
pub(crate) fn last_text(transcript: &[Message]) -> String {
    transcript
        .iter()
        .rev()
        .find_map(|message| match message {
            Message::Assistant(assistant) => Some(assistant.text()),
            _ => None,
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use heiko_ai::message::{
        AssistantBlock,
        ToolCall as MessageToolCall,
        ToolResultMessage,
    };

    use super::{
        toolbox::{model_only, not_found},
        *,
    };

    fn user(text: &str) -> Message {
        Message::User(UserMessage {
            content: UserContent::Text(text.into()),
            timestamp: 0,
        })
    }

    fn calls(ids: &[&str], stop: MessageStop) -> Message {
        Message::Assistant(AssistantMessage {
            content: ids
                .iter()
                .map(|id| {
                    AssistantBlock::ToolCall(MessageToolCall {
                        id: (*id).into(),
                        name: "t".into(),
                        arguments: Default::default(),
                        arguments_error: None,
                    })
                })
                .collect(),
            model: String::new(),
            response_id: None,
            usage: Usage::default(),
            stop_reason: stop,
            error_message: None,
            timestamp: 0,
        })
    }

    fn result(id: &str) -> Message {
        Message::ToolResult(ToolResultMessage {
            tool_call_id: id.into(),
            tool_name: "t".into(),
            content: Vec::new(),
            details: None,
            meter: None,
            is_error: false,
            timestamp: 0,
        })
    }

    fn check(messages: Vec<Message>) -> Result<(), String> {
        crate::context::Exchanges::parse(&messages)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[test]
    fn a_call_id_cannot_pair_with_two_calls_or_a_different_tool() {
        let mut wrong = result("a");
        let Message::ToolResult(ref mut reply) = wrong else {
            unreachable!()
        };
        reply.tool_name = "other".into();
        let duplicate = calls(&["a", "a"], MessageStop::ToolUse);
        let request = calls(&["a"], MessageStop::ToolUse);
        use crate::context::{ExchangeError, Exchanges};
        assert!(matches!(
            Exchanges::parse(&[duplicate, result("a"), result("a")]),
            Err(ExchangeError::Duplicate(_))
        ));
        assert!(matches!(
            Exchanges::parse(&[request.clone(), wrong]),
            Err(ExchangeError::WrongTool { .. })
        ));
        assert!(matches!(
            Exchanges::parse(&[request, result("a"), result("a")]),
            Err(ExchangeError::Orphan(_))
        ));
    }

    /// A rewrite keeps every completed call paired with its result, in
    /// any order within the batch, and ends with the transcript's last
    /// message. A failed turn's calls need no results.
    #[test]
    fn rewrites_keep_calls_and_results_paired() {
        let ok = MessageStop::ToolUse;
        assert_eq!(
            check(vec![
                calls(&["a", "b"], ok),
                result("b"),
                result("a"),
                user("last")
            ]),
            Ok(())
        );
        assert_eq!(
            check(vec![calls(&["a"], MessageStop::Error), user("last")]),
            Ok(())
        );
        assert_eq!(check(vec![]), Err("it is empty".into()));
        assert_eq!(
            check(vec![calls(&["a", "b"], ok), result("a"), user("last")]),
            Err("tool call b has no result".into())
        );
        assert_eq!(
            check(vec![result("a"), user("last")]),
            Err("tool result a has no call before it".into())
        );
        assert_eq!(
            check(vec![
                calls(&["a"], ok),
                calls(&["b"], ok),
                result("b"),
                user("last")
            ]),
            Err("tool call a has no result".into())
        );
        assert_eq!(
            check(vec![calls(&["a"], ok)]),
            Err("tool call a has no result".into())
        );
    }

    /// A transcript from `heiko_testing::generators::transcript`, then a
    /// user message: it holds complete batches only, every call with its
    /// own id and result.
    fn transcript(tc: &hegel::TestCase) -> Vec<Message> {
        let mut transcript = tc.draw(heiko_testing::generators::transcript());
        transcript.push(user("last"));
        transcript
    }

    /// The results of each batch (the run of results right after an
    /// assistant message), as index ranges into `transcript`.
    fn batches(transcript: &[Message]) -> Vec<std::ops::Range<usize>> {
        let mut batches = Vec::new();
        let mut i = 0;
        while i < transcript.len() {
            if matches!(transcript[i], Message::Assistant(_)) {
                let start = i + 1;
                let mut end = start;
                while matches!(
                    transcript.get(end),
                    Some(Message::ToolResult(_))
                ) {
                    end += 1;
                }
                batches.push(start..end);
                i = end;
            } else {
                i += 1;
            }
        }
        batches
    }

    /// A rewrite that keeps the transcript but reorders the results within
    /// each batch is accepted: results pair with calls by id, not by
    /// position.
    #[hegel::test(test_cases = 200)]
    fn results_may_come_in_any_order_within_their_batch(tc: hegel::TestCase) {
        let transcript = transcript(&tc);
        let mut rewritten = transcript.clone();
        for batch in batches(&transcript) {
            let order: Vec<usize> = tc.draw(hegel::generators::permutations(
                batch.clone().collect::<Vec<_>>(),
            ));
            for (slot, from) in batch.zip(order) {
                rewritten[slot] = transcript[from].clone();
            }
        }
        assert_eq!(check(rewritten), Ok(()));
    }

    /// A tool that only has a name and an exposure.
    struct Named {
        name: String,
        exposure: crate::tool::Exposure,
        schema: Value,
    }

    #[async_trait::async_trait]
    impl AgentTool for Named {
        fn name(&self) -> &str {
            &self.name
        }
        fn description(&self) -> &str {
            "named"
        }
        fn parameters(&self) -> &Value {
            &self.schema
        }
        fn exposure(&self) -> crate::tool::Exposure {
            self.exposure
        }
        async fn call(
            &self,
            _args: Value,
            _ctx: ToolCtx,
        ) -> Result<ToolOutput, ToolError> {
            Ok(ToolOutput::text(""))
        }
    }

    /// A source with a fixed list of tools.
    struct Fixed(Vec<Arc<dyn AgentTool>>);

    impl ToolSource for Fixed {
        fn tools(&self) -> Vec<Arc<dyn AgentTool>> {
            self.0.clone()
        }
    }

    #[hegel::composite]
    fn named(tc: &hegel::TestCase, names: Vec<&'static str>) -> (String, u8) {
        use hegel::generators as gs;
        let name: &str = tc.draw(gs::sampled_from(names));
        // 0 Direct, 1 Nested, 2 ModelOnly.
        let exposure: u8 = tc.draw(gs::integers().min_value(0).max_value(2));
        (name.to_owned(), exposure)
    }

    fn tool(name: &str, exposure: u8) -> Arc<dyn AgentTool> {
        use crate::tool::Exposure;
        Arc::new(Named {
            name: name.to_owned(),
            exposure: [Exposure::Direct, Exposure::Nested, Exposure::ModelOnly]
                [usize::from(exposure)],
            schema: serde_json::json!({"type": "object"}),
        })
    }

    /// For any run tools (names may repeat) and sources (whose names may
    /// clash with the run's and each other's), the toolbox agrees with a
    /// reference: the later run tool of a name wins in the earlier's
    /// place; the model sees and can call exactly the run's `Direct` and
    /// `ModelOnly` tools; tools can call exactly what the catalog lists,
    /// the run's `Direct` and `Nested` tools and then each name's first
    /// callable source tool that no run tool hides; and a call resolves
    /// to the very tool the catalog lists.
    #[hegel::test(test_cases = 300)]
    fn exposure_decides_who_sees_and_calls_a_tool(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let run: Vec<(String, u8)> =
            tc.draw(gs::vecs(named(vec!["a", "b", "c", "d"])).max_size(6));
        let sources: Vec<Vec<(String, u8)>> = tc.draw(
            gs::vecs(gs::vecs(named(vec!["c", "d", "e", "f"])).max_size(4))
                .max_size(3),
        );
        let loop_tools = run
            .iter()
            .map(|(name, exposure)| {
                let tool = tool(name, *exposure);
                LoopTool {
                    schema: Arc::new(
                        ArgumentSchema::new(tool.parameters()).unwrap(),
                    ),
                    tool,
                    owner: None,
                }
            })
            .collect();
        let source_tools: Vec<Vec<Arc<dyn AgentTool>>> = sources
            .iter()
            .map(|tools| tools.iter().map(|(n, e)| tool(n, *e)).collect())
            .collect();
        let toolbox = Toolbox::new(
            loop_tools,
            source_tools
                .iter()
                .enumerate()
                .map(|(i, tools)| {
                    (Arc::new(Fixed(tools.clone())) as Arc<dyn ToolSource>, i)
                })
                .collect(),
        );

        // The reference.
        let mut order: Vec<String> = Vec::new();
        let mut exposure: HashMap<String, u8> = HashMap::new();
        for (name, e) in &run {
            if !order.contains(name) {
                order.push(name.clone());
            }
            exposure.insert(name.clone(), *e);
        }
        let declared: Vec<String> = order
            .iter()
            .filter(|n| exposure[*n] != 1)
            .cloned()
            .collect();
        let mut callable: Vec<String> = order
            .iter()
            .filter(|n| exposure[*n] != 2)
            .cloned()
            .collect();
        for tools in &sources {
            for (name, e) in tools {
                if *e != 2 && !order.contains(name) && !callable.contains(name)
                {
                    callable.push(name.clone());
                }
            }
        }

        let seen: Vec<String> =
            toolbox.declared().map(|t| t.name().to_owned()).collect();
        assert_eq!(seen, declared);
        let catalog = toolbox.catalog();
        let listed: Vec<String> = catalog
            .tools()
            .iter()
            .map(|t| t.name().to_owned())
            .collect();
        assert_eq!(listed, callable);
        for name in ["a", "b", "c", "d", "e", "f", "g"] {
            assert_eq!(
                toolbox.for_model(name).is_ok(),
                declared.iter().any(|n| n == name),
                "{name}"
            );
            match toolbox.for_tool(name) {
                Ok(found) => {
                    let listed = catalog.get(name).expect("listed");
                    assert!(Arc::ptr_eq(&found.tool, listed), "{name}");
                }
                Err(message) => {
                    assert!(catalog.get(name).is_none(), "{name}");
                    let known = order.iter().any(|n| n == name)
                        || sources.iter().flatten().any(|(n, _)| n == name);
                    let expected = if known {
                        model_only(name)
                    } else {
                        not_found(name)
                    };
                    assert_eq!(message, expected);
                }
            }
        }
    }

    #[test]
    fn identical_text_does_not_authorize_dropping_the_final_message() {
        let source = [user("same"), user("same")];
        let plan = |slots| Rewrite {
            slots,
            details: Value::Null,
            drops_conversation: false,
        };
        for slot in [Slot::Keep(0), Slot::insert(user("same"))] {
            assert!(plan(vec![slot]).project(&source).is_err());
        }
        let first = plan(vec![Slot::insert(user("same")), Slot::Keep(1)]);
        let composed = plan(vec![Slot::Keep(1)]).after(first).unwrap();
        assert_eq!(composed.slots, [Slot::Keep(1)]);
        assert_eq!(composed.project(&source).unwrap(), [user("same")]);
    }

    /// A rewrite that drops any one result is rejected, naming the call
    /// left without it.
    #[hegel::test(test_cases = 200)]
    fn a_dropped_result_is_named(tc: hegel::TestCase) {
        let transcript = transcript(&tc);
        let results: Vec<usize> = (0..transcript.len())
            .filter(|&i| matches!(transcript[i], Message::ToolResult(_)))
            .collect();
        tc.assume(!results.is_empty());
        let drop = tc.draw(hegel::generators::sampled_from(results));
        let Message::ToolResult(dropped) = &transcript[drop] else {
            unreachable!("a result position")
        };
        let rewrite = Rewrite {
            slots: (0..transcript.len())
                .filter(|i| *i != drop)
                .map(Slot::Keep)
                .collect(),
            details: Value::Null,
            drops_conversation: false,
        };
        assert_eq!(
            rewrite.project(&transcript),
            Err(format!("tool call {} has no result", dropped.tool_call_id))
        );
    }

    #[test]
    fn prefix_invalidated_tokens_reflects_early_vs_tail_edits() {
        let m0 = user(&"a".repeat(400)); // 100 tokens
        let m1 = user(&"b".repeat(4_000)); // 1000 tokens
        let m2 = user(&"c".repeat(4_000)); // 1000 tokens
        let prev = vec![m0.clone(), m1.clone(), m2.clone()];

        // Normal append-only progression: 0 invalidated.
        let appended = vec![m0.clone(), m1.clone(), m2.clone(), user("next")];
        assert_eq!(prefix_invalidated_tokens(&prev, &appended), 0);

        // Tail edit (turn 2 changed): only m2 (1000 tokens) invalidated.
        let tail_edit = vec![m0.clone(), m1.clone(), user("edited tail")];
        assert_eq!(prefix_invalidated_tokens(&prev, &tail_edit), 1_000);

        // Early edit (turn 0 changed): all of prev (2100 tokens) invalidated.
        let early_edit = vec![user("edited early"), m1, m2];
        assert_eq!(prefix_invalidated_tokens(&prev, &early_edit), 2_100);
    }
}
