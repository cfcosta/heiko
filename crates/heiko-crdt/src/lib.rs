//! Causal delta-state CRDTs, dual-mode BLAKE3 Merkle trees, and canonical
//! binary CBOR sync for offline-first heiko replicas (ADR 0072).
//!
//! Pure Rust, zero GPUI, zero SQLite — links cleanly on both desktop hosts
//! and Android arm64 phones.

pub mod canonical;
pub mod dot;
pub mod egwalker;
pub mod merkle;
pub mod store;
pub mod sync;
pub mod types;

pub use canonical::{CanonicalError, Hash, ZERO_HASH};
pub use dot::{Dot, DotContext, Hlc, HlcClock, ReplicaId};
pub use egwalker::{
    ActiveDraft,
    DraftContext,
    DraftSlot,
    EgText,
    TextEvent,
    TextOpKind,
};
pub use merkle::{
    BlobTree,
    MerkleMap,
    NibblePrefix,
    NodeSummary,
    RootDigest,
    SequenceTree,
};
pub use store::{Causal, DotFun, DotMap, DotSet, DotStore, JoinSemilattice};
pub use types::{
    AwSet,
    CausalLwwMap,
    ExecutedIntents,
    IntentEntry,
    IntentLog,
    LwwReg,
    LwwText,
    TextLeaf,
};
