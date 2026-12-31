//! Cross-platform Rune phone frontend for Heiko.
//!
//! Wires [`heiko_ui_state::remote::drive`] (`RemoteChannels`), QR pairing frame
//! decoding ([`crate::qr::pairing_code`]), and [`heiko_ui_rune`] over
//! [`heiko_ui_state::workspace::headless::HeadlessWorkspace`] at phone
//! geometry (`390×844`, [`ShellLayout::Phone`]) for mobile and desktop testing.
//!
//! Unlike `android.rs`, this module compiles and tests natively on desktop
//! Linux as well as Android/iOS.

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex, OnceLock, mpsc as std_mpsc};

#[cfg(test)]
use heiko_agent::tool::RunId as AgentRunId;
use heiko_remote::PairingCode;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_rune::{
    RuneShellState,
    ShellAction,
    ShellLayout,
    handle_key,
    view,
};
use heiko_ui_state::{
    class_a::now_nanos,
    pairing::{PairRequest, PairStep, PairingUpdate},
    phones::PhoneUp,
    remote::{
        Platform,
        RemoteChannels,
        RemoteEventsTx,
        RemoteHandle,
        RemoteOut,
        drive,
    },
    route::Route,
    workspace::{ReplicaOutcome, WorkspaceEvent},
};
use rune::{App, AppSpec, Tx, Waker};

use crate::qr::{Frame, pairing_code};

/// Standard phone viewport dimensions in logical pixels (`390×844`).
pub const PHONE_VIEWPORT: (f32, f32) = (390.0, 844.0);
const MIN_PHONE_SIZE: (f32, f32) = (320.0, 560.0);

struct PhoneRemote {
    events_tx: RemoteEventsTx,
    updates_rx: std_mpsc::Receiver<RemoteOut>,
    waker_slot: Arc<Mutex<Option<Waker>>>,
    handle: RemoteHandle,
}

/// Phone-side remote bridge state that drives a caller-owned
/// [`RuneShellState`] without owning a duplicate shell copy.
struct PhoneBridge {
    #[cfg(any(test, target_os = "android"))]
    notices: crate::notices::Connection,
    phone_name: String,
    paired_computer: Option<String>,
    connection_status: String,
    last_scanned_code: Option<String>,
    last_alert: Option<(String, String)>,
    pending_ups: Vec<PhoneUp>,
    remote: Option<PhoneRemote>,
}

impl PhoneBridge {
    fn new(phone_name: impl Into<String>) -> Self {
        Self {
            #[cfg(any(test, target_os = "android"))]
            notices: Default::default(),
            phone_name: phone_name.into(),
            paired_computer: None,
            connection_status: "Not paired".to_owned(),
            last_scanned_code: None,
            last_alert: None,
            pending_ups: Vec::new(),
            remote: None,
        }
    }

    fn attach(
        &mut self,
        shell: &mut RuneShellState,
        platform: Platform,
    ) -> std::io::Result<()> {
        let RemoteChannels {
            events_tx,
            mut updates_rx,
            handle,
            ..
        } = drive(platform)?;

        // Drain initial synchronous cold-start updates before handing
        // `updates_rx` to the background waker relay thread.
        #[cfg(target_os = "android")]
        let mut notices = crate::notices::Notices::default();
        let mut initial = Vec::new();
        while let Ok(out) = updates_rx.try_recv() {
            #[cfg(target_os = "android")]
            notices.deliver(&out);
            initial.push(out);
        }

        let (std_tx, std_rx) = std_mpsc::channel::<RemoteOut>();
        let waker_slot: Arc<Mutex<Option<Waker>>> = Arc::new(Mutex::new(None));
        let wake_ref = Arc::clone(&waker_slot);
        let _ = std::thread::Builder::new()
            .name("heiko-phone-wake".to_owned())
            .spawn(move || {
                while let Some(out) = updates_rx.blocking_recv() {
                    #[cfg(target_os = "android")]
                    notices.deliver(&out);
                    if std_tx.send(out).is_err() {
                        break;
                    }
                    if let Ok(slot) = wake_ref.lock()
                        && let Some(waker) = slot.as_ref()
                    {
                        waker();
                    }
                }
            });

        self.remote = Some(PhoneRemote {
            events_tx,
            updates_rx: std_rx,
            waker_slot,
            handle,
        });
        for out in initial {
            if shell.phone_client_root_ready()
                && matches!(out, RemoteOut::StartPairing(PairStep::Welcome))
            {
                continue;
            }
            self.apply_remote_out(shell, out);
        }
        self.poll(shell);
        Ok(())
    }

    fn attach_waker(&self, waker: Waker) {
        if let Some(remote) = &self.remote
            && let Ok(mut slot) = remote.waker_slot.lock()
        {
            waker();
            *slot = Some(waker);
        }
    }

    fn emit_ups(&mut self, ups: Vec<PhoneUp>) {
        if let Some(remote) = &self.remote {
            for up in ups {
                remote.events_tx.send_up(up);
            }
        } else {
            self.pending_ups.extend(ups);
        }
    }

    fn persist_replica(&self, shell: &RuneShellState) {
        if let Some(remote) = &self.remote {
            let replica = shell.phone_replica();
            remote.events_tx.save_replica(replica);
        }
    }

    fn poll(&mut self, shell: &mut RuneShellState) -> bool {
        self.poll_to(shell, RemoteEventsTx::send)
    }

    fn poll_to(
        &mut self,
        shell: &mut RuneShellState,
        send: impl FnMut(&RemoteEventsTx, WorkspaceEvent),
    ) -> bool {
        let mut drained = Vec::new();
        if let Some(remote) = &mut self.remote {
            while let Ok(out) = remote.updates_rx.try_recv() {
                drained.push(out);
            }
        }
        let mut changed = false;
        for out in drained {
            if self.apply_remote_out(shell, out) {
                changed = true;
            }
        }
        // A cold-start tap must wait for a catalog from the live pairing.
        #[cfg(target_os = "android")]
        if self.notices.live().is_some()
            && let Ok(Some(tap)) = crate::android::take_opened()
        {
            changed |= self.notices.open(shell, &tap);
        }
        if self.forward_events(shell, send) {
            changed = true;
        }
        changed
    }

    fn apply_remote_out(
        &mut self,
        shell: &mut RuneShellState,
        out: RemoteOut,
    ) -> bool {
        #[cfg(any(test, target_os = "android"))]
        self.notices.update(&out);
        self.reduce_remote_out(shell, out)
    }

    fn reduce_remote_out(
        &mut self,
        shell: &mut RuneShellState,
        out: RemoteOut,
    ) -> bool {
        let now = now_nanos();
        if let RemoteOut::Host(update) = &out {
            // The shell's projection of a host update (pictures, plugin
            // replies, onboarding) wraps the same `HeadlessWorkspace::apply`.
            shell.apply_host_update(update, now);
            return true;
        }
        let applied = shell.update_workspace(|ws| {
            let mut applied = ws.apply_remote(out, now);
            let events = std::mem::take(&mut applied.events);
            (applied, events)
        });
        if applied.persist_replica {
            self.persist_replica(shell);
        }
        let any_ups = !applied.ups.is_empty();
        self.emit_ups(applied.ups);
        match applied.outcome {
            ReplicaOutcome::Reset => {
                shell.reset_phone_projection();
                let mut clean = Self::new(std::mem::take(&mut self.phone_name));
                clean.remote = self.remote.take();
                *self = clean;
                true
            }
            ReplicaOutcome::Applied => true,
            ReplicaOutcome::Unchanged
            | ReplicaOutcome::Stale
            | ReplicaOutcome::Rejected => any_ups,
            ReplicaOutcome::Frontend(out) => {
                self.apply_frontend_out(shell, *out)
            }
        }
    }

    /// What of the remote driver only the phone's frontend shows.
    fn apply_frontend_out(
        &mut self,
        shell: &mut RuneShellState,
        out: RemoteOut,
    ) -> bool {
        match out {
            RemoteOut::PhoneName(name) => {
                self.phone_name = name;
            }
            RemoteOut::StartPairing(step) => {
                shell.set_remote_connection(false);
                shell.navigate_workspace(Route::Pair(step));
                self.connection_status = "Pairing required".to_owned();
            }
            RemoteOut::Pairing(update) => {
                self.apply_pairing_update(shell, update);
            }
            RemoteOut::NavigateBack => {
                let was_scan = shell.with_workspace(|ws| {
                    matches!(ws.route(), Route::Pair(PairStep::Scan))
                });
                shell.apply(ShellAction::GoBack);
                if was_scan
                    && shell.with_workspace(|ws| {
                        !matches!(ws.route(), Route::Pair(PairStep::Welcome))
                    })
                {
                    shell.navigate_workspace(Route::Pair(PairStep::Welcome));
                }
            }
            RemoteOut::Alert { title, message } => {
                self.last_alert = Some((title, message));
            }
            RemoteOut::Unconfirmed { plugin, request } => {
                use heiko_ui_plugin::client_surface::{
                    ActionResult,
                    submission::Resolution,
                };
                shell.complete_action(&ActionResult {
                    plugin: &plugin,
                    request,
                    outcome: Resolution::Unconfirmed,
                });
            }
            RemoteOut::ClientScopeChanged(scope) => {
                shell.bind_client(scope);
            }
            _ => return false,
        }
        true
    }

    fn apply_pairing_update(
        &mut self,
        shell: &mut RuneShellState,
        update: PairingUpdate,
    ) {
        match &update {
            PairingUpdate::Progress(progress) => {
                self.connection_status = format!("{progress:?}");
            }
            PairingUpdate::Reaching { address } => {
                shell.set_remote_connection(false);
                self.connection_status = format!("Reaching {address}");
            }
            PairingUpdate::Paired(computer)
            | PairingUpdate::Connected(computer) => {
                shell.set_remote_connection(true);
                self.paired_computer = Some(computer.name.clone());
                self.connection_status =
                    format!("Connected to {}", computer.name);
            }
            PairingUpdate::Unreachable { computer, tries } => {
                shell.set_remote_connection(false);
                self.paired_computer = Some(computer.name.clone());
                self.connection_status =
                    format!("Unreachable: {} (attempt {tries})", computer.name);
            }
            PairingUpdate::Rejected {
                computer, reason, ..
            } => {
                shell.set_remote_connection(false);
                self.paired_computer = Some(computer.name.clone());
                self.connection_status = format!("Rejected: {reason}");
            }
            PairingUpdate::Unsent(waiting) => {
                let count = waiting.len();
                if count > 0 {
                    self.connection_status = format!("{count} unsent");
                }
            }
        }
        let was_pairing = matches!(shell.route(), Route::Pair(_));
        let connected = matches!(
            update,
            PairingUpdate::Paired(_) | PairingUpdate::Connected(_)
        );
        // The shared reducer already recorded `update` in the workspace
        // (`HeadlessWorkspace::apply_pairing`); this is the phone's own view.
        if connected && was_pairing {
            let route = shell.with_workspace(|ws| Route::default_for(ws.owner));
            shell.navigate_workspace(route);
        }
    }

    fn stop(&mut self) {
        if let Some(remote) = self.remote.take() {
            remote.handle.stop();
        }
    }

    fn forward_events(
        &mut self,
        shell: &mut RuneShellState,
        mut send: impl FnMut(&RemoteEventsTx, WorkspaceEvent),
    ) -> bool {
        let Some(remote) = &self.remote else {
            return false;
        };
        let ws_events = shell.take_workspace_events();
        let mut forwarded = false;
        for ev in ws_events {
            send(&remote.events_tx, ev);
            forwarded = true;
        }
        forwarded
    }
}

impl Drop for PhoneBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Cross-platform Rune phone shell state bridging a `HeadlessWorkspace`-backed
/// [`RuneShellState`], [`RemoteChannels`], and QR pairing frame decoding.
pub struct PhoneRuneState {
    pub shell: RuneShellState,
    bridge: PhoneBridge,
}

impl PhoneRuneState {
    /// Creates an unconnected, `HeadlessWorkspace`-backed phone state sized at
    /// [`PHONE_VIEWPORT`].
    pub fn new(phone_name: impl Into<String>) -> Self {
        heiko_ui_state::plugins::install_if_unset(heiko_plugins::plugins);
        let mut shell = RuneShellState::new_workspace(PHONE_VIEWPORT.0);
        shell.use_remote_shell();
        shell.window_size = PHONE_VIEWPORT;
        shell.apply(ShellAction::Resize(PHONE_VIEWPORT.0));
        shell.take_workspace_events();
        Self {
            shell,
            bridge: PhoneBridge::new(phone_name),
        }
    }

    /// Boots a phone state with the compile-time embedded
    /// `client/default/src/*.luau` root (no `.bundle` or `.sha256` required).
    pub fn new_with_embedded_client(phone_name: impl Into<String>) -> Self {
        let mut state = Self::new(phone_name);
        state.shell.start_embedded_phone_client_root();
        state
    }

    /// Creates a sample phone state at [`PHONE_VIEWPORT`] for previews and tests.
    pub fn sample() -> Self {
        let mut shell = RuneShellState::sample();
        shell.use_remote_shell();
        shell.set_local_repo_folders_available(false);
        shell.apply(ShellAction::Resize(PHONE_VIEWPORT.0));
        shell.take_workspace_events();
        let mut bridge = PhoneBridge::new("Heiko Phone");
        bridge.paired_computer = Some("sample-host".to_owned());
        bridge.connection_status = "Connected".to_owned();
        Self { shell, bridge }
    }

    /// Starts [`heiko_ui_state::remote::drive`] for `platform`, attaches its
    /// [`RemoteChannels`], and drains initial cold-start updates.
    pub fn connect(platform: Platform) -> std::io::Result<Self> {
        let mut state = Self::new(platform.name.clone());
        state.bridge.attach(&mut state.shell, platform)?;
        Ok(state)
    }

    /// Connects to `platform` and boots directly from the compile-time embedded
    /// `client/default/src/*.luau` root (no `.bundle` or `.sha256` required).
    pub fn connect_with_embedded_client(
        platform: Platform,
    ) -> std::io::Result<Self> {
        let mut state = Self::new_with_embedded_client(platform.name.clone());
        state.bridge.attach(&mut state.shell, platform)?;
        Ok(state)
    }

    /// Attaches a Rune [`Waker`] so incoming [`RemoteOut`] updates immediately
    /// wake the UI loop (critical on Android's on-demand `RuneView`).
    pub fn attach_waker(&self, waker: Waker) {
        self.bridge.attach_waker(waker);
    }

    /// Whether a live [`RemoteChannels`] driver is attached.
    pub fn is_connected(&self) -> bool {
        self.bridge.remote.is_some()
    }

    /// Active responsive layout tier (always [`ShellLayout::Phone`] at `390×844`).
    pub fn layout(&self) -> ShellLayout {
        self.shell.layout()
    }

    pub fn phone_name(&self) -> &str {
        &self.bridge.phone_name
    }

    pub fn paired_computer(&self) -> Option<&str> {
        self.bridge.paired_computer.as_deref()
    }

    pub fn connection_status(&self) -> &str {
        &self.bridge.connection_status
    }

    pub fn last_scanned_code(&self) -> Option<&str> {
        self.bridge.last_scanned_code.as_deref()
    }

    pub fn last_alert(&self) -> Option<(&str, &str)> {
        self.bridge
            .last_alert
            .as_ref()
            .map(|(title, message)| (title.as_str(), message.as_str()))
    }

    /// Decodes a camera luminance [`Frame`] using [`crate::qr::pairing_code`].
    ///
    /// When a valid Heiko pairing QR code is found, records it in
    /// [`Self::last_scanned_code`] and submits a pairing request to the
    /// attached remote driver (if any).
    pub fn scan_frame(&mut self, frame: Frame<'_>) -> Option<String> {
        let code_text = pairing_code(frame)?;
        self.bridge.last_scanned_code = Some(code_text.clone());
        if let Ok(parsed) = code_text.parse::<PairingCode>() {
            self.bridge.connection_status =
                format!("Pairing with {}", parsed.host);
            self.request_pair(PairRequest::Typed {
                address: parsed.address,
                secret: parsed.secret,
            });
        }
        Some(code_text)
    }

    /// Sends a [`PairRequest`] to the attached remote driver, if connected.
    pub fn request_pair(&self, request: PairRequest) {
        if let Some(remote) = &self.bridge.remote {
            remote.events_tx.pair(request);
        }
    }

    /// Forgets the currently paired computer on the attached remote driver,
    /// deleting credentials and persisted replica state.
    pub fn forget(&self) {
        if let Some(remote) = &self.bridge.remote {
            remote.events_tx.forget();
        }
    }

    /// Drains any outbound anti-entropy [`PhoneUp`] requests produced while
    /// unconnected (when connected, [`Self::apply_remote_out`] forwards them
    /// immediately to the attached [`RemoteEventsTx`]).
    pub fn take_pending_ups(&mut self) -> Vec<PhoneUp> {
        std::mem::take(&mut self.bridge.pending_ups)
    }

    /// Drains all pending [`RemoteOut`] updates from `RemoteChannels::updates_rx`
    /// and forwards queued [`WorkspaceEvent`]s to
    /// `RemoteChannels::events_tx`.
    ///
    /// Returns `true` when any update mutated the state.
    pub fn poll(&mut self) -> bool {
        self.bridge.poll(&mut self.shell)
    }

    #[cfg(test)]
    fn poll_to(
        &mut self,
        send: impl FnMut(&RemoteEventsTx, WorkspaceEvent),
    ) -> bool {
        self.bridge.poll_to(&mut self.shell, send)
    }

    /// Applies one [`RemoteOut`] event from the remote driver to the
    /// `HeadlessWorkspace`-backed phone shell, through the shared replica
    /// reducer ([`heiko_ui_state::workspace::HeadlessWorkspace::apply_remote`]).
    pub fn apply_remote_out(&mut self, out: RemoteOut) -> bool {
        self.bridge.apply_remote_out(&mut self.shell, out)
    }

    /// Stops the attached remote driver and flushes pending CBOR persistence.
    pub fn stop(&mut self) {
        self.bridge.stop();
    }

    #[cfg(test)]
    fn forward_events(
        &mut self,
        send: impl FnMut(&RemoteEventsTx, WorkspaceEvent),
    ) -> bool {
        self.bridge.forward_events(&mut self.shell, send)
    }
}

static PHONE_BRIDGE: OnceLock<Mutex<Option<PhoneBridge>>> = OnceLock::new();

fn phone_bridge_slot() -> &'static Mutex<Option<PhoneBridge>> {
    PHONE_BRIDGE.get_or_init(|| Mutex::new(None))
}

fn setup_phone_bridge(_shell: &mut RuneShellState, waker: Waker) {
    if let Ok(slot) = phone_bridge_slot().lock()
        && let Some(bridge) = slot.as_ref()
    {
        bridge.attach_waker(waker);
    }
}

fn poll_phone_bridge(
    shell: &mut RuneShellState,
    _now: f64,
    tx: &mut Tx,
) -> bool {
    let mut changed = if let Ok(mut slot) = phone_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
    {
        bridge.poll(shell)
    } else {
        false
    };
    changed |= shell.poll_documents(tx);
    for text in shell.take_clipboard() {
        tx.copy(text);
        changed = true;
    }
    changed
}

fn shutdown_phone_bridge(_shell: &mut RuneShellState, _tx: &mut Tx) {
    if let Ok(mut slot) = phone_bridge_slot().lock()
        && let Some(mut bridge) = slot.take()
    {
        bridge.stop();
    }
}

fn init_phone_shell() -> RuneShellState {
    PhoneRuneState::sample().shell
}

/// Builds the Rune [`AppSpec`] for Heiko's phone interface at [`PHONE_VIEWPORT`]
/// (`390×844`, [`ShellLayout::Phone`]) with Heiko's embedded fonts registered.
pub fn phone_app_spec() -> AppSpec<RuneShellState> {
    with_heiko_fonts(AppSpec::<RuneShellState> {
        min_size: Some(MIN_PHONE_SIZE),
        scenes: &[
            ("issues", |s| {
                s.apply(ShellAction::Navigate(Route::board()));
            }),
            ("pairing", |s| {
                s.apply(ShellAction::Navigate(Route::Pair(PairStep::Welcome)));
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(Route::NewRun));
            }),
            ("drawer", |s| {
                s.apply(ShellAction::TogglePhoneDrawer);
            }),
        ],
        setup: Some(setup_phone_bridge),
        poll: Some(poll_phone_bridge),
        on_key: Some(handle_key),
        ..AppSpec::new("Heiko", PHONE_VIEWPORT, init_phone_shell, view)
    })
}

/// Builds the phone app booting directly from the compile-time embedded
/// `client/default/src/*.luau` root (no `.bundle` or `.sha256` required).
pub fn phone_app(platform: Platform) -> std::io::Result<App<RuneShellState>> {
    let PhoneRuneState { shell, bridge } =
        PhoneRuneState::connect_with_embedded_client(platform)?;
    #[cfg(target_os = "android")]
    if shell.phone_client_root_ready() {
        log::info!("heiko: phone client startup mode=luau source=embedded");
    } else {
        log::warn!(
            "heiko: phone client startup mode=recovery source=embedded reason={}",
            shell.phone_client_recovery_reason().unwrap_or("unknown")
        );
    }
    if let Ok(mut slot) = phone_bridge_slot().lock() {
        *slot = Some(bridge);
    }
    Ok(App::new(phone_app_spec())
        .init(move || shell)
        .on_quit(shutdown_phone_bridge))
}

#[cfg(test)]
fn with_phone_runner<T>(
    shell: &mut RuneShellState,
    f: impl FnOnce(&mut heiko_ui_rune::RuneScreenRunner) -> T,
) -> T {
    let mut runner = heiko_ui_rune::RuneScreenRunner::new(
        std::mem::take(shell),
        PHONE_VIEWPORT,
    );
    let output = f(&mut runner);
    std::mem::swap(shell, runner.state_mut());
    output
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heiko_crdt::WallNanos;
    use heiko_ui_kit_rune::assets::register_fonts;
    use heiko_ui_rune::RuneScreenRunner;
    use heiko_ui_state::{HostCommand, catalog::Catalog, update::HostUpdate};
    use rune::{Env, Runtime};

    use super::*;

    const SAMPLE_PAIRING_CODE: &str = "heiko-pair://100.84.12.7:7443?host=cfcosta-desk&fp=4f92d5185b9ee12467aaed3073b6f93c7fc205488bce115497da1d60a3e6296c&code=K7QM-2XPA";

    #[test]
    fn shell_observation_lifetime_phone_poll_drains_delivery_without_capturing_history()
     {
        let dir = tempfile::tempdir().unwrap();
        let mut phone = PhoneRuneState::connect(Platform {
            dir: dir.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "Observation fixture".into(),
        })
        .unwrap();
        phone.poll();
        for id in ["a", "b"] {
            phone.shell.apply_host_update(
                &HostUpdate::Run(Box::new(test_run(
                    id,
                    id,
                    "Synthetic output",
                ))),
                1,
            );
        }
        phone.poll();
        for step in 0..2048 {
            let id = if step % 2 == 0 { "b" } else { "a" };
            phone.shell.apply(ShellAction::Navigate(Route::run_id(id)));
            let prompt = match step {
                0 => Some("ordinary phone prompt"),
                1 => Some("/plan synthetic phone prompt"),
                _ => None,
            };
            if let Some(prompt) = prompt {
                phone.shell.set_composer_text(prompt);
                phone.shell.apply(ShellAction::SubmitPrompt);
                assert!(phone.shell.observed_events().is_empty());
                assert!(phone.shell.peek_workspace_events().iter().any(|event| matches!(event,
                    WorkspaceEvent::Command(HostCommand::Say { run, text, .. }) if run.0.as_ref() == id && text == prompt
                )));
            }
            let polled = phone.poll();
            if prompt.is_some() {
                assert!(polled, "the live poll forwards the submission");
            }
            assert!(phone.shell.peek_workspace_events().is_empty());

            assert!(phone.shell.observed_events().is_empty(), "step {step}");
        }
        assert!(phone.shell.take_events().is_empty());
    }

    #[test]
    fn single_workspace_delivery_slash_submission_target_phone_keeps_the_original_run()
     {
        let dir = tempfile::tempdir().unwrap();
        let mut phone = PhoneRuneState::connect(Platform {
            dir: dir.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "Slash fixture".into(),
        })
        .unwrap();
        phone.poll();
        for id in ["a", "b"] {
            phone.shell.apply_host_update(
                &HostUpdate::Run(Box::new(test_run(
                    id,
                    id,
                    "Synthetic output",
                ))),
                1,
            );
        }
        for prompt in ["/plan phone", "ordinary phone"] {
            phone
                .shell
                .navigate_workspace(Route::Run(AgentRunId("a".into())));
            phone
                .shell
                .apply(ShellAction::ActivateModel("before".into()));
            phone.shell.set_composer_text(prompt);
            phone.shell.take_workspace_events();
            phone.shell.apply(ShellAction::SubmitPrompt);
            phone
                .shell
                .navigate_workspace(Route::Run(AgentRunId("b".into())));
            phone
                .shell
                .apply(ShellAction::ActivateModel("after".into()));
            let (sender, receiver) = std::sync::mpsc::channel();
            phone.poll_to(|remote, event| {
                sender.send(event.clone()).unwrap();
                remote.send(event);
            });
            let observed: Vec<_> = receiver
                .try_iter()
                .filter(|event| {
                    matches!(
                        event,
                        WorkspaceEvent::Command(HostCommand::Say { .. })
                            | WorkspaceEvent::Command(
                                HostCommand::NewRun { .. }
                            )
                    )
                })
                .collect();
            assert!(
                matches!(observed.as_slice(),
                    [WorkspaceEvent::Command(HostCommand::Say { run, text, model,  .. })]
                        if run.0.as_ref() == "a" && text == prompt && model.model == "before"
                ),
                "{observed:?}"
            );
            phone.poll_to(|_, event| sender.send(event).unwrap());
            assert!(receiver.try_recv().is_err());
        }
    }

    #[test]
    fn single_workspace_delivery_phone_keeps_the_write_until_a_transport_exists()
     {
        let mut phone = PhoneRuneState::sample();
        phone
            .shell
            .navigate_workspace(Route::Run(AgentRunId("run-1".into())));
        phone.shell.set_composer_text("retain the original write");
        phone.shell.take_workspace_events();
        phone.shell.apply(ShellAction::SubmitPrompt);
        let pending = phone.shell.peek_workspace_events();
        assert!(pending.iter().any(
            |event| matches!(event, WorkspaceEvent::Command(HostCommand::Say {
            run, text,  ..
        }) if run.0.as_ref() == "run-1" && text == "retain the original write")
        ));
        assert!(!phone.forward_events(|_, _| panic!("no phone transport")));
        assert_eq!(phone.shell.peek_workspace_events(), pending);

        let dir = tempfile::tempdir().unwrap();
        let mut connected = PhoneRuneState::connect(Platform {
            dir: dir.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "Delivery fixture".into(),
        })
        .unwrap();
        phone.bridge.remote = connected.bridge.remote.take();
        phone
            .shell
            .navigate_workspace(Route::Run(AgentRunId("run-2".into())));
        let mut sent = Vec::new();
        assert!(phone.forward_events(|_, event| sent.push(event)));
        // Opening the second run saves its tab and asks what it changed.
        let opened = sent.split_off(pending.len());
        assert_eq!(sent, pending);
        assert_eq!(opened.len(), 2, "{opened:?}");
        assert!(opened.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::Change { run })
                if run.0.as_ref() == "run-2"
        )));
        assert!(opened.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::Ui { event, .. })
                if event.plugin == heiko_ui_state::tabs::TABS
                    && event.key == heiko_ui_state::tabs::PHONE
        )));
        assert!(
            !phone
                .forward_events(|_, _| panic!("second poll emitted a command"))
        );
    }

    #[test]
    fn live_bridge_consumers_phone_applies_updates_forwards_actions_and_flushes()
     {
        use heiko_ui_state::class_b::PersistedReplica;

        let directory = tempfile::tempdir().unwrap();
        let mut phone = PhoneRuneState::connect(Platform {
            dir: directory.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "RunePhone".into(),
        })
        .unwrap();
        assert!(phone.is_connected());
        phone.poll();
        assert!(matches!(phone.shell.route(), Route::Pair(_)));
        assert_eq!(phone.phone_name(), "RunePhone");
        assert!(
            phone.apply_remote_out(RemoteOut::PhoneName(
                "Renamed device".into()
            ))
        );
        assert_eq!(phone.phone_name(), "Renamed device");

        let run =
            test_run("bridge-run", "Persisted bridge run", "Synthetic output");
        assert!(
            phone.apply_remote_out(RemoteOut::Host(HostUpdate::Run(Box::new(
                run
            ))))
        );
        phone
            .shell
            .navigate_workspace(Route::Run(AgentRunId("bridge-run".into())));
        assert!(phone.shell.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .any(|run| run.title == "Persisted bridge run")
        }));
        phone.shell.set_composer_text("Continue live");
        phone.shell.take_workspace_events();
        phone.shell.apply(ShellAction::SubmitPrompt);
        let mut sent = Vec::new();
        phone.poll_to(|remote, event| {
            sent.push(event.clone());
            remote.send(event);
        });
        let replies: Vec<_> = sent
            .iter()
            .filter(|event| {
                matches!(
                    event,
                    WorkspaceEvent::Command(HostCommand::Say { .. })
                )
            })
            .collect();
        assert!(
            matches!(replies.as_slice(), [WorkspaceEvent::Command(HostCommand::Say { run, text,  .. })]
            if run.0.as_ref() == "bridge-run" && text == "Continue live")
        );
        phone.poll_to(|_, event| {
            panic!("polled duplicate outbound event {event:?}")
        });

        phone.apply_remote_out(RemoteOut::Alert {
            title: "Connection".into(),
            message: "Synthetic alert".into(),
        });
        assert_eq!(phone.last_alert(), Some(("Connection", "Synthetic alert")));
        phone.apply_remote_out(RemoteOut::PersistReplica);
        phone.stop();
        assert!(!phone.is_connected());
        let snapshot = PersistedReplica::load(directory.path())
            .expect("phone poll persisted the replica");
        assert_eq!(snapshot.synced.runs[0].id.0.as_ref(), "bridge-run");
    }

    #[test]
    fn renders_phone_shell_headlessly_with_zero_overflow() {
        let phone = PhoneRuneState::sample();
        assert_eq!(phone.layout(), ShellLayout::Phone);

        let mut rt = Runtime::new(
            phone.shell.clone(),
            view,
            PHONE_VIEWPORT,
            Env::new(true, 1.0),
        );
        register_fonts(&mut rt);
        rt.on_key = Some(handle_key);
        rt.frame(0.0);
        rt.settle_all();
        assert!(!rt.elements().is_empty());

        let runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        assert!(!runner.probed_boxes().is_empty());
        let overflow = runner.overflow_boxes();
        assert!(overflow.is_empty(), "phone shell overflow: {overflow:?}");
    }

    #[test]
    fn connects_remote_driver_and_drains_cold_start_pairing_updates() {
        let dir = tempfile::tempdir().expect("tempdir");
        let platform = Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "Pixel 9".to_owned(),
        };
        let mut phone =
            PhoneRuneState::connect(platform).expect("connect remote driver");
        assert!(phone.is_connected());
        assert_eq!(phone.layout(), ShellLayout::Phone);
        assert_eq!(phone.phone_name(), "Pixel 9");
        assert!(matches!(phone.shell.route(), Route::Pair(_)));

        // Render the cold-start Pairing screen headlessly at 390x844.
        let runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        assert_eq!(runner.viewport(), PHONE_VIEWPORT);
        let overflow = runner.overflow_boxes();
        assert!(
            overflow.is_empty(),
            "cold-start pairing screen overflow: {overflow:?}"
        );

        phone.stop();
        assert!(!phone.is_connected());
    }

    #[test]
    fn scans_qr_frame_and_records_pairing_code() {
        // Feed the phone scanner the desktop widget's actual pixels.
        let mut rt = Runtime::new(
            (),
            |_, _| {
                let qr =
                    heiko_ui_kit_rune::qr::Matrix::encode(SAMPLE_PAIRING_CODE)
                        .unwrap();
                rune::row()
                    .items_start()
                    .child(qr.render(180.).unwrap().key("qr"))
            },
            (180., 180.),
            Env::new(true, 1.),
        );
        rt.frame(0.);
        let (width, height, rgba) =
            rt.capture_subtree_pixels("qr").unwrap().to_rgba().unwrap();
        let (width, height) = (width as usize, height as usize);
        let luma: Vec<_> = rgba
            .as_chunks::<4>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect();
        let frame = Frame::new(&luma, width, height, width).expect("frame");
        let mut phone = PhoneRuneState::new("Pixel 9");
        let decoded = phone.scan_frame(frame);
        assert_eq!(decoded.as_deref(), Some(SAMPLE_PAIRING_CODE));
        assert_eq!(phone.last_scanned_code(), Some(SAMPLE_PAIRING_CODE));
        assert!(phone.connection_status().contains("cfcosta-desk"));
    }

    fn scope(seed: u8) -> heiko_ui_state::pairing::ClientScope {
        heiko_ui_state::pairing::ClientScope {
            host: test_replica_id(seed),
            pairing: format!("phone-{seed}"),
        }
    }

    #[test]
    fn a_paired_phone_alerts_once_and_resolves_only_live_agent_notices() {
        use heiko_agents::{AgentId, NAME, NoticeId};
        use heiko_ui_state::catalog::OwnerCatalog;
        use serde_json::json;

        use crate::notices::Notices;

        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        let mut notices = Notices::default();
        let agent = AgentId::allocate();
        let other = AgentId::allocate();
        let id = NoticeId::allocate();
        let catalog = |items: &[NoticeId]| {
            let mut catalog = Catalog {
                owners: Some(OwnerCatalog::new([
                    (agent.scope(), "Milo"),
                    (other.scope(), "Bea"),
                ])),
                ..Catalog::default()
            };
            let rows: Vec<_> = items.iter().map(|id| json!({
                "id": id, "at": 123, "kind": "note", "text": "private reminder"
            })).collect();
            catalog.plugin_data.insert(
                NAME.into(),
                json!({"agents": [{
                    "id": agent, "name": "Milo", "purpose": "Remind me",
                    "status": {"state": "waiting"}, "triggers": [],
                    "used_today": 0, "grant": {"since": 86400, "tokens": 0},
                    "queued": 0, "notices": rows
                }]})
                .into(),
            );
            RemoteOut::Host(HostUpdate::catalog(catalog).for_phones().unwrap())
        };
        let connected = RemoteOut::Pairing(PairingUpdate::Connected(
            test_computer("desk", "100.64.0.1:7443", 1),
        ));
        let bind = RemoteOut::ClientScopeChanged(Some(scope(1)));
        // A fresh handshake emits Paired and Connected before binding
        // the client scope. A cold reconnect below binds it first.
        let mut fresh = Notices::default();
        fresh.observe(&RemoteOut::Pairing(PairingUpdate::Paired(
            test_computer("desk", "100.64.0.1:7443", 1),
        )));
        fresh.observe(&connected);
        assert!(fresh.observe(&catalog(&[id])).is_empty());
        fresh.observe(&bind);
        assert_eq!(fresh.observe(&catalog(&[id])).len(), 1);
        let mut deliver = |phone: &mut PhoneRuneState, out: RemoteOut| {
            let banners = notices.observe(&out);
            phone.apply_remote_out(out);
            banners
        };
        assert!(deliver(&mut phone, catalog(&[id])).is_empty());
        deliver(&mut phone, bind.clone());
        assert!(deliver(&mut phone, catalog(&[id])).is_empty());
        deliver(&mut phone, connected.clone());
        let initial = deliver(&mut phone, catalog(&[id]));
        assert_eq!(initial.len(), 1);
        let banner = &initial[0];
        assert_eq!(banner.tap.len(), 64);
        assert_ne!(banner.tag, banner.tap);
        assert!(deliver(&mut phone, catalog(&[id])).is_empty());
        deliver(
            &mut phone,
            RemoteOut::Pairing(PairingUpdate::Unreachable {
                computer: test_computer("desk", "100.64.0.1:7443", 1),
                tries: 1,
            }),
        );
        let open = |phone: &mut PhoneRuneState, tap: &str| {
            phone.bridge.notices.open(&mut phone.shell, tap)
        };
        assert!(!open(&mut phone, &banner.tap));
        deliver(&mut phone, bind);
        deliver(&mut phone, connected.clone());
        assert!(deliver(&mut phone, catalog(&[id])).is_empty());
        phone.shell.select_owner(other.scope());
        assert!(!open(&mut phone, &agent.to_string()));
        assert_eq!(phone.shell.active_owner(), other.scope());
        assert!(open(&mut phone, &banner.tap));
        assert_eq!(phone.shell.active_owner(), agent.scope());
        assert!(
            matches!(phone.shell.route(), Route::Plugin {plugin, params, ..}
            if plugin == NAME && params.get("agent") == Some(&agent.to_string()))
        );
        with_phone_runner(&mut phone.shell, |runner| {
            assert!(
                runner
                    .elements()
                    .iter()
                    .any(|node| node.label.as_deref() == Some("Dismiss"))
            );
        });

        // On a cold start the same host's restored replica seeds the watch.
        let mut cold = Notices::default();
        let replica = phone.shell.phone_replica();
        assert!(
            cold.observe(&RemoteOut::RestoreReplica(Box::new(replica)))
                .is_empty()
        );
        cold.observe(&RemoteOut::ClientScopeChanged(Some(scope(1))));
        cold.observe(&connected);
        assert!(cold.observe(&catalog(&[id])).is_empty());
        let next_id = NoticeId::allocate();
        assert_eq!(cold.observe(&catalog(&[id, next_id])).len(), 1);
        // The newest notice can appear before an older one or an at-cap
        // notice. Its tap must still work when the older item disappears.
        let next = deliver(&mut phone, catalog(&[next_id, id]));
        assert_eq!(next.len(), 1);
        assert!(deliver(&mut phone, catalog(&[next_id])).is_empty());
        assert!(open(&mut phone, &next[0].tap));
        assert_eq!(next[0].tag, banner.tag);
        assert_ne!(next[0].tap, banner.tap);
        assert!(!open(&mut phone, &banner.tap));
        deliver(&mut phone, RemoteOut::ResetWorkspace);
        assert!(!open(&mut phone, &next[0].tap));
        let mut another = scope(1);
        another.pairing = "new-pairing".into();
        deliver(&mut phone, RemoteOut::ClientScopeChanged(Some(another)));
        deliver(&mut phone, connected);
        let rebound = deliver(&mut phone, catalog(&[next_id]));
        assert_eq!(rebound.len(), 1);
        assert_ne!(rebound[0].tag, next[0].tag);
        assert!(!open(&mut phone, &next[0].tap));
        assert!(open(&mut phone, &rebound[0].tap));
        deliver(&mut phone, RemoteOut::ClientScopeChanged(None));
        assert!(!open(&mut phone, &rebound[0].tap));
        assert!(deliver(&mut phone, catalog(&[id])).is_empty());
    }

    #[test]
    fn a_late_save_from_a_previous_computer_cannot_replace_the_current_snapshot()
     {
        use heiko_ui_state::class_b::PersistedReplica;
        let dir = tempfile::tempdir().unwrap();
        let mut previous = PhoneRuneState::new("phone");
        previous
            .apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(7))));
        previous.apply_remote_out(RemoteOut::Host(HostUpdate::Run(Box::new(
            test_run("old", "Private", "do not restore"),
        ))));
        let late = previous.shell.phone_replica();
        assert_eq!(late.synced.runs.len(), 1);

        let mut current = PhoneRuneState::connect(Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "phone".into(),
        })
        .unwrap();
        current.apply_remote_out(RemoteOut::PersistReplica);
        current
            .bridge
            .remote
            .as_ref()
            .unwrap()
            .events_tx
            .save_replica(late);
        current.stop();

        let saved =
            PersistedReplica::load(dir.path()).expect("current workspace");
        assert!(saved.synced.runs.is_empty());
    }

    #[test]
    fn a_host_switch_discards_old_input_even_when_session_ids_match() {
        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        let connect = |phone: &mut PhoneRuneState, id| {
            phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(
                id,
            ))));
            phone.shell.set_remote_connection(true);
            phone.apply_remote_out(RemoteOut::Host(HostUpdate::Run(Box::new(
                test_run("chat", "Chat", "ready"),
            ))));
            phone.shell.navigate_workspace(Route::run_id("chat"));
        };
        connect(&mut phone, 1);
        phone.shell.set_composer_text("old host private input");
        phone.shell.apply(ShellAction::SubmitPrompt);
        phone.shell.update_workspace(|ws| {
            let events = ws.launch_new_run(
                "private change".into(),
                Vec::new(),
                Default::default(),
                1,
            );
            ws.select_new_run_issue(Some("secret".into()));
            ((), events)
        });
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(1))));
        let outstanding = |phone: &PhoneRuneState| {
            let (launches, has_issue) = phone.shell.with_workspace(|ws| {
                (ws.launches.all().len(), ws.new_run_issue().is_some())
            });
            (
                phone.shell.pending_steers_for("chat").len(),
                launches,
                has_issue,
            )
        };
        assert_eq!(outstanding(&phone), (1, 1, true));
        phone.apply_remote_out(RemoteOut::ResetWorkspace);
        connect(&mut phone, 2);
        assert_eq!(outstanding(&phone), (0, 0, false));
        assert!(!phone.shell.take_workspace_events().iter().any(
            |event| matches!(
                event,
                WorkspaceEvent::Command(HostCommand::Say { .. })
                    | WorkspaceEvent::Command(HostCommand::NewRun { .. })
            )
        ));
        assert!(phone.shell.phone_client_root_ready());
    }

    #[test]
    fn a_paired_phone_opens_local_agent_controls_and_forgets_their_inputs() {
        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(1))));
        let submit = |shell: &mut RuneShellState| {
            shell.navigate_workspace(Route::NewRun);
            shell.set_composer_text("/agent review private changes");
            shell.take_workspace_events();
            shell.apply(ShellAction::SubmitPrompt);
            assert!(!shell.take_workspace_events().iter().any(
                |event| matches!(
                    event,
                    WorkspaceEvent::Command(HostCommand::NewRun { .. })
                        | WorkspaceEvent::Command(
                            HostCommand::PluginAct { .. }
                        )
                )
            ));
            matches!(shell.route(), Route::Plugin { page, .. } if page == "new-agent")
        };
        assert!(submit(&mut phone.shell));
        assert!(
            phone
                .shell
                .plugin_inputs
                .values()
                .any(|edit| edit.text == "review private changes")
        );
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(2))));
        assert!(phone.shell.plugin_inputs.is_empty());
        assert!(submit(&mut phone.shell));
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(None));
        assert!(phone.shell.plugin_inputs.is_empty());
        assert!(!submit(&mut phone.shell));
    }

    #[test]
    fn a_paired_phone_revokes_the_exact_github_read_without_a_checkout() {
        use heiko_ui_plugin::agents::{AgentId, NAME};
        use heiko_ui_state::catalog::OwnerCatalog;
        use serde_json::json;

        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(1))));
        let agent = AgentId::allocate();
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([(agent.scope(), "Milo")])),
            ..Catalog::default()
        };
        let remote: heiko_ui_plugin::forge::RepositoryName =
            "acme/tools".parse().unwrap();
        let grant = catalog.github_reads.toggle(agent, remote.clone());
        catalog.github_reads.apply(grant).unwrap();
        let revoke = catalog.github_reads.toggle(agent, remote);
        assert!(!revoke.allows());
        catalog.plugin_data.insert(NAME.into(), json!({"agents": [{
            "id": agent, "name": "Milo", "purpose": "Review issues",
            "status": {"state": "waiting"}, "triggers": [],
            "used_today": 0, "grant": {"since": 86400, "tokens": 0}, "queued": 0
        }]}).into());
        let update = HostUpdate::catalog(catalog).for_phones().unwrap();
        phone.apply_remote_out(RemoteOut::Host(update));
        phone.shell.navigate_workspace(Route::Plugin {
            plugin: NAME.into(),
            page: "settings".into(),
            params: [("owner".to_owned(), agent.scope().to_string())].into(),
        });
        phone.shell.take_workspace_events();
        click_phone_button(&mut phone, "acme/tools · Read GitHub · On");
        assert_eq!(
            phone.shell.take_workspace_events(),
            [WorkspaceEvent::Command(HostCommand::AgentRepository(
                revoke.into()
            ))]
        );
    }

    #[test]
    fn a_paired_phone_submits_an_agent_app_and_unpairing_revokes_its_controls()
    {
        use heiko_ui_plugin::agents::{AgentId, NAME};
        use heiko_ui_state::catalog::OwnerCatalog;
        use serde_json::json;

        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(1))));
        let agent = AgentId::allocate();
        let target = json!({
            "app": "stock", "version": "0199b283-f06a-722b-8c75-476700ee0200"
        });
        let mut catalog = Catalog {
            owners: Some(OwnerCatalog::new([(agent.scope(), "Milo")])),
            ..Catalog::default()
        };
        catalog.plugin_data.insert(NAME.into(), json!({"agents": [{
            "id": agent, "name": "Milo", "purpose": "Track inventory",
            "status": {"state": "waiting"}, "triggers": [],
            "used_today": 0, "grant": {"since": 86400, "tokens": 0}, "queued": 0,
            "apps": [{
                "installation": "0199b283-f06a-722b-8c75-476700ee0210",
                "target": target, "can_revert": false,
                "view": {"title": "Inventory", "pages": [{
                    "title": "Supplies", "body": {
                        "piece": "button", "label": "Restock", "action": "order"
                    }
                }]}
            }]
        }]}).into());
        let update = HostUpdate::catalog(catalog).for_phones().unwrap();
        phone.apply_remote_out(RemoteOut::Host(update));
        phone.shell.select_owner(agent.scope());
        phone.shell.navigate_workspace(Route::Home);
        click_phone_button(&mut phone, "More");
        click_phone_button(&mut phone, "Inventory");
        let route = phone.shell.route();
        phone.shell.take_workspace_events();
        click_phone_button(&mut phone, "Restock");
        let submissions = |phone: &mut PhoneRuneState| {
            phone
                .shell
                .take_workspace_events()
                .into_iter()
                .filter_map(|event| match event {
                    WorkspaceEvent::Command(HostCommand::PluginAct {
                        plugin,
                        action,
                        request: Some(request),
                        ..
                    }) if plugin == NAME => Some((request, action)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        let sent = submissions(&mut phone);
        let [(request, action)] = sent.as_slice() else {
            panic!("expected one app submission")
        };
        assert_eq!(
            action,
            &json!({
                "act": "for", "agent": agent,
                "operation": {"submit_app": {"target": target, "page": 1, "button": 1, "fields": {}}}
            })
        );

        phone.apply_remote_out(RemoteOut::Unconfirmed {
            plugin: NAME.into(),
            request: *request,
        });
        assert!(submissions(&mut phone).is_empty());
        click_phone_button(&mut phone, "Restock");
        assert!(matches!(submissions(&mut phone).as_slice(), [(next, retry)]
            if next != request && retry == action));

        // Even replaying the same route against the cached catalog must
        // not restore controls once the pairing is gone.
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(None));
        phone.shell.navigate_workspace(route.clone());
        assert_eq!(phone.shell.route(), route);
        assert_eq!(phone.shell.active_owner(), agent.scope());
        with_phone_runner(&mut phone.shell, |runner| {
            let nodes = runner.elements();
            assert!(nodes.iter().any(|node| {
                node.key.as_deref() == Some("luau-window-root")
            }));
            assert!(
                nodes
                    .iter()
                    .all(|node| node.label.as_deref() != Some("Restock"))
            );
        });
    }

    #[test]
    fn projects_host_catalog_and_alerts_onto_phone_workspace() {
        let mut phone = PhoneRuneState::new("Pixel 9");
        let mut catalog = Catalog::default();
        catalog.owners = Some(heiko_ui_state::catalog::OwnerCatalog::new([(
            heiko_ui_plugin::OwnerId::Personal,
            "heiko",
        )]));
        assert!(phone.apply_remote_out(RemoteOut::Host(HostUpdate::Catalog(
            Box::new(catalog)
        ))));
        assert_eq!(
            phone
                .shell
                .with_workspace(|ws| ws.synced.catalog.owners().count()),
            1
        );
        assert_eq!(
            phone.shell.active_owner(),
            heiko_ui_plugin::OwnerId::Personal
        );

        assert!(phone.apply_remote_out(RemoteOut::Alert {
            title: "Sync".to_owned(),
            message: "Offline".to_owned(),
        }));
        assert_eq!(phone.last_alert(), Some(("Sync", "Offline")));
    }

    #[test]
    fn phone_applies_computer_plugin_state_without_loading_the_plugin() {
        use heiko_ui_state::{
            view::RunView,
            workspace::headless::HeadlessWorkspace,
        };
        let mut phone = PhoneRuneState::new("Pixel 9");
        let mut bare = HeadlessWorkspace::new(
            phone.shell.with_workspace(HeadlessWorkspace::replica),
        );
        let id = heiko_agent::tool::RunId("one".into());
        let view = RunView::new(id.clone(), "chat", "coder", "model");
        let expected = serde_json::json!({"issue":"ISS-9"});
        let plugin = "only-installed-on-computer";
        for state in [Some(expected.clone()), None] {
            if state.is_some() {
                let add =
                    RemoteOut::Host(HostUpdate::Run(Box::new(view.clone())));
                phone.apply_remote_out(add.clone());
                bare.apply_remote(add, 1);
            }
            let out = RemoteOut::Host(HostUpdate::PluginFolded {
                run: id.clone(),
                plugin: plugin.into(),
                state: state.clone().map(Into::into),
                effects: Vec::new(),
            });
            phone.apply_remote_out(out.clone());
            bare.apply_remote(out, 2);
            let read = |ws: &HeadlessWorkspace| {
                ws.synced.runs[0]
                    .plugin_states
                    .get(plugin)
                    .map(|v| v.json().clone())
            };
            assert_eq!(phone.shell.with_workspace(read), state);
            assert_eq!(read(&bare), state);
        }
    }

    /// The Rune phone adapter reaches the shared replica reducer (#86): fed
    /// the same remote outputs, it ends with the same replica, the same
    /// anti-entropy requests, and the same reconcile in progress as a bare
    /// `HeadlessWorkspace` driven through `apply_remote`.
    #[test]
    fn rune_phone_applies_remote_outputs_through_the_shared_reducer() {
        use heiko_crdt::dot::DotContext;
        use heiko_ui_state::{
            class_b::ClassBMerkle,
            workspace::{ReplicaOutcome, headless::HeadlessWorkspace},
        };

        let mut catalog = Catalog::default();
        catalog.owners = Some(heiko_ui_state::catalog::OwnerCatalog::new([
            (heiko_ui_plugin::OwnerId::Personal, "alpha"),
            (
                "agent-0199b283-f06a-722b-8c75-476700ee0004"
                    .parse()
                    .unwrap(),
                "beta",
            ),
        ]));
        let host = heiko_ui_state::workspace::Synced {
            catalog,
            ..Default::default()
        };
        let root = ClassBMerkle::from_synced(&host)
            .root_digest(&host.crdt, &DotContext::new());
        let outs = [
            RemoteOut::Host(HostUpdate::Reasoned {
                run: heiko_agent::tool::RunId("missing".into()),
                secs: 1,
                answered: true,
            }),
            RemoteOut::RootHeartbeat {
                generation: 3,
                root,
            },
            RemoteOut::MerkleReply {
                generation: 2,
                domain: heiko_crdt::sync::Domain::Catalog,
                target_root: root.catalog,
                answers: Vec::new(),
            },
        ];

        let mut phone = PhoneRuneState::new("Pixel 9");
        let mut bare = HeadlessWorkspace::new(
            phone.shell.with_workspace(HeadlessWorkspace::replica),
        );
        let mut bare_ups = Vec::new();
        let mut outcomes = Vec::new();
        for out in outs {
            phone.apply_remote_out(out.clone());
            let applied = bare.apply_remote(out, 1);
            bare_ups.extend(applied.ups);
            outcomes.push(applied.outcome);
        }
        assert_eq!(
            outcomes,
            vec![
                ReplicaOutcome::Applied,
                ReplicaOutcome::Unchanged,
                ReplicaOutcome::Stale
            ]
        );
        assert_eq!(phone.take_pending_ups(), bare_ups);
        phone.shell.with_workspace(|ws| {
            assert_eq!(ws.synced.catalog, bare.synced.catalog);
            assert_eq!(ws.reconciling_generation(), Some(3));
            assert_eq!(bare.reconciling_generation(), Some(3));
        });
    }

    fn click_phone_button(phone: &mut PhoneRuneState, label_or_key: &str) {
        with_phone_runner(&mut phone.shell, |runner| {
            let key = runner
                .elements()
                .iter()
                .find(|node| {
                    !node.exiting
                        && (node.key.as_deref() == Some(label_or_key)
                            || (node.role == "button"
                                && node.label.as_deref() == Some(label_or_key)))
                })
                .and_then(|node| node.key.clone())
                .unwrap_or_else(|| label_or_key.to_owned());
            runner.scroll_into_view(&key);
            runner.click(&key).expect("click phone button");
        });
    }

    fn poll_until(
        phone: &mut PhoneRuneState,
        mut pred: impl FnMut(&PhoneRuneState) -> bool,
    ) {
        for _ in 0..200 {
            phone.poll();
            if pred(phone) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!(
            "condition not reached; status={}, route={:?}",
            phone.connection_status(),
            phone.shell.with_workspace(|ws| ws.route().clone())
        );
    }

    #[test]
    fn tapping_scan_qr_code_invokes_platform_scan_and_wakes_ui_with_payload() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use heiko_ui_state::pairing::Progress;

        let dir = tempfile::tempdir().expect("tempdir");
        let scan_calls = Arc::new(AtomicUsize::new(0));
        let scan_calls_ref = Arc::clone(&scan_calls);
        let platform = Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(move || {
                scan_calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok(Some(SAMPLE_PAIRING_CODE.to_owned()))
            }),
            name: "Pixel 9".to_owned(),
        };
        let mut phone = PhoneRuneState::connect_with_embedded_client(platform)
            .expect("connect remote driver");
        phone
            .shell
            .navigate_workspace(Route::Pair(PairStep::Welcome));
        let wakes = Arc::new(AtomicUsize::new(0));
        let wakes_ref = Arc::clone(&wakes);
        phone.attach_waker(Arc::new(move || {
            wakes_ref.fetch_add(1, Ordering::SeqCst);
        }));
        let wakes_after_attach = wakes.load(Ordering::SeqCst);
        assert!(wakes_after_attach >= 1);

        click_phone_button(&mut phone, "Scan QR code");
        assert_eq!(
            phone.shell.with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Scan)
        );
        // Forwarding the queued `WorkspaceEvent::Pair(PairRequest::Scan)`
        // invokes `platform.scan` and drives `RemoteMachine` past `Scanning`
        // into `Pairing` (or `Failed` if the sample address is unreachable).
        poll_until(&mut phone, |p| {
            scan_calls.load(Ordering::SeqCst) == 1
                && p.shell.with_workspace(|ws| {
                    matches!(
                        ws.pairing.progress(),
                        Progress::Connecting { .. }
                            | Progress::Pairing { .. }
                            | Progress::Failed(_)
                    )
                })
        });
        assert!(
            wakes.load(Ordering::SeqCst) > wakes_after_attach,
            "incoming RemoteOut updates must wake Rune's event loop"
        );
        phone.stop();
    }

    #[test]
    fn cancelling_qr_scan_returns_cleanly_to_welcome_and_allows_rescan() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use heiko_ui_state::pairing::Progress;

        let dir = tempfile::tempdir().expect("tempdir");
        let scan_calls = Arc::new(AtomicUsize::new(0));
        let scan_calls_ref = Arc::clone(&scan_calls);
        let platform = Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(move || {
                scan_calls_ref.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }),
            name: "Pixel 9".to_owned(),
        };
        let mut phone = PhoneRuneState::connect_with_embedded_client(platform)
            .expect("connect remote driver");
        phone
            .shell
            .navigate_workspace(Route::Pair(PairStep::Welcome));
        assert_eq!(
            phone.shell.with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Welcome)
        );

        // First scan cancelled -> returns cleanly to Welcome with Idle progress.
        click_phone_button(&mut phone, "Scan QR code");
        poll_until(&mut phone, |p| {
            scan_calls.load(Ordering::SeqCst) == 1
                && p.shell.with_workspace(|ws| {
                    ws.route() == &Route::Pair(PairStep::Welcome)
                        && ws.pairing.progress() == Progress::Idle
                })
        });

        // Second scan attempt after cancelling also invokes `platform.scan`
        // and returns cleanly to Welcome without getting stuck.
        click_phone_button(&mut phone, "Scan QR code");
        poll_until(&mut phone, |p| {
            scan_calls.load(Ordering::SeqCst) == 2
                && p.shell.with_workspace(|ws| {
                    ws.route() == &Route::Pair(PairStep::Welcome)
                        && ws.pairing.progress() == Progress::Idle
                })
        });

        phone.stop();
    }

    #[test]
    fn scan_error_and_invalid_qr_surface_failure_on_scan_screen() {
        use heiko_ui_state::pairing::Progress;

        // 1. Camera permission / viewfinder error.
        let dir = tempfile::tempdir().expect("tempdir");
        let platform = Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Err("camera permission denied".to_owned())),
            name: "Pixel 9".to_owned(),
        };
        let mut phone = PhoneRuneState::connect_with_embedded_client(platform)
            .expect("connect remote driver");
        phone
            .shell
            .navigate_workspace(Route::Pair(PairStep::Welcome));
        click_phone_button(&mut phone, "Scan QR code");
        poll_until(&mut phone, |p| {
            p.shell.with_workspace(|ws| {
                ws.route() == &Route::Pair(PairStep::Scan)
                    && matches!(
                        ws.pairing.progress(),
                        Progress::Failed(ref msg)
                            if msg.contains("camera permission denied")
                    )
            })
        });
        phone.stop();

        // 2. Non-heiko QR payload.
        let dir2 = tempfile::tempdir().expect("tempdir");
        let platform2 = Platform {
            dir: dir2.path().to_path_buf(),
            scan: Arc::new(|| Ok(Some("https://example.com".to_owned()))),
            name: "Pixel 9".to_owned(),
        };
        let mut phone2 =
            PhoneRuneState::connect_with_embedded_client(platform2)
                .expect("connect remote driver");
        phone2
            .shell
            .navigate_workspace(Route::Pair(PairStep::Welcome));
        click_phone_button(&mut phone2, "Scan QR code");
        poll_until(&mut phone2, |p| {
            p.shell.with_workspace(|ws| {
                ws.route() == &Route::Pair(PairStep::Scan)
                    && matches!(
                        ws.pairing.progress(),
                        Progress::Failed(ref msg)
                            if msg.contains("not a heiko pairing code")
                    )
            })
        });
        phone2.stop();
    }

    fn test_replica_id(seed: u8) -> heiko_crdt::dot::ReplicaId {
        let mut bytes = [0u8; 16];
        bytes[0] = seed;
        bytes[15] = seed.wrapping_add(1);
        heiko_crdt::dot::ReplicaId::from_bytes(bytes)
    }

    fn test_run(
        id: &str,
        title: &str,
        text: &str,
    ) -> heiko_ui_state::view::RunView {
        let mut run = heiko_ui_state::view::RunView::new(
            AgentRunId(id.into()),
            title,
            "coder",
            "model-a",
        );
        run.items
            .push(heiko_ui_state::view::Item::Text(text.into()));
        run
    }

    fn test_computer(
        name: &str,
        addr: &str,
        fp_byte: u8,
    ) -> heiko_ui_state::pairing::Computer {
        heiko_ui_state::pairing::Computer {
            name: name.to_owned(),
            address: addr.parse().expect("valid address"),
            fingerprint: heiko_remote::Fingerprint([fp_byte; 32]),
            via: None,
        }
    }

    /// Drive an offline phone through the real reconciliation protocol.
    fn run_in_process_reconciliation(
        phone: &mut PhoneRuneState,
        host_synced: &mut heiko_ui_state::workspace::Synced,
    ) -> usize {
        use heiko_crdt::{dot::DotContext, store::JoinSemilattice as _};
        use heiko_ui_state::class_b::ClassBMerkle;

        let base_gen =
            phone.shell.with_workspace(|ws| ws.confirmed_generation()) + 1;
        let mut rounds = 0usize;
        for generation in base_gen..=(base_gen + 1) {
            let host_merkle = ClassBMerkle::from_synced(host_synced);
            let host_root =
                host_merkle.root_digest(&host_synced.crdt, &DotContext::new());
            phone.apply_remote_out(RemoteOut::RootHeartbeat {
                generation,
                root: host_root,
            });
            let mut crdt_mutated = false;

            loop {
                let ups = phone.take_pending_ups();
                if ups.is_empty() {
                    break;
                }
                rounds += 1;
                assert!(
                    rounds <= 32,
                    "Merkle/ClassA reconciliation did not converge within 32 rounds"
                );
                for up in ups {
                    match up {
                        PhoneUp::SyncClassA(phone_crdt) => {
                            host_synced.crdt.join(*phone_crdt);
                            host_synced
                                .crdt
                                .project_ui(&mut host_synced.ui_state);
                            host_synced.crdt.project_model_settings(
                                &mut host_synced.catalog.models.settings,
                            );
                            crdt_mutated = true;
                            phone.apply_remote_out(RemoteOut::Host(
                                HostUpdate::ClassADelta(Box::new(
                                    host_synced.crdt.clone(),
                                )),
                            ));
                        }
                        PhoneUp::MerkleProbe {
                            generation: req_gen,
                            domain,
                            target_root,
                            prefixes,
                        } => {
                            let answers =
                                host_merkle.answer_probe(domain, &prefixes);
                            phone.apply_remote_out(RemoteOut::MerkleReply {
                                generation: req_gen,
                                domain,
                                target_root,
                                answers,
                            });
                        }
                        PhoneUp::MerkleFetch {
                            generation: req_gen,
                            domain,
                            target_root,
                            keys,
                        } => {
                            let (entries, deleted) =
                                host_merkle.answer_fetch(domain, &keys);
                            phone.apply_remote_out(RemoteOut::MerklePut {
                                generation: req_gen,
                                domain,
                                target_root,
                                entries,
                                chunks: Vec::new(),
                                deleted,
                            });
                        }
                        PhoneUp::Command(_) | PhoneUp::Name(_) => {}
                    }
                }
            }
            if !crdt_mutated {
                break;
            }
        }
        rounds
    }

    #[test]
    fn restore_replica_preserves_identity_clock_and_content() {
        use heiko_crdt::dot::HlcClock;
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            class_b::PersistedReplica,
            workspace::Synced,
        };

        let mut phone = PhoneRuneState::new("Pixel 9");
        phone.shell.navigate_workspace(Route::NewRun);
        phone.shell.set_composer_text("draft before restore");

        let id_b = test_replica_id(22);
        let mut hlc_b = HlcClock::new(id_b);
        let stamp_b = hlc_b.tick(WallNanos::from_nanos(90_000));
        let mut synced = Synced::default();
        synced
            .runs
            .push(test_run("r-restored", "Restored", "offline body"));
        synced.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Draft from Replica")),
            id_b,
            stamp_b,
        );
        synced.crdt.project_ui(&mut synced.ui_state);
        let replica = PersistedReplica::new(None, hlc_b, synced);

        assert!(
            phone
                .apply_remote_out(RemoteOut::RestoreReplica(Box::new(replica)))
        );
        phone.shell.with_workspace(|ws| {
            assert_eq!(ws.replica(), id_b);
            assert!(ws.hlc().last() >= hlc_b.last());
            assert_eq!(ws.synced.runs.len(), 1);
            assert_eq!(ws.synced.runs[0].id, AgentRunId("r-restored".into()));
        });
        assert_eq!(phone.shell.composer_text(), "Draft from Replica");
    }

    #[test]
    fn live_phone_persists_durable_updates_and_restores_offline_on_reopen() {
        use heiko_crdt::dot::HlcClock;
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            class_b::PersistedReplica,
            workspace::Synced,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let make_platform = || Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "Pixel 9".to_owned(),
        };

        // Session 1: boot live phone adapter, receive durable snapshot and draft,
        // honor PersistReplica, and close cleanly.
        let mut phone =
            PhoneRuneState::connect(make_platform()).expect("connect 1");
        let host_replica = test_replica_id(42);
        let mut host_hlc = HlcClock::new(host_replica);
        let stamp = host_hlc.tick(WallNanos::from_nanos(123_456));
        let mut synced = Synced::default();
        synced
            .runs
            .push(test_run("r-offline", "Offline Run", "hello offline"));
        synced.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Persisted offline draft")),
            host_replica,
            stamp,
        );
        synced.crdt.project_ui(&mut synced.ui_state);
        synced.catalog.person = "Saved account".into();

        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(synced),
        )));
        phone.apply_remote_out(RemoteOut::PersistReplica);
        let saved_hlc_time = phone.shell.with_workspace(|ws| ws.hlc().last());
        phone.stop();

        // Confirm `replica.cbor` was persisted to the bound host's storage dir.
        let on_disk = PersistedReplica::load(dir.path())
            .expect("replica.cbor must be written on PersistReplica");
        assert_eq!(on_disk.synced.runs.len(), 1);
        assert_eq!(on_disk.synced.runs[0].id, AgentRunId("r-offline".into()));
        assert_eq!(
            on_disk
                .synced
                .crdt
                .draft_value(COMPOSER_DRAFT_PLUGIN, "draft.new.personal"),
            Some(Some("Persisted offline draft"))
        );
        assert_eq!(on_disk.synced.catalog.person, "Saved account");
        assert!(
            (on_disk.hlc.last().wall, on_disk.hlc.last().logical)
                >= (saved_hlc_time.wall, saved_hlc_time.logical)
        );

        // Session 2: reopen completely offline and assert saved content + monotonic
        // clock + replica identity are restored from `replica.cbor`.
        let mut reopened =
            PhoneRuneState::connect(make_platform()).expect("connect 2");
        reopened.shell.navigate_workspace(Route::NewRun);
        reopened.shell.with_workspace(|ws| {
            assert_eq!(ws.synced.runs.len(), 1);
            assert_eq!(ws.synced.runs[0].id, AgentRunId("r-offline".into()));
            assert_eq!(
                ws.synced
                    .crdt
                    .draft_value(COMPOSER_DRAFT_PLUGIN, "draft.new.personal"),
                Some(Some("Persisted offline draft"))
            );
            assert_eq!(ws.synced.catalog.person, "Saved account");
            assert!(
                (ws.hlc().last().wall, ws.hlc().last().logical)
                    >= (saved_hlc_time.wall, saved_hlc_time.logical)
            );
        });
        assert_eq!(reopened.shell.composer_text(), "Persisted offline draft");
        reopened.stop();
    }

    #[test]
    fn reset_workspace_clears_previous_host_on_switch_and_forget_while_same_host_merges()
     {
        use heiko_crdt::dot::{DotContext, HlcClock};
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            class_b::ClassBMerkle,
            workspace::Synced,
        };

        let mut phone = PhoneRuneState::new("Pixel 9");
        phone.shell.navigate_workspace(Route::NewRun);

        // Pair with Host A and populate distinctive draft, UI state, run, view,
        // and a high causal timestamp.
        phone.apply_remote_out(RemoteOut::Pairing(PairingUpdate::Paired(
            test_computer("host-A", "100.64.0.1:7443", 0xAA),
        )));
        let id_a = test_replica_id(1);
        let mut hlc_a = HlcClock::new(id_a);
        let stamp_a = hlc_a.tick(WallNanos::from_nanos(999_000_000));
        let mut synced_a = Synced::default();
        synced_a
            .runs
            .push(test_run("run-A", "Host A Run", "from host A"));
        synced_a.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Host A secret draft")),
            id_a,
            stamp_a,
        );
        synced_a.crdt.set_ui(
            "plugin-a",
            "mode",
            Some(serde_json::json!("alpha")),
            id_a,
            stamp_a,
        );
        synced_a.crdt.project_ui(&mut synced_a.ui_state);
        synced_a.catalog.person = "Host A".into();
        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(synced_a.clone()),
        )));
        assert_eq!(phone.shell.composer_text(), "Host A secret draft");
        assert_eq!(phone.shell.with_workspace(|ws| ws.synced.runs.len()), 1);

        // Same-host reconnect (no ResetWorkspace): phone retains & merges its state
        // with Host A's next snapshot.
        let mut synced_a_reconnect = Synced::default();
        synced_a_reconnect.runs.push(test_run(
            "run-A",
            "Host A Run",
            "from host A",
        ));
        synced_a_reconnect.runs.push(test_run(
            "run-A2",
            "Host A Second",
            "second",
        ));
        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(synced_a_reconnect),
        )));
        assert_eq!(phone.shell.composer_text(), "Host A secret draft");
        assert_eq!(phone.shell.with_workspace(|ws| ws.synced.runs.len()), 2);
        phone.shell.with_workspace(|ws| {
            assert_eq!(
                ws.synced.ui_state.get("plugin-a", "mode"),
                Some(&serde_json::json!("alpha"))
            );
        });

        // Switch from Host A to Host B: RemoteMachine emits ResetWorkspace before B's snapshot.
        let replica_before_reset =
            phone.shell.with_workspace(|ws| ws.replica());
        phone.apply_remote_out(RemoteOut::ResetWorkspace);
        phone.shell.with_workspace(|ws| {
            assert!(ws.synced.runs.is_empty());
            assert!(ws.synced.crdt.is_empty());
            assert_eq!(ws.synced.ui_state.get("plugin-a", "mode"), None);
            assert_ne!(ws.synced.catalog.person, "Host A");
            assert_ne!(ws.replica(), replica_before_reset);
            assert_eq!(ws.hlc().last().wall, WallNanos::ZERO);
        });
        assert_eq!(phone.shell.attention_count(), 0);
        assert_eq!(phone.shell.composer_text(), "");
        assert_eq!(phone.paired_computer(), None);

        // Host B sends its first snapshot with a MUCH LOWER HLC timestamp (100).
        // If Host A's CRDT or HLC had survived, Host A's timestamp 999_000_000
        // would have overwritten Host B's draft!
        phone.apply_remote_out(RemoteOut::Pairing(PairingUpdate::Paired(
            test_computer("host-B", "100.64.0.2:7443", 0xBB),
        )));
        let id_b = test_replica_id(2);
        let mut hlc_b = HlcClock::new(id_b);
        let stamp_b = hlc_b.tick(WallNanos::from_nanos(100));
        let mut synced_b = Synced::default();
        synced_b
            .runs
            .push(test_run("run-B", "Host B Run", "from host B"));
        synced_b.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Host B clean draft")),
            id_b,
            stamp_b,
        );
        synced_b.crdt.set_ui(
            "plugin-b",
            "mode",
            Some(serde_json::json!("beta")),
            id_b,
            stamp_b,
        );
        synced_b.crdt.project_ui(&mut synced_b.ui_state);
        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(synced_b.clone()),
        )));

        // Phone UI shows ONLY B's state; A is completely absent.
        assert_eq!(phone.shell.composer_text(), "Host B clean draft");
        phone.shell.with_workspace(|ws| {
            assert_eq!(ws.synced.runs.len(), 1);
            assert_eq!(ws.synced.runs[0].id.0.as_ref(), "run-B");
            assert_eq!(ws.synced.ui_state.get("plugin-a", "mode"), None);
            assert_eq!(
                ws.synced.ui_state.get("plugin-b", "mode"),
                Some(&serde_json::json!("beta"))
            );
            assert_ne!(ws.synced.catalog.person, "Host A");
        });

        // Outgoing reconciliation (`PhoneUp::SyncClassA`) also contains ZERO A state.
        let mut empty_b_root = ClassBMerkle::from_synced(&synced_b)
            .root_digest(
                &heiko_ui_state::class_a::ClassAState::new(),
                &DotContext::new(),
            );
        empty_b_root.crdt_state = [0u8; 32]; // force crdt mismatch
        phone.apply_remote_out(RemoteOut::RootHeartbeat {
            generation: 1,
            root: empty_b_root,
        });
        let ups = phone.take_pending_ups();
        let sync_crdt = ups
            .into_iter()
            .find_map(|up| match up {
                PhoneUp::SyncClassA(state) => Some(*state),
                _ => None,
            })
            .expect("heartbeat mismatch must emit SyncClassA");
        assert_eq!(
            sync_crdt.draft_value(COMPOSER_DRAFT_PLUGIN, "draft.new.personal"),
            Some(Some("Host B clean draft"))
        );
        assert!(
            !sync_crdt
                .ui
                .iter()
                .any(|((plugin, _), _)| plugin == "plugin-a"),
            "Host A plugin state leaked into outgoing SyncClassA"
        );
    }

    #[test]
    fn live_phone_forget_wipes_persisted_replica_and_state_across_reopen() {
        use heiko_crdt::dot::HlcClock;
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            workspace::Synced,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let make_platform = || Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "Pixel 9".to_owned(),
        };

        let mut phone =
            PhoneRuneState::connect(make_platform()).expect("connect 1");
        let id_a = test_replica_id(7);
        let mut hlc_a = HlcClock::new(id_a);
        let stamp = hlc_a.tick(WallNanos::from_nanos(50_000));
        let mut synced = Synced::default();
        synced
            .runs
            .push(test_run("run-forget", "Before Forget", "secret"));
        synced.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Secret draft before forget")),
            id_a,
            stamp,
        );
        synced.crdt.project_ui(&mut synced.ui_state);
        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(synced),
        )));
        phone.apply_remote_out(RemoteOut::PersistReplica);

        // Trigger Forget on the live driver and wait until ResetWorkspace + Welcome arrive.
        phone.forget();
        poll_until(&mut phone, |p| {
            p.shell.with_workspace(|ws| {
                ws.synced.runs.is_empty()
                    && ws.synced.crdt.is_empty()
                    && ws.route() == &Route::Pair(PairStep::Welcome)
            })
        });
        phone.stop();

        // Reopening offline must NOT resurrect any of Host A's state.
        let mut reopened =
            PhoneRuneState::connect(make_platform()).expect("connect 2");
        reopened.shell.navigate_workspace(Route::NewRun);
        reopened.shell.with_workspace(|ws| {
            assert!(ws.synced.runs.is_empty());
            assert!(ws.synced.crdt.is_empty());
        });
        assert_eq!(reopened.shell.composer_text(), "");
        reopened.stop();
    }

    #[test]
    fn heartbeat_and_merkle_reconciliation_repairs_class_a_and_class_b_drift() {
        use heiko_crdt::dot::{DotContext, HlcClock};
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            class_b::ClassBMerkle,
            workspace::Synced,
        };

        let mut phone = PhoneRuneState::new("Pixel 9");
        phone.shell.navigate_workspace(Route::NewRun);

        // Start in sync with Host on an initial snapshot.
        let host_id = test_replica_id(1);
        let mut host_hlc = HlcClock::new(host_id);
        let mut host_synced = Synced::default();
        host_synced.catalog.owners =
            Some(heiko_ui_state::catalog::OwnerCatalog::new([(
                heiko_ui_plugin::OwnerId::Personal,
                "Personal",
            )]));
        host_synced
            .runs
            .push(test_run("r-keep", "Original Title", "v1"));
        host_synced
            .runs
            .push(test_run("r-stale", "Will Be Deleted", "old"));

        phone.apply_remote_out(RemoteOut::Host(HostUpdate::Snapshot(
            Box::new(host_synced.clone()),
        )));

        // Confirm matching heartbeat emits ZERO anti-entropy requests.
        let initial_root = ClassBMerkle::from_synced(&host_synced)
            .root_digest(&host_synced.crdt, &DotContext::new());
        phone.apply_remote_out(RemoteOut::RootHeartbeat {
            generation: 1,
            root: initial_root,
        });
        assert!(phone.take_pending_ups().is_empty());

        // Inject drift across ALL 4 domains without sending live updates or reconnecting:
        // 1. Class A: host sets draft + plugin UI; phone ALSO makes a local Class A edit.
        let s1 = host_hlc.tick(WallNanos::from_nanos(10_000));
        host_synced.crdt.set_ui(
            COMPOSER_DRAFT_PLUGIN,
            "draft.new.personal",
            Some(serde_json::json!("Host drifted draft")),
            host_id,
            s1,
        );
        host_synced.crdt.project_ui(&mut host_synced.ui_state);
        phone.shell.update_workspace(|ws| {
            let phone_id = ws.replica();
            let phone_stamp = heiko_crdt::dot::HlcClock::new(phone_id)
                .tick(WallNanos::from_nanos(12_000));
            ws.synced.crdt.set_ui(
                "phone-plugin",
                "pin",
                Some(serde_json::json!(true)),
                phone_id,
                phone_stamp,
            );
            let synced = &mut ws.synced;
            synced.crdt.project_ui(&mut synced.ui_state);
            ((), Vec::new())
        });

        // The host registers a new agent between snapshots.
        host_synced.catalog.owners.as_mut().unwrap().agents.insert(
            "0199b283-f06a-722b-8c75-476700ee0004".parse().unwrap(),
            heiko_ui_state::catalog::OwnerInfo::new("Agent 2"),
        );

        // 3. Class B Runs: host deletes `r-stale`, edits `r-keep`, adds `r-missed`.
        host_synced
            .runs
            .retain(|r| r.id != AgentRunId("r-stale".into()));
        host_synced.runs[0].title = "Updated Title".to_owned();
        host_synced.runs.push(test_run(
            "r-missed",
            "Missed Run",
            "missed body",
        ));

        host_synced.catalog.person = "Updated profile".into();

        // Run production heartbeat + Merkle reconciliation loop on `PhoneRuneState`.
        let rounds =
            run_in_process_reconciliation(&mut phone, &mut host_synced);
        assert!(rounds >= 1);

        let final_host_root = ClassBMerkle::from_synced(&host_synced)
            .root_digest(&host_synced.crdt, &DotContext::new());
        let final_phone_root =
            phone.shell.with_workspace(|ws| ws.root_digest());
        assert_eq!(final_phone_root.crdt_state, final_host_root.crdt_state);
        assert_eq!(final_phone_root.catalog, final_host_root.catalog);
        assert_eq!(final_phone_root.runs, final_host_root.runs);

        // Bidirectional Class A merge: host received phone's local edit AND phone
        // received host's drifted draft.
        assert_eq!(
            host_synced.ui_state.get("phone-plugin", "pin"),
            Some(&serde_json::json!(true))
        );
        assert_eq!(phone.shell.composer_text(), "Host drifted draft");
        phone.shell.with_workspace(|ws| {
            assert_eq!(ws.synced.catalog.owners().count(), 2);
            assert_eq!(ws.synced.runs.len(), 2);
            assert!(
                ws.synced.runs.iter().any(|r| r.id.0.as_ref() == "r-missed")
            );
            assert!(
                !ws.synced.runs.iter().any(|r| r.id.0.as_ref() == "r-stale")
            );
            assert_eq!(ws.synced.catalog.person, "Updated profile");
        });

        // A follow-up heartbeat now emits ZERO anti-entropy requests.
        phone.apply_remote_out(RemoteOut::RootHeartbeat {
            generation: 10,
            root: final_host_root,
        });
        assert!(phone.take_pending_ups().is_empty());
    }

    #[hegel::test(test_cases = 80)]
    fn phone_rune_state_replica_lifecycle_and_reconciliation_model(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        use heiko_crdt::dot::{DotContext, HlcClock};
        use heiko_ui_state::{
            class_a::COMPOSER_DRAFT_PLUGIN,
            class_b::{ClassBMerkle, PersistedReplica},
            workspace::Synced,
        };

        struct HostModel {
            id: heiko_crdt::dot::ReplicaId,
            hlc: HlcClock,
            synced: Synced,
            tag: &'static str,
        }

        impl HostModel {
            fn new(seed: u8, tag: &'static str) -> Self {
                let id = test_replica_id(seed);
                Self {
                    id,
                    hlc: HlcClock::new(id),
                    synced: Synced::default(),
                    tag,
                }
            }
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let mut hosts = [HostModel::new(1, "A"), HostModel::new(2, "B")];
        let mut active_host: usize = 0;
        let mut phone = PhoneRuneState::new("Pixel 9");
        phone.shell.navigate_workspace(Route::NewRun);

        let steps = tc.draw(gs::integers::<usize>().min_value(3).max_value(18));
        let mut clock_ns = 1_000u64;

        for step_idx in 0..steps {
            clock_ns += 100;
            let op = tc.draw(gs::integers::<u8>().max_value(6));
            match op {
                // 0: Mutate active host's runs & optionally drop live update (creating drift).
                0 => {
                    let host = &mut hosts[active_host];
                    let slot = tc.draw(gs::integers::<u8>().max_value(3));
                    let run_id = format!("{}-r{slot}", host.tag);
                    let remove = tc.draw(gs::booleans());
                    if remove {
                        host.synced.runs.retain(|r| r.id.0.as_ref() != run_id);
                    } else {
                        let body = format!("body-{}-{step_idx}", host.tag);
                        host.synced.runs.retain(|r| r.id.0.as_ref() != run_id);
                        host.synced
                            .runs
                            .push(test_run(&run_id, &run_id, &body));
                    }
                    let deliver_live = tc.draw(gs::booleans());
                    if deliver_live {
                        phone.apply_remote_out(RemoteOut::Host(
                            HostUpdate::Snapshot(Box::new(host.synced.clone())),
                        ));
                    }
                }
                // 1: Mutate active host's Class A draft & plugin UI (optionally dropped).
                1 => {
                    let host = &mut hosts[active_host];
                    let stamp = host.hlc.tick(WallNanos::from_nanos(clock_ns));
                    let draft = format!("draft-{}-{step_idx}", host.tag);
                    host.synced.crdt.set_ui(
                        COMPOSER_DRAFT_PLUGIN,
                        "draft.new.personal",
                        Some(serde_json::json!(draft)),
                        host.id,
                        stamp,
                    );
                    host.synced.crdt.set_ui(
                        format!("plugin-{}", host.tag),
                        "k",
                        Some(serde_json::json!(step_idx)),
                        host.id,
                        stamp,
                    );
                    host.synced.crdt.project_ui(&mut host.synced.ui_state);
                    let deliver_live = tc.draw(gs::booleans());
                    if deliver_live {
                        phone.apply_remote_out(RemoteOut::Host(
                            HostUpdate::ClassADelta(Box::new(
                                host.synced.crdt.clone(),
                            )),
                        ));
                    }
                }
                // Catalog changes may be lost before the next heartbeat.
                2 => {
                    let host = &mut hosts[active_host];
                    host.synced.catalog.person =
                        format!("{}-person-{step_idx}", host.tag);
                    if tc.draw(gs::booleans()) {
                        phone.apply_remote_out(RemoteOut::Host(
                            HostUpdate::catalog(host.synced.catalog.clone()),
                        ));
                    }
                }
                3 => {
                    let host = &mut hosts[active_host];
                    run_in_process_reconciliation(&mut phone, &mut host.synced);
                    let host_root = ClassBMerkle::from_synced(&host.synced)
                        .root_digest(&host.synced.crdt, &DotContext::new());
                    let phone_root =
                        phone.shell.with_workspace(|ws| ws.root_digest());
                    assert_eq!(phone_root.crdt_state, host_root.crdt_state);
                    assert_eq!(phone_root.catalog, host_root.catalog);
                    assert_eq!(phone_root.runs, host_root.runs);
                }
                // 4: Persist replica to disk and reopen offline via RestoreReplica.
                4 => {
                    let before_root =
                        phone.shell.with_workspace(|ws| ws.root_digest());
                    let before_hlc =
                        phone.shell.with_workspace(|ws| ws.hlc().last());
                    let persisted = phone.shell.phone_replica();
                    persisted.store(dir.path()).expect("store replica.cbor");

                    let loaded = PersistedReplica::load(dir.path())
                        .expect("load replica.cbor");
                    let expected_replica_id = loaded.hlc.replica();
                    let mut reopened = PhoneRuneState::new("Pixel 9");
                    reopened.shell.navigate_workspace(Route::NewRun);
                    reopened.apply_remote_out(RemoteOut::RestoreReplica(
                        Box::new(loaded),
                    ));
                    reopened.shell.with_workspace(|ws| {
                        assert_eq!(ws.replica(), expected_replica_id);
                        assert!(
                            (ws.hlc().last().wall, ws.hlc().last().logical)
                                >= (before_hlc.wall, before_hlc.logical)
                        );
                        let after_root = ws.root_digest();
                        assert_eq!(
                            after_root.crdt_state,
                            before_root.crdt_state
                        );
                        assert_eq!(after_root.catalog, before_root.catalog);
                        assert_eq!(after_root.runs, before_root.runs);
                    });
                    phone = reopened;
                }
                // 5: Switch hosts (A <-> B) via ResetWorkspace and verify zero leakage.
                5 => {
                    let prev_tag = hosts[active_host].tag;
                    active_host = 1 - active_host;
                    phone.apply_remote_out(RemoteOut::ResetWorkspace);
                    phone.shell.with_workspace(|ws| {
                        assert!(ws.synced.runs.is_empty());
                        assert!(ws.synced.crdt.is_empty());
                        assert!(
                            !ws.synced.catalog.person.starts_with(prev_tag)
                        );
                        assert_eq!(ws.hlc().last().wall, WallNanos::ZERO);
                    });
                    let next = &hosts[active_host];
                    phone.apply_remote_out(RemoteOut::Host(
                        HostUpdate::Snapshot(Box::new(next.synced.clone())),
                    ));
                    phone.shell.with_workspace(|ws| {
                        let leaked_plugin = format!("plugin-{prev_tag}");
                        assert!(
                            !ws.synced
                                .crdt
                                .ui
                                .iter()
                                .any(|((p, _), _)| p == &leaked_plugin),
                            "previous host {prev_tag} CRDT leaked after ResetWorkspace"
                        );
                        assert!(
                            !ws.synced
                                .runs
                                .iter()
                                .any(|r| r.id.0.starts_with(&format!("{prev_tag}-"))),
                            "previous host {prev_tag} run leaked after ResetWorkspace"
                        );
                    });
                }
                // 6: Same-host reconnect (Snapshot without ResetWorkspace) retains local Class A.
                _ => {
                    let local_key = format!("local-{step_idx}");
                    phone.shell.update_workspace(|ws| {
                        let rid = ws.replica();
                        let stamp = HlcClock::new(rid)
                            .tick(WallNanos::from_nanos(clock_ns + 50));
                        ws.synced.crdt.set_ui(
                            "phone-local",
                            local_key.clone(),
                            Some(serde_json::json!("kept")),
                            rid,
                            stamp,
                        );
                        let synced = &mut ws.synced;
                        synced.crdt.project_ui(&mut synced.ui_state);
                        ((), Vec::new())
                    });
                    let host = &hosts[active_host];
                    phone.apply_remote_out(RemoteOut::Host(
                        HostUpdate::Snapshot(Box::new(host.synced.clone())),
                    ));
                    phone.shell.with_workspace(|ws| {
                        assert_eq!(
                            ws.synced.ui_state.get("phone-local", &local_key),
                            Some(&serde_json::json!("kept"))
                        );
                    });
                }
            }
        }
    }

    /// Regression for #66: after a snapshot, applying streamed text
    /// and a terminal `RunEnd` event using only the live delta feed
    /// (`RemoteMachine` -> `PhoneRuneState`), flushing persistence, and
    /// restarting the real phone offline must retain the current transcript,
    /// title, and terminal run status.
    #[test]
    fn offline_phone_restart_retains_streamed_text_title_and_terminal_status() {
        use heiko_agent::event::{RunEvent, StopReason};
        use heiko_crdt::dot::{DotContext, ReplicaId};
        use heiko_remote::{
            Credentials,
            Down,
            FeedCursor,
            Fingerprint,
            Payload,
            outbox::Outbox,
        };
        use heiko_ui_state::{
            remote::{From, MachineEvent, RemoteMachine},
            view::RunStatus,
            workspace::Synced,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        let make_platform = || Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "Pixel 9".to_owned(),
        };

        let feed = ReplicaId::from_bytes([33; 16]);
        let creds = Credentials {
            version: 1,
            host_id: ReplicaId::from_bytes([1; 16]),
            host: "desk".into(),
            address: "127.0.0.1:7443".parse().unwrap(),
            fingerprint: Fingerprint([2; 32]),
            device: "d".repeat(22),
            token: "t".repeat(43),
        };
        let (mut machine, _) = RemoteMachine::boot(
            "Pixel 9".into(),
            Some(creds),
            Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
            None,
        );
        let session = From::Session(machine.session_gen());
        machine.handle(MachineEvent::SessionConnected {
            from: session,
            conn_id: 1,
            executed: DotContext::new(),
        });

        let mut phone =
            PhoneRuneState::connect(make_platform()).expect("connect 1");

        // 1. Initial snapshot with a running run.
        let run_id = AgentRunId("r-stream".into());
        let mut initial_run = test_run("r-stream", "Initial Title", "prompt");
        initial_run.status = RunStatus::Running;
        let mut synced = Synced::default();
        synced.runs.push(initial_run);

        let snap_body =
            Payload::encode(&HostUpdate::Snapshot(Box::new(synced))).unwrap();
        let step_snap = machine.handle(MachineEvent::SessionDown {
            from: session,
            cursor: Some(FeedCursor { feed, seq: 1 }),
            down: Down::Snapshot {
                seq: 1,
                bodies: vec![snap_body],
            },
        });
        for out in step_snap.outs {
            phone.apply_remote_out(out);
        }

        // 2. Live delta feed only: streamed text and terminal RunEnd.
        let deltas = [
            HostUpdate::Event(RunEvent::TextDelta {
                run: run_id.clone(),
                delta: "streamed offline answer".into(),
            }),
            HostUpdate::Event(RunEvent::RunEnd {
                run: run_id.clone(),
                stop: StopReason::Stop,
                cost: 0.02,
            }),
        ];
        for (idx, update) in deltas.into_iter().enumerate() {
            let seq = 2 + idx as u64;
            let body = Payload::encode(&update).unwrap();
            let step = machine.handle(MachineEvent::SessionDown {
                from: session,
                cursor: Some(FeedCursor { feed, seq }),
                down: Down::Message { seq, body },
            });
            for out in step.outs {
                phone.apply_remote_out(out);
            }
        }

        // Flush coalesced background persistence and shut down.
        phone.stop();

        // Restart real phone offline from the same storage directory.
        let mut restarted =
            PhoneRuneState::connect(make_platform()).expect("connect 2");
        restarted.shell.with_workspace(|ws| {
            let run = ws
                .synced
                .runs
                .iter()
                .find(|r| r.id == run_id)
                .expect("streamed run must exist after offline restart");
            assert_eq!(run.title, "Initial Title");
            assert!(
                !run.status.is_live(),
                "terminal status must be persisted, got {:?}",
                run.status
            );
            let transcript_text: String = run
                .items
                .iter()
                .map(|item| format!("{item:?}"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                transcript_text.contains("streamed offline answer"),
                "streamed text missing after offline restart: {transcript_text}"
            );
        });
        restarted.stop();
    }

    #[test]
    fn phone_bridge_polls_borrowed_shell_directly_without_cloning() {
        let dir = tempfile::tempdir().expect("tempdir");
        let PhoneRuneState {
            mut shell,
            mut bridge,
        } = PhoneRuneState::connect(Platform {
            dir: dir.path().to_path_buf(),
            scan: Arc::new(|| Ok(None)),
            name: "Split Bridge".to_owned(),
        })
        .expect("connect remote driver");
        assert!(bridge.apply_remote_out(
            &mut shell,
            RemoteOut::Host(HostUpdate::Run(Box::new(test_run(
                "direct-run",
                "Direct Poll Run",
                "borrowed shell body",
            )))),
        ));
        assert!(shell.with_workspace(|ws| {
            ws.synced
                .runs
                .iter()
                .any(|run| run.id.0.as_ref() == "direct-run")
        }));
        shell.navigate_workspace(Route::Run(AgentRunId("direct-run".into())));
        shell.set_composer_text("borrowed submit");
        shell.take_workspace_events();
        shell.apply(ShellAction::SubmitPrompt);
        assert!(bridge.poll(&mut shell));
        assert!(shell.peek_workspace_events().is_empty());
        bridge.stop();
    }

    #[test]
    fn job_tracker_app_replicates_new_applications_between_desktop_and_phone() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use heiko_agents::{
            Act,
            AgentId,
            AgentName,
            Agents,
            NAME,
            Purpose,
            Settings,
            env::Env,
        };
        use heiko_net::secrets::SecretStore;
        use heiko_testing::block_on_io;
        use heiko_ui_plugin::{
            Conversations,
            SavedSettings,
            agents::{Actor, AgentsControl, Command},
            client_surface::PluginActionFinished,
            luau::LuauPackages,
            registry::HostFuture,
        };
        use heiko_ui_state::catalog::OwnerCatalog;
        use serde_json::{Value, json};

        const DESKTOP_VIEWPORT: (f32, f32) = (1280.0, 840.0);

        struct JobTrackerEnv {
            secrets_dir: std::path::PathBuf,
            packages: Arc<dyn LuauPackages>,
            refreshes: AtomicUsize,
        }

        impl Env for JobTrackerEnv {
            fn refresh(&self) {
                self.refreshes.fetch_add(1, Ordering::SeqCst);
            }
            fn saved_settings(&self) -> Option<&SavedSettings> {
                None
            }
            fn used_since(
                &self,
                _agent: AgentId,
                _since: i64,
            ) -> HostFuture<'_, anyhow::Result<u64>> {
                Box::pin(async { Ok(0) })
            }
            fn conversations(&self) -> Option<Arc<dyn Conversations>> {
                None
            }
            fn secrets(&self, agent: AgentId) -> SecretStore {
                SecretStore::new(self.secrets_dir.join(agent.to_string()))
            }
            fn call_tool<'a>(
                &'a self,
                _access: &'a heiko_ui_plugin::agents::ServerAccess,
                _name: &'a str,
                _args: Value,
            ) -> HostFuture<'a, Result<Value, String>> {
                Box::pin(async { Err("no tools in test".into()) })
            }
            fn luau_packages(&self) -> Option<Arc<dyn LuauPackages>> {
                Some(self.packages.clone())
            }
        }

        const JOB_TRACKER_APP: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui

return {
    init = function()
        return { applications = array({}) }
    end,
    view = function(data)
        local list = data.applications or {}
        local content
        if #list == 0 then
            content = ui.empty("No applications yet")
        else
            local rows = {}
            for _, item in list do
                table.insert(rows, {
                    ui.text(item.company),
                    ui.text(item.role),
                    ui.badge(item.status),
                })
            end
            content = ui.table({ "Company", "Role", "Status" }, rows)
        end
        return {
            title = "Job tracker",
            pages = {
                {
                    title = "Applications",
                    body = ui.stack({
                        ui.card({
                            ui.input("company", { placeholder = "Company" }),
                            ui.input("role", { placeholder = "Role" }),
                            ui.button("Add application", "add", {}, "primary"),
                        }),
                        content,
                    }),
                },
            },
        }
    end,
    update = function(data, action, _args, fields)
        if action ~= "add" then
            return data
        end
        local company = heiko.args.trim(fields.company or "")
        local role = heiko.args.trim(fields.role or "")
        if company == "" or role == "" then
            error("Company and role are required", 0)
        end
        local apps = data.applications or {}
        table.insert(apps, {
            company = company,
            role = role,
            status = "Applied",
        })
        data.applications = array(apps)
        return data
    end,
}
"#;

        let dir = tempfile::tempdir().expect("tempdir");
        let env = Arc::new(JobTrackerEnv {
            secrets_dir: dir.path().join("secrets"),
            packages: Arc::new(heiko_luau_plugins::LuauPackageRuntime),
            refreshes: AtomicUsize::new(0),
        });
        let clock = Arc::new(heiko_clock::SystemClock);

        let (agents, agent_id) = block_on_io(async {
            let agents = Agents::at(
                dir.path().to_owned(),
                dir.path().join("state"),
                env.clone(),
                clock,
            )
            .await
            .expect("open agents host");
            let identity = agents
                .roster()
                .create(
                    AgentName::try_from("career".to_owned()).unwrap(),
                    Purpose::try_from("Track job applications".to_owned())
                        .unwrap(),
                    Default::default(),
                    Settings::default(),
                )
                .await
                .expect("create career agent");
            let client = agents.downgrade();
            let draft = client
                .call(
                    Actor::direct(identity.id),
                    None,
                    Command::Workspace(
                        serde_json::from_value(
                            json!({"op": "read", "app": "jobs"}),
                        )
                        .unwrap(),
                    ),
                )
                .await
                .expect("read app draft");
            let saved = client
                .call(
                    Actor::direct(identity.id),
                    None,
                    Command::Workspace(
                        serde_json::from_value(json!({
                            "op": "save",
                            "revision": draft["revision"],
                            "files": { "app.luau": JOB_TRACKER_APP },
                        }))
                        .unwrap(),
                    ),
                )
                .await
                .expect("save job tracker app");
            agents
                .registry()
                .publish_app(
                    identity.id,
                    serde_json::from_value(saved["revision"].clone()).unwrap(),
                )
                .await
                .expect("publish job tracker app");
            (agents, identity.id)
        });

        let mut desktop = RuneShellState::new(DESKTOP_VIEWPORT.0);
        desktop.start_embedded_phone_client_root();
        let mut phone = PhoneRuneState::new_with_embedded_client("phone");
        phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope(1))));

        let sync_catalog =
            |agents: &Agents,
             desktop: &mut RuneShellState,
             phone: &mut PhoneRuneState| {
                let overview = block_on_io(agents.overview());
                let mut catalog = Catalog {
                    owners: Some(OwnerCatalog::new([(
                        agent_id.scope(),
                        "career",
                    )])),
                    ..Catalog::default()
                };
                catalog
                    .plugin_data
                    .insert(NAME.into(), json!(overview).into());
                desktop.apply_host_update(
                    &HostUpdate::catalog(catalog.clone()),
                    1,
                );
                let for_phone = HostUpdate::catalog(catalog)
                    .for_phones()
                    .expect("catalog projects to phone");
                phone.apply_remote_out(RemoteOut::Host(for_phone));
            };

        let run_in =
            |shell: &mut RuneShellState,
             viewport: (f32, f32),
             act: &mut dyn FnMut(&mut RuneScreenRunner)| {
                let mut runner = RuneScreenRunner::new(shell.clone(), viewport);
                act(&mut runner);
                *shell = runner.state().clone();
            };

        let has_text = |shell: &mut RuneShellState,
                        viewport: (f32, f32),
                        needle: &str|
         -> bool {
            let mut found = false;
            run_in(shell, viewport, &mut |runner| {
                found = runner.elements().iter().any(|el| {
                    !el.exiting
                        && (el
                            .text
                            .as_deref()
                            .is_some_and(|t| t.contains(needle))
                            || el
                                .label
                                .as_deref()
                                .is_some_and(|l| l.contains(needle)))
                });
            });
            found
        };

        let fill_and_add = |shell: &mut RuneShellState,
                            viewport: (f32, f32),
                            company: &str,
                            role: &str| {
            run_in(shell, viewport, &mut |runner| {
                runner.scroll_into_view("app-field-company");
                runner.click("app-field-company").expect("focus company");
                runner.ime(rune::Ime::Commit(company.to_owned()));
                runner.scroll_into_view("app-field-role");
                runner.click("app-field-role").expect("focus role");
                runner.ime(rune::Ime::Commit(role.to_owned()));
                let add_key = runner
                    .elements()
                    .iter()
                    .find(|el| {
                        !el.exiting
                            && el.role == "button"
                            && el.label.as_deref() == Some("Add application")
                    })
                    .and_then(|el| el.key.clone())
                    .expect("Add application button");
                runner.scroll_into_view(&add_key);
                runner.click(&add_key).expect("click Add application");
            });
        };

        let take_plugin_act = |shell: &mut RuneShellState| {
            let acts: Vec<_> = shell
                .take_workspace_events()
                .into_iter()
                .filter_map(|event| match event {
                    WorkspaceEvent::Command(HostCommand::PluginAct {
                        plugin,
                        action,
                        request: Some(request),
                        ..
                    }) if plugin == NAME => Some((request, action)),
                    _ => None,
                })
                .collect();
            assert_eq!(acts.len(), 1, "expected 1 PluginAct, got {acts:?}");
            acts.into_iter().next().unwrap()
        };

        // Initial sync: both desktop and phone open "Job tracker" and see empty state.
        sync_catalog(&agents, &mut desktop, &mut phone);
        run_in(&mut desktop, DESKTOP_VIEWPORT, &mut |runner| {
            let key = runner
                .elements()
                .iter()
                .find(|el| {
                    !el.exiting
                        && el.role == "button"
                        && el.label.as_deref() == Some("career")
                })
                .and_then(|el| el.key.clone())
                .expect("career sidebar entry");
            runner.click(&key).expect("open career agent on desktop");
        });
        phone.shell.select_owner(agent_id.scope());
        phone.shell.navigate_workspace(Route::Home);
        click_phone_button(&mut phone, "More");
        click_phone_button(&mut phone, "Job tracker");

        assert!(has_text(
            &mut desktop,
            DESKTOP_VIEWPORT,
            "No applications yet"
        ));
        assert!(has_text(
            &mut phone.shell,
            PHONE_VIEWPORT,
            "No applications yet"
        ));

        // 1) Desktop adds "Acme Corp" / "Staff Engineer" -> host executes -> phone replicates it.
        desktop.take_workspace_events();
        let refreshes_before = env.refreshes.load(Ordering::SeqCst);
        fill_and_add(
            &mut desktop,
            DESKTOP_VIEWPORT,
            "Acme Corp",
            "Staff Engineer",
        );
        let (req1, act1) = take_plugin_act(&mut desktop);
        block_on_io(agents.act(serde_json::from_value::<Act>(act1).unwrap()))
            .expect("host executes desktop submit_app");
        assert!(
            env.refreshes.load(Ordering::SeqCst) > refreshes_before,
            "host must trigger catalog refresh after submit_app"
        );
        desktop.apply_host_update(
            &HostUpdate::PluginActionFinished(PluginActionFinished {
                plugin: NAME.into(),
                request: req1,
                error: None,
            }),
            1,
        );
        sync_catalog(&agents, &mut desktop, &mut phone);

        assert!(has_text(&mut desktop, DESKTOP_VIEWPORT, "Acme Corp"));
        assert!(has_text(&mut desktop, DESKTOP_VIEWPORT, "Staff Engineer"));
        assert!(
            has_text(&mut phone.shell, PHONE_VIEWPORT, "Acme Corp"),
            "phone did not replicate Acme Corp from desktop"
        );
        assert!(
            has_text(&mut phone.shell, PHONE_VIEWPORT, "Staff Engineer"),
            "phone did not replicate Staff Engineer from desktop"
        );
        assert!(!has_text(
            &mut phone.shell,
            PHONE_VIEWPORT,
            "No applications yet"
        ));

        // 2) Phone adds "Beta Labs" / "Founding Engineer" -> host executes -> both desktop and phone show both.
        phone.shell.take_workspace_events();
        let refreshes_before = env.refreshes.load(Ordering::SeqCst);
        fill_and_add(
            &mut phone.shell,
            PHONE_VIEWPORT,
            "Beta Labs",
            "Founding Engineer",
        );
        let (req2, act2) = take_plugin_act(&mut phone.shell);
        block_on_io(agents.act(serde_json::from_value::<Act>(act2).unwrap()))
            .expect("host executes phone submit_app");
        assert!(
            env.refreshes.load(Ordering::SeqCst) > refreshes_before,
            "host must trigger catalog refresh after phone submit_app"
        );
        phone.apply_remote_out(RemoteOut::Host(
            HostUpdate::PluginActionFinished(PluginActionFinished {
                plugin: NAME.into(),
                request: req2,
                error: None,
            }),
        ));
        sync_catalog(&agents, &mut desktop, &mut phone);

        for (name, shell, vp) in [
            ("desktop", &mut desktop, DESKTOP_VIEWPORT),
            ("phone", &mut phone.shell, PHONE_VIEWPORT),
        ] {
            assert!(
                has_text(shell, vp, "Acme Corp"),
                "{name} missing Acme Corp"
            );
            assert!(
                has_text(shell, vp, "Staff Engineer"),
                "{name} missing Staff Engineer"
            );
            assert!(
                has_text(shell, vp, "Beta Labs"),
                "{name} missing Beta Labs"
            );
            assert!(
                has_text(shell, vp, "Founding Engineer"),
                "{name} missing Founding Engineer"
            );
            let runner = RuneScreenRunner::new(shell.clone(), vp);
            let overflow = runner.overflow_boxes();
            assert!(
                overflow.is_empty(),
                "{name} layout overflow: {overflow:?}"
            );
        }
    }
}
