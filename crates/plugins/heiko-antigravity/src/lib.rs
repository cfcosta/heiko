//! Runs agents through the Antigravity CLI (`agy --output-format stream-json`).
//!
//! Fills `heiko.provider` with an [`heiko_agent::external::ExternalAgent`]
//! backend so `agy` drives its own agent loop and native tools inside heiko's
//! isolated jj workspaces, while streaming live events, persisted transcripts,
//! conversation resume, live `agy models` discovery, and first-class Spine
//! tool cards into heiko.

pub mod protocol;
#[cfg(feature = "host")]
mod runner;

use heiko_ai::responses::request::ReasoningEffort;
use heiko_cli_agent::{
    step::antigravity_step,
    ui::{CliPlugin, CliUi},
};
use heiko_ui_plugin::{
    CallData,
    provider::{ModelOption, ModelTier},
    step::Step,
};

/// The Antigravity CLI as heiko-cli-agent's shared halves take it: what it
/// shows here, how it is run in `runner`.
pub struct Antigravity;

/// UI plugin for Antigravity CLI: Models panel, optional Setup step, and
/// first-class Spine `points::CARD` steps for its native tools.
pub type AntigravityUi = CliUi<Antigravity>;

/// Host half registered in `crates/heiko`: detects the `agy` binary and
/// fills `heiko.provider`.
#[cfg(feature = "host")]
pub type AntigravityHost = heiko_cli_agent::host::CliHost<Antigravity>;

impl CliPlugin for Antigravity {
    const NAME: &'static str = NAME;
    const LABEL: &'static str = LABEL;
    const BINARY: &'static str = CLI_BINARY;
    const SETUP_STEP: &'static str = "antigravity";
    const SETUP_HEADING: &'static str = "Use Antigravity CLI";
    const SETUP_DETAIL: &'static str =
        "Run agents through your local `agy` CLI and its native tools.";

    fn step(tool: &str, data: &CallData) -> Option<Step> {
        antigravity_step(tool, data)
    }
}

/// Plugin name as registered in heiko.
pub const NAME: &str = "heiko-antigravity";

/// Human-readable provider label.
pub const LABEL: &str = "Antigravity";

/// Default CLI executable name on `PATH`.
pub const CLI_BINARY: &str = "agy";

/// Model ID prefix owned by this provider so IDs never collide with
/// OpenRouter, Google API, or Claude Code models.
pub const MODEL_PREFIX: &str = "agy/";

/// Strips the `agy/` prefix to produce the `--model` argument passed to `agy`.
pub fn cli_model_arg(model_id: &str) -> &str {
    model_id.strip_prefix(MODEL_PREFIX).unwrap_or(model_id)
}

fn default_efforts() -> Vec<ReasoningEffort> {
    vec![
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::Xhigh,
        ReasoningEffort::Max,
    ]
}

fn infer_tier(id: &str) -> ModelTier {
    let lower = id.to_ascii_lowercase();
    if lower.contains("-low")
        || lower.contains("flash")
        || lower.contains("haiku")
    {
        ModelTier::Fast
    } else if lower.contains("opus")
        || lower.contains("orchestrator")
        || lower.contains("-high")
        || lower.contains("-xhigh")
    {
        ModelTier::Deep
    } else {
        ModelTier::Balanced
    }
}

/// Parses stdout from `agy models` (lines of `<id>   <Display Name>`, possibly
/// preceded by carriage-return spinner frames) into [`ModelOption`]s.
pub fn parse_models_output(stdout: &str) -> Vec<ModelOption> {
    let mut models = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for raw_line in stdout.lines() {
        // Take the final segment after any `\r` spinner updates.
        let clean = raw_line.rsplit('\r').next().unwrap_or(raw_line).trim();
        if clean.is_empty()
            || clean.starts_with("Fetching ")
            || clean.starts_with("Available ")
            || clean.starts_with("ID ")
        {
            continue;
        }
        let mut parts = clean.split_whitespace();
        let Some(id) = parts.next() else {
            continue;
        };
        if !id.chars().all(|c| {
            c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'
        }) {
            continue;
        }
        if !seen.insert(id.to_owned()) {
            continue;
        }
        let rest = clean[id.len()..].trim();
        let name = if rest.is_empty() {
            format!("{id} (CLI)")
        } else {
            format!("{rest} (CLI)")
        };
        models.push(ModelOption {
            id: format!("{MODEL_PREFIX}{id}"),
            name: Some(name),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts: default_efforts(),
            speeds: Vec::new(),
            tier: Some(infer_tier(id)),
        });
    }
    models
}

/// Static fallback models offered when `agy` is installed before `agy models`
/// has returned a live list.
pub fn plan_models() -> Vec<ModelOption> {
    let efforts = default_efforts();
    vec![
        ModelOption {
            id: format!("{MODEL_PREFIX}gemini-4-neon-medium"),
            name: Some("Gemini 4 Neon (Medium) (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts: efforts.clone(),
            speeds: Vec::new(),
            tier: Some(ModelTier::Balanced),
        },
        ModelOption {
            id: format!("{MODEL_PREFIX}gemini-4-neon-high"),
            name: Some("Gemini 4 Neon (High) (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts: efforts.clone(),
            speeds: Vec::new(),
            tier: Some(ModelTier::Deep),
        },
        ModelOption {
            id: format!("{MODEL_PREFIX}gemini-4-carbon-low"),
            name: Some("Gemini 4 Carbon (Low) (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts,
            speeds: Vec::new(),
            tier: Some(ModelTier::Fast),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agy_models_output_with_spinner_prefix() {
        let sample = "\r⠋ Fetching available models...\rgemini-4-neon-high             Gemini 4 Neon (High)\n\
gemini-4-neon-medium           Gemini 4 Neon (Medium)\n\
claude-opus-5-5-medium         Claude Opus 5.5 (Medium)\n";
        let models = parse_models_output(sample);
        assert_eq!(models.len(), 3);
        assert_eq!(models[0].id, "agy/gemini-4-neon-high");
        assert_eq!(
            models[0].name.as_deref(),
            Some("Gemini 4 Neon (High) (CLI)")
        );
        assert_eq!(models[0].tier, Some(ModelTier::Deep));
        assert_eq!(models[1].id, "agy/gemini-4-neon-medium");
        assert_eq!(models[1].tier, Some(ModelTier::Balanced));
        assert_eq!(models[2].id, "agy/claude-opus-5-5-medium");
        assert_eq!(models[2].tier, Some(ModelTier::Deep));
    }
}
