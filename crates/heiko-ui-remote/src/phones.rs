//! What a phone sends the computer (decision 0013), and which of it a
//! phone may ask. The computer's side of phones is the heiko-phones
//! plugin's.

use heiko_crdt::{merkle::NibblePrefix, sync::Domain};
use serde::{Deserialize, Serialize};

use crate::workspace::WorkspaceEvent;

/// What a phone sends up, inside the wire's frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum PhoneUp {
    /// Something the person did on the phone, for the host.
    Event(WorkspaceEvent),
    /// Interactive BLAKE3 Merkle probe over one Class B domain (ADR 0072 §6).
    MerkleProbe {
        domain: Domain,
        prefixes: Vec<NibblePrefix>,
    },
    /// Fetch specific canonical leaf entries identified by Merkle diffing.
    MerkleFetch {
        domain: Domain,
        #[serde(with = "heiko_crdt::canonical::bytes::vec_of_vecs")]
        keys: Vec<Vec<u8>>,
    },
    /// Bidirectional Class A CRDT reconciliation triggered by a `RootHeartbeat`
    /// `crdt_state` digest mismatch (idempotent join-semilattice exchange).
    SyncClassA(Box<crate::class_a::ClassAState>),
    /// The phone's name, as the computer lists it.
    Name(String),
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
                    WorkspaceEvent::AskViews(_)
                        | WorkspaceEvent::DropViews(_)
                        | WorkspaceEvent::Picture { .. }
                        | WorkspaceEvent::PluginFetch { .. }
                )
        )
    }
}

impl WorkspaceEvent {
    /// Whether a phone may ask for this. Pairing and paths on the
    /// computer stay with the computer. Every event is named here, so a
    /// new one is decided before it builds.
    pub fn from_phone(&self) -> bool {
        match self {
            Self::Pair(_) | Self::OpenProjects(_) => false,
            Self::Ui { .. }
            | Self::NewRun { .. }
            | Self::HideProject { .. }
            | Self::CreateProject { .. }
            | Self::RenameProject { .. }
            | Self::RemoveRepo { .. }
            | Self::MoveRepo { .. }
            | Self::UpdateRepo { .. }
            | Self::PluginAct { .. }
            | Self::PluginCall { .. }
            | Self::AskViews(_)
            | Self::DropViews(_)
            | Self::PluginFetch { .. }
            | Self::PluginSettings { .. }
            | Self::PluginRecord { .. }
            | Self::CloseRun { .. }
            | Self::Say { .. }
            | Self::Picture { .. }
            | Self::Cancel { .. }
            | Self::Fork { .. }
            | Self::SetDefaultModel { .. }
            | Self::HideModel { .. }
            | Self::KeepBranch { .. }
            | Self::PreviewLanding { .. }
            | Self::Land { .. }
            | Self::LandIn { .. }
            | Self::AnswerRepositoryAsk { .. }
            | Self::DropChild { .. }
            | Self::Unqueue { .. }
            | Self::ResolveAgain { .. }
            | Self::DismissConflicts { .. }
            | Self::Query { .. }
            | Self::ResumeCutOff { .. }
            | Self::RefreshRepos
            | Self::CloneRepos { .. }
            | Self::SetupFinished { .. }
            | Self::PreparePullRequest { .. }
            | Self::CompareCode { .. }
            | Self::Push { .. }
            | Self::CreatePullRequest { .. }
            | Self::SyncClassA(_) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Which variant `event` is, numbered in declaration order. The match
    /// has no wildcard, so a new event must be added here, and so to the
    /// table below.
    fn variant(event: &WorkspaceEvent) -> usize {
        use WorkspaceEvent as E;
        match event {
            E::Ui { .. } => 0,
            E::NewRun { .. } => 1,
            E::OpenProjects(_) => 2,
            E::HideProject { .. } => 3,
            E::UpdateRepo { .. } => 4,
            E::PluginAct { .. } => 5,
            E::PluginCall { .. } => 6,
            E::AskViews(_) => 7,
            E::DropViews(_) => 8,
            E::PluginFetch { .. } => 9,
            E::PluginSettings { .. } => 10,
            E::PluginRecord { .. } => 11,
            E::CloseRun { .. } => 12,
            E::Say { .. } => 13,
            E::Picture { .. } => 14,
            E::Cancel { .. } => 15,
            E::Fork { .. } => 16,
            E::SetDefaultModel { .. } => 17,
            E::HideModel { .. } => 18,
            E::KeepBranch { .. } => 19,
            E::PreviewLanding { .. } => 20,
            E::Land { .. } => 21,
            E::DropChild { .. } => 22,
            E::Unqueue { .. } => 23,
            E::ResolveAgain { .. } => 24,
            E::DismissConflicts { .. } => 25,
            E::Query { .. } => 26,
            E::Pair(_) => 27,
            E::ResumeCutOff { .. } => 28,
            E::RefreshRepos => 29,
            E::CloneRepos { .. } => 30,
            E::SetupFinished { .. } => 31,
            E::PreparePullRequest { .. } => 32,
            E::CompareCode { .. } => 33,
            E::Push { .. } => 34,
            E::CreatePullRequest { .. } => 35,
            E::SyncClassA(_) => 36,
            E::RenameProject { .. } => 37,
            E::RemoveRepo { .. } => 38,
            E::MoveRepo { .. } => 39,
            E::LandIn { .. } => 40,
            E::AnswerRepositoryAsk { .. } => 41,
            E::CreateProject { .. } => 42,
        }
    }

    /// One event of every variant, with whether a phone may ask for it.
    fn table() -> Vec<(WorkspaceEvent, bool)> {
        use WorkspaceEvent as E;
        use serde_json::json;
        let run = || heiko_agent::tool::RunId("r".into());
        vec![
            (
                E::SyncClassA(Box::new(crate::class_a::ClassAState::new())),
                true,
            ),
            (
                E::Ui {
                    event: heiko_ui_plugin::UiEvent {
                        plugin: "todo".into(),
                        key: "open".into(),
                        value: Some(json!(true)),
                    },
                    class_a: None,
                },
                true,
            ),
            (
                E::NewRun {
                    prompt: "go".into(),
                    model: Default::default(),
                    project: "heiko".into(),
                    repo: "heiko".into(),
                    images: Vec::new(),
                    issue: None,
                },
                true,
            ),
            (E::OpenProjects(vec!["heiko".into()]), false),
            (
                E::HideProject {
                    project: "heiko".into(),
                    class_a: None,
                },
                true,
            ),
            (
                E::CreateProject {
                    name: "notes".into(),
                },
                true,
            ),
            (
                E::RenameProject {
                    project: "heiko".into(),
                    name: "work".into(),
                },
                true,
            ),
            (
                E::RemoveRepo {
                    repo: "heiko".into(),
                },
                true,
            ),
            (
                E::MoveRepo {
                    repo: "heiko".into(),
                    project: "work".into(),
                },
                true,
            ),
            (
                E::UpdateRepo {
                    repo: "heiko".into(),
                },
                true,
            ),
            (
                E::PluginAct {
                    plugin: "todo".into(),
                    action: json!({}),
                    asker: Some(1),
                },
                true,
            ),
            (
                E::PluginCall {
                    id: 1,
                    plugin: "todo".into(),
                    origin: Default::default(),
                    layout: Default::default(),
                    call: crate::plugins::PluginCall::Key {
                        key: "j".into(),
                        project: None,
                    },
                },
                true,
            ),
            (E::AskViews(Vec::new()), true),
            (E::DropViews(Vec::new()), true),
            (
                E::PluginFetch {
                    plugin: "todo".into(),
                    key: "k".into(),
                    action: json!({}),
                },
                true,
            ),
            (
                E::PluginSettings {
                    plugin: "todo".into(),
                    project: None,
                    settings: Some(json!({})),
                },
                true,
            ),
            (
                E::PluginRecord {
                    run: run(),
                    plugin: "todo".into(),
                    body: json!({}),
                    class_a: None,
                },
                true,
            ),
            (
                E::CloseRun {
                    run: run(),
                    class_a: None,
                },
                true,
            ),
            (
                E::Say {
                    run: run(),
                    text: "go".into(),
                    model: Default::default(),
                    images: Vec::new(),
                    class_a: None,
                },
                true,
            ),
            (
                E::Picture {
                    run: run(),
                    picture: crate::view::Picture {
                        key: "k".into(),
                        mime: "image/png".into(),
                    },
                },
                true,
            ),
            (E::Cancel { run: run() }, true),
            (
                E::Fork {
                    run: run(),
                    turn: Some(1),
                    prompt: "again".into(),
                    model: Default::default(),
                    images: Vec::new(),
                },
                true,
            ),
            (
                E::SetDefaultModel {
                    agent: "heiko".into(),
                    choice: Default::default(),
                    class_a: None,
                },
                true,
            ),
            (
                E::HideModel {
                    id: "m".into(),
                    hidden: true,
                    class_a: None,
                },
                true,
            ),
            (E::KeepBranch { run: run() }, true),
            (E::PreviewLanding { run: run() }, true),
            (E::Land { run: run() }, true),
            (
                E::LandIn {
                    run: run(),
                    repo: heiko_ui_plugin::RepoId("r-2".into()),
                    confirmed: Vec::new(),
                },
                true,
            ),
            (
                E::AnswerRepositoryAsk {
                    run: run(),
                    allow: true,
                },
                true,
            ),
            (E::DropChild { run: run() }, true),
            (E::Unqueue { run: run() }, true),
            (E::ResolveAgain { main: run() }, true),
            (E::DismissConflicts { main: run() }, true),
            (
                E::Query {
                    sql: "select 1".into(),
                },
                true,
            ),
            (E::Pair(crate::pairing::PairRequest::Scan), false),
            (E::ResumeCutOff { run: run() }, true),
            (E::RefreshRepos, true),
            (
                E::CloneRepos {
                    repos: vec!["owner/name".into()],
                    into: crate::workspace::AddTo::Own,
                },
                true,
            ),
            (E::SetupFinished { repos: Vec::new() }, true),
            (E::PreparePullRequest { run: run() }, true),
            (
                E::CompareCode {
                    main: run(),
                    fork: heiko_agent::tool::RunId("f".into()),
                },
                true,
            ),
            (
                E::Push {
                    repo: "heiko".into(),
                    fetch: true,
                },
                true,
            ),
            (
                E::CreatePullRequest {
                    run: run(),
                    title: "t".into(),
                    body: "b".into(),
                    draft: false,
                    keep_pushing: true,
                    reviewers: Vec::new(),
                },
                true,
            ),
        ]
    }

    /// Pairing and paths on the computer stay with the computer; what a
    /// person does with chats, repositories and plugins a phone may ask
    /// for. The table holds one event of every variant, each once.
    #[test]
    fn a_phone_asks_for_what_it_may_and_nothing_the_computer_keeps() {
        let table = table();
        let mut seen: Vec<usize> =
            table.iter().map(|(event, _)| variant(event)).collect();
        seen.sort_unstable();
        let every: Vec<usize> = (0..=41).collect();
        assert_eq!(seen, every, "the table has each variant once");
        for (event, asked) in &table {
            assert_eq!(event.from_phone(), *asked, "{event:?}");
        }
    }
}
