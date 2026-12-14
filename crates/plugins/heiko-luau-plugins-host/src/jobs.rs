//! A Luau plugin's jobs: work it does by itself, every so often, while
//! heiko runs. The host starts each one through its jobs (ADR 0044), so
//! the person sees it going; what its `ctx.state` keeps, and when it
//! last ran, is in a file of its own, and outlives a restart. A tick, a
//! job that runs more often than [`TICK_UNDER`], is not shown, and its
//! file is written only when its state changes.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
pub use heiko_luau_plugins::TICK_UNDER;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{
    registry::Registry,
    runtime::{Hook, JobRef},
    slots::context,
};

/// How often the host looks for jobs that are due: as often as the
/// shortest may run.
pub const LOOK: Duration = Duration::from_secs(1);

/// What a job keeps between runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    state: Value,
    /// When it last ran, in seconds since 1970.
    #[serde(default)]
    ran_at: u64,
}

/// Whether `name` is a safe single-component job identifier (ASCII
/// alphanumerics, `-`, `_`, 1..=64 bytes, no path separators or dots).
pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
}

fn file(dir: &Path, plugin: &str, job: &str) -> anyhow::Result<PathBuf> {
    if !valid_name(plugin) {
        anyhow::bail!("`{plugin}` is not a valid plugin name for a job file");
    }
    if !valid_name(job) {
        anyhow::bail!("`{job}` is not a valid job name");
    }
    Ok(dir.join(format!("{plugin}.{job}.json")))
}

async fn kept(dir: &Path, plugin: &str, job: &str) -> Kept {
    let Ok(path) = file(dir, plugin, job) else {
        return Kept::default();
    };
    tokio::fs::read_to_string(path)
        .await
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// Whether a job that runs `every` seconds and last ran at `ran_at` is
/// due at `now`.
pub fn due(ran_at: u64, every: u64, now: u64) -> bool {
    now.saturating_sub(ran_at) >= every
}

/// A job that is due: its plugin's name, its own, what it does, and how
/// often it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Due {
    pub plugin: String,
    pub job: String,
    pub label: String,
    pub every: u64,
}

/// The jobs of the active plugins that are due now, keeping their files
/// in `dir`; `ran` is when each last ran, read from its file the first
/// time, and each due one counts as run from now.
pub async fn due_now(
    registry: &Registry,
    dir: &Path,
    ran: &mut HashMap<(String, String), u64>,
) -> Vec<Due> {
    let mut due_now = Vec::new();
    let now = now();
    for active in registry.active().await {
        let plugin = &active.loaded.declaration.name;
        for job in &active.loaded.declaration.jobs {
            let key = (plugin.clone(), job.name.clone());
            let ran_at = match ran.get(&key) {
                Some(at) => *at,
                None => kept(dir, plugin, &job.name).await.ran_at,
            };
            if due(ran_at, job.every, now) {
                ran.insert(key, now);
                due_now.push(Due {
                    plugin: plugin.clone(),
                    job: job.name.clone(),
                    label: job.label.clone(),
                    every: job.every,
                });
            }
        }
    }
    due_now
}

struct TickVm {
    digest: String,
    mailbox: Arc<crate::mailbox::Mailbox>,
    logs: Arc<crate::mailbox::KeepLogs>,
}

struct TickEntry {
    state: Value,
    vm: Option<TickVm>,
}

/// What ticks left, by plugin and job, while heiko runs: a tick reads its
/// file once and reuses its warm actor VM while the plugin version stays
/// unchanged.
#[derive(Default)]
pub struct Ticks(std::sync::Mutex<HashMap<(String, String), TickEntry>>);

impl std::fmt::Debug for Ticks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ticks").finish_non_exhaustive()
    }
}

/// Runs `plugin`'s job `job` once, from what it kept in `dir` (a tick's
/// from `ticks`), and keeps what it left, reaching what `reach` gives a
/// job of a plugin with `uses.chats`. A job that fails still counts as
/// run: it waits its turn again, rather than fail again at once. Whether
/// it left a state other than the one it began with.
pub async fn run(
    registry: &Registry,
    plugin: &str,
    job: &str,
    dir: &Path,
    ticks: &Ticks,
    reach: JobRef,
    cancel: CancellationToken,
) -> anyhow::Result<bool> {
    let active = registry
        .plugin(plugin)
        .await
        .with_context(|| format!("{plugin} is not active"))?;
    let tick =
        active.loaded.declaration.jobs.iter().any(|declared| {
            declared.name == job && declared.every < TICK_UNDER
        });
    let key = (plugin.to_owned(), job.to_owned());
    let (remembered, cached_vm) = {
        let guard = ticks.0.lock().expect("not poisoned");
        match guard.get(&key) {
            Some(entry) if tick => {
                let vm = entry
                    .vm
                    .as_ref()
                    .filter(|vm| vm.digest == active.loaded.digest)
                    .map(|vm| (vm.mailbox.clone(), vm.logs.clone()));
                (Some(entry.state.clone()), vm)
            }
            _ => (None, None),
        }
    };
    let before = match remembered {
        Some(state) if tick => Kept { state, ran_at: 0 },
        _ => kept(dir, plugin, job).await,
    };
    let mut cx = context(registry, &active);
    // Its plugin's store of the app, the one its actions and pages use:
    // a job carries on what they began.
    cx.store = registry.store_of(&active.loaded.declaration, None).await;
    cx.app_store = cx.store.clone();
    cx.search = registry.search_of(&active.loaded.declaration, None);
    cx.app_search = cx.search.clone();
    cx.state = if before.state.is_null() {
        json!({})
    } else {
        before.state.clone()
    };
    cx.job = Some(reach);
    let began = cx.state.clone();
    let hook = Hook::Job(job.to_owned());
    let (outcome, tick_vm) = if tick {
        let vm = match cached_vm {
            Some(vm) => Ok(vm),
            None => {
                let modules = active.loaded.modules.clone();
                let entry_module = active.loaded.files.root.module;
                let model = cx.state.clone();
                let name = plugin.to_owned();
                tokio::task::spawn_blocking(move || {
                    crate::actor::Actor::new(&modules, entry_module, &model)
                        .map(|actor| actor.named(&name))
                })
                .await
                .map_err(|error| format!("the plugin's VM stopped: {error}"))
                .and_then(|res| res)
                .map(|actor| {
                    let logs = Arc::new(crate::mailbox::KeepLogs::default());
                    let mailbox = Arc::new(crate::mailbox::Mailbox::new(
                        actor,
                        logs.clone(),
                    ));
                    (mailbox, logs)
                })
            }
        };
        match vm {
            Ok((mailbox, logs)) => {
                let outcome = active
                    .loaded
                    .call_on_mailbox(
                        &mailbox,
                        &logs,
                        &hook,
                        Value::Null,
                        &cx,
                        registry.reach(&active, None, None, None),
                        cancel,
                    )
                    .await;
                let keep_vm = outcome.error.is_none().then(|| TickVm {
                    digest: active.loaded.digest.clone(),
                    mailbox,
                    logs,
                });
                (outcome, keep_vm)
            }
            Err(error) => (
                crate::runtime::Outcome {
                    value: Value::Null,
                    state: cx.state.clone(),
                    logs: Vec::new(),
                    error: Some(error),
                    raised: true,
                    wall: Duration::ZERO,
                },
                None,
            ),
        }
    } else {
        let outcome = active
            .loaded
            .call(
                &hook,
                Value::Null,
                &cx,
                registry.reach(&active, None, None, None),
                cancel,
            )
            .await;
        (outcome, None)
    };
    let after = Kept {
        state: outcome.state,
        ran_at: now(),
    };
    // A tick's time, state, and warm VM are kept in memory: written each
    // second, the file would only say it ran a second ago.
    if tick {
        ticks.0.lock().expect("not poisoned").insert(
            key,
            TickEntry {
                state: after.state.clone(),
                vm: tick_vm,
            },
        );
    }
    let changed = after.state != began;
    if !tick || after.state != before.state {
        let target = file(dir, plugin, job)?;
        let bytes = serde_json::to_vec(&after)?;
        heiko_ai::files::write_private_async(&target, &bytes).await?;
    }
    match outcome.error {
        Some(error) => anyhow::bail!("{plugin}'s job {job}: {error}"),
        None => Ok(changed),
    }
}
