//! Cross-platform Rune phone frontend for Heiko.
//!
//! Wires [`heiko_ui_state::remote::drive`] (`RemoteChannels`), QR pairing frame
//! decoding ([`crate::qr::pairing_code`]), and [`heiko_ui_rune`] at phone
//! geometry (`390×844`, [`ShellLayout::Phone`]) for mobile and desktop testing.
//!
//! Unlike `android.rs`, this module compiles and tests natively on desktop
//! Linux as well as Android/iOS.

#![forbid(unsafe_code)]

use std::sync::{Mutex, OnceLock};

use heiko_agent::{
    event::{RunEvent, StopReason},
    tool::RunId as AgentRunId,
};
use heiko_remote::PairingCode;
use heiko_ui_data::theme::ToolKind;
use heiko_ui_kit_rune::assets::with_heiko_fonts;
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    ModelEntry,
    PluginEntry,
    ProjectSummary,
    RepoEntry,
    RunStatus,
    RunSummary,
    RuneShellState,
    ShellAction,
    ShellCommand,
    ShellLayout,
    ShellRoute,
    SpineStep,
    SpineStepState,
    TranscriptItem,
    handle_key,
    view,
};
use heiko_ui_state::{
    catalog::Catalog,
    models::{Effort, ModelChoice},
    pairing::{PairRequest, PairingUpdate},
    remote::{Platform, RemoteChannels, RemoteOut, drive},
    update::HostUpdate,
    view::{Item, RunStatus as HostRunStatus, RunView, ToolCard, ToolState},
    workspace::WorkspaceEvent,
};
use rune::{App, AppSpec, Tx, Waker};

use crate::qr::{Frame, pairing_code};

/// Standard phone viewport dimensions in logical pixels (`390×844`).
pub const PHONE_VIEWPORT: (f32, f32) = (390.0, 844.0);
const MIN_PHONE_SIZE: (f32, f32) = (320.0, 560.0);

/// Cross-platform Rune phone shell state bridging [`RuneShellState`],
/// [`RemoteChannels`], and QR pairing frame decoding.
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
    /// Creates an unconnected phone state sized at [`PHONE_VIEWPORT`].
    pub fn new(phone_name: impl Into<String>) -> Self {
        let mut shell = RuneShellState::new(PHONE_VIEWPORT.0);
        shell.apply(ShellAction::Resize(PHONE_VIEWPORT.0));
        shell.take_events();
        shell.drain_commands();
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
    /// and forwards any queued [`ShellCommand`]s to `RemoteChannels::events_tx`.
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
        self.forward_shell_commands();
        changed
    }

    /// Applies one [`RemoteOut`] event from the remote driver to the phone shell.
    pub fn apply_remote_out(&mut self, out: RemoteOut) -> bool {
        match out {
            RemoteOut::PhoneName(name) => {
                self.phone_name = name;
                true
            }
            RemoteOut::StartPairing(_step) => {
                self.shell.apply(ShellAction::Navigate(ShellRoute::Pairing));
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
                apply_host_update(&mut self.shell, update)
            }
            RemoteOut::Alert { title, message } => {
                self.last_alert = Some((title, message));
                true
            }
            RemoteOut::ResetCrdt => {
                self.shell.runs.clear();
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

    fn forward_shell_commands(&mut self) {
        let commands = self.shell.drain_commands();
        let Some(remote) = &self.remote else {
            return;
        };
        let choice = default_model_choice(&self.shell);
        for command in commands {
            match command {
                ShellCommand::NewRun { project_id, prompt } => {
                    let project = project_id
                        .or_else(|| self.shell.selected_project.clone())
                        .map(ProjectId)
                        .unwrap_or_default();
                    remote.events_tx.send(WorkspaceEvent::NewRun {
                        prompt,
                        model: choice.clone(),
                        project,
                        images: Vec::new(),
                        issue: None,
                    });
                }
                ShellCommand::SendMessage { run_id, prompt } => {
                    remote.events_tx.send(WorkspaceEvent::Say {
                        run: AgentRunId(run_id.into()),
                        text: prompt,
                        model: choice.clone(),
                        images: Vec::new(),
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
    _tx: &mut Tx,
) -> bool {
    if let Ok(mut slot) = phone_bridge_slot().lock()
        && let Some(bridge) = slot.as_mut()
    {
        std::mem::swap(&mut bridge.state.shell, shell);
        let changed = bridge.state.poll();
        std::mem::swap(&mut bridge.state.shell, shell);
        return changed;
    }
    false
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

fn apply_pairing_update(state: &mut PhoneRuneState, update: PairingUpdate) {
    match update {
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
            if state.shell.route == ShellRoute::Pairing {
                state.shell.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }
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
            if count > 0 {
                state.connection_status = format!("{count} unsent");
            }
        }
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
    ModelChoice::new(model, Effort::Auto)
}

fn apply_host_update(state: &mut RuneShellState, update: HostUpdate) -> bool {
    match update {
        HostUpdate::Catalog(catalog) => {
            apply_catalog(state, &catalog);
            true
        }
        HostUpdate::History(runs) => {
            state.runs = runs.iter().map(project_run_view).collect();
            refresh_project_counts(state);
            true
        }
        HostUpdate::Run(view) => {
            upsert_run(state, project_run_view(&view));
            refresh_project_counts(state);
            true
        }
        HostUpdate::Event(event) => apply_run_event(state, event),
        HostUpdate::Titled { run, title } => {
            if let Some(summary) =
                state.runs.iter_mut().find(|r| r.id == run.0.as_ref())
            {
                summary.title = title;
                return true;
            }
            false
        }
        HostUpdate::Resumed { run, prompt, .. } => {
            if let Some(summary) =
                state.runs.iter_mut().find(|r| r.id == run.0.as_ref())
            {
                let msg_id = format!("m-user-{}", summary.transcript.len() + 1);
                summary.transcript.push(TranscriptItem::User {
                    id: msg_id,
                    author: "you".to_owned(),
                    body: prompt,
                });
                summary.status = RunStatus::Running;
                return true;
            }
            false
        }
        HostUpdate::HeikoTurn { run, prompt } => {
            if let Some(summary) =
                state.runs.iter_mut().find(|r| r.id == run.0.as_ref())
            {
                let msg_id =
                    format!("m-heiko-{}", summary.transcript.len() + 1);
                summary.transcript.push(TranscriptItem::Assistant {
                    id: msg_id,
                    agent: "heiko".to_owned(),
                    body: prompt,
                });
                summary.status = RunStatus::Running;
                return true;
            }
            false
        }
        _ => false,
    }
}

fn apply_catalog(state: &mut RuneShellState, catalog: &Catalog) {
    state.projects = catalog
        .projects
        .iter()
        .filter(|p| !p.hidden)
        .map(|p| ProjectSummary {
            id: p.id.0.clone(),
            name: p.name.clone(),
            repo_count: p.repos.len(),
            active_runs: 0,
        })
        .collect();
    if state.selected_project.is_none() {
        state.selected_project = state.projects.first().map(|p| p.id.clone());
    }
    state.repositories = catalog
        .repos
        .iter()
        .filter(|r| !r.hidden && r.kind.is_none())
        .map(|r| RepoEntry {
            name: r.name.clone(),
            branch: r.trunk.clone().unwrap_or_else(|| "main".to_owned()),
            changed_files: 0,
        })
        .collect();
    state.plugins = catalog
        .plugins
        .iter()
        .map(|p| PluginEntry {
            name: p.name.clone(),
            summary: p.description.clone(),
            enabled: true,
            accent: None,
        })
        .collect();
    let default_id = catalog
        .models
        .settings
        .defaults
        .iter()
        .find(|(agent, _)| agent == &catalog.agent)
        .map(|(_, choice)| choice.model.as_str());
    state.models = catalog
        .models
        .options
        .iter()
        .enumerate()
        .map(|(idx, option)| ModelEntry {
            id: option.id.clone(),
            name: option.name.clone().unwrap_or_else(|| option.id.clone()),
            provider: catalog.models.provider_label_for(&option.id).to_owned(),
            context_tokens: option.context,
            active: default_id.map(|id| id == option.id).unwrap_or(idx == 0),
        })
        .collect();
    refresh_project_counts(state);
}

fn refresh_project_counts(state: &mut RuneShellState) {
    for project in &mut state.projects {
        project.active_runs = state
            .runs
            .iter()
            .filter(|run| {
                run.project_id == project.id
                    && matches!(
                        run.status,
                        RunStatus::Running | RunStatus::Waiting
                    )
            })
            .count();
    }
}

fn upsert_run(state: &mut RuneShellState, summary: RunSummary) {
    if let Some(existing) = state.runs.iter_mut().find(|r| r.id == summary.id) {
        *existing = summary;
    } else {
        state.runs.insert(0, summary);
    }
}

fn project_run_view(view: &RunView) -> RunSummary {
    let status = match &view.status {
        HostRunStatus::Planning | HostRunStatus::Running => RunStatus::Running,
        HostRunStatus::Interrupted => RunStatus::Stopped,
        HostRunStatus::Finished(StopReason::Stop) => RunStatus::Done,
        HostRunStatus::Finished(StopReason::Cancelled) => RunStatus::Stopped,
        HostRunStatus::Finished(_) => RunStatus::Failed,
    };
    let mut step_index = 0usize;
    let mut transcript = Vec::new();
    for (idx, item) in view.items.iter().enumerate() {
        match item {
            Item::User(body) => transcript.push(TranscriptItem::User {
                id: format!("u-{idx}"),
                author: "you".to_owned(),
                body: body.clone(),
            }),
            Item::Text(body) | Item::Heiko(body) => {
                transcript.push(TranscriptItem::Assistant {
                    id: format!("a-{idx}"),
                    agent: view.agent.clone(),
                    body: body.clone(),
                });
            }
            Item::Tool(card) => {
                step_index += 1;
                transcript.push(TranscriptItem::Step {
                    id: card.call_id.clone(),
                    step: project_tool_card(step_index, card),
                });
            }
            _ => {}
        }
    }
    let repository = view
        .repos
        .first()
        .map(|repo| repo.0.clone())
        .unwrap_or_else(|| view.project.0.clone());
    RunSummary {
        id: view.id.0.to_string(),
        project_id: view.project.0.clone(),
        title: view.title.clone(),
        status,
        needs_attention: matches!(
            status,
            RunStatus::Waiting | RunStatus::Failed
        ),
        model: view.model.clone(),
        repository,
        branch: "main".to_owned(),
        tokens_used: view.usage.tokens,
        token_budget: 1_000_000,
        transcript,
    }
}

fn project_tool_card(index: usize, card: &ToolCard) -> SpineStep {
    let (state, receipt) = match &card.state {
        ToolState::Running => (SpineStepState::Running, String::new()),
        ToolState::Done { summary } => {
            (SpineStepState::Done, summary.clone().unwrap_or_default())
        }
        ToolState::Failed(err) => (SpineStepState::Failed, err.clone()),
        ToolState::Blocked { reason, .. } => {
            (SpineStepState::Refused, reason.clone())
        }
        ToolState::Flagged { plugin } => {
            (SpineStepState::WaitsOnYou, plugin.clone())
        }
    };
    SpineStep {
        index,
        kind: tool_kind_for(&card.tool),
        verb: card.tool.clone(),
        subject: card.summary.clone(),
        receipt,
        state,
    }
}

fn tool_kind_for(tool: &str) -> ToolKind {
    match tool {
        "read" | "list" => ToolKind::Look,
        "glob" | "grep" | "search" => ToolKind::Search,
        "write" | "edit" | "patch" => ToolKind::Change,
        "bash" | "exec" | "run" => ToolKind::Run,
        "ask" | "question" => ToolKind::People,
        _ => ToolKind::Reach,
    }
}

fn apply_run_event(state: &mut RuneShellState, event: RunEvent) -> bool {
    match event {
        RunEvent::TextDelta { run, delta, .. } => {
            if let Some(summary) =
                state.runs.iter_mut().find(|r| r.id == run.0.as_ref())
            {
                if let Some(TranscriptItem::Assistant { body, .. }) =
                    summary.transcript.last_mut()
                {
                    body.push_str(&delta);
                } else {
                    let msg_id =
                        format!("m-asst-{}", summary.transcript.len() + 1);
                    summary.transcript.push(TranscriptItem::Assistant {
                        id: msg_id,
                        agent: "heiko".to_owned(),
                        body: delta,
                    });
                }
                summary.status = RunStatus::Running;
                return true;
            }
            false
        }
        RunEvent::RunEnd { run, stop, .. } => {
            if let Some(summary) =
                state.runs.iter_mut().find(|r| r.id == run.0.as_ref())
            {
                summary.status = match stop {
                    StopReason::Stop => RunStatus::Done,
                    StopReason::Cancelled => RunStatus::Stopped,
                    _ => RunStatus::Failed,
                };
                return true;
            }
            false
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use heiko_ui_kit_rune::assets::{FAMILIES, FONTS, register_fonts};
    use heiko_ui_rune::{RuneScreenRunner, RunnerCommand, RunnerResponse};
    use rune::{Env, Runtime};

    use super::*;

    const SAMPLE_PAIRING_CODE: &str = "heiko-pair://100.84.12.7:7443?host=cfcosta-desk&fp=4f92d5185b9ee12467aaed3073b6f93c7fc205488bce115497da1d60a3e6296c&code=K7QM-2XPA";

    fn render_qr_luma(text: &str, scale: usize) -> (Vec<u8>, usize, usize) {
        let qr = qrcode::QrCode::new(text.as_bytes()).expect("encode qr");
        let quiet = 4usize;
        let modules = qr.width();
        let side = (modules + quiet * 2) * scale;
        let colors = qr.to_colors();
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
        let decoded = phone.scan_frame(frame);
        assert_eq!(decoded.as_deref(), Some(SAMPLE_PAIRING_CODE));
        assert_eq!(
            phone.last_scanned_code.as_deref(),
            Some(SAMPLE_PAIRING_CODE)
        );
        assert!(phone.connection_status.contains("cfcosta-desk"));
    }

    #[test]
    fn projects_host_catalog_and_alerts_onto_phone_shell() {
        let mut phone = PhoneRuneState::new("Pixel 9");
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
