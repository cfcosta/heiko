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
    retry::Recovery,
};
use heiko_ui_plugin::{
    Group,
    HostCx,
    HostHalf,
    PluginHost,
    PluginInfo,
    RunCtx,
    provider::{Lapse, ModelOption, PROVIDER, Provider, StopAction, Stopped},
    slots::Fills,
};
use serde_json::Value;
use tokio::sync::oneshot;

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
    state: Arc<Mutex<SignInState>>,
}

#[derive(Default)]
struct SignInState {
    sign_in: SignIn,
    pending: Option<Pending>,
    attempts: u64,
}

struct Pending {
    attempt: u64,
    paste: Option<oneshot::Sender<String>>,
    _cancel: oneshot::Sender<()>,
}

const CANCELLED: &str = "sign-in cancelled";

fn finished(pending: &mut Option<Pending>, attempt: u64) -> bool {
    if pending
        .as_ref()
        .is_some_and(|waiting| waiting.attempt == attempt)
    {
        pending.take();
        true
    } else {
        false
    }
}

impl PluginHost for Host {
    async fn new(cx: &HostCx) -> anyhow::Result<Self> {
        Ok(Self {
            provider: Arc::new(Plan {
                config: cx.config_dir().map(ToOwned::to_owned),
                client: Mutex::new(None),
            }),
            cx: cx.clone(),
            state: Arc::default(),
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

    async fn saved(&self) -> Option<Store> {
        let dir = self.provider.config.as_ref()?.join("google");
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

    async fn sign_in(&self, force_consent: bool) -> Result<(), String> {
        let auth = self.auth().await?;
        let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
        let attempt = auth
            .start_sign_in(loopback.redirect_uri(), None, force_consent)
            .await;
        let (paste, pasted) = oneshot::channel::<String>();
        let (cancel, cancelled) = oneshot::channel::<()>();
        let url = attempt.url().to_owned();
        let number = {
            let mut state = self.state.lock().expect("not poisoned");
            state.attempts += 1;
            let number = state.attempts;
            state.pending = Some(Pending {
                attempt: number,
                paste: Some(paste),
                _cancel: cancel,
            });
            state.sign_in = SignIn::Waiting { url: url.clone() };
            number
        };
        self.cx.open_url(url);
        self.cx.refresh();

        let (state_lock, cx, provider) =
            (self.state.clone(), self.cx.clone(), self.provider.clone());
        self.cx.runtime.spawn(async move {
            let done: Result<SignedIn, String> = async {
                let callback = tokio::select! {
                    callback = loopback.wait(&attempt) => callback,
                    Ok(url) = pasted => attempt.callback(&url),
                    _ = cancelled => return Err(CANCELLED.to_owned()),
                };
                let callback = callback.map_err(|e| e.to_string())?;
                auth.finish_sign_in(&attempt, &callback)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let next = match done {
                Err(error) if error == CANCELLED => return,
                Err(error) => SignIn::Failed { error },
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.label,
                },
            };
            provider.client.lock().expect("not poisoned").take();
            {
                let mut state = state_lock.lock().expect("not poisoned");
                if !finished(&mut state.pending, number) {
                    return;
                }
                state.sign_in = next;
            }
            cx.refresh();
        });
        Ok(())
    }

    async fn sign_out(&self) -> Result<(), String> {
        let Some(store) = self.saved().await else {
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
        self.provider.client.lock().expect("not poisoned").take();
        {
            let mut state = self.state.lock().expect("not poisoned");
            state.pending.take();
            state.sign_in = match revocation {
                Revocation::Revoked => SignIn::None,
                Revocation::Unconfirmed { .. } => SignIn::Failed {
                    error: format!(
                        "Signed out locally, but Google did not confirm \
                         revocation. You can remove access at {CONNECTIONS_URL}."
                    ),
                },
            };
        }
        self.cx.refresh();
        Ok(())
    }

    async fn switch(&self, account: &str) -> Result<(), String> {
        let store = self
            .saved()
            .await
            .ok_or("no saved Google accounts to switch to")?;
        let id =
            AccountId::parse(account).ok_or("invalid Google account id")?;
        store
            .set_active_async(&id)
            .await
            .map_err(|e| e.to_string())?;
        self.provider.client.lock().expect("not poisoned").take();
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
                "Runs agents on your Google AI Ultra plan".into()
            } else {
                "Runs agents on your Google AI Ultra plan: sign in on the \
                 Models screen"
                    .into()
            },
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _cx: &HostCx) -> Data {
        let sign_in = host.state.lock().expect("not poisoned").sign_in.clone();
        let accounts = host.accounts().await;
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
                    let mut state = host.state.lock().expect("not poisoned");
                    state.pending.take();
                    state.sign_in = SignIn::Failed { error };
                    host.cx.refresh();
                }
            }
            Act::Callback { url } => {
                let paste = host
                    .state
                    .lock()
                    .expect("not poisoned")
                    .pending
                    .as_mut()
                    .and_then(|p| p.paste.take());
                if let Some(paste) = paste {
                    let _ = paste.send(url);
                }
            }
            Act::Cancel => {
                let mut state = host.state.lock().expect("not poisoned");
                state.pending.take();
                state.sign_in = SignIn::None;
                host.cx.refresh();
            }
            Act::Switch { account } => {
                if let Err(error) = host.switch(&account).await {
                    let mut state = host.state.lock().expect("not poisoned");
                    state.sign_in = SignIn::Failed { error };
                    host.cx.refresh();
                }
            }
            Act::SignOut => {
                if let Err(error) = host.sign_out().await {
                    let mut state = host.state.lock().expect("not poisoned");
                    state.sign_in = SignIn::Failed { error };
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
    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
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
        let refusal = self.client()?.last_refusal()?;
        let (title, action) = match refusal.recovery {
            Recovery::SignInAgain | Recovery::EnablePlanUsage => (
                "Sign in to Google again".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            Recovery::UsageLimit => (
                "Google AI Ultra daily limit reached".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            Recovery::Restricted => (
                "Google AI Ultra plan required".to_owned(),
                Some((
                    "Upgrade plan".to_owned(),
                    StopAction::Open(UPGRADE_URL.to_owned()),
                )),
            ),
            Recovery::FixRequest
            | Recovery::RetryLater
            | Recovery::FixClient => {
                ("Google rejected the request".to_owned(), None)
            }
        };
        Some(Stopped {
            title,
            message: refusal.message,
            action,
        })
    }

    fn cache_lapse<'a>(&'a self, _path: &'a str) -> Lapse<'a> {
        Box::pin(async { None })
    }
}
