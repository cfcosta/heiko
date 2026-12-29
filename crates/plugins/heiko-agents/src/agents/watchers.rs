//! A subscription belongs to one agent's current trigger declaration.
//! Replacing it also replaces its connection status and cancels the old
//! task. A late disconnect can only touch the retired status.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::stream;

#[derive(Clone, Default)]
pub(super) struct Status(Arc<AtomicBool>);

impl Status {
    pub fn set(&self, open: bool) {
        self.0.store(open, Ordering::Relaxed);
    }
}

/// A request belongs to one particular activation. A subsequent publish
/// can replace the item's key function without changing any of the
/// declarative parameters of the request.
pub(super) struct Watch<K> {
    pub agent: AgentId,
    pub name: String,
    pub kind: K,
    active: Arc<Live>,
}

impl<K> Watch<K> {
    pub(super) fn bind(
        agent: AgentId,
        name: String,
        kind: K,
        active: &Arc<Live>,
    ) -> Self {
        Self {
            agent,
            name,
            kind,
            active: active.clone(),
        }
    }

    pub(super) fn edition(&self) -> Edition {
        self.active.edition
    }

    /// A stale result cannot advance the new program's cursor, even if
    /// activation occurred after the request finished but before commit.
    pub(super) fn cursor<'a, C: 'a>(
        &self,
        kept: &'a mut Kept,
        collection: impl FnOnce(&'a mut Kept) -> &'a mut Triggers<C>,
    ) -> Option<&'a mut C> {
        if kept.definition.active() != Some(self.edition()) {
            return None;
        }
        collection(kept).get_mut(&self.name)
    }

    pub(super) fn package(
        &self,
    ) -> &dyn heiko_ui_plugin::luau::CompiledPackage {
        self.active.package.as_ref()
    }

    pub(super) async fn evaluate(
        &self,
        script: &'static str,
        input: Value,
    ) -> Result<Value, String> {
        self.package()
            .evaluate(
                &self.agent.to_string(),
                script,
                input,
                Duration::from_secs(2),
                CancellationToken::new(),
            )
            .await
    }
}

struct Going {
    edition: Edition,
    status: Status,
    task: tokio::task::AbortHandle,
}

impl Drop for Going {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) type Triggers<K> = BTreeMap<String, K>;
type ByAgent = BTreeMap<AgentId, BTreeMap<String, Going>>;

pub(super) struct WatcherPool {
    going: std::sync::Mutex<ByAgent>,
    pub(super) waits: (Duration, Duration),
}

impl Default for WatcherPool {
    fn default() -> Self {
        Self {
            going: Default::default(),
            waits: (stream::FIRST_WAIT, stream::LONGEST_WAIT),
        }
    }
}

impl WatcherPool {
    pub(super) fn is_open(
        &self,
        agent: AgentId,
        edition: Edition,
        name: &str,
    ) -> bool {
        self.going
            .lock()
            .expect("not poisoned")
            .get(&agent)
            .and_then(|all| all.get(name))
            .is_some_and(|task| {
                task.edition == edition
                    && !task.task.is_finished()
                    && task.status.0.load(Ordering::Relaxed)
            })
    }

    pub(super) fn close(&self) {
        self.going.lock().expect("not poisoned").clear();
    }

    pub(super) fn retain_agents(&self, agents: &BTreeMap<AgentId, Arc<Read>>) {
        self.going.lock().expect("not poisoned").retain(|name, _| {
            agents
                .get(name)
                .and_then(|current| current.live())
                .is_some()
        });
    }

    pub(super) fn reconcile<
        'a,
        K: Clone + 'a,
        F: Future<Output = ()> + Send + 'static,
    >(
        &self,
        owner: &Agents,
        agent: AgentId,
        active: &Arc<Live>,
        wanted: impl ExactSizeIterator<Item = (&'a String, &'a K)>,
        run: fn(Agents, Watch<K>, Status) -> F,
    ) -> bool {
        let mut all = self.going.lock().expect("not poisoned");
        if wanted.len() == 0 {
            return all.remove(&agent).is_some();
        }
        let going = all.entry(agent).or_default();
        let before = going.len();
        // A different declaration always has a different edition.
        going.retain(|_, item| {
            item.edition == active.edition && !item.task.is_finished()
        });
        let mut changed = before != going.len();
        for (name, kind) in wanted {
            if going.contains_key(name) {
                continue;
            }
            let status = Status::default();
            let task = run(
                owner.worker(),
                Watch::bind(agent, name.clone(), kind.clone(), active),
                status.clone(),
            );
            let task = tokio::spawn(
                owner.0.shutdown.clone().run_until_cancelled_owned(task),
            );
            changed = true;
            going.insert(
                name.clone(),
                Going {
                    edition: active.edition,
                    status,
                    task: task.abort_handle(),
                },
            );
        }
        changed
    }
}

use heiko_ui_plugin::agents::github;

use crate::{PollSource, Trigger, TriggerKind, registry::Declaration};

impl Agents {
    /// A new trigger can reuse a name before the next tick replaces the
    /// old cursor. Only carry status forward for the same declaration.
    pub(super) fn present(
        &self,
        owner: AgentId,
        edition: Edition,
        kept: &Kept,
        declared: &Declaration,
    ) -> Trigger {
        let plan = &kept.cursors;
        let name = &declared.name;
        let kind = match &declared.kind {
            Rule::Message => TriggerKind::Message,
            Rule::Command { command, hint } => TriggerKind::Command {
                command: command.clone(),
                hint: hint.clone(),
            },
            Rule::Schedule(cadence) => TriggerKind::Schedule {
                cadence: cadence.clone(),
                next: plan
                    .schedules
                    .get(name)
                    .filter(|s| &s.cadence == cadence)
                    .map(|s| s.next),
            },
            Rule::Poll(poll) => {
                let state = plan.polls.get(name).filter(|p| p.matches(poll));
                TriggerKind::Poll {
                    source: match &poll.poll {
                        PollSource::App(app) => format!("{} app", app.as_str()),
                        PollSource::Github(read) => {
                            let kind = match read.kind {
                                github::Kind::Pull => "PR",
                                github::Kind::Issue => "issue",
                            };
                            format!(
                                "GitHub {kind} {}#{}",
                                read.repo,
                                read.number.get()
                            )
                        }
                        PollSource::Tool { name, .. } => format!("tool {name}"),
                        PollSource::Http(_) => "HTTP request".into(),
                    },
                    every: poll.every,
                    next: state.and_then(|p| p.next),
                    error: state.and_then(|p| p.error()).map(str::to_owned),
                }
            }
            Rule::Stream(stream) => TriggerKind::Stream {
                live: self.0.streams.is_open(owner, edition, name),
                error: plan
                    .streams
                    .get(name)
                    .filter(|s| &s.kind == stream)
                    .and_then(|s| s.error.clone()),
            },
            Rule::Mcp(resource) => TriggerKind::Mcp {
                server: resource.server.clone(),
                live: self.0.resources.is_open(owner, edition, name),
                error: plan
                    .resources
                    .get(name)
                    .filter(|r| &r.kind == resource)
                    .and_then(|r| r.error.clone()),
            },
        };
        Trigger {
            name: name.clone(),
            kind,
            last: kept.fired.get(name).copied(),
        }
    }
}
