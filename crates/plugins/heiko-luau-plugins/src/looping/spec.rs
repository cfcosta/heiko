//! A test script is a first session and a sequence of explicit operations.
//! Settings and model responses belong to the scenario. Only the turn
//! naming a commit can emit it.

use std::collections::BTreeMap;

use heiko_agent::agent::Run;
use heiko_ai::responses::request::ReasoningEffort;
use serde::Deserialize;
use serde_json::Value;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Script {
    pub prompt: Option<String>,
    pub steer: Steering,
    pub commits: Vec<Commit>,
    pub steps: Vec<Step>,
    pub model: Vec<Value>,
    pub name: Option<String>,
    pub plugins: Vec<Plugin>,
    pub agent: Option<heiko_ui_plugin::agents::Identity>,
    pub clock: Option<u64>,
    pub retry: Option<Retry>,
    pub reasoning: Option<ReasoningEffort>,
    pub settings: Value,
    pub files: Value,
    pub skills: Value,
    pub data: Value,
    pub repository: Value,
    pub tools: BTreeMap<String, Value>,
    pub decide: Option<Value>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Plugin {
    pub name: String,
    #[serde(default)]
    pub settings: Value,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Retry {
    pub max_attempts: u32,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Step {
    Fresh(Input),
    Resume(Input),
    Compact {},
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Input {
    pub prompt: String,
    #[serde(default)]
    pub steer: Steering,
    #[serde(default)]
    pub commits: Vec<Commit>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Commit {
    pub turn: u32,
    pub change: String,
    pub paths: Vec<String>,
}

#[derive(Default, Deserialize)]
#[serde(untagged)]
pub(super) enum Steering {
    #[default]
    None,
    One(String),
    Many(Vec<String>),
}

impl Steering {
    pub fn apply(&self, run: &Run) {
        let texts: &[String] = match self {
            Self::None => &[],
            Self::One(text) => std::slice::from_ref(text),
            Self::Many(texts) => texts,
        };
        for text in texts {
            run.steer(text.as_str());
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_step_needs_one_operation_and_its_own_arguments() {
        for step in [
            json!({"prompt":"a"}),
            json!({"kind":"compact","prompt":"a"}),
            json!({"kind":"resume"}),
            json!({"kind":"fresh","prompt":"a","resume":true}),
            json!({"kind":"resume","prompt":"a","steer":[1]}),
        ] {
            assert!(
                serde_json::from_value::<Step>(step.clone()).is_err(),
                "{step}"
            );
        }
    }
}
