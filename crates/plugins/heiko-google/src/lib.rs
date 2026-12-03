//! The person's Google AI Ultra plan, as a plugin (ADR 0045): it fills the
//! `heiko.provider` slot with the Gemini Interactions per-user-quota client
//! while an active Google AI Ultra sign-in is present.

#[cfg(feature = "host")]
mod half;
pub mod ui;

#[cfg(feature = "host")]
use std::path::Path;

#[cfg(feature = "host")]
pub use half::GoogleHost;
#[cfg(feature = "host")]
use heiko_ai::google::{AccountId, AccountRecord, has_plan_scope};
use heiko_ai::llm::ReasoningEffort;
use heiko_ui_plugin::provider::{ModelOption, ModelTier};
pub use ui::GoogleUi;

pub const NAME: &str = "heiko-google";

/// What runs use, shown in the model picker and Ready screen.
pub const LABEL: &str = "Google AI Ultra";

/// The fixed Google AI Ultra release model catalog with semantic tiers.
pub fn plan_models() -> Vec<ModelOption> {
    let efforts = vec![
        ReasoningEffort::Minimal,
        ReasoningEffort::Low,
        ReasoningEffort::Medium,
        ReasoningEffort::High,
    ];
    heiko_ai::google::PLAN_MODELS
        .iter()
        .map(|model| {
            let tier = match model.id {
                "gemini-4-hydrogen" => Some(ModelTier::Deep),
                "gemini-4-neon" => Some(ModelTier::Balanced),
                _ => Some(ModelTier::Fast),
            };
            ModelOption {
                id: model.id.to_owned(),
                name: Some(model.name.to_owned()),
                context: model.context_window,
                reasoning: model.reasoning,
                efforts: efforts.clone(),
                provider: NAME.to_owned(),
                provider_label: LABEL.to_owned(),
                tier,
            }
        })
        .collect()
}

/// The active Google AI Ultra account kept in `config` (heiko's config
/// directory), when it is signed in with the plan scope. Reading never makes
/// the store directory.
#[cfg(feature = "host")]
pub fn plan_account(config: &Path) -> Option<AccountId> {
    let dir = config.join("google");
    if !dir.is_dir() {
        return None;
    }
    let active_text = std::fs::read_to_string(dir.join("active")).ok()?;
    let id = AccountId::parse(&active_text)?;
    let bytes = std::fs::read(
        dir.join("accounts").join(format!("{}.json", id.as_str())),
    )
    .ok()?;
    let record: AccountRecord = serde_json::from_slice(&bytes).ok()?;
    let tokens = record.tokens.as_ref()?;
    (record.dpop.is_some() && has_plan_scope(&tokens.scope)).then_some(id)
}

#[cfg(all(test, feature = "host"))]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use heiko_ai::google::{DpopBinding, DpopKey, SCOPES, Store, Tokens};

    use super::*;

    #[test]
    fn plan_models_assign_tiers_and_provider_metadata() {
        let models = plan_models();
        assert!(!models.is_empty());
        assert!(models.iter().all(|m| m.provider == NAME));
        assert!(models.iter().all(|m| m.provider_label == LABEL));
        assert!(
            models.iter().any(|m| m.id == "gemini-4-hydrogen"
                && m.tier == Some(ModelTier::Deep))
        );
        assert!(
            models.iter().any(|m| m.id == "gemini-4-neon"
                && m.tier == Some(ModelTier::Balanced))
        );
        assert!(
            models.iter().any(|m| m.id == "gemini-4-carbon"
                && m.tier == Some(ModelTier::Fast))
        );
    }

    #[tokio::test]
    async fn plan_account_returns_active_signed_in_account_without_creating_dir()
     {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();
        assert_eq!(plan_account(config), None);
        assert!(!config.join("google").exists(), "reading makes nothing");

        let store = Store::open_async(config.join("google")).await.unwrap();
        let key = DpopKey::generate().unwrap();
        let record = AccountRecord {
            subject: "sub-1".into(),
            email: Some("me@example.com".into()),
            label: "me@example.com".into(),
            client_id: "cid".into(),
            tokens: Some(Tokens {
                access_token: "at".into(),
                refresh_token: "rt".into(),
                expires_at_ms: i64::MAX,
                refresh_expires_at_ms: None,
                scope: SCOPES.into(),
            }),
            dpop: Some(DpopBinding {
                pkcs8_b64: key.to_pkcs8_b64(),
                nonce: None,
            }),
        };
        let id = record.id();
        store.save_account(&record).await.unwrap();
        store.set_active_async(&id).await.unwrap();
        assert_eq!(plan_account(config), Some(id));
    }
}
