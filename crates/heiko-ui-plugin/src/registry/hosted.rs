//! Bind the plugin and its host state before erasing either type.
//! A UI registration may have no host. A running plugin always has one.

use std::sync::Arc;

use async_trait::async_trait;
use heiko_agent::{launch::Launcher, plugin::Plugin};
use serde_json::Value;

use super::{ErasedPlugin, Typed};
use crate::{
    HostHalf,
    PluginHost,
    PluginInfo,
    PluginValue,
    Services,
    UiPlugin,
    host::{RepoCtx, RunCtx, UnscopedHostCx},
    slots::Fills,
    tree::Node,
};

/// An initialized plugin. Clones share state within one host.
pub type Hosted = Arc<dyn HostedPlugin>;

#[async_trait]
pub trait HostedPlugin: Send + Sync {
    fn ui(&self) -> &dyn ErasedPlugin;

    fn name(&self) -> &'static str {
        self.ui().name()
    }

    async fn agent_plugins(
        &self,
        run: &RunCtx,
        settings: &PluginValue,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>>;
    async fn run_tools(
        &self,
        run: &RunCtx,
        settings: &PluginValue,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>>;
    async fn workspace_closed(&self, dir: &std::path::Path);
    fn checkout_instructions(&self) -> Option<&'static str>;
    async fn catalog(
        &self,
        cx: &UnscopedHostCx,
        settings: &PluginValue,
    ) -> PluginInfo;
    async fn data(&self, cx: &UnscopedHostCx) -> PluginValue;
    async fn launcher(
        &self,
        repo: &RepoCtx,
        settings: &PluginValue,
    ) -> Option<Arc<dyn Launcher>>;
    async fn fetch(
        &self,
        query: Value,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Node>;
    async fn act(
        &self,
        action: Value,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Option<Value>>;
    async fn resume(&self, cx: &UnscopedHostCx);
    fn fill(&self, fills: &mut Fills);
    fn provide(&self, services: Services) -> Services;
}

/// Only the matching host half can be attached to a UI registration.
#[async_trait]
pub(super) trait Binding<P: UiPlugin>: Send + Sync {
    fn early(&self, fills: &mut Fills);
    async fn open(
        self: Arc<Self>,
        ui: Arc<Typed<P>>,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Hosted>;
}

#[async_trait]
impl<H: HostHalf> Binding<H::Plugin> for H {
    fn early(&self, fills: &mut Fills) {
        self.fill_early(fills);
    }

    async fn open(
        self: Arc<Self>,
        ui: Arc<Typed<H::Plugin>>,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Hosted> {
        let state = H::Host::new(&ui.scope_host(cx))
            .await
            .map_err(|error| error.context(format!("plugin {}", ui.name())))?;
        Ok(Arc::new(Instance {
            ui,
            half: self,
            state,
        }))
    }
}

struct Instance<H: HostHalf> {
    ui: Arc<Typed<H::Plugin>>,
    half: Arc<H>,
    state: H::Host,
}

impl<H: HostHalf> Instance<H> {
    fn scope_run(&self, run: &RunCtx) -> RunCtx {
        RunCtx {
            services: run
                .services
                .scoped(self.ui.name(), &self.ui.declaration.reach.services),
            ..run.clone()
        }
    }

    fn gate(&self, plugins: Vec<Box<dyn Plugin>>) -> Vec<Box<dyn Plugin>> {
        let seams = &self.ui.declaration.reach.seams;
        plugins
            .into_iter()
            .map(|plugin| crate::gate::gate(plugin, seams))
            .collect()
    }
}

#[async_trait]
impl<H: HostHalf> HostedPlugin for Instance<H> {
    fn ui(&self) -> &dyn ErasedPlugin {
        self.ui.as_ref()
    }

    async fn agent_plugins(
        &self,
        run: &RunCtx,
        settings: &PluginValue,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let run = self.scope_run(run);
        let plugins = self
            .half
            .agent_plugins(&self.state, &run, settings.get())
            .await?;
        Ok(self.gate(plugins))
    }

    async fn run_tools(
        &self,
        run: &RunCtx,
        settings: &PluginValue,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let run = self.scope_run(run);
        let plugins = self
            .half
            .run_tools(&self.state, &run, settings.get())
            .await?;
        Ok(self.gate(plugins))
    }

    async fn workspace_closed(&self, dir: &std::path::Path) {
        self.half.workspace_closed(&self.state, dir).await;
    }

    fn checkout_instructions(&self) -> Option<&'static str> {
        H::CHECKOUT_INSTRUCTIONS
    }

    async fn catalog(
        &self,
        cx: &UnscopedHostCx,
        settings: &PluginValue,
    ) -> PluginInfo {
        let cx = self.ui.scope_host(cx);
        let info = self.half.catalog(&self.state, &cx, settings.get()).await;
        PluginInfo {
            name: self.name().to_owned(),
            settings: self.ui.has_settings(),
            ui: true,
            rewrites_keep_transcript: self.ui.rewrites_keep_transcript(),
            reach: self.ui.declaration.reach.clone(),
            accent: info.accent.or(self.ui.declaration.accent),
            ..info
        }
    }

    async fn data(&self, cx: &UnscopedHostCx) -> PluginValue {
        let cx = self.ui.scope_host(cx);
        PluginValue::typed(self.half.data(&self.state, &cx).await)
    }

    async fn launcher(
        &self,
        repo: &RepoCtx,
        settings: &PluginValue,
    ) -> Option<Arc<dyn Launcher>> {
        self.half.launcher(&self.state, repo, settings.get()).await
    }

    async fn fetch(
        &self,
        query: Value,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Node> {
        self.half
            .fetch(&self.state, query, &self.ui.scope_host(cx))
            .await
    }

    async fn act(
        &self,
        action: Value,
        cx: &UnscopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        self.half
            .act(&self.state, action, &self.ui.scope_host(cx))
            .await
    }

    async fn resume(&self, cx: &UnscopedHostCx) {
        self.half.resume(&self.state, &self.ui.scope_host(cx)).await;
    }

    fn fill(&self, fills: &mut Fills) {
        fills.filling(self.name(), &self.ui.declaration.reach.fills);
        self.half.fill(&self.state, fills);
    }

    fn provide(&self, services: Services) -> Services {
        let mut provide = crate::Provide::new(
            self.name(),
            &self.ui.declaration.reach.provides,
            services,
        );
        self.half.provide(&self.state, &mut provide);
        provide.into_services()
    }
}
