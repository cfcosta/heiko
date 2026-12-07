//! Headless Rune [`ScreenRunner`] for Luau `t.screen` UI tests.
//!
//! Runs directly on [`heiko_ui_rune::RuneScreenRunner`] and
//! [`heiko_ui_tree_rune`] with zero GPUI or display-server dependencies.

use std::sync::{Arc, Once, mpsc};

use heiko_luau_plugins_host::runtime::{ScreenRunner, ScreenSession};
use heiko_ui_plugin::tree::Node;
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    RunnerCommand,
    RunnerResponse,
};
use heiko_ui_tree_rune::Draw;
use serde_json::{Value, json};

const DEFAULT_VIEWPORT: (f32, f32) = (1280.0, 800.0);

static PLUGINS_INSTALLED: Once = Once::new();

pub(crate) fn ensure_plugins_installed() {
    PLUGINS_INSTALLED.call_once(|| {
        heiko_ui_state::plugins::install_if_unset(|| {
            heiko_plugins::plugins()
                .host(heiko_tools_host::ToolsHost)
                .host(heiko_vcs_host::VcsHost)
                .host(heiko_direnv::DirenvHost)
                .host(heiko_mcp_host::McpHost)
                .host(heiko_phones::PhonesHost)
                .host(heiko_decide::DecideHost)
                .host(heiko_sqlite::SqliteHost)
                .host(heiko_chatgpt::ChatGptHost)
                .host(heiko_google::GoogleHost)
                .host(heiko_luau_plugins_host::LuauPluginsHost)
                .host(heiko_codemode_host::CodemodeHost)
                .host(heiko_agents_host::AgentsHost)
        });
        let _ = heiko_luau_plugins_host::built_in::load_at_start();
    });
}

/// Returns a [`ScreenRunner`] backed by headless Rune + [`crate`] demo screens.
pub fn screen_runner() -> Arc<dyn ScreenRunner> {
    Arc::new(DemoScreenRunner)
}

struct DemoScreenRunner;

struct Request {
    args: Value,
    reply: mpsc::Sender<Result<Value, String>>,
}

struct ChannelSession {
    tx: mpsc::Sender<Request>,
}

impl ScreenRunner for DemoScreenRunner {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        ensure_plugins_installed();
        let (tx, rx) = mpsc::channel::<Request>();
        std::thread::Builder::new()
            .name("heiko-rune-screen-test".into())
            .spawn(move || {
                let mut session = RuneSession {
                    runner: RuneScreenRunner::new(
                        RuneShellState::sample(),
                        DEFAULT_VIEWPORT,
                    ),
                    tree_actions: Vec::new(),
                };
                while let Ok(req) = rx.recv() {
                    let res = session.handle(req.args);
                    let _ = req.reply.send(res);
                }
            })
            .map_err(|e| format!("cannot spawn Rune screen test thread: {e}"))?;
        Ok(Box::new(ChannelSession { tx }))
    }
}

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
}

struct RuneSession {
    runner: RuneScreenRunner,
    tree_actions: Vec<Value>,
}

impl RuneSession {
    fn handle(&mut self, args: Value) -> Result<Value, String> {
        let cmd = args
            .get("cmd")
            .and_then(Value::as_str)
            .ok_or_else(|| "screen call missing string `cmd`".to_owned())?;
        match cmd {
            "screens" => {
                let names: Vec<&str> =
                    crate::SCREENS.iter().map(|(name, _)| *name).collect();
                Ok(json!({ "screens": names }))
            }
            "open" => {
                let screen = args
                    .get("screen")
                    .or_else(|| args.get("route"))
                    .and_then(Value::as_str)
                    .unwrap_or("run");
                let route = map_screen_to_route(screen);
                match self.runner.execute(RunnerCommand::Open {
                    route: route.to_owned(),
                }) {
                    RunnerResponse::Ok { state } => Ok(json!({
                        "ok": true,
                        "route": state.route,
                    })),
                    RunnerResponse::Error { message } => Err(message),
                    _ => Ok(json!({ "ok": true })),
                }
            }
            "render_tree" => {
                let node_val = args
                    .get("tree")
                    .or_else(|| args.get("node"))
                    .cloned()
                    .unwrap_or(Value::Null);
                let node: Node = serde_json::from_value(node_val)
                    .map_err(|e| format!("invalid plugin tree node: {e}"))?;
                let palette = &heiko_ui_data::theme::Palette::HEIKO;
                let _view = Draw::<()>::new(palette, "test").draw(&node);
                Ok(json!({ "ok": true }))
            }
            "take_tree_actions" => {
                let taken = std::mem::take(&mut self.tree_actions);
                Ok(json!({ "actions": taken }))
            }
            "resize" => {
                let width = args
                    .get("width")
                    .and_then(Value::as_f64)
                    .unwrap_or(1280.0) as f32;
                let height = args
                    .get("height")
                    .and_then(Value::as_f64)
                    .unwrap_or(800.0) as f32;
                match self.runner.execute(RunnerCommand::Resize { width, height }) {
                    RunnerResponse::Ok { state } => Ok(json!({
                        "ok": true,
                        "viewport_width": state.viewport_width,
                    })),
                    RunnerResponse::Error { message } => Err(message),
                    _ => Ok(json!({ "ok": true })),
                }
            }
            "click" => {
                let key = args
                    .get("key")
                    .or_else(|| args.get("id"))
                    .or_else(|| args.get("text"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| "click missing `key`/`id`/`text`".to_owned())?;
                match self.runner.execute(RunnerCommand::Click {
                    key: key.to_owned(),
                }) {
                    RunnerResponse::Ok { state } => Ok(json!({
                        "ok": true,
                        "route": state.route,
                    })),
                    RunnerResponse::Error { message } => Err(message),
                    _ => Ok(json!({ "ok": true })),
                }
            }
            "reset" => {
                self.runner = RuneScreenRunner::new(
                    RuneShellState::sample(),
                    DEFAULT_VIEWPORT,
                );
                self.tree_actions.clear();
                Ok(json!({ "ok": true }))
            }
            "elements" => match self.runner.execute(RunnerCommand::Elements) {
                RunnerResponse::Elements {
                    viewport,
                    elements,
                    overflow_ids,
                } => Ok(json!({
                    "viewport": viewport,
                    "elements": elements,
                    "overflow_ids": overflow_ids,
                })),
                RunnerResponse::Error { message } => Err(message),
                _ => Ok(json!({ "elements": [] })),
            },
            "route" => match self.runner.execute(RunnerCommand::State) {
                RunnerResponse::Ok { state } => Ok(json!({ "route": state.route })),
                RunnerResponse::Error { message } => Err(message),
                _ => Ok(json!({ "route": "" })),
            },
            "events" | "take_events" => match self.runner.execute(RunnerCommand::Events) {
                RunnerResponse::Events { events, .. } => Ok(json!({ "events": events })),
                RunnerResponse::Error { message } => Err(message),
                _ => Ok(json!({ "events": [] })),
            },
            "assert_visible" => {
                let target = args
                    .get("id")
                    .or_else(|| args.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match self.runner.execute(RunnerCommand::Elements) {
                    RunnerResponse::Elements { elements, .. } => {
                        let found = elements.iter().any(|el| {
                            el.id.contains(target) || el.text.contains(target)
                        });
                        if found {
                            Ok(json!({ "ok": true }))
                        } else {
                            Err(format!("element '{target}' not visible"))
                        }
                    }
                    RunnerResponse::Error { message } => Err(message),
                    _ => Err("failed to query elements".to_owned()),
                }
            }
            "assert_text" => {
                let needle = args
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                match self.runner.execute(RunnerCommand::Elements) {
                    RunnerResponse::Elements { elements, .. } => {
                        let found =
                            elements.iter().any(|el| el.text.contains(needle));
                        if found {
                            Ok(json!({ "ok": true }))
                        } else {
                            Err(format!("text '{needle}' not found"))
                        }
                    }
                    RunnerResponse::Error { message } => Err(message),
                    _ => Err("failed to query elements".to_owned()),
                }
            }
            "assert_layout_clean" => {
                match self.runner.execute(RunnerCommand::Elements) {
                    RunnerResponse::Elements { overflow_ids, .. } => {
                        if overflow_ids.is_empty() {
                            Ok(json!({ "ok": true }))
                        } else {
                            Err(format!(
                                "layout overflow ids: {}",
                                overflow_ids.join(", ")
                            ))
                        }
                    }
                    RunnerResponse::Error { message } => Err(message),
                    _ => Err("failed to check layout".to_owned()),
                }
            }
            "__failure_context" => match self.runner.execute(RunnerCommand::State) {
                RunnerResponse::Ok { state } => Ok(json!({
                    "route": state.route,
                    "viewport_width": state.viewport_width,
                })),
                _ => Ok(json!({})),
            },
            "preview" | "click_xy" | "type" | "key" | "host_update" => {
                Ok(json!({ "ok": true }))
            }
            other => Err(format!("unknown screen command: {other}")),
        }
    }
}

fn map_screen_to_route(screen: &str) -> &str {
    match screen {
        s if s.starts_with("inbox") => "inbox",
        "runs" | "history" => "runs",
        "more" | "plugins" | "models" | "phones" => "more",
        "new" => "new",
        _ => "run",
    }
}
