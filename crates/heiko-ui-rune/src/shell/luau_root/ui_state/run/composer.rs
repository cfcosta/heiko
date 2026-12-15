//! Direct-bridge `window.state` projections for `composer_submit`,
//! `composer_context`, `composer_media`, `composer_model`, and `composer_slash`.

use std::collections::BTreeMap;

use heiko_ui_plugin::points::{self, AtProject, AtRun};
use heiko_ui_state::{route::Route, view::RunView};
use serde_json::{Map, Value, json};

use super::{
    canonical_command_name,
    collect_plugin_commands,
    compute_draft_version,
    ime_or_menu_owns_enter,
    offered_efforts,
};
use crate::{
    RuneShellState,
    composer::composer_mode,
    machines::ComposerPopover,
    plugins::contributions_by,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as capped,
        ui_state::run::media_store::sanitize_label,
    },
    state::SLASH_COMMANDS,
};

const MAX_ERROR_LEN: usize = 320;
const MAX_ISSUES_PER_BOOK: usize = 16;
const MAX_SLASH_ITEMS: usize = 32;
const DEFAULT_MODEL_LABEL: &str = "gpt-6.2-sol";
const BUILTIN_PACKAGE: &str = "heiko";
const BAND_SLOT_PREFIX: &str = "plugin/composer-band/";
const REPLACEMENT_SLOT: &str = "plugin/composer-replacement";
const PROVIDER_POPOVER_SLOT: &str = "composer/slash-provider-popover";

pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    compact: bool,
) {
    if let Some(val) = capture_composer_submit(state, compact) {
        map.insert("composer_submit".into(), val);
    }
    if let Some(val) = capture_composer_context(state) {
        map.insert("composer_context".into(), val);
    }
    if let Some(val) = capture_composer_media(state) {
        map.insert("composer_media".into(), val);
    }
    map.insert("composer_model".into(), capture_composer_model(state));
    map.insert(
        "composer_slash".into(),
        capture_composer_slash(state, compact),
    );
}

fn mode_str(mode: heiko_ui_client::composer::Mode) -> &'static str {
    match mode {
        heiko_ui_client::composer::Mode::NewRun => "new_run",
        heiko_ui_client::composer::Mode::Run => "run",
        heiko_ui_client::composer::Mode::Preview => "preview",
    }
}

fn capture_composer_submit(
    state: &RuneShellState,
    compact: bool,
) -> Option<Value> {
    let (
        mode,
        project,
        target_run,
        target_available,
        draft_key,
        selected_issue,
    ) = state.with_workspace(|workspace| {
        let draft_key = workspace.composer_draft_key()?;
        let mode =
            composer_mode(workspace, workspace.selected_client_run().run())?;
        let project = workspace
            .active_project_id()
            .map(|id| id.0)
            .unwrap_or_default();
        let target_run = workspace.composer_target_run();
        let target_available = match target_run.as_ref() {
            Some(id) => workspace
                .synced
                .runs
                .iter()
                .any(|run| &run.id == id && run.ending.is_none()),
            None => {
                matches!(workspace.route(), Route::NewRun)
                    && workspace.active_project_id().is_some()
            }
        };
        let selected_issue = if mode == heiko_ui_client::composer::Mode::NewRun
        {
            workspace.new_run_issue().map(str::to_owned)
        } else {
            None
        };
        Some((
            mode,
            project,
            target_run,
            target_available,
            draft_key,
            selected_issue,
        ))
    })?;

    let text = state.composer.text.clone();
    let images = state.active_composer_images();
    let model_choice = state.active_model_choice();
    let draft_version = compute_draft_version(
        &draft_key,
        &text,
        &images,
        selected_issue.as_deref(),
        &model_choice,
    );

    let offline_blocked = state.remote_connection() == Some(false);
    let enter_owned = ime_or_menu_owns_enter(state);
    let has_content = !text.trim().is_empty() || !images.is_empty();
    let can_send =
        target_available && has_content && !offline_blocked && !enter_owned;

    let save_state =
        if mode != heiko_ui_client::composer::Mode::NewRun || compact {
            json!({ "kind": "hidden" })
        } else if let Some(save) = state.composer_save()
            && save.pending()
        {
            json!({
                "kind": "saving",
                "request": digest((&draft_key, save.submitted_text())),
            })
        } else if let Some(save) = state.composer_save()
            && let Some(error) = &save.error
        {
            json!({
                "kind": "failed",
                "error": capped(error, MAX_ERROR_LEN),
                "can_restore": state.composer_text() != save.submitted_text(),
            })
        } else if !text.trim().is_empty() {
            json!({ "kind": "ready" })
        } else {
            json!({ "kind": "hidden" })
        };

    let send_label = match mode {
        heiko_ui_client::composer::Mode::NewRun => "Start",
        heiko_ui_client::composer::Mode::Run
        | heiko_ui_client::composer::Mode::Preview => "Send",
    };
    let target_run_str = target_run.as_ref().map(|id| id.0.to_string());
    let attachment_count = images.len();
    let model_id = model_choice.model;

    let revision = digest((
        mode_str(mode),
        &project,
        &target_run_str,
        &draft_key,
        &draft_version,
        can_send,
        send_label,
        offline_blocked,
        enter_owned,
        attachment_count,
        &selected_issue,
        &model_id,
    ));

    Some(json!({
        "mode": mode_str(mode),
        "project": project,
        "target_run": target_run_str,
        "draft_key": draft_key,
        "draft_version": draft_version,
        "revision": revision,
        "can_send": can_send,
        "send_label": send_label,
        "offline_blocked": offline_blocked,
        "ime_or_menu_owns_enter": enter_owned,
        "attachment_count": attachment_count,
        "selected_issue": selected_issue,
        "model_id": model_id,
        "save_state": save_state,
    }))
}

fn capture_composer_context(state: &RuneShellState) -> Option<Value> {
    let (mode, project, picked_issue, target_run) =
        state.with_workspace(|workspace| {
            let mode = composer_mode(
                workspace,
                workspace.selected_client_run().run(),
            )?;
            let project = workspace.active_project_id();
            let picked = workspace.new_run_issue().map(str::to_owned);
            let run = resolve_target_run(workspace, mode);
            Some((mode, project, picked, run))
        })?;
    let project_name = project.as_ref().map(|id| id.0.clone());
    let show_issue_picker = mode == heiko_ui_client::composer::Mode::NewRun;
    let issue_picker_open =
        show_issue_picker && state.composer_popover.is(ComposerPopover::Issue);
    let selected_issue_label = if show_issue_picker {
        picked_issue
            .clone()
            .unwrap_or_else(|| "no issue".to_owned())
    } else {
        "no issue".to_owned()
    };

    let mut issues = Vec::new();
    let mut hint = Value::Null;
    if show_issue_picker && let Some(project_id) = project.clone() {
        let at_project = AtProject {
            project: project_id,
        };
        for (_, book) in contributions_by(state, points::ISSUES, &at_project) {
            for issue in book.issues.iter().take(MAX_ISSUES_PER_BOOK) {
                let active = picked_issue.as_deref() == Some(issue.id.as_str());
                issues.push(json!({
                    "id": issue.id,
                    "title": capped(&issue.title, 156),
                    "active": active,
                }));
            }
        }
        if let Some((_, contributed)) =
            contributions_by(state, points::COMPOSER_HINT, &at_project)
                .into_iter()
                .next()
        {
            let has_prompt = !contributed.prompt.trim().is_empty();
            hint = json!({
                "placeholder": capped(&contributed.placeholder, 156),
                "has_prompt": has_prompt,
            });
        }
    }

    let mut bands = Vec::new();
    let mut replacement = Value::Null;
    let mut answer = Value::Null;
    if !show_issue_picker && let Some(run) = target_run.as_ref() {
        let at_run = AtRun { run: run.info() };
        for (index, (owner, _)) in
            contributions_by(state, points::COMPOSER_BAND, &at_run)
                .into_iter()
                .enumerate()
        {
            bands.push(json!({
                "mount": format!("{BAND_SLOT_PREFIX}{index}/{owner}"),
                "owner": owner,
            }));
        }
        if run.ending.is_none() {
            if let Some((first_owner, _)) =
                contributions_by(state, points::COMPOSER, &at_run).first()
            {
                replacement = json!({
                    "mount": REPLACEMENT_SLOT,
                    "owner": *first_owner,
                });
            }
            if let Some((owner, contributed)) =
                contributions_by(state, points::COMPOSER_ANSWER, &at_run)
                    .into_iter()
                    .next()
            {
                answer = json!({
                    "placeholder": capped(&contributed.placeholder, 156),
                    "owner": owner,
                    "action": contributed.action,
                });
            }
        }
    }

    let revision = digest((
        mode_str(mode),
        &project_name,
        target_run.as_ref().map(|r| r.id.0.as_ref()),
        &picked_issue,
        show_issue_picker,
        issue_picker_open,
        issues.len(),
        bands.len(),
        !replacement.is_null(),
        !hint.is_null(),
        !answer.is_null(),
    ));

    Some(json!({
        "revision": revision,
        "project": project_name,
        "show_issue_picker": show_issue_picker,
        "issue_picker_open": issue_picker_open,
        "selected_issue_label": selected_issue_label,
        "issues": issues,
        "bands": bands,
        "replacement": replacement,
        "hint": hint,
        "answer": answer,
    }))
}

fn resolve_target_run(
    workspace: &heiko_ui_state::workspace::headless::HeadlessWorkspace,
    mode: heiko_ui_client::composer::Mode,
) -> Option<RunView> {
    match mode {
        heiko_ui_client::composer::Mode::NewRun => None,
        heiko_ui_client::composer::Mode::Run => {
            let Route::Run(run_id) = workspace.route() else {
                return None;
            };
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    &run.id == run_id && workspace.run_in_active_project(run)
                })
                .cloned()
        }
        heiko_ui_client::composer::Mode::Preview => {
            let target = workspace.composer_target_run()?;
            workspace
                .synced
                .runs
                .iter()
                .find(|run| {
                    run.id == target
                        && run.ending.is_none()
                        && workspace.run_in_active_project(run)
                })
                .cloned()
        }
    }
}

fn capture_composer_media(state: &RuneShellState) -> Option<Value> {
    let (draft_key, project) = state.with_workspace(|workspace| {
        Some((
            workspace.composer_draft_key()?,
            workspace.active_project_id().map(|id| id.0),
        ))
    })?;
    let store = &state.draft_media;
    let previewing = store.previewing();
    let attachments: Vec<Value> = store
        .attachments_for(&draft_key)
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let preview_mount = previewing
                .filter(|(key, id)| {
                    *key == draft_key.as_str() && *id == item.id.as_str()
                })
                .map(|_| format!("composer-media-preview-{}", item.id));
            json!({
                "id": item.id,
                "label": sanitize_label(&item.image.label, index + 1),
                "size_label": item.image.size_label(),
                "mime_type": item.image.mime_type,
                "dimensions": item.image.dimensions,
                "preview_mount": preview_mount,
            })
        })
        .collect();
    let revision = digest((
        &draft_key,
        project.as_deref(),
        store.supported,
        attachments.len(),
        previewing,
    ));
    Some(json!({
        "revision": revision,
        "draft_key": draft_key,
        "supported": store.supported,
        "attachments": attachments,
    }))
}

fn capture_composer_model(state: &RuneShellState) -> Value {
    let (models, model_label) = state.with_workspace(|ws| {
        let catalog = &ws.synced.catalog;
        let active_model = catalog
            .models
            .default_for(crate::state::default_agent(catalog))
            .model;
        let models: Vec<Value> = catalog
            .models
            .options
            .iter()
            .map(|option| {
                let provider = catalog.models.provider_label_for(&option.id);
                let provider = if provider.is_empty() {
                    option.provider.as_str()
                } else {
                    provider
                };
                json!({
                    "id": option.id,
                    "provider": provider,
                    "active": option.id == active_model,
                })
            })
            .collect();
        let model_label = catalog
            .models
            .options
            .iter()
            .find(|option| option.id == active_model)
            .or_else(|| catalog.models.options.first())
            .map(|option| option.id.clone())
            .unwrap_or_else(|| DEFAULT_MODEL_LABEL.to_owned());
        (models, model_label)
    });

    let efforts: Vec<Value> = offered_efforts(state, &model_label)
        .into_iter()
        .map(|effort| {
            let label = effort.label();
            json!({
                "id": label,
                "label": label,
                "active": state.selected_effort == effort,
            })
        })
        .collect();
    let effort_label = state.selected_effort.label().to_owned();

    let speeds: Vec<Value> = state
        .composer_speeds()
        .map(|speed| {
            let label = speed.label();
            json!({
                "id": label.to_ascii_lowercase(),
                "label": label,
                "detail": if speed.is_standard() { "Default speed" } else { "Increased usage" },
                "active": state.selected_speed == speed,
            })
        })
        .collect();
    let show_speed = speeds.len() > 1;
    let speed_label =
        show_speed.then(|| state.selected_speed.label().to_owned());

    let open = match state.composer_popover {
        ComposerPopover::Model if !models.is_empty() => "model",
        ComposerPopover::Effort => "effort",
        ComposerPopover::Speed if show_speed => "speed",
        _ => "none",
    };

    let revision = digest((
        &model_label,
        &effort_label,
        &speed_label,
        show_speed,
        open,
        models.len(),
        efforts.len(),
        speeds.len(),
    ));

    json!({
        "revision": revision,
        "model_label": model_label,
        "effort_label": effort_label,
        "speed_label": speed_label,
        "show_speed": show_speed,
        "open": open,
        "models": models,
        "efforts": efforts,
        "speeds": speeds,
    })
}

fn capture_composer_slash(state: &RuneShellState, compact: bool) -> Value {
    state.with_workspace(|workspace| {
        let project = workspace
            .active_project_id()
            .map(|id| id.as_str().to_owned());
        let draft_key = state.composer_draft_key.clone();

        let mut all_items: Vec<(String, Value, bool)> = Vec::new();
        let mut seen: BTreeMap<String, bool> = BTreeMap::new();

        for cmd in SLASH_COMMANDS {
            if all_items.len() >= MAX_SLASH_ITEMS {
                break;
            }
            let name = cmd.name.to_owned();
            seen.insert(name.clone(), false);
            all_items.push((
                name.clone(),
                json!({
                    "name": name,
                    "hint": cmd.hint,
                    "summary": cmd.summary,
                    "owner": { "package": BUILTIN_PACKAGE, "plugin": Value::Null },
                    "popover_mount": Value::Null,
                }),
                false,
            ));
        }

        for (plugin_name, info) in collect_plugin_commands(
            state,
            workspace,
            project.as_deref(),
            compact,
        ) {
            if all_items.len() >= MAX_SLASH_ITEMS {
                break;
            }
            let name = canonical_command_name(&info.name);
            if seen.contains_key(&name) {
                continue;
            }
            let hint = if info.args.is_empty() {
                name.clone()
            } else {
                format!("{name} {}", capped(&info.args, 80))
            };
            let summary = capped(&info.hint, 160);
            let popover_mount =
                info.popover.then(|| PROVIDER_POPOVER_SLOT.to_owned());
            seen.insert(name.clone(), info.popover);
            all_items.push((
                name.clone(),
                json!({
                    "name": name,
                    "hint": hint,
                    "summary": summary,
                    "owner": { "package": plugin_name, "plugin": plugin_name },
                    "popover_mount": popover_mount,
                }),
                true,
            ));
        }

        let toolbar_open = state.composer_popover == ComposerPopover::Slash;
        let dismissed = state.slash_dismissed.as_ref().is_some_and(
            |(key, text)| {
                key.as_deref() == draft_key.as_deref()
                    && text == &state.composer.text
            },
        );
        let trimmed = state.composer.text.trim_start();
        let builtin_active = !state.slash_suggestions().is_empty();

        let (open, items, provider_popover_mount) = if toolbar_open {
            (
                !all_items.is_empty(),
                all_items.into_iter().map(|(_, v, _)| v).collect::<Vec<_>>(),
                None,
            )
        } else if !state.composer_popover.is_open()
            && !dismissed
            && trimmed.starts_with('/')
        {
            if let Some(split) = trimmed.find(char::is_whitespace) {
                let token = &trimmed[..split];
                let mount = seen
                    .get(token)
                    .copied()
                    .filter(|has_popover| *has_popover)
                    .map(|_| PROVIDER_POPOVER_SLOT.to_owned());
                (false, Vec::new(), mount)
            } else {
                let query = trimmed.to_ascii_lowercase();
                let filtered: Vec<(Value, bool)> = all_items
                    .into_iter()
                    .filter(|(name, _, _)| {
                        name.to_ascii_lowercase().starts_with(&query)
                    })
                    .map(|(_, v, is_plugin)| (v, is_plugin))
                    .collect();
                let has_builtin_match =
                    filtered.iter().any(|(_, is_plugin)| !*is_plugin);
                if has_builtin_match && !builtin_active {
                    (false, Vec::new(), None)
                } else {
                    let vals: Vec<Value> =
                        filtered.into_iter().map(|(v, _)| v).collect();
                    (!vals.is_empty(), vals, None)
                }
            }
        } else {
            (false, Vec::new(), None)
        };

        let active_index = if open && !items.is_empty() {
            Some(state.slash_active_index.unwrap_or(0).min(items.len() - 1))
        } else {
            None
        };
        let revision = digest((
            &project,
            &draft_key,
            open,
            active_index,
            items.len(),
            &provider_popover_mount,
        ));
        json!({
            "revision": revision,
            "open": open,
            "active_index": active_index,
            "items": items,
            "provider_popover_mount": provider_popover_mount,
        })
    })
}
