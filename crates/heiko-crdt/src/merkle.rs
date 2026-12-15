//! Domain-separated BLAKE3 Radix-16 Merkle Search Tree ([`MerkleMap`]) and
//! unified 5-domain commitment ([`RootDigest`]) (ADR 0072).
//!
//! [`MerkleMap`] is a canonical, insertion-order-independent prefix trie keyed
//! by `blake3(key)` for dynamic maps (`runs`, `catalog`, `views`), reconciling
//! $k$ changed entries out of $N$ in $O(k \log_{16} N)$ round-trip work.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::canonical::{
    DOMAIN_KEY,
    DOMAIN_LEAF,
    DOMAIN_NODE,
    DOMAIN_ROOT,
    Hash,
    ZERO_HASH,
    hash_domain,
};

// ---------------------------------------------------------------------------
// Deterministic BLAKE3 Radix-16 Merkle Search Tree (`MerkleMap`)
// ---------------------------------------------------------------------------

/// A sequence of 4-bit nibbles (`0..16`) identifying a node inside a
/// [`MerkleMap`]. Max length is 64 (32-byte BLAKE3 key hash).
#[derive(
    Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize,
)]
pub struct NibblePrefix(pub Vec<u8>);

impl<'de> Deserialize<'de> for NibblePrefix {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Self, D::Error> {
        let bytes = Vec::<u8>::deserialize(deserializer)?;
        if bytes.len() > 64 {
            return Err(serde::de::Error::custom(
                "nibble prefix exceeds 64 nibbles",
            ));
        }
        if bytes.iter().any(|&n| n >= 16) {
            return Err(serde::de::Error::custom(
                "nibble prefix contains value >= 16",
            ));
        }
        Ok(Self(bytes))
    }
}

impl<C> minicbor::Encode<C> for NibblePrefix {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(&self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for NibblePrefix {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let bytes = d.bytes()?;
        if bytes.len() > 64 {
            return Err(minicbor::decode::Error::message(
                "nibble prefix exceeds 64 nibbles",
            ));
        }
        if bytes.iter().any(|&n| n >= 16) {
            return Err(minicbor::decode::Error::message(
                "nibble prefix contains value >= 16",
            ));
        }
        Ok(Self(bytes.to_vec()))
    }
}

impl NibblePrefix {
    pub fn root() -> Self {
        Self(Vec::new())
    }

    pub fn push(&self, nibble: u8) -> Self {
        debug_assert!(nibble < 16);
        let mut next = self.0.clone();
        next.push(nibble);
        Self(next)
    }

    pub fn depth(&self) -> usize {
        self.0.len()
    }
}

#[inline]
pub(crate) fn nibble_at(hash: &Hash, depth: usize) -> u8 {
    let byte = hash[depth / 2];
    if depth.is_multiple_of(2) {
        byte >> 4
    } else {
        byte & 0x0f
    }
}

/// Error returned when a supplied value digest does not match the BLAKE3 hash
/// of the supplied value bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("value bytes digest does not match supplied value hash")]
pub struct ValueHashMismatch;

/// Errors returned when verifying a [`NodeSummary`] against a prefix and
/// expected commitment hash.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SummaryVerifyError {
    #[error("prefix depth {depth} exceeds maximum 64 nibbles")]
    PrefixTooDeep { depth: usize },
    #[error("prefix contains out-of-range nibble {nibble}")]
    InvalidPrefixNibble { nibble: u8 },
    #[error("empty summary cannot match non-zero expected hash")]
    UnexpectedEmpty,
    #[error("leaf path does not match BLAKE3 key hash")]
    InvalidLeafPath,
    #[error("leaf path does not belong under queried prefix")]
    LeafPrefixMismatch,
    #[error("recomputed node hash does not match summary node_hash")]
    InternalHashMismatch,
    #[error("summary hash does not match expected parent/root hash")]
    ExpectedHashMismatch,
    #[error("branch summary at max depth 64 is illegal")]
    BranchAtMaxDepth,
    #[error("branch summary must contain at least one child")]
    EmptyBranch,
    #[error("branch child nibble {nibble} is out of range 0..16")]
    InvalidChildNibble { nibble: u8 },
    #[error("branch children are not strictly ordered by distinct nibble")]
    UnsortedOrDuplicateChild,
    #[error("branch child nibble {nibble} carries zero hash")]
    ZeroChildHash { nibble: u8 },
}

/// Computes the canonical 32-byte key path hash used by [`MerkleMap`].
pub fn hash_key_path(key: &[u8]) -> Hash {
    hash_domain(&DOMAIN_KEY, key)
}

/// Computes the canonical leaf node commitment hash.
pub fn hash_leaf_node(path: &Hash, key: &[u8], value_hash: &Hash) -> Hash {
    TrieNode::hash_leaf(path, key, value_hash)
}

/// Computes the canonical branch node commitment hash from sorted non-empty
/// `(nibble, child_hash)` pairs at `depth`.
pub fn hash_branch_node(depth: usize, children: &[(u8, Hash)]) -> Hash {
    let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_NODE);
    hasher.update(&(depth as u16).to_be_bytes());
    for &(nibble, child_hash) in children {
        hasher.update(&[nibble]);
        hasher.update(&child_hash);
    }
    *hasher.finalize().as_bytes()
}

/// Summary of a [`MerkleMap`] node at a queried [`NibblePrefix`].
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
pub enum NodeSummary {
    #[n(0)]
    Empty,
    #[n(1)]
    Leaf {
        #[cbor(n(0), with = "minicbor::bytes")]
        path: Hash,
        #[cbor(n(1), with = "minicbor::bytes")]
        key: Vec<u8>,
        #[cbor(n(2), with = "minicbor::bytes")]
        value_hash: Hash,
        #[cbor(n(3), with = "minicbor::bytes")]
        node_hash: Hash,
    },
    #[n(2)]
    Branch {
        #[cbor(n(0), with = "minicbor::bytes")]
        node_hash: Hash,
        /// Non-empty `(nibble, child_hash)` pairs sorted by nibble `0..16`.
        #[cbor(n(1), with = "crate::canonical::cbor::nibble_hashes")]
        children: Vec<(u8, Hash)>,
    },
}

impl NodeSummary {
    /// Verifies that this summary is structurally well-formed for `prefix`,
    /// that its internal `node_hash` matches the canonical BLAKE3 hash of its
    /// fields, and that it matches `expected_hash` committed by the root or a
    /// previously verified parent branch.
    pub fn verify(
        &self,
        prefix: &NibblePrefix,
        expected_hash: Hash,
    ) -> Result<(), SummaryVerifyError> {
        if prefix.0.len() > 64 {
            return Err(SummaryVerifyError::PrefixTooDeep {
                depth: prefix.0.len(),
            });
        }
        for &n in &prefix.0 {
            if n >= 16 {
                return Err(SummaryVerifyError::InvalidPrefixNibble {
                    nibble: n,
                });
            }
        }
        match self {
            Self::Empty => {
                if expected_hash != ZERO_HASH {
                    return Err(SummaryVerifyError::UnexpectedEmpty);
                }
                Ok(())
            }
            Self::Leaf {
                path,
                key,
                value_hash,
                node_hash,
            } => {
                if *path != hash_key_path(key) {
                    return Err(SummaryVerifyError::InvalidLeafPath);
                }
                let matches_prefix = prefix
                    .0
                    .iter()
                    .enumerate()
                    .all(|(d, &n)| nibble_at(path, d) == n);
                if !matches_prefix {
                    return Err(SummaryVerifyError::LeafPrefixMismatch);
                }
                let recomputed = hash_leaf_node(path, key, value_hash);
                if recomputed != *node_hash {
                    return Err(SummaryVerifyError::InternalHashMismatch);
                }
                if *node_hash != expected_hash {
                    return Err(SummaryVerifyError::ExpectedHashMismatch);
                }
                Ok(())
            }
            Self::Branch {
                node_hash,
                children,
            } => {
                if prefix.0.len() >= 64 {
                    return Err(SummaryVerifyError::BranchAtMaxDepth);
                }
                if children.is_empty() {
                    return Err(SummaryVerifyError::EmptyBranch);
                }
                let mut prev: Option<u8> = None;
                for &(nibble, child_hash) in children {
                    if nibble >= 16 {
                        return Err(SummaryVerifyError::InvalidChildNibble {
                            nibble,
                        });
                    }
                    if prev.is_some_and(|p| nibble <= p) {
                        return Err(
                            SummaryVerifyError::UnsortedOrDuplicateChild,
                        );
                    }
                    if child_hash == ZERO_HASH {
                        return Err(SummaryVerifyError::ZeroChildHash {
                            nibble,
                        });
                    }
                    prev = Some(nibble);
                }
                let recomputed = hash_branch_node(prefix.0.len(), children);
                if recomputed != *node_hash {
                    return Err(SummaryVerifyError::InternalHashMismatch);
                }
                if *node_hash != expected_hash {
                    return Err(SummaryVerifyError::ExpectedHashMismatch);
                }
                Ok(())
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum TrieNode {
    #[default]
    Empty,
    Leaf {
        path: Hash,
        key: Vec<u8>,
        value_hash: Hash,
        node_hash: Hash,
    },
    Branch {
        node_hash: Hash,
        children: Box<[TrieNode; 16]>,
    },
}

impl TrieNode {
    fn hash(&self) -> Hash {
        match self {
            Self::Empty => ZERO_HASH,
            Self::Leaf { node_hash, .. } | Self::Branch { node_hash, .. } => {
                *node_hash
            }
        }
    }

    fn leaf(path: Hash, key: Vec<u8>, value_hash: Hash) -> Self {
        let node_hash = Self::hash_leaf(&path, &key, &value_hash);
        Self::Leaf {
            path,
            key,
            value_hash,
            node_hash,
        }
    }

    fn hash_leaf(path: &Hash, key: &[u8], value_hash: &Hash) -> Hash {
        let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_LEAF);
        hasher.update(path);
        hasher.update(&(key.len() as u64).to_be_bytes());
        hasher.update(key);
        hasher.update(value_hash);
        *hasher.finalize().as_bytes()
    }

    fn hash_branch(depth: usize, children: &[TrieNode; 16]) -> Hash {
        let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_NODE);
        hasher.update(&(depth as u16).to_be_bytes());
        for (nibble, child) in children.iter().enumerate() {
            if !matches!(child, Self::Empty) {
                hasher.update(&[nibble as u8]);
                hasher.update(&child.hash());
            }
        }
        *hasher.finalize().as_bytes()
    }

    fn insert(
        &mut self,
        depth: usize,
        path: Hash,
        key: Vec<u8>,
        value_hash: Hash,
    ) {
        let existing = std::mem::take(self);
        *self = match existing {
            Self::Empty => Self::leaf(path, key, value_hash),
            Self::Leaf {
                path: old_path,
                key: old_key,
                value_hash: old_vh,
                ..
            } => {
                if old_key == key {
                    Self::leaf(path, key, value_hash)
                } else {
                    assert!(
                        depth < 64,
                        "BLAKE3 256-bit key path collision exceeded 64 nibbles"
                    );
                    let mut children: Box<[TrieNode; 16]> =
                        Box::new(std::array::from_fn(|_| Self::Empty));
                    let old_n = nibble_at(&old_path, depth) as usize;
                    children[old_n].insert(
                        depth + 1,
                        old_path,
                        old_key,
                        old_vh,
                    );
                    let new_n = nibble_at(&path, depth) as usize;
                    children[new_n].insert(depth + 1, path, key, value_hash);
                    let node_hash = Self::hash_branch(depth, &children);
                    Self::Branch {
                        node_hash,
                        children,
                    }
                }
            }
            Self::Branch { mut children, .. } => {
                let n = nibble_at(&path, depth) as usize;
                children[n].insert(depth + 1, path, key, value_hash);
                let node_hash = Self::hash_branch(depth, &children);
                Self::Branch {
                    node_hash,
                    children,
                }
            }
        };
    }

    fn remove(&mut self, depth: usize, path: &Hash, key: &[u8]) -> bool {
        match self {
            Self::Empty => false,
            Self::Leaf { key: existing, .. } => {
                if existing.as_slice() == key {
                    *self = Self::Empty;
                    true
                } else {
                    false
                }
            }
            Self::Branch {
                node_hash,
                children,
            } => {
                let n = nibble_at(path, depth) as usize;
                if !children[n].remove(depth + 1, path, key) {
                    return false;
                }
                // Path compression: if removing left a single leaf (and no
                // other children), collapse the branch back to that leaf so
                // the tree remains 100% history/order-independent!
                let mut non_empty = children
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| !matches!(c, Self::Empty));
                let first = non_empty.next().map(|(i, _)| i);
                let second = non_empty.next();
                match (first, second) {
                    (None, _) => {
                        *self = Self::Empty;
                    }
                    (Some(only), None)
                        if matches!(children[only], Self::Leaf { .. }) =>
                    {
                        *self = std::mem::take(&mut children[only]);
                    }
                    _ => {
                        *node_hash = Self::hash_branch(depth, children);
                    }
                }
                true
            }
        }
    }

    fn get_prefix(&self, prefix: &[u8]) -> &TrieNode {
        if prefix.len() > 64 || prefix.iter().any(|&n| n >= 16) {
            return &EMPTY_NODE;
        }
        let mut node = self;
        for &nibble in prefix {
            match node {
                Self::Branch { children, .. } => {
                    node = &children[nibble as usize];
                }
                Self::Leaf { path, .. } => {
                    // Check whether this compressed leaf still matches the
                    // remaining prefix nibbles.
                    let matches = prefix
                        .iter()
                        .enumerate()
                        .all(|(d, &n)| nibble_at(path, d) == n);
                    return if matches { node } else { &EMPTY_NODE };
                }
                Self::Empty => return &EMPTY_NODE,
            }
        }
        node
    }

    fn collect_keys(&self, out: &mut Vec<Vec<u8>>) {
        match self {
            Self::Empty => {}
            Self::Leaf { key, .. } => out.push(key.clone()),
            Self::Branch { children, .. } => {
                for child in children.iter() {
                    child.collect_keys(out);
                }
            }
        }
    }
}

static EMPTY_NODE: TrieNode = TrieNode::Empty;

/// Deterministic, history-independent BLAKE3 Radix-16 Merkle Search Tree.
///
/// Inserting, updating, and removing keys in **any order** yields the exact
/// same tree structure and 32-byte BLAKE3 [`MerkleMap::root`]. Stores both
/// canonical value bytes and their BLAKE3 value hashes so Merkle diffs can
/// transmit only changed leaves in $O(k \log_{16} N)$ work.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MerkleMap {
    root: TrieNode,
    entries: BTreeMap<Vec<u8>, (Hash, Vec<u8>)>,
}

impl MerkleMap {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns the 32-byte BLAKE3 root hash of the entire map.
    pub fn root(&self) -> Hash {
        self.root.hash()
    }

    /// Inserts or updates `key` with canonical `value_bytes` and its verified
    /// `value_hash`. Private so external callers cannot violate the commitment
    /// invariant that `value_hash == blake3::hash(&value_bytes)`.
    fn insert_hashed(
        &mut self,
        key: Vec<u8>,
        value_hash: Hash,
        value_bytes: Vec<u8>,
    ) {
        debug_assert_eq!(value_hash, *blake3::hash(&value_bytes).as_bytes());
        if let Some((existing_hash, existing_bytes)) = self.entries.get(&key)
            && *existing_hash == value_hash
            && *existing_bytes == value_bytes
        {
            return;
        }
        let path = hash_domain(&DOMAIN_KEY, &key);
        self.root.insert(0, path, key.clone(), value_hash);
        self.entries.insert(key, (value_hash, value_bytes));
    }

    /// Inserts or updates `key` with canonical `value_bytes` after verifying
    /// that `blake3::hash(&value_bytes) == value_hash`.
    ///
    /// Returns [`ValueHashMismatch`] without mutating the map or root if the
    /// supplied digest does not match the bytes.
    pub fn try_insert_hashed(
        &mut self,
        key: Vec<u8>,
        value_hash: Hash,
        value_bytes: Vec<u8>,
    ) -> Result<(), ValueHashMismatch> {
        let actual = *blake3::hash(&value_bytes).as_bytes();
        if actual != value_hash {
            return Err(ValueHashMismatch);
        }
        self.insert_hashed(key, value_hash, value_bytes);
        Ok(())
    }

    /// Inserts or updates `key` with canonical `value_bytes`, computing its
    /// BLAKE3 value hash automatically.
    pub fn insert(&mut self, key: Vec<u8>, value_bytes: Vec<u8>) {
        let value_hash = *blake3::hash(&value_bytes).as_bytes();
        self.insert_hashed(key, value_hash, value_bytes);
    }

    /// Removes `key`, returning whether it was present.
    pub fn remove(&mut self, key: &[u8]) -> bool {
        if self.entries.remove(key).is_none() {
            return false;
        }
        let path = hash_domain(&DOMAIN_KEY, key);
        self.root.remove(0, &path, key)
    }

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.entries.get(key).map(|(_, bytes)| bytes.as_slice())
    }

    pub fn get_hash(&self, key: &[u8]) -> Option<Hash> {
        self.entries.get(key).map(|(h, _)| *h)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &[u8])> {
        self.entries
            .iter()
            .map(|(k, (_, v))| (k.as_slice(), v.as_slice()))
    }

    /// Summarizes the node at `prefix` for interactive Merkle reconciliation.
    pub fn summarize(&self, prefix: &NibblePrefix) -> NodeSummary {
        match self.root.get_prefix(&prefix.0) {
            TrieNode::Empty => NodeSummary::Empty,
            TrieNode::Leaf {
                path,
                key,
                value_hash,
                node_hash,
            } => NodeSummary::Leaf {
                path: *path,
                key: key.clone(),
                value_hash: *value_hash,
                node_hash: *node_hash,
            },
            TrieNode::Branch {
                node_hash,
                children,
            } => {
                let list = children
                    .iter()
                    .enumerate()
                    .filter(|(_, child)| !matches!(child, TrieNode::Empty))
                    .map(|(n, child)| (n as u8, child.hash()))
                    .collect();
                NodeSummary::Branch {
                    node_hash: *node_hash,
                    children: list,
                }
            }
        }
    }

    /// Returns all keys under `prefix` (used when pruning subtrees absent on
    /// the authoritative host).
    pub fn keys_under(&self, prefix: &NibblePrefix) -> Vec<Vec<u8>> {
        let mut keys = Vec::new();
        self.root.get_prefix(&prefix.0).collect_keys(&mut keys);
        keys
    }
}

// ---------------------------------------------------------------------------
// Unified 5-domain commitment (`RootDigest`)
// ---------------------------------------------------------------------------

/// Top-level 5-domain commitment summarizing an entire Heiko replica's state
/// (ADR 0072).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RootDigest {
    #[cbor(n(0), with = "minicbor::bytes")]
    pub crdt_state: Hash,
    #[cbor(n(1), with = "minicbor::bytes")]
    pub intents_ack: Hash,
    #[cbor(n(2), with = "minicbor::bytes")]
    pub catalog: Hash,
    #[cbor(n(3), with = "minicbor::bytes")]
    pub runs: Hash,
    #[cbor(n(4), with = "minicbor::bytes")]
    pub views: Hash,
}

impl RootDigest {
    /// Computes the single 32-byte BLAKE3 commitment over all 5 domains.
    pub fn root_hash(&self) -> Hash {
        let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_ROOT);
        hasher.update(&self.crdt_state);
        hasher.update(&self.intents_ack);
        hasher.update(&self.catalog);
        hasher.update(&self.runs);
        hasher.update(&self.views);
        *hasher.finalize().as_bytes()
    }
}
