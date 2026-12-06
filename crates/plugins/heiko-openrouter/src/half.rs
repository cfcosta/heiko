//! heiko-openrouter's host half: fills `heiko.provider` with OpenRouter's
//! stateless Responses API client from saved OAuth PKCE sign-ins.

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_agent::plugin::Plugin;
use heiko_ai::{
    llm::Llm,
    openrouter::{
        AccountId,
        CREDITS_URL,
        Loopback,
        OpenRouter,
        OpenRouterAuth,
        SignedIn,
        Store,
        parse_callback,
    },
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

    async fn saved(&self) -> Option<Store> {
        let dir = self.provider.config.as_ref()?.join("openrouter");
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

    async fn sign_in(&self) -> Result<(), String> {
        let auth = self.auth().await?;
        let loopback = Loopback::bind().await.map_err(|e| e.to_string())?;
        let attempt = auth.begin_sign_in(&loopback.redirect_uri());
        let (paste, pasted) = oneshot::channel::<String>();
        let (cancel, cancelled) = oneshot::channel::<()>();
        let url = attempt.url.as_str().to_owned();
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
                let code = tokio::select! {
                    res = loopback.wait_for_code() => {
                        res.map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?
                    }
                    Ok(url) = pasted => {
                        parse_callback(&url).map_err(|e| e.to_string())?
                    }
                    _ = cancelled => return Err(CANCELLED.to_owned()),
                };
                auth.exchange(&code, &attempt.pkce)
                    .await
                    .map_err(|e| e.to_string())
            }
            .await;
            let next = match done {
                Err(error) if error == CANCELLED => return,
                Err(error) => SignIn::Failed { error },
                Ok(signed_in) => SignIn::Connected {
                    account: signed_in.account.label,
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
        let auth = OpenRouterAuth::new(store);
        auth.sign_out(&account).await.map_err(|e| e.to_string())?;
        self.provider.client.lock().expect("not poisoned").take();
        {
            let mut state = self.state.lock().expect("not poisoned");
            state.pending.take();
            state.sign_in = SignIn::None;
        }
        self.cx.refresh();
        Ok(())
    }

    async fn switch(&self, account: &str) -> Result<(), String> {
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
            .filter(heiko_ai::openrouter::AccountRecord::is_signed_in)
            .ok_or("that OpenRouter account is not signed in")?;
        store
            .set_active(Some(&record.id))
            .await
            .map_err(|e| e.to_string())?;
        self.provider.client.lock().expect("not poisoned").take();
        {
            let mut state = self.state.lock().expect("not poisoned");
            state.sign_in = SignIn::None;
        }
        self.cx.refresh();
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
                "Runs agents through OpenRouter".into()
            } else {
                "Runs agents through OpenRouter: sign in on the Models screen"
                    .into()
            },
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _cx: &HostCx) -> Data {
        let sign_in = host.state.lock().expect("not poisoned").sign_in.clone();
        let accounts = host.accounts().await;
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
    client: Mutex<Option<(AccountId, OpenRouter)>>,
}

impl Plan {
    fn account(&self) -> Option<AccountId> {
        plan_account(self.config.as_deref()?)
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
        let client = OpenRouter::new(OpenRouterAuth::new(store), account.clone());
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
                "Sign in to OpenRouter again".to_owned(),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            Recovery::UsageLimit => (
                "OpenRouter credits exhausted".to_owned(),
                Some((
                    "Add credits".to_owned(),
                    StopAction::Open(CREDITS_URL.to_owned()),
                )),
            ),
            Recovery::RetryLater => (
                "OpenRouter rate limit reached".to_owned(),
                None,
            ),
            Recovery::Restricted
            | Recovery::FixRequest
            | Recovery::FixClient => {
                ("OpenRouter rejected the request".to_owned(), None)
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
