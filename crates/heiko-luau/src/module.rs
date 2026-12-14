//! Immutable Luau module definitions used by Luau plugin packages.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_SIGNATURES_BYTES: usize = 16 * 1024;
pub const MAX_DEPENDENCIES: usize = 32;

/// A definition's content fixes its version. Fields are private so callers
/// cannot change content while retaining the old digest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Definition {
    name: String,
    version: String,
    source: String,
    signatures: Value,
    dependencies: BTreeMap<String, String>,
}

impl Definition {
    pub fn new(
        name: String,
        source: String,
        signatures: Value,
        dependencies: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        validate_name(&name)?;
        if source.len() > MAX_SOURCE_BYTES {
            return Err("module source exceeds 64 KiB".into());
        }
        let signatures = normalize(signatures);
        if serde_json::to_vec(&signatures)
            .map_err(|error| error.to_string())?
            .len()
            > MAX_SIGNATURES_BYTES
        {
            return Err("module signatures exceed 16 KiB".into());
        }
        if dependencies.len() > MAX_DEPENDENCIES {
            return Err("module has more than 32 dependencies".into());
        }
        for (name, version) in &dependencies {
            validate_name(name)?;
            if !valid_version(version) {
                return Err(format!("invalid dependency version for {name}"));
            }
        }
        let canonical =
            serde_json::to_vec(&(&name, &source, &signatures, &dependencies))
                .map_err(|error| error.to_string())?;
        let version = Sha256::digest(canonical)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        Ok(Self {
            name,
            version,
            source,
            signatures,
            dependencies,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn signatures(&self) -> &Value {
        &self.signatures
    }

    pub fn dependencies(&self) -> &BTreeMap<String, String> {
        &self.dependencies
    }

    pub fn verify(&self) -> Result<(), String> {
        let rebuilt = Self::new(
            self.name.clone(),
            self.source.clone(),
            self.signatures.clone(),
            self.dependencies.clone(),
        )?;
        if rebuilt.version != self.version || !valid_version(&self.version) {
            return Err("module version does not match its content".into());
        }
        Ok(())
    }
}

pub fn validate_name(name: &str) -> Result<(), String> {
    let mut chars = name.chars();
    let valid_start = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    if name.len() > 64
        || !valid_start
        || !chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err("module name must be a 1..64 character identifier".into());
    }
    Ok(())
}

pub fn valid_version(version: &str) -> bool {
    version.len() == 64
        && version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn normalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<_, _> = map
                .into_iter()
                .map(|(key, value)| (key, normalize(value)))
                .collect();
            Value::Object(sorted.into_iter().collect())
        }
        Value::Array(values) => {
            Value::Array(values.into_iter().map(normalize).collect())
        }
        other => other,
    }
}
