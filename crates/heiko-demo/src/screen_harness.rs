//! Headless Rune [`ScreenRunner`] for Luau `t.screen` UI tests.
//!
//! Runs directly on [`heiko_ui_rune::RuneScreenRunner`],
//! [`heiko_ui_state::workspace::headless::HeadlessWorkspace`], and
//! [`heiko_ui_tree_rune::Draw`] with zero display-server dependencies.

use std::{
    fmt::Write as _,
    rc::Rc,
    sync::{Arc, Once, mpsc},
};

use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins_host::runtime::{ScreenRunner, ScreenSession};
use heiko_remote::Address;
use heiko_ui_client::{
    ContributionId,
    bundle::{Pin, Verified},
    release::{FORMAT, Notice, Release, required_grants},
};
use heiko_ui_data::{
    probe::{ProbeRect, ProbedBox, SCROLLER, runs_out_rect},
    theme::Palette,
};
use heiko_ui_kit_rune::assets::register_fonts;
use heiko_ui_plugin::tree::{Act as TreeAct, Node};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    ShellAction,
    ShellRoute,
    shell::root,
};
use heiko_ui_state::{
    pairing::{PairRequest, PairingUpdate},
    update::HostUpdate,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use heiko_ui_tree_rune::Draw;
use rune::{
    Cx,
    El,
    ElementInfo,
    Env,
    Key,
    KeyEvent,
    Mods,
    Runtime,
    ScrollSpec,
    col,
    el,
};
use serde_json::{Value, json};

mod agent_form;
mod mcp_summary;
mod phone_lists;
mod phone_navigation;
mod project_picker;
mod sidebar;

/// Observe the test queue independently of the transport's CBOR schema.
fn project_event(event: &WorkspaceEvent) -> Result<Value, serde_json::Error> {
    let mut event = match event {
        WorkspaceEvent::Pair(pair) => {
            let request = match pair {
                PairRequest::Scan => json!("Scan"),
                PairRequest::Typed { address, .. } => {
                    json!({"Typed": {"address": address.to_string()}})
                }
                PairRequest::Trust(_) => json!("Trust"),
                PairRequest::Name(name) => json!({"Name": name}),
                PairRequest::Retry => json!("Retry"),
                PairRequest::Discard(id) => json!({"Discard": id}),
                PairRequest::Cancel => json!("Cancel"),
            };
            return Ok(json!({"Pair": request}));
        }
        WorkspaceEvent::SyncClassA(state) => {
            return Ok(json!({"SyncClassA": {"empty": state.is_empty()}}));
        }
        event => event.clone(),
    };
    // Scalar stamps describe causality. The binary delta may have non-string
    // map keys. Tests read the actual edit from the containing Ui command.
    let class_a = match &mut event {
        WorkspaceEvent::Ui { class_a, .. }
        | WorkspaceEvent::PluginRecord { class_a, .. }
        | WorkspaceEvent::CloseRun { class_a, .. }
        | WorkspaceEvent::Say { class_a, .. }
        | WorkspaceEvent::SetDefaultModel { class_a, .. }
        | WorkspaceEvent::HideModel { class_a, .. }
        | WorkspaceEvent::HideProject { class_a, .. } => class_a.as_mut(),
        _ => None,
    };
    if let Some(class_a) = class_a {
        class_a.delta = None;
    }
    serde_json::to_value(event)
}

fn project_events(events: &[WorkspaceEvent]) -> Result<Value, String> {
    events
        .iter()
        .enumerate()
        .map(|(index, event)| {
            project_event(event).map_err(|error| {
                format!("could not project workspace event {index}: {error}")
            })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Value::Array)
}

const DEFAULT_WIDTH: f32 = 1440.0;
const DEFAULT_HEIGHT: f32 = 900.0;

static PLUGINS_INSTALLED: Once = Once::new();

pub(crate) fn ensure_plugins_installed() {
    PLUGINS_INSTALLED.call_once(|| {
        heiko_ui_state::plugins::install_if_unset(|| {
            heiko_plugins::plugins()
                .host(heiko_store_sqlite::SqliteHost)
                .host(heiko_luau_plugins_host::LuauPluginsHost)
        });
        let _ = heiko_luau_plugins_host::built_in::load_at_start();
    });
}

/// Selects and verifies the application root for each new test window.
#[derive(Clone, Default)]
pub enum ScreenRoot {
    #[default]
    Automatic,
    Native,
    Packaged(Verified),
    Archive {
        verified: Verified,
        contribution: ContributionId,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenPlatform {
    #[default]
    Desktop,
    Phone,
}

#[derive(Clone, Default)]
pub struct ScreenProfile {
    pub root: ScreenRoot,
    pub platform: ScreenPlatform,
}

impl ScreenProfile {
    fn requires_archive(&self) -> bool {
        matches!(
            self.root,
            ScreenRoot::Packaged(_) | ScreenRoot::Archive { .. }
        )
    }

    fn viewport(&self) -> (f32, f32) {
        match self.platform {
            ScreenPlatform::Desktop => (DEFAULT_WIDTH, DEFAULT_HEIGHT),
            ScreenPlatform::Phone => (390.0, 844.0),
        }
    }

    fn activate_packaged(
        &self,
        state: &mut RuneShellState,
        verified: &Verified,
    ) -> Result<(), String> {
        if self.platform == ScreenPlatform::Phone {
            state.start_phone_client_root(
                verified.as_bytes(),
                verified.digest(),
            );
        } else {
            state.install_default_luau_root(verified)?;
        }
        if state.root_archive_digest() != Some(verified.digest()) {
            return Err(format!(
                "package {} did not install its packaged root",
                verified.metadata().package.as_str()
            ));
        }
        Ok(())
    }

    fn activate(&self, state: &mut RuneShellState) -> Result<(), String> {
        if self.platform == ScreenPlatform::Phone {
            require_empty_registry()?;
            state.use_remote_shell();
            state.local_repo_folders_available = false;
        }
        match &self.root {
            ScreenRoot::Native => Ok(()),
            ScreenRoot::Automatic => {
                let verified = client_graph::packaged()?;
                self.activate_packaged(state, &verified)
            }
            ScreenRoot::Packaged(verified) => {
                self.activate_packaged(state, verified)
            }
            ScreenRoot::Archive {
                verified,
                contribution,
            } => {
                let metadata = verified.metadata();
                let services = verified
                    .pins()
                    .iter()
                    .filter_map(|(alias, pin)| match pin {
                        Pin::Available(pin) => {
                            Some((alias.clone(), pin.as_ref().clone()))
                        }
                        Pin::OptionalUnavailable(_) => None,
                    })
                    .collect();
                let notice = Notice {
                    format: FORMAT,
                    host: "headless-test".into(),
                    generation: std::num::NonZeroU64::MIN,
                    package: metadata.package.clone(),
                    publisher: "headless-test".into(),
                    release: Release::Published {
                        digest: verified.digest().into(),
                        api: metadata.api,
                        bytes: verified.as_bytes().len() as u64,
                        grants: required_grants(&services),
                        services,
                    },
                };
                let staged = state
                    .stage_release_root(verified, &notice)
                    .map_err(|error| {
                        format!(
                            "package {} could not install {}: {error}",
                            metadata.package.as_str(),
                            contribution.as_str()
                        )
                    })?;
                if self.platform == ScreenPlatform::Phone {
                    state.publish_staged_release(staged);
                } else {
                    state.publish_staged_root(staged);
                }
                let root::Choice::Installed(actual) = state.selected_root()
                else {
                    return Err(format!(
                        "package {} fell back to the native root",
                        metadata.package.as_str()
                    ));
                };
                if actual.package != metadata.package
                    || actual.contribution != *contribution
                {
                    return Err(format!(
                        "package {} was asked for {}, but mounted {}/{}",
                        metadata.package.as_str(),
                        contribution.as_str(),
                        actual.package.as_str(),
                        actual.contribution.as_str()
                    ));
                }
                Ok(())
            }
        }
    }
}

fn require_empty_registry() -> Result<(), String> {
    let names = heiko_ui_state::plugins::registry()
        .plugins()
        .map(|plugin| plugin.name())
        .collect::<Vec<_>>();
    if names.is_empty() && !heiko_ui_state::plugins::installed() {
        Ok(())
    } else {
        Err(format!(
            "a registry-free phone session found desktop plugins {names:?}"
        ))
    }
}

/// Returns a [`ScreenRunner`] backed by headless Rune + [`crate`] demo screens.
pub fn screen_runner() -> Arc<dyn ScreenRunner> {
    screen_runner_with(ScreenProfile::default())
}

pub fn screen_runner_with(profile: ScreenProfile) -> Arc<dyn ScreenRunner> {
    Arc::new(DemoScreenRunner(profile))
}

struct DemoScreenRunner(ScreenProfile);

struct Request {
    args: Value,
    reply: mpsc::Sender<Result<Value, String>>,
}

struct ChannelSession {
    tx: mpsc::Sender<Request>,
}

impl ScreenRunner for DemoScreenRunner {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        let profile = self.0.clone();
        start_worker(move || {
            if profile.platform == ScreenPlatform::Desktop {
                ensure_plugins_installed();
            }
            let mut session = RuneSession::with_profile(profile)?;
            Ok(move |args| session.handle(args))
        })
    }
}

fn start_worker<S: FnMut(Value) -> Result<Value, String> + 'static>(
    create: impl FnOnce() -> Result<S, String> + Send + 'static,
) -> Result<Box<dyn ScreenSession>, String> {
    let (tx, rx) = mpsc::channel::<Request>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    std::thread::Builder::new()
        .name("heiko-rune-screen-test".into())
        .spawn(move || match create() {
            Ok(mut session) => {
                let _ = ready_tx.send(Ok(()));
                while let Ok(req) = rx.recv() {
                    let res = session(req.args);
                    let _ = req.reply.send(res);
                }
            }
            Err(err) => {
                let _ = ready_tx.send(Err(err));
            }
        })
        .map_err(|error| {
            format!("cannot spawn Rune screen test thread: {error}")
        })?;
    ready_rx.recv().map_err(|_| {
        "Rune screen test thread exited before ready".to_owned()
    })??;
    Ok(Box::new(ChannelSession { tx }))
}

mod client_graph;

impl ScreenSession for ChannelSession {
    fn call(&mut self, args: Value) -> Result<Value, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(Request {
                args,
                reply: reply_tx,
            })
            .map_err(|_| "Rune screen test thread exited".to_owned())?;
        reply_rx
            .recv()
            .map_err(|_| "Rune screen test thread closed reply".to_owned())?
    }

    fn failure_context(&mut self, label: &str) -> Option<String> {
        self.call(json!({
            "op": "__failure_context",
            "label": label,
        }))
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
    }

    fn preview_checkpoint(
        &mut self,
    ) -> Option<heiko_ui_client::diagnostic::Inspection> {
        serde_json::from_value(
            self.call(json!({"op": "__preview_checkpoint"})).ok()?,
        )
        .ok()
    }
}

struct TreeSandboxState {
    node: Node,
    width: f32,
    height: f32,
    acted: Vec<TreeAct>,
}

fn tree_sandbox_view(
    s: &TreeSandboxState,
    _cx: &mut Cx<TreeSandboxState>,
) -> El {
    let palette = &Palette::HEIKO;
    let on_act = Rc::new(|state: &mut TreeSandboxState, act: TreeAct| {
        state.acted.push(act);
    });
    let drawn = Draw::<TreeSandboxState>::new(palette, "plugin-test")
        .width(s.width)
        .window((s.width, s.height))
        .on_act(on_act)
        .draw(&s.node);
    col()
        .key("tree-sandbox")
        .w_full()
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(el().w(s.width).child(drawn))
}

fn build_runner(
    profile: &ScreenProfile,
    ws: HeadlessWorkspace,
    pre_activate: impl FnOnce(&mut RuneShellState),
) -> Result<RuneScreenRunner, String> {
    let (width, height) = profile.viewport();
    let mut state = RuneShellState::from_workspace(ws, width);
    state.window_size = (width, height);
    pre_activate(&mut state);
    profile.activate(&mut state)?;
    state.take_workspace_events();
    state.take_events();
    state.take_clipboard();
    state.take_desktop_actions();
    Ok(RuneScreenRunner::new(state, (width, height)))
}

struct RuneSession {
    runner: RuneScreenRunner,
    host: Option<Arc<crate::DemoHost>>,
    profile: ScreenProfile,
    initial: Arc<crate::Catalog>,
    pairing_events_seen: usize,
    typed_pairing: Option<Address>,
    agent_form: agent_form::Fixture,
    tree: Option<Runtime<TreeSandboxState>>,
    in_tree: bool,
    width: f32,
    height: f32,
    /// `(left_edge, screen_width)` inside the window for layout-law checks.
    screen: (f32, f32),
}

impl RuneSession {
    #[cfg(test)]
    fn new() -> Result<Self, String> {
        Self::with_profile(ScreenProfile::default())
    }

    fn with_profile(profile: ScreenProfile) -> Result<Self, String> {
        let base_catalog = crate::catalog();
        if profile.platform == ScreenPlatform::Phone {
            require_empty_registry()?;
            return Self::from_catalog(None, Arc::new(base_catalog), profile);
        }
        let host =
            Arc::new(crate::DemoHost::new(&base_catalog).map_err(|error| {
                format!("failed to start DemoHost: {error:#}")
            })?);
        let initial = Arc::new(host.catalog(base_catalog));
        Self::from_catalog(Some(host), initial, profile)
    }

    fn from_catalog(
        host: Option<Arc<crate::DemoHost>>,
        initial: Arc<crate::Catalog>,
        profile: ScreenProfile,
    ) -> Result<Self, String> {
        let mut ws = HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
        let _ = ws.apply(&HostUpdate::History(crate::history()), 0);
        let _ = ws.apply(&HostUpdate::Catalog(Box::new((*initial).clone())), 0);
        let (width, height) = profile.viewport();
        let requires_archive = profile.requires_archive();
        let runner = build_runner(&profile, ws, |state| {
            if requires_archive {
                state.apply(ShellAction::Navigate(ShellRoute::Inbox));
            }
        })?;
        if requires_archive
            && !runner.elements().iter().any(|node| {
                !node.exiting && node.key.as_deref() == Some("luau-window-root")
            })
        {
            return Err(format!(
                "the selected {:?} root did not render",
                runner.root()
            ));
        }
        let mut session = Self {
            runner,
            initial,
            host,
            profile,
            pairing_events_seen: 0,
            typed_pairing: None,
            agent_form: agent_form::Fixture::default(),
            tree: None,
            in_tree: false,
            width,
            height,
            screen: (0.0, width),
        };
        session.observe_pairing_events();
        Ok(session)
    }

    fn is_phone(&self) -> bool {
        self.profile.platform == ScreenPlatform::Phone
    }

    fn inspect_root(&self) -> Result<Value, String> {
        if self.in_tree {
            return Err(
                "the tree renderer does not mount an application root".into()
            );
        }
        if self.is_phone() {
            require_empty_registry()?;
        }
        let elements = self.runner.elements();
        let contains = |key| {
            elements
                .iter()
                .any(|node| !node.exiting && node.key.as_deref() == Some(key))
        };
        let mounted = contains("luau-window-root");
        let selected = match self.runner.state().selected_root() {
            root::Choice::Bundled => None,
            root::Choice::Installed(owner) => Some(owner),
        };
        let (owner, digest) = if mounted {
            (selected.as_ref(), self.runner.state().root_archive_digest())
        } else {
            (None, None)
        };
        Ok(json!({
            "kind": if mounted { "luau" } else { "native" },
            "owner": owner,
            "digest": digest,
            "body_adapter": mounted && contains("legacy-root-body"),
            "platform": match self.profile.platform { ScreenPlatform::Desktop => "desktop", ScreenPlatform::Phone => "phone" },
            "selected_owner": selected,
        }))
    }

    fn ensure_tree(&mut self) -> &mut Runtime<TreeSandboxState> {
        if self.tree.is_none() {
            let state = TreeSandboxState {
                node: Node::Empty {
                    text: String::new(),
                },
                width: self.width,
                height: self.height,
                acted: Vec::new(),
            };
            let mut rt = Runtime::new(
                state,
                tree_sandbox_view,
                (self.width, self.height),
                Env::new(true, 1.0),
            );
            register_fonts(&mut rt);
            self.tree = Some(rt);
        }
        self.tree.as_mut().expect("tree runtime initialized")
    }

    fn settle(&mut self) {
        if self.in_tree {
            if let Some(tree) = self.tree.as_mut() {
                tree.invalidate();
                tree.frame(0.0);
                tree.settle_all();
                tree.frame(1.0 / 60.0);
            }
        } else {
            self.runner.state_mut().open_created_agent_chat();
            self.runner.invalidate();
            self.runner.settle();
        }
    }

    fn raw_elements(&self) -> Vec<ElementInfo> {
        if self.in_tree {
            self.tree
                .as_ref()
                .map(Runtime::elements)
                .unwrap_or_default()
        } else {
            self.runner.elements()
        }
    }

    fn probed_boxes(&self) -> Vec<ProbedBox> {
        self.raw_elements()
            .into_iter()
            .filter(|info| {
                !info.exiting
                    && !info.virtual_extent
                    && info.rect[2] > 0.0
                    && info.rect[3] > 0.0
            })
            .map(|info| {
                let kind: &'static str = if info.scroll_axes[0] {
                    SCROLLER
                } else {
                    info.role
                };
                let id = info.key.or(info.test_id).unwrap_or(info.path);
                let text = info.text.or(info.label).unwrap_or_default();
                ProbedBox {
                    id,
                    kind,
                    text,
                    rect: ProbeRect {
                        x: info.rect[0],
                        y: info.rect[1],
                        width: info.rect[2],
                        height: info.rect[3],
                    },
                }
            })
            .collect()
    }

    fn on_screen(&self) -> (Vec<ProbedBox>, f32) {
        let (left, width) = self.screen;
        let preview = !self.in_tree && self.runner.state().phone_preview;
        let boxes = self
            .probed_boxes()
            .into_iter()
            .filter(|b| !(preview && b.id == "shell-root"))
            .map(|mut b| {
                b.rect.x -= left;
                b
            })
            .collect();
        (boxes, width)
    }

    fn mode_label(&self) -> String {
        if self.in_tree {
            "tree sandbox".to_owned()
        } else {
            format!("route: {}", self.runner.state().route_debug())
        }
    }

    fn find_element(&self, selector: &str) -> Result<ProbedBox, String> {
        let elements = self.probed_boxes();
        let (from_end, query) = match selector.strip_prefix("last:") {
            Some(rest) => (true, rest),
            None => (false, selector),
        };
        let pick = |pred: &dyn Fn(&ProbedBox) -> bool| -> Option<ProbedBox> {
            if from_end {
                elements.iter().rfind(|el| pred(el)).cloned()
            } else {
                elements.iter().find(|el| pred(el)).cloned()
            }
        };
        if let Some(found) = pick(&|el| el.id == query) {
            return Ok(found);
        }
        if let Some(found) = pick(&|el| el.text == query) {
            return Ok(found);
        }
        let lower = query.to_lowercase();
        if let Some(found) = pick(&|el| el.text.to_lowercase().contains(&lower))
        {
            return Ok(found);
        }
        Err(format!(
            "element {selector:?} not found at {}x{} ({})",
            self.width,
            self.height,
            self.mode_label()
        ))
    }

    fn click_xy(&mut self, x: f32, y: f32) {
        if self.in_tree {
            if let Some(tree) = self.tree.as_mut() {
                tree.pointer_move(x, y);
                tree.pointer_down(x, y);
                tree.pointer_up(x, y);
                tree.frame(1.0 / 60.0);
                tree.settle_all();
            }
        } else {
            self.runner.click_xy(x, y);
        }
    }

    fn element_info(&self, selector: &str) -> Result<ElementInfo, String> {
        let found = self.find_element(selector)?;
        self.raw_elements()
            .into_iter()
            .find(|el| {
                !el.exiting
                    && !el.virtual_extent
                    && el.rect
                        == [
                            found.rect.x,
                            found.rect.y,
                            found.rect.width,
                            found.rect.height,
                        ]
                    && el
                        .key
                        .as_deref()
                        .or(el.test_id.as_deref())
                        .unwrap_or(&el.path)
                        == found.id
            })
            .ok_or_else(|| format!("no rendered element for {selector:?}"))
    }

    fn viewport_edges(&self) -> [f32; 4] {
        let (left, width) = self.screen;
        let (top, height) =
            if !self.in_tree && self.runner.state().phone_preview {
                (self.runner.state().screen_origin().1, 844.0)
            } else {
                (0.0, self.height)
            };
        [left, top, left + width, top + height]
    }

    fn visible_element(&self, selector: &str) -> Result<ElementInfo, String> {
        let element = self.element_info(selector)?;
        let [x, y, w, h] = element.visible;
        let [left, top, right, bottom] = self.viewport_edges();
        if w <= 0.0
            || h <= 0.0
            || x >= right
            || x + w <= left
            || y >= bottom
            || y + h <= top
            || element.opacity <= 0.0
            || element.layer_opacity <= 0.0
        {
            return Err(format!(
                "{selector:?} is clipped or outside the viewport (rect {:?}, clipped {:?})",
                element.rect, element.visible
            ));
        }
        Ok(element)
    }

    fn observe_pairing_events(&mut self) {
        let queued = &self.runner.state().pending_workspace_events;
        for event in &queued[self.pairing_events_seen..] {
            match event {
                WorkspaceEvent::Pair(PairRequest::Typed {
                    address, ..
                }) => {
                    self.typed_pairing = Some(address.clone());
                }
                WorkspaceEvent::Pair(
                    PairRequest::Cancel
                    | PairRequest::Scan
                    | PairRequest::Retry,
                ) => {
                    self.typed_pairing = None;
                }
                _ => {}
            }
        }
        self.pairing_events_seen = queued.len();
    }

    fn handle(&mut self, args: Value) -> Result<Value, String> {
        let outcome = self.handle_op(args);
        self.observe_pairing_events();
        outcome
    }

    fn ensure_packaged_fixture_root(&mut self) -> Result<(), String> {
        if matches!(self.profile.root, ScreenRoot::Automatic)
            && self.runner.state().selected_root() == root::Choice::Bundled
        {
            ScreenProfile {
                root: ScreenRoot::Packaged(client_graph::packaged()?),
                platform: self.profile.platform,
            }
            .activate(self.runner.state_mut())?;
        }
        Ok(())
    }

    fn handle_op(&mut self, args: Value) -> Result<Value, String> {
        let op = args["op"]
            .as_str()
            .ok_or_else(|| "missing `op` in tools.ui call".to_owned())?;
        match op {
            "agent_form" => self.handle_agent_form(&args),
            "screens" => {
                let names: Vec<&str> =
                    crate::SCREENS.iter().map(|(name, _)| *name).collect();
                Ok(json!(names))
            }
            "open" => {
                self.in_tree = false;
                let screen = args["screen"]
                    .as_str()
                    .ok_or_else(|| "open requires `screen`".to_owned())?;
                let phone = self.is_phone();
                let opened = if let Some(scenario) =
                    client_graph::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(self.runner.state_mut(), phone);
                    true
                } else if let Some(scenario) =
                    mcp_summary::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(self.runner.state_mut(), phone);
                    true
                } else if let Some(scenario) =
                    phone_lists::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(&mut self.runner);
                    true
                } else if let Some(scenario) =
                    phone_navigation::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(self.runner.state_mut());
                    true
                } else if let Some(scenario) =
                    project_picker::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(self.runner.state_mut(), phone)?;
                    true
                } else if let Some(scenario) = sidebar::Scenario::parse(screen)
                {
                    self.ensure_packaged_fixture_root()?;
                    scenario.open(self.runner.state_mut());
                    true
                } else if screen == "client-search" {
                    self.ensure_packaged_fixture_root()?;
                    self.runner
                        .state_mut()
                        .apply(ShellAction::Navigate(ShellRoute::Inbox));
                    true
                } else if screen == "client-plugins-directory" {
                    self.ensure_packaged_fixture_root()?;
                    self.runner
                        .state_mut()
                        .apply(ShellAction::Navigate(ShellRoute::Plugins));
                    true
                } else if let Some(pair) =
                    screen.strip_prefix("client-pairing-")
                {
                    use heiko_ui_state::{
                        pairing::{PairStep, PairingUpdate},
                        route::Route,
                    };
                    self.ensure_packaged_fixture_root()?;
                    let step = match pair {
                        "welcome" => PairStep::Welcome,
                        "unreachable" | "rejected" => PairStep::Unreachable,
                        "paired" => PairStep::Paired,
                        _ => {
                            return Err(format!(
                                "unknown pairing screen {screen:?}"
                            ));
                        }
                    };
                    self.runner.state_mut().update_workspace(|ws| {
                        ws.pairing = crate::pairing(step);
                        if pair == "rejected" {
                            ws.pairing.update(PairingUpdate::Rejected {
                                computer: crate::computer(),
                                tries: 4,
                                reason: "Certificate changed".to_owned(),
                            });
                        }
                        (true, ws.navigate(Route::Pair(step)))
                    })
                } else if let Some(setup) = screen.strip_prefix("client-setup-")
                {
                    self.ensure_packaged_fixture_root()?;
                    let state = self.runner.state_mut();
                    use heiko_ui_state::setup::SetupStep;
                    match setup {
                        "welcome" => state.update_workspace(|ws| {
                            (true, ws.start_setup(SetupStep::Welcome))
                        }),
                        "repos-new" => state.update_workspace(|ws| {
                            (true, ws.start_setup(SetupStep::Repos))
                        }),
                        "ready-fixture" => state.update_workspace(|ws| {
                            let events = ws.start_setup(SetupStep::Ready);
                            ws.setup.clones.clear();
                            ws.set_project_name("fresh");
                            (true, events)
                        }),
                        "removed" => state.update_workspace(|ws| {
                            (
                                true,
                                ws.start_setup(SetupStep::Plugin {
                                    plugin: "removed-provider",
                                    step: "removed-sign-in",
                                }),
                            )
                        }),
                        _ => self.host.as_ref().is_some_and(|host| {
                            state.update_workspace(|ws| {
                                (crate::open(setup, ws, host), Vec::new())
                            })
                        }),
                    }
                } else if screen == "client-repository-add-revoke" {
                    self.runner.state_mut().local_repo_folders_available =
                        false;
                    true
                } else if matches!(
                    screen,
                    "client-repositories" | "client-repository-add-third"
                ) {
                    self.ensure_packaged_fixture_root()?;
                    let state = self.runner.state_mut();
                    if screen == "client-repository-add-third" {
                        state.update_workspace(|ws| {
                            ((), ws.select_project(&"team-gamma".into()))
                        });
                    }
                    state.navigate_workspace(
                        heiko_ui_state::route::Route::Repositories,
                    );
                    true
                } else if matches!(
                    screen,
                    "client-inbox" | "client-inbox-unloaded"
                ) {
                    self.ensure_packaged_fixture_root()?;
                    let state = self.runner.state_mut();
                    state.update_workspace(|ws| {
                        if screen == "client-inbox-unloaded" {
                            ws.reset_replica();
                        }
                        ((), ws.navigate(heiko_ui_state::route::Route::inbox()))
                    });
                    true
                } else if screen == "client-models" {
                    self.ensure_packaged_fixture_root()?;
                    self.runner.state_mut().navigate_workspace(
                        heiko_ui_state::route::Route::Models,
                    );
                    true
                } else if screen == "client-new-run" {
                    self.ensure_packaged_fixture_root()?;
                    self.runner.state_mut().navigate_workspace(
                        heiko_ui_state::route::Route::NewRun,
                    );
                    true
                } else if screen == "client-settings-bottom" {
                    self.runner.scroll_to_y("plugin-settings-child", 100_000.);
                    true
                } else if matches!(
                    screen,
                    "client-settings-compaction"
                        | "client-settings-project"
                        | "client-settings-unavailable"
                        | "client-settings-back"
                ) {
                    self.ensure_packaged_fixture_root()?;
                    let state = self.runner.state_mut();
                    if phone {
                        state.set_remote_connection(true);
                    }
                    match screen {
                        "client-settings-back" => {
                            state.apply(ShellAction::GoBack)
                        }
                        "client-settings-unavailable" => state
                            .navigate_workspace(
                                heiko_ui_state::route::Route::Plugin {
                                    plugin: "missing-settings-provider".into(),
                                    page: "settings".into(),
                                    params: Default::default(),
                                },
                            ),
                        _ => {
                            let mut params =
                                std::collections::BTreeMap::from([(
                                    heiko_ui_plugin::ENTRY.to_owned(),
                                    "heiko-compaction".to_owned(),
                                )]);
                            if screen == "client-settings-project" {
                                params.insert(
                                    heiko_ui_plugin::SCOPE.to_owned(),
                                    "heiko-agent".into(),
                                );
                            }
                            state.navigate_workspace(
                                heiko_ui_state::route::Route::Plugin {
                                    plugin: "heiko-luau-plugins".into(),
                                    page: "luau-plugins".into(),
                                    params,
                                },
                            );
                        }
                    }
                    true
                } else if let Some(host) = &self.host {
                    self.runner.state_mut().clear_ship_requests();
                    self.runner.state_mut().update_workspace(|ws| {
                        (crate::open(screen, ws, host), Vec::new())
                    })
                } else if screen == "inbox" {
                    self.runner
                        .state_mut()
                        .apply(ShellAction::Navigate(ShellRoute::Inbox));
                    true
                } else {
                    false
                };
                if !opened {
                    return Err(format!("unknown demo screen {screen:?}"));
                }
                self.typed_pairing = None;
                if screen == "repository-open" {
                    self.runner.state_mut().repo_row_menu = Some(
                        heiko_ui_plugin::RepoId("heiko-plugins".to_owned()),
                    );
                } else {
                    self.runner.state_mut().repo_row_menu = None;
                }
                if matches!(screen, "workspace" | "workspace-clean") {
                    let state = self.runner.state_mut();
                    state.select_workspace_file(Some((
                        "heiko-agent".into(),
                        "crates/heiko-ai/src/retry.rs".into(),
                    )));
                    state.apply_host_update(
                        &heiko_ui_state::update::HostUpdate::ProjectWorkspaceFileDiff {
                            project: "heiko-agent".into(),
                            repo: "heiko-agent".into(),
                            path: "crates/heiko-ai/src/retry.rs".into(),
                            diff_key: (String::new(), String::new()),
                            diff: Some(crate::screens::demo_retry_combined_diff()),
                            error: None,
                        },
                        0,
                    );
                } else if matches!(
                    screen,
                    "workspace-dirty" | "workspace-queued"
                ) {
                    let state = self.runner.state_mut();
                    state.pick_workspace_target_run(heiko_agent::tool::RunId(
                        std::sync::Arc::from("retry-after"),
                    ));
                    state.set_workspace_commit_title(
                        "Clamp server retry-after to policy bounds".into(),
                    );
                }
                self.settle();
                Ok(Value::Null)
            }
            "root" => self.inspect_root(),
            "render_tree" => {
                let piece = &args["node"];
                let parsed = heiko_luau_plugins::ui::embed(piece, "plugin");
                let (w, h) = (self.width, self.height);
                let tree = self.ensure_tree();
                tree.state.node = parsed;
                tree.state.width = w;
                tree.state.height = h;
                tree.set_viewport((w, h), 1.0);
                self.in_tree = true;
                self.settle();
                Ok(Value::Null)
            }
            "take_tree_actions" => {
                let drained: Vec<TreeAct> = self
                    .tree
                    .as_mut()
                    .map(|tree| std::mem::take(&mut tree.state.acted))
                    .unwrap_or_default();
                let list: Vec<Value> = drained
                    .into_iter()
                    .map(|act| match act {
                        TreeAct::Plugin { action, args } => json!({
                            "kind": "plugin",
                            "action": action,
                            "args": args,
                        }),
                        TreeAct::Navigate(link) => json!({
                            "kind": "navigate",
                            "link": format!("{link:?}"),
                        }),
                        TreeAct::Ui { key, value } => json!({
                            "kind": "ui",
                            "key": key,
                            "value": value,
                        }),
                    })
                    .collect();
                Ok(Value::Array(list))
            }
            "resize" => {
                let width = args["width"].as_f64().ok_or_else(|| {
                    "resize requires numeric `width`".to_owned()
                })? as f32;
                let height = args["height"].as_f64().ok_or_else(|| {
                    "resize requires numeric `height`".to_owned()
                })? as f32;
                self.width = width;
                self.height = height;
                self.screen = (0.0, width);
                if self.in_tree {
                    let tree = self.ensure_tree();
                    tree.state.width = width;
                    tree.state.height = height;
                    tree.set_viewport((width, height), 1.0);
                } else {
                    self.runner.state_mut().phone_preview = false;
                    self.runner.resize(width, height);
                }
                self.settle();
                Ok(Value::Null)
            }
            "preview" => {
                self.in_tree = false;
                self.width = DEFAULT_WIDTH;
                self.height = DEFAULT_HEIGHT;
                self.runner.state_mut().phone_preview = true;
                self.runner.resize(DEFAULT_WIDTH, DEFAULT_HEIGHT);
                let (left, _) = self.runner.state().screen_origin();
                self.screen = (left, 390.0);
                self.settle();
                Ok(Value::Null)
            }
            "click" => {
                let selector = args["selector"]
                    .as_str()
                    .ok_or_else(|| "click requires `selector`".to_owned())?;
                let found = self.find_element(selector)?;
                if found.rect.width <= 0.0 || found.rect.height <= 0.0 {
                    return Err(format!(
                        "element {selector:?} has zero size ({}x{})",
                        found.rect.width, found.rect.height
                    ));
                }
                let cx = found.rect.x + found.rect.width / 2.0;
                let cy = found.rect.y + found.rect.height / 2.0;
                self.click_xy(cx, cy);
                Ok(Value::Null)
            }
            "click_xy" => {
                let x = args["x"]
                    .as_f64()
                    .ok_or_else(|| "click_xy requires numeric `x`".to_owned())?
                    as f32;
                let y = args["y"]
                    .as_f64()
                    .ok_or_else(|| "click_xy requires numeric `y`".to_owned())?
                    as f32;
                self.click_xy(x, y);
                Ok(Value::Null)
            }
            "reset" => {
                // Shrinking and replay must start from the same state as
                // an isolated case, including launches, drafts and host data.
                // Reuse the expensive plugin runtime and immutable catalog.
                if let Some(host) = &self.host {
                    host.reset_screen_overrides();
                }
                *self = Self::from_catalog(
                    self.host.clone(),
                    self.initial.clone(),
                    self.profile.clone(),
                )?;
                self.settle();
                Ok(Value::Null)
            }
            "fresh" => {
                self.pairing_events_seen = 0;
                self.typed_pairing = None;
                self.in_tree = false;
                (self.width, self.height) = self.profile.viewport();
                self.screen = (0.0, self.width);
                if let Some(tree) = self.tree.as_mut() {
                    tree.state.acted.clear();
                }
                let mut ws =
                    HeadlessWorkspace::new(ReplicaId::from_bytes([1; 16]));
                let _ =
                    ws.start_setup(heiko_ui_state::setup::SetupStep::Welcome);
                self.runner = build_runner(&self.profile, ws, |_| {})?;
                self.settle();
                Ok(Value::Null)
            }
            "type" => {
                let text = args["text"]
                    .as_str()
                    .ok_or_else(|| "type requires `text`".to_owned())?;
                if !self.in_tree {
                    for ch in text.chars() {
                        let ev = KeyEvent {
                            key: Key::Text(ch.to_string()),
                            mods: Mods::default(),
                        };
                        self.runner.send_key(ev);
                    }
                }
                self.settle();
                Ok(Value::Null)
            }
            "key" => {
                let keystrokes = args["keystrokes"]
                    .as_str()
                    .ok_or_else(|| "key requires `keystrokes`".to_owned())?;
                if !self.in_tree {
                    let mut mods = Mods::default();
                    let lower = keystrokes.to_ascii_lowercase();
                    let parts: Vec<&str> =
                        if lower.contains('+') && lower.len() > 1 {
                            lower.split('+').collect()
                        } else {
                            vec![lower.as_str()]
                        };
                    let key_part = if parts.len() > 1 {
                        for modifier in &parts[..parts.len() - 1] {
                            match *modifier {
                                "ctrl" | "control" => mods.ctrl = true,
                                "cmd" | "meta" | "super" => mods.cmd = true,
                                "mod" | "primary" => {
                                    if cfg!(target_os = "macos") {
                                        mods.cmd = true;
                                    } else {
                                        mods.ctrl = true;
                                    }
                                }
                                "alt" | "option" => mods.alt = true,
                                "shift" => mods.shift = true,
                                _ => {}
                            }
                        }
                        parts[parts.len() - 1]
                    } else {
                        lower.as_str()
                    };
                    let key = match key_part {
                        "escape" | "esc" => Key::Escape,
                        "enter" | "return" => Key::Enter,
                        "tab" => Key::Tab,
                        "backspace" => Key::Backspace,
                        "left" => Key::Left,
                        "right" => Key::Right,
                        "up" => Key::Up,
                        "down" => Key::Down,
                        other => Key::Text(other.to_owned()),
                    };
                    self.runner.send_key(KeyEvent { key, mods });
                }
                self.settle();
                Ok(Value::Null)
            }
            "host_update" => {
                let raw = args["update"].clone();
                let update: HostUpdate = serde_json::from_value(raw)
                    .map_err(|error| format!("invalid HostUpdate: {error}"))?;
                self.runner.state_mut().apply_host_update(&update, 0);
                self.settle();
                Ok(Value::Null)
            }
            "run_event" => {
                let raw = args["event"].clone();
                let event: heiko_agent::event::RunEvent =
                    serde_json::from_value(raw).map_err(|error| {
                        format!("invalid RunEvent: {error}")
                    })?;
                self.runner.state_mut().apply_run_event(&event, 0);
                self.settle();
                Ok(Value::Null)
            }
            "seed_catalog" => {
                let spec = &args["spec"];
                let mut catalog = heiko_ui_state::catalog::Catalog {
                    agent: spec["agent"].as_str().unwrap_or("coder").to_owned(),
                    pull_requests: spec["pull_requests"]
                        .as_bool()
                        .unwrap_or(false),
                    ..Default::default()
                };
                catalog.models.access.signed_in =
                    spec["signed_in"].as_bool().unwrap_or(false);
                if let Some(closed) = spec["closed_runs"].as_array() {
                    catalog.closed_runs = closed
                        .iter()
                        .filter_map(|id| id.as_str())
                        .map(|id| heiko_agent::tool::RunId(id.into()))
                        .collect();
                }

                if let Some(providers) = spec["providers"].as_array() {
                    catalog.models.access.providers =
                        serde_json::from_value(Value::Array(providers.clone()))
                            .map_err(|error| {
                                format!("invalid provider fixture: {error}")
                            })?;
                }
                if spec["chatgpt_connected"].as_bool().unwrap_or(false) {
                    catalog.plugin_data.insert(
                        heiko_chatgpt::NAME.into(),
                        heiko_ui_plugin::PluginValue::typed(crate::chatgpt(
                            crate::connected(),
                        )),
                    );
                }
                if let Some(models) = spec["models"].as_array() {
                    for m in models {
                        let id =
                            m["id"].as_str().unwrap_or_default().to_owned();
                        if id.is_empty() {
                            continue;
                        }
                        let provider = m["provider"]
                            .as_str()
                            .unwrap_or("openai")
                            .to_owned();
                        let name = m["name"].as_str().map(str::to_owned);
                        let context = m["context"].as_u64().unwrap_or(200_000);
                        let efforts: Vec<
                            heiko_ai::responses::request::ReasoningEffort,
                        > = if m["efforts"].is_array() {
                            serde_json::from_value(m["efforts"].clone())
                                .unwrap_or_default()
                        } else {
                            vec![
                                heiko_ai::responses::request::ReasoningEffort::Low,
                                heiko_ai::responses::request::ReasoningEffort::Medium,
                                heiko_ai::responses::request::ReasoningEffort::High,
                                heiko_ai::responses::request::ReasoningEffort::Max,
                            ]
                        };
                        catalog.models.options.push(
                            heiko_ui_state::models::ModelOption {
                                id,
                                name,
                                context,
                                reasoning: !efforts.is_empty(),
                                speeds: serde_json::from_value(
                                    m["speeds"].clone(),
                                )
                                .unwrap_or_default(),
                                efforts,
                                provider: provider.clone(),
                                provider_label: provider,
                                tier: None,
                            },
                        );
                    }
                    if let Some(first) = catalog.models.options.first() {
                        let default_id = spec["default_model"]
                            .as_str()
                            .unwrap_or(&first.id)
                            .to_owned();
                        let agent = catalog.agent.clone();
                        catalog.models.settings.set_default(
                            &agent,
                            heiko_ui_state::models::ModelChoice::new(
                                default_id,
                                heiko_ui_state::models::Effort::Medium,
                            ),
                        );
                    }
                }
                if let Some(projects) = spec["projects"].as_array() {
                    for p in projects {
                        let id = p["id"].as_str().unwrap_or_default();
                        let name = p["name"].as_str().unwrap_or(id);
                        if id.is_empty() {
                            continue;
                        }
                        let mut repo_ids = Vec::new();
                        if let Some(repos) = p["repos"].as_array() {
                            for r in repos {
                                let rname = r["name"]
                                    .as_str()
                                    .or_else(|| r.as_str())
                                    .unwrap_or_default();
                                if rname.is_empty() {
                                    continue;
                                }
                                let mut repo =
                                    heiko_ui_state::catalog::Repo::new(
                                        rname, "",
                                    );
                                repo.project = id.into();
                                if let Some(id) = r["id"].as_str() {
                                    repo.id =
                                        heiko_ui_plugin::RepoId(id.to_owned());
                                }
                                if let Some(trunk) = r["branch"].as_str() {
                                    repo.trunk = Some(trunk.to_owned());
                                }
                                repo_ids.push(repo.id.clone());
                                catalog.repos.push(repo);
                            }
                        }
                        catalog.projects.push(
                            heiko_ui_state::catalog::Project::new(
                                id, name, repo_ids,
                            ),
                        );
                    }
                }
                self.runner.state_mut().apply_host_update(
                    &HostUpdate::Catalog(Box::new(catalog)),
                    0,
                );
                self.settle();
                Ok(Value::Null)
            }
            "seed_run" => {
                let spec = &args["spec"];
                let id = spec["id"].as_str().unwrap_or("run-1");
                let title = spec["title"].as_str().unwrap_or("Scripted run");
                let agent = spec["agent"].as_str().unwrap_or("coder");
                let model = spec["model"].as_str().unwrap_or("gpt-6.2-sol");
                let mut view = heiko_ui_state::view::RunView::new(
                    heiko_agent::tool::RunId(id.into()),
                    title,
                    agent,
                    model,
                );
                if let Some(repo) = spec["repo"].as_str() {
                    let project = spec["project"].as_str().unwrap_or(repo);
                    view = view.in_project(project, repo);
                } else if let Some(project) = spec["project"].as_str() {
                    view.project = project.into();
                }
                if let Some(parent) = spec["forked_from"].as_str() {
                    view =
                        view.with_origin(heiko_ui_state::view::Origin::Fork {
                            from: heiko_agent::tool::RunId(parent.into()),
                            turn: 1,
                        });
                }
                use heiko_ui_state::view::RunStatus;
                view.status = match spec["inbox_status"].as_str() {
                    Some("waiting" | "done") => RunStatus::Finished(
                        heiko_agent::event::StopReason::Stop,
                    ),
                    _ => view.status,
                };
                if spec["inbox_status"].as_str() == Some("waiting") {
                    view.main_conflicts =
                        Some(heiko_ui_state::queue::MainConflicts {
                            files: vec!["fixture.txt".into()],
                            ..Default::default()
                        });
                }
                // The launch request the run answers (issue #102).
                view.fork_request = spec["request"].as_str().map(str::to_owned);
                if !spec["ending"].is_null() {
                    view.ending =
                        serde_json::from_value(spec["ending"].clone())
                            .map_err(|err| {
                                format!("invalid seed_run ending: {err}")
                            })?;
                }
                if let Some(prompt) = spec["prompt"].as_str() {
                    view.items.push(heiko_ui_state::view::Item::User(
                        prompt.to_owned(),
                    ));
                }
                self.runner
                    .state_mut()
                    .apply_host_update(&HostUpdate::Run(Box::new(view)), 0);
                self.settle();
                Ok(Value::Null)
            }
            "composer_media" => {
                let media_ids =
                    |res: Result<Vec<String>, &'static str>| match res {
                        Ok(ids) => json!({ "ok": true, "ids": ids }),
                        Err(reason) => json!({ "ok": false, "reason": reason }),
                    };
                let action = args["action"].as_str().unwrap_or_default();
                let result = match action {
                    "paste_png" => media_ids(
                        self.runner
                            .state_mut()
                            .composer_media_paste_png(args["label"].as_str()),
                    ),
                    "paste_oversized" => media_ids(
                        self.runner
                            .state_mut()
                            .composer_media_paste_oversized(),
                    ),
                    "capture_target" => {
                        match self
                            .runner
                            .state()
                            .composer_media_capture_target()
                        {
                            Some((draft_key, project, editor_epoch)) => json!({
                                "draft_key": draft_key,
                                "project": project,
                                "editor_epoch": editor_epoch,
                            }),
                            None => Value::Null,
                        }
                    }
                    "complete_paste" => {
                        let target = &args["target"];
                        media_ids(
                            self.runner
                                .state_mut()
                                .composer_media_complete_paste(
                                    target["draft_key"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                    target["project"]
                                        .as_str()
                                        .map(str::to_owned),
                                    target["editor_epoch"]
                                        .as_u64()
                                        .unwrap_or(0),
                                    args["label"].as_str(),
                                ),
                        )
                    }
                    "bump_editor_epoch" => {
                        let epoch = self
                            .runner
                            .state_mut()
                            .composer_media_bump_editor_epoch();
                        json!({ "editor_epoch": epoch })
                    }
                    "set_supported" => {
                        let supported =
                            args["supported"].as_bool().unwrap_or(true);
                        self.runner
                            .state_mut()
                            .composer_media_set_supported(supported);
                        json!({ "supported": supported })
                    }
                    other => {
                        return Err(format!(
                            "unknown composer_media action `{other}`"
                        ));
                    }
                };
                self.settle();
                Ok(result)
            }
            "elements" => {
                let list: Vec<Value> = self
                    .probed_boxes()
                    .into_iter()
                    .map(|b| {
                        json!({
                            "id": b.id,
                            "kind": b.kind,
                            "text": b.text,
                            "x": b.rect.x,
                            "y": b.rect.y,
                            "w": b.rect.width,
                            "h": b.rect.height,
                        })
                    })
                    .collect();
                Ok(Value::Array(list))
            }
            "route" => Ok(json!(self.runner.state().route_debug())),
            "events" => {
                project_events(&self.runner.state().peek_workspace_events())
            }
            "take_events" => {
                let events = project_events(
                    &self.runner.state().peek_workspace_events(),
                )?;
                self.runner.state_mut().take_workspace_events();
                self.pairing_events_seen = 0;
                Ok(events)
            }
            "answer_pairing" => {
                // Answer only the live typed attempt. Inspecting or draining the
                // observation queue does not dispatch or cancel it.
                let address = self
                    .typed_pairing
                    .take()
                    .ok_or("no typed pairing request to answer")?;
                let computer = heiko_ui_state::pairing::Computer {
                    address,
                    ..crate::computer()
                };
                self.runner.state_mut().update_workspace(|ws| {
                    ((), ws.apply_pairing(PairingUpdate::Paired(computer)))
                });
                self.settle();
                Ok(Value::Null)
            }
            "take_clipboard" => {
                let items = self.runner.state_mut().take_clipboard();
                Ok(json!(items))
            }
            // Preserve the intent as well as the target. Opening a path and
            // revealing it in the file manager are distinct requests.
            "take_desktop_actions" => serde_json::to_value(
                self.runner.state_mut().take_desktop_actions(),
            )
            .map_err(|e| e.to_string()),
            "resolve_file_dialog" => {
                let path = match args.get("path") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(path)) => Some(path.into()),
                    _ => return Err("expected a path or cancellation".into()),
                };
                self.runner
                    .resolve_file_dialog(path)
                    .map_err(|e| format!("answering file dialog: {e:?}"))?;
                Ok(Value::Null)
            }
            // The selected dirty file is indicated by a border, which the
            // accessibility boxes alone cannot distinguish.
            "workspace_selection" => {
                let state = self.runner.state();
                let project = state
                    .active_workspace_project_id()
                    .ok_or("no active workspace project")?;
                let (repo, run, file) = state.workspace_selection_for(&project);
                Ok(json!({
                    "project": project.as_str(),
                    "repo": repo,
                    "run": run,
                    "file": file,
                }))
            }
            "take_open_urls" => {
                let urls: Vec<String> = self
                    .runner
                    .state_mut()
                    .take_desktop_actions()
                    .into_iter()
                    .map(|action| match action {
                        heiko_ui_rune::DesktopAction::OpenUrl(url) => url,
                        heiko_ui_rune::DesktopAction::RevealPath(path)
                        | heiko_ui_rune::DesktopAction::OpenPath(path) => {
                            path.display().to_string()
                        }
                        heiko_ui_rune::DesktopAction::OpenInEditor {
                            dir,
                            file,
                        } => file.unwrap_or(dir).display().to_string(),
                        heiko_ui_rune::DesktopAction::OpenTerminal { dir } => {
                            dir.display().to_string()
                        }
                    })
                    .collect();
                Ok(json!(urls))
            }
            "assert_present" | "assert_visible" | "assert_hittable" => {
                let selector = args["selector"]
                    .as_str()
                    .ok_or_else(|| format!("{op} requires `selector`"))?;
                if op == "assert_present" {
                    self.find_element(selector)?;
                } else if op == "assert_visible" {
                    self.visible_element(selector)?;
                } else {
                    let element = self.element_info(selector)?;
                    let [x, y, w, h] = element.rect;
                    let (x, y) = (x + w / 2.0, y + h / 2.0);
                    let [left, top, right, bottom] = self.viewport_edges();
                    if x < left || x >= right || y < top || y >= bottom {
                        return Err(format!(
                            "{selector:?} has its click center outside the viewport at ({x}, {y})"
                        ));
                    }
                    let hit = if self.in_tree {
                        self.tree.as_ref().and_then(|tree| {
                            tree.element_at_with(
                                x,
                                y,
                                rune::Pick::new().interactive(true),
                            )
                            .map(|hit| hit.path().to_owned())
                        })
                    } else {
                        self.runner.hit_path(x, y)
                    };
                    if !hit.as_deref().is_some_and(|path| {
                        path == element.path
                            || path
                                .strip_prefix(&element.path)
                                .is_some_and(|rest| rest.starts_with('/'))
                    }) {
                        return Err(format!(
                            "{selector:?} does not receive a click at its center (hit {hit:?})"
                        ));
                    }
                }
                Ok(Value::Null)
            }
            "assert_inside" => {
                let child = args["selector"]
                    .as_str()
                    .ok_or("assert_inside requires a selector")?;
                let parent = args["container"]
                    .as_str()
                    .ok_or("assert_inside requires a container")?;
                let [x, y, w, h] = self.element_info(child)?.rect;
                let [px, py, pw, ph] = self.element_info(parent)?.rect;
                const SLACK: f32 = 1.0;
                if x < px - SLACK
                    || y < py - SLACK
                    || x + w > px + pw + SLACK
                    || y + h > py + ph + SLACK
                {
                    return Err(format!(
                        "{child:?} is not contained by {parent:?}"
                    ));
                }
                Ok(Value::Null)
            }
            "assert_text" => {
                let needle = args["text"]
                    .as_str()
                    .ok_or_else(|| "assert_text requires `text`".to_owned())?;
                let elements = self.probed_boxes();
                if elements.iter().any(|el| el.text.contains(needle)) {
                    return Ok(Value::Null);
                }
                Err(format!(
                    "text {needle:?} not found at {}x{} ({})",
                    self.width,
                    self.height,
                    self.mode_label()
                ))
            }
            "assert_layout_clean" => {
                let (boxes, width) = self.on_screen();
                let refs: Vec<(&str, ProbeRect)> =
                    boxes.iter().map(|b| (b.kind, b.rect)).collect();
                let mut problems = Vec::new();
                for b in &boxes {
                    if runs_out_rect(
                        b.kind,
                        b.rect,
                        refs.iter().copied(),
                        width,
                    ) {
                        problems.push(format!(
                            "{}({:?}): x={:.0}..{:.0} exceeds width {width:.0}",
                            b.kind,
                            b.id,
                            b.rect.x,
                            b.rect.x + b.rect.width,
                        ));
                    }
                }
                if problems.is_empty() {
                    Ok(Value::Null)
                } else {
                    Err(format!(
                        "layout violations at {}x{} ({}):\n  - {}",
                        self.width,
                        self.height,
                        self.mode_label(),
                        problems.join("\n  - ")
                    ))
                }
            }
            "__failure_context" => {
                let mut out = String::new();
                if let Ok(root) = self.inspect_root() {
                    let _ = writeln!(out, "Application root {root}");
                }
                let boxes = self.probed_boxes();
                let _ = writeln!(
                    out,
                    "Rune screen snapshot ({}x{}, {}, {} elements):",
                    self.width,
                    self.height,
                    self.mode_label(),
                    boxes.len()
                );
                for (i, b) in boxes.iter().take(24).enumerate() {
                    let _ = writeln!(
                        out,
                        "  [{i}] {}({:?}) x={:.0}..{:.0} y={:.0}..{:.0} {:?}",
                        b.kind,
                        b.id,
                        b.rect.x,
                        b.rect.x + b.rect.width,
                        b.rect.y,
                        b.rect.y + b.rect.height,
                        b.text,
                    );
                }
                Ok(Value::String(out))
            }
            other => Err(format!("unknown tools.ui op {other:?}")),
        }
    }
}

#[cfg(test)]
mod event_tests {
    use super::*;

    #[test]
    fn plugin_fetch_is_observed_in_order_and_follows_the_settings_scope() {
        ensure_plugins_installed();
        let mut session = RuneSession::new().unwrap();
        session
            .handle(json!({"op":"open","screen":"plugins-memory"}))
            .unwrap();
        let first = session.handle(json!({"op":"take_events"})).unwrap();
        let original = &first[0]["PluginFetch"];
        assert_eq!(original["action"]["act"], "settings_view");

        let route = session
            .runner
            .state()
            .with_workspace(|ws| ws.route().clone());
        let heiko_ui_state::route::Route::Plugin {
            plugin,
            page,
            mut params,
        } = route
        else {
            panic!("expected plugin settings");
        };
        params.insert("scope".to_owned(), "docbert".to_owned());
        let state = session.runner.state_mut();
        state
            .pending_workspace_events
            .push(WorkspaceEvent::RefreshRepos);
        state.navigate_workspace(heiko_ui_state::route::Route::Plugin {
            plugin,
            page,
            params,
        });
        session.settle();
        let changed = session.handle(json!({"op":"events"})).unwrap();
        assert_eq!(changed[0], "RefreshRepos");
        let fetch = &changed[1]["PluginFetch"];
        assert_eq!(fetch["action"]["act"], "settings_view");
        assert_eq!(fetch["action"]["plugin"], original["action"]["plugin"]);
        assert_ne!(fetch["key"], original["key"]);
        assert!(
            fetch["action"]["fields"]
                .as_str()
                .unwrap()
                .contains("/docbert/")
        );
        assert_eq!(changed.as_array().unwrap().len(), 2);
        assert_eq!(session.handle(json!({"op":"events"})).unwrap(), changed);
        assert_eq!(
            session.handle(json!({"op":"take_events"})).unwrap(),
            changed
        );
        assert_eq!(
            session.handle(json!({"op":"take_events"})).unwrap(),
            json!([])
        );
    }

    #[test]
    fn mixed_observations_match_the_raw_queue_across_peek_drain_and_reset() {
        ensure_plugins_installed();
        let mut session = RuneSession::new().unwrap();
        let expected = json!([
            {"Pair": {"Discard": 41}},
            {"CloseRun": {"run": "parent"}},
            "RefreshRepos",
        ]);
        let raw = [
            WorkspaceEvent::Pair(PairRequest::Discard(41)),
            WorkspaceEvent::CloseRun {
                run: heiko_agent::tool::RunId("parent".into()),
                class_a: None,
            },
            WorkspaceEvent::RefreshRepos,
        ];
        let ops = ["events", "take_events", "reset"];
        for first in ops {
            for second in ops {
                for third in ops {
                    session.handle(json!({"op": "reset"})).unwrap();
                    let mut model = json!([]);
                    let mut raw_model = Vec::new();
                    for op in [first, second, third] {
                        if op != "reset" {
                            session
                                .runner
                                .state_mut()
                                .pending_workspace_events
                                .extend(raw.iter().cloned());
                            raw_model.extend(raw.iter().cloned());
                            model.as_array_mut().unwrap().extend(
                                expected.as_array().unwrap().iter().cloned(),
                            );
                        }
                        assert_eq!(
                            session.runner.state().pending_workspace_events,
                            raw_model,
                        );
                        let observed =
                            session.handle(json!({"op": op})).unwrap();
                        if op == "reset" {
                            assert!(observed.is_null());
                        } else {
                            assert_eq!(observed, model);
                        }
                        if op != "events" {
                            raw_model.clear();
                            model = json!([]);
                        }
                        assert_eq!(
                            session.runner.state().pending_workspace_events,
                            raw_model,
                        );
                    }
                }
            }
        }
    }
}
