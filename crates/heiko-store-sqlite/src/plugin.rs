//! The store in SQLite, as a plugin (ADR 0045): it fills the
//! `heiko.store` slot with [`crate::open`].

use std::{path::Path, sync::Arc};

use heiko_agent::plugin::Plugin;
use heiko_ui_plugin::{
    Declaration,
    Group,
    HostHalf,
    Manifest,
    PluginInfo,
    RunCtx,
    ScopedHostCx,
    UiPlugin,
    slots::Fills,
    store::{OpenStore, Opened, STORE},
};

/// The plugin's wire name: kept as `"heiko-sqlite"`.
pub const NAME: &str = "heiko-sqlite";

/// heiko-sqlite with its UI: its row on the Plugins screen.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteUi;

impl UiPlugin for SqliteUi {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new().fills(&[STORE.name()])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }
}

/// The host half for heiko's registry: it fills `heiko.store` as the host
/// starts.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteHost;

impl HostHalf for SqliteHost {
    type Plugin = SqliteUi;
    type Host = ();

    async fn agent_plugins(
        &self,
        _: &(),
        _: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    async fn catalog(&self, _: &(), _: &ScopedHostCx, _: &()) -> PluginInfo {
        PluginInfo {
            description: "Stores chat history, run transcripts, and plugin \
                          data in a local SQLite database."
                .into(),
            group: Group::App,
            ..Default::default()
        }
    }

    fn fill_early(&self, fills: &mut Fills) {
        fills.fill(&STORE, Arc::new(Sqlite) as Arc<dyn OpenStore>);
    }
}

/// Opens stores with `heiko-store-sqlite`.
struct Sqlite;

impl OpenStore for Sqlite {
    fn open<'a>(&'a self, path: &'a Path) -> Opened<'a> {
        Box::pin(async move { Ok(crate::open(path).await?) })
    }
}
