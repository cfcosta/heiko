//! Every stored run, in every project (ADR 0075's look): the projects
//! as tabs in the top bar and the search at its right; the runs as a
//! table under the day they started, each with its status icon; and a
//! query box for the store under them. A phone lists the runs as items
//! under the search.

use gpui::{AnyElement, Context, Div, SharedString, div, prelude::*};
use heiko_agent::event::StopReason;

use crate::{
    attention::{day, time, when},
    route::Route,
    theme::{Design as _, Theme, Type, size, sp, weight},
    ui::{self, BtnKind, BtnSize, ItemLook, State, status_look},
    view::{Origin, RunStatus, RunView},
    workspace::Workspace,
};

/// The columns' shares of the table's width: the run, its project, its
/// task, its turns, when it started.
const WEIGHTS: [f32; 5] = [1.3, 0.8, 2.6, 0.4, 0.4];

/// The icon a run's status is listed with: at work, stopped at a limit,
/// stopped short, or done.
fn state(status: &RunStatus) -> State {
    match status {
        RunStatus::Planning | RunStatus::Running => State::Working,
        RunStatus::Finished(StopReason::Limit(_)) => State::Limit,
        RunStatus::Finished(StopReason::Cancelled | StopReason::Error(_)) => {
            State::Failing
        }
        RunStatus::Finished(StopReason::Stop) | RunStatus::Interrupted => {
            State::Idle
        }
    }
}

impl Workspace {
    /// Every project that has a run, hidden ones too, after All: History
    /// is where a hidden project's runs still are.
    fn history_projects(&self) -> Vec<Option<heiko_ui_plugin::ProjectId>> {
        std::iter::once(None)
            .chain(
                self.catalog
                    .projects
                    .iter()
                    .filter(|project| {
                        self.catalog.project_kind(&project.id).is_none()
                            && (!project.hidden
                                || self.runs_of(&project.id).next().is_some())
                    })
                    .map(|project| Some(project.id.clone())),
            )
            .collect()
    }

    /// The projects as tabs in History's top bar, each with how many
    /// runs it has. None off History.
    pub(crate) fn history_tabs(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if !matches!(self.route, Route::History) {
            return None;
        }
        let tabs = self.history_projects().into_iter().map(|project| {
            let on = self.history_project == project;
            let count = self.history_runs(project.as_ref()).count();
            let label = project.as_ref().map_or_else(
                || "All".to_owned(),
                |id| self.catalog.project_name(id).to_owned(),
            );
            div()
                .id(SharedString::from(format!("history-project-{label}")))
                .flex_shrink_0()
                .child(ui::tab_with(
                    None,
                    label,
                    Some(
                        ui::badge(count.to_string(), false, t)
                            .into_any_element(),
                    ),
                    on,
                    false,
                    t,
                ))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.history_project = project.clone();
                    cx.notify();
                }))
        });
        Some(div().flex().flex_wrap().gap(sp(0.5)).children(tabs))
    }

    /// What History's top bar has at its right: the search.
    pub(crate) fn history_actions(&self, t: &Theme) -> Vec<AnyElement> {
        vec![ui::search_field(&self.history_filter, t).into_any_element()]
    }
}

pub fn render(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let filter = ws.history_filter.read(cx).text().to_lowercase();
    let only = ws.history_project.clone();
    let matches = |run: &RunView| {
        let project = ws.catalog.project_name(ws.project_of(run));
        only.as_ref().is_none_or(|only| ws.project_of(run) == only)
            && (filter.is_empty()
                || [
                    &*run.title,
                    &*run.agent,
                    &*run.model,
                    project,
                    ws.repo_of(run),
                ]
                .iter()
                .any(|field| field.to_lowercase().contains(&filter))
                || status_look(&run.status, t)
                    .1
                    .to_lowercase()
                    .contains(&filter))
    };
    // Roots first, each followed by its forks and sub-agents.
    let mut rows: Vec<(&RunView, bool)> = Vec::new();
    for run in ws.runs.iter().filter(|run| run.origin == Origin::Root) {
        rows.push((run, false));
        rows.extend(
            ws.runs
                .iter()
                .filter(|child| child.origin.parent() == Some(&run.id))
                .map(|child| (child, true)),
        );
    }
    let rows: Vec<_> =
        rows.into_iter().filter(|(run, _)| matches(run)).collect();

    if compact {
        let list = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .px(sp(4.))
                    .py(sp(3.))
                    .border_b_1()
                    .border_color(t.border)
                    .child(ui::search_field(&ws.history_filter, t).w_full()),
            )
            .children(rows.iter().map(|(run, nested)| {
                let route = Route::Run(run.id.clone());
                div()
                    .id(SharedString::from(format!("history-{}", run.id)))
                    .when(*nested, |row| row.pl(sp(4.)))
                    .child(ui::item_row(
                        ui::status_icon(state(&run.status), t),
                        run.title.clone(),
                        Some(time(&run.started).into()),
                        format!("{} · {} turns", ws.repo_of(run), run.turn),
                        ItemLook {
                            touch: true,
                            ..ItemLook::default()
                        },
                        t,
                    ))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(route.clone(), cx)
                    }))
            }))
            .when(rows.is_empty(), |list| {
                list.child(ui::empty("No runs match.", t))
            });
        return div()
            .id("history")
            .flex_1()
            .min_h(size::NONE)
            .overflow_y_scroll()
            .child(list)
            .into_any_element();
    }

    // The newest first, under the day they started.
    let mut newest = rows.clone();
    newest.sort_by_key(|(run, _)| std::cmp::Reverse(when(&run.started)));
    let mut days: Vec<(String, Vec<(&RunView, bool)>)> = Vec::new();
    for (run, nested) in &newest {
        let label = day(&run.started);
        match days.last_mut() {
            Some((last, runs)) if *last == label => runs.push((run, *nested)),
            _ => days.push((label, vec![(run, *nested)])),
        }
    }
    let head = ui::table_head(
        ["Run", "Project", "Task", "Turns", "Started"]
            .into_iter()
            .map(|title| title.into_any_element())
            .collect(),
        &[],
        &WEIGHTS,
        t,
    );
    let mut table = div().flex().flex_col().child(head);
    for (label, runs) in days {
        table = table.child(ui::table_group_row(
            label,
            Some(runs.len().to_string().into()),
            t,
        ));
        for (run, nested) in runs {
            table = table.child(history_row(ws, run, nested, t, cx));
        }
    }
    let table = table.when(rows.is_empty(), |table| {
        table.child(ui::empty("No runs match.", t))
    });
    let store = div()
        .flex()
        .flex_col()
        .px(sp(6.))
        .pb(sp(8.))
        .child(ui::section_title("Ask the store", t))
        .child(
            div()
                .mt(sp(2.))
                .flex()
                .items_center()
                .gap(sp(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .child(ui::search_box(ws.query.clone(), t).w_full()),
                )
                .child(
                    div()
                        .id("run-query")
                        .child(ui::btn(
                            "Run query",
                            BtnKind::Plain,
                            BtnSize::Base,
                            t,
                        ))
                        .on_click(cx.listener(|ws, _, _, cx| ws.run_query(cx))),
                ),
        )
        .children(ws.query_result().map(|result| query_result(result, t)));
    div()
        .id("history")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(table)
        .child(store)
        .into_any_element()
}

/// A run in the history: its status icon and title, and a tag when it
/// is a fork or a sub-agent; its project; its task; its turns; and the
/// time it started.
fn history_row(
    ws: &Workspace,
    run: &RunView,
    nested: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let route = Route::Run(run.id.clone());
    let kind = match (&run.origin, nested) {
        (Origin::Fork { .. }, true) => Some("fork"),
        (Origin::SubAgent { .. }, true) => Some("sub-agent"),
        _ => None,
    };
    let name = ui::cell_row(
        [
            Some(ui::status_icon(state(&run.status), t).into_any_element()),
            Some(
                div()
                    .min_w(size::NONE)
                    .truncate()
                    .font_weight(weight::EMPHASIS)
                    .child(run.title.clone())
                    .into_any_element(),
            ),
            kind.map(|kind| ui::small_pill(kind, t).into_any_element()),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
    .flex_nowrap()
    .when(nested, |name| name.pl(sp(5.)));
    div()
        .id(SharedString::from(format!("history-{}", run.id)))
        .cursor_pointer()
        .hover(|row| row.bg(t.card))
        .child(ui::table_row(
            vec![
                name.into_any_element(),
                div()
                    .truncate()
                    .text_color(t.text_soft)
                    .child(
                        ws.catalog.project_name(ws.project_of(run)).to_owned(),
                    )
                    .into_any_element(),
                div()
                    .truncate()
                    .text_color(t.text_soft)
                    .child(super::repositories::task(run))
                    .into_any_element(),
                ui::num(run.turn.to_string(), t)
                    .text_color(t.text_soft)
                    .into_any_element(),
                ui::num(time(&run.started), t)
                    .text_color(t.dim)
                    .into_any_element(),
            ],
            &[],
            &WEIGHTS,
            t,
        ))
        .on_click(
            cx.listener(move |ws, _, _, cx| ws.navigate(route.clone(), cx)),
        )
}

/// What the query returned: a table, or SQLite's reason.
fn query_result(result: &Result<heiko_store::Table, String>, t: &Theme) -> Div {
    let table = match result {
        Err(error) => {
            return div().py(sp(3.)).child(ui::error_line(error.clone(), t));
        }
        Ok(table) => table,
    };
    let weights = vec![1.; table.columns.len().max(1)];
    let align = vec![heiko_ui_kit::markdown::Align::Left; weights.len()];
    let cells = |cells: &[String]| -> Vec<AnyElement> {
        cells
            .iter()
            .map(|cell| ui::num(cell.clone(), t).truncate().into_any_element())
            .collect()
    };
    div()
        .mt(sp(4.))
        .flex()
        .flex_col()
        .border_1()
        .border_color(t.border)
        .rounded(crate::theme::radius::CARD)
        .overflow_hidden()
        .child(ui::table_head(cells(&table.columns), &align, &weights, t))
        .children(table.rows.iter().map(|row| {
            ui::table_row(cells(row), &align, &weights, t).min_h(size::ROW)
        }))
        .child(
            div()
                .px(sp(6.))
                .py(sp(2.))
                .typeset(Type::CAPTION)
                .text_color(t.dim)
                .child(match (table.rows.len(), table.truncated) {
                    (0, _) => "No rows.".to_owned(),
                    (n, true) => format!("The first {n} rows."),
                    (1, false) => "1 row.".to_owned(),
                    (n, false) => format!("{n} rows."),
                }),
        )
}
