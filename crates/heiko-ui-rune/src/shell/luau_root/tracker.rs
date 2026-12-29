//! Both tracker screens use the same provider and the same live proposals.
use heiko_ui_client::bridge::{
    command::IssueTarget,
    state::issues::IssueTriageMove,
};
use heiko_ui_plugin::{
    OwnerId,
    points::{self, IssueBook, IssueHead, MoveAnswer, ProposedMove},
};
use heiko_ui_state::route::Route;

use super::canonical_digest;
use crate::{RuneShellState, plugins::contributions_by};

pub(crate) fn tracker(
    state: &RuneShellState,
    owner: OwnerId,
) -> Option<(&'static str, IssueBook)> {
    contributions_by(state, points::ISSUES, &owner)
        .into_iter()
        .next()
}

/// A reply identifies the exact offer the person saw. Changes to either
/// action, its arguments, the wording or the issue column retire it.
pub(super) fn proposals<'a>(
    plugin: &'a str,
    owner: OwnerId,
    book: &'a IssueBook,
    issue: Option<&'a str>,
) -> impl Iterator<Item = (String, &'a ProposedMove)> + 'a {
    book.moves.iter().filter_map(move |offer| {
        if offer.id.is_empty() || issue.is_some_and(|id| id != offer.issue) {
            return None;
        }
        let head = book.issue(&offer.issue)?;
        Some((
            canonical_digest((plugin, owner, &head.column, offer)),
            offer,
        ))
    })
}

/// Preview and submit the live selection without writing a generated
/// title into a draft shared by every new run for this owner.
pub(crate) fn issue_prompt(state: &RuneShellState) -> Option<String> {
    if !state.composer_text().is_empty() || state.has_active_composer_images() {
        return None;
    }
    let (owner, id) = state.with_workspace(|ws| {
        if ws.route() != &Route::NewRun || ws.owner.agent().is_none() {
            return None;
        }
        Some((ws.owner, ws.new_run_issue()?.to_owned()))
    })?;
    let (_, book) = tracker(state, owner)?;
    let issue = book.issue(&id).filter(|issue| issue.can_start_change())?;
    let title = if issue.title.is_empty() {
        &id
    } else {
        &issue.title
    };
    Some(format!("Work on {title}"))
}

pub(super) fn linked_runs(
    issue: &IssueHead,
) -> impl Iterator<Item = (&heiko_agent::tool::RunId, &'static str)> {
    let origin = issue.made_in.iter().filter(|id| !issue.runs.contains(id));
    issue
        .runs
        .iter()
        .map(|id| (id, "working"))
        .chain(origin.map(|id| (id, "created in")))
}

pub(super) fn reason_key(plugin: &str, target: &IssueTarget) -> String {
    format!(
        "heiko-issue-triage:reason:{plugin}:{}:{}",
        target.owner, target.id
    )
}

pub(super) fn moves<'a>(
    plugin: &'a str,
    owner: OwnerId,
    issue: &'a IssueHead,
) -> impl Iterator<Item = (IssueTriageMove, &'a MoveAnswer)> + 'a {
    use heiko_ui_plugin::client_surface::{bool_field, str_field};
    issue.triage.iter().filter_map(move |answer| {
        let to = str_field(&answer.args, "to")?;
        if to.is_empty() || answer.action.is_empty() {
            return None;
        }
        let label = if answer.label.is_empty() {
            to
        } else {
            &answer.label
        };
        let view = IssueTriageMove {
            to: to.to_owned(),
            label: super::display_capped(label, 64),
            needs_reason: to == "blocked"
                || bool_field(&answer.args, "needs_reason"),
            revision: canonical_digest((
                plugin,
                owner,
                &issue.id,
                &issue.column,
                answer,
            )),
        };
        Some((view, answer))
    })
}
