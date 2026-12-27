//! The runner and its supervisor share one successful terminal write.
//! A failed write leaves the cell open so the supervisor can record the
//! failure. A later error never overwrites an answer that reached disk.

use std::sync::{Arc, Mutex};

use heiko_store::{Completion, ResumePoint, Store, StoreError};
use tokio::sync::OnceCell;

use crate::{agent::AgentError, tool::RunId};

#[derive(Clone)]
pub(crate) struct RunRecord(Arc<Turn>);

struct Turn {
    store: Store,
    run: RunId,
    model: String,
    /// Rollback belongs to a claimed resume only until its input is durable.
    rollback: Mutex<Option<ResumePoint>>,
    stored: OnceCell<()>,
}

impl RunRecord {
    pub(crate) fn running(store: Store, run: RunId, model: &str) -> Self {
        Self::new(store, run, model, None)
    }

    pub(crate) fn reopened(
        store: Store,
        run: RunId,
        model: &str,
        before: ResumePoint,
    ) -> Self {
        Self::new(store, run, model, Some(before))
    }

    fn new(
        store: Store,
        run: RunId,
        model: &str,
        rollback: Option<ResumePoint>,
    ) -> Self {
        Self(Arc::new(Turn {
            store,
            run,
            model: model.into(),
            rollback: Mutex::new(rollback),
            stored: OnceCell::new(),
        }))
    }

    pub(super) fn input_stored(&self) {
        self.0.rollback.lock().expect("not poisoned").take();
    }

    async fn write(
        &self,
        model: &str,
        completion: &Completion,
    ) -> Result<(), StoreError> {
        self.0
            .stored
            .get_or_try_init(|| {
                self.0.store.finish_run(&self.0.run.0, model, completion)
            })
            .await
            .map(|_| ())
    }

    pub(crate) async fn end(
        &self,
        completion: Completion,
    ) -> Result<(), StoreError> {
        self.write(&self.0.model, &completion).await
    }

    pub(crate) async fn fail(&self, error: AgentError) -> AgentError {
        let prior = self.0.rollback.lock().expect("not poisoned").take();
        let write = match prior {
            Some(prior) => self.write(&prior.model, &prior.completion).await,
            None => {
                self.end(Completion::Failed {
                    error: error.to_string(),
                    partial: None,
                })
                .await
            }
        };
        write.err().map_or(error, AgentError::Store)
    }
}
