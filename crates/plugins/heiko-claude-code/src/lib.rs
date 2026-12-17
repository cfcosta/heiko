//! Runs agents through the Claude Code CLI (`claude -p --output-format stream-json`).
//!
//! Fills `heiko.provider` with an [`heiko_agent::external::ExternalAgent`]
//! backend so Claude Code drives its own agent loop and native tools inside
//! heiko's isolated jj workspaces, while streaming live events, persisted
//! transcripts, session resume, and first-class Spine tool cards into heiko.

#[cfg(feature = "host")]
mod half;
pub mod protocol;
#[cfg(feature = "host")]
mod runner;
pub mod ui;

#[cfg(feature = "host")]
pub use half::{ClaudeCodeHost, Host};
use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_plugin::provider::{ModelOption, ModelTier};
pub use ui::ClaudeCodeUi;

/// Plugin name as registered in heiko.
pub const NAME: &str = "heiko-claude-code";

/// Human-readable provider label.
pub const LABEL: &str = "Claude Code";

/// Default CLI executable name on `PATH`.
pub const CLI_BINARY: &str = "claude";

/// Model ID prefix owned by this provider so IDs never collide with
/// OpenRouter or Antigravity models.
pub const MODEL_PREFIX: &str = "claude-code/";

/// Strips the `claude-code/` prefix to produce the `--model` argument passed
/// to the `claude` CLI.
pub fn cli_model_arg(model_id: &str) -> &str {
    model_id.strip_prefix(MODEL_PREFIX).unwrap_or(model_id)
}

/// Default Claude Code models offered when the `claude` CLI is available.
pub fn plan_models() -> Vec<ModelOption> {
    let efforts = vec![
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
        ReasoningEffort::Xhigh,
        ReasoningEffort::Max,
    ];
    let fast_efforts = vec![
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
    ];
    vec![
        ModelOption {
            id: format!("{MODEL_PREFIX}sonnet"),
            name: Some("Claude Sonnet (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts: efforts.clone(),
            speeds: Vec::new(),
            tier: Some(ModelTier::Balanced),
        },
        ModelOption {
            id: format!("{MODEL_PREFIX}opus"),
            name: Some("Claude Opus (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts,
            speeds: Vec::new(),
            tier: Some(ModelTier::Deep),
        },
        ModelOption {
            id: format!("{MODEL_PREFIX}haiku"),
            name: Some("Claude Haiku (CLI)".into()),
            provider: NAME.into(),
            provider_label: LABEL.into(),
            context: 200_000,
            reasoning: true,
            efforts: fast_efforts,
            speeds: Vec::new(),
            tier: Some(ModelTier::Fast),
        },
    ]
}
