use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::MAX_COMMAND_ARGUMENT_BYTES;

pub const MAX_SERVER_NAMES: usize = 32;
pub const MAX_SERVER_NAME_BYTES: usize = 128;

pub fn valid_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_SERVER_NAME_BYTES
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
        })
}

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
#[serde(rename_all = "snake_case")]
#[cbor(index_only)]
pub enum ArgumentType {
    #[n(0)]
    String,
    #[n(1)]
    Boolean,
    #[n(2)]
    NonemptyString,
    #[n(3)]
    OptionalString,
    #[n(4)]
    OptionalDecimal,
    #[n(5)]
    ServerNames,
}

impl ArgumentType {
    pub(super) fn valid_for_row(self) -> bool {
        matches!(self, Self::String | Self::Boolean)
    }

    fn optional(self) -> bool {
        matches!(self, Self::OptionalString | Self::OptionalDecimal)
    }

    pub(super) fn validate(
        self,
        value: Option<&Value>,
    ) -> Result<usize, &'static str> {
        let Some(value) = value else {
            return if self.optional() {
                Ok(0)
            } else {
                Err("missing argument")
            };
        };
        match self {
            Self::Boolean => {
                value.as_bool().map(|_| 0).ok_or("expected a boolean")
            }
            Self::String | Self::NonemptyString | Self::OptionalString => {
                let text = value.as_str().ok_or("expected a UTF-8 string")?;
                if text.len() > MAX_COMMAND_ARGUMENT_BYTES {
                    return Err("string exceeds the argument byte limit");
                }
                if self == Self::NonemptyString && text.trim().is_empty() {
                    return Err("expected a nonempty string");
                }
                Ok(text.len())
            }
            Self::OptionalDecimal => {
                let text =
                    value.as_str().ok_or("expected an exact decimal string")?;
                if text.len() > 20
                    || text.is_empty()
                    || (text.len() > 1 && text.starts_with('0'))
                    || !text.bytes().all(|byte| byte.is_ascii_digit())
                    || text.parse::<u64>().is_err()
                {
                    return Err("expected an unsigned 64-bit decimal string");
                }
                Ok(text.len())
            }
            Self::ServerNames => server_names(value),
        }
    }
}

fn server_names(value: &Value) -> Result<usize, &'static str> {
    let names = value.as_array().ok_or("expected a server name list")?;
    if names.len() > MAX_SERVER_NAMES {
        return Err("too many server names");
    }
    let mut unique = BTreeSet::new();
    let mut bytes = 0;
    for name in names {
        let name = name.as_str().ok_or("server name must be a string")?;
        if !valid_server_name(name) {
            return Err("invalid server name");
        }
        if !unique.insert(name) {
            return Err("repeated server name");
        }
        bytes += name.len();
    }
    Ok(bytes)
}
