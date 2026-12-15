//! Pure-Rust, zero-dependency **Eg-walker** collaborative text CRDT
//! (Gentle & Kleppmann, EuroSys 2025), plus [`DraftSlot`]
//! for epoch-scoped collaborative drafts (ADR 0072 Phase 5).
//!
//! # How Eg-walker works
//!
//! Replicas store **only** a compact causal event graph (`BTreeMap<Dot,
//! TextEvent>`) plus a materialized plain `String` — **zero** permanent CRDT
//! tombstones or per-character metadata in steady state:
//! - **Linear fast path**: sequential edits from one device (or non-concurrent
//!   remote deltas extending the current frontier) splice directly onto
//!   `self.text` without constructing any CRDT state.
//! - **Concurrent merge path**: when branches diverge, Eg-walker walks the
//!   causally ready event graph in topological order, temporarily constructing
//!   an ephemeral YATA/Fugue-style item array with `retreat`/`advance`
//!   refcounted prepare states, merges concurrent edits deterministically
//!   without interleaving multi-character insertions, writes the resulting
//!   plain `String`, and immediately discards all temporary CRDT items.
//!
//! # Epoch-scoped drafts (`DraftSlot`)
//!
//! [`DraftSlot`] wraps [`EgText`] in a join-semilattice with explicit clear
//! epochs (`Cleared { at: Hlc } | Active { epoch: Hlc, text: EgText }`):
//! - Concurrent creations from an empty/cleared slot resolve by later [`Hlc`]
//!   (two unrelated offline drafts do not get concatenated).
//! - Concurrent edits on a shared `Active` draft share the same `epoch` and
//!   merge collaboratively via [`EgText`] (both devices' words are kept).
//! - Clearing a draft writes `Cleared { at }` at a higher [`Hlc`] so clear vs
//!   create/edit converges deterministically.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap},
};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    dot::{Dot, DotContext, Hlc, HlcClock, ReplicaId},
    store::JoinSemilattice,
};

/// One atomic plain-text edit expressed in Unicode scalar (`char`) indices
/// against the document state induced by its event's causal `parents`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum TextOpKind {
    /// Insert non-empty UTF-8 `content` at `char` index `pos`.
    #[n(0)]
    Insert {
        #[n(0)]
        pos: u32,
        #[n(1)]
        content: String,
    },
    /// Delete `len` (> 0) Unicode `char`s starting at `char` index `pos`.
    #[n(1)]
    Delete {
        #[n(0)]
        pos: u32,
        #[n(1)]
        len: u32,
    },
}

/// One node in an Eg-walker causal event graph.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct TextEvent {
    #[n(0)]
    pub id: Dot,
    /// Sorted, deduplicated causal frontier when this event was authored.
    #[n(1)]
    pub parents: Vec<Dot>,
    #[n(2)]
    pub op: TextOpKind,
}

#[derive(Debug, Deserialize, minicbor::Decode)]
struct EgTextWire {
    #[n(0)]
    events: BTreeMap<Dot, TextEvent>,
    #[n(1)]
    context: DotContext,
}

#[derive(Serialize, minicbor::Encode)]
struct EgTextWireRef<'a> {
    #[n(0)]
    events: &'a BTreeMap<Dot, TextEvent>,
    #[n(1)]
    context: &'a DotContext,
}

/// Ephemeral in-memory critical-version cache for [`EgText`].
///
/// Stores a known critical prefix frontier, its materialized text, and the set
/// of suffix event dots after that frontier. Never serialized and never prunes
/// `events`; invalidated automatically whenever a late concurrent event arrives
/// that does not causally follow `frontier`.
#[derive(Debug, Clone)]
struct CriticalCache {
    frontier: Vec<Dot>,
    text: String,
    suffix: BTreeSet<Dot>,
}

/// Collaborative plain-text CRDT backed by the Eg-walker event-graph walker.
///
/// Implements [`JoinSemilattice`]. Structural equality and canonical CBOR
/// serialization depend solely on `(events, context)`; `text` is a pure
/// deterministic projection of the causally ready subgraph of `events`.
#[derive(Debug, Clone, Default)]
pub struct EgText {
    events: BTreeMap<Dot, TextEvent>,
    context: DotContext,
    text: String,
    critical_cache: Option<CriticalCache>,
}

impl PartialEq for EgText {
    fn eq(&self, other: &Self) -> bool {
        let eq = self.events == other.events && self.context == other.context;
        debug_assert!(!eq || self.text == other.text);
        eq
    }
}

impl Eq for EgText {}

impl Serialize for EgText {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        EgTextWireRef {
            events: &self.events,
            context: &self.context,
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for EgText {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let wire = EgTextWire::deserialize(deserializer)?;
        let text = replay_events(&wire.events, None);
        Ok(Self {
            events: wire.events,
            context: wire.context,
            text,
            critical_cache: None,
        })
    }
}

impl<C> minicbor::Encode<C> for EgText {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        EgTextWireRef {
            events: &self.events,
            context: &self.context,
        }
        .encode(e, ctx)
    }
}

impl<'b, C> minicbor::Decode<'b, C> for EgText {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let wire = EgTextWire::decode(d, ctx)?;
        let text = replay_events(&wire.events, None);
        Ok(Self {
            events: wire.events,
            context: wire.context,
            text,
            critical_cache: None,
        })
    }
}

impl EgText {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty() && self.context.is_empty()
    }

    /// Current materialized plain text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Length of the materialized document in Unicode `char`s.
    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn context(&self) -> &DotContext {
        &self.context
    }

    pub fn events(&self) -> &BTreeMap<Dot, TextEvent> {
        &self.events
    }

    /// Sorted causal frontier (maximal events with no child in `self.events`).
    pub fn frontier(&self) -> Vec<Dot> {
        let mut has_child = BTreeSet::new();
        for ev in self.events.values() {
            for &p in &ev.parents {
                has_child.insert(p);
            }
        }
        self.events
            .keys()
            .copied()
            .filter(|d| !has_child.contains(d))
            .collect()
    }

    /// Sorted causal frontier of the causally ready subgraph currently
    /// materialized in `self.text` (excludes buffered orphan events whose
    /// missing ancestors have not yet arrived).
    pub fn ready_frontier(&self) -> Vec<Dot> {
        let ready = canonical_topo_order(&self.events);
        let ready_set: BTreeSet<Dot> = ready.iter().copied().collect();
        let mut has_child = BTreeSet::new();
        for &dot in &ready {
            for &p in &self.events[&dot].parents {
                if ready_set.contains(&p) {
                    has_child.insert(p);
                }
            }
        }
        ready_set
            .into_iter()
            .filter(|d| !has_child.contains(d))
            .collect()
    }

    /// Returns whether this non-empty delta is a linear causal extension whose
    /// external root parents match `frontier` exactly.
    pub fn roots_match(&self, frontier: &[Dot]) -> bool {
        if self.events.is_empty() {
            return false;
        }
        let mut saw_root = false;
        for ev in self.events.values() {
            let has_internal_parent =
                ev.parents.iter().any(|p| self.events.contains_key(p));
            if !has_internal_parent {
                if ev.parents.as_slice() != frontier {
                    return false;
                }
                saw_root = true;
            }
        }
        saw_root
    }

    /// Inserts `content` at Unicode `char` index `pos`, mutating `self` in
    /// place on the zero-CRDT fast path and returning the minimal 1-event
    /// delta for peers.
    pub fn insert(
        &mut self,
        pos: usize,
        content: &str,
        replica: ReplicaId,
    ) -> EgText {
        if content.is_empty() {
            return EgText::new();
        }
        let clamped = pos.min(self.text.chars().count());
        self.record_local_op(
            TextOpKind::Insert {
                pos: u32::try_from(clamped).expect("draft fits in u32 chars"),
                content: content.to_owned(),
            },
            replica,
        )
    }

    /// Deletes `len` Unicode `char`s starting at `pos`, mutating `self` in
    /// place on the zero-CRDT fast path and returning the minimal 1-event
    /// delta for peers.
    pub fn delete(
        &mut self,
        pos: usize,
        len: usize,
        replica: ReplicaId,
    ) -> EgText {
        let char_len = self.text.chars().count();
        let clamped_pos = pos.min(char_len);
        let clamped_len = len.min(char_len.saturating_sub(clamped_pos));
        if clamped_len == 0 {
            return EgText::new();
        }
        self.record_local_op(
            TextOpKind::Delete {
                pos: u32::try_from(clamped_pos)
                    .expect("draft fits in u32 chars"),
                len: u32::try_from(clamped_len)
                    .expect("draft fits in u32 chars"),
            },
            replica,
        )
    }

    fn record_local_op(
        &mut self,
        op: TextOpKind,
        replica: ReplicaId,
    ) -> EgText {
        let all_ready = self.all_events_ready();
        let parents = if all_ready {
            self.frontier()
        } else {
            self.ready_frontier()
        };
        let id = self.context.next_dot(replica);
        let ev = TextEvent { id, parents, op };
        self.events.insert(id, ev.clone());
        apply_op_linear(&mut self.text, &ev.op);
        if all_ready {
            if let Some(cache) = &mut self.critical_cache {
                cache.suffix.insert(id);
            }
        } else {
            self.critical_cache = None;
        }
        debug_assert_eq!(self.text, replay_events(&self.events, None));
        Self::single_event_delta(ev)
    }

    /// Computes a deterministic minimal Unicode-scalar (`char`) edit script
    /// from `self.text()` to `new_text`, applies each disjoint delete/insert
    /// hunk to `self` while preserving untouched middle runs and their
    /// original character identities, and returns the combined delta.
    ///
    /// Fast path: strips common prefix and suffix in `O(n)` and emits 0, 1, or
    /// 2 events for pure inserts, pure deletes, or single-range replacements.
    /// When both middle slices are non-empty, runs forward Myers `O((n+m)D)`
    /// diff (up to `MAX_MYERS_EDIT_DISTANCE`, falling back to a single
    /// replacement only for massive rewrites).
    ///
    /// Tie-breaking for ambiguous repeated text: standard forward Myers
    /// prefers deleting before inserting on equal-cost ties and extends
    /// matching runs greedily from left to right.
    pub fn edit_to(&mut self, new_text: &str, replica: ReplicaId) -> EgText {
        if self.text == new_text {
            return EgText::new();
        }
        let old_chars: Vec<char> = self.text.chars().collect();
        let new_chars: Vec<char> = new_text.chars().collect();

        let mut prefix = 0;
        while prefix < old_chars.len()
            && prefix < new_chars.len()
            && old_chars[prefix] == new_chars[prefix]
        {
            prefix += 1;
        }

        let mut suffix = 0;
        while suffix < old_chars.len() - prefix
            && suffix < new_chars.len() - prefix
            && old_chars[old_chars.len() - 1 - suffix]
                == new_chars[new_chars.len() - 1 - suffix]
        {
            suffix += 1;
        }

        let old_mid = &old_chars[prefix..old_chars.len() - suffix];
        let new_mid = &new_chars[prefix..new_chars.len() - suffix];

        let mut delta = EgText::new();
        if old_mid.is_empty() {
            let inserted: String = new_mid.iter().collect();
            delta.join(self.insert(prefix, &inserted, replica));
        } else if new_mid.is_empty() {
            delta.join(self.delete(prefix, old_mid.len(), replica));
        } else {
            let ops = myers_char_diff(old_mid, new_mid);
            let mut cursor = prefix;
            let mut new_idx = 0usize;
            for op in ops {
                match op {
                    DiffOp::Equal(len) => {
                        cursor += len;
                        new_idx += len;
                    }
                    DiffOp::Delete(len) => {
                        delta.join(self.delete(cursor, len, replica));
                    }
                    DiffOp::Insert(len) => {
                        let inserted: String =
                            new_mid[new_idx..new_idx + len].iter().collect();
                        delta.join(self.insert(cursor, &inserted, replica));
                        cursor += len;
                        new_idx += len;
                    }
                }
            }
        }
        debug_assert_eq!(self.text, new_text);
        delta
    }

    /// Materializes `self` using an explicit topological ordering of its
    /// causally ready events (used by formal law tests to prove topological
    /// order independence).
    pub fn materialize_with_order(&self, order: &[Dot]) -> String {
        replay_events(&self.events, Some(order))
    }

    fn single_event_delta(ev: TextEvent) -> Self {
        let mut events = BTreeMap::new();
        let mut context = DotContext::new();
        context.insert(ev.id);
        let text = if ev.parents.is_empty() {
            let mut s = String::new();
            apply_op_linear(&mut s, &ev.op);
            s
        } else {
            String::new()
        };
        events.insert(ev.id, ev);
        Self {
            events,
            context,
            text,
            critical_cache: None,
        }
    }

    fn all_events_ready(&self) -> bool {
        self.events
            .values()
            .all(|ev| ev.parents.iter().all(|p| self.events.contains_key(p)))
    }
}

impl JoinSemilattice for EgText {
    fn join(&mut self, other: Self) {
        self.join_with_stats(other, None);
    }
}

impl EgText {
    fn join_with_stats(
        &mut self,
        other: Self,
        mut stats: Option<&mut ReplayStats>,
    ) {
        if other.events.is_empty() && other.context.is_subset_of(&self.context)
        {
            return;
        }
        let was_ready = self.all_events_ready();
        let old_frontier = if was_ready {
            Some(self.frontier())
        } else {
            None
        };

        self.context.join(&other.context);
        let mut added = Vec::new();
        for (dot, ev) in other.events {
            if let std::collections::btree_map::Entry::Vacant(slot) =
                self.events.entry(dot)
            {
                slot.insert(ev);
                added.push(dot);
            }
        }
        if added.is_empty() {
            return;
        }

        // Fast path 1: if `self` was complete and the newly added events form a
        // single non-concurrent linear chain extending `old_frontier`, splice
        // directly onto `self.text` without allocating temporary CRDT items.
        if let Some(ref frontier) = old_frontier {
            let mut expected_frontier = frontier.clone();
            if let Some(chain) =
                linear_chain(&self.events, &added, &mut expected_frontier)
            {
                for &dot in &chain {
                    apply_op_linear(&mut self.text, &self.events[&dot].op);
                }
                if let Some(cache) = &mut self.critical_cache {
                    cache.suffix.extend(chain.iter().copied());
                }
                if let Some(s) = stats.as_deref_mut() {
                    s.linear_events_applied += chain.len();
                }
                return;
            }
        }

        // Fast path 2: critical-version suffix replay (Eg-walker §3.5–3.7).
        // If every event in `self.events` is causally ready, check whether
        // either `old_frontier` or a previously cached critical frontier still
        // dominates the suffix. Never prunes `self.events`; a late concurrent
        // event invalidates the cache and falls back cleanly.
        if was_ready && self.all_events_ready() {
            if let Some(frontier) = old_frontier
                && !frontier.is_empty()
            {
                let suffix: BTreeSet<Dot> = added.iter().copied().collect();
                if let Some(topo) =
                    valid_critical_suffix(&self.events, &frontier, &suffix)
                {
                    let base_text = std::mem::take(&mut self.text);
                    if let Some(s) = stats.as_deref_mut() {
                        s.used_cached_cut = true;
                        s.critical_cuts_used += 1;
                    }
                    self.text = replay_suffix_from_text(
                        &self.events,
                        &topo,
                        &base_text,
                        stats,
                    );
                    self.critical_cache = Some(CriticalCache {
                        frontier,
                        text: base_text,
                        suffix,
                    });
                    return;
                }
            }

            if let Some(mut cache) = self.critical_cache.take() {
                cache.suffix.extend(added.iter().copied());
                if let Some(topo) = valid_critical_suffix(
                    &self.events,
                    &cache.frontier,
                    &cache.suffix,
                ) {
                    if let Some(s) = stats.as_deref_mut() {
                        s.used_cached_cut = true;
                        s.critical_cuts_used += 1;
                    }
                    self.text = replay_suffix_from_text(
                        &self.events,
                        &topo,
                        &cache.text,
                        stats,
                    );
                    self.critical_cache = Some(cache);
                    return;
                }
            }
        } else {
            self.critical_cache = None;
        }

        self.text = replay_events_internal(&self.events, None, true, stats);
    }
}

/// Checks whether `suffix` forms an acyclic, causally valid suffix strictly
/// dominated by `frontier` (every suffix-root has `frontier ⊆ ev.parents`),
/// returning the canonical topological order of `suffix` if so.
fn valid_critical_suffix(
    events: &BTreeMap<Dot, TextEvent>,
    frontier: &[Dot],
    suffix: &BTreeSet<Dot>,
) -> Option<Vec<Dot>> {
    let mut children: BTreeMap<Dot, Vec<Dot>> = BTreeMap::new();
    let mut in_degree: BTreeMap<Dot, usize> = BTreeMap::new();
    let mut ready = BTreeSet::new();

    for &dot in suffix {
        let ev = events.get(&dot)?;
        let mut internal_parents = 0usize;
        for &p in &ev.parents {
            if suffix.contains(&p) {
                internal_parents += 1;
                children.entry(p).or_default().push(dot);
            }
        }
        if internal_parents == 0 {
            if !frontier.iter().all(|f| ev.parents.contains(f)) {
                return None;
            }
            ready.insert(dot);
        }
        in_degree.insert(dot, internal_parents);
    }

    let mut order = Vec::with_capacity(suffix.len());
    while let Some(dot) = ready.pop_first() {
        order.push(dot);
        if let Some(kids) = children.get(&dot) {
            for &kid in kids {
                if let Some(deg) = in_degree.get_mut(&kid) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(kid);
                    }
                }
            }
        }
    }
    (order.len() == suffix.len()).then_some(order)
}

/// Maximum edit distance for Myers diff in [`EgText::edit_to`] before falling
/// back to a single replacement hunk.
const MAX_MYERS_EDIT_DISTANCE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal(usize),
    Delete(usize),
    Insert(usize),
}

/// Deterministic forward Myers `O((n+m)D)` shortest edit script on `char`
/// slices. Preserves disjoint unchanged runs so untouched character identities
/// survive concurrent edits.
///
/// Tie-breaking: on equal-cost moves, prefers deleting before inserting and
/// greedily extends matching runs left-to-right.
fn myers_char_diff(old: &[char], new: &[char]) -> Vec<DiffOp> {
    let n = old.len();
    let m = new.len();
    let max_d = (n + m).min(MAX_MYERS_EDIT_DISTANCE);
    let offset = max_d as isize;
    let mut v = vec![0usize; 2 * max_d + 1];
    let mut trace: Vec<Vec<usize>> = Vec::new();

    let mut found_d = None;
    for d in 0..=max_d {
        let d_i = d as isize;
        let mut k = -d_i;
        while k <= d_i {
            let idx = (k + offset) as usize;
            let mut x = if d == 0 {
                0
            } else if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && old[x] == new[y] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                found_d = Some(d);
                break;
            }
            k += 2;
        }
        trace.push(
            v[(offset - d_i) as usize..=(offset + d_i) as usize].to_vec(),
        );
        if found_d.is_some() {
            break;
        }
    }

    let Some(end_d) = found_d else {
        // Fallback for massive rewrites exceeding `MAX_MYERS_EDIT_DISTANCE`.
        return vec![DiffOp::Delete(n), DiffOp::Insert(m)];
    };

    let mut rev_ops: Vec<DiffOp> = Vec::new();
    let push_op = |ops: &mut Vec<DiffOp>, op: DiffOp| match (ops.last_mut(), op)
    {
        (Some(DiffOp::Equal(a)), DiffOp::Equal(b))
        | (Some(DiffOp::Delete(a)), DiffOp::Delete(b))
        | (Some(DiffOp::Insert(a)), DiffOp::Insert(b)) => *a += b,
        _ => ops.push(op),
    };

    let mut x = n;
    let mut y = m;
    for d in (1..=end_d).rev() {
        let d_i = d as isize;
        let prev_d = (d - 1) as isize;
        let prev_v = &trace[d - 1];
        let k = x as isize - y as isize;
        let prev_k = if k == -d_i
            || (k != d_i
                && prev_v[(k - 1 + prev_d) as usize]
                    < prev_v[(k + 1 + prev_d) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = prev_v[(prev_k + prev_d) as usize];
        let prev_y = (prev_x as isize - prev_k) as usize;

        while x > prev_x && y > prev_y {
            push_op(&mut rev_ops, DiffOp::Equal(1));
            x -= 1;
            y -= 1;
        }
        if x == prev_x {
            push_op(&mut rev_ops, DiffOp::Insert(1));
            y -= 1;
        } else {
            push_op(&mut rev_ops, DiffOp::Delete(1));
            x -= 1;
        }
    }
    if x > 0 {
        push_op(&mut rev_ops, DiffOp::Equal(x));
    }

    rev_ops.reverse();
    rev_ops
}

/// Checks whether `added` forms a single linear chain starting directly from
/// `expected_frontier`, returning the dots in sequential order if so.
fn linear_chain(
    events: &BTreeMap<Dot, TextEvent>,
    added: &[Dot],
    expected_frontier: &mut Vec<Dot>,
) -> Option<Vec<Dot>> {
    let mut remaining: BTreeSet<Dot> = added.iter().copied().collect();
    let mut ordered = Vec::with_capacity(added.len());
    while !remaining.is_empty() {
        let mut next = None;
        for &dot in &remaining {
            if events[&dot].parents == *expected_frontier {
                if next.is_some() {
                    // Two concurrent additions from the same frontier: fall
                    // back to Eg-walker replay.
                    return None;
                }
                next = Some(dot);
            }
        }
        let dot = next?;
        remaining.remove(&dot);
        ordered.push(dot);
        expected_frontier.clear();
        expected_frontier.push(dot);
    }
    Some(ordered)
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map_or(s.len(), |(byte_idx, _)| byte_idx)
}

fn apply_op_linear(text: &mut String, op: &TextOpKind) {
    match op {
        TextOpKind::Insert { pos, content } => {
            let byte_pos = char_to_byte_idx(text, *pos as usize);
            text.insert_str(byte_pos, content);
        }
        TextOpKind::Delete { pos, len } => {
            let start = char_to_byte_idx(text, *pos as usize);
            let end = char_to_byte_idx(text, (*pos as usize) + (*len as usize));
            text.replace_range(start..end, "");
        }
    }
}

// ---------------------------------------------------------------------------
// Eg-walker Event-Graph Replay Engine (temporary CRDT state, discarded after)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct ItemId {
    dot: Dot,
    offset: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum NodeId {
    Placeholder(usize),
    Event(ItemId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrepareState {
    NotYetInserted,
    Inserted,
    Deleted(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    id: NodeId,
    ch: char,
    origin_left: Option<NodeId>,
    origin_right: Option<NodeId>,
    prepare_state: PrepareState,
    effect_deleted: bool,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ReplayStats {
    crdt_events_visited: usize,
    linear_events_applied: usize,
    peak_anc_words: usize,
    critical_cuts_used: usize,
    used_cached_cut: bool,
}

/// Computes the causally ready subgraph of `events` (events whose transitive
/// parents are all present) in canonical Kahn topological order.
fn canonical_topo_order(events: &BTreeMap<Dot, TextEvent>) -> Vec<Dot> {
    let mut children: BTreeMap<Dot, Vec<Dot>> = BTreeMap::new();
    let mut in_degree: BTreeMap<Dot, usize> = BTreeMap::new();
    let mut ready = BTreeSet::new();

    for (&dot, ev) in events {
        if ev.parents.iter().all(|p| events.contains_key(p)) {
            let deg = ev.parents.len();
            in_degree.insert(dot, deg);
            if deg == 0 {
                ready.insert(dot);
            } else {
                for &p in &ev.parents {
                    children.entry(p).or_default().push(dot);
                }
            }
        }
    }

    let mut order = Vec::with_capacity(in_degree.len());
    while let Some(dot) = ready.pop_first() {
        order.push(dot);
        if let Some(kids) = children.get(&dot) {
            for &kid in kids {
                if let Some(deg) = in_degree.get_mut(&kid) {
                    *deg -= 1;
                    if *deg == 0 {
                        ready.insert(kid);
                    }
                }
            }
        }
    }
    order
}

/// Finds all valid critical-version cut indices `c ∈ 1..topo.len()` in
/// `O(n + E)` time (Eg-walker §3.5–3.7).
///
/// A cut `c` is critical iff every event in `topo[c..]` causally follows every
/// event in `topo[..c]`.
fn find_critical_cuts(
    events: &BTreeMap<Dot, TextEvent>,
    topo: &[Dot],
    idx_of: &HashMap<Dot, usize>,
) -> Vec<usize> {
    let n = topo.len();
    if n <= 1 {
        return Vec::new();
    }

    let mut max_parent = vec![-1isize; n];
    let mut by_max_parent: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (j, &dot) in topo.iter().enumerate() {
        let mut mp = -1isize;
        for &p in &events[&dot].parents {
            if let Some(&p_idx) = idx_of.get(&p) {
                mp = mp.max(p_idx as isize);
            }
        }
        max_parent[j] = mp;
        if mp >= 0 {
            by_max_parent[mp as usize].push(j);
        }
    }

    let mut suffix_min_mp = vec![0isize; n];
    suffix_min_mp[n - 1] = max_parent[n - 1];
    for j in (0..n - 1).rev() {
        suffix_min_mp[j] = max_parent[j].min(suffix_min_mp[j + 1]);
    }

    let mut frontier: BTreeSet<usize> = BTreeSet::new();
    let mut cuts = Vec::new();
    for (c, &min_mp) in suffix_min_mp.iter().enumerate().take(n).skip(1) {
        let prev = c - 1;
        for &p in &events[&topo[prev]].parents {
            if let Some(&p_idx) = idx_of.get(&p) {
                frontier.remove(&p_idx);
            }
        }
        frontier.insert(prev);

        if min_mp < prev as isize {
            continue;
        }
        if frontier.len() == 1 {
            cuts.push(c);
        } else {
            // Multi-tip critical cut: every suffix-root `j >= c` (which must
            // have `max_parent[j] == prev`) must directly depend on every tip
            // in `frontier`.
            let all_follow =
                by_max_parent[prev].iter().copied().filter(|&j| j >= c).all(
                    |j| {
                        let parents = &events[&topo[j]].parents;
                        frontier.iter().all(|&f| parents.contains(&topo[f]))
                    },
                );
            if all_follow {
                cuts.push(c);
            }
        }
    }
    cuts
}

/// Bitset helpers for fast causal ancestor sets (`Anc(e)`).
fn set_bit(bits: &mut [u64], idx: usize) {
    bits[idx / 64] |= 1u64 << (idx % 64);
}

fn or_bits(dst: &mut [u64], src: &[u64]) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d |= s;
    }
}

/// Walks the causally ready subgraph of `events` in topological order,
/// constructs an ephemeral YATA/Fugue item array with `retreat`/`advance`
/// prepare states, extracts the merged plain `String`, and drops all CRDT
/// metadata.
fn replay_events(
    events: &BTreeMap<Dot, TextEvent>,
    custom_order: Option<&[Dot]>,
) -> String {
    replay_events_internal(events, custom_order, custom_order.is_none(), None)
}

fn replay_events_internal(
    events: &BTreeMap<Dot, TextEvent>,
    custom_order: Option<&[Dot]>,
    use_critical_cuts: bool,
    mut stats: Option<&mut ReplayStats>,
) -> String {
    let owned_order;
    let topo: &[Dot] = match custom_order {
        Some(ord) => ord,
        None => {
            owned_order = canonical_topo_order(events);
            &owned_order
        }
    };
    let n = topo.len();
    if n == 0 {
        return String::new();
    }

    // Zero-CRDT fast path: when there is no concurrency (every event's parents
    // are strictly the immediately preceding event in `topo`), splice directly
    // onto a plain `String` without allocating any CRDT items or bitsets.
    if use_critical_cuts && custom_order.is_none() {
        let is_linear = events[&topo[0]].parents.is_empty()
            && topo
                .windows(2)
                .all(|w| events[&w[1]].parents.as_slice() == [w[0]]);
        if is_linear {
            let mut text = String::new();
            for dot in topo {
                apply_op_linear(&mut text, &events[dot].op);
            }
            if let Some(s) = stats.as_deref_mut() {
                s.linear_events_applied += n;
            }
            return text;
        }
    }

    if !use_critical_cuts {
        let surviving = replay_segment(events, topo, &[], stats);
        return surviving.into_iter().map(|(_, ch)| ch).collect();
    }

    let mut idx_of: HashMap<Dot, usize> = HashMap::with_capacity(n);
    for (i, &dot) in topo.iter().enumerate() {
        idx_of.insert(dot, i);
    }

    let cuts = find_critical_cuts(events, topo, &idx_of);
    if cuts.is_empty() {
        let surviving = replay_segment(events, topo, &[], stats);
        return surviving.into_iter().map(|(_, ch)| ch).collect();
    }

    if let Some(s) = stats.as_deref_mut() {
        s.critical_cuts_used += cuts.len();
    }

    let mut text = String::new();
    let mut seg_start = 0usize;
    for &cut in cuts.iter().chain(std::iter::once(&n)) {
        let seg = &topo[seg_start..cut];
        if seg.len() == 1 {
            apply_op_linear(&mut text, &events[&seg[0]].op);
            if let Some(s) = stats.as_deref_mut() {
                s.linear_events_applied += 1;
            }
        } else {
            text = replay_suffix_from_text(
                events,
                seg,
                &text,
                stats.as_deref_mut(),
            );
        }
        seg_start = cut;
    }
    text
}

/// Replays a suffix `topo` (whose events all causally follow `base_text`) by
/// seeding ephemeral placeholder items from `base_text` and running Eg-walker
/// only on `topo`.
fn replay_suffix_from_text(
    events: &BTreeMap<Dot, TextEvent>,
    topo: &[Dot],
    base_text: &str,
    stats: Option<&mut ReplayStats>,
) -> String {
    let placeholders: Vec<(NodeId, char)> = base_text
        .chars()
        .enumerate()
        .map(|(i, ch)| (NodeId::Placeholder(i), ch))
        .collect();
    let surviving = replay_segment(events, topo, &placeholders, stats);
    surviving.into_iter().map(|(_, ch)| ch).collect()
}

/// Precomputes exact transitive ancestor bitsets `anc[i * words..(i+1)*words]`
/// restricted to events inside `topo`.
fn build_ancestor_bitsets(
    events: &BTreeMap<Dot, TextEvent>,
    topo: &[Dot],
    idx_of: &HashMap<Dot, usize>,
    words: usize,
) -> Vec<u64> {
    let mut anc = vec![0u64; topo.len() * words];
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
    anc
}

/// Moves the prepare-state cursor from `current_version` to `target` by
/// retreating active events outside `target` in reverse topological order and
/// advancing inactive events inside `target` in forward topological order.
fn move_prepare_version(
    events: &BTreeMap<Dot, TextEvent>,
    topo: &[Dot],
    event_items: &[Vec<NodeId>],
    items: &mut [Item],
    item_pos: &HashMap<NodeId, usize>,
    current_version: &mut [u64],
    target: &[u64],
) {
    if current_version == target {
        return;
    }
    let words = current_version.len();
    for w in (0..words).rev() {
        let mut diff = current_version[w] & !target[w];
        while diff != 0 {
            let bit = 63 - (diff.leading_zeros() as usize);
            let e = w * 64 + bit;
            retreat_event(
                &events[&topo[e]].op,
                &event_items[e],
                items,
                item_pos,
            );
            diff &= !(1u64 << bit);
        }
        current_version[w] &= target[w];
    }
    for w in 0..words {
        let mut diff = target[w] & !current_version[w];
        while diff != 0 {
            let bit = diff.trailing_zeros() as usize;
            let e = w * 64 + bit;
            advance_event(
                &events[&topo[e]].op,
                &event_items[e],
                items,
                item_pos,
            );
            diff &= diff - 1;
        }
        current_version[w] = target[w];
    }
}

/// Applies `op` for `dot` against the current prepare state, recording affected
/// [`NodeId`]s into `event_items`.
fn apply_prepared_op(
    dot: Dot,
    op: &TextOpKind,
    items: &mut Vec<Item>,
    item_pos: &mut HashMap<NodeId, usize>,
    event_items: &mut Vec<NodeId>,
) {
    match op {
        TextOpKind::Insert { pos, content } => {
            for (offset, ch) in content.chars().enumerate() {
                let id = NodeId::Event(ItemId {
                    dot,
                    offset: u32::try_from(offset).expect("insert fits in u32"),
                });
                integrate_char(
                    items,
                    item_pos,
                    (*pos as usize) + offset,
                    id,
                    ch,
                );
                event_items.push(id);
            }
        }
        TextOpKind::Delete { pos, len } => {
            let start = *pos as usize;
            let count = *len as usize;
            let mut visible = 0usize;
            let mut deleted = 0usize;
            for item in items.iter_mut() {
                if item.prepare_state == PrepareState::Inserted {
                    if visible >= start && deleted < count {
                        item.effect_deleted = true;
                        item.prepare_state = PrepareState::Deleted(1);
                        event_items.push(item.id);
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
}

/// Runs the core Eg-walker prepare/effect replay on a single segment `topo`,
/// seeded with surviving `placeholders` from a critical prefix (empty for full
/// replay). Returns surviving `(NodeId, char)` pairs in document order.
fn replay_segment(
    events: &BTreeMap<Dot, TextEvent>,
    topo: &[Dot],
    placeholders: &[(NodeId, char)],
    stats: Option<&mut ReplayStats>,
) -> Vec<(NodeId, char)> {
    let n = topo.len();
    if n == 0 {
        return placeholders.to_vec();
    }

    let mut idx_of: HashMap<Dot, usize> = HashMap::with_capacity(n);
    for (i, &dot) in topo.iter().enumerate() {
        idx_of.insert(dot, i);
    }

    let words = n.div_ceil(64);
    let anc = build_ancestor_bitsets(events, topo, &idx_of, words);
    if let Some(s) = stats {
        s.crdt_events_visited += n;
        s.peak_anc_words = s.peak_anc_words.max(anc.len());
    }

    let mut items: Vec<Item> = Vec::with_capacity(placeholders.len() + n);
    let mut item_pos: HashMap<NodeId, usize> =
        HashMap::with_capacity(placeholders.len() + n);
    for &(id, ch) in placeholders {
        let pos = items.len();
        items.push(Item {
            id,
            ch,
            origin_left: None,
            origin_right: None,
            prepare_state: PrepareState::Inserted,
            effect_deleted: false,
        });
        item_pos.insert(id, pos);
    }

    let mut event_items: Vec<Vec<NodeId>> = vec![Vec::new(); n];
    let mut current_version = vec![0u64; words];

    for (i, &dot) in topo.iter().enumerate() {
        let target = &anc[i * words..(i + 1) * words];
        move_prepare_version(
            events,
            topo,
            &event_items,
            &mut items,
            &item_pos,
            &mut current_version,
            target,
        );
        apply_prepared_op(
            dot,
            &events[&dot].op,
            &mut items,
            &mut item_pos,
            &mut event_items[i],
        );
        set_bit(&mut current_version, i);
    }

    items
        .into_iter()
        .filter(|it| !it.effect_deleted)
        .map(|it| (it.id, it.ch))
        .collect()
}

fn retreat_event(
    op: &TextOpKind,
    ids: &[NodeId],
    items: &mut [Item],
    item_pos: &HashMap<NodeId, usize>,
) {
    match op {
        TextOpKind::Insert { .. } => {
            for id in ids {
                let pos = item_pos[id];
                debug_assert_eq!(
                    items[pos].prepare_state,
                    PrepareState::Inserted
                );
                items[pos].prepare_state = PrepareState::NotYetInserted;
            }
        }
        TextOpKind::Delete { .. } => {
            for id in ids {
                let pos = item_pos[id];
                items[pos].prepare_state = match items[pos].prepare_state {
                    PrepareState::Deleted(1) => PrepareState::Inserted,
                    PrepareState::Deleted(k) if k > 1 => {
                        PrepareState::Deleted(k - 1)
                    }
                    other => {
                        unreachable!(
                            "cannot retreat delete on item in state {other:?}"
                        )
                    }
                };
            }
        }
    }
}

fn advance_event(
    op: &TextOpKind,
    ids: &[NodeId],
    items: &mut [Item],
    item_pos: &HashMap<NodeId, usize>,
) {
    match op {
        TextOpKind::Insert { .. } => {
            for id in ids {
                let pos = item_pos[id];
                debug_assert_eq!(
                    items[pos].prepare_state,
                    PrepareState::NotYetInserted
                );
                items[pos].prepare_state = PrepareState::Inserted;
            }
        }
        TextOpKind::Delete { .. } => {
            for id in ids {
                let pos = item_pos[id];
                items[pos].prepare_state = match items[pos].prepare_state {
                    PrepareState::Inserted => PrepareState::Deleted(1),
                    PrepareState::Deleted(k) => PrepareState::Deleted(k + 1),
                    PrepareState::NotYetInserted => {
                        unreachable!("cannot advance delete before insert")
                    }
                };
            }
        }
    }
}

/// Integrates one character using the YATA / Eg-walker placement rule between
/// `origin_left` (at `cur_pos - 1`) and `origin_right` (first item with
/// `prepare_state != NotYetInserted` at or after `left_idx`).
fn integrate_char(
    items: &mut Vec<Item>,
    item_pos: &mut HashMap<NodeId, usize>,
    cur_pos: usize,
    id: NodeId,
    ch: char,
) {
    // 1. Find `left_idx` and `origin_left`.
    let (left_idx, origin_left) = if cur_pos == 0 {
        (0, None)
    } else {
        let mut seen = 0usize;
        let mut found = None;
        let mut last_inserted = None;
        for (idx, it) in items.iter().enumerate() {
            if it.prepare_state == PrepareState::Inserted {
                last_inserted = Some((idx + 1, Some(it.id)));
                seen += 1;
                if seen == cur_pos {
                    found = Some((idx + 1, Some(it.id)));
                    break;
                }
            }
        }
        found.or(last_inserted).unwrap_or((0, None))
    };

    // 2. Find `right_idx` and `origin_right`: first item >= `left_idx` that
    //    already existed in `Anc(e)` (Inserted OR Deleted).
    let (right_idx, origin_right) = items
        .iter()
        .enumerate()
        .skip(left_idx)
        .find(|(_, it)| it.prepare_state != PrepareState::NotYetInserted)
        .map_or((items.len(), None), |(idx, it)| (idx, Some(it.id)));

    // 3. YATA/Eg-walker scan over concurrent items in `left_idx..right_idx`.
    let mut dest_idx = left_idx;
    let mut scanning = false;
    for i in left_idx..right_idx {
        let other = &items[i];
        let o_left = other.origin_left.map_or(0, |oid| item_pos[&oid] + 1);
        let o_right =
            other.origin_right.map_or(items.len(), |oid| item_pos[&oid]);

        if o_left < left_idx {
            break;
        } else if o_left == left_idx {
            match o_right.cmp(&right_idx) {
                Ordering::Less => scanning = true,
                Ordering::Equal => {
                    if id < other.id {
                        break;
                    }
                    scanning = false;
                }
                Ordering::Greater => scanning = false,
            }
        }
        // `o_left > left_idx`: descendant of an earlier concurrent item — keep
        // `scanning` unchanged so multi-char insertions never interleave.
        if !scanning {
            dest_idx = i + 1;
        }
    }

    items.insert(
        dest_idx,
        Item {
            id,
            ch,
            origin_left,
            origin_right,
            prepare_state: PrepareState::Inserted,
            effect_deleted: false,
        },
    );
    for (idx, item) in items.iter().enumerate().skip(dest_idx) {
        item_pos.insert(item.id, idx);
    }
}

// ---------------------------------------------------------------------------
// Epoch-Scoped Collaborative Draft Slot (`DraftSlot` + `DraftContext`)
// ---------------------------------------------------------------------------

/// Active collaborative draft document for one creation `epoch`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ActiveDraft {
    /// Creation timestamp identifying this draft's collaborative epoch.
    #[n(0)]
    pub epoch: Hlc,
    /// Highest [`Hlc`] of any edit inside this epoch, used to resolve
    /// concurrent edits against explicit clears (`cleared_at`).
    #[n(1)]
    pub last_edit: Hlc,
    /// Collaborative Eg-walker text for this epoch.
    #[n(2)]
    pub text: EgText,
}

impl ActiveDraft {
    fn join(&mut self, other: Self) {
        match self.epoch.cmp(&other.epoch) {
            Ordering::Less => *self = other,
            Ordering::Greater => {}
            Ordering::Equal => {
                if other.last_edit > self.last_edit {
                    self.last_edit = other.last_edit;
                }
                self.text.join(other.text);
            }
        }
    }
}

/// Epoch-scoped collaborative draft bounded join-semilattice combining [`Hlc`]
/// lifecycle epochs with [`EgText`] collaborative merging:
/// - Concurrent creations from empty/cleared slots have distinct `epoch`s and
///   resolve by later [`Hlc`] (unrelated offline drafts are not concatenated).
/// - Concurrent edits on a shared draft share the same `epoch` and merge
///   collaboratively via [`EgText`] (both devices' words are kept).
/// - Explicit clears advance `cleared_at`; whichever happened later (`last_edit`
///   vs `cleared_at`) determines whether the draft is visible or cleared, and
///   typing after a clear starts a fresh `epoch` that garbage-collects the old
///   event graph.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct DraftSlot {
    #[n(0)]
    pub cleared_at: Option<Hlc>,
    #[n(1)]
    pub active: Option<ActiveDraft>,
}

impl DraftSlot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.cleared_at.is_none() && self.active.is_none()
    }

    /// Creates an active draft at `epoch` initialized with `initial_text`.
    pub fn new_active(
        initial_text: &str,
        replica: ReplicaId,
        epoch: Hlc,
    ) -> Self {
        let mut text = EgText::new();
        if !initial_text.is_empty() {
            text.insert(0, initial_text, replica);
        }
        Self {
            cleared_at: None,
            active: Some(ActiveDraft {
                epoch,
                last_edit: epoch,
                text,
            }),
        }
    }

    /// Creates a cleared draft delta/state at `at`.
    pub const fn cleared(at: Hlc) -> Self {
        Self {
            cleared_at: Some(at),
            active: None,
        }
    }

    /// Returns whether `delta` is a direct linear extension from `before` to
    /// `after` (or a brand-new newer epoch / winning clear), meaning `delta`
    /// alone brings every connected peer holding `before` to `after` without
    /// resending the full `after` slot.
    pub fn is_linear_extension(
        before: Option<&Self>,
        delta: Option<&Self>,
        after: Option<&Self>,
    ) -> bool {
        match (before, delta, after) {
            (None, Some(d), Some(a)) if d == a => true,
            (
                Some(Self {
                    cleared_at: cb,
                    active: Some(ab),
                }),
                Some(Self {
                    cleared_at: None,
                    active: Some(ad),
                }),
                Some(Self {
                    cleared_at: ca,
                    active: Some(aa),
                }),
            ) if cb == ca
                && ca.is_none_or(|c| ad.last_edit > c)
                && ab.epoch == ad.epoch
                && ad.epoch == aa.epoch
                && ad.text.roots_match(&ab.text.frontier()) =>
            {
                true
            }
            (
                Some(Self {
                    cleared_at: cb,
                    active: ab,
                }),
                Some(Self {
                    cleared_at: Some(cd),
                    active: None,
                }),
                Some(Self {
                    cleared_at: Some(ca),
                    ..
                }),
            ) if cd == ca
                && cb.is_none_or(|c| *cd > c)
                && ab.as_ref().is_none_or(|a| cd > &a.last_edit) =>
            {
                true
            }
            (
                Some(Self {
                    cleared_at: cb,
                    active: ab,
                }),
                Some(Self {
                    cleared_at: None,
                    active: Some(ad),
                }),
                Some(Self {
                    cleared_at: ca,
                    active: Some(aa),
                }),
            ) if cb == ca
                && ca.is_none_or(|c| ad.last_edit > c)
                && ab.as_ref().is_none_or(|a| ad.epoch > a.epoch)
                && ad == aa =>
            {
                true
            }
            _ => false,
        }
    }

    /// Current plain text, or `None` when empty or cleared more recently than
    /// the active epoch's latest edit.
    pub fn as_str(&self) -> Option<&str> {
        let active = self.active.as_ref()?;
        if self.cleared_at.is_some_and(|at| at >= active.last_edit) {
            None
        } else {
            Some(active.text.text())
        }
    }

    /// Maximum [`Hlc`] across `cleared_at` and `active` (for advancing a
    /// receiver's [`HlcClock`]).
    pub fn max_hlc(&self) -> Option<Hlc> {
        [
            self.cleared_at,
            self.active.as_ref().map(|a| a.epoch.max(a.last_edit)),
        ]
        .into_iter()
        .flatten()
        .max()
    }

    fn next_stamp(&self, replica: ReplicaId, stamp: Hlc) -> Hlc {
        self.max_hlc()
            .map_or(stamp, |prev| next_strictly_after(prev, stamp, replica))
    }

    /// Edits this draft to `new_text`, returning the minimal [`DraftSlot`]
    /// delta (or `None` if `self` is already visibly `new_text`).
    ///
    /// If `self` is currently visibly active, stays in the same `epoch` and
    /// emits only the minimal Eg-walker diff; if `self` is empty or cleared,
    /// starts a fresh `epoch` strictly greater than any previous stamp.
    pub fn edit_to(
        &mut self,
        new_text: &str,
        replica: ReplicaId,
        stamp: Hlc,
    ) -> Option<DraftSlot> {
        if self.as_str().is_some() {
            let active = self.active.as_mut().expect("as_str is Some");
            if active.text.text() == new_text {
                return None;
            }
            let delta = active.text.edit_to(new_text, replica);
            let edit_hlc =
                next_strictly_after(active.last_edit, stamp, replica);
            active.last_edit = edit_hlc;
            return Some(DraftSlot {
                cleared_at: None,
                active: Some(ActiveDraft {
                    epoch: active.epoch,
                    last_edit: edit_hlc,
                    text: delta,
                }),
            });
        }
        let epoch = self.next_stamp(replica, stamp);
        let next = Self::new_active(new_text, replica, epoch);
        self.active = next.active.clone();
        Some(next)
    }

    /// Clears this draft at a timestamp strictly greater than any previous
    /// stamp in this slot, returning a tiny `cleared_at`-only delta.
    pub fn clear(&mut self, replica: ReplicaId, stamp: Hlc) -> DraftSlot {
        let clear_at = self.next_stamp(replica, stamp);
        self.cleared_at = Some(clear_at);
        Self::cleared(clear_at)
    }
}

impl JoinSemilattice for DraftSlot {
    fn join(&mut self, other: Self) {
        if let Some(other_clear) = other.cleared_at
            && self.cleared_at.is_none_or(|cur| other_clear > cur)
        {
            self.cleared_at = Some(other_clear);
        }
        if let Some(other_active) = other.active {
            match &mut self.active {
                Some(cur) => cur.join(other_active),
                None => self.active = Some(other_active),
            }
        }
    }
}

fn next_strictly_after(prev: Hlc, candidate: Hlc, replica: ReplicaId) -> Hlc {
    if candidate > prev {
        candidate
    } else {
        let mut clock =
            HlcClock::from_last(Hlc::new(prev.millis, prev.logical, replica));
        clock.receive(prev, candidate.millis)
    }
}

#[cfg(test)]
#[path = "egwalker_tests.rs"]
mod tests;
