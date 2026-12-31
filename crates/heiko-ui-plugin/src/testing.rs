//! Fakes for testing a plugin's UI half (feature `testing`).

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{
    CardMark,
    Dropped,
    OutputCut,
    PluginValue,
    Registry,
    RepoCtx,
    RunCtx,
    RunCx,
    UiPlugin,
};

/// The tool call ids in a session and everything
/// the fold did to it. A call-targeted change lands when a card has
/// that call id.
#[derive(Debug, Clone, Default)]
pub struct FakeRun {
    pub calls: BTreeSet<String>,
    /// The anchors placed in the transcript, in order.
    pub anchors: Vec<String>,
    /// `(call_id, key)` of the anchors attached to cards, in order.
    pub attached: Vec<(String, String)>,
    pub marks: BTreeMap<String, CardMark>,
    pub dropped: BTreeMap<String, Dropped>,
    pub cut: BTreeMap<String, OutputCut>,
    /// The keys rewrites were named by, in order.
    pub rewrites: Vec<String>,
}

impl RunCx for FakeRun {
    fn transcript(&mut self, key: &str) {
        self.anchors.push(key.to_owned());
    }

    fn attach(&mut self, call_id: &str, key: &str) -> bool {
        self.attached.push((call_id.to_owned(), key.to_owned()));
        self.calls.contains(call_id)
    }

    fn mark(&mut self, call_id: &str, mark: CardMark) -> bool {
        self.marks.insert(call_id.to_owned(), mark);
        self.calls.contains(call_id)
    }

    fn dropped(&mut self, call_id: &str, dropped: Dropped) -> bool {
        self.dropped.insert(call_id.to_owned(), dropped);
        self.calls.contains(call_id)
    }

    fn cut(&mut self, call_id: &str, cut: OutputCut) -> bool {
        self.cut.insert(call_id.to_owned(), cut);
        self.calls.contains(call_id)
    }

    fn rewrite(&mut self, key: &str) {
        self.rewrites.push(key.to_owned());
    }
}

/// The repository `name` at `/tmp/<name>`.
pub fn repo_ctx(name: &str) -> RepoCtx {
    RepoCtx {
        id: crate::RepoId(name.into()),
        name: name.into(),
        checkout: format!("/tmp/{name}").into(),
        dir: format!("/tmp/heiko/{name}").into(),
    }
}

/// A direct session of the sample agent, called `name`.
pub fn session_owner(name: &str) -> crate::agents::SessionOwner {
    crate::agents::Identity {
        id: heiko_identity::sample::CEO_AGENT,
        name: name.to_owned().try_into().expect("a valid agent name"),
        purpose: "Test heiko".to_owned().try_into().expect("a purpose"),
        servers: Default::default(),
    }
    .into()
}

pub fn run_ctx() -> RunCtx {
    RunCtx {
        checkout: Some(repo_ctx("repo")),
        ..RunCtx::new(session_owner("heiko"), "gpt-5.5")
    }
}

/// Folds `body` into `state` as the interface does: through `plugin`'s
/// registry entry, which reads it as one of the plugin's records, or as
/// a rewrite's details, and skips anything else.
pub fn fold<P: UiPlugin>(
    plugin: P,
    state: &mut P::State,
    body: &Value,
    run: &mut dyn RunCx,
) {
    let name = plugin.name();
    let registry = Registry::new().with(plugin);
    let mut value = PluginValue::typed(state.clone());
    registry
        .get(name)
        .expect("the plugin was just added")
        .apply(&mut value, body, run);
    *state = value.get::<P::State>().clone();
}

/// Run a standalone contribution with the same binding as a live view.
pub fn with_view<P: UiPlugin, R>(
    plugin: &P,
    data: P::Data,
    handle: crate::Handle,
    f: impl FnOnce(&mut crate::ViewCx<'_, P>) -> R,
) -> R {
    let env = crate::Env {
        state: None,
        data: &PluginValue::typed(data),
        settings: &PluginValue::typed(P::Settings::default()),
        owners: None,
        run: None,
        params: &BTreeMap::new(),
        compact: false,
        width: 1400.,
        handle,
        others: &BTreeMap::new(),
        ui_state: &BTreeMap::new(),
    };
    f(&mut crate::ViewCx::bind(plugin, env))
}
