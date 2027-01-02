//! The providers heiko reaches with an API key, and who sells a model
//! (ADR 0098).
//!
//! The table ships in `data/model-providers.json`, made from
//! [models.dev](https://models.dev) by `scripts/update-model-providers.py`.
//! Inside heiko, such a model is named `provider:model`: many sell the same
//! model, and the person chose who to pay.

use std::sync::LazyLock;

use serde::{Deserialize, Deserializer, Serialize};

use crate::request::ReasoningEffort;

const PROVIDERS_JSON: &str = include_str!("../data/model-providers.json");

/// How a provider is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WireFormat {
    /// `POST /chat/completions`, what most providers answer.
    Chat,
    /// OpenAI's `POST /responses`.
    Responses,
    /// Anthropic's `POST /messages`.
    Messages,
}

/// The kind of job a provider's model is picked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Fast,
    Balanced,
    Deep,
}

/// Something an address needs besides the key, as `${name}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AddressField {
    pub name: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub wire: WireFormat,
    /// Without a trailing slash. May hold `${name}` of a field.
    pub url: String,
    /// The provider's page about its models and keys.
    pub keys: String,
    /// Variables its key is usually kept in, most usual first.
    pub env: Vec<String>,
    pub fields: Vec<AddressField>,
    pub models: Vec<SoldModel>,
}

/// One model as one provider sells it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SoldModel {
    /// The id the provider knows it by, without the provider's prefix.
    pub id: String,
    pub name: String,
    pub context: u64,
    pub output: u64,
    #[serde(default)]
    pub cost: Rates,
    #[serde(default)]
    pub reasoning: bool,
    /// The efforts it takes, lowest first. Empty: it takes none.
    #[serde(default, deserialize_with = "known_efforts")]
    pub efforts: Vec<ReasoningEffort>,
    /// It thinks only when given a number of tokens to do it with.
    #[serde(default)]
    pub budget: bool,
    #[serde(default)]
    pub images: bool,
    /// It can be held to a JSON schema.
    #[serde(default)]
    pub schema: bool,
    /// The field its thinking must be sent back in.
    #[serde(default)]
    pub thinking_field: Option<String>,
    #[serde(default)]
    pub tier: Option<Tier>,
}

/// USD per million tokens: input, output, cache read, cache write.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Rates(pub f64, pub f64, pub f64, pub f64);

/// Providers add efforts of their own. One heiko has no name for cannot be
/// asked for, and is no reason to lose the model.
fn known_efforts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ReasoningEffort>, D::Error> {
    let names = Vec::<String>::deserialize(deserializer)?;
    let mut efforts: Vec<_> = names
        .iter()
        .filter_map(|name| ReasoningEffort::parse(name))
        .collect();
    efforts.sort_unstable();
    Ok(efforts)
}

impl SoldModel {
    /// A model heiko knows nothing about but its id, on a server the
    /// person gave the address of.
    pub fn unknown(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            name: id.clone(),
            id,
            context: 128_000,
            output: 8_192,
            cost: Rates::default(),
            reasoning: false,
            efforts: Vec::new(),
            budget: false,
            images: false,
            schema: false,
            thinking_field: None,
            tier: None,
        }
    }

    /// The nearest effort it takes, the lower one of two as near.
    pub fn effort(&self, asked: ReasoningEffort) -> Option<ReasoningEffort> {
        let distance =
            |effort: ReasoningEffort| (effort as i8).abs_diff(asked as i8);
        self.efforts.iter().copied().min_by_key(|e| distance(*e))
    }
}

/// Every provider that takes a key, in the order they are offered.
pub fn providers() -> &'static [Provider] {
    #[derive(Deserialize)]
    struct Table {
        providers: Vec<Provider>,
    }
    static TABLE: LazyLock<Vec<Provider>> = LazyLock::new(|| {
        serde_json::from_str::<Table>(PROVIDERS_JSON)
            .expect(
                "crates/heiko-ai-types/data/model-providers.json is malformed",
            )
            .providers
    });
    &TABLE
}

pub fn provider(id: &str) -> Option<&'static Provider> {
    providers().iter().find(|provider| provider.id == id)
}

/// Splits `provider:model`. An OpenRouter id can hold a colon too, but only
/// after its slash (`vendor/model:free`).
pub fn split(model: &str) -> Option<(&str, &str)> {
    let (provider, id) = model.split_once(':')?;
    (!provider.is_empty() && !provider.contains('/')).then_some((provider, id))
}

/// Who answers for `model`. What a model wrote for itself (encrypted
/// thinking, item ids) can only be read by the one who sold it.
pub fn seller(model: &str) -> &str {
    if let Some((provider, _)) = split(model) {
        provider
    } else if model.contains('/') {
        "openrouter"
    } else if model.starts_with("gemini-") {
        "google-plan"
    } else {
        "chatgpt"
    }
}
