//! Content-addressed BLAKE3 disk blob cache (`blobs/<blake3_hex>`, ADR 0072 §5).
//!
//! Stores verified images and binary payloads keyed by their exact BLAKE3
//! digest under an LRU byte budget, enabling airplane-mode rendering without
//! SQLite and rejecting tampered or corrupted blobs on both write and read.

use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use heiko_crdt::canonical::{blake3_hash, hex_decode, hex_encode};

use crate::view::Picture;

/// Default on-disk LRU cache budget per phone (64 MiB).
pub const DEFAULT_MAX_BYTES: usize = 64 * 1024 * 1024;

/// Subdirectory under the phone's app-private data directory.
pub const BLOBS_DIR: &str = "blobs";

struct Index {
    /// LRU order: front = oldest accessed, back = most recently accessed.
    order: VecDeque<String>,
    sizes: HashMap<String, usize>,
    total_bytes: usize,
}

impl Index {
    fn load(dir: &Path) -> Self {
        let mut entries: Vec<(std::time::SystemTime, String, usize)> =
            Vec::new();
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            for entry in read_dir.flatten() {
                let name = entry.file_name();
                let Some(key) = name.to_str() else { continue };
                if !Picture::is_key(key) {
                    continue;
                }
                let Ok(meta) = entry.metadata() else { continue };
                if !meta.is_file() {
                    continue;
                }
                let mtime = meta
                    .modified()
                    .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                entries.push((mtime, key.to_owned(), meta.len() as usize));
            }
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut order = VecDeque::with_capacity(entries.len());
        let mut sizes = HashMap::with_capacity(entries.len());
        let mut total_bytes = 0usize;
        for (_, key, len) in entries {
            total_bytes = total_bytes.saturating_add(len);
            sizes.insert(key.clone(), len);
            order.push_back(key);
        }
        Self {
            order,
            sizes,
            total_bytes,
        }
    }

    fn touch(&mut self, key: &str, len: usize) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        if let Some(old) = self.sizes.insert(key.to_owned(), len) {
            self.total_bytes = self.total_bytes.saturating_sub(old);
        }
        self.total_bytes = self.total_bytes.saturating_add(len);
        self.order.push_back(key.to_owned());
    }

    fn remove(&mut self, key: &str) {
        if let Some(pos) = self.order.iter().position(|k| k == key) {
            self.order.remove(pos);
        }
        if let Some(old) = self.sizes.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(old);
        }
    }
}

/// Content-addressed BLAKE3 disk blob cache with LRU byte eviction.
#[derive(Clone)]
pub struct BlobCache {
    dir: PathBuf,
    max_bytes: usize,
    index: Arc<Mutex<Index>>,
}

impl BlobCache {
    /// Opens (or initializes) a `BlobCache` at `dir` with `DEFAULT_MAX_BYTES`.
    pub fn open(dir: impl Into<PathBuf>) -> Self {
        Self::with_limit(dir, DEFAULT_MAX_BYTES)
    }

    /// Opens a `BlobCache` at `dir` with an explicit byte budget `max_bytes`.
    pub fn with_limit(dir: impl Into<PathBuf>, max_bytes: usize) -> Self {
        let dir = dir.into();
        let index = Index::load(&dir);
        let cache = Self {
            dir,
            max_bytes,
            index: Arc::new(Mutex::new(index)),
        };
        cache.evict_over_limit();
        cache
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Total cached bytes currently tracked on disk.
    pub fn total_bytes(&self) -> usize {
        self.index.lock().expect("not poisoned").total_bytes
    }

    /// Stores `bytes` under its exact BLAKE3 hex digest.
    pub fn put(&self, bytes: &[u8]) -> std::io::Result<String> {
        let root = blake3_hash(bytes);
        let key = hex_encode(&root);
        self.write_blob(&key, bytes)?;
        Ok(key)
    }

    /// Verifies that `bytes` hashes to `expected_key` via BLAKE3 before
    /// persisting; returns `Ok(false)` without writing if mismatched.
    pub fn put_verified(
        &self,
        expected_key: &str,
        bytes: &[u8],
    ) -> std::io::Result<bool> {
        let Some(expected) = hex_decode(expected_key) else {
            return Ok(false);
        };
        if !Picture::is_key(expected_key) {
            return Ok(false);
        }
        let actual = blake3_hash(bytes);
        if actual != expected {
            return Ok(false);
        }
        self.write_blob(expected_key, bytes)?;
        Ok(true)
    }

    /// Reads and BLAKE3-verifies the blob at `key`. Deletes and ignores any
    /// corrupt file on disk.
    pub fn get(&self, key: &str) -> Option<Vec<u8>> {
        if !Picture::is_key(key) {
            return None;
        }
        let expected = hex_decode(key)?;
        let path = self.dir.join(key);
        let bytes = std::fs::read(&path).ok()?;
        let actual = blake3_hash(&bytes);
        if actual != expected {
            let _ = std::fs::remove_file(&path);
            self.index.lock().expect("not poisoned").remove(key);
            return None;
        }
        self.index
            .lock()
            .expect("not poisoned")
            .touch(key, bytes.len());
        Some(bytes)
    }

    pub fn contains(&self, key: &str) -> bool {
        Picture::is_key(key) && self.dir.join(key).is_file()
    }

    fn write_blob(&self, key: &str, bytes: &[u8]) -> std::io::Result<()> {
        if bytes.len() > self.max_bytes {
            return Ok(());
        }
        let path = self.dir.join(key);
        if !path.is_file() {
            heiko_ai::files::write_private(&path, bytes)?;
        }
        let evicted = {
            let mut idx = self.index.lock().expect("not poisoned");
            idx.touch(key, bytes.len());
            Self::drain_evictions(&mut idx, self.max_bytes)
        };
        for key in evicted {
            let _ = std::fs::remove_file(self.dir.join(key));
        }
        Ok(())
    }

    fn evict_over_limit(&self) {
        let evicted = {
            let mut idx = self.index.lock().expect("not poisoned");
            Self::drain_evictions(&mut idx, self.max_bytes)
        };
        for key in evicted {
            let _ = std::fs::remove_file(self.dir.join(key));
        }
    }

    fn drain_evictions(idx: &mut Index, max_bytes: usize) -> Vec<String> {
        let mut evicted = Vec::new();
        while idx.total_bytes > max_bytes {
            let Some(oldest) = idx.order.pop_front() else {
                break;
            };
            if let Some(len) = idx.sizes.remove(&oldest) {
                idx.total_bytes = idx.total_bytes.saturating_sub(len);
            }
            evicted.push(oldest);
        }
        evicted
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    #[test]
    fn put_get_and_tamper_rejection() {
        let dir = tempfile::tempdir().unwrap();
        let cache = BlobCache::open(dir.path().join(BLOBS_DIR));
        let payload = vec![0x42u8; 4096 + 123];
        let key = cache.put(&payload).unwrap();
        assert_eq!(key, Picture::key_for_bytes(&payload));
        assert_eq!(cache.get(&key).as_deref(), Some(payload.as_slice()));

        // Mismatched bytes are refused without overwriting.
        let bad = vec![0x99u8; 100];
        assert!(!cache.put_verified(&key, &bad).unwrap());
        assert_eq!(cache.get(&key).as_deref(), Some(payload.as_slice()));

        // On-disk corruption is detected and purged on read.
        std::fs::write(cache.dir().join(&key), b"corrupt").unwrap();
        assert_eq!(cache.get(&key), None);
        assert!(!cache.contains(&key));
    }

    #[hegel::test(test_cases = 40)]
    fn lru_eviction_always_respects_byte_budget(tc: TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let limit = 256usize;
        let cache = BlobCache::with_limit(dir.path().join(BLOBS_DIR), limit);
        let ops: Vec<(u8, u8)> = tc.draw(
            gs::vecs(hegel::tuples!(
                gs::integers::<u8>().max_value(12),
                gs::integers::<u8>().min_value(16).max_value(96),
            ))
            .min_size(1)
            .max_size(32),
        );
        let mut keys = Vec::new();
        for (seed, len) in ops {
            let data = vec![seed; len as usize];
            let key = cache.put(&data).unwrap();
            assert!(
                cache.total_bytes() <= limit,
                "cache exceeded byte limit: {} > {limit}",
                cache.total_bytes()
            );
            assert_eq!(cache.get(&key).as_deref(), Some(data.as_slice()));
            keys.push((key, data));
        }
        // Reopening from disk preserves exact size bound and integrity.
        let reopened = BlobCache::with_limit(dir.path().join(BLOBS_DIR), limit);
        assert!(reopened.total_bytes() <= limit);
        for (key, data) in keys {
            if let Some(got) = reopened.get(&key) {
                assert_eq!(got, data);
            }
        }
    }
}
