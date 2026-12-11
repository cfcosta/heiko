//! heiko-openrouter's host half: fills `heiko.provider` with OpenRouter's
//! stateless Responses API client from saved OAuth PKCE sign-ins.

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use heiko_agent::plugin::Plugin;
use heiko_ai::{
    llm::Llm,
    openrouter::{
        AccountId,
        AccountRecord,
        CREDITS_URL,
        Loopback,
        OpenRouter,
        OpenRouterAuth,
        OpenRouterModelInfo,
        SignedIn,
        Store,
        parse_callback,
    },
    refusal::Refusal,
};
use heiko_ui_plugin::{
    Group,
    HostCx,
    HostHalf,
    PluginHost,
    PluginInfo,
    RunCtx,
    provider::{
        DEFAULT_REASONING_EFFORTS,
        Lapse,
        MODEL_CACHE_FILE,
        ModelCatalogCache,
        ModelOption,
        ModelTier,
        OAUTH_CANCELLED,
        OAuthSignInTracker,
        PROVIDER,
        Provider,
        StopAction,
        Stopped,
        StoppingRecovery,
        SyncModels,
        refusal_stopped,
    },
    slots::Fills,
};
use serde_json::Value;

use crate::{
    LABEL,
    plan_account,
    plan_models,
    ui::{Account, Act, Data, OpenRouterUi, SignIn},
};

/// The host half for heiko's registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct OpenRouterHost;

/// What the host half keeps: the provider filling `heiko.provider` and
/// in-flight sign-in state.
pub struct Host {
    provider: Arc<Plan>,
    cx: HostCx,
    state: OAuthSignInTracker<SignIn>,
}

impl PluginHost for Host {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
        Ok(Self {
            provider: Arc::new(Plan::new(
                cx.config_dir().map(ToOwned::to_owned),
            )),
            cx: cx.clone(),
            state: OAuthSignInTracker::default(),
        })
    }
}

impl Host {
    async fn auth(&self) -> Result<OpenRouterAuth, String> {
        let config = self
            .provider
            .config
            .as_ref()
            .ok_or("this host keeps no sign-ins")?;
        let store = Store::open_async(config.join("openrouter"))
            .await
            .map_err(|e| e.to_string())?;
        Ok(OpenRouterAuth::new(store))
    }

    async fn sign_in(&self) -> Result<(), String> {
        let auth = self.auth().await?;
        let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
        let attempt = auth.begin_sign_in(&loopback.redirect_uri());
        let url = attempt.url.as_str().to_owned();
        let (number, pasted, cancelled) =
            self.state.begin(SignIn::Waiting { url: url.clone() });
        self.cx.open_url(url);
        self.cx.refresh();

        let (state, cx, provider) =
            (self.state.clone(), self.cx.clone(), self.provider.clone());
        self.cx.runtime.spawn(async move {
            let done: Result<SignedIn, String> = async {
                let code = tokio::select! {
                    res = loopback.wait_for_code() => {
                        res.map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?
                    }
                    Ok(url) = pasted => {
                        parse_callback(&url).map_err(|e| e.to_string())?
                    }
                    _ = cancelled => return Err(OAUTH_CANCELLED.to_owned()),
                };
                auth.exchange(&code, &attempt.pkce)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let next = match done {
                Err(error) if error == OAUTH_CANCELLED => return,
                Err(error) => SignIn::Failed { error },
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.account.label,
                },
            };
            let signed_in_ok = matches!(next, SignIn::Connected { .. });
            provider.clear_client();
            provider.catalog.clear_ram();
            if !state.finish(number, next) {
                return;
            }
            cx.refresh();
            if signed_in_ok && let Ok(true) = provider.sync_models(&[]).await {
                cx.refresh();
            }
        });
        Ok(())
    }

    async fn sign_out(&self) -> Result<(), String> {
        let Some(store) = self.provider.saved().await else {
            return Ok(());
        };
        let Some(account) = store.active_async().await.ok().flatten() else {
            return Ok(());
        };
        let auth = OpenRouterAuth::new(store);
        auth.sign_out(&account).await.map_err(|e| e.to_string())?;
        self.provider.clear_client();
        self.provider.catalog.clear_ram();
        self.state.reset(SignIn::None);
        self.cx.refresh();
        Ok(())
    }

    async fn switch(&self, account: &str) -> Result<(), String> {
        self.provider.switch_account(&self.state, account).await?;
        self.provider.catalog.clear_ram();
        self.cx.refresh();
        let provider = self.provider.clone();
        let cx = self.cx.clone();
        self.cx.runtime.spawn(async move {
            if let Ok(true) = provider.sync_models(&[]).await {
                cx.refresh();
            }
        });
        Ok(())
    }
}

impl HostHalf for OpenRouterHost {
    type Plugin = OpenRouterUi;
    type Host = Host;

    async fn agent_plugins(
        &self,
        _: &Host,
        _: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    fn fill(&self, host: &Host, fills: &mut Fills) {
        fills.fill(&PROVIDER, host.provider.clone() as Arc<dyn Provider>);
    }

    async fn catalog(
        &self,
        host: &Host,
        _cx: &HostCx,
        _settings: &(),
    ) -> PluginInfo {
        let signed_in = host.provider.account().is_some();
        PluginInfo {
            description: if signed_in {
                "Runs agents through OpenRouter models.".into()
            } else {
                "Runs agents through OpenRouter models — sign in on the \
                 Models screen."
                    .into()
            },
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _cx: &HostCx) -> Data {
        let (sign_in, accounts) = host.provider.snapshot(&host.state).await;
        Data { sign_in, accounts }
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        _cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        let act: Act = serde_json::from_value(action)?;
        match act {
            Act::SignIn => {
                if let Err(error) = host.sign_in().await {
                    host.state.reset(SignIn::Failed { error });
                    host.cx.refresh();
                }
            }
            Act::Callback { url } => {
                host.state.paste(url);
            }
            Act::Cancel => {
                host.state.cancel(SignIn::None);
                host.cx.refresh();
            }
            Act::Switch { account } => {
                if let Err(error) = host.switch(&account).await {
                    host.state.reset(SignIn::Failed { error });
                    host.cx.refresh();
                }
            }
            Act::SignOut => {
                if let Err(error) = host.sign_out().await {
                    host.state.reset(SignIn::Failed { error });
                    host.cx.refresh();
                }
            }
        }
        Ok(None)
    }
}

const SYNC_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_OPENROUTER_CONTEXT: u64 = 128_000;

struct Plan {
    config: Option<PathBuf>,
    client: Mutex<Option<(AccountId, OpenRouter)>>,
    catalog: ModelCatalogCache,
}

impl Plan {
    fn new(config: Option<PathBuf>) -> Self {
        let cache_path = config
            .as_ref()
            .map(|c| c.join("openrouter").join(MODEL_CACHE_FILE));
        Self {
            config,
            client: Mutex::new(None),
            catalog: ModelCatalogCache::new(cache_path),
        }
    }

    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
    }

    async fn account_async(&self) -> Option<AccountId> {
        crate::plan_account_async(self.config.as_deref()?).await
    }

    fn clear_client(&self) {
        self.client.lock().expect("not poisoned").take();
    }

    async fn saved(&self) -> Option<Store> {
        let dir = self.config.as_ref()?.join("openrouter");
        tokio::fs::metadata(&dir)
            .await
            .is_ok_and(|meta| meta.is_dir())
            .then(|| Store::at(dir))
    }

    async fn accounts(&self) -> Vec<Account> {
        let Some(store) = self.saved().await else {
            return Vec::new();
        };
        let active = store.active_async().await.ok().flatten();
        store
            .accounts()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|saved| Account {
                active: active.as_ref() == Some(&saved.id),
                id: saved.id.to_string(),
                label: saved.label.clone(),
                signed_in: saved.is_signed_in(),
            })
            .collect()
    }

    async fn snapshot(
        &self,
        tracker: &OAuthSignInTracker<SignIn>,
    ) -> (SignIn, Vec<Account>) {
        let accounts = self.accounts().await;
        let active = self.account();
        let sign_in = tracker
            .state()
            .hydrated(&accounts, active.as_ref().map(AccountId::as_str));
        (sign_in, accounts)
    }

    async fn switch_account(
        &self,
        tracker: &OAuthSignInTracker<SignIn>,
        account: &str,
    ) -> Result<(), String> {
        let store = self
            .saved()
            .await
            .ok_or("no saved OpenRouter accounts to switch to")?;
        let id =
            AccountId::parse(account).ok_or("invalid OpenRouter account id")?;
        let record = store
            .load(&id)
            .await
            .map_err(|e| e.to_string())?
            .filter(AccountRecord::is_signed_in)
            .ok_or("that OpenRouter account is not signed in")?;
        store
            .set_active(Some(&record.id))
            .await
            .map_err(|e| e.to_string())?;
        self.clear_client();
        tracker.reset(SignIn::None);
        Ok(())
    }

    fn client(&self) -> Option<OpenRouter> {
        let account = self.account()?;
        if let Some((id, client)) =
            self.client.lock().expect("not poisoned").as_ref()
            && *id == account
        {
            return Some(client.clone());
        }
        let store = Store::at(self.config.as_ref()?.join("openrouter"));
        let client =
            OpenRouter::new(OpenRouterAuth::new(store), account.clone());
        *self.client.lock().expect("not poisoned") =
            Some((account, client.clone()));
        Some(client)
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
            let listed =
                tokio::time::timeout(SYNC_TIMEOUT, auth.models(&account))
                    .await
                    .map_err(|_| "OpenRouter model sync timed out".to_owned())?
                    .map_err(|e| {
                        format!("OpenRouter model sync failed: {e}")
                    })?;
            let live = filter_live_openrouter_models(&listed, saved_model_ids);
            if live.is_empty() {
                return Err(
                    "OpenRouter returned no matching curated or saved models"
                        .to_owned(),
                );
            }
            let still_active =
                self.account_async().await.as_ref() == Some(&account);
            Ok(self
                .catalog
                .apply_synced(account.as_str(), live, still_active))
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
    use heiko_ai::retry::Recovery;

    use super::*;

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
        store.set_active(Some(&first.id)).await.unwrap();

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
    fn openrouter_stopped_returns_none_for_retry_later() {
        let rate_limited = Refusal::new(
            Recovery::RetryLater,
            Some(429),
            Some("rate_limit".into()),
            None,
            String::new(),
            "Rate limited",
        );
        assert_eq!(openrouter_stopped(&rate_limited), None);

        let out_of_credits = Refusal::usage_limit(
            Some(402),
            Some("insufficient_credits".into()),
            String::new(),
            "Insufficient credits",
        );
        let stopped = openrouter_stopped(&out_of_credits).unwrap();
        assert_eq!(stopped.title, "OpenRouter credits exhausted");
        assert_eq!(
            stopped.action,
            Some((
                "Add credits".into(),
                StopAction::Open(CREDITS_URL.to_owned()),
            ))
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
}
