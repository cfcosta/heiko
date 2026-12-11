//! heiko-chatgpt's host half: the plan's client, from the saved sign-ins,
//! fills `heiko.provider`.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use heiko_agent::plugin::Plugin;
use heiko_ai::{
    chatgpt::{
        AccountId,
        AccountStatus,
        ChatGpt,
        ChatGptError,
        Loopback,
        ModelInfo,
        PlanUsage,
        Revocation,
        SignedIn,
        Store,
    },
    client::OpenAi,
    llm::Llm,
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
        Stopped,
        SyncModels,
        hydrate_connected_sign_in,
    },
    slots::Fills,
};
use serde_json::Value;

use crate::{
    LABEL,
    plan_account,
    ui::{Account, AccountState, Act, ChatGptUi, Data, SignIn},
};

/// The host half for heiko's registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatGptHost;

/// What the host half keeps: the provider it fills the slot with, and
/// how signing in stands.
pub struct Host {
    provider: Arc<Plan>,
    cx: HostCx,
    state: OAuthSignInTracker<SignIn>,
}

impl PluginHost for Host {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
        let config = cx.config_dir().map(ToOwned::to_owned);
        let cache_path = config
            .as_ref()
            .map(|c| c.join("chatgpt").join(MODEL_CACHE_FILE));
        Ok(Self {
            provider: Arc::new(Plan {
                config,
                runtime: cx.runtime.clone(),
                client: Mutex::new(None),
                catalog: ModelCatalogCache::new(cache_path),
            }),
            cx: cx.clone(),
            state: OAuthSignInTracker::default(),
        })
    }
}

impl Host {
    /// The sign-ins, made on first use.
    async fn chatgpt(&self) -> Result<ChatGpt, String> {
        let config = self
            .provider
            .config
            .as_ref()
            .ok_or("this host keeps no sign-ins")?;
        let store = Store::open_async(config.join("chatgpt"))
            .await
            .map_err(|e| e.to_string())?;
        Ok(ChatGpt::new(store))
    }

    /// The saved sign-ins, if the store was made: reading never makes it.
    async fn saved(&self) -> Option<Store> {
        let dir = self.provider.config.as_ref()?.join("chatgpt");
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
            .map(|saved| {
                let id = saved.id();
                Account {
                    active: active.as_ref() == Some(&id),
                    id: id.to_string(),
                    label: saved.label.clone(),
                    state: match saved.status() {
                        AccountStatus::SignedIn(PlanUsage::Enabled) => {
                            AccountState::Plan
                        }
                        AccountStatus::SignedIn(PlanUsage::Disabled) => {
                            AccountState::PlanDisabled
                        }
                        AccountStatus::SignedOut => AccountState::SignedOut,
                    },
                }
            })
            .collect()
    }

    fn set(&self, sign_in: SignIn) {
        self.state.reset(sign_in);
        self.cx.refresh();
    }

    /// Signs in in the browser: `account` again, or a new sign-in;
    /// `consent` asks again for plan usage. The browser opens on the
    /// computer at the authorization page; the loopback listener, or a
    /// pasted redirect, finishes it.
    async fn sign_in(
        &self,
        account: Option<AccountId>,
        consent: bool,
    ) -> Result<(), String> {
        let chatgpt = self.chatgpt().await?;
        // The listener starts before the browser opens.
        let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
        let attempt = chatgpt
            .start_sign_in(account.as_ref(), loopback.redirect_uri(), consent)
            .await
            .map_err(|e| e.to_string())?;
        let url = attempt.url().to_owned();
        // A new sign-in replaces one still waiting.
        let (number, pasted, cancelled) =
            self.state.begin(SignIn::Waiting { url: url.clone() });
        self.cx.open_url(url);
        self.cx.refresh();
        let (state, cx, provider) =
            (self.state.clone(), self.cx.clone(), self.provider.clone());
        self.cx.runtime.spawn(async move {
            let done: Result<SignedIn, String> = async {
                let callback = tokio::select! {
                    callback = loopback.wait(&attempt) => callback,
                    Ok(url) = pasted => attempt.callback(&url),
                    _ = cancelled => return Err(OAUTH_CANCELLED.to_owned()),
                };
                let callback = callback.map_err(|e| e.to_string())?;
                chatgpt
                    .finish_sign_in(&attempt, &callback)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let next = match done {
                // A cancelled attempt, or one a newer sign-in replaced,
                // has nothing to say.
                Err(error) if error == OAUTH_CANCELLED => return,
                Err(error) => SignIn::Failed { error },
                Ok(signed_in) => match signed_in.plan_usage {
                    PlanUsage::Disabled => SignIn::PlanDisabled {
                        account: signed_in.label,
                    },
                    PlanUsage::Enabled => {
                        match chatgpt.models(&signed_in.account).await {
                            Ok(models) => {
                                let live: Vec<ModelOption> = models
                                    .into_iter()
                                    .map(model_option_from_info)
                                    .collect();
                                let still_active =
                                    provider.account_async().await.as_ref()
                                        == Some(&signed_in.account);
                                provider.catalog.apply_synced(
                                    signed_in.account.as_str(),
                                    live,
                                    still_active,
                                );
                                SignIn::Connected {
                                    account: signed_in.label,
                                }
                            }
                            Err(error) => match not_eligible(&error) {
                                Some(detail) => SignIn::NotEligible {
                                    account: signed_in.label,
                                    detail,
                                },
                                None => SignIn::Connected {
                                    account: signed_in.label,
                                },
                            },
                        }
                    }
                },
            };
            // The provider reads the new sign-in as the next run opens.
            provider.client.lock().expect("not poisoned").take();
            // Replaced or cancelled while it finished: what it did is
            // kept, but the sign-in going on says how things stand.
            if !state.finish(number, next) {
                return;
            }
            cx.refresh();
        });
        Ok(())
    }

    /// Signs the active account out: revokes its session and forgets its
    /// tokens, and says so when OpenAI did not confirm.
    async fn sign_out(&self) -> Result<(), String> {
        let chatgpt = self.chatgpt().await?;
        let Some(account) = chatgpt.store().active_async().await.ok().flatten()
        else {
            return Ok(());
        };
        let revoked = chatgpt
            .sign_out(&account)
            .await
            .map_err(|e| e.to_string())?;
        if let Revocation::Unconfirmed { reason } = revoked {
            self.cx.alert(
                "Signed out of ChatGPT",
                format!(
                    "heiko forgot this account's tokens, but OpenAI did not \
                     confirm the end of the session ({reason}). You can \
                     disconnect heiko in ChatGPT Settings."
                ),
            );
        }
        self.provider.client.lock().expect("not poisoned").take();
        self.provider.catalog.clear_ram();
        self.set(SignIn::None);
        Ok(())
    }
}

/// The refusal's words when `error` says plan use is not available to
/// the account. None for any other failure.
pub fn not_eligible(error: &ChatGptError) -> Option<String> {
    if error.recovery() != heiko_ai::retry::Recovery::Restricted {
        return None;
    }
    Some(match error {
        ChatGptError::Api(api) => {
            let mut detail = api.status.to_string();
            if let Some(code) = api.code() {
                detail.push_str(&format!(" {code}"));
            }
            if let Some(id) = &api.request_id {
                detail.push_str(&format!(" · request {id}"));
            }
            detail
        }
        other => other.to_string(),
    })
}

impl HostHalf for ChatGptHost {
    type Plugin = ChatGptUi;
    type Host = Host;

    async fn agent_plugins(
        &self,
        _: &Host,
        _: &RunCtx,
        _: &(),
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        Ok(Vec::new())
    }

    async fn catalog(&self, host: &Host, _: &HostCx, _: &()) -> PluginInfo {
        PluginInfo {
            description: if host.provider.account_async().await.is_some() {
                "Runs agents using your ChatGPT subscription."
            } else {
                "Runs agents using your ChatGPT subscription — sign in on the \
                 Models screen."
            }
            .into(),
            group: Group::App,
            ..Default::default()
        }
    }

    fn fill(&self, host: &Host, fills: &mut Fills) {
        fills.fill(&PROVIDER, host.provider.clone() as Arc<dyn Provider>);
    }

    async fn data(&self, host: &Host, _: &HostCx) -> Data {
        let accounts = host.accounts().await;
        let active = host.provider.account_async().await;
        let sign_in = hydrate_connected_sign_in(
            host.state.state(),
            active.as_ref().map(AccountId::as_str),
            |s| matches!(s, SignIn::None),
            |id| {
                accounts
                    .iter()
                    .find(|saved| saved.id == id)
                    .map(|saved| saved.label.clone())
            },
            |account| SignIn::Connected { account },
        );
        Data { sign_in, accounts }
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value(action)? {
            Act::SignIn { account, consent } => {
                let account = account.as_deref().and_then(AccountId::parse);
                if let Err(error) = host.sign_in(account, consent).await {
                    host.set(SignIn::Failed { error });
                }
            }
            Act::Callback { url } => {
                host.state.paste(url);
            }
            Act::Cancel => {
                // Dropping the in-flight handle stops its listener.
                host.state.cancel(SignIn::None);
            }
            Act::Switch { account } => {
                let id = AccountId::parse(&account).ok_or_else(|| {
                    anyhow::anyhow!("{account:?} is not an account id")
                })?;
                let chatgpt = host
                    .chatgpt()
                    .await
                    .map_err(|error| anyhow::anyhow!(error))?;
                chatgpt.store().set_active(&id).await?;
                host.provider.client.lock().expect("not poisoned").take();
                host.provider.catalog.clear_ram();
                host.set(SignIn::None);
                let provider = host.provider.clone();
                let refresh_cx = cx.clone();
                host.cx.runtime.spawn(async move {
                    if let Ok(true) = provider.sync_models(&[]).await {
                        refresh_cx.refresh();
                    }
                });
            }
            Act::SignOut => {
                if let Err(error) = host.sign_out().await {
                    cx.alert("Could not sign out", error);
                }
            }
        }
        cx.refresh();
        Ok(None)
    }
}

const SYNC_TIMEOUT: Duration = Duration::from_secs(15);
const DEFAULT_CHATGPT_CONTEXT: u64 = 272_000;

/// The plan of the active sign-in, read as each run opens: a sign-in, a
/// switch or a sign-out counts for the runs after it.
struct Plan {
    /// heiko's config directory; none in a host that says none.
    config: Option<PathBuf>,
    runtime: tokio::runtime::Handle,
    /// The client of the account last used, kept while it stays active.
    client: Mutex<Option<(AccountId, OpenAi)>>,
    /// Offline-first live model catalog cache per account.
    catalog: ModelCatalogCache,
}

impl Plan {
    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
    }

    async fn account_async(&self) -> Option<AccountId> {
        crate::plan_account_async(self.config.as_deref()?).await
    }

    fn client_for(&self, account: AccountId) -> Option<OpenAi> {
        if let Some((id, client)) =
            self.client.lock().expect("not poisoned").as_ref()
            && *id == account
        {
            return Some(client.clone());
        }
        // Build the client outside the mutex, using a lazy store handle
        // with no blocking filesystem syscalls.
        let store = Store::at(self.config.as_ref()?.join("chatgpt"));
        // Clients are made inside the runtime they run on.
        let _guard = self.runtime.enter();
        let client = OpenAi::chatgpt(ChatGpt::new(store), account.clone());
        *self.client.lock().expect("not poisoned") =
            Some((account, client.clone()));
        Some(client)
    }

    /// The client of the active account with plan usage, if any.
    fn client(&self) -> Option<OpenAi> {
        self.client_for(self.account()?)
    }

    async fn client_async(&self) -> Option<OpenAi> {
        self.client_for(self.account_async().await?)
    }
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
        crate::plan_usage::stopped(&self.client()?.refusal()?)
    }

    fn cache_lapse<'a>(&'a self, path: &'a str) -> Lapse<'a> {
        Box::pin(async move {
            self.client_async().await?.cache_lapse(path).await.ok()?
        })
    }

    fn sync_models<'a>(
        &'a self,
        _saved_model_ids: &'a [String],
    ) -> SyncModels<'a> {
        Box::pin(async move {
            let Some(account) = self.account_async().await else {
                return Ok(false);
            };
            let Some(config) = self.config.as_ref() else {
                return Ok(false);
            };
            let store = Store::at(config.join("chatgpt"));
            let chatgpt = ChatGpt::new(store);
            let listed =
                tokio::time::timeout(SYNC_TIMEOUT, chatgpt.models(&account))
                    .await
                    .map_err(|_| "ChatGPT model sync timed out".to_owned())?
                    .map_err(|e| format!("ChatGPT model sync failed: {e}"))?;
            let live: Vec<ModelOption> =
                listed.into_iter().map(model_option_from_info).collect();
            if live.is_empty() {
                return Err("ChatGPT returned no listed models".to_owned());
            }
            let still_active =
                self.account_async().await.as_ref() == Some(&account);
            Ok(self
                .catalog
                .apply_synced(account.as_str(), live, still_active))
        })
    }
}

/// Converts a live `GET /v1/models` entry into a [`ModelOption`], enriching
/// any omitted metadata from the compiled OpenAI model table.
pub fn model_option_from_info(info: ModelInfo) -> ModelOption {
    let known = heiko_ai::model::find(&info.slug);
    let name = if info.display_name != info.slug {
        Some(info.display_name)
    } else if let Some(model) = known {
        Some(model.name.clone())
    } else {
        Some(info.display_name)
    };
    let context = info
        .context_window
        .or_else(|| known.map(|m| m.context_window))
        .unwrap_or(DEFAULT_CHATGPT_CONTEXT);
    let efforts = if !info.supported_reasoning_levels.is_empty() {
        info.supported_reasoning_levels
    } else if let Some(model) = known {
        model.efforts.clone()
    } else if info.default_reasoning_level.is_some() {
        DEFAULT_REASONING_EFFORTS.to_vec()
    } else {
        Vec::new()
    };
    let reasoning = !efforts.is_empty()
        || known.is_some_and(|m| m.reasoning)
        || info.default_reasoning_level.is_some();
    let tier = infer_chatgpt_tier(&info.slug);
    ModelOption {
        id: info.slug,
        name,
        context,
        reasoning,
        efforts,
        provider: crate::NAME.to_owned(),
        provider_label: LABEL.to_owned(),
        tier: Some(tier),
    }
}

fn infer_chatgpt_tier(slug: &str) -> ModelTier {
    match heiko_ai::model::family_version(slug).map(|(family, _)| family) {
        Some("luna") => ModelTier::Fast,
        Some("astra") => ModelTier::Deep,
        Some(_) => ModelTier::Balanced,
        None => {
            let lower = slug.to_ascii_lowercase();
            if lower.contains("mini")
                || lower.contains("nano")
                || lower.contains("flash")
            {
                ModelTier::Fast
            } else if lower.contains("pro") || lower.contains("deep") {
                ModelTier::Deep
            } else {
                ModelTier::Balanced
            }
        }
    }
}

/// A provider over a client given it, signed in whatever the saved
/// sign-ins say: for tests that answer from a fake server.
pub struct Over(OpenAi);

impl Over {
    pub fn new(client: OpenAi) -> Self {
        Self(client)
    }
}

impl Provider for Over {
    fn label(&self) -> Option<String> {
        Some(LABEL.to_owned())
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        Some(Arc::new(self.0.clone()))
    }

    fn models(&self) -> Vec<ModelOption> {
        plan_models()
    }

    fn stopped(&self) -> Option<Stopped> {
        crate::plan_usage::stopped(&self.0.refusal()?)
    }

    fn cache_lapse<'a>(&'a self, path: &'a str) -> Lapse<'a> {
        Box::pin(async move { self.0.cache_lapse(path).await.ok()? })
    }
}

/// The plan's models, from heiko-ai's model table, one per family, in its
/// order and named as it names them. Not the account's `GET /v1/models`:
/// that catalog leaves out models the plan runs.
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
                provider: crate::NAME.to_owned(),
                provider_label: LABEL.to_owned(),
                tier,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::provider::OAuthSignInTracker;

    use crate::ui::SignIn;

    /// A sign-in that finishes while a newer one waits leaves the newer
    /// one waiting, and says nothing; the one waiting finishes it.
    #[test]
    fn only_the_sign_in_waiting_finishes_it() {
        let tracker: OAuthSignInTracker<SignIn> = OAuthSignInTracker::default();
        let (first, _, _) = tracker.begin(SignIn::Waiting {
            url: "https://one".into(),
        });
        let (second, _, _) = tracker.begin(SignIn::Waiting {
            url: "https://two".into(),
        });
        assert!(
            !tracker.finish(
                first,
                SignIn::Connected {
                    account: "old".into(),
                },
            ),
            "replaced: it says nothing"
        );
        assert!(tracker.finish(
            second,
            SignIn::Connected {
                account: "new".into(),
            },
        ));
        assert_eq!(
            tracker.state(),
            SignIn::Connected {
                account: "new".into(),
            }
        );
    }

    /// One cancelled while it finished says nothing either.
    #[test]
    fn a_cancelled_sign_in_says_nothing() {
        let tracker: OAuthSignInTracker<SignIn> = OAuthSignInTracker::default();
        let (attempt, _, _) = tracker.begin(SignIn::Waiting {
            url: "https://one".into(),
        });
        tracker.cancel(SignIn::None);
        assert!(!tracker.finish(
            attempt,
            SignIn::Connected {
                account: "old".into(),
            },
        ));
    }

    #[test]
    fn model_option_from_info_propagates_live_metadata_for_unknown_slug() {
        use heiko_ai::llm::ReasoningEffort;
        use heiko_ui_plugin::provider::ModelTier;

        let info = super::ModelInfo {
            slug: "gpt-7-pro-preview".into(),
            display_name: "GPT-7 Pro Preview".into(),
            context_window: Some(512_000),
            supported_reasoning_levels: vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
            ],
            default_reasoning_level: Some(ReasoningEffort::Medium),
        };
        let opt = super::model_option_from_info(info);
        assert_eq!(opt.id, "gpt-7-pro-preview");
        assert_eq!(opt.name.as_deref(), Some("GPT-7 Pro Preview"));
        assert_eq!(opt.context, 512_000);
        assert!(opt.reasoning);
        assert_eq!(
            opt.efforts,
            vec![
                ReasoningEffort::Low,
                ReasoningEffort::Medium,
                ReasoningEffort::High,
            ]
        );
        assert_eq!(opt.tier, Some(ModelTier::Deep));
        assert_eq!(opt.provider, crate::NAME);
        assert_eq!(opt.provider_label, crate::LABEL);
    }
}
