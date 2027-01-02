//! The connections the person made, in one file only they can read.

use std::{
    collections::BTreeMap,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use heiko_ai::{
    files::{backup_corrupt_async, write_private_async},
    keyed::Connection,
    providers::{self, Provider, SoldModel, WireFormat},
};
use heiko_ui_plugin::keys::Connected;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::Computer;

const FILE: &str = "model-providers.json";

/// It holds a key: no `Debug`.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum Saved {
    /// What the catalog knows of it is read from the catalog each time.
    Provider {
        id: String,
        key: String,
        fields: BTreeMap<String, String>,
    },
    Server {
        id: String,
        name: String,
        url: Url,
        key: Option<String>,
        models: Vec<SoldModel>,
    },
}

impl Saved {
    pub fn id(&self) -> &str {
        match self {
            Self::Provider { id, .. } | Self::Server { id, .. } => id,
        }
    }

    /// None for a provider heiko no longer comes with.
    pub fn connection(&self, computer: &dyn Computer) -> Option<Connection> {
        match self {
            Self::Provider { id, key, fields } => {
                let provider = providers::provider(id)?;
                Some(Connection {
                    provider: id.clone(),
                    name: provider.name.clone(),
                    wire: provider.wire,
                    url: filled(provider, &computer.address(provider), fields)?,
                    key: Some(key.clone()),
                    models: provider.models.clone(),
                })
            }
            Self::Server {
                id,
                name,
                url,
                key,
                models,
            } => Some(Connection {
                provider: id.clone(),
                name: name.clone(),
                wire: WireFormat::Chat,
                url: url.clone(),
                key: key.clone(),
                models: models.clone(),
            }),
        }
    }

    pub fn shown(&self) -> Option<Connected> {
        let (name, models, address) = match self {
            Self::Provider { id, .. } => {
                let provider = providers::provider(id)?;
                (&provider.name, provider.models.len(), None)
            }
            Self::Server {
                name, models, url, ..
            } => (name, models.len(), Some(url.to_string())),
        };
        Some(Connected {
            id: self.id().to_owned(),
            name: name.clone(),
            models: models as u32,
            address,
        })
    }
}

/// `address` with its blanks filled. A value goes into the name of a host
/// or one part of a path, so it may only hold what fits in both.
pub(crate) fn filled(
    provider: &Provider,
    address: &str,
    fields: &BTreeMap<String, String>,
) -> Option<Url> {
    let mut address = address.to_owned();
    for field in &provider.fields {
        let value = fields.get(&field.name)?.trim();
        let fits = !value.is_empty()
            && value.len() <= 100
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        if !fits {
            return None;
        }
        address = address.replace(&format!("${{{}}}", field.name), value);
    }
    Url::parse(&address).ok()
}

/// The file, which must be readable before anything is written over it.
#[derive(Clone)]
pub(crate) struct File(PathBuf);

impl File {
    pub async fn open(config: Option<&Path>) -> (Option<Self>, Vec<Saved>) {
        let Some(path) = config.map(|dir| dir.join(FILE)) else {
            return (None, Vec::new());
        };
        let bytes = match tokio::fs::read(&path).await {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == ErrorKind::NotFound => {
                return (Some(Self(path)), Vec::new());
            }
            Err(_) => return (None, Vec::new()),
        };
        let saved = match serde_json::from_slice(&bytes) {
            Ok(saved) => saved,
            Err(error) => {
                // Its words may quote a key.
                let place = format!("line {}", error.line());
                backup_corrupt_async(&path, &place).await;
                Vec::new()
            }
        };
        (Some(Self(path)), saved)
    }

    pub async fn write(&self, saved: &[Saved]) -> anyhow::Result<()> {
        let text = serde_json::to_vec_pretty(saved)?;
        Ok(write_private_async(&self.0, &text).await?)
    }
}
