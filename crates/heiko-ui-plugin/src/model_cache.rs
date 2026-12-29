//! Last successful live catalog per provider and account. Each account
//! has an independent cache file so one sync cannot discard a sibling.

use std::{collections::BTreeMap, fs, path::PathBuf, sync::Mutex};

use heiko_ai::files::{AccountId, write_private};

use crate::provider::ModelOption;

#[derive(PartialEq)]
struct Catalog(Vec<ModelOption>);

impl Catalog {
    fn new(models: Vec<ModelOption>) -> Option<Self> {
        (!models.is_empty()).then_some(Self(models))
    }
}

pub struct ModelCatalogCache {
    directory: Option<PathBuf>,
    accounts: Mutex<BTreeMap<AccountId, Catalog>>,
}

impl ModelCatalogCache {
    pub fn new(provider: Option<PathBuf>) -> Self {
        Self {
            directory: provider.map(|dir| dir.join("models")),
            accounts: Mutex::new(BTreeMap::new()),
        }
    }

    fn path(&self, id: &AccountId) -> Option<PathBuf> {
        Some(self.directory.as_ref()?.join(format!("{id}.json")))
    }

    #[allow(
        clippy::disallowed_methods,
        reason = "synchronous catalog hydration before the provider can sync"
    )]
    fn load(&self, id: &AccountId) -> Option<Catalog> {
        let bytes = fs::read(self.path(id)?).ok()?;
        Catalog::new(serde_json::from_slice(&bytes).ok()?)
    }

    pub fn models_for(
        &self,
        id: &AccountId,
        baseline: impl FnOnce() -> Vec<ModelOption>,
    ) -> Vec<ModelOption> {
        let mut accounts = self.accounts.lock().expect("not poisoned");
        if let Some(current) = accounts.get(id) {
            return current.0.clone();
        }
        if let Some(catalog) = self.load(id) {
            return accounts.entry(id.clone()).or_insert(catalog).0.clone();
        }
        drop(accounts);
        baseline()
    }

    /// Ignore empty and stale replies. Serialize updates through publication
    /// so an older write cannot outlive a newer one in the same provider.
    pub fn apply_synced(
        &self,
        id: &AccountId,
        live: Vec<ModelOption>,
        is_still_active: bool,
    ) -> bool {
        let Some(live) = Catalog::new(live).filter(|_| is_still_active) else {
            return false;
        };
        let mut accounts = self.accounts.lock().expect("not poisoned");
        let changed = match accounts.get(id) {
            Some(prev) => prev != &live,
            None => self.load(id).as_ref() != Some(&live),
        };
        // This is disposable data. A failed cache write must not disable
        // the catalog just supplied by the provider.
        if let Some(path) = self.path(id)
            && let Ok(bytes) = serde_json::to_vec(&live.0)
        {
            let _ = write_private(&path, &bytes);
        }
        accounts.insert(id.clone(), live);
        changed
    }

    pub fn clear_ram(&self) {
        self.accounts.lock().expect("not poisoned").clear();
    }
}

#[cfg(test)]
mod tests {
    use heiko_ai::llm::ReasoningEffort;

    use super::*;

    fn account(id: &str) -> AccountId {
        AccountId::parse(id).unwrap()
    }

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
        let path = dir.path().join("provider");
        let cache = ModelCatalogCache::new(Some(path.clone()));
        let baseline = vec![opt("gpt-base", 128_000)];

        assert_eq!(
            cache.models_for(&account("acc-1"), || baseline.clone()),
            baseline
        );
        assert!(
            !path.exists(),
            "baseline fallback must not be persisted as live sync"
        );
    }

    #[test]
    fn live_sync_replaces_and_survives_restart_offline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider");
        let baseline = vec![opt("gpt-base", 128_000)];
        let live = vec![opt("gpt-live-1", 400_000), opt("gpt-live-2", 200_000)];

        let cache = ModelCatalogCache::new(Some(path.clone()));
        assert!(cache.apply_synced(&account("acc-1"), live.clone(), true));
        assert!(!cache.apply_synced(&account("acc-1"), live.clone(), true));
        assert_eq!(
            cache.models_for(&account("acc-1"), || baseline.clone()),
            live
        );

        // Simulate app restart with no network: fresh cache instance hydrates
        // immediately from disk.
        let restarted = ModelCatalogCache::new(Some(path));
        assert_eq!(
            restarted.models_for(&account("acc-1"), || baseline.clone()),
            live
        );
    }

    #[test]
    fn empty_or_stale_account_sync_never_clobbers_cache() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider");
        let baseline = vec![opt("gpt-base", 128_000)];
        let live_a = vec![opt("gpt-a", 400_000)];
        let stale_b = vec![opt("gpt-b", 300_000)];

        let cache = ModelCatalogCache::new(Some(path.clone()));
        assert!(cache.apply_synced(&account("acc-a"), live_a.clone(), true));

        // Empty live response must not wipe RAM or disk.
        assert!(!cache.apply_synced(&account("acc-a"), Vec::new(), true));
        assert_eq!(
            cache.models_for(&account("acc-a"), || baseline.clone()),
            live_a
        );

        // Stale in-flight sync after account switch must be discarded.
        assert!(!cache.apply_synced(&account("acc-b"), stale_b, false));
        assert!(cache.load(&account("acc-b")).is_none());
        assert_eq!(cache.models_for(&account("acc-a"), || baseline), live_a);
    }

    #[test]
    fn corrupt_disk_cache_falls_back_cleanly_to_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider");
        let cache = ModelCatalogCache::new(Some(path.clone()));
        write_private(
            &cache.path(&account("acc-1")).unwrap(),
            b"{not valid json",
        )
        .unwrap();

        let cache = ModelCatalogCache::new(Some(path));
        let baseline = vec![opt("gpt-base", 128_000)];
        assert_eq!(
            cache.models_for(&account("acc-1"), || baseline.clone()),
            baseline
        );
    }

    #[test]
    fn an_unreadable_account_does_not_discard_other_saved_catalogs() {
        let dir = tempfile::tempdir().unwrap();
        let cache = ModelCatalogCache::new(Some(dir.path().into()));
        let a = account("a");
        let b = account("b");
        let live = vec![opt("unique", 4096)];
        assert!(cache.apply_synced(&a, live.clone(), true));
        assert!(cache.apply_synced(&b, vec![opt("second", 4096)], true));
        write_private(&cache.path(&b).unwrap(), b"[]").unwrap();
        cache.clear_ram();
        assert_eq!(cache.models_for(&b, Vec::new), Vec::<ModelOption>::new());
        assert_eq!(cache.models_for(&a, Vec::new), live);
    }

    /// Property model over the 3-layer cache: baseline -> live sync ->
    /// restart -> failure/empty -> multi-account switch.
    #[hegel::test(test_cases = 150)]
    fn cache_state_machine_preserves_last_good_live_catalog(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("provider");
        let baseline = vec![opt("baseline-0", 128_000)];
        let accounts = [account("acc-a"), account("acc-b")];

        let mut cache = ModelCatalogCache::new(Some(path.clone()));
        let mut expected: BTreeMap<AccountId, Vec<ModelOption>> =
            BTreeMap::new();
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
                    active = accounts
                        [tc.draw(gs::integers::<usize>().max_value(1))]
                    .clone();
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
