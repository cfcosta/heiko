//! The scripted host and screen tests share typed catalog and session inputs.
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ai::responses::request::{ReasoningEffort as RE, Speed};
use heiko_ui_plugin::{OwnerId, RepoId};
use heiko_ui_state::{
    catalog::{Catalog, OwnerCatalog, Repo},
    models::{
        Effort,
        ModelChoice,
        ModelOption,
        ProviderAccess,
        UnreadyProvider,
    },
    update::HostUpdate,
    view::{Ending, Item, RunStatus, RunView},
};
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CatalogSeed {
    agent: Option<String>,
    signed_in: bool,
    pull_requests: bool,
    chatgpt_connected: bool,
    default_model: Option<String>,
    providers: Vec<ProviderAccess>,
    unready: Vec<UnreadyProvider>,
    models: Vec<Model>,
    owners: Option<OwnerCatalog>,
    repos: Vec<Checkout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Checkout {
    id: Option<String>,
    name: String,
    branch: Option<String>,
}

#[derive(Deserialize)]
struct Model {
    id: String,
    name: Option<String>,
    context: Option<u64>,
    provider: Option<String>,
    efforts: Option<Vec<RE>>,
    #[serde(default)]
    speeds: Vec<Speed>,
}

impl From<Model> for ModelOption {
    fn from(m: Model) -> Self {
        let provider = m.provider.unwrap_or_else(|| "openai".to_owned());
        let efforts = m
            .efforts
            .unwrap_or_else(|| vec![RE::Low, RE::Medium, RE::High, RE::Max]);
        Self {
            id: m.id,
            name: m.name,
            context: m.context.unwrap_or(200_000),
            reasoning: !efforts.is_empty(),
            speeds: m.speeds,
            efforts,
            provider_label: provider.clone(),
            provider,
            tier: None,
        }
    }
}

impl From<CatalogSeed> for Catalog {
    fn from(seed: CatalogSeed) -> Self {
        let mut catalog = Catalog {
            agent: seed.agent.unwrap_or_else(|| "coder".to_owned()),
            pull_requests: seed.pull_requests,
            owners: seed.owners,
            ..Default::default()
        };
        catalog.models.access.signed_in = seed.signed_in;
        catalog.models.access.providers = seed.providers;
        catalog.models.unready = seed.unready;
        if seed.chatgpt_connected {
            catalog.plugin_data.insert(
                heiko_chatgpt::NAME.into(),
                heiko_ui_plugin::PluginValue::typed(crate::chatgpt(
                    crate::connected(),
                )),
            );
        }
        catalog.models.options =
            seed.models.into_iter().map(ModelOption::from).collect();
        if let Some(first) = catalog.models.options.first() {
            let id = seed.default_model.unwrap_or_else(|| first.id.clone());
            catalog.models.settings.set_default(
                &catalog.agent,
                ModelChoice::new(id, Effort::default()),
            );
        }
        for checkout in seed.repos {
            let mut repo = Repo::new(checkout.name, "");
            if let Some(id) = checkout.id {
                repo.id = RepoId(id);
            }
            repo.trunk = checkout.branch;
            catalog.repos.push(repo);
        }
        catalog
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSeed {
    id: RunId,
    title: String,
    project: OwnerId,
    checkout: Option<RepoId>,
    agent: Option<String>,
    model: Option<String>,
    prompt: Option<String>,
    #[serde(default)]
    status: Status,
    ending: Option<Ending>,
    request: Option<heiko_ui_state::RequestId>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Status {
    #[default]
    Running,
    Waiting,
    Done,
    Cancelled,
}

impl From<SessionSeed> for HostUpdate {
    fn from(seed: SessionSeed) -> Self {
        let mut view = RunView::new(
            seed.id,
            seed.title,
            seed.agent.unwrap_or_else(|| "coder".into()),
            seed.model.unwrap_or_else(|| "gpt-6.2-sol".into()),
        );
        view.project = seed.project;
        view.checkout = seed.checkout;
        view.ending = seed.ending;
        if let Some(prompt) = seed.prompt {
            view.items.push(Item::User(prompt));
        }
        view.status = match seed.status {
            Status::Running => RunStatus::Running,
            Status::Waiting => {
                view.items.push(Item::Text("Unread reply".into()));
                view.items.push(Item::TurnEnd { turn: 0 });
                RunStatus::Finished(StopReason::Stop)
            }
            Status::Done => RunStatus::Finished(StopReason::Stop),
            Status::Cancelled => RunStatus::Finished(StopReason::Cancelled),
        };
        match seed.request {
            Some(request) => Self::started(view, request),
            None => Self::Run(Box::new(view)),
        }
    }
}
