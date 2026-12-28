//! A write-only port for the host's native key editor.
//! A remote peer or a plugin action cannot construct an edit from JSON.

use super::{AgentId, HostFuture, SecretName};
use crate::credentials::KeyValue;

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
