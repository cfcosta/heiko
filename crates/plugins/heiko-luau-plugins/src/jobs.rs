//! Each declared job has one schedule and one model. A due job owns
//! the slot until it finishes or its task is dropped.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
use heiko_ui_plugin::Conversations;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio_util::sync::CancellationToken;

use crate::{
    JobSpec,
    place::Site,
    registry::Registry,
    runtime::{Hook, HookVm, JobRef},
};

pub(crate) const LOOK: Duration = Duration::from_secs(1);

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    state: Value,
    ran_at: u64,
}

impl Kept {
    async fn read(path: &Path) -> anyhow::Result<Option<Self>> {
        match tokio::fs::read(path).await {
            Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(None)
            }
            Err(error) => Err(error.into()),
        }
    }
}

enum Next {
    Invoke(Option<Kept>),
    Save {
        kept: Kept,
        report: Result<bool, String>,
    },
}

struct Retry {
    at: u64,
    delay: u64,
}

struct Slot {
    next: Next,
    vm: Option<HookVm>,
    retry: Option<Retry>,
}

impl Slot {
    fn ready(&self, spec: &JobSpec, at: u64) -> bool {
        self.retry.as_ref().is_none_or(|r| at >= r.at)
            && match &self.next {
                Next::Invoke(Some(kept)) => {
                    at.saturating_sub(kept.ran_at) >= spec.every.get()
                }
                Next::Invoke(None) | Next::Save { .. } => true,
            }
    }
}

enum Entry {
    LoadAt(u64),
    Open(Arc<Mutex<Slot>>),
}

impl Entry {
    async fn claim(
        &mut self,
        path: &Path,
        at: u64,
    ) -> Option<OwnedMutexGuard<Slot>> {
        match self {
            Self::Open(slot) => slot.clone().try_lock_owned().ok(),
            Self::LoadAt(retry) if at < *retry => None,
            Self::LoadAt(retry) => match Kept::read(path).await {
                Ok(kept) => {
                    let slot = Arc::new(Mutex::new(Slot {
                        next: Next::Invoke(kept),
                        vm: None,
                        retry: None,
                    }));
                    *self = Self::Open(slot.clone());
                    Some(slot.lock_owned().await)
                }
                Err(error) => {
                    eprintln!("Cannot load job {}: {error:#}", path.display());
                    *retry = at.saturating_add(60);
                    None
                }
            },
        }
    }

    fn unfinished(&self) -> bool {
        match self {
            Self::LoadAt(_) => false,
            Self::Open(slot) => match slot.try_lock() {
                Ok(slot) => matches!(slot.next, Next::Save { .. }),
                Err(_) => true,
            },
        }
    }
}

struct Spec {
    plugin: String,
    digest: String,
    job: JobSpec,
    file: PathBuf,
}

pub struct Schedule {
    dir: PathBuf,
    jobs: HashMap<String, (Arc<Spec>, Entry)>,
}

impl Schedule {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            jobs: HashMap::new(),
        }
    }

    pub async fn due_at(&mut self, registry: &Registry, at: u64) -> Vec<Due> {
        let mut live = HashSet::new();
        for active in registry.active().await {
            let declaration = &active.loaded.declaration;
            let plugin = &declaration.name;
            for job in &declaration.jobs {
                let id = format!("{plugin}/{}", job.name);
                let spec = || {
                    Arc::new(Spec {
                        plugin: plugin.clone(),
                        digest: active.loaded.digest.clone(),
                        job: job.clone(),
                        file: self
                            .dir
                            .join(format!("{plugin}.{}.json", job.name)),
                    })
                };
                let (current, _) = self
                    .jobs
                    .entry(id.clone())
                    .or_insert_with(|| (spec(), Entry::LoadAt(0)));
                if current.digest != active.loaded.digest {
                    *current = spec();
                }
                live.insert(id);
            }
        }
        // Disabling a package must not discard a write owed by its last call.
        self.jobs
            .retain(|id, (_, entry)| live.contains(id) || entry.unfinished());

        let mut ready = Vec::new();
        for (spec, entry) in self.jobs.values_mut() {
            if let Some(slot) = entry.claim(&spec.file, at).await
                && slot.ready(&spec.job, at)
            {
                ready.push(Due {
                    registry: registry.clone(),
                    spec: spec.clone(),
                    at,
                    slot,
                });
            }
        }
        ready
    }
}

pub struct Due {
    registry: Registry,
    spec: Arc<Spec>,
    at: u64,
    slot: OwnedMutexGuard<Slot>,
}

impl Due {
    pub fn id(&self) -> String {
        format!("{}/{}", self.spec.plugin, self.spec.job.name)
    }

    pub fn label(&self) -> String {
        format!("{}: {}", self.spec.plugin, self.spec.job.label)
    }

    pub fn is_tick(&self) -> bool {
        self.spec.job.is_tick()
    }

    pub async fn run(
        mut self,
        conversations: Option<Arc<dyn Conversations>>,
        cancel: CancellationToken,
    ) -> anyhow::Result<bool> {
        let started = std::time::Instant::now();
        let result = self.advance(conversations, cancel).await;
        self.slot.retry = if result.is_err()
            && (self.is_tick() || matches!(self.slot.next, Next::Save { .. }))
        {
            let delay = self
                .slot
                .retry
                .as_ref()
                .map_or(5, |r| (2 * r.delay).min(60));
            let done = self.at.saturating_add(started.elapsed().as_secs());
            Some(Retry {
                at: done.saturating_add(delay),
                delay,
            })
        } else {
            None
        };
        result.with_context(|| format!("running {}", self.id()))
    }

    async fn advance(
        &mut self,
        conversations: Option<Arc<dyn Conversations>>,
        cancel: CancellationToken,
    ) -> anyhow::Result<bool> {
        loop {
            match &mut self.slot.next {
                Next::Invoke(before) => {
                    let Some(active) = self
                        .registry
                        .plugin(&self.spec.plugin, crate::Scope::App)
                        .filter(|active| {
                            active.loaded.digest == self.spec.digest
                        })
                    else {
                        return Ok(false);
                    };
                    let reach = JobRef {
                        stores: self.registry.stores(),
                        searches: Some(self.registry.searches()),
                        conversations: conversations.clone(),
                    };
                    let mut cx =
                        self.registry.context(&active, Site::Job(reach)).await;
                    cx.state = before
                        .as_ref()
                        .map_or_else(|| json!({}), |kept| kept.state.clone());
                    let mut vm = self.slot.vm.take();
                    let outcome = active
                        .loaded
                        .call_reusing(
                            &Hook::Job(self.spec.job.name.clone()),
                            Value::Null,
                            &cx,
                            self.registry.reach(&active, None, None, None),
                            cancel.clone(),
                            &mut vm,
                        )
                        .await;
                    let (state, report) = match outcome {
                        Ok(output) => {
                            let changed = output.state != cx.state;
                            (output.state, Ok(changed))
                        }
                        Err(error) => (cx.state, Err(error)),
                    };
                    let kept = Kept {
                        state,
                        ran_at: self.at,
                    };
                    if self.is_tick() {
                        self.slot.vm = vm;
                        if report != Ok(true) {
                            self.slot.next = Next::Invoke(Some(kept));
                            return report.map_err(anyhow::Error::msg);
                        }
                    }
                    self.slot.next = Next::Save { kept, report };
                }
                // Keep the completed invocation in the slot across failed or cancelled writes.
                Next::Save { kept, report } => {
                    let bytes = serde_json::to_vec(kept)?;
                    heiko_ai::files::write_private_async(
                        &self.spec.file,
                        &bytes,
                    )
                    .await?;
                    let result = std::mem::replace(report, Ok(false));
                    let kept = Kept {
                        state: kept.state.take(),
                        ran_at: kept.ran_at,
                    };
                    self.slot.next = Next::Invoke(Some(kept));
                    return result.map_err(anyhow::Error::msg);
                }
            }
        }
    }
}
