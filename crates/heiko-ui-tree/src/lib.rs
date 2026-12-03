//! GPUI renderer for [`heiko_ui_plugin::tree::Node`] trees (ADR 0045, ADR 0055).

use std::rc::Rc;

use gpui::{
    AnyElement,
    App,
    IntoElement,
    ParentElement,
    SharedString,
    Styled,
    div,
    prelude::*,
    relative,
    rems,
};
use heiko_ui_kit::{
    assets::Icon,
    components::{
        BlockSize,
        ButtonKind,
        SquareStyle,
        State,
        button,
        empty,
        field,
        heading,
        icon,
        link,
        mono,
        printed_qr_code,
        qr_code,
        rule,
        section_header,
        stamp,
        text_link,
    },
    prose::{markdown, rich},
    theme::{self, Design as _, IconSize, Theme, Type, sp},
};
pub use heiko_ui_plugin::tree::{
    Act,
    BoardCard,
    BoardColumn,
    ButtonSize,
    FOLDED_ROWS,
    GapSize,
    GraphNode,
    ImageSpec,
    Ink,
    KeyValue,
    Kind,
    MAX_CHILDREN,
    MAX_DEPTH,
    MarkState,
    Node,
    Segment,
    SquareLook,
    StepState,
    Tab,
    TerminalSpec,
    TickLabel,
    TickerSpec,
    Tone,
    draft_key,
    open_key,
    tab_key,
};
use serde_json::{Map, Value};

fn button_kind(kind: Kind) -> ButtonKind {
    match kind {
        Kind::Primary | Kind::Hot => ButtonKind::Primary,
        Kind::Secondary => ButtonKind::Secondary,
        Kind::Danger => ButtonKind::Danger,
    }
}

fn block_size(size: ButtonSize) -> BlockSize {
    match size {
        ButtonSize::Small => BlockSize::Small,
        ButtonSize::Medium => BlockSize::Medium,
        ButtonSize::Large => BlockSize::Large,
    }
}

fn mark_state(state: MarkState) -> State {
    match state {
        MarkState::Working => State::Working,
        MarkState::Asks => State::Asks,
        MarkState::Failing => State::Failing,
        MarkState::Met => State::Met,
        MarkState::Limit => State::Limit,
        MarkState::Cap => State::Cap,
        MarkState::Idle => State::Idle,
    }
}

fn ink_tone(ink: Ink) -> Option<theme::Tone> {
    Some(match ink {
        Ink::Neutral => theme::Tone::Quiet,
        Ink::Good => theme::Tone::Good,
        Ink::Warn => theme::Tone::Warn,
        Ink::Bad => theme::Tone::Danger,
        Ink::Info => theme::Tone::Info,
        Ink::Teal | Ink::Cyan | Ink::Purple | Ink::Yellow | Ink::Bright => {
            return None;
        }
    })
}

fn ink_color(ink: Ink, t: &Theme) -> gpui::Hsla {
    match ink {
        Ink::Neutral => t.dim,
        Ink::Teal => t.roles.memory,
        Ink::Cyan => t.roles.agent,
        Ink::Purple => t.change,
        Ink::Yellow => t.roles.cost,
        Ink::Bright => t.bright,
        Ink::Good => t.tone(theme::Tone::Good),
        Ink::Warn => t.tone(theme::Tone::Warn),
        Ink::Bad => t.tone(theme::Tone::Danger),
        Ink::Info => t.tone(theme::Tone::Info),
    }
}

fn ink_outline(ink: Ink, t: &Theme) -> gpui::Hsla {
    ink_tone(ink).map_or_else(|| ink_color(ink, t), |tone| t.tone(tone))
}

/// The narrowest a board's column is, in pixels: a board too narrow for
/// all of them shows them as tabs.
const BOARD_COLUMN: f32 = 200.;

/// A board's card while it is dragged, drawn under the pointer: which
/// board and column it came from, and what it is called.
#[derive(Clone)]
struct DraggedCard {
    board: String,
    card: String,
    from: String,
    title: String,
    /// Its background, border and text.
    colors: (gpui::Hsla, gpui::Hsla, gpui::Hsla),
}

impl gpui::Render for DraggedCard {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let (bg, border, text) = self.colors;
        div()
            .w(gpui::px(BOARD_COLUMN))
            .px(sp(3.))
            .py(sp(2.5))
            .bg(bg)
            .border_2()
            .border_color(border)
            .text_color(text)
            .typeset(Type::SMALL)
            .truncate()
            .child(self.title.clone())
    }
}

/// The first text a card shows, to name it while it is dragged.
fn card_title(children: &[Node]) -> String {
    children
        .iter()
        .find_map(|node| match node {
            Node::Text { text }
            | Node::Rich { text }
            | Node::Mono { text }
            | Node::Heading { text, .. }
            | Node::Title { text, .. } => Some(text.clone()),
            Node::Row { children } | Node::Stack { children } => {
                Some(card_title(children)).filter(|title| !title.is_empty())
            }
            _ => None,
        })
        .unwrap_or_default()
}

/// A piece the interface draws with a view it keeps from one draw to
/// the next.
pub enum WidgetSpec {
    Terminal(TerminalSpec),
    Ticker(TickerSpec),
    Image(ImageSpec),
    Keys(KeysSpec),
}

/// Carries out a key an area took: its name, and whether it came from a
/// field inside the area.
pub type OnKey = Rc<dyn Fn(&str, bool, &mut App)>;

/// What an area that takes the keys is drawn from: its key, the keys it
/// takes and those its fields let through, its focus number, what is in
/// it, and what a key does.
pub struct KeysSpec {
    pub key: String,
    pub keys: Vec<String>,
    pub through: Vec<String>,
    pub focus: Option<u64>,
    pub children: Vec<AnyElement>,
    pub on_key: Option<OnKey>,
}

/// Draws a widget, kept by the interface from one draw to the next.
pub type Widgets<'a> = &'a dyn Fn(WidgetSpec, &mut App) -> AnyElement;

/// What an input is drawn from: the key of its draft, the draft, how it
/// looks, and what its Enter does.
pub struct InputSpec {
    pub key: String,
    pub draft: String,
    pub placeholder: String,
    pub multiline: bool,
    pub keep: bool,
    pub secret: bool,
    /// The focus number: a new one gives the input the keys.
    pub focus: Option<u64>,
    pub on_submit: Option<OnSubmit>,
}

/// Carries out an input's Enter with what it holds.
pub type OnSubmit = Rc<dyn Fn(String, &mut App)>;

/// Gives the editor of an input, kept by the interface: made from its
/// draft, and sending each edit back as the draft (ADR 0045).
pub type Inputs<'a> =
    &'a dyn Fn(
        InputSpec,
        &mut App,
    ) -> gpui::Entity<heiko_ui_kit::input::TextInput>;

/// Carries out what a click asks.
pub type OnAct = Rc<dyn Fn(Act, &mut App)>;

/// What the interface has of a fetched tree: given its key and the
/// action that asks for it, the parsed tree once there is one, and why it
/// failed when it did. The interface asks for it the first time.
pub type Fetches<'a> =
    &'a dyn Fn(
        &str,
        &Value,
        &mut App,
    ) -> Option<Result<std::sync::Arc<Node>, String>>;

/// What a tree is drawn with.
pub struct Draw<'a> {
    pub theme: &'a Theme,
    /// Names the tree's elements apart from other trees on screen.
    pub id: SharedString,
    /// What clicks do; without it buttons and links draw but do nothing.
    pub on_act: Option<OnAct>,
    /// The plugin's UI state, which sections and tabs read; without it
    /// each shows as it starts.
    pub ui: Option<&'a std::collections::BTreeMap<String, Value>>,
    /// What the tree's UI state keys start with: the plugin's own part,
    /// for a plugin that draws trees for several (heiko-luau-plugins).
    pub prefix: Option<String>,
    /// Where inputs' editors come from; without it inputs show their
    /// draft and take no keys.
    pub inputs: Option<Inputs<'a>>,
    /// Where widgets' views come from (terminals, tickers); without it a
    /// widget shows that it is drawn where one is kept.
    pub widgets: Option<Widgets<'a>>,
    /// Where fetched trees come from; without one a fetched tree shows
    /// that it is drawn where they are kept.
    pub fetches: Option<Fetches<'a>>,
    /// The width the tree is laid out in, in pixels.
    pub width: f32,
    /// The window's size, in pixels, where a modal lays its backdrop.
    pub window: (f32, f32),
}

impl<'a> Draw<'a> {
    pub fn new(theme: &'a Theme, id: impl Into<SharedString>) -> Self {
        Self {
            theme,
            id: id.into(),
            on_act: None,
            ui: None,
            prefix: None,
            inputs: None,
            widgets: None,
            fetches: None,
            width: 960.,
            window: (960., 720.),
        }
    }

    pub fn ui(
        mut self,
        ui: &'a std::collections::BTreeMap<String, Value>,
    ) -> Self {
        self.ui = Some(ui);
        self
    }

    pub fn on_act(mut self, on_act: OnAct) -> Self {
        self.on_act = Some(on_act);
        self
    }

    pub fn fetches(mut self, fetches: Fetches<'a>) -> Self {
        self.fetches = Some(fetches);
        self
    }

    pub fn window(mut self, window: (f32, f32)) -> Self {
        self.window = window;
        self
    }

    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    pub fn widgets(mut self, widgets: Widgets<'a>) -> Self {
        self.widgets = Some(widgets);
        self
    }

    pub fn inputs(mut self, inputs: Inputs<'a>) -> Self {
        self.inputs = Some(inputs);
        self
    }

    pub fn prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = Some(prefix.into());
        self
    }

    /// `key` of the tree's UI state, under its prefix.
    fn key(&self, key: String) -> String {
        match &self.prefix {
            Some(prefix) => format!("{prefix}/{key}"),
            None => key,
        }
    }

    /// Draws `node`.
    pub fn draw(&self, node: &Node, cx: &mut App) -> AnyElement {
        self.at(node, 0, &self.id, cx)
    }

    fn children(
        &self,
        nodes: &[Node],
        depth: usize,
        path: &str,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        let mut drawn = Vec::new();
        for (n, child) in nodes.iter().take(MAX_CHILDREN).enumerate() {
            drawn.push(self.at(child, depth + 1, &format!("{path}.{n}"), cx));
        }
        drawn
    }

    /// Pieces one under the other, as a stack draws them: a header that
    /// is not the first has room over it, so sections stand apart.
    fn stacked(
        &self,
        nodes: &[Node],
        depth: usize,
        path: &str,
        cx: &mut App,
    ) -> Vec<AnyElement> {
        self.children(nodes, depth, path, cx)
            .into_iter()
            .zip(nodes)
            .enumerate()
            .map(|(n, (drawn, node))| match node {
                Node::Header { .. } if n > 0 => {
                    div().pt(sp(4.)).child(drawn).into_any_element()
                }
                _ => drawn,
            })
            .collect()
    }

    /// A board: its columns side by side, each card draggable to another
    /// column, which carries out `action`; too narrow for them, its
    /// columns as tabs.
    fn board(
        &self,
        action: &str,
        columns: &[BoardColumn],
        depth: usize,
        path: &str,
        cx: &mut App,
    ) -> AnyElement {
        let t = self.theme;
        let columns = &columns[..columns.len().min(MAX_CHILDREN)];
        if self.width < BOARD_COLUMN * columns.len().max(1) as f32 {
            let tabs = Node::Tabs {
                id: format!("{path}:board"),
                tabs: columns
                    .iter()
                    .map(|column| Tab {
                        label: format!(
                            "{} {}",
                            column.title,
                            column.cards.len()
                        ),
                        children: column
                            .cards
                            .iter()
                            .map(|card| Node::Card {
                                children: card.children.clone(),
                            })
                            .collect(),
                    })
                    .collect(),
            };
            return self.piece(&tabs, depth, path, cx);
        }
        let drawn: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .map(|(c, column)| {
                let cards: Vec<AnyElement> = column
                    .cards
                    .iter()
                    .take(MAX_CHILDREN)
                    .enumerate()
                    .map(|(n, card)| {
                        let at = format!("{path}.{c}.{n}");
                        let dragged = DraggedCard {
                            board: path.to_owned(),
                            card: card.id.clone(),
                            from: column.id.clone(),
                            title: card_title(&card.children),
                            colors: (t.panel, t.border_strong, t.text),
                        };
                        div()
                            .id(SharedString::from(format!("{at}:card")))
                            .debug_selector(selector("board-card", &card.id))
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(sp(1.5))
                            .py(sp(2.5))
                            .border_b_1()
                            .border_color(t.hairline)
                            .overflow_hidden()
                            .children(self.children(
                                &card.children,
                                depth + 1,
                                &at,
                                cx,
                            ))
                            .when(self.on_act.is_some(), |card| {
                                card.cursor_grab().on_drag(
                                    dragged,
                                    |dragged, _, _, cx| {
                                        cx.new(|_| dragged.clone())
                                    },
                                )
                            })
                            .into_any_element()
                    })
                    .collect();
                let dropped = self.on_act.clone().map(|on_act| {
                    let (board, action, to) =
                        (path.to_owned(), action.to_owned(), column.id.clone());
                    move |dragged: &DraggedCard,
                          _: &mut gpui::Window,
                          cx: &mut App| {
                        if dragged.board != board || dragged.from == to {
                            return;
                        }
                        on_act(
                            Act::Plugin {
                                action: action.clone(),
                                args: serde_json::json!({
                                    "card": dragged.card,
                                    "from": dragged.from,
                                    "to": to,
                                }),
                            },
                            cx,
                        );
                    }
                });
                let accent = t.accent;
                div()
                    .id(SharedString::from(format!("{path}.{c}:column")))
                    .debug_selector(selector("board-column", &column.id))
                    .flex_1()
                    .min_w(gpui::px(BOARD_COLUMN))
                    .flex()
                    .flex_col()
                    .px(sp(2.))
                    // Seen only while a card is dragged over it.
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(sp(2.))
                            .py(sp(2.))
                            .border_b_2()
                            .border_color(t.rule)
                            .text_color(t.bright)
                            .child(
                                div()
                                    .typeset(Type::SMALL)
                                    .font_weight(
                                        heiko_ui_kit::theme::weight::STRONG,
                                    )
                                    .child(column.title.clone()),
                            )
                            .child(
                                div()
                                    .typeset(Type::MICRO)
                                    .text_color(t.dim)
                                    .child(column.cards.len().to_string()),
                            ),
                    )
                    .children(cards)
                    .drag_over::<DraggedCard>(move |style, _, _, _| {
                        style.border_color(accent)
                    })
                    .when_some(dropped, |column, dropped| {
                        column.on_drop(dropped)
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .w_full()
            .flex()
            .items_start()
            .gap(sp(4.))
            .children(drawn)
            .into_any_element()
    }

    /// A graph: its edges painted under its nodes, each node a square with
    /// its label, opening its page when it has one.
    fn graph(
        &self,
        height: f32,
        nodes: &[GraphNode],
        edges: &[(String, String)],
        path: &str,
    ) -> AnyElement {
        let t = self.theme;
        let spot = |id: &str| {
            nodes
                .iter()
                .find(|node| node.id == id)
                .map(|node| (node.x.clamp(0., 1.), node.y.clamp(0., 1.)))
        };
        let lines: Vec<((f32, f32), (f32, f32))> = edges
            .iter()
            .take(MAX_CHILDREN)
            .filter_map(|(from, to)| Some((spot(from)?, spot(to)?)))
            .collect();
        let edge = t.border_strong;
        let painted = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let at = |(x, y): (f32, f32)| {
                    gpui::point(
                        bounds.left() + bounds.size.width * x,
                        bounds.top() + bounds.size.height * y,
                    )
                };
                for (from, to) in &lines {
                    let mut line = gpui::PathBuilder::stroke(gpui::px(1.5));
                    line.move_to(at(*from));
                    line.line_to(at(*to));
                    if let Ok(line) = line.build() {
                        window.paint_path(line, edge);
                    }
                }
            },
        )
        .absolute()
        .size_full();
        let drawn =
            nodes
                .iter()
                .take(MAX_CHILDREN)
                .enumerate()
                .map(|(n, node)| {
                    let (size, color) = if node.focus {
                        (18., t.accent)
                    } else {
                        let color = match node.tone {
                            Tone::Neutral => t.slate,
                            tone => t.tone(tone.into()),
                        };
                        (12., color)
                    };
                    div()
                        .id(SharedString::from(format!("{path}:node{n}")))
                        .absolute()
                        .left(relative(node.x.clamp(0., 1.)))
                        .top(relative(node.y.clamp(0., 1.)))
                        .w(rems(7.5))
                        .ml(sp(-15.))
                        .mt(rems((-size / 2.) / 16.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(
                            div()
                                .size(rems(size / 16.))
                                .bg(color)
                                .border_2()
                                .border_color(t.panel),
                        )
                        .children(node.label.clone().map(|label| {
                            div()
                                .mt(sp(1.))
                                .max_w(rems(7.5))
                                .truncate()
                                .typeset(Type::MICRO)
                                .text_color(t.muted)
                                .child(label)
                        }))
                        .when_some(
                            node.to
                                .clone()
                                .and_then(|to| self.click(Act::Navigate(to))),
                            |node, click| node.cursor_pointer().on_click(click),
                        )
                });
        div()
            .relative()
            .h(rems(height.clamp(4., 40.)))
            .w_full()
            .child(painted)
            .children(drawn)
            .into_any_element()
    }

    /// A clickable element's handler, when clicks do something.
    fn click(
        &self,
        act: Act,
    ) -> Option<impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static>
    {
        let on_act = self.on_act.clone()?;
        Some(
            move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut App| {
                on_act(act.clone(), cx)
            },
        )
    }

    fn at(
        &self,
        node: &Node,
        depth: usize,
        path: &str,
        cx: &mut App,
    ) -> AnyElement {
        let drawn = self.piece(node, depth, path, cx);
        // Pieces that size to their content keep it in a column or a
        // table's cell, which would stretch them across.
        match node {
            Node::Icon { .. }
            | Node::Badge { .. }
            | Node::Pill { .. }
            | Node::Button { wide: false, .. }
            | Node::Link { .. }
            | Node::Mark { .. }
            | Node::Stamp { .. }
            | Node::Square { .. } => {
                div().flex().child(drawn).into_any_element()
            }
            _ => drawn,
        }
    }

    fn piece(
        &self,
        node: &Node,
        depth: usize,
        path: &str,
        cx: &mut App,
    ) -> AnyElement {
        let t = self.theme;
        if depth > MAX_DEPTH {
            return invalid("the view nests too deep", t);
        }
        match node {
            Node::Text { text } => div()
                .typeset(Type::SMALL)
                .text_color(t.text_soft)
                .child(text.clone())
                .into_any_element(),
            Node::Rich { text } => div()
                .typeset(Type::SMALL)
                .child(rich(text, t.text_soft, t))
                .into_any_element(),
            Node::Mono { text } => {
                mono(text.clone(), Type::CAPTION, t.text_soft)
                    .into_any_element()
            }
            Node::Heading { text, tone } => heading(text, t)
                .text_color(ink_color(*tone, t))
                .into_any_element(),
            Node::Header {
                title,
                meta,
                actions,
            } => {
                let actions = self.children(actions, depth, path, cx);
                section_header(
                    title.clone(),
                    meta.clone().map(SharedString::from),
                    t,
                )
                .when(!actions.is_empty(), |head| {
                    head.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .max_w_full()
                            .gap_x(sp(3.))
                            .gap_y(sp(1.5))
                            .children(actions),
                    )
                })
                .into_any_element()
            }
            Node::Markdown { text } => div()
                .typeset(Type::SMALL)
                .child(markdown(path, text, t.text_soft, t))
                .into_any_element(),
            Node::Icon { name, tone } => match Icon::named(name) {
                Some(glyph) => {
                    let color = match tone {
                        Tone::Neutral => t.muted,
                        tone => t.tone((*tone).into()),
                    };
                    icon(glyph, IconSize::COMPACT, color).into_any_element()
                }
                None => invalid(&format!("no icon `{name}`"), t),
            },
            Node::Badge { text, tone } => {
                stamp(text.clone(), (*tone).into(), t).into_any_element()
            }
            Node::Pill { text, tone } => {
                let color = match tone {
                    Tone::Neutral => t.text_soft,
                    tone => t.tone((*tone).into()),
                };
                mono(text.clone(), Type::CAPTION, color)
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .into_any_element()
            }
            Node::Status { text, detail, tone } => div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .child(match tone {
                    Tone::Good => status_state(State::Met, t),
                    Tone::Warn => status_state(State::Asks, t),
                    Tone::Bad => status_state(State::Failing, t),
                    Tone::Neutral => status_state(State::Idle, t),
                    // Nothing to act on: a flat square in the tone.
                    Tone::Info => div()
                        .size(sp(2.))
                        .flex_shrink_0()
                        .bg(t.tone((*tone).into()))
                        .into_any_element(),
                })
                .child(
                    div()
                        .typeset(Type::SMALL)
                        .text_color(t.text)
                        .child(text.clone()),
                )
                .when_some(detail.clone(), |row, detail| {
                    row.child(mono(detail, Type::CAPTION, t.dim))
                })
                .into_any_element(),
            Node::Rows { rows } => div()
                .flex()
                .flex_col()
                .gap(sp(1.))
                .children(rows.iter().take(MAX_CHILDREN).map(|row| {
                    div()
                        .flex()
                        .gap(sp(3.))
                        .child(
                            mono(row.key.clone(), Type::CAPTION, t.dim)
                                .w(rems(8.))
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .typeset(Type::SMALL)
                                .text_color(t.text_soft)
                                .child(row.value.clone()),
                        )
                }))
                .into_any_element(),
            Node::Title {
                text,
                subtitle,
                tone,
            } => match subtitle {
                Some(subtitle) => heiko_ui_kit::components::screen_title(
                    text.clone(),
                    subtitle.clone(),
                    t,
                )
                .into_any_element(),
                None => {
                    heiko_ui_kit::components::title(text.clone(), Type::TITLE)
                        .text_color(if *tone == Ink::default() {
                            t.text
                        } else {
                            ink_color(*tone, t)
                        })
                        .into_any_element()
                }
            },
            Node::Table { head, rows, widths } => {
                heiko_ui_kit::components::weighted_table(
                    &[],
                    widths,
                    head.iter()
                        .map(|cell| cell.clone().into_any_element())
                        .collect(),
                    rows.iter()
                        .take(MAX_CHILDREN)
                        .enumerate()
                        .map(|(n, row)| {
                            self.children(
                                row,
                                depth,
                                &format!("{path}.{n}"),
                                cx,
                            )
                        })
                        .collect(),
                    t,
                )
                .into_any_element()
            }
            Node::List { items } => div()
                .flex()
                .flex_col()
                .gap(sp(1.))
                .children(
                    self.children(items, depth, path, cx).into_iter().map(
                        |item| {
                            div()
                                .flex()
                                .gap(sp(2.))
                                .child(div().text_color(t.dim).child("•"))
                                .child(
                                    div().flex_1().min_w(rems(0.)).child(item),
                                )
                        },
                    ),
                )
                .into_any_element(),
            Node::Progress { share, label } => {
                let share = share.clamp(0., 1.);
                let lit = (share * PROGRESS_TICKS as f64).round() as usize;
                // Any share above none lights a tick.
                let lit = if share > 0. { lit.max(1) } else { 0 };
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(1.))
                    .when_some(label.clone(), |column, label| {
                        column.child(mono(label, Type::CAPTION, t.dim))
                    })
                    .child(heiko_ui_kit::components::ticks(
                        lit,
                        PROGRESS_TICKS,
                        t.accent,
                        t,
                    ))
                    .into_any_element()
            }
            Node::Code {
                lang,
                text,
                first_line,
            } => heiko_ui_kit::components::numbered_code_block(
                lang.as_deref(),
                text,
                *first_line,
                t,
            )
            .into_any_element(),
            Node::Toned { text, tone, mono } => {
                let color = match tone {
                    Tone::Neutral => t.dim,
                    tone => t.tone((*tone).into()),
                };
                let line = div().typeset(if *mono {
                    Type::CAPTION.mono()
                } else {
                    Type::SMALL
                });
                line.text_color(color)
                    .child(text.clone())
                    .into_any_element()
            }
            Node::Stack { children } => div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .children(self.stacked(children, depth, path, cx))
                .into_any_element(),
            Node::Row { children } => {
                let mut drawn = self.children(children, depth, path, cx);
                let row = div()
                    .w_full()
                    .min_w(rems(0.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(sp(2.));
                let leading_square =
                    matches!(children.first(), Some(Node::Square { .. }));
                let leading_glyph = leading_square
                    || matches!(children.first(), Some(Node::Kanji { .. }));
                if !leading_glyph || drawn.len() < 2 {
                    return row.children(drawn).into_any_element();
                }
                // The leading glyph/square keeps its width; the rest takes
                // what is left, and wraps there, never under it.
                let lead = drawn.remove(0);
                let rest = div().flex_1().min_w(rems(0.));
                let rest = if drawn.len() == 1 {
                    rest.children(drawn)
                } else {
                    rest.child(row.children(drawn))
                };
                let rest = if leading_square {
                    heiko_ui_kit::probe::attach(
                        rest,
                        format!("{path}:row-rest"),
                        "row-rest",
                        "",
                    )
                } else {
                    rest
                };
                div()
                    .w_full()
                    .min_w(rems(0.))
                    .flex()
                    .when(leading_square, |d| d.items_start())
                    .when(!leading_square, |d| d.items_center())
                    .gap(if leading_square { sp(2.) } else { sp(3.) })
                    .child(lead)
                    .child(rest)
                    .into_any_element()
            }
            Node::Line { children } => {
                let mut drawn = self.children(children, depth, path, cx);
                let last = drawn.pop();
                div()
                    .flex()
                    .items_center()
                    .gap(sp(3.))
                    .children(
                        drawn
                            .into_iter()
                            .map(|piece| div().flex_shrink_0().child(piece)),
                    )
                    .children(last.map(|piece| {
                        div().flex_1().min_w(rems(0.)).truncate().child(piece)
                    }))
                    .into_any_element()
            }
            Node::Scroll { height, children } => div()
                .id(SharedString::from(format!("{path}:scroll")))
                .flex()
                .flex_col()
                .gap(sp(2.))
                .max_h(rems(height.unwrap_or(24.).clamp(2., 80.)))
                .overflow_y_scroll()
                .children(self.stacked(children, depth, path, cx))
                .into_any_element(),
            Node::Rule => rule(t).into_any_element(),
            Node::Gap { size } => div()
                .flex_shrink_0()
                .h(sp(match size {
                    GapSize::Small => 2.,
                    GapSize::Medium => 4.,
                    GapSize::Large => 8.,
                }))
                .into_any_element(),
            Node::Card { children } => heiko_ui_kit::components::card(t)
                .gap(sp(2.))
                .py(sp(3.))
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
            Node::Band { children } => heiko_ui_kit::components::band(t)
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
            Node::Rail { children } => heiko_ui_kit::components::rail(
                self.children(children, depth, path, cx),
                t,
            )
            .into_any_element(),
            Node::Switch {
                label,
                detail,
                on,
                action,
                args,
            } => div()
                .id(SharedString::from(format!("{path}:switch")))
                .debug_selector(selector("switch", label))
                .flex()
                .items_center()
                .gap(sp(4.))
                .child(
                    div()
                        .flex_1()
                        .min_w(rems(0.))
                        .flex()
                        .flex_col()
                        .gap(sp(0.75))
                        .child(label.clone())
                        .when_some(detail.clone(), |column, detail| {
                            column.child(heiko_ui_kit::components::text(
                                detail,
                                Type::CAPTION,
                                t.muted,
                            ))
                        }),
                )
                .child(heiko_ui_kit::components::switch(*on, t))
                .when_some(
                    self.click(Act::Plugin {
                        action: action.clone(),
                        args: args.clone(),
                    }),
                    |row, click| row.cursor_pointer().on_click(click),
                )
                .into_any_element(),
            Node::Section {
                id,
                title,
                open,
                small,
                lead,
                children,
            } => {
                let key = self.key(open_key(id));
                let open = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_bool)
                    .unwrap_or(*open);
                // One wording opens and folds everything (ADR 0073).
                let turn: &'static str = if open { "fold" } else { "open" };
                let head = if *small {
                    div()
                        .w_full()
                        .min_w(rems(0.))
                        .flex()
                        .items_center()
                        .gap(sp(3.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(open, |head| {
                            head.pb(sp(1.5))
                                .border_b_1()
                                .border_color(t.hairline)
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(rems(0.))
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(sp(3.))
                                .children(self.children(
                                    lead,
                                    depth,
                                    &format!("{path}:lead"),
                                    cx,
                                ))
                                .when(!title.is_empty(), |row| {
                                    row.child(
                                        heiko_ui_kit::components::mono(
                                            title.clone(),
                                            heiko_ui_kit::theme::Type::SMALL,
                                            t.dim,
                                        )
                                        .flex_1()
                                        .min_w(rems(0.))
                                        .truncate(),
                                    )
                                }),
                        )
                        .child(heiko_ui_kit::components::link_action(turn, t))
                } else {
                    section_header(title.clone(), Some(turn.into()), t)
                };
                let head = head
                    .id(SharedString::from(format!("{path}:section")))
                    .debug_selector(selector("section", title))
                    .cursor_pointer()
                    .when_some(
                        self.click(Act::Ui {
                            key,
                            value: Some(Value::Bool(!open)),
                        }),
                        |head, click| head.on_click(click),
                    );
                div()
                    .w_full()
                    .min_w(rems(0.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(3.))
                    .child(head)
                    .when(open, |column| {
                        column.children(self.stacked(children, depth, path, cx))
                    })
                    .into_any_element()
            }
            Node::Tabs { id, tabs } => {
                let key = self.key(tab_key(id));
                let chosen = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_u64)
                    .map_or(0, |n| n as usize)
                    .min(tabs.len().saturating_sub(1));
                let bar = div().flex().flex_wrap().gap(sp(5.)).children(
                    tabs.iter().take(MAX_CHILDREN).enumerate().map(
                        |(n, tab)| {
                            let on = n == chosen;
                            div()
                                .id(SharedString::from(format!(
                                    "{path}:tab{n}"
                                )))
                                .debug_selector(selector("tab", &tab.label))
                                .pb(sp(1.))
                                .border_b_2()
                                .border_color(if on {
                                    t.rule
                                } else {
                                    gpui::transparent_black()
                                })
                                .cursor_pointer()
                                .typeset(Type::SMALL)
                                .text_color(if on { t.bright } else { t.dim })
                                .child(tab.label.clone())
                                .when_some(
                                    self.click(Act::Ui {
                                        key: key.clone(),
                                        value: Some(Value::from(n)),
                                    }),
                                    |tab, click| tab.on_click(click),
                                )
                        },
                    ),
                );
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(3.))
                    .child(bar)
                    .children(tabs.get(chosen).map(|tab| {
                        div().flex().flex_col().gap(sp(2.)).children(
                            self.stacked(
                                &tab.children,
                                depth,
                                &format!("{path}:{chosen}"),
                                cx,
                            ),
                        )
                    }))
                    .into_any_element()
            }
            Node::Input {
                id,
                placeholder,
                multiline,
                submit,
                keep,
                secret,
                focus,
            } => {
                let key = self.key(draft_key(id));
                let draft = if *secret {
                    String::new()
                } else {
                    self.ui
                        .and_then(|ui| ui.get(&key))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let Some(inputs) = self.inputs else {
                    return field_text(&draft, t);
                };
                let on_submit = match (submit, &self.on_act) {
                    (Some(action), Some(on_act)) => {
                        let (action, on_act) = (action.clone(), on_act.clone());
                        Some(Rc::new(move |text: String, cx: &mut App| {
                            on_act(
                                Act::Plugin {
                                    action: action.clone(),
                                    args: serde_json::json!({ "text": text }),
                                },
                                cx,
                            )
                        }) as OnSubmit)
                    }
                    _ => None,
                };
                let input = inputs(
                    InputSpec {
                        key,
                        draft,
                        placeholder: placeholder.clone().unwrap_or_default(),
                        multiline: *multiline,
                        keep: *keep,
                        secret: *secret,
                        focus: *focus,
                        on_submit,
                    },
                    cx,
                );
                // It takes the room a row gives it, and never less than
                // a few words.
                div()
                    .flex_1()
                    .min_w(rems(12.))
                    .child(field(&input, false, t))
                    .into_any_element()
            }
            Node::Image {
                key,
                mime,
                fetch,
                height,
            } => match self.widgets {
                Some(widgets) => widgets(
                    WidgetSpec::Image(ImageSpec {
                        key: key.clone(),
                        mime: mime.clone(),
                        fetch: fetch.clone(),
                        height: *height,
                    }),
                    cx,
                ),
                None => {
                    invalid("an image, drawn where the interface keeps one", t)
                }
            },
            Node::Qr { text, size, offset } => {
                let code = if *offset {
                    printed_qr_code(text, *size, t)
                } else {
                    qr_code(text, *size)
                };
                code.map_or_else(
                    || invalid("text too long for a QR code", t),
                    IntoElement::into_any_element,
                )
            }
            Node::Fetched { key, fetch } => match self.fetches {
                Some(fetches) => match fetches(key, fetch, cx) {
                    Some(Ok(tree)) => {
                        self.at(&tree, depth + 1, &format!("{path}.0"), cx)
                    }
                    Some(Err(why)) => invalid(&why, t),
                    None => div()
                        .typeset(Type::SMALL)
                        .text_color(t.dim)
                        .child("Drawing…")
                        .into_any_element(),
                },
                None => invalid("a fetched tree, drawn where one is kept", t),
            },
            Node::Diff { text, path } => heiko_ui_kit::diff::numbered(
                &heiko_ui_kit::diff::parse(text),
                Some(&heiko_ui_kit::diff::line_numbers(text)),
                path.as_deref()
                    .and_then(heiko_ui_kit::syntax::Lang::of_path),
                t,
            )
            .into_any_element(),
            Node::Marked { text, spans } => {
                let marked: Vec<std::ops::Range<usize>> = spans
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|(from, to)| {
                        from.saturating_sub(1) as usize..*to as usize
                    })
                    .collect();
                heiko_ui_kit::components::marked_line(text, &marked, t)
                    .into_any_element()
            }
            Node::Terminal {
                id,
                text,
                cols,
                rows,
                live,
                fold,
            } => match self.widgets {
                Some(widgets) => {
                    // Folded, it shows a few rows; the person opens it.
                    let key = self.key(format!("{id}.expanded"));
                    let expanded = self
                        .ui
                        .and_then(|ui| ui.get(&key))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let screen = widgets(
                        WidgetSpec::Terminal(TerminalSpec {
                            key: self.key(format!("{id}.terminal")),
                            bytes: text.as_bytes().to_vec(),
                            cols: (*cols).clamp(10, 400),
                            rows: (*rows).clamp(2, 200),
                            live: *live,
                            shown: (*fold && !expanded).then_some(FOLDED_ROWS),
                        }),
                        cx,
                    );
                    if !*fold {
                        return screen;
                    }
                    let toggle = link(
                        if expanded { "show less" } else { "show all" },
                        t,
                    )
                    .id(SharedString::from(format!("{path}:expand")))
                    .debug_selector(selector(
                        "button",
                        if expanded { "show less" } else { "show all" },
                    ))
                    .when_some(
                        self.click(Act::Ui {
                            key,
                            value: Some(Value::Bool(!expanded)),
                        }),
                        |toggle, click| toggle.on_click(click),
                    );
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(1.))
                        .child(screen)
                        .child(div().flex().justify_end().child(toggle))
                        .into_any_element()
                }
                None => invalid(
                    "a terminal, drawn where the interface keeps one",
                    t,
                ),
            },
            Node::Ticker { id, since, until } => match self.widgets {
                Some(widgets) => widgets(
                    WidgetSpec::Ticker(TickerSpec {
                        key: self.key(format!("{id}.ticker")),
                        count: heiko_ui_kit::ticker::Count::Since {
                            since: *since,
                            until: *until,
                        },
                    }),
                    cx,
                ),
                // Without a clock, what it read when it stopped, if it did.
                None => mono(
                    until.map_or_else(String::new, |until| {
                        heiko_ui_kit::ticker::reading(*since, until)
                    }),
                    Type::CAPTION,
                    t.text_soft,
                )
                .into_any_element(),
            },
            Node::Due { id, at } => match self.widgets {
                Some(widgets) => widgets(
                    WidgetSpec::Ticker(TickerSpec {
                        key: self.key(format!("{id}.due")),
                        count: heiko_ui_kit::ticker::Count::Due { at: *at },
                    }),
                    cx,
                ),
                None => invalid(
                    "a countdown, drawn where the interface keeps one",
                    t,
                ),
            },
            Node::Ago { id, at } => match self.widgets {
                Some(widgets) => widgets(
                    WidgetSpec::Ticker(TickerSpec {
                        key: self.key(format!("{id}.ago")),
                        count: heiko_ui_kit::ticker::Count::Ago { at: *at },
                    }),
                    cx,
                ),
                None => invalid(
                    "a time ago, drawn where the interface keeps one",
                    t,
                ),
            },
            Node::Spacer => div().flex_1().into_any_element(),
            Node::Graph {
                height,
                nodes,
                edges,
            } => self.graph(*height, nodes, edges, path),
            Node::Board { action, columns } => {
                self.board(action, columns, depth, path, cx)
            }
            Node::Modal {
                title,
                children,
                dismiss,
            } => {
                const WIDE: f32 = 440.;
                let dismissed = self.on_act.clone().zip(dismiss.clone()).map(
                    |(on_act, action)| {
                        move |_: &gpui::MouseDownEvent,
                              _: &mut gpui::Window,
                              cx: &mut App| {
                            on_act(
                                Act::Plugin {
                                    action: action.clone(),
                                    args: Value::Null,
                                },
                                cx,
                            )
                        }
                    },
                );
                let panel = div()
                    .id(SharedString::from(format!("{path}:modal")))
                    .mt(gpui::px(72.))
                    .w(gpui::px(WIDE))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(3.))
                    .p(sp(5.))
                    .bg(t.panel)
                    .border_2()
                    .border_color(t.border_strong)
                    // A click on it stays in it.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .child(
                        div()
                            .typeset(Type::SECTION.sized(17.))
                            .text_color(t.bright)
                            .child(title.clone()),
                    )
                    .children(self.children(children, depth, path, cx));
                // The backdrop: the window's width, and taller than any
                // window; what is under it takes no clicks.
                let backdrop = div()
                    .id(SharedString::from(format!("{path}:backdrop")))
                    .w(gpui::px(self.window.0))
                    .h(gpui::px(self.window.1))
                    .px(sp(2.))
                    .flex()
                    .justify_center()
                    .items_start()
                    .bg(t.scrim)
                    .occlude()
                    .when_some(dismissed, |backdrop, dismissed| {
                        backdrop
                            .on_mouse_down(gpui::MouseButton::Left, dismissed)
                    })
                    .child(panel);
                gpui::deferred(
                    gpui::anchored()
                        .position_mode(gpui::AnchoredPositionMode::Window)
                        .position(gpui::point(gpui::px(0.), gpui::px(0.)))
                        .child(backdrop),
                )
                .with_priority(2)
                .into_any_element()
            }
            Node::Keys {
                id,
                keys,
                through,
                action,
                focus,
                children,
            } => {
                let children = self.children(children, depth, path, cx);
                let Some(widgets) = self.widgets else {
                    return div()
                        .flex()
                        .flex_col()
                        .children(children)
                        .into_any_element();
                };
                let on_key = self.on_act.clone().map(|on_act| {
                    let action = action.clone();
                    Rc::new(move |key: &str, field: bool, cx: &mut App| {
                        on_act(
                            Act::Plugin {
                                action: action.clone(),
                                args: serde_json::json!({ "key": key, "field": field }),
                            },
                            cx,
                        )
                    }) as OnKey
                });
                widgets(
                    WidgetSpec::Keys(KeysSpec {
                        key: self.key(format!("{id}.keys")),
                        keys: keys.clone(),
                        through: through.clone(),
                        focus: *focus,
                        children,
                        on_key,
                    }),
                    cx,
                )
            }
            Node::Empty { text } => empty(text.clone(), t).into_any_element(),
            Node::Button {
                label,
                icon: Some(glyph),
                action,
                args,
                ..
            } if label.is_empty() => {
                let Some(glyph) = Icon::named(glyph) else {
                    return invalid(&format!("no icon `{glyph}`"), t);
                };
                div()
                    .id(SharedString::from(format!("{path}:button")))
                    .debug_selector(selector(
                        "button",
                        &format!("{glyph:?}").to_lowercase(),
                    ))
                    .size(rems(1.25))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .hover(|style| style.bg(t.raised))
                    .child(icon(glyph, IconSize::SMALL, t.dim))
                    .when_some(
                        self.click(Act::Plugin {
                            action: action.clone(),
                            args: args.clone(),
                        }),
                        |square, click| square.cursor_pointer().on_click(click),
                    )
                    .into_any_element()
            }
            Node::Button {
                label,
                action,
                args,
                kind,
                size,
                wide,
                detail,
                ..
            } => match self.click(Act::Plugin {
                action: action.clone(),
                args: args.clone(),
            }) {
                Some(click) => {
                    let drawn = match kind {
                        Kind::Primary if *wide => {
                            heiko_ui_kit::components::wide_block(
                                label.clone(),
                                detail.clone().map(SharedString::from),
                                block_size(*size),
                                t,
                            )
                        }
                        Kind::Primary => {
                            heiko_ui_kit::components::primary_block(
                                label.clone(),
                                block_size(*size),
                                t,
                            )
                        }
                        Kind::Hot => heiko_ui_kit::components::hot_action(
                            label.clone(),
                            t,
                        )
                        .typeset(Type::SMALL),
                        Kind::Secondary | Kind::Danger => {
                            button(label.clone(), button_kind(*kind), t)
                        }
                    };
                    // A wide one that is a word takes the row's width,
                    // the word at its left.
                    let drawn = if *wide && *kind != Kind::Primary {
                        div()
                            .w_full()
                            .flex()
                            .justify_start()
                            .cursor_pointer()
                            .child(drawn)
                    } else {
                        drawn
                    };
                    drawn
                        .id(SharedString::from(format!("{path}:button")))
                        .debug_selector(selector("button", label))
                        .on_click(click)
                        .into_any_element()
                }
                None => div()
                    .typeset(Type::SMALL)
                    .text_color(t.dim)
                    .child(label.clone())
                    .into_any_element(),
            },
            Node::Segments {
                choices,
                picked,
                action,
                args,
            } => div()
                .flex()
                .flex_wrap()
                .gap(sp(2.))
                .children(choices.iter().take(MAX_CHILDREN).enumerate().map(
                    |(n, choice)| {
                        // What the click sends: the piece's `args`, and
                        // the choice's value.
                        let mut sent = match args {
                            Value::Object(args) => args.clone(),
                            _ => Map::new(),
                        };
                        sent.insert("value".to_owned(), choice.value.clone());
                        heiko_ui_kit::components::segment(
                            choice.label.clone(),
                            !picked.is_null() && *picked == choice.value,
                            t,
                        )
                        .id(SharedString::from(format!("{path}:segment{n}")))
                        .debug_selector(selector("segment", &choice.label))
                        .when_some(
                            self.click(Act::Plugin {
                                action: action.clone(),
                                args: Value::Object(sent),
                            }),
                            |segment, click| segment.on_click(click),
                        )
                    },
                ))
                .into_any_element(),
            Node::Link { label, to } => {
                match self.click(Act::Navigate(to.clone())) {
                    Some(click) => text_link(label.clone(), Type::SMALL, t)
                        .id(SharedString::from(format!("{path}:link")))
                        .debug_selector(selector("link", label))
                        .on_click(click)
                        .into_any_element(),
                    None => div()
                        .typeset(Type::SMALL)
                        .text_color(t.text)
                        .child(label.clone())
                        .into_any_element(),
                }
            }
            Node::Toggle { .. } | Node::Choice { .. } | Node::Field { .. } => {
                invalid("a setting, drawn on a settings page only", t)
            }
            Node::Ticks {
                lit,
                total,
                tone,
                marked,
                labels,
            } => {
                let total = (*total as usize).clamp(1, MAX_TICKS);
                let marked: Vec<usize> =
                    marked.iter().map(|at| *at as usize).collect();
                let labels: Vec<(usize, SharedString)> = labels
                    .iter()
                    .take(MAX_TICKS)
                    .map(|label| (label.at as usize, label.text.clone().into()))
                    .collect();
                // It takes the room a row gives it, and never less than
                // its ticks need.
                div()
                    .flex_1()
                    .min_w(rems(6.))
                    .child(heiko_ui_kit::components::labelled_ticks(
                        (*lit as usize).min(total),
                        total,
                        ink_color(*tone, t),
                        &marked,
                        &labels,
                        t,
                    ))
                    .into_any_element()
            }
            Node::Pips { tones } => div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .gap(rems(0.1875))
                .children(tones.iter().take(MAX_TICKS).map(|tone| {
                    div().size(rems(0.5625)).bg(match tone {
                        Ink::Neutral => t.hairline,
                        tone => ink_color(*tone, t),
                    })
                }))
                .into_any_element(),
            Node::Mark { state, count } => match count {
                Some(count) => heiko_ui_kit::components::counted_mark(
                    *count as usize,
                    mark_state(*state),
                    t,
                )
                .into_any_element(),
                None => heiko_ui_kit::components::mark(mark_state(*state), t)
                    .into_any_element(),
            },
            Node::Stamp { label, tone } => heiko_ui_kit::components::stamp_in(
                label.clone(),
                ink_outline(*tone, t),
                t,
            )
            .into_any_element(),
            Node::Square {
                label,
                style,
                tone,
                action,
                args,
            } => {
                let color = match tone {
                    Ink::Neutral => t.slate,
                    tone => ink_color(*tone, t),
                };
                let square = heiko_ui_kit::components::square(
                    label.clone(),
                    match style {
                        SquareLook::Quiet => SquareStyle::Quiet,
                        SquareLook::Outlined => SquareStyle::Outlined(color),
                        SquareLook::Filled => SquareStyle::Filled(color),
                    },
                    t,
                );
                let click = action.clone().and_then(|action| {
                    self.click(Act::Plugin {
                        action,
                        args: args.clone(),
                    })
                });
                let sq = match click {
                    Some(click) => square
                        .id(SharedString::from(format!("{path}:square")))
                        .debug_selector(selector("square", label))
                        .cursor_pointer()
                        .on_click(click)
                        .into_any_element(),
                    None => square.into_any_element(),
                };
                heiko_ui_kit::probe::attach(
                    div().flex_shrink_0().child(sq),
                    format!("square:{label}"),
                    "square",
                    label.clone(),
                )
                .into_any_element()
            }
            Node::Step {
                label,
                tool,
                kind,
                subject,
                receipt,
                state,
            } => {
                use heiko_ui_kit::{
                    components::{mono, sub_step_square},
                    theme::weight,
                };
                let style = match state {
                    StepState::Done | StepState::Stopped => SquareStyle::Quiet,
                    StepState::Running => SquareStyle::Outlined(t.green),
                    StepState::Failed => SquareStyle::Filled(t.red),
                    StepState::Waits => SquareStyle::Outlined(t.roles.live),
                };
                let verb = match (state, kind) {
                    (StepState::Failed, _) => t.red,
                    (_, Some(kind)) => t.roles.kind(*kind),
                    (_, None) => t.text,
                };
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(sp(3.))
                    .min_h(rems(1.75))
                    .child(sub_step_square(label.clone(), style, t))
                    .child(
                        mono(tool.clone(), Type::SMALL, verb)
                            .flex_shrink_0()
                            .min_w(rems(6.))
                            .font_weight(weight::EMPHASIS),
                    )
                    .child(
                        mono(subject.clone(), Type::SMALL, t.text_soft)
                            .flex_1()
                            .min_w(rems(0.))
                            .truncate(),
                    )
                    .when(!receipt.is_empty(), |row| {
                        row.child(
                            mono(receipt.clone(), Type::SMALL, t.dim)
                                .flex_shrink_0(),
                        )
                    })
                    .into_any_element()
            }
            Node::Slip {
                text,
                tone,
                dashed,
                to,
            } => {
                let slip = heiko_ui_kit::components::slip_in(
                    text.clone(),
                    ink_outline(*tone, t),
                    *dashed,
                    t,
                );
                let click =
                    to.clone().and_then(|to| self.click(Act::Navigate(to)));
                match click {
                    // In a row, so only the slip takes the click.
                    Some(click) => div()
                        .flex()
                        .child(
                            slip.id(SharedString::from(format!("{path}:slip")))
                                .debug_selector(selector("slip", text))
                                .cursor_pointer()
                                .on_click(click),
                        )
                        .into_any_element(),
                    None => slip.into_any_element(),
                }
            }
            Node::Figure { text } => {
                heiko_ui_kit::components::big_figure(text.clone(), t)
                    .into_any_element()
            }
            Node::Kanji { text, tone } => div()
                .flex_shrink_0()
                .typeset(Type::FIGURE.sized(46.))
                .text_color(match tone {
                    Ink::Neutral => t.bright,
                    tone => ink_color(*tone, t),
                })
                .child(text.clone())
                .into_any_element(),
            Node::Invalid { why } => invalid(why, t),
        }
    }
}

/// How many ticks a [`Node::Progress`] is drawn with, and the most a
/// [`Node::Ticks`] may have.
const PROGRESS_TICKS: usize = 20;
const MAX_TICKS: usize = 60;

/// A state's mark, as the piece before a status's line.
fn status_state(state: State, t: &Theme) -> AnyElement {
    heiko_ui_kit::components::mark(state, t).into_any_element()
}

/// An input drawn without an editor: its draft, as text.
fn field_text(draft: &str, t: &Theme) -> AnyElement {
    div()
        .px(sp(3.))
        .py(sp(2.))
        .border_1()
        .border_color(t.border)
        .typeset(Type::SMALL)
        .text_color(t.text_soft)
        .child(draft.to_owned())
        .into_any_element()
}

/// A clickable piece's name for tests (`debug_bounds`): its kind and
/// what it says, `button:Save`, `link:Memory`, `switch:Compact idle
/// chats`, `section:Details`, `tab:Rules`, `square:1`, `slip:a note`,
/// `segment:Weekly`.
fn selector(kind: &str, label: &str) -> impl Fn() -> String + 'static {
    let name = format!("{kind}:{label}");
    move || name.clone()
}

/// What a piece that does not draw shows instead.
fn invalid(why: &str, t: &Theme) -> AnyElement {
    div()
        .px(sp(2.))
        .py(sp(1.))
        .border_1()
        .border_color(t.red_border)
        .typeset(Type::CAPTION)
        .text_color(t.red)
        .child(why.to_owned())
        .into_any_element()
}
