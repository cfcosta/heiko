//! A model's mailbox (ADR 0056): its actor, taking one message at a
//! time, and the calls that drive hooks to their end.
//!
//! A call delivers its hook, then, while the hook awaits, carries out
//! the command it awaits outside the mailbox and delivers the answer, in
//! a later step. Between two of its steps any other message may be taken:
//! an action, another hook, a job's tick. What a step gives is carried
//! out before the next message is taken, so a step and its writes are
//! one. A call cancelled while its hook awaits delivers the cancel, which
//! the hook's await raises.
//!
//! The VM's part of a step runs on a thread that may block, with the
//! actor's lock held (ADR 0028): a plugin that keeps the CPU keeps that
//! thread and its own next steps, and nothing else of the host.

use std::{
    collections::{BTreeMap, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::{
    actor::{Actor, Answer, Ended, Message, Step},
    runtime::Executor,
};

/// What keeps what a mailbox does: each message as it is taken, each
/// step, and the model when no hook is under way.
#[async_trait]
pub trait Keep: Send + Sync {
    /// `message`, taken in a step: one the actor refused, as a cancel
    /// for a hook that ended, changed nothing, and is not taken.
    async fn taken(&self, _message: &Message) {}
    /// What a step did, once its commands were given; what the model's
    /// drawing drew of it, when it changed the model and the mailbox
    /// draws; and where the call it is of places what it keeps.
    async fn stepped(
        &self,
        _step: &Step,
        _drawn: Option<Result<Value, String>>,
        _place: Option<&str>,
    ) {
    }
    /// Whether the mailbox draws after a step that changed the model.
    fn draws(&self) -> bool {
        true
    }
    /// The model, with no hook under way: what a restart starts from.
    async fn quiet(&self, _model: &Value) {}
    /// A step ended with a hook under way: what it took is a restart's to
    /// take again.
    async fn busy(&self) {}
    /// Records what a step produced together with its quiet/busy transition.
    /// The default delegates to [`Self::stepped`] followed by [`Self::quiet`]
    /// or [`Self::busy`]; implementations that persist records may override
    /// this to commit the step atomically in one batch.
    async fn finish_step(
        &self,
        step: &Step,
        drawn: Option<Result<Value, String>>,
        place: Option<&str>,
        quiet: bool,
    ) {
        self.stepped(step, drawn, place).await;
        if quiet {
            self.quiet(&step.model).await;
        } else {
            self.busy().await;
        }
    }
    /// The commands a step gave could not be carried out.
    async fn not_given(&self, _why: &str) {}
}

/// Whether awaiting `command` should flush the durable replay journal
/// (ADR 0056). Pure, fast local reads keep their taken messages in memory
/// unless a later durable/external command suspends the hook, avoiding
/// dozens of throwaway SQLite writes on read-only startup scans.
pub(crate) fn needs_journal(command: &crate::actor::Command) -> bool {
    if command.op == "all" {
        return serde_json::from_value::<Vec<crate::actor::Command>>(
            command.args.clone(),
        )
        .map_or(true, |cmds| cmds.iter().any(needs_journal));
    }
    !matches!(
        command.op.as_str(),
        "files_read"
            | "files_list"
            | "files_image"
            | "files_frontmatter"
            | "files_roots"
            | "files_remote"
            | "files_decode_path"
            | "files_repository"
            | "files_repositories"
            | "store_get"
            | "store_get_many"
            | "store_list"
            | "store_search"
            | "app_store_get"
            | "app_store_get_many"
            | "app_store_list"
            | "app_store_search"
            | "project_store_get"
            | "project_store_get_many"
            | "project_store_list"
            | "project_store_search"
            | "project_stores"
            | "search_query"
            | "app_search_query"
            | "project_search_query"
            | "transcript"
            | "time_local"
            | "time_duration"
            | "time_parse"
            | "secret_has"
    )
}

/// Keeps nothing.
pub struct KeepNothing;

impl Keep for KeepNothing {}

/// Keeps the lines steps log, for whoever called to take.
#[derive(Default)]
pub struct KeepLogs(std::sync::Mutex<Vec<String>>);

impl KeepLogs {
    /// The lines logged since last taken.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().expect("not poisoned"))
    }
}

#[async_trait]
impl Keep for KeepLogs {
    async fn stepped(
        &self,
        step: &Step,
        _drawn: Option<Result<Value, String>>,
        _place: Option<&str>,
    ) {
        self.0
            .lock()
            .expect("not poisoned")
            .extend(step.logs.iter().cloned());
    }
}

/// Live `env` provider invoked on every post-step `view()` draw (ADR 0067).
type DrawEnv = Arc<dyn Fn() -> Value + Send + Sync>;

/// A model's actor, and the hooks it drives.
pub struct Mailbox {
    /// Owned by the lock: a step takes its guard to a thread that may
    /// block, as ADR 0028 has a blocking resource with state.
    actor: Arc<tokio::sync::Mutex<Actor>>,
    /// Plugin name for diagnostic logs.
    plugin: String,
    keep: Arc<dyn Keep>,
    next: AtomicU64,
    /// What it draws after a step that changed the model, and a live
    /// provider producing the `env` passed to `view()` on every draw
    /// (ADR 0067).
    drawing: Option<(Vec<String>, DrawEnv)>,
    /// Where each call under way places what it keeps, by hook id.
    places: std::sync::Mutex<std::collections::HashMap<String, String>>,
}

/// How long a drawing may take.
const DRAW_LIMIT: Duration = Duration::from_millis(200);

/// Runs `work` on the actor on a thread that may block, and gives the
/// actor back with what it made: a VM is busy with the CPU while it
/// runs, for as long as its deadline lets it, and the runtime's threads
/// are for what waits (ADR 0028). The lock stays held meanwhile, so
/// steps still go one at a time, in the order they asked.
async fn on_vm<T: Send + 'static>(
    actor: tokio::sync::OwnedMutexGuard<Actor>,
    work: impl FnOnce(&Actor) -> T + Send + 'static,
) -> Result<(tokio::sync::OwnedMutexGuard<Actor>, T), String> {
    tokio::task::spawn_blocking(move || {
        let made = work(&actor);
        (actor, made)
    })
    .await
    .map_err(|error| format!("the plugin's VM stopped: {error}"))
}

impl std::fmt::Debug for Mailbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Mailbox").finish_non_exhaustive()
    }
}

/// Maximum awaited command steps a single hook invocation may take.
const MAX_HOOK_STEPS: usize = 256;

/// Number of recent awaited host commands kept for step-limit diagnostics.
const RECENT_COMMANDS: usize = 8;

/// Maximum characters shown for a single command target in diagnostic logs.
const MAX_TARGET_CHARS: usize = 64;

/// Maximum wall-clock duration a single hook invocation may run.
const MAX_HOOK_WALL: Duration = Duration::from_secs(300);

/// Maximum duration for carrying out a step's given commands while holding
/// the actor lock.
const GIVE_LIMIT: Duration = Duration::from_secs(30);

fn truncate_target(text: &str) -> String {
    let mut chars = text.chars();
    let head: String = chars.by_ref().take(MAX_TARGET_CHARS).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

/// Formats an awaited host command into a concise, safe diagnostic label.
/// Never logs file contents, store values, HTTP bodies/headers, or secrets.
fn summarize_command(command: &crate::actor::Command) -> String {
    if command.op == "all" {
        if let Ok(inner) = serde_json::from_value::<Vec<crate::actor::Command>>(
            command.args.clone(),
        ) {
            let mut counts: BTreeMap<String, usize> = BTreeMap::new();
            for item in &inner {
                *counts.entry(item.op.clone()).or_default() += 1;
            }
            let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
            pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let breakdown = pairs
                .into_iter()
                .map(|(op, count)| format!("{op}×{count}"))
                .collect::<Vec<_>>()
                .join(", ");
            return if breakdown.is_empty() {
                "all(0)".to_owned()
            } else {
                format!("all({}: {breakdown})", inner.len())
            };
        }
        return "all".to_owned();
    }
    if let Some(obj) = command.args.as_object() {
        for key in ["path", "dir", "name", "key", "prefix", "project", "tool"] {
            if let Some(val) = obj.get(key).and_then(Value::as_str)
                && !val.is_empty()
            {
                return format!("{}({})", command.op, truncate_target(val));
            }
        }
    }
    command.op.clone()
}

fn format_step_limit_diagnostics(
    op_counts: &BTreeMap<String, usize>,
    recent: &VecDeque<String>,
) -> (String, String) {
    let mut pairs: Vec<(&str, usize)> =
        op_counts.iter().map(|(op, &n)| (op.as_str(), n)).collect();
    pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let ops = if pairs.is_empty() {
        "none".to_owned()
    } else {
        pairs
            .into_iter()
            .map(|(op, n)| format!("{op}={n}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let last = if recent.is_empty() {
        "none".to_owned()
    } else {
        recent.iter().cloned().collect::<Vec<_>>().join(", ")
    };
    (ops, last)
}

impl Mailbox {
    pub fn new(actor: Actor, keep: Arc<dyn Keep>) -> Self {
        let plugin = actor.name().to_owned();
        Self {
            actor: Arc::new(tokio::sync::Mutex::new(actor)),
            plugin,
            keep,
            next: AtomicU64::new(1),
            drawing: None,
            places: Default::default(),
        }
    }

    /// Draws `path` with a live `env` produced by `env` after each step
    /// that changes the model (ADR 0067).
    pub fn drawing(
        mut self,
        path: Vec<String>,
        env: impl Fn() -> Value + Send + Sync + 'static,
    ) -> Self {
        self.drawing = Some((path, Arc::new(env)));
        self
    }

    /// Runs the hook at `path` with `input` and `env` to its end: each of
    /// its steps may run for `limit`, and what it awaits is carried out by
    /// `executor`. A cancel delivers itself to the hook where it awaits.
    #[allow(clippy::too_many_arguments, reason = "one hook of one model")]
    pub async fn call(
        &self,
        path: Vec<String>,
        input: Value,
        env: Value,
        executor: &Executor,
        limit: Duration,
        cancel: &CancellationToken,
        place: Option<&str>,
    ) -> Ended {
        self.call_kept(path, input, env, executor, limit, cancel, place)
            .await
            .0
    }

    /// [`Self::call`], with the model as the step that ended the hook
    /// left it, when a step did: what this hook kept, whatever another
    /// message changes right after.
    #[allow(clippy::too_many_arguments, reason = "one hook of one model")]
    pub async fn call_kept(
        &self,
        path: Vec<String>,
        input: Value,
        env: Value,
        executor: &Executor,
        limit: Duration,
        cancel: &CancellationToken,
        place: Option<&str>,
    ) -> (Ended, Option<Value>) {
        let id = format!("h{}", self.next.fetch_add(1, Ordering::SeqCst));
        if let Some(place) = place {
            self.places
                .lock()
                .expect("not poisoned")
                .insert(id.clone(), place.to_owned());
        }
        let message = Message::Call {
            id: id.clone(),
            path,
            input,
            env,
        };
        let ended = self.drive(&id, message, executor, limit, cancel).await;
        self.places.lock().expect("not poisoned").remove(&id);
        ended
    }

    /// Takes `message` for the hook `id`, then what it awaits, to its end.
    async fn drive(
        &self,
        id: &str,
        mut message: Message,
        executor: &Executor,
        limit: Duration,
        cancel: &CancellationToken,
    ) -> (Ended, Option<Value>) {
        let id = id.to_owned();
        let hook_label = match &message {
            Message::Call { path, .. } if !path.is_empty() => path.join("."),
            Message::Call { .. } => "hook".to_owned(),
            Message::Answer { .. } | Message::Cancel { .. } => {
                format!("resumed({id})")
            }
        };
        let deadline = tokio::time::Instant::now() + MAX_HOOK_WALL;
        let mut steps = 0usize;
        let mut op_counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut recent: VecDeque<String> =
            VecDeque::with_capacity(RECENT_COMMANDS);
        loop {
            steps += 1;
            if steps > MAX_HOOK_STEPS {
                let (ops, last) =
                    format_step_limit_diagnostics(&op_counts, &recent);
                eprintln!(
                    "heiko-luau-plugins: {}'s {hook_label} exceeded the \
                     {MAX_HOOK_STEPS}-step limit (ops: {ops}; last: {last})",
                    self.plugin
                );
                let error = format!(
                    "the hook exceeded the {MAX_HOOK_STEPS}-step limit \
                     (plugin: {}; hook: {hook_label}; ops: {ops}; last: {last})",
                    self.plugin
                );
                return (Ended::Error { error }, None);
            }
            if tokio::time::Instant::now() >= deadline {
                let error = format!(
                    "the hook exceeded its {} s wall-clock budget",
                    MAX_HOOK_WALL.as_secs()
                );
                return (Ended::Error { error }, None);
            }
            let waits = match self
                .step(&message, executor, limit, Some(cancel))
                .await
            {
                Ok(mut step) => {
                    if let Some(ended) = step.ended.remove(&id) {
                        return (ended, Some(step.model));
                    }
                    // What it gave did not go in: its await raises why,
                    // rather than going on as if it had.
                    if let (Some(why), true) =
                        (&step.not_given, step.waits.contains_key(&id))
                    {
                        message = Answer::failed(why.clone()).to(&id);
                        continue;
                    }
                    step.waits.get(&id).cloned()
                }
                Err(error) => return (Ended::Error { error }, None),
            };
            let Some(command) = waits else {
                let error = "the hook neither ended nor awaits".into();
                return (Ended::Error { error }, None);
            };
            *op_counts.entry(command.op.clone()).or_default() += 1;
            if recent.len() == RECENT_COMMANDS {
                recent.pop_front();
            }
            recent.push_back(summarize_command(&command));
            // `allow` and `ask` observe run cancellation directly so they can
            // publish withdrawal records (`Record::Answered { Withdrawn }`) and
            // return their exact cancellation error before the command drops
            // (ADR 0067).
            message = if matches!(command.op.as_str(), "allow" | "ask") {
                tokio::select! {
                    biased;
                    () = tokio::time::sleep_until(deadline) => Message::Cancel {
                        id: id.clone(),
                        why: format!(
                            "the hook exceeded its {} s wall-clock budget",
                            MAX_HOOK_WALL.as_secs()
                        ),
                    },
                    answer = executor.run(&command) => answer.to(&id),
                }
            } else {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => Message::Cancel {
                        id: id.clone(),
                        why: "it was cancelled".into(),
                    },
                    () = tokio::time::sleep_until(deadline) => Message::Cancel {
                        id: id.clone(),
                        why: format!(
                            "the hook exceeded its {} s wall-clock budget",
                            MAX_HOOK_WALL.as_secs()
                        ),
                    },
                    answer = executor.run(&command) => answer.to(&id),
                }
            };
        }
    }

    /// Takes `message` in one step, and gives what it gave.
    async fn step(
        &self,
        message: &Message,
        executor: &Executor,
        limit: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<Step, String> {
        let actor = self.actor.clone().lock_owned().await;
        // The VM's part of the step, whole, off the runtime's threads:
        // the message taken, the model drawn if it changed, and whether
        // a hook is still under way.
        let drawing = self
            .drawing
            .as_ref()
            .filter(|_| self.keep.draws())
            .map(|(path, env)| (path.clone(), env()));
        let taken = message.clone();
        // A `Cancel` message or a failed `Answer` IS the delivery of
        // cancellation/error to the hook: let the VM unwind cleanly instead of
        // aborting delivery with the already-cancelled token.
        let cancel_vm = cancel
            .filter(|_| {
                !matches!(
                    message,
                    Message::Cancel { .. } | Message::Answer { ok: false, .. }
                )
            })
            .cloned();
        let (actor, ran) = on_vm(actor, move |actor| {
            let before = actor.model().ok();
            let step = actor.deliver_with_cancel(&taken, limit, cancel_vm)?;
            let drawn = drawing
                .filter(|_| step.changed)
                .map(|(path, env)| actor.draw(&path, None, &env, DRAW_LIMIT));
            let quiet = actor.waiting()?.is_empty();
            Ok::<_, String>((before, step, drawn, quiet))
        })
        .await?;
        let (before, mut step, mut drawn, quiet) = ran?;
        let given =
            match tokio::time::timeout(GIVE_LIMIT, executor.give(&step.given))
                .await
            {
                Ok(res) => res,
                Err(_) => Err(format!(
                    "carrying out the step's commands exceeded {} s",
                    GIVE_LIMIT.as_secs()
                )),
            };
        // A step is taken with its commands or not at all: the journal
        // keeps the message only once they were carried out, so a replay
        // never brings back a step the live mailbox rolled back.
        if given.is_ok() {
            self.keep.taken(message).await;
        }
        if let Err(why) = given {
            self.keep.not_given(&why).await;
            // A step is one with its writes (ADR 0056): roll the in-memory
            // actor model back to `before` so uncommitted mutations never
            // leak into subsequent steps or the persisted quiet checkpoint.
            if let Some(before) = before {
                let restored = before.clone();
                match on_vm(actor, move |actor| actor.restore(&restored)).await
                {
                    Ok((_, Ok(()))) => {
                        step.model = before;
                    }
                    Ok((_, Err(error))) | Err(error) => {
                        eprintln!(
                            "heiko-luau-plugins: rollback failed after give \
                             error ({why}): {error}"
                        );
                        return Err(format!(
                            "what the step gave was not carried out ({why}), \
                             and rolling back the plugin model failed: {error}"
                        ));
                    }
                }
            }
            step.changed = false;
            drawn = None;
            let why = format!("what the step gave was not carried out: {why}");
            for ended in step.ended.values_mut() {
                *ended = Ended::Error { error: why.clone() };
            }
            step.not_given = Some(why);
        }
        let place = self
            .places
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(message.id())
            .cloned();
        self.keep
            .finish_step(&step, drawn, place.as_deref(), quiet)
            .await;
        Ok(step)
    }

    /// What the drawing at `path` draws from the model as it is.
    pub async fn draw(
        &self,
        path: &[String],
        input: Option<&Value>,
        env: &Value,
        limit: Duration,
    ) -> Result<Value, String> {
        let actor = self.actor.clone().lock_owned().await;
        let (path, input, env) = (path.to_vec(), input.cloned(), env.clone());
        let (_actor, drawn) = on_vm(actor, move |actor| {
            actor.draw(&path, input.as_ref(), &env, limit)
        })
        .await?;
        drawn
    }

    /// The model as it is.
    pub async fn model(&self) -> Result<Value, String> {
        let actor = self.actor.clone().lock_owned().await;
        on_vm(actor, |actor| actor.model()).await?.1
    }

    /// Replaces the actor's in-memory model with `model` (e.g. when a new
    /// `Record::State` is stored externally while a run is live) so
    /// subsequent hooks operate on the latest state rather than clobbering it.
    pub async fn replace_model(&self, model: Value) -> Result<(), String> {
        let actor = self.actor.clone().lock_owned().await;
        let restored = model.clone();
        on_vm(actor, move |actor| actor.restore(&restored))
            .await?
            .1?;
        self.keep.quiet(&model).await;
        Ok(())
    }

    /// The mailbox of `actor`, made from the model it kept when no hook
    /// was under way, after taking again each of `log`, the messages taken
    /// since, in order: the same steps, so the hooks under way then are
    /// under way again, awaiting the same commands. What those steps gave
    /// was carried out already, and is not again; what they did is not
    /// kept again.
    pub fn replayed(
        actor: Actor,
        log: &[Message],
        keep: Arc<dyn Keep>,
        limit: Duration,
    ) -> Result<Self, String> {
        let mut highest = 0;
        for message in log {
            actor.deliver(message, limit)?;
            if let Some(n) = message
                .id()
                .strip_prefix('h')
                .and_then(|n| n.parse::<u64>().ok())
            {
                highest = highest.max(n);
            }
        }
        let mailbox = Self::new(actor, keep);
        mailbox.next.store(highest + 1, Ordering::SeqCst);
        Ok(mailbox)
    }

    /// The hooks under way, by id, and what each awaits.
    pub async fn waiting(
        &self,
    ) -> Result<std::collections::BTreeMap<String, crate::actor::Command>, String>
    {
        let actor = self.actor.clone().lock_owned().await;
        on_vm(actor, |actor| actor.waiting()).await?.1
    }

    /// Goes on with the hook `id`, under way with no call to drive it (as
    /// after a replay): carries out what it awaits, and what it awaits
    /// next, to its end.
    pub async fn resume(
        &self,
        id: &str,
        executor: &Executor,
        limit: Duration,
        cancel: &CancellationToken,
    ) -> Ended {
        let Some(command) = self
            .waiting()
            .await
            .ok()
            .and_then(|mut waiting| waiting.remove(id))
        else {
            return Ended::Error {
                error: format!("no hook {id} awaits"),
            };
        };
        let answer = executor.run(&command).await;
        self.drive(id, answer.to(id), executor, limit, cancel)
            .await
            .0
    }

    /// The answer `answer` to what `id` awaits, from outside a call: a
    /// person's answers to a form a hook asked, say.
    pub async fn answer(
        &self,
        id: &str,
        answer: Answer,
        executor: &Executor,
        limit: Duration,
    ) -> Result<Step, String> {
        self.step(&answer.to(id), executor, limit, None).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::actor::Command;

    #[test]
    fn summarize_command_formats_single_all_and_redacts_sensitive_fields() {
        let read = Command {
            op: "files_read".into(),
            args: json!({ "path": "/home/user/.claude/projects/a/chat.jsonl", "text": "secret body" }),
        };
        assert_eq!(
            summarize_command(&read),
            "files_read(/home/user/.claude/projects/a/chat.jsonl)"
        );

        let secret = Command {
            op: "secret_get".into(),
            args: json!({ "value": "top-secret-token", "headers": { "Authorization": "Bearer x" } }),
        };
        assert_eq!(summarize_command(&secret), "secret_get");

        let batch = Command {
            op: "all".into(),
            args: json!([
                { "op": "files_read", "args": { "path": "/a" } },
                { "op": "files_read", "args": { "path": "/b" } },
                { "op": "files_list", "args": { "path": "/c" } }
            ]),
        };
        assert_eq!(
            summarize_command(&batch),
            "all(3: files_read×2, files_list×1)"
        );
    }

    #[test]
    fn format_step_limit_diagnostics_sorts_ops_and_preserves_recent_order() {
        let mut counts = BTreeMap::new();
        counts.insert("files_list".into(), 10);
        counts.insert("files_remote".into(), 200);
        counts.insert("all".into(), 10);
        let recent = VecDeque::from([
            "files_remote(/a)".to_owned(),
            "files_remote(/b)".to_owned(),
        ]);
        let (ops, last) = format_step_limit_diagnostics(&counts, &recent);
        assert_eq!(ops, "files_remote=200, all=10, files_list=10");
        assert_eq!(last, "files_remote(/a), files_remote(/b)");
    }
}
