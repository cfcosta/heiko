//! The host's half of the plugins (ADR 0017): each one's state on a
//! host, and what the host asks of it. The host and the demo both hold
//! them.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_plugin::{
    ErasedPlugin,
    PluginValue,
    RepoCtx,
    Services,
    UnscopedHostCx,
    registry::HostState,
    slots::Fills,
};
use heiko_ui_state::{catalog::PluginInfo, plugins::registry};
use serde_json::Value;

/// A plugin with its UI, and its state on this host.
#[derive(Clone)]
pub struct Hosted {
    pub plugin: Arc<dyn ErasedPlugin>,
    pub state: Arc<HostState>,
}

/// Each plugin's host state; a plugin whose state cannot be made is left
/// out, and says why.
pub async fn host_all(cx: &UnscopedHostCx) -> Vec<Hosted> {
    let mut hosted = Vec::new();
    for plugin in registry().plugins() {
        match plugin.host(cx).await {
            Ok(state) => hosted.push(Hosted {
                plugin: plugin.clone(),
                state: Arc::new(state),
            }),
            Err(error) => {
                eprintln!("heiko-ui: {} is off: {error:#}", plugin.name());
            }
        }
    }
    hosted
}

/// What each plugin can fill of the slots (`HostHalf::fill`), with each
/// slot's declared order: the same in whatever order `hosted` is.
pub fn fills(hosted: &[Hosted]) -> Fills {
    let mut fills = registry().fills();
    for hosted in hosted {
        hosted.plugin.fill(&hosted.state, &mut fills);
    }
    fills
}

/// The kinds of heiko's own repository the plugins keep, each with the
/// plugin that keeps it (`UiPlugin::repo_kinds`).
pub fn repo_kinds() -> Vec<(&'static str, heiko_ui_plugin::kinds::KindHost)> {
    registry()
        .plugins()
        .flat_map(|plugin| {
            let name = plugin.name();
            plugin
                .repo_kinds()
                .into_iter()
                .map(move |kind| (name, kind))
        })
        .collect()
}

/// What each plugin can fill of the slots needed before any host state
/// is made (`HostHalf::fill_early`), with each slot's declared order and
/// the person's picks in `ui`.
pub fn early_fills(ui: &heiko_ui_plugin::UiState) -> Fills {
    let mut fills = registry().fills();
    for plugin in registry().plugins() {
        plugin.fill_early(&mut fills);
    }
    fills.picks_from(ui);
    fills
}

/// Opens the store at `path` with what fills `heiko.store`
/// (`heiko_ui_plugin::store::STORE`), picked as `ui` says.
pub async fn open_store(
    path: &std::path::Path,
    ui: &heiko_ui_plugin::UiState,
) -> anyhow::Result<heiko_store::Store> {
    let opener = early_fills(ui)
        .get(&heiko_ui_plugin::store::STORE)
        .ok_or_else(|| {
            anyhow::anyhow!(
                "No plugin fills {}: heiko has nowhere to keep its runs",
                heiko_ui_plugin::store::STORE.name()
            )
        })?;
    opener.open(path).await
}

/// `services` and those each plugin provides now
/// (`HostHalf::provide`), in the registry's order.
pub fn provided(hosted: &[Hosted], services: Services) -> Services {
    hosted.iter().fold(services, |services, hosted| {
        hosted.plugin.provide(&hosted.state, services)
    })
}

/// Asks each plugin to start again the jobs a restart cut off, in the
/// registry's order (`HostHalf::resume`).
pub async fn resume(hosted: &[Hosted], cx: &UnscopedHostCx) {
    for hosted in hosted {
        hosted.plugin.resume(&hosted.state, cx).await;
    }
}

/// Tells each plugin that first-run setup ended with `repos` picked, in
/// the registry's order (`HostHalf::setup_finished`).
pub async fn setup_finished(
    hosted: &[Hosted],
    repos: &[heiko_ui_plugin::points::SetupRepo],
    cx: &UnscopedHostCx,
) {
    for hosted in hosted {
        hosted.plugin.setup_finished(&hosted.state, repos, cx).await;
    }
}

/// What the catalog lists of the plugins: each one's entry, by name its
/// data, and by name its settings.
pub type Catalogued = (
    Vec<PluginInfo>,
    BTreeMap<String, PluginValue>,
    BTreeMap<String, PluginValue>,
);

/// Each plugin's catalog entry, its data, and its settings, which
/// `settings` reads.
pub async fn catalog(
    hosted: &[Hosted],
    cx: &UnscopedHostCx,
    settings: impl Fn(&dyn ErasedPlugin) -> PluginValue,
) -> Catalogued {
    let mut plugins = Vec::new();
    let mut data = BTreeMap::new();
    let mut saved = BTreeMap::new();
    for hosted in hosted {
        let name = hosted.plugin.name().to_owned();
        let settings = settings(hosted.plugin.as_ref());
        let info = hosted.plugin.catalog(&hosted.state, cx, &settings).await;
        plugins.push(info);
        data.insert(name.clone(), hosted.plugin.data(&hosted.state, cx).await);
        saved.insert(name, settings);
    }
    (plugins, data, saved)
}

/// Each plugin's data for the project `project`.
pub async fn project_data(
    hosted: &[Hosted],
    project: &heiko_ui_plugin::ProjectCtx,
    cx: &UnscopedHostCx,
) -> BTreeMap<String, PluginValue> {
    let mut data = BTreeMap::new();
    for hosted in hosted {
        data.insert(
            hosted.plugin.name().to_owned(),
            hosted.plugin.project_data(&hosted.state, project, cx).await,
        );
    }
    data
}

/// The id of the issue a run of `project` that started works on, as the
/// first plugin that answers says (`HostHalf::run_started`): the one that
/// keeps the project's issues.
pub async fn run_started(
    hosted: &[Hosted],
    project: &heiko_ui_plugin::ProjectCtx,
    started: &heiko_ui_plugin::RunStarted,
    cx: &UnscopedHostCx,
) -> Option<String> {
    for hosted in hosted {
        let issue = hosted
            .plugin
            .run_started(&hosted.state, project, started, cx)
            .await;
        if issue.is_some() {
            return issue;
        }
    }
    None
}

/// Tells each plugin that a run of `project` landed, in the registry's
/// order (`HostHalf::run_landed`).
pub async fn run_landed(
    hosted: &[Hosted],
    project: &heiko_ui_plugin::ProjectCtx,
    landed: &heiko_ui_plugin::RunLanded,
    cx: &UnscopedHostCx,
) {
    for hosted in hosted {
        hosted
            .plugin
            .run_landed(&hosted.state, project, landed, cx)
            .await;
    }
}

/// The model and effort `repo`'s conversations go to by default, as the
/// first plugin that sets them says.
pub async fn conversation_model(
    hosted: &[Hosted],
    repo: &RepoCtx,
) -> Option<heiko_ui_plugin::ModelPick> {
    for hosted in hosted {
        if let Some(pick) =
            hosted.plugin.conversation_model(&hosted.state, repo).await
        {
            return Some(pick);
        }
    }
    None
}

/// Carries out what `plugin`'s UI asked; its answer, if any, goes back
/// to the UI.
pub async fn act(
    hosted: &[Hosted],
    plugin: &str,
    action: Value,
    cx: &UnscopedHostCx,
) -> anyhow::Result<Option<Value>> {
    let hosted = hosted
        .iter()
        .find(|hosted| hosted.plugin.name() == plugin)
        .ok_or_else(|| anyhow::anyhow!("No plugin {plugin} here"))?;
    hosted.plugin.act(&hosted.state, action, cx).await
}
