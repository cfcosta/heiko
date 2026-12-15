//! Causal delta-state CRDTs, BLAKE3 Radix-16 Merkle trees, and canonical
//! binary CBOR sync for offline-first heiko replicas (ADR 0072).
//!
//! Pure Rust, zero UI toolkit, zero SQLite — links cleanly on both desktop hosts
//! and Android arm64 phones.

pub mod canonical;
pub mod dot;
pub mod egwalker;
pub mod merkle;
pub mod store;
pub mod sync;
pub mod types;

pub use canonical::{CanonicalError, Hash, ZERO_HASH};
pub use dot::{Dot, DotContext, Hlc, HlcClock, ReplicaId, WallNanos};
pub use egwalker::{ActiveDraft, DraftSlot, EgText, TextEvent, TextOpKind};
pub use merkle::{
    MerkleMap,
    NibblePrefix,
    NodeSummary,
    RootDigest,
    SummaryVerifyError,
    ValueHashMismatch,
};
pub use minicbor;
pub use store::{Causal, DotFun, DotMap, DotSet, DotStore, JoinSemilattice};
pub use sync::{
    DEFAULT_MERKLE_PUT_BUDGET,
    MerkleChunk,
    MerklePutBatch,
    MerkleVerifyError,
    VerifiedReconciler,
    pack_merkle_puts,
};
pub use types::{AwSet, CausalLwwMap, ExecutedIntents};
