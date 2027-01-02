//! Fault-injecting [`Backend`] wrapper for property tests.
//!
//! Wraps any [`Store`] (for example `heiko_store_sqlite::memory()`) and lets
//! callers inject deterministic, shrinkable [`StoreError`] failures on any
//! drawn call index, operation, or custom schedule while recording every call
//! and injected fault.

use std::{
    fmt,
    io,
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use heiko_store::{
    Backend,
    Completion,
    Entry,
    NewRun,
    PluginCost,
    Result,
    ResumePoint,
    RunRecord,
    Store,
    StoreError,
    Table,
    TurnUsage,
};

/// One [`Backend`] operation intercepted by [`FaultyStore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StoreOp {
    Query,
    CreateRun,
    AppendCharged,
    AppendIdle,
    PluginCosts,
    ChargePlugin,
    PluginSpend,
    Transcript,
    FirstPrompt,
    Timeline,
    Records,
    FinishRun,
    InterruptRunning,
    InterruptedSessions,
    SetTitle,
    SetPublication,
    Publications,
    ReopenRun,
    Run,
    RecentSessions,
    RetainedRuns,
    RetentionEntries,
    PluginEntries,
    PluginEntriesEverywhere,
    TokensSince,
}

/// The [`StoreError`] injected when a fault triggers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultKind {
    Database(String),
    CorruptRun(String),
    CorruptHistory(String),
    StillRunning(String),
}

impl FaultKind {
    /// A generic database I/O failure (`StoreError::Database`).
    pub fn database(message: impl Into<String>) -> Self {
        Self::Database(message.into())
    }

    fn into_error(self) -> StoreError {
        match self {
            Self::Database(msg) => {
                StoreError::Database(Box::new(io::Error::other(msg)))
            }
            Self::CorruptRun(id) => StoreError::CorruptRun(id),
            Self::CorruptHistory(msg) => StoreError::CorruptHistory(msg),
            Self::StillRunning(id) => StoreError::StillRunning(id),
        }
    }
}

type FaultRule = Box<dyn Fn(usize, StoreOp) -> Option<FaultKind> + Send + Sync>;

struct FaultState {
    rule: Option<FaultRule>,
    calls: Vec<StoreOp>,
    injected_faults: usize,
}

/// A [`Backend`] decorator that injects [`StoreError`] faults according to a
/// programmable schedule and delegates all other calls to `inner`.
///
/// Cloning shares the same call log, fault counter, and rule, so tests can
/// pass [`FaultyStore::as_store`] to an agent or host while inspecting
/// [`FaultyStore::calls`] and [`FaultyStore::injected_faults`] afterwards.
#[derive(Clone)]
pub struct FaultyStore {
    inner: Store,
    state: Arc<Mutex<FaultState>>,
}

impl fmt::Debug for FaultyStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = self.state.lock().unwrap();
        f.debug_struct("FaultyStore")
            .field("calls", &state.calls.len())
            .field("injected_faults", &state.injected_faults)
            .finish()
    }
}

impl FaultyStore {
    /// Wraps `inner` with no faults armed.
    pub fn wrap(inner: Store) -> Self {
        Self {
            inner,
            state: Arc::new(Mutex::new(FaultState {
                rule: None,
                calls: Vec::new(),
                injected_faults: 0,
            })),
        }
    }

    /// Returns a [`Store`] handle backed by this wrapper.
    pub fn as_store(&self) -> Store {
        Arc::new(self.clone())
    }

    /// The underlying store, bypassing fault injection for assertions.
    pub fn inner(&self) -> &Store {
        &self.inner
    }

    /// Fails the 0-based `call_index`-th call once with `kind`.
    pub fn fail_at(self, call_index: usize, kind: FaultKind) -> Self {
        self.arm_at(call_index, kind);
        self
    }

    /// Fails the 0-based `call_index`-th call and every subsequent call with
    /// `kind` (simulating a lost database or full disk).
    pub fn fail_from(self, call_index: usize, kind: FaultKind) -> Self {
        self.arm_from(call_index, kind);
        self
    }

    /// Fails the 0-based `occurrence`-th call to `target` once with `kind`.
    pub fn fail_op(
        self,
        target: StoreOp,
        occurrence: usize,
        kind: FaultKind,
    ) -> Self {
        self.arm_op(target, occurrence, kind);
        self
    }

    /// Arms a one-shot failure at `call_index` (relative to the current call
    /// log length if `reset_counts` was called, or absolute otherwise).
    pub fn arm_at(&self, call_index: usize, kind: FaultKind) {
        self.state.lock().unwrap().rule = Some(Box::new(move |idx, _| {
            (idx == call_index).then(|| kind.clone())
        }));
    }

    /// Arms a sticky failure starting at `call_index`.
    pub fn arm_from(&self, call_index: usize, kind: FaultKind) {
        self.state.lock().unwrap().rule = Some(Box::new(move |idx, _| {
            (idx >= call_index).then(|| kind.clone())
        }));
    }

    /// Arms a one-shot failure on the `occurrence`-th call to `target`.
    pub fn arm_op(&self, target: StoreOp, occurrence: usize, kind: FaultKind) {
        let seen = Mutex::new(0usize);
        self.state.lock().unwrap().rule = Some(Box::new(move |_, op| {
            if op != target {
                return None;
            }
            let mut count = seen.lock().unwrap();
            let current = *count;
            *count += 1;
            (current == occurrence).then(|| kind.clone())
        }));
    }

    /// Disarms any active fault rule without clearing the call log.
    pub fn clear_fault(&self) {
        self.state.lock().unwrap().rule = None;
    }

    /// Resets the recorded call log and injected fault counter to zero.
    pub fn reset_counts(&self) {
        let mut state = self.state.lock().unwrap();
        state.calls.clear();
        state.injected_faults = 0;
    }

    /// Every [`StoreOp`] seen so far, in call order.
    pub fn calls(&self) -> Vec<StoreOp> {
        self.state.lock().unwrap().calls.clone()
    }

    /// Number of calls that returned an injected fault.
    pub fn injected_faults(&self) -> usize {
        self.state.lock().unwrap().injected_faults
    }

    fn check(&self, op: StoreOp) -> Result<()> {
        let mut state = self.state.lock().unwrap();
        let idx = state.calls.len();
        state.calls.push(op);
        let fault = state.rule.as_ref().and_then(|rule| rule(idx, op));
        if let Some(kind) = fault {
            state.injected_faults += 1;
            return Err(kind.into_error());
        }
        Ok(())
    }
}

#[async_trait]
impl Backend for FaultyStore {
    async fn query(&self, sql: &str, limit: usize) -> Result<Table> {
        self.check(StoreOp::Query)?;
        self.inner.query(sql, limit).await
    }

    async fn create_run(&self, run: &NewRun<'_>) -> Result<()> {
        self.check(StoreOp::CreateRun)?;
        self.inner.create_run(run).await
    }

    async fn append(
        &self,
        target: heiko_store::Append<'_>,
        entries: &[Entry],
        usage: TurnUsage,
        plugins: &[(&str, TurnUsage)],
    ) -> Result<i64> {
        self.check(match target {
            heiko_store::Append::Idle(_) => StoreOp::AppendIdle,
            heiko_store::Append::Open { .. } | heiko_store::Append::Turn(_) => {
                StoreOp::AppendCharged
            }
        })?;
        self.inner.append(target, entries, usage, plugins).await
    }

    async fn plugin_costs(&self, run: &str) -> Result<Vec<PluginCost>> {
        self.check(StoreOp::PluginCosts)?;
        self.inner.plugin_costs(run).await
    }

    async fn charge_plugin(
        &self,
        plugin: &str,
        usage: TurnUsage,
    ) -> Result<()> {
        self.check(StoreOp::ChargePlugin)?;
        self.inner.charge_plugin(plugin, usage).await
    }

    async fn plugin_spend(&self, since: &str) -> Result<Vec<(String, f64)>> {
        self.check(StoreOp::PluginSpend)?;
        self.inner.plugin_spend(since).await
    }

    async fn transcript(&self, run: &str) -> Result<heiko_store::Transcript> {
        self.check(StoreOp::Transcript)?;
        self.inner.transcript(run).await
    }

    async fn first_prompt(
        &self,
        run: &str,
    ) -> Result<Option<heiko_store::UserMessage>> {
        self.check(StoreOp::FirstPrompt)?;
        self.inner.first_prompt(run).await
    }

    async fn timeline(&self, run: &str) -> Result<Vec<Entry>> {
        self.check(StoreOp::Timeline)?;
        self.inner.timeline(run).await
    }

    async fn records(&self, run: &str, plugin: &str) -> Result<Vec<String>> {
        self.check(StoreOp::Records)?;
        self.inner.records(run, plugin).await
    }

    async fn finish_run(
        &self,
        run: &str,
        model: &str,
        completion: &Completion,
    ) -> Result<()> {
        self.check(StoreOp::FinishRun)?;
        self.inner.finish_run(run, model, completion).await
    }

    async fn interrupt_running(&self) -> Result<Vec<String>> {
        self.check(StoreOp::InterruptRunning)?;
        self.inner.interrupt_running().await
    }

    async fn interrupted_sessions(&self) -> Result<Vec<String>> {
        self.check(StoreOp::InterruptedSessions)?;
        self.inner.interrupted_sessions().await
    }

    async fn set_title(&self, run: &str, title: &str) -> Result<()> {
        self.check(StoreOp::SetTitle)?;
        self.inner.set_title(run, title).await
    }

    async fn set_publication(
        &self,
        run: &str,
        publication: &str,
    ) -> Result<()> {
        self.check(StoreOp::SetPublication)?;
        self.inner.set_publication(run, publication).await
    }

    async fn publications(&self) -> Result<Vec<(String, String)>> {
        self.check(StoreOp::Publications)?;
        self.inner.publications().await
    }

    async fn reopen_run(&self, run: &str, model: &str) -> Result<ResumePoint> {
        self.check(StoreOp::ReopenRun)?;
        self.inner.reopen_run(run, model).await
    }

    async fn run(&self, run: &str) -> Result<Option<RunRecord>> {
        self.check(StoreOp::Run)?;
        self.inner.run(run).await
    }

    async fn launched(
        &self,
        request: heiko_store::RequestId,
    ) -> Result<Option<RunRecord>> {
        self.check(StoreOp::Run)?;
        self.inner.launched(request).await
    }

    async fn recent_sessions(&self, limit: u32) -> Result<Vec<RunRecord>> {
        self.check(StoreOp::RecentSessions)?;
        self.inner.recent_sessions(limit).await
    }

    async fn retained_runs(&self) -> Result<Vec<RunRecord>> {
        self.check(StoreOp::RetainedRuns)?;
        self.inner.retained_runs().await
    }

    async fn retention_entries(&self, run: &str) -> Result<Vec<(i64, String)>> {
        self.check(StoreOp::RetentionEntries)?;
        self.inner.retention_entries(run).await
    }

    async fn plugin_entries(
        &self,
        run: &str,
        plugin: &str,
    ) -> Result<Vec<(i64, String)>> {
        self.check(StoreOp::PluginEntries)?;
        self.inner.plugin_entries(run, plugin).await
    }

    async fn plugin_entries_everywhere(
        &self,
        plugin: &str,
    ) -> Result<Vec<(String, String)>> {
        self.check(StoreOp::PluginEntriesEverywhere)?;
        self.inner.plugin_entries_everywhere(plugin).await
    }

    async fn tokens_since(
        &self,
        owner: heiko_store::OwnerId,
        since: &str,
    ) -> Result<u64> {
        self.check(StoreOp::TokensSince)?;
        self.inner.tokens_since(owner, since).await
    }

    async fn spent_since(
        &self,
        since: &str,
    ) -> Result<Vec<heiko_store::Spend>> {
        self.check(StoreOp::TokensSince)?;
        self.inner.spent_since(since).await
    }
}
