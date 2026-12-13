//! Stable control identities and mount-bound action handles.

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use crate::{ContributionId, PackageId, RecordId, plan::NodeKey};

static NEXT_MOUNT: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Owner {
    pub window: u64,
    /// Identifies a logical mounted surface, including a copy's position in its parent.
    pub surface: String,
    pub package: PackageId,
    pub contribution: ContributionId,
    pub project: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LocalControl {
    pub entity: Option<RecordId>,
    pub key: NodeKey,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ControlKey {
    pub owner: Owner,
    pub local: LocalControl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MountId(u64);

impl MountId {
    /// Creates a unique identity for a mount whose owner tracks its lifetime.
    pub fn allocate() -> Result<Self, BindingError> {
        NEXT_MOUNT
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                id.checked_add(1)
            })
            .map(Self)
            .map_err(|_| BindingError::Exhausted)
    }
}

/// A native event holds this exact handle from the frame it was rendered in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Handle {
    mount: MountId,
    slot: u64,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingError {
    InactiveMount,
    DuplicateControl(LocalControl),
    Exhausted,
}

impl Handle {
    /// Stable for the current native binding. Rebinding the control produces a new key.
    pub fn render_key(self) -> String {
        format!(
            "client-field-{:x}-{:x}-{:x}",
            self.mount.0, self.slot, self.generation
        )
    }
}

struct Mounted<T> {
    owner: Owner,
    next_slot: u64,
    slots: BTreeMap<u64, Bound<T>>,
    controls: Arc<BTreeMap<LocalControl, Handle>>,
}

struct Bound<T> {
    generation: u64,
    target: T,
    revision: Option<String>,
}

pub struct Registry<T> {
    mounts: BTreeMap<MountId, Mounted<T>>,
}

impl<T> Default for Registry<T> {
    fn default() -> Self {
        Self {
            mounts: BTreeMap::new(),
        }
    }
}

impl<T: Eq> Registry<T> {
    /// Starts or replaces a native mount, expiring the old surface's handles.
    pub fn mount(&mut self, owner: Owner) -> Result<MountId, BindingError> {
        let mount = MountId::allocate()?;
        self.mounts.retain(|_, entry| {
            entry.owner.window != owner.window
                || entry.owner.surface != owner.surface
        });
        self.mounts.insert(
            mount,
            Mounted {
                owner,
                next_slot: 1,
                slots: BTreeMap::new(),
                controls: Arc::default(),
            },
        );
        Ok(mount)
    }

    /// Replaces one complete frame. Retaining a key with an equal binding
    /// preserves its handle. Rebinding it at the same position expires the old handle.
    /// Borrow the committed map or explicitly retain its immutable frame.
    pub fn paint(
        &mut self,
        mount: MountId,
        controls: impl IntoIterator<Item = (LocalControl, T)>,
    ) -> Result<&Arc<BTreeMap<LocalControl, Handle>>, BindingError> {
        self.paint_at_revision(
            mount,
            controls
                .into_iter()
                .map(|(key, target)| (key, target, None)),
        )
    }

    /// A collection revision invalidates captured events while keeping the
    /// stable control identity used by layout and keyboard focus.
    pub fn paint_at_revision<'revision>(
        &mut self,
        mount: MountId,
        controls: impl IntoIterator<
            Item = (LocalControl, T, Option<&'revision str>),
        >,
    ) -> Result<&Arc<BTreeMap<LocalControl, Handle>>, BindingError> {
        let current = self
            .mounts
            .get_mut(&mount)
            .ok_or(BindingError::InactiveMount)?;
        let mut next_slot = current.next_slot;
        let mut next_handles = BTreeMap::new();
        let mut next_slots = BTreeMap::new();
        for (key, target, revision) in controls {
            if next_handles.contains_key(&key) {
                return Err(BindingError::DuplicateControl(key));
            }
            let handle = if let Some(previous) = current.controls.get(&key) {
                let bound = &current.slots[&previous.slot];
                let generation = if target == bound.target
                    && bound.revision.as_deref() == revision
                {
                    previous.generation
                } else {
                    previous
                        .generation
                        .checked_add(1)
                        .ok_or(BindingError::Exhausted)?
                };
                Handle {
                    generation,
                    ..*previous
                }
            } else {
                let slot = next_slot;
                next_slot =
                    slot.checked_add(1).ok_or(BindingError::Exhausted)?;
                Handle {
                    mount,
                    slot,
                    generation: 1,
                }
            };
            next_slots.insert(
                handle.slot,
                Bound {
                    generation: handle.generation,
                    target,
                    revision: revision.map(str::to_owned),
                },
            );
            next_handles.insert(key, handle);
        }
        current.next_slot = next_slot;
        current.controls = Arc::new(next_handles);
        current.slots = next_slots;
        Ok(&current.controls)
    }

    pub fn control_key(
        &self,
        mount: MountId,
        local: &LocalControl,
    ) -> Option<ControlKey> {
        let current = self.mounts.get(&mount)?;
        current.controls.contains_key(local).then(|| ControlKey {
            owner: current.owner.clone(),
            local: local.clone(),
        })
    }

    pub fn handle(
        &self,
        mount: MountId,
        local: &LocalControl,
    ) -> Option<Handle> {
        self.mounts.get(&mount)?.controls.get(local).copied()
    }

    pub fn resolve(&self, owner: &Owner, handle: Handle) -> Option<&T> {
        let current = self.mounts.get(&handle.mount)?;
        if &current.owner != owner {
            return None;
        }
        let bound = current.slots.get(&handle.slot)?;
        (bound.generation == handle.generation).then_some(&bound.target)
    }

    pub fn unmount(&mut self, mount: MountId) {
        self.mounts.remove(&mount);
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn owner(window: u64, project: &str) -> Owner {
        Owner {
            window,
            surface: "main".to_owned(),
            package: PackageId::new("checklist"),
            contribution: ContributionId::new("page"),
            project: Some(project.to_owned()),
        }
    }

    fn control(id: &str) -> LocalControl {
        LocalControl {
            entity: Some(RecordId::new(id)),
            key: NodeKey("finish".to_owned()),
        }
    }

    #[test]
    fn client_binding_lifetime_rejects_replay_and_wrong_owners() {
        let first = owner(1, "garden");
        let second = owner(1, "garage");
        let a = control("a");
        let mut registry = Registry::default();
        let old = registry.mount(first.clone()).unwrap();
        let initial = registry.paint(old, [(a.clone(), 1)]).unwrap()[&a];
        let changed = registry.paint(old, [(a.clone(), 2)]).unwrap()[&a];
        let stable = registry.control_key(old, &a).unwrap();
        assert_eq!(initial.slot, changed.slot);
        assert_eq!(registry.resolve(&first, initial), None);
        assert_eq!(registry.resolve(&first, changed), Some(&2));
        assert_eq!(registry.resolve(&owner(2, "garden"), changed), None);
        let forged = Handle { slot: 2, ..changed };
        assert_eq!(registry.resolve(&first, forged), None);

        let reloaded = registry.mount(first.clone()).unwrap();
        let reloaded_handle =
            registry.paint(reloaded, [(a.clone(), 2)]).unwrap()[&a];
        assert_eq!(reloaded_handle.slot, 1);
        assert_eq!(registry.control_key(reloaded, &a), Some(stable));
        assert_eq!(registry.resolve(&first, changed), None);

        let switched = registry.mount(second.clone()).unwrap();
        let current = registry.paint(switched, [(a.clone(), 1)]).unwrap()[&a];
        assert_eq!(registry.resolve(&first, reloaded_handle), None);
        assert_eq!(registry.resolve(&second, reloaded_handle), None);
        assert_eq!(registry.resolve(&second, current), Some(&1));
        assert!(registry.paint(switched, [(a.clone(), 1), (a, 2)]).is_err());
        assert_eq!(registry.resolve(&second, current), Some(&1));
        registry.unmount(switched);
        assert_eq!(registry.resolve(&second, current), None);
    }

    #[test]
    fn client_binding_lifetime_paints_one_key_set_and_retains_only_on_request()
    {
        let mut registry = Registry::default();
        let page_owner = owner(1, "garden");
        let page = registry.mount(page_owner.clone()).unwrap();
        let root_owner = Owner {
            surface: "root".into(),
            project: None,
            ..page_owner.clone()
        };
        let root = registry.mount(root_owner.clone()).unwrap();
        for (mount, owner) in [(page, &page_owner), (root, &root_owner)] {
            for size in [1, 128, 1024] {
                let mut previous = Vec::new();
                for _ in 0..16 {
                    let controls = (0..size)
                        .map(|index| {
                            let key = LocalControl {
                                key: NodeKey(format!("row-{index:04}")),
                                entity: None,
                            };
                            (key, index)
                        })
                        .collect::<Vec<_>>();
                    let addresses = controls
                        .iter()
                        .map(|(key, _)| key.key.0.as_ptr())
                        .collect::<Vec<_>>();
                    let frame = registry.paint(mount, controls).unwrap();
                    assert_eq!(
                        Arc::strong_count(frame),
                        1,
                        "a discarded return must not own a frame"
                    );
                    let handles = frame.values().copied().collect::<Vec<_>>();
                    let stored = &registry.mounts[&mount].controls;
                    assert_eq!(
                        stored
                            .keys()
                            .map(|key| key.key.0.as_ptr())
                            .collect::<Vec<_>>(),
                        addresses,
                        "the committed keys must use the original allocation"
                    );
                    if !previous.is_empty() {
                        assert_eq!(handles, previous);
                    }
                    for (index, handle) in handles.iter().enumerate() {
                        assert_eq!(
                            registry.resolve(owner, *handle),
                            Some(&index)
                        );
                    }
                    previous = handles;
                }
            }
        }
        let local = control("keep");
        let snapshot =
            Arc::clone(registry.paint(page, [(local.clone(), 4)]).unwrap());
        assert!(Arc::ptr_eq(&snapshot, &registry.mounts[&page].controls));
        let action = snapshot[&local];
        assert_eq!(registry.resolve(&page_owner, action), Some(&4));
        registry.unmount(page);
        assert_eq!(snapshot[&local], action);
        assert_eq!(registry.resolve(&page_owner, action), None);
    }

    #[hegel::test(test_cases = 64)]
    fn client_binding_lifetime_matches_a_state_machine(tc: TestCase) {
        let events =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(17)).max_size(40));
        let mut registry = Registry::default();
        let mut mounted: [Option<(MountId, Owner)>; 2] = [None, None];
        let mut cursors = [0, 0];
        let mut captured =
            Vec::<(usize, usize, Owner, LocalControl, u8, Handle)>::new();
        let mut model = [BTreeMap::new(), BTreeMap::new()];
        for event in events {
            let window = usize::from(event & 1);
            let action = event >> 1;
            match action {
                0 | 1 | 2 => {
                    let project = if action == 0 {
                        "garden"
                    } else if action == 1 {
                        "garage"
                    } else {
                        mounted[window]
                            .as_ref()
                            .and_then(|(_, owner)| owner.project.as_deref())
                            .unwrap_or("garden")
                    };
                    let owner = owner(window as u64, project);
                    mounted[window] =
                        Some((registry.mount(owner.clone()).unwrap(), owner));
                    cursors[window] += 1;
                    model[window].clear();
                }
                3 => {
                    if let Some((mount, _)) = mounted[window].take() {
                        registry.unmount(mount);
                    }
                    cursors[window] += 1;
                    model[window].clear();
                }
                _ => {
                    if let Some((mount, owner)) = &mounted[window] {
                        let a = (control("a"), if action == 5 { 2 } else { 1 });
                        let b = (control("b"), 3);
                        let controls = match action {
                            6 => vec![b, a],
                            7 => vec![b],
                            8 => {
                                let duplicate = a.clone();
                                assert_eq!(
                                    registry.paint(
                                        *mount,
                                        [a, b, duplicate.clone()]
                                    ),
                                    Err(BindingError::DuplicateControl(
                                        duplicate.0
                                    ))
                                );
                                for (key, target) in &model[window] {
                                    let handle = registry
                                        .handle(*mount, key)
                                        .expect("last successful frame");
                                    assert_eq!(
                                        registry.resolve(owner, handle),
                                        Some(target)
                                    );
                                }
                                continue;
                            }
                            _ => vec![a, b],
                        };
                        // A binding changing or being removed invalidates every
                        // earlier capture of it, even if the binding later repeats.
                        for capture in &mut captured {
                            if capture.0 == window
                                && !controls
                                    .contains(&(capture.3.clone(), capture.4))
                            {
                                capture.1 = usize::MAX;
                            }
                        }
                        model[window] = controls.iter().cloned().collect();
                        let frame = registry.paint(*mount, controls).unwrap();
                        for (key, handle) in frame.iter() {
                            captured.push((
                                window,
                                cursors[window],
                                owner.clone(),
                                key.clone(),
                                model[window][key],
                                *handle,
                            ));
                        }
                    }
                }
            }
            for (window, epoch, owner, local, value, handle) in &captured {
                let expected = (*epoch == cursors[*window]
                    && model[*window].get(local) == Some(value))
                .then_some(value);
                assert_eq!(registry.resolve(owner, *handle), expected);
            }
        }
    }
}
