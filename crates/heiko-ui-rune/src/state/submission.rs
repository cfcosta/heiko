//! Tracked writes from forms and inboxes. Preserve the exact
//! submitted draft on failure. Only a matching success releases it.

use std::{collections::HashMap, hash::Hash};

use heiko_ui_client::operation::OperationId;
use heiko_ui_plugin::{
    OwnerId,
    client_surface::{
        ActionResult,
        submission::{Reply, Submission},
    },
};
use heiko_ui_state::{plugins::Origin, route::OWNER_PARAM};
use serde_json::Value;

use crate::{
    RuneShellState,
    plugins::{self, ActionRefusal},
};

#[derive(Clone)]
pub(crate) struct Save<T> {
    pub draft: T,
    status: Submission,
}

pub(crate) fn dispatch(
    state: &mut RuneShellState,
    owner: OwnerId,
    plugin: &'static str,
    action: &str,
    args: &Value,
) -> Result<OperationId, ActionRefusal> {
    let mut origin = Origin::default();
    origin
        .params
        .insert(OWNER_PARAM.to_owned(), owner.to_string());
    plugins::dispatch_tracked_plugin_action(
        state,
        plugin,
        action,
        args,
        &origin,
        OperationId::new(),
    )
}

impl<T> Save<T> {
    pub fn started(plugin: &str, request: OperationId, draft: T) -> Self {
        Self {
            draft,
            status: Submission::tracking(plugin, request, None),
        }
    }

    pub fn failed(error: &str, draft: T) -> Self {
        Self {
            draft,
            status: Submission::failed(error),
        }
    }

    pub fn send(
        state: &mut RuneShellState,
        owner: OwnerId,
        plugin: &'static str,
        action: &str,
        args: &Value,
        draft: T,
    ) -> Self {
        Self::send_with_error(
            state,
            owner,
            plugin,
            action,
            args,
            draft,
            "The issue save request was not sent.",
        )
    }

    pub fn send_with_error(
        state: &mut RuneShellState,
        owner: OwnerId,
        plugin: &'static str,
        action: &str,
        args: &Value,
        draft: T,
        send_error: &str,
    ) -> Self {
        match dispatch(state, owner, plugin, action, args) {
            Ok(request) => Self::started(plugin, request, draft),
            Err(_) => {
                Self::failed(send_error, draft)
            }
        }
    }
    pub fn pending(&self) -> bool {
        self.status.pending()
    }
    pub fn error(&self) -> Option<&str> {
        self.status.error()
    }

}
 
/// Keyed tracker for in-flight and failed plugin-action submissions matched by
/// `(plugin, OperationId)` receipts.
#[derive(Clone)]
pub(crate) struct PendingSaves<K, T = ()> {
    entries: HashMap<K, Save<T>>,
}

impl<K, T> Default for PendingSaves<K, T> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
        }
    }
}

impl<K: Eq + Hash, T> PendingSaves<K, T> {
    pub fn insert(&mut self, key: K, save: Save<T>) {
        self.entries.insert(key, save);
    }

    pub fn insert_pending(
        &mut self,
        key: K,
        plugin: &'static str,
        request: OperationId,
        draft: T,
    ) {
        self.entries
            .insert(key, Save::started(plugin, request, draft));
    }

    pub fn get(&self, key: &K) -> Option<&Save<T>> {
        self.entries.get(key)
    }

    pub fn iter(&self) -> std::collections::hash_map::Iter<'_, K, Save<T>> {
        self.entries.iter()
    }

    pub fn get_mut(&mut self, key: &K) -> Option<&mut Save<T>> {
        self.entries.get_mut(key)
    }

    pub fn is_pending(&self, key: &K) -> bool {
        self.entries.get(key).is_some_and(Save::pending)
    }

    pub fn contains_key(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    pub fn remove(&mut self, key: &K) -> Option<Save<T>> {
        self.entries.remove(key)
    }

    pub fn remove_if_not_pending(&mut self, key: &K) -> Option<Save<T>> {
        if self.is_pending(key) {
            return None;
        }
        self.entries.remove(key)
    }

    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries.keys()
    }

    /// Failed and unconfirmed submissions retain their original draft.
    pub fn finish(&mut self, receipt: &ActionResult<'_>) -> Option<(K, T)> {
        self.take_if(receipt, |reply| matches!(reply, Reply::Clear(_)))
    }

    /// Editors projecting failure separately consume all matching results.
    pub fn take_matching(&mut self, receipt: &ActionResult<'_>) -> Option<(K, T)> {
        self.take_if(receipt, |reply| !matches!(reply, Reply::Unrelated))
    }

    fn take_if(&mut self, receipt: &ActionResult<'_>, take: impl Fn(Reply<()>) -> bool) -> Option<(K,T)> {
        self.entries
            .extract_if(|_, save| take(save.status.finish(receipt, || ())))
            .next()
            .map(|(key, save)| (key, save.draft))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt<'a>(
        plugin: &'a str,
        request: OperationId,
        error: Option<&'a str>,
    ) -> heiko_ui_plugin::client_surface::ActionResult<'a> {
        use heiko_ui_plugin::client_surface::submission::Resolution;
        heiko_ui_plugin::client_surface::ActionResult {
            plugin,
            request,
            outcome: error.map_or(Resolution::Applied, Resolution::Rejected),
        }
    }

    #[test]
    fn finish_matches_plugin_and_request_and_handles_success_or_failure() {
        let mut saves: PendingSaves<&str, &str> = PendingSaves::default();
        let req_a = OperationId::new();
        let req_b = OperationId::new();
        saves.insert_pending("a", "alpha", req_a, "draft-a");
        saves.insert_pending("b", "beta", req_b, "draft-b");

        assert!(saves.is_pending(&"a"));
        assert!(saves.is_pending(&"b"));

        // Mismatched plugin or request leaves entries untouched.
        assert_eq!(saves.finish(&receipt("beta", req_a, None)), None);
        assert_eq!(
            saves.finish(&receipt("alpha", OperationId::new(), None)),
            None
        );
        assert!(saves.is_pending(&"a"));

        // Matching success removes and returns (key, draft).
        assert_eq!(
            saves.finish(&receipt("alpha", req_a, None)),
            Some(("a", "draft-a"))
        );
        assert!(!saves.contains_key(&"a"));

        // Matching failure transitions to Failed and preserves the draft.
        assert_eq!(
            saves.finish(&receipt("beta", req_b, Some("boom"))),
            None
        );
        assert!(!saves.is_pending(&"b"));
        let failed = saves.get(&"b").expect("failed save kept");
        assert_eq!(failed.draft, "draft-b");
        assert_eq!(failed.error(), Some("boom"));

        // Delayed receipt for an already-failed entry does not re-match.
        assert_eq!(saves.finish(&receipt("beta", req_b, None)), None);
        assert!(saves.contains_key(&"b"));
    }

    #[test]
    fn replacing_pending_invalidates_stale_receipt_and_respects_remove_guard() {
        let mut saves: PendingSaves<&str, u32> = PendingSaves::default();
        let stale = OperationId::new();
        let fresh = OperationId::new();
        saves.insert_pending("k", "p", stale, 1);
        saves.insert_pending("k", "p", fresh, 2);

        // Stale receipt is ignored.
        assert_eq!(saves.finish(&receipt("p", stale, None)), None);
        assert!(saves.is_pending(&"k"));

        // Pending entries cannot be dismissed via remove_if_not_pending.
        assert!(saves.remove_if_not_pending(&"k").is_none());

        // Failure makes it dismissible.
        assert_eq!(saves.finish(&receipt("p", fresh, Some("nope"))), None);
        let removed = saves
            .remove_if_not_pending(&"k")
            .expect("failed entry dismissed");
        assert_eq!(removed.draft, 2);
        assert!(!saves.contains_key(&"k"));
    }

    #[test]
    fn take_matching_removes_on_both_success_and_error() {
        let mut saves: PendingSaves<&str, &str> = PendingSaves::default();
        let req_ok = OperationId::new();
        let req_err = OperationId::new();
        saves.insert_pending("ok", "p", req_ok, "d1");
        saves.insert_pending("err", "p", req_err, "d2");

        assert_eq!(
            saves.take_matching(&receipt("p", req_err, Some("fail"))),
            Some(("err", "d2"))
        );
        assert!(!saves.contains_key(&"err"));

        assert_eq!(
            saves.take_matching(&receipt("p", req_ok, None)),
            Some(("ok", "d1"))
        );
        assert!(!saves.contains_key(&"ok"));
    }
}
