//! The images the person sends runs, kept for interfaces to draw. The
//! model reads them in the run's messages; an interface draws them from
//! here, by key ([`Picture`]), so the runs' views and what phones are
//! sent hold none of their bytes.
//!
//! Each is a file under `uploads/` beside the run store, named by its
//! key and holding its raw image bytes. One a run's messages hold but
//! the directory lost is found in them again, and kept.

use std::path::PathBuf;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use heiko_ai::message::{ImageContent, InputBlock, Message, UserContent};
use heiko_store::Entry;

use super::Host;
use crate::view::Picture;

impl Host {
    /// Where the person's images are kept: beside the run store.
    pub fn uploads_dir(&self) -> PathBuf {
        self.config
            .store
            .parent()
            .map_or_else(|| PathBuf::from("uploads"), |dir| dir.join("uploads"))
    }

    /// Keeps `images`, sent to a run, for interfaces to draw. A failure
    /// is said and the message goes on: the run's messages hold them.
    pub(crate) async fn keep_uploads(&self, images: &[ImageContent]) {
        if images.is_empty() {
            return;
        }
        let dir = self.uploads_dir();
        let images: Vec<(String, Vec<u8>)> = images
            .iter()
            .filter_map(|image| {
                let bytes = STANDARD.decode(&image.data).ok()?;
                Some((Picture::of(image).key, bytes))
            })
            .collect();
        if let Err(error) = keep(&dir, &images).await {
            eprintln!("heiko-ui: cannot keep an image: {error}");
        }
    }

    /// The raw image bytes of `picture`, which the person sent `run`: kept,
    /// or found again in the run's messages.
    pub async fn picture(
        &self,
        run: &heiko_agent::tool::RunId,
        picture: &Picture,
    ) -> anyhow::Result<Vec<u8>> {
        anyhow::ensure!(Picture::is_key(&picture.key), "not an image's key");
        let path = self.uploads_dir().join(&picture.key);
        if let Ok(bytes) = tokio::fs::read(&path).await {
            return Ok(bytes);
        }
        let image = self
            .store
            .timeline(&run.0)
            .await?
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Message { body, .. } => {
                    serde_json::from_str::<Message>(&body).ok()
                }
                _ => None,
            })
            .flat_map(|message| match message {
                Message::User(user) => match user.content {
                    UserContent::Blocks(blocks) => blocks,
                    UserContent::Text(_) => Vec::new(),
                },
                _ => Vec::new(),
            })
            .find_map(|block| match block {
                InputBlock::Image(image)
                    if Picture::of(&image).key == picture.key =>
                {
                    Some(image)
                }
                _ => None,
            })
            .ok_or_else(|| anyhow::anyhow!("the run has no such image"))?;
        let bytes = STANDARD.decode(&image.data)?;
        self.keep_uploads(std::slice::from_ref(&image)).await;
        Ok(bytes)
    }
}

/// Writes each `(key, bytes)` not kept yet, whole or not at all.
async fn keep(
    dir: &std::path::Path,
    images: &[(String, Vec<u8>)],
) -> std::io::Result<()> {
    for (key, data) in images {
        let path = dir.join(key);
        if tokio::fs::try_exists(&path).await? {
            continue;
        }
        heiko_ai::files::write_private_async(&path, data).await?;
    }
    Ok(())
}
