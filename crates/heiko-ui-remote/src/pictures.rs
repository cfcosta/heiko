//! The images the person sent, as a window draws them. A transcript
//! holds each by reference ([`Picture`]); the window asks the host for
//! its bytes the first time it draws it (`WorkspaceEvent::Picture`), and
//! keeps them. The answer comes unnumbered to the phones there now
//! (`HostUpdate::Picture`), so a phone that was away asks again: a
//! picture still waiting after [`RETRY`] is asked for once more.
//!
//! The window that sent an image keeps it as it sends, and never asks.
//!
//! [`PictureTable`] and [`classify_picture_reply`] capture the pure,
//! toolkit-free fetch/retry/cache/priority-eviction rules backed by
//! [`FetchStateMachine`].

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use gpui::Context;
use heiko_agent::tool::RunId;
use heiko_ai::message::ImageContent;

use crate::{
    attach::format_of,
    tree_widgets::{FetchStateMachine, FetchView},
    view::Picture,
    workspace::{Workspace, WorkspaceEvent},
};

/// How long a picture asked for waits before it is asked for again.
pub const RETRY: Duration = Duration::from_secs(10);

/// Maximum number of decoded transcript pictures retained per window.
pub const MAX_PICTURES: usize = 256;

/// Eviction class of a cached picture slot: failed fetches go first, then the
/// oldest in-flight wait, and only when full of settled images an existing
/// ready slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotKind {
    Failed,
    Waiting(Instant),
    Ready,
}

fn evict_for_insert<V>(
    pictures: &mut HashMap<String, V>,
    cap: usize,
    classify: impl Fn(&V) -> SlotKind,
) {
    let cap = cap.max(1);
    while pictures.len() >= cap {
        let victim = pictures
            .iter()
            .find(|(_, v)| classify(v) == SlotKind::Failed)
            .map(|(k, _)| k.clone())
            .or_else(|| {
                pictures
                    .iter()
                    .filter_map(|(k, v)| match classify(v) {
                        SlotKind::Waiting(at) => Some((k, at)),
                        SlotKind::Failed | SlotKind::Ready => None,
                    })
                    .min_by_key(|(_, at)| *at)
                    .map(|(k, _)| k.clone())
            })
            .or_else(|| pictures.keys().next().cloned());
        match victim {
            Some(k) => {
                pictures.remove(&k);
            }
            None => break,
        }
    }
}

fn insert_bounded(
    pictures: &mut HashMap<String, Shown>,
    key: String,
    value: Shown,
) {
    if !pictures.contains_key(&key) {
        evict_for_insert(pictures, MAX_PICTURES, Shown::slot_kind);
    }
    pictures.insert(key, value);
}

/// Classifies a host picture reply into raw image bytes (when `data` arrived
/// and `format_supported` is true) or the exact user-facing failure reason.
pub fn classify_picture_reply(
    data: Option<Vec<u8>>,
    format_supported: bool,
    mime: &str,
    error: Option<&str>,
) -> Result<Vec<u8>, String> {
    match (data, format_supported) {
        (Some(bytes), true) => Ok(bytes),
        (Some(_), false) => Err(format!("cannot draw {mime}")),
        (None, _) => {
            Err(error.unwrap_or("the host has no such image").to_owned())
        }
    }
}

/// Toolkit-free bounded picture table backed by [`FetchStateMachine`],
/// implementing offline disk-cache lookup, [`RETRY`] deduplication, local
/// sender seeding, and `Failed -> oldest Loading -> Ready` priority eviction.
pub struct PictureTable<T: 'static> {
    entries: HashMap<String, FetchStateMachine<T>>,
    cap: usize,
    retry: Duration,
}

impl<T: 'static> Default for PictureTable<T> {
    fn default() -> Self {
        Self::new(MAX_PICTURES, RETRY)
    }
}

impl<T: 'static> PictureTable<T> {
    pub fn new(cap: usize, retry: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            cap: cap.max(1),
            retry,
        }
    }

    pub fn capacity(&self) -> usize {
        self.cap
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn view(&self, key: &str) -> FetchView<'_, T> {
        self.entries
            .get(key)
            .map_or(FetchView::Idle, FetchStateMachine::view)
    }

    pub fn has_ready(&self, key: &str) -> bool {
        self.entries
            .get(key)
            .is_some_and(FetchStateMachine::is_ready)
    }

    fn machine_slot_kind(machine: &FetchStateMachine<T>) -> SlotKind {
        match machine.view() {
            FetchView::Failed(_) | FetchView::Idle => SlotKind::Failed,
            FetchView::Loading { requested_at, .. } => {
                SlotKind::Waiting(requested_at)
            }
            FetchView::Ready(_) => SlotKind::Ready,
        }
    }

    fn ensure_slot(&mut self, key: String) -> &mut FetchStateMachine<T> {
        if !self.entries.contains_key(&key) {
            evict_for_insert(
                &mut self.entries,
                self.cap,
                Self::machine_slot_kind,
            );
        }
        self.entries.entry(key).or_default()
    }

    /// Seeds a locally sent or already-decoded picture as `Ready` without
    /// requesting it from the host.
    pub fn keep(&mut self, key: String, image: T) {
        self.ensure_slot(key).store(Ok(image));
    }

    /// Settles `key` when a host picture update arrives (`Ok` -> `Ready`,
    /// `Err` -> `Failed`).
    pub fn arrived(&mut self, key: String, result: Result<T, String>) {
        self.ensure_slot(key).store(result);
    }

    /// Polls `key` at `now`: returns `(view, should_request)`. Checks
    /// `load_cached` before issuing a new or retried host request so verified
    /// offline blobs render immediately without network traffic.
    pub fn poll_with_cache(
        &mut self,
        key: &str,
        now: Instant,
        load_cached: impl FnOnce() -> Option<T>,
    ) -> (FetchView<'_, T>, bool) {
        let should_try =
            match self.entries.get(key).map(FetchStateMachine::view) {
                Some(FetchView::Ready(_) | FetchView::Failed(_)) => false,
                Some(FetchView::Loading { requested_at, .. }) => {
                    now.saturating_duration_since(requested_at) >= self.retry
                }
                Some(FetchView::Idle) | None => true,
            };
        if !should_try {
            let entry = self.entries.get(key).expect("settled or active entry");
            return (entry.view(), false);
        }
        if let Some(cached) = load_cached() {
            let slot = self.ensure_slot(key.to_owned());
            slot.store(Ok(cached));
            return (slot.view(), false);
        }
        let retry = self.retry;
        let slot = self.ensure_slot(key.to_owned());
        let ask = slot.poll((), now, retry);
        (slot.view(), ask)
    }
}

/// A picture, as far as the window has it.
#[derive(Clone)]
pub enum Shown {
    /// Asked for at this instant.
    Waiting(Instant),
    Ready(Arc<gpui::Image>),
    Failed(String),
}

impl Shown {
    fn slot_kind(&self) -> SlotKind {
        match self {
            Self::Failed(_) => SlotKind::Failed,
            Self::Waiting(at) => SlotKind::Waiting(*at),
            Self::Ready(_) => SlotKind::Ready,
        }
    }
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
        let now = Instant::now();
        let mut pictures = self.pictures.borrow_mut();
        match pictures.get(&picture.key) {
            Some(Shown::Waiting(at))
                if now.saturating_duration_since(*at) < RETRY =>
            {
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
        insert_bounded(&mut pictures, picture.key.clone(), Shown::Waiting(now));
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

    /// The host answered for `picture`: its raw image bytes, or why it
    /// has none.
    pub(crate) fn picture_came(
        &mut self,
        picture: &Picture,
        data: Option<Vec<u8>>,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        let format = format_of(&picture.mime);
        let shown = match classify_picture_reply(
            data,
            format.is_some(),
            &picture.mime,
            error,
        ) {
            Ok(bytes) => {
                let format = format.expect("format checked");
                if let Some(cache) = self.blob_cache.clone() {
                    let key = picture.key.clone();
                    let to_store = bytes.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = cache.put_verified(&key, &to_store);
                        })
                        .detach();
                }
                Shown::Ready(Arc::new(gpui::Image::from_bytes(format, bytes)))
            }
            Err(why) => Shown::Failed(why),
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
    use hegel::{TestCase, generators as gs};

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

    #[test]
    fn picture_table_evicts_failed_then_oldest_waiting_before_ready() {
        let t0 = Instant::now();
        let mut table = PictureTable::<u32>::new(3, RETRY);
        table.keep("ready".into(), 1);
        let (_, ask1) = table.poll_with_cache("older_wait", t0, || None);
        let (_, ask2) = table.poll_with_cache(
            "newer_wait",
            t0 + Duration::from_secs(2),
            || None,
        );
        assert!(ask1 && ask2);
        assert_eq!(table.len(), 3);

        // Make one failed slot by overwriting newer_wait, then insert a 4th key:
        // the Failed entry must be evicted first.
        table.arrived("newer_wait".into(), Err("boom".into()));
        let (_, ask3) = table.poll_with_cache(
            "fresh_wait",
            t0 + Duration::from_secs(3),
            || None,
        );
        assert!(ask3);
        assert_eq!(table.view("newer_wait"), FetchView::Idle, "Failed evicted");
        assert!(table.has_ready("ready"));

        // Now slots are: ready (Ready), older_wait (t0), fresh_wait (t0+3s).
        // Inserting another key must evict `older_wait` (oldest Waiting) and
        // preserve `ready` and `fresh_wait`.
        table.keep("ready_2".into(), 2);
        assert_eq!(
            table.view("older_wait"),
            FetchView::Idle,
            "oldest Waiting evicted before newer Waiting or Ready"
        );
        assert!(table.has_ready("ready"));
        assert!(table.has_ready("ready_2"));
        assert!(matches!(
            table.view("fresh_wait"),
            FetchView::Loading { .. }
        ));
    }

    #[test]
    fn picture_table_uses_disk_cache_and_classifies_replies() {
        let t0 = Instant::now();
        let mut table = PictureTable::<Vec<u8>>::new(4, RETRY);

        // Disk cache hit satisfies poll immediately without network ask.
        let (view, ask) =
            table.poll_with_cache("offline", t0, || Some(vec![1, 2, 3]));
        assert!(!ask);
        assert_eq!(view, FetchView::Ready(&vec![1, 2, 3]));

        // Miss emits ask, suppresses before RETRY, then recovers from disk on retry.
        let (_, ask) = table.poll_with_cache("delayed", t0, || None);
        assert!(ask);
        let (_, ask_early) = table.poll_with_cache(
            "delayed",
            t0 + Duration::from_secs(5),
            || Some(vec![9]),
        );
        assert!(!ask_early, "does not consult disk or re-ask before RETRY");
        let (view, ask_retry) =
            table.poll_with_cache("delayed", t0 + RETRY, || Some(vec![9]));
        assert!(!ask_retry, "disk hit on retry avoids network re-ask");
        assert_eq!(view, FetchView::Ready(&vec![9]));

        assert_eq!(
            classify_picture_reply(Some(vec![7]), true, "image/png", None),
            Ok(vec![7])
        );
        assert_eq!(
            classify_picture_reply(Some(vec![7]), false, "image/tiff", None),
            Err("cannot draw image/tiff".to_owned())
        );
        assert_eq!(
            classify_picture_reply(None, true, "image/png", Some("missing")),
            Err("missing".to_owned())
        );
        assert_eq!(
            classify_picture_reply(None, true, "image/png", None),
            Err("the host has no such image".to_owned())
        );
    }

    struct PictureTableModel {
        table: PictureTable<u32>,
        cap: usize,
        start: Instant,
        clock: Duration,
        disk: HashMap<String, u32>,
    }

    impl PictureTableModel {
        fn new(cap: usize) -> Self {
            let table = PictureTable::new(cap, RETRY);
            let cap = table.capacity();
            Self {
                table,
                cap,
                start: Instant::now(),
                clock: Duration::ZERO,
                disk: HashMap::new(),
            }
        }

        fn now(&self) -> Instant {
            self.start + self.clock
        }

        fn keys() -> Vec<&'static str> {
            vec!["p0", "p1", "p2", "p3", "p4", "p5"]
        }

        fn counts(&self) -> (usize, usize, usize) {
            let (mut ready, mut loading, mut failed) = (0, 0, 0);
            for key in Self::keys() {
                match self.table.view(key) {
                    FetchView::Ready(_) => ready += 1,
                    FetchView::Loading { .. } => loading += 1,
                    FetchView::Failed(_) => failed += 1,
                    FetchView::Idle => {}
                }
            }
            (ready, loading, failed)
        }
    }

    #[hegel::state_machine]
    impl PictureTableModel {
        #[rule(weight = 4)]
        fn poll(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(Self::keys()));
            let now = self.now();
            let before = match self.table.view(key) {
                FetchView::Idle => None,
                FetchView::Loading { requested_at, .. } => {
                    Some(Ok(Some(requested_at)))
                }
                FetchView::Ready(v) => Some(Err(Ok(*v))),
                FetchView::Failed(e) => Some(Err(Err(e.to_owned()))),
            };
            let disk_val = self.disk.get(key).copied();
            let mut disk_checked = false;
            let (after_view, ask) =
                self.table.poll_with_cache(key, now, || {
                    disk_checked = true;
                    disk_val
                });
            match before {
                Some(Err(Ok(v))) => {
                    assert!(!ask && !disk_checked);
                    assert_eq!(after_view, FetchView::Ready(&v));
                }
                Some(Err(Err(e))) => {
                    assert!(!ask && !disk_checked);
                    assert_eq!(after_view, FetchView::Failed(e.as_str()));
                }
                Some(Ok(Some(at)))
                    if now.saturating_duration_since(at) < RETRY =>
                {
                    assert!(!ask && !disk_checked);
                    assert_eq!(
                        after_view,
                        FetchView::Loading {
                            meta: &(),
                            requested_at: at,
                        }
                    );
                }
                Some(Ok(_)) | None => {
                    assert!(disk_checked);
                    if let Some(v) = disk_val {
                        assert!(!ask);
                        assert_eq!(after_view, FetchView::Ready(&v));
                    } else {
                        assert!(ask);
                        assert_eq!(
                            after_view,
                            FetchView::Loading {
                                meta: &(),
                                requested_at: now,
                            }
                        );
                    }
                }
            }
        }

        #[rule(weight = 2)]
        fn keep_local(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(Self::keys())).to_owned();
            let val = tc.draw(gs::integers::<u32>().max_value(1_000));
            let (ready_before, _, failed_before) = self.counts();
            let was_present = !matches!(self.table.view(&key), FetchView::Idle);
            let was_ready = self.table.has_ready(&key);
            self.table.keep(key.clone(), val);
            self.disk.insert(key.clone(), val);
            assert!(self.table.has_ready(&key));
            // If a new slot had to evict and a non-Ready slot existed, no Ready
            // entry could have been evicted.
            if !was_present
                && self.table.len() == self.cap
                && (failed_before > 0 || ready_before < self.cap)
            {
                let (ready_after, _, _) = self.counts();
                assert_eq!(ready_after, ready_before + usize::from(!was_ready));
            }
        }

        #[rule(weight = 3)]
        fn host_arrived(&mut self, tc: TestCase) {
            let key = tc.draw(gs::sampled_from(Self::keys())).to_owned();
            let has_data = tc.draw(gs::booleans());
            let supported = tc.draw(gs::booleans());
            let val = tc.draw(gs::integers::<u32>().max_value(1_000));
            let classified = classify_picture_reply(
                has_data.then(|| vec![val as u8]),
                supported,
                "image/test",
                Some("host miss"),
            );
            let mapped = classified.map(|_| val);
            if let Ok(v) = mapped {
                self.disk.insert(key.clone(), v);
            }
            self.table.arrived(key.clone(), mapped.clone());
            match mapped {
                Ok(v) => {
                    assert_eq!(self.table.view(&key), FetchView::Ready(&v))
                }
                Err(e) => {
                    assert_eq!(self.table.view(&key), FetchView::Failed(&e))
                }
            }
        }

        #[rule]
        fn advance_time(&mut self, tc: TestCase) {
            let ms = tc.draw(gs::integers::<u64>().max_value(15_000));
            self.clock += Duration::from_millis(ms);
        }

        #[invariant(always_run)]
        fn respects_capacity_and_ready_consistency(&self, _tc: TestCase) {
            assert!(self.table.len() <= self.cap);
            let (ready, loading, failed) = self.counts();
            assert_eq!(ready + loading + failed, self.table.len());
            for key in Self::keys() {
                assert_eq!(
                    self.table.has_ready(key),
                    matches!(self.table.view(key), FetchView::Ready(_))
                );
            }
        }
    }

    #[hegel::test(test_cases = 250)]
    fn picture_table_preserves_cache_retry_and_priority_eviction_laws(
        tc: TestCase,
    ) {
        let cap = tc.draw(gs::integers::<usize>().min_value(1).max_value(4));
        hegel::stateful::machine(PictureTableModel::new(cap))
            .steps(60)
            .run(tc);
    }
}
