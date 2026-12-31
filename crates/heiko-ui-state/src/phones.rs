//! What a phone sends the computer (decision 0013), typed so desktop-only
//! workspace events are unrepresentable on the phone wire boundary. The
//! computer's side of phones is the heiko-phones plugin's.

use heiko_agent::tool::RunId;
use heiko_crdt::{Hash, merkle::NibblePrefix, sync::Domain};

use crate::workspace::HostCommand;

/// What a phone sends up, inside the wire's frames.
#[derive(Debug, Clone, PartialEq, minicbor::Encode, minicbor::Decode)]
pub enum PhoneUp {
    /// Something the person did on the phone, for the host.
    #[n(0)]
    Command(#[n(0)] HostCommand),
    /// Interactive BLAKE3 Merkle probe over one Class B domain pinned to an
    /// advertised host generation and root (ADR 0072 §6).
    #[n(1)]
    MerkleProbe {
        #[n(0)]
        generation: u64,
        #[n(1)]
        domain: Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        target_root: Hash,
        #[n(3)]
        prefixes: Vec<NibblePrefix>,
    },
    /// Fetch specific canonical leaf entries identified by Merkle diffing
    /// against an advertised host generation and root.
    #[n(2)]
    MerkleFetch {
        #[n(0)]
        generation: u64,
        #[n(1)]
        domain: Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        target_root: Hash,
        #[cbor(n(3), with = "heiko_crdt::canonical::cbor::vec_of_vecs")]
        keys: Vec<Vec<u8>>,
    },
    /// Bidirectional Class A CRDT reconciliation triggered by a `RootHeartbeat`
    /// `crdt_state` digest mismatch (idempotent join-semilattice exchange).
    #[n(3)]
    SyncClassA(#[n(0)] Box<crate::class_a::ClassAState>),
    /// The phone's name, as the computer lists it.
    #[n(4)]
    Name(#[n(0)] String),
}

impl PhoneUp {
    /// Whether this request is a read-only / idempotent query that does not
    /// need durable `Outbox` queuing or host `phones.cbor` `fsync`
    /// deduplication (the phone re-asks naturally on render/heartbeat if lost).
    pub fn is_ephemeral(&self) -> bool {
        matches!(
            self,
            Self::MerkleProbe { .. }
                | Self::MerkleFetch { .. }
                | Self::SyncClassA(_)
                | Self::Command(
                    HostCommand::Picture { .. }
                        | HostCommand::Change { .. }
                        | HostCommand::PluginFetch { .. }
                )
        )
    }

    /// What this asks, in words, and the run it is for: how the phone's
    /// Outbox lists it while it waits (ADR 0081).
    pub fn what(&self) -> (String, Option<RunId>) {
        match self {
            Self::Command(event) => event.what(),
            Self::Name(name) => (format!("Name this phone “{name}”"), None),
            Self::MerkleProbe { .. }
            | Self::MerkleFetch { .. }
            | Self::SyncClassA(_) => ("Sync".to_owned(), None),
        }
    }
}

/// `text` cut to a line's worth, for a request's description.
fn quoted(text: &str) -> String {
    const MAX: usize = 48;
    let line = text.lines().next().unwrap_or_default().trim();
    if line.chars().count() > MAX || text.trim().lines().nth(1).is_some() {
        let cut: String = line.chars().take(MAX).collect();
        format!("“{}…”", cut.trim_end())
    } else {
        format!("“{line}”")
    }
}

impl HostCommand {
    /// What this asks, in words, and the run it is for (ADR 0081).
    pub fn what(&self) -> (String, Option<RunId>) {
        let on = |what: &str, run: &RunId| (what.to_owned(), Some(run.clone()));
        match self {
            Self::Say { run, text, .. } => {
                (format!("Message {}", quoted(text)), Some(run.clone()))
            }
            Self::NewRun { prompt, .. } => {
                (format!("New run {}", quoted(prompt)), None)
            }
            Self::CloseRun { run, .. } => on("Close the run", run),
            Self::Cancel { run } => on("Stop the run", run),
            Self::ResumeCutOff { run } => on("Resume the run", run),
            Self::MergePullRequest { run, target } => {
                on(&format!("Merge pull request #{}", target.number), run)
            }
            Self::Publish { run, request } => {
                use crate::pull_request::Publish;
                match request {
                    Publish::Bookmark(_) => on("Save a bookmark", run),
                    Publish::Open(draft) => (
                        format!("Open pull request {}", quoted(&draft.title)),
                        Some(run.clone()),
                    ),
                    Publish::Reconcile(_) => on("Resume publication", run),
                    Publish::Update { revision, .. } => on(
                        &format!("Update pull request to {}", quoted(revision)),
                        run,
                    ),
                }
            }
            Self::PluginAct { plugin, .. } => {
                (format!("Action of {plugin}"), None)
            }
            Self::PluginSettings { plugin, .. } => {
                (format!("Settings of {plugin}"), None)
            }
            Self::Ui { event, .. } => {
                (format!("Screen of {}", event.plugin), None)
            }
            Self::AgentRepository(
                heiko_ui_plugin::agents::work::RepositoryChange::Github(change),
            ) => {
                let action = if change.allows() { "Grant" } else { "Revoke" };
                (
                    format!(
                        "{action} read-only GitHub access to {}",
                        change.remote
                    ),
                    None,
                )
            }
            Self::AgentRepository(
                heiko_ui_plugin::agents::work::RepositoryChange::Registered(
                    change,
                ),
            ) => {
                use heiko_ui_plugin::agents::work::RepositoryPermission;
                let action = if change.allow { "Grant" } else { "Revoke" };
                let permission = match change.permission {
                    RepositoryPermission::Checkout => "checkout access",
                    RepositoryPermission::GithubPublish => {
                        "permission to open pull requests on GitHub"
                    }
                    RepositoryPermission::GithubMerge => {
                        "permission to merge pull requests on GitHub"
                    }
                };
                (format!("{action} {permission}"), None)
            }
            Self::CloneRepo { name, .. } => (format!("Clone {name}"), None),
            Self::SetDefaultModel { .. } => ("Composer model".into(), None),
            Self::SetInference { target, .. } => (
                match target.plugin() {
                    None => "App background model".to_owned(),
                    Some(name) => format!("Model of {name}"),
                },
                None,
            ),
            Self::HideModel { hidden: true, .. } => {
                ("Hide a model".to_owned(), None)
            }
            Self::HideModel { hidden: false, .. } => {
                ("Show a model".to_owned(), None)
            }
            _ => ("A change made on this phone".to_owned(), None),
        }
    }

    /// The plugin this asks something of, if it asks one: what decides
    /// whether a phone may ask it (`Declaration::computer_only`).
    pub fn plugin(&self) -> Option<&str> {
        match self {
            Self::PluginAct { plugin, .. }
            | Self::PluginFetch { plugin, .. }
            | Self::PluginSettings { plugin, .. } => Some(plugin),
            Self::SetInference { target, .. } => target.plugin(),
            Self::Ui { event, .. } => Some(&event.plugin),
            _ => None,
        }
    }
}
