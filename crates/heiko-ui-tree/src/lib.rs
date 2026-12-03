//! GPUI renderer for [`heiko_ui_plugin::tree::Node`] trees (ADR 0045, ADR 0055).

use std::rc::Rc;

use gpui::{
    AnyElement,
    App,
    Div,
    Hsla,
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
    components::*,
    markdown::Align,
    prose::{markdown, rich},
    theme::{self, Design as _, IconSize, Theme, Type, radius, size, sp},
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

/// How big a button of `kind` and `size` is: a quiet one in a list is
/// small, and the one thing to do is never smaller than a bar's button.
fn btn_size(kind: Kind, size: ButtonSize) -> BtnSize {
    match (kind, size) {
        (Kind::Hot, _)
        | (Kind::Secondary | Kind::Danger, ButtonSize::Small) => BtnSize::Small,
        (Kind::Primary, ButtonSize::Small)
        | (Kind::Secondary | Kind::Danger, ButtonSize::Medium) => BtnSize::Base,
        (Kind::Primary, ButtonSize::Medium)
        | (Kind::Secondary | Kind::Danger, ButtonSize::Large) => {
            BtnSize::Medium
        }
        (Kind::Primary, ButtonSize::Large) => BtnSize::Touch,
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

/// The color an ink writes in: lime for good, pink for bad, violet for
/// what waits on the person, cyan for what a tool wrote.
fn ink_color(ink: Ink, t: &Theme) -> Hsla {
    match ink {
        Ink::Good => t.green,
        Ink::Bad => t.red,
        Ink::Warn | Ink::Info | Ink::Purple => t.accent_text,
        Ink::Teal | Ink::Cyan => t.roles.code,
        Ink::Bright => t.text,
        Ink::Yellow | Ink::Neutral => t.text_soft,
    }
}

/// The color an ink outlines in: a neutral one is any thin border.
fn ink_outline(ink: Ink, t: &Theme) -> Hsla {
    match ink {
        Ink::Neutral => t.border_strong,
        ink => ink_color(ink, t),
    }
}

/// The color a tone writes in, a neutral one in `quiet`.
fn tone_color(tone: Tone, quiet: Hsla, t: &Theme) -> Hsla {
    match tone {
        Tone::Neutral => quiet,
        tone => t.tone(tone.into()),
    }
}

/// A board's card while it is dragged, drawn under the pointer: which
/// board and column it came from, and what it is called.
#[derive(Clone)]
struct DraggedCard {
    board: String,
    card: String,
    from: String,
    title: String,
    theme: Rc<Theme>,
}

impl gpui::Render for DraggedCard {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl IntoElement {
        let t = &self.theme;
        issue_card_of(
            vec![
                issue_title(self.title.clone(), t)
                    .truncate()
                    .into_any_element(),
            ],
            t,
        )
        .w(size::BOARD_COLUMN)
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

    /// Whether the tree is drawn in a phone's width.
    fn compact(&self) -> bool {
        self.width < f32::from(theme::PHONE_MAX)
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

    /// Which of `count` tabs is chosen under `key` of the UI state: the
    /// first, until the person picks.
    fn chosen(&self, key: &str, count: usize) -> usize {
        self.ui
            .and_then(|ui| ui.get(key))
            .and_then(Value::as_u64)
            .map_or(0, |n| n as usize)
            .min(count.saturating_sub(1))
    }

    /// A row of tabs (`.tabx`), each with the name tests find it by; a
    /// click keeps its place under `key` of the UI state.
    fn tab_bar(
        &self,
        key: &str,
        path: &str,
        tabs: impl Iterator<Item = (String, Div)>,
    ) -> Div {
        div().flex().flex_wrap().gap(sp(0.5)).children(
            tabs.take(MAX_CHILDREN).enumerate().map(|(n, (name, tab))| {
                tab.id(SharedString::from(format!("{path}:tab{n}")))
                    .debug_selector(selector("tab", &name))
                    .when_some(
                        self.click(Act::Ui {
                            key: key.to_owned(),
                            value: Some(Value::from(n)),
                        }),
                        |tab, click| tab.on_click(click),
                    )
            }),
        )
    }

    /// A board (`.kan`): its columns side by side, each card draggable
    /// to another column, which carries out `action`; too narrow for
    /// them, one column at a time under its columns as tabs.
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
        let dragged_theme = Rc::new(t.clone());
        let mut cards = |c: usize, column: &BoardColumn| -> Vec<AnyElement> {
            column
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
                        theme: dragged_theme.clone(),
                    };
                    // A card's own text is its title.
                    let drawn = self
                        .children(&card.children, depth + 1, &at, cx)
                        .into_iter()
                        .zip(&card.children)
                        .map(|(drawn, node)| match node {
                            Node::Text { text } => {
                                issue_title(text.clone(), t).into_any_element()
                            }
                            _ => drawn,
                        })
                        .collect();
                    issue_card_of(drawn, t)
                        .id(SharedString::from(format!("{at}:card")))
                        .debug_selector(selector("board-card", &card.id))
                        .overflow_hidden()
                        .when(self.on_act.is_some(), |card| {
                            card.cursor_grab()
                                .on_drag(dragged, |dragged, _, _, cx| {
                                    cx.new(|_| dragged.clone())
                                })
                        })
                        .into_any_element()
                })
                .collect()
        };
        if !board_fits(columns.len(), self.width) {
            let key = self.key(tab_key(&format!("{path}:board")));
            let chosen = self.chosen(&key, columns.len());
            let bar = self.tab_bar(
                &key,
                path,
                columns.iter().enumerate().map(|(n, column)| {
                    let count = column.cards.len().to_string();
                    (
                        format!("{} {count}", column.title),
                        tab_with(
                            None,
                            column.title.clone(),
                            Some(badge(count, false, t).into_any_element()),
                            n == chosen,
                            true,
                            t,
                        ),
                    )
                }),
            );
            return div()
                .max_w_full()
                .flex()
                .flex_col()
                .gap(sp(3.))
                .child(bar)
                .children(columns.get(chosen).map(|column| {
                    board_columns(cards(chosen, column), true).p(size::NONE)
                }))
                .into_any_element();
        }
        let drawn: Vec<AnyElement> = columns
            .iter()
            .enumerate()
            .map(|(c, column)| {
                let mut held = cards(c, column);
                if held.is_empty() {
                    held.push(empty_column(t).into_any_element());
                }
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
                let over = t.accent_soft;
                board_column(
                    column.title.clone(),
                    column.cards.len().to_string(),
                    held,
                    t,
                )
                .id(SharedString::from(format!("{path}.{c}:column")))
                .debug_selector(selector("board-column", &column.id))
                .rounded(radius::LARGE)
                .drag_over::<DraggedCard>(move |style, _, _, _| style.bg(over))
                .when_some(dropped, |column, dropped| column.on_drop(dropped))
                .into_any_element()
            })
            .collect();
        // The page it is on keeps the room around it.
        board_columns(drawn, false)
            .w_full()
            .p(size::NONE)
            .into_any_element()
    }

    /// A graph: its edges painted under its nodes, the ones that meet the
    /// node it is about in the accent; each node a small card of its
    /// label, opening its page when it has one.
    fn graph(
        &self,
        height: f32,
        nodes: &[GraphNode],
        edges: &[(String, String)],
        path: &str,
    ) -> AnyElement {
        let t = self.theme;
        let spot = |id: &str| {
            nodes.iter().find(|node| node.id == id).map(|node| {
                ((node.x.clamp(0., 1.), node.y.clamp(0., 1.)), node.focus)
            })
        };
        let lines: Vec<_> = edges
            .iter()
            .take(MAX_CHILDREN)
            .filter_map(|(from, to)| {
                let ((from, about), (to, also)) = (spot(from)?, spot(to)?);
                let color = if about || also {
                    t.accent_text
                } else {
                    t.border_strong
                };
                Some((from, to, color))
            })
            .collect();
        let painted = gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let at = |(x, y): (f32, f32)| {
                    gpui::point(
                        bounds.left() + bounds.size.width * x,
                        bounds.top() + bounds.size.height * y,
                    )
                };
                let wide = size::LINE.to_pixels(window.rem_size());
                for (from, to, color) in &lines {
                    let mut line = gpui::PathBuilder::stroke(wide);
                    line.move_to(at(*from));
                    line.line_to(at(*to));
                    if let Ok(line) = line.build() {
                        window.paint_path(line, *color);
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
                    let ink = if node.focus {
                        t.accent_text
                    } else {
                        tone_color(node.tone, t.border_strong, t)
                    };
                    let card = match node.label.clone() {
                        Some(label) => div()
                            .max_w_full()
                            .px(sp(2.))
                            .bg(t.card)
                            .border_1()
                            .border_color(ink)
                            .rounded(radius::BOX)
                            .typeset(Type::LABEL)
                            .text_color(if node.focus {
                                t.text
                            } else {
                                t.text_soft
                            })
                            .truncate()
                            .child(label),
                        None => {
                            div().size(size::DOT).rounded(radius::DOT).bg(ink)
                        }
                    };
                    div()
                        .id(SharedString::from(format!("{path}:node{n}")))
                        .absolute()
                        .left(relative(node.x.clamp(0., 1.)))
                        .top(relative(node.y.clamp(0., 1.)))
                        // Centred on its point.
                        .w(size::GRAPH_NODE)
                        .h(size::PILL)
                        .ml(rems(-size::GRAPH_NODE.0 / 2.))
                        .mt(rems(-size::PILL.0 / 2.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(card)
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
            | Node::Segments { .. }
            | Node::Link { .. }
            | Node::Mark { .. }
            | Node::Stamp { .. }
            | Node::Kanji { .. }
            | Node::Square { .. } => div()
                .flex()
                .min_w(size::NONE)
                .max_w_full()
                .child(drawn)
                .into_any_element(),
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
            return error_line("the view nests too deep", t).into_any_element();
        }
        match node {
            Node::Text { text: said } => {
                text(said.clone(), Type::SMALL, t.text_soft).into_any_element()
            }
            Node::Rich { text } => div()
                .typeset(Type::SMALL)
                .child(rich(text, t.text_soft, t))
                .into_any_element(),
            Node::Mono { text } => {
                mono(text.clone(), Type::PATH, t.text_soft).into_any_element()
            }
            Node::Heading { text, tone } => sub_heading(text.clone(), t)
                .when(*tone != Ink::Neutral, |heading| {
                    heading.text_color(ink_color(*tone, t))
                })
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
                            .gap_x(sp(2.))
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
                    icon(glyph, IconSize::BASE, tone_color(*tone, t.dim, t))
                        .into_any_element()
                }
                None => error_line(format!("no icon `{name}`"), t)
                    .into_any_element(),
            },
            // A count: on the violet wash when it waits on the person.
            Node::Badge { text, tone } => {
                badge(text.clone(), *tone == Tone::Warn, t)
                    .when(matches!(tone, Tone::Good | Tone::Bad), |badge| {
                        badge.text_color(tone_color(*tone, t.dim, t))
                    })
                    .into_any_element()
            }
            Node::Pill { text, tone } => pill(text.clone(), t)
                .text_color(tone_color(*tone, t.text_soft, t))
                .into_any_element(),
            Node::Status { text, detail, tone } => div()
                .max_w_full()
                .flex()
                .items_center()
                .gap(sp(2.))
                .child(status_icon_in(
                    match tone {
                        Tone::Good => State::Met,
                        Tone::Warn => State::Asks,
                        Tone::Bad => State::Failing,
                        Tone::Neutral | Tone::Info => State::Idle,
                    },
                    tone_color(*tone, t.dim, t),
                ))
                .child(
                    div()
                        .min_w(size::NONE)
                        .typeset(Type::CONTROL)
                        .text_color(t.text)
                        .child(text.clone()),
                )
                .when_some(detail.clone(), |row, detail| {
                    row.child(num(detail, t))
                })
                .into_any_element(),
            Node::Rows { rows } => div()
                .flex()
                .flex_col()
                .children(rows.iter().take(MAX_CHILDREN).map(|row| {
                    prop_row(
                        row.key.clone(),
                        div().min_w(size::NONE).child(row.value.clone()),
                        t,
                    )
                }))
                .into_any_element(),
            Node::Title {
                text,
                subtitle,
                tone,
            } => {
                let title = page_title(text.clone(), self.compact(), t)
                    .when(*tone != Ink::Neutral, |title| {
                        title.text_color(ink_color(*tone, t))
                    });
                match subtitle {
                    Some(subtitle) => div()
                        .flex()
                        .flex_col()
                        .gap(sp(3.))
                        .child(title)
                        .child(description(subtitle.clone(), t))
                        .into_any_element(),
                    None => title.into_any_element(),
                }
            }
            Node::Table { head, rows, widths } => {
                let drawn: Vec<Vec<AnyElement>> = rows
                    .iter()
                    .take(MAX_CHILDREN)
                    .enumerate()
                    .map(|(n, row)| {
                        self.children(row, depth, &format!("{path}.{n}"), cx)
                    })
                    .collect();
                // On a phone there is no room for columns: a row's cells
                // follow each other and wrap, under no head.
                if self.compact() {
                    return div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .children(drawn.into_iter().map(|cells| {
                            cell_row(
                                cells
                                    .into_iter()
                                    .map(|cell| {
                                        div()
                                            .min_w(size::NONE)
                                            .max_w_full()
                                            .child(cell)
                                            .into_any_element()
                                    })
                                    .collect(),
                            )
                            .gap_x(sp(3.))
                            .py(sp(3.))
                            .border_b_1()
                            .border_color(t.border)
                        }))
                        .into_any_element();
                }
                // A row's last cell is at the right, as a table's
                // actions and numbers are, unless it is text to read.
                let align = |row: Option<&Vec<Node>>| match row
                    .and_then(|row| row.last())
                {
                    Some(
                        Node::Text { .. }
                        | Node::Rich { .. }
                        | Node::Markdown { .. }
                        | Node::Code { .. }
                        | Node::Stack { .. },
                    ) => [Align::Left; MAX_CHILDREN].as_slice(),
                    _ => &[],
                };
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .when(!head.is_empty(), |table| {
                        table.child(table_head(
                            head.iter()
                                .map(|cell| cell.clone().into_any_element())
                                .collect(),
                            align(rows.first()),
                            widths,
                            t,
                        ))
                    })
                    .children(drawn.into_iter().zip(rows).map(
                        |(cells, row)| {
                            // Room over and under what is taller than
                            // a row.
                            table_row(cells, align(Some(row)), widths, t)
                                .py(sp(2.))
                        },
                    ))
                    .into_any_element()
            }
            Node::List { items } => div()
                .max_w_full()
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
                                    div()
                                        .flex_1()
                                        .min_w(size::NONE)
                                        .child(item),
                                )
                        },
                    ),
                )
                .into_any_element(),
            Node::Progress { share, label } => {
                let share = share.clamp(0., 1.);
                let lit = (share * BARS as f64).round() as usize;
                // Any share above none lights a bar.
                let lit = if share > 0. { lit.max(1) } else { 0 };
                div()
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(1.5))
                    .when_some(label.clone(), |column, label| {
                        column.child(num(label, t))
                    })
                    .child(bars(lit, BARS, BarsLook::Calm, &[], t))
                    .into_any_element()
            }
            Node::Code {
                lang,
                text,
                first_line,
            } => numbered_code_block(lang.as_deref(), text, *first_line, t)
                .into_any_element(),
            Node::Toned {
                text: said,
                tone,
                mono,
            } => text(
                said.clone(),
                if *mono { Type::PATH } else { Type::SMALL },
                tone_color(*tone, t.dim, t),
            )
            .into_any_element(),
            Node::Stack { children } => div()
                .max_w_full()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .children(self.stacked(children, depth, path, cx))
                .into_any_element(),
            Node::Row { children } => {
                let mut drawn = self.children(children, depth, path, cx);
                let row = div()
                    .w_full()
                    .min_w(size::NONE)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(sp(2.));
                let led = matches!(
                    children.first(),
                    Some(Node::Square { .. } | Node::Kanji { .. })
                );
                if !led || drawn.len() < 2 {
                    return row.children(drawn).into_any_element();
                }
                // What leads keeps its width; the rest takes what is
                // left, and wraps there, never under it.
                let lead = drawn.remove(0);
                let rest = div().flex_1().min_w(size::NONE);
                let rest = if drawn.len() == 1 {
                    rest.children(drawn)
                } else {
                    rest.child(row.children(drawn))
                };
                div()
                    .w_full()
                    .min_w(size::NONE)
                    .flex()
                    .items_start()
                    .gap(sp(2.5))
                    .child(lead)
                    .child(heiko_ui_kit::probe::attach(
                        rest,
                        format!("{path}:row-rest"),
                        "row-rest",
                        "",
                    ))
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
                        div().flex_1().min_w(size::NONE).truncate().child(piece)
                    }))
                    .into_any_element()
            }
            Node::Scroll { height, children } => {
                div()
                    .id(SharedString::from(format!("{path}:scroll")))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(2.))
                    .max_h(height.map_or(size::SCROLL, |height| {
                        rems(height.clamp(2., 80.))
                    }))
                    .overflow_y_scroll()
                    .children(self.stacked(children, depth, path, cx))
                    .into_any_element()
            }
            Node::Rule => rule(t).into_any_element(),
            Node::Gap { size } => div()
                .flex_shrink_0()
                .h(sp(match size {
                    GapSize::Small => 2.,
                    GapSize::Medium => 4.,
                    GapSize::Large => 8.,
                }))
                .into_any_element(),
            Node::Card { children } => feed_card(false, Hang::Flush, t)
                .max_w_full()
                .gap(sp(2.))
                .px(sp(3.5))
                .py(sp(3.))
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
            Node::Band { children } => band(t)
                .max_w_full()
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
            Node::Rail { children } => {
                rail(self.children(children, depth, path, cx), t)
                    .max_w_full()
                    .into_any_element()
            }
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
                        .min_w(size::NONE)
                        .flex()
                        .flex_col()
                        .gap(sp(0.5))
                        .child(text(label.clone(), Type::ENTRY, t.text))
                        .when_some(detail.clone(), |column, detail| {
                            column.child(text(detail, Type::CAPTION, t.dim))
                        }),
                )
                .child(switch(*on, t))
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
                // One wording opens and folds a section under its
                // heading (ADR 0073).
                let turn: &'static str = if open { "fold" } else { "open" };
                let head = if *small {
                    div()
                        .w_full()
                        .min_w(size::NONE)
                        .flex()
                        .items_center()
                        .gap(sp(3.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .when(open, |head| {
                            head.pb(sp(1.5)).border_b_1().border_color(t.border)
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w(size::NONE)
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(sp(3.))
                                // Each gives way when the line is
                                // too short for them all.
                                .children(
                                    self.children(
                                        lead,
                                        depth,
                                        &format!("{path}:lead"),
                                        cx,
                                    )
                                    .into_iter()
                                    .map(
                                        |piece| {
                                            div()
                                                .min_w(size::NONE)
                                                .overflow_hidden()
                                                .child(piece)
                                        },
                                    ),
                                )
                                .when(!title.is_empty(), |row| {
                                    row.child(
                                        sub_heading(title.clone(), t)
                                            .flex_1()
                                            .min_w(size::NONE)
                                            .truncate(),
                                    )
                                }),
                        )
                        // The line is the control: an open one ends
                        // with the chevron that folds it, a closed
                        // one with nothing (ADR 0075).
                        .when(open, |head| {
                            head.child(
                                icon(Icon::Up, IconSize::BASE, t.dim)
                                    .flex_shrink_0(),
                            )
                        })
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
                    .min_w(size::NONE)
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
                let chosen = self.chosen(&key, tabs.len());
                let bar = self.tab_bar(
                    &key,
                    path,
                    tabs.iter().enumerate().map(|(n, tab)| {
                        (
                            tab.label.clone(),
                            tab_with(
                                None,
                                tab.label.clone(),
                                None,
                                n == chosen,
                                self.compact(),
                                t,
                            ),
                        )
                    }),
                );
                div()
                    .max_w_full()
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
                let field = match self.inputs {
                    Some(inputs) => search_field(
                        &inputs(
                            InputSpec {
                                key,
                                draft,
                                placeholder: placeholder
                                    .clone()
                                    .unwrap_or_default(),
                                multiline: *multiline,
                                keep: *keep,
                                secret: *secret,
                                focus: *focus,
                                on_submit,
                            },
                            cx,
                        ),
                        t,
                    ),
                    // Without an editor, its draft as text.
                    None => search_box(draft, t).text_color(t.text_soft),
                };
                // It takes the room a row gives it, and never less than
                // a few words; with several lines, the room they need.
                div()
                    .flex_1()
                    .min_w(size::FIELD_MIN)
                    .child(field.w_full().when(*multiline, |field| {
                        field.h_auto().min_h(size::SEARCH_HEIGHT).py(sp(2.))
                    }))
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
                None => kept("an image", t),
            },
            Node::Qr { text, size, offset } => {
                let code = if *offset {
                    printed_qr_code(text, *size, t)
                } else {
                    qr_code(text, *size)
                };
                code.map_or_else(
                    || {
                        error_line("text too long for a QR code", t)
                            .into_any_element()
                    },
                    IntoElement::into_any_element,
                )
            }
            Node::Fetched { key, fetch } => match self.fetches {
                Some(fetches) => match fetches(key, fetch, cx) {
                    Some(Ok(tree)) => {
                        self.at(&tree, depth + 1, &format!("{path}.0"), cx)
                    }
                    Some(Err(why)) => error_line(why, t).into_any_element(),
                    None => {
                        text("Drawing…", Type::SMALL, t.dim).into_any_element()
                    }
                },
                None => kept("a fetched tree", t),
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
                marked_line(text, &marked, t).into_any_element()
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
                    let turn = if expanded { "show less" } else { "show all" };
                    let toggle = link(turn, t)
                        .id(SharedString::from(format!("{path}:expand")))
                        .debug_selector(selector("button", turn))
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
                None => kept("a terminal", t),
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
                None => num(
                    until.map_or_else(String::new, |until| {
                        heiko_ui_kit::ticker::reading(*since, until)
                    }),
                    t,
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
                None => kept("a countdown", t),
            },
            Node::Ago { id, at } => match self.widgets {
                Some(widgets) => widgets(
                    WidgetSpec::Ticker(TickerSpec {
                        key: self.key(format!("{id}.ago")),
                        count: heiko_ui_kit::ticker::Count::Ago { at: *at },
                    }),
                    cx,
                ),
                None => kept("a time ago", t),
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
                    .mt(size::DIALOG_TOP)
                    .w(size::DIALOG)
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(3.))
                    .p(sp(5.))
                    .raised(t)
                    .lifted(t)
                    // A click on it stays in it.
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation()
                    })
                    .child(text(title.clone(), Type::SECTION, t.text))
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
                        .position(gpui::Point::default())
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
                        .max_w_full()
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
                    return error_line(format!("no icon `{glyph}`"), t)
                        .into_any_element();
                };
                icon_box_button_with(
                    SharedString::from(format!("{path}:button")),
                    glyph,
                    t,
                )
                .debug_selector(selector(
                    "button",
                    &format!("{glyph:?}").to_lowercase(),
                ))
                .when_some(
                    self.click(Act::Plugin {
                        action: action.clone(),
                        args: args.clone(),
                    }),
                    |button, click| button.on_click(click),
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
            } => {
                let Some(click) = self.click(Act::Plugin {
                    action: action.clone(),
                    args: args.clone(),
                }) else {
                    return text(label.clone(), Type::SMALL, t.dim)
                        .into_any_element();
                };
                let primary = matches!(kind, Kind::Primary | Kind::Hot);
                let drawn = if *wide && *kind == Kind::Primary {
                    wide_block(
                        label.clone(),
                        detail.clone().map(SharedString::from),
                        match size {
                            ButtonSize::Large => BlockSize::Large,
                            _ => BlockSize::Medium,
                        },
                        t,
                    )
                } else {
                    let button = btn(
                        label.clone(),
                        if primary {
                            BtnKind::Primary
                        } else {
                            BtnKind::Plain
                        },
                        btn_size(*kind, *size),
                        t,
                    )
                    .when(*kind == Kind::Danger, |button| {
                        button.text_color(t.red)
                    });
                    // A wide one that is a word takes the row's width,
                    // the word at its left.
                    if *wide {
                        div().w_full().flex().cursor_pointer().child(button)
                    } else {
                        button
                    }
                };
                drawn
                    .id(SharedString::from(format!("{path}:button")))
                    .debug_selector(selector("button", label))
                    .on_click(click)
                    .into_any_element()
            }
            Node::Segments {
                choices,
                picked,
                action,
                args,
            } => seg_control(
                choices.iter().take(MAX_CHILDREN).enumerate().map(
                    |(n, choice)| {
                        // What the click sends: the piece's `args`, and
                        // the choice's value.
                        let mut sent = match args {
                            Value::Object(args) => args.clone(),
                            _ => Map::new(),
                        };
                        sent.insert("value".to_owned(), choice.value.clone());
                        segment(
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
                ),
                t,
            )
            // Too many for one line, they wrap inside the outline.
            .flex_wrap()
            .max_w_full()
            .into_any_element(),
            Node::Link { label, to } => {
                match self.click(Act::Navigate(to.clone())) {
                    Some(click) => text_link(label.clone(), Type::SMALL, t)
                        .id(SharedString::from(format!("{path}:link")))
                        .debug_selector(selector("link", label))
                        .on_click(click)
                        .into_any_element(),
                    None => text(label.clone(), Type::SMALL, t.text)
                        .into_any_element(),
                }
            }
            Node::Toggle { .. } | Node::Choice { .. } | Node::Field { .. } => {
                error_line("a setting, drawn on a settings page only", t)
                    .into_any_element()
            }
            Node::Ticks {
                lit,
                total,
                tone,
                marked,
                labels,
            } => {
                let total = *total as usize;
                let marked: Vec<usize> = marked
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|at| *at as usize)
                    .collect();
                let labels: Vec<(usize, SharedString)> = labels
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|label| (label.at as usize, label.text.clone().into()))
                    .collect();
                let look = match tone {
                    Ink::Bad => BarsLook::Alert,
                    Ink::Neutral => BarsLook::Calm,
                    ink => BarsLook::In {
                        color: ink_color(*ink, t),
                        calm: true,
                    },
                };
                // It takes the room a row gives it, and never less than
                // its bars need.
                div()
                    .flex_1()
                    .min_w(size::BARS_MIN)
                    .flex()
                    .flex_col()
                    .gap(sp(1.5))
                    .child(bars(*lit as usize, total, look, &marked, t))
                    .when(!labels.is_empty(), |column| {
                        column.child(bar_labels(total, &labels, true, t))
                    })
                    .into_any_element()
            }
            Node::Pips { tones } => {
                let pips: Vec<(Hsla, bool)> = tones
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|tone| (ink_outline(*tone, t), false))
                    .collect();
                kind_ticks(&pips).into_any_element()
            }
            Node::Mark { state, count } => match count {
                Some(count) => {
                    state_count(mark_state(*state), *count as usize, t)
                        .into_any_element()
                }
                None => status_icon(mark_state(*state), t).into_any_element(),
            },
            Node::Stamp { label, tone } => mono_pill(label.clone(), t)
                .text_color(ink_color(*tone, t))
                .into_any_element(),
            Node::Square {
                label,
                style,
                tone,
                action,
                args,
            } => {
                let color = ink_color(*tone, t);
                let square = square(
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
                let square = match click {
                    Some(click) => square
                        .id(SharedString::from(format!("{path}:square")))
                        .debug_selector(selector("square", label))
                        .cursor_pointer()
                        .on_click(click)
                        .into_any_element(),
                    None => square.into_any_element(),
                };
                heiko_ui_kit::probe::attach(
                    div().flex_shrink_0().child(square),
                    format!("square:{label}"),
                    "square",
                    label.clone(),
                )
                .into_any_element()
            }
            Node::Step {
                tool,
                kind,
                subject,
                receipt,
                state,
                ..
            } => {
                let glyph = match state {
                    StepState::Done => feed_icon(
                        match kind {
                            Some(theme::ToolKind::Look) => Icon::File,
                            Some(theme::ToolKind::Search) => Icon::Search,
                            Some(theme::ToolKind::Change) => Icon::Pencil,
                            Some(theme::ToolKind::Run) => Icon::Terminal,
                            Some(theme::ToolKind::Reach) => Icon::Plug,
                            Some(theme::ToolKind::People) => Icon::SubAgent,
                            None => Icon::Braces,
                        },
                        t,
                    ),
                    StepState::Running => status_icon(State::Working, t),
                    StepState::Failed => status_icon(State::Failing, t),
                    StepState::Waits => status_icon(State::Asks, t),
                    StepState::Stopped => status_icon_in(State::Limit, t.dim),
                };
                feed_row(
                    glyph,
                    tool.clone(),
                    subject.clone(),
                    true,
                    (!receipt.is_empty()).then(|| {
                        div()
                            .max_w(size::RECEIPT)
                            .truncate()
                            .child(receipt.clone())
                            .into_any_element()
                    }),
                    t,
                )
                .max_w_full()
                .into_any_element()
            }
            Node::Slip {
                text,
                tone,
                dashed,
                to,
            } => {
                let slip =
                    slip_in(text.clone(), ink_outline(*tone, t), *dashed, t)
                        .max_w_full();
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
                big_figure(text.clone(), t).into_any_element()
            }
            // A quiet name tag of its text, for now.
            Node::Kanji { text, tone } => name_tag(text.clone(), t)
                .text_color(ink_color(*tone, t))
                .into_any_element(),
            Node::Invalid { why } => {
                error_line(why.clone(), t).into_any_element()
            }
        }
    }
}

/// A clickable piece's name for tests (`debug_bounds`): its kind and
/// what it says, `button:Save`, `link:Memory`, `switch:Compact idle
/// chats`, `section:Details`, `tab:Rules`, `square:1`, `slip:a note`,
/// `segment:Weekly`.
fn selector(kind: &str, label: &str) -> impl Fn() -> String + 'static {
    let name = format!("{kind}:{label}");
    move || name.clone()
}

/// What stands in for `what`, a piece only the interface draws, where
/// it keeps none.
fn kept(what: &str, t: &Theme) -> AnyElement {
    error_line(format!("{what}, drawn where the interface keeps one"), t)
        .into_any_element()
}
