//! The images the person sent, as a window draws them. A transcript
//! holds each by reference ([`Picture`]); the window asks the host for
//! its bytes the first time it draws it (`WorkspaceEvent::Picture`), and
//! keeps them. The answer comes unnumbered to the phones there now
//! (`HostUpdate::Picture`), so a phone that was away asks again: a
//! picture still waiting after [`RETRY`] is asked for once more.
//!
//! The window that sent an image keeps it as it sends, and never asks.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::Context;
use heiko_agent::tool::RunId;
use heiko_ai::message::ImageContent;

use crate::{
    attach::format_of,
    view::Picture,
    workspace::{Workspace, WorkspaceEvent},
};

/// How long a picture asked for waits before it is asked for again.
pub const RETRY: Duration = Duration::from_secs(10);

/// Maximum number of decoded transcript pictures retained per window.
const MAX_PICTURES: usize = 256;

fn insert_bounded(
    pictures: &mut std::collections::HashMap<String, Shown>,
    key: String,
    value: Shown,
) {
    if !pictures.contains_key(&key) {
        while pictures.len() >= MAX_PICTURES {
            let victim = pictures
                .iter()
                .find(|(_, v)| matches!(v, Shown::Failed(_)))
                .or_else(|| {
                    pictures
                        .iter()
                        .filter_map(|(k, v)| match v {
                            Shown::Waiting(at) => Some((k, *at)),
                            _ => None,
                        })
                        .min_by_key(|(_, at)| *at)
                        .and_then(|(k, _)| pictures.get_key_value(k))
                })
                .or_else(|| pictures.iter().next())
                .map(|(k, _)| k.clone());
            match victim {
                Some(k) => {
                    pictures.remove(&k);
                }
                None => break,
            }
        }
    }
    pictures.insert(key, value);
}

/// A picture, as far as the window has it.
#[derive(Clone)]
pub enum Shown {
    /// Asked for at this instant.
    Waiting(Instant),
    Ready(Arc<gpui::Image>),
    Failed(String),
}

impl Workspace {
    /// Attaches a content-addressed BLAKE3 disk [`crate::blobs::BlobCache`] so
    /// verified images persist across restarts and render offline (ADR 0072).
    pub fn set_blob_cache(&mut self, cache: crate::blobs::BlobCache) {
        self.blob_cache = Some(cache);
    }

    /// Keeps `image`, drawn as `shown`, for the message it goes with.
    pub(crate) fn keep_picture(
        &self,
        image: &ImageContent,
        shown: Arc<gpui::Image>,
        cx: &gpui::App,
    ) {
        let key = Picture::of(image).key;
        if let Some(cache) = self.blob_cache.clone()
            && let Ok(bytes) = STANDARD.decode(&image.data)
        {
            let key_bg = key.clone();
            cx.background_executor()
                .spawn(async move {
                    let _ = cache.put_verified(&key_bg, &bytes);
                })
                .detach();
        }
        insert_bounded(
            &mut self.pictures.borrow_mut(),
            key,
            Shown::Ready(shown),
        );
    }

    /// `picture` of `run`, as far as the window has it; asks the host
    /// for it the first time, and again once [`RETRY`] went by. Checks the
    /// BLAKE3 disk blob cache first so cached images render offline.
    pub(crate) fn picture(
        &self,
        run: &RunId,
        picture: &Picture,
        cx: &mut Context<Self>,
    ) -> Shown {
        let mut pictures = self.pictures.borrow_mut();
        match pictures.get(&picture.key) {
            Some(Shown::Waiting(at)) if at.elapsed() < RETRY => {
                return Shown::Waiting(*at);
            }
            Some(Shown::Waiting(_)) | None => {}
            Some(shown) => return shown.clone(),
        }
        if let (Some(cache), Some(format)) =
            (&self.blob_cache, format_of(&picture.mime))
            && let Some(bytes) = cache.get(&picture.key)
        {
            let ready =
                Shown::Ready(Arc::new(gpui::Image::from_bytes(format, bytes)));
            insert_bounded(&mut pictures, picture.key.clone(), ready.clone());
            return ready;
        }
        let now = Instant::now();
        insert_bounded(
            &mut pictures,
            picture.key.clone(),
            Shown::Waiting(now),
        );
        cx.emit(WorkspaceEvent::Picture {
            run: run.clone(),
            picture: picture.clone(),
        });
        Shown::Waiting(now)
    }

    /// Whether the window has the bytes of the picture `key` (in memory or in
    /// its verified BLAKE3 disk blob cache).
    pub fn has_picture(&self, key: &str) -> bool {
        matches!(self.pictures.borrow().get(key), Some(Shown::Ready(_)))
            || self
                .blob_cache
                .as_ref()
                .is_some_and(|cache| cache.contains(key))
    }

    /// The host answered for `picture`: its bytes in base64, or why it
    /// has none.
    pub(crate) fn picture_came(
        &mut self,
        picture: &Picture,
        data: Option<&str>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let shown = match (data, format_of(&picture.mime)) {
            (Some(data), Some(format)) => match STANDARD.decode(data) {
                Ok(bytes) => {
                    if let Some(cache) = self.blob_cache.clone() {
                        let key = picture.key.clone();
                        let to_store = bytes.clone();
                        cx.background_executor()
                            .spawn(async move {
                                let _ = cache.put_verified(&key, &to_store);
                            })
                            .detach();
                    }
                    Shown::Ready(Arc::new(gpui::Image::from_bytes(
                        format, bytes,
                    )))
                }
                Err(error) => Shown::Failed(error.to_string()),
            },
            (Some(_), None) => {
                Shown::Failed(format!("cannot draw {}", picture.mime))
            }
            (None, _) => Shown::Failed(
                error.unwrap_or("the host has no such image").to_owned(),
            ),
        };
        insert_bounded(
            &mut self.pictures.borrow_mut(),
            picture.key.clone(),
            shown,
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[test]
    fn pictures_map_stays_bounded_at_max_pictures() {
        let mut map = HashMap::new();
        for i in 0..(MAX_PICTURES + 40) {
            insert_bounded(
                &mut map,
                format!("pic-{i}"),
                Shown::Waiting(Instant::now()),
            );
            assert!(map.len() <= MAX_PICTURES);
        }
        assert_eq!(map.len(), MAX_PICTURES);
    }

    #[hegel::test(test_cases = 50)]
    fn pictures_eviction_never_exceeds_cap(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let ops: Vec<(u16, bool)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::integers::<u16>().max_value(320),
                gs::booleans(),
            ))
            .max_size(320),
        );
        let mut map = HashMap::new();
        for (id, failed) in ops {
            let value = if failed {
                Shown::Failed("err".into())
            } else {
                Shown::Waiting(Instant::now())
            };
            insert_bounded(&mut map, format!("k-{id}"), value);
            assert!(map.len() <= MAX_PICTURES);
        }
    }
}
