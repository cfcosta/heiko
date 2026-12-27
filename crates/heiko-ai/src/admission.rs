//! FIFO admission shared by HTTP requests and WebSocket lanes. Reserve
//! a waiting slot only on contention. Dropping a blocked future returns
//! its slot immediately and removes its place in the semaphore queue.

use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

#[derive(Debug)]
pub(crate) struct Admission {
    active: Arc<Semaphore>,
    waiting: Semaphore,
}

impl Admission {
    pub(crate) fn new(active: usize, waiting: usize) -> Self {
        Self {
            active: Arc::new(Semaphore::new(
                active.clamp(1, Semaphore::MAX_PERMITS),
            )),
            waiting: Semaphore::new(waiting.min(Semaphore::MAX_PERMITS)),
        }
    }

    /// Returns None when both the active and waiting sets are full.
    /// A zero waiting limit still allows immediate admission.
    pub(crate) async fn acquire(&self) -> Option<OwnedSemaphorePermit> {
        if let Ok(lease) = self.active.clone().try_acquire_owned() {
            return Some(lease);
        }
        let _waiting = self.waiting.try_acquire().ok()?;
        self.active.clone().acquire_owned().await.ok()
    }
}

#[cfg(test)]
mod tests {
    use futures_util::FutureExt;

    use super::*;

    #[test]
    fn a_burst_respects_fifo_and_cancellation_returns_only_its_own_place() {
        heiko_testing::block_on(async {
            let queue = Admission::new(1, 64);
            let mut active = queue.acquire().await.unwrap();
            let mut waiters = Vec::new();
            for _ in 0..64 {
                let mut wait = Box::pin(queue.acquire());
                assert!(wait.as_mut().now_or_never().is_none());
                waiters.push(wait);
            }
            assert!(queue.acquire().now_or_never().unwrap().is_none());
            drop(waiters.remove(7));
            let mut last = Box::pin(queue.acquire());
            assert!(last.as_mut().now_or_never().is_none());
            waiters.push(last);
            assert!(queue.acquire().now_or_never().unwrap().is_none());
            while !waiters.is_empty() {
                drop(active);
                for other in waiters.iter_mut().skip(1).rev() {
                    assert!(other.as_mut().now_or_never().is_none());
                }
                active = waiters.remove(0).now_or_never().unwrap().unwrap();
            }
            drop(active);
            assert_eq!(queue.waiting.available_permits(), 64);
            assert_eq!(queue.active.available_permits(), 1);
            let queue = Admission::new(1, 0);
            let lease = queue.acquire().await.unwrap();
            assert!(queue.acquire().now_or_never().unwrap().is_none());
            drop(lease);
            assert!(queue.acquire().now_or_never().unwrap().is_some());
        });
    }
}
