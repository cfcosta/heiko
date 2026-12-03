//! The chat: messages, tool calls as lines, and what plugins say in
//! between.

use gpui::{
    AnyElement,
    Context,
    Div,
    Hsla,
    IntoElement,
    SharedString,
    Stateful,
    div,
    prelude::*,
    rems,
};
use heiko_ui_kit::syntax::Lang;

use super::{
    Material as _,
    link,
    link_action,
    mark,
    mono,
    rich,
    stamp,
    stop_look,
    stretch::Stretch,
};
use crate::{
    assets::State,
    route::Route,
    theme::{Design as _, Theme, Type, sp, weight},
    view::{
        Dropped,
        Item,
        LandedCard,
        PluginNote,
        RunView,
        Tone,
        ToolCard,
        ToolState,
        proposed_text,
        tokens,
    },
    workspace::Workspace,
};

/// How many calls a folded stretch shows before the row that stands
/// for the rest (ADR 0074).
const SHOWN: usize = 3;

/// How wide the name of a row is on a desktop, in rems.
const NAME: f32 = 10.5;

/// The measure of the chat's words, on a desktop.
const MEASURE: gpui::Rems = rems(45.);

/// Where the turn's line runs, from the left of its gutter, and how big
/// a row's point on it is, in rems.
const LINE: f32 = 0.59375;
const POINT: f32 = 0.4375;

/// How tall a row of the line is.
fn row_height(compact: bool) -> gpui::Rems {
    rems(if compact { 2.25 } else { 2.625 })
}

/// How wide the gutter the line runs in is.
fn gutter(compact: bool) -> gpui::Rems {
    sp(if compact { 6. } else { 12. })
}

/// Where a row meets the turn's line (ADR 0074).
#[derive(Clone, Copy)]
enum Point {
    /// A square in the row's state's color.
    Filled(Hsla),
    /// A row that stands for hidden rows.
    Hollow,
}

/// How an item of the run stands to the turn's line.
enum Line {
    /// Beside the line; a row has a point on it, words have none.
    Beside(AnyElement, Option<Point>),
    /// Across it: the person's message breaks the line.
    Across(AnyElement),
    /// Nothing to draw.
    Nothing,
}

/// What an item is, for the room above it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// What the person or the agent said.
    Words,
    /// What the agent did, or what was said of it: a row of the line.
    Row,
    /// What draws nothing of its own.
    Gap,
}

impl Kind {
    fn of(item: &Item) -> Self {
        match item {
            Item::User(_)
            | Item::Heiko(_)
            | Item::Text(_)
            | Item::Pictures(_) => Self::Words,
            Item::TurnEnd { .. }
            | Item::Stop {
                stop: heiko_agent::event::StopReason::Stop,
                ..
            } => Self::Gap,
            _ => Self::Row,
        }
    }
}

/// `content` beside the turn's line, `above` under what came before:
/// the line runs down the gutter, through the room above too, and
/// `point` sits where the content's first row meets it.
fn on_line(
    content: AnyElement,
    point: Option<Point>,
    above: gpui::Rems,
    t: &Theme,
    compact: bool,
) -> Div {
    let top = rems(above.0 + (row_height(compact).0 - POINT) / 2.);
    div()
        .w_full()
        .flex()
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .w(gutter(compact))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(rems(LINE))
                        .w(gpui::px(1.))
                        .bg(t.border_strong),
                )
                .children(point.map(|point| {
                    let dot = div()
                        .absolute()
                        .left(rems(LINE + 0.03125 - POINT / 2.))
                        .top(top)
                        .size(rems(POINT));
                    match point {
                        Point::Filled(color) => dot.bg(color),
                        Point::Hollow => dot
                            .bg(t.bg)
                            .border_1()
                            .border_color(t.border_strong),
                    }
                })),
        )
        .child(div().flex_1().min_w(rems(0.)).pt(above).child(content))
}

/// A plugin's name as a row says it: `heiko-memory` is `memory`.
fn short(plugin: &str) -> String {
    plugin.strip_prefix("heiko-").unwrap_or(plugin).to_owned()
}

/// The name a row starts with (ADR 0074): a tool's, a plugin's, or what
/// heiko calls the row, in the code face.
fn row_name(name: impl Into<SharedString>, ink: Hsla, compact: bool) -> Div {
    div()
        .flex_shrink_0()
        .min_w(rems(if compact { 6. } else { NAME }))
        .max_w(rems(if compact { 11. } else { 18. }))
        .truncate()
        .typeset(Type::SMALL.mono())
        .font_weight(weight::EMPHASIS)
        .text_color(ink)
        .child(name.into())
}

/// A row of the line: its name, what it `says`, which may take more
/// than one line, and what it ends with.
fn row(
    name: impl Into<SharedString>,
    ink: Hsla,
    says: impl IntoElement,
    ends: Vec<AnyElement>,
    t: &Theme,
    compact: bool,
) -> Div {
    // One line of words stands in the middle of the row's height.
    let pad = rems((row_height(compact).0 - 1.21875) / 2.);
    div()
        .w_full()
        .flex()
        .items_baseline()
        .gap(sp(4.))
        .py(pad)
        .child(row_name(name, ink, compact))
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .typeset(Type::SMALL.leading(1.5))
                .text_color(t.text_soft)
                .child(says),
        )
        .children(ends)
}

/// How a stretch of more than a few calls shows (ADR 0074).
struct Fold {
    /// Whether it shows only its first calls, and the ones that are
    /// loud.
    folded: bool,
    /// Whether it folds when the person has not said.
    default: bool,
    /// How many of its calls a fold hides.
    hidden: usize,
    /// Its first call's id, which names it.
    first: String,
}

/// Whether the call of `card` shows in a folded stretch whatever its
/// place: it failed, was refused or flagged, or is still going.
fn loud(card: &ToolCard) -> bool {
    super::stretch::failed(card)
        || matches!(card.state, ToolState::Running | ToolState::Flagged { .. })
}

/// How `stretch` folds, when it is long enough to.
fn fold(ws: &Workspace, run: &RunView, stretch: Stretch) -> Option<Fold> {
    let calls: Vec<&ToolCard> =
        stretch.calls(&run.items).map(|(_, card)| card).collect();
    let hidden = calls.iter().skip(SHOWN).filter(|card| !loud(card)).count();
    if calls.len() <= SHOWN + 1 || hidden == 0 {
        return None;
    }
    let first = calls.first()?.call_id.clone();
    let default = stretch.folds_by_default(&run.items);
    Some(Fold {
        folded: ws.stretch_folded(&run.id, &first, default),
        default,
        hidden,
        first,
    })
}

/// The row a long stretch ends with: how many calls its fold hides,
/// or the way to fold it again.
fn fold_row(
    run: &RunView,
    fold: &Fold,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let (run_id, first, folded) =
        (run.id.clone(), fold.first.clone(), fold.folded);
    let says = if folded {
        format!("{} more", fold.hidden)
    } else {
        "fewer".to_owned()
    };
    div()
        .id(SharedString::from(format!("stretch-{first}")))
        .min_h(row_height(compact))
        .flex()
        .items_center()
        .cursor_pointer()
        .typeset(Type::SMALL)
        .text_color(t.muted)
        .hover(|style| style.underline())
        .child(says)
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.toggle_stretch(&run_id, &first, folded, cx)
        }))
}

/// The run's item at `index`, as the transcript lays it out (ADR 0074):
/// the transcript is a list that builds only the items in view. What
/// the agent did is a row on the turn's line, what it said stands
/// beside the line, and the person's message breaks it. `compact` is
/// the phone layout.
pub fn item(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let edge = sp(if compact { 4. } else { 7. });
    // Past the items, the landing card, while a landing is open, where
    // a landed chat's work went, or a main chat's card for its last push.
    if index == run.items.len() {
        let card = match run.ending {
            Some(_) => super::ending::landed_card(ws, run, t, cx),
            None => super::interrupted::card(run, t, cx)
                .or_else(|| super::landing::card(ws, run, t, cx)),
        };
        // A main chat's: what waits to land on it, and conflicts left
        // on it.
        let queue = super::queue::cards(ws, run, t, cx);
        // The model asked and nothing back yet: it reasons.
        let open =
            matches!(run.items.last(), Some(Item::Thinking { secs: None, .. }));
        // Under words it stands apart; under a row it is the next row.
        let after_words = run
            .items
            .iter()
            .rev()
            .map(Kind::of)
            .find(|kind| *kind != Kind::Gap)
            == Some(Kind::Words);
        let waiting =
            ws.reasoning_for(&run.id).filter(|_| !open).map(|waited| {
                on_line(
                    reasoning("", None, Some(waited), Vec::new(), t, compact)
                        .into_any_element(),
                    Some(Point::Filled(t.green)),
                    sp(if after_words { 7. } else { 0. }),
                    t,
                    compact,
                )
            });
        let cards: Vec<Div> = queue
            .into_iter()
            .chain(card)
            .chain(super::push::card(ws, run, t, cx))
            .map(|card| card.w_full())
            .collect();
        let cards = (!cards.is_empty()).then(|| {
            let cards = div()
                .w_full()
                .flex()
                .flex_col()
                .gap(sp(4.))
                .children(cards)
                .into_any_element();
            // An empty chat has no line for its cards to stand on.
            if run.items.is_empty() {
                div().w_full().pt(sp(3.)).child(cards)
            } else {
                on_line(cards, None, sp(7.), t, compact)
            }
        });
        return column(
            div()
                .pb(edge)
                .w_full()
                .flex()
                .flex_col()
                .children(waiting)
                .children(cards),
            compact,
        )
        .into_any_element();
    }
    let Some(item) = run.items.get(index) else {
        return div().into_any_element();
    };
    // A call its plugin folded into a later one's note draws nothing,
    // and neither does the wordless reasoning that led to it.
    let folded_at = |at: usize| match run.items.get(at) {
        Some(Item::Tool(card)) => folded(ws, run, card),
        _ => None,
    };
    let nothing = match item {
        Item::Tool(_) => folded_at(index) == Some(Folded::Away),
        Item::Thinking {
            text,
            secs: Some(_),
        } if text.is_empty() => folded_at(index + 1) == Some(Folded::Away),
        _ => false,
    };
    // The stretch of calls the item is in, and how it folds: a long
    // one shows its first calls, the loud ones, and a row for the rest.
    let stretch = Stretch::around(&run.items, index);
    let fold = stretch.and_then(|stretch| fold(ws, run, stretch));
    let hidden = match (stretch, &fold) {
        (Some(stretch), Some(fold)) if fold.folded => {
            let shown = stretch.calls(&run.items).nth(SHOWN - 1);
            shown.is_some_and(|(last_shown, _)| index > last_shown)
                && !matches!(item, Item::Tool(card) if loud(card))
        }
        _ => false,
    };
    let fold_row = fold
        .filter(|fold| {
            stretch.is_some_and(|stretch| stretch.last == index)
                && (fold.folded || fold.default)
        })
        .map(|fold| {
            on_line(
                fold_row(run, &fold, t, compact, cx).into_any_element(),
                Some(Point::Hollow),
                sp(0.),
                t,
                compact,
            )
        });
    // Rows that follow one another touch; words stand apart from rows
    // and from one another. What draws nothing takes no room.
    let kind = Kind::of(item);
    let before = (0..index)
        .rev()
        .filter(|at| folded_at(*at) != Some(Folded::Away))
        .map(|at| Kind::of(&run.items[at]))
        .find(|kind| *kind != Kind::Gap);
    let above = match (before, kind) {
        (_, Kind::Gap) | (Some(Kind::Row), Kind::Row) => sp(0.),
        (None, _) => edge,
        (Some(Kind::Words), Kind::Words) => sp(4.),
        _ => sp(7.),
    };
    // The line starts under the person's first message.
    let turn_before = run.items[..index]
        .iter()
        .any(|item| matches!(item, Item::User(_)));
    let line = if nothing || hidden {
        Line::Nothing
    } else {
        item_line(ws, run, index, item, t, compact, cx)
    };
    let drawn = match line {
        // Before the person's first message there is no line yet.
        Line::Beside(content, _) if !turn_before => {
            Some(div().w_full().pl(gutter(compact)).pt(above).child(content))
        }
        Line::Beside(content, point) => {
            Some(on_line(content, point, above, t, compact))
        }
        // The line runs through the room above the message, then stops
        // at it.
        Line::Across(block) => Some(
            div()
                .w_full()
                .flex()
                .flex_col()
                .when(turn_before, |message| {
                    message.child(on_line(
                        div().into_any_element(),
                        None,
                        sp(9.),
                        t,
                        compact,
                    ))
                })
                .when(!turn_before, |message| message.pt(above))
                .child(block),
        ),
        Line::Nothing => None,
    };
    if drawn.is_none() && fold_row.is_none() {
        return div().into_any_element();
    }
    column(
        div()
            .w_full()
            .flex()
            .flex_col()
            .children(drawn)
            .children(fold_row),
        compact,
    )
    .into_any_element()
}

/// `content` in the chat's column.
fn column(content: Div, compact: bool) -> Div {
    super::chat_column(compact).child(
        content.when(!compact, |content| content.max_w(super::CHAT_COLUMN)),
    )
}

/// How `item` draws, and how it stands to the turn's line.
fn item_line(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    item: &Item,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Line {
    let quiet = Some(Point::Filled(t.border_strong));
    let words = |words: AnyElement| Line::Beside(words, None);
    match item {
        // A plugin that reads the message as its own draws it.
        Item::User(text) => ws
            .drawn(
                heiko_ui_plugin::points::USER_MESSAGE,
                &heiko_ui_plugin::points::AtMessage {
                    run: run.info(),
                    text: text.clone(),
                    index,
                },
                cx,
            )
            .into_iter()
            .next()
            .map_or_else(
                || Line::Across(user(text, t, compact).into_any_element()),
                words,
            ),
        Item::Pictures(pictures) => words(
            self::pictures(ws, run, pictures, t, compact, cx)
                .into_any_element(),
        ),
        Item::Text(text) => words(
            div()
                .w_full()
                .when(!compact, |words| words.max_w(MEASURE))
                .typeset(Type::TITLE.leading(1.7))
                .text_color(t.text)
                .child(super::markdown(
                    &format!("{}-{index}", run.id.0),
                    text,
                    t.text,
                    t,
                ))
                .into_any_element(),
        ),
        Item::Thinking { text, secs } => {
            let live = (secs.is_none() && index + 1 == run.items.len())
                .then(|| ws.reasoning_for(&run.id))
                .flatten();
            let point = if live.is_some() {
                t.green
            } else {
                t.border_strong
            };
            Line::Beside(
                thinking(ws, run, index, text, *secs, live, t, compact, cx)
                    .into_any_element(),
                Some(Point::Filled(point)),
            )
        }
        Item::TurnEnd { turn } => {
            words(turn_end(ws, run, *turn, t, compact, cx).into_any_element())
        }
        Item::Tool(card) => {
            let (call, point) = tool(ws, run, card, t, compact, cx);
            Line::Beside(call.into_any_element(), point)
        }
        Item::Plugin(note) => {
            let point = match note.tone {
                Tone::Danger | Tone::Warn => t.tone(note.tone),
                _ => t.border_strong,
            };
            Line::Beside(
                plugin_note(ws, run, index, note, t, compact, cx)
                    .into_any_element(),
                Some(Point::Filled(point)),
            )
        }
        Item::Anchor { plugin, key, by } => {
            let at = heiko_ui_plugin::points::AtAnchor {
                run: run.info(),
                key: key.clone(),
                index,
            };
            let said = ws.drawn_of(
                plugin,
                heiko_ui_plugin::points::TRANSCRIPT,
                &at,
                cx,
            );
            if said.is_empty() {
                return Line::Nothing;
            }
            let by = by.as_deref().unwrap_or(plugin);
            Line::Beside(
                said_by(by, said, t, compact).into_any_element(),
                quiet,
            )
        }
        Item::Landed(card) if card.recovered => Line::Beside(
            div()
                .flex()
                .flex_col()
                .child(super::interrupted::finished_landing(&card.title, t))
                .child(landed(ws, run, card, t, compact, cx))
                .into_any_element(),
            quiet,
        ),
        Item::Landed(card) => Line::Beside(
            landed(ws, run, card, t, compact, cx).into_any_element(),
            quiet,
        ),
        Item::ForkReady { fork } => {
            match fork_ready(ws, run, fork, t, compact, cx) {
                Some(fork) => Line::Beside(fork.into_any_element(), quiet),
                None => Line::Nothing,
            }
        }
        // heiko's own message, unless a plugin reads it as its own (an
        // agent's events).
        Item::Heiko(text) => words(
            ws.drawn(
                heiko_ui_plugin::points::USER_MESSAGE,
                &heiko_ui_plugin::points::AtMessage {
                    run: run.info(),
                    text: text.clone(),
                    index,
                },
                cx,
            )
            .into_iter()
            .next()
            .unwrap_or_else(|| {
                heiko_message(text, t, compact).into_any_element()
            }),
        ),
        // The plugin that named its rewrite draws it.
        Item::Rewrite {
            plugin,
            tokens,
            key,
            idle,
        } => {
            let drawn = key.as_ref().and_then(|key| {
                ws.drawn_of(
                    plugin,
                    heiko_ui_plugin::points::REWRITE,
                    &heiko_ui_plugin::points::AtRewrite {
                        run: run.info(),
                        key: key.clone(),
                        tokens: *tokens,
                        index,
                    },
                    cx,
                )
                .into_iter()
                .next()
            });
            let rewrite = match drawn {
                Some(drawn) => said_by(plugin, vec![drawn], t, compact),
                None => rewrite(plugin, *tokens, *idle, t, compact),
            };
            Line::Beside(rewrite.into_any_element(), quiet)
        }
        Item::Retry {
            attempt,
            delay,
            error,
        } => Line::Beside(
            row(
                "retry",
                t.roles.live,
                format!(
                    "attempt {attempt} in {:.1} s · {error}",
                    delay.as_secs_f32()
                ),
                Vec::new(),
                t,
                compact,
            )
            .into_any_element(),
            Some(Point::Filled(t.roles.live)),
        ),
        // A conversation that stopped by itself waits for the next
        // message: nothing to say.
        Item::Stop {
            stop: heiko_agent::event::StopReason::Stop,
            ..
        } => Line::Nothing,
        Item::Stop {
            stop,
            turns,
            tokens: used,
            ..
        } => {
            let (color, label) = stop_look(stop, t);
            let failed =
                !matches!(stop, heiko_agent::event::StopReason::Cancelled);
            Line::Beside(
                row(
                    "run",
                    if failed { color } else { t.text },
                    div().text_color(color).child(label),
                    vec![
                        mono(
                            format!("{turns} turns · {} tokens", tokens(*used)),
                            Type::CAPTION,
                            t.muted,
                        )
                        .flex_shrink_0()
                        .into_any_element(),
                    ],
                    t,
                    compact,
                )
                .into_any_element(),
                Some(Point::Filled(if failed {
                    color
                } else {
                    t.border_strong
                })),
            )
        }
    }
}

/// What a plugin drew for the chat, as a row under its name.
fn said_by(
    plugin: &str,
    said: Vec<AnyElement>,
    t: &Theme,
    compact: bool,
) -> Div {
    row(
        short(plugin),
        t.text,
        div().flex().flex_col().gap(sp(2.)).children(said),
        Vec::new(),
        t,
        compact,
    )
}

/// What the person wrote (ADR 0074): a raised block across the turn's
/// line, their words at the answers' size in the bright ink, under a
/// small `you`. Attached files show as their names, not their content.
fn user(text: &str, t: &Theme, compact: bool) -> Div {
    let (said, files) = split_attachments(text);
    div()
        .w_full()
        .bg(t.raised)
        .pl(gutter(compact))
        .pr(sp(if compact { 4. } else { 6. }))
        .py(sp(4.5))
        .flex()
        .flex_col()
        .gap(sp(1.5))
        .child(mono("you", Type::CAPTION, t.blue))
        .child(
            div()
                .when(!compact, |said| said.max_w(MEASURE))
                .typeset(Type::TITLE.leading(1.6))
                .text_color(t.bright)
                .child(rich(said, t.bright, t)),
        )
        .when(!files.is_empty(), |said| {
            said.child(
                div().flex().flex_wrap().gap(sp(2.)).pt(sp(1.5)).children(
                    files.into_iter().map(|name| {
                        mono(name.to_owned(), Type::CAPTION, t.text_soft)
                            .px(sp(2.5))
                            .py(sp(0.75))
                            .border_1()
                            .border_color(t.border_strong)
                    }),
                ),
            )
        })
}

/// How tall a picture the person sent is drawn in the transcript.
const PICTURE: f32 = 12.;

/// The images the person sent with the message above, under it: each
/// as the window has it, fetched from the host the first time.
fn pictures(
    ws: &Workspace,
    run: &RunView,
    pictures: &[crate::view::Picture],
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Div {
    let height = rems(if compact { PICTURE * 0.75 } else { PICTURE });
    div().flex().flex_wrap().gap(sp(4.)).pb(sp(1.)).children(
        pictures.iter().map(|picture| {
            let frame = div().h(height).bg(t.card).lifted(t);
            match ws.picture(&run.id, picture, cx) {
                crate::pictures::Shown::Ready(image) => frame.child(
                    gpui::img(image)
                        .h(height)
                        .max_w(rems(if compact { 18. } else { 28. }))
                        .object_fit(gpui::ObjectFit::Contain),
                ),
                crate::pictures::Shown::Waiting(_) => frame
                    .w(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mono("image", Type::MICRO, t.dim)),
                crate::pictures::Shown::Failed(why) => frame
                    .w(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(sp(2.))
                    .child(
                        div()
                            .typeset(Type::MICRO)
                            .text_color(t.muted)
                            .text_center()
                            .child(format!("Not available: {why}")),
                    ),
            }
        }),
    )
}

/// A message's own words, and the names of the files attached after
/// them.
fn split_attachments(text: &str) -> (&str, Vec<&str>) {
    const MARK: &str = "\n\n<attached file=\"";
    let Some(start) = text.find(MARK) else {
        return (text, Vec::new());
    };
    let names = text[start..]
        .match_indices("<attached file=\"")
        .filter_map(|(at, open)| {
            let rest = &text[start + at + open.len()..];
            rest.find('"').map(|end| &rest[..end])
        })
        .collect();
    (&text[..start], names)
}

/// Where one turn ends. Nothing shows there; on a desktop, hovering the
/// gap offers a fork from that turn. A phone forks from the run's sheet.
fn turn_end(
    ws: &Workspace,
    run: &RunView,
    turn: u32,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let group = SharedString::from(format!("turn-{turn}"));
    let forkable = !compact && ws.can_fork_at(run, turn);
    let id = run.id.clone();
    div().relative().when(forkable, |gap| {
        gap.child(
            div()
                .group(group.clone())
                .absolute()
                .right_0()
                .top(rems(-0.625))
                .h(rems(1.25))
                .w(rems(15.))
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .id(SharedString::from(format!("fork-at-{turn}")))
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(link(format!("Fork from turn {turn}"), t))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.fork_from(&id, turn, window, cx)
                        })),
                ),
        )
    })
}

/// The model's reasoning, as a row of the line with a way to read it;
/// open, its words under the row.
#[allow(clippy::too_many_arguments)]
fn thinking(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    text: &str,
    secs: Option<u64>,
    live: Option<std::time::Duration>,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Div {
    let open = ws.note_open(&run.id, index);
    let ends = if text.trim().is_empty() {
        Vec::new()
    } else {
        let run_id = run.id.clone();
        vec![
            div()
                .id(SharedString::from(format!("reasoning-{index}")))
                .flex_shrink_0()
                .typeset(Type::SMALL)
                .child(link_action(if open { "fold" } else { "open" }, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_note(&run_id, index, cx)
                }))
                .into_any_element(),
        ]
    };
    // While it goes, its latest line shows under the fold.
    let latest = live
        .filter(|_| !open)
        .and_then(|_| {
            text.lines().map(str::trim).rfind(|line| !line.is_empty())
        })
        .map(|line| line.chars().take(400).collect::<String>());
    let under = |words: String, ink: Hsla| {
        div()
            .pl(rems(if compact { 0. } else { NAME + 1. }))
            .pb(sp(2.5))
            .typeset(Type::SMALL.leading(1.6))
            .text_color(ink)
            .child(words)
    };
    div()
        .flex()
        .flex_col()
        .child(reasoning(text, secs, live, ends, t, compact))
        .when_some(latest, |fold, line| {
            fold.child(under(line, t.muted).truncate())
        })
        .when(open, |fold| {
            fold.child(under(text.trim().to_owned(), t.text_soft))
        })
}

/// The reasoning's row: while it goes (`live`, how long it has), the
/// working mark, the seconds and the words so far; once it ended, how
/// long it took and how many words it had.
fn reasoning(
    text: &str,
    secs: Option<u64>,
    live: Option<std::time::Duration>,
    ends: Vec<AnyElement>,
    t: &Theme,
    compact: bool,
) -> Div {
    let words = text.split_whitespace().count();
    let mut parts = vec![
        if live.is_some() {
            "Reasoning"
        } else {
            "Reasoned"
        }
        .to_owned(),
    ];
    if let Some(secs) = live.map(|waited| waited.as_secs()).or(secs) {
        parts.push(duration(secs));
    }
    match words {
        0 => {}
        1 => parts.push("1 word".to_owned()),
        _ => parts.push(format!("{words} words")),
    }
    let said = match parts.split_first() {
        Some((word, [])) => word.clone(),
        Some((word, rest)) => format!("{word} {}", rest.join(" · ")),
        None => String::new(),
    };
    let says = div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .when(live.is_some(), |says| says.child(mark(State::Working, t)))
        .child(said);
    row("reasoning", t.text, says, ends, t, compact)
}

/// `secs` for a person: `18 s`, `2 m 05 s`.
fn duration(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs} s"),
        _ => format!("{} m {:02} s", secs / 60, secs % 60),
    }
}

/// How a call its plugin folded into a note draws, in place of its
/// line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Folded {
    /// Nothing at all: a later call's note stands for it.
    Away,
    /// Only what its plugin draws under it: the note.
    Note,
}

/// Whether the call `card` has no line of its own, and what is left of
/// it: its plugin's step is lineless. A call that was
/// refused, flagged or dropped, or that a plugin put a badge on, keeps
/// its line.
fn folded(ws: &Workspace, run: &RunView, card: &ToolCard) -> Option<Folded> {
    use heiko_ui_plugin::points;
    if card.dropped.is_some()
        || matches!(
            card.state,
            ToolState::Blocked { .. } | ToolState::Flagged { .. }
        )
    {
        return None;
    }
    let (_, view) = ws
        .card_contributions(points::CARD, run, card)
        .into_iter()
        .next()?;
    if !view.lineless
        || !ws
            .card_contributions(points::CARD_BADGE, run, card)
            .is_empty()
    {
        return None;
    }
    let under = view.body.is_some()
        || !ws
            .card_contributions(points::CARD_BODY, run, card)
            .is_empty();
    Some(if under { Folded::Note } else { Folded::Away })
}

/// A tool call, as a row of the line (ADR 0074), and its point: the
/// tool's name as the model called it, and what it acted on. The line ends with nothing unless there
/// is something to act on or to worry about: how much it changed, a
/// stamp that warns, why it failed, that it waits, its action and its
/// badges; on a phone those go under the line. Its body, when open,
/// sits under it on a flat band. A refused call shows what it
/// proposed. A call whose step is lineless has no line: only what the
/// plugin draws under it shows.
fn tool(
    ws: &Workspace,
    run: &RunView,
    card: &ToolCard,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> (Div, Option<Point>) {
    let dropped = card.dropped.is_some();
    let card_origin = crate::plugins::Origin {
        run: Some(run.id.clone()),
        params: std::collections::BTreeMap::new(),
    };
    // The tool's own plugin draws the card; a call a rewrite dropped
    // shows only its arguments.
    let (drew, view) = ws
        .card_contributions(heiko_ui_plugin::points::CARD, run, card)
        .into_iter()
        .next()
        .filter(|_| !dropped)
        .map_or((None, Default::default()), |(plugin, view)| {
            (Some(plugin), view)
        });
    // The card's trees, drawn with the plugin that gave them.
    let mut part = |name: &str, node: Option<heiko_ui_plugin::tree::Node>| {
        let (plugin, node) = (drew?, node?);
        let id = format!("{plugin}-card-{}-{name}", card.call_id);
        Some(ws.plugin_tree(plugin, &id, &node, card_origin.clone(), cx))
    };
    let headless = view.lineless;
    // A form shows its peek until the person asks for all of it.
    let whole = ws.card_whole(&run.id, &card.call_id);
    let drawn = view
        .body
        .as_ref()
        .map(|body| (body.draw(whole, compact), body.folds(), body.inset()));
    let (folding, inset) = drawn
        .as_ref()
        .map_or((false, false), |(_, folds, inset)| (*folds, *inset));
    let (body_node, rest) = match drawn {
        Some((drawn, ..)) => (Some(drawn.node), drawn.rest),
        None => (None, None),
    };
    let body_tree = part("body", body_node);
    let action = part("action", view.action.clone());
    // What the line ends with: how much the call changed, and the
    // stamps that warn. Counts and measures are a click away.
    let changed = view.receipt.iter().find_map(|receipt| match receipt {
        heiko_ui_plugin::step::Receipt::Diff { .. } => Some(receipt.text()),
        _ => None,
    });
    let warns = {
        use heiko_ui_plugin::{
            step::Receipt,
            tree::{Ink, Node},
        };
        let pieces: Vec<Node> = view
            .receipt
            .iter()
            .filter_map(|receipt| match receipt {
                Receipt::Stamp {
                    text,
                    tone: tone @ (Ink::Warn | Ink::Bad),
                } => Some(Node::Stamp {
                    label: text.clone(),
                    tone: *tone,
                }),
                _ => None,
            })
            .collect();
        // A row of pieces takes the width it is given: here, its own.
        (!pieces.is_empty())
            .then(|| part("shape", Some(Node::row(pieces))))
            .flatten()
            .map(|stamps| {
                div().flex_shrink_0().child(stamps).into_any_element()
            })
    };
    let card_body = body_tree.map(|body| {
        let more = rest.map(|rest| {
            let (run_id, call_id) = (run.id.clone(), card.call_id.clone());
            div()
                .id(SharedString::from(format!("more-{}", card.call_id)))
                .pt(sp(1.5))
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(mono(rest.label(), Type::SMALL, t.blue))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_card_whole(&run_id, &call_id, cx)
                }))
        });
        div()
            .flex()
            .flex_col()
            .child(body)
            .children(more)
            .into_any_element()
    });
    let badges =
        ws.draw_card_point(heiko_ui_plugin::points::CARD_BADGE, run, card, cx);
    let blocked = matches!(card.state, ToolState::Blocked { .. });
    let lineless = headless
        && badges.is_empty()
        && !blocked
        && !matches!(card.state, ToolState::Flagged { .. });
    // What plugins draw under a call. Under a refused one it is the
    // verdict of the plugin that refused it: a row's first piece says
    // why, and the rest measure it, beside that.
    let mut extras = Vec::new();
    let (mut why, mut measure) = (Vec::new(), Vec::new());
    if blocked {
        use heiko_ui_plugin::tree::Node;
        let found = ws.card_contributions(
            heiko_ui_plugin::points::CARD_BODY,
            run,
            card,
        );
        for (n, (plugin, node)) in found.into_iter().enumerate() {
            let mut draw = |name: usize, node: &Node| {
                let id =
                    format!("{plugin}-verdict-{}-{n}-{name}", card.call_id);
                ws.plugin_tree(plugin, &id, node, card_origin.clone(), cx)
            };
            match &node {
                Node::Row { children } if children.len() > 1 => {
                    for (m, child) in children.iter().enumerate() {
                        let drawn = draw(m, child);
                        if m == 0 {
                            why.push(drawn);
                        } else {
                            measure.push(drawn);
                        }
                    }
                }
                whole => why.push(draw(0, whole)),
            }
        }
    } else {
        extras = ws.draw_card_point(
            heiko_ui_plugin::points::CARD_BODY,
            run,
            card,
            cx,
        );
    }

    let failed =
        view.failed.is_some() || matches!(card.state, ToolState::Failed(_));
    let waits = view.waits;
    // A body that folds starts closed; its line opens it.
    let folds = folding && card_body.is_some();
    let open = !folds || ws.card_open(&run.id, &card.call_id);
    // Color on a call means state: red for one that failed or was
    // refused, orange for one that waits on the person. Its point says
    // the same, and is bright while its body is open.
    let (name, point) = if blocked || failed {
        (t.red, t.red)
    } else if waits {
        (t.roles.live, t.roles.live)
    } else if folds && open {
        (t.bright, t.bright)
    } else {
        (t.text, t.border_strong)
    };
    let summary = {
        let subject = view.subject.clone().unwrap_or_default();
        div()
            .flex_1()
            .min_w(rems(0.))
            .truncate()
            .typeset(Type::SMALL)
            .text_color(if folds && open { t.bright } else { t.text_soft })
            .child(subject)
            .when(card.dropped == Some(Dropped::Call), |s| {
                s.line_through().text_color(t.muted)
            })
            .into_any_element()
    };
    let label: Option<AnyElement> = match (&view.failed, &card.state) {
        // A failed call whose stamp already says how it ended (`exit
        // 100`) says it once.
        (Some(failure), _) => (blocked || warns.is_none()).then(|| {
            stamp(failure.clone(), Tone::Danger, t).into_any_element()
        }),
        (None, ToolState::Done { .. }) => changed
            .as_deref()
            .map(|text| result_label(text, t.muted, t).into_any_element()),
        (None, ToolState::Running) if waits => {
            Some(label("waits on you".into(), t.roles.live).into_any_element())
        }
        (None, _) => Some(state_label(card, t.muted, t).into_any_element()),
    };
    // What came back ends the line; on a phone it goes under the line,
    // so the arguments keep the line's width.
    let came: Vec<AnyElement> = label
        .into_iter()
        .chain(warns)
        .chain(action)
        .chain(badges)
        .collect();
    let (at_end, under) = if compact {
        (Vec::new(), came)
    } else {
        (came, Vec::new())
    };
    let under = (!under.is_empty()).then(|| {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(sp(3.))
            .pb(sp(1.5))
            .children(under)
    });
    let header = div()
        .id(SharedString::from(format!("tool-{}", card.call_id)))
        .flex()
        .items_center()
        .gap(sp(4.))
        .min_h(row_height(compact))
        .child(row_name(card.tool.clone(), name, compact))
        .child(summary)
        .children(at_end)
        // The whole line opens and closes what folds under it.
        .when(folds, |row| {
            let run_id = run.id.clone();
            let call_id = card.call_id.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_card(&run_id, &call_id, cx)
                }))
        });

    let body: Option<AnyElement> = match &card.state {
        ToolState::Blocked { reason, .. } => Some(
            blocked_body(card, reason, why, measure, t, compact)
                .into_any_element(),
        ),
        ToolState::Flagged { .. } => None,
        _ => card_body.filter(|_| open).map(|body| {
            div().w_full().mb(sp(3.)).child(body).into_any_element()
        }),
    };

    // What a plugin cut from the result, and the file that holds the
    // whole output, which opens with the system's application; unless
    // the body says it itself.
    let cut = card.cut.as_ref().filter(|_| !dropped && !inset).map(|cut| {
        let path = std::path::PathBuf::from(&cut.archive);
        div()
            .flex()
            .items_center()
            .gap(sp(2.))
            .min_w(rems(0.))
            .pb(sp(1.5))
            .child(
                mono(
                    format!("{} · full output", cut.label()),
                    Type::MICRO,
                    t.dim,
                )
                .flex_shrink_0(),
            )
            .when(!compact, |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!(
                            "archive-{}",
                            card.call_id
                        )))
                        .flex_1()
                        .min_w(rems(0.))
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .child(
                            mono(cut.archive.clone(), Type::MICRO, t.blue)
                                .truncate(),
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.open_with_system(&path)
                        })),
                )
            })
    });

    if lineless {
        let note = div()
            .flex()
            .flex_col()
            .gap(sp(2.))
            .py(sp(2.))
            .children(body)
            .children(extras);
        return (note, None);
    }
    let below = div()
        .flex()
        .flex_col()
        .children(under)
        .children(body)
        .children(cut)
        .children(extras);
    let call = div()
        .flex()
        .flex_col()
        .when(dropped, |card| card.opacity(0.7))
        // The one loud thing: a call that waits stands on a raised
        // ground.
        .when(waits, |card| {
            card.my(sp(2.)).px(sp(4.)).py(sp(1.5)).bg(t.raised)
        })
        .child(header)
        .child(below);
    (call, Some(Point::Filled(point)))
}

/// A child run's landing, in its parent's chat: a row that says what
/// came, and what is left to resolve under it. The child's title opens
/// its closed chat.
fn landed(
    ws: &Workspace,
    run: &RunView,
    card: &LandedCard,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Div {
    let from = card.from.clone();
    let count = match card.changes.len() {
        1 => "1 change".to_owned(),
        n => format!("{n} changes"),
    };
    div()
        .flex()
        .flex_col()
        .child(
            div()
                // A chat that goes on lands more than once (ADR 0034):
                // each card by its newest change.
                .id(SharedString::from(format!(
                    "landed-{}-{}",
                    card.from.0,
                    card.changes
                        .first()
                        .map_or("", |change| change.commit_id.as_str())
                )))
                .cursor_pointer()
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.navigate(Route::Run(from.clone()), cx)
                }))
                .child(row(
                    "landed",
                    t.text,
                    div().text_color(t.bright).child(card.title.clone()),
                    vec![
                        mono(count, Type::CAPTION, t.muted)
                            .flex_shrink_0()
                            .into_any_element(),
                    ],
                    t,
                    compact,
                )),
        )
        .when(
            !card.changes.is_empty() || !card.conflicts.is_empty(),
            |note| {
                let at = heiko_ui_plugin::points::AtChanges {
                    run: run.info(),
                    changes: card.changes.clone(),
                };
                note.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(sp(2.))
                        .pl(rems(if compact { 0. } else { NAME + 1. }))
                        .pb(sp(3.))
                        .children(ws.drawn(
                            heiko_ui_plugin::points::CHANGES,
                            &at,
                            cx,
                        ))
                        .when(!card.conflicts.is_empty(), |body| {
                            body.child(div().text_color(t.red).child(format!(
                                "Conflicts in {}: the next turn resolves them.",
                                card.conflicts.join(", ")
                            )))
                        }),
                )
            },
        )
}

/// A message heiko sent to start a turn itself (ADR 0014): resolving what
/// a landing or a merge left in conflict. As the person's messages are,
/// under a small `heiko`.
fn heiko_message(text: &str, t: &Theme, compact: bool) -> Div {
    div()
        .w_full()
        .when(!compact, |message| message.max_w(MEASURE))
        .flex()
        .flex_col()
        .gap(sp(1.))
        .child(mono("heiko", Type::CAPTION, t.blue))
        .child(
            div()
                .typeset(Type::SUBTITLE.leading(1.6))
                .child(crate::ui::prose(text, t.text_soft, t)),
        )
}

/// A finished fork, waiting in its parent's chat: a row that says what
/// it is, and Land or Drop under it. A closed fork (landed or dropped)
/// shows nothing.
fn fork_ready(
    ws: &Workspace,
    run: &RunView,
    fork: &heiko_agent::tool::RunId,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Option<Div> {
    let view = ws.run(fork).filter(|_| !ws.is_closed(fork))?;
    let (open, compare) = (fork.clone(), fork.clone());
    let main = run.id.clone();
    let under = || {
        div()
            .pl(rems(if compact { 0. } else { NAME + 1. }))
            .pb(sp(2.5))
    };
    let fork = div()
        .flex()
        .flex_col()
        .child(row(
            "fork",
            t.text,
            div().text_color(t.bright).child(view.title.clone()),
            vec![
                mono(
                    format!("finished · turn {}", view.turn),
                    Type::CAPTION,
                    t.muted,
                )
                .flex_shrink_0()
                .into_any_element(),
            ],
            t,
            compact,
        ))
        .children(
            super::landing::controls(ws, view, t, cx)
                .map(|controls| under().child(controls)),
        )
        .child(
            under()
                .flex()
                .gap(sp(4.))
                .typeset(Type::SMALL)
                .child(
                    div()
                        .id(SharedString::from(format!("fork-chat-{fork}")))
                        .child(link_action("open its chat", t))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.navigate(Route::Run(open.clone()), cx)
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("fork-compare-{fork}")))
                        .child(link_action("compare", t))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.navigate(
                                Route::Compare {
                                    main: main.clone(),
                                    fork: compare.clone(),
                                },
                                cx,
                            )
                        })),
                ),
        );
    Some(fork)
}

/// What came back, at the end of a call's line.
fn label(text: String, color: Hsla) -> Div {
    mono(text, Type::SMALL, color)
        .flex_shrink_0()
        .max_w(rems(16.25))
        .truncate()
}

/// A result at the end of a call's line: its counts of lines added
/// (`+3`) in green and removed (`−1`) in red, the rest in `quiet`.
fn result_label(text: &str, quiet: Hsla, t: &Theme) -> Div {
    let count = |word: &str, signs: &[char]| {
        word.strip_prefix(signs).is_some_and(|digits| {
            !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
        })
    };
    div()
        .flex()
        .items_baseline()
        .flex_shrink_0()
        .gap(sp(1.5))
        .max_w(rems(16.25))
        .overflow_hidden()
        .whitespace_nowrap()
        .children(text.split_whitespace().map(|word| {
            let color = if count(word, &['+']) {
                t.green
            } else if count(word, &['−', '-']) {
                t.red
            } else {
                quiet
            };
            mono(word.to_owned(), Type::SMALL, color).flex_shrink_0()
        }))
}

/// How a call stands, at the end of its line, when its plugin says
/// nothing else there.
fn state_label(card: &ToolCard, quiet: Hsla, t: &Theme) -> Div {
    match &card.state {
        ToolState::Running => label("running".into(), t.roles.live),
        ToolState::Done { summary } => {
            result_label(summary.as_deref().unwrap_or_default(), quiet, t)
        }
        ToolState::Failed(error) => label(error.clone(), t.red),
        ToolState::Blocked { plugin, .. } => {
            label(format!("✕ refused by {}", short(plugin)), t.red)
        }
        ToolState::Flagged { .. } => {
            label("ran · flagged for review".into(), t.roles.live)
        }
    }
}

/// Under a refused call's line: what the model proposed on a flat
/// dark-red band, then why. The plugin that refused it says `why` and
/// draws its `measure` beside that; when it draws nothing, the reason
/// the model got back stands there. On a phone they go one under the
/// other.
fn blocked_body(
    card: &ToolCard,
    reason: &str,
    why: Vec<AnyElement>,
    measure: Vec<AnyElement>,
    t: &Theme,
    compact: bool,
) -> Div {
    let proposed = proposed_text(card.args()).join("\n");
    let lang = card
        .args()
        .get("path")
        .and_then(serde_json::Value::as_str)
        .and_then(Lang::of_path);
    let went = || {
        div()
            .typeset(Type::SMALL)
            .text_color(t.dim)
            .child("The reason went back to the model.")
    };
    let said = div()
        .when(!compact, |column| column.flex_1())
        .min_w(rems(0.))
        .flex()
        .flex_col()
        .gap(sp(1.))
        .when(why.is_empty(), |column| {
            column.child(
                div()
                    .typeset(Type::LEAD.leading(1.6))
                    .text_color(t.text)
                    .child(rich(reason, t.text, t)),
            )
        })
        .children(why)
        .when(!compact, |column| column.child(went()));
    let measured = (!measure.is_empty()).then(|| {
        div()
            .flex_shrink_0()
            .when(!compact, |column| column.w(rems(13.125)))
            .flex()
            .flex_col()
            .gap(sp(1.5))
            .children(measure)
    });
    div()
        .flex()
        .flex_col()
        .when(!proposed.is_empty(), |body| {
            body.child(offending(&proposed, lang, t))
        })
        .child(
            div()
                .flex()
                .when(compact, |row| row.flex_col())
                .when(!compact, |row| row.items_start())
                .gap(sp(if compact { 3. } else { 7. }))
                .pt(sp(3.))
                .child(said)
                .children(measured)
                .when(compact, |row| row.child(went())),
        )
}

/// The code a refused call proposed, each line marked as an addition,
/// on a flat dark-red band. Lines do not wrap.
fn offending(text: &str, lang: Option<Lang>, t: &Theme) -> Div {
    let marks = vec!["+"; text.lines().count().max(1)].join("\n");
    let parts = lang
        .filter(|_| !text.is_empty())
        .map(|lang| heiko_ui_kit::syntax::highlight_cached(lang, text));
    let code = heiko_ui_kit::syntax::styled(
        text,
        parts.as_deref().map(Vec::as_slice),
        t.removed_text,
        &t.syntax,
    );
    div()
        .flex()
        .gap(sp(2.))
        .mt(sp(2.))
        .px(sp(3.5))
        .py(sp(2.25))
        .bg(t.danger_surface)
        .typeset(Type::SMALL.mono().leading(1.55))
        .text_color(t.removed_text)
        .child(div().flex_shrink_0().child(marks))
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .whitespace_nowrap()
                .overflow_x_hidden()
                .child(code),
        )
}

/// A plugin's note, as a row of the line (ADR 0074): the plugin's
/// name, what it says, then its detail in small print and the way to
/// the plugin's page. One that warns says so in its tone.
fn plugin_note(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    note: &PluginNote,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Stateful<Div> {
    let warns = matches!(note.tone, Tone::Danger | Tone::Warn);
    let ink = if warns { t.tone(note.tone) } else { t.text };
    let said = rich(&note.text, if warns { ink } else { t.text_soft }, t);
    let ends = note
        .detail
        .clone()
        .map(|detail| {
            mono(detail, Type::CAPTION, t.muted)
                .flex_shrink_0()
                .into_any_element()
        })
        .into_iter()
        .chain(ws.plugin_route_named(&note.plugin, &run.id).map(|route| {
            div()
                .id(SharedString::from(format!("details-{index}")))
                .flex_shrink_0()
                .typeset(Type::SMALL)
                .child(link_action("details", t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element()
        }))
        .collect();
    div()
        .id(SharedString::from(format!("note-{index}")))
        .child(row(short(&note.plugin), ink, said, ends, t, compact))
}

/// A rewrite no plugin draws, as a row: who rewrote the context, and
/// what it saved when the run saw it. An idle chat's compaction says
/// so, as Claude Code does.
fn rewrite(
    plugin: &str,
    tokens_seen: Option<(u64, u64)>,
    idle: bool,
    t: &Theme,
    compact: bool,
) -> Div {
    let did = if idle {
        "Compacted while idle, before the prompt cache expired"
    } else {
        "Rewrote the context"
    };
    let what = match tokens_seen {
        Some((before, after)) => {
            format!("{did}: {} to {}", tokens(before), tokens(after))
        }
        None => did.to_owned(),
    };
    row(short(plugin), t.text, what, Vec::new(), t, compact)
}

#[cfg(test)]
mod line_tests {
    use super::{Kind, short};
    use crate::view::Item;

    #[test]
    fn a_row_says_a_plugins_name_without_heikos() {
        assert_eq!(short("heiko-memory"), "memory");
        assert_eq!(short("linear"), "linear");
    }

    /// Words stand apart, what the agent did is a row, and what draws
    /// nothing takes no room.
    #[test]
    fn items_are_words_rows_or_gaps() {
        assert!(Kind::of(&Item::User("go".into())) == Kind::Words);
        assert!(Kind::of(&Item::Text("done".into())) == Kind::Words);
        assert!(Kind::of(&Item::TurnEnd { turn: 1 }) == Kind::Gap);
        let reasoning = Item::Thinking {
            text: String::new(),
            secs: Some(1),
        };
        assert!(Kind::of(&reasoning) == Kind::Row);
        let anchor = Item::Anchor {
            plugin: "luau-plugins".into(),
            key: "note-0".into(),
            by: Some("heiko-goal".into()),
        };
        assert!(Kind::of(&anchor) == Kind::Row);
    }
}

#[cfg(test)]
mod attachment_tests {
    use super::split_attachments;

    #[test]
    fn attached_files_are_named_not_shown() {
        let text = "use them\n\n<attached file=\"a.md\">\nA\n</attached>\n\n<attached file=\"b.rs\">\nB\n</attached>";
        assert_eq!(split_attachments(text), ("use them", vec!["a.md", "b.rs"]));
        assert_eq!(split_attachments("plain"), ("plain", vec![]));
    }
}
