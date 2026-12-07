//! The chat as a feed (ADR 0074, in the look of ADR 0075): the
//! person's messages, tool calls as rows on the turn's line with their
//! cards under them, what the agent says between them, and the cards a
//! run ends on.

use gpui::{
    AnyElement,
    Context,
    Div,
    IntoElement,
    SharedString,
    div,
    prelude::*,
};
use heiko_agent::event::StopReason;
use heiko_ui_kit::theme::ToolKind;
use heiko_ui_plugin::step::{
    Body,
    Match,
    Receipt,
    Rest,
    Step,
    columns,
    cut,
    peek,
};

use super::{
    BtnKind,
    BtnSize,
    Hang,
    OutputLook,
    brand_mark,
    btn,
    card_foot,
    card_rows,
    change_counts,
    feed_card,
    feed_icon,
    feed_line,
    feed_row,
    feed_row_of,
    feed_row_saying,
    feed_said,
    feed_under,
    file_head,
    icon,
    in_card,
    match_line,
    message_box,
    more_link,
    num,
    output_line,
    refusal_card,
    rich,
    state_pill,
    status_icon,
    stretch::{self, Shown, Stretch},
    title_block,
    tool_icon,
};
use crate::{
    assets::{Icon, State},
    route::Route,
    theme::{Design as _, IconSize, Theme, Type, size, sp},
    view::{
        ChildKind,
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

/// How far a card hangs in from the turn's line.
fn hang(compact: bool) -> Hang {
    if compact { Hang::Phone } else { Hang::Feed }
}

/// What an item is, for the room above it and for the turn's line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ItemKind {
    /// What the person wrote, or heiko in their place: it breaks the
    /// line.
    Message,
    /// What the agent said: beside the line.
    Said,
    /// What the agent did, or what was said of it: a row on the line.
    Row,
    /// What draws nothing of its own.
    Gap,
}

impl ItemKind {
    pub fn of(item: &Item) -> Self {
        match item {
            Item::User(_) | Item::Heiko(_) | Item::Pictures(_) => Self::Message,
            Item::Text(_) => Self::Said,
            Item::TurnEnd { .. }
            | Item::Stop {
                stop: StopReason::Stop,
                ..
            } => Self::Gap,
            _ => Self::Row,
        }
    }

    /// Whether the turn's line runs beside it.
    pub fn on_line(self) -> bool {
        matches!(self, Self::Said | Self::Row)
    }
}

/// The room between an item and the one before it, in `sp` steps: rows
/// that follow one another touch, what is said stands apart from rows,
/// and a message stands apart from everything, by the column's gap
/// (20 px, a phone's 16).
pub fn room_steps(
    before: Option<ItemKind>,
    kind: ItemKind,
    compact: bool,
) -> f32 {
    match (before, kind) {
        (None, _)
        | (_, ItemKind::Gap)
        | (Some(ItemKind::Row), ItemKind::Row) => 0.,
        (Some(ItemKind::Message), _) | (_, ItemKind::Message) => {
            if compact {
                4.
            } else {
                5.
            }
        }
        _ => 3.5,
    }
}

/// How the turn's line runs beside one thing on it.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct LineJoin {
    /// Up through the room above, to the item before; else it starts at
    /// the content's first icon.
    pub joined: bool,
    /// The last thing on the line before a message or the end of the
    /// chat: the line stops short of its foot, as a feed's does
    /// (`.feed`'s 8 px).
    pub last: bool,
}

/// Where one item stands on the transcript's spine (ADR 0074), planned
/// before anything is drawn.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RowPlan {
    /// What the item is, as drawn.
    pub kind: ItemKind,
    /// The room above it, in `sp` steps.
    pub room_steps: f32,
    /// How the turn's line runs beside it.
    pub line: LineJoin,
}

/// Plans the item at `at` of a transcript of `len` items from the items
/// around it, nearest first, so a list that builds only the items in
/// view reads only their neighbours.
///
/// `kind_at` says what each item is as drawn: a call folded away draws
/// nothing, a [`ItemKind::Gap`], and gaps neither take room nor break
/// the line. When `closing_stop`, the last item is a stop the end card
/// draws, and the line does not look ahead to it. `ending_draws` says
/// whether the end of the chat draws something for the line to run on
/// into; it is asked only when nothing on the line follows the item.
pub fn plan_row(
    at: usize,
    len: usize,
    kind_at: impl Fn(usize) -> ItemKind,
    closing_stop: bool,
    ending_draws: impl FnOnce() -> bool,
    compact: bool,
) -> RowPlan {
    let kind = kind_at(at);
    let before = (0..at)
        .rev()
        .map(&kind_at)
        .find(|kind| *kind != ItemKind::Gap);
    let ahead = if closing_stop {
        len.saturating_sub(1)
    } else {
        len
    };
    let after = (at + 1..ahead)
        .map(&kind_at)
        .find(|kind| *kind != ItemKind::Gap);
    RowPlan {
        kind,
        room_steps: room_steps(before, kind, compact),
        line: LineJoin {
            joined: before.is_some_and(ItemKind::on_line),
            last: !after.map_or_else(ending_draws, ItemKind::on_line),
        },
    }
}

/// Plans where every item of `items` stands on the transcript's spine
/// (ADR 0074) before anything is drawn, when no call is folded away by
/// a plugin and no end card follows the items.
pub fn plan_transcript_rows(items: &[Item], compact: bool) -> Vec<RowPlan> {
    let len = items.len();
    let closing_stop = matches!(items.last(), Some(Item::Stop { .. }));
    (0..len)
        .map(|at| {
            plan_row(
                at,
                len,
                |i| ItemKind::of(&items[i]),
                closing_stop,
                || false,
                compact,
            )
        })
        .collect()
}

/// `content` on the turn's line, `above` under what came before.
fn on_line(
    content: AnyElement,
    above: gpui::Rems,
    line: LineJoin,
    t: &Theme,
) -> Div {
    let drawn = feed_line(line.joined, t)
        .when(line.last, |drawn| drawn.bottom(size::FEED_LINE_INSET));
    if line.joined {
        div()
            .relative()
            .w_full()
            .pt(above)
            .child(drawn)
            .child(content)
    } else {
        div()
            .w_full()
            .pt(above)
            .child(div().relative().w_full().child(drawn).child(content))
    }
}

/// A plugin's name as a row says it: `heiko-memory` is `memory`.
fn short(plugin: &str) -> String {
    plugin.strip_prefix("heiko-").unwrap_or(plugin).to_owned()
}

/// How a call stands, as its row's icon says it: none while it is an
/// ordinary call that ended.
pub fn call_state(card: &ToolCard, step: &Step) -> Option<State> {
    let failed = step.failed.is_some()
        || matches!(
            card.state,
            ToolState::Failed(_) | ToolState::Blocked { .. }
        );
    if failed {
        Some(State::Failing)
    } else if step.waits {
        Some(State::Asks)
    } else if matches!(card.state, ToolState::Flagged { .. }) {
        Some(State::Flagged)
    } else if matches!(card.state, ToolState::Running) || step.going {
        Some(State::Working)
    } else {
        None
    }
}

/// A row's receipt: its parts side by side, and a chevron when the row
/// is open.
fn receipt(
    mut parts: Vec<AnyElement>,
    open: bool,
    t: &Theme,
) -> Option<AnyElement> {
    if open {
        parts.push(icon(Icon::Up, IconSize::BASE, t.dim).into_any_element());
    }
    (!parts.is_empty()).then(|| {
        div()
            .flex()
            .items_center()
            .gap(sp(2.5))
            .children(parts)
            .into_any_element()
    })
}

/// A quiet word of a receipt, cut when it is long.
fn said(text: impl Into<SharedString>) -> AnyElement {
    div()
        .max_w(size::END_LINE)
        .truncate()
        .child(text.into())
        .into_any_element()
}

/// The run's page head, above its chat: its issue's id, title and
/// description, then the issue's runs as tabs (ADR 0075). A run whose
/// issue no plugin keeps draws its own name in a tag and its title.
pub fn head(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let issue = super::screens::issue::run_head(ws, run, compact, t, cx);
    // The feed stands the column's gap under an issue's tabs (`.col`,
    // 20 px; a phone's 16), and that and the head's margin under a
    // title alone.
    let under = match (issue.is_some(), compact) {
        (_, true) => 4.,
        (true, false) => 5.,
        (false, false) => 5.25,
    };
    let head = issue.unwrap_or_else(|| {
        // A tag that says the title again is left out: a main chat is
        // named as its id.
        let name = super::run_name(run);
        title_block(
            (!compact && name != run.title).then(|| name.into()),
            run.title.clone(),
            None,
            compact,
            t,
        )
    });
    super::thread_row(
        div()
            .w_full()
            .pt(sp(if compact { 4. } else { 7. }))
            .pb(sp(under))
            .child(head),
        compact,
    )
    .into_any_element()
}

/// The run's item at `index`, as the transcript lays it out (ADR 0074):
/// the transcript is a list that builds only the items in view. What
/// the agent did is a row on the turn's line, what it said stands
/// beside the line, and the person's message breaks it. `ended` says
/// the end of the chat is drawn under the items; `compact` is the phone
/// layout.
pub fn item(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    ended: bool,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    // Past the items, the cards the run ends on.
    if index == run.items.len() {
        return end(ws, run, t, compact, cx);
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
    // Where the item stands on the turn's line, planned from the items
    // around it: a call folded away is a gap, and the run's last stop
    // is the end card's. At the chat's end, the line runs on into what
    // the end draws, when it is drawn.
    let plan = plan_row(
        index,
        run.items.len(),
        |at| {
            if folded_at(at) == Some(Folded::Away) {
                ItemKind::Gap
            } else {
                ItemKind::of(&run.items[at])
            }
        },
        matches!(run.items.last(), Some(Item::Stop { .. })),
        || ended && Ending::of(ws, run, compact, t, cx).draws(),
        compact,
    );
    let nothing = match item {
        // A call is a gap only when it is folded away.
        Item::Tool(_) => plan.kind == ItemKind::Gap,
        Item::Thinking {
            text,
            secs: Some(_),
        } if text.is_empty() => folded_at(index + 1) == Some(Folded::Away),
        _ => false,
    };
    // What the feed shows here: the item, unless its stretch is folded
    // over it, and the row that stands for a long stretch's rest.
    let shown = stretch::shown_at(&run.items, index, &|stretch, default| {
        let first = stretch
            .calls(&run.items)
            .next()
            .map_or("", |(_, card)| card.call_id.as_str());
        ws.stretch_folded(&run.id, first, default)
    });
    let above = sp(plan.room_steps);
    let parts = shown.len();
    let mut drawn: Vec<AnyElement> = Vec::new();
    for (at, part) in shown.into_iter().enumerate() {
        let line = LineJoin {
            last: plan.line.last && at + 1 == parts,
            ..plan.line
        };
        match part {
            Shown::Item(_) if nothing => {}
            Shown::Item(_) => {
                let Some(content) =
                    content(ws, run, index, item, t, compact, cx)
                else {
                    continue;
                };
                drawn.push(if plan.kind.on_line() {
                    on_line(content, above, line, t).into_any_element()
                } else {
                    div().w_full().pt(above).child(content).into_any_element()
                });
            }
            Shown::More {
                stretch,
                hidden,
                folded,
            } => drawn.push(
                on_line(
                    more_row(run, stretch, hidden, folded, t, cx),
                    sp(0.),
                    LineJoin {
                        joined: true,
                        ..line
                    },
                    t,
                )
                .into_any_element(),
            ),
        }
    }
    if drawn.is_empty() {
        return div().into_any_element();
    }
    super::thread_row(div().w_full().flex().flex_col().children(drawn), compact)
        .into_any_element()
}

/// The row a long stretch ends with: how many calls its fold hides, or
/// the way to fold it again.
fn more_row(
    run: &RunView,
    stretch: Stretch,
    hidden: usize,
    folded: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let first = stretch
        .calls(&run.items)
        .next()
        .map_or_else(String::new, |(_, card)| card.call_id.clone());
    let run_id = run.id.clone();
    let says = if folded {
        format!("{hidden} more")
    } else {
        "Fewer".to_owned()
    };
    let glyph = if folded { Icon::Down } else { Icon::Up };
    div()
        .id(SharedString::from(format!("stretch-{first}")))
        .child(feed_row_of(
            feed_icon(glyph, t),
            more_link(says, t),
            None,
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.toggle_stretch(&run_id, &first, folded, cx)
        }))
        .into_any_element()
}

/// What the end of the chat draws on the turn's line: the model
/// reasoning before its first word, and the cards the run ends on.
struct Ending {
    waited: Option<std::time::Duration>,
    cards: Vec<Div>,
}

impl Ending {
    fn of(
        ws: &Workspace,
        run: &RunView,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Workspace>,
    ) -> Self {
        let hang = hang(compact);
        // The model asked and nothing back yet: it reasons.
        let open =
            matches!(run.items.last(), Some(Item::Thinking { secs: None, .. }));
        let waited = ws.reasoning_for(&run.id).filter(|_| !open);
        // A run that ended says where its work went; one that stopped
        // short says so, and a fork has its landing under that, unless
        // it stopped with nothing known to land.
        let ended = match run.ending {
            Some(_) => vec![super::ending::landed_card(ws, run, hang, t, cx)],
            None => {
                let stopped = super::stopped::card(ws, run, hang, t, cx);
                let lands = stopped.is_none()
                    || ws.landing(&run.id).is_some()
                    || ws.queued(&run.id).is_some()
                    || run.landing_forecast().is_some_and(|forecast| {
                        forecast.changes > 0 || !forecast.conflicts.is_empty()
                    });
                let landing = lands
                    .then(|| super::landing::card(ws, run, hang, t, cx))
                    .flatten();
                vec![stopped, landing]
            }
        };
        // The cards it ends on, apart from the feed.
        let cards: Vec<Div> = super::queue::cards(ws, run, hang, t, cx)
            .into_iter()
            .chain(ended.into_iter().flatten())
            .chain(Some(run).filter(|run| !run.status.is_live()).and_then(
                |run| super::ending::pull_request_card(ws, run, hang, t, cx),
            ))
            // What the run proposes for its issue, last: after what it
            // says happened.
            .chain(super::screens::issue::move_cards(ws, run, hang, t, cx))
            .collect();
        Self { waited, cards }
    }

    /// Whether it draws anything: then the last item's line runs on
    /// into it.
    fn draws(&self) -> bool {
        self.waited.is_some() || !self.cards.is_empty()
    }
}

/// The end of the chat: the model reasoning before its first word, then
/// the cards the run ends on: what waits to land in it and conflicts
/// left on it, where a landed chat's work went, a run heiko's closing
/// cut off, and an open landing.
fn end(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let before = run
        .items
        .iter()
        .rev()
        .map(ItemKind::of)
        .find(|kind| *kind != ItemKind::Gap);
    let joined = before.is_some_and(ItemKind::on_line);
    let Ending { waited, cards } = Ending::of(ws, run, compact, t, cx);
    let waiting = waited.map(|waited| {
        on_line(
            reasoning_row("", None, Some(waited), None, false, t),
            sp(room_steps(before, ItemKind::Row, compact)),
            LineJoin {
                joined,
                last: cards.is_empty(),
            },
            t,
        )
    });
    // The cards stand as apart as the feed's parts (`.feed`'s 14 px
    // gap), each over its own margin.
    let cards = (!cards.is_empty()).then(|| {
        let cards = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(sp(if compact { 0. } else { 3.5 }))
            .children(cards)
            .into_any_element();
        // An empty chat has no line for its cards to stand on.
        if run.items.is_empty() {
            div().w_full().child(cards)
        } else {
            let above = sp(if compact { 1.5 } else { 3. });
            on_line(
                cards,
                above,
                LineJoin {
                    joined: joined || waiting.is_some(),
                    last: true,
                },
                t,
            )
        }
    });
    super::thread_row(
        div()
            .w_full()
            .flex()
            .flex_col()
            .pb(sp(if compact { 4. } else { 7. }))
            .children(waiting)
            .children(cards),
        compact,
    )
    .into_any_element()
}

/// The end of `run`'s chat, as its item in the inbox shows it beside
/// the list (ADR 0075): the run's first message when `from_start`, a
/// way to the steps before, the run's last items, then the cards it
/// ends on. Not a list: there are few enough to lay them all out.
pub fn tail(
    ws: &Workspace,
    run: &RunView,
    from_start: bool,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let count = run.items.len();
    let first = run
        .items
        .iter()
        .position(|item| matches!(item, Item::User(_)))
        .filter(|_| from_start);
    let after = first.map_or(0, |first| first + 1);
    let take = if compact {
        crate::inbox::PHONE_TAIL
    } else {
        crate::inbox::TAIL
    };
    let from = tail_from(&run.items, after, take);
    let mut drawn: Vec<AnyElement> = first
        .map(|first| item(ws, run, first, true, t, compact, cx))
        .into_iter()
        .collect();
    if from > after {
        let id = run.id.clone();
        let earlier = div()
            .id("earlier-steps")
            .cursor_pointer()
            .child(feed_row_of(
                feed_icon(Icon::Down, t),
                more_link("Earlier steps", t),
                None,
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.navigate(Route::Run(id.clone()), cx)
            }));
        drawn.push(
            super::thread_row(
                on_line(
                    earlier.into_any_element(),
                    // A phone's message stands as far from the feed as
                    // its column's parts (`.pbody.pad`'s 16 px gap).
                    sp(match (first.is_some(), compact) {
                        (false, _) => 0.,
                        (true, true) => 4.,
                        (true, false) => 5.,
                    }),
                    LineJoin::default(),
                    t,
                ),
                compact,
            )
            .into_any_element(),
        );
    }
    drawn.extend(
        (from..=count).map(|at| item(ws, run, at, true, t, compact, cx)),
    );
    drawn
}

/// Where the tail of `items` starts: at the `take`th item from the end
/// that draws something (a turn's end and a quiet stop draw nothing,
/// and the last stop is the end card's), and never before `after`.
pub fn tail_from(items: &[Item], after: usize, take: usize) -> usize {
    let last = items.len().saturating_sub(1);
    let drawn = |at: usize, item: &Item| {
        ItemKind::of(item) != ItemKind::Gap
            && !(matches!(item, Item::Stop { .. }) && at == last)
    };
    let mut left = take;
    let mut from = items.len();
    while from > after && left > 0 {
        from -= 1;
        if drawn(from, &items[from]) {
            left -= 1;
        }
    }
    // What draws nothing before it goes in too: then a tail that starts
    // past `after` has steps before it.
    while from > after && !drawn(from - 1, &items[from - 1]) {
        from -= 1;
    }
    from
}

/// What `item` draws, if anything.
fn content(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    item: &Item,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let hang = hang(compact);
    Some(match item {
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
            .unwrap_or_else(|| user(ws, text, t).into_any_element()),
        Item::Pictures(pictures) => {
            self::pictures(ws, run, pictures, t, compact, cx).into_any_element()
        }
        Item::Text(text) => feed_said(
            super::markdown(&format!("{}-{index}", run.id.0), text, t.text, t),
            compact,
            t,
        )
        .into_any_element(),
        Item::Thinking { text, secs } => {
            let live = (secs.is_none() && index + 1 == run.items.len())
                .then(|| ws.reasoning_for(&run.id))
                .flatten();
            thinking(ws, run, index, text, *secs, live, t, compact, cx)
        }
        Item::TurnEnd { turn } => {
            turn_end(ws, run, *turn, t, compact, cx).into_any_element()
        }
        Item::Tool(card) => tool(ws, run, card, false, t, compact, cx),
        Item::Plugin(note) => plugin_note(ws, run, index, note, t, cx),
        Item::Anchor { plugin, key, by } => {
            use heiko_ui_plugin::{points, tree::Node};
            let at = points::AtAnchor {
                run: run.info(),
                key: key.clone(),
                index,
            };
            // A note that is a step is a row as a call's is, under the
            // name and with the icon its plugin gives; its words in the
            // reading face, as the `inbox-stopped` board draws a goal's
            // checks.
            let step = ws
                .contributions_of(plugin, points::TRANSCRIPT, &at)
                .into_iter()
                .next();
            if let Some(Node::Step {
                tool,
                kind,
                subject,
                receipt: says,
                state,
                icon,
            }) = step
            {
                return Some(
                    feed_row(
                        heiko_ui_tree::step_glyph(
                            kind,
                            icon.as_deref(),
                            state,
                            t,
                        ),
                        short(&tool),
                        subject,
                        false,
                        receipt(
                            (!says.is_empty())
                                .then(|| said(says))
                                .into_iter()
                                .collect(),
                            false,
                            t,
                        ),
                        t,
                    )
                    .into_any_element(),
                );
            }
            let said = ws.drawn_of(
                plugin,
                heiko_ui_plugin::points::TRANSCRIPT,
                &at,
                cx,
            );
            if said.is_empty() {
                return None;
            }
            said_by(by.as_deref().unwrap_or(plugin), said, t)
        }
        Item::Landed(card) => landed(ws, run, card, hang, t, cx),
        Item::ForkReady { fork } => fork_ready(ws, run, fork, hang, t, cx)?,
        // heiko's own message, unless a plugin reads it as its own (an
        // agent's events).
        Item::Heiko(text) => ws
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
            .unwrap_or_else(|| heiko_message(text, t).into_any_element()),
        // The plugin that named its rewrite draws it: a row under the
        // name it gives (one of a Luau plugin's packages), or its own
        // words under its name.
        Item::Rewrite {
            plugin,
            tokens,
            key,
            idle,
        } => {
            use heiko_ui_plugin::{points, tree::Node};
            let at = key.as_ref().map(|key| points::AtRewrite {
                run: run.info(),
                key: key.clone(),
                tokens: *tokens,
                index,
            });
            let named = at.as_ref().and_then(|at| {
                ws.contributions_named(points::REWRITE, |name| {
                    (name == plugin).then_some(at)
                })
                .into_iter()
                .next()
            });
            match named {
                Some((
                    _,
                    Node::Step {
                        tool,
                        subject,
                        receipt: saved,
                        ..
                    },
                )) => feed_row(
                    feed_icon(Icon::Spark, t),
                    short(&tool),
                    subject,
                    false,
                    receipt(
                        (!saved.is_empty())
                            .then(|| said(saved))
                            .into_iter()
                            .collect(),
                        false,
                        t,
                    ),
                    t,
                )
                .into_any_element(),
                Some((by, Node::Stack { mut children }))
                    if matches!(children.first(), Some(Node::Step { .. }))
                        && children.len() > 1 =>
                {
                    let Node::Step {
                        tool,
                        subject,
                        receipt: saved,
                        ..
                    } = children.remove(0)
                    else {
                        unreachable!();
                    };
                    let body = if children.len() == 1 {
                        children.remove(0)
                    } else {
                        Node::Stack { children }
                    };
                    let open = ws.note_open(&run.id, index);
                    let run_id = run.id.clone();
                    let row = div()
                        .id(SharedString::from(format!("rewrite-{index}")))
                        .cursor_pointer()
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.toggle_note(&run_id, index, cx)
                        }))
                        .child(feed_row(
                            feed_icon(Icon::Spark, t),
                            short(&tool),
                            subject,
                            false,
                            receipt(
                                (!saved.is_empty())
                                    .then(|| said(saved))
                                    .into_iter()
                                    .collect(),
                                open,
                                t,
                            ),
                            t,
                        ));
                    let at = at.as_ref().expect("named came from at");
                    let id = format!(
                        "{by}-{}-{}-{}",
                        points::REWRITE.name,
                        at.run.id.0,
                        at.key
                    );
                    div()
                        .flex()
                        .flex_col()
                        .child(row)
                        .when(open, |fold| {
                            fold.child(feed_card(false, hang, t).child(
                                div().px(sp(3.5)).py(sp(2.5)).child(
                                    ws.plugin_tree(
                                        by,
                                        &id,
                                        &body,
                                        crate::plugins::Origin::at(at),
                                        cx,
                                    ),
                                ),
                            ))
                        })
                        .into_any_element()
                }
                Some(_) => {
                    let drawn = at.as_ref().and_then(|at| {
                        ws.drawn_of(plugin, points::REWRITE, at, cx)
                            .into_iter()
                            .next()
                    });
                    match drawn {
                        Some(drawn) => said_by(plugin, vec![drawn], t),
                        None => rewrite(plugin, *tokens, *idle, t),
                    }
                }
                None => rewrite(plugin, *tokens, *idle, t),
            }
        }
        Item::Retry {
            attempt,
            delay,
            error,
        } => feed_row(
            feed_icon(Icon::Clock, t),
            "retry",
            error.clone(),
            false,
            receipt(
                vec![said(format!(
                    "attempt {attempt} in {:.1} s",
                    delay.as_secs_f32()
                ))],
                false,
                t,
            ),
            t,
        )
        .into_any_element(),
        // A conversation that stopped by itself waits for the next
        // message: nothing to say.
        Item::Stop {
            stop: StopReason::Stop,
            ..
        } => return None,
        // At the chat's end the card the run ends on says it
        // ([`super::stopped::card`]); further up it is a row.
        Item::Stop { .. } if index + 1 == run.items.len() => return None,
        Item::Stop {
            stop,
            turns,
            tokens: used,
            ..
        } => {
            let line = match stop {
                StopReason::Error(error) if !error.trim().is_empty() => {
                    error.lines().next().unwrap_or_default().to_owned()
                }
                stop => crate::inbox::stopped_line(
                    &crate::view::RunStatus::Finished(stop.clone()),
                ),
            };
            feed_row(
                status_icon(State::Failing, t),
                "run",
                line,
                false,
                receipt(
                    vec![said(format!(
                        "{turns} turns, {} tokens",
                        tokens(*used)
                    ))],
                    false,
                    t,
                ),
                t,
            )
            .into_any_element()
        }
    })
}

/// What a plugin drew for the chat, as a row of the same shape as a
/// call's: its name, then what it drew.
fn said_by(plugin: &str, said: Vec<AnyElement>, t: &Theme) -> AnyElement {
    let lead = if plugin.contains("memory") {
        Icon::Note
    } else {
        Icon::Spark
    };
    feed_row_saying(
        feed_icon(lead, t),
        short(plugin),
        div().flex().flex_col().gap(sp(2.)).children(said),
        None,
        t,
    )
    .into_any_element()
}

/// What the person wrote (`.cm`): their mark on the line, then their
/// words in a box. Attached files show as their names, not their
/// content.
fn user(ws: &Workspace, text: &str, t: &Theme) -> Div {
    let letter = ws.catalog.person_initial();
    let selector = format!("you:{letter}");
    let (said, files) = split_attachments(text);
    let names = (!files.is_empty()).then(|| {
        div().flex().flex_wrap().gap(sp(2.)).pt(sp(2.)).children(
            files
                .into_iter()
                .map(|name| super::tool_chip(name.to_owned(), t)),
        )
    });
    div()
        .flex()
        .items_start()
        .gap(sp(3.))
        .child(
            super::avatar(letter, t)
                .mt(size::AVATAR_DROP)
                .debug_selector(move || selector.clone()),
        )
        .child(
            message_box(t)
                .flex_1()
                .child(rich(said, t.text, t))
                .children(names),
        )
}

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
    let height = if compact { sp(36.) } else { sp(48.) };
    let widest = if compact { sp(72.) } else { sp(112.) };
    feed_under(hang(compact))
        .flex_row()
        .flex_wrap()
        .gap(sp(4.))
        .children(pictures.iter().map(|picture| {
            let frame = div()
                .h(height)
                .rounded(crate::theme::radius::BOX)
                .overflow_hidden()
                .bg(t.card);
            match ws.picture(&run.id, picture, cx) {
                crate::pictures::Shown::Ready(image) => frame.child(
                    gpui::img(image)
                        .h(height)
                        .max_w(widest)
                        .object_fit(gpui::ObjectFit::Contain),
                ),
                crate::pictures::Shown::Waiting(_) => frame
                    .w(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .typeset(Type::MICRO)
                    .text_color(t.dim)
                    .child("image"),
                crate::pictures::Shown::Failed(why) => frame
                    .w(height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(sp(2.))
                    .typeset(Type::MICRO)
                    .text_color(t.dim)
                    .text_center()
                    .child(format!("Not available: {why}")),
            }
        }))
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
                .top(-size::BUTTON_SMALL / 2.)
                .h(size::BUTTON_SMALL)
                .w(size::METER)
                .flex()
                .items_center()
                .justify_end()
                .child(
                    div()
                        .id(SharedString::from(format!("fork-at-{turn}")))
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(btn(
                            format!("Fork from turn {turn}"),
                            BtnKind::Plain,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            ws.fork_from(&id, turn, window, cx)
                        })),
                ),
        )
    })
}

/// The model's reasoning, as a row with a way to read it; open, its
/// words in a card under the row.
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
) -> AnyElement {
    let reads = !text.trim().is_empty();
    let open = reads && ws.note_open(&run.id, index);
    // While it goes, its latest line is what the row says.
    let latest = live
        .filter(|_| !open)
        .and_then(|_| {
            text.lines().map(str::trim).rfind(|line| !line.is_empty())
        })
        .map(|line| line.chars().take(400).collect::<String>());
    let run_id = run.id.clone();
    let row = div()
        .id(SharedString::from(format!("reasoning-{index}")))
        .child(reasoning_row(text, secs, live, latest, open, t))
        .when(reads, |row| {
            row.cursor_pointer()
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_note(&run_id, index, cx)
                }))
        });
    div()
        .flex()
        .flex_col()
        .child(row)
        .when(open, |fold| {
            fold.child(
                feed_card(false, hang(compact), t).child(
                    div()
                        .px(sp(3.5))
                        .py(sp(2.5))
                        .typeset(Type::SMALL.leading(1.6))
                        .text_color(t.text_soft)
                        .child(text.trim().to_owned()),
                ),
            )
        })
        .into_any_element()
}

/// The reasoning's row: while it goes (`live`, how long it has), the
/// working icon, and its `latest` line or how long it has gone; once it
/// ended, how long it took, and how many words it had as its receipt.
fn reasoning_row(
    text: &str,
    secs: Option<u64>,
    live: Option<std::time::Duration>,
    latest: Option<String>,
    open: bool,
    t: &Theme,
) -> AnyElement {
    let words = match text.split_whitespace().count() {
        0 => None,
        1 => Some("1 word".to_owned()),
        n => Some(format!("{n} words")),
    };
    let took = live.map(|waited| waited.as_secs()).or(secs).map(duration);
    let (lead, says, parts) = match live {
        Some(_) => (
            status_icon(State::Working, t).into_any_element(),
            latest.unwrap_or_default(),
            took.into_iter().map(said).collect(),
        ),
        None => (
            feed_icon(Icon::Spark, t).into_any_element(),
            match took {
                Some(took) => format!("Reasoned for {took}"),
                None => "Reasoned".to_owned(),
            },
            words.into_iter().map(said).collect(),
        ),
    };
    feed_row(lead, "reasoning", says, false, receipt(parts, open, t), t)
        .into_any_element()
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
/// it: its plugin's step is lineless. A call that was refused, flagged
/// or dropped, or that a plugin put a badge on, keeps its line.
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

/// What a call's row says came back: its step's receipt, and how it
/// failed. A call no plugin `described` says the result's own summary
/// (`7 lines`); one a plugin did says what its step says, or nothing.
fn receipt_parts(
    step: &Step,
    card: &ToolCard,
    described: bool,
    t: &Theme,
) -> Vec<AnyElement> {
    use heiko_ui_plugin::tree::Tone as Said;
    let mut parts: Vec<AnyElement> = step
        .receipt
        .iter()
        .map(|part| match part {
            Receipt::Diff {
                added,
                removed,
                new: false,
            } => change_counts(*added as usize, *removed as usize, t)
                .into_any_element(),
            Receipt::Stamp {
                text,
                tone: Said::Bad | Said::Warn,
            } => super::text(text.clone(), Type::LABEL, t.red)
                .flex_shrink_0()
                .into_any_element(),
            other => said(other.text()),
        })
        .collect();
    // A failed call whose stamp already says how it ended (`exit 100`)
    // says it once.
    let stamped = step.receipt.iter().any(|part| {
        matches!(
            part,
            Receipt::Stamp {
                tone: Said::Bad | Said::Warn,
                ..
            }
        )
    });
    match (&step.failed, &card.state) {
        (Some(failure), _) if !stamped => parts.push(
            super::text(failure.clone(), Type::LABEL, t.red)
                .max_w(size::END_LINE)
                .truncate()
                .into_any_element(),
        ),
        (None, ToolState::Failed(error)) => parts.push(
            super::text(error.clone(), Type::LABEL, t.red)
                .max_w(size::END_LINE)
                .truncate()
                .into_any_element(),
        ),
        (
            None,
            ToolState::Done {
                summary: Some(summary),
            },
        ) if !described && parts.is_empty() && !summary.is_empty() => {
            parts.push(said(summary.clone()));
        }
        _ => {}
    }
    parts
}

/// The lines a search found, each file's under its name, what matched
/// on a wash.
fn match_lines(lines: &[Match], t: &Theme) -> Vec<AnyElement> {
    let mut out = Vec::new();
    let mut path: Option<&str> = None;
    for line in lines {
        if path != Some(line.path.as_str()) {
            out.push(
                file_head(line.path.clone(), None, path.is_none(), t)
                    .into_any_element(),
            );
            path = Some(&line.path);
        }
        // A span is its first and last byte, from 1.
        let ranges: Vec<std::ops::Range<usize>> = line
            .spans
            .iter()
            .map(|(first, last)| {
                (*first as usize).saturating_sub(1)..*last as usize
            })
            .collect();
        out.push(
            match_line(
                u32::try_from(line.number).unwrap_or(u32::MAX),
                &line.text.replace('\t', "    "),
                if line.matched { &ranges } else { &[] },
                t,
            )
            .into_any_element(),
        );
    }
    out
}

/// What a card of a call holds, from its step's body: matches by file,
/// a diff, or output, drawn with the feed's own pieces; code, names,
/// records, and plugin trees drawn through the plugin's tree renderer.
/// With them, what the peek left out.
fn body_lines(
    body: &Body,
    whole: bool,
    failed: bool,
    compact: bool,
    tree: &mut dyn FnMut(heiko_ui_plugin::tree::Node) -> Option<AnyElement>,
    t: &Theme,
) -> (Vec<AnyElement>, Option<Rest>) {
    use heiko_ui_plugin::tree::Node;
    let mut padded = |node: Node| -> Vec<AnyElement> {
        tree(node)
            .map(|tree| {
                div().px(sp(3.)).py(sp(2.)).child(tree).into_any_element()
            })
            .into_iter()
            .collect()
    };
    match body {
        Body::Code {
            lang,
            text,
            first_line,
        } => {
            let lines: Vec<&str> = text.lines().collect();
            let (shown, rest) = cut(lines.len(), peek::CODE, whole, "line");
            (
                padded(Node::Code {
                    lang: lang.clone(),
                    text: lines[..shown].join("\n"),
                    first_line: *first_line,
                }),
                rest,
            )
        }
        Body::Matches { lines } => {
            let (shown, rest) = cut(lines.len(), peek::MATCHES, whole, "line");
            (match_lines(&lines[..shown], t), rest)
        }
        Body::Diff { text, path } => {
            let lines = heiko_ui_kit::diff::parse(text);
            let (shown, rest) = cut(lines.len(), peek::DIFF, whole, "line");
            let lang = path
                .as_deref()
                .and_then(heiko_ui_kit::syntax::Lang::of_path);
            (
                vec![
                    heiko_ui_kit::diff::view(&lines[..shown], lang, t)
                        .into_any_element(),
                ],
                rest,
            )
        }
        Body::Names { names, noun } => {
            let (shown, rest) = cut(names.len(), peek::NAMES, whole, noun);
            (
                padded(columns(&names[..shown], if compact { 2 } else { 3 })),
                rest,
            )
        }
        Body::Output {
            lines, bad, quiet, ..
        } => {
            // A program's last lines say how it ended.
            let (shown, rest) = cut(lines.len(), peek::OUTPUT, whole, "line");
            let first = lines.len() - shown;
            let look = |at: usize| {
                if quiet.contains(&at) {
                    OutputLook::Dim
                } else if bad.as_ref().map_or(failed, |bad| bad.contains(&at)) {
                    OutputLook::Bad
                } else {
                    OutputLook::Plain
                }
            };
            let left = rest.as_ref().map(|rest| {
                output_line(
                    &format!("[{} lines omitted]", rest.n),
                    OutputLook::Dim,
                    t,
                )
                .into_any_element()
            });
            (
                left.into_iter()
                    .chain(lines[first..].iter().enumerate().map(
                        |(n, line)| {
                            output_line(line, look(first + n), t)
                                .into_any_element()
                        },
                    ))
                    .collect(),
                rest,
            )
        }
        Body::Record { pairs } => (
            padded(Node::Rows {
                rows: pairs.clone(),
            }),
            None,
        ),
        Body::Tree { node, .. } => (padded((**node).clone()), None),
        // Top-level `Calls` are drawn as nested tool rows by `tool`.
        Body::Calls { .. } => (Vec::new(), None),
    }
}

/// A tool call (ADR 0074): one row on the turn's line, with its icon,
/// the tool's name as the model called it, what it acted on, and what
/// came back as its receipt. Its state is its icon: a call still going
/// has the working icon and Stop, one that failed or was refused the
/// pink cross, one that waits on the person the question mark. Open,
/// its body is a card under the row. A refused call's card shows what
/// it proposed and why. A call whose step is lineless has no row: only
/// what the plugin draws under it shows. A call that made calls holds
/// them in its card, each drawn as here, `inner`: a little shorter,
/// with no Stop of its own.
fn tool(
    ws: &Workspace,
    run: &RunView,
    card: &ToolCard,
    inner: bool,
    t: &Theme,
    compact: bool,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    use heiko_ui_plugin::points;
    let hang = hang(compact);
    let dropped = card.dropped.is_some();
    let card_origin = crate::plugins::Origin {
        run: Some(run.id.clone()),
        params: std::collections::BTreeMap::new(),
    };
    // The tool's own plugin describes the call; a call a rewrite
    // dropped shows only its arguments.
    let (drew, step) = ws
        .card_contributions(points::CARD, run, card)
        .into_iter()
        .next()
        .filter(|_| !dropped)
        .map_or((None, Step::default()), |(plugin, step)| {
            (Some(plugin), step)
        });
    let state = call_state(card, &step);
    let failed = state == Some(State::Failing);
    let blocked = matches!(card.state, ToolState::Blocked { .. });
    let running = matches!(card.state, ToolState::Running) && !step.waits;
    // A form shows its peek until the person asks for all of it. A
    // body that folds starts closed; its row opens it.
    let whole = ws.card_whole(&run.id, &card.call_id);
    let folds = step.body.as_ref().is_some_and(Body::folds);
    // A card of calls is open as its plugin's UI state says.
    let kept = match (&step.body, drew) {
        (Some(Body::Calls { open, key, .. }), Some(plugin)) => {
            Some((*open, plugin, key.clone()))
        }
        _ => None,
    };
    let open = step.body.is_some()
        && (!folds
            || kept.as_ref().map_or_else(
                || ws.card_open(&run.id, &card.call_id),
                |(open, ..)| *open,
            ));
    let inset = step.body.as_ref().is_some_and(Body::inset);
    let plain = matches!(step.body, Some(Body::Tree { .. }));
    // The calls it made, each as the feed draws a call of its tool.
    let calls: Option<Vec<AnyElement>> =
        match step.body.as_ref().filter(|_| open && !blocked) {
            Some(Body::Calls { calls, .. }) => Some(
                calls
                    .iter()
                    .map(|call| {
                        let card = ToolCard::inner(call);
                        tool(ws, run, &card, true, t, compact, cx)
                    })
                    .collect(),
            ),
            _ => None,
        };
    // The step's trees, drawn with the plugin that gave them.
    let mut part = |name: &str, node: Option<heiko_ui_plugin::tree::Node>| {
        let (plugin, node) = (drew?, node?);
        let id = format!("{plugin}-card-{}-{name}", card.call_id);
        Some(ws.plugin_tree(plugin, &id, &node, card_origin.clone(), cx))
    };
    let (lines, rest) = match step.body.as_ref().filter(|_| open && !blocked) {
        // Under its calls, what its plugin shows of it whole.
        Some(Body::Calls { after, .. }) => {
            let mut lines = Vec::new();
            for (n, body) in after.iter().enumerate() {
                let name = format!("after-{n}");
                let (drawn, _) = body_lines(
                    body,
                    true,
                    false,
                    compact,
                    &mut |node| part(&name, Some(node)),
                    t,
                );
                lines.extend(drawn);
            }
            (lines, None)
        }
        Some(body) => body_lines(
            body,
            whole,
            failed,
            compact,
            &mut |node| part("body", Some(node)),
            t,
        ),
        None => (Vec::new(), None),
    };
    let action = part("action", step.action.clone());
    // A card of calls ends on its plugin's facts and buttons.
    let calls_foot = match step.body.as_ref().filter(|_| calls.is_some()) {
        Some(Body::Calls { foot, actions, .. }) => Some((
            foot.clone(),
            actions
                .iter()
                .enumerate()
                .filter_map(|(n, node)| {
                    part(&format!("foot-{n}"), Some(node.clone()))
                })
                .collect::<Vec<_>>(),
        )),
        _ => None,
    };
    let badges = ws.draw_card_point(points::CARD_BADGE, run, card, cx);
    let lineless = step.lineless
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
        let found = ws.card_contributions(points::CARD_BODY, run, card);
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
        extras = ws.draw_card_point(points::CARD_BODY, run, card, cx);
    }

    // The row's receipt: what came back, the step's own button, what
    // plugins pin on the call, and Stop while it runs.
    let mut parts = if blocked {
        Vec::new()
    } else {
        receipt_parts(&step, card, drew.is_some(), t)
    };
    parts.extend(action);
    parts.extend(badges);
    if running && !inner {
        parts.push(
            div()
                .id(SharedString::from(format!("stop-{}", card.call_id)))
                .child(btn("Stop", BtnKind::Plain, BtnSize::Small, t))
                .on_click(cx.listener(|ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.cancel(cx)
                }))
                .into_any_element(),
        );
    }
    // A sub-agent the call started: a pill at the row's end with where
    // it stands, which opens its chat (the board `tool-states`). While
    // it works, so does the call, in the color of what the person may
    // look in on.
    let child = run
        .children
        .iter()
        .filter(|child| child.kind == ChildKind::SubAgent)
        .find(|child| child.call.as_deref() == Some(card.call_id.as_str()))
        .map(|child| (child, ws.run(&child.id)));
    let child_works = child.as_ref().is_some_and(|(child, view)| {
        view.map_or(child.status.is_live(), |view| view.status.is_live())
    });
    if let Some((child, view)) = &child {
        let (state, name) = match view {
            Some(view) => (ws.run_state(view), view.agent.clone()),
            None => (State::Idle, child.title.clone()),
        };
        let id = child.id.clone();
        parts.insert(
            0,
            div()
                .id(SharedString::from(format!("sub-agent-{}", card.call_id)))
                .cursor_pointer()
                .child(state_pill(status_icon(state, t), name, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.navigate(Route::Run(id.clone()), cx)
                }))
                .into_any_element(),
        );
    }
    let kind = step.kind.or_else(|| stretch::kind(card));
    let lead = match state {
        Some(state) => status_icon(state, t).into_any_element(),
        None if child_works => {
            super::status_icon_in(State::Working, t.accent_text)
                .into_any_element()
        }
        None => feed_icon(tool_icon(&card.tool, kind), t).into_any_element(),
    };
    // A call in a card no plugin describes says its arguments.
    let subject = step
        .subject
        .clone()
        .or_else(|| (inner && drew.is_none()).then(|| card.summary.clone()))
        .unwrap_or_default();
    // Tests find the row's mark and receipt by its call (`probe`): what
    // state the mark says, and what the receipt says.
    let mark = state.map_or("none".to_owned(), |state| {
        format!("{state:?}").to_lowercase()
    });
    let lead = heiko_ui_kit::probe::attach(
        div().flex().child(lead),
        format!("mark-{}", card.call_id),
        "mark",
        mark,
    );
    let said = step
        .receipt
        .iter()
        .map(Receipt::text)
        .collect::<Vec<_>>()
        .join(" · ");
    let line = feed_row(
        lead,
        card.tool.clone(),
        subject,
        !matches!(kind, None | Some(ToolKind::People)),
        receipt(parts, folds && open, t).map(|parts| {
            heiko_ui_kit::probe::attach(
                div().flex().items_center().child(parts),
                format!("receipt-{}", card.call_id),
                "receipt",
                said,
            )
            .into_any_element()
        }),
        t,
    );
    let row = div()
        .id(SharedString::from(format!("tool-{}", card.call_id)))
        .child(if inner { in_card(line) } else { line })
        .when(card.dropped == Some(Dropped::Call), |row| {
            row.line_through()
        })
        // The whole row opens and closes what folds under it.
        .when(folds, |row| {
            let run_id = run.id.clone();
            let call_id = card.call_id.clone();
            row.cursor_pointer()
                .on_click(cx.listener(move |ws, _, _, cx| match &kept {
                    Some((open, plugin, key)) => ws.set_plugin_ui(
                        plugin,
                        key.clone(),
                        Some(serde_json::Value::Bool(!open)),
                        cx,
                    ),
                    None => ws.toggle_card(&run_id, &call_id, cx),
                }))
        });

    // What the card ends with: what a peek left out, and the file that
    // holds the whole output, which opens with the system's application.
    let more = rest.map(|rest| {
        let (run_id, call_id) = (run.id.clone(), card.call_id.clone());
        div()
            .id(SharedString::from(format!("more-{}", card.call_id)))
            .child(btn(rest.label(), BtnKind::Plain, BtnSize::Small, t))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.toggle_card_whole(&run_id, &call_id, cx)
            }))
            .into_any_element()
    });
    // An output says itself how it ended, and copies its lines.
    let (said, copy) = match step.body.as_ref().filter(|_| open) {
        Some(Body::Output {
            lines, foot, copy, ..
        }) => (Some(foot.clone()), copy.then(|| lines.join("\n"))),
        _ => (None, None),
    };
    // A closed body's foot closes with it.
    let archive = card
        .cut
        .as_ref()
        .filter(|_| !dropped && !inset && (open || step.body.is_none()))
        .map(|cut| {
            let path = std::path::PathBuf::from(&cut.archive);
            (
                num(cut.label(), t).into_any_element(),
                div()
                    .id(SharedString::from(format!("archive-{}", card.call_id)))
                    .child(btn(
                        "Read the full output",
                        BtnKind::Plain,
                        BtnSize::Small,
                        t,
                    ))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        super::open_file(&path, cx)
                    }))
                    .into_any_element(),
            )
        });
    let copy = copy.filter(|_| archive.is_none()).map(|text| {
        div()
            .id(SharedString::from(format!("copy-{}", card.call_id)))
            .debug_selector(|| "button:Copy".to_owned())
            .child(btn("Copy", BtnKind::Plain, BtnSize::Small, t))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                    text.clone(),
                ))
            }))
            .into_any_element()
    });
    let (mut facts, mut actions): (Vec<AnyElement>, Vec<AnyElement>) =
        match archive {
            Some((fact, action)) => {
                (vec![fact], more.into_iter().chain([action]).collect())
            }
            None => (Vec::new(), more.into_iter().collect()),
        };
    if let Some(said) = said.filter(|said| !said.is_empty()) {
        facts = said
            .into_iter()
            .map(|fact| num(fact, t).into_any_element())
            .collect();
    }
    if let Some((said, buttons)) = calls_foot {
        facts = said
            .into_iter()
            .map(|fact| num(fact, t).into_any_element())
            .collect();
        actions.extend(buttons);
    }
    actions.extend(copy);
    let foot = (!facts.is_empty() || !actions.is_empty())
        .then(|| card_foot(facts, actions, failed, t));
    let body: Option<AnyElement> = match &card.state {
        ToolState::Blocked { reason, .. } => Some(
            refused(card, reason, why, measure, hang, compact, t)
                .into_any_element(),
        ),
        ToolState::Flagged { .. } => None,
        // Its calls, then what is shown of it whole: a failed call
        // among them says so on its own row.
        _ if calls.is_some() => Some(
            feed_card(false, hang, t)
                .child(card_rows(calls.unwrap_or_default()))
                .children(lines)
                .children(foot)
                .into_any_element(),
        ),
        // A body its plugin draws to be worked in stands by itself.
        _ if plain && !lines.is_empty() => Some(
            feed_under(hang)
                .pb(sp(1.))
                .children(lines)
                .children(foot)
                .into_any_element(),
        ),
        _ if !lines.is_empty() || foot.is_some() => Some(
            feed_card(failed, hang, t)
                .children(lines)
                .children(foot)
                .into_any_element(),
        ),
        _ => None,
    };
    let under = (!extras.is_empty()).then(|| {
        feed_under(hang)
            .gap(sp(2.))
            .pt(sp(0.5))
            .pb(sp(1.))
            .children(extras)
    });
    div()
        .flex()
        .flex_col()
        .when(dropped, |call| call.opacity(0.7))
        .when(!lineless, |call| call.child(row))
        .children(body)
        .children(under)
        .into_any_element()
}

/// A refused call's card: what the model proposed, then why. The plugin
/// that refused it says why and draws its measure beside that; when it
/// draws nothing, the reason the model got back stands there.
fn refused(
    card: &ToolCard,
    reason: &str,
    why: Vec<AnyElement>,
    measure: Vec<AnyElement>,
    hang: Hang,
    compact: bool,
    t: &Theme,
) -> Div {
    let proposed = proposed_text(card.args())
        .into_iter()
        .flat_map(|text| {
            text.lines()
                .map(|line| format!("+ {line}"))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    let reason = if why.is_empty() {
        reason.to_owned()
    } else {
        String::new()
    };
    let meter = (!measure.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap(sp(1.5))
            .children(measure)
            .into_any_element()
    });
    refusal_card(
        &proposed,
        div().flex().flex_col().gap(sp(1.)).children(why),
        reason,
        meter,
        hang,
        compact,
        t,
    )
}

/// A child run's landing, in its parent's chat: a row that says what
/// came, and what is left to resolve under it. The row opens the
/// child's closed chat.
fn landed(
    ws: &Workspace,
    run: &RunView,
    card: &LandedCard,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let from = card.from.clone();
    let count = crate::attention::count(card.changes.len(), "change");
    // A landing heiko finished at its next start says so.
    let title = if card.recovered {
        format!("{}, finished when heiko started", card.title)
    } else {
        card.title.clone()
    };
    let row = div()
        // A chat that goes on lands more than once (ADR 0034): each
        // card by its newest change.
        .id(SharedString::from(format!(
            "landed-{}-{}",
            card.from.0,
            card.changes
                .first()
                .map_or("", |change| change.commit_id.as_str())
        )))
        .cursor_pointer()
        .child(feed_row(
            feed_icon(Icon::Land, t),
            "landed",
            title,
            false,
            receipt(vec![said(count)], false, t),
            t,
        ))
        .on_click(cx.listener(move |ws, _, _, cx| {
            ws.navigate(Route::Run(from.clone()), cx)
        }));
    let under =
        (!card.changes.is_empty() || !card.conflicts.is_empty()).then(|| {
            let at = heiko_ui_plugin::points::AtChanges {
                run: run.info(),
                changes: card.changes.clone(),
            };
            feed_under(hang)
                .gap(sp(2.))
                .pb(sp(1.5))
                .children(ws.drawn(heiko_ui_plugin::points::CHANGES, &at, cx))
                .when(!card.conflicts.is_empty(), |body| {
                    body.child(super::error_line(
                        format!(
                            "Conflicts in {}: the next turn resolves them.",
                            card.conflicts.join(", ")
                        ),
                        t,
                    ))
                })
        });
    div()
        .flex()
        .flex_col()
        .child(row)
        .children(under)
        .into_any_element()
}

/// A message heiko sent to start a turn itself (ADR 0014): resolving
/// what a landing or a merge left in conflict. As the person's messages
/// are, under heiko's mark.
fn heiko_message(text: &str, t: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(sp(3.))
        .child(brand_mark(t).size(size::AVATAR).mt(size::AVATAR_DROP))
        .child(
            message_box(t)
                .flex_1()
                .child(crate::ui::prose(text, t.text, t)),
        )
}

/// A finished fork, waiting in its parent's chat: a row that says what
/// it is, its landing under it, and the ways to its chat and to the
/// comparison. A closed fork (landed or dropped) shows nothing.
fn fork_ready(
    ws: &Workspace,
    run: &RunView,
    fork: &heiko_agent::tool::RunId,
    hang: Hang,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Option<AnyElement> {
    let view = ws.run(fork).filter(|_| !ws.is_closed(fork))?;
    let (open, compare) = (fork.clone(), fork.clone());
    let main = run.id.clone();
    let ghost =
        |label: &'static str| btn(label, BtnKind::Ghost, BtnSize::Small, t);
    let ways = vec![
        div()
            .id(SharedString::from(format!("fork-chat-{fork}")))
            .child(ghost("Open"))
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.navigate(Route::Run(open.clone()), cx)
            }))
            .into_any_element(),
        div()
            .id(SharedString::from(format!("fork-compare-{fork}")))
            .child(ghost("Compare"))
            .on_click(cx.listener(move |ws, _, _, cx| {
                cx.stop_propagation();
                ws.navigate(
                    Route::Compare {
                        main: main.clone(),
                        fork: compare.clone(),
                    },
                    cx,
                )
            }))
            .into_any_element(),
    ];
    Some(
        div()
            .flex()
            .flex_col()
            .child(feed_row(
                status_icon(ws.run_state(view), t),
                "fork",
                view.title.clone(),
                false,
                receipt(ways, false, t),
                t,
            ))
            .children(super::landing::controls(ws, view, hang, t, cx))
            .into_any_element(),
    )
}

/// A plugin's note, as a row (ADR 0074): the plugin's name, what it
/// says, then its detail and the way to the plugin's page. One that
/// warns has the icon of what it warns of.
fn plugin_note(
    ws: &Workspace,
    run: &RunView,
    index: usize,
    note: &PluginNote,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let lead = match note.tone {
        Tone::Danger => status_icon(State::Failing, t).into_any_element(),
        Tone::Warn => status_icon(State::Flagged, t).into_any_element(),
        _ => feed_icon(
            if note.plugin.contains("memory") {
                Icon::Note
            } else {
                Icon::Spark
            },
            t,
        )
        .into_any_element(),
    };
    let parts: Vec<AnyElement> = note
        .detail
        .clone()
        .map(said)
        .into_iter()
        .chain(ws.plugin_route_named(&note.plugin, &run.id).map(|route| {
            div()
                .id(SharedString::from(format!("details-{index}")))
                .child(btn("Details", BtnKind::Ghost, BtnSize::Small, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.navigate(route.clone(), cx)
                }))
                .into_any_element()
        }))
        .collect();
    div()
        .id(SharedString::from(format!("note-{index}")))
        .child(feed_row_saying(
            lead,
            short(&note.plugin),
            rich(&note.text, t.text_soft, t),
            receipt(parts, false, t),
            t,
        ))
        .into_any_element()
}

/// A rewrite no plugin draws, as a row: who rewrote the context, and
/// what it saved when the run saw it. An idle chat's compaction says
/// so, as Claude Code does.
fn rewrite(
    plugin: &str,
    tokens_seen: Option<(u64, u64)>,
    idle: bool,
    t: &Theme,
) -> AnyElement {
    let did = if idle {
        "Compacted while idle"
    } else {
        "Rewrote the context"
    };
    let saved = tokens_seen.map(|(before, after)| {
        said(format!("{} to {}", tokens(before), tokens(after)))
    });
    feed_row(
        feed_icon(Icon::Spark, t),
        short(plugin),
        did,
        false,
        receipt(saved.into_iter().collect(), false, t),
        t,
    )
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, sync::Arc, time::Duration};

    use hegel::{
        Generator as _,
        TestCase,
        generators::{self as gs},
    };
    use heiko_agent::event::StopReason;
    use heiko_ui_plugin::CallData;

    use super::{
        ItemKind,
        LineJoin,
        RowPlan,
        plan_row,
        plan_transcript_rows,
        room_steps,
        short,
        split_attachments,
    };
    use crate::view::{Item, ToolCard, ToolState};

    #[derive(Debug, Clone)]
    struct SampleItem(Item);

    hegel::pretty_print_as_debug!(ItemKind);
    hegel::pretty_print_as_debug!(SampleItem);

    /// A transcript as the spine plan reads it.
    struct Spine<'a> {
        kinds: &'a [ItemKind],
        closing_stop: bool,
        ending_draws: bool,
        compact: bool,
    }

    impl Spine<'_> {
        /// Every item's plan, as the renderer asks for each one.
        fn plan(&self) -> Vec<RowPlan> {
            (0..self.kinds.len())
                .map(|at| self.plan_at(at, &Cell::new(0)))
                .collect()
        }

        /// The plan of the item at `at`, counting in `asked` how often
        /// it asked whether the ending draws.
        fn plan_at(&self, at: usize, asked: &Cell<usize>) -> RowPlan {
            plan_row(
                at,
                self.kinds.len(),
                |at| self.kinds[at],
                self.closing_stop,
                || {
                    asked.set(asked.get() + 1);
                    self.ending_draws
                },
                self.compact,
            )
        }

        /// The plan as ADR 0074 says it, in two passes: down the chat
        /// for what stands above each item, then up it for what follows.
        fn reference(&self) -> Vec<RowPlan> {
            let message_room = if self.compact { 4. } else { 5. };
            let mut above: Option<ItemKind> = None;
            let mut plans = Vec::new();
            for &kind in self.kinds {
                let room = if kind == ItemKind::Gap || above.is_none() {
                    0.
                } else if kind == ItemKind::Message
                    || above == Some(ItemKind::Message)
                {
                    message_room
                } else if kind == ItemKind::Row && above == Some(ItemKind::Row)
                {
                    0.
                } else {
                    3.5
                };
                plans.push(RowPlan {
                    kind,
                    room_steps: room,
                    line: LineJoin {
                        joined: matches!(
                            above,
                            Some(ItemKind::Said | ItemKind::Row)
                        ),
                        last: false,
                    },
                });
                if kind != ItemKind::Gap {
                    above = Some(kind);
                }
            }
            // Past the last item, the line breaks unless the ending
            // draws; the closing stop is the end card's, not the line's.
            let mut breaks_after = !self.ending_draws;
            let looked_at = if self.closing_stop {
                self.kinds.len().saturating_sub(1)
            } else {
                self.kinds.len()
            };
            for at in (0..self.kinds.len()).rev() {
                plans[at].line.last = breaks_after;
                let kind = self.kinds[at];
                if at < looked_at && kind != ItemKind::Gap {
                    breaks_after = kind == ItemKind::Message;
                }
            }
            plans
        }
    }

    fn sample_call() -> Item {
        Item::Tool(Box::new(ToolCard {
            call_id: "c-1".into(),
            tool: "read".into(),
            summary: String::new(),
            state: ToolState::Done { summary: None },
            data: Arc::new(CallData::default()),
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
        }))
    }

    fn sample_stop(stop: StopReason) -> Item {
        Item::Stop {
            stop,
            turns: 1,
            tokens: 10,
            cost: 0.0,
            plugin_cost: 0.0,
        }
    }

    #[hegel::composite]
    fn transcript_items(tc: &TestCase) -> Vec<Item> {
        let palette = vec![
            Item::User("go".into()),
            Item::Heiko("conflict".into()),
            Item::Pictures(Vec::new()),
            Item::Text("done".into()),
            Item::TurnEnd { turn: 1 },
            sample_stop(StopReason::Stop),
            sample_stop(StopReason::Cancelled),
            sample_stop(StopReason::Error("boom".into())),
            sample_call(),
            Item::Thinking {
                text: "hm".into(),
                secs: Some(1),
            },
            Item::Retry {
                attempt: 1,
                delay: Duration::from_secs(1),
                error: "timeout".into(),
            },
            Item::Rewrite {
                plugin: "compact".into(),
                tokens: Some((100, 40)),
                key: None,
                idle: false,
            },
            Item::Anchor {
                plugin: "luau-plugins".into(),
                key: "note-0".into(),
                by: None,
            },
        ];
        let palette: Vec<SampleItem> =
            palette.into_iter().map(SampleItem).collect();
        tc.draw(gs::vecs(gs::sampled_from(palette)).max_size(24))
            .into_iter()
            .map(|s| s.0)
            .collect()
    }

    #[hegel::composite]
    fn kinds(tc: &TestCase) -> Vec<ItemKind> {
        tc.draw(
            gs::vecs(gs::sampled_from(vec![
                ItemKind::Row,
                ItemKind::Said,
                ItemKind::Message,
                ItemKind::Gap,
            ]))
            .max_size(24),
        )
    }

    /// `plan_transcript_rows` projects any `Item` slice onto ADR 0074's
    /// two-pass reference spine: `Message` items break the line, `Gap`
    /// items never double-space or break continuity, `joined` holds iff
    /// the preceding non-gap item was on the line, and `last` holds iff
    /// the next non-gap item (before any closing `Item::Stop`) breaks the
    /// line or the transcript ends.
    #[hegel::test(test_cases = 400)]
    fn plan_transcript_rows_keeps_adr_0074s_laws(tc: TestCase) {
        let items = tc.draw(transcript_items().print_as_debug());
        let compact = tc.draw(gs::booleans());
        let plans = plan_transcript_rows(&items, compact);
        assert_eq!(plans.len(), items.len());

        let mapped_kinds: Vec<ItemKind> =
            items.iter().map(ItemKind::of).collect();
        let closing_stop = matches!(items.last(), Some(Item::Stop { .. }));
        let reference = Spine {
            kinds: &mapped_kinds,
            closing_stop,
            ending_draws: false,
            compact,
        }
        .reference();
        assert_eq!(plans, reference);

        let looked_at = items.len() - usize::from(closing_stop);
        for (at, plan) in plans.iter().enumerate() {
            assert_eq!(plan.kind, mapped_kinds[at]);
            if plan.kind == ItemKind::Gap {
                assert_eq!(plan.room_steps, 0.);
            }
            let prev_non_gap = mapped_kinds[..at]
                .iter()
                .copied()
                .rfind(|k| *k != ItemKind::Gap);
            assert_eq!(
                plan.line.joined,
                prev_non_gap.is_some_and(ItemKind::on_line),
                "joined law at {at}"
            );
            let next_non_gap = mapped_kinds[(at + 1).min(looked_at)..looked_at]
                .iter()
                .copied()
                .find(|k| *k != ItemKind::Gap);
            assert_eq!(
                plan.line.last,
                next_non_gap.is_none_or(|k| !k.on_line()),
                "last law at {at}"
            );
        }
    }

    /// Every item's plan is what ADR 0074's laws say, read off an
    /// independent two-pass reference: a message breaks the line, gaps
    /// take no room and break nothing, an item is joined iff the item on
    /// the line above it is on the line, and it is last iff what follows
    /// it is a message or an ending that draws nothing. The ending is
    /// asked only when nothing follows on the line.
    #[hegel::test(test_cases = 400)]
    fn the_spine_plan_keeps_adr_0074s_laws(tc: TestCase) {
        let kinds = tc.draw(kinds());
        let closing_stop = tc.draw(gs::booleans()) && !kinds.is_empty();
        let spine = Spine {
            kinds: &kinds,
            closing_stop,
            ending_draws: tc.draw(gs::booleans()),
            compact: tc.draw(gs::booleans()),
        };
        let reference = spine.reference();
        assert_eq!(spine.plan(), reference);
        let looked_at = kinds.len() - usize::from(closing_stop);
        for (at, plan) in reference.iter().enumerate() {
            // A message breaks the line: nothing after it joins up
            // through it, and what stands above it is the line's last.
            let above = kinds[..at].iter().rfind(|k| **k != ItemKind::Gap);
            if above == Some(&ItemKind::Message) {
                assert!(!plan.line.joined, "joined through a message at {at}");
            }
            let next = kinds[(at + 1).min(looked_at)..looked_at]
                .iter()
                .find(|k| **k != ItemKind::Gap);
            if next == Some(&ItemKind::Message) {
                assert!(plan.line.last, "line runs into a message at {at}");
            }
            let asked = Cell::new(0);
            spine.plan_at(at, &asked);
            assert_eq!(asked.get(), usize::from(next.is_none()), "at {at}");
        }
    }

    /// Gaps never double the room or break the line: putting gaps
    /// anywhere before the closing stop leaves every other item's plan
    /// as it was.
    #[hegel::test(test_cases = 400)]
    fn gaps_change_no_other_items_plan(tc: TestCase) {
        let kinds = tc.draw(kinds());
        let closing_stop = tc.draw(gs::booleans()) && !kinds.is_empty();
        let ending_draws = tc.draw(gs::booleans());
        let compact = tc.draw(gs::booleans());
        // How many gaps go before each item, and after the last one
        // unless the last is the closing stop.
        let slots = kinds.len() + usize::from(!closing_stop);
        let gaps = tc.draw(
            gs::vecs(gs::integers::<usize>().max_value(3))
                .min_size(slots)
                .max_size(slots),
        );
        let mut spaced = Vec::new();
        let mut moved = Vec::new();
        for (at, kind) in kinds.iter().enumerate() {
            spaced.extend(std::iter::repeat_n(ItemKind::Gap, gaps[at]));
            moved.push(spaced.len());
            spaced.push(*kind);
        }
        if !closing_stop {
            spaced
                .extend(std::iter::repeat_n(ItemKind::Gap, gaps[kinds.len()]));
        }
        let plan = |kinds: &[ItemKind]| {
            Spine {
                kinds,
                closing_stop,
                ending_draws,
                compact,
            }
            .plan()
        };
        let plain = plan(&kinds);
        let spaced = plan(&spaced);
        for (at, to) in moved.into_iter().enumerate() {
            assert_eq!(spaced[to], plain[at], "item {at} moved to {to}");
        }
    }

    fn plan_of(
        kinds: &[ItemKind],
        closing_stop: bool,
        ending_draws: bool,
    ) -> Vec<RowPlan> {
        Spine {
            kinds,
            closing_stop,
            ending_draws,
            compact: false,
        }
        .plan()
    }

    #[test]
    fn a_message_breaks_the_line() {
        use ItemKind::{Message, Row};
        let plans = plan_of(&[Row, Message, Row], false, false);
        assert!(plans[0].line.last);
        assert!(!plans[2].line.joined);
        assert_eq!(plans[1].room_steps, 5.);
        assert_eq!(plans[2].room_steps, 5.);
    }

    #[test]
    fn gaps_take_no_room_and_keep_the_line() {
        use ItemKind::{Gap, Row, Said};
        let plans = plan_of(&[Said, Gap, Gap, Row], false, false);
        assert_eq!(plans[1].room_steps, 0.);
        assert_eq!(plans[2].room_steps, 0.);
        assert!(!plans[0].line.last && plans[3].line.joined);
        assert_eq!(plans[3].room_steps, 3.5);
        // A gap above the first item does not join it to anything.
        let plans = plan_of(&[Gap, Row], false, false);
        assert!(!plans[1].line.joined);
        assert_eq!(plans[1].room_steps, 0.);
    }

    #[test]
    fn the_line_runs_on_into_an_ending_that_draws() {
        use ItemKind::{Gap, Row};
        assert!(!plan_of(&[Row, Gap], false, true)[0].line.last);
        assert!(plan_of(&[Row, Gap], false, false)[0].line.last);
    }

    /// The run's last stop is the end card's: the line does not run
    /// into it, though it is itself a row on the line.
    #[test]
    fn a_closing_stop_is_left_to_the_end_card() {
        use ItemKind::Row;
        let plans = plan_of(&[Row, Row], true, false);
        assert!(plans[0].line.last);
        assert!(plans[1].line.joined && plans[1].line.last);
        assert!(!plan_of(&[Row, Row], false, false)[0].line.last);
    }

    /// What the agent said after a message stands under it, on a line
    /// of its own that starts there.
    #[test]
    fn words_after_a_message_start_the_line() {
        use ItemKind::{Message, Said};
        let plans = plan_of(&[Message, Said], false, false);
        assert_eq!(plans[0].room_steps, 0.);
        assert!(!plans[1].line.joined && plans[1].line.last);
    }

    #[test]
    fn a_row_says_a_plugins_name_without_heikos() {
        assert_eq!(short("heiko-memory"), "memory");
        assert_eq!(short("linear"), "linear");
    }

    /// The person's message breaks the line, what the agent said and
    /// did is on it, and what draws nothing takes no room.
    #[test]
    fn items_are_messages_words_rows_or_gaps() {
        assert_eq!(ItemKind::of(&Item::User("go".into())), ItemKind::Message);
        assert_eq!(ItemKind::of(&Item::Text("done".into())), ItemKind::Said);
        assert_eq!(ItemKind::of(&Item::TurnEnd { turn: 1 }), ItemKind::Gap);
        let reasoning = Item::Thinking {
            text: String::new(),
            secs: Some(1),
        };
        assert_eq!(ItemKind::of(&reasoning), ItemKind::Row);
        let anchor = Item::Anchor {
            plugin: "luau-plugins".into(),
            key: "note-0".into(),
            by: Some("heiko-goal".into()),
        };
        assert_eq!(ItemKind::of(&anchor), ItemKind::Row);
        assert!(!ItemKind::Message.on_line());
        assert!(ItemKind::Said.on_line() && ItemKind::Row.on_line());
    }

    /// Rows that follow one another touch; anything else stands apart.
    #[test]
    fn rows_touch_and_words_stand_apart() {
        use ItemKind::{Message, Row, Said};
        for compact in [false, true] {
            assert_eq!(room_steps(Some(Row), Row, compact), 0.);
            assert_eq!(room_steps(Some(Said), Row, compact), 3.5);
            assert_eq!(room_steps(Some(Row), Said, compact), 3.5);
            assert_eq!(room_steps(None, Message, compact), 0.);
        }
        assert_eq!(room_steps(Some(Message), Row, false), 5.);
        assert_eq!(room_steps(Some(Row), Message, false), 5.);
        // A phone's column has a 16 px gap (`.pbody.pad`).
        assert_eq!(room_steps(Some(Message), Row, true), 4.);
        assert_eq!(room_steps(Some(Row), Message, true), 4.);
    }

    #[test]
    fn empty_transcript_plans_no_rows() {
        assert_eq!(plan_transcript_rows(&[], false), Vec::<RowPlan>::new());
        assert_eq!(plan_transcript_rows(&[], true), Vec::<RowPlan>::new());
    }

    /// A non-quiet `Item::Stop` mid-transcript draws as a row and keeps
    /// the line going, whereas at the very end `content` yields `None` so
    /// the end card draws it instead — and the item before it ends the
    /// line when no end card follows.
    #[test]
    fn plan_transcript_rows_leaves_a_trailing_stop_to_the_end_card() {
        let mid_stop = vec![
            sample_call(),
            sample_stop(StopReason::Error("rate limit".into())),
            Item::Text("recovered".into()),
        ];
        let mid_plans = plan_transcript_rows(&mid_stop, false);
        assert!(!mid_plans[0].line.last);
        assert!(mid_plans[1].line.joined && !mid_plans[1].line.last);
        assert!(mid_plans[2].line.joined && mid_plans[2].line.last);

        let end_stop =
            vec![sample_call(), sample_stop(StopReason::Error("boom".into()))];
        let end_plans = plan_transcript_rows(&end_stop, false);
        assert!(end_plans[0].line.last);
    }

    #[test]
    fn attached_files_are_named_not_shown() {
        let text = "use them\n\n<attached file=\"a.md\">\nA\n</attached>\n\n<attached file=\"b.rs\">\nB\n</attached>";
        assert_eq!(split_attachments(text), ("use them", vec!["a.md", "b.rs"]));
        assert_eq!(split_attachments("plain"), ("plain", vec![]));
    }
}
