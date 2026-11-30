//! Pure-Rust, zero-dependency **Eg-walker** collaborative text CRDT
//! (Gentle & Kleppmann, EuroSys 2025) behind [`TextLeaf`], plus [`DraftSlot`]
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
    types::TextLeaf,
};

/// One atomic plain-text edit expressed in Unicode scalar (`char`) indices
/// against the document state induced by its event's causal `parents`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextOpKind {
    /// Insert non-empty UTF-8 `content` at `char` index `pos`.
    Insert { pos: u32, content: String },
    /// Delete `len` (> 0) Unicode `char`s starting at `char` index `pos`.
    Delete { pos: u32, len: u32 },
}

/// One node in an Eg-walker causal event graph.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextEvent {
    pub id: Dot,
    /// Sorted, deduplicated causal frontier when this event was authored.
    pub parents: Vec<Dot>,
    pub op: TextOpKind,
}

#[derive(Debug, Deserialize)]
struct EgTextWire {
    events: BTreeMap<Dot, TextEvent>,
    context: DotContext,
}

#[derive(Serialize)]
struct EgTextWireRef<'a> {
    events: &'a BTreeMap<Dot, TextEvent>,
    context: &'a DotContext,
}

/// Collaborative plain-text CRDT backed by the Eg-walker event-graph walker.
///
/// Implements [`JoinSemilattice`] and [`TextLeaf`]. Structural equality and
/// canonical CBOR serialization depend solely on `(events, context)`; `text`
/// is a pure deterministic projection of the causally ready subgraph of
/// `events`.
#[derive(Debug, Clone, Default)]
pub struct EgText {
    events: BTreeMap<Dot, TextEvent>,
    context: DotContext,
    text: String,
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
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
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
        let char_len = self.text.chars().count();
        let clamped = pos.min(char_len);
        let parents = self.frontier();
        let id = self.context.next_dot(replica);
        let ev = TextEvent {
            id,
            parents,
            op: TextOpKind::Insert {
                pos: u32::try_from(clamped).expect("draft fits in u32 chars"),
                content: content.to_owned(),
            },
        };
        let fast = self.all_events_ready();
        self.events.insert(id, ev.clone());
        if fast {
            apply_op_linear(&mut self.text, &ev.op);
        } else {
            self.text = replay_events(&self.events, None);
        }
        Self::single_event_delta(ev)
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
        let parents = self.frontier();
        let id = self.context.next_dot(replica);
        let ev = TextEvent {
            id,
            parents,
            op: TextOpKind::Delete {
                pos: u32::try_from(clamped_pos)
                    .expect("draft fits in u32 chars"),
                len: u32::try_from(clamped_len)
                    .expect("draft fits in u32 chars"),
            },
        };
        let fast = self.all_events_ready();
        self.events.insert(id, ev.clone());
        if fast {
            apply_op_linear(&mut self.text, &ev.op);
        } else {
            self.text = replay_events(&self.events, None);
        }
        Self::single_event_delta(ev)
    }

    /// Computes a minimal common-prefix/common-suffix diff from `self.text()`
    /// to `new_text`, applies it to `self`, and returns the minimal delta
    /// (0, 1, or 2 events).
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

        let del_len = old_chars.len() - prefix - suffix;
        let ins_slice = &new_chars[prefix..new_chars.len() - suffix];

        let mut delta = EgText::new();
        if del_len > 0 {
            delta.join(self.delete(prefix, del_len, replica));
        }
        if !ins_slice.is_empty() {
            let inserted: String = ins_slice.iter().collect();
            delta.join(self.insert(prefix, &inserted, replica));
        }
        debug_assert_eq!(self.text, new_text);
        delta
    }

    /// Extracts the optimal delta containing only events unseen by
    /// `remote_ctx`.
    pub fn delta_since(&self, remote_ctx: &DotContext) -> EgText {
        if remote_ctx.is_empty() {
            return self.clone();
        }
        if self.context.is_subset_of(remote_ctx) {
            return EgText::new();
        }
        let mut events = BTreeMap::new();
        let mut context = DotContext::new();
        for (&dot, ev) in &self.events {
            if !remote_ctx.contains(dot) {
                events.insert(dot, ev.clone());
                context.insert(dot);
            }
        }
        let text = replay_events(&events, None);
        EgText {
            events,
            context,
            text,
        }
    }

    /// Materializes `self` using an explicit topological ordering of its
    /// causally ready events (used by formal law tests to prove topological
    /// order independence).
    pub fn materialize_with_order(&self, order: &[Dot]) -> String {
        replay_events(&self.events, Some(order))
    }

    /// Returns the causally ready event dots in canonical topological order.
    pub fn ready_topological_order(&self) -> Vec<Dot> {
        canonical_topo_order(&self.events)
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

        // Fast path: if `self` was complete and the newly added events form a
        // single non-concurrent linear chain extending `old_frontier`, splice
        // directly onto `self.text` without allocating temporary CRDT items.
        if let Some(mut expected_frontier) = old_frontier
            && let Some(chain) =
                linear_chain(&self.events, &added, &mut expected_frontier)
        {
            for dot in chain {
                apply_op_linear(&mut self.text, &self.events[&dot].op);
            }
            return;
        }

        self.text = replay_events(&self.events, None);
    }
}

impl TextLeaf for EgText {
    fn text(&self) -> &str {
        &self.text
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PrepareState {
    NotYetInserted,
    Inserted,
    Deleted(u32),
}

struct Item {
    id: ItemId,
    ch: char,
    origin_left: Option<ItemId>,
    origin_right: Option<ItemId>,
    prepare_state: PrepareState,
    effect_deleted: bool,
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
    if custom_order.is_none() {
        let is_linear = events[&topo[0]].parents.is_empty()
            && topo
                .windows(2)
                .all(|w| events[&w[1]].parents.as_slice() == [w[0]]);
        if is_linear {
            let mut text = String::new();
            for dot in topo {
                apply_op_linear(&mut text, &events[dot].op);
            }
            return text;
        }
    }

    let mut idx_of: HashMap<Dot, usize> = HashMap::with_capacity(n);
    for (i, &dot) in topo.iter().enumerate() {
        idx_of.insert(dot, i);
    }

    // Precompute exact transitive ancestor bitset `anc[i * words..(i+1)*words]`
    // in one flat contiguous allocation.
    let words = n.div_ceil(64);
    let mut anc = vec![0u64; n * words];
    for (i, &dot) in topo.iter().enumerate() {
        let ev = &events[&dot];
        let row_start = i * words;
        for &p in &ev.parents {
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

    let mut items: Vec<Item> = Vec::new();
    let mut item_pos: HashMap<ItemId, usize> = HashMap::new();
    let mut event_items: Vec<Vec<ItemId>> = vec![Vec::new(); n];
    let mut current_version = vec![0u64; words];

    for (i, &dot) in topo.iter().enumerate() {
        let target = &anc[i * words..(i + 1) * words];

        if current_version.as_slice() != target {
            // 1. Retreat active events outside `Anc(i)` in REVERSE topological
            //    order (so deletes always retreat before their inserts).
            for w in (0..words).rev() {
                let mut diff = current_version[w] & !target[w];
                while diff != 0 {
                    let bit = 63 - (diff.leading_zeros() as usize);
                    let e = w * 64 + bit;
                    retreat_event(
                        &events[&topo[e]].op,
                        &event_items[e],
                        &mut items,
                        &item_pos,
                    );
                    diff &= !(1u64 << bit);
                }
                current_version[w] &= target[w];
            }

            // 2. Advance inactive events inside `Anc(i)` in FORWARD topological
            //    order (so inserts always advance before their deletes).
            for w in 0..words {
                let mut diff = target[w] & !current_version[w];
                while diff != 0 {
                    let bit = diff.trailing_zeros() as usize;
                    let e = w * 64 + bit;
                    advance_event(
                        &events[&topo[e]].op,
                        &event_items[e],
                        &mut items,
                        &item_pos,
                    );
                    diff &= diff - 1;
                }
                current_version[w] = target[w];
            }
        }

        // 3. Apply `topo[i]` against the exact prepare state `Anc(i)`.
        let ev = &events[&dot];
        match &ev.op {
            TextOpKind::Insert { pos, content } => {
                for (offset, ch) in content.chars().enumerate() {
                    let id = ItemId {
                        dot,
                        offset: u32::try_from(offset)
                            .expect("insert fits in u32"),
                    };
                    integrate_char(
                        &mut items,
                        &mut item_pos,
                        (*pos as usize) + offset,
                        id,
                        ch,
                    );
                    event_items[i].push(id);
                }
            }
            TextOpKind::Delete { pos, len } => {
                let start = *pos as usize;
                let count = *len as usize;
                let mut visible = 0usize;
                let mut deleted = 0usize;
                for item in &mut items {
                    if item.prepare_state == PrepareState::Inserted {
                        if visible >= start && deleted < count {
                            item.effect_deleted = true;
                            item.prepare_state = PrepareState::Deleted(1);
                            event_items[i].push(item.id);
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

        set_bit(&mut current_version, i);
    }

    items
        .into_iter()
        .filter(|it| !it.effect_deleted)
        .map(|it| it.ch)
        .collect()
}

fn retreat_event(
    op: &TextOpKind,
    ids: &[ItemId],
    items: &mut [Item],
    item_pos: &HashMap<ItemId, usize>,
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
    ids: &[ItemId],
    items: &mut [Item],
    item_pos: &HashMap<ItemId, usize>,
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
    item_pos: &mut HashMap<ItemId, usize>,
    cur_pos: usize,
    id: ItemId,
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
        let o_right = other
            .origin_right
            .map_or(items.len(), |oid| item_pos[&oid]);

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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveDraft {
    /// Creation timestamp identifying this draft's collaborative epoch.
    pub epoch: Hlc,
    /// Highest [`Hlc`] of any edit inside this epoch, used to resolve
    /// concurrent edits against explicit clears (`cleared_at`).
    pub last_edit: Hlc,
    /// Collaborative Eg-walker text for this epoch.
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

/// Compact causal summary of a [`DraftSlot`] for optimal `delta_since`
/// extraction.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftContext {
    pub cleared_at: Option<Hlc>,
    pub active_epoch: Option<Hlc>,
    pub active_last_edit: Option<Hlc>,
    pub active_context: DotContext,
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
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftSlot {
    pub cleared_at: Option<Hlc>,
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

    /// Current plain text, or `None` when empty or cleared more recently than
    /// the active epoch's latest edit.
    pub fn as_str(&self) -> Option<&str> {
        let active = self.active.as_ref()?;
        if self
            .cleared_at
            .is_some_and(|at| at >= active.last_edit)
        {
            None
        } else {
            Some(active.text.text())
        }
    }

    /// Maximum [`Hlc`] across `cleared_at` and `active` (for advancing a
    /// receiver's [`HlcClock`]).
    pub fn max_hlc(&self) -> Option<Hlc> {
        let active = self
            .active
            .as_ref()
            .map(|a| a.epoch.max(a.last_edit));
        match (self.cleared_at, active) {
            (Some(c), Some(a)) => Some(c.max(a)),
            (Some(c), None) => Some(c),
            (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// Compact causal context for `delta_since`.
    pub fn context(&self) -> DraftContext {
        match &self.active {
            Some(active) => DraftContext {
                cleared_at: self.cleared_at,
                active_epoch: Some(active.epoch),
                active_last_edit: Some(active.last_edit),
                active_context: active.text.context().clone(),
            },
            None => DraftContext {
                cleared_at: self.cleared_at,
                active_epoch: None,
                active_last_edit: None,
                active_context: DotContext::new(),
            },
        }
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
        let epoch = match self.max_hlc() {
            Some(prev) => next_strictly_after(prev, stamp, replica),
            None => stamp,
        };
        let next = Self::new_active(new_text, replica, epoch);
        self.active = next.active.clone();
        Some(next)
    }

    /// Clears this draft at a timestamp strictly greater than any previous
    /// stamp in this slot, returning a tiny `cleared_at`-only delta.
    pub fn clear(&mut self, replica: ReplicaId, stamp: Hlc) -> DraftSlot {
        let clear_at = match self.max_hlc() {
            Some(prev) => next_strictly_after(prev, stamp, replica),
            None => stamp,
        };
        self.cleared_at = Some(clear_at);
        Self::cleared(clear_at)
    }

    /// Extracts the optimal delta needed by a peer with `remote`.
    pub fn delta_since(
        &self,
        remote: Option<&DraftContext>,
    ) -> Option<DraftSlot> {
        let Some(remote) = remote else {
            return (!self.is_empty()).then(|| self.clone());
        };
        let cleared_at = match (self.cleared_at, remote.cleared_at) {
            (Some(s), Some(r)) if s > r => Some(s),
            (Some(s), None) => Some(s),
            _ => None,
        };
        let active = match (&self.active, remote.active_epoch) {
            (None, _) => None,
            (Some(a), None) => Some(a.clone()),
            (Some(a), Some(r_epoch)) => match a.epoch.cmp(&r_epoch) {
                Ordering::Less => None,
                Ordering::Greater => Some(a.clone()),
                Ordering::Equal => {
                    let delta_text = a.text.delta_since(&remote.active_context);
                    let need_hlc = remote
                        .active_last_edit
                        .is_none_or(|r_last| a.last_edit > r_last);
                    if delta_text.is_empty() && !need_hlc {
                        None
                    } else {
                        Some(ActiveDraft {
                            epoch: a.epoch,
                            last_edit: a.last_edit,
                            text: delta_text,
                        })
                    }
                }
            },
        };
        let out = DraftSlot { cleared_at, active };
        (!out.is_empty()).then_some(out)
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

fn next_strictly_after(
    prev: Hlc,
    candidate: Hlc,
    replica: ReplicaId,
) -> Hlc {
    if candidate > prev {
        candidate
    } else {
        let mut clock = HlcClock::from_last(Hlc::new(
            prev.millis,
            prev.logical,
            replica,
        ));
        clock.receive(prev, candidate.millis)
    }
}
