//! The plugins heiko-ui has, each with its UI (ADR 0017), and how the
//! workspace draws them: what they contribute at its points, their
//! pages, and what their handles ask.

use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::{LazyLock, OnceLock},
};

use gpui::{AnyElement, App, Context};
use heiko_ui_plugin::{
    Env,
    ErasedPlugin,
    Handle,
    PluginValue,
    Point,
    PointCx,
    Registry,
    Request,
    RunInfo,
    points,
    wire::{Built, View, Wired},
};
use serde_json::Value;

use crate::{
    route::Route,
    view::RunView,
    workspace::{Workspace, WorkspaceEvent},
};

/// The plugins this process has: the ones it [`install`]ed, or none, as
/// a phone has (ADR 0046). The kernel names no plugin: heiko-plugins lists
/// them, and the computer installs them. Its own tests have them all.
pub fn registry() -> &'static Registry {
    #[cfg(not(test))]
    static NONE: LazyLock<Registry> = LazyLock::new(Registry::new);
    #[cfg(test)]
    static NONE: LazyLock<Registry> = LazyLock::new(heiko_plugins::plugins);
    INSTALLED.get().unwrap_or(&NONE)
}

static INSTALLED: OnceLock<Registry> = OnceLock::new();

/// Whether a host installed its plugins.
pub fn installed() -> bool {
    INSTALLED.get().is_some()
}

/// Makes `registry` the plugins this process has: a host gives the ones
/// heiko-plugins lists their host halves (`Registry::host`) and installs
/// them before it asks any for its host state.
///
/// # Panics
///
/// When a registry was installed already: a process has one host.
pub fn install(registry: Registry) {
    if INSTALLED.set(registry).is_err() {
        panic!("the plugins were installed already");
    }
}

/// What a run on `prompt` is about, as the first plugin that reads it as
/// its own command says: `/goal the tests pass` is about the tests
/// passing.
pub fn read_prompt(prompt: &str) -> Option<String> {
    registry()
        .plugins()
        .find_map(|plugin| plugin.read_prompt(prompt))
}

/// The plugins a phone knows from the computer's catalog, having none of
/// its own (ADR 0046): each one's name, and whether its rewrites keep the
/// transcript.
static KNOWN: std::sync::Mutex<Vec<(&'static str, bool)>> =
    std::sync::Mutex::new(Vec::new());

/// Plugin-declared semantic accents learned from the latest catalog
/// (top-level plugins and nested Luau entries, ADR 0068).
static ACCENTS: std::sync::Mutex<
    std::collections::BTreeMap<String, heiko_ui_kit::theme::Accent>,
> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// `name`, kept for the process: a plugin's name as the registry has
/// it, or as a phone learned it from the computer.
pub fn intern(name: &str) -> &'static str {
    use std::{collections::BTreeSet, sync::Mutex};

    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    if let Some(plugin) = registry().get(name) {
        return plugin.name();
    }
    let mut names = NAMES
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(known) = names.get(name) {
        return known;
    }
    let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(kept);
    kept
}

/// Learns the plugins the computer has, from its catalog.
pub(crate) fn know(plugins: &[crate::catalog::PluginInfo]) {
    let known = plugins
        .iter()
        .filter(|plugin| plugin.ui)
        .map(|plugin| (intern(&plugin.name), plugin.rewrites_keep_transcript))
        .collect();
    *KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = known;
    let mut accents = std::collections::BTreeMap::new();
    for plugin in plugins {
        if let Some(accent) = plugin.accent {
            accents.insert(plugin.name.clone(), accent);
        }
        for entry in &plugin.entries {
            if let Some(accent) = entry.accent {
                accents.insert(entry.name.clone(), accent);
            }
        }
    }
    *ACCENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = accents;
}

/// The semantic accent `plugin` declared in its manifest/declaration,
/// if any (ADR 0068).
pub fn accent(plugin: &str) -> Option<heiko_ui_kit::theme::Accent> {
    if let Some(accent) = ACCENTS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(plugin)
        .copied()
    {
        return Some(accent);
    }
    registry()
        .get(plugin)
        .and_then(|registered| registered.declaration().accent)
}

/// What a phone knows of `plugin` from the computer, if anything.
fn known(plugin: &str) -> Option<bool> {
    KNOWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .find(|(name, _)| *name == plugin)
        .map(|(_, keeps)| *keeps)
}

/// Whether `plugin` has its UI, here or on the computer: what it
/// publishes says what it does.
pub fn has_ui(plugin: &str) -> bool {
    registry().get(plugin).is_some() || known(plugin).is_some()
}

/// Whether `plugin`'s context rewrites keep the transcript.
pub fn keeps_transcript(plugin: &str) -> bool {
    match registry().get(plugin) {
        Some(plugin) => plugin.rewrites_keep_transcript(),
        None => known(plugin).unwrap_or(false),
    }
}

/// The points heiko-ui declares.
pub const DECLARED: [&str; points::ALL.len()] = points::ALL;

/// A requests queue a plugin's handle fills, drained after the event
/// that filled it: a handle may ask from inside the workspace's own
/// update.
pub(crate) type Requests = Rc<std::cell::RefCell<Vec<(&'static str, Request)>>>;

/// A handle for `plugin` that asks through `queue`: what it asks is
/// carried out once the plugin's handler returns
/// ([`Workspace::drain_plugin_requests`]).
pub(crate) fn handle_for(plugin: &'static str, queue: Requests) -> Handle {
    Handle::new(
        plugin,
        Rc::new(move |plugin, request| {
            queue.borrow_mut().push((plugin, request))
        }),
    )
}

/// What the window's own parts of a plugin's tree (an input, a widget)
/// ask for it, as they draw or take an event: what its handle asks, or
/// the keys for an element of theirs.
pub enum Ask {
    Plugin(Request),
    /// Gives the keys to an element as the window draws next: a panel
    /// that takes the composer's place. Not while the person is writing
    /// in the composer.
    Focus(gpui::FocusHandle),
}

/// Where an [`Asker`]'s asks go: the workspace, which carries out what
/// `plugin`'s tree asked.
pub type AskSink = Rc<dyn Fn(&'static str, Ask, &mut App)>;

/// The way back to the workspace for the window's own parts of a
/// plugin's tree: what they ask is carried out after the event that
/// asked.
#[derive(Clone)]
pub struct Asker {
    plugin: &'static str,
    ask: AskSink,
}

impl Asker {
    pub fn new(plugin: &'static str, ask: AskSink) -> Self {
        Self { plugin, ask }
    }

    /// The plugin it asks for.
    pub fn plugin(&self) -> &'static str {
        self.plugin
    }

    pub fn request(&self, request: Request, cx: &mut App) {
        (self.ask)(self.plugin, Ask::Plugin(request), cx);
    }

    /// Asks the plugin's host half for the picture or tree `key`.
    pub fn fetch(&self, key: String, action: Value, cx: &mut App) {
        self.request(Request::Fetch { key, action }, cx);
    }

    /// Sets `key` of the plugin's UI state, or forgets it.
    pub fn set_ui(&self, key: String, value: Option<Value>, cx: &mut App) {
        self.request(Request::Ui { key, value }, cx);
    }

    /// Draws the window again.
    pub fn refresh(&self, cx: &mut App) {
        self.request(Request::Refresh, cx);
    }

    /// Gives the keys to `focus` as the window draws next.
    pub fn focus(&self, focus: &gpui::FocusHandle, cx: &mut App) {
        (self.ask)(self.plugin, Ask::Focus(focus.clone()), cx);
    }
}

/// Where a plugin's tree was drawn: the run and the page's parameters
/// its actions are carried out with ([`Workspace::plugin_action`]).
#[derive(
    Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize,
)]
pub struct Origin {
    pub run: Option<heiko_agent::tool::RunId>,
    pub params: BTreeMap<String, String>,
}

/// A plugin's page, apart: the head its tree starts with, and the rest.
struct PageParts {
    name: &'static str,
    head: Option<heiko_ui_plugin::tree::Head>,
    body: heiko_ui_plugin::tree::Node,
    framed: bool,
    origin: Origin,
}

/// What a phone asks the computer to carry out for a plugin (ADR 0046).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "call", rename_all = "snake_case")]
pub enum PluginCall {
    /// A button, a switch, an input's Enter or a key in its tree.
    Action { action: String, args: Value },
    /// A slash command typed in the composer, in the project `project`.
    Command {
        name: String,
        args: String,
        project: Option<String>,
    },
    /// A key it binds, pressed in the project `project`.
    Key {
        key: String,
        project: Option<String>,
    },
}

/// A new call's id: apart from every other phone's, without a source of
/// randomness of its own.
fn call_id() -> u64 {
    use std::{
        hash::{BuildHasher as _, Hasher as _},
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut hasher =
        std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

impl Origin {
    /// Where a contribution at `at` is drawn.
    pub fn at(at: &impl PointCx) -> Self {
        Self {
            run: at.run().map(|run| run.id.clone()),
            params: BTreeMap::new(),
        }
    }
}

impl Workspace {
    /// The plugins this window draws: the registry's, or on a phone the
    /// computer's, from its catalog (ADR 0046).
    pub fn plugin_names(&self) -> Vec<&'static str> {
        if self.draws_remote_views() {
            return self
                .catalog
                .plugins
                .iter()
                .filter(|plugin| plugin.ui)
                .map(|plugin| intern(&plugin.name))
                .collect();
        }
        registry().plugins().map(|plugin| plugin.name()).collect()
    }

    /// `plugin`'s name, if this window draws it.
    pub(crate) fn plugin_named(&self, plugin: &str) -> Option<&'static str> {
        if self.draws_remote_views() {
            return self
                .plugin_names()
                .into_iter()
                .find(|name| *name == plugin);
        }
        registry().get(plugin).map(|plugin| plugin.name())
    }

    /// Each plugin's commands where the composer is, by plugin: on a
    /// phone, as the computer lists them.
    pub(crate) fn plugin_command_list(
        &self,
    ) -> Vec<(&'static str, heiko_ui_plugin::registry::CommandInfo)> {
        if self.draws_remote_views() {
            let view = View::Commands {
                project: self.command_project(),
            };
            let Some(Some(Built::Commands { commands })) =
                self.remote_view(view)
            else {
                return Vec::new();
            };
            return commands
                .into_iter()
                .map(|(plugin, command)| (intern(&plugin), command))
                .collect();
        }
        registry()
            .plugins()
            .flat_map(|plugin| {
                let name = plugin.name();
                self.plugin_commands(plugin.as_ref())
                    .into_iter()
                    .map(move |command| (name, command))
            })
            .collect()
    }

    /// The handle `plugin`'s UI asks the workspace through.
    pub fn plugin_handle(&self, plugin: &'static str) -> Handle {
        handle_for(plugin, self.plugin_requests.clone())
    }

    /// The asker the window's own parts of `plugin`'s trees ask through.
    pub(crate) fn plugin_asker(&self, plugin: &'static str) -> Asker {
        let (queue, workspace) =
            (self.plugin_requests.clone(), self.weak.clone());
        Asker::new(
            plugin,
            Rc::new(move |plugin, ask, cx: &mut App| {
                let workspace = workspace.clone();
                match ask {
                    Ask::Plugin(request) => {
                        queue.borrow_mut().push((plugin, request));
                        cx.defer(move |cx| {
                            let _ = workspace.update(cx, |ws, cx| {
                                ws.drain_plugin_requests(cx)
                            });
                        });
                    }
                    Ask::Focus(focus) => cx.defer(move |cx| {
                        let _ = workspace.update(cx, |ws, cx| {
                            ws.plugin_focus = Some(focus);
                            cx.notify();
                        });
                    }),
                }
            }),
        )
    }

    /// The plugin that fills the slot named `slot`, as this window knows
    /// it: the person's pick when it can, else the first in the slot's
    /// order (ADR 0045).
    pub fn slot_filler(&self, slot: &str) -> Option<&str> {
        let candidates = &self
            .catalog
            .slots
            .iter()
            .find(|info| info.name == slot)?
            .candidates;
        let pick = self
            .ui_state
            .get(heiko_ui_plugin::slots::PICKS, slot)
            .and_then(Value::as_str);
        heiko_ui_plugin::slots::chosen(candidates, pick)
    }

    /// The person picks `plugin` to fill `slot`: kept in the UI state,
    /// which the host saves and applies, and every interface shows.
    pub fn pick_slot(
        &mut self,
        slot: &str,
        plugin: &str,
        cx: &mut Context<Self>,
    ) {
        let key = slot.to_owned();
        let value = Some(Value::String(plugin.to_owned()));
        self.plugin_request(
            intern(heiko_ui_plugin::slots::PICKS),
            Request::Ui { key, value },
            cx,
        );
    }

    /// Sets `key` of `plugin`'s UI state, as its trees do: where the
    /// demo and tests put a window.
    pub fn set_plugin_ui(
        &mut self,
        plugin: &'static str,
        key: impl Into<String>,
        value: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let key = key.into();
        self.plugin_request(plugin, Request::Ui { key, value }, cx);
    }

    /// Carries out what plugins' handles asked.
    pub fn drain_plugin_requests(&mut self, cx: &mut Context<Self>) {
        let requests: Vec<_> =
            self.plugin_requests.borrow_mut().drain(..).collect();
        for (plugin, request) in requests {
            self.plugin_request(plugin, request, cx);
        }
    }

    fn plugin_request(
        &mut self,
        plugin: &'static str,
        request: Request,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::Act(action) => cx.emit(WorkspaceEvent::PluginAct {
                plugin: plugin.to_owned(),
                action,
                asker: self.asker,
            }),
            Request::Navigate(link) => {
                let link = link.from(plugin);
                self.navigate(
                    Route::Plugin {
                        plugin: link.plugin.unwrap_or_default(),
                        page: link.page,
                        params: link.params,
                    },
                    cx,
                );
            }
            Request::Alert { title, message } => {
                self.show_alert(title, message, cx);
            }
            Request::Settings { project, value } => {
                match (&project, &value) {
                    (None, Some(value)) => {
                        self.catalog.plugin_settings.insert(
                            plugin.to_owned(),
                            PluginValue::from_json(value.clone()),
                        );
                    }
                    (Some(project), Some(value)) => {
                        self.catalog
                            .project_plugin_settings
                            .entry(project.clone())
                            .or_default()
                            .insert(
                                plugin.to_owned(),
                                PluginValue::from_json(value.clone()),
                            );
                    }
                    (Some(project), None) => {
                        if let Some(plugins) = self
                            .catalog
                            .project_plugin_settings
                            .get_mut(project)
                        {
                            plugins.remove(plugin);
                        }
                    }
                    (None, None) => return,
                }
                cx.emit(WorkspaceEvent::PluginSettings {
                    plugin: plugin.to_owned(),
                    project,
                    settings: value,
                });
            }
            // It folds once the host stores it (`HostUpdate::PluginRecord`),
            // on every interface alike. Keyed plugin state records carry an
            // HLC + causal CRDT delta so stale offline edits never overwrite
            // newer ones (ADR 0072 Phase 3).
            Request::Record { run, body } => {
                let class_a = if !crate::update::computer_only(plugin)
                    && let Some(subkey) =
                        crate::class_a::plugin_record_key(plugin, &body)
                {
                    let stamp = self.tick_hlc();
                    let replica = self.hlc.replica();
                    let delta = self.crdt.set_plugin_record(
                        &run,
                        plugin,
                        subkey,
                        body.clone(),
                        replica,
                        stamp,
                    );
                    Some(crate::workspace::ClassAStamp::new(stamp, Some(delta)))
                } else {
                    None
                };
                cx.emit(WorkspaceEvent::PluginRecord {
                    run,
                    plugin: plugin.to_owned(),
                    body,
                    class_a,
                });
            }
            Request::Steer { run, text } => {
                self.say(&run, text, cx);
            }
            Request::Send { run, text } => match run {
                Some(run) => {
                    self.say(&run, text, cx);
                }
                None => self.send(text, cx),
            },
            Request::Start {
                project,
                repo,
                text,
            } => {
                let project = heiko_ui_plugin::ProjectId(project);
                // The repository named, when it is the project's; else
                // the project's first.
                let repos = self.catalog.repos_of(&project);
                let home = repos
                    .iter()
                    .find(|listed| Some(&listed.name) == repo.as_ref())
                    .or(repos.first())
                    .map(|listed| listed.name.clone());
                if let Some(repo) = home {
                    cx.emit(WorkspaceEvent::NewRun {
                        prompt: text,
                        model: self.next_model.clone(),
                        project,
                        repo,
                        images: Vec::new(),
                        issue: None,
                    });
                }
            }
            Request::Composer(text) => {
                // From a page with no composer, to a new run's.
                if !matches!(
                    self.route,
                    Route::Run(_) | Route::NewRun
                ) {
                    self.navigate(Route::NewRun, cx);
                }
                self.composer
                    .update(cx, |input, cx| input.set_text(text, cx));
                self.composer_changed(cx);
            }
            Request::RunDetails => {
                if self.compact() && !self.sheet_is_open() {
                    self.toggle_sheet(cx);
                }
            }
            Request::OpenPane => self.open_pane(cx),
            Request::Submit => self.submit_from_button(cx),
            Request::Refresh => {}
            Request::OpenRun(run) => self.navigate(Route::Run(run), cx),
            Request::OpenUrl(url) => cx.open_url(&url),
            // A folder opens in the file manager, a file in its
            // application, both by their links.
            Request::Reveal(path) | Request::Open(path) => {
                crate::ui::open_file(&path, cx)
            }
            Request::Copy(text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text))
            }
            Request::Cancel(run) => cx.emit(WorkspaceEvent::Cancel { run }),
            Request::Note(text) => self.show_composer_note(text, cx),
            Request::SetupDone => self.plugin_setup_step_done(plugin, cx),
            Request::Fetch { key, action } => {
                cx.emit(WorkspaceEvent::PluginFetch {
                    plugin: plugin.to_owned(),
                    key,
                    action,
                })
            }
            Request::Ui { key, value } => {
                // Shown here at once; the host merges the causal delta and
                // tells the other interfaces (ADR 0045, ADR 0072).
                let event = heiko_ui_plugin::UiEvent {
                    plugin: plugin.to_owned(),
                    key: key.clone(),
                    value: value.clone(),
                };
                let class_a = if crate::update::computer_only(plugin) {
                    self.ui_state.apply(&event);
                    None
                } else {
                    let stamp = self.tick_hlc();
                    let replica = self.hlc.replica();
                    let delta =
                        self.crdt.set_ui(plugin, key, value, replica, stamp);
                    self.project_class_a();
                    Some(crate::workspace::ClassAStamp::new(stamp, Some(delta)))
                };
                cx.emit(WorkspaceEvent::Ui { event, class_a });
            }
        }
        self.rows_changed(cx);
    }

    /// What a plugin's answer to an action says, for its UI.
    pub fn plugin_reply(
        &mut self,
        plugin: &str,
        reply: Value,
        asker: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        // The computer answers what a phone's call asked (ADR 0046).
        if self.draws_remote_views() {
            return;
        }
        if let Some(erased) = registry().get(plugin) {
            erased.reply(reply, &self.plugin_handle(erased.name()));
            self.carry_out_for(erased.name(), asker, cx);
        }
        cx.notify();
    }

    /// Carries out what `plugin`'s handle asked, for the phone's call
    /// `asker` when one asked: what is for its window goes back to it
    /// ([`HostUpdate::Called`]); the rest is carried out here.
    fn carry_out_for(
        &mut self,
        plugin: &'static str,
        asker: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = asker else {
            self.drain_plugin_requests(cx);
            return;
        };
        let requests: Vec<(&'static str, Request)> =
            self.plugin_requests.borrow_mut().drain(..).collect();
        let mut windows = Vec::new();
        self.asker = Some(id);
        for (by, request) in requests {
            if matches!(request, Request::Reveal(_) | Request::Open(_)) {
                // Computer-local paths never cross to a phone and should not
                // open Finder/xdg-open on an unattended computer.
                if by == plugin {
                    windows.push(Request::Note(
                        "Open this on your computer".into(),
                    ));
                }
            } else if by == plugin && request.for_window() {
                windows.push(request);
            } else {
                self.plugin_request(by, request, cx);
            }
        }
        self.asker = None;
        if !windows.is_empty() {
            // Applied here, it reaches the phones through the mirror.
            self.apply(
                crate::update::HostUpdate::Called {
                    id,
                    plugin: plugin.to_owned(),
                    requests: windows,
                },
                cx,
            );
        }
    }

    /// Asks the computer to carry out `call` for `plugin`, where this
    /// phone drew it: what is for this window comes back.
    fn call_computer(
        &mut self,
        plugin: &str,
        origin: Origin,
        call: PluginCall,
        cx: &mut Context<Self>,
    ) {
        const MAX_TRACKED_CALLS: usize = 256;
        let id = call_id();
        if self.calls.len() >= MAX_TRACKED_CALLS {
            self.calls.pop_front();
        }
        self.calls.push_back(id);
        cx.emit(WorkspaceEvent::PluginCall {
            id,
            plugin: plugin.to_owned(),
            origin,
            layout: self.view_layout(),
            call,
        });
    }

    /// Invokes `call` against a local `plugin` within `env`. Returns whether
    /// the call took effect (always `true` for actions and keys; the plugin's
    /// answer for commands).
    fn invoke_plugin_call(
        plugin: &dyn ErasedPlugin,
        call: &PluginCall,
        env: Env<'_>,
    ) -> bool {
        match call {
            PluginCall::Action { action, args } => {
                plugin.on_action(action, args, env);
                true
            }
            PluginCall::Command {
                name,
                args,
                project,
            } => plugin.run_command(name, args, project.as_deref(), env),
            PluginCall::Key { key, project } => {
                let at = heiko_ui_plugin::KeyAt {
                    project: project.clone(),
                };
                plugin.press_key(key, &at, env);
                true
            }
        }
    }

    /// Dispatches `call` for `plugin` at `origin`: forwarded to the computer
    /// when drawing remote views, or run locally otherwise.
    fn dispatch_plugin_call(
        &mut self,
        plugin: &str,
        origin: Origin,
        call: PluginCall,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.draws_remote_views() {
            self.call_computer(plugin, origin, call, cx);
            return true;
        }
        let Some(erased) = registry().get(plugin) else {
            return false;
        };
        let run = origin.run.as_ref().and_then(|id| self.run(id)).cloned();
        let ran = self
            .with_plugin(
                erased.as_ref(),
                run.as_ref(),
                &origin.params,
                |plugin, env| Self::invoke_plugin_call(plugin, &call, env),
            )
            .unwrap_or(false);
        self.drain_plugin_requests(cx);
        cx.notify();
        ran
    }

    /// Carries out a phone's call `id` for `plugin`, as the phone drew it
    /// at `origin` in `layout` (ADR 0046).
    pub fn answer_call(
        &mut self,
        id: u64,
        plugin: &str,
        origin: &Origin,
        layout: heiko_ui_plugin::wire::Layout,
        call: &PluginCall,
        cx: &mut Context<Self>,
    ) {
        let Some(erased) = registry().get(plugin) else {
            return;
        };
        let run = origin.run.as_ref().and_then(|run| self.run(run)).cloned();
        self.with_plugin_in(
            erased.as_ref(),
            run.as_ref(),
            &origin.params,
            Some(layout),
            |plugin, env| {
                Self::invoke_plugin_call(plugin, call, env);
            },
        );
        self.carry_out_for(erased.name(), Some(id), cx);
        cx.notify();
    }

    /// Carries out what the computer sent back for this phone's call
    /// `id`; another phone's is not this window's. Keeps `id` tracked
    /// (bounded FIFO) so an async `PluginReply` arriving after a sync
    /// `Called` for the same click is still delivered.
    pub(crate) fn called_back(
        &mut self,
        id: u64,
        plugin: &str,
        requests: Vec<Request>,
        cx: &mut Context<Self>,
    ) {
        if !self.calls.contains(&id) {
            return;
        }
        let plugin = intern(plugin);
        for request in requests {
            self.plugin_request(plugin, request, cx);
        }
    }

    /// Runs `f` with what `plugin` draws from: its values, the run when
    /// there is one, and the page's parameters.
    pub(crate) fn with_plugin<R>(
        &self,
        plugin: &dyn ErasedPlugin,
        run: Option<&RunView>,
        params: &BTreeMap<String, String>,
        f: impl FnOnce(&dyn ErasedPlugin, Env<'_>) -> R,
    ) -> Option<R> {
        self.with_plugin_in(plugin, run, params, None, f)
    }

    /// [`Self::with_plugin`], laid out as `layout` says rather than as
    /// this window is: a phone's view, built here (ADR 0046).
    pub(crate) fn with_plugin_in<R>(
        &self,
        plugin: &dyn ErasedPlugin,
        run: Option<&RunView>,
        params: &BTreeMap<String, String>,
        layout: Option<heiko_ui_plugin::wire::Layout>,
        f: impl FnOnce(&dyn ErasedPlugin, Env<'_>) -> R,
    ) -> Option<R> {
        let name = plugin.name();
        let info = run.map(RunView::info);
        // Each value the plugin has not got yet is unset, and typed apart
        // once read.
        let (no_state, no_data, no_settings): (
            PluginValue,
            PluginValue,
            PluginValue,
        ) = Default::default();
        let state = run.and_then(|run| run.plugin_states.get(name));
        let data = self.catalog.plugin_data.get(name).unwrap_or(&no_data);
        // A settings pane shows its scope's value; everything else the
        // value everywhere.
        let scope = params.get(heiko_ui_plugin::SCOPE).map(String::as_str);
        let settings = self
            .catalog
            .settings_in(name, scope)
            .unwrap_or(&no_settings);
        let projects: BTreeMap<String, &PluginValue> = self
            .catalog
            .projects
            .iter()
            .filter(|project| !project.hidden)
            .filter_map(|project| {
                Some((project.id.0.clone(), project.plugins.get(name)?))
            })
            .collect();
        let runs = || -> Vec<(RunInfo, PluginValue)> {
            self.runs
                .iter()
                .map(|run| {
                    (
                        run.info(),
                        run.plugin_states
                            .get(name)
                            .cloned()
                            .unwrap_or_default(),
                    )
                })
                .collect()
        };
        let cards =
            |id: &heiko_agent::tool::RunId| -> Vec<heiko_ui_plugin::CardInfo> {
                self.runs
                    .iter()
                    .find(|run| &run.id == id)
                    .map(RunView::cards)
                    .unwrap_or_default()
            };
        let env = Env {
            state: state.or(run.map(|_| &no_state)),
            data,
            settings,
            projects: &projects,
            run: info.as_ref(),
            params,
            compact: layout
                .map_or_else(|| self.compact(), |layout| layout.compact),
            width: layout.map_or_else(
                || f32::from(self.screen_width()),
                |layout| layout.width(),
            ),
            handle: self.plugin_handle(name),
            runs: &runs,
            cards: &cards,
            others: &self.catalog.plugin_data,
            ui_state: self.ui_state.of(name),
        };
        Some(f(plugin, env))
    }

    /// Draws `node`, a tree `plugin` gave, named `id` apart from other
    /// trees on screen (ADR 0045): with the plugin's UI state, the
    /// window's inputs, widgets and fetched trees, and its clicks carried
    /// out. A link opens its page, a section or a tab changes the UI
    /// state, and the plugin's own actions go to its `on_action` with
    /// the run and parameters of `origin`.
    pub fn plugin_tree(
        &self,
        plugin: &'static str,
        id: &str,
        node: &heiko_ui_plugin::tree::Node,
        origin: Origin,
        cx: &mut App,
    ) -> AnyElement {
        use heiko_ui_tree::{Act, Draw};

        let asker = self.plugin_asker(plugin);
        let tree_inputs = self.tree_inputs.clone();
        let inputs = {
            let asker = asker.clone();
            move |spec: heiko_ui_tree::InputSpec, cx: &mut App| {
                crate::tree_inputs::editor(&tree_inputs, &asker, spec, cx)
            }
        };
        let tree_widgets = self.tree_widgets.clone();
        let widgets = {
            let (tree_widgets, asker) = (tree_widgets.clone(), asker.clone());
            move |spec: heiko_ui_tree::WidgetSpec, cx: &mut App| {
                crate::tree_widgets::widget(&tree_widgets, &asker, spec, cx)
            }
        };
        let fetches = move |key: &str, fetch: &Value, cx: &mut App| {
            crate::tree_widgets::tree(&tree_widgets, &asker, key, fetch, cx)
        };
        let workspace = self.weak.clone();
        let on_act = Rc::new(move |act: Act, cx: &mut App| {
            let (workspace, origin) = (workspace.clone(), origin.clone());
            cx.defer(move |cx| {
                let _ = workspace.update(cx, |ws, cx| match act {
                    Act::Navigate(link) => {
                        ws.plugin_request(plugin, Request::Navigate(link), cx)
                    }
                    Act::Ui { key, value } => ws.plugin_request(
                        plugin,
                        Request::Ui { key, value },
                        cx,
                    ),
                    Act::Plugin { action, args } => {
                        ws.plugin_action(plugin, &action, &args, &origin, cx)
                    }
                });
            });
        });
        let t = heiko_ui_kit::theme::theme(cx).clone();
        Draw::new(&t, id.to_owned())
            .width(f32::from(self.screen_width()))
            .window((f32::from(self.width), f32::from(self.height)))
            .ui(self.ui_state.of(plugin))
            .on_act(on_act)
            .inputs(&inputs)
            .widgets(&widgets)
            .fetches(&fetches)
            .draw(node, cx)
    }

    /// Carries out `plugin`'s own `action` from one of its trees, drawn
    /// at `origin`: the plugin reads its values again, and what it asks
    /// is carried out after.
    pub fn plugin_action(
        &mut self,
        plugin: &str,
        action: &str,
        args: &Value,
        origin: &Origin,
        cx: &mut Context<Self>,
    ) {
        // A plugin's action on a run it holds for an answer is the
        // answer: Done says so once the run asks no more.
        if let Some(run) = &origin.run {
            self.answering_run(
                run,
                |rank| {
                    (rank == crate::inbox::Rank::Ask).then(|| {
                        crate::inbox::Answer::Said("You answered it".into())
                    })
                },
                cx,
            );
        }
        self.act_as(plugin, action, args, origin, cx);
        self.settle_inbox(cx);
    }

    /// [`Self::plugin_action`], said to be no answer to anything.
    pub(crate) fn act_as(
        &mut self,
        plugin: &str,
        action: &str,
        args: &Value,
        origin: &Origin,
        cx: &mut Context<Self>,
    ) {
        self.dispatch_plugin_call(
            plugin,
            origin.clone(),
            PluginCall::Action {
                action: action.to_owned(),
                args: args.clone(),
            },
            cx,
        );
    }

    /// What plugins contribute at `point`, drawn: each tree in order, by
    /// each contribution's order, then the registry's.
    pub fn drawn<Cx: PointCx>(
        &self,
        point: Point<Cx, heiko_ui_plugin::tree::Node>,
        at: &Cx,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.drawn_with(point, |_| Some(at), cx)
    }

    /// What `plugin` alone contributes at `point`, drawn.
    pub fn drawn_of<Cx: PointCx>(
        &self,
        plugin: &str,
        point: Point<Cx, heiko_ui_plugin::tree::Node>,
        at: &Cx,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.drawn_with(point, |name| (name == plugin).then_some(at), cx)
    }

    /// What plugins contribute at `point`, each with the context `at`
    /// gives it, drawn in order.
    pub fn drawn_with<'c, Cx: PointCx>(
        &self,
        point: Point<Cx, heiko_ui_plugin::tree::Node>,
        at: impl Fn(&str) -> Option<&'c Cx>,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let found = self.contributions_named(point, &at);
        found
            .into_iter()
            .enumerate()
            .filter_map(|(n, (plugin, node))| {
                let at = at(plugin)?;
                let id = format!("{plugin}-{}-{}-{n}", point.name, at.key());
                Some(self.plugin_tree(plugin, &id, &node, Origin::at(at), cx))
            })
            .collect()
    }

    /// What plugins contribute at `point`, in order: by each
    /// contribution's order, then the registry's.
    pub fn contributions<Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: &Cx,
    ) -> Vec<Out> {
        self.contributions_with(point, |_| Some(at))
    }

    /// What `plugin` alone contributes at `point`: at one of its anchors.
    pub fn contributions_of<Cx: PointCx, Out: Wired>(
        &self,
        plugin: &str,
        point: Point<Cx, Out>,
        at: &Cx,
    ) -> Vec<Out> {
        self.contributions_with(point, |name| (name == plugin).then_some(at))
    }

    /// What plugins contribute at `point`, each with the context `at`
    /// gives it (none skips the plugin), in order.
    pub fn contributions_with<'c, Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: impl Fn(&str) -> Option<&'c Cx>,
    ) -> Vec<Out> {
        self.contributions_named(point, at)
            .into_iter()
            .map(|(_, out)| out)
            .collect()
    }

    /// What plugins contribute at `point`, in order, each with the plugin
    /// that gave it.
    pub fn contributions_by<Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: &Cx,
    ) -> Vec<(&'static str, Out)> {
        self.contributions_named(point, |_| Some(at))
    }

    /// What plugins contribute at `point`, in order, each with the plugin
    /// that gave it and the context `at` gave it.
    pub fn contributions_named<'c, Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: impl Fn(&str) -> Option<&'c Cx>,
    ) -> Vec<(&'static str, Out)> {
        self.contributions_in(point, at, None)
    }

    /// [`Self::contributions_named`], laid out as `layout` says.
    pub(crate) fn contributions_in<'c, Cx: PointCx, Out: Wired>(
        &self,
        point: Point<Cx, Out>,
        at: impl Fn(&str) -> Option<&'c Cx>,
        layout: Option<heiko_ui_plugin::wire::Layout>,
    ) -> Vec<(&'static str, Out)> {
        // A phone draws what the computer built (ADR 0046).
        if layout.is_none()
            && let Some(outs) = self.remote_contributions(point.name, &at)
        {
            return outs;
        }
        let empty = BTreeMap::new();
        let mut found: Vec<(i32, usize, &'static str, Out)> = Vec::new();
        for (n, plugin) in registry().plugins_for_point(point.name) {
            let Some(at) = at(plugin.name()) else {
                continue;
            };
            let run = at.run().and_then(|info| {
                self.runs.iter().find(|run| run.id == info.id)
            });
            let outs = self
                .with_plugin_in(
                    plugin.as_ref(),
                    run,
                    &empty,
                    layout,
                    |plugin, env| plugin.contribute(point.name, at, env),
                )
                .unwrap_or_default();
            for (order, mut out) in outs {
                // A plugin's navigation entry leads to its own page unless
                // it names another plugin's.
                if let Some(entry) =
                    out.downcast_mut::<heiko_ui_plugin::NavEntry>()
                    && entry.to.plugin.is_none()
                {
                    entry.to.plugin = Some(plugin.name().to_owned());
                }
                if let Ok(out) = out.downcast::<Out>() {
                    found.push((order, n, plugin.name(), *out));
                }
            }
        }
        found.sort_by_key(|(order, n, _, _)| (*order, *n));
        found
            .into_iter()
            .map(|(_, _, plugin, out)| (plugin, out))
            .collect()
    }

    /// What plugins contribute at `point`, as the computer built it for
    /// this window; none on a window that builds its own.
    fn remote_contributions<'c, Cx: PointCx, Out: Wired>(
        &self,
        point: &'static str,
        at: &impl Fn(&str) -> Option<&'c Cx>,
    ) -> Option<Vec<(&'static str, Out)>> {
        if !self.draws_remote_views() {
            return None;
        }
        // Every plugin's context names the same place.
        let place = self.plugin_names().into_iter().find_map(at)?;
        let Some(place) = place.wire() else {
            return Some(Vec::new());
        };
        let view = View::Point {
            point: point.to_owned(),
            at: place,
        };
        let Some(Some(Built::Outs { outs })) = self.remote_view(view) else {
            return Some(Vec::new());
        };
        let outs = outs
            .into_iter()
            .filter(|out| at(&out.plugin).is_some())
            .filter_map(|out| {
                Some((intern(&out.plugin), Out::from_wire(out.out)?))
            })
            .collect();
        Some(outs)
    }

    /// `plugin`'s page `page`, drawn with `params`.
    pub(crate) fn plugin_page(
        &self,
        plugin: &str,
        page: &str,
        params: &BTreeMap<String, String>,
        cx: &mut App,
    ) -> Option<AnyElement> {
        use gpui::{
            InteractiveElement as _,
            IntoElement as _,
            ParentElement as _,
            StatefulInteractiveElement as _,
            Styled as _,
            prelude::FluentBuilder as _,
        };
        use heiko_ui_kit::theme::sp;

        let PageParts {
            name,
            head,
            body,
            framed,
            origin,
        } = self.page_parts(plugin, page, params)?;
        let id = format!("{}-page-{page}", name);
        let compact = self.compact();
        // A phone's bar has no room for what the head measures: it
        // leads the page instead.
        let meta = head
            .filter(|_| compact)
            .map(|head| {
                self.measures(
                    name,
                    &format!("{id}-meta"),
                    &head.meta,
                    &origin,
                    cx,
                )
            })
            .unwrap_or_default();
        let drawn = self.plugin_tree(name, &id, &body, origin, cx);
        if !framed {
            return Some(drawn);
        }
        // The interface frames the page: it scrolls, in the page's
        // column on the computer and with a phone's margins on a phone.
        let column = if compact {
            gpui::div().flex().flex_col().px(sp(4.)).py(sp(4.))
        } else {
            heiko_ui_kit::pieces::page_column()
        };
        Some(
            gpui::div()
                .id(gpui::SharedString::from(format!("page-{page}")))
                .flex_1()
                .min_h(gpui::rems(0.))
                .overflow_y_scroll()
                .child(
                    column
                        .when(!meta.is_empty(), |column| {
                            column.child(
                                gpui::div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_x(sp(3.5))
                                    .gap_y(sp(1.5))
                                    .pb(sp(3.))
                                    .children(meta),
                            )
                        })
                        .child(drawn),
                )
                .into_any_element(),
        )
    }

    /// `plugin`'s page `page`, as its parts: the head its tree starts
    /// with, if it does, and the rest.
    fn page_parts(
        &self,
        plugin: &str,
        page: &str,
        params: &BTreeMap<String, String>,
    ) -> Option<PageParts> {
        let name = self.plugin_named(plugin)?;
        let run = params.get("run").and_then(|id| {
            self.runs.iter().find(|run| &*run.id.0 == id.as_str())
        });
        let Some(Built::Page { tree, framed }) =
            self.resolve_view(View::Page {
                plugin: name.to_owned(),
                page: page.to_owned(),
                params: params.clone(),
            })
        else {
            return None;
        };
        // A page its host half draws is drawn once its answer came, so
        // its head goes to the bar as any page's does.
        let tree = match &tree {
            heiko_ui_plugin::tree::Node::Fetched { key, .. } => self
                .tree_widgets
                .borrow()
                .ready_tree(name, key)
                .map_or(tree, |fetched| (*fetched).clone()),
            _ => tree,
        };
        let (head, body) = tree.split_head();
        Some(PageParts {
            name,
            head,
            body,
            framed,
            origin: Origin {
                run: run.map(|run| run.id.clone()),
                params: params.clone(),
            },
        })
    }

    /// The head of the plugin's page that is open, when its tree starts
    /// with one: what the page is called in the bar, and what the bar
    /// holds at its right.
    pub fn plugin_page_head(&self) -> Option<heiko_ui_plugin::tree::Head> {
        let crate::route::Route::Plugin {
            plugin,
            page,
            params,
        } = &self.route
        else {
            return None;
        };
        self.page_parts(plugin, page, params)?.head
    }

    /// What a page's head measures, each piece drawn as `plugin` gave
    /// it, named after `id`. A row among them is one measure, as wide as
    /// what it holds: an icon and its total (`.st`).
    fn measures(
        &self,
        plugin: &'static str,
        id: &str,
        meta: &[heiko_ui_plugin::tree::Node],
        origin: &Origin,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        use gpui::{IntoElement as _, ParentElement as _, Styled as _};

        let mut draw = |n: String, piece: &heiko_ui_plugin::tree::Node| {
            let id = format!("{id}-{n}");
            self.plugin_tree(plugin, &id, piece, origin.clone(), cx)
        };
        meta.iter()
            .enumerate()
            .map(|(n, piece)| match piece {
                heiko_ui_plugin::tree::Node::Row { children } => gpui::div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(heiko_ui_kit::theme::sp(1.5))
                    .children(
                        children
                            .iter()
                            .enumerate()
                            .map(|(m, child)| draw(format!("{n}-{m}"), child))
                            .collect::<Vec<_>>(),
                    )
                    .into_any_element(),
                piece => draw(n.to_string(), piece),
            })
            .collect()
    }

    /// What the bar holds at its right over the plugin's page that is
    /// open: its head's measures (on a computer), then its actions,
    /// drawn as the page's own pieces are.
    pub(crate) fn plugin_page_side(
        &self,
        cx: &mut App,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let crate::route::Route::Plugin {
            plugin,
            page,
            params,
        } = &self.route
        else {
            return Default::default();
        };
        let Some(PageParts {
            name,
            head: Some(head),
            origin,
            ..
        }) = self.page_parts(plugin, page, params)
        else {
            return Default::default();
        };
        let meta = if self.compact() {
            Vec::new()
        } else {
            self.measures(
                name,
                &format!("{name}-page-{page}-meta"),
                &head.meta,
                &origin,
                cx,
            )
        };
        let actions = head
            .actions
            .iter()
            .enumerate()
            .map(|(n, piece)| {
                self.plugin_tree(
                    name,
                    &format!("{name}-page-{page}-action-{n}"),
                    piece,
                    origin.clone(),
                    cx,
                )
            })
            .collect();
        (meta, actions)
    }

    /// `plugin`'s settings pane, for `scope` (a repository, or none for
    /// everywhere) and, for a plugin that lists its own, `entry`.
    pub(crate) fn plugin_settings_pane(
        &self,
        plugin: &str,
        scope: Option<&str>,
        entry: Option<&str>,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let name = self.plugin_named(plugin)?;
        let mut params = BTreeMap::new();
        if let Some(scope) = scope {
            params.insert(heiko_ui_plugin::SCOPE.to_owned(), scope.to_owned());
        }
        if let Some(entry) = entry {
            params.insert(heiko_ui_plugin::ENTRY.to_owned(), entry.to_owned());
        }
        let Some(Built::Tree { tree }) = self.resolve_view(View::Settings {
            plugin: name.to_owned(),
            scope: scope.map(str::to_owned),
            entry: entry.map(str::to_owned),
        }) else {
            return None;
        };
        let id = format!(
            "{}-settings-{}-{}",
            name,
            scope.unwrap_or_default(),
            entry.unwrap_or_default()
        );
        let origin = Origin { run: None, params };
        Some(self.plugin_tree(name, &id, &tree, origin, cx))
    }

    /// The title of `plugin`'s page `page`.
    pub fn plugin_page_title(
        &self,
        plugin: &str,
        page: &str,
        params: &BTreeMap<String, String>,
    ) -> Option<String> {
        let name = self.plugin_named(plugin)?;
        match self.resolve_view(View::Title {
            plugin: name.to_owned(),
            page: page.to_owned(),
            params: params.clone(),
        }) {
            Some(Built::Title { title }) => Some(title),
            _ => None,
        }
    }

    /// Each plugin's line in `run`'s plugin list: what a plugin with its
    /// UI says (`STATUS`), and the host's lines for the others.
    pub fn run_statuses(
        &self,
        run: &RunView,
    ) -> Vec<crate::view::PluginStatus> {
        let from = self
            .contributions(points::STATUS, &points::AtRun { run: run.info() });
        run.plugins
            .iter()
            .filter(|line| !from.iter().any(|status| status.name == line.name))
            .cloned()
            .chain(from.iter().cloned())
            .collect()
    }

    /// `run`'s plan: the host's fields, with what plugins set (`PLAN`)
    /// in place of a field of the same name.
    pub fn run_plan(&self, run: &RunView) -> Vec<crate::view::PlanField> {
        let from = self
            .contributions(points::PLAN, &points::AtRun { run: run.info() });
        let mut plan = run.plan.clone();
        for field in from {
            match plan.iter_mut().find(|own| own.name == field.name) {
                Some(own) => *own = field,
                None => plan.push(field),
            }
        }
        plan
    }

    /// Where the first context plugin steps in, as a share of `run`'s
    /// window.
    pub fn context_trigger(&self, run: &RunView) -> Option<f32> {
        let from = self.contributions(
            points::CONTEXT_TRIGGER,
            &points::AtRun { run: run.info() },
        );
        from.into_iter().min_by(|a, b| a.total_cmp(b))
    }

    /// What plugins add to `run`'s row in the sidebar.
    pub fn run_rows(&self, run: &RunView) -> Vec<heiko_ui_plugin::RowNote> {
        self.contributions(points::RUN_ROW, &points::AtRun { run: run.info() })
    }

    /// The project the composer is in, by id: the open run's, else the
    /// one selected.
    pub(crate) fn command_project(&self) -> Option<String> {
        self.shown_run()
            .map(|run| run.project.0.clone())
            .filter(|project| !project.is_empty())
            .or_else(|| self.selected_project().map(|id| id.0.clone()))
    }

    /// `plugin`'s commands where the composer is: its own, and those it
    /// lists from its data and the composer's project's.
    pub(crate) fn plugin_commands(
        &self,
        plugin: &dyn heiko_ui_plugin::ErasedPlugin,
    ) -> Vec<heiko_ui_plugin::registry::CommandInfo> {
        self.plugin_commands_in(plugin, self.command_project().as_deref())
    }

    /// `plugin`'s commands where the composer is in the project
    /// `project`, or in none.
    pub(crate) fn plugin_commands_in(
        &self,
        plugin: &dyn heiko_ui_plugin::ErasedPlugin,
        project: Option<&str>,
    ) -> Vec<heiko_ui_plugin::registry::CommandInfo> {
        let name = plugin.name();
        let remote = self.remote_view(View::Commands {
            project: project.map(str::to_owned),
        });
        if let Some(remote) = remote {
            let Some(Built::Commands { commands }) = remote else {
                return Vec::new();
            };
            return commands
                .into_iter()
                .filter(|(by, _)| by == name)
                .map(|(_, command)| command)
                .collect();
        }
        let unset = PluginValue::default();
        let data = self.catalog.plugin_data.get(name).unwrap_or(&unset);
        let project = project.and_then(|project| {
            let value = self
                .catalog
                .project(&heiko_ui_plugin::ProjectId::from(project))?
                .plugins
                .get(name)?;
            Some((project, value))
        });
        plugin.commands(heiko_ui_plugin::CommandsAt { data, project })
    }

    /// Runs `text` as a plugin's slash command (`/name args`), on the run
    /// open, if a plugin has the command; says whether one did.
    pub(crate) fn run_plugin_command(
        &mut self,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(rest) = text.trim_start().strip_prefix('/') else {
            return false;
        };
        let (name, args) =
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let Some(plugin) = self
            .plugin_command_list()
            .into_iter()
            .find(|(_, command)| command.name == name)
            .map(|(plugin, _)| plugin)
        else {
            return false;
        };
        let origin = Origin {
            run: self.shown_run().map(|run| run.id.clone()),
            params: BTreeMap::new(),
        };
        let call = PluginCall::Command {
            name: name.to_owned(),
            args: args.trim().to_owned(),
            project: self.command_project(),
        };
        self.dispatch_plugin_call(plugin, origin, call, cx)
    }

    /// Runs what `plugin`'s `key` does, in the repository the person is
    /// in: the one the sidebar has selected.
    pub(crate) fn press_plugin_key(
        &mut self,
        plugin: &str,
        key: &str,
        cx: &mut Context<Self>,
    ) {
        let call = PluginCall::Key {
            key: key.to_owned(),
            project: self.selected_project().map(|id| id.0.clone()),
        };
        self.dispatch_plugin_call(plugin, Origin::default(), call, cx);
    }

    /// The popover of `plugin`'s command `command` while it is written,
    /// with what follows its name.
    pub(crate) fn plugin_popover(
        &self,
        plugin: &str,
        command: &str,
        args: &str,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let name = self.plugin_named(plugin)?;
        let run = self.shown_run().map(|run| run.id.clone());
        let Some(Built::Tree { tree }) = self.resolve_view(View::Popover {
            plugin: name.to_owned(),
            command: command.to_owned(),
            args: args.to_owned(),
            run: run.clone(),
        }) else {
            return None;
        };
        let origin = Origin {
            run,
            params: BTreeMap::new(),
        };
        let id = format!("{}-popover-{command}", name);
        Some(self.plugin_tree(name, &id, &tree, origin, cx))
    }
}
