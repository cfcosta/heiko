//! Compacting an idle chat before its prompt cache lapses
//! (`docs/reference/compaction.md`, "Idle compaction"): as Claude Code
//! does, a long chat left idle is summarized shortly before the cache
//! that holds it lapses, in its own conversation, so the summary reads
//! the chat from cache, and the person's next message starts from it
//! instead of resending everything uncached.

use std::time::Duration;

use heiko_agent::agent::Compacted;
use heiko_ai::{responses::request::Settings, ws::io::driver::CacheLapse};
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::*;

/// Policy controlling when an idle chat is compacted before its prompt
/// cache lapses. Defaults match Claude Code's timing: fire at 90% of the
/// cache window, abort if the timer fires more than 60s late, and only
/// compact chats using at least 50% of the model context window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IdlePolicy {
    /// Fraction of the cache window (`0.0..=1.0`) at which idle compaction fires.
    pub fire_at: f64,
    /// Maximum seconds a delayed timer may still compact before aborting.
    pub late_secs: u64,
    /// Minimum fraction of the model context window (`0.0..=1.0`) worth compacting.
    pub min_window_fraction: f64,
}

impl Default for IdlePolicy {
    fn default() -> Self {
        Self {
            fire_at: 0.9,
            late_secs: 60,
            min_window_fraction: 0.5,
        }
    }
}

impl IdlePolicy {
    /// Fraction clamped to `[0.0, 1.0]` (falling back to `0.9` if non-finite).
    pub fn fire_fraction(self) -> f64 {
        if self.fire_at.is_finite() {
            self.fire_at.clamp(0.0, 1.0)
        } else {
            Self::default().fire_at
        }
    }

    /// Maximum tolerated wakeup delay before skipping idle compaction.
    pub fn late(self) -> Duration {
        Duration::from_secs(self.late_secs)
    }

    /// Whether a chat holding `tokens` on a model with context `window` is
    /// large enough to be worth compacting while idle.
    pub fn worth_compacting(self, tokens: u64, window: u64) -> bool {
        let fraction = if self.min_window_fraction.is_finite() {
            self.min_window_fraction.clamp(0.0, 1.0)
        } else {
            Self::default().min_window_fraction
        };
        let threshold = (window as f64 * fraction).floor() as u64;
        tokens >= threshold
    }
}

enum IdleInput {
    RecordTokens(u64),
    RecordRequest(Box<Settings>),
    BumpGeneration,
    TryStartCompacting {
        expected_generation: Option<u64>,
        cancel: CancellationToken,
        done: CancellationToken,
    },
    FinishCompacting,
}

#[derive(Default)]
struct IdleMachine {
    /// Set by `TryStartCompacting` when the transition to `Compacting`
    /// succeeded, consumed immediately by [`Idle::try_start_compacting`].
    started: Option<Settings>,
}

#[state_machine(initial = "State::dormant(0, 0)")]
impl IdleMachine {
    #[state]
    fn dormant(
        &mut self,
        generation: &mut u64,
        tokens: &mut u64,
        event: &IdleInput,
    ) -> Outcome<State> {
        self.started = None;
        match event {
            IdleInput::RecordTokens(t) => {
                *tokens = *t;
                Handled
            }
            IdleInput::RecordRequest(request) => {
                Transition(State::armed(*generation, *tokens, request.clone()))
            }
            IdleInput::BumpGeneration => {
                *generation += 1;
                Handled
            }
            IdleInput::TryStartCompacting { .. }
            | IdleInput::FinishCompacting => Handled,
        }
    }

    #[state]
    fn armed(
        &mut self,
        generation: &mut u64,
        tokens: &mut u64,
        request: &mut Box<Settings>,
        event: &IdleInput,
    ) -> Outcome<State> {
        self.started = None;
        match event {
            IdleInput::RecordTokens(t) => {
                *tokens = *t;
                Handled
            }
            IdleInput::RecordRequest(next) => {
                *request = next.clone();
                Handled
            }
            IdleInput::BumpGeneration => {
                *generation += 1;
                Handled
            }
            IdleInput::TryStartCompacting {
                expected_generation,
                cancel,
                done,
            } => {
                if expected_generation.is_some_and(|at| at != *generation) {
                    return Handled;
                }
                self.started = Some((**request).clone());
                Transition(State::compacting(
                    *generation,
                    *tokens,
                    request.clone(),
                    cancel.clone(),
                    done.clone(),
                ))
            }
            IdleInput::FinishCompacting => Handled,
        }
    }

    #[state]
    fn compacting(
        &mut self,
        generation: &mut u64,
        tokens: &mut u64,
        request: &mut Box<Settings>,
        _cancel: &mut CancellationToken,
        _done: &mut CancellationToken,
        event: &IdleInput,
    ) -> Outcome<State> {
        self.started = None;
        match event {
            IdleInput::RecordTokens(t) => {
                *tokens = *t;
                Handled
            }
            IdleInput::RecordRequest(next) => {
                *request = next.clone();
                Handled
            }
            IdleInput::BumpGeneration => {
                *generation += 1;
                Handled
            }
            IdleInput::FinishCompacting => {
                Transition(State::armed(*generation, *tokens, request.clone()))
            }
            // Re-entrant compaction is ignored while already compacting.
            IdleInput::TryStartCompacting { .. } => Handled,
        }
    }
}

/// What the host knows of a chat between its turns, to compact it while
/// it is idle: `Dormant` → `Armed` ↔ `Compacting`.
pub(super) struct Idle(StateMachine<IdleMachine>);

impl Default for Idle {
    fn default() -> Self {
        Self(IdleMachine::default().state_machine())
    }
}

impl Idle {
    pub(super) fn is_compacting(&self) -> bool {
        matches!(self.0.state(), State::Compacting { .. })
    }

    pub(super) fn generation(&self) -> u64 {
        match self.0.state() {
            State::Dormant { generation, .. }
            | State::Armed { generation, .. }
            | State::Compacting { generation, .. } => *generation,
        }
    }

    pub(super) fn tokens(&self) -> u64 {
        match self.0.state() {
            State::Dormant { tokens, .. }
            | State::Armed { tokens, .. }
            | State::Compacting { tokens, .. } => *tokens,
        }
    }

    pub(super) fn model(&self) -> Option<&str> {
        match self.0.state() {
            State::Armed { request, .. }
            | State::Compacting { request, .. } => Some(request.model.as_str()),
            State::Dormant { .. } => None,
        }
    }

    pub(super) fn record_tokens(&mut self, tokens: u64) {
        self.0.handle(&IdleInput::RecordTokens(tokens));
    }

    pub(super) fn record_request(&mut self, request: Settings) {
        self.0.handle(&IdleInput::RecordRequest(Box::new(request)));
    }

    pub(super) fn bump_generation(&mut self) -> u64 {
        self.0.handle(&IdleInput::BumpGeneration);
        self.generation()
    }

    pub(super) fn try_start_compacting(
        &mut self,
        expected_generation: Option<u64>,
        cancel: CancellationToken,
        done: CancellationToken,
    ) -> Option<Settings> {
        self.0.handle(&IdleInput::TryStartCompacting {
            expected_generation,
            cancel,
            done,
        });
        self.0.started.clone()
    }

    pub(super) fn finish_compacting(&mut self) {
        self.0.handle(&IdleInput::FinishCompacting);
    }

    pub(super) fn stop_compacting(
        &mut self,
    ) -> Option<(CancellationToken, CancellationToken)> {
        self.0.handle(&IdleInput::BumpGeneration);
        match self.0.state() {
            State::Compacting { _cancel, _done, .. } => {
                Some((_cancel.clone(), _done.clone()))
            }
            _ => None,
        }
    }
}

/// When to compact an idle chat whose cache lapses as `lapse` says,
/// under `policy`.
pub fn fire_at_with(lapse: &CacheLapse, policy: IdlePolicy) -> Instant {
    lapse.last_used
        + lapse
            .at
            .saturating_duration_since(lapse.last_used)
            .mul_f64(policy.fire_fraction())
}

/// When to compact an idle chat whose cache lapses as `lapse` says,
/// under the default [`IdlePolicy`].
pub fn fire_at(lapse: &CacheLapse) -> Instant {
    fire_at_with(lapse, IdlePolicy::default())
}

/// Whether a chat whose last request held `tokens`, on a model with
/// `window`, is worth compacting while idle under the default [`IdlePolicy`].
pub fn worth_compacting(tokens: u64, window: u64) -> bool {
    IdlePolicy::default().worth_compacting(tokens, window)
}

/// Maximum idle-compaction tracking entries retained in memory at once.
const MAX_IDLE: usize = 256;

fn evict_idle_if_full(rt: &mut super::RunTable, keep: &RunId) {
    if rt.idle_len() < MAX_IDLE
        || rt.get(keep).is_some_and(|entry| entry.idle.is_some())
    {
        return;
    }
    let evict = rt
        .iter()
        .find(|(id, entry)| {
            *id != keep
                && entry
                    .idle
                    .as_ref()
                    .is_some_and(|idle| !idle.is_compacting())
        })
        .map(|(id, _)| id.clone());
    if let Some(evict) = evict
        && let Some(entry) = rt.get_mut(&evict)
    {
        entry.idle = None;
    }
}

impl Host {
    /// Notes what a turn of `run` left: the context its request held,
    /// with the reply.
    pub(super) fn turn_ended(
        run_table: &Mutex<super::RunTable>,
        run: &RunId,
        usage: &heiko_ai::message::Usage,
    ) {
        let mut rt = run_table.lock().expect("not poisoned");
        evict_idle_if_full(&mut rt, run);
        rt.entry(run)
            .idle
            .get_or_insert_with(Idle::default)
            .record_tokens(
                usage.input
                    + usage.cache_read
                    + usage.cache_write
                    + usage.output,
            );
    }

    /// Notes the settings `run`'s last request went with.
    pub(super) fn run_ended(
        run_table: &Mutex<super::RunTable>,
        run: &RunId,
        request: Settings,
    ) {
        let mut rt = run_table.lock().expect("not poisoned");
        evict_idle_if_full(&mut rt, run);
        rt.entry(run)
            .idle
            .get_or_insert_with(Idle::default)
            .record_request(request);
    }

    /// Watches `run`, a chat whose turn just ended, while it is idle: if
    /// it is worth it, it is compacted shortly before its prompt cache
    /// lapses, unless it goes on first. A later turn's end starts a new
    /// watch.
    pub fn watch_idle(self: &Arc<Self>, run: &RunId) {
        if self.is_sub_agent(run) {
            return;
        }
        let generation = {
            let mut rt = self.run_table();
            evict_idle_if_full(&mut rt, run);
            rt.entry(run)
                .idle
                .get_or_insert_with(Idle::default)
                .bump_generation()
        };
        let (host, run) = (Arc::downgrade(self), run.clone());
        self.runtime.spawn(async move {
            let (fire, policy) = {
                let Some(host) = host.upgrade() else {
                    return;
                };
                host.settle(&run).await;
                let policy = host.idle_policy();
                match host.idle_lapse(&run, generation, policy).await {
                    Some(lapse) => (fire_at_with(&lapse, policy), policy),
                    None => return,
                }
            };
            // The host is not held while the chat sleeps.
            tokio::time::sleep_until(fire).await;
            let Some(host) = host.upgrade() else {
                return;
            };
            // Its cache must still be there, the chat idle since.
            let Some(lapse) = host.idle_lapse(&run, generation, policy).await
            else {
                return;
            };
            if Instant::now() > fire + policy.late()
                || Instant::now() >= lapse.at
            {
                return;
            }
            if let Err(error) =
                host.compact_watched(&run, Some(generation)).await
            {
                eprintln!(
                    "heiko-ui: an idle chat could not be compacted: {error:#}"
                );
            }
        });
    }

    /// Idle compaction timing and size policy.
    fn idle_policy(&self) -> IdlePolicy {
        IdlePolicy::default()
    }

    /// When `run`'s cache lapses, while the watch set at `generation` is
    /// the latest, the chat is idle, still takes messages, and is worth
    /// compacting. `None` otherwise.
    async fn idle_lapse(
        &self,
        run: &RunId,
        generation: u64,
        policy: IdlePolicy,
    ) -> Option<CacheLapse> {
        let (model_id, worth) = {
            let rt = self.run_table();
            let entry = rt.get(run)?.idle.as_ref()?;
            let model_id = entry.model()?.to_owned();
            let window = self
                .models()
                .find(&model_id)
                .map(|m| m.context)
                .or_else(|| find(&model_id).map(|m| m.context_window))?;
            let worth = entry.generation() == generation
                && policy.worth_compacting(entry.tokens(), window);
            (model_id, worth)
        };
        if !worth
            || self.is_running(run)
            || self.ending_of(run).await.ok()?.is_some()
        {
            return None;
        }
        self.provider_for(&model_id)?.cache_lapse(&run.0).await
    }

    /// Compacts `run`, an idle chat, in its own conversation, sent as its
    /// last request was so it reads that request's prompt cache: what
    /// the plugins that take part make of it ([`heiko_agent::plugin::Plugin::start_idle`]).
    /// Its events go to the interface like a run's. A message for it
    /// stops it ([`Self::stop_compacting`]). `None` when no plugin
    /// compacted it, or nothing was known of its last request.
    pub async fn compact_idle(
        &self,
        run: &RunId,
    ) -> anyhow::Result<Option<Compacted>> {
        self.compact_watched(run, None).await
    }

    /// [`Self::compact_idle`], for the watch set at `generation`, if
    /// any: unless a message came since.
    async fn compact_watched(
        &self,
        run: &RunId,
        generation: Option<u64>,
    ) -> anyhow::Result<Option<Compacted>> {
        let cancel = CancellationToken::new();
        let done = CancellationToken::new();
        let request = {
            let mut rt = self.run_table();
            let Some(entry) =
                rt.get_mut(run).and_then(|entry| entry.idle.as_mut())
            else {
                return Ok(None);
            };
            let Some(request) = entry.try_start_compacting(
                generation,
                cancel.clone(),
                done.clone(),
            ) else {
                return Ok(None);
            };
            request
        };
        let _done = done.drop_guard();
        let compacted = self.compact_with(run, request, cancel).await;
        if let Some(idle) = self
            .run_table()
            .get_mut(run)
            .and_then(|entry| entry.idle.as_mut())
        {
            idle.finish_compacting();
        }
        compacted
    }

    async fn compact_with(
        &self,
        run: &RunId,
        request: Settings,
        cancel: CancellationToken,
    ) -> anyhow::Result<Option<Compacted>> {
        let repo = self.slot_of_run(run).await?;
        let choice =
            ModelChoice::new(request.model.clone(), self.choice_of(run).effort);
        let kind = heiko_ui_plugin::RunKind::Chat;
        let registered = self.registered(&repo).await;
        let window = self
            .models()
            .find(&choice.model)
            .map(|option| option.context)
            .or_else(|| find(&choice.model).map(|model| model.context_window));
        // The run's own instructions, so it reads the run's prompt cache.
        let agent = {
            let base = self
                .base
                .clone()
                .instructions(registered.instructions(kind));
            for_model(base, &choice, window, self.record_for(&repo.name), None)
        };
        let ctx = registered.run(kind, &choice, Services::default(), &[]);
        let agent = registered.agent_plugins(agent, &ctx).await?;
        // Its events go where a run's do; a stopped compaction's failures
        // are only that it stopped.
        let (sender, mut receiver) = mpsc::channel(64);
        let (events, stopped) = (self.events.clone(), cancel.clone());
        let forward = self.runtime.spawn(async move {
            while let Some(event) = receiver.recv().await {
                if stopped.is_cancelled()
                    && matches!(event, RunEvent::PluginError { .. })
                {
                    continue;
                }
                let _ = events.send(event);
            }
        });
        let compacted = agent
            .resume(run)
            .compact_idle(request, &self.store, Some(sender), cancel.clone())
            .await;
        let _ = forward.await;
        match compacted {
            Err(_) if cancel.is_cancelled() => Ok(None),
            compacted => Ok(compacted?),
        }
    }

    /// A message for `run`: the watch set at its last turn's end is
    /// stale, and an idle compaction under way stops, and is waited for,
    /// so the chat goes on from its transcript as that left it, stored or
    /// not.
    pub(super) async fn stop_compacting(&self, run: &RunId) {
        let compacting = {
            let mut rt = self.run_table();
            rt.entry(run)
                .idle
                .get_or_insert_with(Idle::default)
                .stop_compacting()
        };
        if let Some((cancel, done)) = compacting {
            cancel.cancel();
            done.cancelled().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn sample_settings(model: &str) -> Settings {
        Settings {
            speed: Default::default(),
            model: model.to_owned(),
            instructions: None,
            tools: Vec::new(),
            reasoning: None,
            text_format: None,
            max_output_tokens: None,
            lineage: None,
        }
    }

    struct IdleModel {
        idle: Idle,
        generation: u64,
        tokens: u64,
        model: Option<String>,
        compacting: bool,
    }

    impl IdleModel {
        fn new() -> Self {
            Self {
                idle: Idle::default(),
                generation: 0,
                tokens: 0,
                model: None,
                compacting: false,
            }
        }

        fn check(&self) {
            assert_eq!(self.idle.generation(), self.generation);
            assert_eq!(self.idle.tokens(), self.tokens);
            assert_eq!(self.idle.model(), self.model.as_deref());
            assert_eq!(self.idle.is_compacting(), self.compacting);
            // Compaction is impossible without a recorded request.
            if self.model.is_none() {
                assert!(!self.idle.is_compacting());
            }
        }
    }

    #[hegel::state_machine]
    impl IdleModel {
        #[rule(weight = 3)]
        fn record_tokens(&mut self, tc: TestCase) {
            let tokens = tc.draw(gs::integers::<u64>().max_value(200_000));
            self.idle.record_tokens(tokens);
            self.tokens = tokens;
            self.check();
        }

        #[rule(weight = 3)]
        fn record_request(&mut self, tc: TestCase) {
            let n = tc.draw(gs::integers::<u8>().max_value(4));
            let model = format!("gpt-5.{n}");
            self.idle.record_request(sample_settings(&model));
            self.model = Some(model);
            self.check();
        }

        #[rule(weight = 3)]
        fn bump_generation(&mut self, _tc: TestCase) {
            let g = self.idle.bump_generation();
            self.generation += 1;
            assert_eq!(g, self.generation);
            self.check();
        }

        #[rule(weight = 4)]
        fn try_start_compacting(&mut self, tc: TestCase) {
            let expected = match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => None,
                1 => Some(self.generation),
                _ => Some(self.generation.saturating_sub(1)),
            };
            let started = self.idle.try_start_compacting(
                expected,
                CancellationToken::new(),
                CancellationToken::new(),
            );
            let should_start = self.model.is_some()
                && !self.compacting
                && expected.is_none_or(|at| at == self.generation);
            assert_eq!(started.is_some(), should_start);
            if should_start {
                self.compacting = true;
            }
            self.check();
        }

        #[rule(weight = 3)]
        fn finish_compacting(&mut self, _tc: TestCase) {
            self.idle.finish_compacting();
            self.compacting = false;
            self.check();
        }

        #[rule(weight = 2)]
        fn stop_compacting(&mut self, _tc: TestCase) {
            let tokens = self.idle.stop_compacting();
            self.generation += 1;
            assert_eq!(tokens.is_some(), self.compacting);
            self.check();
        }
    }

    #[hegel::test(test_cases = 200)]
    fn idle_state_machine_laws(tc: TestCase) {
        hegel::stateful::machine(IdleModel::new()).steps(25).run(tc);
    }

    #[test]
    fn idle_compacting_guards_and_stale_generation() {
        let mut idle = Idle::default();
        // Cannot start compacting while Dormant (no request recorded).
        assert!(
            idle.try_start_compacting(
                None,
                CancellationToken::new(),
                CancellationToken::new()
            )
            .is_none()
        );
        idle.record_request(sample_settings("gpt-5.4"));
        let g1 = idle.bump_generation();
        let g2 = idle.bump_generation();
        // Stale generation is rejected.
        assert!(
            idle.try_start_compacting(
                Some(g1),
                CancellationToken::new(),
                CancellationToken::new()
            )
            .is_none()
        );
        // Matching generation starts compaction; re-entrant call is ignored.
        assert!(
            idle.try_start_compacting(
                Some(g2),
                CancellationToken::new(),
                CancellationToken::new()
            )
            .is_some()
        );
        assert!(idle.is_compacting());
        assert!(
            idle.try_start_compacting(
                None,
                CancellationToken::new(),
                CancellationToken::new()
            )
            .is_none()
        );
        // Stop advances generation and returns cancel/done tokens; finish
        // returns to Armed.
        assert!(idle.stop_compacting().is_some());
        assert_eq!(idle.generation(), g2 + 1);
        idle.finish_compacting();
        assert!(!idle.is_compacting());
    }
}
