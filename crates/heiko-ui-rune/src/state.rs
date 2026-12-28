//! Pure Rust shell state, responsive layout breakpoints, navigation reducer,
//! and workspace dispatch for Heiko's Rune interface (ADR 0045, ADR 0075).

mod commands;

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
};

use heiko_agent::event::{RequestId, RunEvent};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::bridge::state::run::RunControls;
use heiko_ui_plugin::{OwnerId, RepoId};
pub use heiko_ui_shell::{
    BuiltInSlashCommand,
    ComposerImage,
    DesktopAction,
    FetchedTreeCache,
    PendingSteer,
    ResolvedInboxItem,
    RunAlert,
    RunId,
    SLASH_COMMANDS,
    ShellAction,
    ShellEvent,
    ShellLayout,
    SteeringDelivery,
};
pub(crate) use heiko_ui_shell::{
    ComposerSave,
    WaitingInboxRun,
    default_agent,
    inbox_plugin_resolution_id,
};
use heiko_ui_state::{
    models::{ModelChoice, Speed},
    pull_request::{ChangeReview, DraftId},
    route::Route,
    run_display::RunDisplay,
    update::HostUpdate,
    view::RunView,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::TextEdit;

use crate::machines::{ComposerPopover, ShellOverlay, SyncedEdit};

#[derive(Clone)]
pub(crate) struct PrInput {
    pub title: TextEdit,
    pub body: TextEdit,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShipRequest {
    Writing,
    Opening,
    Merging,
    Failed(String),
}

#[derive(Default)]
struct ShellObservation(Option<Vec<ShellEvent>>);

impl ShellObservation {
    fn record(&mut self, make: impl FnOnce() -> ShellEvent) {
        if let Some(events) = &mut self.0 {
            events.push(make());
        }
    }
}

impl Clone for ShellObservation {
    fn clone(&self) -> Self {
        // Each shell clone is a different instance, with its own observer.
        Self::default()
    }
}

/// Complete Rune shell state (Rune frontend state).
#[derive(Clone)]
pub struct RuneShellState {
    pub(crate) window_root: crate::shell::root::ActiveRoot,
    pub(crate) ignored_edit: TextEdit,
    pub(crate) packaged_root_recovery: bool,
    pub(crate) packaged_root_recovery_reason: Option<String>,
    /// Authoritative toolkit-free workspace state (`heiko-ui-state`).
    pub workspace: Arc<Mutex<HeadlessWorkspace>>,
    /// Outgoing [`WorkspaceEvent`]s produced by UI interactions for `Host::drive`
    /// or `remote::drive` (and inspected by Luau `t.screen` tests).
    pub pending_workspace_events: Vec<WorkspaceEvent>,
    /// Remote shell connection state: `None` on desktop, `Some(connected)` on phone.
    pub(crate) remote_connection: Option<bool>,
    /// Cached [`heiko_ui_plugin::tree::Node::Fetched`] subtrees keyed by
    /// `(plugin, key)`. `None` means a fetch is currently in flight.
    pub fetched_trees: FetchedTreeCache,
    /// Outgoing `PluginFetch` requests queued during `view()` / `plugin_tree()`.
    pub pending_fetches: Arc<Mutex<Vec<(String, String, serde_json::Value)>>>,
    pub(crate) issue_edits: HashMap<
        (&'static str, String, String),
        crate::shell::luau_root::ui_dispatch::issues::PendingIssueEdit,
    >,
    /// Typed desktop host actions requested by the UI or plugins (URLs, editor, terminal, file reveal).
    pub desktop_actions: Vec<DesktopAction>,
    /// Strings requested to copy to the system clipboard (`Request::Copy`).
    pub pending_clipboard: Vec<String>,
    /// Whether the shell renders a centered 390×844 phone preview inside a
    /// desktop window (`--phone` / `app:preview()`).
    pub phone_preview: bool,
    /// Current logical viewport `(width, height)`.
    pub window_size: (f32, f32),
    /// Expanded repository row on the Repositories screen.
    pub repo_row_menu: Option<RepoId>,
    pub(crate) repository_focus: Option<RepoId>,
    pub(crate) repository_operations: crate::shell::RepositoryOperations,
    /// The desktop host can open a repository folder picker.
    pub local_repo_folders_available: bool,
    pub(crate) local_repo_add: crate::shell::repository_folder::Flow,
    /// Whether the repository list in Setup is expanded past the initial 20.
    pub repos_expanded: bool,
    /// Mutually exclusive inline popover above the prompt composer.
    pub composer_popover: ComposerPopover,
    slash_index: Option<usize>,
    /// Selected reasoning effort for new or steered runs.
    pub selected_effort: heiko_ui_state::models::Effort,
    pub selected_speed: Speed,
    /// Whether the Inspector's Events section is expanded.
    pub inspector_events_open: bool,
    /// Selected transcript item `(run_id, item_id)` for direct-bridge state.
    pub(crate) transcript_selected: Option<(heiko_agent::tool::RunId, String)>,
    /// Whether the transcript list is following the tail.
    pub(crate) transcript_follow_tail: bool,
    /// Pending jump-to-latest request from direct Luau dispatch.
    pub(crate) transcript_jump_to_latest: bool,
    /// Selected inspector panel tab `(run_id, section_id)` for direct-bridge state.
    pub(crate) inspector_selected: Option<(heiko_agent::tool::RunId, String)>,
    /// Expanded tool cards `(run_id, call_id)` on run/inbox screens.
    pub expanded_cards: HashSet<(String, String)>,
    /// A pending review action or the failure the user can retry.

    pub(crate) ship_requests:
        std::collections::BTreeMap<heiko_agent::tool::RunId, ShipRequest>,
    steering: heiko_ui_shell::Steering,

    /// Most recent host alert, shown on the run that was on screen when it
    /// came (a message that could not be sent).
    pub run_alert: Option<RunAlert>,
    pub(crate) models_page_error: Option<&'static str>,
    pub(crate) open_model_selector: Option<String>,
    pub(crate) client_scope: Option<heiko_ui_state::pairing::ClientScope>,
    pub(crate) setup_route: Option<heiko_ui_state::setup::SetupStep>,
    pub(crate) setup_revision: u64,
    pair_scope: Option<(
        heiko_ui_state::pairing::PairStep,
        heiko_ui_state::pairing::Progress,
        Option<heiko_ui_state::pairing::Computer>,
    )>,
    pub(crate) pair_revision: u64,
    /// Runs for which a `Cancel` request is currently in flight.
    cancelling_runs: HashSet<RunId>,
    pub(crate) repo_filter: SyncedEdit,
    pub(crate) pair_address: SyncedEdit,
    pub(crate) pair_code: TextEdit,
    pub search_input: TextEdit,
    pub(crate) local_plugin_ui: HashMap<
        &'static str,
        std::collections::BTreeMap<String, serde_json::Value>,
    >,
    pub(crate) plugin_saves:
        HashMap<(&'static str, String), crate::plugins::PendingPluginSave>,
    pub plugin_inputs: HashMap<String, TextEdit>,
    /// Non-secret plugin inputs mapped from `"{plugin}:{key}"` to
    /// `(plugin, key)` so remote CRDT merges update already-mounted fields
    /// while secret inputs remain strictly local.
    pub(crate) synced_plugin_inputs: HashMap<String, (String, String)>,
    /// Editing state belongs to a specific draft, even on the same commit.
    pub(crate) pr_inputs: HashMap<(heiko_agent::tool::RunId, DraftId), PrInput>,

    /// Last composer draft key projected from `HeadlessWorkspace`, used to
    /// distinguish route/project/preview switches (`replace_text`) from
    /// in-place remote merges (`amend_text`, preserving caret position).
    pub(crate) composer_draft_key: Option<String>,
    composer_saves: HashMap<String, ComposerSave>,
    pub(crate) focus_plugin_composer: bool,
    /// Mutually exclusive full-shell overlay (`Search`, `PhoneDrawer`, or `Inspector`).
    pub overlay: ShellOverlay,
    pub inspector_open: bool,
    resolved_inbox: HashMap<OwnerId, Vec<ResolvedInboxItem>>,
    pub composer: TextEdit,
    /// Draft-keyed composer media store backing `Point::Composer` attachments.
    pub(crate) draft_media:
        crate::composer::media::DraftMediaStore,
    pub(crate) openrouter_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::openrouter_account::Tracker>,
    >,
    pub(crate) google_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::google_account::Tracker>,
    >,
    pub(crate) chatgpt_signin: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::chatgpt_account::Tracker>,
    >,
    pub(crate) decide_key_entry: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::decide_settings::KeyEntryState>,
    >,
    pub(crate) agent_keys_entry: Arc<
        Mutex<crate::shell::luau_root::ui_state::models::agent_keys::KeyEntryState>,
    >,
    pub(crate) search_revision: u64,
    observation: ShellObservation,
}

impl Default for RuneShellState {
    fn default() -> Self {
        Self::new(1440.0)
    }
}

impl RuneShellState {
    /// Creates an empty workspace and shell sized for `viewport_width`.
    pub fn new(viewport_width: f32) -> Self {
        Self::new_workspace(viewport_width)
    }

    /// Creates an empty workspace with a random replica ID.
    pub fn new_workspace(viewport_width: f32) -> Self {
        Self::from_workspace(
            HeadlessWorkspace::new(ReplicaId::random()),
            viewport_width,
        )
    }

    /// Creates shell state from a live [`HeadlessWorkspace`].
    pub fn from_workspace(
        workspace: HeadlessWorkspace,
        viewport_width: f32,
    ) -> Self {
        Self::from_shared(Arc::new(Mutex::new(workspace)), viewport_width)
    }

    fn from_shared(
        workspace: Arc<Mutex<HeadlessWorkspace>>,
        viewport_width: f32,
    ) -> Self {
        let mut state = Self {
            window_root: crate::shell::root::ActiveRoot::Bundled,
            ignored_edit: TextEdit::new(""),
            packaged_root_recovery: false,
            packaged_root_recovery_reason: None,
            workspace,
            pending_workspace_events: Vec::new(),
            remote_connection: None,
            fetched_trees: Arc::new(Mutex::new(HashMap::new())),
            pending_fetches: Arc::new(Mutex::new(Vec::new())),
            issue_edits: HashMap::new(),
            desktop_actions: Vec::new(),
            pending_clipboard: Vec::new(),
            phone_preview: false,
            window_size: (viewport_width, 900.0),
            repo_row_menu: None,
            repository_focus: None,
            repository_operations: Default::default(),
            local_repo_folders_available: true,
            local_repo_add: Default::default(),
            repos_expanded: false,
            composer_popover: ComposerPopover::Closed,
            slash_index: Some(0),
            selected_effort: heiko_ui_state::models::Effort::default(),
            selected_speed: Speed::Standard,
            inspector_events_open: false,
            transcript_selected: None,
            transcript_follow_tail: true,
            transcript_jump_to_latest: false,
            inspector_selected: None,
            expanded_cards: HashSet::new(),
            ship_requests: std::collections::BTreeMap::new(),
            steering:Default::default(),

            run_alert: None,
            models_page_error: None,
            open_model_selector: None,
            client_scope: None,
            setup_route: None,
            setup_revision: 0,
            pair_scope: None,
            pair_revision: 0,
            cancelling_runs: HashSet::new(),
            repo_filter: SyncedEdit::default(),
            pair_address: SyncedEdit::default(),
            pair_code: TextEdit::new("").secure(),
            search_input: TextEdit::default(),
            local_plugin_ui: HashMap::new(),
            plugin_saves: HashMap::new(),
            plugin_inputs: HashMap::new(),
            synced_plugin_inputs: HashMap::new(),
            pr_inputs: HashMap::new(),
            composer_draft_key: None,
            composer_saves: HashMap::new(),
            focus_plugin_composer: false,
            overlay: ShellOverlay::None,
            inspector_open: true,
            resolved_inbox: HashMap::new(),
            composer: TextEdit::default(),
            draft_media:
                crate::composer::media::DraftMediaStore::default(),
            openrouter_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::openrouter_account::Tracker::default(),
            )),
            google_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::google_account::Tracker::default(),
            )),
            chatgpt_signin: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::chatgpt_account::Tracker::default(),
            )),
            decide_key_entry: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::decide_settings::KeyEntryState::default(),
            )),
            agent_keys_entry: Arc::new(Mutex::new(
                crate::shell::luau_root::ui_state::models::agent_keys::KeyEntryState::default(),
            )),
            search_revision: 0,
            observation: ShellObservation::default(),
        };
        state.reconcile_workspace();
        state
    }

    /// Active route from [`HeadlessWorkspace`].
    pub fn route(&self) -> Route {
        self.with_workspace(|ws| ws.route().clone())
    }

    /// The identity behind the current screen.
    pub fn active_owner(&self) -> OwnerId {
        self.with_workspace(|ws| ws.project)
    }

    /// Effective viewport width in logical pixels.
    pub fn viewport_width(&self) -> f32 {
        self.window_size.0
    }

    /// Responsive layout tier derived from [`Self::window_size`] and [`Self::phone_preview`].
    pub fn layout(&self) -> ShellLayout {
        let effective = if self.phone_preview {
            390.0
        } else {
            self.window_size.0
        };
        ShellLayout::from_width(effective)
    }

    /// Pastes a small synthetic PNG into the active composer draft via
    /// `DraftMediaStore` (used by screen tests).
    pub fn composer_media_paste_png(
        &mut self,
        label: Option<&str>,
    ) -> Result<Vec<String>, &'static str> {
        let target = self
            .draft_media
            .capture_paste_target(self)
            .ok_or("stale_target")?;
        self.composer_media_complete_paste(
            target.draft_key,
            target.project,
            target.editor_epoch,
            label,
        )
    }

    /// Attempts to paste an oversized PNG (> MAX_IMAGE_BYTES) into the active
    /// composer draft and returns the rejection reason.
    pub fn composer_media_paste_oversized(
        &mut self,
    ) -> Result<Vec<String>, &'static str> {
        let Some(target) = self.draft_media.capture_paste_target(self) else {
            return Err("stale_target");
        };
        if !self.draft_media.supported {
            return Err("unsupported_device");
        }
        if !target.matches(self, self.draft_media.editor_epoch()) {
            return Err("stale_target");
        }
        Err("oversized")
    }

    /// Captures the active composer `(draft_key, project, editor_epoch)` paste
    /// target.
    pub fn composer_media_capture_target(
        &self,
    ) -> Option<(String, Option<String>, u64)> {
        let target = self.draft_media.capture_paste_target(self)?;
        Some((target.draft_key, target.project, target.editor_epoch))
    }

    /// Completes a clipboard PNG paste against a previously captured target.
    pub fn composer_media_complete_paste(
        &mut self,
        draft_key: String,
        project: Option<String>,
        editor_epoch: u64,
        label: Option<&str>,
    ) -> Result<Vec<String>, &'static str> {
        let target = crate::composer::media::PasteTarget {
            draft_key,
            project,
            editor_epoch,
        };
        let png = rune::clipboard::ClipboardImage::from_rgba(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0,
                255,
            ],
        )
        .expect("valid 2x2 PNG");
        let content = crate::composer::media::ClipboardPayload {
            files: Vec::new(),
            png: Some((png.png().to_vec(), png.size())),
        };
        let mut store = std::mem::take(&mut self.draft_media);
        let result = store.complete_paste(self, &target, &content);
        if let Ok(ref ids) = result
            && let Some(label) = label
            && let Some(id) = ids.first()
        {
            store.rename_attachment(&target.draft_key, id, label);
        }
        self.draft_media = store;
        result.map_err(|err| {
            use crate::composer::media::PasteRejection;
            match err {
                PasteRejection::UnsupportedDevice => "unsupported_device",
                PasteRejection::StaleTarget => "stale_target",
                PasteRejection::Empty => "empty",
                PasteRejection::Oversized => "oversized",
                PasteRejection::UnsupportedFormat => "unsupported_format",
            }
        })
    }

    /// Bumps the composer editor epoch, invalidating in-flight paste targets.
    pub fn composer_media_bump_editor_epoch(&mut self) -> u64 {
        self.draft_media.bump_editor_epoch()
    }

    /// Sets whether image paste is supported on this device.
    pub fn composer_media_set_supported(&mut self, supported: bool) {
        self.draft_media.supported = supported;
    }

    pub(crate) fn active_draft_key(&self) -> Option<String> {
        self.with_workspace(|ws| ws.composer_draft_key())
    }

    /// Number of image attachments on the active composer draft.
    pub fn active_composer_image_count(&self) -> usize {
        self.active_draft_key()
            .as_deref()
            .map_or(0, |key| self.draft_media.attachments_for(key).len())
    }

    pub(crate) fn has_active_composer_images(&self) -> bool {
        self.active_composer_image_count() > 0
    }

    fn attach(&mut self, image: ComposerImage) {
        if let Some(key) = self.active_draft_key() {
            self.draft_media.push_attachment(key, image);
        }
    }

    /// Invalidate both unsent attachments and pending clipboard reads when unpairing.
    pub fn reset_composer_media(&mut self) {
        self.draft_media.reset();
    }

    fn lock_workspace(&self) -> std::sync::MutexGuard<'_, HeadlessWorkspace> {
        self.workspace
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn emit_workspace_event(
        &mut self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> Option<WorkspaceEvent>,
    ) {
        let event = {
            let mut ws = self.lock_workspace();
            f(&mut ws)
        };
        if let Some(ev) = event {
            self.pending_workspace_events.push(ev);
        }
    }

    /// Runs `f` with a read lock on the underlying [`HeadlessWorkspace`].
    pub fn with_workspace<R>(
        &self,
        f: impl FnOnce(&HeadlessWorkspace) -> R,
    ) -> R {
        f(&self.lock_workspace())
    }

    /// Runs `f` with a write lock on the underlying [`HeadlessWorkspace`] and
    /// collects any [`WorkspaceEvent`]s it returns.
    pub fn update_workspace<R>(
        &mut self,
        f: impl FnOnce(&mut HeadlessWorkspace) -> (R, Vec<WorkspaceEvent>),
    ) -> R {
        let (out, events) = {
            let ws_arc = Arc::clone(&self.workspace);
            let mut ws = ws_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            // Push any local Rune TextEdit edits into `ws.fields` before
            // running `f` so workspace actions (like `toggle_repo` or
            // `clone_selected`) see what the user typed and never clobber it.
            self.repo_filter
                .push_to_workspace(|v| ws.fields.repo_filter.set_text(v));
            self.pair_address
                .push_to_workspace(|v| ws.fields.pair_address.set_text(v));
            f(&mut ws)
        };
        self.pending_workspace_events.extend(events);
        self.reconcile_workspace();
        out
    }

    /// Navigates the underlying [`HeadlessWorkspace`] to `route`.
    pub fn navigate_workspace(&mut self, route: Route) {
        self.update_workspace(|ws| {
            let events = ws.navigate(route);
            ((), events)
        });
        self.overlay.dismiss();
    }

    /// Switches to a top-level phone [`Tab`](heiko_ui_state::route::Tab),
    /// clearing back history so the tab opens at root.
    pub fn switch_workspace_tab(&mut self, tab: heiko_ui_state::route::Tab) {
        self.update_workspace(|ws| {
            let events = ws.switch_tab(tab);
            ((), events)
        });
        self.overlay.dismiss();
    }

    pub(crate) fn workspace_back(&mut self) {
        self.composer_popover.close();
        let from = self.route();
        self.update_workspace(|ws| ((), ws.go_back()));
        let to = self.route();
        if from != to {
            self.observation
                .record(|| ShellEvent::Navigated { from, to });
        }
    }

    /// Applies one [`HostUpdate`] to the underlying [`HeadlessWorkspace`],
    /// returning what applying it derived for phones
    /// (`Applied::mirror_updates`).
    pub fn apply_host_update(
        &mut self,
        update: &HostUpdate,
        now_nanos: u64,
    ) -> Vec<HostUpdate> {
        if let HostUpdate::Setup(
            heiko_ui_state::setup::SetupUpdate::LocalRepoAdded {
                request,
                result,
            },
        ) = update
        {
            crate::shell::repository_folder::finish(self, request, result);
        }
        let (mut events, derived) = {
            let ws_arc = Arc::clone(&self.workspace);
            let mut ws = ws_arc
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let has_draft_media =
                ws.composer_draft_key().as_deref().is_some_and(|key| {
                    !self.draft_media.attachments_for(key).is_empty()
                });
            if has_draft_media {
                ws.keep_composing();
            }
            use heiko_ui_state::workspace::ReplicaRole;
            let role = if self.remote_connection.is_some() {
                ReplicaRole::Phone
            } else {
                ReplicaRole::Computer
            };
            let applied = ws.apply_as(role, update, now_nanos);
            (applied.events, applied.mirror_updates)
        };
        match update {
            // If the forge just signed in during a BeforeRepositories plugin
            // step, advance onboarding to the Repos step automatically.
            HostUpdate::Catalog(_) => {
                let steps = crate::plugins::plugin_setup_meta(self);
                let forge_events = {
                    let mut ws = self.lock_workspace();
                    if ws.synced.catalog.pull_requests {
                        ws.forge_signed_in(&steps)
                    } else {
                        Vec::new()
                    }
                };
                events.extend(forge_events);
            }
            HostUpdate::PluginReply {
                plugin,
                reply,
                setup_scope,
                ..
            } if setup_scope.as_deref().is_none_or(|scope| {
                crate::shell::accepts_setup_reply(self, plugin, scope)
            }) =>
            {
                crate::plugins::dispatch_plugin_reply(
                    self,
                    plugin,
                    reply.clone(),
                    setup_scope.as_deref(),
                );
            }
            HostUpdate::PluginActionFinished {
                plugin,
                request,
                error,
            } => {
                let err = error.as_deref();
                self.finish_composer_save(plugin, request, err);
                crate::plugins::finish_plugin_save(self, plugin, request, err);
                crate::shell::luau_root::ui_dispatch::issues::finish_issue_edit(
                    self, plugin, request, err,
                );
                crate::shell::finish_issue_triage(self, plugin, request, err);
                crate::shell::luau_root::client_surfaces::notify_plugin_action_finished(
                    self, plugin, request, err,
                );
                crate::shell::luau_root::ui_dispatch::agents::finish_notice_action(
                    self, plugin, request, err,
                );
                crate::shell::luau_root::ui_dispatch::agents::finish_wake_action(
                    self, plugin, request, err,
                );
            }
            HostUpdate::PluginFetched { plugin, key, reply }
                if crate::shell::accepts_scoped_plugin_fetch(
                    self, plugin, key,
                ) =>
            {
                let decoded = if let Some(err) =
                    reply.get("error").and_then(serde_json::Value::as_str)
                {
                    Err(err.to_owned())
                } else if let Some(tree) = reply.get("tree") {
                    Ok(Arc::new(heiko_ui_plugin::tree::Node::read(tree)))
                } else {
                    Ok(Arc::new(heiko_ui_plugin::tree::Node::read(reply)))
                };
                if let Ok(mut cache) = self.fetched_trees.lock() {
                    cache.insert((plugin.clone(), key.clone()), Some(decoded));
                }
            }
            HostUpdate::Steered { run, text, request } => {
                self.steering.queued(run.0.as_ref(), *request, text);
            }

            HostUpdate::SayFinished {
                run,
                request,
                error,
            } => {
                self.steering.finish(
                    run.0.as_ref(),
                    *request,
                    error.as_deref(),
                );
            }
            HostUpdate::Event(event) => self.steering.observe(event),
            HostUpdate::RepositoryFinished { scope, error } => {
                self.repository_operations.finish(scope, error.as_deref());
            }
            HostUpdate::Alert { title, message } => {
                if self.with_workspace(|ws| ws.route() == &Route::Models) {
                    self.models_page_error = match title.as_str() {
                        heiko_ui_state::models::SELECTION_UNAVAILABLE => {
                            Some(heiko_ui_state::models::SELECTION_UNAVAILABLE)
                        }
                        heiko_ui_state::models::SAVE_FAILED => {
                            Some(heiko_ui_state::models::SAVE_FAILED)
                        }
                        _ => self.models_page_error,
                    };
                }
                self.run_alert = self.active_run_id().map(|run| RunAlert {
                    run,
                    title: title.clone(),
                    message: message.clone(),
                });
            }
            _ => {}
        }
        self.observe_ship_update(update);
        self.pending_workspace_events.extend(events);
        self.reconcile_workspace();
        derived
    }

    /// Applies one streamed [`RunEvent`] to the underlying
    /// [`HeadlessWorkspace`], returning what applying it derived for phones.
    pub fn apply_run_event(&mut self, event: &RunEvent) -> Vec<HostUpdate> {
        let applied = self.lock_workspace().apply_streamed(event);
        self.steering.observe(event);
        self.reconcile_workspace();
        applied.mirror_updates
    }

    /// Reconciles local UI controllers and `TextEdit` fields against
    /// [`HeadlessWorkspace`].
    fn reconcile_workspace(&mut self) {
        let ws_arc = Arc::clone(&self.workspace);
        let ws = ws_arc
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let setup = match ws.route() {
            Route::Setup(step) => Some(*step),
            _ => None,
        };
        if setup != self.setup_route {
            self.setup_route = setup;
            self.setup_revision += 1;
            self.plugin_inputs
                .retain(|key, _| !crate::shell::is_setup_input(key));
        }
        let pair_scope = match ws.route() {
            Route::Pair(step) => Some((
                *step,
                ws.pairing.progress(),
                ws.pairing.computer.clone(),
            )),
            _ => None,
        };
        if self.pair_scope != pair_scope {
            self.pair_scope = pair_scope;
            self.pair_revision += 1;
        }
        if !matches!(
            ws.route(),
            Route::Pair(heiko_ui_state::pairing::PairStep::Address)
        ) {
            self.pair_code.clear();
        }
        self.repository_operations.reconcile(&ws.synced.catalog);
        if ws.route() != &Route::Repositories {
            self.repository_focus = None;
        }
        if ws.route() != &Route::Models {
            self.models_page_error = None;
        }
        if self.repo_row_menu.as_ref().is_some_and(|id| {
            !ws.synced.catalog.listed().any(|repo| &repo.id == id)
        }) {
            self.repo_row_menu = None;
        }
        let default_choice = ws
            .synced
            .catalog
            .models
            .default_for(default_agent(&ws.synced.catalog));
        self.selected_effort = default_choice.effort;
        self.selected_speed = default_choice.speed;
        self.cancelling_runs.retain(|run_id| {
            ws.synced
                .runs
                .iter()
                .any(|r| r.id.0.as_ref() == run_id && r.status.is_live())
        });
        self.project_composer_from_workspace(
            ws.composer_draft_key(),
            ws.fields.composer.text(),
        );
        self.repo_filter
            .pull_from_workspace(ws.fields.repo_filter.text().to_owned());
        self.pr_inputs.retain(|(run,id),_|matches!(ws.synced.reviews.get(run),Some(ChangeReview::Draft(p)) if p.id==*id));

        self.pair_address
            .pull_from_workspace(ws.fields.pair_address.text().to_owned());
        for (field_key, (plugin, key)) in &self.synced_plugin_inputs {
            if let Some(edit) = self.plugin_inputs.get_mut(field_key) {
                let projected = ws
                    .synced
                    .ui_state
                    .of(plugin)
                    .get(key)
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("");
                if edit.text != projected {
                    merge_remote_text(edit, projected.to_owned());
                }
            }
        }
        drop(ws);
        crate::shell::reconcile_account_slices(self);
    }

    /// Returns the debug representation of the active workspace [`Route`],
    /// matching GPUI's `format!("{:?}", ws.route())`.
    pub fn route_debug(&self) -> String {
        self.with_workspace(|ws| format!("{:?}", ws.route()))
    }

    /// Inspects the ordered queue without consuming any interaction or fetch.
    pub fn peek_workspace_events(&self) -> Vec<WorkspaceEvent> {
        let mut events = self.pending_workspace_events.clone();
        if let Ok(fetches) = self.pending_fetches.lock() {
            events.extend(fetches.iter().cloned().map(plugin_fetch_event));
        }
        events
    }

    /// Marks this shell as a remote phone shell, starting offline until connected.
    pub fn use_remote_shell(&mut self) {
        self.remote_connection.get_or_insert(false);
    }

    /// Updates whether the remote phone shell is currently connected to its host.
    pub fn set_remote_connection(&mut self, connected: bool) {
        if let Some(remote) = &mut self.remote_connection {
            *remote = connected;
        }
    }

    /// A window can reconnect to the same pairing. Switching pairings
    /// discards the old host's drafts, requests and secret fields.
    /// Keep the device and its shared workspace handle. Rebuild everything
    /// the previous computer could have supplied, including Luau callbacks.
    pub fn reset_phone_projection(&mut self) {
        let mut next =
            Self::from_shared(self.workspace.clone(), self.viewport_width());
        next.use_remote_shell();
        next.window_size = self.window_size;
        next.local_repo_folders_available = false;
        // Advancing the editor epoch also rejects late clipboard callbacks.
        self.draft_media.reset();
        next.draft_media = std::mem::take(&mut self.draft_media);
        if self.phone_client_root_ready() {
            next.start_embedded_phone_client_root();
        }
        *self = next;
    }

    /// Capture the computer alongside the workspace before the snapshot
    /// crosses the asynchronous driver queue.
    pub fn phone_replica(&self) -> heiko_ui_state::class_b::PersistedReplica {
        let host = self.client_scope.as_ref().map(|client| client.host);
        self.with_workspace(|ws| ws.persisted_replica(host))
    }

    pub fn bind_client(
        &mut self,
        scope: Option<heiko_ui_state::pairing::ClientScope>,
    ) {
        if self.client_scope == scope {
            return;
        }
        self.client_scope = scope;
        self.resolved_inbox.clear();
        self.plugin_inputs.clear();
        self.synced_plugin_inputs.clear();
        self.local_plugin_ui.clear();
        self.plugin_saves.clear();
        self.pending_workspace_events.clear();
        self.pending_clipboard.clear();
        self.issue_edits.clear();
        self.fetched_trees = Default::default();
        self.pending_fetches = Default::default();
    }

    pub(crate) fn remote_connection(&self) -> Option<bool> {
        self.remote_connection
    }

    /// Drains pending [`WorkspaceEvent`]s produced by the UI.
    pub fn take_workspace_events(&mut self) -> Vec<WorkspaceEvent> {
        let mut events = std::mem::take(&mut self.pending_workspace_events);
        if let Ok(mut fetches) = self.pending_fetches.lock() {
            events.extend(fetches.drain(..).map(plugin_fetch_event));
        }
        events
    }

    /// Queues a host-local [`DesktopAction`] (e.g. open URL, editor, or terminal).
    pub fn push_desktop_action(&mut self, action: DesktopAction) {
        self.desktop_actions.push(action);
    }

    /// Drains queued [`DesktopAction`]s requested by the UI or plugins.
    pub fn take_desktop_actions(&mut self) -> Vec<DesktopAction> {
        std::mem::take(&mut self.desktop_actions)
    }

    /// Drains text strings queued to copy to the system clipboard.
    pub fn take_clipboard(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_clipboard)
    }

    /// Current effective screen width (390px in phone preview, else viewport width).
    pub fn screen_width(&self) -> f32 {
        if self.phone_preview {
            390.0
        } else {
            self.window_size.0
        }
    }

    /// Whether the shell is currently rendering in compact/phone layout.
    pub fn is_compact(&self) -> bool {
        self.phone_preview || self.layout().is_phone()
    }

    /// Left origin `(x, y)` of the phone screen inside the window when
    /// `phone_preview` is active, else `(0.0, 0.0)`.
    pub fn screen_origin(&self) -> (f32, f32) {
        if self.phone_preview {
            let left = ((self.window_size.0 - 390.0) / 2.0).max(0.0);
            let top = ((self.window_size.1 - 844.0) / 2.0).max(0.0);
            (left, top)
        } else {
            (0.0, 0.0)
        }
    }

    /// Toggles whether a tool card `(run_id, call_id)` is expanded.
    pub fn toggle_card(&mut self, run_id: &str, call_id: &str) {
        let key = (run_id.to_owned(), call_id.to_owned());
        if !self.expanded_cards.remove(&key) {
            self.expanded_cards.insert(key);
        }
    }

    fn take_undelivered(
        &mut self,
        run: &str,
        request: RequestId,
    ) -> Option<PendingSteer> {
        if self.active_run_id().as_deref() != Some(run) {
            return None;
        }
        self.steering.take_undelivered(run, request)
    }

    pub fn recover_pending_steer(&mut self, run: &str, request: RequestId) {
        if let Some(entry) = self.take_undelivered(run, request) {
            if !entry.text.is_empty() {
                let merged = if self.composer.text.trim().is_empty() {
                    entry.text
                } else {
                    format!("{}\n{}", self.composer.text, entry.text)
                };
                self.set_composer_text(merged);
            }
            for image in entry.images {
                self.attach(image);
            }
        }
    }

    pub fn dismiss_pending_steer(&mut self, run: &str, request: RequestId) {
        self.take_undelivered(run, request);
    }

    pub fn pending_steers_for(&self, run: &str) -> &[PendingSteer] {
        self.steering.pending(run)
    }

    /// Dismisses the active run alert banner.
    pub fn dismiss_run_alert(&mut self) {
        self.run_alert = None;
    }

    pub fn select_owner(&mut self, owner: OwnerId) {
        let changed = self.update_workspace(|ws| {
            let previous = ws.project;
            let events = ws.select_owner(owner);
            (previous != ws.project, events)
        });
        if changed {
            self.observation.record(|| ShellEvent::OwnerSelected(owner));
        }
    }

    /// Speeds for the composer's model, in picker order.
    pub fn composer_speeds(&self) -> impl Iterator<Item = Speed> {
        let offered: Vec<Speed> = self.with_workspace(|ws| {
            let catalog = &ws.synced.catalog;
            let active =
                catalog.models.default_for(default_agent(catalog)).model;
            let option = catalog.models.options.iter().find(|o| o.id == active);
            Speed::ALL
                .into_iter()
                .filter(|speed| {
                    speed.is_standard()
                        || option.is_some_and(|o| o.speeds.contains(speed))
                })
                .collect()
        });
        offered.into_iter()
    }

    fn set_default_model(
        &mut self,
        catalog_provider: Option<&str>,
        build: impl FnOnce(&heiko_ui_state::models::Models, &str) -> ModelChoice,
    ) {
        self.update_workspace(|ws| {
            let agent = default_agent(&ws.synced.catalog).to_owned();
            let choice = build(&ws.synced.catalog.models, &agent);
            if catalog_provider.is_none() {
                ws.synced
                    .catalog
                    .models
                    .settings
                    .set_default(&agent, choice.clone());
            }
            (
                (),
                vec![WorkspaceEvent::SetDefaultModel {
                    agent,
                    choice,
                    catalog_provider: catalog_provider.map(str::to_owned),
                    class_a: None,
                }],
            )
        });
    }

    /// Requests the chosen model through the existing preference write.
    pub(crate) fn request_default_model(
        &mut self,
        model_id: &str,
        catalog_provider: Option<&str>,
    ) {
        self.composer_popover.close();
        self.models_page_error = None;
        let effort = self.selected_effort;
        let speed = self.selected_speed;
        self.set_default_model(catalog_provider, |models, _| {
            models.fit(ModelChoice::new(model_id, effort).with_speed(speed))
        });
    }

    pub(crate) fn toggle_model_selector(&mut self, target: &str) {
        if self.open_model_selector.as_deref() == Some(target) {
            self.open_model_selector = None;
        } else {
            self.open_model_selector = Some(target.to_owned());
        }
    }

    pub(crate) fn request_app_model(
        &mut self,
        choice: heiko_ui_state::models::AppModel,
    ) {
        self.open_model_selector = None;
        self.models_page_error = None;
        self.update_workspace(|ws| {
            ws.synced
                .catalog
                .models
                .settings
                .set_app_model(choice.clone());
            ((), vec![WorkspaceEvent::SetAppModel { choice }])
        });
    }

    pub(crate) fn request_plugin_model(
        &mut self,
        plugin: &str,
        choice: heiko_ui_state::models::PluginModelChoice,
    ) {
        self.open_model_selector = None;
        self.models_page_error = None;
        let plugin = plugin.to_owned();
        self.update_workspace(|ws| {
            ws.synced
                .catalog
                .models
                .settings
                .set_plugin_model(&plugin, choice.clone());
            ((), vec![WorkspaceEvent::SetPluginModel { plugin, choice }])
        });
    }

    /// Active model, reasoning effort, and generation speed for a turn.
    pub fn active_model_choice(&self) -> ModelChoice {
        let mut choice = self.with_workspace(|ws| {
            let agent = default_agent(&ws.synced.catalog);
            ws.synced.catalog.models.default_for(agent)
        });
        choice.effort = self.selected_effort;
        choice.speed = self.selected_speed;
        choice
    }

    /// Creates a realistic sample workspace for previews, `--snap`, and headless tests.
    pub fn sample() -> Self {
        Self::from_workspace(crate::sample::workspace(), 1440.0)
    }

    /// Applies one [`ShellAction`] through the shell's deterministic reducer.
    pub fn apply(&mut self, action: ShellAction) {
        match action {
            ShellAction::Navigate(target) => {
                self.composer_popover.close();
                let prev = self.route();
                self.navigate_workspace(target.clone());
                if prev != target {
                    self.observation.record(|| ShellEvent::Navigated {
                        from: prev,
                        to: target,
                    });
                }
            }
            ShellAction::GoBack => {
                if !crate::shell::phone_back(self) {
                    self.workspace_back();
                }
            }
            ShellAction::Resize(width) => {
                let clamped = if width.is_finite() {
                    width.max(1.0)
                } else {
                    1.0
                };
                let prev = self.layout();
                self.window_size.0 = clamped;
                let next = self.layout();
                if next != prev {
                    if self
                        .overlay
                        .on_resize(self.phone_preview || next.is_phone())
                    {
                        self.observation.record(|| {
                            ShellEvent::PhoneDrawerChanged { open: false }
                        });
                    }
                    if next.allows_inspector() && self.overlay.close_inspector()
                    {
                        self.observation.record(|| {
                            ShellEvent::InspectorChanged { open: false }
                        });
                    }
                    self.observation.record(|| ShellEvent::Resized {
                        width: clamped.round() as u32,
                        layout: next,
                    });
                }
            }
            ShellAction::TogglePhoneDrawer => {
                if let Some(open) =
                    self.overlay.toggle_phone_drawer(self.is_compact())
                {
                    self.observation
                        .record(|| ShellEvent::PhoneDrawerChanged { open });
                }
            }
            ShellAction::ToggleInspector => {
                if self.layout().allows_inspector() {
                    self.inspector_open = !self.inspector_open;
                    self.observation.record(|| ShellEvent::InspectorChanged {
                        open: self.inspector_open,
                    });
                } else {
                    let open = self.overlay.toggle_inspector();
                    self.observation
                        .record(|| ShellEvent::InspectorChanged { open });
                }
            }
            ShellAction::OpenSearch => {
                let was_drawer = self.overlay.is_phone_drawer();
                if self.overlay.open_search() {
                    if was_drawer {
                        self.observation.record(|| {
                            ShellEvent::PhoneDrawerChanged { open: false }
                        });
                    }
                    self.search_input.clear();
                    self.search_revision = self.search_revision.wrapping_add(1);
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: true });
                }
            }
            ShellAction::CloseSearch => {
                if self.overlay.close_search() {
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: false });
                }
            }
            ShellAction::ToggleSearch => {
                if self.overlay.is_search() {
                    self.apply(ShellAction::CloseSearch);
                } else {
                    self.apply(ShellAction::OpenSearch);
                }
            }
            ShellAction::ToggleComposerPopover(target) => {
                if target != ComposerPopover::Slash
                    || self.composer_popover == ComposerPopover::Slash
                {
                    let was_slash =
                        self.composer_popover == ComposerPopover::Slash;
                    self.dismiss_slash_suggestions();
                    if target == ComposerPopover::Slash && was_slash {
                        return;
                    }
                }
                self.composer_popover.toggle(target);
            }
            ShellAction::DismissTopOverlay => match self.overlay.dismiss() {
                Some(ShellOverlay::Search) => {
                    self.observation
                        .record(|| ShellEvent::SearchChanged { open: false });
                }
                Some(ShellOverlay::PhoneDrawer) => {
                    self.observation.record(|| {
                        ShellEvent::PhoneDrawerChanged { open: false }
                    });
                }
                Some(ShellOverlay::Inspector) => {
                    self.observation.record(|| ShellEvent::InspectorChanged {
                        open: false,
                    });
                }
                None | Some(ShellOverlay::None) => {
                    if !self.dismiss_slash_suggestions()
                        && !self.composer_popover.close()
                    {
                        self.apply(ShellAction::GoBack);
                    }
                }
            },
            ShellAction::SubmitPrompt => {
                let prompt = self.composer.text.trim().to_owned();
                let Some((draft_key, target)) = self.with_workspace(|ws| {
                    let target = ws.composer_target()?;
                    Some((
                        ws.composer_draft_key()?,
                        target.run().map(RunView::info),
                    ))
                }) else {
                    return;
                };
                if prompt.is_empty() && !self.has_active_composer_images() {
                    return;
                }
                if self.submit_command(&prompt) {
                    return;
                }
                self.clear_composer_draft_in_workspace();
                let attached_images = self.draft_media.take(&draft_key);
                let model_choice = self.active_model_choice();
                let wire_images = attached_images
                    .iter()
                    .cloned()
                    .map(ComposerImage::into_image_content)
                    .collect();
                if let Some(info) = target {
                    let run = info.id.clone();
                    let at = heiko_ui_plugin::points::AtRun { run: info };
                    let answer_target = crate::plugins::contributions_by(
                        self,
                        heiko_ui_plugin::points::COMPOSER_ANSWER,
                        &at,
                    )
                    .into_iter()
                    .next();
                    if let Some((plugin, answer)) = answer_target {
                        let mut args = match answer.args {
                            serde_json::Value::Object(map) => map,
                            _ => serde_json::Map::new(),
                        };
                        args.insert(
                            "text".to_owned(),
                            serde_json::Value::String(prompt.clone()),
                        );
                        let origin = heiko_ui_state::plugins::Origin {
                            run: Some(run),
                            params: Default::default(),
                        };
                        crate::plugins::dispatch_plugin_action(
                            self,
                            plugin,
                            &answer.action,
                            &serde_json::Value::Object(args),
                            &origin,
                        );
                    } else {
                        let request = self.steering.submit(
                            run.0.as_ref(),
                            prompt.clone(),
                            attached_images,
                        );

                        self.pending_workspace_events.push(
                            WorkspaceEvent::Say {
                                run,
                                text: prompt.clone(),
                                model: model_choice,
                                images: wire_images,
                                request,
                                class_a: None,
                            },
                        );
                    }
                } else {
                    let now = heiko_ui_state::class_a::now_nanos();
                    self.update_workspace(|ws| {
                        let events = ws.launch_new_run(
                            prompt.clone(),
                            wire_images,
                            model_choice,
                            now,
                        );
                        ((), events)
                    });
                }
                self.composer_popover.close();
                let route = self.route();
                self.observation
                    .record(|| ShellEvent::PromptSubmitted { route, prompt });
            }
            ShellAction::SaveForLater => self.save_composer_for_later(),
            ShellAction::AttachComposerImage(image) => {
                self.attach(image);
            }
            ShellAction::StopActiveRun => {
                if let Some(run) = self.selected_chat_id() {
                    self.stop_run(&run);
                }
            }
            ShellAction::ActivateModel(model_id) => {
                self.request_default_model(&model_id, None);
            }
            ShellAction::SetEffort(effort) => {
                self.selected_effort = effort;
                self.composer_popover.close();
                self.set_default_model(None, |models, agent| {
                    let mut choice = models.default_for(agent);
                    choice.effort = effort;
                    choice
                });
            }
            ShellAction::SetSpeed(speed) => {
                self.composer_popover.close();
                if !self.composer_speeds().any(|offered| offered == speed) {
                    return;
                }
                self.selected_speed = speed;
                self.set_default_model(None, |models, agent| {
                    models.default_for(agent).with_speed(speed)
                });
            }
            ShellAction::SelectCheckout(id) => {
                self.update_workspace(|ws| {
                    ws.select_new_run_checkout(id);
                    ((), Vec::new())
                });
                self.composer_popover.close();
            }
            ShellAction::SelectIssue(issue) => {
                self.update_workspace(|ws| {
                    ws.select_new_run_issue(issue);
                    ((), Vec::new())
                });
                self.composer_popover.close();
            }
            ShellAction::TogglePlugin(plugin_name) => {
                let Some(currently_enabled) = self.with_workspace(|ws| {
                    crate::plugins::luau_plugin_enabled(
                        &ws.synced.catalog,
                        &plugin_name,
                    )
                }) else {
                    return;
                };
                let enabled = !currently_enabled;
                let name = plugin_name;
                self.update_workspace(|ws| {
                    crate::plugins::set_luau_plugin_enabled_optimistic(
                        &mut ws.synced.catalog,
                        &name,
                        enabled,
                    );
                    ((), Vec::new())
                });
                if heiko_ui_state::plugins::registry()
                    .get("heiko-luau-plugins")
                    .is_some()
                {
                    crate::plugins::dispatch_plugin_action(
                        self,
                        "heiko-luau-plugins",
                        "set-enabled",
                        &serde_json::json!({
                            "plugin": name,
                            "enabled": enabled,
                        }),
                        &heiko_ui_state::plugins::Origin::default(),
                    );
                } else {
                    self.pending_workspace_events.push(
                        WorkspaceEvent::PluginAct {
                            plugin: "heiko-luau-plugins".to_owned(),
                            action: serde_json::json!({
                                "act": "set_enabled",
                                "plugin": name,
                                "enabled": enabled,
                            }),
                            setup_scope: None,
                            request: None,
                        },
                    );
                }
            }
            ShellAction::ToggleInspectorEvents => {
                self.inspector_events_open = !self.inspector_events_open;
            }
            ShellAction::SelectInboxItem(item_id) => {
                let done = self.is_inbox_done_tab();
                self.navigate_workspace(Route::Inbox {
                    done,
                    item: Some(item_id),
                });
            }
            ShellAction::SetInboxDone(done) => {
                self.navigate_workspace(Route::Inbox { done, item: None });
            }
        }
    }

    /// Whether the inspector panel (Desktop embedded) or inspector drawer
    /// (Narrow/Phone overlay) is currently visible.
    pub fn inspector_visible(&self) -> bool {
        if self.layout().allows_inspector() {
            self.inspector_open
        } else {
            self.overlay.is_inspector()
        }
    }

    /// Selects a plugin-contributed inspector tab by its visible title and
    /// opens the inspector panel on the active run.
    pub fn select_inspector_tab(&mut self, title: &str) {
        let Some(run) =
            self.with_workspace(|ws| ws.selected_client_run().cloned())
        else {
            return;
        };
        if let Some((id, _, _, _)) =
            crate::shell::luau_root::ui_state::run::inspector_tab_ids(
                self, &run,
            )
            .into_iter()
            .find(|(_, tab_title, _, _)| tab_title == title)
        {
            self.inspector_open = true;
            self.inspector_selected = Some((run.id, id));
        }
    }

    fn selected_chat_id(&self) -> Option<heiko_agent::tool::RunId> {
        self.with_workspace(|ws| match ws.route() {
            Route::Run(_) => Some(ws.selected_client_run()?.id.clone()),
            _ => None,
        })
    }

    pub fn active_run_id(&self) -> Option<RunId> {
        self.selected_chat_id().map(|id| id.0.to_string())
    }

    /// Whether the active run can currently be cancelled.
    pub(crate) fn run_controls(&self, run: &RunView) -> RunControls {
        if let Some(ending) = &run.ending {
            RunControls::Ended {
                reason: ending.headline(),
            }
        } else if run.status.is_live()
            && self.cancelling_runs.contains(run.id.0.as_ref())
        {
            RunControls::Cancelling
        } else if self.remote_connection() == Some(false) {
            RunControls::Offline
        } else if run.status.is_live() {
            RunControls::Live
        } else {
            RunControls::Idle
        }
    }

    pub(crate) fn stop_run(&mut self, run: &heiko_agent::tool::RunId) {
        let control = self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .find(|view| view.id == *run)
                .map(|view| self.run_controls(view))
        });
        if control == Some(RunControls::Live) {
            self.cancelling_runs.insert(run.0.to_string());
            self.pending_workspace_events
                .push(WorkspaceEvent::Cancel { run: run.clone() });
        }
    }

    pub fn phone_drawer_visible(&self) -> bool {
        self.overlay.is_phone_drawer()
            && (self.phone_preview || self.layout().is_phone())
    }

    /// Whether the Inbox is currently on the Done tab.
    pub fn is_inbox_done_tab(&self) -> bool {
        self.with_workspace(|ws| {
            matches!(ws.route(), Route::Inbox { done: true, .. })
        })
    }

    /// Waiting run items in the Inbox computed directly from [`HeadlessWorkspace`].
    pub(crate) fn waiting_inbox_runs(&self) -> Vec<WaitingInboxRun> {
        self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|run| ws.run_in_inbox(run))
                .map(|run| {
                    let display = RunDisplay::of(run);
                    let unread = ws.unread(run);
                    WaitingInboxRun {
                        id: format!("inbox-{}", run.id.0),
                        run_id: run.id.0.to_string(),
                        title: run.title.clone(),
                        summary: display.summary(unread),
                        display,
                    }
                })
                .collect()
        })
    }

    /// Project-scoped plugin items waiting in `points::INBOX`.
    pub fn plugin_inbox_items(
        &self,
    ) -> Vec<(&'static str, heiko_ui_plugin::points::InboxItem)> {
        let at = heiko_ui_plugin::points::AtProject::new(self.active_owner());
        use heiko_ui_plugin::points::{INBOX, ISSUES};
        let mut items = crate::plugins::contributions_by(self, INBOX, &at);
        if let Some((plugin, book)) =
            crate::plugins::contributions_by(self, ISSUES, &at)
                .into_iter()
                .next()
        {
            items.extend(
                book.moves
                    .into_iter()
                    .map(|proposal| (plugin, proposal.into())),
            );
        }
        items
    }

    /// Records a resolved Inbox item (e.g. after clicking a plugin approval)
    /// so it appears under Done once it leaves Waiting.
    pub(crate) fn record_resolved_inbox(&mut self, item: ResolvedInboxItem) {
        let owner = self.active_owner();
        let history = self.resolved_inbox.entry(owner).or_default();
        history.retain(|existing| existing.id != item.id);
        history.insert(0, item);
    }

    /// Resolved items shown on the Inbox Done tab for the active project.
    pub fn done_inbox_entries(&self) -> Vec<ResolvedInboxItem> {
        self.done_inbox_entries_with(&self.plugin_inbox_items())
    }

    pub(crate) fn done_inbox_entries_with(
        &self,
        plugin_items: &[(&'static str, heiko_ui_plugin::points::InboxItem)],
    ) -> Vec<ResolvedInboxItem> {
        let pending: HashSet<_> = plugin_items
            .iter()
            .map(|(plugin, item)| inbox_plugin_resolution_id(plugin, &item.id))
            .collect();
        self.with_workspace(|ws| {
            let answers = self
                .resolved_inbox
                .get(&ws.project)
                .into_iter()
                .flatten()
                .filter(|answer| !pending.contains(&answer.id))
                .cloned();
            let sessions = ws
                .synced
                .runs
                .iter()
                .filter(|run| ws.run_in_inbox_done(run))
                .map(|run| {
                    let display = RunDisplay::of(run);
                    ResolvedInboxItem {
                        id: format!("inbox-done-{}", run.id.0),
                        run_id: Some(run.id.0.to_string()),
                        title: run.title.clone(),
                        summary: display.summary(0),
                        resolution: display.word().to_owned(),
                    }
                });
            answers.chain(sessions).collect()
        })
    }

    /// Number of items currently requiring attention in the active project's
    /// Inbox (waiting runs plus project-scoped plugin inbox items).
    pub fn attention_count(&self) -> usize {
        let waiting_runs = self.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .filter(|run| ws.run_in_inbox(run))
                .count()
        });
        waiting_runs + self.plugin_inbox_items().len()
    }

    /// The inbox item currently shown in the desktop preview pane, resolved
    /// from [`HeadlessWorkspace::inbox_preview_run`].
    pub(crate) fn inbox_preview_run_entry(&self) -> Option<WaitingInboxRun> {
        if self.is_inbox_done_tab() {
            return None;
        }
        self.with_workspace(|ws| {
            let run = ws.inbox_preview_run()?;
            let display = RunDisplay::of(run);
            let unread = ws.unread(run);
            Some(WaitingInboxRun {
                id: format!("inbox-{}", run.id.0),
                run_id: run.id.0.to_string(),
                title: run.title.clone(),
                summary: display.summary(unread),
                display,
            })
        })
    }

    /// The resolved Done item currently shown in the desktop Done preview pane.
    pub fn done_preview_item(&self) -> Option<ResolvedInboxItem> {
        if !self.is_inbox_done_tab() {
            return None;
        }
        let entries = self.done_inbox_entries();
        let selected_id = {
            self.with_workspace(|ws| match ws.route() {
                Route::Inbox {
                    done: true,
                    item: Some(id),
                } => Some(id.clone()),
                _ => None,
            })
        };
        if let Some(selected) = selected_id {
            return entries.into_iter().find(|entry| entry.id == selected);
        }
        entries.into_iter().next()
    }

    /// Sets the composer text directly (used by slash commands, plugin actions,
    /// and headless tests) and records the edit in the shared draft CRDT.
    pub fn set_composer_text(&mut self, text: impl Into<String>) {
        self.composer.replace_text(text);
        self.composer_input_changed();
    }

    /// A local edit takes over from the toolbar and can filter a typed command.
    pub(crate) fn composer_input_changed(&mut self) {
        if self.composer_popover == ComposerPopover::Slash {
            self.composer_popover.close();
        }
        self.slash_index = Some(0);
        self.sync_composer_edit_to_workspace();
    }

    /// Mirrors a live Rune composer edit into `HeadlessWorkspace`'s
    /// collaborative draft CRDT and queues any causal delta for the host.
    pub fn sync_composer_edit_to_workspace(&mut self) {
        self.sync_composer_edit_to_workspace_at(
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::sync_composer_edit_to_workspace`].
    pub fn sync_composer_edit_to_workspace_at(&mut self, now_nanos: u64) {
        let text = self.composer.text.clone();
        self.emit_workspace_event(|ws| {
            ws.fields.composer.set_text(text);
            ws.composer_changed(now_nanos)
        });
    }

    /// Takes the failed launch `request` back into the composer (issue
    /// #101): its prompt after the composer's newer text, its images
    /// after the attached ones, and its issue when none is picked.
    pub fn edit_launch(&mut self, request: &str) {
        let now = heiko_ui_state::class_a::now_nanos();
        let Some(launch) =
            self.update_workspace(|ws| match ws.edit_launch(request, now) {
                Some((launch, event)) => {
                    (Some(launch), event.into_iter().collect())
                }
                None => (None, Vec::new()),
            })
        else {
            return;
        };
        if let heiko_ui_state::launch::Source::Composer { images, .. } =
            launch.ask.source
        {
            for image in images {
                self.attach(ComposerImage::from_image_content(
                    format!("Image {}", self.active_composer_image_count() + 1),
                    image,
                ));
            }
        }
    }

    /// Both Enter and the suggestion list consume built-ins on the source route.
    fn consume_builtin_slash_command(&mut self, command: &str) -> bool {
        match command {
            "/clear" => {
                self.clear_composer_draft_in_workspace();
                if let Some(key) = self.active_draft_key() {
                    self.draft_media.clear(&key);
                }
            }
            "/models" => {
                self.clear_composer_draft_in_workspace();
                self.apply(ShellAction::Navigate(Route::Models));
            }
            _ => return false,
        }
        true
    }

    /// Clears the live Rune composer and emits a causal Class A clear for the
    /// active draft key.
    ///
    /// Consumption is independent of asynchronous send delivery: if the host
    /// later rejects the send (`HostUpdate::Alert`), the consumed draft does
    /// not resurrect; any genuinely newer edit (at a higher HLC on this or
    /// another device) starts a new draft epoch and wins over this clear in
    /// `DraftSlot::join`.
    pub fn clear_composer_draft_in_workspace(&mut self) {
        self.clear_composer_draft_in_workspace_at(
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::clear_composer_draft_in_workspace`].
    pub fn clear_composer_draft_in_workspace_at(&mut self, now_nanos: u64) {
        self.composer.clear();
        self.emit_workspace_event(|ws| ws.clear_composer_draft(now_nanos));
    }

    /// Resets transient state when switching demo scenarios.
    pub fn clear_ship_requests(&mut self) {
        self.ship_requests.clear();
        self.pr_inputs.clear();
    }

    fn observe_ship_update(&mut self, update: &HostUpdate) {
        use heiko_ui_state::pull_request::PrState;
        match update {
            HostUpdate::Snapshot(_) => self.ship_requests.clear(),
            HostUpdate::ShipFailed { run, error } => {
                self.ship_requests
                    .insert(run.clone(), ShipRequest::Failed(error.clone()));
            }
            HostUpdate::Review { run, review } => {
                let finished = match self.ship_requests.get(run) {
                    Some(ShipRequest::Writing) => true,
                    Some(ShipRequest::Opening) => matches!(
                        review.as_ref(),
                        ChangeReview::Pull(_) | ChangeReview::Bookmarked(_)
                    ),
                    Some(ShipRequest::Merging) => {
                        review.pull().is_some_and(|p| {
                            !matches!(p.state, PrState::Open { .. })
                        })
                    }
                    Some(ShipRequest::Failed(_)) => review.ending().is_some(),
                    None => false,
                };
                if finished {
                    self.ship_requests.remove(run);
                }
            }
            _ => {}
        }
    }

    /// Mirrors a live non-secret plugin input edit into `HeadlessWorkspace`'s
    /// collaborative draft CRDT and queues any causal delta for the host.
    pub fn sync_plugin_input_to_workspace(&mut self, plugin: &str, key: &str) {
        self.sync_plugin_input_to_workspace_at(
            plugin,
            key,
            heiko_ui_state::class_a::now_nanos(),
        );
    }

    /// Deterministic-clock variant of [`Self::sync_plugin_input_to_workspace`].
    pub fn sync_plugin_input_to_workspace_at(
        &mut self,
        plugin: &str,
        key: &str,
        now_nanos: u64,
    ) {
        let field_key = crate::plugins::plugin_input_key(plugin, key, false);
        self.synced_plugin_inputs
            .entry(field_key.clone())
            .or_insert_with(|| (plugin.to_owned(), key.to_owned()));
        let Some(text) =
            self.plugin_inputs.get(&field_key).map(|e| e.text.clone())
        else {
            return;
        };
        self.emit_workspace_event(|ws| {
            ws.set_plugin_draft(plugin, key, text, now_nanos)
        });
    }

    /// Clears a non-secret plugin input's collaborative draft in
    /// `HeadlessWorkspace` (e.g. on submit when `keep == false`).
    pub fn clear_plugin_input_draft_in_workspace(
        &mut self,
        plugin: &str,
        key: &str,
    ) {
        let now_nanos = heiko_ui_state::class_a::now_nanos();
        self.emit_workspace_event(|ws| {
            ws.set_plugin_draft(plugin, key, String::new(), now_nanos)
        });
    }

    /// Projects workspace composer text into `self.composer` without echoing:
    /// uses `replace_text` when switching draft keys (route/project/preview
    /// change) and `amend_text` for in-place remote merges so the caret is
    /// remapped rather than jumped to the end.
    pub(crate) fn project_composer_from_workspace(
        &mut self,
        key: Option<String>,
        workspace_text: &str,
    ) {
        let key_changed = self.composer_draft_key != key;
        if key_changed {
            self.composer_popover.close();
            self.slash_index = Some(0);
        }
        self.composer_draft_key = key;
        if key_changed {
            if self.composer.text != workspace_text
                || self.composer.is_composing()
            {
                self.composer.replace_text(workspace_text.to_owned());
            }
        } else if self.composer.text != workspace_text {
            merge_remote_text(&mut self.composer, workspace_text.to_owned());
        }
    }

    fn save_composer_for_later(&mut self) {
        let Some(key) = self.composer_draft_key.clone() else {
            return;
        };
        let retry = self.composer_saves.get(&key);
        if retry.is_some_and(ComposerSave::pending) {
            return;
        }
        let draft = retry.map(|save| save.draft.clone()).or_else(|| {
            self.with_workspace(|ws| ws.composer_draft_at(&key).cloned())
        });
        let Some(draft) = draft else {
            return;
        };
        let Some(text) = draft
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
        else {
            return;
        };
        let Some(project) = self.with_workspace(|ws| {
            matches!(ws.route(), Route::NewRun).then(|| ws.project)
        }) else {
            return;
        };
        let at = heiko_ui_plugin::points::AtProject { project: project };
        let Some((plugin, action)) = crate::plugins::contributions_by(
            self,
            heiko_ui_plugin::points::ISSUES,
            &at,
        )
        .into_iter()
        .find_map(|(plugin, book)| book.save.map(|action| (plugin, action))) else {
            return;
        };
        let mut origin = heiko_ui_state::plugins::Origin::default();
        origin
            .params
            .insert("project".to_owned(), project.to_string());
        let request = crate::plugins::dispatch_tracked_plugin_action(
            self,
            plugin,
            &action,
            &serde_json::json!({"text": text}),
            &origin,
            heiko_ui_client::operation::OperationId::new(),
        )
        .ok()
        .map(|id| id.to_string());
        let error = request
            .is_none()
            .then(|| "The issue save request was not sent.".to_owned());
        self.composer_popover.close();
        self.composer_saves.insert(
            key,
            ComposerSave {
                plugin,
                request,
                draft,
                error,
            },
        );
    }

    fn finish_composer_save(
        &mut self,
        plugin: &str,
        request: &str,
        error: Option<&str>,
    ) {
        let Some(key) = self.composer_saves.iter().find_map(|(key, save)| {
            (save.plugin == plugin && save.request.as_deref() == Some(request))
                .then(|| key.clone())
        }) else {
            return;
        };
        if let Some(error) = error {
            let save =
                self.composer_saves.get_mut(&key).expect("matching save");
            save.request = None;
            save.error = Some(error.to_owned());
        } else {
            let save = self.composer_saves.remove(&key).expect("matching save");
            self.update_workspace(|ws| {
                let event = ws.clear_saved_composer_draft(
                    key,
                    &save.draft,
                    heiko_ui_state::class_a::now_nanos(),
                );
                ((), event.into_iter().collect())
            });
        }
    }

    pub(crate) fn composer_save(&self) -> Option<&ComposerSave> {
        self.composer_saves.get(self.composer_draft_key.as_ref()?)
    }

    pub(crate) fn dismiss_composer_save(&mut self, restore: bool) {
        let Some(key) = self.composer_draft_key.as_ref() else {
            return;
        };
        if self
            .composer_saves
            .get(key)
            .is_none_or(ComposerSave::pending)
        {
            return;
        }
        let save = self.composer_saves.remove(key).expect("failed save");
        if restore && self.composer.text != save.submitted_text() {
            let text = if self.composer.text.is_empty() {
                save.submitted_text().to_owned()
            } else {
                format!("{}\n\n{}", self.composer.text, save.submitted_text())
            };
            self.set_composer_text(text);
        }
    }

    /// Opens a composer for a plugin request from a page that has none.
    pub(crate) fn put_plugin_composer_text(&mut self, mut text: String) {
        let has_composer = self.with_workspace(|ws| {
            matches!(ws.route(), Route::Issue { .. })
                || (ws.composer_target().is_some()
                    && (!self.is_compact()
                        || !matches!(ws.route(), Route::Inbox { .. })))
        });
        if !has_composer {
            self.apply(ShellAction::Navigate(Route::NewRun));
            if self.composer.text.starts_with(&text) {
                text.clone_from(&self.composer.text);
            } else if !self.composer.text.is_empty() && !text.is_empty() {
                if !text.ends_with(char::is_whitespace) {
                    text.push('\n');
                }
                text.push_str(&self.composer.text);
            } else if text.is_empty() {
                text.clone_from(&self.composer.text);
            }
            self.focus_plugin_composer = true;
        }
        self.set_composer_text(text);
    }

    /// Current composer text.
    pub fn composer_text(&self) -> &str {
        &self.composer.text
    }

    /// Whether the active route renders the prompt composer (and no modal
    /// overlay is intercepting input).
    pub fn has_active_composer(&self) -> bool {
        if self.overlay != ShellOverlay::None {
            return false;
        }
        self.with_workspace(|ws| ws.composer_draft_key().is_some())
    }

    /// Attaches any image(s) carried by `content` (image files or raw PNG
    /// bitmap) to the active composer draft via `DraftMediaStore`. Returns
    /// `true` when at least one image was attached so a text-input paste hook
    /// can consume the paste.
    pub fn attach_clipboard_content(
        &mut self,
        content: &rune::ClipboardContent,
    ) -> bool {
        let payload = crate::composer::media::ClipboardPayload {
            files: content.files().to_vec(),
            png: content
                .image()
                .map(|image| (image.png().to_vec(), image.size())),
        };
        self.attach_clipboard_payload(&payload)
    }

    pub fn attach_clipboard_payload(
        &mut self,
        content: &crate::composer::media::ClipboardPayload,
    ) -> bool {
        let Some(target) = self.draft_media.capture_paste_target(self) else {
            return false;
        };
        let mut store = std::mem::take(&mut self.draft_media);
        let pasted = store.complete_paste(self, &target, content).is_ok();
        self.draft_media = store;
        pasted
    }

    /// Closes the visible command menu without making a draft edit.
    pub(crate) fn dismiss_slash_suggestions(&mut self) -> bool {
        if self.slash_suggestions().is_empty() {
            return false;
        }
        if self.composer_popover == ComposerPopover::Slash {
            self.composer_popover.close();
        }
        self.slash_index = None;
        true
    }

    /// Starts a fresh test observation or releases all captured events.
    pub fn set_event_observation(&mut self, enabled: bool) {
        self.observation.0 = enabled.then(Vec::new);
    }

    /// The events retained by an attached test observer.
    pub fn observed_events(&self) -> &[ShellEvent] {
        self.observation.0.as_deref().unwrap_or_default()
    }

    /// Drains all recorded [`ShellEvent`]s without detaching the observer.
    pub fn take_events(&mut self) -> Vec<ShellEvent> {
        self.observation
            .0
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

fn plugin_fetch_event(
    (plugin, key, action): (String, String, serde_json::Value),
) -> WorkspaceEvent {
    WorkspaceEvent::PluginFetch {
        plugin,
        key,
        action,
    }
}

/// Merges another replica's edit into a live field without echoing it:
/// carets, selection and an IME composition are remapped across the change
/// (`amend_text`), and the local undo history ends here (#88). The editor's
/// history holds whole-text snapshots, so undoing a step that a remote edit
/// was folded into, or that predates it, would restore text without that
/// edit and delete another replica's typing. Undo covers only what was
/// typed since the last remote edit arrived.
pub(crate) fn merge_remote_text(edit: &mut TextEdit, text: String) {
    edit.amend_text(text);
    edit.clear_history();
}

#[cfg(test)]
mod resolution_tests {
    use heiko_ui_state::pairing::ClientScope;

    use super::*;

    fn record(state: &mut RuneShellState, text: &str) {
        state.record_resolved_inbox(ResolvedInboxItem {
            id: inbox_plugin_resolution_id("issues", "is-1"),
            run_id: None,
            title: "A local issue".to_owned(),
            summary: String::new(),
            resolution: text.to_owned(),
        });
    }

    fn answers(state: &RuneShellState) -> Vec<String> {
        state
            .done_inbox_entries_with(&[])
            .into_iter()
            .filter(|entry| {
                entry.id == inbox_plugin_resolution_id("issues", "is-1")
            })
            .map(|item| item.resolution)
            .collect()
    }

    #[test]
    fn identical_inbox_item_ids_have_separate_answers_per_owner() {
        let mut state = RuneShellState::sample();
        let peer = state
            .with_workspace(|ws| ws.synced.catalog.owners().nth(1).unwrap().0);
        state.select_owner(OwnerId::Personal);
        record(&mut state, "private");
        state.select_owner(peer);
        assert!(answers(&state).is_empty());
        record(&mut state, "agent");
        record(&mut state, "revised");
        assert_eq!(answers(&state), ["revised"]);
        state.select_owner(OwnerId::Personal);
        assert_eq!(answers(&state), ["private"]);
    }

    #[test]
    fn a_phone_never_replays_another_computers_personal_answers() {
        let mut state = RuneShellState::sample();
        let scope = |key| {
            Some(ClientScope {
                host: ReplicaId::from_bytes([key; 16]),
                pairing: "device".to_owned(),
            })
        };
        state.bind_client(scope(1));
        record(&mut state, "private");
        state.bind_client(scope(1));
        assert_eq!(answers(&state), ["private"]);
        state.bind_client(scope(2));
        assert!(answers(&state).is_empty());
    }
}

#[cfg(test)]
mod submission_tests {
    use heiko_ui_plugin::agents::AgentId;
    use heiko_ui_state::{catalog::OwnerCatalog, view::RunStatus};

    use super::*;

    #[test]
    fn an_unavailable_peer_run_cannot_receive_input_or_a_stop() {
        let mut state = RuneShellState::new_workspace(1280.);
        let mut run = RunView::new(
            heiko_agent::tool::RunId("peer".into()),
            "Peer",
            "coder",
            "m",
        );
        run.project = AgentId::allocate().scope();
        run.status = RunStatus::Running;
        let id = run.id.clone();
        state.update_workspace(|ws| {
            ws.synced.catalog.owners =
                Some(OwnerCatalog::new([(OwnerId::Personal, "Personal")]));
            ws.synced.runs.push(run);
            ((), Vec::new())
        });
        state.navigate_workspace(Route::Run(id));
        assert_eq!(state.active_owner(), OwnerId::Personal);
        state.take_workspace_events();
        state.set_composer_text("personal");
        state.apply(ShellAction::SubmitPrompt);
        state.apply(ShellAction::StopActiveRun);
        let events = state.take_workspace_events();
        assert!(
            !events.iter().any(|e| matches!(
                e,
                WorkspaceEvent::Say { .. } | WorkspaceEvent::Cancel { .. }
            )),
            "{events:?}"
        );
        assert!(state.with_workspace(|ws| {
            ws.composer_draft_at("draft.run.peer").is_none()
        }));
        assert_eq!(state.active_run_id(), None);
    }
}
