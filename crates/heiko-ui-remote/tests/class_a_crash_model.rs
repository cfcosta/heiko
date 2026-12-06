//! Class A replicas that crash and come back from what they last saved.
//!
//! The computer and each phone send every edit as it is made (the phone's
//! outbox is written before it sends, the computer broadcasts at once),
//! but write their own state in the background. A crash between the two
//! takes a replica back to an older save, while its newest dots already
//! live on other replicas. The model checks the one rule that makes this
//! safe: no dot is ever minted twice, so a dot names one payload wherever
//! it is. A dot minted again with another payload is dropped by every
//! replica that saw the first, and both edits are lost for good.

use std::collections::BTreeMap;

use hegel::{TestCase, generators as gs};
use heiko_crdt::{Dot, Hlc, JoinSemilattice as _, ReplicaId};
use heiko_ui_remote::class_a::{ClassAState, PersistedClassA};
use serde_json::{Value, json};

/// The computer and two phones.
const REPLICAS: usize = 3;

struct Replica {
    live: PersistedClassA,
    /// What the last background save wrote, if one has.
    saved: Option<PersistedClassA>,
    wall_ms: u64,
}

struct CrashModel {
    replicas: Vec<Replica>,
    /// Deltas on their way, by the replica they are going to.
    in_flight: Vec<(usize, ClassAState)>,
    seq: u64,
}

impl CrashModel {
    fn new() -> Self {
        Self {
            replicas: (0..REPLICAS)
                .map(|_| Replica {
                    live: PersistedClassA::new(ReplicaId::random()),
                    saved: None,
                    wall_ms: 1_000,
                })
                .collect(),
            in_flight: Vec::new(),
            seq: 0,
        }
    }

    fn receive(&mut self, to: usize, delta: ClassAState) {
        let replica = &mut self.replicas[to];
        if let Some(max) = delta.max_hlc() {
            replica.live.hlc.receive(max, replica.wall_ms);
        }
        replica.live.state.join(delta);
    }
}

/// What a dot wrote: the key, its stamp and the value.
type Payload = (String, Hlc, Option<Value>);

/// Every UI entry in `state` by the dot that wrote it.
fn entries(state: &ClassAState) -> Vec<(Dot, Payload)> {
    state
        .ui
        .inner
        .store
        .0
        .iter()
        .flat_map(|((_, key), fun)| {
            fun.iter().map(move |(dot, (stamp, value))| {
                (*dot, (key.clone(), *stamp, value.clone()))
            })
        })
        .collect()
}

#[hegel::state_machine]
impl CrashModel {
    /// A replica sets a key and sends the delta to every other replica.
    #[rule(weight = 5)]
    fn edit(&mut self, tc: TestCase) {
        let who = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        let key = format!("k{}", tc.draw(gs::integers::<u8>().max_value(2)));
        self.seq += 1;
        let replica = &mut self.replicas[who];
        let stamp = replica.live.hlc.tick(replica.wall_ms);
        let id = replica.live.hlc.replica();
        let delta = replica.live.state.set_ui(
            "plugin",
            key,
            Some(json!(self.seq)),
            id,
            stamp,
        );
        for to in (0..REPLICAS).filter(|to| *to != who) {
            self.in_flight.push((to, delta.clone()));
        }
    }

    /// One delta arrives, sometimes more than once, in any order.
    #[rule(weight = 4)]
    fn deliver(&mut self, tc: TestCase) {
        if self.in_flight.is_empty() {
            return;
        }
        let at = tc
            .draw(gs::integers::<usize>().max_value(self.in_flight.len() - 1));
        let (to, delta) = if tc.draw(gs::booleans()) {
            self.in_flight[at].clone()
        } else {
            self.in_flight.remove(at)
        };
        self.receive(to, delta);
    }

    /// A replica's background save lands.
    #[rule(weight = 2)]
    fn save(&mut self, tc: TestCase) {
        let who = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        let replica = &mut self.replicas[who];
        replica.saved = Some(replica.live.clone());
    }

    /// A replica crashes and starts again from its last save, the way the
    /// computer's `load_crdt` and the phone's `connect` do.
    #[rule(weight = 2)]
    fn crash(&mut self, tc: TestCase) {
        let who = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        let replica = &mut self.replicas[who];
        replica.live = replica.saved.clone().map_or_else(
            || PersistedClassA::new(ReplicaId::random()),
            PersistedClassA::reopened,
        );
    }

    /// A replica's wall clock moves, backwards too.
    #[rule(weight = 1)]
    fn clock(&mut self, tc: TestCase) {
        let who = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        self.replicas[who].wall_ms =
            tc.draw(gs::integers::<u64>().min_value(1).max_value(2_000));
    }

    /// Two replicas swap their whole states, as a resync does.
    #[rule(weight = 1)]
    fn resync(&mut self, tc: TestCase) {
        let a = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        let b = tc.draw(gs::integers::<usize>().max_value(REPLICAS - 1));
        let (from_a, from_b) = (
            self.replicas[a].live.state.clone(),
            self.replicas[b].live.state.clone(),
        );
        self.receive(b, from_a);
        self.receive(a, from_b);
    }

    /// A dot names one payload on every replica and in every delta on
    /// its way.
    #[invariant(always_run)]
    fn no_dot_is_minted_twice(&self, _tc: TestCase) {
        let mut seen: BTreeMap<Dot, Payload> = BTreeMap::new();
        let states = self
            .replicas
            .iter()
            .map(|replica| &replica.live.state)
            .chain(self.in_flight.iter().map(|(_, delta)| delta));
        for state in states {
            for (dot, payload) in entries(state) {
                if let Some(earlier) = seen.insert(dot, payload.clone()) {
                    assert_eq!(
                        earlier, payload,
                        "dot {dot:?} was minted twice"
                    );
                }
            }
        }
    }

    /// Once every delta has arrived everywhere and every pair has
    /// resynced, the replicas agree.
    #[invariant(always_run)]
    fn settling_converges(&self, _tc: TestCase) {
        let mut states: Vec<ClassAState> = self
            .replicas
            .iter()
            .map(|replica| replica.live.state.clone())
            .collect();
        for (to, delta) in &self.in_flight {
            states[*to].join(delta.clone());
        }
        let mut all = ClassAState::new();
        for state in &states {
            all.join(state.clone());
        }
        for state in &mut states {
            state.join(all.clone());
            assert_eq!(*state, all);
        }
    }
}

#[hegel::test(test_cases = 300)]
fn crashed_replicas_never_mint_a_dot_twice(tc: TestCase) {
    hegel::stateful::machine(CrashModel::new())
        .steps(40)
        .run(tc);
}

/// The case the model found: a phone sends `(p, n)`, crashes before its
/// save, and edits again after the restart.
#[test]
fn an_edit_after_a_crash_does_not_reuse_a_sent_dot() {
    let mut phone = PersistedClassA::new(ReplicaId::random());
    let saved = phone.clone();
    let id = phone.hlc.replica();
    let stamp = phone.hlc.tick(1_000);
    let sent =
        phone
            .state
            .set_ui("plugin", "k", Some(json!("before")), id, stamp);

    let mut phone = saved.reopened();
    let id = phone.hlc.replica();
    let stamp = phone.hlc.tick(1_000);
    let again =
        phone
            .state
            .set_ui("plugin", "k2", Some(json!("after")), id, stamp);

    let mut computer = ClassAState::new();
    computer.join(sent);
    computer.join(again);
    phone.state.join(computer.clone());
    assert_eq!(
        computer.ui_value("plugin", "k"),
        Some(Some(&json!("before")))
    );
    assert_eq!(
        computer.ui_value("plugin", "k2"),
        Some(Some(&json!("after")))
    );
    assert_eq!(phone.state, computer);
}
