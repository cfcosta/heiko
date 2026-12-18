//! Shared value types and macros for UI client surfaces.

use serde::{Deserialize, Serialize};

/// Defines a `Copy` string-backed enum with explicit serde wire names and a
/// `const fn as_str(self) -> &'static str` accessor.
#[allow(unused_macros)]
#[macro_export]
macro_rules! define_str_enum {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $(
                $(#[$vmeta:meta])*
                $variant:ident => $wire:literal
            ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            serde::Serialize,
            serde::Deserialize,
        )]
        $vis enum $name {
            $(
                $(#[$vmeta])*
                #[serde(rename = $wire)]
                $variant,
            )+
        }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire,)+
                }
            }
        }
    };
}

/// File change classification shared across workspace and VCS slices.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ChangeKind {
    Added,
    Modified,
    Removed,
}

/// Public run status projected by navigation and run headers.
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
pub enum RunStatus {
    #[n(0)]
    #[serde(rename = "planning")]
    Planning,
    #[n(1)]
    #[serde(rename = "running")]
    Running,
    #[n(2)]
    #[serde(rename = "finished")]
    Finished,
    #[n(3)]
    #[serde(rename = "interrupted")]
    Interrupted,
}

impl RunStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Planning => "planning",
            Self::Running => "running",
            Self::Finished => "finished",
            Self::Interrupted => "interrupted",
        }
    }
}

pub const RUN_HEADER_VERSION: std::num::NonZeroU32 = std::num::NonZeroU32::MIN;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunHeader {
    pub project: String,
    pub id: String,
    pub title: String,
    pub status: RunStatus,
    pub revision: crate::Revision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RunHeaderRead {
    Ready { header: RunHeader },
    Stale { header: RunHeader },
    Unavailable,
}
