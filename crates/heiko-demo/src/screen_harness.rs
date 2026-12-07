//! Headless GPUI [`ScreenRunner`] for Luau `t.screen` UI tests.
//!
//! Each screen test gets a fresh OS thread owning a [`gpui::TestAppContext`]
//! and [`gpui::VisualTestContext`] (both `!Send`), with [`heiko_ui_kit::probe`]
//! installed so Luau tests can click controls by id/text, inject `HostUpdate`s,
//! inspect emitted `WorkspaceEvent`s, and verify desktop/phone layout
//! invariants with zero Rust recompilation.

use std::{
    cell::RefCell,
    fmt::Write as _,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Once, mpsc},
};

use gpui::{
    Context,
    Entity,
    HeadlessAppContext,
    IntoElement,
    Modifiers,
    PlatformHeadlessRenderer,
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
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};

static PLUGINS_INSTALLED: Once = Once::new();

pub(crate) fn ensure_plugins_installed() {
    PLUGINS_INSTALLED.call_once(|| {
        if !heiko_ui_remote::plugins::installed() {
            heiko_ui_remote::plugins::install(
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
                    .host(heiko_agents_host::AgentsHost),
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

    fn failure_context(&mut self, label: &str) -> Option<String> {
        self.call(json!({
            "op": "__failure_context",
            "label": label,
        }))
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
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
            .bg(theme.bg)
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
    last_screen: Option<String>,
    host_updates: Vec<Value>,
    width: f32,
    height: f32,
    /// The screen inside the window, as its left edge and its width: the
    /// window's own but in the phone preview, where the phone is drawn
    /// in the window's middle. The layout laws hold inside it.
    screen: (f32, f32),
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
            last_screen: None,
            host_updates: Vec::new(),
            width,
            height,
            screen: (0., width),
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

    /// What [`Self::probed`] finds, measured from the screen's left
    /// edge, with the screen's width: what the layout laws read.
    fn on_screen(&mut self) -> (Vec<ProbedElement>, f32) {
        let (left, width) = self.screen;
        let elements = self
            .probed()
            .into_iter()
            .map(|mut el| {
                el.bounds.origin.x -= px(left);
                el
            })
            .collect();
        (elements, width)
    }

    fn mode_label(&self) -> String {
        if self.in_tree {
            "tree sandbox".to_owned()
        } else {
            let route = self
                .workspace
                .read_with(&self.cx, |ws, _| format!("{:?}", ws.route()));
            format!("route: {route}")
        }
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
        Err(format!(
            "element {selector:?} not found at {}x{} ({})",
            self.width,
            self.height,
            self.mode_label()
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
                self.last_screen = Some(screen.to_owned());
                self.host_updates.clear();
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
                self.screen = (0., width);
                if self.in_tree {
                    let tree = self.ensure_tree();
                    *tree.width.borrow_mut() = width;
                    tree.cx.simulate_resize(size(px(width), px(height)));
                } else {
                    let phone = width <= 500.;
                    self.workspace.update(&mut self.cx, |ws, cx| {
                        ws.set_phone_preview(false, cx);
                        ws.set_frame(phone.then_some((width, height)), cx);
                    });
                    self.cx.simulate_resize(size(px(width), px(height)));
                }
                self.settle();
                Ok(Value::Null)
            }
            // The phone as `--phone` draws it: 390 × 844 in the middle
            // of a window 1440 × 900, the layout laws held inside the
            // phone.
            "preview" => {
                self.in_tree = false;
                self.width = 1440.;
                self.height = 900.;
                self.workspace.update(&mut self.cx, |ws, cx| {
                    ws.set_frame(None, cx);
                    ws.set_phone_preview(true, cx);
                });
                self.cx.simulate_resize(size(px(1440.), px(900.)));
                self.settle();
                let (left, _) = self
                    .workspace
                    .read_with(&self.cx, |ws, _| ws.screen_origin());
                self.screen = (left, 390.);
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
                self.last_screen = None;
                self.host_updates.clear();
                self.width = 1440.;
                self.height = 900.;
                self.screen = (0., 1440.);
                if let Some(tree) = self.tree.as_ref() {
                    tree.acted.borrow_mut().clear();
                }
                self.workspace.update(&mut self.cx, |ws, cx| {
                    ws.set_phone_preview(false, cx);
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
                let raw = args["update"].clone();
                let update: HostUpdate = serde_json::from_value(raw.clone())
                    .map_err(|error| format!("invalid HostUpdate: {error}"))?;
                self.workspace.update(&mut self.cx, |ws, cx| {
                    ws.apply(update, cx);
                });
                self.host_updates.push(raw);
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
                Err(format!(
                    "text {needle:?} not found at {}x{} ({})",
                    self.width,
                    self.height,
                    self.mode_label()
                ))
            }
            "assert_layout_clean" => {
                let (elements, width) = self.on_screen();
                let mut problems = Vec::new();
                for el in &elements {
                    if let Some(issue) = layout_issue(el, &elements, width) {
                        problems
                            .push(format!("{}({:?}): {issue}", el.kind, el.id));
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
                let label = args["label"].as_str().unwrap_or("screen-failure");
                Ok(Value::String(self.build_failure_context(label)))
            }
            other => Err(format!("unknown tools.ui op {other:?}")),
        }
    }

    fn build_failure_context(&mut self, label: &str) -> String {
        let elements = self.probed();
        let (on_screen, screen_width) = self.on_screen();
        let mode = self.mode_label();
        let mut out = String::new();
        let _ = writeln!(
            out,
            "screen snapshot ({}x{}, {mode}, {} elements):",
            self.width,
            self.height,
            elements.len()
        );

        const MAX_SHOWN: usize = 24;
        let mut indexed: Vec<(usize, &ProbedElement, Option<String>)> =
            elements
                .iter()
                .enumerate()
                .map(|(i, el)| {
                    (
                        i,
                        el,
                        layout_issue(&on_screen[i], &on_screen, screen_width),
                    )
                })
                .collect();
        // Surface offending elements first if the screen has many controls.
        if indexed.len() > MAX_SHOWN {
            indexed.sort_by_key(|(i, _, issue)| (issue.is_none(), *i));
        }
        let shown = indexed.len().min(MAX_SHOWN);
        for (i, el, issue) in &indexed[..shown] {
            let x: f32 = el.bounds.origin.x.into();
            let y: f32 = el.bounds.origin.y.into();
            let w: f32 = el.bounds.size.width.into();
            let h: f32 = el.bounds.size.height.into();
            let tag = format!("{}({:?})", el.kind, el.id);
            let text = truncate_inline(&el.text, 48);
            let flag = match issue {
                Some(why) => format!("   <-- {why}"),
                None => String::new(),
            };
            if text.is_empty() {
                let _ = writeln!(
                    out,
                    "  [{i}] {tag:<28} x={x:.0}..{:.0}  y={y:.0}..{:.0}{flag}",
                    x + w,
                    y + h
                );
            } else {
                let _ = writeln!(
                    out,
                    "  [{i}] {tag:<28} x={x:.0}..{:.0}  y={y:.0}..{:.0}  {text:?}{flag}",
                    x + w,
                    y + h
                );
            }
        }
        if elements.len() > MAX_SHOWN {
            let _ = writeln!(
                out,
                "  ... and {} more elements",
                elements.len() - MAX_SHOWN
            );
        }

        if self.in_tree {
            if let Some(tree) = self.tree.as_ref() {
                let actions = tree.acted.borrow();
                if !actions.is_empty() {
                    let _ =
                        writeln!(out, "\nrecent actions ({}):", actions.len());
                    for act in actions.iter().rev().take(8).rev() {
                        let _ = writeln!(out, "  {act:?}");
                    }
                }
            }
        } else {
            let events = self.events.borrow();
            if !events.is_empty() {
                let _ = writeln!(out, "\nrecent events ({}):", events.len());
                for ev in events.iter().rev().take(8).rev() {
                    let _ = writeln!(
                        out,
                        "  {}",
                        truncate_inline(&format!("{ev:?}"), 100)
                    );
                }
            }
        }

        if let Some((path, fallback)) =
            self.save_failure_screenshot(label, &elements)
        {
            if fallback {
                let _ = write!(
                    out,
                    "\nscreenshot: {} (wireframe fallback)",
                    path.display()
                );
            } else {
                let _ = write!(out, "\nscreenshot: {}", path.display());
            }
        }
        out.trim_end().to_owned()
    }

    fn save_failure_screenshot(
        &self,
        label: &str,
        elements: &[ProbedElement],
    ) -> Option<(PathBuf, bool)> {
        let dir = failure_screenshot_dir();
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(format!("{}.png", slugify(label)));

        let max_right = elements
            .iter()
            .map(|el| {
                let x: f32 = el.bounds.origin.x.into();
                let w: f32 = el.bounds.size.width.into();
                x + w
            })
            .fold(self.width, f32::max);
        let canvas_w = max_right.ceil().clamp(self.width, self.width + 400.0);
        let canvas_h = self.height.max(1.0);

        let (mut img, fallback) = match self.render_real_png(canvas_w, canvas_h)
        {
            Ok(img) => (img, false),
            Err(_) => (
                render_wireframe_png(canvas_w, canvas_h, self.width, elements),
                true,
            ),
        };
        annotate_violations(&mut img, canvas_w, self.width, elements);
        img.save(&path).ok()?;
        Some((path, fallback))
    }

    fn render_real_png(
        &self,
        canvas_w: f32,
        canvas_h: f32,
    ) -> anyhow::Result<RgbaImage> {
        let text_system =
            Arc::new(gpui_wgpu::CosmicTextSystem::new("IBM Plex Sans"));
        let mut hcx =
            HeadlessAppContext::with_platform(
                text_system,
                Arc::new(()),
                || {
                    let renderer = gpui_wgpu::WgpuHeadlessRenderer::new()?;
                    Ok(Some(
                        Box::new(renderer) as Box<dyn PlatformHeadlessRenderer>
                    ))
                },
            );
        hcx.update(heiko_ui_kit::init);

        if self.in_tree {
            let node = self
                .tree
                .as_ref()
                .map(|t| t.node.borrow().clone())
                .unwrap_or(Node::Empty {
                    text: String::new(),
                });
            let draw_width = self.width;
            let window = hcx.open_window(
                size(px(canvas_w), px(canvas_h)),
                move |_, cx| {
                    cx.new(|_| TreeSandbox {
                        node: Rc::new(RefCell::new(node)),
                        width: Rc::new(RefCell::new(draw_width)),
                        acted: Rc::default(),
                    })
                },
            )?;
            hcx.run_until_parked();
            hcx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })?;
            hcx.capture_screenshot(window.into())
        } else {
            let width = self.width;
            let height = self.height;
            let screen = self.last_screen.clone();
            let updates = self.host_updates.clone();
            let window = hcx.open_window(
                size(px(canvas_w), px(canvas_h)),
                |window, cx| {
                    cx.new(|cx| {
                        Workspace::new(
                            "heiko",
                            Vec::new(),
                            crate::catalog(),
                            window,
                            cx,
                        )
                    })
                },
            )?;
            let ws_entity =
                hcx.update_window(window.into(), |view, _, _| {
                    view.downcast::<Workspace>().expect("workspace root view")
                })?;
            hcx.update(|cx| {
                ws_entity.update(cx, |ws, cx| {
                    ws.add_history(crate::history(), cx);
                    ws.set_catalog(crate::catalog(), cx);
                    if width <= 500. {
                        ws.set_frame(Some((width, height)), cx);
                    }
                });
                let host = crate::start(&ws_entity, cx);
                if let Some(screen) = screen.as_deref() {
                    ws_entity.update(cx, |ws, cx| {
                        crate::open(screen, ws, &host, cx);
                    });
                }
                for raw in updates {
                    if let Ok(update) =
                        serde_json::from_value::<HostUpdate>(raw)
                    {
                        ws_entity.update(cx, |ws, cx| ws.apply(update, cx));
                    }
                }
            });
            hcx.run_until_parked();
            hcx.update_window(window.into(), |_, window, cx| {
                window.draw(cx).clear(cx);
            })?;
            hcx.capture_screenshot(window.into())
        }
    }
}

/// What of the layout laws `el` breaks: no size, or a side of it out
/// of the screen. What is inside a sideways scroller among `elements`
/// may be out of it.
fn layout_issue(
    el: &ProbedElement,
    elements: &[ProbedElement],
    viewport_width: f32,
) -> Option<String> {
    let x: f32 = el.bounds.origin.x.into();
    let w: f32 = el.bounds.size.width.into();
    let h: f32 = el.bounds.size.height.into();
    if w <= 0. || h <= 0. {
        return Some(format!("ZERO SIZE ({w:.1}x{h:.1})"));
    }
    if !probe::runs_out(el, elements, viewport_width) {
        return None;
    }
    if x < -1. {
        return Some(format!(
            "OVERFLOW left: x={x:.1}..{:.1} outside 0..{viewport_width:.1} ({x:.1}px)",
            x + w
        ));
    }
    if x + w > viewport_width + 1. {
        return Some(format!(
            "OVERFLOW right: x={x:.1}..{:.1} outside 0..{viewport_width:.1} (+{:.1}px)",
            x + w,
            (x + w) - viewport_width
        ));
    }
    None
}

fn truncate_inline(s: &str, max_chars: usize) -> String {
    let single: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max_chars {
        single
    } else {
        let kept: String =
            single.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{kept}…")
    }
}

fn slugify(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut last_dash = false;
    for ch in label.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 96 {
            break;
        }
    }
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "screen-failure".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn failure_screenshot_dir() -> PathBuf {
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        return PathBuf::from(target).join("ui-failures");
    }
    let local_target = Path::new("target");
    if local_target.is_dir() {
        return local_target.join("ui-failures");
    }
    std::env::temp_dir().join("heiko-ui-failures")
}

/// Draws a high-contrast paper-and-ink wireframe PNG from `probe` bounds when
/// no `WgpuHeadlessRenderer` adapter is available.
fn render_wireframe_png(
    canvas_w: f32,
    canvas_h: f32,
    viewport_width: f32,
    elements: &[ProbedElement],
) -> RgbaImage {
    let w = canvas_w.ceil().max(1.0) as u32;
    let h = canvas_h.ceil().max(1.0) as u32;
    let paper = Rgba([250, 249, 246, 255]);
    let overflow_bg = Rgba([253, 240, 240, 255]);
    let box_fill = Rgba([238, 236, 231, 255]);
    let box_border = Rgba([160, 156, 148, 255]);

    let mut img = RgbaImage::from_pixel(w, h, paper);
    let vp_x = viewport_width.round().clamp(0.0, w as f32) as u32;
    for y in 0..h {
        for x in vp_x..w {
            img.put_pixel(x, y, overflow_bg);
        }
    }
    for el in elements {
        let x0 = (f32::from(el.bounds.origin.x).floor() as i32).max(0) as u32;
        let y0 = (f32::from(el.bounds.origin.y).floor() as i32).max(0) as u32;
        let ew = f32::from(el.bounds.size.width).ceil().max(1.0) as u32;
        let eh = f32::from(el.bounds.size.height).ceil().max(1.0) as u32;
        let x1 = (x0 + ew).min(w);
        let y1 = (y0 + eh).min(h);
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, box_fill);
            }
        }
        draw_rect_outline(&mut img, x0, y0, x1, y1, 1, box_border);
    }
    img
}

/// Overlays red highlight boxes on violating elements and a vertical dashed
/// red line at `viewport_width` whenever horizontal overflow is present.
/// Scales logical coordinates to the image's device pixel scale (e.g. 2x on
/// GPUI's `TestDisplay`, 1x on wireframe fallback).
fn annotate_violations(
    img: &mut RgbaImage,
    canvas_w: f32,
    viewport_width: f32,
    elements: &[ProbedElement],
) {
    let red = Rgba([220, 38, 38, 255]);
    let (w, h) = img.dimensions();
    let scale = (w as f32 / canvas_w.max(1.0)).max(1.0);
    let thickness = (2.0 * scale).round() as u32;
    let mut has_overflow = false;
    for el in elements {
        if layout_issue(el, elements, viewport_width).is_none() {
            continue;
        }
        let x: f32 = el.bounds.origin.x.into();
        let y: f32 = el.bounds.origin.y.into();
        let ew: f32 = el.bounds.size.width.into();
        let eh: f32 = el.bounds.size.height.into();
        if x < -1. || x + ew > viewport_width + 1. {
            has_overflow = true;
        }
        let x0 = ((x * scale).floor() as i32)
            .clamp(0, w.saturating_sub(1) as i32) as u32;
        let y0 = ((y * scale).floor() as i32)
            .clamp(0, h.saturating_sub(1) as i32) as u32;
        let x1 = (((x + ew.max(4.0)) * scale).ceil() as i32).clamp(0, w as i32)
            as u32;
        let y1 = (((y + eh.max(4.0)) * scale).ceil() as i32).clamp(0, h as i32)
            as u32;
        draw_rect_outline(img, x0, y0, x1, y1, thickness, red);
    }
    if has_overflow {
        let vx = ((viewport_width * scale).round() as i32)
            .clamp(0, w.saturating_sub(1) as i32) as u32;
        let dash = (6.0 * scale).round().max(1.0) as u32;
        for y in 0..h {
            if (y / dash).is_multiple_of(2) {
                for dx in 0..thickness {
                    if vx + dx < w {
                        img.put_pixel(vx + dx, y, red);
                    }
                }
            }
        }
    }
}

fn draw_rect_outline(
    img: &mut RgbaImage,
    x0: u32,
    y0: u32,
    x1: u32,
    y1: u32,
    thickness: u32,
    color: Rgba<u8>,
) {
    let (w, h) = img.dimensions();
    if x0 >= x1 || y0 >= y1 || x0 >= w || y0 >= h {
        return;
    }
    let x1 = x1.min(w);
    let y1 = y1.min(h);
    for t in 0..thickness {
        let top = (y0 + t).min(y1 - 1);
        let bot = y1.saturating_sub(1 + t).max(y0);
        for x in x0..x1 {
            img.put_pixel(x, top, color);
            img.put_pixel(x, bot, color);
        }
        let left = (x0 + t).min(x1 - 1);
        let right = x1.saturating_sub(1 + t).max(x0);
        for y in y0..y1 {
            img.put_pixel(left, y, color);
            img.put_pixel(right, y, color);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_context_reports_snapshot_and_writes_valid_png() {
        let runner = screen_runner();
        let mut session = runner.start().expect("start screen session");
        session
            .call(json!({ "op": "resize", "width": 360.0, "height": 400.0 }))
            .expect("resize");
        session
            .call(json!({
                "op": "render_tree",
                "node": {
                    "piece": "stack",
                    "children": [
                        {
                            "piece": "section",
                            "id": "demo",
                            "title": "Test Panel",
                            "children": []
                        },
                        {
                            "piece": "actions",
                            "actions": [
                                { "label": "Confirm", "action": "ok" }
                            ]
                        }
                    ]
                }
            }))
            .expect("render_tree");

        let ctx = session
            .failure_context("unit-test--demo-panel")
            .expect("failure context");
        assert!(
            ctx.contains("screen snapshot (360x400, tree sandbox"),
            "{ctx}"
        );
        assert!(ctx.contains("Test Panel"), "{ctx}");
        let line = ctx
            .lines()
            .find(|l| l.starts_with("screenshot: "))
            .expect("screenshot line");
        let path_str = line
            .trim_start_matches("screenshot: ")
            .trim_end_matches(" (wireframe fallback)");
        let path = Path::new(path_str);
        assert!(path.exists(), "screenshot file missing: {path:?}");
        let img = image::open(path).expect("valid PNG");
        assert!(img.width() >= 360, "width={}", img.width());
        assert!(img.height() >= 400, "height={}", img.height());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn failure_context_captures_workspace_screen_png() {
        let runner = screen_runner();
        let mut session = runner.start().expect("start screen session");
        session
            .call(json!({ "op": "open", "screen": "inbox" }))
            .expect("open inbox");
        session
            .call(json!({ "op": "resize", "width": 390.0, "height": 844.0 }))
            .expect("resize");

        let ctx = session
            .failure_context("unit-test--workspace-home")
            .expect("failure context");
        assert!(ctx.contains("screen snapshot (390x844, route:"), "{ctx}");
        let line = ctx
            .lines()
            .find(|l| l.starts_with("screenshot: "))
            .expect("screenshot line");
        let path_str = line
            .trim_start_matches("screenshot: ")
            .trim_end_matches(" (wireframe fallback)");
        let path = Path::new(path_str);
        assert!(path.exists(), "screenshot file missing: {path:?}");
        let img = image::open(path).expect("valid PNG");
        assert!(img.width() >= 390, "width={}", img.width());
        assert!(img.height() >= 844, "height={}", img.height());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn wireframe_fallback_and_overflow_overlay_mark_red_pixels() {
        let el = ProbedElement {
            id: "hide".into(),
            kind: "link",
            text: "hide".into(),
            bounds: gpui::Bounds::new(
                gpui::point(px(380.), px(12.)),
                size(px(40.), px(16.)),
            ),
        };
        let mut img =
            render_wireframe_png(430., 100., 360., std::slice::from_ref(&el));
        annotate_violations(&mut img, 430., 360., &[el]);
        // Viewport right-edge dashed red line at x=360, y=0.
        assert_eq!(*img.get_pixel(360, 0), Rgba([220, 38, 38, 255]));
        // Overflowing element red outline at x=380, y=12.
        assert_eq!(*img.get_pixel(380, 12), Rgba([220, 38, 38, 255]));
    }
}
