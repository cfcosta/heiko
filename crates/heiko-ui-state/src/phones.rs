//! What a phone sends the computer (decision 0013), typed so desktop-only
//! workspace events are unrepresentable on the phone wire boundary. The
//! computer's side of phones is the heiko-phones plugin's.

use heiko_agent::tool::RunId;
use heiko_crdt::{Hash, merkle::NibblePrefix, sync::Domain};
use serde::{Deserialize, Serialize};

pub use crate::workspace::PhoneEvent;

/// What a phone sends up, inside the wire's frames.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum PhoneUp {
    /// Something the person did on the phone, for the host.
    #[n(0)]
    Event(#[n(0)] PhoneEvent),
    /// Interactive BLAKE3 Merkle probe over one Class B domain pinned to an
    /// advertised host generation and root (ADR 0072 §6).
    #[n(1)]
    MerkleProbe {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        domain: Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        #[serde(default)]
        target_root: Hash,
        #[n(3)]
        prefixes: Vec<NibblePrefix>,
    },
    /// Fetch specific canonical leaf entries identified by Merkle diffing
    /// against an advertised host generation and root.
    #[n(2)]
    MerkleFetch {
        #[n(0)]
        #[serde(default)]
        generation: u64,
        #[n(1)]
        domain: Domain,
        #[cbor(n(2), with = "minicbor::bytes")]
        #[serde(default)]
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
                | Self::Event(
                    PhoneEvent::AskViews(_)
                        | PhoneEvent::DropViews(_)
                        | PhoneEvent::Picture { .. }
                        | PhoneEvent::PluginFetch { .. }
                        | PhoneEvent::RefreshProjectWorkspace { .. }
                        | PhoneEvent::LoadProjectWorkspaceFileDiff { .. }
                )
        )
    }

    /// What this asks, in words, and the run it is for: how the phone's
    /// Outbox lists it while it waits (ADR 0081).
    pub fn what(&self) -> (String, Option<RunId>) {
        match self {
            Self::Event(event) => event.what(),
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

impl PhoneEvent {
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
            Self::Fork { run, prompt, .. } => {
                (format!("Fork {}", quoted(prompt)), Some(run.clone()))
            }
            Self::CloseRun { run, .. } => on("Close the run", run),
            Self::Cancel { run } => on("Stop the run", run),
            Self::Land { run } => on("Land the run", run),
            Self::DropChild { run } => on("Drop the run", run),
            Self::KeepBranch { run } => on("Keep this branch", run),
            Self::Unqueue { run } => on("Leave the landing queue", run),
            Self::ResumeCutOff { run } => on("Resume the run", run),
            Self::ResolveAgain { main } => {
                on("Resolve the conflicts again", main)
            }
            Self::DismissConflicts { main } => {
                on("Resolve the conflicts by hand", main)
            }
            Self::MergePullRequest { run } => {
                on("Merge the pull requests", run)
            }
            Self::CreatePullRequest { run, title, .. } => (
                format!("Open pull request {}", quoted(title)),
                Some(run.clone()),
            ),
            Self::PluginRecord { run, plugin, .. } => {
                (format!("Record for {plugin}"), Some(run.clone()))
            }
            Self::PluginAct { plugin, .. }
            | Self::PluginCall { plugin, .. } => {
                (format!("Action of {plugin}"), None)
            }
            Self::PluginSettings { plugin, .. } => {
                (format!("Settings of {plugin}"), None)
            }
            Self::Ui { event, .. } => {
                (format!("Screen of {}", event.plugin), None)
            }
            Self::CreateProject { name, .. } => {
                (format!("New project {}", quoted(name)), None)
            }
            Self::RenameProject { name, .. } => {
                (format!("Rename a project to {}", quoted(name)), None)
            }
            Self::HideProject { .. } => ("Hide a project".to_owned(), None),
            Self::SetDefaultModel { agent, .. } => {
                (format!("Default model of {agent}"), None)
            }
            Self::SetAppModel { .. } => {
                ("App background model".to_owned(), None)
            }
            Self::SetPluginModel { plugin, .. } => {
                (format!("Model of {plugin}"), None)
            }
            Self::PatchSetting { namespace, .. } => {
                (format!("Settings of {namespace}"), None)
            }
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
            | Self::PluginCall { plugin, .. }
            | Self::PluginFetch { plugin, .. }
            | Self::PluginSettings { plugin, .. }
            | Self::PluginRecord { plugin, .. } => Some(plugin),
            Self::Ui { event, .. } => Some(&event.plugin),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::WorkspaceEvent;

    #[test]
    fn desktop_only_events_are_rejected_at_phone_boundary() {
        let local_events = [
            WorkspaceEvent::OpenProjects(vec!["heiko".into()]),
            WorkspaceEvent::Pair(crate::pairing::PairRequest::Scan),
            WorkspaceEvent::OpenProjectTerminal {
                project: "heiko".into(),
                repo: None,
            },
            WorkspaceEvent::OpenProjectInEditor {
                project: "heiko".into(),
                file: None,
            },
            WorkspaceEvent::AddLocalRepo {
                request: "folder-pick".into(),
                folder: "/tmp/folder".into(),
                project: "heiko".into(),
            },
        ];
        for event in local_events {
            assert!(
                PhoneEvent::try_from(event.clone()).is_err(),
                "desktop-only event must not convert to PhoneEvent: {event:?}"
            );
        }
    }

    #[test]
    fn phone_event_preserves_cbor_tags_and_rejects_desktop_only_tags() {
        // Representative phone events round-trip through PhoneUp CBOR and
        // preserve their exact legacy variant tags (e.g. Cancel = 20,
        // RefreshModels = 56).
        let cancel = PhoneUp::Event(PhoneEvent::Cancel {
            run: RunId("r1".into()),
        });
        let bytes = minicbor::to_vec(&cancel).unwrap();
        let decoded: PhoneUp = minicbor::decode(&bytes).unwrap();
        assert_eq!(decoded, cancel);

        let ws: WorkspaceEvent = PhoneEvent::RefreshModels.into();
        assert_eq!(ws, WorkspaceEvent::RefreshModels);
        assert_eq!(
            PhoneEvent::try_from(ws).unwrap(),
            PhoneEvent::RefreshModels
        );

        // Legacy desktop-only CBOR variant tags (OpenProjects=3, Pair=32,
        // OpenProjectTerminal=54, OpenProjectInEditor=55, AddLocalRepo=57)
        // must fail to decode into PhoneUp.
        for desktop_tag in [3u32, 32, 54, 55, 57] {
            let mut enc = minicbor::Encoder::new(Vec::new());
            // PhoneUp::Event = [0, [Event([tag, [body]])]]
            enc.array(2)
                .unwrap()
                .u32(0)
                .unwrap()
                .array(1)
                .unwrap()
                .array(2)
                .unwrap()
                .u32(desktop_tag)
                .unwrap()
                .array(0)
                .unwrap();
            let raw = enc.into_writer();
            assert!(
                minicbor::decode::<PhoneUp>(&raw).is_err(),
                "desktop-only CBOR tag {desktop_tag} must fail to decode"
            );
        }
    }
}
