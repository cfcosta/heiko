//! Stable native mount table for per-repository PR title and body editors.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use rune::{El, TextEdit, edit_access, text_input};
use serde_json::Value;

use crate::{RuneShellState, shell::luau_root::slot_mounts::SlotTable};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DraftFieldKind {
    Title,
    Body,
}

struct MountedField {
    run: RunId,
    repo: String,
    field: DraftFieldKind,
}

#[derive(Default)]
pub(crate) struct DraftMounts {
    table: SlotTable<MountedField>,
}

impl DraftMounts {
    pub(crate) fn mounts_from_state(
        &mut self,
        review_draft: Option<&Value>,
    ) -> BTreeMap<String, MountId> {
        let mut out = BTreeMap::new();
        let Some(draft) = review_draft else {
            return out;
        };
        let Some(run) = draft.get("run").and_then(Value::as_str) else {
            return out;
        };
        let run_id = RunId(run.to_owned().into());
        let Some(repos) = draft.get("repos").and_then(Value::as_array) else {
            return out;
        };
        for repo in repos {
            if !repo
                .get("editable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let Some(repo_id) = repo.get("repo").and_then(Value::as_str) else {
                continue;
            };
            if let Some(slot) = repo.get("title_slot").and_then(Value::as_str) {
                let id = self.table.get_or_insert(
                    slot,
                    "review draft field mount",
                    || MountedField {
                        run: run_id.clone(),
                        repo: repo_id.to_owned(),
                        field: DraftFieldKind::Title,
                    },
                );
                out.insert(slot.to_owned(), id);
            }
            if let Some(slot) = repo.get("body_slot").and_then(Value::as_str) {
                let id = self.table.get_or_insert(
                    slot,
                    "review draft field mount",
                    || MountedField {
                        run: run_id.clone(),
                        repo: repo_id.to_owned(),
                        field: DraftFieldKind::Body,
                    },
                );
                out.insert(slot.to_owned(), id);
            }
        }
        out
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        review_draft: Option<&Value>,
        state: &RuneShellState,
        theme: &Theme,
    ) -> Option<El> {
        let mounted = self.table.get(mount)?;
        let draft = review_draft?;
        if draft.get("run").and_then(Value::as_str)
            != Some(mounted.run.0.as_ref())
        {
            return None;
        }
        let repos = draft.get("repos").and_then(Value::as_array)?;
        let editable = repos.iter().any(|entry| {
            entry.get("repo").and_then(Value::as_str) == Some(&mounted.repo)
                && entry
                    .get("editable")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
        });
        if !editable {
            return None;
        }
        Some(draw_draft_field(
            state,
            &mounted.run,
            &mounted.repo,
            mounted.field,
            theme,
        ))
    }
}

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
