//! Active work (ADR 0080): every open run of every project, by what needs
//! the person, what is working and what is idle, with the run's own
//! controls: open, stop, close.

use heiko_agent::tool::RunId;
use heiko_ui_kit_rune::{
    assets::State,
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, Weight, size, sp, text_style, text_style_weighted},
};
use heiko_ui_state::{
    active::{ActiveRun, ActiveWork, Lane},
    workspace::WorkspaceEvent,
};
use rune::{Cursor, El, col, row, text};

use crate::{
    screens::{page_shell, run_state},
    state::{RuneShellState, ShellLayout},
};

/// The mark a row of Active work is drawn with: the sidebar's own, so
/// a run looks the same in both.
fn active_state(s: &RuneShellState, row: &ActiveRun) -> State {
    s.runs
        .iter()
        .find(|run| run.id == row.run.0.as_ref())
        .map_or(State::Idle, run_state)
}

/// What a row says under its title: its project, and its issue.
fn row_line(row: &ActiveRun) -> String {
    match &row.issue {
        Some(issue) => format!("{} · {issue}", row.project_name),
        None => row.project_name.clone(),
    }
}

pub(crate) fn active_screen(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let work = s.with_workspace(|ws| ws.active_work());
    page_shell(layout, "Active work", active_body(s, &work, layout, t), t)
}

fn active_body(
    s: &RuneShellState,
    work: &ActiveWork,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let mut body = col().w_full().min_w(0.0).gap(sp(5.0));
    if work.is_empty() {
        return body.child(
            text("No run is open in any project.")
                .key("active-empty")
                .font(text_style(Type::BODY))
                .color(t.muted),
        );
    }
    for lane in Lane::ALL {
        let rows: Vec<&ActiveRun> = work.lane(lane).collect();
        if rows.is_empty() {
            continue;
        }
        let key = match lane {
            Lane::NeedsYou => "active-lane-needs-you",
            Lane::Working => "active-lane-working",
            Lane::Idle => "active-lane-idle",
        };
        let mut section = col().key(key).w_full().min_w(0.0).child(
            row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(sp(2.0))
                .pb(sp(2.0))
                .child(
                    text(lane.title())
                        .font(text_style_weighted(
                            Type::CONTROL,
                            Weight::SEMIBOLD,
                        ))
                        .color(t.muted),
                )
                .child(pieces::badge(
                    rows.len().to_string(),
                    lane == Lane::NeedsYou,
                    t,
                )),
        );
        for row in rows {
            section = section.child(active_row(s, row, layout, t));
        }
        body = body.child(section);
    }
    body
}

fn active_row(
    s: &RuneShellState,
    item: &ActiveRun,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let open_id = item.run.clone();
    let state = active_state(s, item);
    let mut line = row()
        .key(format!("active-run-{}", item.run))
        .role("button")
        .label(item.title.clone())
        .focusable(true)
        .w_full()
        .min_w(0.0)
        .min_h(size::TABLE_ROW)
        .px(sp(3.0))
        .py(sp(2.5))
        .center_y()
        .gap(sp(2.5))
        .cursor(Cursor::Pointer)
        .hover_fill(t.card)
        .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
        .on_press(move |state: &mut RuneShellState| {
            open_active(state, &open_id);
        })
        .child(pieces::status_icon(state, t))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(sp(0.5))
                .child(
                    text(&item.title)
                        .font(text_style(Type::ENTRY))
                        .color(t.text)
                        .truncate(),
                )
                .child(
                    text(row_line(item))
                        .font(text_style(Type::CAPTION))
                        .color(t.dim)
                        .truncate(),
                ),
        );
    if item.unread > 0 && !layout.is_phone() {
        line = line.child(pieces::row_meta(
            heiko_ui_data::format::counted(item.unread, "new reply"),
            t,
        ));
    }
    let run = item.run.clone();
    let control = if item.live {
        pieces::btn("Stop", BtnKind::Ghost, BtnSize::Small, t)
            .key(format!("active-stop-{}", item.run))
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                stop_active(state, &run);
            })
    } else {
        pieces::btn("Close", BtnKind::Ghost, BtnSize::Small, t)
            .key(format!("active-close-{}", item.run))
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                close_active(state, &run);
            })
    };
    line.child(control)
}

/// Opens `run` from Active work, in its own project.
pub(crate) fn open_active(state: &mut RuneShellState, run: &RunId) {
    let run = run.clone();
    state.update_workspace(|ws| ((), ws.open_active(&run)));
}

/// Stops `run`: it finishes its turn's tool and stays open.
pub(crate) fn stop_active(state: &mut RuneShellState, run: &RunId) {
    state.cancelling_runs.insert(run.0.to_string());
    state
        .pending_workspace_events
        .push(WorkspaceEvent::Cancel { run: run.clone() });
}

/// Closes `run`: it leaves the sidebar and Active work on every device.
pub(crate) fn close_active(state: &mut RuneShellState, run: &RunId) {
    let run = run.clone();
    let now = heiko_ui_state::class_a::now_nanos();
    state.update_workspace(|ws| ((), vec![ws.close_run(&run, now)]));
}
