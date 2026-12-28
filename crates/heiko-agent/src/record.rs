//! The supervisor owns the run's single terminal write. A driver borrows
//! it exclusively until it returns, so a failed write can be retried by the
//! supervisor and a successful write can never be overwritten.

use std::marker::PhantomData;

use heiko_store::{Completion, ResumePoint, Store, StoreError};

use crate::{agent::AgentError, tool::RunId};

pub(crate) struct RunRecord {
    store: Store,
    run: RunId,
    model: String,
    phase: Phase,
}

enum Phase {
    /// A claimed resume can roll back until the first input commits.
    Reopening(ResumePoint),
    Running,
    Finished,
}

/// Proof that this particular borrow wrote its completion. The lifetime
/// is invariant so a driver cannot substitute another run's receipt, even
/// one that lives longer. Only a successful terminal write creates one.
#[derive(Debug)]
pub(crate) struct Committed<'run>(PhantomData<fn(&'run ()) -> &'run ()>);

impl RunRecord {
    pub(crate) fn running(store: Store, run: RunId, model: &str) -> Self {
        Self {
            store,
            run,
            model: model.into(),
            phase: Phase::Running,
        }
    }

    pub(crate) fn reopened(
        store: Store,
        run: RunId,
        model: &str,
        before: ResumePoint,
    ) -> Self {
        Self {
            phase: Phase::Reopening(before),
            ..Self::running(store, run, model)
        }
    }

    pub(super) fn input_stored(&mut self) {
        self.phase = Phase::Running;
    }

    pub(crate) async fn end(
        &mut self,
        completion: Completion,
    ) -> Result<Committed<'_>, StoreError> {
        self.store
            .finish_run(&self.run.0, &self.model, &completion)
            .await?;
        self.phase = Phase::Finished;
        Ok(Committed(PhantomData))
    }

    pub(crate) async fn fail(self, error: AgentError) -> AgentError {
        let (model, completion) = match self.phase {
            Phase::Finished => return error,
            Phase::Reopening(prior) => (prior.model, prior.completion),
            Phase::Running => (
                self.model,
                Completion::Failed {
                    error: error.to_string(),
                    partial: None,
                },
            ),
        };
        self.store
            .finish_run(&self.run.0, &model, &completion)
            .await
            .err()
            .map_or(error, AgentError::Store)
    }
}
