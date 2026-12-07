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
    theme::{Design as _, IconSize, Theme, Type, size, sp},
    ui,
    view::{Origin, RunView},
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
        let query = Query::new(query);
        let open = self.open_project();
        let runs = self
            .runs
            .iter()
            .filter(|run| {
                Some(self.project_of(run)) == open.as_ref()
                    && !self.in_removed_repo(run)
            })
            .map(|run| {
                let repo = self.repo_of(run);
                (
                    format!("{} {repo} {}", run.title, run.agent),
                    run_hit(run, repo, self.is_closed(&run.id)),
                )
            });
        let projects = self.catalog.listed_projects().map(|project| Hit {
            label: project.name.clone(),
            detail: "project".into(),
            glyph: Icon::Repo,
            pick: Pick::Project(project.id.clone()),
        });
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
                    pick: Pick::Screen(
                        self.link_route(&entry.to, None)
                            .map(|route| under_project(route, &repo.id))?,
                    ),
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
        matching_hits(&query, runs, projects, actions)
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
                        ui::status_icon(state, t).into_any_element()
                    }
                    _ => ui::icon(hit.glyph, IconSize::BASE, t.dim)
                        .into_any_element(),
                };
                // The first is the one Enter opens: on the card's fill.
                div()
                    .id(SharedString::from(format!("hit-{n}")))
                    .child(
                        ui::menu_row(
                            Some(lead),
                            hit.label,
                            Some(
                                ui::row_meta(hit.detail, t).into_any_element(),
                            ),
                            first,
                            t,
                        )
                        .h(size::BUTTON_TOUCH)
                        .typeset(Type::BODY),
                    )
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
                ui::switcher_menu(Vec::new(), t)
                    .id("search")
                    .w(rems(35.))
                    .max_w_full()
                    .p(size::NONE)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(2.5))
                            .h(size::TOP_BAR)
                            .px(sp(3.5))
                            .border_b_1()
                            .border_color(t.border_strong)
                            .child(ui::icon(
                                Icon::Search,
                                IconSize::BASE,
                                t.dim,
                            ))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(rems(0.))
                                    .typeset(Type::SUBTITLE)
                                    .text_color(t.text)
                                    .child(self.search.clone()),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .gap(sp(1.))
                                    .children(
                                        ["↑↓", "↵", "esc"]
                                            .map(|key| ui::kbd(key, t)),
                                    ),
                            ),
                    )
                    .child(
                        div().flex().flex_col().p(sp(1.5)).children(rows).when(
                            empty,
                            |list| {
                                list.child(
                                    div()
                                        .px(sp(2.))
                                        .py(sp(3.))
                                        .text_color(t.dim)
                                        .child("Nothing matches."),
                                )
                            },
                        ),
                    )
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

/// What the person typed into the palette: words a match must all
/// contain, whatever their case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    /// The typed words, lowercased.
    words: Vec<String>,
}

impl Query {
    pub fn new(typed: &str) -> Self {
        Self {
            words: typed
                .to_lowercase()
                .split_whitespace()
                .map(str::to_owned)
                .collect(),
        }
    }

    /// Whether nothing but blanks was typed.
    pub fn is_blank(&self) -> bool {
        self.words.is_empty()
    }

    /// Whether `text` contains every typed word, whatever its case: a
    /// blank query matches anything.
    pub fn matches(&self, text: &str) -> bool {
        let text = text.to_lowercase();
        self.words.iter().all(|word| text.contains(word.as_str()))
    }
}

/// `route`, when it leads to a plugin's page, under `project` unless it
/// names a project of its own; any other route as it is.
pub fn under_project(
    route: Route,
    project: &heiko_ui_plugin::ProjectId,
) -> Route {
    match route {
        Route::Plugin {
            plugin,
            page,
            mut params,
        } => {
            params
                .entry(crate::route::PROJECT_PARAM.into())
                .or_insert_with(|| project.0.clone());
            Route::Plugin {
                plugin,
                page,
                params,
            }
        }
        route => route,
    }
}

/// A conversation's row in the palette.
pub fn run_hit(run: &RunView, repo: &str, closed: bool) -> Hit {
    let kind = match run.origin {
        // Runs nest one level: a fork is a chat of the main chat (ADR 0016).
        Origin::Fork { .. } => "chat",
        Origin::SubAgent { .. } => "sub-agent",
        Origin::Root => "run",
    };
    let closed = if closed { " · closed" } else { "" };
    Hit {
        label: run.title.clone(),
        detail: format!("{kind} in {repo}{closed}"),
        glyph: match run.origin {
            Origin::Fork { .. } => Icon::Fork,
            _ => Icon::Chat,
        },
        pick: Pick::Run(run.id.clone()),
    }
}

/// What `query` matches, best first, up to [`SHOWN`]: the open project's
/// conversations when something was typed (each paired with the words it
/// matches on: title, repository and agent), then projects, then things
/// to do. Within each group, matches keep the order they came in.
pub fn matching_hits(
    query: &Query,
    runs: impl IntoIterator<Item = (String, Hit)>,
    projects: impl IntoIterator<Item = Hit>,
    actions: impl IntoIterator<Item = Hit>,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    if !query.is_blank() {
        hits.extend(
            runs.into_iter()
                .filter(|(words, _)| query.matches(words))
                .map(|(_, hit)| hit),
        );
    }
    hits.extend(projects.into_iter().filter(|hit| query.matches(&hit.label)));
    hits.extend(actions.into_iter().filter(|hit| query.matches(&hit.label)));
    hits.truncate(SHOWN);
    hits
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::ProjectId;

    use super::*;
    use crate::route::PROJECT_PARAM;

    /// A query of nothing but blanks is blank and matches any text.
    #[hegel::test(test_cases = 200)]
    fn a_blank_query_matches_anything(tc: TestCase) {
        let blanks = tc.draw(
            gs::vecs(gs::sampled_from(vec![' ', '\t', '\n', '\u{3000}']))
                .max_size(6),
        );
        let typed: String = blanks.into_iter().collect();
        let text = tc.draw(gs::text().max_size(24));
        let query = Query::new(&typed);
        assert!(query.is_blank());
        assert!(query.matches(&text));
    }

    /// Words cut out of a text, in any order, match it: whatever is
    /// typed of what a row says finds the row.
    #[hegel::test(test_cases = 300)]
    fn words_cut_from_a_text_match_it(tc: TestCase) {
        let text = tc.draw(gs::text().max_size(32));
        let lower: Vec<char> = text.to_lowercase().chars().collect();
        let cuts = tc.draw(gs::integers::<usize>().max_value(3));
        let mut words = Vec::new();
        for _ in 0..cuts {
            let from = tc.draw(gs::integers::<usize>().max_value(lower.len()));
            let to = tc.draw(
                gs::integers::<usize>()
                    .min_value(from)
                    .max_value(lower.len()),
            );
            let word: String = lower[from..to]
                .iter()
                .take_while(|c| !c.is_whitespace())
                .collect();
            words.push(word);
        }
        words.reverse();
        let query = Query::new(&words.join(" "));
        assert!(query.matches(&text), "{words:?} in {text:?}");
    }

    /// Typing two queries as one matches what both match, and only
    /// that, in either order.
    #[hegel::test(test_cases = 300)]
    fn more_words_narrow_what_matches(tc: TestCase) {
        let pieces = || gs::text().max_size(4);
        let a = tc.draw(pieces());
        let b = tc.draw(pieces());
        let text = tc.draw(gs::text().max_size(16));
        let both = Query::new(&format!("{a} {b}")).matches(&text);
        let reversed = Query::new(&format!("{b} {a}")).matches(&text);
        let each =
            Query::new(&a).matches(&text) && Query::new(&b).matches(&text);
        assert_eq!(both, each, "{a:?} {b:?} in {text:?}");
        assert_eq!(reversed, each, "{b:?} {a:?} in {text:?}");
    }

    /// For ASCII, the case of the query and of the text never changes
    /// whether one matches the other.
    #[hegel::test(test_cases = 300)]
    fn case_never_changes_a_match(tc: TestCase) {
        let ascii = || {
            gs::vecs(gs::sampled_from(vec!['a', 'B', 'c', 'D', ' ', '1']))
                .max_size(10)
        };
        let typed: String = tc.draw(ascii()).into_iter().collect();
        let text: String = tc.draw(ascii()).into_iter().collect();
        let expected = Query::new(&typed).matches(&text);
        for (typed, text) in [
            (typed.to_uppercase(), text.to_lowercase()),
            (typed.to_lowercase(), text.to_uppercase()),
        ] {
            assert_eq!(Query::new(&typed).matches(&text), expected);
        }
    }

    #[test]
    fn an_empty_query_is_blank_and_matches_everything() {
        let query = Query::new("");
        assert!(query.is_blank());
        assert!(query.matches(""));
        assert!(query.matches("anything"));
        assert!(Query::new("  \t ").is_blank());
    }

    #[test]
    fn every_word_must_match() {
        let query = Query::new("  fix   LOGIN ");
        assert!(!query.is_blank());
        assert!(query.matches("Login page: fix the redirect"));
        assert!(query.matches("prefixed loginless"));
        assert!(!query.matches("fix the signup"));
        assert!(!query.matches(""));
    }

    #[test]
    fn unicode_case_is_folded_both_ways() {
        assert!(Query::new("ÉCOLE").matches("une école"));
        assert!(Query::new("école").matches("UNE ÉCOLE"));
        // Lowercased, not case-folded: ß is not ss.
        assert!(!Query::new("Straße").matches("STRASSE"));
        assert!(!Query::new("ü").matches("u"));
    }

    #[hegel::test(test_cases = 200)]
    fn a_plugin_page_is_under_one_project(tc: TestCase) {
        let keys = vec![PROJECT_PARAM, "issue", "tab"];
        let params: BTreeMap<String, String> = tc
            .draw(
                gs::vecs(hegel::tuples!(
                    gs::sampled_from(keys),
                    gs::text().max_size(6)
                ))
                .max_size(4),
            )
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect();
        let project = ProjectId(tc.draw(gs::text().max_size(6)));
        let other = ProjectId(tc.draw(gs::text().max_size(6)));
        let route = Route::Plugin {
            plugin: "board".into(),
            page: "issues".into(),
            params: params.clone(),
        };
        let under = under_project(route, &project);
        let Route::Plugin {
            params: ref after,
            ref plugin,
            ref page,
        } = under
        else {
            panic!("{under:?} is no plugin page");
        };
        assert_eq!((plugin.as_str(), page.as_str()), ("board", "issues"));
        // The project it names is its own, else `project`.
        let named = params.get(PROJECT_PARAM).unwrap_or(&project.0);
        assert_eq!(after.get(PROJECT_PARAM), Some(named));
        // Nothing else changes.
        let rest = |params: &BTreeMap<String, String>| {
            params
                .iter()
                .filter(|(key, _)| key.as_str() != PROJECT_PARAM)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(rest(after), rest(&params));
        // Once under a project, it stays there.
        assert_eq!(under_project(under.clone(), &other), under);
    }

    #[test]
    fn a_route_to_no_plugin_page_is_under_no_project() {
        let project = ProjectId("p".into());
        for route in [Route::History, Route::Plugins, Route::Models] {
            assert_eq!(under_project(route.clone(), &project), route);
        }
    }

    #[test]
    fn a_plugin_page_keeps_the_project_it_names() {
        let route = |params: &[(&str, &str)]| Route::Plugin {
            plugin: "board".into(),
            page: "issues".into(),
            params: params
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        };
        let project = ProjectId("here".into());
        assert_eq!(
            under_project(route(&[]), &project),
            route(&[(PROJECT_PARAM, "here")])
        );
        assert_eq!(
            under_project(route(&[(PROJECT_PARAM, "there")]), &project),
            route(&[(PROJECT_PARAM, "there")])
        );
    }

    /// Whatever conversations, projects and actions are offered, the
    /// palette lists at most [`SHOWN`] of them, each from the input,
    /// conversations first (and none on a blank query), then projects,
    /// then actions, keeping the order each group came in.
    #[hegel::test(test_cases = 300)]
    fn matching_hits_keeps_tiers_and_order_up_to_the_cap(tc: TestCase) {
        let vocab = vec![
            "",
            "   ",
            "fix",
            "login",
            "fix login",
            "repo",
            "history",
            "coder",
        ];
        let typed = tc.draw(gs::sampled_from(vocab.clone()));
        let draw_labels =
            || tc.draw(gs::vecs(gs::sampled_from(vocab.clone())).max_size(10));
        let run_words = draw_labels();
        let project_labels = draw_labels();
        let action_labels = draw_labels();

        let runs: Vec<(String, Hit)> = run_words
            .iter()
            .enumerate()
            .map(|(n, words)| {
                (
                    (*words).to_owned(),
                    Hit {
                        label: format!("run-{n}"),
                        detail: "run in repo".into(),
                        glyph: Icon::Chat,
                        pick: Pick::Run(RunId(n.to_string().into())),
                    },
                )
            })
            .collect();
        let projects: Vec<Hit> = project_labels
            .iter()
            .enumerate()
            .map(|(n, label)| Hit {
                label: (*label).to_owned(),
                detail: format!("project-{n}"),
                glyph: Icon::Repo,
                pick: Pick::Project(ProjectId(n.to_string())),
            })
            .collect();
        let actions: Vec<Hit> = action_labels
            .iter()
            .enumerate()
            .map(|(n, label)| Hit {
                label: (*label).to_owned(),
                detail: format!("action-{n}"),
                glyph: Icon::Plus,
                pick: Pick::NewRunIn(ProjectId(n.to_string())),
            })
            .collect();

        let query = Query::new(typed);
        let hits = matching_hits(
            &query,
            runs.clone(),
            projects.clone(),
            actions.clone(),
        );
        assert!(hits.len() <= SHOWN, "{} > {SHOWN}", hits.len());
        if query.is_blank() {
            assert!(
                !hits.iter().any(|hit| matches!(hit.pick, Pick::Run(_))),
                "blank query listed a conversation: {hits:?}"
            );
        }

        // Differential check against a flat reference sequence.
        let mut expected: Vec<Hit> = Vec::new();
        if !query.is_blank() {
            for (words, hit) in &runs {
                if query.matches(words) {
                    expected.push(hit.clone());
                }
            }
        }
        for hit in projects.iter().chain(actions.iter()) {
            if query.matches(&hit.label) {
                expected.push(hit.clone());
            }
        }
        expected.truncate(SHOWN);
        assert_eq!(hits, expected);
    }

    #[test]
    fn a_blank_query_skips_conversations_and_caps_the_list() {
        let blank = Query::new("  ");
        assert!(
            matching_hits(
                &blank,
                Vec::<(String, Hit)>::new(),
                Vec::new(),
                Vec::new()
            )
            .is_empty()
        );
        let runs = vec![(
            "fix auth".to_owned(),
            Hit {
                label: "fix auth".into(),
                detail: "run in core".into(),
                glyph: Icon::Chat,
                pick: Pick::Run(RunId("r0".into())),
            },
        )];
        let projects: Vec<Hit> = (0..5)
            .map(|n| Hit {
                label: format!("proj-{n}"),
                detail: "project".into(),
                glyph: Icon::Repo,
                pick: Pick::Project(ProjectId(format!("p{n}"))),
            })
            .collect();
        let actions: Vec<Hit> = (0..6)
            .map(|n| Hit {
                label: format!("act-{n}"),
                detail: "action".into(),
                glyph: Icon::Plus,
                pick: Pick::AddRepo,
            })
            .collect();

        let on_blank =
            matching_hits(&blank, runs.clone(), projects.clone(), actions);
        assert_eq!(on_blank.len(), SHOWN);
        assert!(matches!(on_blank[0].pick, Pick::Project(_)));
        assert_eq!(on_blank[4].label, "proj-4");
        assert_eq!(on_blank[5].label, "act-0");

        let on_fix =
            matching_hits(&Query::new("fix"), runs, projects, Vec::new());
        assert_eq!(on_fix.len(), 1);
        assert_eq!(on_fix[0].pick, Pick::Run(RunId("r0".into())));
    }

    #[test]
    fn a_runs_hit_names_its_kind_and_whether_it_closed() {
        let mut root =
            RunView::new(RunId("r".into()), "Ship search", "coder", "m");
        assert_eq!(
            run_hit(&root, "app", false),
            Hit {
                label: "Ship search".into(),
                detail: "run in app".into(),
                glyph: Icon::Chat,
                pick: Pick::Run(RunId("r".into())),
            }
        );

        root.origin = Origin::Fork {
            from: RunId("main".into()),
            turn: 2,
        };
        assert_eq!(
            run_hit(&root, "app", true),
            Hit {
                label: "Ship search".into(),
                detail: "chat in app · closed".into(),
                glyph: Icon::Fork,
                pick: Pick::Run(RunId("r".into())),
            }
        );

        root.origin = Origin::SubAgent {
            parent: RunId("main".into()),
        };
        assert_eq!(run_hit(&root, "app", false).detail, "sub-agent in app");
        assert_eq!(run_hit(&root, "app", false).glyph, Icon::Chat);
    }
}
