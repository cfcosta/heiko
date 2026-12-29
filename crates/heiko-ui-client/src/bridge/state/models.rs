//! A single override controls either background inference or one plugin.
//! Removing an override restores the default for that target.

use minicbor::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// An identifier offered by a provider or plugin catalog. Keep exact spelling.
#[derive(
    Clone,
    Debug,
    Eq,
    Hash,
    Ord,
    PartialEq,
    PartialOrd,
    Serialize,
    Deserialize,
    Encode,
)]
#[serde(try_from = "String")]
#[cbor(transparent)]
pub struct InferenceId(#[n(0)] String);

impl TryFrom<String> for InferenceId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        if id.trim().is_empty() {
            return Err("Expected a nonempty inference id");
        }
        Ok(Self(id))
    }
}

impl<'b, C> Decode<'b, C> for InferenceId {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        Self::try_from(d.str()?.to_owned())
            .map_err(minicbor::decode::Error::message)
    }
}

impl InferenceId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::borrow::Borrow<str> for InferenceId {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

#[derive(
    Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Encode, Decode,
)]
#[serde(
    tag = "kind",
    content = "plugin",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum InferenceTarget {
    #[n(0)]
    App,
    #[n(1)]
    Plugin(#[n(0)] InferenceId),
}

impl InferenceTarget {
    pub fn plugin(&self) -> Option<&str> {
        match self {
            Self::App => None,
            Self::Plugin(id) => Some(id.as_str()),
        }
    }
}

/// The only choices that need storing. Inheritance is the absence of a
/// local override, both on the app and for a particular plugin.
#[derive(
    Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Encode, Decode,
)]
#[serde(
    tag = "kind",
    content = "model",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum InferenceOverride {
    #[n(0)]
    Off,
    #[n(1)]
    Model(#[n(0)] InferenceId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PickerOption {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub choice: Option<InferenceOverride>,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelSelector {
    pub target: InferenceTarget,
    pub title: String,
    pub current_label: String,
    /// Present only for the expanded selector. The model catalog crosses
    /// the bridge at most once, regardless of the installed plugin count.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Vec<PickerOption>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_cannot_send_a_blank_inference_id() {
        let blank = minicbor::to_vec(" \t").unwrap();
        assert!(minicbor::decode::<InferenceId>(&blank).is_err());
        let target =
            InferenceTarget::Plugin("notes".to_owned().try_into().unwrap());
        let encoded = minicbor::to_vec(&target).unwrap();
        assert_eq!(
            minicbor::decode::<InferenceTarget>(&encoded).unwrap(),
            target
        );
    }
}
