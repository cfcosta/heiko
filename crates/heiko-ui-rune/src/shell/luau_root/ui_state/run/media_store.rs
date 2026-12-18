//! Draft-owned composer image/attachment storage and paste guards.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::{ComposerImage, RuneShellState, shell::luau_root::display_capped};

/// Maximum image payload accepted from clipboard paste (matches Rune's 16 MiB cap).
pub(crate) const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// Toolkit-neutral snapshot of image-bearing clipboard content.
#[derive(Debug, Clone, Default)]
pub struct ClipboardPayload {
    pub files: Vec<PathBuf>,
    pub png: Option<(Vec<u8>, (u32, u32))>,
}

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

/// Draft-scoped attachment store keyed by `composer_draft_key`.
///
/// Switching runs, inbox previews, or projects isolates attachments per draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DraftMediaStore {
    by_draft: BTreeMap<String, Vec<DraftAttachment>>,
    previewing: Option<(String, String)>,
    next_id: u64,
    pub(crate) supported: bool,
    editor_epoch: u64,
}

impl Default for DraftMediaStore {
    fn default() -> Self {
        Self {
            by_draft: BTreeMap::new(),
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
        content: &ClipboardPayload,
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

    pub(crate) fn rename_attachment(
        &mut self,
        draft_key: &str,
        id: &str,
        raw_label: &str,
    ) {
        let Some(list) = self.by_draft.get_mut(draft_key) else {
            return;
        };
        if let Some((index, item)) =
            list.iter_mut().enumerate().find(|(_, item)| item.id == id)
        {
            item.image.label = sanitize_label(raw_label, index + 1);
        }
    }

    /// Removes one attachment by ID from `draft_key`.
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
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, att)| key == draft_key && att == id)
        {
            self.previewing = None;
        }
        true
    }

    /// Removes one attachment by index from `draft_key`.
    pub(crate) fn remove_at(&mut self, draft_key: &str, idx: usize) -> bool {
        let Some(id) = self
            .attachments_for(draft_key)
            .get(idx)
            .map(|item| item.id.clone())
        else {
            return false;
        };
        self.remove(draft_key, &id)
    }

    /// Clears all attachments for `draft_key`, returning `true` if any were
    /// removed.
    pub(crate) fn clear(&mut self, draft_key: &str) -> bool {
        let removed = self
            .by_draft
            .remove(draft_key)
            .is_some_and(|v| !v.is_empty());
        self.clear_preview_for(draft_key);
        removed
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

    /// Freezes the owning draft's current attachments for an in-flight
    /// submission and returns their images for `Say`/`NewRun` wire payloads.
    pub(crate) fn freeze_submission(
        &mut self,
        _request_id: impl Into<String>,
        draft_key: &str,
        _revision: impl Into<String>,
    ) -> Vec<ComposerImage> {
        let attachments = self.by_draft.remove(draft_key).unwrap_or_default();
        self.clear_preview_for(draft_key);
        attachments.into_iter().map(|item| item.image).collect()
    }

    fn clear_preview_for(&mut self, draft_key: &str) {
        if self
            .previewing
            .as_ref()
            .is_some_and(|(key, _)| key == draft_key)
        {
            self.previewing = None;
        }
    }

    fn allocate_id(&mut self) -> String {
        let id = format!("att-{}", self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

/// Validates and extracts images from clipboard content without exceeding
/// [`MAX_IMAGE_BYTES`].
pub(crate) fn extract_clipboard_images(
    content: &ClipboardPayload,
    existing_count: usize,
) -> Result<Vec<ComposerImage>, PasteRejection> {
    let mut extracted = Vec::new();
    let mut saw_oversized = false;
    let mut saw_unsupported_file = false;

    for path in &content.files {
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
            png_dimensions(&bytes)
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
        && let Some((png, size)) = &content.png
    {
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
            Some(*size),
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

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 24 || &bytes[..8] != PNG_SIG || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (w > 0 && h > 0).then_some((w, h))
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
