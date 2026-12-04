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
    assets::{Icon, State as Glyph},
    components::*,
    markdown::Align,
    prose::{markdown, rich},
    theme::{self, Design as _, IconSize, Theme, Type, radius, size, sp},
};
pub use heiko_ui_plugin::tree::{
    Act,
    BarLabel,
    BarsLook,
    BoardCard,
    BoardColumn,
    ButtonSize,
    FOLDED_ROWS,
    GapSize,
    GraphNode,
    ImageSpec,
    KeyValue,
    Kind,
    MAX_CHILDREN,
    MAX_DEPTH,
    Node,
    Segment,
    State,
    StepState,
    Tab,
    TerminalSpec,
    TickerSpec,
    Tone,
    draft_key,
    open_key,
    tab_key,
};
use serde_json::{Map, Value};

/// How big a button of `size` is: 24 px in a row, 28 px in a bar or on
/// a page (the primary one 30 px), 30 px on a card, where a phone has
/// the 44 px a finger hits.
fn btn_size(size: ButtonSize, compact: bool) -> BtnSize {
    match size {
        ButtonSize::Small => BtnSize::Small,
        ButtonSize::Medium => BtnSize::Base,
        ButtonSize::Large if compact => BtnSize::Touch,
        ButtonSize::Large => BtnSize::Medium,
    }
}

/// The kit's icon of a state.
fn glyph(state: State) -> Glyph {
    match state {
        State::Working => Glyph::Working,
        State::Done | State::Idle => Glyph::Idle,
        State::Met => Glyph::Met,
        State::Stopped => Glyph::Failing,
        State::Ask => Glyph::Asks,
        State::Ready => Glyph::ReadyToLand,
        State::Flagged => Glyph::Flagged,
        State::Held => Glyph::Held,
        State::Goal => Glyph::Goal,
    }
}

/// A step's icon (ADR 0060): one that is done has its kind's line icon,
/// or the one it names (`goal`); else its state's mark.
pub fn step_glyph(
    kind: Option<theme::ToolKind>,
    icon: Option<&str>,
    state: StepState,
    t: &Theme,
) -> AnyElement {
    match state {
        StepState::Done => feed_icon(
            icon.and_then(Icon::named).unwrap_or(match kind {
                Some(theme::ToolKind::Look) => Icon::File,
                Some(theme::ToolKind::Search) => Icon::Search,
                Some(theme::ToolKind::Change) => Icon::Pencil,
                Some(theme::ToolKind::Run) => Icon::Terminal,
                Some(theme::ToolKind::Reach) => Icon::Plug,
                Some(theme::ToolKind::People) => Icon::SubAgent,
                None => Icon::Braces,
            }),
            t,
        )
        .into_any_element(),
        StepState::Running => status_icon(Glyph::Working, t).into_any_element(),
        StepState::Failed => status_icon(Glyph::Failing, t).into_any_element(),
        StepState::Waits => status_icon(Glyph::Asks, t).into_any_element(),
        StepState::Stopped => {
            status_icon_in(Glyph::Limit, t.dim).into_any_element()
        }
    }
}

/// What a state is called, for who cannot see its icon.
fn state_name(state: State) -> &'static str {
    match state {
        State::Working => "working",
        State::Done => "done",
        State::Met => "met",
        State::Stopped => "stopped",
        State::Ask => "ask",
        State::Ready => "ready",
        State::Flagged => "flagged",
        State::Held => "held",
        State::Goal => "goal",
        State::Idle => "idle",
    }
}

/// Where a piece stands among those it is drawn with.
#[derive(Clone, Copy, Default)]
struct Place {
    /// The first of its list, or the tree's root.
    first: bool,
    /// Right after a [`Node::Change`]: a change here is the next row of
    /// the same list, under a line.
    joined: bool,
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
            | Node::Say { text }
            | Node::Heading { text }
            | Node::Title { text, .. } => Some(text.clone()),
            Node::Row { children } | Node::Stack { children } => {
                Some(card_title(children)).filter(|title| !title.is_empty())
            }
            _ => None,
        })
        .unwrap_or_default()
}

/// Whether a row's `children` are a mark and then one piece of words:
/// a test's state and its name, a step's state and what it says.
fn marked_words(children: &[Node]) -> bool {
    matches!(
        children,
        [
            Node::Status { .. } | Node::Icon { .. },
            Node::Text { .. }
                | Node::Rich { .. }
                | Node::Mono { .. }
                | Node::Toned { .. }
                | Node::Stack { .. },
        ]
    )
}

/// Whether `node` is a row with its own rule under it, which touches
/// the next such row in a stack.
fn ruled_row(node: &Node) -> bool {
    matches!(
        node,
        Node::Note { .. }
            | Node::RuleRow { .. }
            | Node::Server { .. }
            | Node::Setting { .. }
    )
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
    /// Where the screen the tree is on starts in the window, in pixels:
    /// a modal's backdrop starts there, so a phone drawn inside a larger
    /// window, or below its system's bar, has it over its own screen.
    pub origin: (f32, f32),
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
            origin: (0., 0.),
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

    pub fn origin(mut self, origin: (f32, f32)) -> Self {
        self.origin = origin;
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
        let root = Place {
            first: true,
            joined: false,
        };
        self.placed(node, 0, &self.id, root, cx)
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
            let place = Place {
                first: n == 0,
                joined: n > 0 && matches!(nodes[n - 1], Node::Change { .. }),
            };
            drawn.push(self.placed(
                child,
                depth + 1,
                &format!("{path}.{n}"),
                place,
                cx,
            ));
        }
        drawn
    }

    /// Whether the tree is drawn in a phone's width.
    fn compact(&self) -> bool {
        self.width < f32::from(theme::PHONE_MAX)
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
        let tabs: Vec<gpui::Stateful<Div>> = tabs
            .take(MAX_CHILDREN)
            .enumerate()
            .map(|(n, (name, tab))| {
                tab.id(SharedString::from(format!("{path}:tab{n}")))
                    .debug_selector(selector("tab", &name))
                    .when_some(
                        self.click(Act::Ui {
                            key: key.to_owned(),
                            value: Some(Value::from(n)),
                        }),
                        |tab, click| tab.on_click(click),
                    )
            })
            .collect();
        // A phone keeps its tabs on one line, which scrolls sideways
        // (`.ptabs`); wider, they wrap.
        if self.compact() && !tabs.is_empty() {
            let id = format!("{path}:tabs");
            return div().w_full().min_w(size::NONE).child(
                heiko_ui_kit::probe::scroller(
                    div()
                        .id(SharedString::from(id.clone()))
                        .flex()
                        .gap(sp(0.5))
                        .overflow_x_scroll()
                        .children(
                            tabs.into_iter().map(|tab| tab.flex_shrink_0()),
                        ),
                    id,
                ),
            );
        }
        div().flex().flex_wrap().gap(sp(0.5)).children(tabs)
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
                    let mut held = cards(chosen, column);
                    if held.is_empty() {
                        held.push(empty_column(t).into_any_element());
                    }
                    board_columns(held, true).p(size::NONE)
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
        self.placed(node, depth, path, Place::default(), cx)
    }

    fn placed(
        &self,
        node: &Node,
        depth: usize,
        path: &str,
        place: Place,
        cx: &mut App,
    ) -> AnyElement {
        let drawn = self.piece(node, depth, path, place, cx);
        // Pieces that size to their content keep it in a column or a
        // table's cell, which would stretch them across.
        match node {
            Node::Icon { .. }
            | Node::Badge { .. }
            | Node::Pill { .. }
            | Node::Button { wide: false, .. }
            | Node::Segments { .. }
            | Node::Link { .. }
            | Node::Status { .. }
            | Node::Tool { .. }
            | Node::Figure { .. } => div()
                .flex()
                .min_w(size::NONE)
                .max_w_full()
                .child(drawn)
                .into_any_element(),
            _ => drawn,
        }
    }

    /// A click that opens `to`, or else carries out `action` with
    /// `args`, when clicks do something and there is one of the two.
    fn opens(
        &self,
        to: &Option<heiko_ui_plugin::Link>,
        action: &Option<String>,
        args: &Value,
    ) -> Option<impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut App) + 'static>
    {
        let act = match (to, action) {
            (Some(to), _) => Act::Navigate(to.clone()),
            (None, Some(action)) => Act::Plugin {
                action: action.clone(),
                args: args.clone(),
            },
            (None, None) => return None,
        };
        self.click(act)
    }

    /// Pieces side by side at a row's end: its actions, what trails it.
    /// They give way when the row is too short for them, and are cut
    /// at its edge.
    fn beside(&self, drawn: Vec<AnyElement>) -> Option<AnyElement> {
        (!drawn.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .min_w(size::NONE)
                .max_w_full()
                .overflow_hidden()
                .gap(sp(1.5))
                .children(drawn)
                .into_any_element()
        })
    }

    fn piece(
        &self,
        node: &Node,
        depth: usize,
        path: &str,
        place: Place,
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
            // In a row too narrow for it, it wraps on a line of its own,
            // and inside the line where it is longer than that.
            Node::Mono { text } => heiko_ui_kit::probe::attach(
                mono(text.clone(), Type::PATH, t.text_soft).min_w(size::NONE),
                text.clone(),
                "mono",
                text.clone(),
            )
            .into_any_element(),
            Node::Num { text } => num(text.clone(), t).into_any_element(),
            Node::Say { text } => feed_prose(text, self.compact(), t)
                .ml(size::NONE)
                .into_any_element(),
            Node::Heading { text } => {
                sub_heading(text.clone(), t).into_any_element()
            }
            // In a body it is a section's title; the page that holds
            // the tree lifts a first one into its bar.
            Node::Header {
                title,
                meta,
                actions,
            } => {
                let mut side =
                    self.children(meta, depth, &format!("{path}:meta"), cx);
                side.extend(self.children(actions, depth, path, cx));
                heiko_ui_kit::probe::attach(
                    div()
                        .w_full()
                        .min_w(size::NONE)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_x(sp(3.))
                        .gap_y(sp(1.5))
                        // The title takes its own width, and what is
                        // beside it goes under it when it has no room.
                        .child(
                            section_title(title.clone(), t)
                                .flex_grow(1.)
                                .min_w(size::NONE)
                                // The first thing drawn has no room
                                // over it.
                                .when(place.first, |title| {
                                    title.mt(size::NONE)
                                }),
                        )
                        .children(self.beside(side)),
                    title.clone(),
                    "heading",
                    title.clone(),
                )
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
            Node::Badge { text, hot } => {
                badge(text.clone(), *hot, t).into_any_element()
            }
            Node::Pill { text, mono: true } => {
                mono_pill(text.clone(), t).into_any_element()
            }
            Node::Pill { text, mono: false } => {
                pill(text.clone(), t).into_any_element()
            }
            Node::Status {
                state,
                count,
                label,
            } => {
                // One thing in a state is the icon alone: a count of
                // one says nothing the icon does not.
                let drawn = match count {
                    Some(count) if *count > 1 => {
                        state_count(glyph(*state), *count as usize, t)
                    }
                    _ => div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .child(status_icon(glyph(*state), t)),
                };
                let name = label
                    .clone()
                    .unwrap_or_else(|| state_name(*state).to_owned());
                heiko_ui_kit::probe::attach(
                    drawn,
                    format!("{path}:status"),
                    "status",
                    name,
                )
                .into_any_element()
            }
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
            Node::Title { text, subtitle } => {
                let title = page_title(text.clone(), self.compact(), t);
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
                        let cells = self.children(
                            row,
                            depth,
                            &format!("{path}.{n}"),
                            cx,
                        );
                        // What has a width of its own, a button or a pill,
                        // keeps it in a cell that holds its content at the
                        // cell's width.
                        cells
                            .into_iter()
                            .zip(row)
                            .map(|(cell, node)| match node {
                                Node::Button { .. }
                                | Node::Pill { .. }
                                | Node::Badge { .. }
                                | Node::Status { .. }
                                | Node::Tool { .. } => {
                                    div().flex().child(cell).into_any_element()
                                }
                                _ => cell,
                            })
                            .collect()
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
                // Computed once from the first non-empty row so the
                // header and every row agree on column alignment.
                let cols = head
                    .len()
                    .max(rows.iter().map(Vec::len).max().unwrap_or(0))
                    .min(MAX_CHILDREN);
                let first_non_empty = rows.iter().find(|row| !row.is_empty());
                let align: &[Align] =
                    match first_non_empty.and_then(|row| row.last()) {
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
                        let mut cells: Vec<AnyElement> = head
                            .iter()
                            .take(MAX_CHILDREN)
                            .map(|cell| cell.clone().into_any_element())
                            .collect();
                        while cells.len() < cols {
                            cells.push(div().into_any_element());
                        }
                        table.child(table_head(cells, align, widths, t))
                    })
                    .children(drawn.into_iter().map(|mut cells| {
                        while cells.len() < cols {
                            cells.push(div().into_any_element());
                        }
                        // Room over and under what is taller than
                        // a row.
                        table_row(cells, align, widths, t).py(sp(2.))
                    }))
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
            Node::Code {
                lang,
                text,
                first_line,
            } => numbered_code_block(lang.as_deref(), text, *first_line, t)
                .into_any_element(),
            // What went wrong, as a tool wrote it.
            Node::Toned {
                text: said,
                tone: Tone::Bad,
                mono: true,
            } => error_line(said.clone(), t).into_any_element(),
            Node::Toned {
                text: said,
                tone,
                mono,
            } => text(
                said.clone(),
                if *mono { Type::PATH } else { Type::SMALL },
                tone_color(*tone, t.dim, t),
            )
            // In a row too narrow for it, it wraps on a line of its own.
            .min_w(size::NONE)
            .into_any_element(),
            Node::Stack { children }
                if !children.windows(2).any(|pair| {
                    ruled_row(&pair[1])
                        && (ruled_row(&pair[0])
                            || matches!(pair[0], Node::Num { .. }))
                }) =>
            {
                div()
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(2.))
                    .children(self.children(children, depth, path, cx))
                    .into_any_element()
            }
            // Rows that carry their own rule under them (`.note`,
            // `.crule`, `.srv`, `.set`) touch, as a list's rows do, and a
            // header keeps its own room; any other piece keeps the
            // stack's, but a number over such rows half of it.
            Node::Stack { children } => div()
                .max_w_full()
                .flex()
                .flex_col()
                .children(
                    self.children(children, depth, path, cx)
                        .into_iter()
                        .enumerate()
                        .flat_map(|(n, drawn)| {
                            // A header has room over it already.
                            let touches = n > 0
                                && (matches!(children[n], Node::Header { .. })
                                    || ruled_row(&children[n - 1])
                                        && ruled_row(&children[n]));
                            // A number over the rows it says where they
                            // come from stands close (`.pgc .num`).
                            let caption = n > 0
                                && matches!(children[n - 1], Node::Num { .. })
                                && ruled_row(&children[n]);
                            let room = (n > 0 && !touches).then(|| {
                                div()
                                    .flex_shrink_0()
                                    .h(sp(if caption { 1. } else { 2. }))
                                    .into_any_element()
                            });
                            room.into_iter().chain([drawn])
                        }),
                )
                .into_any_element(),
            // A row that leads with a mark and then says something keeps
            // the words on the mark's line: they give way and wrap beside
            // it, never under it (marks say state, on the line).
            Node::Row { children } if marked_words(children) => {
                let mut drawn =
                    self.children(children, depth, path, cx).into_iter();
                let mark = drawn.next();
                div()
                    .w_full()
                    .min_w(size::NONE)
                    .flex()
                    .items_start()
                    .gap(sp(2.))
                    .children(
                        mark.map(|mark| div().flex_shrink_0().child(mark)),
                    )
                    .children(drawn.map(|words| {
                        div().flex_1().min_w(size::NONE).child(words)
                    }))
                    .into_any_element()
            }
            Node::Row { children } => div()
                .w_full()
                .min_w(size::NONE)
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
            Node::Line { children } => {
                let mut drawn = self.children(children, depth, path, cx);
                let last = drawn.pop();
                div()
                    .w_full()
                    .min_w(size::NONE)
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .gap(sp(3.))
                    .children(drawn.into_iter().map(|piece| {
                        div().min_w(size::NONE).truncate().child(piece)
                    }))
                    // The last takes the rest, and gives way as the others
                    // do, by its width: a long lead leaves it its share.
                    .children(last.map(|piece| {
                        div()
                            .flex_grow(1.)
                            .min_w(size::NONE)
                            .truncate()
                            .child(piece)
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
                    .children(self.children(children, depth, path, cx))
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
            // A list of changes: its rows reach the card's edges.
            Node::Card { children }
                if !children.is_empty()
                    && children
                        .iter()
                        .all(|child| matches!(child, Node::Change { .. })) =>
            {
                feed_card(false, Hang::Flush, t)
                    .max_w_full()
                    .children(self.children(children, depth, path, cx))
                    .into_any_element()
            }
            // On a phone its answers stand one under the other, each the
            // whole width (`.ph .ask .btn`).
            Node::Ask {
                text,
                answers,
                children,
            } => {
                let compact = self.compact();
                let answers: Vec<Node> = answers
                    .iter()
                    .cloned()
                    .map(|mut answer| {
                        if let Node::Button { wide, .. } = &mut answer {
                            *wide |= compact;
                        }
                        answer
                    })
                    .collect();
                let answers = self.children(
                    &answers,
                    depth,
                    &format!("{path}.answers"),
                    cx,
                );
                ask_card(text.clone(), answers, Hang::Flush, compact, t)
                    .max_w_full()
                    .children(self.children(children, depth, path, cx))
                    .into_any_element()
            }
            Node::Card { children } => feed_card(false, Hang::Flush, t)
                .max_w_full()
                .gap(sp(2.))
                .px(sp(3.5))
                .py(sp(3.))
                .children(self.children(children, depth, path, cx))
                .into_any_element(),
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
                let trailing = self.children(trailing, depth, path, cx);
                let row = change_row(
                    id.clone().unwrap_or_default(),
                    title.clone(),
                    self.beside(trailing),
                    !place.joined,
                    *mono,
                    *named,
                    t,
                )
                .id(SharedString::from(format!("{path}:change")))
                .debug_selector(selector("change", title));
                match self.opens(to, action, args) {
                    Some(click) => row.on_click(click).into_any_element(),
                    None => row.cursor_default().into_any_element(),
                }
            }
            Node::RuleRow {
                name,
                text,
                checks,
                example,
                total,
                marks,
                labels,
                state,
                count,
                actions,
            } => {
                let total = *total as usize;
                let marks: Vec<usize> = marks
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|at| *at as usize)
                    .collect();
                let labels = bar_labels_of(labels);
                let actions = self.children(actions, depth, path, cx);
                rule_row(
                    name.clone(),
                    text.clone(),
                    checks.clone(),
                    example.clone().map(SharedString::from),
                    thresholds(total, &marks, &labels, t),
                    state_count(
                        glyph(*state),
                        count.unwrap_or_default() as usize,
                        t,
                    ),
                    actions,
                    t,
                )
                .into_any_element()
            }
            Node::Server {
                state,
                name,
                command,
                actions,
                children,
            } => {
                let actions =
                    self.children(actions, depth, &format!("{path}:act"), cx);
                let body = self.children(children, depth, path, cx);
                server_row(
                    status_icon(glyph(*state), t),
                    name.clone(),
                    command.clone(),
                    actions,
                    body,
                    t,
                )
                .into_any_element()
            }
            Node::Tool { name } => {
                tool_chip(name.clone(), t).into_any_element()
            }
            Node::Note {
                title,
                pill,
                links,
                age,
                text,
                to,
                action,
                args,
            } => {
                let row = note_row(
                    title.clone(),
                    pill.clone().unwrap_or_default(),
                    links.clone().map(SharedString::from),
                    age.clone().unwrap_or_default(),
                    text.clone(),
                    t,
                )
                .id(SharedString::from(format!("{path}:note")))
                .debug_selector(selector("note", title));
                match self.opens(to, action, args) {
                    Some(click) => row.on_click(click).into_any_element(),
                    None => row.cursor_default().into_any_element(),
                }
            }
            Node::Setting { label, children } => {
                let control = self.children(children, depth, path, cx);
                setting_row(
                    label.clone(),
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .justify_end()
                        .min_w(size::NONE)
                        .max_w_full()
                        .gap(sp(2.))
                        .children(control),
                    t,
                )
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
                    // A page's section: the chevron that says which way
                    // a click turns it, and no word (ADR 0075).
                    section_header(title.clone(), None, t).child(
                        icon(
                            if open { Icon::Up } else { Icon::Down },
                            IconSize::BASE,
                            t.dim,
                        )
                        .flex_shrink_0(),
                    )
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
                        column
                            .children(self.children(children, depth, path, cx))
                    })
                    .into_any_element()
            }
            Node::Tabs { id, tabs, before } => {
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
                                tab.badge.clone().map(|count| {
                                    badge(count, tab.hot, t).into_any_element()
                                }),
                                n == chosen,
                                self.compact(),
                                t,
                            ),
                        )
                    }),
                );
                // What comes before the tabs shares their row, the tabs
                // at its right, as a list's search does (`.pgc`'s row).
                let shared = !before.is_empty();
                // On a phone what comes before stands over the tabs.
                let bar = if shared && self.compact() {
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(2.5))
                        .children(self.children(
                            before,
                            depth,
                            &format!("{path}:before"),
                            cx,
                        ))
                        .child(bar)
                } else if shared {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(sp(2.5))
                        .children(
                            self.children(
                                before,
                                depth,
                                &format!("{path}:before"),
                                cx,
                            )
                            .into_iter()
                            .map(|piece| {
                                div()
                                    .min_w(size::NONE)
                                    .max_w_full()
                                    .child(piece)
                            }),
                        )
                        .child(bar.ml_auto().min_w(size::NONE).max_w_full())
                } else {
                    bar
                };
                div()
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(if shared { 1.5 } else { 1. }))
                    .child(bar)
                    .children(tabs.get(chosen).map(|tab| {
                        div().flex().flex_col().gap(sp(2.)).children(
                            self.children(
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
                    .max_w_full()
                    .child(field.w_full().when(*multiline, |field| {
                        field.h_auto().min_h(size::SEARCH_HEIGHT).py(sp(2.))
                    }))
                    .into_any_element()
            }
            Node::Search {
                id,
                placeholder,
                submit,
                focus,
            } => {
                let key = self.key(draft_key(id));
                let draft = self
                    .ui
                    .and_then(|ui| ui.get(&key))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned();
                let placeholder = placeholder.clone().unwrap_or_default();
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
                match self.inputs {
                    Some(inputs) => search_field(
                        &inputs(
                            InputSpec {
                                key,
                                draft,
                                placeholder,
                                multiline: false,
                                keep: true,
                                secret: false,
                                focus: *focus,
                                on_submit,
                            },
                            cx,
                        ),
                        t,
                    ),
                    // Without an editor, what it holds, or what it asks.
                    None if draft.is_empty() => {
                        search_box(placeholder, t).text_color(t.dim)
                    }
                    None => search_box(draft, t),
                }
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
            Node::Qr { text, size } => printed_qr_code(text, *size, t)
                .map_or_else(
                    || {
                        error_line("text too long for a QR code", t)
                            .into_any_element()
                    },
                    IntoElement::into_any_element,
                ),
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
                        .position(gpui::point(
                            gpui::px(self.origin.0),
                            gpui::px(self.origin.1),
                        ))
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
                icon: glyph,
                size,
                wide,
            } => {
                let Some(click) = self.click(Act::Plugin {
                    action: action.clone(),
                    args: args.clone(),
                }) else {
                    return text(label.clone(), Type::SMALL, t.dim)
                        .into_any_element();
                };
                let (kind, ink) = match kind {
                    Kind::Primary => (BtnKind::Primary, t.roles.on_primary),
                    Kind::Plain => (BtnKind::Plain, t.text),
                    Kind::Ghost => (BtnKind::Ghost, t.text_soft),
                };
                let leading = match glyph.as_deref().map(Icon::named) {
                    Some(Some(glyph)) => Some(
                        icon(glyph, IconSize::BASE, ink).into_any_element(),
                    ),
                    Some(None) => {
                        return error_line(
                            format!(
                                "no icon `{}`",
                                glyph.as_deref().unwrap_or_default()
                            ),
                            t,
                        )
                        .into_any_element();
                    }
                    None => None,
                };
                btn_with(
                    leading,
                    label.clone(),
                    None,
                    kind,
                    btn_size(*size, self.compact()),
                    t,
                )
                // A wide one takes the row's width, its word in the
                // middle, as an answer on a phone does.
                .when(*wide, |button| button.w_full().justify_center())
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
            } => {
                let control = seg_control(
                    choices.iter().take(MAX_CHILDREN).enumerate().map(
                        |(n, choice)| {
                            // What the click sends: the piece's `args`, and
                            // the choice's value.
                            let mut sent = match args {
                                Value::Object(args) => args.clone(),
                                _ => Map::new(),
                            };
                            sent.insert(
                                "value".to_owned(),
                                choice.value.clone(),
                            );
                            segment(
                                choice.label.clone(),
                                !picked.is_null() && *picked == choice.value,
                                t,
                            )
                            .id(SharedString::from(format!(
                                "{path}:segment{n}"
                            )))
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
                );
                // A phone keeps them on one line, which scrolls sideways
                // as its tabs do; wider, too many for one line wrap
                // inside the outline.
                if self.compact() {
                    let id = format!("{path}:segments");
                    return div()
                        .max_w_full()
                        .min_w(size::NONE)
                        .child(heiko_ui_kit::probe::scroller(
                            div()
                                .id(SharedString::from(id.clone()))
                                .flex()
                                .overflow_x_scroll()
                                .child(control),
                            id,
                        ))
                        .into_any_element();
                }
                control.flex_wrap().max_w_full().into_any_element()
            }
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
            Node::Bars {
                lit,
                total,
                look,
                marks,
                labels,
            } => {
                let total = *total as usize;
                let marks: Vec<usize> = marks
                    .iter()
                    .take(MAX_CHILDREN)
                    .map(|at| *at as usize)
                    .collect();
                let labels = bar_labels_of(labels);
                let look = match look {
                    BarsLook::Calm => heiko_ui_kit::pieces::BarsLook::Calm,
                    BarsLook::Hot => heiko_ui_kit::pieces::BarsLook::Alert,
                };
                // It takes the room a row gives it, and never less than
                // its bars need.
                div()
                    .flex_1()
                    .min_w(size::BARS_MIN)
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .gap(sp(1.5))
                    .child(bars(*lit as usize, total, look, &marks, t))
                    .when(!labels.is_empty(), |column| {
                        column.child(bar_labels(total, &labels, false, t))
                    })
                    .into_any_element()
            }
            Node::Step {
                tool,
                kind,
                subject,
                receipt,
                state,
                icon,
            } => feed_row(
                step_glyph(*kind, icon.as_deref(), *state, t),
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
            .into_any_element(),
            Node::Figure { text } => figure(text.clone(), t).into_any_element(),
            Node::Invalid { why } => {
                error_line(why.clone(), t).into_any_element()
            }
        }
    }
}

/// A clickable piece's name for tests (`debug_bounds`): its kind and
/// what it says, `button:Save`, `link:Memory`, `switch:Compact idle
/// chats`, `section:Details`, `tab:Rules`, `change:Fix the retry`,
/// `note:A fact`, `segment:Weekly`.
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

/// The labels under a row of bars, as the kit takes them.
fn bar_labels_of(labels: &[BarLabel]) -> Vec<(usize, SharedString)> {
    labels
        .iter()
        .take(MAX_CHILDREN)
        .map(|label| (label.at as usize, label.text.clone().into()))
        .collect()
}
