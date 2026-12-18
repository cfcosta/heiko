//! Shared run lifecycle sink used by both the native in-process [`super::Runner`]
//! and [`crate::external::ExternalRunSession`]: event delivery, plugin report /
//! charge flushing, atomic store persistence, `before_stop` plugin hooks, and
//! run completion.

use std::sync::{
    Arc,
    Mutex,
    atomic::{AtomicI64, Ordering},
};

use heiko_ai::{
    message::{AssistantMessage, Message, Usage},
    responses::request::Settings,
};
use heiko_store::{Entry, Status, Store, StoreError, TurnUsage};
use tokio::sync::mpsc;

use crate::{
    error::describe,
    event::{RunEvent, StopReason},
    plugin::{Charged, FinishedRun, Reports, StopDecision},
    record::{Ending, RunRecord},
    runner::{ActivePlugin, RunResult, last_text, turn_usage},
    tool::RunId,
};

/// Serializes a transcript [`Message`] into a store [`Entry::Message`].
pub(crate) fn message_entry(message: &Message) -> Entry {
    Entry::Message {
        role: message.role().to_owned(),
        body: serde_json::to_string(message).expect("messages serialize"),
    }
}

/// Borrowed view of the run lifecycle fields shared by [`super::Runner`] and
/// [`crate::external::ExternalRunSession`].
pub(crate) struct RunSink<'a> {
    pub run: &'a RunId,
    pub parent: Option<&'a RunId>,
    pub plugins: &'a mut [ActivePlugin],
    pub store: &'a Store,
    pub events: &'a mut Option<mpsc::Sender<RunEvent>>,
    pub last_seq: &'a AtomicI64,
    pub reports: &'a Reports,
    pub charged: &'a Mutex<Charged>,
    pub idle: bool,
}

impl RunSink<'_> {
    /// Hands an event to every plugin, in order, then to the subscriber;
    /// what plugins charged goes first, then their reports. `RunStart`
    /// stays first: what plugins charged or reported as the run started
    /// follows it.
    pub(crate) async fn emit(&mut self, event: RunEvent) {
        let starts = matches!(event, RunEvent::RunStart { .. });
        if starts {
            self.deliver(event.clone()).await;
        }
        self.flush().await;
        if !starts {
            self.deliver(event).await;
        }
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
            *self.events = None;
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
    pub(crate) async fn before_stop(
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
        let appended = if self.idle {
            self.store
                .append_idle(&self.run.0, &entries, tu, &plugin_refs)
                .await
        } else {
            self.store
                .append_charged(&self.run.0, &entries, tu, &plugin_refs)
                .await
        };
        let last = match appended {
            Ok(last) => last,
            Err(error) => {
                self.charged
                    .lock()
                    .expect("not poisoned")
                    .untake(&unsaved, by);
                return Err(error);
            }
        };
        self.last_seq.fetch_max(last, Ordering::SeqCst);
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
    pub(crate) async fn finish_run(
        &mut self,
        record: RunRecord,
        transcript: Vec<Message>,
        stop: StopReason,
        own: &Usage,
        children: Option<&Mutex<Usage>>,
        request: Settings,
    ) -> Result<RunResult, StoreError> {
        let total = self.total_usage(own, children);
        let text = last_text(&transcript);
        let (status, error) = match &stop {
            StopReason::Stop => (Status::Done, None),
            StopReason::Limit(_) => (Status::Limit, None),
            StopReason::Cancelled => (Status::Cancelled, None),
            StopReason::Error(message) => {
                (Status::Failed, Some(message.as_str()))
            }
        };
        self.save_charged().await?;
        record
            .end(Ending {
                status,
                result: Some(text.clone()),
                error: error.map(str::to_owned),
            })
            .await?;
        self.emit(RunEvent::RunEnd {
            run: self.run.clone(),
            parent: self.parent.cloned(),
            stop: stop.clone(),
            cost: total.cost.total,
        })
        .await;
        let finished = FinishedRun {
            transcript: &transcript,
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
        let usage = self.total_usage(own, children);
        Ok(RunResult {
            transcript,
            stop,
            usage,
            text,
            last_seq: self.last_seq.load(Ordering::SeqCst),
            request,
            finish_reports,
        })
    }

    pub(crate) fn total_usage(
        &self,
        own: &Usage,
        children: Option<&Mutex<Usage>>,
    ) -> Usage {
        let mut total = own.clone();
        if let Some(children) = children {
            total += &*children.lock().expect("not poisoned");
        }
        total += &self.charged.lock().expect("not poisoned").total;
        total
    }
}
