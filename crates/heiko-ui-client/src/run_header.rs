//! The version-one public projection of the selected workspace run.

use serde::{Deserialize, Serialize};

use crate::Revision;

pub const SERVICE: &str = "heiko-native.run-header";
pub const QUERY: &str = "selected";
pub const VERSION: std::num::NonZeroU32 = std::num::NonZeroU32::MIN;

macro_rules! statuses {
    ($($name:ident => $text:literal),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Status {
            $(#[serde(rename = $text)] $name),+
        }

        impl Status {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $text),+ }
            }
        }

        pub const LUAU_TYPES: &str = concat!(
            "export type RunHeaderStatus = never", $(" | \"", $text, "\""),+,
            "\nexport type RunHeader = { read project: string, read id: string, read title: string, read status: RunHeaderStatus, read revision: string }\n",
            "export type RunHeaderRead = { read state: \"ready\" | \"stale\", read header: RunHeader } | { read state: \"unavailable\" }\n",
        );
    };
}

statuses!(
    Planning => "planning",
    Running => "running",
    Finished => "finished",
    Interrupted => "interrupted",
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Header {
    pub project: String,
    pub id: String,
    pub title: String,
    pub status: Status,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Read {
    Ready { header: Header },
    Stale { header: Header },
    Unavailable,
}
