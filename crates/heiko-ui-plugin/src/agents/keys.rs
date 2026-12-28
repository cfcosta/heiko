//! A write-only port for the host's native key editor.
//! A remote peer or a plugin action cannot construct an edit from JSON.

use super::{AgentId, HostFuture, SecretName};

#[derive(Clone, PartialEq, Eq)]
pub struct KeyValue(String);

impl KeyValue {
    pub const MAX_BYTES: usize = 4096;

    pub fn parse(raw: &str) -> Result<Self, &'static str> {
        let value = raw.trim();
        if value.is_empty()
            || value.len() > Self::MAX_BYTES
            || value.chars().any(char::is_control)
        {
            return Err("Enter 1 to 4096 bytes without control characters.");
        }
        Ok(Self(value.to_owned()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for KeyValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum KeyEdit {
    Add {
        #[serde(skip)]
        value: KeyValue,
    },
    Replace {
        #[serde(skip)]
        value: KeyValue,
    },
    Remove,
}

pub trait KeyWriter: Send + Sync {
    fn edit(
        &self,
        agent: AgentId,
        name: SecretName,
        edit: KeyEdit,
    ) -> HostFuture<'_, anyhow::Result<()>>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_values_are_bounded_and_never_serialized_or_logged() {
        let full = "é".repeat(KeyValue::MAX_BYTES / 2);
        assert_eq!(KeyValue::parse(&full).unwrap().expose(), full);
        for bad in ["", " \t", "bad\nvalue", "x\0y", &format!("{full}!")] {
            assert!(KeyValue::parse(bad).is_err());
        }
        let value = KeyValue::parse(" canary value ").unwrap();
        assert_eq!(value.expose(), "canary value");
        for edit in [
            KeyEdit::Add {
                value: value.clone(),
            },
            KeyEdit::Replace { value },
        ] {
            assert!(!format!("{edit:?}").contains("canary"));
            let metadata = serde_json::to_value(edit).unwrap();
            assert_eq!(metadata.as_object().unwrap().len(), 1);
            assert!(matches!(
                metadata["kind"].as_str(),
                Some("add" | "replace")
            ));
        }
    }
}
