//! heiko-google's host half: fills `heiko.provider` with the Gemini
//! Interactions per-user-quota client from saved Google AI Ultra sign-ins.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_agent::plugin::Plugin;
use heiko_ai::{
    google::{
        AccountId,
        AccountRecord,
        CONNECTIONS_URL,
        Google,
        GoogleAuth,
        Loopback,
        OAuthClientConfig,
        Revocation,
        SignedIn,
        Store,
        UPGRADE_URL,
    },
    llm::Llm,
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
        Lapse,
        ModelOption,
        OAUTH_CANCELLED,
        OAuthSignInTracker,
        PROVIDER,
        Provider,
        StopAction,
        Stopped,
        StoppingRecovery,
        refusal_stopped,
    },
    slots::Fills,
};
use serde_json::Value;

use crate::{
    LABEL,
    plan_account,
    plan_models,
    ui::{Account, Act, Data, GoogleUi, SignIn},
};

/// The host half for heiko's registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct GoogleHost;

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
    async fn auth(&self) -> Result<GoogleAuth, String> {
        let config = self
            .provider
            .config
            .as_ref()
            .ok_or("this host keeps no sign-ins")?;
        let client =
            OAuthClientConfig::from_env().map_err(|e| e.to_string())?;
        let store = Store::open_async(config.join("google"))
            .await
            .map_err(|e| e.to_string())?;
        Ok(GoogleAuth::new(store, client))
    }

    async fn sign_in(&self, force_consent: bool) -> Result<(), String> {
        let auth = self.auth().await?;
        let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
        let attempt = auth
            .start_sign_in(loopback.redirect_uri(), None, force_consent)
            .await;
        let url = attempt.url().to_owned();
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
                auth.finish_sign_in(&attempt, &callback)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let next = match done {
                Err(error) if error == OAUTH_CANCELLED => return,
                Err(error) => SignIn::Failed { error },
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.label,
                },
            };
            provider.clear_client();
            if !state.finish(number, next) {
                return;
            }
            cx.refresh();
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
        let client = OAuthClientConfig::from_env()
            .unwrap_or_else(|_| OAuthClientConfig::new("", ""));
        let auth = GoogleAuth::new(store, client);
        let revocation =
            auth.sign_out(&account).await.map_err(|e| e.to_string())?;
        self.provider.clear_client();
        let next = match revocation {
            Revocation::Revoked => SignIn::None,
            Revocation::Unconfirmed { .. } => SignIn::Failed {
                error: format!(
                    "Signed out locally, but Google did not confirm \
                     revocation. You can remove access at {CONNECTIONS_URL}."
                ),
            },
        };
        self.state.reset(next);
        self.cx.refresh();
        Ok(())
    }

    async fn switch(&self, account: &str) -> Result<(), String> {
        self.provider.switch_account(&self.state, account).await?;
        self.cx.refresh();
        Ok(())
    }
}

impl HostHalf for GoogleHost {
    type Plugin = GoogleUi;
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
                "Runs agents using your Google AI Ultra plan.".into()
            } else {
                "Runs agents using your Google AI Ultra plan — sign in on the \
                 Models screen."
                    .into()
            },
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _cx: &HostCx) -> Data {
        let (sign_in, accounts) = host.provider.snapshot(&host.state).await;
        Data {
            sign_in,
            accounts,
            configured: OAuthClientConfig::from_env().is_ok(),
        }
    }

    async fn act(
        &self,
        host: &Host,
        action: Value,
        _cx: &HostCx,
    ) -> anyhow::Result<Option<Value>> {
        let act: Act = serde_json::from_value(action)?;
        match act {
            Act::SignIn { force_consent } => {
                if let Err(error) = host.sign_in(force_consent).await {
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

struct Plan {
    config: Option<PathBuf>,
    client: Mutex<Option<(AccountId, Google)>>,
}

impl Plan {
    fn new(config: Option<PathBuf>) -> Self {
        Self {
            config,
            client: Mutex::new(None),
        }
    }

    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
    }

    fn clear_client(&self) {
        self.client.lock().expect("not poisoned").take();
    }

    async fn saved(&self) -> Option<Store> {
        let dir = self.config.as_ref()?.join("google");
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
                    signed_in: saved.is_signed_in(),
                }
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
            .ok_or("no saved Google accounts to switch to")?;
        let id =
            AccountId::parse(account).ok_or("invalid Google account id")?;
        store
            .load_account(&id)
            .await
            .map_err(|e| e.to_string())?
            .filter(AccountRecord::is_signed_in)
            .ok_or("that Google account is not signed in")?;
        store
            .set_active_async(&id)
            .await
            .map_err(|e| e.to_string())?;
        self.clear_client();
        tracker.reset(SignIn::None);
        Ok(())
    }

    fn client(&self) -> Option<Google> {
        let account = self.account()?;
        if let Some((id, client)) =
            self.client.lock().expect("not poisoned").as_ref()
            && *id == account
        {
            return Some(client.clone());
        }
        let oauth = OAuthClientConfig::from_env().ok()?;
        let store = Store::at(self.config.as_ref()?.join("google"));
        let client =
            Google::new(GoogleAuth::new(store, oauth), account.clone());
        *self.client.lock().expect("not poisoned") =
            Some((account, client.clone()));
        Some(client)
    }
}

pub(crate) fn google_stopped(refusal: &Refusal) -> Option<Stopped> {
    refusal_stopped(refusal, |stopping, refusal| {
        let (title, action) = match stopping {
            StoppingRecovery::SignInAgain
            | StoppingRecovery::EnablePlanUsage => (
                "Sign in to Google again".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            StoppingRecovery::UsageLimit => (
                "Google AI Ultra daily limit reached".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            StoppingRecovery::Restricted => (
                "Google AI Ultra plan required".to_owned(),
                Some((
                    "Upgrade plan".to_owned(),
                    StopAction::Open(UPGRADE_URL.to_owned()),
                )),
            ),
            StoppingRecovery::FixRequest | StoppingRecovery::FixClient => {
                ("Google rejected the request".to_owned(), None)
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
        if self.account().is_none() {
            return Vec::new();
        }
        plan_models()
    }

    fn stopped(&self) -> Option<Stopped> {
        google_stopped(&self.client()?.last_refusal()?)
    }

    fn cache_lapse<'a>(&'a self, _path: &'a str) -> Lapse<'a> {
        Box::pin(async { None })
    }
}

#[cfg(test)]
#[allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]
mod tests {
    use heiko_ai::{
        google::{DpopBinding, DpopKey, SCOPES, Tokens},
        retry::Recovery,
    };

    use super::*;

    fn signed_record(subject: &str, label: &str) -> AccountRecord {
        let key = DpopKey::generate().unwrap();
        AccountRecord {
            subject: subject.into(),
            email: Some(label.into()),
            label: label.into(),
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
        }
    }

    #[tokio::test]
    async fn snapshot_hydrates_connected_at_startup_and_resets_state_on_switch()
    {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_async(dir.path().join("google")).await.unwrap();
        let first = signed_record("sub-1", "first@example.com");
        let second = signed_record("sub-2", "second@example.com");
        store.save_account(&first).await.unwrap();
        store.save_account(&second).await.unwrap();
        store.set_active_async(&first.id()).await.unwrap();

        let plan = Plan::new(Some(dir.path().to_path_buf()));
        let tracker: OAuthSignInTracker<SignIn> = OAuthSignInTracker::default();

        // Startup with SignIn::None hydrates Connected from store.
        let (sign_in, accounts) = plan.snapshot(&tracker).await;
        assert_eq!(
            sign_in,
            SignIn::Connected {
                account: "first@example.com".into(),
            }
        );
        assert_eq!(accounts.len(), 2);

        // Even if a prior re-auth attempt failed or held the old Connected
        // label, switching accounts resets state and hydrates the new account.
        tracker.reset(SignIn::Failed {
            error: "stale failure".into(),
        });
        plan.switch_account(&tracker, second.id().as_str())
            .await
            .unwrap();
        let (sign_in, _) = plan.snapshot(&tracker).await;
        assert_eq!(
            sign_in,
            SignIn::Connected {
                account: "second@example.com".into(),
            }
        );
    }

    #[test]
    fn google_stopped_returns_none_for_retry_later() {
        let retry = Refusal::new(
            Recovery::RetryLater,
            Some(429),
            None,
            None,
            String::new(),
            "Transient 429",
        );
        assert_eq!(google_stopped(&retry), None);

        let limit =
            Refusal::usage_limit(Some(429), None, String::new(), "Daily limit");
        let stopped = google_stopped(&limit).unwrap();
        assert_eq!(stopped.title, "Google AI Ultra daily limit reached");
        assert_eq!(stopped.action, Some(("Models".into(), StopAction::Models)));
    }
}
