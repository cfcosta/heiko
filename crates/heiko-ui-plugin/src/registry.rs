//! The plugins an interface has, with their types erased: what `heiko-ui`
//! holds, and the only way a plugin reaches a run.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

mod hosted;
use hosted::Binding;
pub use hosted::{Hosted, HostedPlugin};
use serde_json::Value;

use crate::{
    Fold,
    HostHalf,
    PluginValue,
    UiPlugin,
    host::{ScopedHostCx, UnscopedHostCx},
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
    /// Borrowed from the catalog so only views needing owner data look it up.
    pub owners: Option<&'a crate::OwnerCatalog>,
    pub run: Option<&'a RunInfo>,
    pub params: &'a BTreeMap<String, String>,
    pub compact: bool,
    /// The window's width, in pixels.
    pub width: f32,
    pub handle: Handle,
    /// Every plugin's data, by plugin.
    pub others: &'a BTreeMap<String, PluginValue>,
    /// The plugin's UI state (ADR 0045).
    pub ui_state: &'a BTreeMap<String, Value>,
}

/// A page, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageInfo {
    pub name: &'static str,
}

/// What a host half's hook gives back: a future the host awaits on its
/// runtime (ADR 0028).
pub type HostFuture<'a, T> =
    std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// An interface registration. UI-only plugins have no host initializer.
pub trait ErasedPlugin: Send + Sync {
    fn name(&self) -> &'static str;
    fn default_settings(&self) -> PluginValue;
    fn host(
        self: Arc<Self>,
        cx: &UnscopedHostCx,
    ) -> Option<HostFuture<'_, anyhow::Result<Hosted>>>;
    /// Fills the slots needed before any host state is made.
    fn fill_early(&self, fills: &mut crate::slots::Fills);
    fn managed_repo(&self) -> Option<crate::ManagedRepo>;

    /// Folds `body`, a record the plugin published (or the details of a
    /// rewrite, [`crate::REWRITE`]), into its state in a run.
    fn apply(&self, state: &mut PluginValue, body: &Value, run: &mut dyn RunCx);

    fn reply(&self, reply: Value, handle: &Handle);
    /// Carries out the plugin's own `action` from one of its trees, with
    /// `env` where the tree was drawn ([`UiPlugin::on_action`]).
    fn on_action(&self, action: &str, args: &Value, env: Env<'_>);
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
    /// Static commands take precedence over dynamic names in the composer.
    fn commands(
        &self,
        data: &PluginValue,
        owner: crate::OwnerId,
        info: Option<&crate::OwnerInfo>,
    ) -> Vec<crate::ListedCommand>;
    fn run_command(&self, name: &str, args: &str, env: Env<'_>) -> bool;
    /// The popover of command `name` while it is written.
    fn command_popover(
        &self,
        name: &str,
        args: &str,
        env: Env<'_>,
    ) -> Option<Node>;
    /// What it declares of itself ([`UiPlugin::declaration`]).
    fn declaration(&self) -> &crate::Declaration;
    /// What it reads outside repositories ([`crate::Declaration::reads`]).
    fn reads(&self) -> &[String] {
        &self.declaration().reach.reads
    }
    /// What a run on `prompt` is about, when the plugin reads it as its
    /// own: `/goal the tests pass` is about the tests passing.
    fn read_prompt(&self, prompt: &str) -> Option<String>;
    fn rewrites_keep_transcript(&self) -> bool;
    /// Plugin-owned client surfaces registered on this plugin's manifest (ADR 0089).
    fn client_surfaces(
        &self,
    ) -> &[Box<dyn crate::client_surface::ClientSurface>];
}

struct Typed<P: UiPlugin> {
    plugin: P,
    half: Option<Arc<dyn Binding<P>>>,
    manifest: Manifest<P>,
    declaration: crate::Declaration,
}

impl<P: UiPlugin> Typed<P> {
    fn new(plugin: P, half: Option<Arc<dyn Binding<P>>>) -> Self {
        let manifest = plugin.manifest();
        let declaration = plugin.declaration();
        Self {
            plugin,
            half,
            manifest,
            declaration,
        }
    }

    /// `cx` as this plugin is given it: the services it declared.
    fn scope_host(&self, cx: &UnscopedHostCx) -> ScopedHostCx {
        cx.scoped(self.plugin.name(), &self.declaration.reach.services)
    }

    /// Runs `f` with a [`ViewCx`] made from `env`.
    fn with_view<R>(
        &self,
        env: Env<'_>,
        f: impl for<'b> FnOnce(&mut ViewCx<'b, P>) -> R,
    ) -> R {
        let mut view = ViewCx::bind(&self.plugin, env);
        f(&mut view)
    }
}

impl<P: UiPlugin> ErasedPlugin for Typed<P> {
    fn name(&self) -> &'static str {
        self.plugin.name()
    }

    fn default_settings(&self) -> PluginValue {
        PluginValue::typed(P::Settings::default())
    }

    fn host(
        self: Arc<Self>,
        cx: &UnscopedHostCx,
    ) -> Option<HostFuture<'_, anyhow::Result<Hosted>>> {
        let binding = self.half.clone()?;
        Some(binding.open(self, cx))
    }

    fn managed_repo(&self) -> Option<crate::ManagedRepo> {
        self.plugin.managed_repo()
    }

    fn fill_early(&self, fills: &mut crate::slots::Fills) {
        if let Some(half) = &self.half {
            fills.filling(self.plugin.name(), &self.declaration.reach.fills);
            half.early(fills);
        }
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
        let mut mine = self
            .manifest
            .contributions
            .iter()
            .filter(|contribution| contribution.point == point)
            .peekable();
        if mine.peek().is_none() {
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

    fn commands(
        &self,
        data: &PluginValue,
        owner: crate::OwnerId,
        info: Option<&crate::OwnerInfo>,
    ) -> Vec<crate::ListedCommand> {
        let own =
            self.manifest
                .commands
                .iter()
                .map(|command| crate::ListedCommand {
                    target: crate::CommandTarget::Named {
                        popover: command.has_popover(),
                    },
                    name: command.name.to_owned(),
                    hint: command.hint.to_owned(),
                    args: command.args.to_owned(),
                    icon: command.icon,
                });
        let listed = self.manifest.listed.iter().flat_map(|listed| {
            (listed.list)(data.get::<P::Data>(), owner, info)
        });
        own.chain(listed).collect()
    }

    fn run_command(&self, name: &str, args: &str, env: Env<'_>) -> bool {
        if let Some(command) =
            self.manifest.commands.iter().find(|c| c.name == name)
        {
            self.with_view(env, |view| command.run(args, view));
            return true;
        }
        let Some(listed) = &self.manifest.listed else {
            return false;
        };
        self.with_view(env, |view| (listed.run)(name, args, view));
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

    fn declaration(&self) -> &crate::Declaration {
        &self.declaration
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
    /// interface has. A host gives it its half with [`Self::with_host`].
    ///
    /// # Panics
    ///
    /// When its `after` and `before` make a cycle with the plugins here,
    /// naming two in it ([`crate::declare::order`]).
    pub fn with<P: UiPlugin>(mut self, plugin: P) -> Self {
        self.plugins.push(Arc::new(Typed::new(plugin, None)));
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
        let entry: Arc<dyn ErasedPlugin> =
            Arc::new(Typed::new(plugin, Some(Arc::new(half))));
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

    pub fn dispatch_client_reply(
        &self,
        plugin: &str,
        request: crate::client_surface::OperationId,
        reply: &serde_json::Value,
        host: &mut dyn crate::client_surface::ClientActionHost,
    ) -> bool {
        self.client_surfaces().any(|surface| {
            surface.on_plugin_reply(plugin, request, reply, host)
        })
    }

    /// Broadcasts a completed host plugin action to all registered client surfaces.
    pub fn notify_plugin_action_finished(
        &self,
        event: &crate::client_surface::ActionResult<'_>,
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
        PluginInfo,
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
        type Host = std::sync::atomic::AtomicUsize;

        async fn act(
            &self,
            state: &Self::Host,
            _: Value,
            _: &ScopedHostCx,
        ) -> anyhow::Result<Option<Value>> {
            Ok(Some(json!(
                state.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            )))
        }

        async fn catalog(
            &self,
            _: &Self::Host,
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

    /// A host binding preserves registry order. An interface-only plugin
    /// contributes normally without attempting host initialization.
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
            Arc::new(|_| {}),
        );
        let registry = Registry::new()
            .with(Other)
            .with(Counter)
            .with_host(Counter, CounterHost);
        let names: Vec<&str> =
            registry.plugins().map(|plugin| plugin.name()).collect();
        assert_eq!(names, ["counter", "other"]);
        let counter = registry.get("counter").unwrap();
        let hosted = runtime
            .block_on(counter.clone().host(&cx).unwrap())
            .unwrap();
        assert_eq!(hosted.name(), "counter");
        let step = |instance: Hosted| {
            runtime.block_on(instance.act(Value::Null, &cx)).unwrap()
        };
        assert_eq!(step(hosted.clone()), Some(json!(0)));
        assert_eq!(step(hosted.clone()), Some(json!(1)));
        let fresh = runtime
            .block_on(counter.clone().host(&cx).unwrap())
            .unwrap();
        assert_eq!(step(fresh), Some(json!(0)));
        let settings = hosted.ui().default_settings();
        let (info, _) = runtime.block_on(hosted.refresh(&cx, &settings));
        assert_eq!(info.name, "counter");
        let other = registry.get("other").unwrap();
        assert!(other.clone().host(&cx).is_none());
    }
}
