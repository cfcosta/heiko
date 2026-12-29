//! The host's half of the plugins (ADR 0017): each one's state on a
//! host, and what the host asks of it. The host and the demo both hold
//! them.

use std::collections::BTreeMap;

pub use heiko_ui_plugin::registry::Hosted;
use heiko_ui_plugin::{PluginValue, Services, UnscopedHostCx, slots::Fills};
use heiko_ui_state::{catalog::PluginInfo, plugins::registry};
use serde_json::Value;

/// Start each registered host half once. Report failures and leave the
/// affected plugin disabled.
pub async fn host_all(cx: &UnscopedHostCx) -> Vec<Hosted> {
    let mut hosted = Vec::new();
    for plugin in registry().plugins() {
        let Some(start) = plugin.clone().host(cx) else {
            continue;
        };
        match start.await {
            Ok(instance) => hosted.push(instance),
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
        hosted.fill(&mut fills);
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
    hosted
        .iter()
        .fold(services, |services, hosted| hosted.provide(services))
}

/// Asks each plugin to start again the jobs a restart cut off, in the
/// registry's order (`HostHalf::resume`).
pub async fn resume(hosted: &[Hosted], cx: &UnscopedHostCx) {
    for hosted in hosted {
        hosted.resume(cx).await;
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
        let name = hosted.name().to_owned();
        let value = settings
            .defaults
            .entry(name.clone())
            .or_insert_with(|| hosted.ui().default_settings());
        let (info, snapshot) = hosted.refresh(cx, value).await;
        plugins.push(info);
        data.insert(name, snapshot);
    }
    settings.retain(|plugin| data.contains_key(plugin));
    (plugins, data, settings)
}

/// Carries out what `plugin`'s UI asked; its answer, if any, goes back
/// to the UI.
fn lookup<'a>(
    hosted: &'a [Hosted],
    plugin: &str,
) -> anyhow::Result<&'a Hosted> {
    hosted
        .iter()
        .find(|hosted| hosted.name() == plugin)
        .ok_or_else(|| anyhow::anyhow!("No plugin {plugin} here"))
}

pub async fn fetch(
    hosted: &[Hosted],
    plugin: &str,
    query: Value,
    cx: &UnscopedHostCx,
) -> anyhow::Result<heiko_ui_plugin::tree::Node> {
    let hosted = lookup(hosted, plugin)?;
    hosted.fetch(query, cx).await
}

pub async fn act(
    hosted: &[Hosted],
    plugin: &str,
    action: Value,
    cx: &UnscopedHostCx,
) -> anyhow::Result<Option<Value>> {
    let hosted = lookup(hosted, plugin)?;
    hosted.act(action, cx).await
}
