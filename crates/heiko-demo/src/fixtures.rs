//! The scripted host and screen tests share one catalog format.
use heiko_ai::responses::request::{ReasoningEffort as RE, Speed};
use heiko_ui_state::{
    catalog::{Catalog, OwnerCatalog, Repo},
    models::{
        Effort,
        ModelChoice,
        ModelOption,
        ProviderAccess,
        UnreadyProvider,
    },
    view::RunView,
};
use serde::Deserialize;
use serde_json::Value;

#[derive(Default, Deserialize)]
#[serde(default)]
struct Seed {
    agent: Option<String>,
    signed_in: bool,
    pull_requests: bool,
    chatgpt_connected: bool,
    default_model: Option<String>,
    providers: Vec<ProviderAccess>,
    unready: Vec<UnreadyProvider>,
    models: Vec<Model>,
    projects: Vec<Owner>,
    repos: Vec<Checkout>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    id: heiko_ui_plugin::OwnerId,
    name: Option<String>,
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

pub fn catalog(spec: &Value) -> Result<Catalog, String> {
    let seed = Seed::deserialize(spec)
        .map_err(|e| format!("invalid catalog fixture: {e}"))?;
    let mut catalog = Catalog {
        agent: seed.agent.unwrap_or_else(|| "coder".to_owned()),
        pull_requests: seed.pull_requests,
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
    if !seed.projects.is_empty() {
        catalog.owners =
            Some(OwnerCatalog::new(seed.projects.into_iter().map(|owner| {
                (owner.id, owner.name.unwrap_or_else(|| owner.id.to_string()))
            })));
    }
    for checkout in seed.repos {
        let mut repo = Repo::new(checkout.name, "");
        if let Some(id) = checkout.id {
            repo.id = heiko_ui_plugin::RepoId(id);
        }
        repo.trunk = checkout.branch;
        catalog.repos.push(repo);
    }
    Ok(catalog)
}

pub fn set_origin(view: &mut RunView, spec: &Value) -> Result<(), String> {
    if let Some(owner) = spec.get("project") {
        view.project = heiko_ui_plugin::OwnerId::deserialize(owner)
            .map_err(|e| format!("invalid session owner: {e}"))?;
    }
    view.checkout = spec["checkout"]
        .as_str()
        .map(|id| heiko_ui_plugin::RepoId(id.to_owned()));
    Ok(())
}
