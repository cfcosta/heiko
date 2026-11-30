//! Dual-mode BLAKE3 Merkle trees (ADR 0072):
//!
//! 1. **Native BLAKE3 binary Merkle trees (`blake3::hazmat`):**
//!    - [`BlobTree`]: Exact BLAKE3 left-balanced binary tree over 1 KiB
//!      chunks whose root equals `*blake3::hash(bytes).as_bytes()` bit for
//!      bit, supporting $O(\log N)$ chunk updates and range-verified sync.
//!    - [`SequenceTree`]: Left-balanced binary Merkle tree over arbitrary
//!      variable-length items (such as `RunView.items`), combining child
//!      `ChainingValue`s via `blake3::hazmat::merge_subtrees_{non_root,root}`
//!      with $O(\log N)$ append/update and binary range diffing.
//! 2. **Domain-separated BLAKE3 Radix-16 Merkle Search Tree ([`MerkleMap`]):**
//!    - Canonical, insertion-order-independent prefix trie keyed by
//!      `blake3(key)` for dynamic maps (`runs`, `catalog`, `ui_state`,
//!      `views`), reconciling $k$ changed entries out of $N$ in
//!      $O(k \log_{16} N)$ round-trip work.
//! 3. **Unified 5-domain commitment ([`RootDigest`]).**

use std::collections::BTreeMap;

use blake3::hazmat::{
    ChainingValue,
    HasherExt as _,
    Mode,
    merge_subtrees_non_root,
    merge_subtrees_root,
};
use serde::{Deserialize, Serialize};

use crate::canonical::{
    DOMAIN_ITEM,
    DOMAIN_KEY,
    DOMAIN_LEAF,
    DOMAIN_NODE,
    DOMAIN_ROOT,
    DOMAIN_SEQ_PARENT,
    Hash,
    ZERO_HASH,
    hash_domain,
};

/// Largest power of two strictly less than `n` (for `n >= 2`).
/// Matches BLAKE3's left-balanced binary Merkle tree split rule.
#[inline]
const fn split_point(n: usize) -> usize {
    debug_assert!(n >= 2);
    1usize << (usize::BITS - 1 - (n - 1).leading_zeros())
}

// ---------------------------------------------------------------------------
// Mode 1A: Exact BLAKE3 binary Merkle tree over 1 KiB chunks (`BlobTree`)
// ---------------------------------------------------------------------------

/// Exact BLAKE3 left-balanced binary Merkle tree over 1 KiB chunks.
///
/// For any byte slice `data`, `BlobTree::from_bytes(data).root()` is
/// guaranteed bit-for-bit equal to `*blake3::hash(data).as_bytes()`, while
/// exposing intermediate chunk `ChainingValue`s for out-of-order verified
/// streaming and resumable blob sync.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BlobTree {
    chunks: Vec<Vec<u8>>,
    /// Cached non-root `ChainingValue` for each chunk (used when `len >= 2`).
    cvs: Vec<ChainingValue>,
}

impl BlobTree {
    /// Builds a `BlobTree` from raw bytes, slicing into `blake3::CHUNK_LEN`
    /// (1 KiB) chunks.
    pub fn from_bytes(bytes: &[u8]) -> Self {
        if bytes.is_empty() {
            return Self::default();
        }
        let mut chunks = Vec::with_capacity(bytes.len().div_ceil(blake3::CHUNK_LEN));
        let mut cvs = Vec::with_capacity(chunks.capacity());
        for (idx, slice) in bytes.chunks(blake3::CHUNK_LEN).enumerate() {
            chunks.push(slice.to_vec());
            cvs.push(Self::chunk_cv(idx, slice));
        }
        Self { chunks, cvs }
    }

    pub fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    pub fn chunk(&self, index: usize) -> Option<&[u8]> {
        self.chunks.get(index).map(Vec::as_slice)
    }

    /// Returns the exact BLAKE3 root hash of the concatenated bytes.
    pub fn root(&self) -> Hash {
        match self.chunks.len() {
            0 => *blake3::hash(&[]).as_bytes(),
            1 => *blake3::hash(&self.chunks[0]).as_bytes(),
            _ => self.subtree_root(0, self.chunks.len()),
        }
    }

    /// Returns the BLAKE3 subtree chaining value covering chunk range
    /// `start..end` (valid when `start < end <= chunk_count()` and
    /// `end - start < chunk_count()` or used as an internal comparison).
    pub fn range_cv(&self, start: usize, end: usize) -> Hash {
        assert!(start < end && end <= self.chunks.len());
        if start == 0 && end == self.chunks.len() {
            return self.root();
        }
        self.subtree_non_root(start, end)
    }

    /// Updates a single chunk at `index` in place (only the last chunk may be
    /// shorter than `blake3::CHUNK_LEN`).
    pub fn set_chunk(&mut self, index: usize, bytes: Vec<u8>) {
        assert!(index < self.chunks.len(), "chunk index out of bounds");
        if index + 1 < self.chunks.len() {
            assert_eq!(
                bytes.len(),
                blake3::CHUNK_LEN,
                "non-final BLAKE3 chunk must be exactly 1024 bytes"
            );
        } else {
            assert!(
                bytes.len() <= blake3::CHUNK_LEN,
                "chunk exceeds 1024 bytes"
            );
        }
        self.cvs[index] = Self::chunk_cv(index, &bytes);
        self.chunks[index] = bytes;
    }

    /// Verifies that `bytes` at chunk `index` matches the expected `cv`.
    pub fn verify_chunk(index: usize, bytes: &[u8], expected_cv: &Hash) -> bool {
        &Self::chunk_cv(index, bytes) == expected_cv
    }

    /// Reassembles the original byte stream.
    pub fn to_bytes(&self) -> Vec<u8> {
        let total: usize = self.chunks.iter().map(Vec::len).sum();
        let mut out = Vec::with_capacity(total);
        for chunk in &self.chunks {
            out.extend_from_slice(chunk);
        }
        out
    }

    fn chunk_cv(index: usize, bytes: &[u8]) -> ChainingValue {
        let mut hasher = blake3::Hasher::new();
        hasher.set_input_offset((index * blake3::CHUNK_LEN) as u64);
        hasher.update(bytes);
        hasher.finalize_non_root()
    }

    fn subtree_non_root(&self, start: usize, end: usize) -> ChainingValue {
        let len = end - start;
        if len == 1 {
            return self.cvs[start];
        }
        let mid = start + split_point(len);
        let left = self.subtree_non_root(start, mid);
        let right = self.subtree_non_root(mid, end);
        merge_subtrees_non_root(&left, &right, Mode::Hash)
    }

    fn subtree_root(&self, start: usize, end: usize) -> Hash {
        let len = end - start;
        debug_assert!(len >= 2);
        let mid = start + split_point(len);
        let left = self.subtree_non_root(start, mid);
        let right = self.subtree_non_root(mid, end);
        *merge_subtrees_root(&left, &right, Mode::Hash).as_bytes()
    }
}

// ---------------------------------------------------------------------------
// Mode 1B: Append-mostly variable-length item tree (`SequenceTree`)
// ---------------------------------------------------------------------------

/// Range descriptor for binary-tree sequence reconciliation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeqRange {
    pub start: usize,
    pub end: usize,
}

/// Summary of one `SequenceTree` range returned during Merkle diffing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SeqSummary {
    Empty,
    Leaf {
        index: usize,
        hash: Hash,
    },
    Split {
        range: SeqRange,
        hash: Hash,
        left: (SeqRange, Hash),
        right: (SeqRange, Hash),
    },
}

/// Left-balanced BLAKE3 binary Merkle tree over arbitrary variable-length
/// indexed items (e.g., `RunView.items`).
///
/// Uses `blake3::hazmat::merge_subtrees_{non_root,root}` with
/// `Mode::KeyedHash(&DOMAIN_SEQ_PARENT)` so internal subtree merges run
/// directly on BLAKE3's single-compression-function parent combiner.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SequenceTree {
    items: Vec<Vec<u8>>,
    leaf_cvs: Vec<ChainingValue>,
}

impl SequenceTree {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, index: usize) -> Option<&[u8]> {
        self.items.get(index).map(Vec::as_slice)
    }

    /// Appends one canonical item blob at index `self.len()`.
    pub fn push(&mut self, item: Vec<u8>) -> usize {
        let index = self.items.len();
        self.leaf_cvs.push(Self::leaf_cv(index, &item));
        self.items.push(item);
        index
    }

    /// Replaces the item at `index` (e.g. a `ToolCard` completing or a
    /// `FoldEffect` marking a card).
    pub fn set(&mut self, index: usize, item: Vec<u8>) {
        if index == self.items.len() {
            self.push(item);
            return;
        }
        assert!(index < self.items.len(), "sequence index out of bounds");
        self.leaf_cvs[index] = Self::leaf_cv(index, &item);
        self.items[index] = item;
    }

    /// Truncates the sequence to `new_len` items.
    pub fn truncate(&mut self, new_len: usize) {
        self.items.truncate(new_len);
        self.leaf_cvs.truncate(new_len);
    }

    /// Returns the 32-byte BLAKE3 Merkle root of the entire sequence.
    pub fn root(&self) -> Hash {
        match self.leaf_cvs.len() {
            0 => ZERO_HASH,
            1 => {
                // Single-leaf root finalized under DOMAIN_SEQ_PARENT so single-
                // and multi-item trees stay domain-separated.
                *merge_subtrees_root(
                    &self.leaf_cvs[0],
                    &ZERO_HASH,
                    Mode::KeyedHash(&DOMAIN_SEQ_PARENT),
                )
                .as_bytes()
            }
            n => self.subtree_root(0, n),
        }
    }

    /// Returns the summary for `range`, clamped to `0..self.len()`.
    pub fn summarize(&self, range: SeqRange) -> SeqSummary {
        let end = range.end.min(self.leaf_cvs.len());
        if range.start >= end {
            return SeqSummary::Empty;
        }
        let len = end - range.start;
        if len == 1 {
            return SeqSummary::Leaf {
                index: range.start,
                hash: self.leaf_cvs[range.start],
            };
        }
        let mid = range.start + split_point(len);
        let left_range = SeqRange {
            start: range.start,
            end: mid,
        };
        let right_range = SeqRange { start: mid, end };
        let left_cv = self.subtree_non_root(left_range.start, left_range.end);
        let right_cv =
            self.subtree_non_root(right_range.start, right_range.end);
        let hash = if range.start == 0 && end == self.leaf_cvs.len() {
            *merge_subtrees_root(
                &left_cv,
                &right_cv,
                Mode::KeyedHash(&DOMAIN_SEQ_PARENT),
            )
            .as_bytes()
        } else {
            merge_subtrees_non_root(
                &left_cv,
                &right_cv,
                Mode::KeyedHash(&DOMAIN_SEQ_PARENT),
            )
        };
        SeqSummary::Split {
            range: SeqRange {
                start: range.start,
                end,
            },
            hash,
            left: (left_range, left_cv),
            right: (right_range, right_cv),
        }
    }

    /// Returns the subtree hash for `start..end` (internal non-root CV unless
    /// covering the whole tree).
    pub fn range_hash(&self, range: SeqRange) -> Hash {
        if range.start >= range.end || range.end > self.leaf_cvs.len() {
            return ZERO_HASH;
        }
        if range.start == 0 && range.end == self.leaf_cvs.len() {
            return self.root();
        }
        self.subtree_non_root(range.start, range.end)
    }

    /// Returns the non-root subtree chaining value for `start..end`, matching
    /// the child hashes emitted inside [`SeqSummary::Split`].
    pub fn non_root_hash(&self, range: SeqRange) -> Hash {
        if range.start >= range.end || range.end > self.leaf_cvs.len() {
            return ZERO_HASH;
        }
        self.subtree_non_root(range.start, range.end)
    }

    fn leaf_cv(index: usize, item: &[u8]) -> ChainingValue {
        let mut hasher = blake3::Hasher::new_keyed(&DOMAIN_ITEM);
        hasher.update(&(index as u64).to_be_bytes());
        hasher.update(&(item.len() as u64).to_be_bytes());
        hasher.update(item);
        *hasher.finalize().as_bytes()
    }

    fn subtree_non_root(&self, start: usize, end: usize) -> ChainingValue {
        let len = end - start;
        if len == 1 {
            return self.leaf_cvs[start];
        }
        let mid = start + split_point(len);
        let left = self.subtree_non_root(start, mid);
        let right = self.subtree_non_root(mid, end);
        merge_subtrees_non_root(
            &left,
            &right,
            Mode::KeyedHash(&DOMAIN_SEQ_PARENT),
        )
    }

    fn subtree_root(&self, start: usize, end: usize) -> Hash {
        let len = end - start;
        let mid = start + split_point(len);
        let left = self.subtree_non_root(start, mid);
        let right = self.subtree_non_root(mid, end);
        *merge_subtrees_root(
            &left,
            &right,
            Mode::KeyedHash(&DOMAIN_SEQ_PARENT),
        )
        .as_bytes()
    }
}

// ---------------------------------------------------------------------------
// Mode 2: Deterministic BLAKE3 Radix-16 Merkle Search Tree (`MerkleMap`)
// ---------------------------------------------------------------------------

/// A sequence of 4-bit nibbles (`0..16`) identifying a node inside a
/// [`MerkleMap`]. Max length is 64 (32-byte BLAKE3 key hash).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
pub struct NibblePrefix(pub Vec<u8>);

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
fn nibble_at(hash: &Hash, depth: usize) -> u8 {
    let byte = hash[depth / 2];
    if depth.is_multiple_of(2) {
        byte >> 4
    } else {
        byte & 0x0f
    }
}

/// Summary of a [`MerkleMap`] node at a queried [`NibblePrefix`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeSummary {
    Empty,
    Leaf {
        path: Hash,
        key: Vec<u8>,
        value_hash: Hash,
        node_hash: Hash,
    },
    Branch {
        node_hash: Hash,
        /// Non-empty `(nibble, child_hash)` pairs sorted by nibble `0..16`.
        children: Vec<(u8, Hash)>,
    },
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
                    children[old_n].insert(depth + 1, old_path, old_key, old_vh);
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
        let mut node = self;
        for &nibble in prefix {
            match node {
                Self::Branch { children, .. } => {
                    node = &children[nibble as usize];
                }
                Self::Leaf { path, .. } => {
                    // Check whether this compressed leaf still matches the
                    // remaining prefix nibbles.
                    let matches = prefix.iter().enumerate().all(|(d, &n)| {
                        nibble_at(path, d) == n
                    });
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

    /// Inserts or updates `key` with canonical `value_bytes` and its
    /// precomputed or derived `value_hash`.
    pub fn insert_hashed(
        &mut self,
        key: Vec<u8>,
        value_hash: Hash,
        value_bytes: Vec<u8>,
    ) {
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
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
pub struct RootDigest {
    pub crdt_state: Hash,
    pub intents_ack: Hash,
    pub catalog: Hash,
    pub runs: Hash,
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
