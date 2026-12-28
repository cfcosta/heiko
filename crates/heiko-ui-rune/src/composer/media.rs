//! Attachments live with a draft until it is submitted or cleared.
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use image::{ImageFormat, ImageReader};
use rune::ClipboardContent;

use crate::{ComposerImage, shell::luau_root::display_capped};

/// Heiko's limit per pasted image, including files on the clipboard.
const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_LABEL_LEN: usize = 96;

#[derive(Debug, Default, Clone)]
pub(crate) struct DraftMediaStore {
    by_draft: BTreeMap<String, Vec<DraftAttachment>>,
    next_id: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct DraftAttachment {
    pub(crate) id: u64,
    pub(crate) image: ComposerImage,
}

impl DraftMediaStore {
    pub(crate) fn attachments_for(&self, draft: &str) -> &[DraftAttachment] {
        self.by_draft
            .get(draft)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub(crate) fn push_attachment(
        &mut self,
        draft: String,
        mut image: ComposerImage,
    ) {
        let list = self.by_draft.entry(draft).or_default();
        image.label = sanitize_label(&image.label, list.len() + 1);
        self.next_id += 1;
        list.push(DraftAttachment {
            id: self.next_id,
            image,
        });
    }

    /// Prefer selected files when the clipboard also carries a rendered bitmap.
    pub(super) fn paste(
        &mut self,
        draft: &str,
        content: &ClipboardContent,
    ) -> bool {
        let mut added = false;
        for image in content.files().iter().filter_map(|path| read_image(path))
        {
            self.push_attachment(draft.to_owned(), image);
            added = true;
        }
        if added {
            return true;
        }
        let Some(image) = content
            .image()
            .filter(|img| img.png().len() <= MAX_IMAGE_BYTES)
        else {
            return false;
        };
        self.push_attachment(
            draft.to_owned(),
            ComposerImage::from_bytes(
                "",
                "image/png",
                image.png(),
                Some(image.size()),
            ),
        );
        true
    }

    pub(super) fn remove(&mut self, draft: &str, id: u64) {
        if let Some(list) = self.by_draft.get_mut(draft) {
            list.retain(|a| a.id != id);
            if list.is_empty() {
                self.clear(draft);
            }
        }
    }

    pub(crate) fn clear(&mut self, draft: &str) {
        self.by_draft.remove(draft);
    }

    pub(crate) fn take(&mut self, draft: &str) -> Vec<ComposerImage> {
        self.by_draft
            .remove(draft)
            .unwrap_or_default()
            .into_iter()
            .map(|a| a.image)
            .collect()
    }
}

/// Limit reads even if a clipboard file grows after the metadata lookup.
/// Parse its image header before allowing any bytes into a prompt.
fn read_image(path: &Path) -> Option<ComposerImage> {
    let format = ImageFormat::from_path(path).ok()?;
    if !matches!(
        format,
        ImageFormat::Png
            | ImageFormat::Gif
            | ImageFormat::Jpeg
            | ImageFormat::WebP
    ) {
        return None;
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    File::open(path)
        .ok()?
        .take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let dimensions = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .ok()?;
    let label = path.file_name()?.to_str().unwrap_or_default();
    Some(ComposerImage::from_bytes(
        label,
        format.to_mime_type(),
        &bytes,
        Some(dimensions),
    ))
}

fn sanitize_label(raw: &str, fallback_index: usize) -> String {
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
