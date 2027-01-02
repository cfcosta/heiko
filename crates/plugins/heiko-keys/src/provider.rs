//! Every connection as one provider: a model says by its name which of
//! them answers.

use std::sync::{Arc, RwLock};

use futures_util::future::BoxFuture;
use heiko_ai::{
    keyed::{Connection, Keyed},
    llm::{Llm, LlmError, LlmSession, Settings},
    providers::{SoldModel, Tier, seller},
    refusal::Refusal,
};
use heiko_ui_plugin::{
    keys::NAME,
    provider::{
        Lapse,
        ModelOption,
        ModelTier,
        Provider,
        StopAction,
        Stopped,
        StoppingRecovery,
        SyncModels,
        refusal_stopped,
    },
};

use crate::half::Keys;

/// The clients stay until their connection changes: each remembers why its
/// provider last refused.
#[derive(Default)]
pub(crate) struct Clients(RwLock<Vec<Keyed>>);

impl Clients {
    pub fn replace(&self, connections: Vec<Connection>) {
        let clients = connections
            .into_iter()
            .map(|connection| Keyed::new(Arc::default(), connection))
            .collect();
        *self.0.write().expect("clients") = clients;
    }

    /// Puts `connection` in the place of the one with its name, or last.
    pub fn put(&self, connection: Connection) {
        let client = Keyed::new(Arc::default(), connection);
        let mut clients = self.0.write().expect("clients");
        let id = &client.connection().provider;
        match clients.iter().position(|c| &c.connection().provider == id) {
            Some(at) => clients[at] = client,
            None => clients.push(client),
        }
    }

    pub fn remove(&self, id: &str) {
        self.0
            .write()
            .expect("clients")
            .retain(|client| client.connection().provider != id);
    }

    fn read(&self) -> Vec<Keyed> {
        self.0.read().expect("clients").clone()
    }

    fn of(&self, model: &str) -> Option<Keyed> {
        let id = seller(model);
        self.0
            .read()
            .expect("clients")
            .iter()
            .find(|client| client.connection().provider == id)
            .cloned()
    }
}

fn option(connection: &Connection, model: &SoldModel) -> ModelOption {
    ModelOption {
        id: format!("{}:{}", connection.provider, model.id),
        name: Some(model.name.clone()),
        context: model.context,
        reasoning: !model.efforts.is_empty(),
        efforts: model.efforts.clone(),
        speeds: Vec::new(),
        provider: NAME.to_owned(),
        provider_label: connection.name.clone(),
        tier: model.tier.map(|tier| match tier {
            Tier::Fast => ModelTier::Fast,
            Tier::Balanced => ModelTier::Balanced,
            Tier::Deep => ModelTier::Deep,
        }),
    }
}

fn stopped(name: &str, refusal: &Refusal) -> Option<Stopped> {
    refusal_stopped(refusal, |stopping, refusal| {
        let (title, action) = match stopping {
            StoppingRecovery::SignInAgain
            | StoppingRecovery::EnablePlanUsage => (
                format!("{name} no longer accepts your key"),
                Some(("Models".to_owned(), StopAction::Models)),
            ),
            StoppingRecovery::UsageLimit => {
                (format!("Your {name} account is out of credit"), None)
            }
            StoppingRecovery::Restricted
            | StoppingRecovery::FixRequest
            | StoppingRecovery::FixClient => {
                (format!("{name} rejected the request"), None)
            }
        };
        (title, refusal.message.clone(), action)
    })
}

fn why(client: &Keyed) -> Option<Stopped> {
    stopped(&client.connection().name, &client.last_refusal()?)
}

impl Provider for Keys {
    fn label(&self) -> Option<String> {
        let names: Vec<String> = self
            .clients
            .read()
            .iter()
            .map(|client| client.connection().name.clone())
            .collect();
        (!names.is_empty()).then(|| names.join(" + "))
    }

    fn llm(&self) -> Option<Arc<dyn Llm>> {
        let clients = self.clients.read();
        (!clients.is_empty()).then(|| Arc::new(Router(clients)) as _)
    }

    fn models(&self) -> Vec<ModelOption> {
        self.clients
            .read()
            .iter()
            .flat_map(|client| {
                let connection = client.connection();
                connection
                    .models
                    .iter()
                    .map(|model| option(connection, model))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    fn owns_model(&self, model: &str) -> bool {
        self.clients.of(model).is_some()
    }

    fn stopped(&self) -> Option<Stopped> {
        self.clients.read().iter().find_map(why)
    }

    fn stopped_for(&self, model: &str) -> Option<Stopped> {
        why(&self.clients.of(model)?)
    }

    fn cache_lapse<'a>(&'a self, _: &'a str) -> Lapse<'a> {
        Box::pin(std::future::ready(None))
    }

    /// Only a server of the person's own gets new models while heiko runs.
    /// One that is off keeps the ones it had.
    fn sync_models<'a>(&'a self, _: &'a [String]) -> SyncModels<'a> {
        Box::pin(async { Ok(self.look_at_servers_again().await) })
    }
}

/// The connections as they were when the run asked.
struct Router(Vec<Keyed>);

impl Llm for Router {
    fn supports_output_token_limit(&self) -> bool {
        true
    }

    fn open(
        &self,
        settings: Settings,
    ) -> BoxFuture<'static, Result<Box<dyn LlmSession>, LlmError>> {
        let id = seller(&settings.model);
        let client = self
            .0
            .iter()
            .find(|client| client.connection().provider == id);
        match client {
            Some(client) => client.open(settings),
            None => {
                let message = format!(
                    "No provider you connected has the model {}. Pick \
                     another one on the Models page.",
                    settings.model
                );
                Box::pin(std::future::ready(Err(LlmError { message })))
            }
        }
    }
}
