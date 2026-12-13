//! Device-local client reads. Callers carry out returned requests after
//! releasing the workspace lock.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_ui_client::{
    binding::MountId,
    read::{Failure, Page, QueryKey, QueryScope, ReadState},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    pub key: QueryKey,
    generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Fetch(Ticket),
    Cancel(Ticket),
}

#[derive(Debug)]
pub enum Reply {
    Ready(Page),
    Stale(Page),
    Denied,
    Unavailable,
    Failed(Failure),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Notice {
    pub mount: MountId,
    pub key: QueryKey,
    pub state: Arc<ReadState>,
}

#[derive(Default)]
pub struct Changes {
    pub requests: Vec<Request>,
    pub notices: Vec<Notice>,
}

impl Changes {
    pub(crate) fn merge(&mut self, other: Self) {
        self.requests.extend(other.requests);
        self.notices.extend(other.notices);
    }
}

#[derive(Clone)]
struct Read {
    consumers: BTreeSet<MountId>,
    active: Option<u64>,
    state: Arc<ReadState>,
}

#[derive(Clone, Default)]
pub struct Subscriptions {
    reads: BTreeMap<QueryKey, Read>,
    by_mount: BTreeMap<MountId, BTreeSet<QueryKey>>,
    generation: u64,
}

impl Subscriptions {
    pub(crate) fn is_empty(&self) -> bool {
        self.reads.is_empty()
    }

    pub(crate) fn keys(&self) -> impl Iterator<Item = &QueryKey> {
        self.reads.keys()
    }

    pub(crate) fn pause(&mut self) -> Changes {
        let mut changes = Changes::default();
        for (key, entry) in &mut self.reads {
            entry.pause(key, &mut changes, true);
        }
        changes
    }

    pub(crate) fn refresh_first_pages(&mut self) -> Changes {
        self.refresh_matching(|key| key.cursor.is_none())
    }

    pub(crate) fn refresh_scope(&mut self, scope: &QueryScope) -> Changes {
        let mut changes = self.refresh_matching(|key| {
            key.cursor.is_none() && &key.scope == scope
        });
        for (key, entry) in &mut self.reads {
            if &key.scope == scope && key.cursor.is_some() {
                entry.pause(key, &mut changes, false);
            }
        }
        changes
    }

    fn refresh_matching(
        &mut self,
        predicate: impl Fn(&QueryKey) -> bool,
    ) -> Changes {
        let keys: Vec<_> = self
            .reads
            .keys()
            .filter(|key| predicate(key))
            .cloned()
            .collect();
        let mut changes = Changes::default();
        for key in keys {
            changes.merge(self.refresh(&key));
        }
        changes
    }

    pub(crate) fn can_continue(&self, key: &QueryKey) -> bool {
        let Some(cursor) = &key.cursor else {
            return false;
        };
        let on_current_revision = self.reads.iter().any(|(key, entry)| {
            key.cursor.is_none() && key.scope == cursor.scope
                && matches!(&*entry.state, ReadState::Ready(page) if page.snapshot() == &cursor.snapshot)
        });
        on_current_revision && self.reads.iter().any(|(key, entry)| {
            key.scope == cursor.scope
                && matches!(&*entry.state, ReadState::Ready(page) if page.next() == Some(cursor))
        })
    }

    pub(crate) fn discard_obsolete_pages(
        &mut self,
        scope: &QueryScope,
    ) -> Changes {
        let revision = self.reads.iter().find_map(|(key, entry)| {
            if &key.scope == scope
                && key.cursor.is_none()
                && let ReadState::Ready(page) = &*entry.state
            {
                return Some(page.snapshot().clone());
            }
            None
        });
        let mut changes = Changes::default();
        for (key, entry) in &mut self.reads {
            if &key.scope == scope
                && let Some(cursor) = &key.cursor
                && revision.as_ref() != Some(&cursor.snapshot)
            {
                entry.pause(key, &mut changes, false);
            }
        }
        changes
    }

    pub(crate) fn refresh_next(&mut self, page: &Page) -> Changes {
        let Some(cursor) = page.next() else {
            return Changes::default();
        };
        let key = QueryKey {
            scope: cursor.scope.clone(),
            cursor: Some(cursor.clone()),
        };
        if self.reads.get(&key).is_some_and(|entry| {
            entry.active.is_none()
                && matches!(
                    &*entry.state,
                    ReadState::Stale(_) | ReadState::Unavailable
                )
        }) {
            return self.refresh(&key);
        }
        Changes::default()
    }
    pub(crate) fn forget_host(&mut self) {
        self.reads.clear();
        self.by_mount.clear();
    }

    /// Replaces the authorized query set of one committed component frame.
    pub fn select(
        &mut self,
        mount: MountId,
        keys: impl IntoIterator<Item = QueryKey>,
    ) -> Changes {
        let next: BTreeSet<_> = keys.into_iter().collect();
        let previous = self.by_mount.remove(&mount).unwrap_or_default();
        let mut changes = Changes::default();
        for key in previous.difference(&next) {
            let entry = self.reads.get_mut(key).expect("selected read");
            entry.consumers.remove(&mount);
            if entry.consumers.is_empty() {
                if let Some(generation) = entry.active {
                    changes.requests.push(Request::Cancel(Ticket {
                        key: key.clone(),
                        generation,
                    }));
                }
                self.reads.remove(key);
            }
        }
        for key in next.difference(&previous) {
            if !self.reads.contains_key(key) {
                let generation = self.next_generation();
                self.reads.insert(
                    key.clone(),
                    Read {
                        consumers: BTreeSet::new(),
                        active: Some(generation),
                        state: Arc::new(ReadState::Loading),
                    },
                );
                changes.requests.push(Request::Fetch(Ticket {
                    key: key.clone(),
                    generation,
                }));
            }
            let entry = self.reads.get_mut(key).expect("active read");
            entry.consumers.insert(mount);
            changes.notices.push(Notice {
                mount,
                key: key.clone(),
                state: Arc::clone(&entry.state),
            });
        }
        if !next.is_empty() {
            self.by_mount.insert(mount, next);
        }
        changes
    }

    /// Starts a fresh generation and rejects reports from the cancelled one.
    pub fn refresh(&mut self, key: &QueryKey) -> Changes {
        let Some(previous) = self.reads.get(key) else {
            return Changes::default();
        };
        if matches!(&*previous.state, ReadState::Denied) {
            return Changes::default();
        }
        let generation = self.next_generation();
        let entry = self.reads.get_mut(key).expect("selected read");
        let mut changes = Changes::default();
        if let Some(old) = entry.active.replace(generation) {
            changes.requests.push(Request::Cancel(Ticket {
                key: key.clone(),
                generation: old,
            }));
        }
        changes.requests.push(Request::Fetch(Ticket {
            key: key.clone(),
            generation,
        }));
        let state = match &*entry.state {
            ReadState::Ready(page) | ReadState::Stale(page) => {
                ReadState::Stale(page.clone())
            }
            _ => ReadState::Loading,
        };
        changes.notices = entry.publish(key, state);
        changes
    }

    pub fn deliver(&mut self, ticket: &Ticket, reply: Reply) -> Vec<Notice> {
        let Some(entry) = self.reads.get_mut(&ticket.key) else {
            return Vec::new();
        };
        if entry.active != Some(ticket.generation) {
            return Vec::new();
        }
        let state = match reply {
            Reply::Ready(page) if page.key() == &ticket.key => {
                ReadState::Ready(page)
            }
            Reply::Stale(page) if page.key() == &ticket.key => {
                ReadState::Stale(page)
            }
            Reply::Ready(_) | Reply::Stale(_) => return Vec::new(),
            Reply::Denied => ReadState::Denied,
            Reply::Unavailable => ReadState::Unavailable,
            Reply::Failed(failure) => ReadState::Error(failure),
        };
        entry.active = None;
        entry.publish(&ticket.key, state)
    }

    /// Clears visible data immediately and invalidates every pending read in
    /// this exact authorization scope.
    pub(crate) fn revoke(&mut self, scope: &QueryScope) -> Changes {
        let mut changes = Changes::default();
        for (key, entry) in &mut self.reads {
            if &key.scope != scope {
                continue;
            }
            if let Some(generation) = entry.active.take() {
                changes.requests.push(Request::Cancel(Ticket {
                    key: key.clone(),
                    generation,
                }));
            }
            changes
                .notices
                .extend(entry.publish(key, ReadState::Denied));
        }
        changes
    }

    /// An owned snapshot can be evaluated after the workspace lock is released.
    pub fn snapshot(
        &self,
        mount: MountId,
    ) -> BTreeMap<QueryKey, Arc<ReadState>> {
        self.by_mount
            .get(&mount)
            .into_iter()
            .flatten()
            .map(|key| (key.clone(), Arc::clone(&self.reads[key].state)))
            .collect()
    }

    fn next_generation(&mut self) -> u64 {
        self.generation = self
            .generation
            .checked_add(1)
            .expect("client read generation exhausted");
        self.generation
    }
}

impl Read {
    fn pause(
        &mut self,
        key: &QueryKey,
        changes: &mut Changes,
        keep_cached: bool,
    ) {
        if let Some(generation) = self.active.take() {
            changes.requests.push(Request::Cancel(Ticket {
                key: key.clone(),
                generation,
            }));
        }
        let state = match &*self.state {
            ReadState::Ready(page) | ReadState::Stale(page) if keep_cached => {
                ReadState::Stale(page.clone())
            }
            ReadState::Denied => return,
            _ => ReadState::Unavailable,
        };
        changes.notices.extend(self.publish(key, state));
    }

    fn publish(&mut self, key: &QueryKey, state: ReadState) -> Vec<Notice> {
        if *self.state == state {
            return Vec::new();
        }
        self.state = Arc::new(state);
        self.consumers
            .iter()
            .map(|&mount| Notice {
                mount,
                key: key.clone(),
                state: Arc::clone(&self.state),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::{num::NonZeroU32, sync::Mutex};

    use hegel::{TestCase, generators as gs};
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ContributionId,
        PackageId,
        Revision,
        binding::{Owner, Registry},
        contract::{Query, QueryResult},
        read::RawPage,
    };

    use super::*;
    use crate::workspace::headless::HeadlessWorkspace;

    fn mount(registry: &mut Registry<()>, window: u64) -> MountId {
        registry
            .mount(Owner {
                window,
                surface: "tasks".to_owned(),
                package: PackageId::new("checklist"),
                contribution: ContributionId::new("page"),
                project: None,
            })
            .unwrap()
    }

    fn key(project: &str) -> QueryKey {
        QueryKey {
            scope: QueryScope {
                host: "desktop".to_owned(),
                principal: "owner".to_owned(),
                provider: PackageId::new("checklist"),
                service: "checklist.tasks".to_owned(),
                version: NonZeroU32::MIN,
                project: project.to_owned(),
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            cursor: None,
        }
    }

    fn page(key: &QueryKey, revision: u64) -> Page {
        Page::validate(
            key.clone(),
            RawPage {
                snapshot: Revision::new(revision.to_string()),
                rows: Vec::new(),
                next: None,
            },
            &Query {
                returns: QueryResult::Rows,
                limit: 50.try_into().unwrap(),
            },
            &BTreeMap::new(),
        )
        .unwrap()
    }

    #[test]
    fn client_subscriptions_deliver_after_unlock_and_discard_revoked_results() {
        let workspace =
            Mutex::new(HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16])));
        let mut registry = Registry::default();
        let first = mount(&mut registry, 1);
        let second = mount(&mut registry, 2);
        let work = key("work");
        let home = key("home");
        let first_select = workspace
            .lock()
            .unwrap()
            .client_reads
            .select(first, [work.clone()]);
        assert!(
            workspace
                .lock()
                .unwrap()
                .client_reads
                .select(second, [work.clone()])
                .requests
                .is_empty()
        );
        let [Request::Fetch(ticket)] = first_select.requests.as_slice() else {
            panic!("one fetch")
        };
        // The reader can reenter the actual workspace before returning its payload.
        let read = |ticket: &Ticket, revision| {
            assert_eq!(
                workspace.try_lock().unwrap().route(),
                &crate::route::Route::inbox()
            );
            Reply::Ready(page(&ticket.key, revision))
        };
        let reply = read(ticket, 1);
        let notices = workspace
            .lock()
            .unwrap()
            .client_reads
            .deliver(ticket, reply);
        assert_eq!(
            notices
                .iter()
                .map(|notice| notice.mount)
                .collect::<Vec<_>>(),
            [first, second]
        );
        let refresh = workspace.lock().unwrap().client_reads.refresh(&work);
        let [Request::Fetch(latest)] = refresh.requests.as_slice() else {
            panic!("one refresh")
        };
        assert!(
            workspace
                .lock()
                .unwrap()
                .client_reads
                .select(first, [home.clone()])
                .requests
                .iter()
                .all(|request| matches!(request, Request::Fetch(_)))
        );
        let denied = workspace.lock().unwrap().client_reads.revoke(&work.scope);
        assert_eq!(denied.requests, [Request::Cancel(latest.clone())]);
        assert_eq!(denied.notices.len(), 1);
        let reply = read(latest, 2);
        let mut state = workspace.lock().unwrap();
        assert!(state.client_reads.deliver(latest, reply).is_empty());
        assert_eq!(
            *state.client_reads.snapshot(second)[&work],
            ReadState::Denied
        );
        assert_eq!(
            *state.client_reads.snapshot(first)[&home],
            ReadState::Loading
        );
    }

    #[hegel::test(test_cases = 72)]
    fn client_subscriptions_match_generated_scope_and_delivery_schedules(
        tc: TestCase,
    ) {
        let events =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(11)).max_size(48));
        let mut registry = Registry::default();
        let mounts = [mount(&mut registry, 1), mount(&mut registry, 2)];
        let keys = [key("work"), key("home")];
        let mut manager = Subscriptions::default();
        let mut selected = [None; 2];
        let mut active = [None; 2];
        let mut accepted = [None; 2];
        let mut tickets: Vec<(usize, Ticket)> = Vec::new();
        for event in events {
            let index = usize::from(event & 1);
            let command = event >> 1;
            let changes = match command {
                0..=2 => {
                    let wanted = if command == 2 {
                        None
                    } else {
                        Some(usize::from(command))
                    };
                    let previous = selected[index];
                    selected[index] = wanted;
                    let old_last = previous.filter(|old| {
                        *old != wanted.unwrap_or(2)
                            && !selected.contains(&Some(*old))
                    });
                    let new_first = wanted.filter(|new| {
                        Some(*new) != previous
                            && selected[1 - index] != Some(*new)
                    });
                    let changes = manager.select(
                        mounts[index],
                        wanted.map(|id| keys[id].clone()),
                    );
                    if let Some(old) = old_last {
                        assert_eq!(
                            changes
                                .requests
                                .iter()
                                .filter(|r| matches!(r, Request::Cancel(_)))
                                .count(),
                            usize::from(active[old].is_some())
                        );
                        active[old] = None;
                        accepted[old] = None;
                    }
                    assert_eq!(
                        changes
                            .requests
                            .iter()
                            .filter(|r| matches!(r, Request::Fetch(_)))
                            .count(),
                        usize::from(new_first.is_some())
                    );
                    changes
                }
                3 => {
                    let changes = manager.refresh(&keys[index]);
                    assert_eq!(
                        changes
                            .requests
                            .iter()
                            .filter(|r| matches!(r, Request::Fetch(_)))
                            .count(),
                        usize::from(selected.contains(&Some(index)))
                    );
                    changes
                }
                _ => {
                    let capture = if command == 4 {
                        tickets.first().cloned()
                    } else {
                        tickets.last().cloned()
                    };
                    if let Some((scope, ticket)) = capture {
                        let incoming = ticket.generation;
                        let expected = active[scope] == Some(incoming);
                        let notices = manager.deliver(
                            &ticket,
                            Reply::Ready(page(&ticket.key, incoming)),
                        );
                        assert_eq!(
                            notices.len(),
                            if expected {
                                selected
                                    .iter()
                                    .filter(|id| **id == Some(scope))
                                    .count()
                            } else {
                                0
                            }
                        );
                        if expected {
                            active[scope] = None;
                            accepted[scope] = Some(incoming);
                        }
                    }
                    Changes::default()
                }
            };
            for request in changes.requests {
                if let Request::Fetch(ticket) = request {
                    let scope = usize::from(ticket.key == keys[1]);
                    active[scope] = Some(ticket.generation);
                    tickets.push((scope, ticket));
                }
            }
            for (mount, expected) in mounts.into_iter().zip(selected) {
                let snapshot = manager.snapshot(mount);
                assert_eq!(snapshot.len(), usize::from(expected.is_some()));
                if let Some(scope) = expected {
                    let revision = match &*snapshot[&keys[scope]] {
                        ReadState::Ready(page) | ReadState::Stale(page) => {
                            Some(page.snapshot().as_str().parse().unwrap())
                        }
                        _ => None,
                    };
                    assert_eq!(revision, accepted[scope]);
                }
            }
        }
    }
}
