//! Shared run lifecycle sink used by both the native in-process [`super::Runner`]
//! and [`crate::external::ExternalRunSession`]: event delivery, plugin report /
//! charge flushing, atomic store persistence, `before_stop` plugin hooks, and
//! run completion.

use std::sync::{Arc, Mutex};

use heiko_ai::{
    message::{
        AssistantMessage,
        InputSource,
        Message,
        Usage,
        UserContent,
        UserMessage,
    },
    responses::request::Settings,
};
use heiko_store::{
    Append,
    ClosedTurn,
    Completion,
    Entry,
    SessionOrigin,
    Store,
    StoreError,
    TurnUsage,
};
use serde_json::Value;
use tokio::{sync::mpsc, time::Instant};
use tokio_util::sync::CancellationToken;

use crate::{
    error::describe,
    event::{LimitKind, RunEvent, StopReason},
    limits::Limits,
    plugin::{Charged, FinishedRun, Reports, StopDecision},
    record::RunRecord,
    runner::{
        ActivePlugin,
        Clock,
        History,
        RunResult,
        symbolic_handle_entry,
        turn_usage,
    },
    tool::{RunId, ToolOutput},
};

/// The run's effects, shared by native and external drivers. An idle
/// compaction also has a sink but never acquires a live session.
/// Only an accepted first input advances an owned session to ordinary
/// turns. Idle compaction always retains its separate write condition.
pub(crate) enum Writes {
    Open {
        origin: SessionOrigin,
        request: heiko_store::RequestId,
    },
    Turn,
    Idle,
}

pub(crate) struct RunSink {
    pub run: RunId,
    pub plugins: Vec<ActivePlugin>,
    pub store: Store,
    pub events: Option<mpsc::Sender<RunEvent>>,
    pub reports: Reports,
    pub charged: Arc<Mutex<Charged>>,
    pub clock: Clock,
    pub cancel: CancellationToken,
    pub steering: mpsc::UnboundedReceiver<crate::agent::Prompt>,
    pub writes: Writes,
}

/// A prepared input and all rows that must commit with it.
pub(crate) struct Start<'run> {
    pub record: &'run mut RunRecord,
    pub limits: Limits,
    pub agent: Arc<str>,
    pub input: UserContent,
    pub source: InputSource,
    pub with_input: Vec<Entry>,
    pub history: History,
    pub turns_before: u32,
}

/// Created by a successful input write and consumed by completion. Counts
/// apply to this start alone. Events continue the run's original numbering.
pub(crate) struct Session<'run> {
    record: &'run mut RunRecord,
    pub history: History,
    pub own: Usage,
    /// Only answers committed by this start can supply its completion.
    /// The working transcript may include earlier runs and plugin edits.
    text: String,
    turns_before: u32,
    taken: u32,
    started: Instant,
    limits: Limits,
    remaining_continuations: u32,
}

impl Session<'_> {
    pub fn deadline(&self) -> Option<Instant> {
        self.limits.deadline(self.started)
    }

    pub fn turn(&self) -> u32 {
        self.turns_before + self.taken
    }
}

impl RunSink {
    pub(crate) async fn begin<'run>(
        &mut self,
        start: Start<'run>,
        started: Instant,
        timestamp: u64,
        own: Usage,
        handles: &[crate::symbolic_io::ExternalizedHandle],
    ) -> Result<Session<'run>, StoreError> {
        let Start {
            record,
            limits,
            agent,
            input,
            source,
            with_input,
            mut history,
            turns_before,
        } = start;
        let user = UserMessage {
            content: input,
            timestamp,
            source,
        };
        self.store_user(&user, &own, handles, with_input).await?;
        history.push_prompt(user);
        record.input_stored();
        self.deliver(RunEvent::RunStart {
            run: self.run.clone(),
            agent,
        })
        .await;
        self.flush().await;
        Ok(Session {
            record,
            history,
            own,
            text: String::new(),
            turns_before,
            taken: 0,
            started,
            limits,
            remaining_continuations: limits.max_continuations,
        })
    }

    pub(super) fn user(&self, text: String) -> UserMessage {
        UserMessage::heiko(UserContent::Text(text), (self.clock)())
    }

    async fn store_user(
        &mut self,
        user: &UserMessage,
        usage: &Usage,
        handles: &[crate::symbolic_io::ExternalizedHandle],
        records: Vec<Entry>,
    ) -> Result<(), StoreError> {
        let mut entries = Vec::with_capacity(1 + handles.len() + records.len());
        entries.push(Entry::Message(Message::User(user.clone())));
        entries.extend(handles.iter().map(symbolic_handle_entry));
        entries.extend(records);
        self.persist_entries(entries, usage, 0).await
    }

    pub(crate) async fn start_turn(&mut self, session: &Session<'_>) -> u32 {
        let turn = session.turn() + 1;
        self.emit(RunEvent::TurnStart {
            run: self.run.clone(),
            turn,
        })
        .await;
        turn
    }

    pub(crate) async fn steer(
        &mut self,
        history: &mut History,
        user: UserMessage,
        text: String,
        request: Option<crate::event::RequestId>,
        handles: &[crate::symbolic_io::ExternalizedHandle],
    ) -> Result<(), StoreError> {
        self.store_user(&user, &Usage::default(), handles, Vec::new())
            .await?;
        let source = user.source.clone();
        history.push_prompt(user);
        self.emit(RunEvent::Steered {
            source,
            run: self.run.clone(),
            text,
            request,
        })
        .await;
        Ok(())
    }

    /// Only a reply can continue. Tool exchanges await the next model
    /// response, and an interruption terminates the run.
    pub(crate) async fn continue_after_reply(
        &mut self,
        session: &mut Session<'_>,
    ) -> Result<Option<String>, StoreError> {
        if session.remaining_continuations == 0 {
            return Ok(None);
        }
        let Some(answer) = session.history.last_reply() else {
            return Ok(None);
        };
        let Some((plugin, message)) = self.before_stop(answer).await else {
            return Ok(None);
        };
        let user = UserMessage {
            content: UserContent::Text(message.clone()),
            timestamp: (self.clock)(),
            source: InputSource::Continuation(plugin.to_string()),
        };
        self.store_user(&user, &Usage::default(), &[], Vec::new())
            .await?;
        session.history.push_continuation(user);
        session.remaining_continuations -= 1;
        self.emit(RunEvent::Continued {
            run: self.run.clone(),
            plugin,
            message: message.clone(),
        })
        .await;
        Ok(Some(message))
    }

    /// Commit a whole exchange before changing the in-memory view. An
    /// empty cut still costs a turn, but contributes no assistant row.
    pub(crate) async fn commit_turn(
        &mut self,
        session: &mut Session<'_>,
        turn: Option<ClosedTurn>,
        usage: &Usage,
        handles: &[crate::symbolic_io::ExternalizedHandle],
    ) -> Result<(), StoreError> {
        let mut entries = Vec::new();
        if let Some(turn) = &turn {
            entries.extend(
                turn.exchange()
                    .messages()
                    .iter()
                    .cloned()
                    .map(Entry::Message),
            );
        }
        entries.extend(handles.iter().map(symbolic_handle_entry));
        self.persist_entries(entries, usage, 1).await?;
        session.taken += 1;
        session.own += usage;
        if let Some(turn) = turn {
            session.text = turn.answer().text();
            session.history.append_turn(turn);
        }
        Ok(())
    }

    /// Only committed turns count. A new start gets its own budget even
    /// when the event numbers carry on from a previous run.
    pub(crate) fn stop_reason(
        &self,
        session: &Session<'_>,
    ) -> Option<StopReason> {
        if self.cancel.is_cancelled() {
            return Some(StopReason::Cancelled);
        }
        // Check token and turn caps after a commit. CLI adapters also
        // call this while reading deltas. Without those caps they need
        // only check the deadline, without locking the plugin ledger.
        if session.taken == 0
            || (session.limits.max_tokens.is_none()
                && session.limits.max_turns.is_none())
        {
            return session
                .deadline()
                .filter(|at| *at <= Instant::now())
                .map(|_| StopReason::Limit(LimitKind::Time));
        }
        session
            .limits
            .reached(
                session.taken,
                &self.total_usage(&session.own),
                session.started.elapsed(),
            )
            .map(StopReason::Limit)
    }

    pub(crate) async fn end_turn(
        &mut self,
        session: &Session<'_>,
        usage: Usage,
    ) {
        self.emit(RunEvent::TurnEnd {
            run: self.run.clone(),
            turn: session.turn(),
            usage,
        })
        .await;
    }

    pub(crate) async fn emit_tool_update(
        &mut self,
        call_id: &str,
        partial: ToolOutput,
        parent: Option<&str>,
    ) {
        self.emit(RunEvent::ToolUpdate {
            run: self.run.clone(),
            call_id: call_id.to_string(),
            partial: Arc::new(partial),
            parent: parent.map(str::to_owned),
        })
        .await;
    }

    pub(crate) async fn emit_tool_start(
        &mut self,
        call_id: &str,
        tool: &str,
        args: Value,
        parent: Option<&str>,
    ) {
        self.emit(RunEvent::ToolStart {
            run: self.run.clone(),
            call_id: call_id.to_owned(),
            tool: tool.into(),
            args,
            parent: parent.map(str::to_owned),
        })
        .await;
    }

    pub(crate) async fn emit_tool_end(
        &mut self,
        call_id: &str,
        output: ToolOutput,
        is_error: bool,
        parent: Option<&str>,
    ) {
        self.emit(RunEvent::ToolEnd {
            run: self.run.clone(),
            call_id: call_id.to_owned(),
            output: Arc::new(output),
            is_error,
            parent: parent.map(str::to_owned),
        })
        .await;
    }

    pub(crate) async fn emit(&mut self, event: RunEvent) {
        self.flush().await;
        self.deliver(event).await;
    }

    /// Emits what plugins charged, then what they reported, since the
    /// last event.
    pub(crate) async fn flush(&mut self) {
        let charges = std::mem::take(
            &mut self.charged.lock().expect("not poisoned").unreported,
        );
        for (plugin, usage) in charges {
            self.deliver(RunEvent::PluginCharged {
                run: self.run.clone(),
                plugin,
                usage,
            })
            .await;
        }
        let reports =
            std::mem::take(&mut *self.reports.lock().expect("not poisoned"));
        for (plugin, body) in reports {
            self.deliver(RunEvent::PluginReport {
                run: self.run.clone(),
                plugin,
                body,
            })
            .await;
        }
    }

    async fn deliver(&mut self, event: RunEvent) {
        for plugin in self.plugins.iter_mut() {
            plugin.run.on_event(&event, &plugin.ctx).await;
        }
        if let Some(events) = self.events.as_ref()
            && events.send(event).await.is_err()
        {
            // The subscriber is gone; the run goes on without one.
            self.events = None;
        }
    }

    /// Reports each plugin's failure at a seam as a `RunEvent::PluginError`.
    pub(crate) async fn report_failures(
        &mut self,
        failures: &[(Arc<str>, String)],
    ) {
        for (plugin, message) in failures {
            self.emit(RunEvent::PluginError {
                run: self.run.clone(),
                plugin: plugin.clone(),
                message: message.clone(),
            })
            .await;
        }
    }

    /// Asks each plugin, in order, whether the run may stop after `message`.
    /// Returns the first plugin that continues it and its continuation text.
    async fn before_stop(
        &mut self,
        message: &AssistantMessage,
    ) -> Option<(Arc<str>, String)> {
        let mut decision = None;
        let mut failures = Vec::new();
        for plugin in self.plugins.iter_mut() {
            match plugin.run.before_stop(message, &plugin.ctx).await {
                Ok(StopDecision::Stop) => {}
                Ok(StopDecision::Continue(text)) => {
                    decision = Some((plugin.ctx.plugin().into(), text));
                    break;
                }
                Err(error) => failures
                    .push((plugin.ctx.plugin().into(), describe(&error))),
            }
        }
        self.report_failures(&failures).await;
        decision
    }

    /// Stores entries and the usage they cost in one write, with what
    /// plugins charged since the last write.
    pub(crate) async fn persist_entries(
        &mut self,
        entries: Vec<Entry>,
        usage: &Usage,
        turns: u32,
    ) -> Result<(), StoreError> {
        let mut combined = usage.clone();
        let (unsaved, by) =
            self.charged.lock().expect("not poisoned").take_unsaved();
        combined += &unsaved;
        let plugins: Vec<(Arc<str>, TurnUsage)> = by
            .iter()
            .map(|(plugin, u)| (plugin.clone(), turn_usage(u, 0)))
            .collect();
        let plugin_refs: Vec<(&str, TurnUsage)> =
            plugins.iter().map(|(p, u)| (&**p, *u)).collect();
        let tu = turn_usage(&combined, turns);
        let run = &self.run.0;
        let target = match &self.writes {
            Writes::Open { origin, request } => Append::Open {
                run,
                origin,
                request: *request,
            },
            Writes::Turn => Append::Turn(run),
            Writes::Idle => Append::Idle(run),
        };
        let appended =
            self.store.append(target, &entries, tu, &plugin_refs).await;
        if let Err(error) = appended {
            self.charged
                .lock()
                .expect("not poisoned")
                .untake(&unsaved, by);
            return Err(error);
        }
        if matches!(self.writes, Writes::Open { .. }) {
            self.writes = Writes::Turn;
        }
        Ok(())
    }

    /// Stores the usage plugins charged since the last write, if any.
    pub(crate) async fn save_charged(&mut self) -> Result<(), StoreError> {
        if !self.charged.lock().expect("not poisoned").has_unsaved() {
            return Ok(());
        }
        self.persist_entries(Vec::new(), &Usage::default(), 0).await
    }

    /// Ends the run with `stop`: persists any pending plugin charges, records
    /// the ending in `record`, emits `RunEnd`, runs every plugin's `finish`,
    /// flushes post-finish charges/reports, and constructs [`RunResult`].
    pub(crate) async fn finish_run<'run>(
        mut self,
        session: Session<'run>,
        stop: StopReason,
        request: Settings,
    ) -> Result<RunResult<'run>, StoreError> {
        let Session {
            record,
            history,
            own,
            text,
            ..
        } = session;
        let total = self.total_usage(&own);
        self.save_charged().await?;
        let completion = match &stop {
            StopReason::Stop => Completion::Done { text: text.clone() },
            StopReason::Limit(kind) => Completion::Limit {
                kind: *kind,
                text: text.clone(),
            },
            StopReason::Cancelled => {
                Completion::Cancelled { text: text.clone() }
            }
            StopReason::Error(error) => Completion::Failed {
                error: error.clone(),
                partial: Some(text.clone()),
            },
        };
        let receipt = record.end(completion).await?;
        self.emit(RunEvent::RunEnd {
            run: self.run.clone(),
            stop: stop.clone(),
            cost: total.cost.total,
        })
        .await;
        let finished = FinishedRun {
            transcript: &history,
            stop: &stop,
            usage: &total,
            text: &text,
        };
        for plugin in self.plugins.iter_mut() {
            plugin.run.finish(&finished, &plugin.ctx).await;
        }
        let _ = self.save_charged().await;
        let finish_reports =
            std::mem::take(&mut *self.reports.lock().expect("not poisoned"));
        let usage = self.total_usage(&own);
        Ok(RunResult {
            _receipt: receipt,
            outcome: crate::agent::Outcome {
                run: self.run.clone(),
                stop,
                usage,
                text,
                request,
                finish_reports,
            },
        })
    }

    pub(super) fn total_usage(&self, own: &Usage) -> Usage {
        self.charged.lock().expect("not poisoned").including(own)
    }
}
