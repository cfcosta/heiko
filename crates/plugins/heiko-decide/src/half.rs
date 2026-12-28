//! heiko-decide's host half: it keeps the TypeSafe key, and gives the plugins
//! that ask the decider a metered client while there is one (ADR 0045).

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_ui_plugin::{
    Group,
    HostHalf,
    PluginHost,
    PluginInfo,
    Provide,
    ScopedHostCx,
    decide::{KeyEdit, KeyWriter, Token},
};

use crate::{
    DEFAULT_MODEL,
    Decider,
    TypeSafe,
    metered::{Meter, Metered},
    ui::{Data, DecideUi, Stats},
};

/// The host half for heiko's registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecideHost;

/// A decider to ask in place of TypeSafe's, as if a key were saved: a host
/// value (`heiko_ui_plugin::Services::with`) for tests and the demo.
#[derive(Clone)]
pub struct Upstream(pub Arc<dyn Decider>);

pub struct Host {
    keys: Option<Arc<Keys>>,
    meter: Arc<Mutex<Meter>>,
}

/// An inaccessible or malformed credential never becomes an editable
/// empty slot. A supplied decider also has no writer.
struct Keys {
    path: PathBuf,
    saved: Mutex<Option<Token>>,
    writing: tokio::sync::Mutex<()>,
    refresh: Arc<dyn Fn() + Send + Sync>,
}

impl Keys {
    async fn open(cx: &ScopedHostCx) -> Option<Arc<Self>> {
        let path = cx.config_dir()?.join("typesafe-key");
        let saved = match tokio::fs::read_to_string(&path).await {
            Ok(raw) => Some(Token::parse(&raw).ok()?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(_) => return None,
        };
        Some(Arc::new(Self {
            path,
            saved: Mutex::new(saved),
            writing: Default::default(),
            refresh: cx.refresher(),
        }))
    }

    fn current(&self) -> Option<Token> {
        self.saved.lock().expect("key store").clone()
    }
}

impl KeyWriter for Keys {
    fn edit(
        &self,
        edit: KeyEdit,
    ) -> heiko_ui_plugin::registry::HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            let _writing = self.writing.lock().await;
            let next = match edit {
                KeyEdit::Add { value } => {
                    anyhow::ensure!(
                        self.current().is_none(),
                        "key already exists"
                    );
                    heiko_ai::files::write_private_async(
                        &self.path,
                        value.expose().as_bytes(),
                    )
                    .await?;
                    Some(value)
                }
                KeyEdit::Remove => {
                    anyhow::ensure!(
                        self.current().is_some(),
                        "key already absent"
                    );
                    tokio::fs::remove_file(&self.path).await?;
                    None
                }
            };
            *self.saved.lock().expect("key store") = next;
            (self.refresh)();
            Ok(())
        })
    }
}

impl Host {
    /// The decider to give, when there is one: the host's stand-in, else
    /// TypeSafe's with the saved key.
    fn decide(&self, upstream: Option<&Upstream>) -> Option<Arc<dyn Decider>> {
        let inner =
            upstream.map(|upstream| upstream.0.clone()).or_else(|| {
                let key = self.keys.as_ref()?.current()?;
                Some(Arc::new(TypeSafe::new(key.expose())) as Arc<dyn Decider>)
            })?;
        Some(Arc::new(Metered::new(inner, self.meter.clone())))
    }

    fn keyed(&self) -> bool {
        self.keys
            .as_ref()
            .is_some_and(|k| k.saved.lock().expect("key store").is_some())
    }
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        Ok(Self {
            keys: Keys::open(cx).await,
            meter: Arc::default(),
        })
    }
}

impl HostHalf for DecideHost {
    type Plugin = DecideUi;
    type Host = Host;

    async fn catalog(
        &self,
        host: &Host,
        cx: &ScopedHostCx,
        _: &(),
    ) -> PluginInfo {
        let given = cx.services.get::<Upstream>().is_some() || host.keyed();
        PluginInfo {
            description: if given {
                "Provides fast typed decisions via TypeSafe for automatic \
                 effort, context pruning, rules, and goals."
            } else {
                "Provides fast typed decisions via TypeSafe for automatic \
                 effort, context pruning, rules, and goals — add a TypeSafe \
                 key in Models to enable."
            }
            .into(),
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, cx: &ScopedHostCx) -> Data {
        let supplied = cx.services.get::<Upstream>().is_some();
        if !supplied && !host.keyed() {
            return if host.keys.is_some() {
                Data::Unconfigured
            } else {
                Data::Unreadable
            };
        }
        let stats = {
            let (model, requests, input_tokens, spent, failed, mut latencies) = {
                let meter = host.meter.lock().expect("not poisoned");
                (
                    meter.model.clone().unwrap_or_else(|| DEFAULT_MODEL.into()),
                    meter.requests,
                    meter.input_tokens,
                    meter.spent,
                    meter.failed,
                    meter.latencies_snapshot(),
                )
            };
            latencies.sort_unstable();
            let latency_p50_ms = latencies
                .get(latencies.len() / 2)
                .copied()
                .unwrap_or_default();
            Stats {
                model,
                requests,
                input_tokens,
                spent,
                latency_p50_ms,
                failed,
            }
        };
        if supplied {
            Data::Provided { stats }
        } else {
            Data::Configured { stats }
        }
    }

    fn provide(&self, host: &Host, services: &mut Provide<'_>) {
        if let Some(decide) = host.decide(services.get::<Upstream>()) {
            services.offer(crate::SERVICE, decide);
        }
        if services.get::<Upstream>().is_none()
            && let Some(keys) = &host.keys
        {
            services.offer(
                heiko_ui_plugin::services::names::DECIDE_KEY,
                keys.clone() as Arc<dyn KeyWriter>,
            );
        }
    }
}
