//! Resolve a turn before executing it. Each batch owns one transaction
//! per distinct database, even if the plugin addresses it by several names.
use std::{collections::BTreeMap, sync::Arc};

use serde_json::{Value, json};

use super::{Executor, JobRef, store_op};
use crate::{
    actor::Command,
    command_op::{CommandOp, DataScope, SearchOp, StoreOp},
    search::SearchIndex,
    store::{Kv, Session},
};

/// The plan keeps every database alive through acquisition. Address order
/// gives all concurrent batches the same order, independent of aliases.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Slot(usize);

enum Action<'a> {
    Store(Slot, StoreOp),
    Search(Arc<SearchIndex>, SearchOp),
    Owners(&'a JobRef),
    Wake(&'a dyn heiko_ui_plugin::Conversations, &'a str, &'a str),
    Command(CommandOp),
}

#[derive(Default)]
struct Plan<'a> {
    stores: BTreeMap<Slot, Arc<Kv>>,
    steps: Vec<(&'a Command, Action<'a>)>,
}

fn requested_owner(call: &Command) -> Result<heiko_ui_plugin::OwnerId, String> {
    call.args["project"]
        .as_str()
        .ok_or_else(|| format!("`{}` needs its `project`", call.op))?
        .parse()
        .map_err(|error| format!("`{}`: {error}", call.op))
}

impl<'a> Plan<'a> {
    async fn add(
        &mut self,
        host: &'a Executor,
        call: &'a Command,
    ) -> Result<(), String> {
        let name = &host.declaration.name;
        let uses = &host.declaration.uses;
        let op = CommandOp::parse(&call.op)
            .ok_or_else(|| Executor::denied(&call.op, None))?;
        let denied = || Executor::denied(&call.op, Some(op));
        let job = || {
            host.job.as_ref().filter(|_| uses.chats).ok_or_else(|| {
                format!("`{}` needs a job with `uses.chats`", call.op)
            })
        };
        let action = match op {
            CommandOp::Store(_, _) | CommandOp::ProjectStores
                if !uses.store =>
            {
                return Err(denied());
            }
            CommandOp::Search(_, _) if !uses.search => return Err(denied()),
            CommandOp::Store(scope, kind) => {
                let kv = match scope {
                    DataScope::Own => {
                        host.store.as_ref().ok_or_else(denied)?.0.clone()
                    }
                    DataScope::App => {
                        host.app_store.as_ref().ok_or_else(denied)?.0.clone()
                    }
                    DataScope::Project => {
                        job()?.stores.of(name, requested_owner(call)?).await?
                    }
                };
                let slot = Slot(Arc::as_ptr(&kv).addr());
                self.stores.entry(slot).or_insert(kv);
                Action::Store(slot, kind)
            }
            CommandOp::Search(scope, kind) => {
                let index = match scope {
                    DataScope::Own => {
                        host.search.as_ref().ok_or_else(denied)?.0.clone()
                    }
                    DataScope::App => {
                        host.app_search.as_ref().ok_or_else(denied)?.0.clone()
                    }
                    DataScope::Project => job()?
                        .searches
                        .as_ref()
                        .ok_or("this host keeps no search indexes")?
                        .of(name, requested_owner(call)?)?,
                };
                Action::Search(index, kind)
            }
            CommandOp::ProjectStores => Action::Owners(job()?),
            CommandOp::ChatWake => {
                let conversations = job()?
                    .conversations
                    .as_deref()
                    .ok_or("this host wakes no chats")?;
                let text = |field: &str| {
                    call.args[field].as_str().ok_or_else(|| {
                        format!("`chat_wake` needs its `{field}`, a string")
                    })
                };
                Action::Wake(conversations, text("run")?, text("text")?)
            }
            other => Action::Command(other),
        };
        self.steps.push((call, action));
        Ok(())
    }

    async fn execute(self, host: &Executor) -> Result<Vec<Value>, String> {
        let mut batch = Batch::default();
        for (slot, store) in self.stores {
            batch.stores.insert(slot, store.session().await);
        }
        let mut last = Vec::new();
        for (call, action) in self.steps {
            last = batch.apply(host, call, action).await?;
        }
        batch.flush().await?;
        Ok(last)
    }
}

#[derive(Default)]
struct Batch {
    stores: BTreeMap<Slot, Session>,
    indexes: Vec<Arc<SearchIndex>>,
}

impl Batch {
    async fn apply(
        &mut self,
        host: &Executor,
        call: &Command,
        action: Action<'_>,
    ) -> Result<Vec<Value>, String> {
        let value = match action {
            Action::Store(slot, kind) => {
                let session = self
                    .stores
                    .get_mut(&slot)
                    .expect("session acquired by the plan");
                store_op(session, kind, call).await?
            }
            Action::Search(index, kind) => {
                let out = crate::search::dispatch_op(
                    &index,
                    kind.as_str(),
                    &call.args,
                    &call.op,
                )?;
                if !kind.is_read()
                    && !self.indexes.iter().any(|i| Arc::ptr_eq(i, &index))
                {
                    self.indexes.push(index);
                }
                out
            }
            Action::Owners(job) => {
                json!(job.stores.owners_of(&host.declaration.name).await)
            }
            Action::Wake(chats, run, text) => {
                self.flush().await?;
                let waking = chats
                    .wake(run, text.to_owned())
                    .await
                    .map_err(|error| format!("{error:#}"))?;
                json!(match waking {
                    heiko_ui_plugin::Waking::Started => "started",
                    heiko_ui_plugin::Waking::Busy => "busy",
                    heiko_ui_plugin::Waking::Gone => "gone",
                })
            }
            Action::Command(op) => return host.command(op, call).await,
        };
        Ok(vec![value])
    }

    async fn flush(&mut self) -> Result<(), String> {
        for session in self.stores.values_mut() {
            session.flush().await?;
        }
        for index in self.indexes.drain(..) {
            index.commit()?;
        }
        Ok(())
    }
}

impl Executor {
    pub(super) async fn execute(
        &self,
        commands: &[Command],
    ) -> Result<Vec<Value>, String> {
        let mut plan = Plan::default();
        for call in commands {
            plan.add(self, call).await?;
        }
        plan.execute(self).await
    }
}
