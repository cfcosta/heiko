//! The plugins an interface has, with their types erased: what `heiko-ui`
//! holds, and the only way a plugin reaches a run.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_agent::plugin::Plugin;
use serde_json::Value;

use crate::{
    Fold,
    HostHalf,
    PluginHost,
    PluginInfo,
    PluginValue,
    RecordOf,
    SettingsOf,
    UiPlugin,
    host::{RepoCtx, RunCtx, ScopedHostCx, UnscopedHostCx},
    manifest::Manifest,
    run::RunCx,
    tree::Node,
    view::{Handle, RunInfo, ViewCx},
};

/// What the interface hands a plugin's UI as it draws: the plugin's
/// values.
pub struct Env<'a> {
    /// The plugin's state in the run drawn, when there is one.
    pub state: Option<&'a PluginValue>,
    pub data: &'a PluginValue,
    pub settings: &'a PluginValue,
    /// Its data for each project, by id.
    pub projects: &'a BTreeMap<String, &'a PluginValue>,
    pub run: Option<&'a RunInfo>,
    pub params: &'a BTreeMap<String, String>,
    pub compact: bool,
    /// The window's width, in pixels.
    pub width: f32,
    pub handle: Handle,
    /// Every run, with the plugin's state in it.
    pub runs: &'a dyn Fn() -> Vec<(RunInfo, PluginValue)>,
    /// A run's tool calls.
    pub cards: &'a dyn Fn(&heiko_agent::tool::RunId) -> Vec<crate::CardInfo>,
    /// Every plugin's data, by plugin.
    pub others: &'a BTreeMap<String, PluginValue>,
    /// The plugin's UI state (ADR 0045).
    pub ui_state: &'a BTreeMap<String, Value>,
    pub transient_ui: &'a BTreeMap<String, Value>,
}

/// A page, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageInfo {
    pub name: &'static str,
}

/// What the composer lists commands from: the plugin's data and, when
/// the composer is in a project, that project's id and the plugin's
/// data for it.
#[derive(Debug, Clone, Copy)]
pub struct CommandsAt<'a> {
    pub data: &'a PluginValue,
    pub project: Option<(&'a str, &'a PluginValue)>,
}

/// A slash command, by name.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    serde::Serialize,
    serde::Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct CommandInfo {
    #[n(0)]
    pub name: String,
    #[n(1)]
    pub hint: String,
    #[n(2)]
    pub args: String,
    #[n(3)]
    pub icon: heiko_ui_data::assets::Icon,
    /// Whether it has a popover while it is written.
    #[n(4)]
    pub popover: bool,
}

/// A host half's state, made once per host by [`ErasedPlugin::host`].
pub type HostState = Box<dyn Any + Send + Sync>;

/// What a host half's hook gives back: a future the host awaits on its
/// runtime (ADR 0028).
pub type HostFuture<'a, T> =
    std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// [`UiPlugin`] and its [`HostHalf`], with their types erased.
pub trait ErasedPlugin: Send + Sync {
    fn name(&self) -> &'static str;

    fn host<'a>(
        &'a self,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, anyhow::Result<HostState>>;
    fn default_settings(&self) -> PluginValue;
    fn agent_plugins<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, anyhow::Result<Vec<Box<dyn Plugin>>>>;
    /// Its tools with state per workspace, for one run or sub-agent.
    fn run_tools<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, anyhow::Result<Vec<Box<dyn Plugin>>>>;
    /// The workspace at `dir` in `repo` closed.
    fn workspace_closed<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        dir: &'a std::path::Path,
    ) -> HostFuture<'a, ()>;
    /// A plugin record was stored for `run` from an interface.
    fn record_stored<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a heiko_agent::tool::RunId,
        body: &'a Value,
    ) -> HostFuture<'a, ()>;
    /// What it adds to a run's prompt of `kind`.
    fn prompt(
        &self,
        host: &HostState,
        kind: crate::RunKind,
        settings: &PluginValue,
    ) -> crate::Prompt;
    fn starting<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, Vec<Value>>;
    fn catalog<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, PluginInfo>;
    fn data<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, PluginValue>;
    fn launcher<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, Option<std::sync::Arc<dyn heiko_agent::launch::Launcher>>>;
    fn project_data<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, PluginValue>;
    /// The id of the issue it gives a run of `project` that started.
    fn run_started<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        started: &'a crate::RunStarted,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, Option<String>>;
    /// A run of `project` landed.
    fn run_landed<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        landed: &'a crate::RunLanded,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()>;
    fn lands_itself<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        workspace: &'a std::path::Path,
    ) -> HostFuture<'a, bool>;
    fn conversation_model<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
    ) -> HostFuture<'a, Option<crate::ModelPick>>;
    fn act<'a>(
        &'a self,
        host: &'a HostState,
        action: Value,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, anyhow::Result<Option<Value>>>;
    /// Starts again the jobs a restart cut off, as the host starts.
    fn resume<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()>;
    /// First-run setup ended, with these repositories picked.
    fn setup_finished<'a>(
        &'a self,
        host: &'a HostState,
        repos: &'a [crate::points::SetupRepo],
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()>;
    /// Fills the slots it fills, from its host state.
    fn fill(&self, host: &HostState, fills: &mut crate::slots::Fills);
    /// Fills the slots needed before any host state is made.
    fn fill_early(&self, fills: &mut crate::slots::Fills);
    /// The kinds of heiko's own repository it keeps.
    fn repo_kinds(&self) -> Vec<crate::kinds::KindHost>;
    /// `services` and those it provides now ([`HostHalf::provide`]).
    fn provide(
        &self,
        host: &HostState,
        services: crate::Services,
    ) -> crate::Services;

    /// Folds `body`, a record the plugin published (or the details of a
    /// rewrite, [`crate::REWRITE`]), into its state in a run.
    fn apply(&self, state: &mut PluginValue, body: &Value, run: &mut dyn RunCx);

    fn reply(&self, reply: Value, handle: &Handle);
    /// Carries out the plugin's own `action` from one of its trees, with
    /// `env` where the tree was drawn ([`UiPlugin::on_action`]).
    fn on_action(&self, action: &str, args: &Value, env: Env<'_>);
    fn page_updated(
        &self,
        page: &str,
        event: crate::view::PageUpdate<'_>,
        env: Env<'_>,
    );
    fn contributes_to(&self) -> Vec<&'static str>;
    /// What the plugin contributes at `point`, given its context, with
    /// each contribution's order.
    fn contribute(
        &self,
        point: &str,
        point_cx: &dyn Any,
        env: Env<'_>,
    ) -> Vec<(i32, Box<dyn Any>)>;
    /// Whether it draws a settings pane (`Manifest::settings`).
    fn has_settings(&self) -> bool;
    /// Its settings pane, with `env.settings` the value for the scope in
    /// `env.params`.
    fn draw_settings(&self, env: Env<'_>) -> Option<Node>;
    fn pages(&self) -> Vec<PageInfo>;
    fn page_title(&self, page: &str, env: Env<'_>) -> Option<String>;
    /// The page's tree, and whether the interface frames it.
    fn draw_page(&self, page: &str, env: Env<'_>) -> Option<(Node, bool)>;
    /// Its commands: the manifest's, then those it lists from `at`.
    fn commands(&self, at: CommandsAt<'_>) -> Vec<CommandInfo>;
    /// Runs the command `name` in the project `project`; false when the
    /// plugin has none.
    fn run_command(
        &self,
        name: &str,
        args: &str,
        project: Option<&str>,
        env: Env<'_>,
    ) -> bool;
    /// The popover of command `name` while it is written.
    fn command_popover(
        &self,
        name: &str,
        args: &str,
        env: Env<'_>,
    ) -> Option<Node>;
    /// The keys it binds statically, in its manifest's order ([`Manifest::key`]).
    fn keys(&self) -> Vec<&'static str>;
    /// Dynamic keys listed from its current `data` ([`Manifest::listed_keys`]).
    fn listed_keys(&self, data: &PluginValue) -> Vec<String>;
    /// What it declares of itself ([`UiPlugin::declaration`]).
    fn declaration(&self) -> &crate::Declaration;
    /// What it reads outside repositories ([`crate::Declaration::reads`]).
    fn reads(&self) -> &[String] {
        &self.declaration().reach.reads
    }
    /// Runs what its `key` does, pressed `at`; false when it binds none.
    fn press_key(&self, key: &str, at: &crate::KeyAt, env: Env<'_>) -> bool;
    /// What a run on `prompt` is about, when the plugin reads it as its
    /// own: `/goal the tests pass` is about the tests passing.
    fn read_prompt(&self, prompt: &str) -> Option<String>;
    fn rewrites_keep_transcript(&self) -> bool;
    /// Plugin-owned client surfaces registered on this plugin's manifest (ADR 0089).
    fn client_surfaces(
        &self,
    ) -> &[Box<dyn crate::client_surface::ClientSurface>];
}

/// The host half of a plugin whose own is not here: an interface's,
/// which runs no agents. Asked for anything only a host does, it fails.
pub struct NoHost<P>(std::marker::PhantomData<fn() -> P>);

impl<P> Default for NoHost<P> {
    fn default() -> Self {
        Self(std::marker::PhantomData)
    }
}

impl<P: UiPlugin> HostHalf for NoHost<P> {
    type Plugin = P;
    type Host = Missing;

    async fn agent_plugins(
        &self,
        _: &Missing,
        _: &RunCtx,
        _: &SettingsOf<Self>,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        unreachable!("a plugin without its host half has no host state")
    }

    async fn catalog(
        &self,
        _: &Missing,
        _: &ScopedHostCx,
        _: &SettingsOf<Self>,
    ) -> PluginInfo {
        unreachable!("a plugin without its host half has no host state")
    }
}

/// The host state of a plugin without its host half, which cannot be
/// made: a host that reaches such a plugin fails as it starts, naming it.
pub struct Missing;

impl PluginHost for Missing {
    async fn new(_: &ScopedHostCx) -> anyhow::Result<Self> {
        anyhow::bail!(
            "its host half is not in this registry (Registry::with_host)"
        )
    }
}

struct Typed<P: UiPlugin, H: HostHalf<Plugin = P>> {
    plugin: P,
    half: H,
    manifest: Manifest<P>,
    declaration: crate::Declaration,
}

impl<P: UiPlugin, H: HostHalf<Plugin = P>> Typed<P, H> {
    /// `cx` as this plugin is given it: the services it declared.
    fn scope_host(&self, cx: &UnscopedHostCx) -> ScopedHostCx {
        cx.scoped(self.plugin.name(), &self.declaration.reach.services)
    }

    /// `run` as this plugin is given it: the services it declared.
    fn scope_run(&self, run: &RunCtx) -> RunCtx {
        RunCtx {
            services: run
                .services
                .scoped(self.plugin.name(), &self.declaration.reach.services),
            ..run.clone()
        }
    }

    /// `plugins`, called only at the seams this plugin declared.
    fn gate(
        &self,
        _run: &RunCtx,
        plugins: anyhow::Result<Vec<Box<dyn Plugin>>>,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let seams = &self.declaration.reach.seams;
        Ok(plugins?
            .into_iter()
            .map(|plugin| crate::gate::gate(plugin, seams))
            .collect())
    }

    fn host_of<'h>(&self, host: &'h HostState) -> &'h H::Host {
        host.downcast_ref()
            .expect("a host state is made by its own plugin")
    }

    /// Runs `f` with a [`ViewCx`] made from `env`.
    fn with_view<R>(
        &self,
        env: Env<'_>,
        f: impl for<'b> FnOnce(&mut ViewCx<'b, P>) -> R,
    ) -> R {
        let mut view = ViewCx::new(
            &self.plugin,
            env.state.map(PluginValue::get::<P::State>),
            env.data.get::<P::Data>(),
            env.settings.get::<P::Settings>(),
            env.projects,
            env.run,
            env.params,
            env.compact,
            env.width,
            env.handle,
            env.runs,
            env.cards,
        )
        .with_others(env.others)
        .with_ui_state(env.ui_state)
        .with_transient_ui(env.transient_ui);
        f(&mut view)
    }
}

impl<P: UiPlugin, H: HostHalf<Plugin = P>> ErasedPlugin for Typed<P, H> {
    fn name(&self) -> &'static str {
        self.plugin.name()
    }

    fn host<'a>(
        &'a self,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, anyhow::Result<HostState>> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            let host =
                <H::Host as PluginHost>::new(&cx).await.map_err(|error| {
                    error.context(format!("plugin {}", self.plugin.name()))
                })?;
            Ok(Box::new(host) as HostState)
        })
    }

    fn default_settings(&self) -> PluginValue {
        PluginValue::typed(P::Settings::default())
    }

    fn agent_plugins<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, anyhow::Result<Vec<Box<dyn Plugin>>>> {
        Box::pin(async move {
            let run = self.scope_run(run);
            self.gate(
                &run,
                self.half
                    .agent_plugins(self.host_of(host), &run, settings.get())
                    .await,
            )
        })
    }

    fn run_tools<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, anyhow::Result<Vec<Box<dyn Plugin>>>> {
        Box::pin(async move {
            let run = self.scope_run(run);
            self.gate(
                &run,
                self.half
                    .run_tools(self.host_of(host), &run, settings.get())
                    .await,
            )
        })
    }

    fn workspace_closed<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        dir: &'a std::path::Path,
    ) -> HostFuture<'a, ()> {
        Box::pin(self.half.workspace_closed(self.host_of(host), repo, dir))
    }

    fn record_stored<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a heiko_agent::tool::RunId,
        body: &'a Value,
    ) -> HostFuture<'a, ()> {
        Box::pin(self.half.record_stored(self.host_of(host), run, body))
    }

    fn prompt(
        &self,
        host: &HostState,
        kind: crate::RunKind,
        settings: &PluginValue,
    ) -> crate::Prompt {
        self.half.prompt(self.host_of(host), kind, settings.get())
    }

    fn starting<'a>(
        &'a self,
        host: &'a HostState,
        run: &'a RunCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, Vec<Value>> {
        Box::pin(async move {
            let run = self.scope_run(run);
            let records: Vec<RecordOf<P>> = self
                .half
                .starting(self.host_of(host), &run, settings.get())
                .await;
            records
                .iter()
                .map(|record| {
                    serde_json::to_value(record)
                        .expect("a plugin's record serializes")
                })
                .collect()
        })
    }

    fn catalog<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, PluginInfo> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            let info = self
                .half
                .catalog(self.host_of(host), &cx, settings.get())
                .await;
            let accent = info.accent.or(self.declaration.accent);
            PluginInfo {
                name: self.plugin.name().to_owned(),
                settings: self.manifest.settings.is_some(),
                ui: true,
                rewrites_keep_transcript: self
                    .plugin
                    .rewrites_keep_transcript(),
                reach: self.declaration.reach.clone(),
                accent,
                ..info
            }
        })
    }

    fn data<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, PluginValue> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            PluginValue::typed(self.half.data(self.host_of(host), &cx).await)
        })
    }

    fn launcher<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        settings: &'a PluginValue,
    ) -> HostFuture<'a, Option<std::sync::Arc<dyn heiko_agent::launch::Launcher>>>
    {
        Box::pin(self.half.launcher(self.host_of(host), repo, settings.get()))
    }

    fn project_data<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, PluginValue> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            PluginValue::typed(
                self.half
                    .project_data(self.host_of(host), project, &cx)
                    .await,
            )
        })
    }

    fn run_started<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        started: &'a crate::RunStarted,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, Option<String>> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            self.half
                .run_started(self.host_of(host), project, started, &cx)
                .await
        })
    }

    fn run_landed<'a>(
        &'a self,
        host: &'a HostState,
        project: &'a crate::ProjectCtx,
        landed: &'a crate::RunLanded,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            self.half
                .run_landed(self.host_of(host), project, landed, &cx)
                .await
        })
    }

    fn lands_itself<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
        workspace: &'a std::path::Path,
    ) -> HostFuture<'a, bool> {
        Box::pin(self.half.lands_itself(self.host_of(host), repo, workspace))
    }

    fn conversation_model<'a>(
        &'a self,
        host: &'a HostState,
        repo: &'a RepoCtx,
    ) -> HostFuture<'a, Option<crate::ModelPick>> {
        Box::pin(self.half.conversation_model(self.host_of(host), repo))
    }

    fn act<'a>(
        &'a self,
        host: &'a HostState,
        action: Value,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, anyhow::Result<Option<Value>>> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            self.half.act(self.host_of(host), action, &cx).await
        })
    }

    fn resume<'a>(
        &'a self,
        host: &'a HostState,
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            self.half.resume(self.host_of(host), &cx).await
        })
    }

    fn setup_finished<'a>(
        &'a self,
        host: &'a HostState,
        repos: &'a [crate::points::SetupRepo],
        cx: &'a UnscopedHostCx,
    ) -> HostFuture<'a, ()> {
        Box::pin(async move {
            let cx = self.scope_host(cx);
            self.half
                .setup_finished(self.host_of(host), repos, &cx)
                .await
        })
    }

    fn fill(&self, host: &HostState, fills: &mut crate::slots::Fills) {
        fills.filling(self.plugin.name(), &self.declaration.reach.fills);
        self.half.fill(self.host_of(host), fills);
    }

    fn repo_kinds(&self) -> Vec<crate::kinds::KindHost> {
        self.plugin.repo_kinds()
    }

    fn fill_early(&self, fills: &mut crate::slots::Fills) {
        fills.filling(self.plugin.name(), &self.declaration.reach.fills);
        self.half.fill_early(fills);
    }

    fn provide(
        &self,
        host: &HostState,
        services: crate::Services,
    ) -> crate::Services {
        let mut provide = crate::Provide::new(
            self.plugin.name(),
            &self.declaration.reach.provides,
            services,
        );
        self.half.provide(self.host_of(host), &mut provide);
        provide.into_services()
    }

    fn apply(
        &self,
        state: &mut PluginValue,
        body: &Value,
        run: &mut dyn RunCx,
    ) {
        let state = state.get_mut::<P::State>();
        if let Some(details) = body.get(crate::REWRITE)
            && body.get("kind").is_none()
        {
            state.rewritten(details.clone(), run);
            return;
        }
        if let Some(record) =
            heiko_agent::plugin::read_record(self.plugin.name(), body)
        {
            state.apply(record, run);
        }
    }

    fn reply(&self, reply: Value, handle: &Handle) {
        self.plugin.reply(reply, handle);
    }

    fn on_action(&self, action: &str, args: &Value, env: Env<'_>) {
        self.with_view(env, |view| self.plugin.on_action(action, args, view));
    }

    fn page_updated(
        &self,
        page: &str,
        event: crate::view::PageUpdate<'_>,
        env: Env<'_>,
    ) {
        self.with_view(env, |view| self.plugin.page_updated(page, event, view));
    }

    fn contributes_to(&self) -> Vec<&'static str> {
        let mut points: Vec<&'static str> = self
            .manifest
            .contributions
            .iter()
            .map(|contribution| contribution.point)
            .collect();
        points.dedup();
        points
    }

    fn contribute(
        &self,
        point: &str,
        point_cx: &dyn Any,
        env: Env<'_>,
    ) -> Vec<(i32, Box<dyn Any>)> {
        let mine: Vec<_> = self
            .manifest
            .contributions
            .iter()
            .filter(|contribution| contribution.point == point)
            .collect();
        if mine.is_empty() {
            return Vec::new();
        }
        self.with_view(env, |view| {
            let mut out = Vec::new();
            for contribution in mine {
                for item in (contribution.contribute)(point_cx, view) {
                    out.push((contribution.order, item));
                }
            }
            out
        })
    }

    fn has_settings(&self) -> bool {
        self.manifest.settings.is_some()
    }

    fn draw_settings(&self, env: Env<'_>) -> Option<Node> {
        let draw = self.manifest.settings.as_ref()?;
        Some(self.with_view(env, |view| draw(view)))
    }

    fn pages(&self) -> Vec<PageInfo> {
        self.manifest
            .pages
            .iter()
            .map(|page| PageInfo { name: page.name })
            .collect()
    }

    fn page_title(&self, page: &str, env: Env<'_>) -> Option<String> {
        let page = self.manifest.pages.iter().find(|p| p.name == page)?;
        Some(self.with_view(env, |view| page.title_of(view)))
    }

    fn draw_page(&self, page: &str, env: Env<'_>) -> Option<(Node, bool)> {
        let page = self.manifest.pages.iter().find(|p| p.name == page)?;
        Some(self.with_view(env, |view| page.draw(view)))
    }

    fn commands(&self, at: CommandsAt<'_>) -> Vec<CommandInfo> {
        let own = self.manifest.commands.iter().map(|command| CommandInfo {
            name: command.name.to_owned(),
            hint: command.hint.to_owned(),
            args: command.args.to_owned(),
            icon: command.icon,
            popover: command.has_popover(),
        });
        let listed = self.manifest.listed.as_ref().map(|listed| {
            let project =
                at.project.map(|(_, value)| value.get::<P::ProjectData>());
            (listed.list)(at.data.get::<P::Data>(), project)
        });
        let mut commands: Vec<CommandInfo> = own.collect();
        for command in listed.into_iter().flatten() {
            if commands.iter().any(|known| known.name == command.name) {
                continue;
            }
            commands.push(CommandInfo {
                name: command.name,
                hint: command.hint,
                args: command.args,
                icon: command.icon,
                popover: command.popover,
            });
        }
        commands
    }

    fn run_command(
        &self,
        name: &str,
        args: &str,
        project: Option<&str>,
        env: Env<'_>,
    ) -> bool {
        if let Some(command) =
            self.manifest.commands.iter().find(|c| c.name == name)
        {
            self.with_view(env, |view| command.run(args, view));
            return true;
        }
        let Some(listed) = &self.manifest.listed else {
            return false;
        };
        self.with_view(env, |view| (listed.run)(name, args, project, view));
        true
    }

    fn command_popover(
        &self,
        name: &str,
        args: &str,
        env: Env<'_>,
    ) -> Option<Node> {
        if let Some(command) =
            self.manifest.commands.iter().find(|c| c.name == name)
        {
            return self
                .with_view(env, |view| command.draw_popover(args, view));
        }
        let popover = self.manifest.listed.as_ref()?.popover.as_ref()?;
        self.with_view(env, |view| popover(name, args, view))
    }

    fn keys(&self) -> Vec<&'static str> {
        self.manifest.keys.iter().map(|key| key.key).collect()
    }

    fn listed_keys(&self, data: &PluginValue) -> Vec<String> {
        let Some(listed) = &self.manifest.listed_keys else {
            return Vec::new();
        };
        (listed.list)(data.get::<P::Data>())
    }

    fn declaration(&self) -> &crate::Declaration {
        &self.declaration
    }

    fn press_key(&self, key: &str, at: &crate::KeyAt, env: Env<'_>) -> bool {
        if let Some(bound) = self.manifest.keys.iter().find(|k| k.key == key) {
            self.with_view(env, |view| (bound.press)(at, view));
            return true;
        }
        let Some(listed) = &self.manifest.listed_keys else {
            return false;
        };
        let active = (listed.list)(env.data.get::<P::Data>());
        if !active.iter().any(|k| k == key) {
            return false;
        }
        self.with_view(env, |view| (listed.press)(key, at, view));
        true
    }

    fn read_prompt(&self, prompt: &str) -> Option<String> {
        self.plugin.read_prompt(prompt)
    }

    fn rewrites_keep_transcript(&self) -> bool {
        self.plugin.rewrites_keep_transcript()
    }

    fn client_surfaces(
        &self,
    ) -> &[Box<dyn crate::client_surface::ClientSurface>] {
        &self.manifest.client_surfaces
    }
}

/// The plugins an interface has, in their declared order
/// ([`crate::Declaration::after`]), the rest by name: the order the host
/// adds them to a run's agent, and the order their contributions sit in
/// among equals.
#[derive(Default)]
pub struct Registry {
    plugins: Vec<Arc<dyn ErasedPlugin>>,
    /// Plugin indices subscribed to each point name, in declared plugin order.
    by_point: BTreeMap<&'static str, Vec<usize>>,
    /// Each slot's order: who fills it first when several can (ADR
    /// 0045), by slot name.
    slot_orders: BTreeMap<&'static str, Vec<&'static str>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `plugin`, with its UI and without its host half: what an
    /// interface has. A host gives it its half with [`Self::host`].
    ///
    /// # Panics
    ///
    /// When its `after` and `before` make a cycle with the plugins here,
    /// naming two in it ([`crate::declare::order`]).
    pub fn with<P: UiPlugin>(mut self, plugin: P) -> Self {
        let manifest = plugin.manifest();
        let declaration = plugin.declaration();
        self.plugins.push(Arc::new(Typed {
            plugin,
            half: NoHost::<P>::default(),
            manifest,
            declaration,
        }));
        self.order();
        self
    }

    /// Puts the plugins in their declared order: every `after` and
    /// `before` kept, the rest by name. The order they were added in
    /// never decides.
    fn order(&mut self) {
        let order = {
            let plugins: Vec<(&str, &crate::Declaration)> = self
                .plugins
                .iter()
                .map(|plugin| (plugin.name(), plugin.declaration()))
                .collect();
            crate::declare::order(&plugins).unwrap_or_else(|(first, second)| {
                panic!(
                    "the plugins {first} and {second} are each declared to \
                     come after the other"
                )
            })
        };
        let mut plugins: Vec<Option<Arc<dyn ErasedPlugin>>> =
            std::mem::take(&mut self.plugins)
                .into_iter()
                .map(Some)
                .collect();
        self.plugins = order
            .into_iter()
            .map(|at| plugins[at].take().expect("each plugin once"))
            .collect();
        self.reindex_points();
    }

    fn reindex_points(&mut self) {
        self.by_point.clear();
        for (idx, plugin) in self.plugins.iter().enumerate() {
            let mut seen = BTreeSet::new();
            for point in plugin.contributes_to() {
                if seen.insert(point) {
                    self.by_point.entry(point).or_default().push(idx);
                }
            }
        }
    }

    /// Adds `plugin` together with its host half `half`, replacing any
    /// UI-only entry for the same plugin already in the registry.
    ///
    /// # Panics
    ///
    /// When its `after` and `before` make a cycle with the plugins here,
    /// naming two in it ([`crate::declare::order`]).
    pub fn with_host<H: HostHalf>(
        mut self,
        plugin: H::Plugin,
        half: H,
    ) -> Self {
        let name = plugin.name();
        let manifest = plugin.manifest();
        let declaration = plugin.declaration();
        let entry: Arc<dyn ErasedPlugin> = Arc::new(Typed {
            plugin,
            half,
            manifest,
            declaration,
        });
        if let Some(slot) = self.plugins.iter().position(|p| p.name() == name) {
            self.plugins[slot] = entry;
        } else {
            self.plugins.push(entry);
        }
        self.order();
        self
    }

    /// Declares `slot`'s order: of the plugins that can fill it, the
    /// first of `order` does until the person picks another
    /// ([`crate::slots::Fills`]). The registration order never decides.
    pub fn slot_order<T: ?Sized>(
        mut self,
        slot: &crate::slots::Slot<T>,
        order: &[&'static str],
    ) -> Self {
        self.slot_orders.insert(slot.name(), order.to_vec());
        self
    }

    /// The fillers' table, empty, with every slot's declared order.
    pub fn fills(&self) -> crate::slots::Fills {
        let mut fills = crate::slots::Fills::default();
        for (slot, order) in &self.slot_orders {
            fills.declare(slot, order);
        }
        fills
    }

    pub fn plugins(&self) -> impl Iterator<Item = &Arc<dyn ErasedPlugin>> {
        self.plugins.iter()
    }

    /// Only the plugins registered to contribute to `point`, yielding their
    /// original registry order index `(n, plugin)`.
    pub fn plugins_for_point(
        &self,
        point: &str,
    ) -> impl Iterator<Item = (usize, &Arc<dyn ErasedPlugin>)> {
        self.by_point
            .get(point)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            .iter()
            .map(|&idx| (idx, &self.plugins[idx]))
    }

    pub fn get(&self, name: &str) -> Option<&Arc<dyn ErasedPlugin>> {
        self.plugins.iter().find(|plugin| plugin.name() == name)
    }

    /// All plugin-owned client surfaces registered across plugins (ADR 0089).
    pub fn client_surfaces(
        &self,
    ) -> impl Iterator<Item = &dyn crate::client_surface::ClientSurface> {
        self.plugins
            .iter()
            .flat_map(|plugin| plugin.client_surfaces().iter().map(Box::as_ref))
    }

    /// Keys of client surfaces that own a dedicated plugin route.
    pub fn dedicated_surface_keys(&self) -> Vec<&'static str> {
        self.client_surfaces()
            .filter(|surface| surface.dedicated_plugin_route())
            .map(|surface| surface.key())
            .collect()
    }

    /// Captures all registered client surfaces once, returning `(state_key, output)`.
    pub fn capture_client_surfaces(
        &self,
        host: &dyn crate::client_surface::ClientSurfaceHost,
    ) -> Vec<(&'static str, crate::client_surface::ClientSurfaceOutput)> {
        let mut outputs = Vec::new();
        for surface in self.client_surfaces() {
            if let Some(output) = surface.capture(host) {
                outputs.push((surface.key(), output));
            }
        }
        outputs
    }

    /// Forwards a client dispatch action to the first surface that handles it.
    pub fn dispatch_client_surface(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn crate::client_surface::ClientActionHost,
    ) -> bool {
        for surface in self.client_surfaces() {
            if surface.dispatch(kind, payload, host) {
                return true;
            }
        }
        false
    }

    /// Broadcasts a completed host plugin action to all registered client surfaces.
    pub fn notify_plugin_action_finished(
        &self,
        event: &crate::client_surface::PluginActionFinished,
        host: &mut dyn crate::client_surface::ClientActionHost,
    ) {
        for surface in self.client_surfaces() {
            surface.on_plugin_action_finished(event, host);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde::{Deserialize, Serialize};
    use serde_json::json;

    use super::*;
    use crate::{
        Manifest,
        points::{AtRun, STATUS},
        view::PluginStatus,
    };

    /// Counts what it is published, and anchors each at the transcript.
    struct Counter;

    /// What the counter folds: the numbers published to it.
    #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
    struct Counted(Vec<u32>);

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    enum Count {
        N { n: u32 },
    }

    impl Fold for Counted {
        type Record = Count;

        fn apply(&mut self, record: Count, run: &mut dyn RunCx) {
            let Count::N { n } = record;
            self.0.push(n);
            run.transcript(&format!("n-{n}"));
        }
    }

    impl UiPlugin for Counter {
        type State = Counted;
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "counter"
        }

        fn declaration(&self) -> crate::Declaration {
            crate::Declaration::new()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new().contribute(STATUS, |cx: &AtRun, view| {
                Some(PluginStatus {
                    name: cx.run.title.clone(),
                    state: format!("{:?}", view.state),
                    tone: Default::default(),
                })
            })
        }
    }

    /// Folding through the registry is folding the typed state: every
    /// record lands in order, with its anchor. A body the plugin cannot
    /// read changes nothing.
    #[hegel::test(test_cases = 100)]
    fn the_erased_fold_is_the_typed_fold(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let bodies: Vec<Option<u32>> =
            tc.draw(gs::vecs(gs::optional(gs::integers::<u32>())).max_size(8));
        let registry = Registry::new().with(Counter);
        let plugin = registry.get("counter").unwrap();
        let mut state = PluginValue::default();
        let mut anchors = crate::testing::FakeRun::default();
        for body in &bodies {
            let body = match body {
                Some(n) => json!({ "kind": "n", "n": n }),
                None => json!({ "kind": "other" }),
            };
            plugin.apply(&mut state, &body, &mut anchors);
        }
        let kept: Vec<u32> = bodies.iter().flatten().copied().collect();
        // A record the plugin cannot read is skipped.
        assert_eq!(state.get::<Counted>().0, kept);
        let keys: Vec<String> = kept.iter().map(|n| format!("n-{n}")).collect();
        assert_eq!(anchors.anchors, keys);
    }

    /// Counts on the host too: its host state is made from the host's
    /// context.
    struct CounterHost;

    impl HostHalf for CounterHost {
        type Plugin = Counter;
        type Host = ();

        async fn agent_plugins(
            &self,
            _: &(),
            _: &RunCtx,
            _: &(),
        ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
            Ok(Vec::new())
        }

        async fn catalog(
            &self,
            _: &(),
            _: &ScopedHostCx,
            _: &(),
        ) -> PluginInfo {
            PluginInfo::default()
        }
    }

    /// Another plugin, so the registry has an order to keep.
    struct Other;

    impl UiPlugin for Other {
        type State = ();
        type Data = ();
        type ProjectData = ();
        type Settings = ();

        fn name(&self) -> &'static str {
            "other"
        }

        fn declaration(&self) -> crate::Declaration {
            crate::Declaration::new()
        }

        fn manifest(&self) -> Manifest<Self> {
            Manifest::new()
        }
    }

    /// A host half takes its plugin's place: the order stays, the plugin
    /// makes its host state, and one still without its half fails to,
    /// naming itself.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test is a synchronous entry point (ADR 0028)"
    )]
    fn a_host_half_goes_to_its_plugin_in_place() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let cx = UnscopedHostCx::new(
            store,
            runtime.handle().clone(),
            crate::Services::default(),
            std::path::PathBuf::from("/data/heiko"),
            Vec::new(),
            Arc::new(|_| {}),
        );
        let registry =
            Registry::new().with(Other).with_host(Counter, CounterHost);
        let names: Vec<&str> =
            registry.plugins().map(|plugin| plugin.name()).collect();
        assert_eq!(names, ["counter", "other"]);
        let counter = registry.get("counter").unwrap();
        assert!(runtime.block_on(counter.host(&cx)).is_ok());
        let other = registry.get("other").unwrap();
        let error = runtime.block_on(other.host(&cx)).err().unwrap();
        assert!(format!("{error:#}").contains("plugin other"), "{error:#}");
    }
}
