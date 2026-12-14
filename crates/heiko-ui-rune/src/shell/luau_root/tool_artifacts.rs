//! Bounded host projection, native diff/image slot rendering, and
//! revision-pinned action dispatch for `heiko-tools` edit cards and the Tools
//! artifact inspector (#376).

use std::collections::{BTreeMap, BTreeSet};

use base64::Engine as _;
use heiko_agent::tool::RunId;
use heiko_ui_client::{
    binding::MountId,
    tool_artifacts::{
        Action,
        ArtifactKind,
        ArtifactRow,
        Binding,
        EditCard,
        EditTool,
        MAX_ARTIFACTS,
        MAX_DIFF_BYTES,
        MAX_DIFF_LINES,
        MAX_EDITS,
        MAX_PREVIEW_BYTES,
        OWNER,
        View,
        diff_slot,
        image_slot,
    },
};
use heiko_ui_data::diff;
use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, Type, radius, sp, text_style},
};
use heiko_ui_state::{
    route::Route,
    view::{Item, RunView, ToolCard},
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use rune::{El, Pixels, SurfaceFit, col, el, text};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::{bridge::resolve_run_repository_names, state::RuneShellState};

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

/// Mirror of `heiko_tools::artifact_grant::ArtifactMetadata` without coupling
/// `heiko-ui-rune` directly to the plugin crate.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct ToolsArtifactMetadata {
    id: String,
    digest: String,
    size_bytes: u64,
}

/// Mirror of `heiko_tools::artifact_grant::ArtifactGrant`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct ToolsArtifactGrant {
    artifact: ToolsArtifactMetadata,
    owner_run_id: String,
    source: String,
    #[serde(default)]
    source_complete: Option<bool>,
}

/// Mirror of `heiko_tools::ui::State`.
#[derive(Debug, Default, Clone, PartialEq, Eq, Deserialize)]
struct ToolsPluginState {
    #[serde(default)]
    grants: BTreeMap<String, ToolsArtifactGrant>,
    #[serde(default)]
    error: Option<String>,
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

/// Native mount-id table for reserved `tool_artifacts` diff and image slots.
#[derive(Default)]
pub(super) struct Mounts {
    slot_ids: BTreeMap<String, MountId>,
}

impl Mounts {
    pub(super) fn clear(&mut self) {
        self.slot_ids.clear();
    }

    pub(super) fn sync_slots(&mut self, slice: Option<&ToolArtifacts>) {
        let Some(slice) = slice else {
            self.slot_ids.clear();
            return;
        };
        self.slot_ids
            .retain(|slot, _| slice.slots.contains_key(slot));
        for slot in slice.slots.keys() {
            if !self.slot_ids.contains_key(slot)
                && let Ok(id) = MountId::allocate()
            {
                self.slot_ids.insert(slot.clone(), id);
            }
        }
    }

    pub(super) fn slot_mounts(
        &self,
    ) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.slot_ids.iter().map(|(slot, id)| (slot.clone(), *id))
    }

    fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.slot_ids
            .iter()
            .find_map(|(slot, id)| (*id == mount).then_some(slot.as_str()))
    }
}

#[derive(PartialEq)]
pub(super) struct ToolArtifacts {
    pub(super) run_id: RunId,
    pub(super) view: View,
    slots: BTreeMap<String, NativeSlot>,
}

fn short_prefix(text: &str, max_chars: usize) -> &str {
    match text.char_indices().nth(max_chars) {
        Some((idx, _)) => &text[..idx],
        None => text,
    }
}

fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.;
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / KB;
    let mb = kb / KB;
    if (kb * 10.).round() < 100. {
        format!("{kb:.1} KB")
    } else if kb.round() < KB {
        format!("{kb:.0} KB")
    } else if (mb * 10.).round() < KB * 10. {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} GB", mb / KB)
    }
}

fn strip_nix_store_hash(segment: &str) -> Option<&str> {
    let (hash, rest) = segment.split_once('-')?;
    (hash.len() == 32
        && hash.bytes().all(|b| b.is_ascii_alphanumeric())
        && !rest.is_empty())
    .then_some(rest)
}

fn extract_http_context(source: &str) -> Option<String> {
    let (method, url) = if let Some(rest) = source.strip_prefix("http ") {
        let (method, url) = rest.split_once(' ')?;
        (Some(method.trim()), url.trim())
    } else if source.starts_with("http://") || source.starts_with("https://") {
        (None, source)
    } else {
        return None;
    };
    let host = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("")
        .trim();
    match (method.filter(|m| !m.is_empty()), host.is_empty()) {
        (Some(m), false) => Some(format!("{m} {host}")),
        (Some(m), true) => Some(m.to_owned()),
        (None, false) => Some(host.to_owned()),
        (None, true) => None,
    }
}

/// Faithful port of `heiko_tools::ui::decode::parse_source_path`: extracts only
/// a safe basename and optional non-host parent directory, stripping
/// `/nix/store/<hash>-` and host root prefixes.
fn parse_source_path(source: &str) -> Option<(String, Option<String>)> {
    if source.is_empty()
        || source.starts_with("http ")
        || source.starts_with("http://")
        || source.starts_with("https://")
    {
        return None;
    }
    let looks_like_path = source.contains('/')
        || source.contains('\\')
        || (!source.chars().any(char::is_whitespace)
            && source.rsplit_once('.').is_some_and(|(stem, ext)| {
                !stem.is_empty() && !ext.is_empty()
            }));
    if !looks_like_path {
        return None;
    }
    let segments: Vec<&str> = source
        .split(['/', '\\'])
        .filter(|seg| !seg.is_empty() && *seg != ".")
        .collect();
    if segments.is_empty() {
        return None;
    }
    if segments.len() >= 3 && segments[0] == "nix" && segments[1] == "store" {
        return if segments.len() == 3 {
            let name = strip_nix_store_hash(segments[2]).unwrap_or(segments[2]);
            Some((name.to_owned(), None))
        } else {
            let basename = *segments.last()?;
            let parent = (segments.len() >= 5)
                .then(|| segments[segments.len() - 2])
                .filter(|dir| {
                    !dir.is_empty() && *dir != ".." && dir.chars().count() <= 24
                })
                .map(str::to_owned);
            Some((basename.to_owned(), parent))
        };
    }
    let basename = *segments.last()?;
    let parent = (segments.len() >= 2)
        .then(|| segments[segments.len() - 2])
        .filter(|dir| {
            !matches!(
                *dir,
                "" | "."
                    | ".."
                    | "home"
                    | "Users"
                    | "tmp"
                    | "var"
                    | "root"
                    | "private"
            ) && dir.chars().count() <= 24
        })
        .map(str::to_owned);
    Some((basename.to_owned(), parent))
}

/// Faithful port of `heiko_tools::ui::decode::artifact_summary`: compact
/// basename + size + 8-char hash only.
fn artifact_summary(grant: &ToolsArtifactGrant) -> (String, String, String) {
    let short_id = short_prefix(&grant.artifact.id, 8);
    let short_digest = short_prefix(&grant.artifact.digest, 8).to_owned();
    let source = grant.source.trim();
    let (title, context) = match parse_source_path(source) {
        Some((basename, parent)) => (basename, parent),
        None => {
            let title = format!("Artifact {short_id}");
            let context = extract_http_context(source).or_else(|| {
                (!source.is_empty()
                    && source != "unknown"
                    && source.chars().count() <= 24)
                    .then(|| source.to_owned())
            });
            (title, context)
        }
    };
    let mut parts = vec![format_size(grant.artifact.size_bytes)];
    if !short_digest.is_empty() {
        parts.push(short_digest.clone());
    }
    if let Some(ctx) = context {
        parts.push(ctx);
    }
    if grant.source_complete == Some(false) {
        parts.push("incomplete".into());
    }
    (
        display(&title, MAX_PATH_BYTES),
        display(&parts.join(" · "), MAX_PATH_BYTES),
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
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&selected_key(run_id)))
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

fn write_selected_artifact(
    state: &mut RuneShellState,
    run_id: &RunId,
    artifact_id: &str,
) {
    state
        .local_plugin_ui
        .entry(UI_NAMESPACE)
        .or_default()
        .insert(selected_key(run_id), Value::String(artifact_id.to_owned()));
}

impl ToolArtifacts {
    pub(super) fn capture(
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

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(self, state: &mut RuneShellState, binding: &Binding) {
        let live = {
            let state_ref: &RuneShellState = &*state;
            state_ref.with_workspace(|ws| Self::capture(state_ref, ws))
        };
        let Some(live) = live else {
            return;
        };
        if live.run_id != self.run_id || !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::SelectArtifact { artifact_id } => {
                write_selected_artifact(state, &live.run_id, artifact_id);
            }
            Action::PreviewArtifact {
                artifact_id,
                offset,
                encoding,
            } => {
                state.pending_workspace_events.push(
                    WorkspaceEvent::PluginAct {
                        plugin: OWNER.to_owned(),
                        action: json!({
                            "action": "read",
                            "run": live.run_id,
                            "id": artifact_id,
                            "offset": offset,
                            "encoding": encoding.as_str(),
                        }),
                        asker: None,
                        setup_scope: None,
                        request: None,
                    },
                );
            }
            Action::OpenResource { resource_id } => {
                if let Some(edit) = live.view.edits.iter().find(|edit| {
                    edit.can_open && edit.resource_id == *resource_id
                }) {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::PluginAct {
                            plugin: OWNER.to_owned(),
                            action: json!({
                                "action": "open_resource",
                                "run": live.run_id,
                                "resource_id": edit.resource_id,
                                "call_id": edit.call_id,
                                "root": edit.root_label,
                                "path": edit.display_path,
                            }),
                            asker: None,
                            setup_scope: None,
                            request: None,
                        },
                    );
                } else if let Some(row) = live.view.artifacts.iter().find(|r| {
                    r.can_open
                        && r.kind != ArtifactKind::Unavailable
                        && r.artifact_id == *resource_id
                }) {
                    state.pending_workspace_events.push(
                        WorkspaceEvent::PluginAct {
                            plugin: OWNER.to_owned(),
                            action: json!({
                                "action": "open_resource",
                                "run": live.run_id,
                                "resource_id": row.artifact_id,
                                "artifact_id": row.artifact_id,
                            }),
                            asker: None,
                            setup_scope: None,
                            request: None,
                        },
                    );
                }
            }
        }
    }

    pub(super) fn draw_mount(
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
