//! The open project's repositories (ADR 0075): each one's branch, the
//! runs working in it, and what is not pushed. A repository's row opens
//! on where it is and what can be done with it alone: update it, show
//! its folder, remove it from the project.

use gpui::{AnyElement, Context, SharedString, div, prelude::*};
use heiko_ui_kit::assets::Icon;
use heiko_ui_plugin::ProjectId;

use crate::{
    catalog::Repo,
    push::PushState,
    theme::{Design as _, IconSize, Theme, Type, size, sp, weight},
    ui::{self, BtnKind, BtnSize},
    view::{Item, RunView},
    workspace::Workspace,
};

/// The columns' shares of the table's width: the repository, its
/// branch, the runs working in it, what is not pushed.
const WEIGHTS: [f32; 4] = [1., 0.46, 4.3, 0.5];

/// What a run was asked to do: its first message, on one line.
pub(crate) fn task(run: &RunView) -> String {
    run.items
        .iter()
        .find_map(|item| match item {
            Item::User(text) => Some(
                text.split("\n\n<attached file=")
                    .next()
                    .unwrap_or(text)
                    .trim()
                    .replace('\n', " ")
                    .replace('`', ""),
            ),
            _ => None,
        })
        .unwrap_or_default()
}

impl Workspace {
    /// The runs working in the repository `repo`: those at home in it
    /// or allowed into it that still work or wait on the person
    /// (asking, stopped, ready to land), in the sidebar's order. A run
    /// that finished with nothing left to do, or was closed, is not
    /// among them.
    pub fn runs_working_in<'a>(&'a self, repo: &'a Repo) -> Vec<&'a RunView> {
        self.runs
            .iter()
            .filter(|run| {
                run.repos.contains(&repo.id)
                    && !self.has_ended(run)
                    && !matches!(
                        self.run_state(run),
                        heiko_ui_kit::assets::State::Idle
                            | heiko_ui_kit::assets::State::Met
                    )
            })
            .collect()
    }

    /// What the top bar offers on the Repositories screen: what plugins
    /// do for the whole project, the project's own menu, then Add a
    /// repository.
    pub(crate) fn repositories_actions(
        &self,
        project: &ProjectId,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut actions = self.drawn(
            heiko_ui_plugin::points::PROJECT_ACTIONS,
            &heiko_ui_plugin::points::AtProject {
                project: project.clone(),
            },
            cx,
        );
        // What is the project's own: what plugins keep per project,
        // and removing it.
        let about = project.clone();
        actions.push(
            div()
                .id("project-own")
                .debug_selector(|| "project-own".to_owned())
                .cursor_pointer()
                .child(ui::btn("Project", BtnKind::Ghost, BtnSize::Base, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    cx.stop_propagation();
                    ws.toggle_project_menu(&about, cx)
                }))
                .into_any_element(),
        );
        if !self.draws_remote_views() {
            actions.push(
                div()
                    .id("add-repository")
                    .cursor_pointer()
                    .child(ui::btn_with(
                        Some(
                            ui::icon(Icon::Plus, IconSize::BASE, t.text)
                                .into_any_element(),
                        ),
                        "Add a repository",
                        None,
                        BtnKind::Plain,
                        BtnSize::Base,
                        t,
                    ))
                    .on_click(cx.listener(|ws, _, _, cx| ws.pick_repos(cx)))
                    .into_any_element(),
            );
        }
        actions
    }
}

/// The table of the open project's repositories.
pub fn render(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let Some(project) = ws.open_project() else {
        return ui::screen(
            "repositories",
            compact,
            ui::empty("No project is open.", t),
        )
        .into_any_element();
    };
    let repos = ws.catalog.repos_of(&project);
    if repos.is_empty() {
        return ui::screen(
            "repositories",
            compact,
            ui::empty("No repositories in this project yet.", t),
        )
        .into_any_element();
    }
    // A phone has no room for four columns: each repository is a block
    // of its own, its name, branch and Push over the runs working in it.
    if compact {
        let mut list = div()
            .id("repositories")
            .debug_selector(|| "repositories".to_owned())
            .flex_1()
            .min_h(size::NONE)
            .flex()
            .flex_col()
            .overflow_y_scroll();
        for repo in repos {
            list = list.child(phone_row(ws, repo, t, cx));
            if ws.repo_row_menu.as_deref() == Some(&*repo.name) {
                list = list.child(detail(ws, repo, true, t, cx));
            }
        }
        return list.into_any_element();
    }
    let head = ui::table_head(
        ["Repository", "Branch", "Runs working in it", "Not pushed"]
            .into_iter()
            .map(|title| title.into_any_element())
            .collect(),
        &[],
        &WEIGHTS,
        t,
    );
    let mut table = div()
        .id("repositories")
        .debug_selector(|| "repositories".to_owned())
        .flex_1()
        .min_h(size::NONE)
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .child(head);
    for repo in repos {
        table = table.child(row(ws, repo, t, cx));
        if ws.repo_row_menu.as_deref() == Some(&*repo.name) {
            table = table.child(detail(ws, repo, true, t, cx));
        }
    }
    table.into_any_element()
}

/// A repository's cells: its name, its branch, the runs working in it
/// each with its status icon, and what is not pushed as a count with
/// Push beside it.
struct Cells {
    named: AnyElement,
    branch: AnyElement,
    runs: gpui::Div,
    not_pushed: gpui::Div,
}

/// A repository's row of the table.
fn row(
    ws: &Workspace,
    repo: &Repo,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let cells = cells(ws, repo, BtnSize::Small, t, cx);
    ui::table_row(
        vec![
            cells.named,
            cells.branch,
            cells.runs.into_any_element(),
            cells.not_pushed.into_any_element(),
        ],
        &[],
        &WEIGHTS,
        t,
    )
}

/// A repository on a phone: its name, branch and what is not pushed on
/// one line, the runs working in it under them.
fn phone_row(
    ws: &Workspace,
    repo: &Repo,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let cells = cells(ws, repo, BtnSize::Touch, t, cx);
    let working = !ws.runs_working_in(repo).is_empty();
    div()
        .flex()
        .flex_col()
        .gap(sp(2.))
        .px(sp(4.))
        .py(sp(3.))
        .border_b_1()
        .border_color(t.border)
        .child(
            div()
                .flex()
                .items_center()
                .gap(sp(3.))
                .min_h(size::TOUCH)
                .child(div().flex_1().min_w(size::NONE).child(cells.named))
                .child(cells.branch)
                .child(cells.not_pushed.flex_nowrap().flex_shrink_0()),
        )
        .when(working, |block| block.child(cells.runs.pl(sp(6.))))
}

fn cells(
    ws: &Workspace,
    repo: &Repo,
    push_size: BtnSize,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Cells {
    let name = repo.name.clone();
    let open = name.clone();
    let named = div()
        .id(SharedString::from(format!("repository-{name}")))
        .cursor_pointer()
        .child(ui::cell_row(vec![
            ui::icon(Icon::Branch, IconSize::BASE, t.text).into_any_element(),
            ui::text(name.clone(), Type::BODY, t.text)
                .font_weight(weight::EMPHASIS)
                .into_any_element(),
        ]))
        .on_click(
            cx.listener(move |ws, _, _, cx| ws.toggle_repo_row_menu(&open, cx)),
        );
    let branch =
        ui::num(repo.trunk.clone().unwrap_or_else(|| "main".into()), t)
            .text_color(t.text_soft);
    let runs = ui::cell_row(
        ws.runs_working_in(repo)
            .into_iter()
            .map(|run| {
                let to = run.id.clone();
                div()
                    .id(SharedString::from(format!("working-{}", run.id)))
                    .cursor_pointer()
                    .child(
                        ui::cell_row(vec![
                            ui::status_icon(ws.run_state(run), t)
                                .into_any_element(),
                            run.title.clone().into_any_element(),
                        ])
                        .gap(sp(1.5)),
                    )
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.navigate(crate::route::Route::Run(to.clone()), cx)
                    }))
                    .into_any_element()
            })
            .collect(),
    )
    .gap(sp(3.5));
    let not_pushed = match ws.unpushed(&repo.name) {
        Some((count, _)) => {
            let pushing = matches!(
                ws.push_state(&repo.name),
                Some(PushState::Pushing { .. })
            );
            let push = name.clone();
            ui::cell_row(vec![
                ui::badge(count.to_string(), true, t).into_any_element(),
                div()
                    .id(SharedString::from(format!("push-{name}")))
                    .debug_selector({
                        let name = name.clone();
                        move || format!("push:{name}")
                    })
                    .cursor_pointer()
                    .when(pushing, |push| push.opacity(0.5))
                    .child(ui::btn("Push", BtnKind::Plain, push_size, t))
                    .on_click(cx.listener(move |ws, _, _, cx| {
                        ws.push(&push, false, cx)
                    }))
                    .into_any_element(),
            ])
        }
        None => div(),
    };
    Cells {
        named: named.into_any_element(),
        branch: branch.into_any_element(),
        runs,
        not_pushed,
    }
}

/// What a repository's row opens on: where its clone is and where it
/// came from, and what is done to it alone.
fn detail(
    ws: &Workspace,
    repo: &Repo,
    removable: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement {
    let ghost =
        |label: &'static str| ui::btn(label, BtnKind::Ghost, BtnSize::Small, t);
    let (update, files, remove) =
        (repo.name.clone(), repo.name.clone(), repo.name.clone());
    let mut facts = vec![
        ui::num(repo.path.clone(), t)
            .text_color(t.text_soft)
            .into_any_element(),
    ];
    if let Some(forge) = &repo.forge {
        facts.push(
            ui::num(format!("{} {forge}", ws.catalog.forge_name()), t)
                .text_color(t.text_soft)
                .into_any_element(),
        );
    }
    let mut actions = Vec::new();
    if repo.forge.is_some() {
        actions.push(
            div()
                .id(SharedString::from(format!("update-{}", repo.name)))
                .debug_selector({
                    let name = repo.name.clone();
                    move || format!("repository-update:{name}")
                })
                .cursor_pointer()
                .child(ghost("Update"))
                .on_click(
                    cx.listener(move |ws, _, _, cx| {
                        ws.update_repo(&update, cx)
                    }),
                )
                .into_any_element(),
        );
    }
    if !ws.draws_remote_views() {
        actions.push(
            div()
                .id(SharedString::from(format!("files-{}", repo.name)))
                .debug_selector({
                    let name = repo.name.clone();
                    move || format!("repository-files:{name}")
                })
                .cursor_pointer()
                .child(ghost("Show in files"))
                .on_click(
                    cx.listener(move |ws, _, _, cx| {
                        ws.show_in_files(&files, cx)
                    }),
                )
                .into_any_element(),
        );
    }
    if removable {
        actions.push(
            div()
                .id(SharedString::from(format!("remove-{}", repo.name)))
                .debug_selector({
                    let name = repo.name.clone();
                    move || format!("repository-remove:{name}")
                })
                .cursor_pointer()
                .child(ghost("Remove"))
                .on_click(
                    cx.listener(move |ws, _, _, cx| {
                        ws.remove_repo(&remove, cx)
                    }),
                )
                .into_any_element(),
        );
    }
    div()
        .debug_selector({
            let name = repo.name.clone();
            move || format!("repository-detail:{name}")
        })
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(sp(3.))
        .px(sp(4.5))
        .py(sp(2.))
        .border_b_1()
        .border_color(t.border)
        .typeset(Type::SMALL)
        .child(ui::cell_row(facts).gap(sp(4.)))
        .child(ui::cell_row(actions))
}
