//! A remote page's actions are live session state, outside the view replica.

use heiko_crdt::canonical;
use heiko_ui_plugin::{
    tree::Node,
    wire::{
        Built,
        ViewKey,
        legacy_page::{Answer, Reply, Request},
    },
};

use crate::RuneShellState;

#[derive(Clone, Default)]
pub(super) struct Actions {
    next_correlation: u64,
    current: Option<Selection>,
    queued: Option<Request>,
}

#[derive(Clone)]
struct Selection {
    key: ViewKey,
    base: String,
    correlation: u64,
    invoking: bool,
    tree: Option<Node>,
}

impl Actions {
    pub(super) fn clear(&mut self) {
        self.current = None;
        self.queued = None;
    }

    fn correlation(&mut self) -> Option<u64> {
        self.next_correlation = self.next_correlation.checked_add(1)?;
        Some(self.next_correlation)
    }

    fn request(&mut self, key: ViewKey, base: String) -> Option<Request> {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.key == key && current.base == base)
        {
            return self.queued.take();
        }
        self.clear();
        let correlation = self.correlation()?;
        self.current = Some(Selection {
            key: key.clone(),
            base: base.clone(),
            correlation,
            invoking: false,
            tree: None,
        });
        Some(Request::Bind {
            key,
            base,
            correlation,
        })
    }
}

impl RuneShellState {
    pub fn take_legacy_page_request(&mut self) -> Option<Request> {
        let current = self.remote_legacy_pages.as_ref()?;
        let [key, _] = current.subscribed.as_ref()?;
        let key = key.clone();
        let base = self.with_workspace(|ws| {
            let built = ws.views.get(&key)?;
            matches!(built, Built::Page { .. })
                .then(|| digest(built))
                .flatten()
        });
        let actions = &mut self.remote_legacy_pages.as_mut()?.actions;
        match base {
            Some(base) => actions.request(key, base),
            None => {
                actions.clear();
                None
            }
        }
    }

    pub fn clear_legacy_page_bindings(&mut self) {
        if let Some(remote) = &mut self.remote_legacy_pages {
            remote.actions.clear();
        }
    }

    pub fn apply_legacy_page_reply(
        &mut self,
        correlation: u64,
        reply: Reply,
    ) -> bool {
        let Some(actions) = self
            .remote_legacy_pages
            .as_mut()
            .map(|remote| &mut remote.actions)
        else {
            return false;
        };
        let Some(current) = &mut actions.current else {
            return false;
        };
        if current.correlation != correlation || current.key != reply.key {
            return false;
        }
        match reply.answer {
            Answer::Bound { base, tree }
                if current.base == base && !current.invoking =>
            {
                current.tree = Some(tree)
            }
            Answer::Accepted if current.invoking => current.invoking = false,
            Answer::Unavailable if current.invoking => actions.clear(),
            Answer::Unavailable => current.tree = None,
            _ => return false,
        }
        true
    }

    pub(crate) fn legacy_bound_tree(
        &self,
        key: &ViewKey,
        base: &Built,
    ) -> Option<(u64, &Node)> {
        let current = self
            .remote_legacy_pages
            .as_ref()?
            .actions
            .current
            .as_ref()?;
        if &current.key != key || digest(base)? != current.base {
            return None;
        }
        current
            .tree
            .as_ref()
            .map(|tree| (current.correlation, tree))
    }

    pub(crate) fn activate_legacy_page(
        &mut self,
        key: &ViewKey,
        capture: u64,
        handle: String,
    ) {
        if self.selected_legacy_page().as_ref().map(|keys| &keys[0])
            != Some(key)
        {
            return;
        }
        let base = self.with_workspace(|ws| ws.views.get(key).and_then(digest));
        let Some(actions) = self
            .remote_legacy_pages
            .as_mut()
            .map(|remote| &mut remote.actions)
        else {
            return;
        };
        if !actions.current.as_ref().is_some_and(|current| {
            &current.key == key
                && current.correlation == capture
                && Some(&current.base) == base.as_ref()
                && current.tree.is_some()
        }) {
            return;
        }
        let Some(correlation) = actions.correlation() else {
            return;
        };
        let current = actions.current.as_mut().expect("validated current page");
        current.tree = None;
        current.invoking = true;
        current.correlation = correlation;
        actions.queued = Some(Request::Invoke {
            key: key.clone(),
            correlation,
            handle,
        });
    }
}

fn digest(built: &Built) -> Option<String> {
    canonical::hash_value(built)
        .ok()
        .map(|hash| canonical::hex_encode(&hash))
}
