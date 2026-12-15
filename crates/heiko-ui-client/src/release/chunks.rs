//! Bounded release reads carried by the negotiated private reply channel.

use std::{num::NonZeroU64, ops::Range};

use serde::{Deserialize, Serialize};

use super::{Notice, Release};
use crate::{PackageId, bundle::MAX_BUNDLE_BYTES};

/// Leaves room for metadata and CBOR framing within the private reply limit.
pub const MAX_CHUNK_BYTES: u32 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkRequest {
    pub generation: NonZeroU64,
    pub package: PackageId,
    pub digest: String,
    pub offset: u64,
    pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chunk {
    pub total: u64,
    pub offset: u64,
    #[serde(with = "crate::remote::serde_bstr")]
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChunkReply {
    pub request: ChunkRequest,
    pub answer: ChunkAnswer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChunkAnswer {
    Ready { chunk: Chunk },
    Invalid,
    Unavailable,
    Denied,
}

impl ChunkRequest {
    pub fn has_identity_shape(&self) -> bool {
        super::identity(self.package.as_str())
            && self.digest.len() == 64
            && self.digest.bytes().all(|byte| {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            })
    }

    /// The total size after checking the current advertisement and range.
    pub fn advertised_size(&self, notice: &Notice) -> Result<u64, ChunkAnswer> {
        let Release::Published { digest, bytes, .. } = &notice.release else {
            return Err(ChunkAnswer::Unavailable);
        };
        if self.generation != notice.generation
            || self.package != notice.package
            || &self.digest != digest
        {
            return Err(ChunkAnswer::Unavailable);
        }
        self.checked_range(*bytes)?;
        Ok(*bytes)
    }

    pub fn checked_range(
        &self,
        total: u64,
    ) -> Result<Range<usize>, ChunkAnswer> {
        if !(1..=MAX_CHUNK_BYTES).contains(&self.length)
            || !(1..=MAX_BUNDLE_BYTES as u64).contains(&total)
        {
            return Err(ChunkAnswer::Invalid);
        }
        let end = self
            .offset
            .checked_add(u64::from(self.length))
            .ok_or(ChunkAnswer::Invalid)?;
        if end > total {
            return Err(ChunkAnswer::Invalid);
        }
        Ok(self.offset as usize..end as usize)
    }

    pub fn matches_chunk(&self, chunk: &Chunk) -> bool {
        chunk.offset == self.offset
            && self
                .checked_range(chunk.total)
                .is_ok_and(|range| range.len() == chunk.bytes.len())
    }
}
