//! Retained inbox contribution for module promotion requests (ADR 0075).

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{
    ViewCx,
    points::{AtProject, InboxAction, InboxItem, InboxMark},
    tree::Node,
};
use serde_json::Value;

use super::{
    CodemodeUi,
    model::{ACT, Action, compact_json_preview, decisions, requests_of},
};
use crate::{format::formatted, promotion};

pub(super) fn code(lang: &str, text: impl AsRef<str>) -> Node {
    Node::Code {
        lang: Some(lang.into()),
        text: text.as_ref().to_owned(),
        first_line: None,
    }
}

/// A request, exactly: where it would go, its digest, what it depends
/// on, its source, its signatures and its tests' evidence.
pub(super) fn exact_request(request: &promotion::Request) -> Vec<Node> {
    let mut exact = vec![
        Node::text(format!(
            "Repository: {} · key {}",
            request.repository_scope, request.repository_key
        )),
        Node::text(format!("Content digest: {}", request.digest)),
        Node::text(format!(
            "Dependencies: {}",
            compact_json_preview(request.root.dependencies(), 2048)
        )),
        Node::text(format!(
            "Closure: {}",
            compact_json_preview(&request.versions, 4096)
        )),
        Node::text(format!("Test evidence: {}", request.tests.len())),
        code("luau", formatted(request.root.source())),
        code(
            "json",
            compact_json_preview(request.root.signatures(), 16 * 1024),
        ),
    ];
    exact.extend(
        request
            .tests
            .iter()
            .map(|test| code("json", compact_json_preview(test, 4096))),
    );
    exact
}

/// What the project's inbox holds of its runs' modules (ADR 0075): each
/// request to promote one to the repository that no one decided.
pub fn inbox(
    at: &AtProject,
    view: &mut ViewCx<'_, CodemodeUi>,
) -> Vec<InboxItem> {
    let mut seen = std::collections::BTreeSet::new();
    view.runs()
        .into_iter()
        .filter(|(run, _)| run.project == at.project)
        .flat_map(|(run, state)| inbox_items(&state.promotions, &run.id))
        // A request recorded twice is one item.
        .filter(|item| seen.insert(item.id.clone()))
        .collect()
}

/// [`inbox`] for the requests `run` made in `records`: one item for
/// each that waits, with the two decisions the run's panel gives it.
/// A request does not hold its run, so the item is no run's.
pub fn inbox_items(
    records: &[promotion::Record],
    run: &RunId,
) -> Vec<InboxItem> {
    requests_of(records, run)
        .into_iter()
        .filter(|request| decisions(records, request).is_empty())
        .map(|request| inbox_item(request, run))
        .collect()
}

/// The id of `run`'s request `request_id` among its project's inbox
/// items.
pub fn promotion_item_id(run: &RunId, request_id: &str) -> String {
    format!("promotion:{run}:{request_id}")
}

fn inbox_item(request: &promotion::Request, run: &RunId) -> InboxItem {
    let module = format!("{}@{}", request.root.name(), request.root.version());
    let answer = |label: &str, decision, primary, said: String| InboxAction {
        label: label.into(),
        action: ACT.into(),
        args: serde_json::to_value(Action::Promote {
            run: run.clone(),
            request_id: request.id.clone(),
            decision,
        })
        .unwrap_or(Value::Null),
        primary,
        said,
    };
    InboxItem {
        id: promotion_item_id(run, &request.id),
        mark: InboxMark::Icon(heiko_ui_data::assets::Icon::Braces),
        title: "Modules".into(),
        line: format!("{module} asks to be the repository's"),
        at: None,
        run: None,
        issue: None,
        detail: Node::stack(exact_request(request)),
        prompt: format!(
            "A run asks to keep {module} for the repository's runs"
        ),
        actions: vec![
            answer(
                "Approve",
                promotion::Decision::Approved,
                true,
                format!("You approved {module}"),
            ),
            answer(
                "Decline",
                promotion::Decision::Declined,
                false,
                format!("You declined {module}"),
            ),
        ],
        open: None,
    }
}
