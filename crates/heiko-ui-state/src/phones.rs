//! What a phone sends the computer (decision 0013), and which of it a
//! phone may ask. The computer's side of phones is the heiko-phones
//! plugin's.

use heiko_agent::tool::RunId;
use heiko_crdt::{Hash, merkle::NibblePrefix, sync::Domain};
use serde::{Deserialize, Serialize};

use crate::workspace::WorkspaceEvent;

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
    Event(#[n(0)] WorkspaceEvent),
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
                    WorkspaceEvent::AskViews(_)
                        | WorkspaceEvent::DropViews(_)
                        | WorkspaceEvent::Picture { .. }
                        | WorkspaceEvent::PluginFetch { .. }
                        | WorkspaceEvent::RefreshProjectWorkspace { .. }
                        | WorkspaceEvent::LoadProjectWorkspaceFileDiff { .. }
                )
        )
    }
}

impl PhoneUp {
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

impl WorkspaceEvent {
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

    /// Whether a phone may ask for this. Pairing and paths on the
    /// computer stay with the computer. Every event is named here, so a
    /// new one is decided before it builds.
    pub fn from_phone(&self) -> bool {
        match self {
            Self::Pair(_)
            | Self::OpenProjects(_)
            | Self::AddLocalRepo { .. }
            | Self::OpenProjectTerminal { .. }
            | Self::OpenProjectInEditor { .. } => false,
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
            | Self::DropChild { .. }
            | Self::Unqueue { .. }
            | Self::ResolveAgain { .. }
            | Self::DismissConflicts { .. }
            | Self::Query { .. }
            | Self::ResumeCutOff { .. }
            | Self::RefreshRepos
            | Self::RefreshModels
            | Self::CloneRepos { .. }
            | Self::SetupFinished { .. }
            | Self::PreparePullRequest { .. }
            | Self::CompareCode { .. }
            | Self::CreatePullRequest { .. }
            | Self::MergePullRequest { .. }
            | Self::SetRunWorkspaceExcluded { .. }
            | Self::RefreshProjectWorkspace { .. }
            | Self::MoveWorkspaceToRun { .. }
            | Self::CancelQueuedWorkspaceRoute { .. }
            | Self::StartRunFromWorkspace { .. }
            | Self::ForkRunFromWorkspaceDependency { .. }
            | Self::DismissWorkspaceDependency { .. }
            | Self::DiscardWorkspaceEdits { .. }
            | Self::UpdateProjectFromMain { .. }
            | Self::RebaseConflictedWorkspaceRun { .. }
            | Self::ResolveWorkspaceConflictsWithAgent { .. }
            | Self::ApplyManualWorkspaceResolution { .. }
            | Self::LoadProjectWorkspaceFileDiff { .. }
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
            E::CreatePullRequest { .. } => 34,
            E::SyncClassA(_) => 35,
            E::RenameProject { .. } => 36,
            E::RemoveRepo { .. } => 37,
            E::MoveRepo { .. } => 38,
            E::CreateProject { .. } => 39,
            E::MergePullRequest { .. } => 40,
            E::SetRunWorkspaceExcluded { .. } => 41,
            E::RefreshProjectWorkspace { .. } => 42,
            E::MoveWorkspaceToRun { .. } => 43,
            E::CancelQueuedWorkspaceRoute { .. } => 44,
            E::StartRunFromWorkspace { .. } => 45,
            E::ForkRunFromWorkspaceDependency { .. } => 46,
            E::DismissWorkspaceDependency { .. } => 47,
            E::DiscardWorkspaceEdits { .. } => 48,
            E::UpdateProjectFromMain { .. } => 49,
            E::RebaseConflictedWorkspaceRun { .. } => 50,
            E::ResolveWorkspaceConflictsWithAgent { .. } => 51,
            E::ApplyManualWorkspaceResolution { .. } => 52,
            E::LoadProjectWorkspaceFileDiff { .. } => 53,
            E::OpenProjectTerminal { .. } => 54,
            E::OpenProjectInEditor { .. } => 55,
            E::RefreshModels => 56,
            E::AddLocalRepo { .. } => 57,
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
                    images: Vec::new(),
                    issue: None,
                    request: None,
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
                    request: None,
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
                    scope: None,
                },
                true,
            ),
            (
                E::MoveRepo {
                    repo: "heiko".into(),
                    project: "work".into(),
                    scope: None,
                },
                true,
            ),
            (
                E::UpdateRepo {
                    repo: "heiko".into(),
                    scope: None,
                },
                true,
            ),
            (
                E::PluginAct {
                    plugin: "todo".into(),
                    action: json!({}),
                    asker: Some(1),
                    setup_scope: None,
                    request: None,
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
                    request: None,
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
                    request: Some("fork-request".into()),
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
                    catalog_provider: None,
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
            (E::RefreshModels, true),
            (
                E::CloneRepos {
                    repos: vec!["owner/name".into()],
                    into: crate::workspace::AddTo::Own,
                    request: None,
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
                E::CreatePullRequest {
                    run: run(),
                    title: "t".into(),
                    body: "b".into(),
                    draft: false,
                    keep_pushing: true,
                    reviewers: Vec::new(),
                    sibling_edits: Vec::new(),
                },
                true,
            ),
            (E::MergePullRequest { run: run() }, true),
            (
                E::SetRunWorkspaceExcluded {
                    project: "heiko".into(),
                    run: run(),
                    excluded: true,
                },
                true,
            ),
            (
                E::RefreshProjectWorkspace {
                    project: "heiko".into(),
                },
                true,
            ),
            (
                E::MoveWorkspaceToRun {
                    project: "heiko".into(),
                    target_run: run(),
                    title: "fix: bug".into(),
                    request: None,
                },
                true,
            ),
            (
                E::CancelQueuedWorkspaceRoute {
                    project: "heiko".into(),
                },
                true,
            ),
            (
                E::StartRunFromWorkspace {
                    project: "heiko".into(),
                    title: "feat: next".into(),
                    model: Default::default(),
                    request: Some("extract-request".into()),
                },
                true,
            ),
            (
                E::ForkRunFromWorkspaceDependency {
                    project: "heiko".into(),
                    parent_run: run(),
                    title: "feat: follow-up".into(),
                    model: Default::default(),
                    request: Some("fork-request".into()),
                },
                true,
            ),
            (
                E::DismissWorkspaceDependency {
                    project: "heiko".into(),
                },
                true,
            ),
            (
                E::DiscardWorkspaceEdits {
                    project: "heiko".into(),
                    expected: None,
                },
                true,
            ),
            (
                E::UpdateProjectFromMain {
                    project: "heiko".into(),
                },
                true,
            ),
            (
                E::RebaseConflictedWorkspaceRun {
                    project: "heiko".into(),
                    run: run(),
                },
                true,
            ),
            (
                E::ResolveWorkspaceConflictsWithAgent {
                    project: "heiko".into(),
                    model: Default::default(),
                },
                true,
            ),
            (
                E::ApplyManualWorkspaceResolution {
                    project: "heiko".into(),
                    repo: "heiko".into(),
                    path: "src/lib.rs".into(),
                    choice:
                        heiko_ui_plugin::vcs::ManualConflictChoice::WorkingCopy,
                },
                true,
            ),
            (
                E::LoadProjectWorkspaceFileDiff {
                    project: "heiko".into(),
                    repo: "heiko".into(),
                    path: "src/lib.rs".into(),
                    diff_key: (String::new(), String::new()),
                },
                true,
            ),
            (
                E::OpenProjectTerminal {
                    project: "heiko".into(),
                    repo: None,
                },
                false,
            ),
            (
                E::OpenProjectInEditor {
                    project: "heiko".into(),
                    file: None,
                },
                false,
            ),
            (
                E::AddLocalRepo {
                    request: "folder-pick".into(),
                    folder: "/tmp/folder".into(),
                    project: "heiko".into(),
                },
                false,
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
        let every: Vec<usize> = (0..=57).collect();
        assert_eq!(seen, every, "the table has each variant once");
        for (event, asked) in &table {
            assert_eq!(event.from_phone(), *asked, "{event:?}");
        }
    }
}
