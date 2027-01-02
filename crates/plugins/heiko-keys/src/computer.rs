//! What is already on the computer: keys in heiko's environment, and model
//! servers that run here.

use heiko_ai::{
    keyed::server::{LM_STUDIO, OLLAMA},
    providers::Provider,
};

/// A host value (`heiko_ui_plugin::Services::with`, as an
/// `Arc<dyn Computer>`): tests and the demo have one of their own, and
/// never look at the real one.
pub trait Computer: Send + Sync {
    fn variable(&self, name: &str) -> Option<String>;

    fn servers(&self) -> Vec<LocalServer>;

    /// Where `provider` answers.
    fn address(&self, provider: &Provider) -> String {
        provider.url.clone()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalServer {
    pub id: String,
    pub name: String,
    pub address: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ThisComputer;

impl Computer for ThisComputer {
    fn variable(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }

    fn servers(&self) -> Vec<LocalServer> {
        [
            ("ollama", "Ollama", OLLAMA),
            ("lmstudio", "LM Studio", LM_STUDIO),
        ]
        .map(|(id, name, address)| LocalServer {
            id: id.into(),
            name: name.into(),
            address: address.into(),
        })
        .into()
    }
}
