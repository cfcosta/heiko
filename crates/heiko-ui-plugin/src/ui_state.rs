//! The interface's state for plugins, as data (ADR 0045): which section
//! is open, the tab chosen, a draft. It changes only by [`UiEvent`]s,
//! which every interface of one heiko applies alike, so the computer and
//! its phones show the same, and the host saves it across restarts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Every plugin's UI state: by plugin, a value for each key the plugin
/// names.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiState(BTreeMap<String, BTreeMap<String, Value>>);

impl<C> minicbor::Encode<C> for UiState {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        heiko_ai::cbor_json::btree::nested::encode(&self.0, e, ctx)
    }
}

impl<'b, C> minicbor::Decode<'b, C> for UiState {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        heiko_ai::cbor_json::btree::nested::decode(d, ctx).map(Self)
    }
}

/// A change to one key of a plugin's UI state: a new value, or none to
/// forget it.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct UiEvent {
    #[n(0)]
    pub plugin: String,
    #[n(1)]
    pub key: String,
    #[cbor(n(2), with = "heiko_ai::cbor_json::option")]
    pub value: Option<Value>,
}

/// No keys, for a plugin that has none.
static NONE: BTreeMap<String, Value> = BTreeMap::new();

impl UiState {
    /// Applies `event`. A key set to `null` or to nothing is forgotten,
    /// and a plugin left with no keys is too, so two states that hold
    /// the same values are equal however they got there.
    pub fn apply(&mut self, event: &UiEvent) {
        match event.value.clone().filter(|value| !value.is_null()) {
            Some(value) => {
                self.0
                    .entry(event.plugin.clone())
                    .or_default()
                    .insert(event.key.clone(), value);
            }
            None => {
                if let Some(keys) = self.0.get_mut(&event.plugin) {
                    keys.remove(&event.key);
                    if keys.is_empty() {
                        self.0.remove(&event.plugin);
                    }
                }
            }
        }
    }

    /// `plugin`'s keys.
    pub fn of(&self, plugin: &str) -> &BTreeMap<String, Value> {
        self.0.get(plugin).unwrap_or(&NONE)
    }

    pub fn get(&self, plugin: &str, key: &str) -> Option<&Value> {
        self.of(plugin).get(key)
    }
}
