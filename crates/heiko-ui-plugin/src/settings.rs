//! A plugin's application defaults and the copies kept by individual owners.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{OwnerId, PluginValue, UiPlugin};

/// Application data has its own namespace. Even an unlisted workspace
/// must have a real owner, and no owner can address the application DB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    App,
    Owner(OwnerId),
}

impl From<OwnerId> for Scope {
    fn from(owner: OwnerId) -> Self {
        Self::Owner(owner)
    }
}

impl std::fmt::Display for Scope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::App => f.write_str(".app"),
            Self::Owner(owner) => owner.fmt(f),
        }
    }
}

impl Scope {
    pub fn owner(self) -> Option<OwnerId> {
        match self {
            Self::App => None,
            Self::Owner(id) => Some(id),
        }
    }

    pub fn settings(
        params: &BTreeMap<String, String>,
    ) -> Result<Self, &'static str> {
        match params.get(crate::SCOPE) {
            None => Ok(Self::App),
            Some(id) => id.parse().map(Self::Owner),
        }
    }

    pub fn set(self, value: Value) -> SettingsEdit {
        match self {
            Self::App => SettingsEdit::Defaults(value),
            Self::Owner(owner) => SettingsEdit::Override { owner, value },
        }
    }
}

/// An owner can drop its copy. The defaults always have a value.
#[derive(
    Clone,
    Debug,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SettingsEdit {
    #[n(0)]
    Defaults(#[cbor(n(0), with = "heiko_cbor_json")] Value),
    #[n(1)]
    Override {
        #[n(0)]
        owner: OwnerId,
        #[cbor(n(1), with = "heiko_cbor_json")]
        value: Value,
    },
    #[n(2)]
    Inherit(#[n(0)] OwnerId),
}

#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct PluginSettings {
    #[n(0)]
    pub defaults: BTreeMap<String, PluginValue>,
    #[n(1)]
    pub overrides: BTreeMap<OwnerId, BTreeMap<String, PluginValue>>,
}

impl PluginSettings {
    pub fn retain(&mut self, keep: impl Fn(&str) -> bool) {
        self.defaults.retain(|plugin, _| keep(plugin));
        self.overrides.retain(|_, plugins| {
            plugins.retain(|plugin, _| keep(plugin));
            !plugins.is_empty()
        });
    }

    pub fn effective(
        &self,
        plugin: &dyn crate::ErasedPlugin,
        scope: Scope,
    ) -> PluginValue {
        self.get(plugin.name(), scope)
            .cloned()
            .unwrap_or_else(|| plugin.default_settings())
    }

    pub fn get(&self, plugin: &str, scope: Scope) -> Option<&PluginValue> {
        scope
            .owner()
            .and_then(|id| self.overrides.get(&id)?.get(plugin))
            .or_else(|| self.defaults.get(plugin))
    }

    pub fn read(&self, plugin: &str, scope: Scope) -> Option<Value> {
        self.get(plugin, scope).map(|value| value.json().clone())
    }

    pub fn apply(&mut self, plugin: &str, edit: SettingsEdit) {
        match edit {
            SettingsEdit::Defaults(value) => {
                self.defaults.insert(plugin.to_owned(), value.into());
            }
            SettingsEdit::Override { owner, value } => {
                self.overrides
                    .entry(owner)
                    .or_default()
                    .insert(plugin.to_owned(), value.into());
            }
            SettingsEdit::Inherit(owner) => {
                if let Some(values) = self.overrides.get_mut(&owner) {
                    values.remove(plugin);
                    if values.is_empty() {
                        self.overrides.remove(&owner);
                    }
                }
            }
        }
    }
}

type ReadSettings = Arc<dyn Fn(&str, Scope) -> Option<Value> + Send + Sync>;
/// The writer resolves each edit against the latest application defaults
/// while it owns the same lock used for ordinary saves.
type Edit =
    Box<dyn FnOnce(Option<&Value>) -> anyhow::Result<SettingsEdit> + Send>;
type SaveSettings = Arc<
    dyn Fn(
            &str,
            Edit,
        ) -> crate::registry::HostFuture<'static, anyhow::Result<()>>
        + Send
        + Sync,
>;

#[derive(Clone)]
pub struct SavedSettings {
    read: ReadSettings,
    save: SaveSettings,
}

impl SavedSettings {
    pub fn new(
        read: impl Fn(&str, Scope) -> Option<Value> + Send + Sync + 'static,
        save: impl Fn(
            &str,
            Edit,
        )
            -> crate::registry::HostFuture<'static, anyhow::Result<()>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            read: Arc::new(read),
            save: Arc::new(save),
        }
    }

    pub fn memory(saved: Arc<Mutex<PluginSettings>>) -> Self {
        let read = saved.clone();
        Self::new(
            move |plugin, scope| {
                read.lock().expect("not poisoned").read(plugin, scope)
            },
            move |plugin, edit| {
                let mut saved = saved.lock().expect("not poisoned");
                let result =
                    edit(saved.defaults.get(plugin).map(PluginValue::json));
                Box::pin(std::future::ready(
                    result.map(|edit| saved.apply(plugin, edit)),
                ))
            },
        )
    }

    pub fn in_memory() -> Self {
        Self::memory(Arc::default())
    }

    pub fn read(&self, plugin: &str, scope: Scope) -> Option<Value> {
        (self.read)(plugin, scope)
    }
    pub async fn save(
        &self,
        plugin: &str,
        edit: SettingsEdit,
    ) -> anyhow::Result<()> {
        (self.save)(plugin, Box::new(move |_| Ok(edit))).await
    }

    /// A plugin's identity determines the settings type on both paths.
    pub fn defaults<P: UiPlugin>(
        &self,
        plugin: &P,
    ) -> anyhow::Result<P::Settings> {
        decode_defaults::<P>(self.read(plugin.name(), Scope::App).as_ref())
    }

    /// Change only the requested fields, preserving edits from other windows.
    pub async fn update_defaults<P: UiPlugin>(
        &self,
        plugin: &P,
        change: impl FnOnce(&mut P::Settings) + Send + 'static,
    ) -> anyhow::Result<()> {
        (self.save)(
            plugin.name(),
            Box::new(move |current| {
                let mut settings = decode_defaults::<P>(current)?;
                change(&mut settings);
                Ok(SettingsEdit::Defaults(serde_json::to_value(settings)?))
            }),
        )
        .await
    }
}

fn decode_defaults<P: UiPlugin>(
    current: Option<&Value>,
) -> anyhow::Result<P::Settings> {
    Ok(current
        .map(P::Settings::deserialize)
        .transpose()?
        .unwrap_or_default())
}

impl std::fmt::Debug for SavedSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SavedSettings")
    }
}
