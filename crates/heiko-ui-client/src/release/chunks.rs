//! Bounded release reads carried by the negotiated private reply channel.

use std::{num::NonZeroU64, ops::Range};

use serde::{Deserialize, Serialize};

use super::{Notice, Release};
use crate::{PackageId, bundle::MAX_BUNDLE_BYTES};

/// Leaves room for metadata and CBOR framing within the private reply limit.
pub const MAX_CHUNK_BYTES: u32 = 64 * 1024;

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
#[serde(deny_unknown_fields)]
pub struct ChunkRequest {
    #[n(0)]
    pub generation: NonZeroU64,
    #[n(1)]
    pub package: PackageId,
    #[n(2)]
    pub digest: String,
    #[n(3)]
    pub offset: u64,
    #[n(4)]
    pub length: u32,
}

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
#[serde(deny_unknown_fields)]
pub struct Chunk {
    #[n(0)]
    pub total: u64,
    #[n(1)]
    pub offset: u64,
    #[serde(with = "crate::remote::serde_bstr")]
    #[cbor(n(2), with = "minicbor::bytes")]
    pub bytes: Vec<u8>,
}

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
#[serde(deny_unknown_fields)]
pub struct ChunkReply {
    #[n(0)]
    pub request: ChunkRequest,
    #[n(1)]
    pub answer: ChunkAnswer,
}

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
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChunkAnswer {
    #[n(0)]
    Ready {
        #[n(0)]
        chunk: Chunk,
    },
    #[n(1)]
    Invalid,
    #[n(2)]
    Unavailable,
    #[n(3)]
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
