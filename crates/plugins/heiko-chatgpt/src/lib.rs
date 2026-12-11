//! The person's ChatGPT plan, as a plugin (ADR 0045): it fills the
//! `heiko.provider` slot with the plan's client, while the active sign-in
//! has plan usage.

#[cfg(feature = "host")]
mod half;
pub mod plan_usage;
pub mod ui;

#[cfg(feature = "host")]
use std::path::Path;

#[cfg(feature = "host")]
pub use half::{ChatGptHost, Over, not_eligible};
#[cfg(feature = "host")]
use heiko_ai::chatgpt::{AccountId, AccountStatus, PlanUsage, Store};
use heiko_ui_plugin::provider::ModelOption;
pub use ui::ChatGptUi;

pub const NAME: &str = "heiko-chatgpt";

/// What runs use, said in the picker's footer.
pub const LABEL: &str = "ChatGPT plan";

/// The ChatGPT plan's model options, for both the host half and UI/demo
/// callers without the `host` feature.
pub fn plan_models() -> Vec<ModelOption> {
    heiko_ai::model::plan_models()
        .into_iter()
        .map(|model| {
            let tier = match heiko_ai::model::family_version(&model.id)
                .map(|(family, _)| family)
            {
                Some("luna") => {
                    Some(heiko_ui_plugin::provider::ModelTier::Fast)
                }
                Some("astra") => {
                    Some(heiko_ui_plugin::provider::ModelTier::Deep)
                }
                _ => Some(heiko_ui_plugin::provider::ModelTier::Balanced),
            };
            ModelOption {
                id: model.id.clone(),
                name: Some(model.name.clone()),
                context: model.context_window,
                reasoning: model.reasoning,
                efforts: model.efforts.clone(),
                speeds: Vec::new(),
                provider: NAME.to_owned(),
                provider_label: LABEL.to_owned(),
                tier,
            }
        })
        .collect()
}

/// The active ChatGPT account kept in `config` (heiko's config directory),
/// when it is signed in with plan usage. Reading never makes the store.
#[cfg(feature = "host")]
pub fn plan_account(config: &Path) -> Option<AccountId> {
    let dir = config.join("chatgpt");
    let store = dir.is_dir().then(|| Store::at(&dir))?;
    let account = store.active().ok()??;
    let status = store.load(&account).ok()?.status();
    (status == AccountStatus::SignedIn(PlanUsage::Enabled)).then_some(account)
}

/// Async counterpart to [`plan_account`].
#[cfg(feature = "host")]
pub async fn plan_account_async(config: &Path) -> Option<AccountId> {
    let dir = config.join("chatgpt");
    let exists = tokio::fs::metadata(&dir)
        .await
        .is_ok_and(|meta| meta.is_dir());
    if !exists {
        return None;
    }
    let store = Store::at(dir);
    let account = store.active_async().await.ok()??;
    let status = store.load_async(&account).await.ok()?.status();
    (status == AccountStatus::SignedIn(PlanUsage::Enabled)).then_some(account)
}

#[cfg(all(test, feature = "host"))]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use heiko_ai::chatgpt::{ChatGpt, Credentials as Record, HostId};

    use super::*;

    /// A saved sign-in record, as the store keeps it.
    fn record(
        label: &str,
        subject: &str,
        scopes: &[&str],
        tokens: bool,
    ) -> Record {
        Record {
            label: label.into(),
            email: Some(label.into()),
            issuer: "https://auth.openai.com".into(),
            subject: subject.into(),
            client_id: "oaiapp_test".into(),
            ext_agent_host_id: HostId::new_uuid(),
            id_token: None,
            access_token: tokens.then(|| "at".into()),
            refresh_token: tokens.then(|| "rt".into()),
            token_type: None,
            expires_in: None,
            expires_at: Some(u64::MAX),
            earliest_refresh_at: None,
            scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
            saved_at: String::new(),
        }
    }

    const PLAN: &[&str] = &["chatgpt.tokens.use.direct", "openid"];

    #[tokio::test]
    async fn runs_use_only_a_saved_plan_account() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path();
        assert_eq!(plan_account(config), None);
        assert!(!config.join("chatgpt").exists(), "reading makes nothing");
        // A key left from before is never read.
        std::fs::write(dir.path().join("openai-key"), "sk-saved\n").unwrap();
        assert_eq!(plan_account(config), None);

        // A sign-in with plan usage is what runs use.
        let store = ChatGpt::new(Store::open(config.join("chatgpt")).unwrap());
        let plan = record("a@example.com", "sub-a", PLAN, true);
        store.store().save(&plan).await.unwrap();
        store.store().set_active(&plan.id()).await.unwrap();
        assert_eq!(plan_account(config), Some(plan.id()));

        // One without it leaves nothing to run on.
        let declined = record("b@example.com", "sub-b", &["openid"], true);
        store.store().save(&declined).await.unwrap();
        store.store().set_active(&declined.id()).await.unwrap();
        assert_eq!(plan_account(config), None);
        assert_eq!(store.store().active().unwrap(), Some(declined.id()));

        // Signed out: nothing.
        store
            .store()
            .save(&record("b@example.com", "sub-b", &["openid"], false))
            .await
            .unwrap();
        assert_eq!(plan_account(config), None);
    }

    #[test]
    fn only_restricted_refusals_are_not_eligible() {
        use heiko_ai::chatgpt::{ApiError, ChatGptError};
        let refusal = |status, body: &str| {
            ChatGptError::Api(Box::new(ApiError::new(
                status,
                Some("req_1".into()),
                body.as_bytes(),
            )))
        };
        let restricted = refusal(
            403,
            r#"{"error":{"code":"subscription_sharing_user_not_eligible"}}"#,
        );
        assert_eq!(
            not_eligible(&restricted).as_deref(),
            Some("403 subscription_sharing_user_not_eligible · request req_1")
        );
        let limit = refusal(
            429,
            r#"{"error":{"code":"subscription_sharing_usage_limit_exceeded"}}"#,
        );
        assert_eq!(not_eligible(&limit), None);
        assert_eq!(not_eligible(&ChatGptError::PlanUsageDisabled), None);
    }
}
