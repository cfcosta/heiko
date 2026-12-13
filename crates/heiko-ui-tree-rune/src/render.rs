//! Core `Draw<S>` Rune renderer for `heiko_ui_plugin::tree::Node` trees.

use std::{collections::BTreeMap, rc::Rc, sync::Arc};

use heiko_ui_data::{
    assets::Icon,
    theme::{
        IconSize,
        PHONE_MAX_PX,
        Palette,
        REM,
        ToolKind,
        Type,
        radius,
        size,
    },
    ticker::{self, Count as TickerCount},
};
use heiko_ui_plugin::{
    Link,
    tree::{
        Act,
        BarsLook,
        BoardColumn,
        ButtonSize,
        FOLDED_ROWS,
        GapSize,
        ImageSpec,
        Kind,
        MAX_CHILDREN,
        MAX_DEPTH,
        Node,
        State,
        TerminalSpec,
        TickerSpec,
        Tone,
        draft_key,
        open_key,
        tab_key,
    },
};
use rune::{
    Cursor,
    El,
    Key,
    KeyEvent,
    ScrollSpec,
    col,
    el,
    row,
    rule,
    spacer,
    text,
};
use serde_json::{Map, Value};

use crate::{
    prose::{
        draw_code_block,
        draw_diff,
        draw_markdown,
        draw_marked,
        draw_rich,
        draw_rich_line,
    },
    style::{
        error_line,
        icon_el,
        sp,
        state_name,
        status_mark,
        step_mark,
        to_rune_color,
        to_text_style,
        tone_color,
    },
    widgets::{draw_bars, draw_graph, draw_qr, draw_terminal_snapshot},
};

type PressFn<S> = Box<dyn Fn(&mut S) + 'static>;

/// Dispatches an [`Act`] directly into Rune app state `&mut S`.
pub type OnAct<S> = Rc<dyn Fn(&mut S, Act)>;

/// Dispatches an input submission directly into Rune app state `&mut S`.
pub type OnSubmit<S> = Rc<dyn Fn(&mut S, String)>;

/// Dispatches a key press from a [`Node::Keys`] area into `&mut S`.
pub type OnKey<S> = Rc<dyn Fn(&mut S, &str, bool)>;

/// What an input is drawn from: draft key, current draft, look, and submit hook.
pub struct InputSpec<S: 'static> {
    pub key: String,
    pub draft: String,
    pub placeholder: String,
    pub multiline: bool,
    pub keep: bool,
    pub secret: bool,
    pub local: bool,
    pub focus: Option<u64>,
    pub on_submit: Option<OnSubmit<S>>,
}

/// What a [`Node::Keys`] area is drawn from.
pub struct KeysSpec<S: 'static> {
    pub key: String,
    pub keys: Vec<String>,
    pub through: Vec<String>,
    pub focus: Option<u64>,
    pub children: Vec<El>,
    pub on_key: Option<OnKey<S>>,
}

/// Host hook that renders a [`Node::Input`] / [`Node::Search`] field.
pub type InputHook<'a, S> = &'a dyn Fn(InputSpec<S>) -> El;

/// Host hook that renders a [`Node::Keys`] focus area.
pub type KeysHook<'a, S> = &'a dyn Fn(KeysSpec<S>) -> El;

/// Host hook that renders a persistent [`Node::Terminal`] widget.
pub type TerminalHook<'a> = &'a dyn Fn(TerminalSpec) -> El;

/// Host hook that renders a cached [`Node::Image`] widget.
pub type ImageHook<'a> = &'a dyn Fn(ImageSpec) -> El;

/// Host hook that renders a live [`Node::Ticker`] / [`Node::Due`] / [`Node::Ago`] widget.
pub type TickerHook<'a> = &'a dyn Fn(TickerSpec) -> El;

/// Host hook that resolves a [`Node::Fetched`] subtree.
pub type Fetches<'a> =
    &'a dyn Fn(&str, &Value) -> Option<Result<Arc<Node>, String>>;

/// Payload carried when dragging a card across columns of a [`Node::Board`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct DraggedCard {
    board: String,
    card: String,
    from: String,
}

/// Whether `columns` board columns fit side by side in `width` points.
pub fn board_fits(columns: usize, width: f32) -> bool {
    let cols = columns.max(1) as f32;
    let between = sp(3.0);
    let around = sp(5.0);
    let needed =
        size::BOARD_COLUMN * cols + between * (cols - 1.0) + around * 2.0;
    needed <= width
}

#[derive(Clone, Copy, Default)]
struct Place {
    first: bool,
    joined: bool,
}

/// Context for rendering a [`Node`] tree into a Rune [`El`] tree generic over app state `S`.
pub struct Draw<'a, S: 'static> {
    pub palette: &'a Palette,
    /// Root key namespace separating this tree from sibling trees on screen.
    pub id: String,
    /// Dispatches clicks, tab switches, folds, drags, and dismissals into `&mut S`.
    pub on_act: Option<OnAct<S>>,
    /// Plugin UI state (`*.open`, `*.tab`, `*.draft`, `*.expanded`).
    pub ui: Option<&'a BTreeMap<String, Value>>,
    /// Optional key prefix for multi-plugin hosts.
    pub prefix: Option<String>,
    /// Optional host hook for editable text inputs.
    pub on_input: Option<InputHook<'a, S>>,
    /// Optional host hook for [`Node::Keys`] areas.
    pub on_key: Option<KeysHook<'a, S>>,
    /// Optional host hook for live terminals.
    pub widget_terminal: Option<TerminalHook<'a>>,
    /// Optional host hook for fetched images.
    pub widget_image: Option<ImageHook<'a>>,
    /// Optional host hook for live tickers / due / ago clocks.
    pub widget_ticker: Option<TickerHook<'a>>,
    /// Optional host hook for fetched subtrees.
    pub fetches: Option<Fetches<'a>>,
    /// Available layout width in logical points.
    pub width: f32,
    /// Compact (phone) layout override; defaults to `width < PHONE_MAX_PX`.
    pub compact: Option<bool>,
    /// Viewport size `(width, height)` in logical points for modal backdrops.
    pub window: (f32, f32),
    modal_boundary: Option<&'a str>,
    mount_modal: Option<&'a dyn Fn(El)>,
}

impl<'a, S: 'static> Draw<'a, S> {
    pub fn new(palette: &'a Palette, id: impl Into<String>) -> Self {
        Self {
            palette,
            id: id.into(),
            on_act: None,
            ui: None,
            prefix: None,
            on_input: None,
            on_key: None,
            widget_terminal: None,
            widget_image: None,
            widget_ticker: None,
            fetches: None,
            width: 960.0,
            compact: None,
            window: (960.0, 720.0),
            modal_boundary: None,
            mount_modal: None,
        }
    }

    pub fn ui(mut self, ui: &'a BTreeMap<String, Value>) -> Self {
        self.ui = Some(ui);
        self
    }

    pub fn on_act(mut self, on_act: OnAct<S>) -> Self {
        self.on_act = Some(on_act);
        self
    }

    pub fn on_input(mut self, on_input: InputHook<'a, S>) -> Self {
        self.on_input = Some(on_input);
        self
    }

    pub fn on_key(mut self, on_key: KeysHook<'a, S>) -> Self {
        self.on_key = Some(on_key);
        self
    }

    pub fn widget_terminal(mut self, hook: TerminalHook<'a>) -> Self {
        self.widget_terminal = Some(hook);
        self
    }

    pub fn widget_image(mut self, hook: ImageHook<'a>) -> Self {
        self.widget_image = Some(hook);
        self
    }

    pub fn widget_ticker(mut self, hook: TickerHook<'a>) -> Self {
        self.widget_ticker = Some(hook);
        self
    }

    pub fn fetches(mut self, fetches: Fetches<'a>) -> Self {
        self.fetches = Some(fetches);
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn compact(mut self, compact: bool) -> Self {
        self.compact = Some(compact);
        self
    }

    pub fn window(mut self, window: (f32, f32)) -> Self {
        self.window = window;
        self
    }

    /// Hosts dialogs above page content, inside the keyed viewport.
    pub fn modal_boundary(mut self, key: &'a str) -> Self {
        self.modal_boundary = Some(key);
        self
    }

    /// Mounts page modals outside their scroll and clipping ancestors.
    pub fn mount_modal(mut self, mount: &'a dyn Fn(El)) -> Self {
        self.mount_modal = Some(mount);
        self
    }

    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// Whether compact (phone) layout is active.
    pub fn is_compact(&self) -> bool {
        self.compact.unwrap_or(self.width < PHONE_MAX_PX)
    }

    /// Draws `node` into a Rune [`El`].
    pub fn draw(&self, node: &Node) -> El {
        let root = Place {
            first: true,
            joined: false,
        };
        self.placed(node, 0, &self.id, root)
    }

    fn state_key(&self, key: String) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}/{key}"),
            None => key,
        }
    }

    fn chosen(&self, key: &str, count: usize) -> usize {
        self.ui
            .and_then(|ui| ui.get(key))
            .and_then(Value::as_u64)
            .map_or(0, |n| n as usize)
            .min(count.saturating_sub(1))
    }

    fn press_handler(&self, act: Act) -> Option<PressFn<S>> {
        let on_act = self.on_act.clone()?;
        Some(Box::new(move |state: &mut S| on_act(state, act.clone())))
    }

    fn attach_press(&self, el: El, act: Act) -> El {
        match self.press_handler(act) {
            Some(f) => el.cursor(Cursor::Pointer).on_press::<S>(move |s| f(s)),
            None => el,
        }
    }

    fn opens(
        &self,
        to: &Option<Link>,
        action: &Option<String>,
        args: &Value,
    ) -> Option<Act> {
        match (to, action) {
            (Some(to), _) => Some(Act::Navigate(to.clone())),
            (None, Some(action)) => Some(Act::Plugin {
                action: action.clone(),
                args: args.clone(),
            }),
            (None, None) => None,
        }
    }

    fn children(&self, nodes: &[Node], depth: usize, path: &str) -> Vec<El> {
        let mut drawn = Vec::with_capacity(nodes.len().min(MAX_CHILDREN));
        for (n, child) in nodes.iter().take(MAX_CHILDREN).enumerate() {
            let place = Place {
                first: n == 0,
                joined: n > 0 && matches!(nodes[n - 1], Node::Change { .. }),
            };
            drawn.push(self.placed(
                child,
                depth + 1,
                &format!("{path}.{n}"),
                place,
            ));
        }
        drawn
    }

    fn placed(
        &self,
        node: &Node,
        depth: usize,
        path: &str,
        place: Place,
    ) -> El {
        let drawn = self.piece(node, depth, path, place);
        match node {
            Node::Icon { .. }
            | Node::Badge { .. }
            | Node::Pill { .. }
            | Node::Button { wide: false, .. }
            | Node::Segments { .. }
            | Node::Link { .. }
            | Node::Status { .. }
            | Node::Tool { .. }
            | Node::Figure { .. } => {
                row().min_w(0.0).max_w(self.width).shrink().child(drawn)
            }
            _ => drawn,
        }
    }

    fn beside(&self, drawn: Vec<El>) -> Option<El> {
        (!drawn.is_empty()).then(|| {
            row()
                .flex_wrap()
                .items_center()
                .justify_end()
                .min_w(0.0)
                .max_w(self.width)
                .gap(sp(1.5))
                .children(drawn)
        })
    }

    fn tab_bar(
        &self,
        key: &str,
        path: &str,
        tabs: impl Iterator<Item = (String, Option<(String, bool)>, bool)>,
    ) -> El {
        let p = self.palette;
        let compact = self.is_compact();
        let tab_h = if compact { size::TAB_TOUCH } else { size::TAB };

        let tab_els: Vec<El> = tabs
            .take(MAX_CHILDREN)
            .enumerate()
            .map(|(n, (label, badge_opt, active))| {
                let mut tab = row()
                    .key(format!("{path}:tab{n}"))
                    .role("tab")
                    .label(label.clone())
                    .h(tab_h)
                    .px(sp(2.5))
                    .items_center()
                    .gap(sp(1.5))
                    .radius(radius::CONTROL)
                    .min_w(0.0)
                    .max_w(self.width)
                    .fill(if active {
                        to_rune_color(p.raised)
                    } else {
                        rune::Color::TRANSPARENT
                    })
                    .hover_fill(to_rune_color(p.card))
                    .child(
                        text(label)
                            .font(to_text_style(Type::CONTROL))
                            .color(to_rune_color(if active {
                                p.text
                            } else {
                                p.text_soft
                            }))
                            .truncate()
                            .shrink(),
                    );
                if let Some((count, hot)) = badge_opt {
                    tab = tab.child(draw_badge(&count, hot, p));
                }
                self.attach_press(
                    tab,
                    Act::Ui {
                        key: key.to_owned(),
                        value: Some(Value::from(n)),
                    },
                )
            })
            .collect();

        if compact && !tab_els.is_empty() {
            return row()
                .key(format!("{path}:tabs"))
                .w_full()
                .min_w(0.0)
                .gap(sp(0.5))
                .scroll_x()
                .children(tab_els);
        }

        row()
            .key(format!("{path}:tabs"))
            .w_full()
            .min_w(0.0)
            .flex_wrap()
            .gap(sp(0.5))
            .children(tab_els)
    }

    fn board(
        &self,
        action: &str,
        columns: &[BoardColumn],
        depth: usize,
        path: &str,
    ) -> El {
        let p = self.palette;
        let columns = &columns[..columns.len().min(MAX_CHILDREN)];

        let draw_cards = |c: usize, column: &BoardColumn| -> Vec<El> {
            column
                .cards
                .iter()
                .take(MAX_CHILDREN)
                .enumerate()
                .map(|(n, card)| {
                    let at = format!("{path}.{c}.{n}");
                    let drawn_children: Vec<El> = self
                        .children(&card.children, depth + 1, &at)
                        .into_iter()
                        .zip(&card.children)
                        .map(|(drawn, node)| match node {
                            Node::Text { text: title } => text(title.clone())
                                .font(to_text_style(Type::ENTRY))
                                .color(to_rune_color(p.text))
                                .wrap_anywhere()
                                .shrink(),
                            _ => drawn,
                        })
                        .collect();

                    let mut card_el = col()
                        .key(format!("{at}:card"))
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(1.5))
                        .px(sp(3.0))
                        .py(sp(2.5))
                        .fill(to_rune_color(p.card))
                        .border(size::LINE, to_rune_color(p.border))
                        .radius(radius::BOX)
                        .clip_soft(0.0)
                        .children(drawn_children);

                    if self.on_act.is_some() {
                        card_el = card_el.cursor(Cursor::Grab).drag_payload(
                            DraggedCard {
                                board: path.to_owned(),
                                card: card.id.clone(),
                                from: column.id.clone(),
                            },
                        );
                    }
                    card_el
                })
                .collect()
        };

        if !board_fits(columns.len(), self.width) {
            let key = self.state_key(tab_key(&format!("{path}:board")));
            let chosen = self.chosen(&key, columns.len());
            let bar = self.tab_bar(
                &key,
                path,
                columns.iter().enumerate().map(|(n, col_data)| {
                    (
                        col_data.title.clone(),
                        Some((col_data.cards.len().to_string(), false)),
                        n == chosen,
                    )
                }),
            );
            let mut body = col()
                .key(format!("{path}:board"))
                .w_full()
                .min_w(0.0)
                .gap(sp(3.0))
                .child(bar);
            if let Some(column) = columns.get(chosen) {
                let mut held = draw_cards(chosen, column);
                if held.is_empty() {
                    held.push(draw_empty_column(p));
                }
                body = body.child(
                    col()
                        .key(format!("{path}.{chosen}:column"))
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(2.5))
                        .children(held),
                );
            }
            return body;
        }

        let col_els: Vec<El> = columns
            .iter()
            .enumerate()
            .map(|(c, column)| {
                let mut held = draw_cards(c, column);
                if held.is_empty() {
                    held.push(draw_empty_column(p));
                }
                let header = row()
                    .w_full()
                    .min_w(0.0)
                    .items_center()
                    .gap(sp(2.0))
                    .child(
                        text(column.title.clone())
                            .font(to_text_style(Type::LABEL))
                            .color(to_rune_color(p.text_soft))
                            .truncate()
                            .shrink(),
                    )
                    .child(draw_badge(
                        &column.cards.len().to_string(),
                        false,
                        p,
                    ));

                let mut col_el = col()
                    .key(format!("{path}.{c}:column"))
                    .grow(1.0)
                    .min_w(size::BOARD_COLUMN.min(self.width))
                    .gap(sp(2.0))
                    .padding(sp(2.0))
                    .radius(radius::LARGE)
                    .child(header)
                    .children(held);

                if let Some(on_act) = self.on_act.clone() {
                    let board_id = path.to_owned();
                    let action_name = action.to_owned();
                    let to_col = column.id.clone();
                    col_el = col_el.on_payload_drop_as::<S, DraggedCard>(
                        move |state, dragged, _pt, _tx| {
                            if dragged.board != board_id
                                || dragged.from == to_col
                            {
                                return;
                            }
                            on_act(
                                state,
                                Act::Plugin {
                                    action: action_name.clone(),
                                    args: serde_json::json!({
                                        "card": dragged.card,
                                        "from": dragged.from,
                                        "to": to_col,
                                    }),
                                },
                            );
                        },
                    );
                }
                col_el
            })
            .collect();

        row()
            .key(format!("{path}:board"))
            .w_full()
            .min_w(0.0)
            .items_start()
            .gap(sp(3.0))
            .children(col_els)
    }

    fn piece(&self, node: &Node, depth: usize, path: &str, place: Place) -> El {
        let p = self.palette;
        if depth > MAX_DEPTH {
            return error_line("the view nests too deep", p);
        }

        match node {
            Node::Text { text: said } => text(said.clone())
                .font(to_text_style(Type::SMALL))
                .color(to_rune_color(p.text_soft))
                .wrap_anywhere()
                .shrink(),
            Node::Rich { text: said } => {
                draw_rich(said, Type::SMALL, to_rune_color(p.text_soft), p)
            }
            Node::Mono { text: said } => text(said.clone())
                .role("mono")
                .font(to_text_style(Type::PATH))
                .color(to_rune_color(p.text_soft))
                .wrap_anywhere()
                .shrink(),
            Node::Num { text: said } => text(said.clone())
                .font(to_text_style(Type::NUM))
                .color(to_rune_color(p.muted))
                .truncate()
                .shrink(),
            Node::Say { text: said } => {
                let ty = if self.is_compact() {
                    Type::BODY
                } else {
                    Type::PROSE
                };
                draw_rich(said, ty, to_rune_color(p.text), p)
            }
            Node::Heading { text: said } => text(said.clone())
                .font(to_text_style(Type::LABEL))
                .color(to_rune_color(p.dim))
                .wrap_anywhere()
                .shrink(),
            Node::Header {
                title,
                meta,
                actions,
            } => {
                let mut side =
                    self.children(meta, depth, &format!("{path}:meta"));
                side.extend(self.children(actions, depth, path));
                let mut title_el = text(title.clone())
                    .font(to_text_style(Type::SECTION))
                    .color(to_rune_color(p.text))
                    .wrap_anywhere()
                    .grow(1.0)
                    .min_w(0.0);
                if !place.first {
                    title_el = title_el.mt(sp(2.0));
                }
                let mut r = row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .items_center()
                    .gaps(sp(1.5), sp(3.0))
                    .child(title_el);
                if let Some(beside) = self.beside(side) {
                    r = r.child(beside);
                }
                r
            }
            Node::Markdown { text: md } => draw_markdown(md, p),
            Node::Icon { name, tone } => match Icon::named(name) {
                Some(glyph) => icon_el(
                    glyph,
                    IconSize::BASE.0,
                    tone_color(*tone, to_rune_color(p.dim), p),
                ),
                None => error_line(format!("no icon `{name}`"), p),
            },
            Node::Badge { text: said, hot } => draw_badge(said, *hot, p),
            Node::Pill { text: said, mono } => draw_pill(said, *mono, p),
            Node::Status {
                state,
                count,
                label,
            } => {
                let a11y_name = label
                    .clone()
                    .unwrap_or_else(|| state_name(*state).to_owned());
                let mut r = row()
                    .key(format!("{path}:status"))
                    .label(a11y_name)
                    .items_center()
                    .gap(sp(1.0))
                    .child(status_mark(*state, p));
                if let Some(c) = count
                    && *c > 1
                {
                    r = r.child(
                        text(c.to_string())
                            .font(to_text_style(Type::COUNT))
                            .color(to_rune_color(p.muted)),
                    );
                }
                r
            }
            Node::Rows { rows } => col().w_full().min_w(0.0).children(
                rows.iter().take(MAX_CHILDREN).map(|kv| {
                    row()
                        .w_full()
                        .min_w(0.0)
                        .min_h(size::PROP_ROW)
                        .py(sp(1.5))
                        .gap(sp(3.0))
                        .items_center()
                        .border_sides(
                            [0.0, 0.0, size::LINE, 0.0],
                            to_rune_color(p.hairline),
                        )
                        .child(
                            el().w(size::PROP_NAME.min(self.width * 0.4))
                                .min_w(0.0)
                                .child(
                                    text(kv.key.clone())
                                        .font(to_text_style(Type::CAPTION))
                                        .color(to_rune_color(p.dim))
                                        .truncate()
                                        .shrink(),
                                ),
                        )
                        .child(
                            el().grow(1.0).min_w(0.0).child(
                                text(kv.value.clone())
                                    .font(to_text_style(Type::SMALL))
                                    .color(to_rune_color(p.text))
                                    .wrap_anywhere()
                                    .shrink(),
                            ),
                        )
                }),
            ),
            Node::Title {
                text: heading,
                subtitle,
            } => {
                let ty = if self.is_compact() {
                    Type::PHONE_TITLE
                } else {
                    Type::PAGE_TITLE
                };
                let title_el = text(heading.clone())
                    .font(to_text_style(ty))
                    .color(to_rune_color(p.bright))
                    .wrap_anywhere()
                    .shrink();
                match subtitle {
                    Some(sub) => col()
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(3.0))
                        .child(title_el)
                        .child(
                            text(sub.clone())
                                .font(to_text_style(Type::DESCRIPTION))
                                .color(to_rune_color(p.text_soft))
                                .max_w(size::SUBTITLE.min(self.width))
                                .wrap_anywhere()
                                .shrink(),
                        ),
                    None => title_el,
                }
            }
            Node::Table { head, rows, widths } => {
                let drawn_rows: Vec<Vec<El>> = rows
                    .iter()
                    .take(MAX_CHILDREN)
                    .enumerate()
                    .map(|(n, r)| {
                        self.children(r, depth, &format!("{path}.{n}"))
                    })
                    .collect();
                if self.is_compact() {
                    return col().w_full().min_w(0.0).children(
                        drawn_rows.into_iter().map(|cells| {
                            row()
                                .w_full()
                                .min_w(0.0)
                                .flex_wrap()
                                .items_center()
                                .gaps(sp(1.5), sp(3.0))
                                .py(sp(3.0))
                                .border_sides(
                                    [0.0, 0.0, size::LINE, 0.0],
                                    to_rune_color(p.border),
                                )
                                .children(cells.into_iter().map(|c| {
                                    el().min_w(0.0).max_w(self.width).child(c)
                                }))
                        }),
                    );
                }
                let cols = head
                    .len()
                    .max(rows.iter().map(Vec::len).max().unwrap_or(0))
                    .min(MAX_CHILDREN);
                if cols == 0 {
                    return el();
                }
                let share = |c: usize| -> f32 {
                    widths
                        .get(c)
                        .copied()
                        .filter(|w| w.is_finite() && *w > 0.0)
                        .unwrap_or(1.0)
                };
                let mut table = col().w_full().min_w(0.0);
                if !head.is_empty() {
                    let head_row = row()
                        .w_full()
                        .min_w(0.0)
                        .min_h(size::TABLE_HEAD)
                        .items_center()
                        .gap(sp(2.0))
                        .border_sides(
                            [0.0, 0.0, size::LINE, 0.0],
                            to_rune_color(p.border_strong),
                        )
                        .children((0..cols).map(|c| {
                            let label =
                                head.get(c).cloned().unwrap_or_default();
                            el().grow(share(c)).min_w(0.0).child(
                                text(label)
                                    .font(to_text_style(Type::LABEL))
                                    .color(to_rune_color(p.dim))
                                    .truncate()
                                    .shrink(),
                            )
                        }));
                    table = table.child(head_row);
                }
                for mut cells in drawn_rows {
                    while cells.len() < cols {
                        cells.push(el());
                    }
                    let body_row = row()
                        .w_full()
                        .min_w(0.0)
                        .py(sp(2.0))
                        .items_center()
                        .gap(sp(2.0))
                        .border_sides(
                            [0.0, 0.0, size::LINE, 0.0],
                            to_rune_color(p.hairline),
                        )
                        .children(
                            cells.into_iter().take(cols).enumerate().map(
                                |(c, cell)| {
                                    el().grow(share(c)).min_w(0.0).child(cell)
                                },
                            ),
                        );
                    table = table.child(body_row);
                }
                table
            }
            Node::List { items } => {
                col().w_full().min_w(0.0).gap(sp(1.0)).children(
                    self.children(items, depth, path).into_iter().map(|item| {
                        row()
                            .w_full()
                            .min_w(0.0)
                            .items_start()
                            .gap(sp(2.0))
                            .child(
                                text("•")
                                    .font(to_text_style(Type::SMALL))
                                    .color(to_rune_color(p.dim)),
                            )
                            .child(el().grow(1.0).min_w(0.0).child(item))
                    }),
                )
            }
            Node::Code {
                lang,
                text: code,
                first_line,
            } => draw_code_block(lang.as_deref(), code, *first_line, p),
            Node::Toned {
                text: said,
                tone: Tone::Bad,
                mono: true,
            } => error_line(said.clone(), p),
            Node::Toned {
                text: said,
                tone,
                mono,
            } => text(said.clone())
                .font(to_text_style(if *mono {
                    Type::PATH
                } else {
                    Type::SMALL
                }))
                .color(tone_color(*tone, to_rune_color(p.dim), p))
                .wrap_anywhere()
                .shrink(),
            Node::Stack { children } if children.len() > MAX_CHILDREN => {
                error_line("the stack exceeds its child limit", p)
            }
            Node::Stack { children } => {
                let has_ruled = children.windows(2).any(|pair| {
                    ruled_row(&pair[1])
                        && (ruled_row(&pair[0])
                            || matches!(pair[0], Node::Num { .. }))
                });
                if !has_ruled {
                    col()
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(2.0))
                        .children(self.children(children, depth, path))
                } else {
                    let mut out = col().w_full().min_w(0.0);
                    for (n, drawn) in self
                        .children(children, depth, path)
                        .into_iter()
                        .enumerate()
                    {
                        let touches = n > 0
                            && (matches!(children[n], Node::Header { .. })
                                || (ruled_row(&children[n - 1])
                                    && ruled_row(&children[n])));
                        let caption = n > 0
                            && matches!(children[n - 1], Node::Num { .. })
                            && ruled_row(&children[n]);
                        if n > 0 && !touches {
                            out = out.child(el().h(sp(if caption {
                                1.0
                            } else {
                                2.0
                            })));
                        }
                        out = out.child(drawn);
                    }
                    out
                }
            }
            Node::Row { children } if marked_words(children) => {
                const MARK_SLOT_W: f32 = 20.0;
                const MARK_SLOT_H: f32 = 18.0;

                let lead = &children[0];
                let body = &children[1];
                let is_active = matches!(
                    lead,
                    Node::Status {
                        state: State::Working,
                        ..
                    }
                );
                let single_mark = !matches!(
                    lead,
                    Node::Status {
                        count: Some(c),
                        ..
                    } if *c > 1
                );
                let mark_drawn = self.piece(
                    lead,
                    depth + 1,
                    &format!("{path}.0"),
                    Place {
                        first: true,
                        joined: false,
                    },
                );
                let mark_slot = if single_mark {
                    el().w(MARK_SLOT_W)
                        .h(MARK_SLOT_H)
                        .center()
                        .child(mark_drawn)
                } else {
                    el().min_w(MARK_SLOT_W)
                        .h(MARK_SLOT_H)
                        .items_center()
                        .child(mark_drawn)
                };
                let body_drawn = match body {
                    Node::Text { text: said } if is_active => {
                        text(said.clone())
                            .font(to_text_style(Type::CONTROL))
                            .color(to_rune_color(p.text))
                            .wrap_anywhere()
                            .shrink()
                    }
                    _ => self.placed(
                        body,
                        depth + 1,
                        &format!("{path}.1"),
                        Place::default(),
                    ),
                };
                let is_step_line = matches!(
                    body,
                    Node::Text { .. }
                        | Node::Rich { .. }
                        | Node::Mono { .. }
                        | Node::Toned { .. }
                );
                let mut r = row()
                    .w_full()
                    .min_w(0.0)
                    .items_start()
                    .gap(sp(2.0))
                    .child(mark_slot)
                    .child(el().grow(1.0).min_w(0.0).child(body_drawn));
                if is_step_line {
                    r = r.px(sp(1.0)).py(sp(0.75)).radius(radius::SMALL);
                    if is_active {
                        r = r.fill(to_rune_color(p.card));
                    }
                }
                r
            }
            Node::Row { children } => row()
                .w_full()
                .min_w(0.0)
                .flex_wrap()
                .items_center()
                .gap(sp(2.0))
                .children(self.children(children, depth, path)),
            Node::Line { children } => {
                let items: Vec<&Node> =
                    children.iter().take(MAX_CHILDREN).collect();
                let (head_nodes, tail_node) = match items.split_last() {
                    Some((last, rest)) => (rest, Some(*last)),
                    None => (&[][..], None),
                };
                let mut r = row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .clip_soft(0.0)
                    .items_center()
                    .gap(sp(3.0))
                    .children(head_nodes.iter().enumerate().map(
                        |(n, child)| {
                            let piece = self.piece(
                                child,
                                depth + 1,
                                &format!("{path}.{n}"),
                                Place {
                                    first: n == 0,
                                    joined: false,
                                },
                            );
                            el().min_w(0.0)
                                .max_w(self.width)
                                .shrink()
                                .clip_soft(0.0)
                                .child(piece)
                        },
                    ));
                if let Some(tail) = tail_node {
                    let tail_idx = head_nodes.len();
                    let tail_el = match tail {
                        Node::Text { text: said } if depth < MAX_DEPTH => {
                            text(said.clone())
                                .font(to_text_style(Type::SMALL))
                                .color(to_rune_color(p.text_soft))
                                .truncate()
                                .shrink()
                        }
                        Node::Rich { text: said } if depth < MAX_DEPTH => {
                            draw_rich_line(
                                said,
                                Type::SMALL,
                                to_rune_color(p.text_soft),
                                p,
                            )
                        }
                        Node::Mono { text: said } if depth < MAX_DEPTH => {
                            text(said.clone())
                                .role("mono")
                                .font(to_text_style(Type::PATH))
                                .color(to_rune_color(p.text_soft))
                                .truncate()
                                .shrink()
                        }
                        Node::Toned {
                            text: said,
                            tone,
                            mono,
                        } if depth < MAX_DEPTH
                            && !(*tone == Tone::Bad && *mono) =>
                        {
                            text(said.clone())
                                .font(to_text_style(if *mono {
                                    Type::PATH
                                } else {
                                    Type::SMALL
                                }))
                                .color(tone_color(
                                    *tone,
                                    to_rune_color(p.dim),
                                    p,
                                ))
                                .truncate()
                                .shrink()
                        }
                        other => self.piece(
                            other,
                            depth + 1,
                            &format!("{path}.{tail_idx}"),
                            Place {
                                first: tail_idx == 0,
                                joined: false,
                            },
                        ),
                    };
                    let is_text_tail = depth < MAX_DEPTH
                        && matches!(
                            tail,
                            Node::Text { .. }
                                | Node::Rich { .. }
                                | Node::Mono { .. }
                                | Node::Toned { .. }
                        );
                    let mut tail_wrap = el()
                        .min_w(0.0)
                        .max_w(self.width)
                        .shrink()
                        .clip_soft(0.0)
                        .child(tail_el);
                    if is_text_tail {
                        tail_wrap = tail_wrap.grow(1.0);
                    }
                    r = r.child(tail_wrap);
                }
                r
            }
            Node::Scroll { height, children } => {
                let max_h =
                    height.map_or(size::SCROLL, |h| h.clamp(2.0, 80.0) * REM);
                col()
                    .key(format!("{path}:scroll"))
                    .w_full()
                    .min_w(0.0)
                    .max_h(max_h)
                    .gap(sp(2.0))
                    .scroll(ScrollSpec::default())
                    .children(self.children(children, depth, path))
            }
            Node::Rule => rule(size::LINE, to_rune_color(p.hairline)).w_full(),
            Node::Gap { size: gap } => el().h(sp(match gap {
                GapSize::Small => 2.0,
                GapSize::Medium => 4.0,
                GapSize::Large => 8.0,
            })),
            Node::Card { children }
                if !children.is_empty()
                    && children
                        .iter()
                        .all(|child| matches!(child, Node::Change { .. })) =>
            {
                col()
                    .w_full()
                    .min_w(0.0)
                    .fill(to_rune_color(p.card))
                    .border(size::LINE, to_rune_color(p.border))
                    .radius(radius::CARD)
                    .clip_soft(0.0)
                    .children(self.children(children, depth, path))
            }
            Node::Card { children } => col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .px(sp(3.5))
                .py(sp(3.0))
                .fill(to_rune_color(p.card))
                .border(size::LINE, to_rune_color(p.border))
                .radius(radius::CARD)
                .clip_soft(0.0)
                .children(self.children(children, depth, path)),
            Node::Ask {
                text: question,
                answers,
                children,
            } => {
                let compact = self.is_compact();
                let prepared: Vec<Node> = answers
                    .iter()
                    .cloned()
                    .map(|mut ans| {
                        if let Node::Button { wide, .. } = &mut ans {
                            *wide |= compact;
                        }
                        ans
                    })
                    .collect();
                let answer_els =
                    self.children(&prepared, depth, &format!("{path}.answers"));
                let answer_bar = if compact {
                    col().w_full().min_w(0.0).gap(sp(2.0)).children(answer_els)
                } else {
                    row()
                        .w_full()
                        .min_w(0.0)
                        .flex_wrap()
                        .gap(sp(2.0))
                        .children(answer_els)
                };
                col()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(3.0))
                    .px(sp(3.5))
                    .py(sp(3.0))
                    .fill(to_rune_color(p.card))
                    .border(size::LINE, to_rune_color(p.accent_border))
                    .radius(radius::CARD)
                    .clip_soft(0.0)
                    .child(
                        text(question.clone())
                            .font(to_text_style(Type::QUESTION))
                            .color(to_rune_color(p.text))
                            .wrap_anywhere()
                            .shrink(),
                    )
                    .child(answer_bar)
                    .children(self.children(children, depth, path))
            }
            Node::Change {
                id,
                title,
                mono,
                named,
                trailing,
                to,
                action,
                args,
            } => {
                let trailing_els = self.children(trailing, depth, path);
                let mut r = row()
                    .key(format!("{path}:change"))
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::CHANGE_ROW)
                    .px(sp(3.0))
                    .py(sp(2.0))
                    .items_center()
                    .gap(sp(2.5));
                if place.joined {
                    r = r.border_sides(
                        [size::LINE, 0.0, 0.0, 0.0],
                        to_rune_color(p.hairline),
                    );
                }
                if let Some(id_str) = id.as_deref().filter(|s| !s.is_empty()) {
                    let id_el = if *named {
                        el().px(sp(1.75))
                            .py(sp(0.5))
                            .border(size::LINE, to_rune_color(p.border_strong))
                            .radius(radius::TAG)
                            .child(
                                text(id_str.to_owned())
                                    .font(to_text_style(Type::NAME))
                                    .color(to_rune_color(p.change))
                                    .truncate()
                                    .shrink(),
                            )
                    } else {
                        text(id_str.to_owned())
                            .font(to_text_style(Type::NUM))
                            .color(to_rune_color(p.change))
                            .truncate()
                            .shrink()
                    };
                    r = r.child(id_el);
                }
                r = r.child(
                    el().grow(1.0).min_w(0.0).child(
                        text(title.clone())
                            .font(to_text_style(if *mono {
                                Type::PATH
                            } else {
                                Type::ENTRY
                            }))
                            .color(to_rune_color(p.text))
                            .wrap_anywhere()
                            .shrink(),
                    ),
                );
                if let Some(beside) = self.beside(trailing_els) {
                    r = r.child(beside);
                }
                if let Some(act) = self.opens(to, action, args) {
                    r = self.attach_press(
                        r.hover_fill(to_rune_color(p.raised)),
                        act,
                    );
                }
                r
            }
            Node::RuleRow {
                name,
                text: body,
                checks,
                example,
                total,
                marks,
                labels,
                state,
                count,
                actions,
            } => {
                let action_els = self.children(actions, depth, path);
                let mut detail = col().grow(1.0).min_w(0.0).gap(sp(1.0)).child(
                    text(body.clone())
                        .font(to_text_style(Type::ENTRY))
                        .color(to_rune_color(p.text))
                        .wrap_anywhere()
                        .shrink(),
                );
                if !checks.is_empty() {
                    detail = detail.child(
                        text(checks.clone())
                            .font(to_text_style(Type::CAPTION))
                            .color(to_rune_color(p.dim))
                            .wrap_anywhere()
                            .shrink(),
                    );
                }
                if let Some(ex) = example {
                    detail = detail.child(
                        text(ex.clone())
                            .font(to_text_style(Type::PATH))
                            .color(to_rune_color(p.muted))
                            .wrap_anywhere()
                            .shrink(),
                    );
                }
                let status_el = row()
                    .items_center()
                    .gap(sp(1.0))
                    .child(status_mark(*state, p))
                    .children(count.filter(|&c| c > 0).map(|c| {
                        text(c.to_string())
                            .font(to_text_style(Type::COUNT))
                            .color(to_rune_color(p.muted))
                    }));

                let mut top = row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .items_center()
                    .gap(sp(2.5))
                    .child(draw_pill(name, true, p))
                    .child(detail)
                    .child(status_el);
                if let Some(beside) = self.beside(action_els) {
                    top = top.child(beside);
                }

                col()
                    .w_full()
                    .min_w(0.0)
                    .py(sp(2.5))
                    .gap(sp(2.0))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(p.hairline),
                    )
                    .child(top)
                    .child(draw_bars(
                        *count.as_ref().unwrap_or(&0),
                        *total,
                        BarsLook::Calm,
                        marks,
                        labels,
                        p,
                    ))
            }
            Node::Server {
                state,
                name,
                command,
                actions,
                children,
            } => {
                let action_els =
                    self.children(actions, depth, &format!("{path}:act"));
                let body_els = self.children(children, depth, path);
                let mut info = col().grow(1.0).min_w(0.0).gap(sp(0.5)).child(
                    text(name.clone())
                        .font(to_text_style(Type::ENTRY))
                        .color(to_rune_color(p.text))
                        .wrap_anywhere()
                        .shrink(),
                );
                if !command.is_empty() {
                    info = info.child(
                        text(command.clone())
                            .font(to_text_style(Type::PATH))
                            .color(to_rune_color(p.dim))
                            .wrap_anywhere()
                            .shrink(),
                    );
                }
                let mut head = row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .items_center()
                    .gap(sp(2.5))
                    .child(status_mark(*state, p))
                    .child(info);
                if let Some(beside) = self.beside(action_els) {
                    head = head.child(beside);
                }
                col()
                    .w_full()
                    .min_w(0.0)
                    .py(sp(2.5))
                    .gap(sp(2.0))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(p.hairline),
                    )
                    .child(head)
                    .children(body_els)
            }
            Node::Tool { name } => el()
                .px(sp(1.75))
                .py(sp(0.5))
                .border(size::LINE, to_rune_color(p.border_strong))
                .radius(radius::TAG)
                .child(
                    text(name.clone())
                        .font(to_text_style(Type::TOOL))
                        .color(to_rune_color(p.roles.mcp))
                        .truncate()
                        .shrink(),
                ),
            Node::Note {
                title,
                pill: kind_pill,
                links,
                age,
                text: body,
                to,
                action,
                args,
            } => {
                let mut head = row()
                    .w_full()
                    .min_w(0.0)
                    .flex_wrap()
                    .items_center()
                    .gap(sp(2.0))
                    .child(
                        el().grow(1.0)
                            .min_w(size::NOTE_TITLE.min(self.width))
                            .child(
                                text(title.clone())
                                    .font(to_text_style(Type::ENTRY))
                                    .color(to_rune_color(p.text))
                                    .wrap_anywhere()
                                    .shrink(),
                            ),
                    );
                if let Some(pill_text) =
                    kind_pill.as_deref().filter(|s| !s.is_empty())
                {
                    head = head.child(draw_pill(pill_text, false, p));
                }
                if let Some(links_text) =
                    links.as_deref().filter(|s| !s.is_empty())
                {
                    head = head.child(
                        text(links_text.to_owned())
                            .font(to_text_style(Type::NUM))
                            .color(to_rune_color(p.dim)),
                    );
                }
                if let Some(age_text) = age.as_deref().filter(|s| !s.is_empty())
                {
                    head = head.child(
                        text(age_text.to_owned())
                            .font(to_text_style(Type::NUM))
                            .color(to_rune_color(p.dim)),
                    );
                }

                let mut note = col()
                    .key(format!("{path}:note"))
                    .w_full()
                    .min_w(0.0)
                    .py(sp(2.5))
                    .gap(sp(1.0))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(p.hairline),
                    )
                    .child(head);
                if !body.is_empty() {
                    note = note.child(
                        text(body.clone())
                            .font(to_text_style(Type::SMALL))
                            .color(to_rune_color(p.text_soft))
                            .wrap_anywhere()
                            .shrink(),
                    );
                }
                if let Some(act) = self.opens(to, action, args) {
                    note = self.attach_press(
                        note.hover_fill(to_rune_color(p.card)),
                        act,
                    );
                }
                note
            }
            Node::Setting { label, children } => {
                let controls = self.children(children, depth, path);
                row()
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::SETTING_ROW)
                    .py(sp(2.0))
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(sp(3.0))
                    .border_sides(
                        [0.0, 0.0, size::LINE, 0.0],
                        to_rune_color(p.hairline),
                    )
                    .child(
                        text(label.clone())
                            .font(to_text_style(Type::ENTRY))
                            .color(to_rune_color(p.text))
                            .wrap_anywhere()
                            .shrink(),
                    )
                    .child(
                        row()
                            .flex_wrap()
                            .items_center()
                            .justify_end()
                            .min_w(0.0)
                            .max_w(self.width)
                            .gap(sp(2.0))
                            .children(controls),
                    )
            }
            Node::Switch {
                label,
                detail,
                on,
                action,
                args,
            } => {
                let mut labels = col().grow(1.0).min_w(0.0).gap(sp(0.5)).child(
                    text(label.clone())
                        .font(to_text_style(Type::ENTRY))
                        .color(to_rune_color(p.text))
                        .wrap_anywhere()
                        .shrink(),
                );
                if let Some(d) = detail {
                    labels = labels.child(
                        text(d.clone())
                            .font(to_text_style(Type::CAPTION))
                            .color(to_rune_color(p.dim))
                            .wrap_anywhere()
                            .shrink(),
                    );
                }
                let knob_x = if *on {
                    size::SWITCH_W - size::SWITCH_THUMB - 3.0
                } else {
                    3.0
                };
                let track = el()
                    .size(size::SWITCH_W, size::SWITCH_H)
                    .radius(size::SWITCH_H * 0.5)
                    .fill(to_rune_color(if *on {
                        p.roles.primary
                    } else {
                        p.border_strong
                    }))
                    .child(
                        el().size(size::SWITCH_THUMB, size::SWITCH_THUMB)
                            .radius(size::SWITCH_THUMB * 0.5)
                            .fill(to_rune_color(p.bright))
                            .absolute(
                                knob_x,
                                (size::SWITCH_H - size::SWITCH_THUMB) * 0.5,
                            ),
                    );
                let sw = row()
                    .key(format!("{path}:switch"))
                    .role("switch")
                    .label(label.clone())
                    .w_full()
                    .min_w(0.0)
                    .items_center()
                    .gap(sp(4.0))
                    .child(labels)
                    .child(track);
                self.attach_press(
                    sw,
                    Act::Plugin {
                        action: action.clone(),
                        args: args.clone(),
                    },
                )
            }
            Node::Section {
                id,
                title,
                open,
                small,
                lead,
                children,
            } => {
                let key = self.state_key(open_key(id));
                let is_open = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_bool)
                    .unwrap_or(*open);

                let head = if *small {
                    let lead_els: Vec<El> = lead
                        .iter()
                        .take(MAX_CHILDREN)
                        .enumerate()
                        .map(|(n, child)| {
                            let child_path = format!("{path}:lead.{n}");
                            match child {
                                Node::Bars {
                                    lit,
                                    total,
                                    look,
                                    marks,
                                    labels,
                                } if lead.len() > 1 => {
                                    let bar_w = size::BARS_MIN
                                        .min((self.width * 0.28).max(48.0))
                                        .min(self.width);
                                    el().w(bar_w).min_w(0.0).child(draw_bars(
                                        *lit, *total, *look, marks, labels, p,
                                    ))
                                }
                                Node::Text { text: said } => {
                                    el().grow(1.0).min_w(0.0).child(
                                        text(said.clone())
                                            .font(to_text_style(Type::CONTROL))
                                            .color(to_rune_color(p.text))
                                            .truncate()
                                            .shrink(),
                                    )
                                }
                                _ => self.placed(
                                    child,
                                    depth + 1,
                                    &child_path,
                                    Place {
                                        first: n == 0,
                                        joined: false,
                                    },
                                ),
                            }
                        })
                        .collect();
                    let mut left = row()
                        .grow(1.0)
                        .min_w(0.0)
                        .items_center()
                        .gap(sp(2.5))
                        .children(lead_els);
                    if !title.is_empty() {
                        left = left.child(
                            text(title.clone())
                                .font(to_text_style(Type::LABEL))
                                .color(to_rune_color(p.dim))
                                .truncate()
                                .shrink(),
                        );
                    }
                    let mut h = row()
                        .w_full()
                        .min_w(0.0)
                        .items_center()
                        .gap(sp(2.5))
                        .pt(sp(1.5))
                        .pb(sp(if is_open { 2.0 } else { 1.5 }))
                        .child(left)
                        .child(icon_el(
                            if is_open { Icon::Up } else { Icon::Down },
                            IconSize::BASE.0,
                            to_rune_color(p.dim),
                        ));
                    if is_open {
                        h = h.border_sides(
                            [0.0, 0.0, size::LINE, 0.0],
                            to_rune_color(p.hairline),
                        );
                    }
                    h
                } else {
                    row()
                        .w_full()
                        .min_w(0.0)
                        .items_center()
                        .justify_between()
                        .gap(sp(3.0))
                        .pb(sp(1.5))
                        .child(
                            text(title.clone())
                                .font(to_text_style(Type::SECTION))
                                .color(to_rune_color(p.text))
                                .wrap_anywhere()
                                .grow(1.0)
                                .min_w(0.0),
                        )
                        .child(icon_el(
                            if is_open { Icon::Up } else { Icon::Down },
                            IconSize::BASE.0,
                            to_rune_color(p.dim),
                        ))
                };

                let head = self.attach_press(
                    head.key(format!("{path}:section"))
                        .label(title.clone())
                        .cursor(Cursor::Pointer),
                    Act::Ui {
                        key,
                        value: Some(Value::Bool(!is_open)),
                    },
                );

                if *small {
                    let mut section = col()
                        .w_full()
                        .min_w(0.0)
                        .pt(sp(1.0))
                        .pb(sp(1.0))
                        .gap(sp(2.0))
                        .child(head);
                    if is_open && !children.is_empty() {
                        section = section.child(
                            col()
                                .key(format!("{path}:body"))
                                .w_full()
                                .min_w(0.0)
                                .gap(sp(0.75))
                                .children(self.children(children, depth, path)),
                        );
                    }
                    section
                } else {
                    let mut section =
                        col().w_full().min_w(0.0).gap(sp(3.0)).child(head);
                    if is_open {
                        section = section
                            .children(self.children(children, depth, path));
                    }
                    section
                }
            }
            Node::Tabs { id, tabs, before } => {
                let key = self.state_key(tab_key(id));
                let chosen = self.chosen(&key, tabs.len());
                let bar = self.tab_bar(
                    &key,
                    path,
                    tabs.iter().enumerate().map(|(n, tab)| {
                        (
                            tab.label.clone(),
                            tab.badge.clone().map(|b| (b, tab.hot)),
                            n == chosen,
                        )
                    }),
                );
                let shared = !before.is_empty();
                let header = if shared && self.is_compact() {
                    col()
                        .w_full()
                        .min_w(0.0)
                        .gap(sp(2.5))
                        .children(self.children(
                            before,
                            depth,
                            &format!("{path}:before"),
                        ))
                        .child(bar)
                } else if shared {
                    row()
                        .w_full()
                        .min_w(0.0)
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .gap(sp(2.5))
                        .children(self.children(
                            before,
                            depth,
                            &format!("{path}:before"),
                        ))
                        .child(bar)
                } else {
                    bar
                };
                let mut container = col()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(if shared { 1.5 } else { 1.0 }))
                    .child(header);
                if let Some(tab) = tabs.get(chosen) {
                    container = container.child(
                        col().w_full().min_w(0.0).gap(sp(2.0)).children(
                            self.children(
                                &tab.children,
                                depth,
                                &format!("{path}:{chosen}"),
                            ),
                        ),
                    );
                }
                container
            }
            Node::Input {
                id,
                placeholder,
                multiline,
                submit,
                keep,
                secret,
                local,
                focus,
            } => {
                let key = self.state_key(draft_key(id));
                let draft = if *secret {
                    String::new()
                } else {
                    self.ui
                        .and_then(|ui| ui.get(&key))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let on_submit = self.make_submit(submit);
                let ph = placeholder.clone().unwrap_or_default();
                let field = match self.on_input {
                    Some(hook) => hook(InputSpec {
                        key,
                        draft,
                        placeholder: ph,
                        multiline: *multiline,
                        keep: *keep,
                        secret: *secret,
                        local: *local,
                        focus: *focus,
                        on_submit,
                    }),
                    None => draw_input_placeholder(
                        &draft, &ph, *multiline, *secret, p,
                    ),
                };
                el().key(format!("{path}:input"))
                    .grow(1.0)
                    .min_w(size::FIELD_MIN.min(self.width))
                    .max_w(self.width)
                    .child(field)
            }
            Node::Search {
                id,
                placeholder,
                submit,
                focus,
            } => {
                let key = self.state_key(draft_key(id));
                let draft = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let ph = placeholder.clone().unwrap_or_default();
                let on_submit = self.make_submit(submit);
                let field = match self.on_input {
                    Some(hook) => hook(InputSpec {
                        key,
                        draft,
                        placeholder: ph,
                        multiline: false,
                        keep: true,
                        secret: false,
                        local: false,
                        focus: *focus,
                        on_submit,
                    }),
                    None => {
                        draw_input_placeholder(&draft, &ph, false, false, p)
                    }
                };
                el().key(format!("{path}:search"))
                    .w(size::SEARCH.min(self.width))
                    .max_w(self.width)
                    .min_w(0.0)
                    .child(field)
            }
            Node::Keys {
                id,
                keys,
                through,
                action,
                focus,
                children,
            } => {
                let drawn = self.children(children, depth, path);
                let on_key = self.on_act.clone().map(|on_act| {
                    let action_name = action.clone();
                    Rc::new(
                        move |state: &mut S, key_name: &str, field: bool| {
                            on_act(
                                state,
                                Act::Plugin {
                                    action: action_name.clone(),
                                    args: serde_json::json!({
                                        "key": key_name,
                                        "field": field,
                                    }),
                                },
                            );
                        },
                    ) as OnKey<S>
                });
                if let Some(hook) = self.on_key {
                    return hook(KeysSpec {
                        key: self.state_key(format!("{id}.keys")),
                        keys: keys.clone(),
                        through: through.clone(),
                        focus: *focus,
                        children: drawn,
                        on_key,
                    });
                }
                let mut area = col()
                    .key(format!("{path}:keys"))
                    .w_full()
                    .min_w(0.0)
                    .focusable(true)
                    .children(drawn);
                if let Some(cb) = on_key {
                    let allowed = keys.clone();
                    area =
                        area.on_key::<S>(move |state, ev: &KeyEvent, _tx| {
                            if let Some(name) = key_event_name(ev)
                                && allowed.iter().any(|k| k == &name)
                            {
                                cb(state, &name, false);
                                return true;
                            }
                            false
                        });
                }
                area
            }
            Node::Modal {
                title,
                children,
                dismiss,
            } => {
                let viewport_w = if self.modal_boundary.is_some() {
                    self.window.0
                } else {
                    self.width
                };
                let panel_w = size::DIALOG.min((viewport_w - sp(4.0)).max(0.0));
                let top = size::DIALOG_TOP.min(self.window.1 * 0.1);
                let mut panel = col()
                    .key(format!("{path}:modal"))
                    .role("dialog")
                    .label(title.clone())
                    .w(panel_w)
                    .gap(sp(3.0))
                    .padding(sp(5.0))
                    .fill(to_rune_color(p.raised))
                    .border(size::LINE, to_rune_color(p.border_strong))
                    .radius(radius::LARGE)
                    .child(
                        text(title.clone())
                            .font(to_text_style(Type::SECTION))
                            .color(to_rune_color(p.text))
                            .wrap_anywhere()
                            .shrink(),
                    )
                    .children(self.children(children, depth, path));

                if let (Some(on_act), Some(dismiss_action)) =
                    (self.on_act.clone(), dismiss.clone())
                {
                    panel = panel.modal::<S>(true, move |state| {
                        on_act(
                            state,
                            Act::Plugin {
                                action: dismiss_action.clone(),
                                args: Value::Null,
                            },
                        );
                    });
                } else {
                    panel = panel.modal_trap();
                }

                let backdrop = col()
                    .key(format!("{path}:backdrop"))
                    .min_w(0.0)
                    .w(viewport_w)
                    .pt(top)
                    .items_center()
                    .fill(to_rune_color(p.scrim))
                    .child(panel);
                let backdrop = match self.modal_boundary {
                    Some(key) => backdrop
                        .anchored_backdrop(key)
                        .anchored_in(key)
                        .h(self.window.1),
                    None => backdrop,
                };
                if let Some(mount) = self.mount_modal {
                    mount(backdrop);
                    el().absolute(0.0, 0.0).w(0.0).h(0.0)
                } else {
                    backdrop
                }
            }
            Node::Image {
                key,
                mime,
                fetch,
                height,
            } => match self.widget_image {
                Some(hook) => hook(ImageSpec {
                    key: key.clone(),
                    mime: mime.clone(),
                    fetch: fetch.clone(),
                    height: *height,
                }),
                None => kept("an image", p),
            },
            Node::Qr {
                text: payload,
                size: qr_size,
            } => draw_qr(payload, *qr_size, self.width, p),
            Node::Fetched { key, fetch } => match self.fetches {
                Some(fetches) => match fetches(key, fetch) {
                    Some(Ok(tree)) => self.placed(
                        &tree,
                        depth + 1,
                        &format!("{path}.0"),
                        Place::default(),
                    ),
                    Some(Err(why)) => error_line(why, p),
                    None => text("Drawing…")
                        .font(to_text_style(Type::SMALL))
                        .color(to_rune_color(p.dim)),
                },
                None => kept("a fetched tree", p),
            },
            Node::Diff {
                text: diff_text,
                path: file_path,
            } => draw_diff(diff_text, file_path.as_deref(), p),
            Node::Marked { text: line, spans } => draw_marked(line, spans, p),
            Node::Terminal {
                id,
                text: content,
                cols,
                rows,
                live,
                fold,
            } => {
                let key = self.state_key(format!("{id}.expanded"));
                let expanded = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let spec = TerminalSpec {
                    key: self.state_key(format!("{id}.terminal")),
                    bytes: content.as_bytes().to_vec(),
                    cols: (*cols).clamp(10, 400),
                    rows: (*rows).clamp(2, 200),
                    live: *live,
                    shown: (*fold && !expanded).then_some(FOLDED_ROWS),
                };
                let screen = match self.widget_terminal {
                    Some(hook) => hook(spec),
                    None => draw_terminal_snapshot(&spec, p),
                };
                if !*fold {
                    return screen;
                }
                let turn = if expanded { "show less" } else { "show all" };
                let toggle = self.attach_press(
                    el().key(format!("{path}:expand"))
                        .label(turn)
                        .px(sp(1.0))
                        .child(
                            text(turn)
                                .font(to_text_style(Type::CAPTION))
                                .color(to_rune_color(p.text_soft)),
                        ),
                    Act::Ui {
                        key,
                        value: Some(Value::Bool(!expanded)),
                    },
                );
                col().w_full().min_w(0.0).gap(sp(1.0)).child(screen).child(
                    row().w_full().min_w(0.0).justify_end().child(toggle),
                )
            }
            Node::Ticker { id, since, until } => match self.widget_ticker {
                Some(hook) => hook(TickerSpec {
                    key: self.state_key(format!("{id}.ticker")),
                    count: TickerCount::Since {
                        since: *since,
                        until: *until,
                    },
                }),
                None => {
                    let reading = until.map_or_else(String::new, |u| {
                        ticker::reading(*since, u)
                    });
                    text(reading)
                        .font(to_text_style(Type::NUM))
                        .color(to_rune_color(p.muted))
                }
            },
            Node::Due { id, at } => match self.widget_ticker {
                Some(hook) => hook(TickerSpec {
                    key: self.state_key(format!("{id}.due")),
                    count: TickerCount::Due { at: *at },
                }),
                None => text(ticker::due(*at, ticker::now()))
                    .font(to_text_style(Type::NUM))
                    .color(to_rune_color(p.muted)),
            },
            Node::Ago { id, at } => match self.widget_ticker {
                Some(hook) => hook(TickerSpec {
                    key: self.state_key(format!("{id}.ago")),
                    count: TickerCount::Ago { at: *at },
                }),
                None => text(ticker::ago(*at, ticker::now()))
                    .font(to_text_style(Type::NUM))
                    .color(to_rune_color(p.muted)),
            },
            Node::Spacer => spacer(),
            Node::Graph {
                height,
                nodes,
                edges,
            } => {
                draw_graph(*height, nodes, edges, path, self.width, p, |node| {
                    node.to
                        .clone()
                        .and_then(|to| self.press_handler(Act::Navigate(to)))
                })
            }
            Node::Board { action, columns } => {
                self.board(action, columns, depth, path)
            }
            Node::Empty { text: said } => {
                col().w_full().min_w(0.0).py(sp(6.0)).center().child(
                    text(said.clone())
                        .font(to_text_style(Type::SMALL))
                        .color(to_rune_color(p.dim))
                        .wrap_anywhere()
                        .shrink(),
                )
            }
            Node::Button {
                label,
                icon: Some(glyph_name),
                action,
                args,
                ..
            } if label.is_empty() => {
                let Some(glyph) = Icon::named(glyph_name) else {
                    return error_line(format!("no icon `{glyph_name}`"), p);
                };
                let dim = if self.is_compact() {
                    size::ICON_BUTTON_TOUCH
                } else {
                    size::ICON_BUTTON
                };
                let btn = el()
                    .key(format!("{path}:button"))
                    .role("button")
                    .label(glyph_name.clone())
                    .size(dim, dim)
                    .center()
                    .radius(radius::CONTROL)
                    .fill(to_rune_color(p.card))
                    .border(size::LINE, to_rune_color(p.border_strong))
                    .hover_fill(to_rune_color(p.raised))
                    .child(icon_el(
                        glyph,
                        IconSize::BASE.0,
                        to_rune_color(p.text),
                    ));
                self.attach_press(
                    btn,
                    Act::Plugin {
                        action: action.clone(),
                        args: args.clone(),
                    },
                )
            }
            Node::Button {
                label,
                action,
                args,
                kind,
                icon: glyph_name,
                size: btn_sz,
                wide,
            } => {
                let height = match btn_sz {
                    ButtonSize::Small => size::BUTTON_SMALL,
                    ButtonSize::Medium => size::BUTTON,
                    ButtonSize::Large if self.is_compact() => {
                        size::BUTTON_TOUCH
                    }
                    ButtonSize::Large => size::BUTTON_MEDIUM,
                };
                let (bg, hover_bg, fg, border_color) = match kind {
                    Kind::Primary => (
                        to_rune_color(p.roles.primary),
                        to_rune_color(p.primary_hover),
                        to_rune_color(p.roles.on_primary),
                        None,
                    ),
                    Kind::Plain => (
                        to_rune_color(p.card),
                        to_rune_color(p.raised),
                        to_rune_color(p.text),
                        Some(to_rune_color(p.border_strong)),
                    ),
                    Kind::Ghost => (
                        rune::Color::TRANSPARENT,
                        to_rune_color(p.card),
                        to_rune_color(p.text_soft),
                        None,
                    ),
                };
                let leading = match glyph_name.as_deref().map(Icon::named) {
                    Some(Some(glyph)) => {
                        Some(icon_el(glyph, IconSize::BASE.0, fg))
                    }
                    Some(None) => {
                        return error_line(
                            format!(
                                "no icon `{}`",
                                glyph_name.as_deref().unwrap_or_default()
                            ),
                            p,
                        );
                    }
                    None => None,
                };
                let mut btn = row()
                    .key(format!("{path}:button"))
                    .role("button")
                    .label(label.clone())
                    .h(height)
                    .px(sp(3.0))
                    .items_center()
                    .gap(sp(1.5))
                    .min_w(0.0)
                    .max_w(self.width)
                    .radius(radius::CONTROL)
                    .fill(bg)
                    .hover_fill(hover_bg);
                if let Some(bc) = border_color {
                    btn = btn.border(size::LINE, bc);
                }
                if *wide {
                    btn = btn.w_full().justify_center();
                }
                if let Some(ic) = leading {
                    btn = btn.child(ic);
                }
                btn = btn.child(
                    text(label.clone())
                        .font(to_text_style(Type::CONTROL))
                        .color(fg)
                        .truncate()
                        .shrink(),
                );
                self.attach_press(
                    btn,
                    Act::Plugin {
                        action: action.clone(),
                        args: args.clone(),
                    },
                )
            }
            Node::Segments {
                choices,
                picked,
                action,
                args,
            } => {
                let seg_els: Vec<El> = choices
                    .iter()
                    .take(MAX_CHILDREN)
                    .enumerate()
                    .map(|(n, choice)| {
                        let mut sent = match args {
                            Value::Object(map) => map.clone(),
                            _ => Map::new(),
                        };
                        sent.insert("value".to_owned(), choice.value.clone());
                        let active =
                            !picked.is_null() && *picked == choice.value;
                        let seg = row()
                            .key(format!("{path}:segment{n}"))
                            .role("segment")
                            .label(choice.label.clone())
                            .h(size::SEGMENT)
                            .min_w(size::SEGMENT_MIN.min(self.width))
                            .max_w(self.width)
                            .px(sp(3.0))
                            .center()
                            .radius(radius::CONTROL)
                            .fill(if active {
                                to_rune_color(p.raised)
                            } else {
                                rune::Color::TRANSPARENT
                            })
                            .hover_fill(to_rune_color(p.card))
                            .child(
                                text(choice.label.clone())
                                    .font(to_text_style(Type::CONTROL))
                                    .color(to_rune_color(if active {
                                        p.text
                                    } else {
                                        p.text_soft
                                    }))
                                    .truncate()
                                    .shrink(),
                            );
                        self.attach_press(
                            seg,
                            Act::Plugin {
                                action: action.clone(),
                                args: Value::Object(sent),
                            },
                        )
                    })
                    .collect();

                let control = row()
                    .min_w(0.0)
                    .padding(sp(0.5))
                    .gap(sp(0.5))
                    .border(size::LINE, to_rune_color(p.border_strong))
                    .radius(radius::SEGMENTED)
                    .children(seg_els);

                if self.is_compact() {
                    return row()
                        .key(format!("{path}:segments"))
                        .w_full()
                        .min_w(0.0)
                        .scroll_x()
                        .child(control);
                }
                control.flex_wrap().max_w(self.width)
            }
            Node::Link { label, to } => {
                let link_el = el()
                    .key(format!("{path}:link"))
                    .role("link")
                    .label(label.clone())
                    .min_w(0.0)
                    .max_w(self.width)
                    .child(
                        text(label.clone())
                            .font(to_text_style(Type::SMALL))
                            .color(to_rune_color(p.roles.link))
                            .truncate()
                            .shrink(),
                    );
                self.attach_press(link_el, Act::Navigate(to.clone()))
            }
            Node::Toggle { .. } | Node::Choice { .. } | Node::Field { .. } => {
                error_line("a setting, drawn on a settings page only", p)
            }
            Node::Bars {
                lit,
                total,
                look,
                marks,
                labels,
            } => el()
                .grow(1.0)
                .min_w(0.0)
                .w_full()
                .max_w(self.width)
                .child(draw_bars(*lit, *total, *look, marks, labels, p)),
            Node::Step {
                tool,
                kind,
                subject,
                receipt,
                state,
                icon: icon_name,
            } => {
                let tool_color = kind
                    .or_else(|| ToolKind::of(tool))
                    .map_or(p.roles.look, |k| p.roles.kind(k));
                let mut r = row()
                    .w_full()
                    .min_w(0.0)
                    .min_h(size::FEED_ROW)
                    .items_center()
                    .gap(sp(2.0))
                    .child(step_mark(*kind, icon_name.as_deref(), *state, p))
                    .child(
                        text(tool.clone())
                            .font(to_text_style(Type::TOOL))
                            .color(to_rune_color(tool_color))
                            .truncate()
                            .shrink(),
                    );
                if !subject.is_empty() {
                    r = r.child(
                        el().grow(1.0).min_w(0.0).child(
                            text(subject.clone())
                                .font(to_text_style(Type::PATH))
                                .color(to_rune_color(p.text_soft))
                                .truncate()
                                .shrink(),
                        ),
                    );
                }
                if !receipt.is_empty() {
                    r = r.child(
                        el().max_w(size::RECEIPT.min(self.width * 0.4))
                            .min_w(0.0)
                            .child(
                                text(receipt.clone())
                                    .font(to_text_style(Type::NUM))
                                    .color(to_rune_color(p.dim))
                                    .truncate()
                                    .shrink(),
                            ),
                    );
                }
                r
            }
            Node::Figure { text: said } => text(said.clone())
                .font(to_text_style(Type::FIGURE))
                .color(to_rune_color(p.bright))
                .truncate()
                .shrink(),
            Node::Invalid { why } => error_line(why.clone(), p),
        }
    }

    fn make_submit(&self, submit: &Option<String>) -> Option<OnSubmit<S>> {
        let action = submit.clone()?;
        let on_act = self.on_act.clone()?;
        Some(Rc::new(move |state: &mut S, value: String| {
            on_act(
                state,
                Act::Plugin {
                    action: action.clone(),
                    args: serde_json::json!({ "text": value }),
                },
            );
        }))
    }
}

/// Renders a [`Node`] using `draw`.
pub fn draw_node<S: 'static>(draw: &Draw<'_, S>, node: &Node) -> El {
    draw.draw(node)
}

pub(crate) fn draw_badge(content: &str, hot: bool, palette: &Palette) -> El {
    draw_badge_with_ink(content, hot, palette, None)
}

pub(crate) fn draw_badge_with_ink(
    content: &str,
    hot: bool,
    palette: &Palette,
    ink: Option<rune::Color>,
) -> El {
    let (bg, fg) = if hot {
        (to_rune_color(palette.red), to_rune_color(palette.panel))
    } else {
        (
            to_rune_color(palette.raised),
            to_rune_color(palette.text_soft),
        )
    };
    el().min_w(size::BADGE_MIN)
        .h(size::BADGE)
        .px(sp(1.5))
        .center()
        .fill(bg)
        .radius(radius::SMALL)
        .child(
            text(content.to_owned())
                .font(to_text_style(Type::COUNT))
                .color(ink.unwrap_or(fg))
                .truncate()
                .shrink(),
        )
}

fn draw_pill(content: &str, mono: bool, palette: &Palette) -> El {
    let ty = if mono { Type::NAME } else { Type::LABEL };
    el().h(size::PILL)
        .px(sp(2.0))
        .center()
        .border(size::LINE, to_rune_color(palette.border_strong))
        .radius(radius::TAG)
        .child(
            text(content.to_owned())
                .font(to_text_style(ty))
                .color(to_rune_color(palette.text_soft))
                .truncate()
                .shrink(),
        )
}

fn draw_empty_column(palette: &Palette) -> El {
    el().w_full()
        .min_w(0.0)
        .h(size::EMPTY_COLUMN)
        .center()
        .border(size::LINE, to_rune_color(palette.border))
        .radius(radius::BOX)
        .child(
            text("Empty")
                .font(to_text_style(Type::CAPTION))
                .color(to_rune_color(palette.dim)),
        )
}

fn draw_input_placeholder(
    draft: &str,
    placeholder: &str,
    multiline: bool,
    secret: bool,
    palette: &Palette,
) -> El {
    let shown = if secret && !draft.is_empty() {
        "•".repeat(draft.chars().count())
    } else if draft.is_empty() {
        placeholder.to_owned()
    } else {
        draft.to_owned()
    };
    let ink = if draft.is_empty() {
        to_rune_color(palette.dim)
    } else {
        to_rune_color(palette.text)
    };
    let mut box_el = el()
        .w_full()
        .min_w(0.0)
        .min_h(size::SEARCH_HEIGHT)
        .px(sp(2.5))
        .py(sp(if multiline { 2.0 } else { 1.5 }))
        .items_center()
        .fill(to_rune_color(palette.card))
        .border(size::LINE, to_rune_color(palette.border_strong))
        .radius(radius::BOX)
        .clip_soft(0.0)
        .child(
            text(shown)
                .font(to_text_style(Type::SMALL))
                .color(ink)
                .wrap_anywhere()
                .shrink(),
        );
    if !multiline {
        box_el = box_el.h(size::SEARCH_HEIGHT);
    }
    box_el
}

fn kept(what: &str, palette: &Palette) -> El {
    error_line(
        format!("{what}, drawn where the interface keeps one"),
        palette,
    )
}

fn is_step_num(node: &Node) -> bool {
    matches!(
        node,
        Node::Num { text }
            if !text.is_empty()
                && text.len() <= 3
                && text.chars().all(|c| c.is_ascii_digit())
    )
}

fn marked_words(children: &[Node]) -> bool {
    matches!(
        children,
        [
            lead,
            Node::Text { .. }
                | Node::Rich { .. }
                | Node::Mono { .. }
                | Node::Toned { .. }
                | Node::Stack { .. },
        ] if matches!(lead, Node::Status { .. } | Node::Icon { .. })
            || is_step_num(lead)
    )
}

fn ruled_row(node: &Node) -> bool {
    matches!(
        node,
        Node::Note { .. }
            | Node::RuleRow { .. }
            | Node::Server { .. }
            | Node::Setting { .. }
    )
}

fn key_event_name(ev: &KeyEvent) -> Option<String> {
    match &ev.key {
        Key::Text(s) => Some(s.to_lowercase()),
        Key::Enter => Some("enter".to_owned()),
        Key::Escape => Some("escape".to_owned()),
        Key::Tab => Some("tab".to_owned()),
        Key::Backspace => Some("backspace".to_owned()),
        Key::Delete => Some("delete".to_owned()),
        Key::Up => Some("up".to_owned()),
        Key::Down => Some("down".to_owned()),
        Key::Left => Some("left".to_owned()),
        Key::Right => Some("right".to_owned()),
        Key::Home => Some("home".to_owned()),
        Key::End => Some("end".to_owned()),
        Key::PageUp => Some("pageup".to_owned()),
        Key::PageDown => Some("pagedown".to_owned()),
        Key::Command(ch) => Some(ch.to_lowercase().to_string()),
        Key::Function(n) => Some(format!("f{n}")),
        _ => None,
    }
}
