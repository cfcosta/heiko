//! An explicit, version-pinned request for named operations.

use std::{collections::BTreeSet, num::NonZeroU32};

use serde::{Deserialize, Deserializer, Serialize, de};

use crate::contract::is_identifier;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceImport {
    pub service: String,
    pub version: NonZeroU32,
    #[serde(default, deserialize_with = "unique_operations")]
    pub queries: BTreeSet<String>,
    #[serde(default, deserialize_with = "unique_operations")]
    pub commands: BTreeSet<String>,
    #[serde(default)]
    pub optional: bool,
}

impl ServiceImport {
    pub fn valid_service_name(&self) -> bool {
        self.service
            .split_once('.')
            .is_some_and(|(owner, service)| {
                is_identifier(owner) && is_identifier(service)
            })
    }
}

fn unique_operations<'de, D: Deserializer<'de>>(
    decoder: D,
) -> Result<BTreeSet<String>, D::Error> {
    let operations = Vec::<String>::deserialize(decoder)?;
    let mut names = BTreeSet::new();
    for operation in operations {
        if !is_identifier(&operation) {
            return Err(de::Error::custom(format!(
                "invalid operation {operation:?}"
            )));
        }
        if !names.insert(operation.clone()) {
            return Err(de::Error::custom(format!(
                "repeated operation {operation:?}"
            )));
        }
    }
    Ok(names)
}

fn bare_identifier(name: &str) -> bool {
    is_identifier(name)
        && !name.contains('-')
        && !matches!(
            name,
            "and"
                | "break"
                | "continue"
                | "do"
                | "else"
                | "elseif"
                | "end"
                | "false"
                | "for"
                | "function"
                | "if"
                | "in"
                | "local"
                | "nil"
                | "not"
                | "or"
                | "repeat"
                | "return"
                | "then"
                | "true"
                | "until"
                | "while"
        )
}

pub fn valid_alias(name: &str) -> bool {
    bare_identifier(name)
        && !matches!(name, "heiko" | "ui" | "services" | "self" | "_G")
}
