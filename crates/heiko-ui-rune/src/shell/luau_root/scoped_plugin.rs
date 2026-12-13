//! Native authority for a plugin subtree mounted by the Luau window.

use std::{
    rc::Rc,
    sync::{Arc, Mutex, Weak},
};

use heiko_ui_client::binding::MountId;
use heiko_ui_state::{pairing::ClientScope, route::Route};

use super::ActiveRoot;
use crate::{RuneShellState, plugins::TreeScope, state::FetchedTreeCache};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    pub(super) route: Route,
    project: Option<String>,
    peer: Option<ClientScope>,
    setup_revision: Option<u64>,
}

impl Scope {
    pub(super) fn new(
        state: &RuneShellState,
        route: Route,
        project: Option<&str>,
    ) -> Self {
        Self {
            route,
            project: project.map(str::to_owned),
            peer: state.client_scope.clone(),
            setup_revision: None,
        }
    }

    pub(super) fn for_setup(mut self, revision: u64) -> Self {
        self.setup_revision = Some(revision);
        self
    }

    pub(super) fn active(&self, state: &RuneShellState) -> bool {
        self.setup_revision
            .is_none_or(|revision| revision == state.setup_revision)
            && self.peer == state.client_scope
            && state.with_workspace(|workspace| {
                workspace.route() == &self.route
                    && workspace
                        .active_project_id()
                        .as_ref()
                        .map(|id| id.as_str())
                        == self.project.as_deref()
            })
            && (self.setup_revision.is_none()
                || crate::plugins::plugin_setup_steps(state).iter().any(
                    |(step, view)| {
                        Route::Setup(*step) == self.route
                            && view.disabled.is_none()
                    },
                ))
    }
}

type Pending = Arc<Mutex<Vec<(String, String, serde_json::Value)>>>;

pub(super) struct Mounted {
    scope: Scope,
    provider: &'static str,
    installation: u64,
    prefix: String,
    token: Arc<()>,
    cache: FetchedTreeCache,
    queue: Pending,
}

impl Mounted {
    pub(super) fn new(
        state: &RuneShellState,
        scope: Scope,
        provider: &'static str,
        installation: u64,
        prefix: &str,
    ) -> Option<Self> {
        Some(Self {
            scope,
            provider,
            installation,
            prefix: format!("{prefix}{:?}/", MountId::allocate().ok()?),
            token: Arc::new(()),
            cache: Arc::clone(&state.fetched_trees),
            queue: Arc::clone(&state.pending_fetches),
        })
    }

    pub(super) fn key(&self) -> &str {
        &self.prefix
    }

    pub(super) fn matches(&self, scope: &Scope, provider: &str) -> bool {
        &self.scope == scope && self.provider == provider
    }

    pub(super) fn tree_scope(&self) -> TreeScope {
        let scope = self.scope.clone();
        let installation = self.installation;
        let token = Arc::downgrade(&self.token);
        TreeScope {
            permits: Rc::new(move |state| {
                permitted(state, &scope, installation, &token)
            }),
            fetch_prefix: self.prefix.clone(),
            setup_scope: self.scope.setup_revision.map(|_| self.prefix.clone()),
        }
    }

    pub(super) fn accepts_setup_reply(
        &self,
        state: &RuneShellState,
        plugin: &str,
        scope: &str,
    ) -> bool {
        self.provider == plugin
            && self.prefix == scope
            && permitted(
                state,
                &self.scope,
                self.installation,
                &Arc::downgrade(&self.token),
            )
    }

    pub(super) fn accepts(
        &self,
        state: &RuneShellState,
        plugin: &str,
        key: &str,
    ) -> bool {
        self.provider == plugin
            && key.starts_with(&self.prefix)
            && self.scope.active(state)
            && self
                .cache
                .lock()
                .expect("scoped plugin cache")
                .get(&(plugin.to_owned(), key.to_owned()))
                .is_some_and(Option::is_none)
    }
}

impl Drop for Mounted {
    fn drop(&mut self) {
        self.cache
            .lock()
            .expect("scoped plugin cache")
            .retain(|(_, key), _| !key.starts_with(&self.prefix));
        self.queue
            .lock()
            .expect("scoped plugin queue")
            .retain(|(_, key, _)| !key.starts_with(&self.prefix));
    }
}

fn permitted(
    state: &RuneShellState,
    scope: &Scope,
    installation: u64,
    token: &Weak<()>,
) -> bool {
    token.strong_count() > 0
        && matches!(&state.window_root, ActiveRoot::Installed { installation: active, .. } if *active == installation)
        && state.client_consent.offer.is_none()
        && !state.secret_entry_active()
        && !super::super::shortcuts::has_overlay(state)
        && !state.effect_confirmations.is_active()
        && scope.active(state)
}
