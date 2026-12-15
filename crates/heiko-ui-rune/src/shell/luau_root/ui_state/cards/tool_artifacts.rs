#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and actions for `heiko-tools` edit/write cards and the
    // Tools artifact inspector (#376).

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

    /// Canonical plugin owner for tool edit cards and artifact grants.
    pub const OWNER: &str = "heiko-tools";

    pub const MAX_EDITS: usize = 128;
    pub const MAX_ARTIFACTS: usize = 64;
    pub const MAX_PREVIEW_BYTES: usize = 4096;
    pub const MAX_DIFF_BYTES: usize = 256 * 1024;
    pub const MAX_DIFF_LINES: usize = 4_000;

    heiko_ui_client::define_slot_prefix!(
        /// Prefix for reserved native unified-diff child slots on `edit`/`write` cards.
        DIFF_SLOT_PREFIX = "native/tool-edit-diff/";
        /// Reserved native child slot name for an `edit` or `write` tool card diff.
        diff_slot(call_id)
    );

    heiko_ui_client::define_slot_prefix!(
        /// Prefix for reserved native image preview child slots on image artifacts.
        IMAGE_SLOT_PREFIX = "native/tool-artifact-image/";
        /// Reserved native child slot name for an image artifact preview.
        image_slot(artifact_id)
    );

    heiko_ui_client::define_str_enum! {
        pub enum EditTool {
            Edit => "edit",
            Write => "write",
        }
    }

    heiko_ui_client::define_str_enum! {
        pub enum ArtifactKind {
            Text => "text",
            Image => "image",
            Binary => "binary",
            Unavailable => "unavailable",
        }
    }

    heiko_ui_client::define_str_enum! {
        pub enum PreviewEncoding {
            Utf8 => "utf8",
            Base64 => "base64",
        }
    }

    /// Bounded transcript edit/write card projected from `heiko-tools`.
    ///
    /// The actual diff hunks stay on the native side behind [`Self::diff_slot`] so
    /// large diffs are never expanded into untrusted Luau plans.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct EditCard {
        pub call_id: String,
        pub tool: EditTool,
        pub owner: String,
        pub resource_id: String,
        pub display_path: String,
        pub root_label: String,
        pub added: u64,
        pub removed: u64,
        pub created: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub diff_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub unavailable: Option<String>,
        pub can_open: bool,
    }

    /// Compact inspector row for one granted artifact.
    ///
    /// Exposes only the compact basename/title, human size, and 8-char digest;
    /// raw host paths, `/nix/store/...` prefixes, full 64-char digests, and raw
    /// binary blobs are never serialized into this view.
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct ArtifactRow {
        pub artifact_id: String,
        pub revision: String,
        pub title: String,
        pub meta: String,
        pub size_bytes: u64,
        pub short_digest: String,
        pub kind: ArtifactKind,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub preview_text: Option<String>,
        pub preview_offset: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub next_offset: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub image_slot: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        pub selected: bool,
        pub can_open: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub run: String,
        pub revision: String,
        pub owner: String,
        pub edits: Vec<EditCard>,
        pub artifact_count: usize,
        pub artifacts: Vec<ArtifactRow>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub grant_error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub selected_artifact: Option<String>,
    }
}
// Bounded host projection, native diff/image slot rendering, and
// revision-pinned action dispatch for `heiko-tools` edit cards and the Tools
// artifact inspector (#376).
use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use heiko_agent::tool::RunId;
use heiko_ui_client::binding::MountId;
use heiko_ui_data::diff;
use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, Type, radius, sp, text_style},
};
use heiko_ui_plugin::wire_dto::tools::{
    ToolsArtifactGrant,
    ToolsPluginState,
    parse_source_path,
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard},
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, Pixels, SurfaceFit, col, el, text};
use serde_json::{Value, json};
pub(crate) use types::*;

use crate::{
    bridge::resolve_run_repository_names,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{emit_plugin_act, local_ui_set_raw, local_ui_str},
    },
    state::RuneShellState,
};

const PREVIEW_PREFIX: &str = "preview/";
const UI_NAMESPACE: &str = "heiko-tool-artifacts";
const SELECTED_PREFIX: &str = "selected:";
const MAX_ROOT_BYTES: usize = 64;
const MAX_PATH_BYTES: usize = 160;
const MAX_ERROR_BYTES: usize = 240;
const MAX_IMAGE_WIDTH: u32 = 8192;
const MAX_IMAGE_HEIGHT: u32 = 8192;
const MAX_IMAGE_ALLOC: u64 = 32 * 1024 * 1024;
const THUMBNAIL_W: u32 = 320;
const THUMBNAIL_H: u32 = 200;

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

/// Native mount-id table for reserved `tool_artifacts` diff and image slots.
#[derive(Default)]
pub(crate) struct Mounts {
    slot_ids: crate::shell::luau_root::slot_mounts::SlotIds,
}

impl Mounts {
    pub(crate) fn clear(&mut self) {
        self.slot_ids.clear();
    }

    pub(crate) fn sync_slots(&mut self, slice: Option<&ToolArtifacts>) {
        match slice {
            Some(slice) => {
                self.slot_ids.sync(slice.slots.keys().map(String::as_str))
            }
            None => self.slot_ids.clear(),
        }
    }

    pub(crate) fn slot_mounts(
        &self,
    ) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.slot_ids.iter()
    }

    fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.slot_ids.slot_for_mount(mount)
    }
}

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
    trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with("~/")
        || trimmed.contains("/nix/store/")
        || (trimmed.len() >= 2
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':')
        || trimmed.split(['/', '\\']).any(|seg| seg == "..")
}

fn sanitize_edit_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "untitled".to_owned();
    }
    if is_host_or_store_path(trimmed) {
        if let Some((basename, parent)) = parse_source_path(trimmed) {
            return match parent {
                Some(dir) => {
                    display(&format!("{dir}/{basename}"), MAX_PATH_BYTES)
                }
                None => display(&basename, MAX_PATH_BYTES),
            };
        }
        return "untitled".to_owned();
    }
    display(trimmed, MAX_PATH_BYTES)
}

fn sanitize_root_label(raw: Option<&str>, fallback: &str) -> String {
    let candidate = raw.map(str::trim).filter(|s| !s.is_empty());
    let chosen = match candidate {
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

fn diff_within_bounds(diff_text: &str) -> bool {
    diff_text.len() <= MAX_DIFF_BYTES
        && diff_text.lines().take(MAX_DIFF_LINES + 1).count() <= MAX_DIFF_LINES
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
    let details = card
        .data
        .result
        .as_ref()
        .and_then(|res| res.details.as_ref());

    let raw_root = details
        .and_then(|d| {
            d.get("root")
                .or_else(|| d.get("repo"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            args.get("root")
                .or_else(|| args.get("repo"))
                .and_then(Value::as_str)
        });
    let root_label = sanitize_root_label(raw_root, default_root);

    let raw_path = details
        .and_then(|d| d.get("path").and_then(Value::as_str))
        .or_else(|| args.get("path").and_then(Value::as_str))
        .unwrap_or(&card.summary);
    let display_path = sanitize_edit_path(raw_path);
    let resource_id =
        format!("edit:{}:{root_label}:{display_path}", card.call_id);

    let mut added = 0_u64;
    let mut removed = 0_u64;
    let mut created = false;
    let mut diff_slot_name = None;
    let mut unavailable = None;
    let mut can_open = false;

    if let Some(result) = card.data.result.as_ref() {
        if result.error {
            let reason = if result.text.trim().is_empty() {
                "Edit failed".to_owned()
            } else {
                display(result.text.trim(), MAX_ERROR_BYTES)
            };
            unavailable = Some(reason);
        } else if let Some(details) = result.details.as_ref() {
            created =
                details.get("created").and_then(Value::as_bool) == Some(true);
            if let Some(err) = details
                .get("artifact_error")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
            {
                unavailable = Some(display(err.trim(), MAX_ERROR_BYTES));
            }
            if let Some(diff_text) = details.get("diff").and_then(Value::as_str)
            {
                if diff_within_bounds(diff_text) {
                    let parsed = diff::parse(diff_text);
                    let (a, r) = diff::counts(&parsed);
                    added = a as u64;
                    removed = r as u64;
                    let slot = diff_slot(&card.call_id);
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
                    can_open = true;
                } else {
                    unavailable =
                        Some("Diff is too large to display inline.".into());
                    can_open = true;
                }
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
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".gif")
        || lower.ends_with(".webp")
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

fn read_tools_state(run: &RunView) -> Option<ToolsPluginState> {
    let raw = run.plugin_states.get(OWNER)?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn read_previews(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
) -> BTreeMap<String, Value> {
    let mut previews = BTreeMap::new();
    for (key, value) in workspace.synced.ui_state.of(OWNER) {
        if let Some(id) = key.strip_prefix(PREVIEW_PREFIX) {
            previews.insert(id.to_owned(), value.clone());
        }
    }
    if let Some(local) = state.local_plugin_ui.get(OWNER) {
        for (key, value) in local {
            if let Some(id) = key.strip_prefix(PREVIEW_PREFIX) {
                previews.insert(id.to_owned(), value.clone());
            }
        }
    }
    previews
}

fn selected_key(run_id: &RunId) -> String {
    format!("{SELECTED_PREFIX}{}", run_id.0)
}

fn read_selected_artifact(
    state: &RuneShellState,
    run_id: &RunId,
) -> Option<String> {
    local_ui_str(state, UI_NAMESPACE, &selected_key(run_id))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn write_selected_artifact(
    state: &mut RuneShellState,
    run_id: &RunId,
    artifact_id: &str,
) {
    local_ui_set_raw(
        state,
        UI_NAMESPACE,
        selected_key(run_id),
        Value::String(artifact_id.to_owned()),
    );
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
        let project = workspace.active_project_id();
        let repo_names = resolve_run_repository_names(
            &run.repos,
            &workspace.synced.catalog.repos,
        );
        let default_root = repo_names
            .first()
            .map(String::as_str)
            .unwrap_or("workspace");

        let mut slots = BTreeMap::new();
        let mut edits = Vec::new();
        let mut seen_calls = BTreeSet::new();
        for item in &run.items {
            if edits.len() >= MAX_EDITS {
                break;
            }
            let Item::Tool(card) = item else {
                continue;
            };
            if !matches!(card.tool.as_str(), "edit" | "write") {
                continue;
            }
            if !seen_calls.insert(card.call_id.clone()) {
                continue;
            }
            if let Some(edit) =
                project_edit_card(card, default_root, &mut slots)
            {
                edits.push(edit);
            }
        }

        let tools_state = read_tools_state(run).unwrap_or_default();
        let previews = read_previews(state, workspace);
        let stored_selected = read_selected_artifact(state, &run.id);

        let grant_error = tools_state
            .error
            .as_deref()
            .filter(|e| !e.trim().is_empty())
            .map(|e| display(e.trim(), MAX_ERROR_BYTES));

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
                .and_then(|v| v.get("error"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(|s| display(s.trim(), MAX_ERROR_BYTES));
            let preview_offset = preview
                .and_then(|v| v.get("offset"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let next_offset = preview
                .and_then(|v| v.get("next_offset"))
                .and_then(Value::as_u64);
            let preview_kind =
                preview.and_then(|v| v.get("kind")).and_then(Value::as_str);
            let preview_mime =
                preview.and_then(|v| v.get("mime")).and_then(Value::as_str);
            let preview_encoding = preview
                .and_then(|v| v.get("encoding"))
                .and_then(Value::as_str);
            let preview_data =
                preview.and_then(|v| v.get("data")).and_then(Value::as_str);
            let marked_unavailable = preview
                .and_then(|v| v.get("unavailable"))
                .and_then(Value::as_bool)
                == Some(true)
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
                    let slot = image_slot(id);
                    let decoded = preview_data.and_then(decode_image_preview);
                    slots.insert(
                        slot.clone(),
                        NativeSlot::ArtifactImage {
                            artifact_id: id.clone(),
                            title: title.clone(),
                            image: decoded,
                            error: preview_error.clone(),
                        },
                    );
                    (None, Some(slot), preview_error, true)
                }
                ArtifactKind::Text | ArtifactKind::Binary => {
                    let text = preview_data
                        .filter(|d| !d.is_empty())
                        .map(|d| display(d, MAX_PREVIEW_BYTES));
                    (text, None, preview_error, true)
                }
            };

            let selected = stored_selected.as_deref() == Some(id.as_str());
            let row_revision = digest((
                run.id.0.as_ref(),
                id,
                &grant.artifact.digest,
                grant.artifact.size_bytes,
                kind,
                preview_offset,
                next_offset,
                &error,
                selected,
            ));

            artifacts.push(ArtifactRow {
                artifact_id: id.clone(),
                revision: row_revision,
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
                selected,
                can_open,
            });
        }

        let selected_artifact = artifacts
            .iter()
            .find(|row| row.selected)
            .map(|row| row.artifact_id.clone());

        let run_str = run.id.0.to_string();
        let revision = digest((
            project.as_ref().map(|p| p.as_str()),
            &run_str,
            OWNER,
            &edits,
            total_owned_grants,
            &artifacts,
            &grant_error,
            &selected_artifact,
        ));

        let view = View {
            run: run_str,
            revision,
            owner: OWNER.to_owned(),
            edits,
            artifact_count: total_owned_grants,
            artifacts,
            grant_error,
            selected_artifact,
        };

        Some(Self {
            run_id: run.id.clone(),
            view,
            slots,
        })
    }

    pub(crate) fn draw_mount(
        &self,
        mount: MountId,
        mounts: &Mounts,
    ) -> Option<El> {
        let slot_name = mounts.slot_for_mount(mount)?;
        let slot = self.slots.get(slot_name)?;
        let t = Theme::heiko();
        match slot {
            NativeSlot::EditDiff {
                call_id,
                path,
                root_label,
                diff_text,
            } => Some(
                col()
                    .key(format!("tool-edit-diff-{call_id}"))
                    .role("region")
                    .label(format!("Diff for {path} ({root_label})"))
                    .w_full()
                    .min_w(0.0)
                    .max_h(sp(96.0))
                    .scroll(Default::default())
                    .child(unified_diff(diff_text, Some(path), &t)),
            ),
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
