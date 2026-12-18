//! heiko-openrouter's host half: fills `heiko.provider` with OpenRouter's
//! stateless Responses API client from saved OAuth PKCE sign-ins.

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ai::{
    llm::Llm,
    openrouter::{
        AccountId,
        AccountStore,
        CREDITS_URL,
        Loopback,
        OpenRouter,
        OpenRouterAuth,
        OpenRouterModelInfo,
        Store,
        parse_callback,
    },
    refusal::Refusal,
};
use heiko_ui_plugin::{
    ScopedHostCx,
    provider::{
        AccountClientCache,
        DEFAULT_REASONING_EFFORTS,
        Lapse,
        MODEL_CACHE_FILE,
        ModelCatalogCache,
        ModelOption,
        ModelTier,
        OAuthBackend,
        OAuthHost,
        OAuthHostHalf,
        OAuthPlan,
        Provider,
        StopAction,
        Stopped,
        StoppingRecovery,
        SyncModels,
        await_oauth_callback,
        refusal_stopped,
        spawn_model_sync,
        sync_account_models,
    },
};
use serde_json::Value;

use crate::{
    LABEL,
    plan_account,
    plan_models,
    ui::{Act, Data, OpenRouterUi, SignIn},
};

/// The host half for heiko's registry.
pub type OpenRouterHost = OAuthHostHalf<OpenRouterBackend>;
#[allow(non_upper_case_globals)]
pub const OpenRouterHost: OpenRouterHost = OAuthHostHalf::new();

#[derive(Debug, Clone, Copy, Default)]
pub struct OpenRouterBackend;

async fn openrouter_auth(
    host: &OAuthHost<Plan, SignIn>,
) -> Result<OpenRouterAuth, String> {
    let config = host
        .provider
        .config
        .as_ref()
        .ok_or("this host keeps no sign-ins")?;
    let store = Store::open_async(config.join("openrouter"))
        .await
        .map_err(|e| e.to_string())?;
    Ok(OpenRouterAuth::new(store))
}

async fn sign_in(host: &OAuthHost<Plan, SignIn>) -> Result<(), String> {
    let auth = openrouter_auth(host).await?;
    let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
    let attempt = auth.begin_sign_in(&loopback.redirect_uri());
    let url = attempt.url.as_str().to_owned();
    let provider = host.provider.clone();
    let cx = host.cx.clone();
    host.spawn_sign_in(
        url.clone(),
        SignIn::Waiting { url },
        move |pasted, cancelled| async move {
            let code = match await_oauth_callback(
                async {
                    loopback
                        .wait_for_code()
                        .await
                        .map_err(|e| e.to_string())?
                        .map_err(|e| e.to_string())
                },
                pasted,
                cancelled,
                |url| parse_callback(url).map_err(|e| e.to_string()),
            )
            .await
            {
                Ok(Some(code)) => code,
                Ok(None) => return None,
                Err(error) => {
                    provider.forget();
                    return Some(SignIn::Failed { error });
                }
            };
            let next = match auth.exchange(&code, &attempt.pkce).await {
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.account.label,
                },
                Err(error) => SignIn::Failed {
                    error: error.to_string(),
                },
            };
            provider.forget();
            if matches!(next, SignIn::Connected { .. }) {
                spawn_model_sync(provider, cx);
            }
            Some(next)
        },
    );
    Ok(())
}

async fn sign_out(host: &OAuthHost<Plan, SignIn>) -> Result<(), String> {
    let Some((store, account)) = host.provider.active_saved().await else {
        return Ok(());
    };
    let auth = OpenRouterAuth::new(store);
    auth.sign_out(&account).await.map_err(|e| e.to_string())?;
    host.provider.forget();
    host.set(SignIn::None);
    Ok(())
}

impl OAuthBackend for OpenRouterBackend {
    type Plugin = OpenRouterUi;
    type Provider = Plan;
    type SignIn = SignIn;

    const CATALOG_SUMMARY: &'static str =
        "Runs agents through OpenRouter models";

    fn build_provider(cx: &ScopedHostCx) -> Plan {
        Plan::new(cx.config_dir().map(ToOwned::to_owned))
    }

    async fn is_signed_in(provider: &Plan) -> bool {
        provider.account().is_some()
    }

    async fn data(host: &OAuthHost<Plan, SignIn>, _cx: &ScopedHostCx) -> Data {
        let (sign_in, accounts) = host.snapshot().await;
        Data { sign_in, accounts }
    }

    async fn act(
        host: &OAuthHost<Plan, SignIn>,
        action: Value,
        _cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value::<Act>(action)? {
            Act::SignIn => host.settle(sign_in(host).await),
            Act::Callback { url } => host.paste(url),
            Act::Cancel => host.cancel(SignIn::None),
            Act::Switch { account } => {
                let res = host.switch(&account).await;
                if res.is_ok() {
                    spawn_model_sync(host.provider.clone(), host.cx.clone());
                }
                host.settle(res);
            }
            Act::SignOut => host.settle(sign_out(host).await),
        }
        Ok(None)
    }
}

const DEFAULT_OPENROUTER_CONTEXT: u64 = 128_000;

pub struct Plan {
    config: Option<PathBuf>,
    client: AccountClientCache<AccountId, OpenRouter>,
    catalog: ModelCatalogCache,
}

impl Plan {
    fn new(config: Option<PathBuf>) -> Self {
        let cache_path = config
            .as_ref()
            .map(|c| c.join("openrouter").join(MODEL_CACHE_FILE));
        Self {
            config,
            client: AccountClientCache::new(),
            catalog: ModelCatalogCache::new(cache_path),
        }
    }

    async fn account_async(&self) -> Option<AccountId> {
        crate::plan_account_async(self.config.as_deref()?).await
    }

    fn client(&self) -> Option<OpenRouter> {
        let account = self.account()?;
        self.client.get_or_try_init(account, |account| {
            let store = Store::at(self.config.as_ref()?.join("openrouter"));
            Some(OpenRouter::new(OpenRouterAuth::new(store), account.clone()))
        })
    }
}

impl OAuthPlan for Plan {
    type Store = Store;

    const DIR: &'static str = "openrouter";
    const SERVICE: &'static str = "OpenRouter";

    fn config(&self) -> Option<&Path> {
        self.config.as_deref()
    }

    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
    }

    /// The client and the models listed for it go together.
    fn forget(&self) {
        self.client.clear();
        self.catalog.clear_ram();
    }
}

pub(crate) fn openrouter_stopped(refusal: &Refusal) -> Option<Stopped> {
    refusal_stopped(refusal, |stopping, refusal| {
        let (title, action) = match stopping {
            StoppingRecovery::SignInAgain
            | StoppingRecovery::EnablePlanUsage => (
                "Sign in to OpenRouter again".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            StoppingRecovery::UsageLimit => (
                "OpenRouter credits exhausted".to_owned(),
                Some((
                    "Add credits".to_owned(),
                    StopAction::Open(CREDITS_URL.to_owned()),
                )),
            ),
            StoppingRecovery::Restricted
            | StoppingRecovery::FixRequest
            | StoppingRecovery::FixClient => {
                ("OpenRouter rejected the request".to_owned(), None)
            }
        };
        (title, refusal.message.clone(), action)
    })
}

impl Provider for Plan {
    fn label(&self) -> Option<String> {
        self.account().map(|_| LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        Some(Arc::new(self.client()?))
    }

    fn models(&self) -> Vec<ModelOption> {
        let Some(account) = self.account() else {
            return Vec::new();
        };
        self.catalog.models_for(account.as_str(), plan_models)
    }

    fn stopped(&self) -> Option<Stopped> {
        openrouter_stopped(&self.client()?.last_refusal()?)
    }

    fn cache_lapse<'a>(&'a self, _path: &'a str) -> Lapse<'a> {
        Box::pin(async { None })
    }

    fn sync_models<'a>(
        &'a self,
        saved_model_ids: &'a [String],
    ) -> SyncModels<'a> {
        Box::pin(async move {
            let Some(account) = self.account_async().await else {
                return Ok(false);
            };
            let Some(config) = self.config.as_ref() else {
                return Ok(false);
            };
            let auth =
                OpenRouterAuth::new(Store::at(config.join("openrouter")));
            sync_account_models(
                &self.catalog,
                "OpenRouter",
                "OpenRouter returned no matching curated or saved models",
                account.as_str(),
                async {
                    auth.models(&account).await.map(|listed| {
                        filter_live_openrouter_models(&listed, saved_model_ids)
                    })
                },
                || async {
                    self.account_async().await.as_ref() == Some(&account)
                },
            )
            .await
        })
    }
}

/// Filters OpenRouter's full `GET /api/v1/models` catalog down to our curated
/// coding models (preserving curated order & semantic tiers) plus any
/// user-configured/saved model IDs present in the live response.
pub fn filter_live_openrouter_models(
    listed: &[OpenRouterModelInfo],
    saved_model_ids: &[String],
) -> Vec<ModelOption> {
    let by_id: HashMap<&str, &OpenRouterModelInfo> =
        listed.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut seen = HashSet::new();
    let mut out = Vec::new();

    for curated in heiko_ai::openrouter::PLAN_MODELS {
        let Some(live) = by_id.get(curated.id) else {
            continue;
        };
        seen.insert(curated.id);
        let tier = match curated.id {
            "anthropic/claude-opus-4.6" => Some(ModelTier::Deep),
            "anthropic/claude-sonnet-4.6" => Some(ModelTier::Balanced),
            "google/gemini-2.5-flash" => Some(ModelTier::Fast),
            _ => None,
        };
        let reasoning = live.supports_reasoning;
        out.push(ModelOption {
            id: live.id.clone(),
            name: Some(live.name.clone()),
            context: live.context_length.unwrap_or(curated.context_window),
            reasoning,
            efforts: if reasoning {
                DEFAULT_REASONING_EFFORTS.to_vec()
            } else {
                Vec::new()
            },
            speeds: Vec::new(),
            provider: crate::NAME.to_owned(),
            provider_label: LABEL.to_owned(),
            tier,
        });
    }

    for saved_id in saved_model_ids {
        let trimmed = saved_id.trim();
        if trimmed.is_empty() || seen.contains(trimmed) {
            continue;
        }
        let Some(live) = by_id.get(trimmed) else {
            continue;
        };
        seen.insert(live.id.as_str());
        let reasoning = live.supports_reasoning;
        out.push(ModelOption {
            id: live.id.clone(),
            name: Some(live.name.clone()),
            context: live.context_length.unwrap_or(DEFAULT_OPENROUTER_CONTEXT),
            reasoning,
            efforts: if reasoning {
                DEFAULT_REASONING_EFFORTS.to_vec()
            } else {
                Vec::new()
            },
            speeds: Vec::new(),
            provider: crate::NAME.to_owned(),
            provider_label: LABEL.to_owned(),
            tier: None,
        });
    }

    out
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use heiko_ai::openrouter::AccountRecord;
    use heiko_ui_plugin::provider::OAuthSignInTracker;

    use super::*;
    use crate::ui::Account;

    fn signed_record(seed: &str, label: &str) -> AccountRecord {
        AccountRecord {
            id: AccountId::from_seed(seed),
            label: label.into(),
            api_key: format!("sk-or-v1-{seed}"),
            user_id: Some(seed.into()),
        }
    }

    #[tokio::test]
    async fn snapshot_hydrates_connected_at_startup_and_resets_state_on_switch()
    {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_async(dir.path().join("openrouter"))
            .await
            .unwrap();
        let first = signed_record("u-1", "or-personal");
        let second = signed_record("u-2", "or-team");
        store.save(&first).await.unwrap();
        store.save(&second).await.unwrap();
        store.set_active(&first.id).await.unwrap();

        let plan = Plan::new(Some(dir.path().to_path_buf()));
        let tracker: OAuthSignInTracker<SignIn> = OAuthSignInTracker::default();

        // Startup with SignIn::None hydrates Connected from active store account.
        let (sign_in, accounts) = plan.snapshot(&tracker).await;
        assert_eq!(
            sign_in,
            SignIn::Connected {
                account: "or-personal".into(),
            }
        );
        assert_eq!(accounts.len(), 2);

        // Switching accounts clears stale Failed/Connected state and hydrates the new account.
        tracker.reset(SignIn::Failed {
            error: "stale failure".into(),
        });
        plan.switch_account(&tracker, second.id.as_str())
            .await
            .unwrap();
        let (sign_in, _) = plan.snapshot(&tracker).await;
        assert_eq!(
            sign_in,
            SignIn::Connected {
                account: "or-team".into(),
            }
        );
    }

    #[test]
    fn filter_live_openrouter_models_updates_curated_and_keeps_saved_ids() {
        let listed = vec![
            OpenRouterModelInfo {
                id: "anthropic/claude-opus-4.6".into(),
                name: "Anthropic: Claude Opus 4.6".into(),
                context_length: Some(1_000_000),
                max_completion_tokens: Some(64_000),
                supports_reasoning: true,
            },
            OpenRouterModelInfo {
                id: "mistralai/devstral-medium".into(),
                name: "Mistral: Devstral Medium".into(),
                context_length: Some(131_072),
                max_completion_tokens: Some(16_384),
                supports_reasoning: false,
            },
            OpenRouterModelInfo {
                id: "random/uncurated-model".into(),
                name: "Random Uncurated".into(),
                context_length: Some(32_000),
                max_completion_tokens: None,
                supports_reasoning: false,
            },
        ];
        let saved = vec![
            "mistralai/devstral-medium".to_owned(),
            "missing/deleted-model".to_owned(),
        ];
        let filtered = filter_live_openrouter_models(&listed, &saved);
        let ids: Vec<&str> = filtered.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["anthropic/claude-opus-4.6", "mistralai/devstral-medium"]
        );
        assert_eq!(filtered[0].context, 1_000_000);
        assert_eq!(filtered[0].tier, Some(ModelTier::Deep));
        assert!(filtered[0].reasoning);
        assert_eq!(filtered[1].context, 131_072);
        assert!(!filtered[1].reasoning);
        assert!(filtered[1].efforts.is_empty());
    }
    /// What the UI lists for each saved account, and the words a refused
    /// switch is shown with.
    #[tokio::test]
    async fn accounts_and_switch_refusals_are_pinned() {
        let dir = tempfile::tempdir().unwrap();
        let plan = Plan::new(Some(dir.path().to_path_buf()));
        let tracker: OAuthSignInTracker<SignIn> = OAuthSignInTracker::default();
        assert_eq!(plan.accounts().await, Vec::new());
        assert_eq!(
            plan.switch_account(&tracker, "any").await.unwrap_err(),
            "no saved OpenRouter accounts to switch to"
        );

        let store = Store::open_async(dir.path().join("openrouter"))
            .await
            .unwrap();
        let first = signed_record("u-1", "a-first");
        let mut second = signed_record("u-2", "b-second");
        second.api_key = "  ".into();
        store.save(&first).await.unwrap();
        store.save(&second).await.unwrap();
        store.set_active(&first.id).await.unwrap();
        assert_eq!(
            plan.switch_account(&tracker, "not/an/id")
                .await
                .unwrap_err(),
            "invalid OpenRouter account id"
        );
        for id in ["unknown", second.id.as_str()] {
            assert_eq!(
                plan.switch_account(&tracker, id).await.unwrap_err(),
                "that OpenRouter account is not signed in"
            );
        }
        let mut accounts = plan.accounts().await;
        accounts.sort_by(|a, b| a.label.cmp(&b.label));
        assert_eq!(
            accounts,
            vec![
                Account {
                    id: first.id.to_string(),
                    label: "a-first".into(),
                    signed_in: true,
                    active: true,
                },
                Account {
                    id: second.id.to_string(),
                    label: "b-second".into(),
                    signed_in: false,
                    active: false,
                },
            ]
        );
    }
}
