//! Both tracker screens use the same provider and the same live proposals.
use heiko_ui_plugin::{
    OwnerId,
    points::{self, AtProject, IssueBook, IssueHead, ProposedMove},
};

use super::canonical_digest;
use crate::{RuneShellState, plugins::contributions_by};

pub(super) fn tracker(
    state: &RuneShellState,
    owner: OwnerId,
) -> Option<(&'static str, IssueBook)> {
    contributions_by(state, points::ISSUES, &AtProject::new(owner))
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
