//! Bounded Beads JSONL import and export page host adapter (issue #333).
//!
//! Keeps raw project store access and JSONL parsing/writes strictly on the
//! host (`heiko-issues`), projects only bounded export snapshots or explicit
//! `PartialGraphOnly` indicators to the Luau client, and mounts the multiline
//! import editor in a native slot scoped per project.

use heiko_ui_client::{
    beads_page::{
        Action,
        Binding,
        ExportState,
        IMPORT_INPUT_SLOT,
        ImportPhase,
        MAX_EXPORT_BYTES,
        MAX_IMPORT_BYTES,
        View,
        bound_export_jsonl,
    },
    graph::GraphResult,
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::{
    ProjectId,
    points::{self, AtProject},
    tree::Node,
};
use heiko_ui_state::{
    client_graph_replica::PageState,
    route::{IssuesView, PROJECT_PARAM, Route},
    workspace::WorkspaceEvent,
};
use rune::{El, TextEdit, col, edit_access, text_input};

use super::{canonical_digest as digest, display_capped as display};
use crate::{RuneShellState, plugins::contributions_by};

pub(super) const INPUT_SLOT: &str = IMPORT_INPUT_SLOT;

const UI_NAMESPACE: &str = "heiko-beads-page";
const LUAU_PLUGINS: &str = "heiko-luau-plugins";
const ISSUES_PLUGIN: &str = "heiko-issues";

pub(crate) fn import_input_key(project: &str) -> String {
    format!("{ISSUES_PLUGIN}:beads-import:{project}")
}

pub(crate) fn export_fetch_key(project: &str) -> String {
    format!("beads-export/{project}")
}

fn export_ui_key(project: &str) -> String {
    format!("export:{project}")
}

fn phase_ui_key(project: &str) -> String {
    format!("phase:{project}")
}

fn refresh_ui_key(project: &str) -> String {
    format!("refresh:{project}")
}

/// Stores a host-produced bounded Beads export snapshot for `project`.
#[allow(dead_code)]
pub(crate) fn set_export_snapshot(
    state: &mut RuneShellState,
    project: &str,
    jsonl: impl Into<String>,
) {
    let entry = state.local_plugin_ui.entry(UI_NAMESPACE).or_default();
    entry.insert(
        export_ui_key(project),
        serde_json::Value::String(jsonl.into()),
    );
    entry.remove(&refresh_ui_key(project));
}

/// Clears any cached host export snapshot for `project`.
#[allow(dead_code)]
pub(crate) fn clear_export_snapshot(state: &mut RuneShellState, project: &str) {
    if let Some(entry) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        entry.remove(&export_ui_key(project));
        entry.remove(&refresh_ui_key(project));
    }
}

/// Records the host's Beads import outcome for `project`.
///
/// Clears the native import input buffer ONLY on confirmed success; preserves
/// the user's JSONL input on failure so malformed lines can be fixed and retried.
#[allow(dead_code)]
pub(crate) fn record_import_result(
    state: &mut RuneShellState,
    project: &str,
    result: Result<String, String>,
) {
    let phase = match result {
        Ok(summary) => {
            state.plugin_inputs.remove(&import_input_key(project));
            ImportPhase::Succeeded {
                summary: display(&summary, 240),
            }
        }
        Err(message) => ImportPhase::Failed {
            message: display(&message, 320),
        },
    };
    set_import_phase(state, project, &phase);
}

fn read_import_phase(state: &RuneShellState, project: &str) -> ImportPhase {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&phase_ui_key(project)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or(ImportPhase::Idle)
}

fn set_import_phase(
    state: &mut RuneShellState,
    project: &str,
    phase: &ImportPhase,
) {
    if let Ok(value) = serde_json::to_value(phase) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(phase_ui_key(project), value);
    }
}

fn extract_code_text(node: &Node) -> Option<&str> {
    match node {
        Node::Code { text, .. } => Some(text.as_str()),
        Node::Stack { children } | Node::Row { children } => {
            children.iter().find_map(extract_code_text)
        }
        _ => None,
    }
}

fn read_host_export(
    state: &RuneShellState,
    project: &str,
    plugin_export: Option<String>,
) -> Option<String> {
    if let Some(jsonl) = state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&export_ui_key(project)))
        .and_then(serde_json::Value::as_str)
    {
        return Some(jsonl.to_owned());
    }

    if let Ok(cache) = state.fetched_trees.lock()
        && let Some(Some(Ok(node))) =
            cache.get(&(LUAU_PLUGINS.to_owned(), export_fetch_key(project)))
        && let Some(text) = extract_code_text(node)
    {
        return Some(text.to_owned());
    }

    plugin_export
}

fn is_beads_plugin_route(
    plugin: &str,
    page: &str,
    params: &std::collections::BTreeMap<String, String>,
) -> bool {
    let get = |key: &str| params.get(key).map(String::as_str);
    (plugin == LUAU_PLUGINS
        && page == "luau-plugins"
        && get("entry") == Some(ISSUES_PLUGIN)
        && get("page") == Some("board")
        && get("view") == Some("beads"))
        || (plugin == ISSUES_PLUGIN
            && page == "board"
            && get("view") == Some("beads"))
}

fn is_beads_issues_page(state: &RuneShellState, index: usize) -> bool {
    let Some(project) =
        state.with_workspace(|ws| ws.active_project_id().map(|id| id.0))
    else {
        return false;
    };
    let at = AtProject::new(project);
    let Some((_, book)) = contributions_by(state, points::ISSUES, &at)
        .into_iter()
        .next()
    else {
        return false;
    };
    let Some(entry) = book.views.get(index) else {
        return false;
    };
    let get = |key: &str| entry.link.params.get(key).map(String::as_str);
    get("view") == Some("beads")
        && (get("entry") == Some(ISSUES_PLUGIN)
            || entry.link.plugin.as_deref() == Some(ISSUES_PLUGIN))
}

/// Renders the native multiline Beads JSONL input mounted in [`INPUT_SLOT`].
///
/// Keyed per project and guarded against stale callbacks after project switch
/// so edits never leak across projects and survive validation errors.
pub(super) fn draw_import_input(
    state: &RuneShellState,
    project: &str,
    theme: &Theme,
) -> El {
    let field_key = import_input_key(project);
    let fallback = TextEdit::new("");
    let edit_ref = state.plugin_inputs.get(&field_key).unwrap_or(&fallback);
    let edit_key = field_key.clone();
    let expected_project = project.to_owned();
    col()
        .w_full()
        .min_w(0.0)
        .px(sp(3.0))
        .py(sp(2.0))
        .fill(theme.card)
        .border(size::LINE, theme.border_strong)
        .radius(radius::CONTROL)
        .child(
            text_input(edit_ref, text_style(Type::BODY))
                .key("beads-import-input")
                .label("Beads JSONL import")
                .w_full()
                .min_w(0.0)
                .color(theme.text)
                .placeholder(
                    "Paste Beads JSONL (one issue per line)",
                    theme.dim,
                )
                .on_edit(edit_access(move |s: &mut RuneShellState| {
                    let active_matches = s.with_workspace(|ws| {
                        ws.active_project_id()
                            .is_some_and(|id| id.0 == expected_project)
                    });
                    if !active_matches {
                        return s.client_editors.ignore();
                    }
                    s.plugin_inputs.entry(edit_key.clone()).or_default()
                })),
        )
}

#[derive(PartialEq)]
pub(super) struct BeadsPage {
    pub(super) view: View,
    project: String,
}

impl BeadsPage {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let route_project = state.with_workspace(|ws| match ws.route() {
            Route::Plugin {
                plugin,
                page,
                params,
            } if is_beads_plugin_route(plugin, page, params) => {
                let project = params
                    .get(PROJECT_PARAM)
                    .cloned()
                    .or_else(|| ws.active_project_id().map(|id| id.0))
                    .unwrap_or_default();
                Some(project)
            }
            Route::Issues {
                view: IssuesView::Page(index),
                ..
            } => Some(format!("__issues_page__:{index}")),
            _ => None,
        })?;

        let project = if let Some(rest) =
            route_project.strip_prefix("__issues_page__:")
        {
            let index: usize = rest.parse().ok()?;
            if !is_beads_issues_page(state, index) {
                return None;
            }
            state
                .with_workspace(|ws| ws.active_project_id().map(|id| id.0))
                .unwrap_or_default()
        } else {
            route_project
        };

        let remote_conn = state.remote_page_connection();
        let offline = remote_conn == Some(false);

        let (
            active_matches,
            project_label,
            plugin_export,
            graph_state,
            graph_record_count,
        ) = state.with_workspace(|ws| {
            let active_id = ws.active_project_id().map(|id| id.0);
            let active_matches =
                !project.is_empty() && active_id.as_deref() == Some(&project);
            let catalog_project = ws
                .synced
                .catalog
                .project(&ProjectId(project.clone()))
                .filter(|p| !p.hidden);
            let label = catalog_project
                .map(|p| {
                    if p.name.is_empty() {
                        p.id.0.clone()
                    } else {
                        display(&p.name, 80)
                    }
                })
                .unwrap_or_else(|| display(&project, 80));
            let plugin_export = catalog_project.and_then(|p| {
                p.plugins
                    .get(ISSUES_PLUGIN)
                    .and_then(|v| v.json().get("beads_export"))
                    .and_then(serde_json::Value::as_str)
                    .or_else(|| {
                        p.plugins
                            .get(LUAU_PLUGINS)
                            .and_then(|v| v.json().get(ISSUES_PLUGIN))
                            .and_then(|v| v.get("beads_export"))
                            .and_then(serde_json::Value::as_str)
                    })
                    .map(str::to_owned)
            });
            let graph = ws.client_graph_page(&project, None, remote_conn);
            let record_count = match &graph.projection {
                Some(GraphResult::Complete { records, .. }) => {
                    Some(records.len())
                }
                _ => None,
            };
            (
                active_matches && catalog_project.is_some(),
                label,
                plugin_export,
                graph.state,
                record_count,
            )
        });

        let book_count = if active_matches {
            let at = AtProject::new(project.clone());
            contributions_by(state, points::ISSUES, &at)
                .into_iter()
                .next()
                .map(|(_, book)| book.issues.len())
        } else {
            None
        };

        // Remote/phone sessions without an active project grant are denied.
        let denied = !active_matches
            || (remote_conn.is_some()
                && (graph_state == PageState::Denied
                    || (state.client_scope.is_some()
                        && book_count.is_none()
                        && graph_record_count.is_none())));

        let (can_export, can_import, export) = if denied {
            (
                false,
                false,
                ExportState::Unavailable {
                    reason: "Project access is unavailable.".to_owned(),
                },
            )
        } else if offline {
            // Graph-only offline projection is NEVER labeled a full backup.
            let export = match graph_record_count.or(book_count) {
                Some(count) => ExportState::PartialGraphOnly { count },
                None => ExportState::Unavailable {
                    reason: "Offline: connect to your computer to export or import Beads JSONL."
                        .to_owned(),
                },
            };
            (false, false, export)
        } else if let Some(raw) =
            read_host_export(state, &project, plugin_export)
        {
            let (jsonl, issue_count, truncated, byte_len) =
                bound_export_jsonl(&raw, MAX_EXPORT_BYTES);
            // Keep the Luau prop payload within the client VM's 128 KiB value
            // budget while preserving the exact 512 KiB export truncation flag
            // and total byte length.
            let (preview_jsonl, _, _, _) =
                bound_export_jsonl(&jsonl, 32 * 1024);
            (
                true,
                true,
                ExportState::Ready {
                    jsonl: preview_jsonl,
                    issue_count,
                    truncated,
                    byte_len,
                },
            )
        } else if let Some(count) = graph_record_count {
            (true, true, ExportState::PartialGraphOnly { count })
        } else {
            (
                true,
                true,
                ExportState::Unavailable {
                    reason: "No Beads export loaded yet. Refresh to read from your computer."
                        .to_owned(),
                },
            )
        };

        let import_phase = if denied || offline {
            ImportPhase::Idle
        } else {
            read_import_phase(state, &project)
        };

        let revision = digest((
            &project,
            offline,
            can_export,
            can_import,
            &export,
            &import_phase,
        ));

        Some(Self {
            view: View {
                project: project.clone(),
                project_label,
                revision,
                offline,
                can_export,
                can_import,
                export,
                import_phase,
                import_input_slot: INPUT_SLOT.to_owned(),
            },
            project,
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        if !self.admits(binding) {
            return;
        }
        let offline = state.remote_page_connection() == Some(false);
        let live_active_matches = state.with_workspace(|ws| {
            !self.project.is_empty()
                && ws
                    .active_project_id()
                    .is_some_and(|id| id.0 == self.project)
                && ws
                    .synced
                    .catalog
                    .project(&ProjectId(self.project.clone()))
                    .is_some_and(|p| !p.hidden)
        });

        match &binding.action {
            Action::RefreshExport { project, revision } => {
                if offline || !live_active_matches || project != &self.project {
                    return;
                }
                let entry =
                    state.local_plugin_ui.entry(UI_NAMESPACE).or_default();
                let key = refresh_ui_key(project);
                if entry.get(&key).and_then(serde_json::Value::as_str)
                    == Some(revision.as_str())
                {
                    return;
                }
                entry.insert(key, serde_json::Value::String(revision.clone()));
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginFetch {
                        plugin: LUAU_PLUGINS.to_owned(),
                        key: export_fetch_key(project),
                        action: serde_json::json!({
                            "act": "page",
                            "plugin": ISSUES_PLUGIN,
                            "page": "board",
                            "params": {
                                "project": project,
                                "view": "beads",
                            },
                        }),
                    },
                );
            }
            Action::RequestImport { project, .. } => {
                if offline || !live_active_matches || project != &self.project {
                    return;
                }
                let text = state
                    .plugin_inputs
                    .get(&import_input_key(project))
                    .map(|edit| edit.text.as_str())
                    .unwrap_or("");
                let line_count =
                    text.lines().filter(|line| !line.trim().is_empty()).count();
                if line_count == 0 {
                    set_import_phase(
                        state,
                        project,
                        &ImportPhase::Failed {
                            message: "Paste Beads JSONL before importing."
                                .to_owned(),
                        },
                    );
                    return;
                }
                if text.len() > MAX_IMPORT_BYTES {
                    set_import_phase(
                        state,
                        project,
                        &ImportPhase::Failed {
                            message: format!(
                                "Import exceeds the {} KiB limit ({} bytes).",
                                MAX_IMPORT_BYTES / 1024,
                                text.len()
                            ),
                        },
                    );
                    return;
                }
                set_import_phase(
                    state,
                    project,
                    &ImportPhase::Confirming {
                        target_project: project.clone(),
                        line_count,
                    },
                );
            }
            Action::ConfirmImport { project, .. } => {
                if offline || !live_active_matches || project != &self.project {
                    set_import_phase(state, &self.project, &ImportPhase::Idle);
                    return;
                }
                let current_phase = read_import_phase(state, project);
                let ImportPhase::Confirming { target_project, .. } =
                    current_phase
                else {
                    return;
                };
                if target_project != *project {
                    set_import_phase(state, project, &ImportPhase::Idle);
                    return;
                }
                let text = state
                    .plugin_inputs
                    .get(&import_input_key(project))
                    .map(|edit| edit.text.clone())
                    .unwrap_or_default();
                if text.trim().is_empty() || text.len() > MAX_IMPORT_BYTES {
                    set_import_phase(
                        state,
                        project,
                        &ImportPhase::Failed {
                            message: "Import payload is empty or exceeds the 512 KiB limit."
                                .to_owned(),
                        },
                    );
                    return;
                }

                set_import_phase(state, project, &ImportPhase::Submitting);
                let request_id = uuid::Uuid::new_v4().to_string();
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: LUAU_PLUGINS.to_owned(),
                        action: serde_json::json!({
                            "act": "project_action",
                            "plugin": ISSUES_PLUGIN,
                            "project": project,
                            "action": "import",
                            "args": { "text": text },
                        }),
                        asker: None,
                        setup_scope: None,
                        request: Some(request_id),
                    },
                );
            }
            Action::CancelImport { project, .. } => {
                if project != &self.project {
                    return;
                }
                set_import_phase(state, project, &ImportPhase::Idle);
            }
        }
    }
}
