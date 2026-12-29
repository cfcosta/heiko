//! Immutable Luau module definitions used by Luau plugin packages.

use std::{collections::BTreeMap, sync::Arc};

use heiko_ui_plugin::luau::{PLUGIN, Root};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const MAX_SOURCE_BYTES: usize = 64 * 1024;
pub const MAX_SIGNATURES_BYTES: usize = 16 * 1024;
pub const MAX_DEPENDENCIES: usize = 32;

/// A definition's content fixes its version. Fields are private so callers
/// cannot change content while retaining the old digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Definition {
    name: String,
    version: String,
    source: String,
    signatures: Value,
    dependencies: BTreeMap<String, String>,
    /// Local diagnostics only. A path is never part of a dependency pin.
    #[serde(skip)]
    location: Option<Arc<str>>,
}

// The same definition may be loaded from different package layouts.
impl PartialEq for Definition {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.version == other.version
            && self.source == other.source
            && self.signatures == other.signatures
            && self.dependencies == other.dependencies
    }
}

impl Definition {
    pub fn new(
        name: String,
        source: String,
        signatures: Value,
        dependencies: BTreeMap<String, String>,
    ) -> Result<Self, String> {
        heiko_ui_plugin::luau::ModuleName::parse(&name)?;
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
            heiko_ui_plugin::luau::ModuleName::parse(name)?;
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
            location: None,
        })
    }

    /// Name authored chunks after the file the person can edit. Installed
    /// plugins and SDK modules keep their content-addressed names.
    pub fn in_package(mut self, root: Root) -> Self {
        self.location = (root != PLUGIN).then(|| {
            if self.name == root.module {
                root.entry.into()
            } else {
                format!("{}{}.luau", root.libs, self.name).into()
            }
        });
        self
    }

    pub(crate) fn chunk_name(&self) -> String {
        match &self.location {
            Some(path) => format!("={path}"),
            None => format!("=module:{}@{}", self.name, self.version),
        }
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

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::agents::authored::{Application, Entry, Program};

    use super::*;

    #[test]
    fn cached_code_reports_its_current_workspace_location() {
        let module = Definition::new(
            "follow-ups".into(),
            "local n = 0\nerror('broken')".into(),
            serde_json::json!({}),
            BTreeMap::new(),
        )
        .unwrap();
        let lua = mlua::Lua::new();
        let bytes =
            crate::compile_module(module.version(), module.source()).unwrap();
        for (layout, name) in [
            (Program::ROOT, "programs/follow-ups.luau".to_owned()),
            (Application::ROOT, "follow-ups.luau".to_owned()),
            (PLUGIN, format!("module:follow-ups@{}", module.version())),
        ] {
            let located = module.clone().in_package(layout);
            located.verify().unwrap();
            assert_eq!(module, located);
            assert_eq!(
                serde_json::to_value(&module).unwrap(),
                serde_json::to_value(&located).unwrap()
            );
            let chunk = crate::vm::load_chunk(
                &lua,
                located.source(),
                Some(&bytes),
                &located.chunk_name(),
                None,
            )
            .unwrap();
            let error = crate::error_text(&chunk.call::<()>(()).unwrap_err());
            assert_eq!(error, format!("{name}:2: broken"));
        }
    }
}
