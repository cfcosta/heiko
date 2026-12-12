use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    bundle::{Pin, Verified, bundle_digest},
    release::{
        FORMAT,
        Notice,
        Release,
        chunks::{Chunk, ChunkAnswer, ChunkReply, ChunkRequest},
        required_grants,
    },
};

use super::{
    client_release_cache,
    client_release_selection::{
        Choice,
        Component,
        Consent,
        Effect,
        Identity,
        Inspection,
        Install,
        Preference,
        Selection,
    },
};

const HOST: &str = "desk";
const NEWARCHIVE: &[u8] =
    include_bytes!("../../heiko-ui-client/tests/fixtures/client-v1.bundle");
const CHUNK: usize = NEWARCHIVE.len().div_ceil(3);

struct Fixture {
    older: Notice,
    old_bytes: Vec<u8>,
    middle: Notice,
    newer: Notice,
}

impl Fixture {
    fn new() -> Self {
        let mut older = NEWARCHIVE.to_vec();
        let version = b"\"version\":\"0.1.0\"";
        let offset = older
            .windows(version.len())
            .position(|value| value == version)
            .unwrap();
        older[offset + version.len() - 2] = b'9';
        let one = notice(1, &older);
        let two = Notice {
            generation: 2.try_into().unwrap(),
            ..one.clone()
        };
        Self {
            older: one,
            old_bytes: older,
            middle: two,
            newer: notice(3, NEWARCHIVE),
        }
    }

    fn reply(&self, part: usize, corrupt: bool) -> ChunkReply {
        let offset = part * CHUNK;
        let mut bytes =
            NEWARCHIVE[offset..(offset + CHUNK).min(NEWARCHIVE.len())].to_vec();
        if corrupt {
            assert_eq!(part, 0);
            bytes.copy_from_slice(&self.old_bytes[..CHUNK]);
        }
        let request = ChunkRequest {
            generation: self.newer.generation,
            package: self.newer.package.clone(),
            digest: Identity::from_notice(&self.newer).unwrap().digest,
            offset: offset as u64,
            length: bytes.len() as u32,
        };
        ChunkReply {
            request,
            answer: ChunkAnswer::Ready {
                chunk: Chunk {
                    total: NEWARCHIVE.len() as u64,
                    offset: offset as u64,
                    bytes,
                },
            },
        }
    }
}

fn notice(generation: u64, bytes: &[u8]) -> Notice {
    let digest = bundle_digest(bytes);
    let verified = Verified::verify(bytes, &digest).unwrap();
    let services = verified
        .pins()
        .iter()
        .filter_map(|(alias, pin)| match pin {
            Pin::Available(pin) => Some((alias.clone(), *pin.clone())),
            Pin::OptionalUnavailable(_) => None,
        })
        .collect();
    Notice {
        format: FORMAT,
        host: HOST.into(),
        generation: generation.try_into().unwrap(),
        package: verified.metadata().package.clone(),
        publisher: "publisher".into(),
        release: Release::Published {
            digest,
            bytes: bytes.len() as u64,
            api: verified.metadata().api,
            grants: required_grants(&services),
            services,
        },
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    Middle,
    Newer,
    Chunk(usize),
    Corrupt,
    Approve,
    Restart,
}

const EVENTS: [Event; 8] = [
    Event::Middle,
    Event::Newer,
    Event::Chunk(0),
    Event::Chunk(1),
    Event::Chunk(2),
    Event::Corrupt,
    Event::Approve,
    Event::Restart,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wait {
    Complete,
    Approval,
    Archive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Observed {
    visible: u64,
    head: u64,
    wait: Wait,
    verified: bool,
    approved: bool,
    rejected: bool,
    restored: bool,
}

#[derive(Default)]
struct MemoryDisk {
    stage: Option<Notice>,
    ranges: BTreeMap<u64, Vec<u8>>,
    verified: Option<Verified>,
    approval: bool,
}

impl MemoryDisk {
    fn accept(&mut self, reply: ChunkReply) -> Result<(), ()> {
        let notice = self.stage.as_ref().ok_or(())?;
        let total = reply.request.advertised_size(notice).map_err(|_| ())?;
        let ChunkAnswer::Ready { chunk } = reply.answer else {
            return Err(());
        };
        if chunk.total != total || !reply.request.matches_chunk(&chunk) {
            return Err(());
        }
        if let Some(archive) = &self.verified {
            let range = reply.request.checked_range(total).map_err(|_| ())?;
            return (archive.as_bytes()[range] == chunk.bytes)
                .then_some(())
                .ok_or(());
        }
        let offset = chunk.offset;
        if let Some(earlier) = self.ranges.get(&offset) {
            return (earlier == &chunk.bytes).then_some(()).ok_or(());
        }
        self.ranges.insert(offset, chunk.bytes);
        let Some(bytes) = (0..NEWARCHIVE.len())
            .step_by(CHUNK)
            .map(|offset| self.ranges.get(&(offset as u64)).map(Vec::as_slice))
            .collect::<Option<Vec<_>>>()
            .map(|ranges| ranges.concat())
        else {
            return Ok(());
        };
        self.ranges.clear();
        self.verified = Some(
            client_release_cache::verify_notice_archive(&bytes, notice)
                .map_err(|_| ())?,
        );
        Ok(())
    }
}

struct Production<'a> {
    fixture: &'a Fixture,
    memory: MemoryDisk,
    selection: Selection,
    head: Notice,
    active: Identity,
}

fn following() -> Preference {
    let mut preference = Preference::default();
    preference.choice = Choice::Follow { host: HOST.into() };
    preference
}

impl<'a> Production<'a> {
    fn new(fixture: &'a Fixture) -> Self {
        let mut selection = Selection::new(following());
        selection.observe(HOST, fixture.older.clone()).unwrap();
        Self {
            fixture,
            selection,
            head: fixture.older.clone(),
            active: Identity::from_notice(&fixture.older).unwrap(),
            memory: MemoryDisk::default(),
        }
    }

    fn step(&mut self, event: Event) -> Observed {
        let mut rejected = false;
        let mut restored = false;
        match event {
            Event::Middle | Event::Newer => {
                let notice = if event == Event::Newer {
                    &self.fixture.newer
                } else {
                    &self.fixture.middle
                };
                if self.selection.observe(HOST, notice.clone()).unwrap() {
                    self.head = notice.clone();
                    if event == Event::Newer {
                        self.memory.stage = Some(notice.clone());
                    }
                }
            }
            Event::Chunk(part) => {
                rejected =
                    self.memory.accept(self.fixture.reply(part, false)).is_err()
            }
            Event::Corrupt => {
                rejected =
                    self.memory.accept(self.fixture.reply(0, true)).is_err()
            }
            Event::Approve => {
                if self.head == self.fixture.newer {
                    self.memory.approval = true;
                } else {
                    rejected = true;
                }
            }
            Event::Restart => {
                let preference = self.selection.preference().clone();
                self.selection = Selection::new(preference);
                self.selection.observe(HOST, self.head.clone()).unwrap();
                let current = match self.active.generation.get() {
                    1 => &self.fixture.older,
                    2 => &self.fixture.middle,
                    3 => &self.fixture.newer,
                    _ => unreachable!(),
                };
                restored = self.selection.may_restore(
                    HOST,
                    current,
                    &self.inspect(&self.active),
                );
            }
        }
        let effect =
            self.selection
                .decide(Some(HOST), true, Some(&self.active), |id| {
                    self.inspect(id)
                });
        let wait = match effect {
            Effect::Stage { release, .. }
            | Effect::Stay {
                release: Some(release),
                ..
            } => {
                self.active = release;
                Wait::Complete
            }
            Effect::RequestConsent { .. } => Wait::Approval,
            Effect::Fetch { .. } => Wait::Archive,
            other => panic!("invalid transition: {other:?}"),
        };
        Observed {
            visible: self.active.generation.get(),
            head: self.head.generation.get(),
            wait,
            rejected,
            restored,
            verified: self.memory.verified.is_some(),
            approved: self.memory.approval,
        }
    }

    fn inspect(&self, id: &Identity) -> Inspection {
        let newer = id.digest
            == Identity::from_notice(&self.fixture.newer).unwrap().digest;
        inspection(
            !newer || self.memory.verified.is_some(),
            if !newer || self.memory.approval {
                Consent::Approved
            } else {
                Consent::Needed
            },
        )
    }
}

fn inspection(ready: bool, consent: Consent) -> Inspection {
    Inspection {
        consent,
        installed: if ready {
            Install::Ready
        } else {
            Install::Missing
        },
        enabled: true,
        supported_api: true,
        required_service_available: true,
        optional_services_missing: Vec::new(),
        component: Component::Ready,
    }
}

struct Reference {
    head: u64,
    visible: u64,
    correct: u8,
    corrupt: bool,
    verified: bool,
    approved: bool,
}

impl Reference {
    fn step(&mut self, event: Event) -> Observed {
        let mut rejected = false;
        match event {
            Event::Middle => self.head = self.head.max(2),
            Event::Newer => self.head = 3,
            Event::Approve => {
                rejected = self.head != 3;
                self.approved |= !rejected;
            }
            Event::Chunk(part) if self.head == 3 => {
                if part == 0 && self.corrupt {
                    rejected = true;
                } else {
                    self.correct |= 1 << part;
                }
            }
            Event::Corrupt if self.head == 3 => {
                rejected = self.correct & 1 != 0;
                self.corrupt |= !rejected;
            }
            Event::Chunk(_) | Event::Corrupt => rejected = true,
            Event::Restart => {}
        }
        if self.correct == 7 {
            self.verified = true;
        } else if self.corrupt && self.correct == 6 {
            rejected = true;
            self.correct = 0;
            self.corrupt = false;
        }
        self.visible = match self.head {
            3 if self.verified && self.approved => 3,
            3 => self.visible,
            generation => generation,
        };
        Observed {
            visible: self.visible,
            head: self.head,
            wait: if self.head < 3 || (self.verified && self.approved) {
                Wait::Complete
            } else if self.approved {
                Wait::Archive
            } else {
                Wait::Approval
            },
            verified: self.verified,
            approved: self.approved,
            rejected,
            restored: event == Event::Restart,
        }
    }
}

fn permutations(
    order: &mut [Event; 8],
    at: usize,
    mut visit: impl FnMut([Event; 8]),
) {
    fn recurse(
        order: &mut [Event; 8],
        at: usize,
        visit: &mut dyn FnMut([Event; 8]),
    ) {
        if at == order.len() {
            visit(*order);
            return;
        }
        for next in at..order.len() {
            order.swap(at, next);
            recurse(order, at + 1, visit);
            order.swap(at, next);
        }
    }
    recurse(order, at, &mut visit);
}

#[test]
fn client_release_model_checks_every_eight_event_order_and_repairs() {
    let fixture = Fixture::new();
    let mut seen = BTreeSet::new();
    let mut counts = [0usize; 4];
    let mut seed = EVENTS;
    permutations(&mut seed, 0, |order| {
        assert!(seen.insert(order));
        let mut actual = Production::new(&fixture);
        let mut reference = Reference {
            head: 1,
            visible: 1,
            correct: 0,
            corrupt: false,
            verified: false,
            approved: false,
        };
        let repair = [
            Event::Approve,
            Event::Chunk(0),
            Event::Chunk(1),
            Event::Chunk(2),
        ];
        for (at, event) in
            order.into_iter().chain(repair).chain(repair).enumerate()
        {
            let state = actual.step(event);
            assert_eq!(
                state,
                reference.step(event),
                "schedule {order:?} at {at} ({event:?})"
            );
            if state.visible == 3 {
                assert!(
                    state.verified && state.approved,
                    "schedule {order:?} at {at}"
                );
            }
            counts[0] += usize::from(state.visible == 3);
            counts[1] += usize::from(state.wait != Wait::Complete);
            counts[2] += usize::from(state.rejected);
            counts[3] += usize::from(state.restored);
        }
        assert_eq!(actual.active.generation.get(), 3, "{order:?}");
    });
    assert_eq!(seen.len(), 40_320);
    assert_eq!(counts[3], seen.len());
    assert!(counts.iter().all(|&count| count > 0), "{counts:?}");
    eprintln!(
        "8! schedules = {}. Active, waiting, rejected, restored prefixes = {counts:?}",
        seen.len()
    );
}

#[tokio::test]
async fn client_release_model_replays_missing_damaged_and_restored_cases_on_disk()
 {
    use client_release_cache::{Cache, Key};

    use super::client_release_activation::{Epoch, Store};

    let fixture = Fixture::new();
    for schedule in [
        [
            Event::Chunk(2),
            Event::Approve,
            Event::Newer,
            Event::Middle,
            Event::Chunk(0),
            Event::Corrupt,
            Event::Restart,
            Event::Chunk(1),
        ],
        [
            Event::Middle,
            Event::Newer,
            Event::Corrupt,
            Event::Chunk(1),
            Event::Approve,
            Event::Chunk(2),
            Event::Chunk(0),
            Event::Restart,
        ],
        [
            Event::Newer,
            Event::Approve,
            Event::Chunk(2),
            Event::Chunk(0),
            Event::Chunk(1),
            Event::Restart,
            Event::Middle,
            Event::Corrupt,
        ],
    ] {
        let dir = tempfile::tempdir().unwrap();
        let cache =
            || Cache::at(dir.path()).with_test_chunk_bytes(CHUNK as u32);
        let store = Store::at(dir.path());
        let epoch = Epoch::default();
        let old = cache()
            .begin(HOST.into(), fixture.older.clone())
            .await
            .unwrap();
        for request in cache().pending(old.clone()).await.unwrap() {
            let range = request
                .checked_range(fixture.old_bytes.len() as u64)
                .unwrap();
            let reply = ChunkReply {
                answer: ChunkAnswer::Ready {
                    chunk: Chunk {
                        total: fixture.old_bytes.len() as u64,
                        offset: request.offset,
                        bytes: fixture.old_bytes[range].to_vec(),
                    },
                },
                request,
            };
            cache()
                .accept(old.clone(), HOST.into(), reply)
                .await
                .unwrap();
        }
        let original =
            store.candidate(HOST, fixture.older.clone()).await.unwrap();
        assert!(store.commit(&original, epoch.advance()).await.unwrap());
        let key = Key::for_notice(&fixture.newer).unwrap();
        let mut reference = Reference {
            head: 1,
            visible: 1,
            correct: 0,
            corrupt: false,
            verified: false,
            approved: false,
        };
        let mut production = Production::new(&fixture);
        let repair = [
            Event::Approve,
            Event::Chunk(0),
            Event::Chunk(1),
            Event::Chunk(2),
        ];
        for event in schedule.into_iter().chain(repair).chain(repair) {
            let expected = reference.step(event);
            match event {
                Event::Newer => assert_eq!(
                    cache()
                        .begin(HOST.into(), fixture.newer.clone())
                        .await
                        .unwrap(),
                    key
                ),
                Event::Chunk(part) => assert_eq!(
                    cache()
                        .accept(
                            key.clone(),
                            HOST.into(),
                            fixture.reply(part, false)
                        )
                        .await
                        .is_err(),
                    expected.rejected,
                    "{schedule:?} {event:?}"
                ),
                Event::Corrupt => assert_eq!(
                    cache()
                        .accept(
                            key.clone(),
                            HOST.into(),
                            fixture.reply(0, true)
                        )
                        .await
                        .is_err(),
                    expected.rejected,
                    "{schedule:?} {event:?}"
                ),
                Event::Restart => {
                    production
                        .selection
                        .preference()
                        .store(dir.path())
                        .await
                        .unwrap();
                    production.selection = Selection::new(
                        Preference::load(dir.path()).await.unwrap(),
                    );
                }
                _ => {}
            }
            assert_eq!(
                cache().ready(key.clone()).await.unwrap().is_some(),
                expected.verified,
                "{schedule:?} {event:?}"
            );
            assert_eq!(
                production.step(event),
                expected,
                "{schedule:?} {event:?}"
            );
            let chosen = match expected.visible {
                1 => &fixture.older,
                2 => &fixture.middle,
                3 => &fixture.newer,
                _ => unreachable!(),
            };
            if store.reopen(HOST).await.unwrap().unwrap().notice() != chosen {
                let candidate =
                    store.candidate(HOST, chosen.clone()).await.unwrap();
                assert!(
                    store.commit(&candidate, epoch.advance()).await.unwrap()
                );
            }
            assert_eq!(
                store.reopen(HOST).await.unwrap().unwrap().notice(),
                chosen
            );
        }
        assert_eq!(
            store.reopen(HOST).await.unwrap().unwrap().notice(),
            &fixture.newer
        );
    }
}

#[hegel::test(test_cases = 120)]
fn client_release_model_generated_authority_changes_survive_restarts(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;
    let fixture = Fixture::new();
    let mut selection = Selection::new(following());
    let selected = Identity::from_notice(&fixture.older).unwrap();
    let mut active = Some(selected.clone());
    let mut head = fixture.older.clone();
    selection.observe(HOST, head.clone()).unwrap();
    let events = tc.draw(
        gs::vecs(gs::integers::<u8>().max_value(6))
            .min_size(6)
            .max_size(40),
    );
    let mut paired = HOST;
    let mut revoked = false;
    let mut expansion = false;
    let mut decision = true;
    let mut retired_before = 0;
    for (at, event) in events.iter().enumerate() {
        let generation = head.generation.get() + 1;
        match event {
            0 => {
                revoked = true;
                decision = false;
                retired_before = generation;
                head = Notice {
                    generation: generation.try_into().unwrap(),
                    release: Release::Withdrawn,
                    ..fixture.older.clone()
                };
                selection.observe(HOST, head.clone()).unwrap();
            }
            1 => {
                head = Notice {
                    generation: generation.try_into().unwrap(),
                    ..fixture.older.clone()
                };
                expansion = false;
                selection.observe(HOST, head.clone()).unwrap();
            }
            2 => paired = "other-host",
            3 => {
                head = Notice {
                    generation: generation.try_into().unwrap(),
                    ..fixture.newer.clone()
                };
                expansion = true;
                decision = false;
                selection.observe(HOST, head.clone()).unwrap();
            }
            4 => {
                let preference = selection.preference().clone();
                selection = Selection::new(preference);
                selection.observe(HOST, head.clone()).unwrap();
            }
            5 => {
                revoked = false;
                decision = true;
            }
            6 => paired = HOST,
            _ => unreachable!(),
        }
        let previous = active.clone();
        let target = Identity::from_notice(&head);
        let new_digest = Identity::from_notice(&fixture.newer).unwrap().digest;
        let effect =
            selection.decide(Some(paired), false, active.as_ref(), |id| {
                inspection(
                    true,
                    if revoked || (id.digest == new_digest && !decision) {
                        Consent::Denied
                    } else {
                        Consent::Approved
                    },
                )
            });
        active = match effect {
            Effect::Stage { release, .. }
            | Effect::Stay {
                release: Some(release),
                ..
            } => Some(release),
            Effect::Recover { .. } => None,
            Effect::ShowError { keep, .. } => keep,
            ref other => panic!("{events:?} at {at}: {other:?}"),
        };
        let eligible = |id: &Identity| {
            paired == HOST
                && id.generation.get() > retired_before
                && !revoked
                && (id.digest != new_digest || decision)
        };
        let previous_invalid =
            previous.as_ref().is_some_and(|id| !eligible(id));
        let keep = previous.filter(eligible);
        let expected = if paired != HOST || revoked || previous_invalid {
            None
        } else if expansion && !decision || target.is_none() {
            keep
        } else {
            target
        };
        assert_eq!(active, expected, "{events:?} at {at}");
    }
}
