//! Plugin-owned `tool_artifacts` client surface for `heiko-tools` (ADR 0089).
//!
//! Projects edit cards, granted artifacts, and native diff/image slot
//! descriptors into `window.state.tool_artifacts`.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::diff;
use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    MAX_ERROR_BYTES,
    MountedNativeSlot,
    NativeSlot,
    ToolCard,
    ToolState,
    bounded_unified_within,
    display_capped as display,
    trim_non_empty,
    unique_tool_cards,
};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::Value;

use super::{
    NAME as OWNER,
    PREVIEW as PREVIEW_PREFIX,
    State,
    decode::{
        artifact_summary as decode_artifact_summary,
        parse_source_path,
        short_prefix,
    },
};
use crate::artifact_grant::ArtifactGrant;

const UI_NAMESPACE: &str = "heiko-tool-artifacts";
const SELECTED_PREFIX: &str = "selected:";

const MAX_EDITS: usize = 128;
const MAX_ARTIFACTS: usize = 64;
const MAX_PREVIEW_BYTES: usize = 4096;
const MAX_EDIT_DIFF_BYTES: usize = 256 * 1024;
const MAX_EDIT_DIFF_LINES: usize = 4_000;
const MAX_ROOT_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 160;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum EditTool {
    Edit,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ArtifactKind {
    Text,
    Image,
    Binary,
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PreviewEncoding {
    Utf8,
    Base64,
}

fn lossy_opt<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).ok())
}

#[derive(Default, Deserialize)]
struct EditArgs {
    #[serde(default, deserialize_with = "lossy_opt")]
    root: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    repo: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    path: Option<String>,
}

#[derive(Default, Deserialize)]
struct EditDetails {
    #[serde(default, deserialize_with = "lossy_opt")]
    root: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    repo: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    path: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    created: Option<bool>,
    #[serde(default, deserialize_with = "lossy_opt")]
    artifact_error: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    diff: Option<String>,
}

#[derive(Default, Deserialize)]
struct ArtifactPreview {
    #[serde(default, deserialize_with = "lossy_opt")]
    error: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    offset: Option<u64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    next_offset: Option<u64>,
    #[serde(default, deserialize_with = "lossy_opt")]
    kind: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    mime: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    encoding: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    data: Option<String>,
    #[serde(default, deserialize_with = "lossy_opt")]
    unavailable: Option<bool>,
}

#[derive(Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum ToolArtifactsPluginAct {
    Read {
        run: RunId,
        id: String,
        offset: u64,
        encoding: PreviewEncoding,
    },
    OpenResource {
        run: RunId,
        resource_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        call_id: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        root: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        artifact_id: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct EditCard {
    call_id: String,
    tool: EditTool,
    owner: String,
    resource_id: String,
    display_path: String,
    root_label: String,
    added: u64,
    removed: u64,
    created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    unavailable: Option<String>,
    can_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct ArtifactRow {
    artifact_id: String,
    title: String,
    meta: String,
    size_bytes: u64,
    short_digest: String,
    kind: ArtifactKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    preview_text: Option<String>,
    preview_offset: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    selected: bool,
    can_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    owner: String,
    edits: Vec<EditCard>,
    artifact_count: usize,
    artifacts: Vec<ArtifactRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    grant_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selected_artifact: Option<String>,
}

#[allow(
    clippy::enum_variant_names,
    reason = "variant names mirror the snake_case Luau dispatch kind tags"
)]
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum ToolArtifactsAction {
    ToolArtifactsSelect {
        artifact_id: String,
    },
    ToolArtifactsPreview {
        artifact_id: String,
        offset: u64,
        encoding: PreviewEncoding,
    },
    ToolArtifactsOpenResource {
        resource_id: String,
    },
}

/// Plugin-owned `tool_artifacts` client surface.
pub struct ToolArtifactsSurface;

impl ClientSurface for ToolArtifactsSurface {
    fn key(&self) -> &'static str {
        "tool_artifacts"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (_, view, slots) = capture_view(host)?;
        let value = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::with_slots(value, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        match kind {
            "tool_artifacts_select"
            | "tool_artifacts_preview"
            | "tool_artifacts_open_resource" => {}
            _ => return false,
        }
        let Ok(action) =
            serde_json::from_value::<ToolArtifactsAction>(payload.clone())
        else {
            return false;
        };

        match action {
            ToolArtifactsAction::ToolArtifactsSelect { artifact_id } => {
                if !artifact_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view
                        .artifacts
                        .iter()
                        .any(|r| r.artifact_id == artifact_id)
                {
                    host.local_ui_set_raw(
                        UI_NAMESPACE,
                        &format!("{SELECTED_PREFIX}{}", run_id.0),
                        Value::String(artifact_id),
                    );
                }
            }
            ToolArtifactsAction::ToolArtifactsPreview {
                artifact_id,
                offset,
                encoding,
            } => {
                if !artifact_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                    && view.artifacts.iter().any(|r| {
                        r.artifact_id == artifact_id
                            && r.kind != ArtifactKind::Unavailable
                            && (offset == 0
                                || r.next_offset == Some(offset)
                                || offset < r.size_bytes)
                    })
                    && let Ok(payload) =
                        serde_json::to_value(ToolArtifactsPluginAct::Read {
                            run: run_id,
                            id: artifact_id,
                            offset,
                            encoding,
                        })
                {
                    host.emit_plugin_act(OWNER, payload);
                }
            }
            ToolArtifactsAction::ToolArtifactsOpenResource { resource_id } => {
                if !resource_id.is_empty()
                    && let Some((run_id, view, _)) = capture_view(host)
                {
                    if let Some(edit) = view.edits.iter().find(|e| {
                        e.can_open
                            && e.owner == OWNER
                            && e.resource_id == resource_id
                    }) {
                        if let Ok(payload) = serde_json::to_value(
                            ToolArtifactsPluginAct::OpenResource {
                                run: run_id,
                                resource_id: edit.resource_id.clone(),
                                call_id: Some(edit.call_id.clone()),
                                root: Some(edit.root_label.clone()),
                                path: Some(edit.display_path.clone()),
                                artifact_id: None,
                            },
                        ) {
                            host.emit_plugin_act(OWNER, payload);
                        }
                    } else if let Some(row) = view.artifacts.iter().find(|r| {
                        r.can_open
                            && r.kind != ArtifactKind::Unavailable
                            && r.artifact_id == resource_id
                    }) && let Ok(payload) = serde_json::to_value(
                        ToolArtifactsPluginAct::OpenResource {
                            run: run_id,
                            resource_id: row.artifact_id.clone(),
                            call_id: None,
                            root: None,
                            path: None,
                            artifact_id: Some(row.artifact_id.clone()),
                        },
                    ) {
                        host.emit_plugin_act(OWNER, payload);
                    }
                }
            }
        }

        true
    }
}

fn artifact_summary(grant: &ArtifactGrant) -> (String, String, String) {
    let summary = decode_artifact_summary(grant);
    let short_digest = short_prefix(grant.artifact.digest(), 8).to_owned();
    (
        display(&summary.title, MAX_PATH_BYTES),
        display(&summary.meta, MAX_PATH_BYTES),
        short_digest,
    )
}

fn is_host_or_store_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with(['/', '\\'])
        || trimmed.starts_with("~/")
        || trimmed.contains("/nix/store/")
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
        || trimmed.split(['/', '\\']).any(|seg| seg == "..")
}

fn sanitize_edit_path(raw: &str) -> String {
    let Some(trimmed) = trim_non_empty(raw) else {
        return "untitled".to_owned();
    };
    if is_host_or_store_path(trimmed) {
        return match parse_source_path(trimmed) {
            Some((base, Some(dir))) => {
                display(&format!("{dir}/{base}"), MAX_PATH_BYTES)
            }
            Some((base, None)) => display(&base, MAX_PATH_BYTES),
            None => "untitled".to_owned(),
        };
    }
    display(trimmed, MAX_PATH_BYTES)
}

fn sanitize_root_label(raw: Option<&str>, fallback: &str) -> String {
    let chosen = match raw.and_then(trim_non_empty) {
        Some(value) if is_host_or_store_path(value) => parse_source_path(value)
            .map(|(base, _)| base)
            .unwrap_or_else(|| fallback.to_owned()),
        Some(value) => value.to_owned(),
        None => fallback.to_owned(),
    };
    let clean = display(&chosen, MAX_ROOT_BYTES);
    if clean.is_empty() {
        "workspace".to_owned()
    } else {
        clean
    }
}

fn project_edit_card(
    card: &ToolCard,
    default_root: &str,
    slots: &mut Vec<MountedNativeSlot>,
) -> Option<EditCard> {
    let tool = match card.tool.as_str() {
        "edit" => EditTool::Edit,
        "write" => EditTool::Write,
        _ => return None,
    };
    if matches!(
        card.state,
        ToolState::Blocked { .. } | ToolState::Flagged { .. }
    ) {
        return None;
    }
    let args: EditArgs =
        serde_json::from_value(card.data.args.clone()).unwrap_or_default();
    let details: Option<EditDetails> = card
        .data
        .result
        .as_ref()
        .and_then(|r| r.details.as_ref())
        .map(|d| serde_json::from_value(d.clone()).unwrap_or_default());

    let raw_root = details
        .as_ref()
        .and_then(|d| d.root.as_deref().or(d.repo.as_deref()))
        .or_else(|| args.root.as_deref().or(args.repo.as_deref()));
    let root_label = sanitize_root_label(raw_root, default_root);

    let raw_path = details
        .as_ref()
        .and_then(|d| d.path.as_deref())
        .or(args.path.as_deref())
        .unwrap_or(&card.summary);
    let display_path = sanitize_edit_path(raw_path);
    let resource_id =
        format!("edit:{}:{root_label}:{display_path}", card.call_id);

    let (mut added, mut removed, mut created, mut can_open) =
        (0_u64, 0_u64, false, false);
    let (mut diff_slot_name, mut unavailable) = (None, None);

    if let Some(result) = card.data.result.as_ref() {
        if result.error {
            unavailable = Some(match trim_non_empty(&result.text) {
                Some(t) => display(t, MAX_ERROR_BYTES),
                None => "Edit failed".to_owned(),
            });
        } else if let Some(details) = details.as_ref() {
            created = details.created.unwrap_or(false);
            if let Some(err) =
                details.artifact_error.as_deref().and_then(trim_non_empty)
            {
                unavailable = Some(display(err, MAX_ERROR_BYTES));
            }
            if let Some(diff_text) = details.diff.as_deref() {
                if bounded_unified_within(
                    diff_text,
                    MAX_EDIT_DIFF_BYTES,
                    MAX_EDIT_DIFF_LINES,
                ) {
                    let (a, r) = diff::counts(&diff::parse(diff_text));
                    added = a as u64;
                    removed = r as u64;
                    let slot =
                        format!("native/tool-edit-diff/{}", card.call_id);
                    slots.push(MountedNativeSlot::keyed(
                        slot.clone(),
                        NativeSlot::Diff {
                            dom_key: format!("tool-edit-diff-{}", card.call_id),
                            label: format!(
                                "Diff for {display_path} ({root_label})"
                            ),
                            path: display_path.clone(),
                            unified: diff_text.to_owned(),
                            horizontal_scroll: false,
                        },
                    ));
                    diff_slot_name = Some(slot);
                } else {
                    unavailable =
                        Some("Diff is too large to display inline.".into());
                }
                can_open = true;
            } else if unavailable.is_none() {
                if trim_non_empty(&result.text).is_some() {
                    return None;
                }
                unavailable = Some("Diff unavailable.".into());
            }
        } else if trim_non_empty(&result.text).is_some() {
            return None;
        } else {
            unavailable = Some("Diff unavailable.".into());
        }
    }

    Some(EditCard {
        call_id: card.call_id.clone(),
        tool,
        owner: OWNER.to_owned(),
        resource_id,
        display_path,
        root_label,
        added,
        removed,
        created,
        diff_slot: diff_slot_name,
        unavailable,
        can_open,
    })
}

fn looks_like_image_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn capture_view(
    host: &dyn ClientSurfaceHost,
) -> Option<(RunId, View, Vec<MountedNativeSlot>)> {
    let run = host.active_run()?;
    let default_root = run.checkout.as_deref().unwrap_or("workspace");

    let mut slots = Vec::new();
    let edits: Vec<EditCard> = unique_tool_cards(&run, MAX_EDITS, |c| {
        matches!(c.tool.as_str(), "edit" | "write")
    })
    .into_iter()
    .filter_map(|card| project_edit_card(card, default_root, &mut slots))
    .collect();

    let tools_state: State = run.plugin_state(OWNER);
    let previews: BTreeMap<String, ArtifactPreview> = host
        .merged_plugin_ui(OWNER)
        .into_iter()
        .filter_map(|(k, v)| {
            k.strip_prefix(PREVIEW_PREFIX).map(|id| {
                (id.to_owned(), serde_json::from_value(v).unwrap_or_default())
            })
        })
        .collect();
    let stored_selected = host
        .local_ui_str(UI_NAMESPACE, &format!("{SELECTED_PREFIX}{}", run.id.0))
        .filter(|id| !id.is_empty());

    let grant_error = tools_state
        .error
        .as_deref()
        .and_then(trim_non_empty)
        .map(|e| display(e, MAX_ERROR_BYTES));

    let mut artifacts = Vec::new();
    let mut total_owned_grants = 0_usize;

    for (id, grant) in &tools_state.grants {
        if grant.owner_run_id != run.id.0.as_ref() || grant.artifact.id() != *id
        {
            continue;
        }
        total_owned_grants += 1;
        if artifacts.len() >= MAX_ARTIFACTS {
            continue;
        }

        let (title, meta, short_digest) = artifact_summary(grant);
        let preview = previews.get(id);
        let preview_error = preview
            .and_then(|p| p.error.as_deref())
            .and_then(trim_non_empty)
            .map(|s| display(s, MAX_ERROR_BYTES));
        let preview_offset = preview.and_then(|p| p.offset).unwrap_or(0);
        let next_offset = preview.and_then(|p| p.next_offset);
        let preview_kind = preview.and_then(|p| p.kind.as_deref());
        let preview_mime = preview.and_then(|p| p.mime.as_deref());
        let preview_encoding = preview.and_then(|p| p.encoding.as_deref());
        let preview_data = preview.and_then(|p| p.data.as_deref());
        let marked_unavailable = preview
            .is_some_and(|p| p.unavailable.unwrap_or(false))
            || preview_kind == Some("unavailable")
            || (grant.artifact.size_bytes() == 0
                && grant.source_complete == Some(false));

        let kind = if marked_unavailable {
            ArtifactKind::Unavailable
        } else if preview_kind == Some("image")
            || preview_mime.is_some_and(|m| m.starts_with("image/"))
            || looks_like_image_title(&title)
        {
            ArtifactKind::Image
        } else if preview_kind == Some("binary")
            || preview_encoding == Some("base64")
        {
            ArtifactKind::Binary
        } else {
            ArtifactKind::Text
        };

        let (preview_text, image_slot_name, error, can_open) = match kind {
            ArtifactKind::Unavailable => (
                None,
                None,
                preview_error
                    .or_else(|| Some("Artifact unavailable".to_owned())),
                false,
            ),
            ArtifactKind::Image => {
                let slot = format!("native/tool-artifact-image/{id}");
                slots.push(MountedNativeSlot::keyed(
                    slot.clone(),
                    NativeSlot::ImageBase64 {
                        artifact_id: id.clone(),
                        title: title.clone(),
                        base64: preview_data.map(str::to_owned),
                        error: preview_error.clone(),
                    },
                ));
                (None, Some(slot), preview_error, true)
            }
            ArtifactKind::Text | ArtifactKind::Binary => (
                preview_data
                    .filter(|d| !d.is_empty())
                    .map(|d| display(d, MAX_PREVIEW_BYTES)),
                None,
                preview_error,
                true,
            ),
        };

        artifacts.push(ArtifactRow {
            artifact_id: id.clone(),
            title,
            meta,
            size_bytes: grant.artifact.size_bytes(),
            short_digest,
            kind,
            preview_text,
            preview_offset,
            next_offset,
            image_slot: image_slot_name,
            error,
            selected: stored_selected.as_deref() == Some(id.as_str()),
            can_open,
        });
    }

    let selected_artifact = artifacts
        .iter()
        .find(|row| row.selected)
        .map(|row| row.artifact_id.clone());

    let view = View {
        run: run.id.0.to_string(),
        owner: OWNER.to_owned(),
        edits,
        artifact_count: total_owned_grants,
        artifacts,
        grant_error,
        selected_artifact,
    };
    Some((run.id, view, slots))
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::{CallData, CallResult};
    use serde_json::json;

    use super::*;

    fn edit_card(state: ToolState, result: Option<CallResult>) -> ToolCard {
        ToolCard {
            call_id: "c4".into(),
            tool: "edit".into(),
            summary: "crates/heiko-ai/src/retry.rs".into(),
            state,
            dropped: None,
            cut: None,
            size: 0,
            anchors: Vec::new(),
            data: std::sync::Arc::new(CallData {
                args: json!({ "path": "crates/heiko-ai/src/retry.rs" }),
                result,
                ..CallData::default()
            }),
        }
    }

    #[test]
    fn blocked_and_flagged_edits_skip_edit_card_projection() {
        let blocked = edit_card(
            ToolState::Blocked {
                plugin: "heiko-constitution".into(),
                reason: "Rule R2".into(),
            },
            Some(CallResult {
                text: "Blocked by Rule R2".into(),
                details: None,
                error: false,
            }),
        );
        let flagged = edit_card(
            ToolState::Flagged {
                plugin: "heiko-constitution".into(),
            },
            None,
        );
        let mut slots = Vec::new();
        assert!(
            project_edit_card(&blocked, "heiko-agent", &mut slots).is_none()
        );
        assert!(
            project_edit_card(&flagged, "heiko-agent", &mut slots).is_none()
        );
        assert!(slots.is_empty());
    }

    #[test]
    fn edit_without_diff_but_non_empty_text_skips_edit_card() {
        let card = edit_card(
            ToolState::Done { summary: None },
            Some(CallResult {
                text: "Blocked: library code returns errors; no unwrap or expect outside tests."
                    .into(),
                details: None,
                error: false,
            }),
        );
        let mut slots = Vec::new();
        assert!(project_edit_card(&card, "heiko-agent", &mut slots).is_none());
        assert!(slots.is_empty());
    }

    #[test]
    fn edit_without_diff_and_empty_text_keeps_diff_unavailable() {
        let card = edit_card(
            ToolState::Done { summary: None },
            Some(CallResult {
                text: String::new(),
                details: None,
                error: false,
            }),
        );
        let mut slots = Vec::new();
        let projected = project_edit_card(&card, "heiko-agent", &mut slots)
            .expect("edit card projected");
        assert_eq!(projected.unavailable.as_deref(), Some("Diff unavailable."));
    }
}
