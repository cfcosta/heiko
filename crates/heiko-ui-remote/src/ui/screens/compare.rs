//! A run and one of its forks, side by side, under their checkpoints
//! (ADR 0075's look): the turns as rounded marks on two lines, each
//! branch with its status icon, the words it ran with, its measures and
//! what it can do, then the code of both and where they differ.

use gpui::{
    AnyElement,
    Context,
    Div,
    Hsla,
    SharedString,
    div,
    prelude::*,
    relative,
    rems,
};
use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    PluginStatus,
    points::{self, AtCard},
};

use crate::{
    route::Route,
    theme::{Design as _, Theme, Type, radius, size, sp},
    ui::{self, BarsLook, BtnKind, BtnSize, State, landing, mono, rich},
    view::{
        CodeState,
        FileKind,
        FileStat,
        Origin,
        RunView,
        Tone,
        ToolCard,
        tokens,
    },
    workspace::Workspace,
};

pub fn render(
    ws: &Workspace,
    main: &RunId,
    fork: &RunId,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let (Some(main), Some(fork)) = (ws.run(main), ws.run(fork)) else {
        return ui::empty("That run is not in this workspace.", t)
            .into_any_element();
    };
    let at = match fork.origin {
        Origin::Fork { turn, .. } => turn,
        _ => main.turn,
    };
    let steer = fork.items.iter().find_map(|item| match item {
        crate::view::Item::User(text) => Some(text.clone()),
        _ => None,
    });

    let columns = div()
        .flex()
        .when(compact, |row| row.flex_col())
        .gap(sp(if compact { 6. } else { 10. }))
        .child(branch(ws, main, t, cx))
        .child(branch(ws, fork, t, cx));

    ui::screen(
        "compare",
        compact,
        div()
            .flex()
            .flex_col()
            .gap(sp(5.))
            .child(ui::page_title(
                format!("{} and {}", main.title, fork.title),
                compact,
                t,
            ))
            .child(checkpoints(main, fork, at, steer, compact, t))
            .child(columns)
            .child(code(ws, main, fork, compact, t, cx)),
    )
    .into_any_element()
}

/// How wide the timeline's lines are, in rems: 2 px.
const LINE: f32 = 0.125;
/// A turn's mark on its line, in rems: 10 px.
const SQUARE: f32 = 0.625;
/// How far down the timeline each line is, in rems.
const MAIN_Y: f32 = 1.375;
const FORK_Y: f32 = 4.375;

/// The main line of turns as rounded marks, and the fork leaving it at
/// its checkpoint.
fn checkpoints(
    main: &RunView,
    fork: &RunView,
    at: u32,
    steer: Option<String>,
    compact: bool,
    t: &Theme,
) -> impl IntoElement {
    let main_turns = main.turn.max(1);
    let fork_turns = fork.turn.saturating_sub(at);
    let fork_end = at + fork_turns.max(1);
    let total = main_turns.max(fork_end).max(2) as f32;
    // The lines leave room at their end for the branches' names: more
    // of it on a phone.
    let span = if compact { 0.6 } else { 0.8 };
    let x = move |turn: u32| {
        0.01 + span * (turn.saturating_sub(1) as f32 / (total - 1.))
    };
    let (main_color, fork_color) = (t.text_soft, t.accent_text);

    let line = |from: u32, to: u32, y: f32, color: Hsla| {
        div()
            .absolute()
            .left(relative(x(from)))
            .w(relative(x(to) - x(from)))
            .top(rems(y))
            .h(rems(LINE))
            .bg(color)
    };
    let node = |turn: u32, y: f32, color: Hsla| {
        div()
            .absolute()
            .left(relative(x(turn)))
            .top(rems(y - (SQUARE - LINE) / 2.))
            .ml(rems(-SQUARE / 2.))
            .size(rems(SQUARE))
            .rounded(radius::KEY)
            .bg(color)
    };
    let label = |turn: u32, y: f32, text: String, color: Hsla| {
        div()
            .typeset(Type::LABEL)
            .text_color(color)
            .child(text)
            .absolute()
            .left(relative(x(turn)))
            .top(rems(y - 0.4375))
            .ml(sp(4.))
            .whitespace_nowrap()
    };

    div()
        .relative()
        .h(rems(6.5))
        .w_full()
        .overflow_hidden()
        .child(line(1, main_turns, MAIN_Y, main_color))
        // The fork leaves the main line straight down, then runs on.
        .child(
            div()
                .absolute()
                .left(relative(x(at)))
                .top(rems(MAIN_Y))
                .ml(rems(-LINE / 2.))
                .w(rems(LINE))
                .h(rems(FORK_Y - MAIN_Y + LINE))
                .bg(fork_color),
        )
        .child(line(at, fork_end, FORK_Y, fork_color))
        .children((1..=main_turns).map(|turn| node(turn, MAIN_Y, main_color)))
        .children((1..=fork_turns).map(|n| node(at + n, FORK_Y, fork_color)))
        .children(turn_labels(main_turns, at, compact, x).into_iter().map(
            |(turn, text)| {
                mono(
                    text,
                    Type::MICRO,
                    if turn == at { t.text } else { t.dim },
                )
                .absolute()
                .left(relative(x(turn)))
                .top_0()
                .ml(rems(-SQUARE / 2.))
                .whitespace_nowrap()
            },
        ))
        .child(label(main_turns, MAIN_Y, main.title.clone(), main_color))
        .child(label(fork_end, FORK_Y, fork.title.clone(), fork_color))
        .when_some(steer, |graph, steer| {
            graph.child(
                ui::text(
                    format!("\u{201c}{steer}\u{201d}"),
                    Type::CAPTION,
                    t.dim,
                )
                .absolute()
                .left(relative(x(at)))
                .top(rems(FORK_Y + 0.75))
                .ml(sp(4.))
                .whitespace_nowrap(),
            )
        })
}

/// About how wide a character of a turn's label is, in rems (11 px
/// code face).
const LABEL_CHAR: f32 = 0.4125;
/// About how wide the timeline is, in rems: a phone's column, or the
/// reading column.
const GRAPH: (f32, f32) = (22.375, 45.);

/// The main line's turns that are labelled, and their labels: the
/// fork's always, and any other whose label has room after the one
/// before it, as turns crowd on a phone.
fn turn_labels(
    turns: u32,
    at: u32,
    compact: bool,
    x: impl Fn(u32) -> f32,
) -> Vec<(u32, String)> {
    let width = if compact { GRAPH.0 } else { GRAPH.1 };
    let label = |turn: u32| {
        if turn == at {
            format!("t{turn} · fork")
        } else {
            format!("t{turn}")
        }
    };
    // Where a label at `turn` ends, as a share of the timeline.
    let end = |turn: u32| {
        x(turn) + (label(turn).chars().count() as f32 + 1.) * LABEL_CHAR / width
    };
    let mut shown: Vec<u32> = Vec::new();
    for turn in 1..=turns {
        let fits_before = shown.last().is_none_or(|&last| end(last) <= x(turn));
        // A turn before the fork leaves room for the fork's label.
        let fits_after = turn >= at || at > turns || end(turn) <= x(at);
        if turn == at {
            // The fork's label takes the place of one it would cover.
            shown.retain(|&last| end(last) <= x(at));
            shown.push(turn);
        } else if fits_before && fits_after {
            shown.push(turn);
        }
    }
    shown.into_iter().map(|turn| (turn, label(turn))).collect()
}

/// How many lines of a file's diff the screen shows before cutting.
const DIFF_LINES: usize = 60;

/// What the fork keeps, among its folding cards, while "Where they
/// differ" is hidden.
const DIFFER: &str = "compare:differ";

/// The code of both branches: what each changed after the fork point,
/// and how the fork's code differs from the run's.
fn code(
    ws: &Workspace,
    main: &RunView,
    fork: &RunView,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    let section = div().flex().flex_col().gap(sp(4.));
    let code = match ws.branch_code(&main.id, &fork.id) {
        None | Some(CodeState::Loading) => {
            return section.child(ui::sub_heading("Code", t)).child(
                ui::text("Reading both branches' code…", Type::SMALL, t.dim),
            );
        }
        Some(CodeState::Unavailable(why)) => {
            return section
                .child(ui::sub_heading("Code", t))
                .child(ui::text(why.clone(), Type::SMALL, t.dim));
        }
        Some(CodeState::Ready(code)) => code,
    };
    let changed = |run: &RunView, files: &[FileStat]| {
        let (added, removed) = files
            .iter()
            .fold((0, 0), |(a, r), file| (a + file.added, r + file.removed));
        let count = match files.len() {
            0 => "no changes".to_owned(),
            1 => "1 file".to_owned(),
            n => format!("{n} files"),
        };
        // Stacked, a column says whose code it is.
        let count = if compact {
            format!("{} · {count}", run.title)
        } else {
            count
        };
        div()
            .flex_1()
            .min_w(rems(0.))
            .flex()
            .flex_col()
            .child(
                heading_row(ui::sub_heading("Code", t), t).child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .gap(sp(2.))
                        .child(ui::num(count, t).text_color(t.dim))
                        .when(!files.is_empty(), |meta| {
                            meta.child(ui::change_counts(added, removed, t))
                        }),
                ),
            )
            .children(files.iter().map(|file| file_row(file, t)))
    };
    // Shown until the person hides it.
    let hidden = ws.card_open(&fork.id, DIFFER);
    let toggle = (!code.between.is_empty()).then(|| {
        let fork = fork.id.clone();
        div()
            .id("compare-differ-toggle")
            .flex_shrink_0()
            .child(ui::btn(
                if hidden { "Show" } else { "Hide" },
                BtnKind::Ghost,
                BtnSize::Small,
                t,
            ))
            .on_click(cx.listener(move |ws, _, _, cx| {
                ws.toggle_card(&fork, DIFFER, cx)
            }))
    });
    let between = if code.between.is_empty() {
        ui::text("Both branches have the same code.", Type::SMALL, t.dim)
    } else {
        div()
            .flex()
            .flex_col()
            .children(code.between.iter().map(|file| {
                let shown = &file.lines[..file.lines.len().min(DIFF_LINES)];
                let hidden = file.lines.len() - shown.len();
                div()
                    .flex()
                    .flex_col()
                    .child(file_row(&file.stat, t))
                    .child(heiko_ui_kit::diff::numbered(
                        shown,
                        // A diff that came without its numbers has none.
                        file.numbers.get(..shown.len()),
                        heiko_ui_kit::syntax::Lang::of_path(&file.stat.path),
                        t,
                    ))
                    .when(hidden > 0, |file| {
                        file.child(
                            mono(
                                format!("{hidden} more lines"),
                                Type::CAPTION,
                                t.dim,
                            )
                            .py(sp(2.)),
                        )
                    })
            }))
    };
    section
        .child(
            div()
                .flex()
                .when(compact, |row| row.flex_col())
                .gap(sp(if compact { 6. } else { 10. }))
                .child(changed(main, &code.main))
                .child(changed(fork, &code.fork)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(
                    heading_row(
                        ui::cell_row(vec![
                            ui::sub_heading("Where they differ", t)
                                .into_any_element(),
                            ui::badge(code.between.len().to_string(), false, t)
                                .into_any_element(),
                        ]),
                        t,
                    )
                    .children(toggle),
                )
                .when(!hidden, |differ| differ.child(between)),
        )
}

/// A heading over a group, with something at its right, over a line.
fn heading_row(heading: impl IntoElement, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(sp(3.))
        .min_h(size::ROW)
        .pb(sp(1.5))
        .border_b_1()
        .border_color(t.border)
        .child(heading)
}

/// A changed file over a line: its kind, path and line counts.
fn file_row(file: &FileStat, t: &Theme) -> Div {
    let color = match file.kind {
        FileKind::Added => t.added_text,
        FileKind::Modified => t.text_soft,
        FileKind::Removed => t.red,
    };
    div()
        .flex()
        .items_center()
        .gap(sp(2.5))
        .min_h(size::FILE_HEAD)
        .border_b_1()
        .border_color(t.border)
        .child(ui::num(file.kind.letter().to_string(), t).text_color(color))
        .child(
            div()
                .flex_1()
                .min_w(rems(0.))
                .truncate()
                .typeset(Type::PATH)
                .text_color(t.text)
                .child(file.path.clone()),
        )
        .child(ui::change_counts(file.added, file.removed, t))
}

/// A measure of a branch: its name over its number.
fn stat(name: &str, t: &Theme) -> Div {
    div()
        .flex_1()
        .min_w(rems(0.))
        .flex()
        .flex_col()
        .gap(sp(1.))
        .child(ui::text(name.to_owned(), Type::LABEL, t.dim))
}

/// A test run's measure: how many passed of how many, over a row of
/// bars, those that passed lit. `state` is `passed / total`; anything
/// else is shown as it is.
fn tests(state: &str, t: &Theme) -> Div {
    let counts = state.split_once(" / ").and_then(|(passed, total)| {
        let passed: usize = passed.trim().parse().ok()?;
        let total: usize = total.trim().parse().ok()?;
        (total > 0 && passed <= total).then_some((passed, total))
    });
    let Some((passed, total)) = counts else {
        return stat("Tests", t).child(ui::figure(state.to_owned(), t));
    };
    let color = if passed == total { t.green } else { t.red };
    stat("Tests", t)
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(sp(1.5))
                .child(ui::figure(passed.to_string(), t))
                .child(ui::text(format!("of {total}"), Type::SMALL, t.dim)),
        )
        .child(div().max_w(size::METER).child(ui::bars(
            passed,
            total,
            BarsLook::In { color, calm: true },
            &[],
            t,
        )))
}

fn branch(
    ws: &Workspace,
    run: &RunView,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    // What the newest card with one says of the branch: its tests.
    let tests_stat = run.items.iter().rev().find_map(|item| match item {
        crate::view::Item::Tool(card) => card_stat(ws, run, card),
        _ => None,
    });
    let failing = tests_stat.as_ref().filter(|stat| stat.tone == Tone::Danger);
    let id = run.id.clone();
    let keep_id = run.id.clone();
    // A branch on another model than coder's default can make it one.
    let make_default = Some(Workspace::model_of(run)).filter(|choice| {
        ws.catalog.models.default_for("coder").model != choice.model
    });
    let diff = run.last_diff().map(|(card, lines, numbers)| {
        div()
            .flex()
            .flex_col()
            .gap(sp(1.))
            .child(ui::num(card.summary.clone(), t).text_color(t.dim))
            .child(heiko_ui_kit::diff::numbered(
                &lines,
                Some(&numbers),
                card.args()
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .and_then(heiko_ui_kit::syntax::Lang::of_path),
                t,
            ))
    });
    let mark = match failing {
        Some(_) => State::Failing,
        None => ui::status_mark_state(&run.status),
    };
    // Which model the branch ran on: what a comparison is about.
    let choice = Workspace::model_of(run);
    let kept = ws.kept_branch.as_ref() == Some(&run.id);

    div()
        .flex_1()
        .min_w(rems(0.))
        .flex()
        .flex_col()
        .gap(sp(3.))
        .child(heading_row(
            ui::cell_row(vec![
                ui::status_icon(mark, t).into_any_element(),
                div()
                    .typeset(Type::TITLE)
                    .font_weight(crate::theme::weight::EMPHASIS)
                    .text_color(t.text)
                    .child(run.title.clone())
                    .into_any_element(),
            ]),
            t,
        ))
        .child(ui::with_sentence(
            [
                ui::Phrase::Said("with".into()),
                ui::Phrase::Word(
                    ui::word(choice.model.clone(), t).into_any_element(),
                ),
                ui::Phrase::Word(
                    ui::word(choice.effort.label(), t).into_any_element(),
                ),
            ],
            t,
        ))
        .child(
            div()
                .flex()
                .items_start()
                .gap(sp(4.))
                .py(sp(3.))
                .border_y_1()
                .border_color(t.border)
                .child(
                    stat("Turns", t)
                        .child(ui::figure(run.turn.to_string(), t)),
                )
                .child(
                    stat("Tokens", t)
                        .child(ui::figure(tokens(run.usage.tokens), t)),
                )
                .child(match &tests_stat {
                    Some(stat) => tests(&stat.state, t),
                    None => stat("Tests", t).child(ui::figure("—", t)),
                }),
        )
        .children(run.last_text().map(|text| {
            div()
                .typeset(Type::LEAD)
                .leading(1.6)
                .child(rich(text, t.text, t))
        }))
        .children(diff)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(1.5))
                .pt(sp(1.))
                .child(
                    div()
                        .id(SharedString::from(format!("keep-{}", run.id)))
                        .child(if kept {
                            // Kept: the button says so with its check.
                            ui::btn_with(
                                Some(
                                    ui::status_icon(State::Met, t)
                                        .into_any_element(),
                                ),
                                "Kept",
                                None,
                                BtnKind::Plain,
                                BtnSize::Small,
                                t,
                            )
                        } else {
                            ui::btn(
                                "Keep this branch",
                                BtnKind::Primary,
                                BtnSize::Small,
                                t,
                            )
                        })
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.keep_branch(&keep_id, cx)
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("open-{}", run.id)))
                        .child(ui::btn(
                            "Open the chat",
                            BtnKind::Ghost,
                            BtnSize::Small,
                            t,
                        ))
                        .on_click(cx.listener(move |ws, _, _, cx| {
                            ws.navigate(Route::Run(id.clone()), cx)
                        })),
                )
                .when_some(make_default, |row, choice| {
                    let label = "Make it coder\u{2019}s default";
                    row.child(
                        div()
                            .id(SharedString::from(format!(
                                "default-{}",
                                run.id
                            )))
                            .child(ui::btn(
                                label,
                                BtnKind::Ghost,
                                BtnSize::Small,
                                t,
                            ))
                            .on_click(cx.listener(move |ws, _, _, cx| {
                                ws.set_default_model(
                                    "coder",
                                    choice.clone(),
                                    cx,
                                )
                            })),
                    )
                }),
        )
        .children(landing::controls(ws, run, ui::Hang::Flush, t, cx))
}

/// What a plugin says of `card` for the branch (`CARD_STAT`): the
/// first to answer.
pub(crate) fn card_stat(
    ws: &Workspace,
    run: &RunView,
    card: &ToolCard,
) -> Option<PluginStatus> {
    let contexts: Vec<(&str, AtCard)> = ws
        .plugin_names()
        .into_iter()
        .map(|name| (name, crate::views::at_card(run, card, name)))
        .collect();
    let at = |plugin: &str| {
        contexts
            .iter()
            .find(|(name, _)| *name == plugin)
            .map(|(_, at)| at)
    };
    let (_, stat) = ws
        .contributions_named(points::CARD_STAT, at)
        .into_iter()
        .next()?;
    Some(stat)
}

#[cfg(test)]
mod tests {
    use hegel::generators::{self as gs};

    use super::*;

    /// The timeline's `x` for `turns` main turns and a fork that runs
    /// to `fork_end`, as [`checkpoints`] lays it out.
    fn x_of(turns: u32, fork_end: u32, compact: bool) -> impl Fn(u32) -> f32 {
        let total = turns.max(fork_end).max(2) as f32;
        let span = if compact { 0.6 } else { 0.8 };
        move |turn: u32| {
            0.01 + span * (turn.saturating_sub(1) as f32 / (total - 1.))
        }
    }

    /// For any main line and fork, on a phone or a desktop: the fork's
    /// turn is always labelled, labels go left to right, and none runs
    /// into the next.
    #[hegel::test(test_cases = 500)]
    fn turn_labels_never_run_into_each_other(tc: hegel::TestCase) {
        let turns = tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
        let at = tc.draw(gs::integers::<u32>().min_value(1).max_value(turns));
        let fork_end =
            at + tc.draw(gs::integers::<u32>().min_value(1).max_value(40));
        let compact = tc.draw(gs::booleans());
        let x = x_of(turns, fork_end, compact);
        let shown = turn_labels(turns, at, compact, &x);
        assert!(shown.iter().any(|(turn, _)| *turn == at), "{shown:?}");
        let width = if compact { GRAPH.0 } else { GRAPH.1 };
        for pair in shown.windows(2) {
            let ((a, text), (b, _)) = (&pair[0], &pair[1]);
            assert!(a < b, "{shown:?}");
            let end = x(*a)
                + (text.chars().count() as f32 + 1.) * LABEL_CHAR / width;
            assert!(end <= x(*b) + f32::EPSILON, "{shown:?}");
        }
    }

    /// Pinned: the demo's compare on a phone (three main turns, the fork
    /// at the second running eight more): "t2 · fork" covered "t3".
    #[test]
    fn a_phone_drops_the_turn_the_forks_label_covers() {
        let x = x_of(3, 10, true);
        let shown = turn_labels(3, 2, true, &x);
        assert_eq!(
            shown,
            vec![(1, "t1".to_owned()), (2, "t2 · fork".to_owned())]
        );
        // A longer main line in the reading column labels its turns
        // past the fork too.
        let x = x_of(12, 10, false);
        assert!(turn_labels(12, 2, false, &x).len() > 2);
    }
}
