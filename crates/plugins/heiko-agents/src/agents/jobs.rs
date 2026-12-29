//! One in-flight job per key. A canceled or panicking job releases its
//! reservation even if it never polled the work future.

use std::{
    collections::BTreeSet,
    sync::{Arc, Mutex},
};

use tokio::task::JoinSet;

pub(super) struct Jobs<K>(Arc<Mutex<BTreeSet<K>>>);

impl<K> Default for Jobs<K> {
    fn default() -> Self {
        Self(Arc::default())
    }
}

struct Claim<K: Ord> {
    active: Arc<Mutex<BTreeSet<K>>>,
    key: K,
}

impl<K: Ord> Drop for Claim<K> {
    fn drop(&mut self) {
        self.active.lock().expect("not poisoned").remove(&self.key);
    }
}

impl<K: Ord + Clone + Send + 'static> Jobs<K> {
    pub(super) fn claim(&self, key: K) -> Option<impl Drop + use<K>> {
        self.0
            .lock()
            .expect("not poisoned")
            .insert(key.clone())
            .then(|| Claim {
                active: self.0.clone(),
                key,
            })
    }

    pub(super) fn start<F: Future<Output = ()> + Send + 'static>(
        &self,
        tasks: &mut JoinSet<()>,
        key: K,
        run: impl FnOnce(K) -> F,
    ) {
        let Some(claim) = self.claim(key.clone()) else {
            return;
        };
        let work = run(key);
        tasks.spawn(async move {
            let _claim = claim;
            work.await;
        });
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use super::*;

    #[test]
    fn aborting_even_before_the_first_poll_releases_the_claim() {
        heiko_testing::block_on_io(async {
            let jobs = Jobs::default();
            let mut tasks = JoinSet::new();
            jobs.start(&mut tasks, "a", |_| std::future::pending());
            jobs.start(&mut tasks, "a", |_| async { panic!("started twice") });
            jobs.start(&mut tasks, "b", |_| async {});
            assert_eq!(tasks.len(), 2);
            tasks.shutdown().await;
            jobs.start(&mut tasks, "a", |_| async {});
            tasks.join_next().await.expect("claim released").unwrap();
        });
    }
}
