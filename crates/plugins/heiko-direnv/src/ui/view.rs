//! What heiko-direnv draws: the question that takes the composer's place,
//! the lines above a run's transcript while its environment loads or
//! after it failed, and the project menu's toggles. Each is a view
//! tree (ADR 0045): the loading card's clock is a ticker the interface
//! keeps, from when the load started.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    RunInfo,
    ViewCx,
    points::{AtProject, AtRun, InboxAction, InboxItem, InboxMark},
    tree::{ButtonSize, Ink, Kind, MarkState, Node, SquareLook, Tone},
};
use serde_json::Value;

use super::{DirenvUi, State};
use crate::{Act, Record};

/// Every button's and segment's action: carry out the [`Act`] its
/// arguments hold.
const ACT: &str = "act";

/// A button that asks the host half for `act`.
fn button(label: &str, kind: Kind, act: &Act) -> Node {
    Node::Button {
        label: label.into(),
        action: ACT.into(),
        args: args(act),
        kind,
        icon: None,
        size: Default::default(),
        wide: false,
        detail: None,
    }
}

fn args(act: &Act) -> Value {
    serde_json::to_value(act).unwrap_or(Value::Null)
}

/// What every tree's buttons and segments ask: the act in their
/// arguments.
pub fn on_action(action: &str, args: &Value, view: &mut ViewCx<'_, DirenvUi>) {
    if action != ACT {
        return;
    }
    if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
        view.handle.act(act);
    }
}

/// The question, in the composer's place, while a live run waits for
/// the person to say whether the repository's `.envrc` loads.
pub fn question(at: &AtRun, view: &mut ViewCx<'_, DirenvUi>) -> Option<Node> {
    if !at.run.live {
        return None;
    }
    let Some(Record::Asked { repo, envrc }) = view.state?.now.clone() else {
        return None;
    };
    Some(question_tree(&repo, &envrc))
}

/// The question's tree: its head, the `.envrc` as direnv runs it (with
/// bash) on a flat band under the file's name, and the two answers:
/// loading it is the block, running without it a link.
pub fn question_tree(repo: &str, envrc: &str) -> Node {
    let decide = |load| Act::Decide {
        repo: repo.to_owned(),
        load,
    };
    Node::stack([
        Node::Header {
            title: format!("Load {repo}'s .envrc?"),
            meta: Some("heiko-direnv · asked once".into()),
            actions: vec![],
        },
        Node::stack([
            Node::row([Node::Stamp {
                label: ".envrc".into(),
                tone: Ink::Neutral,
            }]),
            Node::Code {
                lang: Some("bash".into()),
                text: envrc.trim_end().to_owned(),
                first_line: None,
            },
        ]),
        Node::row([
            Node::Button {
                label: "Load it".into(),
                action: ACT.into(),
                args: args(&decide(true)),
                kind: Kind::Primary,
                icon: None,
                size: ButtonSize::Medium,
                wide: false,
                detail: None,
            },
            button("run without it", Kind::Secondary, &decide(false)),
        ]),
    ])
}

/// What the project's inbox holds of its `.envrc` files (ADR 0075):
/// each repository's that a live run waits on the person to allow.
pub fn inbox(
    at: &AtProject,
    view: &mut ViewCx<'_, DirenvUi>,
) -> Vec<InboxItem> {
    let runs: Vec<(RunInfo, State)> = view
        .runs()
        .into_iter()
        .filter(|(run, _)| run.project == at.project)
        .collect();
    inbox_items(&runs)
}

/// The id of `repo`'s question among its project's inbox items.
pub fn envrc_item_id(repo: &str) -> String {
    format!("envrc:{repo}")
}

/// [`inbox`] for a project's `runs`, each with where its environment
/// stands: one item for each repository a live run asks about, however
/// many of its runs ask, since one answer is every run's
/// ([`Act::Decide`]). The item holds the first of those runs, by id, so
/// it is that run's in the inbox; its answers are the question's own.
pub fn inbox_items(runs: &[(RunInfo, State)]) -> Vec<InboxItem> {
    let mut asked: BTreeMap<&str, (&RunId, &str)> = BTreeMap::new();
    for (run, state) in runs {
        let Some(Record::Asked { repo, envrc }) = &state.now else {
            continue;
        };
        if !run.live {
            continue;
        }
        let first = asked.entry(repo.as_str()).or_insert((&run.id, envrc));
        if run.id.0 < first.0.0 {
            *first = (&run.id, envrc);
        }
    }
    asked
        .into_iter()
        .map(|(repo, (run, envrc))| {
            let answer = |label: &str, load, said: String| InboxAction {
                label: label.into(),
                action: ACT.into(),
                args: args(&Act::Decide {
                    repo: repo.to_owned(),
                    load,
                }),
                primary: load,
                said,
            };
            InboxItem {
                id: envrc_item_id(repo),
                mark: InboxMark::Icon(Icon::Terminal),
                title: "direnv".into(),
                line: format!("{repo}'s .envrc asks to load"),
                at: None,
                run: Some(run.clone()),
                issue: None,
                detail: Node::Code {
                    lang: Some("bash".into()),
                    text: envrc.trim_end().to_owned(),
                    first_line: None,
                },
                prompt: format!("Load {repo}'s .envrc?"),
                actions: vec![
                    answer(
                        "Load it",
                        true,
                        format!("You let {repo}'s .envrc load"),
                    ),
                    answer(
                        "Run without it",
                        false,
                        format!("You ran without {repo}'s .envrc"),
                    ),
                ],
                open: None,
            }
        })
        .collect()
}

/// Above a run's transcript: its environment loading, while it runs, or
/// why it did not load.
pub fn card(at: &AtRun, view: &mut ViewCx<'_, DirenvUi>) -> Option<Node> {
    let now = view.state?.now.clone()?;
    let run = at.run.id.0.to_string();
    card_tree(&now, at.run.live, &run)
}

/// The tree for where `run`'s environment stands: loading, while the run
/// is live, with a clock from when it started, or failed, with what
/// direnv said and a way to try again; nothing otherwise.
pub fn card_tree(now: &Record, live: bool, run: &str) -> Option<Node> {
    let mark = |state| Node::Mark { state, count: None };
    match now {
        Record::Loading { since } if live => Some(Node::row([
            mark(MarkState::Working),
            Node::text("Loading .envrc"),
            Node::Ticker {
                id: format!("envrc-loading-{run}"),
                since: i64::try_from(*since).unwrap_or(i64::MAX),
                until: None,
            },
            Node::Spacer,
            Node::Toned {
                text: "commands wait for it".into(),
                tone: Tone::Neutral,
                mono: false,
            },
        ])),
        Record::Failed { status, output } => Some(Node::Card {
            children: vec![
                Node::row([
                    mark(MarkState::Failing),
                    Node::Rich {
                        text: "**.envrc did not load**".into(),
                    },
                    Node::Badge {
                        text: status.clone(),
                        tone: Tone::Bad,
                    },
                    Node::Spacer,
                    button(
                        "try again",
                        Kind::Secondary,
                        &Act::Reload {
                            run: run.to_owned(),
                        },
                    ),
                ]),
                Node::Code {
                    lang: None,
                    text: output.clone(),
                    first_line: None,
                },
                Node::Toned {
                    text: "commands run without it".into(),
                    tone: Tone::Neutral,
                    mono: false,
                },
            ],
        }),
        _ => None,
    }
}

/// The project menu's entry, for a project with an `.envrc` in one of
/// its repositories: a toggle for each such repository, or why there is
/// none. Whether an `.envrc` loads is each repository's own.
pub fn menu_entry(
    at: &AtProject,
    view: &mut ViewCx<'_, DirenvUi>,
) -> Option<Node> {
    let data = view.project(at.project.as_str())?;
    let repos: Vec<(String, bool)> = data
        .envrc
        .iter()
        .map(|repo| {
            (repo.clone(), view.settings.repos.get(repo) == Some(&true))
        })
        .collect();
    menu_tree(&repos, data.direnv)
}

/// The menu entry's tree, given each repository with an `.envrc` and
/// whether it loads: the one repository's two segments, or under the
/// label a row of them for each by name; without direnv, why there is
/// none; nothing for a project with no `.envrc`.
pub fn menu_tree(repos: &[(String, bool)], direnv: bool) -> Option<Node> {
    const LABEL: &str = "Load .envrc for agent commands";
    if repos.is_empty() {
        return None;
    }
    if !direnv {
        return Some(Node::stack([
            Node::text(LABEL),
            Node::Toned {
                text: "direnv is not installed".into(),
                tone: Tone::Neutral,
                mono: false,
            },
        ]));
    }
    if let [(repo, on)] = repos {
        return Some(setting(LABEL, None, repo, *on));
    }
    let mut children = vec![Node::text(LABEL)];
    children
        .extend(repos.iter().map(|(repo, on)| setting(repo, None, repo, *on)));
    Some(Node::Stack { children })
}

/// Whether `repo`'s `.envrc` loads, as a row: `label` over `detail`,
/// then two segments, the one that holds outlined and the other a click
/// away.
fn setting(label: &str, detail: Option<&str>, repo: &str, on: bool) -> Node {
    let segment = |text: &str, load: bool| {
        let chosen = load == on;
        Node::Square {
            label: text.into(),
            style: if chosen {
                SquareLook::Outlined
            } else {
                SquareLook::Quiet
            },
            tone: if chosen { Ink::Info } else { Ink::Neutral },
            action: (!chosen).then(|| ACT.to_owned()),
            args: if chosen {
                Value::Null
            } else {
                args(&Act::Decide {
                    repo: repo.to_owned(),
                    load,
                })
            },
        }
    };
    let mut said = vec![Node::text(label)];
    said.extend(detail.map(|detail| Node::Toned {
        text: detail.into(),
        tone: Tone::Neutral,
        mono: false,
    }));
    Node::row([
        Node::Stack { children: said },
        Node::Spacer,
        segment("off", false),
        segment("on", true),
    ])
}

/// Its settings pane (ADR 0029): whether each repository's `.envrc`
/// loads for agent commands. The choice is a repository's own, so the
/// pane lists the repositories with an `.envrc` of the project in
/// scope, or of every project.
pub fn settings_pane(view: &mut ViewCx<'_, DirenvUi>) -> Node {
    let scope = view.scope().map(str::to_owned);
    let mut direnv = true;
    let mut repos: Vec<(String, bool)> = Vec::new();
    for (project, data) in view.projects() {
        if scope.as_deref().is_some_and(|scope| scope != project) {
            continue;
        }
        direnv &= data.direnv;
        for repo in &data.envrc {
            let on = view.settings.repos.get(repo) == Some(&true);
            repos.push((repo.clone(), on));
        }
    }
    settings_tree(&repos, direnv)
}

/// The pane's tree: a row for each repository with an `.envrc`, its
/// segments when it can load.
pub fn settings_tree(repos: &[(String, bool)], direnv: bool) -> Node {
    let rows: Vec<Node> = repos
        .iter()
        .map(|(repo, on)| {
            if direnv {
                setting(
                    repo,
                    Some("Load its .envrc for agent commands."),
                    repo,
                    *on,
                )
            } else {
                Node::stack([
                    Node::Mono { text: repo.clone() },
                    Node::Toned {
                        text: "direnv is not installed.".into(),
                        tone: Tone::Neutral,
                        mono: false,
                    },
                ])
            }
        })
        .collect();
    if rows.is_empty() {
        return Node::Empty {
            text: "No repository has an .envrc.".into(),
        };
    }
    let mut children = Vec::with_capacity(rows.len() * 2);
    for (index, row) in rows.into_iter().enumerate() {
        if index > 0 {
            children.push(Node::Rule);
        }
        children.push(row);
    }
    Node::Stack { children }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every piece of `node`, itself first.
    fn pieces(node: &Node) -> Vec<&Node> {
        let mut all = vec![node];
        if let Node::Card { children }
        | Node::Stack { children }
        | Node::Row { children } = node
        {
            all.extend(children.iter().flat_map(pieces));
        }
        all
    }

    #[test]
    fn the_loading_card_counts_from_when_the_load_started() {
        let tree = card_tree(
            &Record::Loading {
                since: 1_700_000_000_000,
            },
            true,
            "r",
        )
        .unwrap();
        assert!(pieces(&tree).iter().any(|piece| matches!(
            piece,
            Node::Ticker {
                since: 1_700_000_000_000,
                until: None,
                ..
            }
        )));
        let ended = Record::Loading { since: 1 };
        assert_eq!(card_tree(&ended, false, "r"), None);
    }

    #[test]
    fn try_again_reloads_the_run() {
        let failed = Record::Failed {
            status: "exit 1".into(),
            output: "boom".into(),
        };
        let tree = card_tree(&failed, false, "run-1").unwrap();
        let reload = args(&Act::Reload {
            run: "run-1".into(),
        });
        assert!(pieces(&tree).iter().any(|piece| matches!(
            piece,
            Node::Button { action, args, .. } if action == ACT && *args == reload
        )));
    }

    #[test]
    fn the_segment_not_chosen_asks_for_the_other_answer() {
        let tree = menu_tree(&[("heiko".into(), true)], true).unwrap();
        let segments: Vec<_> = pieces(&tree)
            .into_iter()
            .filter_map(|piece| match piece {
                Node::Square {
                    label,
                    style,
                    action,
                    args,
                    ..
                } => Some((label.as_str(), *style, action.clone(), args)),
                _ => None,
            })
            .collect();
        let off = args(&Act::Decide {
            repo: "heiko".into(),
            load: false,
        });
        assert_eq!(
            segments,
            [
                ("off", SquareLook::Quiet, Some(ACT.to_owned()), &off),
                ("on", SquareLook::Outlined, None, &Value::Null),
            ]
        );
    }

    /// A project's menu holds one toggle per repository with an
    /// `.envrc`: each asks for that repository alone.
    #[test]
    fn a_project_of_several_repositories_gets_a_toggle_for_each() {
        let repos = [("app".to_owned(), true), ("site".to_owned(), false)];
        let tree = menu_tree(&repos, true).unwrap();
        let asked: Vec<Value> = pieces(&tree)
            .into_iter()
            .filter_map(|piece| match piece {
                Node::Square {
                    action: Some(_),
                    args,
                    ..
                } => Some(args.clone()),
                _ => None,
            })
            .collect();
        let decide = |repo: &str, load| {
            args(&Act::Decide {
                repo: repo.into(),
                load,
            })
        };
        assert_eq!(asked, [decide("app", false), decide("site", true)]);
    }

    #[test]
    fn a_project_with_no_envrc_has_no_menu_entry() {
        assert_eq!(menu_tree(&[], true), None);
        assert_eq!(menu_tree(&[], false), None);
    }

    #[test]
    fn the_settings_pane_lists_repositories() {
        let repos = [("app".to_owned(), true), ("site".to_owned(), false)];
        let tree = settings_tree(&repos, true);
        let named: Vec<&str> = pieces(&tree)
            .into_iter()
            .filter_map(|piece| match piece {
                Node::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .filter(|text| ["app", "site"].contains(text))
            .collect();
        assert_eq!(named, ["app", "site"]);
        assert!(matches!(settings_tree(&[], true), Node::Empty { .. }));
    }
}
