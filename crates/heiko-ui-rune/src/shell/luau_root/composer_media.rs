//! Draft-owned composer image/attachment storage, paste guards, and public
//! sanitized projection for `Point::Composer`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use heiko_ui_client::composer_media::{
    Action,
    AttachmentSummary,
    Binding,
    View,
};
use rune::{
    ClipboardContent,
    clipboard::{ClipboardImage, MAX_IMAGE_BYTES},
};

use super::{canonical_digest as digest, display_capped};
use crate::{ComposerImage, RuneShellState, ShellAction};

const MAX_LABEL_LEN: usize = 96;

/// One image attachment owned by a specific composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftAttachment {
    pub(crate) id: String,
    pub(crate) image: ComposerImage,
}

/// Snapshot of the composer target that initiated a clipboard paste.
///
/// Completing a paste requires the active composer to still match the exact
/// `(draft_key, project, editor_epoch)` captured when the paste started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PasteTarget {
    pub(crate) draft_key: String,
    pub(crate) project: Option<String>,
    pub(crate) editor_epoch: u64,
}

impl PasteTarget {
    /// Captures the active composer draft, project, and editor epoch when a
    /// composer is currently active.
    pub(crate) fn capture(
        state: &RuneShellState,
        editor_epoch: u64,
    ) -> Option<Self> {
        if !state.has_active_composer() {
            return None;
        }
        state.with_workspace(|workspace| {
            let draft_key = workspace.composer_draft_key()?;
            let project = workspace.active_project_id().map(|id| id.0);
            Some(Self {
                draft_key,
                project,
                editor_epoch,
            })
        })
    }

    /// Returns `true` only when the active composer still belongs to the same
    /// draft, project, and editor epoch.
    pub(crate) fn matches(
        &self,
        state: &RuneShellState,
        current_epoch: u64,
    ) -> bool {
        if !state.has_active_composer() || self.editor_epoch != current_epoch {
            return false;
        }
        state.with_workspace(|workspace| {
            workspace.composer_draft_key().as_deref()
                == Some(self.draft_key.as_str())
                && workspace.active_project_id().map(|id| id.0) == self.project
        })
    }
}

/// Reason a clipboard image paste was rejected without mutating any draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PasteRejection {
    UnsupportedDevice,
    StaleTarget,
    Empty,
    Oversized,
    UnsupportedFormat,
}

impl PasteRejection {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::UnsupportedDevice => "unsupported_device",
            Self::StaleTarget => "stale_target",
            Self::Empty => "empty",
            Self::Oversized => "oversized",
            Self::UnsupportedFormat => "unsupported_format",
        }
    }
}

/// Frozen snapshot of attachments taken when a draft is submitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrozenSubmission {
    pub(crate) draft_key: String,
    pub(crate) revision: String,
    pub(crate) attachments: Vec<DraftAttachment>,
}

/// Draft-scoped attachment store keyed by `composer_draft_key`.
///
/// Switching runs, inbox previews, or projects isolates attachments per draft.
/// Explicit removals are recorded so retries or stale completions never
/// resurrect a removed attachment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftMediaStore {
    by_draft: BTreeMap<String, Vec<DraftAttachment>>,
    removed_ids: BTreeSet<String>,
    frozen: BTreeMap<String, FrozenSubmission>,
    previewing: Option<(String, String)>,
    next_id: u64,
    pub(crate) supported: bool,
    editor_epoch: u64,
}

impl Default for DraftMediaStore {
    fn default() -> Self {
        Self {
            by_draft: BTreeMap::new(),
            removed_ids: BTreeSet::new(),
            frozen: BTreeMap::new(),
            previewing: None,
            next_id: 1,
            supported: true,
            editor_epoch: 1,
        }
    }
}

impl DraftMediaStore {
    pub(crate) fn editor_epoch(&self) -> u64 {
        self.editor_epoch
    }

    /// Invalidates in-flight paste targets when the native composer editor is
    /// replaced or unmounted.
    pub(crate) fn bump_editor_epoch(&mut self) -> u64 {
        self.editor_epoch = self.editor_epoch.saturating_add(1);
        self.editor_epoch
    }

    pub(crate) fn capture_paste_target(
        &self,
        state: &RuneShellState,
    ) -> Option<PasteTarget> {
        PasteTarget::capture(state, self.editor_epoch)
    }

    /// Returns attachments owned by `draft_key`.
    pub(crate) fn attachments_for(
        &self,
        draft_key: &str,
    ) -> &[DraftAttachment] {
        self.by_draft
            .get(draft_key)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// Returns the active preview `(draft_key, attachment_id)` if still valid.
    pub(crate) fn previewing(&self) -> Option<(&str, &str)> {
        let (draft_key, id) = self.previewing.as_ref()?;
        self.attachments_for(draft_key)
            .iter()
            .any(|item| item.id == *id)
            .then_some((draft_key.as_str(), id.as_str()))
    }

    /// Appends one sanitized attachment directly to `draft_key` and returns its
    /// stable attachment ID.
    pub(crate) fn push_attachment(
        &mut self,
        draft_key: impl Into<String>,
        mut image: ComposerImage,
    ) -> String {
        let draft_key = draft_key.into();
        let count = self.attachments_for(&draft_key).len();
        image.label = sanitize_label(&image.label, count + 1);
        let id = self.allocate_id();
        self.by_draft
            .entry(draft_key)
            .or_default()
            .push(DraftAttachment {
                id: id.clone(),
                image,
            });
        id
    }

    /// Validates and attaches clipboard image content against a captured
    /// [`PasteTarget`].
    pub(crate) fn complete_paste(
        &mut self,
        state: &RuneShellState,
        target: &PasteTarget,
        content: &ClipboardContent,
    ) -> Result<Vec<String>, PasteRejection> {
        if !self.supported {
            return Err(PasteRejection::UnsupportedDevice);
        }
        if !target.matches(state, self.editor_epoch) {
            return Err(PasteRejection::StaleTarget);
        }
        let existing = self.attachments_for(&target.draft_key).len();
        let images = extract_clipboard_images(content, existing)?;
        let mut ids = Vec::with_capacity(images.len());
        for image in images {
            ids.push(self.push_attachment(target.draft_key.clone(), image));
        }
        Ok(ids)
    }

    /// Removes one attachment by ID from `draft_key`.
    ///
    /// Explicitly removed IDs are remembered so a later retry or restore can
    /// never resurrect them.
    pub(crate) fn remove(&mut self, draft_key: &str, id: &str) -> bool {
        let Some(list) = self.by_draft.get_mut(draft_key) else {
            return false;
        };
        let before = list.len();
        list.retain(|item| item.id != id);
        if list.len() == before {
            return false;
        }
        if list.is_empty() {
            self.by_draft.remove(draft_key);
        }
        self.removed_ids.insert(id.to_owned());
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, att)| key == draft_key && att == id)
        {
            self.previewing = None;
        }
        for submission in self.frozen.values_mut() {
            if submission.draft_key == draft_key {
                submission.attachments.retain(|item| item.id != id);
            }
        }
        true
    }

    /// Toggles the native preview state for one attachment on `draft_key`.
    pub(crate) fn toggle_preview(&mut self, draft_key: &str, id: &str) -> bool {
        if !self.supported
            || !self
                .attachments_for(draft_key)
                .iter()
                .any(|item| item.id == id)
        {
            return false;
        }
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, att)| key == draft_key && att == id)
        {
            self.previewing = None;
        } else {
            self.previewing = Some((draft_key.to_owned(), id.to_owned()));
        }
        true
    }

    /// Clears all attachments currently on `draft_key` (e.g. `/clear`).
    pub(crate) fn clear_draft(&mut self, draft_key: &str) {
        if let Some(removed) = self.by_draft.remove(draft_key) {
            for item in removed {
                self.removed_ids.insert(item.id);
            }
        }
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, _)| key == draft_key)
        {
            self.previewing = None;
        }
    }

    /// Freezes the owning draft's current attachments for an in-flight
    /// submission and returns their images for `Say`/`NewRun` wire payloads.
    pub(crate) fn freeze_submission(
        &mut self,
        request_id: impl Into<String>,
        draft_key: &str,
        revision: impl Into<String>,
    ) -> Vec<ComposerImage> {
        let attachments = self.by_draft.remove(draft_key).unwrap_or_default();
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, _)| key == draft_key)
        {
            self.previewing = None;
        }
        let images = attachments
            .iter()
            .map(|item| item.image.clone())
            .collect::<Vec<_>>();
        self.frozen.insert(
            request_id.into(),
            FrozenSubmission {
                draft_key: draft_key.to_owned(),
                revision: revision.into(),
                attachments,
            },
        );
        images
    }

    /// Returns the exact frozen images for retrying a failed submission without
    /// modifying any draft.
    pub(crate) fn retry_payload(
        &self,
        request_id: &str,
    ) -> Option<Vec<ComposerImage>> {
        let submission = self.frozen.get(request_id)?;
        Some(
            submission
                .attachments
                .iter()
                .filter(|item| !self.removed_ids.contains(&item.id))
                .map(|item| item.image.clone())
                .collect(),
        )
    }

    /// Finalizes a succeeded submission. Unrelated drafts and newer attachments
    /// added after the submission remain untouched.
    pub(crate) fn complete_submission(&mut self, request_id: &str) -> bool {
        self.frozen.remove(request_id).is_some()
    }

    /// Restores a failed submission's remaining attachments back to its owning
    /// draft, never resurrecting explicitly removed IDs and never touching
    /// unrelated drafts.
    pub(crate) fn restore_submission(&mut self, request_id: &str) -> bool {
        let Some(submission) = self.frozen.remove(request_id) else {
            return false;
        };
        let target = self.by_draft.entry(submission.draft_key).or_default();
        let mut restored = false;
        for item in submission.attachments {
            if self.removed_ids.contains(&item.id)
                || target.iter().any(|existing| existing.id == item.id)
            {
                continue;
            }
            target.push(item);
            restored = true;
        }
        restored
    }

    fn allocate_id(&mut self) -> String {
        let id = format!("att-{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

/// Sanitized projection of the active composer draft's media attachments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComposerMedia {
    pub(crate) view: View,
    draft_key: String,
    project: Option<String>,
}

impl ComposerMedia {
    /// Captures the active composer draft's sanitized attachment view from
    /// `store`.
    pub(crate) fn capture(
        state: &RuneShellState,
        store: &DraftMediaStore,
    ) -> Option<Self> {
        let (draft_key, project) = state.with_workspace(|workspace| {
            Some((
                workspace.composer_draft_key()?,
                workspace.active_project_id().map(|id| id.0),
            ))
        })?;
        let previewing = store.previewing();
        let attachments: Vec<AttachmentSummary> = store
            .attachments_for(&draft_key)
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let preview_mount = previewing
                    .filter(|(key, id)| {
                        *key == draft_key.as_str() && *id == item.id.as_str()
                    })
                    .map(|_| format!("composer-media-preview-{}", item.id));
                summary_from_image(
                    item.id.clone(),
                    &item.image,
                    index + 1,
                    preview_mount,
                )
            })
            .collect();
        let revision = digest((
            &draft_key,
            project.as_deref(),
            store.supported,
            &attachments,
        ));
        Some(Self {
            view: View {
                revision,
                draft_key: draft_key.clone(),
                supported: store.supported,
                attachments,
            },
            draft_key,
            project,
        })
    }

    /// Captures a sanitized view from the legacy flat `state.composer_images`
    /// vector during incremental integration.
    pub(super) fn capture_legacy(state: &RuneShellState) -> Option<Self> {
        let (draft_key, project) = state.with_workspace(|workspace| {
            Some((
                workspace.composer_draft_key()?,
                workspace.active_project_id().map(|id| id.0),
            ))
        })?;
        let attachments: Vec<AttachmentSummary> = state
            .composer_images
            .iter()
            .enumerate()
            .map(|(index, image)| {
                summary_from_image(
                    format!("legacy-{index}"),
                    image,
                    index + 1,
                    None,
                )
            })
            .collect();
        let revision =
            digest((&draft_key, project.as_deref(), true, &attachments));
        Some(Self {
            view: View {
                revision,
                draft_key: draft_key.clone(),
                supported: true,
                attachments,
            },
            draft_key,
            project,
        })
    }

    /// Verifies that `binding` matches this snapshot's revision and that the
    /// active composer still points to the same draft and project.
    pub(super) fn admits(
        &self,
        state: &RuneShellState,
        binding: &Binding,
    ) -> bool {
        let same_target = state.with_workspace(|workspace| {
            workspace.composer_draft_key().as_deref()
                == Some(self.draft_key.as_str())
                && workspace.active_project_id().map(|id| id.0) == self.project
        });
        same_target && self.view.admits(binding)
    }

    /// Applies an admitted attachment action to `store`.
    pub(super) fn apply(
        &self,
        state: &mut RuneShellState,
        store: &mut DraftMediaStore,
        binding: &Binding,
    ) -> bool {
        if !self.admits(state, binding) {
            return false;
        }
        match &binding.action {
            Action::Remove { id } => store.remove(&self.draft_key, id),
            Action::Preview { id } => store.toggle_preview(&self.draft_key, id),
        }
    }

    /// Applies an admitted legacy removal action to `state.composer_images`.
    pub(super) fn apply_legacy(
        &self,
        state: &mut RuneShellState,
        binding: &Binding,
    ) -> bool {
        if !self.admits(state, binding) {
            return false;
        }
        match &binding.action {
            Action::Remove { id } => {
                let Some(index) = id
                    .strip_prefix("legacy-")
                    .and_then(|raw| raw.parse::<usize>().ok())
                else {
                    return false;
                };
                if index >= state.composer_images.len() {
                    return false;
                }
                state.apply(ShellAction::RemoveComposerImage(index));
                true
            }
            Action::Preview { .. } => false,
        }
    }
}

/// Validates and extracts images from clipboard content without exceeding
/// [`MAX_IMAGE_BYTES`].
pub(crate) fn extract_clipboard_images(
    content: &ClipboardContent,
    existing_count: usize,
) -> Result<Vec<ComposerImage>, PasteRejection> {
    let mut extracted = Vec::new();
    let mut saw_oversized = false;
    let mut saw_unsupported_file = false;

    for path in content.files() {
        let Some(mime) = image_mime_for_path(path) else {
            saw_unsupported_file = true;
            continue;
        };
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        if bytes.is_empty() {
            continue;
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            saw_oversized = true;
            continue;
        }
        let dimensions = if mime == "image/png" {
            ClipboardImage::from_png(bytes.as_slice()).map(|img| img.size())
        } else {
            None
        };
        let raw_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default();
        let label =
            sanitize_label(raw_name, existing_count + extracted.len() + 1);
        extracted
            .push(ComposerImage::from_bytes(label, mime, &bytes, dimensions));
    }

    if extracted.is_empty()
        && let Some(image) = content.image()
    {
        let png = image.png();
        if png.is_empty() {
            return Err(PasteRejection::Empty);
        }
        if png.len() > MAX_IMAGE_BYTES {
            return Err(PasteRejection::Oversized);
        }
        let label = format!("Image {}", existing_count + 1);
        extracted.push(ComposerImage::from_bytes(
            label,
            "image/png",
            png,
            Some(image.size()),
        ));
    }

    if !extracted.is_empty() {
        return Ok(extracted);
    }
    if saw_oversized {
        return Err(PasteRejection::Oversized);
    }
    if saw_unsupported_file {
        return Err(PasteRejection::UnsupportedFormat);
    }
    Err(PasteRejection::Empty)
}

fn summary_from_image(
    id: String,
    image: &ComposerImage,
    fallback_index: usize,
    preview_mount: Option<String>,
) -> AttachmentSummary {
    AttachmentSummary {
        id,
        label: sanitize_label(&image.label, fallback_index),
        size_label: image.size_label(),
        mime_type: image.mime_type.clone(),
        dimensions: image.dimensions,
        preview_mount,
    }
}

/// Strips directory components and control characters so private filesystem
/// paths never leak into client-visible attachment labels.
pub(crate) fn sanitize_label(raw: &str, fallback_index: usize) -> String {
    let tail = raw
        .rsplit(['/', '\\'])
        .next()
        .and_then(|segment| Path::new(segment).file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .trim();
    let cleaned = display_capped(tail, MAX_LABEL_LEN);
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        format!("Image {fallback_index}")
    } else {
        cleaned
    }
}

fn image_mime_for_path(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}
