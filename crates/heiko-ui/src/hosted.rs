//! The host's half of the plugins (ADR 0017): each one's state on a
//! host, and what the host asks of it. The host and the demo both hold
//! them.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_plugin::{
    ErasedPlugin,
    PluginValue,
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

/// Only plugins that own a repository participate in initialization.
pub fn managed_repos() -> impl Iterator<Item = heiko_ui_plugin::ManagedRepo> {
    registry()
        .plugins()
        .filter_map(|plugin| plugin.managed_repo())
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

/// What the catalog lists of the plugins: each one's entry, by name its
/// data, and by name its settings.
pub type Catalogued = (
    Vec<PluginInfo>,
    BTreeMap<String, PluginValue>,
    heiko_ui_plugin::PluginSettings,
);

/// Each plugin's catalog entry, its data, and its settings, which
/// `settings` reads.
pub async fn catalog(
    hosted: &[Hosted],
    cx: &UnscopedHostCx,
    mut settings: heiko_ui_plugin::PluginSettings,
) -> Catalogued {
    let mut plugins = Vec::new();
    let mut data = BTreeMap::new();
    for hosted in hosted {
        let name = hosted.plugin.name().to_owned();
        let value = settings
            .plugins
            .entry(name.clone())
            .or_insert_with(|| hosted.plugin.default_settings());
        plugins.push(hosted.plugin.catalog(&hosted.state, cx, value).await);
        data.insert(name, hosted.plugin.data(&hosted.state, cx).await);
    }
    settings.retain(|plugin| data.contains_key(plugin));
    (plugins, data, settings)
}

/// Each plugin's data for the project `project`.
pub async fn project_data(
    hosted: &[Hosted],
    project: heiko_ui_plugin::OwnerId,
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

/// Carries out what `plugin`'s UI asked; its answer, if any, goes back
/// to the UI.
fn lookup<'a>(
    hosted: &'a [Hosted],
    plugin: &str,
) -> anyhow::Result<&'a Hosted> {
    hosted
        .iter()
        .find(|hosted| hosted.plugin.name() == plugin)
        .ok_or_else(|| anyhow::anyhow!("No plugin {plugin} here"))
}

pub async fn fetch(
    hosted: &[Hosted],
    plugin: &str,
    query: Value,
    cx: &UnscopedHostCx,
) -> anyhow::Result<heiko_ui_plugin::tree::Node> {
    let hosted = lookup(hosted, plugin)?;
    hosted.plugin.fetch(&hosted.state, query, cx).await
}

pub async fn act(
    hosted: &[Hosted],
    plugin: &str,
    action: Value,
    cx: &UnscopedHostCx,
) -> anyhow::Result<Option<Value>> {
    let hosted = lookup(hosted, plugin)?;
    hosted.plugin.act(&hosted.state, action, cx).await
}
