//! Compacting an idle chat before its prompt cache lapses
//! (`docs/reference/compaction.md`, "Idle compaction"): as Claude Code
//! does, a long chat left idle is summarized shortly before the cache
//! that holds it lapses, in its own conversation, so the summary reads
//! the chat from cache, and the person's next message starts from it
//! instead of resending everything uncached.

use heiko_agent::agent::Compacted;
use heiko_ai::{responses::request::Settings, ws::io::driver::CacheLapse};
use heiko_ui_plugin::compaction::{COMPACTION, IdlePolicy};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::*;

/// What the host knows of a chat between its turns, to compact it while
/// it is idle.
#[derive(Debug, Default)]
pub(super) struct Idle {
    /// Counts the chat's turn ends: a timer set at an earlier one is
    /// stale.
    generation: u64,
    /// The settings its last request went with, which the compaction
    /// sends with to read its cache.
    request: Option<Settings>,
    /// The context its last request held, with what it answered.
    tokens: u64,
    /// The compaction going on: how to stop it, and a token cancelled when
    /// it finishes.
    compacting: Option<(CancellationToken, CancellationToken)>,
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
                    .is_some_and(|idle| idle.compacting.is_none())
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
        rt.entry(run).idle.get_or_insert_with(Idle::default).tokens =
            usage.input + usage.cache_read + usage.cache_write + usage.output;
    }

    /// Notes the settings `run`'s last request went with.
    pub(super) fn run_ended(
        run_table: &Mutex<super::RunTable>,
        run: &RunId,
        request: Settings,
    ) {
        let mut rt = run_table.lock().expect("not poisoned");
        evict_idle_if_full(&mut rt, run);
        rt.entry(run).idle.get_or_insert_with(Idle::default).request =
            Some(request);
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
            let entry = rt.entry(run).idle.get_or_insert_with(Idle::default);
            entry.generation += 1;
            entry.generation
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

    /// Idle compaction timing and size policy from the active
    /// `heiko.compaction` slot, falling back to [`IdlePolicy::default`].
    fn idle_policy(&self) -> IdlePolicy {
        let filler = self.slots.lock().expect("not poisoned").get(&COMPACTION);
        filler.map(|c| c.idle()).unwrap_or_default()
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
            let model_id = entry.request.as_ref()?.model.clone();
            let window = self
                .models()
                .find(&model_id)
                .map(|m| m.context)
                .or_else(|| find(&model_id).map(|m| m.context_window))?;
            let worth = entry.generation == generation
                && policy.worth_compacting(entry.tokens, window);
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
            let Some(request) = entry.request.clone() else {
                return Ok(None);
            };
            // A message that came since stops it before it starts: it
            // moved the generation on under this lock.
            if entry.compacting.is_some()
                || generation.is_some_and(|at| at != entry.generation)
            {
                return Ok(None);
            }
            entry.compacting = Some((cancel.clone(), done.clone()));
            request
        };
        let _done = done.drop_guard();
        let compacted = self.compact_with(run, request, cancel).await;
        if let Some(idle) = self
            .run_table()
            .get_mut(run)
            .and_then(|entry| entry.idle.as_mut())
        {
            idle.compacting = None;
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
            let entry = rt.entry(run).idle.get_or_insert_with(Idle::default);
            entry.generation += 1;
            entry.compacting.clone()
        };
        if let Some((cancel, done)) = compacting {
            cancel.cancel();
            done.cancelled().await;
        }
    }
}
