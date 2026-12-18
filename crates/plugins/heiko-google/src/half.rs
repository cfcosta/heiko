//! heiko-google's host half: fills `heiko.provider` with the Gemini
//! Interactions per-user-quota client from saved Google AI Ultra sign-ins.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use heiko_ai::{
    google::{
        AccountId,
        AccountStore,
        CONNECTIONS_URL,
        Google,
        GoogleAuth,
        Loopback,
        OAuthClientConfig,
        Revocation,
        Store,
        UPGRADE_URL,
    },
    llm::Llm,
    refusal::Refusal,
};
use heiko_ui_plugin::{
    ScopedHostCx,
    provider::{
        AccountClientCache,
        Lapse,
        ModelOption,
        OAuthBackend,
        OAuthHost,
        OAuthHostHalf,
        OAuthPlan,
        Provider,
        StopAction,
        Stopped,
        StoppingRecovery,
        await_oauth_callback,
        refusal_stopped,
    },
};
use serde_json::Value;

use crate::{
    LABEL,
    plan_account,
    plan_models,
    ui::{Act, Data, GoogleUi, SignIn},
};

/// The host half for heiko's registry.
pub type GoogleHost = OAuthHostHalf<GoogleBackend>;
#[allow(non_upper_case_globals)]
pub const GoogleHost: GoogleHost = OAuthHostHalf::new();

#[derive(Debug, Clone, Copy, Default)]
pub struct GoogleBackend;

async fn google_auth(
    host: &OAuthHost<Plan, SignIn>,
) -> Result<GoogleAuth, String> {
    let config = host
        .provider
        .config
        .as_ref()
        .ok_or("this host keeps no sign-ins")?;
    let client = OAuthClientConfig::from_env().map_err(|e| e.to_string())?;
    let store = Store::open_async(config.join("google"))
        .await
        .map_err(|e| e.to_string())?;
    Ok(GoogleAuth::new(store, client))
}

async fn sign_in(
    host: &OAuthHost<Plan, SignIn>,
    force_consent: bool,
) -> Result<(), String> {
    let auth = google_auth(host).await?;
    let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
    let attempt = auth
        .start_sign_in(loopback.redirect_uri(), None, force_consent)
        .await;
    let url = attempt.url().to_owned();
    let provider = host.provider.clone();
    host.spawn_sign_in(
        url.clone(),
        SignIn::Waiting { url },
        move |pasted, cancelled| async move {
            let callback = match await_oauth_callback(
                loopback.wait(&attempt),
                pasted,
                cancelled,
                |url| attempt.callback(url),
            )
            .await
            {
                Ok(Some(cb)) => cb,
                Ok(None) => return None,
                Err(error) => {
                    provider.forget();
                    return Some(SignIn::Failed { error });
                }
            };
            let next = match auth.finish_sign_in(&attempt, &callback).await {
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.label,
                },
                Err(error) => SignIn::Failed {
                    error: error.to_string(),
                },
            };
            provider.forget();
            Some(next)
        },
    );
    Ok(())
}

async fn sign_out(host: &OAuthHost<Plan, SignIn>) -> Result<(), String> {
    let Some((store, account)) = host.provider.active_saved().await else {
        return Ok(());
    };
    let client = OAuthClientConfig::from_env()
        .unwrap_or_else(|_| OAuthClientConfig::new("", ""));
    let auth = GoogleAuth::new(store, client);
    let revocation =
        auth.sign_out(&account).await.map_err(|e| e.to_string())?;
    host.provider.forget();
    let next = match revocation {
        Revocation::Revoked => SignIn::None,
        Revocation::Unconfirmed { .. } => SignIn::Failed {
            error: format!(
                "Signed out locally, but Google did not confirm \
                 revocation. You can remove access at {CONNECTIONS_URL}."
            ),
        },
    };
    host.set(next);
    Ok(())
}

impl OAuthBackend for GoogleBackend {
    type Plugin = GoogleUi;
    type Provider = Plan;
    type SignIn = SignIn;

    const CATALOG_SUMMARY: &'static str =
        "Runs agents using your Google AI Ultra plan";

    fn build_provider(cx: &ScopedHostCx) -> Plan {
        Plan::new(cx.config_dir().map(ToOwned::to_owned))
    }

    async fn is_signed_in(provider: &Plan) -> bool {
        provider.account().is_some()
    }

    async fn data(host: &OAuthHost<Plan, SignIn>, _cx: &ScopedHostCx) -> Data {
        let (sign_in, accounts) = host.snapshot().await;
        Data {
            sign_in,
            accounts,
            configured: OAuthClientConfig::from_env().is_ok(),
        }
    }

    async fn act(
        host: &OAuthHost<Plan, SignIn>,
        action: Value,
        _cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        match serde_json::from_value::<Act>(action)? {
            Act::SignIn { force_consent } => {
                host.settle(sign_in(host, force_consent).await);
            }
            Act::Callback { url } => host.paste(url),
            Act::Cancel => host.cancel(SignIn::None),
            Act::Switch { account } => {
                host.settle(host.switch(&account).await);
            }
            Act::SignOut => host.settle(sign_out(host).await),
        }
        Ok(None)
    }
}

pub struct Plan {
    config: Option<PathBuf>,
    client: AccountClientCache<AccountId, Google>,
}

impl Plan {
    fn new(config: Option<PathBuf>) -> Self {
        Self {
            config,
            client: AccountClientCache::new(),
        }
    }

    fn client(&self) -> Option<Google> {
        let account = self.account()?;
        self.client.get_or_try_init(account, |account| {
            let oauth = OAuthClientConfig::from_env().ok()?;
            let store = Store::at(self.config.as_ref()?.join("google"));
            Some(Google::new(GoogleAuth::new(store, oauth), account.clone()))
        })
    }
}

impl OAuthPlan for Plan {
    type Store = Store;

    const DIR: &'static str = "google";
    const SERVICE: &'static str = "Google";

    fn config(&self) -> Option<&Path> {
        self.config.as_deref()
    }

    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
    }

    fn forget(&self) {
        self.client.clear();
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
    use heiko_ai::google::{
        AccountRecord,
        DpopBinding,
        DpopKey,
        SCOPES,
        SavedAccount,
        Tokens,
    };
    use heiko_ui_plugin::provider::OAuthSignInTracker;

    use super::*;
    use crate::ui::Account;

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
        store.save(&first).await.unwrap();
        store.save(&second).await.unwrap();
        store.set_active(&first.id()).await.unwrap();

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
            "no saved Google accounts to switch to"
        );

        let store = Store::open_async(dir.path().join("google")).await.unwrap();
        let first = signed_record("sub-1", "a-first");
        let mut second = signed_record("sub-2", "b-second");
        second.tokens = None;
        store.save(&first).await.unwrap();
        store.save(&second).await.unwrap();
        store.set_active(&first.id()).await.unwrap();
        assert_eq!(
            plan.switch_account(&tracker, "not/an/id")
                .await
                .unwrap_err(),
            "invalid Google account id"
        );
        for id in ["unknown", second.id().as_str()] {
            assert_eq!(
                plan.switch_account(&tracker, id).await.unwrap_err(),
                "that Google account is not signed in"
            );
        }
        let mut accounts = plan.accounts().await;
        accounts.sort_by(|a, b| a.label.cmp(&b.label));
        assert_eq!(
            accounts,
            vec![
                Account {
                    id: first.id().to_string(),
                    label: "a-first".into(),
                    signed_in: true,
                    active: true,
                },
                Account {
                    id: second.id().to_string(),
                    label: "b-second".into(),
                    signed_in: false,
                    active: false,
                },
            ]
        );
    }
}
