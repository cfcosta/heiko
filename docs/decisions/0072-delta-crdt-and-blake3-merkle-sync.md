# 0072: Causal delta-state CRDTs and BLAKE3 Merkle sync

- Status: accepted. Supersedes
  [0047](0047-shared-state-merges-as-crdts.md). Builds on
  [0013](0013-phones-connect-to-a-running-heiko.md),
  [0045](0045-everything-is-a-plugin.md), and
  [0046](0046-the-phone-draws-what-the-computer-builds.md).
- Date: 2026-11-30

## Context

[ADR 0047](0047-shared-state-merges-as-crdts.md) identified five real
offline and concurrency bugs captured as ignored tests in
`crates/heiko-remote/tests/network_model.rs`,
`crates/heiko-ui/tests/offline_model.rs`, and
`crates/heiko-ui/tests/phone_model.rs`:

1. **Phone wall-clock rollback:** `Outbox` numbers requests from wall
   time; after a rollback and restart, the host silently acks and drops
   new requests as duplicates.
2. **Host wall-clock rollback:** `Feed::first_seq` starts from wall time;
   a reconnecting phone can receive an empty replay and miss updates.
3. **Revocation + re-pairing:** pairing assigns a new device id, so
   unsent requests from before revocation can execute a second time.
4. **In-memory phone state:** Android kills background apps freely;
   offline edits, queued commands, and cached views are lost on restart.
5. **Arrival-order overwrites:** a stale offline edit arriving late
   replaces a newer edit made elsewhere, and concurrent draft edits
   overwrite each other.

ADR 0047 proposed naive `Lww<T>` and `AddWins<T>` types with unbounded
`BTreeSet<Hlc>` tombstones inside JSON state, while leaving host-derived
state (`runs`, `catalog`, remote views) falling back to full-workspace
snapshots whenever the 4,096-event replay window overflows or the host
restarts.

Heiko's topology is **single-host-authoritative with offline-first thin
clients**: only the host connects to LLMs, VCS, MCP, Luau plugins, and
SQLite; phones receive results, browse cached state offline, edit shared
state optimistically, and queue commands to run once when connected.

## Decision

We adopt a **Causal Delta-State CRDT ($\delta$-CRDT)** core paired with
a **Dual-Mode BLAKE3 Merkle Tree** anti-entropy engine and **canonical
binary CBOR (RFC 8949 §4.2.1)** encoding for both wire frames and
persisted phone replica state.

### 1. Three State Classes

Every piece of replicated data falls into exactly one class:

- **Class A — Multi-Writer Shared State ($\delta$-CRDTs):** `ui_state`,
  `closed` chats, model defaults/hidden flags, `hidden_repos`, goals,
  todo board state, and drafts. Edits apply optimistically on any device
  (online or offline) and merge via join-semilattice causal deltas.
- **Class B — Host-Derived Single-Writer State (Content-Addressed
  BLAKE3 Replicas):** `runs` (`RunView`, `items`, `FoldEffect`s),
  `catalog`, `pull_requests`, `pushes`, `branch_code`, `query_result`,
  persisted ADR 0046 `ViewCache` (`ViewKey -> Built`), and `pictures`.
  Only the host mutates these; phones keep a persisted read-only replica
  reconciled incrementally via BLAKE3 Merkle trees instead of full
  snapshots.
- **Class C — Side-Effecting Commands (Durable Add-Only `IntentLog`):**
  `Say`, `Start`, `Fork`, `Cancel`, `Land`, `DropChild`, `Unqueue`,
  `Push`, `CreatePullRequest`, and side-effecting `PluginCall`s. Each
  intent carries a durable `Dot(ReplicaId, u64)` persisted on the phone
  before sending. The host persists `executed_intents: DotContext`
  atomically before acknowledging, guaranteeing **at-most-once**
  execution across retries, restarts, clock jumps, and re-pairings.

### 2. Causal Delta-State CRDT Core (`crates/heiko-crdt`)

Following Almeida, Shoker, and Baquero (_Delta State Replicated Data
Types_, JPDC 2018) and Enes et al. (_Efficient Synchronization of
State-based CRDTs_, ICDE 2019):

- **`ReplicaId([u8; 16])`:** Generated once per device and persisted
  separately from the pairing auth token (`outbox.cbor` vs `remote.cbor`
  on phones; `phones.cbor` on the host). Re-pairing rotates credentials
  without changing `ReplicaId`.
- **`Dot { replica: ReplicaId, counter: u64 }`:** Strictly monotonic
  persisted per-replica counter. Never derived from wall time.
- **`DotContext`:** Interval-compressed version vector
  (`BTreeMap<ReplicaId, u64>`) plus a sparse out-of-order dot cloud
  (`BTreeSet<Dot>`) compacted eagerly as gaps close. Steady-state size
  is $O(\text{devices})$.
- **`Hlc { wall: WallNanos, logical: u32, replica: ReplicaId }`:** Used only
  to order human-intent ties ("later edit wins"), never for message
  sequencing or deduplication.
- **Tombstone-Free Causal Dot Stores (`Causal<S> = (S, DotContext)`):**
  - `CausalLwwMap<K, V>` (`DotMap<K, DotFun<(Hlc, V)>>`): Deleting a key
    drops its dots from the map while keeping them compressed inside
    `DotContext` — **$O(0)$ permanent tombstone overhead**. Concurrent
    edits to the same key project deterministically by `max(Hlc)`.
  - `LwwReg<T>`: Explicit value register (used for boolean toggles like
    `closed` and `model.hidden` so open/close resolve symmetrically by
    HLC).
  - `AwSet<T>` (`DotMap<T, DotSet>`): Observed-remove add-wins set for
    `hidden_repos` (with host invariant "at least one listed repo stays").
  - **Minimum Join-Decomposition Deltas (Enes et al. §III.B):** A peer's
    `DotContext` alone does **not** encode dot liveness — a live dot
    $(\{d\}, \{d\})$ and a removed dot $(\emptyset, \{d\})$ share the exact
    same `DotContext` $\{d\}$ yet require different minimum deltas from a
    removed sender (nonempty removal delta vs. $\bot$). Consequently,
    `Causal::delta_against(&peer)` / `Causal::delta_since_state(&peer_ctx, &peer_live)`
    computes the true least join-preserving delta
    $\Delta_{\min}(A, B) = \bigsqcup \{ y \in \Downarrow A \mid y \not\sqsubseteq B \}$
    against the peer's **lattice state** (both dot coverage and liveness).
    On the wire, `SyncClassA` anti-entropy intentionally exchanges full
    `ClassAState` values (conservative, non-minimum, sound) while live
    single-mutation updates emit mutator deltas (`HostUpdate::ClassADelta`).
- **Collaborative Draft Text (`DraftSlot` / Eg-walker):** Draft keys
  in `ClassAState.drafts` use `heiko_crdt::egwalker::DraftSlot` (an
  Eg-walker collaborative text CRDT with explicit clear-epoch handling)
  so concurrent multi-device draft edits merge character-by-character
  without losing keystrokes.

### 3. BLAKE3 Merkle Trees & Bounded Sub-Run Reconciliation

BLAKE3 (`blake3` 1.8+) is used with cryptographically domain-separated
constructions (`blake3::derive_key`):

1. **Domain-Separated BLAKE3 Radix-16 Merkle Search Tree (`MerkleMap`):**
   - Used for dynamic key-value maps (`catalog`, `runs`, `views`) where
     mid-map insertion would shift byte offsets in a linear chunk tree.
   - Keys are hashed with BLAKE3 and indexed by nibble prefixes into a
     canonical, insertion-order-independent radix-16 Merkle tree. Two
     replicas holding the same entries always produce the exact same
     32-byte root regardless of edit history, and reconcile $k$ changed
     keys out of $N$ in $O(k \log_{16} N)$ bandwidth.
   - **`Domain::Runs` sub-run logical leaves:** Each `RunView` is
     decomposed into one metadata leaf (`run_meta_key(run_id)`) plus one
     stable logical leaf per transcript item (`run_item_key(run_id, idx)`),
     so editing or appending one item in a long run transfers only that
     item rather than the entire run.
   - **Bounded fetch & BLAKE3-verified byte chunking:** `MerklePut`
     responses are packed strictly within `DEFAULT_MERKLE_PUT_BUDGET`
     (including CBOR envelope overhead); any single oversize leaf is
     streamed as `MerkleChunk` byte ranges reassembled in any order and
     verified against the leaf's BLAKE3 `value_hash` before entering
     staged state.
2. **Unified 5-Domain Root Commitment (`RootDigest`):**
   Combines `crdt_state`, `intents_ack`, `catalog`, `runs`, and `views`
   into a single 32-byte BLAKE3 root hash, tagged on the wire with a
   monotonic host snapshot `generation` so phones pin each reconciliation
   round to an immutable host generation and publish atomically.

### 4. Canonical Binary CBOR (RFC 8949 §4.2.1)

Both `heiko-remote` v4 wire frames and persisted phone replica snapshots
use **deterministic CBOR** (`ciborium` with RFC 8949 §4.2.1 canonical
encoding: shortest integer representation, `-0.0` normalized to `+0.0`,
every map sorted by bytewise-lexicographic encoded key bytes):

- **Self-describing:** Handles `serde_json::Value`, `PluginValue`,
  `Built`, and arbitrary plugin payloads seamlessly (unlike
  non-self-describing codecs such as `postcard`).
- **One canonical representation:** Wire bytes, disk bytes, and BLAKE3
  leaf input bytes are identical, eliminating double-serialization and
  JSON key-order/float drift.

### 5. Offline-First Persistence (Zero SQLite in APK)

To keep `libheiko_phone.so` lean (no SQLite in `heiko-phone`), phone
state is persisted as atomic canonical CBOR files:

- `outbox.cbor`: Immutable phone `ReplicaId`, monotonic `Dot` counter,
  and durable pending Class C intents.
- `remote.cbor`: Pairing credentials (host address, TLS fingerprint,
  device token), rotatable independently of `outbox.cbor`.
- `replica.cbor`: Atomic snapshot storing Class A $\delta$-CRDT state
  (`ClassAState`), Class B cached `runs`/`catalog`, and persisted ADR
  0046 `ViewCache` (`ViewKey -> Built`).
- `blobs/<blake3_hex>`: LRU-bounded content-addressed cache for images
  and verified blobs.

On the desktop host, paired phone identities, token digests, host
`ReplicaId`, and `ExecutedIntents` live in `phones.cbor`, while the
host's Class A CRDT state and monotonic `HlcClock` persist in
`crdt.cbor`.

Offline cold-start loads `replica.cbor` and cached `ViewCache`
immediately so the phone renders runs, transcripts, cards, banners, and
pages in airplane mode, applies Class A edits optimistically, and shows
queued Class C intents with an explicit pending indicator until the host
acknowledges execution.

### 6. Sync Protocol (`heiko-remote` v4)

1. **Handshake:** Phone sends `Hello` with its pairing token,
   `replica_id`, and optional `FeedCursor` (`last`). Host replies
   `Welcome` with its `ExecutedIntents` frontier and feed state.
2. **Class A Reconciliation (`SyncClassA`):** Bidirectional causal
   CRDT merges reconcile `ui_state`, `drafts`, `closed`, `models`,
   `hidden_repos`, and plugin records with `HlcClock` monotonicity.
   - **Causal visibility vs. strong eventual consistency:** Over an
     in-order feed without gaps, or via covering-state reconciliation
     (`HostUpdate::Snapshot` and full-state `PhoneUp::SyncClassA` /
     `HostUpdate::ClassADelta`), every receiver-visible intermediate
     state is causally closed (Almeida–Shoker–Baquero §6.1 Prop. 2).
     Individual single-mutation `HostUpdate::ClassADelta` frames are not
     causally buffered on the receiver: if a transport gap or out-of-order
     delivery applies a later single-op delta before an earlier one, the
     receiver temporarily observes strong eventual consistency (the later
     key without the earlier one) until `RootHeartbeat` triggers
     full-state `SyncClassA` reconciliation and restores causal closure.
3. **Class C Intents:** Phone replays intents from `outbox.cbor` with
   `counter > executed_intents[phone]`; host executes each once and
   persists `ExecutedIntents` in `phones.cbor` before acknowledging.
4. **Class B Live Feed & Merkle Reconciliation:** Live `HostUpdate`
   deltas stream via `FeedCursor`, while periodic 32-byte
   `RootHeartbeat` commitments detect any drift and trigger interactive
   BLAKE3 Merkle anti-entropy (`MerkleProbe`, `MerkleReply`,
   `MerkleFetch`, `MerklePut`) in $O(k \log_{16} N)$ bandwidth.

## Phased Rollout

1. **Phase 1 (`crates/heiko-crdt`):** Pure-Rust, zero-GPUI crate with
   canonical CBOR, `Dot`/`DotContext`/`Hlc`, causal dot stores with
   optimal deltas, `IntentLog`, `TextLeaf` (`LwwText`), dual-mode BLAKE3
   Merkle trees (`MerkleMap` + `blake3::hazmat` `ChunkTree` + `RootTree`),
   stateless `sync` reconciler, and exhaustive Hegel algebraic + stateful
   anti-entropy proofs.
2. **Phase 2 (`heiko-remote` v4):** Binary CBOR framing, durable
   `ReplicaId` + `IntentLog` + host `executed_intents`, un-ignoring all
   4 `network_model.rs` and 2 `phone_model.rs` ADR 0047 tests.
3. **Phase 3 (Class A migration):** Migrate `UiState`, `closed`,
   `models`, `hidden_repos`, and plugin UI records to `heiko-crdt`,
   un-ignoring `offline_model.rs` tests.
4. **Phase 4 (Class B Merkle sync & offline phone cache):** Wire
   `MerkleMap` + `ChunkTree` + persisted `ViewCache` + BLAKE3 `Picture`
   blobs; assert `phone.root_hash() == host.root_hash()` in
   `host_phone_parity_model.rs`.
5. **Phase 5 (Optional):** Plug Eg-walker behind `TextLeaf` for
   concurrent multi-device draft merging.

## Verification

- **Algebraic CRDT laws (Hegel):** Commutativity, associativity,
  idempotence, Enes et al. §III.B minimum-delta soundness/bottom/leastness
  against full peer lattice state ($B \sqcup \Delta_{\min}(A, B) = B \sqcup A$),
  independent observed-remove history-oracle equivalence, `DotContext`
  compaction equivalence, zero-tombstone steady state, and Kulkarni Fig. 5
  `Hlc` happened-before monotonicity across backwards wall-clock jumps.
- **BLAKE3 Merkle proofs (Hegel):** Permutation invariance of
  `MerkleMap` root hashes, bit-for-bit equivalence of `ChunkTree`
  (`blake3::hazmat`) with `blake3::hash(...)`, and $O(k \log N)$
  convergence of interactive reconciliation under arbitrary edits.
- **End-to-end models:** Un-ignore all ADR 0047 acceptance tests in
  `network_model.rs`, `offline_model.rs`, and `phone_model.rs`.

## Proposed amendment for local presentation

The [proposed amendment to ADR 0046](0046-the-phone-draws-what-the-computer-builds.md#proposed-amendment-for-local-presentation)
defines what runs in the restricted local Luau VM, the trusted native
window and the host. This proposal applies the accepted three classes at
that boundary and keeps verified presentation files in a device cache.

| Data                       | Ownership and persistence                                                                                                                                                                                                              |
| -------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Local interaction          | Route, focus, preedit, scroll and other window state belong to the device's native window or the current mount.                                                                                                                        |
| Class A fields             | Devices edit declared shared fields and draft text through the existing CRDT. Stable workflow and field keys survive a change in presentation package.                                                                                 |
| Class B projections        | The host publishes read-only projections and small release descriptors for reconciliation. Authorized private query pages go to the requesting connection and initially live only in memory.                                           |
| Class C operations         | The phone persists the immutable operation, submission frontier and delivery dot together. The host records durable admission and the eventual result in its protected ledger. Outcome lookups are scoped to the authenticated origin. |
| Approved source and assets | The device verifies each immutable release by digest and stores its complete approved files outside `replica.cbor`. Local consent governs activation.                                                                                  |
| Credentials and grants     | Trusted storage owns the pairing and local approval records. The host owns service grants and checks them again at execution.                                                                                                          |

The negotiated Class C delivery acknowledgement confirms durable
admission. The state remains pending until a private receipt establishes
the result. The native adapter persists terminal receipts before
confirming consumption. An applied effect may still need a fresh read to
be reflected in the current layout. Refusal or uncertainty keeps the
submitted draft available for review. For approved offline methods, the
device replays the frozen operation through its original pairing. A new
pairing starts a new authority scope.

The approved source cache has its own verification and activation flow.
Only the versioned descriptor participates in shared release
reconciliation. Pairing establishes the transport relationship. Local
consent is required for presentation installation.
