//! Replica identity, causal dots, interval-compressed causal contexts, and
//! hybrid logical clocks (HLC).
//!
//! Causality and deduplication depend strictly on `(ReplicaId, counter)` dots
//! persisted on disk — never on wall clocks. `Hlc` is used only for human-intent
//! tie-breaking ("later edit wins").

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{
    Deserialize,
    Deserializer,
    Serialize,
    Serializer,
    de::{self, SeqAccess, Visitor},
};

/// Stable 128-bit identity of one device/replica, persisted separately from
/// pairing authentication tokens so re-pairing preserves causal history.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ReplicaId(pub [u8; 16]);

impl Serialize for ReplicaId {
    fn serialize<S: Serializer>(
        &self,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() {
            serializer.serialize_str(&self.to_string())
        } else {
            serializer.serialize_bytes(&self.0)
        }
    }
}

impl<'de> Deserialize<'de> for ReplicaId {
    fn deserialize<D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        struct ReplicaIdVisitor;

        impl<'de> Visitor<'de> for ReplicaIdVisitor {
            type Value = ReplicaId;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("16 raw replica bytes or a UUID string")
            }

            fn visit_bytes<E: de::Error>(
                self,
                v: &[u8],
            ) -> Result<ReplicaId, E> {
                let bytes: [u8; 16] = v
                    .try_into()
                    .map_err(|_| E::invalid_length(v.len(), &self))?;
                Ok(ReplicaId(bytes))
            }

            fn visit_byte_buf<E: de::Error>(
                self,
                v: Vec<u8>,
            ) -> Result<ReplicaId, E> {
                self.visit_bytes(&v)
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<ReplicaId, E> {
                let parsed = uuid::Uuid::parse_str(v)
                    .map_err(|err| E::custom(err.to_string()))?;
                Ok(ReplicaId(*parsed.as_bytes()))
            }

            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> Result<ReplicaId, A::Error> {
                let mut out = [0u8; 16];
                for (idx, slot) in out.iter_mut().enumerate() {
                    *slot = seq
                        .next_element::<u8>()?
                        .ok_or_else(|| de::Error::invalid_length(idx, &self))?;
                }
                if seq.next_element::<u8>()?.is_some() {
                    return Err(de::Error::invalid_length(17, &self));
                }
                Ok(ReplicaId(out))
            }
        }

        if deserializer.is_human_readable() {
            deserializer.deserialize_any(ReplicaIdVisitor)
        } else {
            deserializer.deserialize_byte_buf(ReplicaIdVisitor)
        }
    }
}

impl<C> minicbor::Encode<C> for ReplicaId {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(&self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for ReplicaId {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let bytes = d.bytes()?;
        let arr: [u8; 16] = bytes.try_into().map_err(|_| {
            minicbor::decode::Error::message("expected 16-byte ReplicaId")
        })?;
        Ok(Self(arr))
    }
}

impl ReplicaId {
    /// Generates a fresh random RFC 4122 v4 replica id.
    pub fn random() -> Self {
        Self(*uuid::Uuid::new_v4().as_bytes())
    }

    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl fmt::Debug for ReplicaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ReplicaId({self})")
    }
}

impl fmt::Display for ReplicaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        uuid::Uuid::from_bytes(self.0).fmt(f)
    }
}

/// One causal event produced by `replica` at strictly monotonic `counter >= 1`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Dot {
    #[n(0)]
    pub replica: ReplicaId,
    #[n(1)]
    pub counter: u64,
}

impl Dot {
    pub const fn new(replica: ReplicaId, counter: u64) -> Self {
        Self { replica, counter }
    }
}

/// Interval-compressed causal context: maps each [`ReplicaId`] to sorted,
/// disjoint, non-adjacent inclusive counter intervals `(start, end)` with
/// `1 <= start <= end`.
///
/// Why intervals instead of `(version_vector, cloud)`:
/// - Contiguous `1..=1_000_000` takes 16 bytes (one interval `(1, 1_000_000)`).
/// - Punching out a dot `(r, 5)` splits into just two intervals
///   `[(1, 4), (6, 1_000_000)]` (32 bytes) instead of expanding 999,995 cloud
///   dots.
/// - Always canonical: two contexts representing the same set of dots are
///   structurally equal (`==`) and produce identical canonical CBOR & BLAKE3
///   hashes.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    minicbor::Encode,
)]
pub struct DotContext {
    #[n(0)]
    pub intervals: BTreeMap<ReplicaId, Vec<(u64, u64)>>,
}

impl DotContext {
    fn from_raw_intervals(raw: BTreeMap<ReplicaId, Vec<(u64, u64)>>) -> Self {
        let mut intervals = BTreeMap::new();
        for (replica, ranges) in raw {
            let mut canonical = Vec::new();
            for (start, end) in ranges {
                if start == 0 || start > end {
                    continue;
                }
                insert_interval(&mut canonical, (start, end));
            }
            if !canonical.is_empty() {
                intervals.insert(replica, canonical);
            }
        }
        Self { intervals }
    }
}

impl<'de> Deserialize<'de> for DotContext {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Raw {
            intervals: BTreeMap<ReplicaId, Vec<(u64, u64)>>,
        }
        let raw = Raw::deserialize(deserializer)?;
        Ok(Self::from_raw_intervals(raw.intervals))
    }
}

impl<'b, C> minicbor::Decode<'b, C> for DotContext {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        #[derive(minicbor::Decode)]
        struct Raw {
            #[n(0)]
            intervals: BTreeMap<ReplicaId, Vec<(u64, u64)>>,
        }
        let raw = Raw::decode(d, ctx)?;
        Ok(Self::from_raw_intervals(raw.intervals))
    }
}

impl DotContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.intervals.is_empty()
    }

    /// Returns whether `dot` is contained in this causal context (`O(log I)`).
    pub fn contains(&self, dot: Dot) -> bool {
        if dot.counter == 0 {
            return false;
        }
        let Some(ranges) = self.intervals.get(&dot.replica) else {
            return false;
        };
        let pos = ranges.partition_point(|&(_, end)| end < dot.counter);
        ranges.get(pos).is_some_and(|&(start, end)| {
            start <= dot.counter && dot.counter <= end
        })
    }

    /// Returns the highest counter present for `replica` (`0` if unseen).
    pub fn max_counter(&self, replica: ReplicaId) -> u64 {
        self.intervals
            .get(&replica)
            .and_then(|ranges| ranges.last())
            .map_or(0, |&(_, end)| end)
    }

    /// Allocates and records the next monotonic dot for `replica`.
    pub fn next_dot(&mut self, replica: ReplicaId) -> Dot {
        let counter = self
            .max_counter(replica)
            .checked_add(1)
            .expect("replica dot counter overflow");
        let dot = Dot::new(replica, counter);
        self.insert(dot);
        dot
    }

    /// Records `dot` and coalesces adjacent intervals.
    pub fn insert(&mut self, dot: Dot) {
        if dot.counter == 0 {
            return;
        }
        let ranges = self.intervals.entry(dot.replica).or_default();
        insert_interval(ranges, (dot.counter, dot.counter));
    }

    /// Removes `dot` from this context by splitting its containing interval
    /// (`O(log I)`), keeping all other counters compressed.
    pub fn remove(&mut self, dot: Dot) {
        if dot.counter == 0 {
            return;
        }
        let Some(ranges) = self.intervals.get_mut(&dot.replica) else {
            return;
        };
        let pos = ranges.partition_point(|&(_, end)| end < dot.counter);
        let Some(&(start, end)) = ranges.get(pos) else {
            return;
        };
        if dot.counter < start || dot.counter > end {
            return;
        }
        match (start == dot.counter, end == dot.counter) {
            (true, true) => {
                ranges.remove(pos);
            }
            (true, false) => {
                ranges[pos] = (start + 1, end);
            }
            (false, true) => {
                ranges[pos] = (start, end - 1);
            }
            (false, false) => {
                ranges[pos] = (start, dot.counter - 1);
                ranges.insert(pos + 1, (dot.counter + 1, end));
            }
        }
        if ranges.is_empty() {
            self.intervals.remove(&dot.replica);
        }
    }

    /// Joins `other` into `self` (canonical interval union).
    pub fn join(&mut self, other: &DotContext) {
        for (&replica, other_ranges) in &other.intervals {
            if other_ranges.is_empty() {
                continue;
            }
            match self.intervals.get_mut(&replica) {
                Some(self_ranges) => {
                    *self_ranges = merge_intervals(self_ranges, other_ranges);
                }
                None => {
                    self.intervals.insert(replica, other_ranges.clone());
                }
            }
        }
    }

    /// Returns whether every dot in `self` is also contained in `other`.
    pub fn is_subset_of(&self, other: &DotContext) -> bool {
        for (&replica, self_ranges) in &self.intervals {
            let Some(other_ranges) = other.intervals.get(&replica) else {
                return false;
            };
            let mut j = 0;
            for &(s_start, s_end) in self_ranges {
                while j < other_ranges.len() && other_ranges[j].1 < s_start {
                    j += 1;
                }
                if j >= other_ranges.len()
                    || other_ranges[j].0 > s_start
                    || other_ranges[j].1 < s_end
                {
                    return false;
                }
            }
        }
        true
    }

    /// Returns all distinct replicas present in this context.
    pub fn replicas(&self) -> BTreeSet<ReplicaId> {
        self.intervals.keys().copied().collect()
    }

    /// Returns a causal context containing only the intervals for `replica`.
    pub fn for_replica(&self, replica: ReplicaId) -> DotContext {
        let mut intervals = BTreeMap::new();
        if let Some(ranges) = self.intervals.get(&replica)
            && !ranges.is_empty()
        {
            intervals.insert(replica, ranges.clone());
        }
        DotContext { intervals }
    }

    /// Returns the exact set difference `self \ other` using canonical interval
    /// subtraction in `O(|self| + |other|)` time.
    pub fn difference(&self, other: &DotContext) -> DotContext {
        let mut intervals = BTreeMap::new();
        for (&replica, self_ranges) in &self.intervals {
            match other.intervals.get(&replica) {
                None => {
                    if !self_ranges.is_empty() {
                        intervals.insert(replica, self_ranges.clone());
                    }
                }
                Some(other_ranges) => {
                    let diff = subtract_intervals(self_ranges, other_ranges);
                    if !diff.is_empty() {
                        intervals.insert(replica, diff);
                    }
                }
            }
        }
        DotContext { intervals }
    }
}

impl crate::store::JoinSemilattice for DotContext {
    fn join(&mut self, other: Self) {
        DotContext::join(self, &other);
    }
}

fn insert_interval(ranges: &mut Vec<(u64, u64)>, new: (u64, u64)) {
    if new.0 == 0 || new.0 > new.1 {
        return;
    }
    // O(1) fast path for monotonic inserts (`next_dot` and sequential append).
    match ranges.last_mut() {
        None => {
            ranges.push(new);
            return;
        }
        Some(last) if new.0 > last.1.saturating_add(1) => {
            ranges.push(new);
            return;
        }
        Some(last) if new.0 >= last.0 => {
            if new.1 > last.1 {
                last.1 = new.1;
            }
            return;
        }
        _ => {}
    }
    *ranges = merge_intervals(ranges, &[new]);
}

fn merge_intervals(a: &[(u64, u64)], b: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() || j < b.len() {
        let next = match (a.get(i), b.get(j)) {
            (Some(&x), Some(&y)) => {
                if x.0 <= y.0 {
                    i += 1;
                    x
                } else {
                    j += 1;
                    y
                }
            }
            (Some(&x), None) => {
                i += 1;
                x
            }
            (None, Some(&y)) => {
                j += 1;
                y
            }
            (None, None) => break,
        };
        if next.0 == 0 || next.0 > next.1 {
            continue;
        }
        if let Some(last) = out.last_mut()
            && next.0 <= last.1.saturating_add(1)
        {
            if next.1 > last.1 {
                last.1 = next.1;
            }
        } else {
            out.push(next);
        }
    }
    out
}

fn subtract_intervals(a: &[(u64, u64)], b: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::with_capacity(a.len());
    let mut j = 0;
    for &(a_start, a_end) in a {
        if a_start == 0 || a_start > a_end {
            continue;
        }
        let mut cur = a_start;
        let mut covered = false;
        while j < b.len() && b[j].1 < cur {
            j += 1;
        }
        while j < b.len() && b[j].0 <= a_end {
            let (b_start, b_end) = b[j];
            if b_start > cur {
                out.push((cur, b_start - 1));
            }
            if b_end >= a_end {
                covered = true;
                break;
            }
            cur = b_end + 1;
            j += 1;
        }
        if !covered && cur <= a_end {
            out.push((cur, a_end));
        }
    }
    out
}

/// Wall-clock physical time in **nanoseconds since UNIX epoch** supplied to
/// [`HlcClock`].
///
/// Using a dedicated type at HLC/CRDT boundaries prevents mixing milliseconds
/// and nanoseconds across desktop, host, headless, and phone replicas while
/// preserving existing CBOR wire and persisted `Hlc` values (nanoseconds stored
/// in the wire-compatible `Hlc::millis` field).
///
/// Nanosecond precision fits in `u64` until the year 2554 and saturates at
/// `u64::MAX` rather than truncating.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(transparent)]
#[cbor(transparent)]
pub struct WallNanos(#[n(0)] u64);

impl WallNanos {
    pub const ZERO: Self = Self(0);
    pub const MAX: Self = Self(u64::MAX);

    pub const fn from_nanos(nanos: u64) -> Self {
        Self(nanos)
    }

    pub const fn as_nanos(self) -> u64 {
        self.0
    }

    /// Converts a [`SystemTime`] to nanoseconds since [`UNIX_EPOCH`],
    /// clamping pre-epoch times to `0` and saturating at `u64::MAX`.
    pub fn from_system_time(time: SystemTime) -> Self {
        let nanos = time
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        Self(nanos)
    }

    /// Current wall-clock reading in nanoseconds since [`UNIX_EPOCH`].
    pub fn now() -> Self {
        Self::from_system_time(SystemTime::now())
    }
}

/// Hybrid Logical Clock timestamp: `(physical, logical, replica)`.
///
/// Field ordering matches total order: larger physical wall time wins; ties
/// break by logical counter, then deterministically by `ReplicaId`.
///
/// Note on wire compatibility: the physical field is named `millis` to preserve
/// the existing CBOR wire and persisted `crdt.cbor`/`replica.cbor` schema,
/// while all Heiko replicas populate it in **nanoseconds since UNIX epoch**
/// ([`WallNanos`]).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct Hlc {
    #[n(0)]
    pub millis: u64,
    #[n(1)]
    pub logical: u32,
    #[n(2)]
    pub replica: ReplicaId,
}

impl Hlc {
    pub const fn new(millis: u64, logical: u32, replica: ReplicaId) -> Self {
        Self {
            millis,
            logical,
            replica,
        }
    }

    /// Constructs an [`Hlc`] from a typed [`WallNanos`] physical reading.
    pub const fn from_wall(
        wall: WallNanos,
        logical: u32,
        replica: ReplicaId,
    ) -> Self {
        Self {
            millis: wall.as_nanos(),
            logical,
            replica,
        }
    }

    /// Returns the physical component as typed [`WallNanos`].
    pub const fn wall_nanos(self) -> WallNanos {
        WallNanos::from_nanos(self.millis)
    }
}

/// Monotonic HLC generator for one replica (Kulkarni et al., Fig. 5).
///
/// Even if the host OS wall clock jumps backwards arbitrarily, every `tick`
/// and `receive` produces a `(physical, logical)` pair strictly greater than
/// both its previous stamp and any remote stamp received (within the
/// representable range, saturating monotonically at `(u64::MAX, u32::MAX)`).
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct HlcClock {
    #[n(0)]
    last: Hlc,
}

impl HlcClock {
    pub const fn new(replica: ReplicaId) -> Self {
        Self {
            last: Hlc::new(0, 0, replica),
        }
    }

    pub const fn from_last(last: Hlc) -> Self {
        Self { last }
    }

    pub const fn last(&self) -> Hlc {
        self.last
    }

    pub const fn replica(&self) -> ReplicaId {
        self.last.replica
    }

    /// The same time under a new random replica id.
    ///
    /// A replica that loads its state from disk cannot know which dots it
    /// minted and sent after its last save: a crash forgets them, and
    /// minting from the saved context would hand their counters out
    /// again with other payloads, which every peer then drops. Taking a
    /// fresh id at each load means no dot it mints was ever minted before.
    pub fn with_fresh_replica(self) -> Self {
        Self {
            last: Hlc::new(
                self.last.millis,
                self.last.logical,
                ReplicaId::random(),
            ),
        }
    }

    /// Generates a fresh local stamp strictly greater than `self.last()`
    /// using a typed [`WallNanos`] reading (saturating at
    /// `(u64::MAX, u32::MAX)` rather than wrapping backwards).
    pub fn tick_wall(&mut self, wall: WallNanos) -> Hlc {
        let wall_nanos = wall.as_nanos();
        let replica = self.last.replica;
        let next = if wall_nanos > self.last.millis {
            Hlc::new(wall_nanos, 0, replica)
        } else {
            increment_hlc(self.last.millis, self.last.logical, replica)
        };
        self.last = next;
        next
    }

    /// Generates a fresh local stamp strictly greater than `self.last()`
    /// (`wall_nanos` is nanoseconds since UNIX epoch; prefer [`Self::tick_wall`]
    /// at typed boundaries).
    pub fn tick(&mut self, wall_nanos: u64) -> Hlc {
        self.tick_wall(WallNanos::from_nanos(wall_nanos))
    }

    /// Advances the local clock past both `self.last()` and `remote` using a
    /// typed [`WallNanos`] reading (saturating at `(u64::MAX, u32::MAX)`
    /// rather than wrapping backwards).
    pub fn receive_wall(&mut self, remote: Hlc, wall: WallNanos) -> Hlc {
        let wall_nanos = wall.as_nanos();
        let replica = self.last.replica;
        let max_physical = wall_nanos.max(self.last.millis).max(remote.millis);
        let next = if max_physical > self.last.millis
            && max_physical > remote.millis
        {
            Hlc::new(max_physical, 0, replica)
        } else {
            let max_logical = match (
                max_physical == self.last.millis,
                max_physical == remote.millis,
            ) {
                (true, true) => self.last.logical.max(remote.logical),
                (true, false) => self.last.logical,
                (false, true) => remote.logical,
                (false, false) => 0,
            };
            increment_hlc(max_physical, max_logical, replica)
        };
        self.last = next;
        next
    }

    /// Advances the local clock past both `self.last()` and `remote`
    /// (`wall_nanos` is nanoseconds since UNIX epoch; prefer
    /// [`Self::receive_wall`] at typed boundaries).
    pub fn receive(&mut self, remote: Hlc, wall_nanos: u64) -> Hlc {
        self.receive_wall(remote, WallNanos::from_nanos(wall_nanos))
    }
}

fn increment_hlc(physical: u64, logical: u32, replica: ReplicaId) -> Hlc {
    if let Some(next_logical) = logical.checked_add(1) {
        Hlc::new(physical, next_logical, replica)
    } else if let Some(next_physical) = physical.checked_add(1) {
        Hlc::new(next_physical, 0, replica)
    } else {
        Hlc::new(u64::MAX, u32::MAX, replica)
    }
}
