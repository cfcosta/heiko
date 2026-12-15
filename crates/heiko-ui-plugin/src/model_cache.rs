//! Offline-first, per-account model catalog cache shared by provider plugins.
//!
//! Each provider persists its last successful live sync at
//! `<config>/<provider>/models-cache.json` keyed by account id. On startup or
//! account switch, the provider immediately serves the last known live catalog
//! from disk (falling back to the compiled baseline only when no cache exists
//! yet). Live syncs replace the account's cached list on success and leave the
//! existing RAM + disk cache untouched on network failure, timeout, or empty
//! responses.

use std::{
    collections::BTreeMap,
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::provider::ModelOption;

/// Filename inside `<config>/<provider>/` storing the per-account live model
/// cache.
pub const MODEL_CACHE_FILE: &str = "models-cache.json";

const CACHE_VERSION: u32 = 1;
static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// On-disk JSON envelope for a provider's per-account model catalogs.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct DiskModelCache {
    #[n(0)]
    #[serde(default = "default_version")]
    pub version: u32,
    #[n(1)]
    #[serde(default)]
    pub accounts: BTreeMap<String, CachedAccountModels>,
}

fn default_version() -> u32 {
    CACHE_VERSION
}

impl Default for DiskModelCache {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            accounts: BTreeMap::new(),
        }
    }
}

/// One account's last successfully synced model list.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct CachedAccountModels {
    #[n(0)]
    #[serde(default)]
    pub synced_at: u64,
    #[n(1)]
    #[serde(default)]
    pub models: Vec<ModelOption>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Loads `DiskModelCache` from `path`, returning an empty cache if missing or
/// unreadable/corrupt.
#[allow(
    clippy::disallowed_methods,
    reason = "synchronous disk hydration on Provider::models() before async sync"
)]
pub fn load_disk_cache(path: &Path) -> DiskModelCache {
    let Ok(bytes) = fs::read(path) else {
        return DiskModelCache::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// Atomically writes `cache` to `path` via a sibling temporary file + rename.
#[allow(
    clippy::disallowed_methods,
    reason = "atomic temp-file + rename persistence"
)]
pub fn save_disk_cache_atomic(
    path: &Path,
    cache: &DiskModelCache,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = serde_json::to_vec_pretty(cache)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let tmp_name = format!(
        ".{}.tmp.{pid}.{seq}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(MODEL_CACHE_FILE)
    );
    let tmp_path = path.with_file_name(tmp_name);
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp_path)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        fs::rename(&tmp_path, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Thread-safe in-memory + atomic on-disk cache for a provider's live models.
pub struct ModelCatalogCache {
    path: Option<PathBuf>,
    ram: Mutex<Option<(String, Vec<ModelOption>)>>,
}

impl ModelCatalogCache {
    /// Creates a cache backed by `path` (or RAM-only when `path` is `None`).
    pub fn new(path: Option<PathBuf>) -> Self {
        Self {
            path,
            ram: Mutex::new(None),
        }
    }

    /// Returns the active account's models: RAM cache first, then disk cache,
    /// then `baseline()` when no live sync has ever been cached for this
    /// account.
    pub fn models_for(
        &self,
        account_id: &str,
        baseline: impl FnOnce() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        {
            let guard = self.ram.lock().expect("not poisoned");
            if let Some((cached_id, models)) = guard.as_ref()
                && cached_id == account_id
                && !models.is_empty()
            {
                return models.clone();
            }
        }
        if let Some(disk_models) = self.disk_models_for(account_id) {
            *self.ram.lock().expect("not poisoned") =
                Some((account_id.to_owned(), disk_models.clone()));
            return disk_models;
        }
        baseline()
    }

    /// Reads the last cached live models for `account_id` from disk, if any.
    pub fn disk_models_for(
        &self,
        account_id: &str,
    ) -> Option<Vec<ModelOption>> {
        let path = self.path.as_deref()?;
        let disk = load_disk_cache(path);
        disk.accounts
            .get(account_id)
            .filter(|entry| !entry.models.is_empty())
            .map(|entry| entry.models.clone())
    }

    /// Replaces `account_id`'s cached catalog with `live` and persists it
    /// atomically to disk.
    ///
    /// Returns `true` if the served catalog changed. Returns `false` without
    /// modifying RAM or disk when `live` is empty or `is_still_active` is
    /// `false` (e.g. the user switched accounts or signed out while the HTTP
    /// request was in flight).
    pub fn apply_synced(
        &self,
        account_id: &str,
        live: Vec<ModelOption>,
        is_still_active: bool,
    ) -> bool {
        if live.is_empty() || !is_still_active {
            return false;
        }
        let changed = {
            let mut guard = self.ram.lock().expect("not poisoned");
            let prev = match guard.as_ref() {
                Some((id, models)) if id == account_id => Some(models.clone()),
                _ => self.disk_models_for(account_id),
            };
            let changed = prev.as_ref() != Some(&live);
            *guard = Some((account_id.to_owned(), live.clone()));
            changed
        };
        if let Some(path) = self.path.as_deref() {
            let mut disk = load_disk_cache(path);
            disk.version = CACHE_VERSION;
            disk.accounts.insert(
                account_id.to_owned(),
                CachedAccountModels {
                    synced_at: now_unix_secs(),
                    models: live,
                },
            );
            let _ = save_disk_cache_atomic(path, &disk);
        }
        changed
    }

    /// Clears the in-memory cache (e.g. on sign-out or account switch) while
    /// keeping the on-disk cache intact for offline hydration.
    pub fn clear_ram(&self) {
        self.ram.lock().expect("not poisoned").take();
    }
}

#[cfg(test)]
mod tests {
    use heiko_ai::llm::ReasoningEffort;

    use super::*;

    fn opt(id: &str, context: u64) -> ModelOption {
        ModelOption {
            id: id.into(),
            name: Some(format!("Model {id}")),
            context,
            reasoning: true,
            efforts: vec![ReasoningEffort::Low, ReasoningEffort::High],
            speeds: Vec::new(),
            provider: "heiko-chatgpt".into(),
            provider_label: "ChatGPT plan".into(),
            tier: None,
        }
    }

    #[test]
    fn offline_fresh_start_uses_baseline_and_does_not_write_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODEL_CACHE_FILE);
        let cache = ModelCatalogCache::new(Some(path.clone()));
        let baseline = vec![opt("gpt-base", 128_000)];

        assert_eq!(cache.models_for("acc-1", || baseline.clone()), baseline);
        assert!(
            !path.exists(),
            "baseline fallback must not be persisted as live sync"
        );
    }

    #[test]
    fn live_sync_replaces_and_survives_restart_offline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODEL_CACHE_FILE);
        let baseline = vec![opt("gpt-base", 128_000)];
        let live = vec![opt("gpt-live-1", 400_000), opt("gpt-live-2", 200_000)];

        let cache = ModelCatalogCache::new(Some(path.clone()));
        assert!(cache.apply_synced("acc-1", live.clone(), true));
        assert!(!cache.apply_synced("acc-1", live.clone(), true));
        assert_eq!(cache.models_for("acc-1", || baseline.clone()), live);

        // Simulate app restart with no network: fresh cache instance hydrates
        // immediately from disk.
        let restarted = ModelCatalogCache::new(Some(path));
        assert_eq!(restarted.models_for("acc-1", || baseline.clone()), live);
    }

    #[test]
    fn empty_or_stale_account_sync_never_clobbers_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODEL_CACHE_FILE);
        let baseline = vec![opt("gpt-base", 128_000)];
        let live_a = vec![opt("gpt-a", 400_000)];
        let stale_b = vec![opt("gpt-b", 300_000)];

        let cache = ModelCatalogCache::new(Some(path.clone()));
        assert!(cache.apply_synced("acc-a", live_a.clone(), true));

        // Empty live response must not wipe RAM or disk.
        assert!(!cache.apply_synced("acc-a", Vec::new(), true));
        assert_eq!(cache.models_for("acc-a", || baseline.clone()), live_a);

        // Stale in-flight sync after account switch must be discarded.
        assert!(!cache.apply_synced("acc-b", stale_b, false));
        assert_eq!(cache.disk_models_for("acc-b"), None);
        assert_eq!(cache.models_for("acc-a", || baseline), live_a);
    }

    #[test]
    fn corrupt_disk_cache_falls_back_cleanly_to_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODEL_CACHE_FILE);
        fs::write(&path, b"{not valid json").unwrap();

        let cache = ModelCatalogCache::new(Some(path));
        let baseline = vec![opt("gpt-base", 128_000)];
        assert_eq!(cache.models_for("acc-1", || baseline.clone()), baseline);
    }

    /// Property model over the 3-layer cache: baseline -> live sync ->
    /// restart -> failure/empty -> multi-account switch.
    #[hegel::test(test_cases = 150)]
    fn cache_state_machine_preserves_last_good_live_catalog(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(MODEL_CACHE_FILE);
        let baseline = vec![opt("baseline-0", 128_000)];
        let accounts = vec!["acc-a".to_owned(), "acc-b".to_owned()];

        let mut cache = ModelCatalogCache::new(Some(path.clone()));
        let mut expected: BTreeMap<String, Vec<ModelOption>> = BTreeMap::new();
        let mut active = accounts[0].clone();

        let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(20));
        for step in 0..steps {
            let op = tc.draw(gs::integers::<u8>().min_value(0).max_value(4));
            match op {
                // Successful live sync for active account (non-empty)
                0 => {
                    let count = tc.draw(
                        gs::integers::<usize>().min_value(1).max_value(3),
                    );
                    let live: Vec<ModelOption> = (0..count)
                        .map(|i| {
                            opt(
                                &format!("m-{step}-{i}"),
                                200_000 + i as u64 * 1000,
                            )
                        })
                        .collect();
                    let was_different = expected.get(&active) != Some(&live);
                    let changed =
                        cache.apply_synced(&active, live.clone(), true);
                    assert_eq!(changed, was_different);
                    expected.insert(active.clone(), live);
                }
                // Failed / empty sync or stale account switch -> must be a no-op
                1 => {
                    let empty = tc.draw(gs::booleans());
                    let payload = if empty {
                        Vec::new()
                    } else {
                        vec![opt(&format!("stale-{step}"), 99_000)]
                    };
                    let still_active = empty; // if non-empty, simulate stale account
                    assert!(!cache.apply_synced(
                        &active,
                        payload,
                        still_active
                    ));
                }
                // Switch active account
                2 => {
                    active = tc.draw(gs::sampled_from(accounts.clone()));
                    cache.clear_ram();
                }
                // Simulated process restart (new cache instance, same disk path)
                3 => {
                    cache = ModelCatalogCache::new(Some(path.clone()));
                }
                // Read active account's models
                _ => {}
            }
            let got = cache.models_for(&active, || baseline.clone());
            let want = expected.get(&active).unwrap_or(&baseline);
            assert_eq!(&got, want);
        }
    }
}
