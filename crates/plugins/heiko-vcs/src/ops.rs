//! What each tool does, in a job on the workspace
//! (`docs/reference/vcs.md`, "Tools"). Each returns the text the model
//! sees and the `details` value callers get.

#![allow(
    clippy::disallowed_methods,
    reason = "runs only inside a job in spawn_blocking (ADR 0028)"
)]

use std::collections::HashSet;

use futures_util::StreamExt as _;
use heiko_ui_plugin::{
    TurnCommit,
    vcs::{ChangedPath, RepoFileList, RepoFileSlice},
};
use jj_lib::{
    backend::{CommitId, CopyId, TreeValue},
    commit::Commit,
    conflicts,
    files::{self, MergeResult},
    matchers::{EverythingMatcher, FilesMatcher},
    merged_tree_builder::MergedTreeBuilder,
    object_id::ObjectId as _,
    op_store::OperationId,
    operation::Operation,
    ref_name::WorkspaceName,
    repo::{ReadonlyRepo, Repo},
    repo_path::RepoPathBuf,
    revset::ResolvedRevsetExpression,
    rewrite::restore_tree,
    settings::HumanByteSize,
    transaction::Transaction,
};
use pollster::block_on;
use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    ChangeInfo,
    diff,
    error::VcsError,
    heads::{self, Head},
    session::{
        self,
        CAUGHT_UP_ATTRIBUTE,
        HEAD_ATTRIBUTE,
        Immutable,
        LANDED_ATTRIBUTE,
        Snapshot,
        TOOL_ATTRIBUTE,
        UNDO_ATTRIBUTE,
        resolve,
    },
    types::{ChangeRef, NonEmptyVec, RepoPath},
    vcs::Worker,
};

/// The default and largest `limit` of `vcs_log`.
pub const DEFAULT_LOG_LIMIT: u32 = 10;
pub const MAX_LOG_LIMIT: u32 = 100;

/// A tool's result: text for the model, details for callers.
pub(crate) struct Report {
    pub text: String,
    pub details: Value,
}

/// What `commit` is, for a tool's result.
pub(crate) fn change_info(
    repo: &dyn Repo,
    commit: &Commit,
    wc: &CommitId,
    immutable: &Immutable,
) -> Result<ChangeInfo, VcsError> {
    Ok(ChangeInfo {
        change_id: commit.change_id().reverse_hex(),
        commit_id: commit.id().hex(),
        description: commit.description().to_owned(),
        empty: block_on(commit.is_empty(repo.index()))?,
        conflict: commit.has_conflict(),
        immutable: immutable.contains(repo, commit.id())?,
        working_copy: commit.id() == wc,
        divergent: crate::graph::is_divergent(repo, commit.change_id())?,
        bookmarks: {
            let mut names: Vec<String> = repo
                .view()
                .local_bookmarks_for_commit(commit.id())
                .map(|(name, _)| name.as_str().to_owned())
                .collect();
            names.sort();
            names
        },
    })
}

/// `<change> <commit> [flags] [bookmarks] <first line>`, as
/// `vcs_log` rows.
fn log_line(info: &ChangeInfo) -> String {
    let mut line = format!(
        "{} {}",
        &info.change_id[..info.change_id.len().min(session::SHORT_ID)],
        &info.commit_id[..info.commit_id.len().min(session::SHORT_ID)],
    );
    for (on, flag) in [
        (info.working_copy, "@"),
        (info.empty, "(empty)"),
        (info.conflict, "(conflict)"),
        (info.divergent, "(divergent)"),
        (info.immutable, "(immutable)"),
    ] {
        if on {
            line.push(' ');
            line.push_str(flag);
        }
    }
    if !info.bookmarks.is_empty() {
        line.push_str(&format!(" [{}]", info.bookmarks.join(", ")));
    }
    line.push(' ');
    line.push_str(first_line(&info.description));
    line
}

fn first_line(description: &str) -> &str {
    match description.lines().next().map(str::trim) {
        Some(line) if !line.is_empty() => line,
        _ => "(no description set)",
    }
}

fn workspace_name(
    worker: &mut Worker,
) -> Result<jj_lib::ref_name::WorkspaceNameBuf, VcsError> {
    Ok(worker.workspace()?.workspace_name().to_owned())
}

fn wc_line(snapshot: &Snapshot) -> Result<(String, ChangeInfo), VcsError> {
    let info = change_info(
        snapshot.repo.as_ref(),
        &snapshot.wc,
        snapshot.wc.id(),
        &snapshot.immutable,
    )?;
    Ok((format!("Working copy (@): {}", log_line(&info)), info))
}

pub(crate) fn status(worker: &mut Worker) -> Result<Report, VcsError> {
    let settings = worker.workspace()?.settings().clone();
    let snapshot = session::snapshot(worker)?;
    let repo = snapshot.repo.as_ref();
    let wc = &snapshot.wc;
    let (mut text, wc_info) = wc_line(&snapshot)?;
    let parents = block_on(wc.parents())?;
    let mut parent_infos = Vec::new();
    for parent in &parents {
        let info = change_info(repo, parent, wc.id(), &snapshot.immutable)?;
        text.push_str(&format!("\nParent (@-):      {}", log_line(&info)));
        parent_infos.push(info);
    }

    // The diff is for callers that draw it; the model asks vcs_diff.
    let parent_tree = block_on(wc.parent_tree(repo.index()))?;
    let (diff_text, changes) = diff::unified(
        repo,
        &settings,
        &parent_tree,
        &wc.tree(),
        &jj_lib::matchers::EverythingMatcher,
    )?;
    let (diff_text, next_offset, _) =
        diff::cut_window(&diff_text, 0, diff::MAX_DIFF_BYTES);
    let truncated = next_offset.is_some();
    if changes.is_empty() {
        text.push_str("\nThe working copy has no changes.");
    } else {
        text.push_str("\nWorking copy changes:");
        for change in &changes {
            text.push_str(&format!(
                "\n{} {}",
                change.kind.letter(),
                change.path
            ));
        }
    }

    let conflicts = crate::graph::conflict_paths(wc);
    if !conflicts.is_empty() {
        text.push_str(
            "\nUnresolved conflicts (some files have no markers; edit markers, \
             use vcs_restore to select a committed side, or vcs_resolve to \
             accept a markerless file's current contents):",
        );
        for path in &conflicts {
            text.push_str(&format!("\n{path}"));
        }
    }
    if let Some(first) = snapshot.too_large.first() {
        text.push_str(&format!(
            "\nLeft out of @ (new files over {} are not snapshotted):",
            HumanByteSize(first.max_size)
        ));
        for file in &snapshot.too_large {
            text.push_str(&format!(
                "\n{} ({})",
                file.path,
                HumanByteSize(file.size)
            ));
        }
    }
    Ok(Report {
        text,
        details: json!({
            "working_copy": wc_info,
            "parents": parent_infos,
            "changes": changes,
            "conflicts": conflicts,
            "too_large": snapshot.too_large,
            "diff": diff_text,
            "truncated": truncated,
        }),
    })
}

/// What `@` changes against its parents, after a snapshot.
pub(crate) fn changes(
    worker: &mut Worker,
) -> Result<Vec<ChangedPath>, VcsError> {
    let snapshot = session::snapshot(worker)?;
    let wc = &snapshot.wc;
    let parent_tree = block_on(wc.parent_tree(snapshot.repo.as_ref().index()))?;
    diff::changed_paths(&parent_tree, &wc.tree(), &EverythingMatcher)
}

pub(crate) fn diff(
    worker: &mut Worker,
    change: Option<ChangeRef>,
    paths: Option<NonEmptyVec<RepoPath>>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Report, VcsError> {
    let requested_paths = paths.is_some();
    let settings = worker.workspace()?.settings().clone();
    let snapshot = session::snapshot(worker)?;
    let repo = snapshot.repo.as_ref();
    let commit = match &change {
        Some(rev) => resolve(repo, rev)?,
        None => snapshot.wc.clone(),
    };
    let parent_tree = block_on(commit.parent_tree(repo.index()))?;
    let matcher = session::matcher(paths);
    let (full_text, files) = diff::unified(
        repo,
        &settings,
        &parent_tree,
        &commit.tree(),
        matcher.as_ref(),
    )?;
    let info =
        change_info(repo, &commit, snapshot.wc.id(), &snapshot.immutable)?;
    let requested_offset = offset.unwrap_or(0);
    let limit = limit
        .unwrap_or(diff::MAX_DIFF_BYTES)
        .clamp(1, diff::MAX_DIFF_BYTES);
    let start =
        full_text.floor_char_boundary(requested_offset.min(full_text.len()));
    let (diff, next_offset, total_bytes) =
        diff::cut_window(&full_text, start, limit);
    let end = start + diff.len();
    let truncated = next_offset.is_some();
    let text = if total_bytes == 0 {
        format!("No changes in {}.", log_line(&info))
    } else if diff.is_empty() {
        format!(
            "[Offset {start} is at or past the end of the diff ({total_bytes} bytes).]"
        )
    } else if let Some(next) = next_offset {
        let mut notice = format!(
            "\n[Diff truncated: showing bytes {start}..{end} of {total_bytes}. Pass offset: {next} to continue."
        );
        if start == 0 && (!requested_paths || files.len() > 1) {
            notice.push_str(" Or pass paths to narrow to specific files.");
        }
        notice.push(']');
        format!("{diff}{notice}")
    } else {
        diff.clone()
    };
    Ok(Report {
        text,
        details: json!({
            "change": info,
            "files": files,
            "diff": diff,
            "truncated": truncated,
            "offset": start,
            "next_offset": next_offset,
            "total_bytes": total_bytes,
        }),
    })
}

pub(crate) fn log(worker: &mut Worker, limit: u32) -> Result<Report, VcsError> {
    let limit = limit.clamp(1, MAX_LOG_LIMIT) as usize;
    let snapshot = session::snapshot(worker)?;
    let repo = snapshot.repo.as_ref();
    let expression = ResolvedRevsetExpression::commit(snapshot.wc.id().clone())
        .ancestors()
        .minus(&ResolvedRevsetExpression::root());
    let revset = expression.evaluate(repo)?;
    let ids: Vec<CommitId> =
        block_on(revset.stream().take(limit + 1).collect::<Vec<_>>())
            .into_iter()
            .collect::<Result<_, _>>()?;
    let more = ids.len() > limit;
    let mut rows = Vec::new();
    let mut infos = Vec::new();
    for id in ids.iter().take(limit) {
        let commit = repo.store().get_commit(id)?;
        let info =
            change_info(repo, &commit, snapshot.wc.id(), &snapshot.immutable)?;
        rows.push(log_line(&info));
        infos.push(info);
    }
    let mut text = if rows.is_empty() {
        "No changes yet.".to_owned()
    } else {
        rows.join("\n")
    };
    if more {
        text.push_str(&format!(
            "\n\n[Showing the newest {limit} changes. Use limit={} for more]",
            (limit * 2).min(MAX_LOG_LIMIT as usize)
        ));
    }
    Ok(Report {
        text,
        details: json!({ "changes": infos, "more": more }),
    })
}

pub(crate) fn show(
    worker: &mut Worker,
    change: ChangeRef,
) -> Result<Report, VcsError> {
    let settings = worker.workspace()?.settings().clone();
    let snapshot = session::snapshot(worker)?;
    let repo = snapshot.repo.as_ref();
    let commit = resolve(repo, &change)?;
    let info =
        change_info(repo, &commit, snapshot.wc.id(), &snapshot.immutable)?;
    let author = commit.author();
    let mut text = format!(
        "Change ID: {}\nCommit ID: {}\nAuthor: {} <{}>",
        info.change_id, info.commit_id, author.name, author.email
    );
    let mut parents = Vec::new();
    for parent in block_on(commit.parents())? {
        let parent =
            change_info(repo, &parent, snapshot.wc.id(), &snapshot.immutable)?;
        text.push_str(&format!("\nParent: {}", log_line(&parent)));
        parents.push(parent);
    }
    let flags: Vec<&str> = [
        (info.working_copy, "working copy (@)"),
        (info.empty, "empty"),
        (info.conflict, "conflict"),
        (info.immutable, "immutable"),
    ]
    .into_iter()
    .filter_map(|(on, flag)| on.then_some(flag))
    .collect();
    if !flags.is_empty() {
        text.push_str(&format!("\nFlags: {}", flags.join(", ")));
    }
    text.push_str("\n\n");
    if commit.description().trim().is_empty() {
        text.push_str("    (no description set)\n");
    } else {
        for line in commit.description().trim_end().lines() {
            text.push_str(&format!("    {line}\n"));
        }
    }
    let parent_tree = block_on(commit.parent_tree(repo.index()))?;
    let (diff_text, files) = diff::unified(
        repo,
        &settings,
        &parent_tree,
        &commit.tree(),
        &jj_lib::matchers::EverythingMatcher,
    )?;
    let (diff_text, next_offset, _) =
        diff::cut_window(&diff_text, 0, diff::MAX_DIFF_BYTES);
    let truncated = next_offset.is_some();
    if !diff_text.is_empty() {
        text.push('\n');
        text.push_str(&diff_text);
        if truncated {
            text.push_str(diff::CUT_NOTICE);
        }
    }
    Ok(Report {
        text: text.trim_end().to_owned(),
        details: json!({
            "change": info,
            "parents": parents,
            "author": { "name": author.name, "email": author.email },
            "files": files,
            "diff": diff_text,
            "truncated": truncated,
        }),
    })
}

/// A description as jj stores it: trailing whitespace trimmed, and one
/// final newline unless empty.
pub(crate) fn description(message: &str) -> String {
    let trimmed = message.trim_end();
    if trimmed.is_empty() {
        String::new()
    } else {
        format!("{trimmed}\n")
    }
}

pub(crate) fn describe(
    worker: &mut Worker,
    message: String,
) -> Result<Report, VcsError> {
    let (snapshot, ()) = session::mutate(worker, "describe", |tx, wc| {
        session::write_commit(tx, |repo| {
            repo.rewrite_commit(wc)
                .set_description(description(&message))
        })?;
        Ok(())
    })?;
    let (line, info) = wc_line(&snapshot)?;
    Ok(Report {
        text: format!("Described the working copy.\n{line}"),
        details: json!({ "working_copy": info }),
    })
}

/// Describes `@` as `message` and starts a new change on top. With
/// `paths`, only those go into the commit: `@` keeps its parent's
/// version of everything else, and the new change on top holds the rest
/// of the work, so the files on disk do not move.
pub(crate) fn commit(
    worker: &mut Worker,
    message: String,
    paths: Option<NonEmptyVec<RepoPath>>,
    head: Option<Head>,
) -> Result<(Report, Option<TurnCommit>), VcsError> {
    if message.trim().is_empty() {
        return Err(VcsError::EmptyDescription);
    }
    let raw_paths: Vec<String> = paths
        .as_ref()
        .map(|paths| paths.iter().map(|path| path.raw().to_owned()).collect())
        .unwrap_or_default();
    let matcher = paths.map(|paths| session::matcher(Some(paths)));
    let name = workspace_name(worker)?;
    let settings = worker.workspace()?.settings().clone();
    let (snapshot, (committed, left)) =
        session::mutate(worker, "commit", |tx, wc| {
            let Some(matcher) = &matcher else {
                let committed = session::write_commit(tx, |repo| {
                    repo.rewrite_commit(wc)
                        .set_description(description(&message))
                })?;
                block_on(tx.repo_mut().rebase_descendants())?;
                block_on(tx.repo_mut().check_out(name.clone(), &committed))?;
                if let Some(head) = &head {
                    heads::point(tx, head, &name, committed.id())?;
                }
                return Ok((committed, Vec::new()));
            };
            let parent = block_on(wc.parent_tree(tx.repo().index()))?;
            let all =
                diff::changed_paths(&parent, &wc.tree(), &EverythingMatcher)?;
            // The parent's tree, with the chosen paths as `@` has them.
            let chosen = block_on(restore_tree(
                &wc.tree(),
                &parent,
                "working copy".to_owned(),
                "parent".to_owned(),
                matcher.as_ref(),
            ))?;
            let picked =
                diff::changed_paths(&parent, &chosen, matcher.as_ref())?;
            if picked.is_empty() {
                let changed: Vec<&str> =
                    all.iter().map(|file| file.path.as_str()).collect();
                return Err(VcsError::NothingToCommit(
                    raw_paths.join(", "),
                    if changed.is_empty() {
                        "nothing".to_owned()
                    } else {
                        changed.join(", ")
                    },
                ));
            }
            let committed = session::write_commit(tx, |repo| {
                repo.rewrite_commit(wc)
                    .set_tree(chosen.clone())
                    .set_description(description(&message))
            })?;
            block_on(tx.repo_mut().rebase_descendants())?;
            // The rest of the work, on top: `@`'s files as they were.
            let rest = block_on(
                tx.repo_mut()
                    .new_commit(vec![committed.id().clone()], wc.tree())
                    .write(),
            )?;
            block_on(tx.repo_mut().edit(name.clone(), &rest))?;
            if let Some(head) = &head {
                heads::point(tx, head, &name, committed.id())?;
            }
            let left: Vec<String> = all
                .into_iter()
                .filter(|file| !picked.iter().any(|p| p.path == file.path))
                .map(|file| file.path)
                .collect();
            Ok((committed, left))
        })?;
    let repo = snapshot.repo.as_ref();
    let commit = repo.store().get_commit(committed.id())?;
    // What the card draws: the change on its parent with its diff, and
    // what stays in the new `@` on top of it.
    let parent = match block_on(commit.parents())?.first() {
        Some(parent) => Some(change_info(
            repo,
            parent,
            snapshot.wc.id(),
            &snapshot.immutable,
        )?),
        None => None,
    };
    let (diff_text, files) = diff::unified(
        repo,
        &settings,
        &block_on(commit.parent_tree(repo.index()))?,
        &commit.tree(),
        &EverythingMatcher,
    )?;
    let (diff_text, next_offset, _) =
        diff::cut_window(&diff_text, 0, diff::MAX_DIFF_BYTES);
    let truncated = next_offset.is_some();
    let (left_text, left_files) = diff::unified(
        repo,
        &settings,
        &commit.tree(),
        &snapshot.wc.tree(),
        &EverythingMatcher,
    )?;
    let (left_text, left_next_offset, _) =
        diff::cut_window(&left_text, 0, diff::MAX_DIFF_BYTES);
    let left_truncated = left_next_offset.is_some();
    let committed =
        change_info(repo, &commit, snapshot.wc.id(), &snapshot.immutable)?;
    let (line, info) = wc_line(&snapshot)?;
    let mut text = format!("Committed change {}", log_line(&committed));
    if !left.is_empty() {
        text.push_str(&format!(
            "\nLeft uncommitted in the working copy: {}",
            left.join(", ")
        ));
    }
    let turn_commit = (!files.is_empty()).then(|| TurnCommit {
        change_id: committed.change_id.clone(),
        paths: files.iter().map(|file| file.path.clone()).collect(),
    });
    Ok((
        Report {
            text: format!("{text}\n{line}"),
            details: json!({
                "committed": committed,
                "working_copy": info,
                "left": left,
                "parent": parent,
                "files": files,
                "diff": diff_text,
                "truncated": truncated,
                "left_files": left_files,
                "left_diff": left_text,
                "left_truncated": left_truncated,
            }),
        },
        turn_commit,
    ))
}

pub(crate) fn new(
    worker: &mut Worker,
    message: Option<String>,
) -> Result<Report, VcsError> {
    let name = workspace_name(worker)?;
    let (snapshot, ()) = session::mutate(worker, "new", |tx, wc| {
        let child = block_on(
            tx.repo_mut()
                .new_commit(vec![wc.id().clone()], wc.tree())
                .set_description(description(message.as_deref().unwrap_or("")))
                .write(),
        )?;
        block_on(tx.repo_mut().edit(name, &child))?;
        Ok(())
    })?;
    let (line, info) = wc_line(&snapshot)?;
    Ok(Report {
        text: format!("Started a new change.\n{line}"),
        details: json!({ "working_copy": info }),
    })
}

/// What the host's checkpoint operations are described as, after
/// `heiko: `: a turn's snapshot, and a run's last commit. They carry
/// no [`TOOL_ATTRIBUTE`], so `vcs_undo` treats them as someone else's.
pub(crate) const CHECKPOINT: &str = "checkpoint";

/// A change the host committed for the run: the one holding the files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct Committed {
    pub commit_id: String,
    pub change_id: String,
    /// `@` held changes, so a new commit was made for them.
    pub changed: bool,
    /// The paths the commit added, changed or removed.
    pub paths: Vec<String>,
}

/// Commits whatever `@` holds (described as `message` unless the model
/// described it), starts an empty working copy on top, and points
/// `head` at the run's newest commit. With nothing in `@`, the commit
/// is `@`'s parent, and only the head may move. For a run's last
/// commit, and for tests.
pub(crate) fn commit_all(
    worker: &mut Worker,
    message: String,
    head: &Head,
) -> Result<Committed, VcsError> {
    let name = workspace_name(worker)?;
    let record = crate::land::MovedOnto::load(worker)?;
    let revsets = worker.revsets()?;
    let (_, committed) = session::mutate_host(worker, CHECKPOINT, |tx, wc| {
        let (wc, onto) = crate::land::follow_head(
            tx,
            wc,
            &name,
            head,
            record.last(),
            &revsets,
        )?;
        // Before the operation stands: see `MovedOnto::save`.
        record.save(onto.as_ref())?;
        let wc = &wc;
        let parent_tree = block_on(wc.parent_tree(tx.repo().index()))?;
        // Changed paths, not jj's emptiness, which compares trees as
        // written: `@` can hold its parent's conflict in another form,
        // as a restore from it writes, and change no file.
        let paths: Vec<String> = diff::changed_paths(
            &parent_tree,
            &wc.tree(),
            &jj_lib::matchers::EverythingMatcher,
        )?
        .into_iter()
        .map(|change| change.path)
        .collect();
        let committed = if paths.is_empty() {
            let parent = wc.parent_ids().first().ok_or(VcsError::NoParent)?;
            let parent = tx.repo().store().get_commit(parent)?;
            Committed {
                commit_id: parent.id().hex(),
                change_id: parent.change_id().reverse_hex(),
                changed: false,
                paths: Vec::new(),
            }
        } else {
            let text = if wc.description().trim().is_empty() {
                description(&message)
            } else {
                wc.description().to_owned()
            };
            let committed = session::write_commit(tx, |repo| {
                repo.rewrite_commit(wc).set_description(text.clone())
            })?;
            block_on(tx.repo_mut().rebase_descendants())?;
            block_on(tx.repo_mut().check_out(name.clone(), &committed))?;
            Committed {
                commit_id: committed.id().hex(),
                change_id: committed.change_id().reverse_hex(),
                changed: true,
                paths,
            }
        };
        point_head(tx, head, &name, &committed.commit_id, !committed.changed)?;
        Ok(committed)
    })?;
    Ok(committed)
}

/// Points `head` at `commit` (hex), the newest commit of the run in
/// workspace `name`, if it points elsewhere. `quiet` marks an operation
/// that does nothing else, for undo to pass over.
fn point_head(
    tx: &mut Transaction,
    head: &Head,
    name: &WorkspaceName,
    commit: &str,
    quiet: bool,
) -> Result<(), VcsError> {
    let commit = CommitId::try_from_hex(commit).ok_or(VcsError::NotHex)?;
    if heads::point(tx, head, name, &commit)? && quiet {
        tx.set_attribute(HEAD_ATTRIBUTE.to_owned(), head.to_string());
    }
    Ok(())
}

/// Where a turn left the code: a snapshot of `@`, which the model's
/// commits stack under (ADR 0014).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct TurnSnapshot {
    /// The snapshot: `@` as the turn left it. Later snapshots rewrite
    /// `@` under the same change id, so this commit is found by its id.
    pub commit_id: String,
    pub change_id: String,
    /// The run's newest commit, under `@`, which its head names.
    pub head: String,
    /// The paths the turn added, changed or removed.
    pub paths: Vec<String>,
}

/// Ends a turn: snapshots `@` without committing it, and points
/// `head` at the run's newest commit. `since` is the turn before's
/// snapshot, to tell what this turn changed; without it, `@`'s own
/// changes count.
pub(crate) fn end_turn(
    worker: &mut Worker,
    run_head: &Head,
    since: Option<&str>,
) -> Result<TurnSnapshot, VcsError> {
    let name = workspace_name(worker)?;
    let record = crate::land::MovedOnto::load(worker)?;
    let revsets = worker.revsets()?;
    let (_, turn) = session::mutate_host(worker, CHECKPOINT, |tx, snapped| {
        let (wc, onto) = crate::land::follow_head(
            tx,
            snapped,
            &name,
            run_head,
            record.last(),
            &revsets,
        )?;
        // Before the operation stands: see `MovedOnto::save`.
        record.save(onto.as_ref())?;
        let wc = &wc;
        let head = wc.parent_ids().first().ok_or(VcsError::NoParent)?.clone();
        let before = match since.and_then(CommitId::try_from_hex) {
            Some(id) => {
                let mut moves =
                    moved_since(tx.base_repo().operation(), &name, &id)?;
                // This operation's own step after an update.
                if wc.id() != snapped.id() {
                    moves.push((snapped.id().clone(), wc.id().clone()));
                }
                replay(
                    tx.repo(),
                    tx.repo().store().get_commit(&id)?.tree(),
                    &moves,
                )?
            }
            None => block_on(wc.parent_tree(tx.repo().index()))?,
        };
        let paths =
            diff::changed_paths(&before, &wc.tree(), &EverythingMatcher)?
                .into_iter()
                .map(|change| change.path)
                .collect();
        point_head(tx, run_head, &name, &head.hex(), true)?;
        Ok(TurnSnapshot {
            commit_id: wc.id().hex(),
            change_id: wc.change_id().reverse_hex(),
            head: head.hex(),
            paths,
        })
    })?;
    Ok(turn)
}

/// How this workspace's run moved under it since the turn whose
/// snapshot is `since`, oldest first: for each landing (`land`) and
/// catch-up (`move_onto`, or a step after an update) since, in any
/// workspace, the run's newest commit before and after it, when it
/// changed. A turn's paths count from `since` with these moves replayed
/// on it ([`replay`]), so what they brought is not the turn's, and
/// nothing else the run's commits went through is followed: an undo or a
/// commit of the run's own is the turn's. The walk back stops where
/// `since` was this workspace's working copy, or where the workspace did
/// not exist yet.
fn moved_since(
    head: &Operation,
    name: &WorkspaceName,
    since: &CommitId,
) -> Result<Vec<(CommitId, CommitId)>, VcsError> {
    let mut moves = Vec::new();
    let mut op = head.clone();
    loop {
        let view = block_on(op.view())?;
        let after = match view.get_wc_commit_id(name) {
            None => break,
            Some(wc) if wc == since => break,
            Some(wc) => wc.clone(),
        };
        // Concurrent operations merge into one: follow the first.
        let Some(parent) = block_on(op.parents())?.into_iter().next() else {
            break;
        };
        let attributes = &op.metadata().attributes;
        if attributes.contains_key(LANDED_ATTRIBUTE)
            || attributes.contains_key(CAUGHT_UP_ATTRIBUTE)
        {
            let before =
                block_on(parent.view())?.get_wc_commit_id(name).cloned();
            if let Some(before) = before {
                moves.push((before, after));
            }
        }
        op = parent;
    }
    moves.reverse();
    Ok(moves)
}

/// `base` with each move's change applied on top, oldest first: the
/// run's newest commit (the working copy's parent) after it, against the
/// one before. `moves` name working-copy commits.
fn replay(
    repo: &dyn Repo,
    mut base: jj_lib::merged_tree::MergedTree,
    moves: &[(CommitId, CommitId)],
) -> Result<jj_lib::merged_tree::MergedTree, VcsError> {
    for (before, after) in moves {
        let head = |id: &CommitId| -> Result<Option<CommitId>, VcsError> {
            let commit = repo.store().get_commit(id)?;
            Ok(commit.parent_ids().first().cloned())
        };
        let (Some(from), Some(to)) = (head(before)?, head(after)?) else {
            continue;
        };
        if from == to {
            continue;
        }
        let from = repo.store().get_commit(&from)?.tree();
        let to = repo.store().get_commit(&to)?.tree();
        base = block_on(jj_lib::merged_tree::MergedTree::merge(
            jj_lib::merge::Merge::from_vec(vec![
                (base, "the turn before".to_owned()),
                (from, "the run's head before".to_owned()),
                (to, "the run's head after".to_owned()),
            ]),
        ))?;
    }
    Ok(base)
}

/// What `@` holds, after a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkingCopy {
    /// The paths `@` changes against its parent: none when all the work
    /// is committed.
    pub paths: Vec<String>,
    /// New files omitted by jj-lib's snapshot size limit. They must not
    /// disappear when a child workspace is removed.
    pub too_large: Vec<crate::TooLarge>,
    /// `@`'s parent, the run's newest commit, in hex.
    pub head: String,
}

impl WorkingCopy {
    pub fn is_committed(&self) -> bool {
        self.paths.is_empty() && self.too_large.is_empty()
    }
}

/// The paths `@` holds in conflict, after a snapshot, in path order:
/// what `vcs_status` lists as unresolved.
pub(crate) fn conflicts(worker: &mut Worker) -> Result<Vec<String>, VcsError> {
    let snapshot = session::snapshot(worker)?;
    Ok(crate::graph::conflict_paths(&snapshot.wc))
}

pub(crate) fn working_copy(
    worker: &mut Worker,
) -> Result<WorkingCopy, VcsError> {
    let snapshot = session::snapshot(worker)?;
    let wc = &snapshot.wc;
    let head = wc.parent_ids().first().ok_or(VcsError::NoParent)?.hex();
    let parent_tree = block_on(wc.parent_tree(snapshot.repo.as_ref().index()))?;
    let paths =
        diff::changed_paths(&parent_tree, &wc.tree(), &EverythingMatcher)?
            .into_iter()
            .map(|change| change.path)
            .collect();
    Ok(WorkingCopy {
        paths,
        too_large: snapshot.too_large,
        head,
    })
}

pub(crate) fn restore(
    worker: &mut Worker,
    paths: NonEmptyVec<RepoPath>,
    from: Option<ChangeRef>,
) -> Result<Report, VcsError> {
    let matcher = session::matcher(Some(paths));
    let (snapshot, restored) = session::mutate(worker, "restore", |tx, wc| {
        let source = match &from {
            Some(rev) => resolve(tx.repo(), rev)?.tree(),
            None => block_on(wc.parent_tree(tx.repo().index()))?,
        };
        let new_tree = block_on(restore_tree(
            &source,
            &wc.tree(),
            "source".to_owned(),
            "working copy".to_owned(),
            matcher.as_ref(),
        ))?;
        let restored =
            diff::changed_paths(&wc.tree(), &new_tree, matcher.as_ref())?;
        if !restored.is_empty() {
            session::write_commit(tx, |repo| {
                repo.rewrite_commit(wc).set_tree(new_tree.clone())
            })?;
        }
        Ok(restored)
    })?;
    let (line, info) = wc_line(&snapshot)?;
    let mut text = if restored.is_empty() {
        "Nothing to restore: those paths already match.".to_owned()
    } else {
        let mut text = "Restored:".to_owned();
        for ChangedPath { path, .. } in &restored {
            text.push_str(&format!("\n{path}"));
        }
        text
    };
    text.push('\n');
    text.push_str(&line);
    Ok(Report {
        text,
        details: json!({ "restored": restored, "working_copy": info }),
    })
}

/// Explicitly accept jj-lib's clean materialization of selected conflicts.
/// Marked or non-file conflicts require an edit or a committed-side restore.
/// The native builder writes only after every selected conflict validates.
pub(crate) fn resolve_conflicts(
    worker: &mut Worker,
    paths: NonEmptyVec<RepoPath>,
) -> Result<Report, VcsError> {
    let matcher = session::matcher(Some(paths));
    let (snapshot, resolved) = session::mutate(worker, "resolve", |tx, wc| {
        let tree = wc.tree();
        let mut builder = MergedTreeBuilder::new(tree.clone());
        let mut resolved = Vec::new();
        let conflicted: Vec<_> =
            block_on(tree.conflicts_matching(matcher.as_ref()).collect());
        for (path, value) in conflicted {
            let value = value?;
            let file =
                block_on(conflicts::try_materialize_file_conflict_value(
                    tree.store(),
                    &path,
                    &value,
                    tree.labels(),
                ))?
                .ok_or_else(|| {
                    VcsError::NeedsConflictEdit(
                        path.as_internal_file_string().to_owned(),
                    )
                })?;
            let MergeResult::Resolved(content) = files::merge_hunks(
                &file.contents,
                tree.store().merge_options(),
            ) else {
                return Err(VcsError::NeedsConflictEdit(
                    path.as_internal_file_string().to_owned(),
                ));
            };
            let id = block_on(
                tree.store().write_file(&path, &mut content.as_slice()),
            )?;
            builder.set_or_remove(
                path.clone(),
                Some(TreeValue::File {
                    id,
                    // The same native executable choice and copy metadata used
                    // to materialize this file in jj's working copy.
                    executable: file.executable.unwrap_or(false),
                    copy_id: file.copy_id.unwrap_or_else(CopyId::placeholder),
                }),
            );
            resolved.push(path.as_internal_file_string().to_owned());
        }
        if !resolved.is_empty() {
            let new_tree = block_on(builder.write_tree())?;
            session::write_commit(tx, |repo| {
                repo.rewrite_commit(wc).set_tree(new_tree.clone())
            })?;
        }
        Ok(resolved)
    })?;
    let (line, info) = wc_line(&snapshot)?;
    let text = if resolved.is_empty() {
        format!("No unresolved conflicts in those paths.\n{line}")
    } else {
        format!(
            "Accepted markerless file contents:\n{}\n{line}",
            resolved.join("\n")
        )
    };
    Ok(Report {
        text,
        details: json!({ "resolved": resolved, "working_copy": info }),
    })
}

pub(crate) fn undo(worker: &mut Worker) -> Result<Report, VcsError> {
    let name = workspace_name(worker)?;
    let (snapshot, undone) = session::mutate(worker, "undo", |tx, wc| {
        let base = tx.base_repo().clone();
        let target = undoable(base.operation(), &name)?;
        let parents = block_on(target.parents())?;
        let [parent] = parents.as_slice() else {
            return Err(VcsError::UndoMerge);
        };
        let bad = block_on(base.loader().load_at(&target))?;
        let good = block_on(base.loader().load_at(parent))?;
        block_on(tx.repo_mut().merge(&bad, &good))?;
        keep_git_record(tx);
        carry_edits(tx, &name, &bad, &good, wc)?;
        tx.set_attribute(UNDO_ATTRIBUTE.to_owned(), target.id().hex());
        Ok(target)
    })?;
    let metadata = undone.metadata();
    let tool = metadata
        .attributes
        .get(TOOL_ATTRIBUTE)
        .cloned()
        .unwrap_or_default();
    let mut id = undone.id().hex();
    id.truncate(session::SHORT_ID);
    let (line, info) = wc_line(&snapshot)?;
    Ok(Report {
        text: format!("Undid operation {id} (vcs_{tool}).\n{line}"),
        details: json!({
            "operation": undone.id().hex(),
            "tool": tool,
            "working_copy": info,
        }),
    })
}

/// Keeps the view's record of the Git store's refs and `HEAD` as they
/// are, as `jj op revert` does: the merge would take them back with the
/// rest of the operation, though Git's refs did not move.
///
/// That record is what the next export compares the bookmarks with, so
/// a bookmark the undone operation moved and the record moved back
/// would match it, and Git's branch would stay where the operation left
/// it. The next import, from a `CheckoutRepo::update`, would then take
/// that branch for a move made in Git and bring the undone commit back:
/// a run's bookmark, which a `vcs_describe` moved, came back on the
/// described commit as a divergent twin of `@`.
fn keep_git_record(tx: &mut Transaction) {
    let current = tx.base_repo().view().store_view();
    let mut view = tx.repo().view().store_view().clone();
    view.git_refs.clone_from(&current.git_refs);
    view.git_heads.clone_from(&current.git_heads);
    tx.repo_mut().set_view(view);
}

/// Puts `@` back where the undone operation found it, with the file
/// edits made since carried over.
///
/// The merge alone does this when nothing was edited since. When files
/// were, a snapshot rewrote `@` after the operation, so both sides of
/// the merge moved `@`, and jj keeps the current one: the operation
/// would stay done (a `vcs_new` kept, a description kept, the original
/// commit back as a divergent twin). Instead, `@` becomes the commit
/// the operation started from, with each path edited since as it is
/// now, and the edited commit counts as rewritten into it.
///
/// Rewritten, not abandoned: what moved with `@` since the operation
/// moves with it again. A run's bookmark that the undone `vcs_describe`
/// moved with `@`, and a snapshot since moved on to the edited commit,
/// comes back to `@` on both sides of the merge. Abandoned, the edited
/// commit sent it to `@`'s parent instead: a conflicted bookmark, which
/// the export leaves out of Git, so Git's branch stayed on the edited
/// commit and the next update's import brought it back as a divergent
/// twin of `@`.
fn carry_edits(
    tx: &mut Transaction,
    name: &WorkspaceName,
    bad: &ReadonlyRepo,
    good: &ReadonlyRepo,
    current: &Commit,
) -> Result<(), VcsError> {
    let (Some(bad_id), Some(good_id)) = (
        bad.view().get_wc_commit_id(name).cloned(),
        good.view().get_wc_commit_id(name).cloned(),
    ) else {
        return Ok(());
    };
    if current.id() == &bad_id || bad_id == good_id {
        return Ok(());
    }
    let store = tx.repo().store().clone();
    let bad_wc = store.get_commit(&bad_id)?;
    let good_wc = store.get_commit(&good_id)?;
    let edited: Vec<RepoPathBuf> = block_on(async {
        let mut stream =
            bad_wc.tree().diff(&current.tree(), &EverythingMatcher);
        let mut paths = Vec::new();
        while let Some(entry) = stream.next().await {
            let values = entry.values?;
            // A snapshot since can write an untouched conflict in
            // another form; it was not edited.
            if !diff::tree_values_match(&values.before, &values.after) {
                paths.push(entry.path);
            }
        }
        Ok::<_, VcsError>(paths)
    })?;
    let tree = block_on(restore_tree(
        &current.tree(),
        &good_wc.tree(),
        "edits since".to_owned(),
        "before the operation".to_owned(),
        &FilesMatcher::new(&edited),
    ))?;
    let restored = session::write_commit(tx, |repo| {
        let mut builder = repo.rewrite_commit(&good_wc).set_tree(tree.clone());
        if current.id() != &good_id {
            let mut predecessors = builder.predecessors().to_vec();
            predecessors.push(current.id().clone());
            builder = builder.set_predecessors(predecessors);
        }
        builder
    })?;
    tx.repo_mut()
        .set_wc_commit(name.to_owned(), restored.id().clone())?;
    if current.id() != &good_id {
        tx.repo_mut()
            .set_rewritten_commit(current.id().clone(), restored.id().clone());
    }
    Ok(())
}

/// The `heiko.vcs.tool` values of the model's write tools: the
/// operations `vcs_undo` may undo.
const UNDOABLE: [&str; 6] =
    ["describe", "commit", "new", "restore", "resolve", "undo"];

/// The newest operation `vcs_undo` may undo: made by these tools in
/// this workspace, skipping snapshots and operations already undone.
fn undoable(
    head: &Operation,
    name: &WorkspaceName,
) -> Result<Operation, VcsError> {
    let mut undone: HashSet<OperationId> = HashSet::new();
    let mut op = head.clone();
    loop {
        let parents = block_on(op.parents())?;
        let [parent] = parents.as_slice() else {
            if parents.is_empty() {
                return Err(VcsError::NothingToUndo);
            }
            return Err(VcsError::ConcurrentOperations);
        };
        let metadata = op.metadata();
        if undone.remove(op.id())
            || metadata.is_snapshot
            || metadata.attributes.contains_key(HEAD_ATTRIBUTE)
        {
            op = parent.clone();
            continue;
        }
        // Only the model's own tools: what the host writes in this
        // workspace (a turn's checkpoint, a catch-up with trunk, a
        // landing) is the host's, and undoing it would move commits the
        // host links to, or that other runs stand on.
        let ours = metadata.workspace_name.as_deref() == Some(name)
            && metadata
                .attributes
                .get(TOOL_ATTRIBUTE)
                .is_some_and(|tool| UNDOABLE.contains(&tool.as_str()));
        if !ours {
            return Err(VcsError::NotOurs(metadata.description.clone()));
        }
        if let Some(target) = metadata.attributes.get(UNDO_ATTRIBUTE) {
            let target = OperationId::try_from_hex(target)
                .ok_or(VcsError::BadUndoRecord)?;
            undone.insert(target);
            op = parent.clone();
            continue;
        }
        return Ok(op);
    }
}

/// Maximum entries returned by [`tree_list_files`].
pub const MAX_TREE_LIST_FILES: usize = 500;
/// Maximum UTF-8 bytes returned per [`tree_read_file`] slice.
pub const MAX_TREE_READ_BYTES: usize = 64 * 1024;
/// Maximum raw bytes read from a single object before refusing to slice.
const MAX_TREE_RAW_BYTES: usize = 4 * 1024 * 1024;

/// Lists tracked repository files at `rev` (or `@` when `None`) directly from
/// jj's `MergedTree` without checking out a workspace.
pub(crate) fn tree_list_files(
    worker: &mut Worker,
    prefix: Option<&str>,
    rev: Option<&str>,
    limit: usize,
) -> Result<RepoFileList, String> {
    let snapshot = session::snapshot(worker).map_err(|e| e.to_string())?;
    let repo = snapshot.repo.as_ref();
    let commit = match rev {
        Some(rev) => {
            let change = ChangeRef::parse(rev).map_err(|e| e.to_string())?;
            resolve(repo, &change).map_err(|e| e.to_string())?
        }
        None => snapshot.wc.clone(),
    };
    let normalized_prefix = prefix
        .map(|p| p.trim().trim_start_matches("./").trim_start_matches('/'))
        .filter(|p| !p.is_empty());
    let cap = limit.clamp(1, MAX_TREE_LIST_FILES);
    let tree = commit.tree();
    let (files, truncated) = block_on(async {
        let mut files = Vec::new();
        let mut truncated = false;
        let mut stream = tree.entries();
        while let Some((path, value)) = stream.next().await {
            value.map_err(|err| err.to_string())?;
            let rel = path.as_internal_file_string();
            if let Some(pref) = normalized_prefix
                && !rel.starts_with(pref)
            {
                continue;
            }
            if files.len() >= cap {
                truncated = true;
                break;
            }
            files.push(rel.to_owned());
        }
        Ok::<_, String>((files, truncated))
    })?;
    Ok(RepoFileList {
        rev: commit.change_id().reverse_hex(),
        files,
        truncated,
    })
}

/// Reads a UTF-8 line slice of `path` at `rev` (or `@` when `None`) directly
/// from jj's object store without checking out a workspace.
pub(crate) fn tree_read_file(
    worker: &mut Worker,
    path: &str,
    start_line: Option<usize>,
    end_line: Option<usize>,
    rev: Option<&str>,
) -> Result<RepoFileSlice, String> {
    use futures_util::AsyncReadExt as _;

    let snapshot = session::snapshot(worker).map_err(|e| e.to_string())?;
    let repo = snapshot.repo.as_ref();
    let commit = match rev {
        Some(rev) => {
            let change = ChangeRef::parse(rev).map_err(|e| e.to_string())?;
            resolve(repo, &change).map_err(|e| e.to_string())?
        }
        None => snapshot.wc.clone(),
    };
    let resolved_rev = commit.change_id().reverse_hex();
    if path.is_empty() {
        return Err("path must not be empty".into());
    }
    let repo_path = RepoPathBuf::from_relative_path(path)
        .map_err(|e| format!("invalid path `{path}`: {e}"))?;
    let value = block_on(commit.tree().path_value(&repo_path))
        .map_err(|e| e.to_string())?;
    let file_id = match value.as_resolved() {
        Some(Some(TreeValue::File { id, .. })) => id.clone(),
        Some(None) => {
            return Err(format!(
                "file not found at rev {resolved_rev}: {path}"
            ));
        }
        None => {
            return Err(format!(
                "file has unresolved conflicts at rev {resolved_rev}: {path}"
            ));
        }
        Some(Some(_)) => {
            return Err(format!("path is not a regular file: {path}"));
        }
    };
    let bytes = block_on(async {
        let reader = repo
            .store()
            .read_file(&repo_path, &file_id)
            .await
            .map_err(|e| e.to_string())?;
        let mut bytes = Vec::new();
        reader
            .take(MAX_TREE_RAW_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| format!("read `{path}`: {e}"))?;
        Ok::<_, String>(bytes)
    })?;
    file_slice(resolved_rev, path, start_line, end_line, &bytes)
}

/// A slice never splits a UTF-8 character or silently substitutes another
/// line. An oversized first line returns its bounded prefix.
fn file_slice(
    rev: String,
    path: &str,
    start: Option<usize>,
    end: Option<usize>,
    bytes: &[u8],
) -> Result<RepoFileSlice, String> {
    if bytes.len() > MAX_TREE_RAW_BYTES {
        return Err(format!(
            "file `{path}` exceeds {MAX_TREE_RAW_BYTES}-byte read limit"
        ));
    }
    if bytes.contains(&0) {
        return Err(format!(
            "binary file cannot be read as UTF-8 text: {path}"
        ));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| format!("file is not UTF-8 text: {path}"))?;
    let total_lines = text.lines().count();
    let start = start.unwrap_or(1);
    let end = end.unwrap_or(usize::MAX);
    if start == 0 || end < start || start > total_lines.max(1) {
        return Err(format!(
            "invalid line range for {path} ({total_lines} lines)"
        ));
    }
    let mut content = String::new();
    let mut end_line = 0;
    let mut truncated = start > 1;
    for (index, line) in text.lines().take(end).enumerate().skip(start - 1) {
        let separator = index > start - 1;
        if content.len() + usize::from(separator) + line.len()
            > MAX_TREE_READ_BYTES
        {
            if !separator {
                content.push_str(
                    &line[..line.floor_char_boundary(MAX_TREE_READ_BYTES)],
                );
                end_line = start;
            }
            truncated = true;
            break;
        }
        if separator {
            content.push('\n');
        }
        content.push_str(line);
        end_line = index + 1;
    }
    Ok(RepoFileSlice {
        rev,
        path: path.to_owned(),
        content,
        start_line: start.min(total_lines),
        end_line,
        total_lines,
        truncated: truncated || end_line < total_lines,
    })
}

#[cfg(test)]
mod tests {
    use heiko_testing::block_on_io;

    use crate::{Identity, Vcs, ops};

    #[test]
    fn vcs_diff_pages_through_60k_single_line_file_and_tailors_notice() {
        let dir = tempfile::tempdir().unwrap();
        block_on_io(async {
            let vcs = Vcs::init(dir.path(), Identity::default()).await.unwrap();
            let payload = format!(
                "{{\"data\":\"{}\"}}\nSECOND_LINE_MARKER\n",
                "x".repeat(60_000)
            );
            std::fs::write(dir.path().join("big.json"), &payload).unwrap();

            // Page 1 with explicit single path: must show content beyond the
            // ~100-byte headers and must not tell the caller to pass `paths`.
            let big = crate::NonEmptyVec::new(vec![
                crate::RepoPath::try_from_input(dir.path(), "big.json")
                    .unwrap(),
            ]);
            let first = vcs
                .call({
                    let big = big.clone();
                    move |w| ops::diff(w, None, big, None, None)
                })
                .await
                .unwrap();
            assert_eq!(first.details["truncated"].as_bool(), Some(true));
            assert_eq!(first.details["offset"].as_u64(), Some(0));
            let total = first.details["total_bytes"].as_u64().unwrap() as usize;
            assert!(total > 60_000);
            let first_diff = first.details["diff"].as_str().unwrap();
            assert!(
                first_diff.len() > 10_000,
                "first page must make content progress past headers, got {} bytes",
                first_diff.len()
            );
            assert!(
                first.text.contains("Pass offset:"),
                "notice must tell caller how to continue: {}",
                first.text
            );
            assert!(
                !first.text.contains("pass paths"),
                "notice must not suggest paths when a single path was already given: {}",
                first.text
            );

            // Page to completion and verify full reconstruction including the
            // second line after the 60k-char line.
            let mut rebuilt = first_diff.to_owned();
            let mut next = first.details["next_offset"].as_u64();
            while let Some(offset) = next {
                let page_paths = big.clone();
                let page = vcs
                    .call(move |w| {
                        ops::diff(
                            w,
                            None,
                            page_paths,
                            Some(offset as usize),
                            None,
                        )
                    })
                    .await
                    .unwrap();
                rebuilt.push_str(page.details["diff"].as_str().unwrap());
                next = page.details["next_offset"].as_u64();
            }
            assert_eq!(rebuilt.len(), total);
            assert!(rebuilt.contains(&"x".repeat(60_000)));
            assert!(rebuilt.contains("+SECOND_LINE_MARKER\n"));

            // With no `paths` filter at offset 0, the notice may suggest `paths`.
            let unfiltered = vcs
                .call(|w| ops::diff(w, None, None, None, None))
                .await
                .unwrap();
            assert!(
                unfiltered
                    .text
                    .contains("Or pass paths to narrow to specific files."),
                "unfiltered diff at offset 0 should mention paths: {}",
                unfiltered.text
            );
        });
    }

    #[test]
    fn tree_list_and_read_work_at_wc_and_explicit_rev_and_reject_binary() {
        heiko_testing::block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let vcs = Vcs::init(dir.path(), Identity::default()).await.unwrap();

            std::fs::create_dir_all(dir.path().join("src")).unwrap();
            std::fs::write(
                dir.path().join("src/a.txt"),
                "line1\nline2\nline3\nline4\n",
            )
            .unwrap();
            std::fs::write(dir.path().join("bin.dat"), b"\x00\x01\x02binary")
                .unwrap();

            let (committed, _) = vcs
                .call(|w| ops::commit(w, "feat: add files".into(), None, None))
                .await
                .unwrap();
            let first_rev = committed.details["committed"]["change_id"]
                .as_str()
                .unwrap()
                .to_owned();

            // Mutate working copy after commit so @ differs from first_rev.
            std::fs::write(dir.path().join("src/a.txt"), "updated\n").unwrap();

            let listed = vcs
                .call(|w| Ok(ops::tree_list_files(w, Some("src/"), None, 50)))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(listed.files, vec!["src/a.txt"]);
            assert!(!listed.truncated);

            let at_wc = vcs
                .call(|w| {
                    Ok(ops::tree_read_file(w, "src/a.txt", None, None, None))
                })
                .await
                .unwrap()
                .unwrap();
            assert_eq!(at_wc.content, "updated");
            assert_eq!(at_wc.total_lines, 1);

            let rev_clone = first_rev.clone();
            let at_rev = vcs
                .call(move |w| {
                    Ok(ops::tree_read_file(
                        w,
                        "src/a.txt",
                        Some(2),
                        Some(3),
                        Some(&rev_clone),
                    ))
                })
                .await
                .unwrap()
                .unwrap();
            assert_eq!(at_rev.rev, first_rev);
            assert_eq!(at_rev.content, "line2\nline3");
            assert_eq!(at_rev.start_line, 2);
            assert_eq!(at_rev.end_line, 3);
            assert_eq!(at_rev.total_lines, 4);
            assert!(at_rev.truncated);

            let bin_err = vcs
                .call(|w| {
                    Ok(ops::tree_read_file(w, "bin.dat", None, None, None))
                })
                .await
                .unwrap()
                .expect_err("binary files must be rejected");
            assert!(bin_err.contains("binary"), "{bin_err}");
        });
    }

    #[test]
    fn tree_slices_preserve_blank_lines_and_refuse_invalid_input() {
        let read = |bytes: &[u8], start, end| {
            ops::file_slice("r".into(), "file", start, end, bytes)
        };
        let slice = read(b"\n\nabc\n", None, None).unwrap();
        assert_eq!(slice.content, "\n\nabc");
        assert_eq!((slice.start_line, slice.end_line), (1, 3));
        assert!(!slice.truncated);
        let empty = read(b"", None, None).unwrap();
        assert_eq!((empty.start_line, empty.end_line), (0, 0));
        assert!(!empty.truncated);
        assert!(read(b"abc", Some(0), None).is_err());
        assert!(read(b"abc", Some(2), None).is_err());
        assert!(read(b"a\nb", Some(2), Some(1)).is_err());
        assert!(read(b"\xff", None, None).is_err());
        let mut binary = vec![b'x'; 8192];
        binary.push(0);
        assert!(read(&binary, None, None).is_err());
    }

    #[test]
    fn tree_slices_bound_the_first_line_and_count_empty_lines() {
        let limit = ops::MAX_TREE_READ_BYTES;
        let read = |text: &str| {
            ops::file_slice("r".into(), "file", None, None, text.as_bytes())
                .unwrap()
        };
        let exact = read(&"x".repeat(limit));
        assert!(!exact.truncated);
        let prefix = "x".repeat(limit - 1);
        let long = read(&format!("{prefix}€"));
        assert_eq!(long.content, prefix);
        assert_eq!(long.end_line, 1);
        assert!(long.truncated);
        let blank = read(&"\n".repeat(limit + 2));
        assert_eq!(blank.content.len(), limit);
        assert_eq!(blank.end_line, limit + 1);
        assert!(blank.truncated);
    }
}
