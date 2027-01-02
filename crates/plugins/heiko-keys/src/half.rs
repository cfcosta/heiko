//! The host half: tries a key, keeps it, and gives runs its models.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::anyhow;
use heiko_ai::{
    keyed::{
        Local,
        server::{self, Server},
    },
    providers::{self, Provider},
};
use heiko_ui_plugin::{
    Group,
    HostHalf,
    PluginHost,
    PluginInfo,
    Provide,
    ScopedHostCx,
    credentials::KeyValue,
    keys::{Act, Attempt, Connect, Data, Found, KeyWriter, Place, To},
    provider::PROVIDER,
    registry::HostFuture,
    services::names,
    slots::Fills,
};

use crate::{
    Computer,
    KeysUi,
    LocalServer,
    ThisComputer,
    provider::Clients,
    saved::{File, Saved, filled},
};

/// A server on this computer answers at once or is not there.
const LOOK: Duration = Duration::from_secs(2);
/// The person waits for this one, and it may be far.
const CONNECT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, Default)]
pub struct KeysHost;

pub struct Host(Arc<Keys>);

pub(crate) struct Keys {
    computer: Arc<dyn Computer>,
    /// None: the file is there and cannot be read, so nothing may replace
    /// it.
    file: Option<File>,
    pub clients: Clients,
    shown: Mutex<Shown>,
    /// One change at a time. Held across the check, so two attempts cannot
    /// save over each other.
    saved: tokio::sync::Mutex<Vec<Saved>>,
    refresh: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct Shown {
    data: Data,
    /// What [`Place::Running`] stands for.
    servers: Vec<(LocalServer, Server)>,
}

impl Keys {
    async fn open(cx: &ScopedHostCx) -> Self {
        let computer = cx
            .services
            .get::<Arc<dyn Computer>>()
            .cloned()
            .unwrap_or_else(|| Arc::new(ThisComputer));
        let (file, saved) = File::open(cx.config_dir()).await;
        let keys = Self {
            file,
            clients: Clients::default(),
            shown: Mutex::default(),
            saved: tokio::sync::Mutex::new(saved.clone()),
            refresh: cx.refresher(),
            computer,
        };
        keys.clients.replace(
            saved
                .iter()
                .filter_map(|one| one.connection(&*keys.computer))
                .collect(),
        );
        keys.show(|shown| shown.data.connected = connected(&saved));
        keys
    }

    fn data(&self) -> Data {
        self.shown.lock().expect("shown").data.clone()
    }

    fn show(&self, change: impl FnOnce(&mut Shown)) {
        change(&mut self.shown.lock().expect("shown"));
        (self.refresh)();
    }

    fn named(&self, to: &To) -> (Option<String>, String) {
        match to {
            To::Provider { id, .. } => {
                let name = providers::provider(id)
                    .map_or_else(|| id.clone(), |p| p.name.clone());
                (Some(id.clone()), name)
            }
            To::Server { name, .. } => (None, name.trim().to_owned()),
        }
    }

    /// Tries `candidate`, and keeps it if it works. What went wrong is for
    /// the person, and stays on the page.
    async fn attempt(
        &self,
        id: Option<String>,
        name: String,
        candidate: impl AsyncFnOnce(&[Saved]) -> Result<Saved, String>,
    ) -> Result<(), String> {
        let attempt = |error| {
            Some(Attempt {
                id: id.clone(),
                name: name.clone(),
                error,
            })
        };
        let mut saved = self.saved.lock().await;
        self.show(|shown| shown.data.attempt = attempt(None));
        let tried = async {
            let new = candidate(&saved).await?;
            let connection = new
                .connection(&*self.computer)
                .ok_or("This address is not complete.")?;
            let mut next = saved.clone();
            match next.iter().position(|one| one.id() == new.id()) {
                Some(at) => next[at] = new,
                None => next.push(new),
            }
            self.write(&next).await?;
            *saved = next;
            self.clients.put(connection);
            Ok(())
        }
        .await;
        self.show(|shown| match &tried {
            Ok(()) => {
                shown.data.attempt = None;
                shown.data.connected = connected(&saved);
                let data = &mut shown.data;
                data.found.retain(|found| {
                    data.connected.iter().all(|one| one.id != found.id)
                });
            }
            Err(error) => {
                shown.data.attempt = attempt(Some(String::clone(error)));
            }
        });
        tried
    }

    async fn write(&self, saved: &[Saved]) -> Result<(), String> {
        let file = self.file.as_ref().ok_or(
            "heiko cannot read its own file of keys, so it will not write \
             over it.",
        )?;
        file.write(saved).await.map_err(|error| {
            format!("The key works, but heiko could not save it: {error}")
        })
    }

    async fn connect(&self, connect: Connect) -> Result<(), String> {
        let (id, name) = self.named(&connect.to);
        let key = connect.key;
        self.attempt(id, name, async |saved| match connect.to {
            To::Provider { id, fields } => {
                let key = key.ok_or("Enter a key.")?;
                self.try_provider(id, fields, key).await
            }
            To::Server { name, address } => {
                try_server(&name, &address, key, saved).await
            }
        })
        .await
    }

    async fn try_provider(
        &self,
        id: String,
        fields: BTreeMap<String, String>,
        key: KeyValue,
    ) -> Result<Saved, String> {
        let provider = providers::provider(&id)
            .ok_or("heiko does not know this provider.")?;
        if filled(provider, &self.computer.address(provider), &fields).is_none()
        {
            let labels: Vec<_> =
                provider.fields.iter().map(|f| f.label.as_str()).collect();
            return Err(format!("Check the {}.", labels.join(" and ")));
        }
        let saved = Saved::Provider {
            id,
            key: key.expose().to_owned(),
            fields,
        };
        let connection = saved
            .connection(&*self.computer)
            .ok_or("This address is not complete.")?;
        connection.check().await?;
        Ok(saved)
    }

    /// What is on this computer and not connected yet.
    async fn look(&self) {
        let running = self.computer.servers().into_iter().map(async |local| {
            let url = server::address(&local.address).ok()?;
            let server = server::look(&Local, &url, None, LOOK).await.ok()?;
            Some((local, server))
        });
        let servers: Vec<(LocalServer, Server)> =
            futures_util::future::join_all(running)
                .await
                .into_iter()
                .flatten()
                .collect();
        let variables = providers::providers().iter().filter_map(|provider| {
            let (variable, ..) = self.in_environment(provider)?;
            Some(Found {
                id: provider.id.clone(),
                name: provider.name.clone(),
                place: Place::Variable {
                    variable: variable.to_owned(),
                },
            })
        });
        let found: Vec<Found> = variables
            .chain(servers.iter().map(|(local, server)| Found {
                id: local.id.clone(),
                name: local.name.clone(),
                place: Place::Running {
                    models: server.models.len() as u32,
                },
            }))
            .collect();
        self.show(|shown| {
            shown.servers = servers;
            let connected = &shown.data.connected;
            shown.data.found = found
                .into_iter()
                .filter(|one| connected.iter().all(|had| had.id != one.id))
                .collect();
        });
    }

    fn in_environment<'a>(
        &self,
        provider: &'a Provider,
    ) -> Option<(&'a str, KeyValue, BTreeMap<String, String>)> {
        let (variable, key) = provider.env.iter().find_map(|name| {
            let value = self.computer.variable(name)?;
            Some((name.as_str(), KeyValue::parse(&value).ok()?))
        })?;
        let fields = provider
            .fields
            .iter()
            .map(|field| {
                let value = self.computer.variable(&field.name)?;
                Some((field.name.clone(), value))
            })
            .collect::<Option<_>>()?;
        Some((variable, key, fields))
    }

    async fn use_found(&self, id: String) -> Result<(), String> {
        let running = self
            .shown
            .lock()
            .expect("shown")
            .servers
            .iter()
            .find(|(local, _)| local.id == id)
            .cloned();
        if let Some((local, server)) = running {
            let saved = Saved::Server {
                id: local.id,
                name: local.name.clone(),
                url: server.url,
                key: None,
                models: server.models,
            };
            return self
                .attempt(Some(id), local.name, async |_| Ok(saved))
                .await;
        }
        let provider = providers::provider(&id)
            .ok_or("heiko does not know this provider.")?;
        self.attempt(Some(id.clone()), provider.name.clone(), async |_| {
            let (_, key, fields) = self
                .in_environment(provider)
                .ok_or("This key is no longer in heiko's environment.")?;
            self.try_provider(id, fields, key).await
        })
        .await
    }

    /// Whether any of them has other models now.
    pub async fn look_at_servers_again(&self) -> bool {
        let before = self.saved.lock().await.clone();
        let looks = before.iter().filter_map(|one| match one {
            Saved::Server { url, key, .. } => Some(async move {
                let found =
                    server::look(&Local, url, key.as_deref(), CONNECT).await;
                Some((url.clone(), found.ok()?.models))
            }),
            Saved::Provider { .. } => None,
        });
        let found = futures_util::future::join_all(looks).await;
        // Connected, changed or removed meanwhile: only the same server
        // takes what was found.
        let mut saved = self.saved.lock().await;
        let mut next = saved.clone();
        let mut changed = Vec::new();
        for (at, one) in next.iter_mut().enumerate() {
            if let Saved::Server { url, models, .. } = one
                && let Some((_, now)) =
                    found.iter().flatten().find(|(from, _)| from == url)
                && now != models
            {
                models.clone_from(now);
                changed.push(at);
            }
        }
        if changed.is_empty() || self.write(&next).await.is_err() {
            return false;
        }
        for at in changed {
            if let Some(connection) = next[at].connection(&*self.computer) {
                self.clients.put(connection);
            }
        }
        *saved = next;
        self.show(|shown| shown.data.connected = connected(&saved));
        true
    }

    async fn remove(&self, id: &str) -> Result<(), String> {
        let mut saved = self.saved.lock().await;
        let mut next = saved.clone();
        next.retain(|one| one.id() != id);
        if next.len() == saved.len() {
            return Ok(());
        }
        self.write(&next).await?;
        *saved = next;
        self.clients.remove(id);
        self.show(|shown| shown.data.connected = connected(&saved));
        Ok(())
    }
}

fn connected(saved: &[Saved]) -> Vec<heiko_ui_plugin::keys::Connected> {
    saved.iter().filter_map(Saved::shown).collect()
}

async fn try_server(
    name: &str,
    address: &str,
    key: Option<KeyValue>,
    saved: &[Saved],
) -> Result<Saved, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Give this server a name.".into());
    }
    let url = server::address(address).map_err(|e| e.to_string())?;
    let key = key.map(|key| key.expose().to_owned());
    let server = server::look(&Local, &url, key.as_deref(), CONNECT)
        .await
        .map_err(|e| e.to_string())?;
    Ok(Saved::Server {
        id: server_id(name, &server, saved),
        name: name.to_owned(),
        url: server.url,
        key,
        models: server.models,
    })
}

/// The prefix of a server's models. The same address keeps the one it has;
/// another never takes one in use.
fn server_id(name: &str, server: &Server, saved: &[Saved]) -> String {
    let same = saved.iter().find(
        |one| matches!(one, Saved::Server { url, .. } if *url == server.url),
    );
    if let Some(same) = same {
        return same.id().to_owned();
    }
    let mut slug: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(40)
        .collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug = match slug.trim_matches('-') {
        "" => "server",
        slug => slug,
    };
    let taken = |id: &str| {
        ["chatgpt", "openrouter", "google-plan", "ollama", "lmstudio"]
            .contains(&id)
            || providers::provider(id).is_some()
            || saved.iter().any(|one| one.id() == id)
    };
    std::iter::once(slug.to_owned())
        .chain((2..).map(|n| format!("{slug}-{n}")))
        .find(|id| !taken(id))
        .expect("numbers do not run out")
}

impl KeyWriter for Keys {
    fn connect(&self, connect: Connect) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            Keys::connect(self, connect).await.map_err(|e| anyhow!(e))
        })
    }
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        Ok(Self(Arc::new(Keys::open(cx).await)))
    }
}

impl HostHalf for KeysHost {
    type Plugin = KeysUi;
    type Host = Host;

    fn fill(&self, host: &Host, fills: &mut Fills) {
        fills.fill(
            &PROVIDER,
            host.0.clone() as Arc<dyn heiko_ui_plugin::provider::Provider>,
        );
    }

    async fn catalog(
        &self,
        host: &Host,
        _: &ScopedHostCx,
        _: &(),
    ) -> PluginInfo {
        let summary = "Runs agents on any model provider that takes an API \
                       key, and on model servers of your own";
        PluginInfo {
            description: if host.0.data().connected.is_empty() {
                format!("{summary} — connect one on the Models screen.")
            } else {
                format!("{summary}.")
            },
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _: &ScopedHostCx) -> Data {
        host.0.data()
    }

    async fn act(
        &self,
        host: &Host,
        action: serde_json::Value,
        _: &ScopedHostCx,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let keys = &host.0;
        match serde_json::from_value::<Act>(action)? {
            Act::Look => keys.look().await,
            // Why it failed is on the page.
            Act::Use { id } => drop(keys.use_found(id).await),
            Act::Remove { id } => {
                keys.remove(&id).await.map_err(|e| anyhow!(e))?;
            }
            Act::Dismiss => keys.show(|shown| shown.data.attempt = None),
        }
        Ok(None)
    }

    fn provide(&self, host: &Host, services: &mut Provide<'_>) {
        services
            .offer(names::PROVIDER_KEYS, host.0.clone() as Arc<dyn KeyWriter>);
    }
}
