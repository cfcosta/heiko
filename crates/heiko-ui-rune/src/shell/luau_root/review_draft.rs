//! Bounded host projection and native scoped draft editor mounts for pull
//! request writing and per-repository draft editing (issue #357).

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::{
    binding::MountId,
    review_draft::{
        Action,
        Binding,
        MAX_REPOS,
        RepoDraft,
        View,
        WriteState,
        body_slot_name,
        title_slot_name,
    },
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_state::{
    pull_request::{PrState, PullRequest, Revisions},
    route::Route,
    ship::{Pending, ShipIntent, Stage},
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, TextEdit, edit_access, text_input};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum DraftFieldKind {
    Title,
    Body,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MountedField {
    run: RunId,
    repo: String,
    field: DraftFieldKind,
}

/// Stable native mount table for per-repository PR title and body editors so
/// focus, IME state, and in-progress edits survive resize and repo reordering.
#[derive(Default)]
pub(super) struct DraftMounts {
    by_slot: BTreeMap<String, MountId>,
    by_mount: BTreeMap<MountId, MountedField>,
}

impl DraftMounts {
    pub(super) fn slot_mount(
        &mut self,
        slot: &str,
        run: &RunId,
        repo: &str,
        field: DraftFieldKind,
    ) -> MountId {
        if let Some(&existing) = self.by_slot.get(slot) {
            return existing;
        }
        let id = MountId::allocate().expect("review draft field mount");
        self.by_slot.insert(slot.to_owned(), id);
        self.by_mount.insert(
            id,
            MountedField {
                run: run.clone(),
                repo: repo.to_owned(),
                field,
            },
        );
        id
    }

    pub(super) fn draw_mount(
        &self,
        mount: MountId,
        draft: &ReviewDraft,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        let mounted = self.by_mount.get(&mount)?;
        if mounted.run != draft.run_id {
            return None;
        }
        let repo = draft
            .view
            .repos
            .iter()
            .find(|entry| entry.repo == mounted.repo && entry.editable)?;
        Some(draw_draft_field(
            state,
            &draft.run_id,
            &repo.repo,
            mounted.field,
            theme,
        ))
    }
}

#[derive(PartialEq)]
pub(super) struct ReviewDraft {
    pub(super) run_id: RunId,
    pub(super) view: View,
}

fn pr_state_label(state: &PrState) -> String {
    match state {
        PrState::Draft => "Draft".to_owned(),
        PrState::Creating => "Opening...".to_owned(),
        PrState::Opened { number, .. } => format!("Open #{number}"),
        PrState::Merging { number, .. } => format!("Merging #{number}"),
        PrState::Merged { number, .. } => format!("Merged #{number}"),
        PrState::Closed { number, .. } => format!("Closed #{number}"),
        PrState::Failed(msg) => format!("Failed: {}", display(msg, 120)),
    }
}

struct RawRepo<'a> {
    repo: &'a str,
    name: &'a str,
    head: &'a str,
    base: &'a str,
    drafted_title: &'a str,
    drafted_body: &'a str,
    state: &'a PrState,
    revisions: &'a Revisions,
}

fn collect_repos(pr: &PullRequest) -> Vec<RawRepo<'_>> {
    let mut entries = Vec::new();
    if !pr.repo.is_empty() {
        entries.push(RawRepo {
            repo: pr.repo.as_str(),
            name: if pr.repo_name.is_empty() {
                pr.repo.as_str()
            } else {
                pr.repo_name.as_str()
            },
            head: pr.head.as_str(),
            base: pr.base.as_str(),
            drafted_title: pr.title.as_str(),
            drafted_body: pr.body.as_str(),
            state: &pr.state,
            revisions: &pr.revisions,
        });
    }
    for sib in &pr.siblings {
        if entries.len() >= MAX_REPOS {
            break;
        }
        entries.push(RawRepo {
            repo: sib.repo.as_str(),
            name: if sib.repo_name.is_empty() {
                sib.repo.as_str()
            } else {
                sib.repo_name.as_str()
            },
            head: sib.head.as_str(),
            base: sib.base.as_str(),
            drafted_title: sib.title.as_str(),
            drafted_body: sib.body.as_str(),
            state: &sib.state,
            revisions: &sib.revisions,
        });
    }
    entries
}

/// Renders one native scoped PR title or body `text_input`, keyed by
/// `(run_id, repo_id)` and synced into `ShipFlows::edit` on every edit so
/// `CreatePullRequest` sends the exact edited text (including `sibling_edits`).
fn draw_draft_field(
    state: &RuneShellState,
    run: &RunId,
    repo_id: &str,
    field: DraftFieldKind,
    t: &Theme,
) -> El {
    let (title, body) = state
        .with_workspace(|ws| ws.pull_request_text(run, repo_id))
        .unwrap_or_default();
    let key = (run.clone(), repo_id.to_owned());
    let stored = state.pr_inputs.get(&key);
    let edit = match field {
        DraftFieldKind::Title => stored
            .map_or_else(|| TextEdit::new(title), |input| input.title.clone()),
        DraftFieldKind::Body => stored
            .map_or_else(|| TextEdit::new(body), |input| input.body.clone()),
    };
    let single = field == DraftFieldKind::Title;
    let which = if single { "title" } else { "body" };
    let (run_edit, repo_edit) = (run.clone(), repo_id.to_owned());
    let (run_sync, repo_sync) = (run.clone(), repo_id.to_owned());
    let mut input = text_input(&edit, text_style(Type::BODY))
        .key(format!("pr-{which}-{repo_id}"))
        .label(format!(
            "{} {}",
            repo_id,
            if single { "title" } else { "description" }
        ))
        .color(t.text)
        .placeholder(if single { "Title" } else { "Description" }, t.dim)
        .w_full()
        .min_w(0.0)
        .padding(sp(2.0))
        .radius(radius::CARD)
        .border(size::LINE, t.border)
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            let input = s.pr_input(&run_edit, &repo_edit);
            if single {
                &mut input.title
            } else {
                &mut input.body
            }
        }))
        .on_input_change(move |s: &mut RuneShellState, _tx| {
            s.sync_pr_input(&run_sync, &repo_sync);
        });
    if single {
        input = input.single_line();
    }
    input
}

impl ReviewDraft {
    pub(super) fn capture(workspace: &HeadlessWorkspace) -> Option<Self> {
        let Route::PullRequest(run_id) = workspace.route() else {
            return None;
        };
        let run_id = run_id.clone();
        let run_str = run_id.0.to_string();
        let pr = workspace.synced.pull_requests.get(&run_id);
        let ship = workspace.review_ship(&run_id);
        let editable = workspace.can_edit_pull_request(&run_id);
        let can_write = ship.actions.contains(&ShipIntent::Write);
        let pending_write = matches!(
            workspace.ship.get(&run_id).and_then(|flow| flow.pending),
            Some(Pending::Writing)
        );
        let error = ship
            .error
            .as_deref()
            .filter(|e| !e.is_empty())
            .map(|e| display(e, 320));

        let write_state = if ship.stage == Stage::Writing || pending_write {
            WriteState::Writing {}
        } else if ship.stage == Stage::Failed {
            WriteState::Failed {
                message: error
                    .clone()
                    .unwrap_or_else(|| "Pull request write failed.".to_owned()),
            }
        } else if can_write {
            WriteState::Ready {}
        } else {
            WriteState::Unavailable {}
        };

        let write_label = match ship.stage {
            Stage::Draft | Stage::Outdated | Stage::Failed => {
                "Write again".to_owned()
            }
            _ => "Write".to_owned(),
        };

        let raw_repos = pr.map(collect_repos).unwrap_or_default();
        let mut repos = Vec::with_capacity(raw_repos.len());
        let mut canonical_repo_revs: BTreeMap<String, String> = BTreeMap::new();

        for entry in &raw_repos {
            let (title, body) = workspace
                .pull_request_text(&run_id, entry.repo)
                .unwrap_or_else(|| {
                    (
                        entry.drafted_title.to_owned(),
                        entry.drafted_body.to_owned(),
                    )
                });
            let repo_draft_revision = digest((
                run_str.as_str(),
                entry.repo,
                entry.head,
                entry.base,
                entry.revisions.revision.as_deref(),
                entry.drafted_title,
                entry.drafted_body,
            ));
            canonical_repo_revs
                .insert(entry.repo.to_owned(), repo_draft_revision.clone());
            repos.push(RepoDraft {
                repo: entry.repo.to_owned(),
                name: display(entry.name, 120),
                head_branch: display(entry.head, 120),
                base_branch: display(entry.base, 120),
                draft_revision: repo_draft_revision,
                editable,
                title_slot: title_slot_name(&run_str, entry.repo),
                body_slot: body_slot_name(&run_str, entry.repo),
                title,
                body,
                state_label: Some(pr_state_label(entry.state)),
            });
        }

        let draft_revision =
            digest((run_str.as_str(), pr.is_some(), &canonical_repo_revs));
        let revision = digest((
            run_str.as_str(),
            &draft_revision,
            &write_state,
            can_write,
            &write_label,
            &error,
            &repos,
        ));

        let view = View {
            run: run_str,
            revision,
            draft_revision,
            write_state,
            can_write,
            write_label,
            error,
            repos,
        };

        Some(Self { run_id, view })
    }

    pub(super) fn mounts(
        &self,
        draft_mounts: &mut DraftMounts,
    ) -> BTreeMap<String, MountId> {
        let mut mounts = BTreeMap::new();
        for repo in &self.view.repos {
            if !repo.editable {
                continue;
            }
            let title_mount = draft_mounts.slot_mount(
                &repo.title_slot,
                &self.run_id,
                &repo.repo,
                DraftFieldKind::Title,
            );
            let body_mount = draft_mounts.slot_mount(
                &repo.body_slot,
                &self.run_id,
                &repo.repo,
                DraftFieldKind::Body,
            );
            mounts.insert(repo.title_slot.clone(), title_mount);
            mounts.insert(repo.body_slot.clone(), body_mount);
        }
        mounts
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        match &binding.action {
            Action::Write { .. } => {
                let run = self.run_id.clone();
                state.update_workspace(|ws| {
                    ((), ws.ship(&run, ShipIntent::Write))
                });
            }
        }
    }
}
