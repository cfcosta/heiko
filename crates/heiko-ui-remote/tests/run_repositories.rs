//! A run that works in several repositories of its project (ADR 0075),
//! as the workspace shows it, under any order of what the host says:
//! it asks to enter a repository, is allowed or refused, and lands in
//! one repository at a time.
//!
//! - its repositories are distinct, its home first, and its home never
//!   leaves;
//! - a refused ask adds nothing, and an answered one no longer waits;
//! - what waits for the person is what [`Workspace::repository_asks`]
//!   lists;
//! - landing in one repository leaves the others as they are, and the
//!   run ends and closes once it landed in each, and not before.

use std::collections::BTreeSet;

use gpui::{Entity, TestAppContext, VisualTestContext};
use hegel::generators as gs;
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::RepoId;
use heiko_ui_remote::{
    Workspace,
    attention::Forecast,
    catalog::{Catalog, Project, Repo},
    update::HostUpdate,
    view::{Ending, Item, Origin, RunView},
    workspace::WorkspaceEvent,
};

const REPOS: [&str; 3] = ["agent", "plugins", "docs"];

fn id(name: &str) -> RunId {
    RunId(name.into())
}

fn repo(name: &str) -> RepoId {
    RepoId(name.into())
}

fn landing(changes: usize) -> heiko_vcs::Landing {
    heiko_vcs::Landing {
        changes: (0..changes)
            .map(|n| heiko_vcs::ChangeInfo {
                change_id: format!("change{n}"),
                commit_id: format!("commit{n}"),
                description: format!("feat: {n}"),
                empty: false,
                conflict: false,
                immutable: false,
                working_copy: false,
                divergent: false,
                bookmarks: Vec::new(),
            })
            .collect(),
        conflicts: Vec::new(),
        head: "0".repeat(40),
    }
}

/// One project of three repositories, each with its main chat, and a
/// finished chat at home in the first.
fn open(cx: &mut TestAppContext) -> (Entity<Workspace>, VisualTestContext) {
    let mut catalog = Catalog::default();
    let mut runs = Vec::new();
    for name in REPOS {
        let main = id(&format!("{name}-main"));
        catalog.repos.push(Repo {
            main: Some(main.clone()),
            ..Repo::new(name, format!("/p/{name}")).in_project("work")
        });
        let mut view = RunView::new(main, "main", "coder", "m")
            .in_project("work", name);
        view.finish_stored(StopReason::Stop, 0.0, 0.0);
        runs.push(view);
    }
    catalog
        .projects
        .push(Project::new("work", "work", REPOS.map(repo)));
    let mut chat = RunView::new(id("chat"), "chat", "coder", "m")
        .in_project("work", REPOS[0])
        .with_origin(Origin::Fork {
            from: id("agent-main"),
            turn: 0,
        });
    chat.finish_stored(StopReason::Stop, 0.0, 0.0);
    runs.push(chat);
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, catalog, window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let cx = VisualTestContext::from_window(window.into(), cx);
    cx.run_until_parked();
    (workspace, cx)
}

/// What the host said so far, as a plain model has it.
#[derive(Debug, Default)]
struct Model {
    /// The repositories entered after the home, in order.
    entered: Vec<String>,
    asking: Option<String>,
    landed: BTreeSet<String>,
    ended: bool,
}

impl Model {
    fn repos(&self) -> Vec<RepoId> {
        std::iter::once(REPOS[0])
            .chain(self.entered.iter().map(String::as_str))
            .map(repo)
            .collect()
    }

    fn landed_everywhere(&self) -> bool {
        self.repos().iter().all(|repo| self.landed.contains(&repo.0))
    }
}

fn check(ws: &Workspace, model: &Model) {
    let chat = ws.run(&id("chat")).expect("the chat");
    assert_eq!(chat.repos, model.repos(), "its repositories");
    assert_eq!(chat.repos[0], repo(REPOS[0]), "the home is first");
    let distinct: BTreeSet<&RepoId> = chat.repos.iter().collect();
    assert_eq!(distinct.len(), chat.repos.len(), "a repository twice");
    assert_eq!(
        chat.repo_ask.as_ref().map(|ask| ask.repo.clone()),
        model.asking
    );
    let asks: Vec<(RunId, String)> = ws
        .repository_asks(None)
        .into_iter()
        .map(|(run, ask)| (run.id.clone(), ask.repo.clone()))
        .collect();
    assert_eq!(
        asks,
        model
            .asking
            .iter()
            .map(|name| (id("chat"), name.clone()))
            .collect::<Vec<_>>()
    );
    // One row for each repository once it works in several.
    if chat.repos.len() > 1 {
        let rows: Vec<&RepoId> =
            chat.landings.iter().map(|landing| &landing.repo).collect();
        assert_eq!(rows, chat.repos.iter().collect::<Vec<_>>());
        for row in &chat.landings {
            assert_eq!(
                row.landed.is_some(),
                model.landed.contains(&row.repo.0),
                "{}",
                row.repo.0
            );
        }
    }
    assert_eq!(
        matches!(chat.ending, Some(Ending::Landed { .. })),
        model.ended,
        "it ends once it landed in each: {:?} of {:?}",
        model.landed,
        chat.repos
    );
    assert_eq!(ws.is_closed(&id("chat")), model.ended);
}

/// Applies one drawn thing the host says, to the workspace and the
/// model.
fn step(
    tc: &hegel::TestCase,
    ws: &mut Workspace,
    model: &mut Model,
    cx: &mut gpui::Context<Workspace>,
) {
    let name = tc.draw(gs::sampled_from(REPOS[1..].to_vec()));
    let run = id("chat");
    match tc.draw(gs::integers::<u8>().max_value(5)) {
        // It asks; the host lets a run ask one thing at a time, for a
        // repository it does not work in.
        0 if !model.ended
            && model.asking.is_none()
            && !model.entered.iter().any(|known| known == name) =>
        {
            ws.apply(
                HostUpdate::RepositoryAsked {
                    run,
                    repo: name.to_owned(),
                    reason: format!("Work in {name} too?"),
                },
                cx,
            );
            model.asking = Some(name.to_owned());
        }
        // The person allows it.
        1 => {
            let Some(asked) = model.asking.take() else {
                return;
            };
            ws.apply(
                HostUpdate::RepositoryAnswered {
                    run,
                    entered: Some(repo(&asked)),
                },
                cx,
            );
            model.entered.push(asked);
        }
        // The person refuses, or the run could not be let in.
        2 => {
            ws.apply(HostUpdate::RepositoryAnswered { run, entered: None }, cx);
            model.asking = None;
        }
        // It lands at home, or could not. A run that asks is in its
        // turn, and lands only once that ended.
        3 if !model.ended
            && model.asking.is_none()
            && !model.landed.contains(REPOS[0]) =>
        {
            let lands = tc.draw(gs::booleans());
            ws.apply(
                HostUpdate::Landed {
                    run,
                    landing: match lands {
                        true => Ok(landing(2)),
                        false => Err("its work is not committed".into()),
                    },
                },
                cx,
            );
            if lands {
                model.landed.insert(REPOS[0].to_owned());
            }
        }
        // It lands in a repository it entered, or could not.
        4 if !model.ended
            && model.asking.is_none()
            && model.entered.iter().any(|known| known == name)
            && !model.landed.contains(name) =>
        {
            let lands = tc.draw(gs::booleans());
            ws.apply(
                HostUpdate::LandedIn {
                    run,
                    repo: repo(name),
                    landing: match lands {
                        true => Ok(landing(1)),
                        false => Err("its work is not committed".into()),
                    },
                },
                cx,
            );
            if lands {
                model.landed.insert(name.to_owned());
            }
        }
        // The host worked out what landing there would do.
        5 if model.entered.iter().any(|known| known == name) => ws.apply(
            HostUpdate::RepoForecast {
                run,
                repo: repo(name),
                added: 12,
                removed: 0,
                forecast: Some(Forecast {
                    changes: 1,
                    conflicts: Vec::new(),
                }),
            },
            cx,
        ),
        _ => return,
    }
    model.ended = model.ended || model.landed_everywhere();
}

#[test]
fn a_run_ends_once_it_landed_in_each_repository_whatever_happens() {
    hegel::hegel(|tc| {
        let mut app = TestAppContext::single();
        let (workspace, mut cx) = open(&mut app);
        let mut model = Model::default();
        workspace.update(&mut cx, |ws, _| check(ws, &model));
        let steps = tc.draw(gs::integers::<usize>().max_value(16));
        for _ in 0..steps {
            workspace.update(&mut cx, |ws, cx| step(&tc, ws, &mut model, cx));
            cx.run_until_parked();
            workspace.update(&mut cx, |ws, _| check(ws, &model));
        }
    });
}

/// Pinned: a run allowed into a second repository lands at home and
/// stays open with one row landed; landing in the other ends it, with
/// what it brought home, and each repository's main chat has its card.
#[gpui::test]
fn landing_one_repository_leaves_the_other_waiting(cx: &mut TestAppContext) {
    let (workspace, mut cx) = open(cx);
    let chat = id("chat");
    workspace.update(&mut cx, |ws, cx| {
        ws.apply(
            HostUpdate::RepositoryAsked {
                run: chat.clone(),
                repo: "plugins".into(),
                reason: "The hooks live in plugins.".into(),
            },
            cx,
        );
        assert_eq!(ws.repository_asks(None).len(), 1);
        assert_eq!(ws.repository_asks(Some(&"other".into())).len(), 0);
        ws.apply(
            HostUpdate::RepositoryAnswered {
                run: chat.clone(),
                entered: Some(repo("plugins")),
            },
            cx,
        );
        assert!(ws.repository_asks(None).is_empty());
        ws.apply(
            HostUpdate::Landed {
                run: chat.clone(),
                landing: Ok(landing(2)),
            },
            cx,
        );
        let view = ws.run(&chat).unwrap();
        assert_eq!(view.ending, None, "one repository is left");
        assert!(!ws.is_closed(&chat));
        assert_eq!(view.landings[0].landed, Some(2));
        assert_eq!(view.landings[1].landed, None);
        ws.apply(
            HostUpdate::LandedIn {
                run: chat.clone(),
                repo: repo("plugins"),
                landing: Err("its work is not committed".into()),
            },
            cx,
        );
        let view = ws.run(&chat).unwrap();
        assert_eq!(view.landings[0].landed, Some(2), "home stays landed");
        assert!(view.landings[1].failed.is_some());
        assert_eq!(view.ending, None);
        ws.apply(
            HostUpdate::LandedIn {
                run: chat.clone(),
                repo: repo("plugins"),
                landing: Ok(landing(1)),
            },
            cx,
        );
        let view = ws.run(&chat).unwrap();
        assert_eq!(
            view.ending,
            Some(Ending::Landed {
                on: id("agent-main"),
                changes: 2
            })
        );
        assert!(ws.is_closed(&chat));
        for main in ["agent-main", "plugins-main"] {
            let cards = ws
                .run(&id(main))
                .unwrap()
                .items
                .iter()
                .filter(|item| matches!(item, Item::Landed(card) if card.from == chat))
                .count();
            assert_eq!(cards, 1, "{main}");
        }
    });
}

/// Pinned: the person's answer and each repository's Land go to the
/// host as their own events, and "land everywhere" asks for each
/// repository left.
#[gpui::test]
fn answers_and_landings_are_asked_of_the_host(cx: &mut TestAppContext) {
    let (workspace, mut cx) = open(cx);
    let chat = id("chat");
    let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let sink = seen.clone();
    cx.update(|_, cx| {
        cx.subscribe(&workspace, move |_, event: &WorkspaceEvent, _| {
            sink.borrow_mut().push(event.clone());
        })
        .detach();
    });
    workspace.update(&mut cx, |ws, cx| {
        // Nothing waits: nothing is asked of the host.
        ws.answer_repository_ask(&chat, true, cx);
        ws.apply(
            HostUpdate::RepositoryAsked {
                run: chat.clone(),
                repo: "plugins".into(),
                reason: String::new(),
            },
            cx,
        );
        ws.answer_repository_ask(&chat, true, cx);
        ws.apply(
            HostUpdate::RepositoryAnswered {
                run: chat.clone(),
                entered: Some(repo("plugins")),
            },
            cx,
        );
        ws.land_everywhere(&chat, cx);
        assert!(ws.is_landing_in(&chat, &repo("agent")));
        assert!(ws.is_landing_in(&chat, &repo("plugins")));
    });
    cx.run_until_parked();
    let seen = seen.borrow();
    assert_eq!(
        *seen,
        [
            WorkspaceEvent::AnswerRepositoryAsk {
                run: chat.clone(),
                allow: true
            },
            WorkspaceEvent::LandIn {
                run: chat.clone(),
                repo: repo("agent"),
                confirmed: Vec::new()
            },
            WorkspaceEvent::LandIn {
                run: chat.clone(),
                repo: repo("plugins"),
                confirmed: Vec::new()
            },
        ]
    );
}

/// Pinned: an answered ask says the answer at its row's end, as its
/// call's result has it, and says nothing while it waits.
#[test]
fn an_answered_ask_says_its_answer() {
    use std::sync::Arc;

    use heiko_ui_plugin::{CallData, CallResult};
    use heiko_ui_remote::{
        ui::transcript::repository_answer,
        view::{ToolCard, ToolState},
    };
    let card = |result: Option<CallResult>| ToolCard {
        call_id: "enter".into(),
        tool: heiko_ui_plugin::ENTER_REPOSITORY.into(),
        summary: String::new(),
        state: ToolState::Running,
        data: Arc::new(CallData {
            result,
            ..CallData::default()
        }),
        from_plugin: None,
        dropped: None,
        cut: None,
        size: 0,
        anchors: Vec::new(),
    };
    let answered = |allowed: bool| CallResult {
        text: String::new(),
        details: Some(serde_json::json!({ "allowed": allowed })),
        error: false,
    };
    assert_eq!(repository_answer(&card(None)), None);
    assert_eq!(
        repository_answer(&card(Some(answered(true)))),
        Some("allowed")
    );
    assert_eq!(
        repository_answer(&card(Some(answered(false)))),
        Some("refused")
    );
}

/// Pinned: the run's panel named a sub-agent a fork; its group is
/// called by what its children are.
#[test]
fn a_runs_children_are_called_by_what_they_are() {
    use heiko_ui_remote::{
        ui::inspector::children_heading,
        view::{ChildKind, ChildRun, RunStatus},
    };
    let child = |kind| ChildRun {
        id: id("c"),
        title: "reviewer".into(),
        kind,
        status: RunStatus::Running,
        call: None,
    };
    assert_eq!(
        children_heading(&[child(ChildKind::SubAgent)]),
        "Sub-agents"
    );
    assert_eq!(children_heading(&[child(ChildKind::Fork)]), "Forks");
    assert_eq!(
        children_heading(&[child(ChildKind::Fork), child(ChildKind::SubAgent)]),
        "Forks and sub-agents"
    );
}
