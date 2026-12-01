//! Headless GPUI [`ScreenRunner`] for Luau `t.screen` UI tests.
//!
//! Each screen test gets a fresh OS thread owning a [`gpui::TestAppContext`]
//! and [`gpui::VisualTestContext`] (both `!Send`), with [`heiko_ui_kit::probe`]
//! installed so Luau tests can click controls by id/text, inject `HostUpdate`s,
//! inspect emitted `WorkspaceEvent`s, and verify desktop/phone layout
//! invariants with zero Rust recompilation.

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, Once, mpsc},
};

use gpui::{
    Context,
    Entity,
    IntoElement,
    Modifiers,
    Render,
    TestAppContext,
    VisualTestContext,
    Window,
    div,
    prelude::*,
    px,
    size,
};
use heiko_luau_plugins_host::runtime::{ScreenRunner, ScreenSession};
use heiko_ui_kit::probe::{self, ProbedElement};
use heiko_ui_remote::{
    Workspace,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use heiko_ui_tree::{Act as TreeAct, Draw, Node};
use serde_json::{Value, json};

static PLUGINS_INSTALLED: Once = Once::new();

fn ensure_plugins_installed() {
    PLUGINS_INSTALLED.call_once(|| {
        if !heiko_ui_remote::plugins::installed() {
            heiko_ui_remote::plugins::install(
                heiko_plugins::plugins()
                    .host(heiko_tools_host::ToolsHost)
                    .host(heiko_direnv::DirenvHost)
                    .host(heiko_mcp_host::McpHost)
                    .host(heiko_phones::PhonesHost)
                    .host(heiko_decide::DecideHost)
                    .host(heiko_sqlite::SqliteHost)
                    .host(heiko_chatgpt::ChatGptHost)
                    .host(heiko_luau_plugins_host::LuauPluginsHost),
            );
        }
        let _ = heiko_luau_plugins_host::built_in::load_at_start();
    });
}

/// Returns a [`ScreenRunner`] backed by headless GPUI + [`crate`] demo screens.
pub fn screen_runner() -> Arc<dyn ScreenRunner> {
    Arc::new(DemoScreenRunner)
}

struct DemoScreenRunner;

impl ScreenRunner for DemoScreenRunner {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        let (tx, rx) = mpsc::channel::<Request>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        std::thread::Builder::new()
            .name("heiko-screen-test".into())
            .spawn(move || run_gpui_thread(rx, ready_tx))
            .map_err(|error| {
                format!("cannot spawn GPUI test thread: {error}")
            })?;
        ready_rx
            .recv()
            .map_err(|_| "GPUI test thread exited before ready".to_owned())??;
        Ok(Box::new(ChannelSession { tx }))
    }
}

struct Request {
    args: Value,
    reply: mpsc::Sender<Result<Value, String>>,
}

struct ChannelSession {
    tx: mpsc::Sender<Request>,
}

impl ScreenSession for ChannelSession {
    fn call(&mut self, args: Value) -> Result<Value, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.tx
            .send(Request {
                args,
                reply: reply_tx,
            })
            .map_err(|_| "GPUI screen test session ended".to_owned())?;
        reply_rx
            .recv()
            .map_err(|_| "GPUI screen test session crashed".to_owned())?
    }
}

struct TreeSandbox {
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    acted: Rc<RefCell<Vec<TreeAct>>>,
}

impl Render for TreeSandbox {
    fn render(
        &mut self,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        probe::clear(cx);
        let theme = heiko_ui_kit::theme::theme(cx).clone();
        let acted = self.acted.clone();
        let width = *self.width.borrow();
        let mut draw = Draw::new(&theme, "plugin-test")
            .on_act(Rc::new(move |act, _| acted.borrow_mut().push(act)));
        draw.width = width;
        let drawn = draw.draw(&self.node.borrow(), cx);
        div()
            .id("tree-sandbox")
            .w(px(width))
            .size_full()
            .overflow_y_scroll()
            .child(div().w(px(width)).child(drawn))
    }
}

struct TreeWindow {
    cx: VisualTestContext,
    node: Rc<RefCell<Node>>,
    width: Rc<RefCell<f32>>,
    acted: Rc<RefCell<Vec<TreeAct>>>,
}

struct Driver {
    app_cx: TestAppContext,
    workspace: Entity<Workspace>,
    cx: VisualTestContext,
    events: Rc<RefCell<Vec<WorkspaceEvent>>>,
    host: Arc<crate::DemoHost>,
    tree: Option<TreeWindow>,
    in_tree: bool,
    width: f32,
    height: f32,
}

impl Driver {
    fn new() -> Self {
        let mut app_cx = TestAppContext::single();
        app_cx.update(|cx| {
            heiko_ui_kit::init(cx);
            probe::install(cx);
        });
        let width = 1440.;
        let height = 900.;
        let window =
            app_cx.open_window(size(px(width), px(height)), |window, cx| {
                Workspace::new(
                    "heiko",
                    Vec::new(),
                    crate::catalog(),
                    window,
                    cx,
                )
            });
        let workspace = window.entity(&app_cx).expect("workspace entity");
        let mut cx = VisualTestContext::from_window(window.into(), &app_cx);
        let events: Rc<RefCell<Vec<WorkspaceEvent>>> = Rc::default();
        {
            let recorded = events.clone();
            cx.update(|_, cx| {
                cx.subscribe(
                    &workspace,
                    move |_, event: &WorkspaceEvent, _| {
                        recorded.borrow_mut().push(event.clone());
                    },
                )
                .detach();
            });
        }
        workspace.update(&mut cx, |ws, cx| {
            ws.add_history(crate::history(), cx);
            ws.set_catalog(crate::catalog(), cx);
        });
        let host = cx.update(|_, cx| crate::start(&workspace, cx));
        events.borrow_mut().clear();
        let mut driver = Self {
            app_cx,
            workspace,
            cx,
            events,
            host,
            tree: None,
            in_tree: false,
            width,
            height,
        };
        driver.settle();
        driver
    }

    fn ensure_tree(&mut self) -> &mut TreeWindow {
        if self.tree.is_none() {
            let node = Rc::new(RefCell::new(Node::Empty {
                text: String::new(),
            }));
            let width = Rc::new(RefCell::new(self.width));
            let acted: Rc<RefCell<Vec<TreeAct>>> = Rc::default();
            let window = self.app_cx.open_window(
                size(px(self.width), px(self.height)),
                {
                    let (node, width, acted) =
                        (node.clone(), width.clone(), acted.clone());
                    move |_, _| TreeSandbox { node, width, acted }
                },
            );
            let cx =
                VisualTestContext::from_window(window.into(), &self.app_cx);
            self.tree = Some(TreeWindow {
                cx,
                node,
                width,
                acted,
            });
        }
        self.tree.as_mut().expect("tree window initialized")
    }

    fn active_cx(&mut self) -> &mut VisualTestContext {
        if self.in_tree
            && let Some(tree) = self.tree.as_mut()
        {
            return &mut tree.cx;
        }
        &mut self.cx
    }

    fn settle(&mut self) {
        let cx = self.active_cx();
        cx.run_until_parked();
        cx.update(|window, cx| window.draw(cx).clear(cx));
    }

    fn probed(&mut self) -> Vec<ProbedElement> {
        self.active_cx().update(|_, cx| probe::snapshot(cx))
    }

    fn find_element(
        &mut self,
        selector: &str,
    ) -> Result<ProbedElement, String> {
        let elements = self.probed();
        if let Some(found) = elements.iter().find(|el| el.id == selector) {
            return Ok(found.clone());
        }
        if let Some(found) = elements.iter().find(|el| el.text == selector) {
            return Ok(found.clone());
        }
        let lower = selector.to_lowercase();
        if let Some(found) = elements
            .iter()
            .find(|el| el.text.to_lowercase().contains(&lower))
        {
            return Ok(found.clone());
        }
        let available: Vec<String> = elements
            .iter()
            .map(|el| format!("{}({:?})", el.kind, el.id))
            .collect();
        Err(format!(
            "element {selector:?} not found; visible elements: [{}]",
            available.join(", ")
        ))
    }

    fn handle(&mut self, args: Value) -> Result<Value, String> {
        let op = args["op"]
            .as_str()
            .ok_or_else(|| "missing `op` in tools.ui call".to_owned())?;
        match op {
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
                let host = self.host.clone();
                let opened = self.workspace.update(&mut self.cx, |ws, cx| {
                    crate::open(screen, ws, &host, cx)
                });
                if !opened {
                    return Err(format!("unknown demo screen {screen:?}"));
                }
                self.settle();
                Ok(Value::Null)
            }
            "render_tree" => {
                let piece = &args["node"];
                let parsed = heiko_luau_plugins::ui::embed(piece, "plugin");
                let (w, h) = (self.width, self.height);
                let tree = self.ensure_tree();
                *tree.node.borrow_mut() = parsed;
                *tree.width.borrow_mut() = w;
                tree.cx.simulate_resize(size(px(w), px(h)));
                self.in_tree = true;
                self.settle();
                Ok(Value::Null)
            }
            "take_tree_actions" => {
                let drained: Vec<TreeAct> = self
                    .tree
                    .as_ref()
                    .map(|tree| tree.acted.borrow_mut().drain(..).collect())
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
                if self.in_tree {
                    let tree = self.ensure_tree();
                    *tree.width.borrow_mut() = width;
                    tree.cx.simulate_resize(size(px(width), px(height)));
                } else {
                    let phone = width <= 500.;
                    self.workspace.update(&mut self.cx, |ws, cx| {
                        ws.set_frame(phone.then_some((width, height)), cx);
                    });
                    self.cx.simulate_resize(size(px(width), px(height)));
                }
                self.settle();
                Ok(Value::Null)
            }
            "click" => {
                let selector = args["selector"]
                    .as_str()
                    .ok_or_else(|| "click requires `selector`".to_owned())?;
                let el = self.find_element(selector)?;
                let w: f32 = el.bounds.size.width.into();
                let h: f32 = el.bounds.size.height.into();
                if w <= 0. || h <= 0. {
                    return Err(format!(
                        "element {selector:?} has zero size ({w}x{h})"
                    ));
                }
                self.active_cx()
                    .simulate_click(el.bounds.center(), Modifiers::none());
                self.settle();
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
                self.active_cx().simulate_click(
                    gpui::point(px(x), px(y)),
                    Modifiers::none(),
                );
                self.settle();
                Ok(Value::Null)
            }
            "reset" => {
                self.in_tree = false;
                self.width = 1440.;
                self.height = 900.;
                if let Some(tree) = self.tree.as_ref() {
                    tree.acted.borrow_mut().clear();
                }
                self.workspace.update(&mut self.cx, |ws, cx| {
                    ws.set_frame(None, cx);
                    ws.finish_setup(cx);
                });
                self.cx.simulate_resize(size(px(1440.), px(900.)));
                self.events.borrow_mut().clear();
                self.settle();
                Ok(Value::Null)
            }
            "type" => {
                let text = args["text"]
                    .as_str()
                    .ok_or_else(|| "type requires `text`".to_owned())?;
                self.active_cx().simulate_input(text);
                self.settle();
                Ok(Value::Null)
            }
            "key" => {
                let keystrokes = args["keystrokes"]
                    .as_str()
                    .ok_or_else(|| "key requires `keystrokes`".to_owned())?;
                self.active_cx().simulate_keystrokes(keystrokes);
                self.settle();
                Ok(Value::Null)
            }
            "host_update" => {
                let update: HostUpdate = serde_json::from_value(
                    args["update"].clone(),
                )
                .map_err(|error| format!("invalid HostUpdate: {error}"))?;
                self.workspace.update(&mut self.cx, |ws, cx| {
                    ws.apply(update, cx);
                });
                self.settle();
                Ok(Value::Null)
            }
            "elements" => {
                let list: Vec<Value> = self
                    .probed()
                    .into_iter()
                    .map(|el| {
                        let x: f32 = el.bounds.origin.x.into();
                        let y: f32 = el.bounds.origin.y.into();
                        let w: f32 = el.bounds.size.width.into();
                        let h: f32 = el.bounds.size.height.into();
                        json!({
                            "id": el.id,
                            "kind": el.kind,
                            "text": el.text,
                            "x": x,
                            "y": y,
                            "w": w,
                            "h": h,
                        })
                    })
                    .collect();
                Ok(Value::Array(list))
            }
            "route" => {
                let route = self
                    .workspace
                    .read_with(&self.cx, |ws, _| format!("{:?}", ws.route()));
                Ok(json!(route))
            }
            "events" => {
                let events: Vec<Value> = self
                    .events
                    .borrow()
                    .iter()
                    .filter_map(|e| serde_json::to_value(e).ok())
                    .collect();
                Ok(Value::Array(events))
            }
            "take_events" => {
                let drained: Vec<WorkspaceEvent> =
                    self.events.borrow_mut().drain(..).collect();
                let events: Vec<Value> = drained
                    .iter()
                    .filter_map(|e| serde_json::to_value(e).ok())
                    .collect();
                Ok(Value::Array(events))
            }
            "assert_visible" => {
                let selector = args["selector"].as_str().ok_or_else(|| {
                    "assert_visible requires `selector`".to_owned()
                })?;
                let el = self.find_element(selector)?;
                let w: f32 = el.bounds.size.width.into();
                let h: f32 = el.bounds.size.height.into();
                if w <= 0. || h <= 0. {
                    return Err(format!(
                        "element {selector:?} has zero size ({w}x{h})"
                    ));
                }
                Ok(Value::Null)
            }
            "assert_text" => {
                let needle = args["text"]
                    .as_str()
                    .ok_or_else(|| "assert_text requires `text`".to_owned())?;
                let elements = self.probed();
                if elements.iter().any(|el| el.text.contains(needle)) {
                    return Ok(Value::Null);
                }
                let texts: Vec<&str> =
                    elements.iter().map(|el| el.text.as_str()).collect();
                Err(format!(
                    "text {needle:?} not found on screen; visible texts: {texts:?}"
                ))
            }
            "assert_layout_clean" => {
                let elements = self.probed();
                let mut problems = Vec::new();
                for el in elements {
                    let x: f32 = el.bounds.origin.x.into();
                    let w: f32 = el.bounds.size.width.into();
                    let h: f32 = el.bounds.size.height.into();
                    if w <= 0. || h <= 0. {
                        problems.push(format!(
                            "{}({:?}) has zero size ({w:.1}x{h:.1})",
                            el.kind, el.id
                        ));
                    }
                    if x < -1. || x + w > self.width + 1. {
                        problems.push(format!(
                            "{}({:?}) overflows horizontally: x={x:.1}..{:.1} \
                             outside 0..{:.1}",
                            el.kind,
                            el.id,
                            x + w,
                            self.width
                        ));
                    }
                }
                if problems.is_empty() {
                    Ok(Value::Null)
                } else {
                    Err(format!(
                        "layout violations at {}x{}:\n- {}",
                        self.width,
                        self.height,
                        problems.join("\n- ")
                    ))
                }
            }
            other => Err(format!("unknown tools.ui op {other:?}")),
        }
    }
}

fn run_gpui_thread(
    rx: mpsc::Receiver<Request>,
    ready_tx: mpsc::Sender<Result<(), String>>,
) {
    ensure_plugins_installed();
    let mut driver = Driver::new();
    let _ = ready_tx.send(Ok(()));
    while let Ok(req) = rx.recv() {
        let result = driver.handle(req.args);
        let _ = req.reply.send(result);
    }
}
