//! Bounded host projection and native diff/image slot rendering for
//! `heiko-tools` edit cards and the Tools artifact inspector (#376).

use std::collections::BTreeMap;

use base64::Engine as _;
use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::diff;
use heiko_ui_kit_rune::theme::{Theme, Type, radius, text_style};
use heiko_ui_plugin::wire_dto::tools::{
    ToolsArtifactGrant,
    ToolsPluginState,
    parse_source_path,
};
use heiko_ui_state::{
    route::Route,
    view::ToolCard,
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, Pixels, SurfaceFit, el, text};
use serde::Serialize;
use serde_json::Value;

use super::{
    bool_field,
    define_slot_mounts,
    diff_scroll_box,
    non_empty_str,
    str_field,
    trim_non_empty,
    u64_field,
    unique_tool_cards,
};
use crate::{
    format::resolve_run_repository_names,
    shell::luau_root::{
        display_capped as display,
        plugin_helpers::{local_ui_str, merged_plugin_ui},
    },
    state::RuneShellState,
};

pub(crate) const OWNER: &str = "heiko-tools";
pub(crate) const UI_NAMESPACE: &str = "heiko-tool-artifacts";
pub(crate) const SELECTED_PREFIX: &str = "selected:";

const MAX_EDITS: usize = 128;
const MAX_ARTIFACTS: usize = 64;
const MAX_PREVIEW_BYTES: usize = 4096;
const MAX_DIFF_BYTES: usize = 256 * 1024;
const MAX_DIFF_LINES: usize = 4_000;
const PREVIEW_PREFIX: &str = "preview/";
const MAX_ROOT_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 160;
const MAX_ERROR_BYTES: usize = 240;
const MAX_IMAGE_WIDTH: u32 = 8192;
const MAX_IMAGE_HEIGHT: u32 = 8192;
const MAX_IMAGE_ALLOC: u64 = 32 * 1024 * 1024;
const THUMBNAIL_W: u32 = 320;
const THUMBNAIL_H: u32 = 200;

heiko_ui_client::define_str_enum! {
    pub(crate) enum EditTool {
        Edit => "edit",
        Write => "write",
    }
}

heiko_ui_client::define_str_enum! {
    pub(crate) enum ArtifactKind {
        Text => "text",
        Image => "image",
        Binary => "binary",
        Unavailable => "unavailable",
    }
}

heiko_ui_client::define_str_enum! {
    pub(crate) enum PreviewEncoding {
        Utf8 => "utf8",
        Base64 => "base64",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct EditCard {
    pub(crate) call_id: String,
    pub(crate) tool: EditTool,
    pub(crate) owner: String,
    pub(crate) resource_id: String,
    pub(crate) display_path: String,
    pub(crate) root_label: String,
    pub(crate) added: u64,
    pub(crate) removed: u64,
    pub(crate) created: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diff_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) unavailable: Option<String>,
    pub(crate) can_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct ArtifactRow {
    pub(crate) artifact_id: String,
    pub(crate) title: String,
    pub(crate) meta: String,
    pub(crate) size_bytes: u64,
    pub(crate) short_digest: String,
    pub(crate) kind: ArtifactKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) preview_text: Option<String>,
    pub(crate) preview_offset: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_offset: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) image_slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    pub(crate) selected: bool,
    pub(crate) can_open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) run: String,
    pub(crate) owner: String,
    pub(crate) edits: Vec<EditCard>,
    pub(crate) artifact_count: usize,
    pub(crate) artifacts: Vec<ArtifactRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) grant_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) selected_artifact: Option<String>,
}

#[derive(Clone, PartialEq, Eq)]
struct DecodedImage {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
enum NativeSlot {
    EditDiff {
        call_id: String,
        path: String,
        root_label: String,
        diff_text: String,
    },
    ArtifactImage {
        artifact_id: String,
        title: String,
        image: Option<DecodedImage>,
        error: Option<String>,
    },
}

define_slot_mounts!(ToolArtifacts);

#[derive(PartialEq)]
pub(crate) struct ToolArtifacts {
    pub(crate) run_id: RunId,
    pub(crate) view: View,
    slots: BTreeMap<String, NativeSlot>,
}

fn artifact_summary(grant: &ToolsArtifactGrant) -> (String, String, String) {
    let summary = heiko_ui_plugin::wire_dto::tools::artifact_summary(
        &grant.artifact.id,
        &grant.artifact.digest,
        grant.artifact.size_bytes,
        &grant.source,
        grant.source_complete,
    );
    let short_digest = heiko_ui_plugin::wire_dto::tools::short_prefix(
        &grant.artifact.digest,
        8,
    )
    .to_owned();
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
    slots: &mut BTreeMap<String, NativeSlot>,
) -> Option<EditCard> {
    let tool = match card.tool.as_str() {
        "edit" => EditTool::Edit,
        "write" => EditTool::Write,
        _ => return None,
    };
    let args = &card.data.args;
    let details = card.data.result.as_ref().and_then(|r| r.details.as_ref());

    let raw_root = details
        .and_then(|d| str_field(d, "root").or_else(|| str_field(d, "repo")))
        .or_else(|| {
            str_field(args, "root").or_else(|| str_field(args, "repo"))
        });
    let root_label = sanitize_root_label(raw_root, default_root);

    let raw_path = details
        .and_then(|d| str_field(d, "path"))
        .or_else(|| str_field(args, "path"))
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
        } else if let Some(details) = result.details.as_ref() {
            created = bool_field(details, "created");
            if let Some(err) = non_empty_str(details, "artifact_error") {
                unavailable = Some(display(err, MAX_ERROR_BYTES));
            }
            if let Some(diff_text) = str_field(details, "diff") {
                let in_bounds = diff_text.len() <= MAX_DIFF_BYTES
                    && diff_text.lines().take(MAX_DIFF_LINES + 1).count()
                        <= MAX_DIFF_LINES;
                if in_bounds {
                    let (a, r) = diff::counts(&diff::parse(diff_text));
                    added = a as u64;
                    removed = r as u64;
                    let slot =
                        format!("native/tool-edit-diff/{}", card.call_id);
                    slots.insert(
                        slot.clone(),
                        NativeSlot::EditDiff {
                            call_id: card.call_id.clone(),
                            path: display_path.clone(),
                            root_label: root_label.clone(),
                            diff_text: diff_text.to_owned(),
                        },
                    );
                    diff_slot_name = Some(slot);
                } else {
                    unavailable =
                        Some("Diff is too large to display inline.".into());
                }
                can_open = true;
            } else if unavailable.is_none() {
                unavailable = Some("Diff unavailable.".into());
            }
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

fn decode_image_preview(encoded: &str) -> Option<DecodedImage> {
    let raw = base64::engine::general_purpose::STANDARD
        .decode(encoded.trim())
        .ok()?;
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&raw))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_WIDTH);
    limits.max_image_height = Some(MAX_IMAGE_HEIGHT);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    reader.limits(limits);
    let rgba = reader
        .decode()
        .ok()?
        .thumbnail(THUMBNAIL_W, THUMBNAIL_H)
        .into_rgba8();
    Some(DecodedImage {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

impl ToolArtifacts {
    pub(crate) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let Route::Run(_) = workspace.route() else {
            return None;
        };
        let selected = workspace.selected_client_run();
        let run = selected.run()?;
        let repo_names = resolve_run_repository_names(
            &run.repos,
            &workspace.synced.catalog.repos,
        );
        let default_root = repo_names
            .first()
            .map(String::as_str)
            .unwrap_or("workspace");

        let mut slots = BTreeMap::new();
        let edits: Vec<EditCard> = unique_tool_cards(run, MAX_EDITS, |c| {
            matches!(c.tool.as_str(), "edit" | "write")
        })
        .into_iter()
        .filter_map(|card| project_edit_card(card, default_root, &mut slots))
        .collect();

        let tools_state: ToolsPluginState = run
            .plugin_states
            .get(OWNER)
            .and_then(|raw| serde_json::from_value(raw.json().clone()).ok())
            .unwrap_or_default();
        let previews: BTreeMap<String, Value> =
            merged_plugin_ui(state, workspace, OWNER)
                .into_iter()
                .filter_map(|(k, v)| {
                    k.strip_prefix(PREVIEW_PREFIX).map(|id| (id.to_owned(), v))
                })
                .collect();
        let stored_selected = local_ui_str(
            state,
            UI_NAMESPACE,
            &format!("{SELECTED_PREFIX}{}", run.id.0),
        )
        .filter(|id| !id.is_empty());

        let grant_error = tools_state
            .error
            .as_deref()
            .and_then(trim_non_empty)
            .map(|e| display(e, MAX_ERROR_BYTES));

        let mut artifacts = Vec::new();
        let mut total_owned_grants = 0_usize;

        for (id, grant) in &tools_state.grants {
            if grant.owner_run_id != run.id.0.as_ref()
                || grant.artifact.id != *id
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
                .and_then(|v| non_empty_str(v, "error"))
                .map(|s| display(s, MAX_ERROR_BYTES));
            let preview_offset =
                preview.and_then(|v| u64_field(v, "offset")).unwrap_or(0);
            let next_offset = preview.and_then(|v| u64_field(v, "next_offset"));
            let preview_kind = preview.and_then(|v| str_field(v, "kind"));
            let preview_mime = preview.and_then(|v| str_field(v, "mime"));
            let preview_encoding =
                preview.and_then(|v| str_field(v, "encoding"));
            let preview_data = preview.and_then(|v| str_field(v, "data"));
            let marked_unavailable = preview
                .is_some_and(|v| bool_field(v, "unavailable"))
                || preview_kind == Some("unavailable")
                || (grant.artifact.size_bytes == 0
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
                    slots.insert(
                        slot.clone(),
                        NativeSlot::ArtifactImage {
                            artifact_id: id.clone(),
                            title: title.clone(),
                            image: preview_data.and_then(decode_image_preview),
                            error: preview_error.clone(),
                        },
                    );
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
                size_bytes: grant.artifact.size_bytes,
                short_digest,
                kind,
                preview_text,
                preview_offset,
                next_offset,
                image_slot: image_slot_name,
                error,
                selected: stored_selected == Some(id.as_str()),
                can_open,
            });
        }

        let selected_artifact = artifacts
            .iter()
            .find(|row| row.selected)
            .map(|row| row.artifact_id.clone());

        Some(Self {
            run_id: run.id.clone(),
            view: View {
                run: run.id.0.to_string(),
                owner: OWNER.to_owned(),
                edits,
                artifact_count: total_owned_grants,
                artifacts,
                grant_error,
                selected_artifact,
            },
            slots,
        })
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        mounts: &Mounts,
    ) -> Option<El> {
        let slot = self.slots.get(mounts.slot_for_mount(mount)?)?;
        let t = Theme::heiko();
        match slot {
            NativeSlot::EditDiff {
                call_id,
                path,
                root_label,
                diff_text,
            } => Some(diff_scroll_box(
                format!("tool-edit-diff-{call_id}"),
                format!("Diff for {path} ({root_label})"),
                false,
                diff_text,
                path,
                &t,
            )),
            NativeSlot::ArtifactImage {
                artifact_id,
                title,
                image,
                error,
            } => {
                let key = format!("tool-artifact-image-{artifact_id}");
                if let Some(img) = image {
                    let pixels = Pixels::from_rgba(
                        img.width,
                        img.height,
                        img.rgba.clone(),
                    );
                    Some(
                        el().key(key)
                            .role("img")
                            .label(format!("Image preview for {title}"))
                            .w_full()
                            .max_w(320.0)
                            .h(160.0)
                            .radius(radius::CONTROL)
                            .pixels_fit(&pixels, SurfaceFit::Fit),
                    )
                } else {
                    let caption = if error.is_some() {
                        "Image preview unavailable"
                    } else {
                        "Preview image to view"
                    };
                    Some(
                        text(caption)
                            .key(key)
                            .font(text_style(Type::CAPTION))
                            .color(t.dim),
                    )
                }
            }
        }
    }
}
