//! A cooldown belongs to one client, account and credential revision.
//! Only successful POSTs following an explicit handshake refusal start it.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use sha2::{Digest as _, Sha256};
use tokio::time::Instant;

use crate::ws::io::connection::UpgradeGeneration;

const COOLDOWN: Duration = Duration::from_secs(30);

#[derive(Default)]
struct State {
    // Never retain the bearer or publish its digest in attempt metadata.
    credential: Option<[u8; 32]>,
    generation: u64,
    until: Option<Instant>,
    probing: bool,
}

#[derive(Default, Clone)]
pub(super) struct Policy(Arc<Mutex<State>>);

pub(super) enum Route {
    WebSocket(Option<Probe>),
    Http(u64),
}

pub(super) struct Probe {
    policy: Policy,
    generation: u64,
}

impl Policy {
    /// Bind the revision to the actual Authorization header for this
    /// upgrade. Concurrent dials cannot transfer a grant between users.
    pub(super) fn bind(&self, bearer: &[u8]) -> UpgradeGeneration {
        let digest = Sha256::digest(bearer).into();
        let mut state = self.0.lock().expect("not poisoned");
        if state.credential != Some(digest) {
            *state = State {
                credential: Some(digest),
                generation: state.generation + 1,
                ..State::default()
            };
        }
        UpgradeGeneration(state.generation)
    }

    /// Recheck the current saved credential immediately before a POST.
    /// A rotation or revocation requires a fresh WebSocket attempt.
    pub(super) fn allows(&self, generation: u64, token: &str) -> bool {
        let digest = Sha256::new()
            .chain_update(b"Bearer ")
            .chain_update(token.as_bytes())
            .finalize()
            .into();
        let mut state = self.0.lock().expect("not poisoned");
        if generation != state.generation {
            return false;
        }
        if state.credential == Some(digest) {
            return true;
        }
        *state = State {
            generation: generation + 1,
            ..State::default()
        };
        false
    }

    pub(super) fn choose(&self) -> Route {
        let mut state = self.0.lock().expect("not poisoned");
        let Some(until) = state.until else {
            return Route::WebSocket(None);
        };
        if until > Instant::now() || state.probing {
            return Route::Http(state.generation);
        }
        state.probing = true;
        Route::WebSocket(Some(Probe {
            policy: self.clone(),
            generation: state.generation,
        }))
    }

    pub(super) fn succeeded(&self, generation: u64) {
        let mut state = self.0.lock().expect("not poisoned");
        if state.generation == generation && state.until.is_none() {
            state.until = Some(Instant::now() + COOLDOWN);
        }
    }
}

impl Probe {
    /// Finish as soon as the socket has an outcome. A new explicit
    /// refusal can then establish a new cooldown through a successful POST.
    pub(super) fn finish(self) {
        let mut state = self.policy.0.lock().expect("not poisoned");
        if self.generation == state.generation {
            state.until = None;
        }
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        let mut state = self.policy.0.lock().expect("not poisoned");
        if self.generation == state.generation {
            state.probing = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_probe_at_expiry_and_cancellation_hands_the_slot_back() {
        heiko_testing::block_on(async {
            let routes = Policy::default();
            let generation = routes.bind(b"Bearer token").0;
            assert!(matches!(routes.choose(), Route::WebSocket(None)));
            routes.succeeded(generation);
            tokio::time::sleep(COOLDOWN - Duration::from_secs(1)).await;
            assert!(
                matches!(routes.choose(), Route::Http(g) if g == generation)
            );
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Route::WebSocket(Some(probe)) = routes.choose() else {
                panic!("missing probe")
            };
            for _ in 0..16 {
                assert!(matches!(routes.choose(), Route::Http(_)));
            }
            drop(probe);
            let Route::WebSocket(Some(probe)) = routes.choose() else {
                panic!("leaked probe")
            };
            probe.finish();
            assert!(matches!(routes.choose(), Route::WebSocket(None)));
        });
    }

    #[test]
    fn a_stale_upgrade_cannot_grant_access_or_start_another_cooldown() {
        let routes = Policy::default();
        let first = routes.bind(b"Bearer first").0;
        assert!(routes.allows(first, "first"));
        let second = routes.bind(b"Bearer second").0;
        assert!(!routes.allows(first, "first"));
        assert!(!routes.allows(first, "second"));
        routes.succeeded(first);
        assert!(matches!(routes.choose(), Route::WebSocket(None)));
        assert!(routes.allows(second, "second"));
        routes.succeeded(second);
        assert!(matches!(routes.choose(), Route::Http(_)));
        assert!(!routes.allows(second, "third"));
        assert!(matches!(routes.choose(), Route::WebSocket(None)));
        assert!(!routes.allows(second, "second"));
    }
}
