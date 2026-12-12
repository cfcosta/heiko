//! Headless Rune test driver over `rune::Runtime<RuneShellState>`.
//!
//! Executes JSON commands (`open`, `resize`, `click`, `elements`, `events`,
//! `state`) and projects Rune's presented elements into
//! [`heiko_ui_data::probe::ProbedBox`] so `runs_out_rect` layout-law checks
//! run natively without a display server.

use heiko_ui_data::probe::{ProbeRect, ProbedBox, SCROLLER, runs_out_rect};
use heiko_ui_kit_rune::assets::register_fonts;
use rune::{ClickError, ElementInfo, Env, KeyEvent, Runtime};
use serde::{Deserialize, Serialize};

use crate::{
    shell::{handle_key, view},
    state::{
        RuneShellState,
        ShellAction,
        ShellCommand,
        ShellEvent,
        ShellRoute,
        ShellStateSnapshot,
    },
};

/// JSON command accepted by [`RuneScreenRunner::execute`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "cmd")]
pub enum RunnerCommand {
    Open { route: String },
    Resize { width: f32, height: f32 },
    Click { key: String },
    Elements,
    Events,
    State,
}

/// Serializable element geometry returned by `RunnerCommand::Elements`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementSnapshot {
    pub id: String,
    pub kind: String,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// JSON response returned by [`RuneScreenRunner::execute`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum RunnerResponse {
    Ok {
        state: ShellStateSnapshot,
    },
    Error {
        message: String,
    },
    Elements {
        viewport: [f32; 2],
        elements: Vec<ElementSnapshot>,
        overflow_ids: Vec<String>,
    },
    Events {
        events: Vec<ShellEvent>,
        commands: Vec<ShellCommand>,
    },
    State {
        state: ShellStateSnapshot,
    },
}

/// Headless driver for [`RuneShellState`] over [`rune::Runtime`].
pub struct RuneScreenRunner {
    runtime: Runtime<RuneShellState>,
    viewport: (f32, f32),
    scale: f32,
}

impl RuneScreenRunner {
    /// Creates a headless runner with `state` and initial `viewport` `(width, height)`.
    pub fn new(mut state: RuneShellState, viewport: (f32, f32)) -> Self {
        let scale = 1.0;
        state.window_size = viewport;
        state.apply(ShellAction::Resize(viewport.0));
        state.set_event_observation(true);
        let env = Env::new(true, scale);
        let mut runtime = Runtime::new(state, view, viewport, env);
        register_fonts(&mut runtime);
        runtime.on_key = Some(handle_key);
        let mut runner = Self {
            runtime,
            viewport,
            scale,
        };
        runner.settle();
        runner
    }

    /// Creates a runner with exactly the requested root or returns its load error.
    pub fn with_root(
        mut state: RuneShellState,
        viewport: (f32, f32),
        roots: &crate::shell::root::Catalog,
        choice: &crate::shell::root::Choice,
    ) -> Result<Self, crate::shell::root::Error> {
        state.window_size = viewport;
        state.choose_root(roots, choice)?;
        Ok(Self::new(state, viewport))
    }

    pub fn choose_root(
        &mut self,
        roots: &crate::shell::root::Catalog,
        choice: &crate::shell::root::Choice,
    ) -> Result<(), crate::shell::root::Error> {
        self.runtime.state.choose_root(roots, choice)?;
        self.runtime.invalidate();
        self.settle();
        Ok(())
    }

    pub fn root(&self) -> crate::shell::root::Choice {
        self.runtime.state.root()
    }

    /// Creates a headless runner preloaded with [`RuneShellState::sample`].
    pub fn sample(viewport: (f32, f32)) -> Self {
        Self::new(RuneShellState::sample(), viewport)
    }

    /// Read-only access to the underlying shell state.
    pub fn state(&self) -> &RuneShellState {
        &self.runtime.state
    }

    /// Mutable access to the underlying shell state.
    pub fn state_mut(&mut self) -> &mut RuneShellState {
        &mut self.runtime.state
    }

    /// Current viewport `(width, height)` in logical pixels.
    pub const fn viewport(&self) -> (f32, f32) {
        self.viewport
    }

    /// Advances the headless runtime and settles animations.
    pub fn settle(&mut self) {
        self.runtime.frame(0.0);
        self.runtime.settle_all();
        self.runtime.frame(1.0 / 60.0);
    }

    /// Navigates to `route` and renders a settled frame.
    pub fn open(&mut self, route: ShellRoute) {
        self.runtime.state.apply(ShellAction::Navigate(route));
        self.runtime.invalidate();
        self.settle();
    }

    /// Resizes the headless viewport, updates responsive layout state, and renders.
    pub fn resize(&mut self, width: f32, height: f32) {
        let width = width.max(1.0);
        let height = height.max(1.0);
        self.viewport = (width, height);
        self.runtime.state.window_size = (width, height);
        self.runtime.state.apply(ShellAction::Resize(width));
        self.runtime.set_viewport(self.viewport, self.scale);
        self.runtime.invalidate();
        self.settle();
    }

    /// Marks the runtime dirty so the next [`Self::settle`] rebuilds the view tree.
    pub fn invalidate(&mut self) {
        self.runtime.invalidate();
    }

    /// Clicks the live element with key `key` and renders a settled frame.
    pub fn click(&mut self, key: &str) -> Result<(), ClickError> {
        self.runtime.try_click(key)?;
        self.settle();
        Ok(())
    }

    /// Clicks at logical window coordinates `(x, y)` and renders a settled frame.
    pub fn click_xy(&mut self, x: f32, y: f32) {
        self.runtime.pointer_move(x, y);
        self.runtime.pointer_down(x, y);
        self.runtime.pointer_up(x, y);
        self.settle();
    }

    /// Answers the native chooser in a headless test and applies its callback.
    pub fn resolve_file_dialog(
        &mut self,
        path: Option<std::path::PathBuf>,
    ) -> Result<(), rune::FileDialogError> {
        self.runtime.resolve_file_dialog(path)?;
        self.settle();
        Ok(())
    }

    /// Drags between two logical window coordinates and settles the frame.
    pub fn drag_xy(&mut self, from: (f32, f32), to: (f32, f32)) {
        self.runtime.pointer_move(from.0, from.1);
        self.runtime.pointer_down(from.0, from.1);
        self.runtime.frame(0.0);
        self.runtime.pointer_move(to.0, to.1);
        self.runtime.frame(0.0);
        self.runtime.pointer_up(to.0, to.1);
        self.settle();
    }

    /// Dispatches a keyboard event through Rune's key routing and renders.
    pub fn send_key(&mut self, ev: KeyEvent) {
        self.runtime.key(ev);
        self.settle();
    }

    #[cfg(test)]
    pub(crate) fn send_physical_key(
        &mut self,
        input: rune::PhysicalInput,
        logical: KeyEvent,
    ) {
        self.runtime.physical_key_input(input, logical, None);
        self.settle();
    }

    #[cfg(test)]
    pub(crate) fn accessibility_json(&self) -> serde_json::Value {
        self.runtime.accessibility_json()
    }

    #[cfg(test)]
    pub(crate) fn accessibility_action(
        &mut self,
        key: &str,
        action: rune::accesskit::Action,
        data: Option<rune::accesskit::ActionData>,
    ) -> bool {
        let accepted = self.runtime.accessibility_action(key, action, data);
        self.settle();
        accepted
    }

    /// Dispatches a synthetic input-method event (composition, commit,
    /// reconversion) through Rune's IME routing and renders. It reaches the
    /// focused field as a platform IME would, but no input method runs.
    pub fn ime(&mut self, ev: rune::Ime) {
        self.runtime.ime(ev);
        self.settle();
    }

    /// Attaches a headless [`rune::clipboard::MemoryClipboard`] to the runtime.
    pub fn use_clipboard(
        &mut self,
        clipboard: &rune::clipboard::MemoryClipboard,
    ) {
        self.runtime.use_clipboard(clipboard);
    }

    /// Dispatches a rich clipboard paste through Rune's paste routing and renders.
    pub fn paste_content(&mut self, content: rune::ClipboardContent) {
        self.runtime.paste_content(content);
        self.settle();
    }

    /// Sets the composer text and re-renders so submit buttons / slash popovers update.
    pub fn set_composer(&mut self, text: impl Into<String>) {
        self.runtime.state.set_composer_text(text);
        self.runtime.invalidate();
        self.settle();
    }

    /// Returns Rune's presented elements for the current settled frame.
    pub fn elements(&self) -> Vec<ElementInfo> {
        self.runtime.elements()
    }

    /// The interactive Rune node hit at a logical window point.
    pub fn hit_path(&self, x: f32, y: f32) -> Option<String> {
        self.runtime
            .element_at_with(x, y, rune::Pick::new().interactive(true))
            .map(|hit| hit.path().to_owned())
    }

    /// Converts Rune's presented elements into [`ProbedBox`]es for `heiko-ui-data` layout-law checks.
    pub fn probed_boxes(&self) -> Vec<ProbedBox> {
        self.runtime
            .elements()
            .into_iter()
            .filter(|el| {
                !el.exiting
                    && !el.virtual_extent
                    && el.rect[2] > 0.0
                    && el.rect[3] > 0.0
            })
            .map(element_to_probed_box)
            .collect()
    }

    /// Returns every [`ProbedBox`] that runs out of the viewport horizontally according to [`runs_out_rect`].
    pub fn overflow_boxes(&self) -> Vec<ProbedBox> {
        let boxes = self.probed_boxes();
        let width = self.viewport.0;
        let refs: Vec<(&str, ProbeRect)> =
            boxes.iter().map(|b| (b.kind, b.rect)).collect();
        boxes
            .iter()
            .filter(|b| {
                runs_out_rect(b.kind, b.rect, refs.iter().copied(), width)
            })
            .cloned()
            .collect()
    }

    /// Executes a typed [`RunnerCommand`].
    pub fn execute(&mut self, cmd: RunnerCommand) -> RunnerResponse {
        match cmd {
            RunnerCommand::Open { route } => match ShellRoute::parse(&route) {
                Some(parsed) => {
                    self.open(parsed);
                    RunnerResponse::Ok {
                        state: self.runtime.state.snapshot(),
                    }
                }
                None => RunnerResponse::Error {
                    message: format!("unknown route: {route}"),
                },
            },
            RunnerCommand::Resize { width, height } => {
                self.resize(width, height);
                RunnerResponse::Ok {
                    state: self.runtime.state.snapshot(),
                }
            }
            RunnerCommand::Click { key } => match self.click(&key) {
                Ok(()) => RunnerResponse::Ok {
                    state: self.runtime.state.snapshot(),
                },
                Err(err) => RunnerResponse::Error {
                    message: err.to_string(),
                },
            },
            RunnerCommand::Elements => {
                let boxes = self.probed_boxes();
                let overflow_ids =
                    self.overflow_boxes().into_iter().map(|b| b.id).collect();
                let elements = boxes
                    .into_iter()
                    .map(|b| ElementSnapshot {
                        id: b.id,
                        kind: b.kind.to_owned(),
                        text: b.text,
                        x: b.rect.x,
                        y: b.rect.y,
                        width: b.rect.width,
                        height: b.rect.height,
                    })
                    .collect();
                RunnerResponse::Elements {
                    viewport: [self.viewport.0, self.viewport.1],
                    elements,
                    overflow_ids,
                }
            }
            RunnerCommand::Events => RunnerResponse::Events {
                events: self.runtime.state.take_events(),
                commands: self.runtime.state.drain_commands(),
            },
            RunnerCommand::State => RunnerResponse::State {
                state: self.runtime.state.snapshot(),
            },
        }
    }

    /// Parses and executes a JSON command string, returning serialized JSON.
    pub fn execute_json(
        &mut self,
        input: &str,
    ) -> Result<serde_json::Value, String> {
        let cmd: RunnerCommand =
            serde_json::from_str(input).map_err(|e| e.to_string())?;
        let resp = self.execute(cmd);
        serde_json::to_value(resp).map_err(|e| e.to_string())
    }
}

fn element_to_probed_box(info: ElementInfo) -> ProbedBox {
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
}
