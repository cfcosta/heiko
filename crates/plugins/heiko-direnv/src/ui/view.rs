//! heiko-direnv's inbox items and action handling.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    RunInfo,
    ViewCx,
    points::{AtProject, InboxAction, InboxItem, InboxMark},
    tree::Node,
};
use serde_json::Value;

use super::{DirenvUi, State};
use crate::{Act, Record};

/// Carry out the [`Act`] an action's arguments hold.
const ACT: &str = "act";

fn args(act: &Act) -> Value {
    serde_json::to_value(act).unwrap_or(Value::Null)
}

/// Carry out the act in `args`.
pub fn on_action(action: &str, args: &Value, view: &mut ViewCx<'_, DirenvUi>) {
    if action != ACT {
        return;
    }
    if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
        view.handle.act(act);
    }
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
