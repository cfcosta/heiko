//! Hierarchical inference budget tree and sequential-tiny-call batching guardrail.

use std::sync::{Arc, Mutex};

use heiko_ai::message::Usage;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::inference_budget::{Budget, Limits, Permit, Snapshot};

/// Maximum serialized JSON byte length of `context` considered "tiny" for the
/// sequential unbatched leaf call guardrail.
pub const TINY_LEAF_CONTEXT_BYTES: usize = 512;

/// Number of consecutive tiny sequential unbatched leaf calls before emitting
/// a batching guardrail warning.
pub const SEQUENTIAL_UNBATCHED_WARN_THRESHOLD: usize = 4;

/// Hierarchical budget tree sharing total calls, concurrency, tokens,
/// reported USD cost, wall-time deadline, and incomplete-attempt state across
/// nested recursive inference calls.
#[derive(Debug)]
pub struct HierarchicalBudget {
    budget: Arc<Budget>,
    parent: Option<Arc<HierarchicalBudget>>,
}

impl HierarchicalBudget {
    /// Creates the root budget node for a run.
    pub fn root(budget: Arc<Budget>) -> Arc<Self> {
        Arc::new(Self {
            budget,
            parent: None,
        })
    }

    /// Creates a child budget node with additional local `limits`, still
    /// strictly bounded by this node and all of its ancestors.
    pub fn child(
        self: &Arc<Self>,
        limits: Limits,
    ) -> Result<Arc<Self>, String> {
        let budget = Budget::new(limits)?;
        Ok(Arc::new(Self {
            budget,
            parent: Some(self.clone()),
        }))
    }

    /// Admits one provider attempt from root to leaf so every ancestor enforces
    /// its own concurrency, call, token, cost, deadline, and incomplete-attempt
    /// limits without deadlock.
    pub async fn admit(
        self: &Arc<Self>,
        cancel: &CancellationToken,
    ) -> Result<HierarchicalPermit, String> {
        let mut chain = Vec::new();
        let mut cursor = Some(self.clone());
        while let Some(node) = cursor {
            chain.push(node.budget.clone());
            cursor = node.parent.clone();
        }
        chain.reverse();
        let mut permits = Vec::with_capacity(chain.len());
        for budget in chain {
            permits.push(budget.admit(cancel).await?);
        }
        Ok(HierarchicalPermit { permits })
    }

    /// Earliest deadline across this node and all ancestors.
    pub fn deadline(&self) -> Instant {
        let own = self.budget.deadline();
        match &self.parent {
            Some(parent) => own.min(parent.deadline()),
            None => own,
        }
    }

    /// Effective concurrency ceiling across this node and all ancestors.
    pub fn max_concurrency(&self) -> usize {
        let own = self.budget.limits().max_concurrency;
        match &self.parent {
            Some(parent) => own.min(parent.max_concurrency()),
            None => own,
        }
    }

    /// Blocks further admissions at this node and all ancestors.
    pub fn block_incomplete(&self) {
        self.budget.block_incomplete();
        if let Some(parent) = &self.parent {
            parent.block_incomplete();
        }
    }

    /// Point-in-time snapshot of this node's budget.
    pub fn snapshot(&self) -> Snapshot {
        self.budget.snapshot()
    }
}

/// One admitted attempt across the entire ancestor chain of a
/// [`HierarchicalBudget`].
#[derive(Debug)]
pub struct HierarchicalPermit {
    permits: Vec<Permit>,
}

impl HierarchicalPermit {
    /// Reports usage once across every ancestor permit in the tree.
    pub fn report(&mut self, usage: &Usage) {
        for permit in &mut self.permits {
            permit.report(usage);
        }
    }

    /// Marks every ancestor budget incomplete.
    pub fn block_incomplete(&self) {
        for permit in &self.permits {
            permit.block_incomplete();
        }
    }
}

/// Tracks consecutive small sequential unbatched leaf calls to warn scripts
/// that should batch with `tools.infer({ batch = { ... } })` or aggregate in
/// Luau first (the `heiko-rlm-eval` lesson).
#[derive(Debug, Default)]
pub struct BatchGuardrail {
    consecutive_tiny_sequential: Mutex<usize>,
}

impl BatchGuardrail {
    /// Records an unbatched leaf call and returns a warning once the
    /// consecutive small sequential streak reaches
    /// [`SEQUENTIAL_UNBATCHED_WARN_THRESHOLD`].
    pub fn record_unbatched_leaf(
        &self,
        context_bytes: usize,
        in_flight: usize,
    ) -> Option<String> {
        let mut streak = self.consecutive_tiny_sequential.lock().unwrap();
        if in_flight <= 1 && context_bytes <= TINY_LEAF_CONTEXT_BYTES {
            *streak += 1;
            if *streak >= SEQUENTIAL_UNBATCHED_WARN_THRESHOLD {
                return Some(format!(
                    "Detected {} consecutive small sequential unbatched \
                     tools.infer calls; prefer tools.infer({{ batch = {{ ... }} }}) \
                     or aggregate in Luau before calling infer.",
                    *streak
                ));
            }
        } else {
            *streak = 0;
        }
        None
    }

    /// Resets the sequential unbatched streak when a script uses `batch`.
    pub fn record_batch(&self) {
        *self.consecutive_tiny_sequential.lock().unwrap() = 0;
    }
}
