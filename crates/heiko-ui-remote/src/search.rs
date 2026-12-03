//! The search palette (Ctrl K): conversations in every repository,
//! the repositories, and what the app can do, filtered as the user
//! types. Enter opens the first match; any match opens on a click.

use gpui::{
    AnyElement,
    Context,
    Focusable as _,
    SharedString,
    Window,
    div,
    prelude::*,
    rems,
};
use heiko_agent::tool::RunId;

use crate::{
    assets::{Icon, State},
    route::Route,
    theme::{Design as _, IconSize, Theme, Type, sp, weight},
    ui,
    ui::Material as _,
    view::Origin,
    workspace::Workspace,
};

/// How many matches the palette lists.
const SHOWN: usize = 8;

/// What a match does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pick {
    Run(RunId),
    Project(heiko_ui_plugin::ProjectId),
    NewRunIn(heiko_ui_plugin::ProjectId),
    Screen(Route),
    AddRepo,
    NewProject,
}

/// One match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub label: String,
    /// Where it is, or what it is.
    pub detail: String,
    pub glyph: Icon,
    pub pick: Pick,
}

impl Workspace {
    /// What `query` matches, best first: the open project's
    /// conversations, then projects, then things to do. Every word must
    /// match. A hidden project's runs, and those of a repository removed
    /// from its project, are History's alone.
    pub fn search_hits(&self, query: &str) -> Vec<Hit> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let matches = |text: &str| {
            let text = text.to_lowercase();
            words.iter().all(|word| text.contains(word))
        };
        let mut hits = Vec::new();
        if !words.is_empty() {
            let open = self.open_project();
            for run in &self.runs {
                if Some(self.project_of(run)) != open.as_ref()
                    || self.in_removed_repo(run)
                {
                    continue;
                }
                let repo = self.repo_of(run);
                if !matches(&format!("{} {repo} {}", run.title, run.agent)) {
                    continue;
                }
                let kind = match run.origin {
                    // Runs nest one level: a fork is a chat of the main
                    // chat (ADR 0016).
                    Origin::Fork { .. } => "chat",
                    Origin::SubAgent { .. } => "sub-agent",
                    Origin::Root => "run",
                };
                let closed = if self.is_closed(&run.id) {
                    " · closed"
                } else {
                    ""
                };
                hits.push(Hit {
                    label: run.title.clone(),
                    detail: format!("{kind} in {repo}{closed}"),
                    glyph: match run.origin {
                        Origin::Fork { .. } => Icon::Fork,
                        _ => Icon::Chat,
                    },
                    pick: Pick::Run(run.id.clone()),
                });
            }
        }
        for project in self.catalog.listed_projects() {
            if words.is_empty() || matches(&project.name) {
                hits.push(Hit {
                    label: project.name.clone(),
                    detail: "project".into(),
                    glyph: Icon::Repo,
                    pick: Pick::Project(project.id.clone()),
                });
            }
        }
        let mut actions: Vec<Hit> = self
            .catalog
            .listed_projects()
            .flat_map(|project| {
                [Hit {
                    label: format!("New run in {}", project.name),
                    detail: "action".into(),
                    glyph: Icon::Plus,
                    pick: Pick::NewRunIn(project.id.clone()),
                }]
            })
            .collect();
        // Where plugins lead: under each project, everywhere, and what
        // they add to search.
        for repo in self.catalog.listed_projects() {
            let entries = self.contributions(
                heiko_ui_plugin::points::SIDEBAR_PROJECT,
                &heiko_ui_plugin::points::AtProject {
                    project: repo.id.clone(),
                },
            );
            actions.extend(entries.into_iter().filter_map(|entry| {
                Some(Hit {
                    label: format!(
                        "{} {}",
                        repo.name,
                        entry.label.to_lowercase()
                    ),
                    detail: "screen".into(),
                    glyph: entry.icon,
                    pick: Pick::Screen(self.link_route(&entry.to, None).map(
                        |route| match route {
                            Route::Plugin {
                                plugin,
                                page,
                                mut params,
                            } => {
                                params
                                    .entry(crate::route::PROJECT_PARAM.into())
                                    .or_insert_with(|| repo.id.0.clone());
                                Route::Plugin {
                                    plugin,
                                    page,
                                    params,
                                }
                            }
                            route => route,
                        },
                    )?),
                })
            }));
        }
        let everywhere = [
            heiko_ui_plugin::points::SIDEBAR,
            heiko_ui_plugin::points::EVERYWHERE,
            heiko_ui_plugin::points::SEARCH,
        ]
        .into_iter()
        .flat_map(|point| {
            self.contributions(point, &heiko_ui_plugin::points::AtApp)
        })
        .collect::<Vec<_>>();
        actions.extend(everywhere.into_iter().filter_map(|entry| {
            Some(Hit {
                label: entry.label.clone(),
                detail: "screen".into(),
                glyph: entry.icon,
                pick: Pick::Screen(self.link_route(&entry.to, None)?),
            })
        }));
        actions.extend([
            screen("History", Icon::History, Route::History),
            screen("Plugins", Icon::Plug, Route::Plugins),
            screen("Models and accounts", Icon::Settings, Route::Models),
            Hit {
                label: "Repositories".into(),
                detail: "screen".into(),
                glyph: Icon::Repo,
                pick: Pick::Screen(Route::Repositories),
            },
            Hit {
                label: "Add a repository".into(),
                detail: "action".into(),
                glyph: Icon::Folder,
                pick: Pick::AddRepo,
            },
            Hit {
                label: "New project".into(),
                detail: "action".into(),
                glyph: Icon::Plus,
                pick: Pick::NewProject,
            },
        ]);
        hits.extend(
            actions
                .into_iter()
                .filter(|hit| words.is_empty() || matches(&hit.label)),
        );
        hits.truncate(SHOWN);
        hits
    }

    /// Opens the palette, empty.
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.searching = true;
        self.search.update(cx, |input, cx| input.clear(cx));
        self.search.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Opens the palette on `query`, without moving the focus: for
    /// looking at it.
    pub fn show_search(&mut self, query: &str, cx: &mut Context<Self>) {
        self.searching = true;
        self.search
            .update(cx, |input, cx| input.set_text(query.to_owned(), cx));
        cx.notify();
    }

    pub fn is_searching(&self) -> bool {
        self.searching
    }

    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        self.searching = false;
        cx.notify();
    }

    /// Does what a match does, and closes the palette.
    pub fn pick(
        &mut self,
        pick: Pick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.searching = false;
        match pick {
            Pick::Run(run) => self.navigate(Route::Run(run), cx),
            Pick::Project(project) => self.choose_project(&project, cx),
            Pick::NewRunIn(project) => self.new_run_in(&project, window, cx),
            Pick::Screen(route) => self.navigate(route, cx),
            Pick::AddRepo => self.pick_repos(cx),
            Pick::NewProject => self.new_project(cx),
        }
        cx.notify();
    }

    /// Opens the first match of what was typed.
    pub(crate) fn pick_first(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.search.read(cx).text().to_owned();
        if let Some(hit) = self.search_hits(&query).into_iter().next() {
            self.pick(hit.pick, window, cx);
        }
    }

    /// The palette, over the app: what is typed beside its title, over
    /// a heavy rule, then the matches, the first printed as the one
    /// Enter opens.
    pub(crate) fn search_view(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let query = self.search.read(cx).text().to_owned();
        let hits = self.search_hits(&query);
        let rows: Vec<AnyElement> = hits
            .into_iter()
            .enumerate()
            .map(|(n, hit)| {
                let pick = hit.pick.clone();
                let first = n == 0;
                // A conversation leads with where it stands; anything
                // else with what it is.
                let lead = match &hit.pick {
                    Pick::Run(run) => {
                        let state = self
                            .run(run)
                            .map_or(State::Idle, |run| self.run_state(run));
                        ui::mark(state, t).into_any_element()
                    }
                    _ => ui::icon(
                        hit.glyph,
                        IconSize::COMPACT,
                        if first { t.roles.on_primary } else { t.dim },
                    )
                    .into_any_element(),
                };
                div()
                    .id(SharedString::from(format!("hit-{n}")))
                    .flex()
                    .items_center()
                    .gap(sp(4.))
                    .h(rems(3.))
                    .px(sp(3.5))
                    .cursor_pointer()
                    .typeset(Type::LEAD)
                    .map(|row| {
                        if first {
                            row.printed(4., t).font_weight(weight::STRONG)
                        } else {
                            row.border_b_1()
                                .border_color(t.hairline)
                                .hover(|style| style.text_color(t.bright))
                        }
                    })
                    .child(
                        div()
                            .w(rems(0.875))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .child(lead),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(0.))
                            .truncate()
                            .child(hit.label),
                    )
                    .child(ui::mono(
                        hit.detail,
                        Type::CAPTION,
                        if first { t.roles.on_primary } else { t.dim },
                    ))
                    .on_click(cx.listener(move |ws, _, window, cx| {
                        ws.pick(pick.clone(), window, cx)
                    }))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty();
        div()
            .absolute()
            .inset_0()
            .flex()
            .justify_center()
            .items_start()
            .pt(sp(30.))
            .px(sp(4.))
            .bg(t.scrim)
            .occlude()
            .child(
                div()
                    .id("search")
                    .w(rems(35.))
                    .max_w_full()
                    .flex()
                    .flex_col()
                    .px(sp(5.5))
                    .pt(sp(4.5))
                    .pb(sp(5.5))
                    .bg(t.bg)
                    .border_1()
                    .border_color(t.rule)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(4.5))
                            .pb(sp(2.5))
                            .border_b_2()
                            .border_color(t.rule)
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .typeset(Type::PAGE_TITLE)
                                    .text_color(t.bright)
                                    .child("Search"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(rems(0.))
                                    .typeset(Type::HEADLINE)
                                    .text_color(t.bright)
                                    .child(self.search.clone()),
                            )
                            .child(
                                ui::mono(
                                    "↑↓ move · ↵ open · esc",
                                    Type::CAPTION,
                                    t.dim,
                                )
                                .flex_shrink_0(),
                            ),
                    )
                    .child(div().h(sp(1.5)).flex_shrink_0())
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .py(sp(3.))
                                .text_color(t.muted)
                                .child("Nothing matches."),
                        )
                    })
                    .on_mouse_down_out(
                        cx.listener(|ws, _, _, cx| ws.close_search(cx)),
                    ),
            )
            .into_any_element()
    }
}

fn screen(label: &str, glyph: Icon, route: Route) -> Hit {
    Hit {
        label: label.into(),
        detail: "screen".into(),
        glyph,
        pick: Pick::Screen(route),
    }
}
