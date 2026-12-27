//! The runner and its supervisor share one successful terminal write.
//! A failed write leaves the cell open so the supervisor can record the
//! failure. A later error never overwrites an answer that reached disk.

use std::sync::Arc;

use heiko_store::{Completion, ResumePoint, Store, StoreError};
use tokio::sync::OnceCell;

use crate::{agent::AgentError, tool::RunId};

#[derive(Clone)]
pub(crate) struct RunRecord {
    store: Store,
    run: RunId,
    model: Arc<str>,
    before: Option<Arc<ResumePoint>>,
    stored: Arc<OnceCell<()>>,
}

impl RunRecord {
    pub(crate) fn running(store: Store, run: RunId, model: &str) -> Self {
        Self {
            store,
            run,
            model: model.into(),
            before: None,
            stored: Arc::default(),
        }
    }

    pub(crate) fn reopened(
        store: Store,
        run: RunId,
        model: &str,
        before: ResumePoint,
    ) -> Self {
        Self {
            before: Some(Arc::new(before)),
            ..Self::running(store, run, model)
        }
    }

    async fn write(
        &self,
        model: &str,
        completion: &Completion,
    ) -> Result<(), StoreError> {
        self.stored
            .get_or_try_init(|| {
                self.store.finish_run(&self.run.0, model, completion)
            })
            .await
            .map(|_| ())
    }

    pub(crate) async fn end(
        &self,
        completion: Completion,
    ) -> Result<(), StoreError> {
        self.write(&self.model, &completion).await
    }

    pub(crate) async fn fail(&self, error: AgentError) -> AgentError {
        let failed = Completion::Failed {
            error: error.to_string(),
            partial: None,
        };
        self.end(failed)
            .await
            .err()
            .map_or(error, AgentError::Store)
    }

    /// A failed setup has not begun another turn. Restore the exact
    /// completion and model that were claimed, if there was one.
    pub(crate) async fn fail_to_start(&self, error: AgentError) -> AgentError {
        match &self.before {
            Some(before) => self
                .write(&before.model, &before.completion)
                .await
                .err()
                .map_or(error, AgentError::Store),
            None => self.fail(error).await,
        }
    }
}
