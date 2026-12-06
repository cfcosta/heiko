//! OpenRouter as a provider plugin (ADR 0045): fills the `heiko.provider`
//! slot with OpenRouter's stateless OpenAI-compatible Responses API client
//! using zero-approval OAuth 2.0 PKCE sign-in.

#[cfg(feature = "host")]
mod half;
pub mod ui;

#[cfg(feature = "host")]
use std::path::Path;

#[cfg(feature = "host")]
pub use half::OpenRouterHost;
use heiko_ai::llm::ReasoningEffort;
#[cfg(feature = "host")]
use heiko_ai::openrouter::{AccountId, Store};
use heiko_ui_plugin::provider::{ModelOption, ModelTier};
pub use ui::OpenRouterUi;

pub const NAME: &str = "heiko-openrouter";

/// What runs use, shown in the model picker and Ready screen.
pub const LABEL: &str = "OpenRouter";

/// Curated OpenRouter coding models with semantic tiers.
pub fn plan_models() -> Vec<ModelOption> {
    let reasoning_efforts = vec![
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
    ];
    heiko_ai::openrouter::PLAN_MODELS
        .iter()
        .map(|model| {
            let tier = match model.id {
                "anthropic/claude-opus-4.6" => Some(ModelTier::Deep),
                "anthropic/claude-sonnet-4.6" => Some(ModelTier::Balanced),
                "google/gemini-2.5-flash" => Some(ModelTier::Fast),
                _ => None,
            };
            ModelOption {
                id: model.id.to_owned(),
                name: Some(model.name.to_owned()),
                context: model.context_window,
                reasoning: model.reasoning,
                efforts: if model.reasoning {
                    reasoning_efforts.clone()
                } else {
                    Vec::new()
                },
                provider: NAME.to_owned(),
                provider_label: LABEL.to_owned(),
                tier,
            }
        })
        .collect()
}

/// The active signed-in OpenRouter account kept in `config` (heiko's config
/// directory). Reading never creates the store directory.
#[cfg(feature = "host")]
pub fn plan_account(config: &Path) -> Option<AccountId> {
    let dir = config.join("openrouter");
    if !dir.is_dir() {
        return None;
    }
    let store = Store::at(dir);
    let id = store.active().ok()??;
    let record = store.load_sync(&id).ok()??;
    record.is_signed_in().then_some(id)
}

#[cfg(all(test, feature = "host"))]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use heiko_ai::openrouter::AccountRecord;

    use super::*;

    #[test]
    fn plan_models_assign_tiers_and_provider_metadata() {
        let models = plan_models();
        assert!(!models.is_empty());
        assert!(models.iter().all(|m| m.provider == NAME));
        assert!(models.iter().all(|m| m.provider_label == LABEL));
        assert!(models.iter().any(|m| {
            m.id == "anthropic/claude-opus-4.6"
                && m.tier == Some(ModelTier::Deep)
        }));
        assert!(models.iter().any(|m| {
            m.id == "anthropic/claude-sonnet-4.6"
                && m.tier == Some(ModelTier::Balanced)
        }));
        assert!(models.iter().any(|m| {
            m.id == "google/gemini-2.5-flash" && m.tier == Some(ModelTier::Fast)
        }));
    }

    #[tokio::test]
    async fn plan_account_returns_active_account_without_creating_dir() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();
        assert_eq!(plan_account(config), None);
        assert!(!config.join("openrouter").exists(), "reading makes nothing");

        let store = Store::open_async(config.join("openrouter")).await.unwrap();
        let id = AccountId::from_seed("user-1");
        let record = AccountRecord {
            id: id.clone(),
            label: "heiko-key".into(),
            api_key: "sk-or-v1-secret".into(),
            user_id: Some("user-1".into()),
        };
        store.save(&record).await.unwrap();
        store.set_active(Some(&id)).await.unwrap();
        assert_eq!(plan_account(config), Some(id));

        let blank = AccountRecord {
            id: AccountId::from_seed("blank"),
            label: "blank".into(),
            api_key: "   ".into(),
            user_id: None,
        };
        assert!(!blank.is_signed_in());
    }
}
