//! Reusable `MountId` slot tables for native slots mounted inside the Luau
//! root (`SlotIds` for name↔`MountId` tables and `SlotTable<T>` for
//! name→`MountId`→metadata tables).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::binding::MountId;

/// Bi-directional name ↔ [`MountId`] table synchronized against active slot
/// names.
#[derive(Default)]
pub(super) struct SlotIds {
    ids: BTreeMap<String, MountId>,
}

impl SlotIds {
    pub(super) fn clear(&mut self) {
        self.ids.clear();
    }

    pub(super) fn sync<'a>(
        &mut self,
        active: impl IntoIterator<Item = &'a str>,
    ) {
        let wanted: BTreeSet<&str> = active.into_iter().collect();
        self.ids.retain(|slot, _| wanted.contains(slot.as_str()));
        for slot in wanted {
            if !self.ids.contains_key(slot)
                && let Ok(id) = MountId::allocate()
            {
                self.ids.insert(slot.to_owned(), id);
            }
        }
    }

    pub(super) fn get(&self, slot: &str) -> Option<&MountId> {
        self.ids.get(slot)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (String, MountId)> + '_ {
        self.ids.iter().map(|(slot, id)| (slot.clone(), *id))
    }

    pub(super) fn slot_for_mount(&self, mount: MountId) -> Option<&str> {
        self.ids
            .iter()
            .find_map(|(slot, id)| (*id == mount).then_some(slot.as_str()))
    }

    pub(super) fn mount_ids(&self) -> impl Iterator<Item = MountId> + '_ {
        self.ids.values().copied()
    }

    pub(super) fn clone_map(&self) -> BTreeMap<String, MountId> {
        self.ids.clone()
    }
}

/// Name → [`MountId`] → payload `T` table that keeps stable mount IDs across
/// frames while associating typed metadata with each allocated mount.
pub(super) struct SlotTable<T> {
    by_slot: BTreeMap<String, MountId>,
    by_mount: BTreeMap<MountId, T>,
}

impl<T> Default for SlotTable<T> {
    fn default() -> Self {
        Self {
            by_slot: BTreeMap::new(),
            by_mount: BTreeMap::new(),
        }
    }
}

impl<T> SlotTable<T> {
    pub(super) fn clear(&mut self) {
        self.by_slot.clear();
        self.by_mount.clear();
    }

    pub(super) fn get(&self, mount: MountId) -> Option<&T> {
        self.by_mount.get(&mount)
    }

    /// Returns the existing mount for `slot` without overwriting its payload,
    /// or allocates a new mount with `make()`.
    pub(super) fn get_or_insert(
        &mut self,
        slot: &str,
        expect_msg: &str,
        make: impl FnOnce() -> T,
    ) -> MountId {
        if let Some(&existing) = self.by_slot.get(slot) {
            return existing;
        }
        let id = MountId::allocate().expect(expect_msg);
        self.by_slot.insert(slot.to_owned(), id);
        self.by_mount.insert(id, make());
        id
    }

    /// Returns the existing mount for `slot` (updating its payload when it
    /// differs), or allocates a new mount with `target`.
    pub(super) fn upsert(
        &mut self,
        slot: &str,
        expect_msg: &str,
        target: T,
    ) -> MountId
    where
        T: PartialEq,
    {
        if let Some(&existing) = self.by_slot.get(slot) {
            if self.by_mount.get(&existing) != Some(&target) {
                self.by_mount.insert(existing, target);
            }
            return existing;
        }
        let id = MountId::allocate().expect(expect_msg);
        self.by_slot.insert(slot.to_owned(), id);
        self.by_mount.insert(id, target);
        id
    }

    /// Retains only slots present in `entries`, allocates IDs for new slots,
    /// updates every retained slot's payload, and returns the active slot map.
    pub(super) fn sync_entries<I>(
        &mut self,
        entries: I,
        expect_msg: &str,
    ) -> BTreeMap<String, MountId>
    where
        I: IntoIterator<Item = (String, T)>,
    {
        let items: Vec<(String, T)> = entries.into_iter().collect();
        let active: BTreeSet<&str> =
            items.iter().map(|(slot, _)| slot.as_str()).collect();
        self.by_slot.retain(|slot, id| {
            let keep = active.contains(slot.as_str());
            if !keep {
                self.by_mount.remove(id);
            }
            keep
        });
        let mut out = BTreeMap::new();
        for (slot, payload) in items {
            let id = if let Some(&existing) = self.by_slot.get(&slot) {
                existing
            } else {
                let allocated = MountId::allocate().expect(expect_msg);
                self.by_slot.insert(slot.clone(), allocated);
                allocated
            };
            self.by_mount.insert(id, payload);
            out.insert(slot, id);
        }
        out
    }
}
