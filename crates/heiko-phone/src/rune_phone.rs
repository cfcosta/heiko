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

use std::{
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_agent::tool::RunId as AgentRunId;
use heiko_remote::PairingCode;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    RuneShellState,
    ShellAction,
    ShellCommand,
    ShellLayout,
    ShellRoute,
    handle_key,
    view,
};
use heiko_ui_state::{
    models::ModelChoice,
    pairing::{PairRequest, PairingUpdate},
    remote::{Platform, RemoteChannels, RemoteOut, drive},
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::{App, AppSpec, Tx, Waker};

use crate::qr::{Frame, pairing_code};

/// Standard phone viewport dimensions in logical pixels (`390×844`).
pub const PHONE_VIEWPORT: (f32, f32) = (390.0, 844.0);
const MIN_PHONE_SIZE: (f32, f32) = (320.0, 560.0);

/// Cross-platform Rune phone shell state bridging a `HeadlessWorkspace`-backed
/// [`RuneShellState`], [`RemoteChannels`], and QR pairing frame decoding.
pub struct PhoneRuneState {
    pub shell: RuneShellState,
    pub phone_name: String,
    pub paired_computer: Option<String>,
    pub connection_status: String,
    pub last_scanned_code: Option<String>,
    pub last_alert: Option<(String, String)>,
    remote: Option<RemoteChannels>,
}

impl PhoneRuneState {
    /// Creates an unconnected, `HeadlessWorkspace`-backed phone state sized at
    /// [`PHONE_VIEWPORT`].
    pub fn new(phone_name: impl Into<String>) -> Self {
        let mut shell = RuneShellState::new_workspace(PHONE_VIEWPORT.0);
        shell.window_size = PHONE_VIEWPORT;
        shell.apply(ShellAction::Resize(PHONE_VIEWPORT.0));
        shell.take_events();
        shell.drain_commands();
        shell.take_workspace_events();
        Self {
            shell,
            phone_name: phone_name.into(),
            paired_computer: None,
            connection_status: "Not paired".to_owned(),
            last_scanned_code: None,
            last_alert: None,
            remote: None,
        }
    }

    /// Creates a sample phone state at [`PHONE_VIEWPORT`] for previews and tests.
    pub fn sample() -> Self {
        let mut shell = RuneShellState::sample();
        shell.apply(ShellAction::Resize(PHONE_VIEWPORT.0));
        shell.take_events();
        shell.drain_commands();
        Self {
            shell,
            phone_name: "Heiko Phone".to_owned(),
            paired_computer: Some("sample-host".to_owned()),
            connection_status: "Connected".to_owned(),
            last_scanned_code: None,
            last_alert: None,
            remote: None,
        }
    }

    /// Starts [`heiko_ui_state::remote::drive`] for `platform`, attaches its
    /// [`RemoteChannels`], and drains initial cold-start updates.
    pub fn connect(platform: Platform) -> std::io::Result<Self> {
        let name = platform.name.clone();
        let channels = drive(platform)?;
        let mut state = Self::new(name);
        state.remote = Some(channels);
        state.poll();
        Ok(state)
    }

    /// Whether a live [`RemoteChannels`] driver is attached.
    pub fn is_connected(&self) -> bool {
        self.remote.is_some()
    }

    /// Active responsive layout tier (always [`ShellLayout::Phone`] at `390×844`).
    pub const fn layout(&self) -> ShellLayout {
        self.shell.layout
    }

    /// Decodes a camera luminance [`Frame`] using [`crate::qr::pairing_code`].
    ///
    /// When a valid Heiko pairing QR code is found, records it in
    /// `last_scanned_code` and submits a pairing request to the attached remote
    /// driver (if any).
    pub fn scan_frame(&mut self, frame: Frame<'_>) -> Option<String> {
        let code_text = pairing_code(frame)?;
        self.last_scanned_code = Some(code_text.clone());
        if let Ok(parsed) = code_text.parse::<PairingCode>() {
            self.connection_status = format!("Pairing with {}", parsed.host);
            self.request_pair(PairRequest::Typed {
                address: parsed.address,
                secret: parsed.secret,
            });
        }
        Some(code_text)
    }

    /// Sends a [`PairRequest`] to the attached remote driver, if connected.
    pub fn request_pair(&self, request: PairRequest) {
        if let Some(remote) = &self.remote {
            remote.events_tx.pair(request);
        }
    }

    /// Drains all pending [`RemoteOut`] updates from `RemoteChannels::updates_rx`
    /// and forwards any queued [`WorkspaceEvent`]s / [`ShellCommand`]s to
    /// `RemoteChannels::events_tx`.
    ///
    /// Returns `true` when any update mutated the state.
    pub fn poll(&mut self) -> bool {
        let mut drained = Vec::new();
        if let Some(remote) = &mut self.remote {
            while let Ok(out) = remote.updates_rx.try_recv() {
                drained.push(out);
            }
        }
        let mut changed = false;
        for out in drained {
            if self.apply_remote_out(out) {
                changed = true;
            }
        }
        self.forward_events();
        changed
    }

    /// Applies one [`RemoteOut`] event from the remote driver to the
    /// `HeadlessWorkspace`-backed phone shell.
    pub fn apply_remote_out(&mut self, out: RemoteOut) -> bool {
        let now = now_nanos();
        match out {
            RemoteOut::PhoneName(name) => {
                self.phone_name = name;
                true
            }
            RemoteOut::StartPairing(step) => {
                self.shell.navigate_workspace(Route::Pair(step));
                self.connection_status = "Pairing required".to_owned();
                true
            }
            RemoteOut::Pairing(update) => {
                apply_pairing_update(self, update);
                true
            }
            RemoteOut::NavigateBack => {
                self.shell.apply(ShellAction::GoBack);
                true
            }
            RemoteOut::Host(update) => {
                self.shell.apply_host_update(&update, now);
                true
            }
            RemoteOut::Alert { title, message } => {
                self.last_alert = Some((title, message));
                true
            }
            RemoteOut::ResetCrdt => {
                self.shell.update_workspace(|ws| {
                    ws.synced.runs.clear();
                    ((), Vec::new())
                });
                self.shell.inbox.clear();
                true
            }
            RemoteOut::RestoreReplica(_)
            | RemoteOut::RestoreClassA(_)
            | RemoteOut::RootHeartbeat(_)
            | RemoteOut::MerkleReply { .. }
            | RemoteOut::MerklePut { .. }
            | RemoteOut::PersistReplica => false,
        }
    }

    /// Stops the attached remote driver and flushes pending CBOR persistence.
    pub fn stop(&mut self) {
        if let Some(remote) = self.remote.take() {
            remote.handle.stop();
        }
    }

    fn forward_events(&mut self) {
        let ws_events = self.shell.take_workspace_events();
        let commands = self.shell.drain_commands();
        let Some(remote) = &self.remote else {
            return;
        };
        for ev in ws_events {
            remote.events_tx.send(ev);
        }
        if commands.is_empty() {
            return;
        }
        let choice = default_model_choice(&self.shell);
        for command in commands {
            match command {
                ShellCommand::NewRun {
                    project_id,
                    prompt,
                    images,
                } => {
                    let project = project_id
                        .or_else(|| self.shell.selected_project.clone())
                        .map(ProjectId)
                        .unwrap_or_default();
                    remote.events_tx.send(WorkspaceEvent::NewRun {
                        prompt,
                        model: choice.clone(),
                        project,
                        images: images
                            .into_iter()
                            .map(heiko_ui_rune::ComposerImage::into_image_content)
                            .collect(),
                        issue: None,
                    });
                }
                ShellCommand::SendMessage {
                    run_id,
                    prompt,
                    images,
                } => {
                    remote.events_tx.send(WorkspaceEvent::Say {
                        run: AgentRunId(run_id.into()),
                        text: prompt,
                        model: choice.clone(),
                        images: images
                            .into_iter()
                            .map(heiko_ui_rune::ComposerImage::into_image_content)
                            .collect(),
                        class_a: None,
                    });
                }
                ShellCommand::StopRun { run_id } => {
                    remote.events_tx.send(WorkspaceEvent::Cancel {
                        run: AgentRunId(run_id.into()),
                    });
                }
                ShellCommand::SelectProject { project_id } => {
                    remote.events_tx.send(WorkspaceEvent::OpenProjects(vec![
                        ProjectId(project_id),
                    ]));
                }
                ShellCommand::RunSlashCommand { name, args } => {
                    let text = if args.is_empty() {
                        name
                    } else {
                        format!("{name} {args}")
                    };
                    if let ShellRoute::Run(run_id) = &self.shell.route {
                        remote.events_tx.send(WorkspaceEvent::Say {
                            run: AgentRunId(run_id.as_str().into()),
                            text,
                            model: choice.clone(),
                            images: Vec::new(),
                            class_a: None,
                        });
                    } else {
                        let project = self
                            .shell
                            .selected_project
                            .clone()
                            .map(ProjectId)
                            .unwrap_or_default();
                        remote.events_tx.send(WorkspaceEvent::NewRun {
                            prompt: text,
                            model: choice.clone(),
                            project,
                            images: Vec::new(),
                            issue: None,
                        });
                    }
                }
                ShellCommand::OpenRoute { .. } => {}
            }
        }
    }
}

impl Drop for PhoneRuneState {
    fn drop(&mut self) {
        self.stop();
    }
}

struct LivePhoneBridge {
    state: PhoneRuneState,
    waker: Option<Waker>,
}

static PHONE_BRIDGE: OnceLock<Mutex<Option<LivePhoneBridge>>> = OnceLock::new();

fn phone_bridge_slot() -> &'static Mutex<Option<LivePhoneBridge>> {
    PHONE_BRIDGE.get_or_init(|| Mutex::new(None))
}

fn setup_phone_bridge(_shell: &mut RuneShellState, waker: Waker) {
    if let Ok(mut slot) = phone_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
    {
        bridge.waker = Some(waker);
    }
}

fn poll_phone_bridge(
    shell: &mut RuneShellState,
    _now: f64,
    tx: &mut Tx,
) -> bool {
    let mut changed = false;
    if let Ok(mut slot) = phone_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
    {
        std::mem::swap(&mut bridge.state.shell, shell);
        changed = bridge.state.poll();
        std::mem::swap(&mut bridge.state.shell, shell);
    }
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
        bridge.state.stop();
    }
}

fn init_phone_shell() -> RuneShellState {
    PhoneRuneState::sample().shell.clone()
}

/// Builds the Rune [`AppSpec`] for Heiko's phone interface at [`PHONE_VIEWPORT`]
/// (`390×844`, [`ShellLayout::Phone`]) with Heiko's embedded fonts registered.
pub fn phone_app_spec() -> AppSpec<RuneShellState> {
    with_heiko_fonts(AppSpec::<RuneShellState> {
        min_size: Some(MIN_PHONE_SIZE),
        scenes: &[
            ("inbox", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }),
            ("pairing", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::Pairing));
            }),
            ("new_run", |s| {
                s.apply(ShellAction::Navigate(ShellRoute::NewRun));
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

/// Connects [`heiko_ui_state::remote::drive`] for `platform` and returns a
/// runnable Rune [`App`] configured for phone geometry.
pub fn phone_app(platform: Platform) -> std::io::Result<App<RuneShellState>> {
    let phone_state = PhoneRuneState::connect(platform)?;
    let initial_shell = phone_state.shell.clone();
    if let Ok(mut slot) = phone_bridge_slot().lock() {
        *slot = Some(LivePhoneBridge {
            state: phone_state,
            waker: None,
        });
    }
    Ok(App::new(phone_app_spec())
        .init(move || initial_shell)
        .on_quit(shutdown_phone_bridge))
}

fn now_nanos() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
}

fn apply_pairing_update(state: &mut PhoneRuneState, update: PairingUpdate) {
    match &update {
        PairingUpdate::Progress(progress) => {
            state.connection_status = format!("{progress:?}");
        }
        PairingUpdate::Reaching { address } => {
            state.connection_status = format!("Reaching {address}");
        }
        PairingUpdate::Paired(computer)
        | PairingUpdate::Connected(computer) => {
            state.paired_computer = Some(computer.name.clone());
            state.connection_status = format!("Connected to {}", computer.name);
        }
        PairingUpdate::Unreachable { computer, tries } => {
            state.paired_computer = Some(computer.name.clone());
            state.connection_status =
                format!("Unreachable: {} (attempt {tries})", computer.name);
        }
        PairingUpdate::Rejected {
            computer, reason, ..
        } => {
            state.paired_computer = Some(computer.name.clone());
            state.connection_status = format!("Rejected: {reason}");
        }
        PairingUpdate::Unsent(count) => {
            if *count > 0 {
                state.connection_status = format!("{count} unsent");
            }
        }
    }
    let was_pairing = state.shell.route == ShellRoute::Pairing;
    let connected = matches!(
        update,
        PairingUpdate::Paired(_) | PairingUpdate::Connected(_)
    );
    state.shell.update_workspace(|ws| {
        ws.pairing.update(update);
        ((), Vec::new())
    });
    if connected && was_pairing {
        state.shell.navigate_workspace(Route::Inbox {
            done: false,
            item: None,
        });
    }
}

fn default_model_choice(state: &RuneShellState) -> ModelChoice {
    let model = state
        .models
        .iter()
        .find(|m| m.active)
        .or_else(|| state.models.first())
        .map(|m| m.id.clone())
        .unwrap_or_default();
    ModelChoice::new(model, state.selected_effort)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heiko_ui_kit_rune::assets::{FAMILIES, FONTS, register_fonts};
    use heiko_ui_rune::{RuneScreenRunner, RunnerCommand, RunnerResponse};
    use heiko_ui_state::{catalog::Catalog, update::HostUpdate};
    use rune::{Env, Runtime};

    use super::*;

    const SAMPLE_PAIRING_CODE: &str = "heiko-pair://100.84.12.7:7443?host=cfcosta-desk&fp=4f92d5185b9ee12467aaed3073b6f93c7fc205488bce115497da1d60a3e6296c&code=K7QM-2XPA";

    fn render_qr_luma(payload: &str, scale: usize) -> (Vec<u8>, usize, usize) {
        let qr = qrcode::QrCode::new(payload.as_bytes()).expect("encode qr");
        let modules = qr.width();
        let colors = qr.to_colors();
        let quiet = 4;
        let side = (modules + 2 * quiet) * scale;
        let mut luma = vec![0xf0u8; side * side];
        for my in 0..modules {
            for mx in 0..modules {
                if colors[my * modules + mx] == qrcode::Color::Dark {
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = (mx + quiet) * scale + dx;
                            let y = (my + quiet) * scale + dy;
                            luma[y * side + x] = 0x10;
                        }
                    }
                }
            }
        }
        (luma, side, side)
    }

    #[test]
    fn phone_app_spec_uses_phone_geometry_and_heiko_fonts() {
        let spec = phone_app_spec();
        assert_eq!(spec.size, PHONE_VIEWPORT);
        assert_eq!(spec.fonts.len(), FONTS.len());
        assert_eq!(spec.families, FAMILIES);
        assert!(spec.on_key.is_some());
        assert!(spec.poll.is_some());
        assert!(spec.setup.is_some());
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

        let mut runner =
            RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        let RunnerResponse::Elements {
            elements,
            overflow_ids,
            ..
        } = runner.execute(RunnerCommand::Elements)
        else {
            panic!("expected Elements response");
        };
        assert!(!elements.is_empty());
        assert!(
            overflow_ids.is_empty(),
            "phone shell overflow: {overflow_ids:?}"
        );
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
        assert!(phone.shell.workspace_backed);
        assert_eq!(phone.layout(), ShellLayout::Phone);
        assert_eq!(phone.phone_name, "Pixel 9");
        assert_eq!(phone.shell.route, ShellRoute::Pairing);

        // Render the cold-start Pairing screen headlessly at 390x844.
        let mut runner =
            RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        let RunnerResponse::Elements { overflow_ids, .. } =
            runner.execute(RunnerCommand::Elements)
        else {
            panic!("expected Elements response");
        };
        assert!(
            overflow_ids.is_empty(),
            "cold-start pairing screen overflow: {overflow_ids:?}"
        );

        phone.stop();
        assert!(!phone.is_connected());
    }

    #[test]
    fn scans_qr_frame_and_records_pairing_code() {
        let (luma, width, height) = render_qr_luma(SAMPLE_PAIRING_CODE, 8);
        let frame = Frame::new(&luma, width, height, width).expect("frame");
        let mut phone = PhoneRuneState::new("Pixel 9");
        assert!(phone.shell.workspace_backed);
        let decoded = phone.scan_frame(frame);
        assert_eq!(decoded.as_deref(), Some(SAMPLE_PAIRING_CODE));
        assert_eq!(
            phone.last_scanned_code.as_deref(),
            Some(SAMPLE_PAIRING_CODE)
        );
        assert!(phone.connection_status.contains("cfcosta-desk"));
    }

    #[test]
    fn projects_host_catalog_and_alerts_onto_workspace_backed_phone_shell() {
        let mut phone = PhoneRuneState::new("Pixel 9");
        assert!(phone.shell.workspace_backed);
        let mut catalog = Catalog::default();
        catalog.projects.push(heiko_ui_state::catalog::Project::new(
            "heiko",
            "heiko",
            [],
        ));
        assert!(phone.apply_remote_out(RemoteOut::Host(HostUpdate::Catalog(
            Box::new(catalog)
        ))));
        assert_eq!(phone.shell.projects.len(), 1);
        assert_eq!(phone.shell.selected_project.as_deref(), Some("heiko"));

        assert!(phone.apply_remote_out(RemoteOut::Alert {
            title: "Sync".to_owned(),
            message: "Offline".to_owned(),
        }));
        assert_eq!(
            phone.last_alert,
            Some(("Sync".to_owned(), "Offline".to_owned()))
        );
    }
}
