//! Comprehensive property-test, oracle, and regression suites for Eg-walker
//! and collaborative drafts (`egwalker.rs`):
//! - #68: Strong list specification by character identity (Def C.2, Lemma C.9,
//!   Theorem C.10)
//! - #69: Prepare/effect transitions and concurrent swaps (Lemmas C.3–C.8)
//! - #70: Maximal non-interleaving vs FugueMax (Weidner & Kleppmann §V Def 4 &
//!   Lemma 5)
//! - #71: Batched text edits & fast paths vs unbatched replay & forced generic
//!   replay
//! - #72: Preserving untouched character IDs across disjoint `edit_to` hunks
//! - #73: Critical-version replay safety, late-fork cut invalidation, and
//!   bounded replay work

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hegel::{TestCase, generators as gs};

use super::*;
use crate::canonical;

fn test_replicas() -> [ReplicaId; 3] {
    [
        ReplicaId::from_bytes([1; 16]),
        ReplicaId::from_bytes([2; 16]),
        ReplicaId::from_bytes([3; 16]),
    ]
}

/// Projects the causally ready subgraph of `events` to surviving `(ItemId, char)`
/// pairs using unsegmented full replay (bypassing all fast paths).
fn materialize_items(
    events: &BTreeMap<Dot, TextEvent>,
    custom_order: Option<&[Dot]>,
) -> Vec<(ItemId, char)> {
    let owned_order;
    let topo: &[Dot] = match custom_order {
        Some(ord) => ord,
        None => {
            owned_order = canonical_topo_order(events);
            &owned_order
        }
    };
    replay_segment(events, topo, &[], None)
        .into_iter()
        .map(|(nid, ch)| match nid {
            NodeId::Event(id) => (id, ch),
            NodeId::Placeholder(_) => {
                unreachable!("unsegmented replay has no placeholders")
            }
        })
        .collect()
}

/// Projects `events` to surviving `(ItemId, char)` pairs using critical-version
/// segmentation (carrying real `ItemId`s across cuts so #73 can verify both
/// text AND surviving identity).
fn materialize_items_critical(
    events: &BTreeMap<Dot, TextEvent>,
) -> Vec<(ItemId, char)> {
    let topo = canonical_topo_order(events);
    let n = topo.len();
    if n == 0 {
        return Vec::new();
    }
    let mut idx_of: HashMap<Dot, usize> = HashMap::with_capacity(n);
    for (i, &dot) in topo.iter().enumerate() {
        idx_of.insert(dot, i);
    }
    let cuts = find_critical_cuts(events, &topo, &idx_of);
    let mut surviving: Vec<(NodeId, char)> = Vec::new();
    let mut seg_start = 0usize;
    for &cut in cuts.iter().chain(std::iter::once(&n)) {
        let seg = &topo[seg_start..cut];
        surviving = replay_segment(events, seg, &surviving, None);
        seg_start = cut;
    }
    surviving
        .into_iter()
        .map(|(nid, ch)| match nid {
            NodeId::Event(id) => (id, ch),
            NodeId::Placeholder(_) => unreachable!("carried real ItemIds"),
        })
        .collect()
}

/// Computes the exact transitive ancestor closure of `roots` within `events`
/// (including `roots` themselves).
fn causal_closure(
    events: &BTreeMap<Dot, TextEvent>,
    roots: &[Dot],
) -> BTreeMap<Dot, TextEvent> {
    let mut visited = BTreeSet::new();
    let mut stack: Vec<Dot> = roots.to_vec();
    while let Some(d) = stack.pop() {
        if visited.insert(d)
            && let Some(ev) = events.get(&d)
        {
            for &p in &ev.parents {
                if events.contains_key(&p) {
                    stack.push(p);
                }
            }
        }
    }
    visited
        .into_iter()
        .filter_map(|d| events.get(&d).cloned().map(|ev| (d, ev)))
        .collect()
}

/// Independently derives the ready frontier of `events` without calling
/// `EgText::ready_frontier`.
fn independent_ready_frontier(events: &BTreeMap<Dot, TextEvent>) -> Vec<Dot> {
    // Fixed-point ready set: an event is ready iff all its parents are ready.
    let mut ready = BTreeSet::new();
    loop {
        let mut changed = false;
        for (&dot, ev) in events {
            if !ready.contains(&dot)
                && ev.parents.iter().all(|p| ready.contains(p))
            {
                ready.insert(dot);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut has_ready_child = BTreeSet::new();
    for &dot in &ready {
        for &p in &events[&dot].parents {
            if ready.contains(&p) {
                has_ready_child.insert(p);
            }
        }
    }
    ready
        .into_iter()
        .filter(|d| !has_ready_child.contains(d))
        .collect()
}

/// Generates a causally valid 3-replica history with repeated Unicode scalars,
/// branching, partial joins, and overlapping range deletes, recording exact
/// per-event oracle observations (inserted IDs, requested range, deleted IDs).
struct OracleHistory {
    events: BTreeMap<Dot, TextEvent>,
    docs: [EgText; 3],
    deltas: Vec<EgText>,
    /// Intermediate partial views observed on replicas during generation.
    cuts: Vec<BTreeSet<Dot>>,
    /// For each Insert event: `(pos, Vec<(ItemId, char)>)`.
    inserted: BTreeMap<Dot, (usize, Vec<(ItemId, char)>)>,
    /// For each Delete event: exact `Vec<ItemId>` visible at `[pos..pos+len]`
    /// in the author's view when the delete was created.
    deleted_targets: BTreeMap<Dot, Vec<ItemId>>,
}

fn gen_oracle_history(tc: &TestCase, max_steps: usize) -> OracleHistory {
    let rs = test_replicas();
    let mut docs = [EgText::new(), EgText::new(), EgText::new()];
    let mut deltas = Vec::new();
    let mut cuts = Vec::new();
    let mut inserted = BTreeMap::new();
    let mut deleted_targets = BTreeMap::new();

    // Repeated characters and multi-byte Unicode scalars to expose identity
    // bugs that string-only comparisons would hide.
    let snippets = ["a", "aa", "ab", "b", "🦀", "🦀a", "日日"];
    let steps =
        tc.draw(gs::integers::<usize>().min_value(1).max_value(max_steps));

    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        match tc.draw(gs::integers::<u8>().max_value(4)) {
            0 | 1 => {
                let view = materialize_items(docs[i].events(), None);
                let pos =
                    tc.draw(gs::integers::<usize>().max_value(view.len()));
                let s = snippets[tc.draw(
                    gs::integers::<usize>().max_value(snippets.len() - 1),
                )];
                let delta = docs[i].insert(pos, s, rs[i]);
                let dot = *delta.events().keys().next().unwrap();
                let chars: Vec<(ItemId, char)> = s
                    .chars()
                    .enumerate()
                    .map(|(off, ch)| {
                        (
                            ItemId {
                                dot,
                                offset: off as u32,
                            },
                            ch,
                        )
                    })
                    .collect();
                inserted.insert(dot, (pos, chars));
                deltas.push(delta);
                cuts.push(docs[i].events().keys().copied().collect());
            }
            2 => {
                let view = materialize_items(docs[i].events(), None);
                if !view.is_empty() {
                    let pos = tc.draw(
                        gs::integers::<usize>().max_value(view.len() - 1),
                    );
                    let max_del = (view.len() - pos).min(4);
                    let del_len = tc.draw(
                        gs::integers::<usize>().min_value(1).max_value(max_del),
                    );
                    let targets: Vec<ItemId> = view[pos..pos + del_len]
                        .iter()
                        .map(|(id, _)| *id)
                        .collect();
                    let delta = docs[i].delete(pos, del_len, rs[i]);
                    let dot = *delta.events().keys().next().unwrap();
                    deleted_targets.insert(dot, targets);
                    deltas.push(delta);
                    cuts.push(docs[i].events().keys().copied().collect());
                }
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = docs[j].clone();
                    docs[i].join(other);
                    cuts.push(docs[i].events().keys().copied().collect());
                }
            }
        }
    }

    let mut merged = docs[0].clone();
    merged.join(docs[1].clone());
    merged.join(docs[2].clone());
    cuts.push(merged.events().keys().copied().collect());

    OracleHistory {
        events: merged.events().clone(),
        docs,
        deltas,
        cuts,
        inserted,
        deleted_targets,
    }
}

// ===========================================================================
// Issue #68: Strong list specification by character identity
// (Eg-walker Appendix C, Definition C.2, Lemma C.9, Theorem C.10)
// ===========================================================================

fn check_strong_list_spec(history: &OracleHistory) {
    // Also add single-event causal closures `Anc(e) ∪ {e}` to verify insert
    // placement immediately after every operation.
    let mut all_cuts: Vec<BTreeSet<Dot>> = history.cuts.clone();
    for &dot in history.events.keys() {
        let sub = causal_closure(&history.events, &[dot]);
        all_cuts.push(sub.keys().copied().collect());
    }

    // Track pairwise relative ordering `(a, b)` -> `a < b` across all cuts.
    let mut global_order: HashMap<(ItemId, ItemId), bool> = HashMap::new();

    for cut in &all_cuts {
        let sub_events: BTreeMap<Dot, TextEvent> = cut
            .iter()
            .filter_map(|d| history.events.get(d).cloned().map(|e| (*d, e)))
            .collect();
        let actual = materialize_items(&sub_events, None);

        // 1. Exact-once surviving membership & values.
        let mut expected_alive: BTreeMap<ItemId, char> = BTreeMap::new();
        for &dot in cut {
            if let Some((_, chars)) = history.inserted.get(&dot) {
                for &(id, ch) in chars {
                    expected_alive.insert(id, ch);
                }
            }
        }
        for &dot in cut {
            if let Some(targets) = history.deleted_targets.get(&dot) {
                for id in targets {
                    expected_alive.remove(id);
                }
            }
        }

        let mut seen = BTreeSet::new();
        for &(id, ch) in &actual {
            assert!(
                seen.insert(id),
                "duplicate ItemId {id:?} in cut {cut:?}\nactual: {actual:?}\nevents: {:#?}",
                history.events
            );
            assert_eq!(
                expected_alive.get(&id).copied(),
                Some(ch),
                "unexpected or wrong-value item ({id:?}, {ch:?}) in cut {cut:?}\nexpected: {expected_alive:?}\nactual: {actual:?}\nevents: {:#?}",
                history.events
            );
        }
        assert_eq!(
            seen.len(),
            expected_alive.len(),
            "surviving ItemId count mismatch in cut {cut:?}\nexpected: {expected_alive:?}\nactual: {actual:?}\nevents: {:#?}",
            history.events
        );

        // 2. Relative order consistency across all cuts (Theorem C.10).
        for a_idx in 0..actual.len() {
            for b_idx in (a_idx + 1)..actual.len() {
                let a = actual[a_idx].0;
                let b = actual[b_idx].0;
                let (lo, hi, lo_before_hi) =
                    if a < b { (a, b, true) } else { (b, a, false) };
                if let Some(&prev) = global_order.get(&(lo, hi)) {
                    assert_eq!(
                        prev, lo_before_hi,
                        "relative order reversed for ({lo:?}, {hi:?}) in cut {cut:?}\nactual: {actual:?}\nevents: {:#?}",
                        history.events
                    );
                } else {
                    global_order.insert((lo, hi), lo_before_hi);
                }
            }
        }
    }

    // 3. Insert range placement immediately after each insert operation.
    for (&dot, (pos, expected_chars)) in &history.inserted {
        let sub = causal_closure(&history.events, &[dot]);
        let view = materialize_items(&sub, None);
        assert!(
            *pos + expected_chars.len() <= view.len(),
            "insert {dot:?} at pos {pos} out of bounds in view {view:?}"
        );
        assert_eq!(
            &view[*pos..*pos + expected_chars.len()],
            expected_chars.as_slice(),
            "insert {dot:?} did not occupy requested range {pos}..{} in immediate view\nview: {view:?}\nevents: {:#?}",
            *pos + expected_chars.len(),
            history.events
        );
    }
}

#[hegel::test(test_cases = 150)]
fn issue_68_strong_list_spec_by_character_identity(tc: TestCase) {
    let history = gen_oracle_history(&tc, 22);
    check_strong_list_spec(&history);
}

#[test]
fn issue_68_repeated_chars_delete_targets_exact_id() {
    let [r_a, r_b, _] = test_replicas();
    let mut a = EgText::new();
    let d_init = a.insert(0, "aa", r_a);
    let init_dot = *d_init.events().keys().next().unwrap();

    let mut b = a.clone();
    // Replica A deletes the FIRST 'a' (offset 0).
    let d_a = a.delete(0, 1, r_a);
    // Replica B inserts 'X' after the FIRST 'a' (between offset 0 and offset 1).
    let d_b = b.insert(1, "X", r_b);
    let b_dot = *d_b.events().keys().next().unwrap();

    a.join(d_b);
    b.join(d_a);
    assert_eq!(a, b);

    let items = materialize_items(a.events(), None);
    // Offset 0 was deleted; 'X' and offset 1 MUST survive in order ['X', 'a'@1].
    assert_eq!(
        items,
        vec![
            (
                ItemId {
                    dot: b_dot,
                    offset: 0
                },
                'X'
            ),
            (
                ItemId {
                    dot: init_dot,
                    offset: 1
                },
                'a'
            ),
        ]
    );
}

#[test]
fn issue_68_concurrent_double_delete_and_insert_inside_deleted_range() {
    let [r_a, r_b, r_c] = test_replicas();
    let mut base = EgText::new();
    let d0 = base.insert(0, "a🦀🦀b", r_a);
    let d0_dot = *d0.events().keys().next().unwrap();

    let mut a = base.clone();
    let mut b = base.clone();
    let mut c = base;

    // A and B both concurrently delete the middle two crabs [1..3].
    let d_a = a.delete(1, 2, r_a);
    let d_b = b.delete(1, 2, r_b);
    // C concurrently inserts "日" INSIDE the deleted range at pos 2.
    let d_c = c.insert(2, "日", r_c);
    let c_dot = *d_c.events().keys().next().unwrap();

    a.join(d_b);
    a.join(d_c);
    b.join(d_a.clone());
    b.join(c.clone());
    assert_eq!(a, b);

    let items = materialize_items(a.events(), None);
    assert_eq!(
        items,
        vec![
            (
                ItemId {
                    dot: d0_dot,
                    offset: 0
                },
                'a'
            ),
            (
                ItemId {
                    dot: c_dot,
                    offset: 0
                },
                '日'
            ),
            (
                ItemId {
                    dot: d0_dot,
                    offset: 3
                },
                'b'
            ),
        ]
    );
}

// ===========================================================================
// Issue #69: Prepare/effect transitions and concurrent swaps
// (Eg-walker Appendix C, Lemmas C.3–C.8)
// ===========================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
struct SemanticItem {
    id: NodeId,
    ch: char,
    origin_left: Option<NodeId>,
    origin_right: Option<NodeId>,
    prepare_state: PrepareState,
    effect_deleted: bool,
}

struct ReplayMachine<'a> {
    events: &'a BTreeMap<Dot, TextEvent>,
    topo: Vec<Dot>,
    idx_of: HashMap<Dot, usize>,
    words: usize,
    anc: Vec<u64>,
    items: Vec<Item>,
    item_pos: HashMap<NodeId, usize>,
    event_items: Vec<Vec<NodeId>>,
    current_version: Vec<u64>,
    applied_count: usize,
}

impl<'a> ReplayMachine<'a> {
    fn new(events: &'a BTreeMap<Dot, TextEvent>, topo: Vec<Dot>) -> Self {
        let n = topo.len();
        let mut idx_of = HashMap::with_capacity(n);
        for (i, &dot) in topo.iter().enumerate() {
            idx_of.insert(dot, i);
        }
        let words = n.div_ceil(64).max(1);
        let mut anc = vec![0u64; n * words];
        for (i, &dot) in topo.iter().enumerate() {
            let row_start = i * words;
            for &p in &events[&dot].parents {
                if let Some(&p_idx) = idx_of.get(&p) {
                    set_bit(&mut anc[row_start..row_start + words], p_idx);
                    if p_idx < i {
                        let (head, tail) = anc.split_at_mut(row_start);
                        let p_start = p_idx * words;
                        or_bits(
                            &mut tail[..words],
                            &head[p_start..p_start + words],
                        );
                    }
                }
            }
        }
        Self {
            events,
            topo,
            idx_of,
            words,
            anc,
            items: Vec::new(),
            item_pos: HashMap::new(),
            event_items: vec![Vec::new(); n],
            current_version: vec![0u64; words],
            applied_count: 0,
        }
    }

    fn semantic_state(&self) -> Vec<SemanticItem> {
        self.items
            .iter()
            .map(|it| SemanticItem {
                id: it.id,
                ch: it.ch,
                origin_left: it.origin_left,
                origin_right: it.origin_right,
                prepare_state: it.prepare_state,
                effect_deleted: it.effect_deleted,
            })
            .collect()
    }

    fn prepare_visible_ids(&self) -> Vec<(ItemId, char)> {
        self.items
            .iter()
            .filter(|it| it.prepare_state == PrepareState::Inserted)
            .map(|it| match it.id {
                NodeId::Event(id) => (id, it.ch),
                NodeId::Placeholder(_) => unreachable!(),
            })
            .collect()
    }

    fn effect_visible_ids(&self) -> Vec<(ItemId, char)> {
        self.items
            .iter()
            .filter(|it| !it.effect_deleted)
            .map(|it| match it.id {
                NodeId::Event(id) => (id, it.ch),
                NodeId::Placeholder(_) => unreachable!(),
            })
            .collect()
    }

    fn move_prepare_to_bits(&mut self, target: &[u64]) {
        if self.current_version.as_slice() == target {
            return;
        }
        for w in (0..self.words).rev() {
            let mut diff = self.current_version[w] & !target[w];
            while diff != 0 {
                let bit = 63 - (diff.leading_zeros() as usize);
                let e = w * 64 + bit;
                retreat_event(
                    &self.events[&self.topo[e]].op,
                    &self.event_items[e],
                    &mut self.items,
                    &self.item_pos,
                );
                diff &= !(1u64 << bit);
            }
            self.current_version[w] &= target[w];
        }
        for w in 0..self.words {
            let mut diff = target[w] & !self.current_version[w];
            while diff != 0 {
                let bit = diff.trailing_zeros() as usize;
                let e = w * 64 + bit;
                advance_event(
                    &self.events[&self.topo[e]].op,
                    &self.event_items[e],
                    &mut self.items,
                    &self.item_pos,
                );
                diff &= diff - 1;
            }
            self.current_version[w] = target[w];
        }
    }

    fn move_prepare_to_dots(&mut self, dots: &BTreeSet<Dot>) {
        let mut target = vec![0u64; self.words];
        for &d in dots {
            if let Some(&idx) = self.idx_of.get(&d) {
                assert!(
                    idx < self.applied_count,
                    "cannot prepare unapplied event"
                );
                set_bit(&mut target, idx);
            }
        }
        self.move_prepare_to_bits(&target);
    }

    fn prepare_for_next(&mut self) {
        let i = self.applied_count;
        let target = self.anc[i * self.words..(i + 1) * self.words].to_vec();
        self.move_prepare_to_bits(&target);
    }

    fn apply_next_prepared(&mut self) {
        let i = self.applied_count;
        let dot = self.topo[i];
        let ev = &self.events[&dot];
        match &ev.op {
            TextOpKind::Insert { pos, content } => {
                for (offset, ch) in content.chars().enumerate() {
                    let id = NodeId::Event(ItemId {
                        dot,
                        offset: u32::try_from(offset).unwrap(),
                    });
                    integrate_char(
                        &mut self.items,
                        &mut self.item_pos,
                        (*pos as usize) + offset,
                        id,
                        ch,
                    );
                    self.event_items[i].push(id);
                }
            }
            TextOpKind::Delete { pos, len } => {
                let start = *pos as usize;
                let count = *len as usize;
                let mut visible = 0usize;
                let mut deleted = 0usize;
                for item in &mut self.items {
                    if item.prepare_state == PrepareState::Inserted {
                        if visible >= start && deleted < count {
                            item.effect_deleted = true;
                            item.prepare_state = PrepareState::Deleted(1);
                            self.event_items[i].push(item.id);
                            deleted += 1;
                            if deleted == count {
                                break;
                            }
                        }
                        visible += 1;
                    }
                }
            }
        }
        set_bit(&mut self.current_version, i);
        self.applied_count += 1;
    }

    fn step_next(&mut self) {
        self.prepare_for_next();
        self.apply_next_prepared();
    }

    fn run_to_end(&mut self) {
        while self.applied_count < self.topo.len() {
            self.step_next();
        }
    }
}

fn check_c3_c4_and_swaps(history: &OracleHistory) {
    let topo = canonical_topo_order(&history.events);
    let mut m = ReplayMachine::new(&history.events, topo.clone());

    // C.3 / C.4: before each event, prepare-visible IDs == Anc(e) oracle view,
    // delete targets are prepare-visible, and retreat/advance round-trips
    // modify only the event's own records and never effect state.
    for (i, &dot) in topo.iter().enumerate() {
        m.prepare_for_next();
        let ev = &history.events[&dot];
        let parent_closure = causal_closure(&history.events, &ev.parents);
        let expected_prepare = materialize_items(&parent_closure, None);
        assert_eq!(
            m.prepare_visible_ids(),
            expected_prepare,
            "C.3 violation before applying {dot:?}"
        );

        if let Some(expected_targets) = history.deleted_targets.get(&dot) {
            let visible_set: BTreeSet<ItemId> = m
                .prepare_visible_ids()
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            for t in expected_targets {
                assert!(
                    visible_set.contains(t),
                    "C.3 violation: delete target {t:?} not prepare-visible before {dot:?}"
                );
            }
        }

        m.apply_next_prepared();

        // Legal retreat & re-advance round-trip of event `i` (C.4):
        let before_retreat = m.semantic_state();
        let effect_before: Vec<bool> =
            before_retreat.iter().map(|it| it.effect_deleted).collect();
        let affected: BTreeSet<NodeId> =
            m.event_items[i].iter().copied().collect();

        retreat_event(&ev.op, &m.event_items[i], &mut m.items, &m.item_pos);
        let after_retreat = m.semantic_state();
        for (b, a) in before_retreat.iter().zip(after_retreat.iter()) {
            assert_eq!(b.id, a.id);
            assert_eq!(b.origin_left, a.origin_left);
            assert_eq!(b.origin_right, a.origin_right);
            assert_eq!(b.effect_deleted, a.effect_deleted);
            if !affected.contains(&b.id) {
                assert_eq!(
                    b.prepare_state, a.prepare_state,
                    "C.4 violation: retreat of {dot:?} touched unrelated item {:?}",
                    b.id
                );
            }
        }
        advance_event(&ev.op, &m.event_items[i], &mut m.items, &m.item_pos);
        let after_readvance = m.semantic_state();
        assert_eq!(
            before_retreat, after_readvance,
            "C.4 violation: retreat+advance round-trip of {dot:?} did not restore semantic state"
        );
        let effect_after: Vec<bool> =
            after_readvance.iter().map(|it| it.effect_deleted).collect();
        assert_eq!(effect_before, effect_after);
    }

    // C.5 / C.6 / C.7: adjacent swaps of incomparable events in `topo`.
    for k in 0..topo.len().saturating_sub(1) {
        let a = topo[k];
        let b = topo[k + 1];
        if history.events[&b].parents.contains(&a) {
            continue;
        }
        let mut swapped = topo.clone();
        swapped.swap(k, k + 1);

        let mut m1 = ReplayMachine::new(&history.events, topo.clone());
        let mut m2 = ReplayMachine::new(&history.events, swapped);

        for _ in 0..(k + 2) {
            m1.step_next();
            m2.step_next();
        }

        // Restore BOTH machines to the exact same prepare frontier:
        // (1) the union of all applied events `topo[..k+2]`
        let union_frontier: BTreeSet<Dot> =
            topo[..k + 2].iter().copied().collect();
        m1.move_prepare_to_dots(&union_frontier);
        m2.move_prepare_to_dots(&union_frontier);
        assert_eq!(
            m1.semantic_state(),
            m2.semantic_state(),
            "C.5–C.7 violation after swapping adjacent incomparable ({a:?}, {b:?}) at union frontier"
        );

        // (2) the intersection `Anc(a) ∩ Anc(b)`
        let anc_a: BTreeSet<Dot> =
            causal_closure(&history.events, &history.events[&a].parents)
                .into_keys()
                .collect();
        let anc_b: BTreeSet<Dot> =
            causal_closure(&history.events, &history.events[&b].parents)
                .into_keys()
                .collect();
        let inter: BTreeSet<Dot> =
            anc_a.intersection(&anc_b).copied().collect();
        m1.move_prepare_to_dots(&inter);
        m2.move_prepare_to_dots(&inter);
        assert_eq!(
            m1.semantic_state(),
            m2.semantic_state(),
            "C.5–C.7 violation after swapping ({a:?}, {b:?}) at intersection frontier"
        );

        // (3) Full replay continuation to the end.
        m1.run_to_end();
        m2.run_to_end();
        let all_dots: BTreeSet<Dot> = topo.iter().copied().collect();
        m1.move_prepare_to_dots(&all_dots);
        m2.move_prepare_to_dots(&all_dots);
        assert_eq!(m1.semantic_state(), m2.semantic_state());
        assert_eq!(m1.effect_visible_ids(), m2.effect_visible_ids());
    }
}

#[hegel::test(test_cases = 120)]
fn issue_69_prepare_effect_transitions_and_concurrent_swaps(tc: TestCase) {
    let history = gen_oracle_history(&tc, 18);
    check_c3_c4_and_swaps(&history);
}

#[test]
fn issue_69_concurrent_double_delete_retreat_one_keeps_deleted() {
    let [r_a, r_b, _] = test_replicas();
    let mut base = EgText::new();
    let d0 = base.insert(0, "xyz", r_a);
    let d0_dot = *d0.events().keys().next().unwrap();

    let mut a = base.clone();
    let mut b = base;
    let d_a = a.delete(1, 1, r_a); // deletes 'y'
    let d_b = b.delete(1, 1, r_b); // concurrently deletes 'y'
    let da_dot = *d_a.events().keys().next().unwrap();
    let db_dot = *d_b.events().keys().next().unwrap();

    a.join(d_b);
    let topo = vec![d0_dot, da_dot, db_dot];
    let mut m = ReplayMachine::new(a.events(), topo);
    m.run_to_end();

    // Advance prepare cursor to include ALL three events: 'y' has Deleted(2).
    let all: BTreeSet<Dot> = [d0_dot, da_dot, db_dot].into_iter().collect();
    m.move_prepare_to_dots(&all);
    let y_id = NodeId::Event(ItemId {
        dot: d0_dot,
        offset: 1,
    });
    assert_eq!(
        m.items[m.item_pos[&y_id]].prepare_state,
        PrepareState::Deleted(2)
    );

    // Retreat ONLY `db_dot`: 'y' drops from Deleted(2) -> Deleted(1), still not
    // prepare-visible, effect_deleted unchanged.
    let only_a: BTreeSet<Dot> = [d0_dot, da_dot].into_iter().collect();
    m.move_prepare_to_dots(&only_a);
    assert_eq!(
        m.items[m.item_pos[&y_id]].prepare_state,
        PrepareState::Deleted(1)
    );
    assert!(m.items[m.item_pos[&y_id]].effect_deleted);

    // Retreat `da_dot` too: 'y' returns to PrepareState::Inserted, still
    // effect_deleted == true!
    let only_base: BTreeSet<Dot> = [d0_dot].into_iter().collect();
    m.move_prepare_to_dots(&only_base);
    assert_eq!(
        m.items[m.item_pos[&y_id]].prepare_state,
        PrepareState::Inserted
    );
    assert!(m.items[m.item_pos[&y_id]].effect_deleted);

    // Advance both back: returns to Deleted(2).
    m.move_prepare_to_dots(&all);
    assert_eq!(
        m.items[m.item_pos[&y_id]].prepare_state,
        PrepareState::Deleted(2)
    );
}

#[test]
fn issue_69_exhaustive_small_dag_swaps_all_op_pairs() {
    // Construct a DAG with unequal frontiers and overlapping ranges covering
    // all three incomparable pair kinds: Insert/Insert, Insert/Delete,
    // Delete/Delete.
    let [r_a, r_b, _] = test_replicas();
    let mut base = EgText::new();
    base.insert(0, "abcd", r_a);

    let mut a = base.clone();
    let mut b = base;
    // Branch A: insert "XY" at 1, then delete [2..4] ("Yb").
    let a1 = a.insert(1, "XY", r_a);
    let a2 = a.delete(2, 2, r_a);
    // Branch B: delete [1..3] ("bc"), then insert "Z" at 1.
    let b1 = b.delete(1, 2, r_b);
    let b2 = b.insert(1, "Z", r_b);

    let mut merged = a.clone();
    merged.join(b1);
    merged.join(b2);
    let _ = (a1, a2);

    // Enumerate EVERY valid topological ordering of the 5-event DAG and check
    // all pairs produce identical semantic state and effect output.
    let events = merged.events();
    let dots: Vec<Dot> = events.keys().copied().collect();
    let mut all_orders: Vec<Vec<Dot>> = Vec::new();
    fn gen_orders(
        events: &BTreeMap<Dot, TextEvent>,
        dots: &[Dot],
        cur: &mut Vec<Dot>,
        used: &mut HashSet<Dot>,
        out: &mut Vec<Vec<Dot>>,
    ) {
        if cur.len() == dots.len() {
            out.push(cur.clone());
            return;
        }
        for &d in dots {
            if !used.contains(&d)
                && events[&d].parents.iter().all(|p| used.contains(p))
            {
                used.insert(d);
                cur.push(d);
                gen_orders(events, dots, cur, used, out);
                cur.pop();
                used.remove(&d);
            }
        }
    }
    gen_orders(
        events,
        &dots,
        &mut Vec::new(),
        &mut HashSet::new(),
        &mut all_orders,
    );
    assert_eq!(
        all_orders.len(),
        6,
        "2-step x 2-step fork has C(4,2)=6 orders"
    );

    let all_set: BTreeSet<Dot> = dots.iter().copied().collect();
    let mut baseline: Option<Vec<SemanticItem>> = None;
    for ord in all_orders {
        let mut m = ReplayMachine::new(events, ord);
        m.run_to_end();
        m.move_prepare_to_dots(&all_set);
        let state = m.semantic_state();
        if let Some(ref base_state) = baseline {
            assert_eq!(&state, base_state);
        } else {
            baseline = Some(state);
        }
    }
}

// ===========================================================================
// Issue #70: Maximal non-interleaving against the FugueMax specification
// (Weidner & Kleppmann, "The Art of the Fugue", §V Definition 4 & Lemma 5)
// ===========================================================================

/// Independent FugueMax tree oracle (Weidner & Kleppmann §IV–V).
///
/// Computes `(origin_left, origin_right)` directly from the author's causal
/// view `Anc(e)` and inserts into a FugueMax tree (completely independent of
/// Heiko's `integrate_char`).
struct FugueMaxOracle {
    /// Node `None` is the virtual root `LEFT`. Real nodes are `Some(ItemId)`.
    parent: HashMap<Option<ItemId>, Option<ItemId>>,
    left_children: HashMap<Option<ItemId>, BTreeSet<ItemId>>,
    /// Right children in FugueMax order (see [`Self::insert`]).
    right_children: HashMap<Option<ItemId>, Vec<ItemId>>,
    chars: HashMap<ItemId, char>,
    /// Recorded `(origin_left, origin_right)` per inserted item.
    origins: HashMap<ItemId, (Option<ItemId>, Option<ItemId>)>,
}

impl FugueMaxOracle {
    fn new() -> Self {
        Self {
            parent: HashMap::new(),
            left_children: HashMap::new(),
            right_children: HashMap::new(),
            chars: HashMap::new(),
            origins: HashMap::new(),
        }
    }

    fn is_ancestor(
        &self,
        anc: Option<ItemId>,
        mut node: Option<ItemId>,
    ) -> bool {
        loop {
            if node == anc {
                return true;
            }
            match self.parent.get(&node) {
                Some(&p) => node = p,
                None => return false,
            }
        }
    }

    fn insert(
        &mut self,
        id: ItemId,
        ch: char,
        origin_left: Option<ItemId>,
        origin_right: Option<ItemId>,
    ) {
        self.chars.insert(id, ch);
        self.origins.insert(id, (origin_left, origin_right));
        // FugueMax attachment rule:
        // If `origin_right` exists and `origin_left` is an ancestor of
        // `origin_right` in the tree, attach `id` as a left child of
        // `origin_right`; otherwise attach as a right child of `origin_left`.
        if let Some(r) = origin_right
            && self.is_ancestor(origin_left, Some(r))
        {
            self.parent.insert(Some(id), Some(r));
            self.left_children.entry(Some(r)).or_default().insert(id);
        } else {
            // FugueMax orders right siblings by their right origin, the one
            // whose right origin lies further right first (`None`, the end
            // of the document, furthest), and by ID when right origins tie.
            // Plain Fugue orders them by ID alone; that is what Fugue and
            // FugueMax differ in, and FugueMax is what YjsMod computes.
            // Existing items never change relative order, so a sibling's
            // place is fixed when it arrives.
            let order: HashMap<ItemId, usize> = self
                .traverse()
                .into_iter()
                .enumerate()
                .map(|(pos, (item, _))| (item, pos))
                .collect();
            let right_pos =
                |right: Option<ItemId>| right.map_or(usize::MAX, |r| order[&r]);
            let key = (std::cmp::Reverse(right_pos(origin_right)), id);
            let siblings = self.right_children.entry(origin_left).or_default();
            let at = siblings
                .iter()
                .position(|sibling| {
                    let sibling_right = self.origins[sibling].1;
                    key < (
                        std::cmp::Reverse(right_pos(sibling_right)),
                        *sibling,
                    )
                })
                .unwrap_or(siblings.len());
            siblings.insert(at, id);
            self.parent.insert(Some(id), origin_left);
        }
    }

    fn traverse(&self) -> Vec<(ItemId, char)> {
        fn walk(
            tree: &FugueMaxOracle,
            node: Option<ItemId>,
            out: &mut Vec<(ItemId, char)>,
        ) {
            if let Some(lefts) = tree.left_children.get(&node) {
                for &child in lefts {
                    walk(tree, Some(child), out);
                }
            }
            if let Some(id) = node {
                out.push((id, tree.chars[&id]));
            }
            if let Some(rights) = tree.right_children.get(&node) {
                for &child in rights {
                    walk(tree, Some(child), out);
                }
            }
        }
        let mut out = Vec::with_capacity(self.chars.len());
        walk(self, None, &mut out);
        out
    }
}

type OriginMap = HashMap<ItemId, (Option<ItemId>, Option<ItemId>)>;

/// Runs the independent FugueMax oracle over a single-char event DAG (including
/// deletes so deleted-anchor cases are faithfully modeled).
fn run_fuguemax_oracle(
    events: &BTreeMap<Dot, TextEvent>,
) -> (Vec<(ItemId, char)>, OriginMap) {
    let topo = canonical_topo_order(events);
    let mut oracle = FugueMaxOracle::new();
    let mut deleted_in_event: HashMap<Dot, Vec<ItemId>> = HashMap::new();

    for &dot in &topo {
        let ev = &events[&dot];
        let anc_dots: BTreeSet<Dot> =
            causal_closure(events, &ev.parents).into_keys().collect();
        let mut anc_deleted: BTreeSet<ItemId> = BTreeSet::new();
        for &d in &anc_dots {
            if let Some(targs) = deleted_in_event.get(&d) {
                anc_deleted.extend(targs.iter().copied());
            }
        }
        // Items that existed in `Anc(e)` (inserted by an event in `anc_dots`),
        // in their current FugueMax tree order.
        let anc_all: Vec<ItemId> = oracle
            .traverse()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| anc_dots.contains(&id.dot))
            .collect();

        match &ev.op {
            TextOpKind::Insert { pos, content } => {
                assert_eq!(
                    content.chars().count(),
                    1,
                    "FugueMax oracle expects single-char insert events"
                );
                let ch = content.chars().next().unwrap();
                let cur_pos = *pos as usize;
                let (left_idx, origin_left) = if cur_pos == 0 {
                    (0, None)
                } else {
                    let mut seen = 0;
                    let mut found = None;
                    let mut last_vis = None;
                    for (idx, &id) in anc_all.iter().enumerate() {
                        if !anc_deleted.contains(&id) {
                            last_vis = Some((idx + 1, Some(id)));
                            seen += 1;
                            if seen == cur_pos {
                                found = Some((idx + 1, Some(id)));
                                break;
                            }
                        }
                    }
                    found.or(last_vis).unwrap_or((0, None))
                };
                let origin_right = anc_all.get(left_idx).copied();
                oracle.insert(
                    ItemId { dot, offset: 0 },
                    ch,
                    origin_left,
                    origin_right,
                );
            }
            TextOpKind::Delete { pos, len } => {
                let start = *pos as usize;
                let count = *len as usize;
                let targets: Vec<ItemId> = anc_all
                    .iter()
                    .copied()
                    .filter(|id| !anc_deleted.contains(id))
                    .skip(start)
                    .take(count)
                    .collect();
                deleted_in_event.insert(dot, targets);
            }
        }
    }

    let all_deleted: BTreeSet<ItemId> = deleted_in_event
        .values()
        .flat_map(|v| v.iter().copied())
        .collect();
    let full_order = oracle.traverse();
    let surviving = full_order
        .into_iter()
        .filter(|(id, _)| !all_deleted.contains(id))
        .collect();
    (surviving, oracle.origins)
}

/// Checks Weidner & Kleppmann Definition 4 & Lemma 5 directly on a full
/// (including tombstones) item order plus origins and causal ancestry:
/// 1. Forward non-interleaving: if `origin_left(x') == Some(x)`, no item `y`
///    concurrent with `x'` lies strictly between `x` and `x'` unless `y` is a
///    descendant of `x` (i.e. `x` is in `Anc(y)`).
/// 2. Compatible backward non-interleaving (with Lemma 5 / Fig. 6 exception):
///    if `origin_right(x') == Some(x)` and `origin_left(x') == origin_left(x)`,
///    no item `y` concurrent with `x'` lies strictly between `x'` and `x`
///    unless `origin_right(y) == Some(x)` (a concurrent backward sibling of
///    `x` with larger ID) or `y` causally follows `x`.
/// 3. Identical origins deterministic ID order: if `origins(u) == origins(v)`,
///    then `pos(u) < pos(v) <=> u < v`.
fn assert_fuguemax_properties(
    events: &BTreeMap<Dot, TextEvent>,
    full_order: &[(ItemId, char)],
    origins: &HashMap<ItemId, (Option<ItemId>, Option<ItemId>)>,
) {
    let pos_of: HashMap<ItemId, usize> = full_order
        .iter()
        .enumerate()
        .map(|(i, (id, _))| (*id, i))
        .collect();
    let anc_map: HashMap<Dot, BTreeSet<Dot>> = events
        .keys()
        .map(|&d| {
            let mut s: BTreeSet<Dot> =
                causal_closure(events, &[d]).into_keys().collect();
            s.remove(&d);
            (d, s)
        })
        .collect();

    // Identical origins -> deterministic ItemId order.
    let ids: Vec<ItemId> = full_order.iter().map(|(id, _)| *id).collect();
    for i in 0..ids.len() {
        for j in (i + 1)..ids.len() {
            let u = ids[i];
            let v = ids[j];
            if origins[&u] == origins[&v] {
                assert!(
                    u < v,
                    "identical origins {:?} out of ID order: {u:?} before {v:?}",
                    origins[&u]
                );
            }
        }
    }

    // Forward non-interleaving.
    for &x_next in &ids {
        let (ol, or) = origins[&x_next];
        if let Some(x) = ol {
            let px = pos_of[&x];
            let pxn = pos_of[&x_next];
            assert!(px < pxn, "origin_left {x:?} must precede {x_next:?}");
            for &y in &ids[px + 1..pxn] {
                // Any `y` between `x` and `x_next` MUST causally depend on `x`
                // (e.g. another child inserted after `x`), NEVER be concurrent
                // with `x`!
                assert!(
                    anc_map[&y.dot].contains(&x.dot),
                    "forward non-interleaving violated: concurrent {y:?} landed between {x:?} and {x_next:?}"
                );
            }
        }
        if let Some(x) = or {
            let pxn = pos_of[&x_next];
            let px = pos_of[&x];
            assert!(pxn < px, "{x_next:?} must precede origin_right {x:?}");
            // Backward non-interleaving when `origin_left(x_next) == origin_left(x)`
            // (excludes Fig. 6 where `origin_left(x_next)` is strictly right of
            // `origin_left(x)`).
            if ol == origins[&x].0 {
                for &y in &ids[pxn + 1..px] {
                    let y_is_after_x = anc_map[&y.dot].contains(&x.dot);
                    let y_is_after_xn = anc_map[&y.dot].contains(&x_next.dot);
                    assert!(
                        y_is_after_x || y_is_after_xn,
                        "backward non-interleaving violated: unrelated {y:?} landed between {x_next:?} and {x:?}"
                    );
                }
            }
        }
    }
}

#[hegel::test(test_cases = 150)]
fn issue_70_integrate_char_matches_fuguemax_and_def4(tc: TestCase) {
    let rs = test_replicas();
    let mut docs = [EgText::new(), EgText::new(), EgText::new()];
    let alphabet = ["a", "b", "c", "d", "e", "f"];
    let steps = tc.draw(gs::integers::<usize>().min_value(2).max_value(24));

    for _ in 0..steps {
        let i = tc.draw(gs::integers::<usize>().max_value(2));
        match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => {
                // Forward single-char run (2..=3 chars)
                let len = docs[i].char_len();
                let start_pos = tc.draw(gs::integers::<usize>().max_value(len));
                let run =
                    tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
                for pos in (start_pos..).take(run) {
                    let ch = alphabet[tc.draw(
                        gs::integers::<usize>().max_value(alphabet.len() - 1),
                    )];
                    docs[i].insert(pos, ch, rs[i]);
                }
            }
            1 => {
                // Backward single-char run (repeatedly inserting at same `pos`)
                let len = docs[i].char_len();
                let pos = tc.draw(gs::integers::<usize>().max_value(len));
                let run =
                    tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
                for _ in 0..run {
                    let ch = alphabet[tc.draw(
                        gs::integers::<usize>().max_value(alphabet.len() - 1),
                    )];
                    docs[i].insert(pos, ch, rs[i]);
                }
            }
            2 => {
                // Single-char delete (creates deleted anchors!)
                let len = docs[i].char_len();
                if len > 0 {
                    let pos =
                        tc.draw(gs::integers::<usize>().max_value(len - 1));
                    docs[i].delete(pos, 1, rs[i]);
                }
            }
            _ => {
                let j = tc.draw(gs::integers::<usize>().max_value(2));
                if i != j {
                    let other = docs[j].clone();
                    docs[i].join(other);
                }
            }
        }
    }

    let mut merged = docs[0].clone();
    merged.join(docs[1].clone());
    merged.join(docs[2].clone());

    let heiko_surviving = materialize_items(merged.events(), None);
    let (fugue_surviving, origins) = run_fuguemax_oracle(merged.events());

    assert_eq!(
        heiko_surviving,
        fugue_surviving,
        "Heiko `integrate_char` diverged from FugueMax oracle!\nevents: {:#?}",
        merged.events()
    );

    // Also inspect full (including tombstones) item list from ReplayMachine
    // against Definition 4 & Lemma 5.
    let topo = canonical_topo_order(merged.events());
    let mut m = ReplayMachine::new(merged.events(), topo);
    m.run_to_end();
    let full_order: Vec<(ItemId, char)> = m
        .items
        .iter()
        .map(|it| match it.id {
            NodeId::Event(id) => (id, it.ch),
            NodeId::Placeholder(_) => unreachable!(),
        })
        .collect();
    assert_fuguemax_properties(merged.events(), &full_order, &origins);
}

/// The case the #70 model found. `x` and `y` are concurrent inserts at the
/// start, merged as `xy`. Replica 1 then inserts `p` between them, and
/// replica 3, which saw only `x`, concurrently appends `q` after `x`. Both
/// are right children of `x`; FugueMax puts the one whose right origin lies
/// further right (`q`, right origin the end) before the one anchored on
/// `y` (`p`), as YjsMod does: `x q p y`. The model's oracle ordered right
/// siblings by ID alone, which is plain Fugue, and expected `x p q y`.
#[test]
fn issue_70_right_siblings_follow_their_right_origin_as_fuguemax() {
    let [r1, r2, r3] = test_replicas();
    let mut one = EgText::new();
    one.insert(0, "a", r1);
    let mut three = one.clone();
    let mut two = EgText::new();
    two.insert(0, "a", r2);
    one.join(two.clone());
    one.insert(1, "a", r1);
    three.insert(1, "a", r3);

    let mut merged = one.clone();
    merged.join(two);
    merged.join(three);
    let order: Vec<Dot> = materialize_items(merged.events(), None)
        .into_iter()
        .map(|(id, _)| id.dot)
        .collect();
    let dot = |replica, counter| Dot { replica, counter };
    assert_eq!(
        order,
        vec![dot(r1, 1), dot(r3, 1), dot(r1, 2), dot(r2, 1)],
        "x q p y"
    );
    let (fugue, _) = run_fuguemax_oracle(merged.events());
    assert_eq!(materialize_items(merged.events(), None), fugue);
}

#[test]
fn issue_70_fuguemax_fig6_and_backward_chains_with_deleted_anchor() {
    let [r_a, r_b, _] = test_replicas();

    // 1. Weidner & Kleppmann Fig. 6:
    // Base "z". A inserts 'a' before 'z', B concurrently inserts 'b' before 'z'.
    // Then A (not having seen 'b') inserts 'x' between 'a' and 'z'.
    // Forward adjacency (a, x) and backward adjacency (x, z) cannot both hold
    // because 'b' sits between 'a' and 'z'; FugueMax prioritizes forward
    // adjacency: "axbz" (with a.id < b.id).
    let mut base = EgText::new();
    base.insert(0, "z", r_a);

    let mut a = base.clone();
    let mut b = base;
    let d_a1 = a.insert(0, "a", r_a);
    let d_b1 = b.insert(0, "b", r_b);
    let d_a2 = a.insert(1, "x", r_a); // between 'a' and 'z'

    a.join(d_b1);
    b.join(d_a1);
    b.join(d_a2);
    assert_eq!(a, b);
    assert_eq!(a.text(), "axbz");
    let (fugue, origins) = run_fuguemax_oracle(a.events());
    assert_eq!(materialize_items(a.events(), None), fugue);
    let topo = canonical_topo_order(a.events());
    let mut m = ReplayMachine::new(a.events(), topo);
    m.run_to_end();
    let full: Vec<(ItemId, char)> = m
        .items
        .iter()
        .map(|it| match it.id {
            NodeId::Event(id) => (id, it.ch),
            NodeId::Placeholder(_) => unreachable!(),
        })
        .collect();
    assert_fuguemax_properties(a.events(), &full, &origins);

    // 2. Two concurrent backward chains at a deleted anchor:
    // Base "M" -> deleted by A before A types backward "2" then "1" ("12"),
    // while B (still seeing "M") types backward "B" then "A" ("AB").
    let mut base2 = EgText::new();
    base2.insert(0, "M", r_a);
    let mut a2 = base2.clone();
    let mut b2 = base2;
    a2.delete(0, 1, r_a);
    a2.insert(0, "2", r_a);
    a2.insert(0, "1", r_a);
    b2.insert(0, "B", r_b);
    b2.insert(0, "A", r_b);

    a2.join(b2.clone());
    b2.join(a2.clone());
    assert_eq!(a2, b2);
    let (fugue2, _) = run_fuguemax_oracle(a2.events());
    assert_eq!(materialize_items(a2.events(), None), fugue2);
    assert!(a2.text().contains("12"));
    assert!(a2.text().contains("AB"));
}

// ===========================================================================
// Issue #71: Batched text edits and fast paths vs unbatched replay
// ===========================================================================

/// Expands a batched event graph into single-character events preserving exact
/// causality (dependent external events depend on the final sub-event) and
/// character tie ordering.
///
/// Returns `(unbatched_events, sub_dot_to_original_item_id)`.
fn expand_to_unbatched(
    events: &BTreeMap<Dot, TextEvent>,
) -> (BTreeMap<Dot, TextEvent>, HashMap<Dot, ItemId>) {
    // Allocate a unique monotonically-ordered sequence stride per original dot
    // by multiplying original `seq` by `STRIDE` so `(r, seq * STRIDE + offset)`
    // strictly preserves `(Dot, offset)` ordering for all offsets < STRIDE.
    const STRIDE: u64 = 1024;
    let topo = canonical_topo_order(events);
    let mut last_sub: HashMap<Dot, Dot> = HashMap::new();
    let mut out: BTreeMap<Dot, TextEvent> = BTreeMap::new();
    let mut id_map: HashMap<Dot, ItemId> = HashMap::new();

    for dot in topo {
        let ev = &events[&dot];
        let mut parents: Vec<Dot> = ev
            .parents
            .iter()
            .filter_map(|p| last_sub.get(p).copied())
            .collect();
        parents.sort();
        parents.dedup();

        match &ev.op {
            TextOpKind::Insert { pos, content } => {
                let mut prev = None;
                for (offset, ch) in content.chars().enumerate() {
                    let sub_dot = Dot::new(
                        dot.replica,
                        dot.counter * STRIDE + (offset as u64),
                    );
                    let sub_parents = match prev {
                        Some(p) => vec![p],
                        None => parents.clone(),
                    };
                    out.insert(
                        sub_dot,
                        TextEvent {
                            id: sub_dot,
                            parents: sub_parents,
                            op: TextOpKind::Insert {
                                pos: pos + (offset as u32),
                                content: ch.to_string(),
                            },
                        },
                    );
                    id_map.insert(
                        sub_dot,
                        ItemId {
                            dot,
                            offset: offset as u32,
                        },
                    );
                    prev = Some(sub_dot);
                }
                if let Some(last) = prev {
                    last_sub.insert(dot, last);
                }
            }
            TextOpKind::Delete { pos, len } => {
                let mut prev = None;
                for offset in 0..(*len as u64) {
                    let sub_dot =
                        Dot::new(dot.replica, dot.counter * STRIDE + offset);
                    let sub_parents = match prev {
                        Some(p) => vec![p],
                        None => parents.clone(),
                    };
                    out.insert(
                        sub_dot,
                        TextEvent {
                            id: sub_dot,
                            parents: sub_parents,
                            op: TextOpKind::Delete { pos: *pos, len: 1 },
                        },
                    );
                    prev = Some(sub_dot);
                }
                if let Some(last) = prev {
                    last_sub.insert(dot, last);
                }
            }
        }
    }
    (out, id_map)
}

#[hegel::test(test_cases = 150)]
fn issue_71_batched_edits_match_unbatched_single_char_oracle(tc: TestCase) {
    let history = gen_oracle_history(&tc, 20);

    for cut in &history.cuts {
        let sub: BTreeMap<Dot, TextEvent> = cut
            .iter()
            .filter_map(|d| history.events.get(d).cloned().map(|e| (*d, e)))
            .collect();
        let batched_items = materialize_items(&sub, None);

        let (unbatched_events, id_map) = expand_to_unbatched(&sub);
        let unbatched_items: Vec<(ItemId, char)> =
            materialize_items(&unbatched_events, None)
                .into_iter()
                .map(|(sub_id, ch)| (id_map[&sub_id.dot], ch))
                .collect();

        assert_eq!(
            batched_items, unbatched_items,
            "batched replay diverged from unbatched single-char oracle on cut {cut:?}"
        );
    }
}

#[hegel::test(test_cases = 120)]
fn issue_71_fast_paths_match_forced_generic_replay(tc: TestCase) {
    let history = gen_oracle_history(&tc, 18);

    // Check every replica's immediate local state against forced generic replay
    // (bypassing both linear fast path and critical-cut fast path).
    for doc in &history.docs {
        assert_eq!(
            doc.ready_frontier(),
            independent_ready_frontier(doc.events())
        );
        assert_eq!(
            doc.text(),
            replay_events_internal(doc.events(), None, false, None)
        );
    }

    // Deliver deltas in reversed/orphan-first order, interleaved with CBOR
    // round-trips, verifying every step against forced generic replay.
    let mut receiver = EgText::new();
    for delta in history.deltas.iter().rev() {
        let bytes = canonical::encode(delta).unwrap();
        let decoded: EgText = canonical::decode(&bytes).unwrap();
        receiver.join(decoded);
        assert_eq!(
            receiver.ready_frontier(),
            independent_ready_frontier(receiver.events())
        );
        assert_eq!(
            receiver.text(),
            replay_events_internal(receiver.events(), None, false, None)
        );
    }

    // Also deliver in forward order (exercising `linear_chain` fast path) and
    // verify against forced generic replay + CBOR round-trip.
    let mut linear_rx = EgText::new();
    for delta in &history.deltas {
        linear_rx.join(delta.clone());
        assert_eq!(
            linear_rx.ready_frontier(),
            independent_ready_frontier(linear_rx.events())
        );
        assert_eq!(
            linear_rx.text(),
            replay_events_internal(linear_rx.events(), None, false, None)
        );
    }
    assert_eq!(receiver, linear_rx);
    assert_eq!(receiver.text(), linear_rx.text());
}

#[test]
fn issue_71_noop_edits_and_orphan_then_late_sibling_match_generic_replay() {
    let [r_a, r_b, _] = test_replicas();
    let mut a = EgText::new();
    // Empty/no-op edits emit zero events.
    assert!(a.insert(0, "", r_a).is_empty());
    assert!(a.delete(0, 0, r_a).is_empty());
    assert!(a.delete(5, 3, r_a).is_empty());

    let d1 = a.insert(0, "hello🦀", r_a);
    let d2 = a.insert(6, " world", r_a);
    let d3 = a.delete(5, 2, r_a); // deletes "🦀 "

    let mut b = EgText::new();
    b.join(d1.clone());
    // Late concurrent sibling off d1.
    let d_late = b.insert(5, "!", r_b);

    // Receiver gets orphan d3 first, then d1, then d2, then late sibling d_late.
    let mut rx = EgText::new();
    for delta in [d3, d1, d2, d_late] {
        let bytes = canonical::encode(&delta).unwrap();
        let decoded: EgText = canonical::decode(&bytes).unwrap();
        rx.join(decoded);
        assert_eq!(
            rx.ready_frontier(),
            independent_ready_frontier(rx.events())
        );
        assert_eq!(
            rx.text(),
            replay_events_internal(rx.events(), None, false, None)
        );
    }
}

// ===========================================================================
// Issue #72: Preserve untouched character IDs across disjoint draft edits
// ===========================================================================

#[test]
fn issue_72_disjoint_edit_to_preserves_middle_id_against_concurrent_delete() {
    let [r_a, r_b, _] = test_replicas();
    let mut a = EgText::new();
    let d_init = a.insert(0, "[abc]", r_a);
    let init_dot = *d_init.events().keys().next().unwrap();

    let mut b = a.clone();
    // Replica A uppercases only 'a' and 'c' in one `edit_to` call.
    let d_a = a.edit_to("[AbC]", r_a);
    // Verify 'b' kept its original ItemId (offset 2 of `init_dot`)!
    let a_items = materialize_items(a.events(), None);
    assert!(
        a_items.contains(&(
            ItemId {
                dot: init_dot,
                offset: 2
            },
            'b'
        )),
        "untouched 'b' lost its original ItemId: {a_items:?}"
    );

    // Concurrently on replica B, delete only 'b'.
    let d_b = b.delete(2, 1, r_b);

    a.join(d_b);
    b.join(d_a);
    assert_eq!(a, b);
    assert_eq!(a.text(), "[AC]");

    // Same regression at the `DraftSlot` adapter boundary.
    let t0 = Hlc::new(10, 0, r_a);
    let mut slot_a = DraftSlot::new_active("[abc]", r_a, t0);
    let mut slot_b = slot_a.clone();
    let ds_a = slot_a.edit_to("[AbC]", r_a, Hlc::new(11, 0, r_a)).unwrap();
    let ds_b = slot_b.edit_to("[ac]", r_b, Hlc::new(12, 0, r_b)).unwrap();
    slot_a.join(ds_b);
    slot_b.join(ds_a);
    assert_eq!(slot_a, slot_b);
    assert_eq!(slot_a.as_str(), Some("[AC]"));
}

#[test]
fn issue_72_edit_to_unicode_noop_single_range_and_repeated_text_determinism() {
    let [r_a, r_b, _] = test_replicas();
    let mut a = EgText::new();
    a.insert(0, "🦀日本語🚀", r_a);

    // Same-text no-op emits zero events.
    let noop = a.edit_to("🦀日本語🚀", r_a);
    assert!(noop.is_empty());

    // Single-range replacement still works cleanly.
    let mut b = a.clone();
    let d_a = a.edit_to("🔥日本語✨", r_a);
    let d_b = b.delete(2, 1, r_b); // delete '本' in untouched middle
    a.join(d_b);
    b.join(d_a);
    assert_eq!(a, b);
    assert_eq!(a.text(), "🔥日語✨");

    // Repeated text tie-breaking is deterministic across independent runs.
    let mut x1 = EgText::new();
    x1.insert(0, "ababa", r_a);
    let mut x2 = x1.clone();
    x1.edit_to("XbaY", r_a);
    x2.edit_to("XbaY", r_a);
    assert_eq!(x1, x2);
    assert_eq!(x1.text(), "XbaY");
}

#[hegel::test(test_cases = 150)]
fn issue_72_disjoint_edit_hunks_preserve_untouched_middle_ids(tc: TestCase) {
    let [r_a, r_b, _] = test_replicas();
    let chunks = ["a", "bb", "🦀", "日", "xy", "12"];
    let left =
        chunks[tc.draw(gs::integers::<usize>().max_value(chunks.len() - 1))];
    // Distinct marker chars in middle so Myers unambiguously matches `mid`.
    let mid_choices = ["MID", "語🦀語", "Z9Z"];
    let mid = mid_choices
        [tc.draw(gs::integers::<usize>().max_value(mid_choices.len() - 1))];
    let right =
        chunks[tc.draw(gs::integers::<usize>().max_value(chunks.len() - 1))];

    let new_left = format!("{left}!");
    let new_right = format!("?{right}");

    let initial = format!("{left}{mid}{right}");
    let edited = format!("{new_left}{mid}{new_right}");

    let mut a = EgText::new();
    a.insert(0, &initial, r_a);
    let orig_items = materialize_items(a.events(), None);
    let left_len = left.chars().count();
    let mid_len = mid.chars().count();
    let orig_mid_ids: Vec<(ItemId, char)> =
        orig_items[left_len..left_len + mid_len].to_vec();

    let mut b = a.clone();
    let d_a = a.edit_to(&edited, r_a);
    assert_eq!(a.text(), edited);

    // Every untouched middle char MUST retain its original ItemId!
    let after_a_items = materialize_items(a.events(), None);
    for expected in &orig_mid_ids {
        assert!(
            after_a_items.contains(expected),
            "untouched middle item {expected:?} lost its original ItemId after edit_to({initial:?} -> {edited:?})"
        );
    }

    // Concurrently on B, delete the untouched middle; both MUST converge
    // without resurrecting `mid`!
    let d_b = b.delete(left_len, mid_len, r_b);
    a.join(d_b);
    b.join(d_a);
    assert_eq!(a, b);
    assert_eq!(a.text(), format!("{new_left}{new_right}"));
}

// ===========================================================================
// Issue #73: Safe critical-version replay and bounded work after late forks
// (Eg-walker §3.5–3.7)
// ===========================================================================

#[test]
fn issue_73_long_prefix_short_fork_bounds_replay_work_and_invalidates_on_late_event()
 {
    let [r_a, r_b, r_c] = test_replicas();

    // Build a 300-event shared prefix with inserts and deletes.
    let mut base = EgText::new();
    let mut mid_snapshot = None;
    for step in 0..300usize {
        if step % 5 == 4 && base.char_len() > 2 {
            base.delete(1, 1, r_a);
        } else {
            let pos = base.char_len();
            base.insert(pos, "x", r_a);
        }
        if step == 150 {
            mid_snapshot = Some(base.clone());
        }
    }
    let mut mid_branch = mid_snapshot.unwrap();

    // Fork at the tail (after event 300) with 2 concurrent edits on A and B.
    let mut a = base.clone();
    let mut b = base;
    let d_a1 = a.insert(0, "A1", r_a);
    let d_b1 = b.insert(0, "B1", r_b);
    let d_b2 = b.insert(2, "B2", r_b);

    // Join B's 2-event suffix onto A: wait, A already has `d_a1` (frontier=[d_a1]),
    // so let's join BOTH concurrent forks onto a replica still at the 300-event
    // prefix first, AND onto A!
    let mut rx = a.clone();
    let mut fork_delta = d_b1.clone();
    fork_delta.join(d_b2.clone());

    // First: replica sitting at event 300 receives a 3-event concurrent fork
    // `{d_a1, d_b1, d_b2}`: cached critical cut at event 300 visits ONLY 3
    // CRDT events and allocates ONLY 3 u64 words!
    let mut rx_at_300 = EgText::new();
    rx_at_300.join(a.clone());
    // Re-create clean replica at event 300 by cloning before fork:
    let mut at_300 = EgText::new();
    for (&dot, ev) in a.events() {
        if dot != *d_a1.events().keys().next().unwrap() {
            let mut single = EgText::new();
            single.context.insert(dot);
            single.events.insert(dot, ev.clone());
            at_300.join(single);
        }
    }
    let mut combined_fork = d_a1.clone();
    combined_fork.join(fork_delta.clone());

    let mut stats = ReplayStats::default();
    at_300.join_with_stats(combined_fork, Some(&mut stats));
    assert!(stats.used_cached_cut, "expected cached critical cut reuse");
    assert_eq!(
        stats.crdt_events_visited, 3,
        "should only CRDT-replay the 3-event concurrent suffix, not 303 events"
    );
    assert_eq!(
        stats.peak_anc_words, 3,
        "ancestor bitset should be bounded by suffix size (3 words, not 303*5)"
    );
    assert_eq!(
        at_300.text(),
        replay_events_internal(at_300.events(), None, false, None)
    );

    // Second: stateless segmented replay (e.g. after CBOR decode, no cache)
    // ALSO bounds CRDT work to the 3-event suffix!
    let mut stateless_stats = ReplayStats::default();
    let stateless_text = replay_events_internal(
        at_300.events(),
        None,
        true,
        Some(&mut stateless_stats),
    );
    assert_eq!(stateless_text, at_300.text());
    assert_eq!(stateless_stats.crdt_events_visited, 3);
    assert_eq!(stateless_stats.peak_anc_words, 3);
    assert!(stateless_stats.linear_events_applied >= 300);

    // Third: deliver a LATE concurrent event branching off event 150 (invalidates
    // the cached cut at event 300!). Must invalidate cache, keep ALL retained
    // event history, find the earlier safe cut at event 150, and match full
    // unsegmented replay!
    let d_late = mid_branch.insert(0, "LATE!", r_c);
    let events_before = at_300.events().len();
    let mut late_stats = ReplayStats::default();
    at_300.join_with_stats(d_late.clone(), Some(&mut late_stats));
    assert!(
        !late_stats.used_cached_cut,
        "cached cut at 300 must be invalidated by late fork at 150"
    );
    assert_eq!(
        at_300.events().len(),
        events_before + 1,
        "event history must never be pruned by critical cuts"
    );
    assert!(
        late_stats.crdt_events_visited <= 154,
        "should find earlier safe cut at ~150 instead of replaying all 304 events (visited={})",
        late_stats.crdt_events_visited
    );
    assert_eq!(
        at_300.text(),
        replay_events_internal(at_300.events(), None, false, None)
    );
    assert_eq!(
        materialize_items_critical(at_300.events()),
        materialize_items(at_300.events(), None)
    );

    // Silence unused rx warning by also verifying convergence with rx.
    rx.join(fork_delta);
    rx.join(d_late);
    assert_eq!(rx, at_300);
    assert_eq!(rx.text(), at_300.text());
}

#[hegel::test(test_cases = 150)]
fn issue_73_critical_version_replay_matches_full_replay_by_identity(
    tc: TestCase,
) {
    let history = gen_oracle_history(&tc, 24);

    // Check every partial cut AND the full graph:
    // 1. Segmented critical-version replay matches unsegmented full replay
    //    both in plain text AND in surviving `ItemId` identity.
    for cut in &history.cuts {
        let sub: BTreeMap<Dot, TextEvent> = cut
            .iter()
            .filter_map(|d| history.events.get(d).cloned().map(|e| (*d, e)))
            .collect();
        let full_text = replay_events_internal(&sub, None, false, None);
        let crit_text = replay_events_internal(&sub, None, true, None);
        assert_eq!(crit_text, full_text);

        let full_items = materialize_items(&sub, None);
        let crit_items = materialize_items_critical(&sub);
        assert_eq!(
            crit_items, full_items,
            "critical-cut replay diverged in surviving ItemId identity on cut {cut:?}"
        );
    }

    // 2. Also deliver deltas in a shuffled order (triggering cached cuts AND
    //    late-event cache invalidations) and verify every intermediate state.
    let mut rx = EgText::new();
    let mut pending = history.deltas.clone();
    while !pending.is_empty() {
        let pick =
            tc.draw(gs::integers::<usize>().max_value(pending.len() - 1));
        let delta = pending.swap_remove(pick);
        rx.join(delta);
        assert_eq!(
            rx.text(),
            replay_events_internal(rx.events(), None, false, None)
        );
    }
}
