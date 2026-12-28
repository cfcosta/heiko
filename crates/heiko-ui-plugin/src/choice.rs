//! The model settings used by one activation of a session.

use heiko_ai::responses::request::ReasoningEffort;
pub use heiko_ai::responses::request::Speed;
use serde::{Deserialize, Serialize};

/// The reasoning effort a run asks for.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// The model's default, or what a reasoning plugin picks.
    #[n(0)]
    Auto,
    #[n(1)]
    #[serde(untagged)]
    Exact(#[n(0)] ReasoningEffort),
}

impl Default for Effort {
    fn default() -> Self {
        Self::Exact(ReasoningEffort::Medium)
    }
}

impl Effort {
    pub fn label(self) -> &'static str {
        self.reasoning().map_or("auto", ReasoningEffort::as_str)
    }

    pub fn reasoning(self) -> Option<ReasoningEffort> {
        match self {
            Self::Auto => None,
            Self::Exact(effort) => Some(effort),
        }
    }

    pub fn offered(efforts: &[ReasoningEffort]) -> Vec<Self> {
        std::iter::once(Self::Auto)
            .chain(efforts.iter().copied().map(Self::Exact))
            .collect()
    }

    /// The effort named `label`, as [`Self::label`] spells it.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "auto" => Some(Self::Auto),
            _ => ReasoningEffort::parse(label).map(Self::Exact),
        }
    }
}

/// A model, reasoning effort, and generation speed.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct ModelChoice {
    #[n(0)]
    pub model: String,
    #[n(1)]
    pub effort: Effort,
    #[n(2)]
    pub speed: Speed,
}

impl ModelChoice {
    pub fn new(model: impl Into<String>, effort: Effort) -> Self {
        Self {
            model: model.into(),
            effort,
            speed: Speed::Standard,
        }
    }

    pub fn with_speed(mut self, speed: Speed) -> Self {
        self.speed = speed;
        self
    }

    /// The same choice, at auto when the model, which takes `efforts`,
    /// does not take its effort: a switch of model, or a saved default,
    /// can leave one the API would reject.
    pub fn fitted(self, efforts: &[ReasoningEffort]) -> Self {
        if self
            .effort
            .reasoning()
            .is_none_or(|value| efforts.contains(&value))
        {
            self
        } else {
            Self {
                effort: Effort::Auto,
                ..self
            }
        }
    }

    /// `gpt-6.1-sol · auto`.
    pub fn label(&self) -> String {
        format!("{} · {}", self.model, self.effort.label())
    }
}

/// The picker fills in the default model when it knows the provider.
impl Default for ModelChoice {
    fn default() -> Self {
        Self::new(String::new(), Effort::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_effort_including_auto_survives_both_session_encodings() {
        for effort in Effort::offered(&ReasoningEffort::ALL) {
            let choice = ModelChoice::new("m", effort);
            let wire = serde_json::to_value(&choice).unwrap();
            assert_eq!(wire["effort"], effort.label());
            assert_eq!(wire["speed"], "standard");
            assert_eq!(
                serde_json::from_value::<ModelChoice>(wire).unwrap(),
                choice
            );
            let binary = minicbor::to_vec(&choice).unwrap();
            assert_eq!(
                minicbor::decode::<ModelChoice>(&binary).unwrap(),
                choice
            );
        }
        for invalid in [
            r#"{"model":"m","effort":null,"speed":"standard"}"#,
            r#"{"model":"m","speed":"standard"}"#,
            r#"{"model":"m","effort":"low"}"#,
            r#"{"model":"m","effort":"low","speed":"invalid"}"#,
        ] {
            assert!(serde_json::from_str::<ModelChoice>(invalid).is_err());
        }
    }
}
