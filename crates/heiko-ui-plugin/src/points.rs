//! The extension points `heiko-ui` declares, and the context each gives
//! its contributions. A plugin contributes to them in its manifest.

use heiko_agent::tool::RunId;
use serde::{Deserialize, Serialize};

use crate::{
    host::{ProjectId, RepoId},
    manifest::{Point, PointCx},
    tree::Node,
    view::{
        NavEntry,
        PlanField,
        PluginStatus,
        RepoKind,
        RowNote,
        RunInfo,
        Waiting,
    },
    wire::AtKey,
};

/// No context: the app as a whole.
#[derive(Debug, Clone, Default)]
pub struct AtApp;

impl PointCx for AtApp {
    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::App)
    }
}

/// A project (ADR 0075): the scope of a plugin's data and pages.
#[derive(Debug, Clone)]
pub struct AtProject {
    pub project: ProjectId,
}

impl AtProject {
    pub fn new(project: impl Into<ProjectId>) -> Self {
        Self {
            project: project.into(),
        }
    }
}

impl PointCx for AtProject {
    fn key(&self) -> String {
        self.project.0.clone()
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Project {
            project: self.project.clone(),
        })
    }
}

/// First-run setup, as far as the person has come: the repositories
/// picked so far.
#[derive(Debug, Clone, Default)]
pub struct AtSetup {
    pub repos: Vec<SetupRepo>,
}

impl PointCx for AtSetup {}

/// A repository picked in first-run setup, as setup knows it so far.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct SetupRepo {
    /// Its name where it was picked: `owner/name` on GitHub.
    #[n(0)]
    pub name: String,
    /// heiko's id for it, once heiko lists it: its clone is made.
    #[n(1)]
    pub id: Option<RepoId>,
    /// Where it comes from: GitHub's URL for a clone from there.
    #[n(2)]
    pub remote: Option<String>,
    /// The person's folder for a repository worked on in place (ADR
    /// 0043); `None` for a clone heiko keeps.
    #[n(3)]
    pub folder: Option<std::path::PathBuf>,
    #[n(4)]
    pub clone: SetupClone,
}

/// How a picked repository's clone stands.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub enum SetupClone {
    /// Picked, not cloning yet.
    #[n(0)]
    Picked,
    /// How far it is, from 0 to 1.
    #[n(1)]
    Cloning(#[n(0)] f32),
    #[n(2)]
    Ready,
    #[n(3)]
    Failed(#[n(0)] String),
}

/// Where a plugin's step sits in first-run setup ([`SETUP`]): first,
/// or around the Repositories step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SetupAt {
    /// First: connecting heiko to a model, which what follows runs on
    /// (the provider's sign-in, ADR 0045).
    Model,
    /// Before the person picks repositories: a sign-in the list of
    /// repositories comes from.
    BeforeRepositories,
    /// Once the repositories are picked, before Ready.
    #[default]
    AfterRepositories,
}

/// A plugin's step in first-run setup ([`SETUP`]).
#[derive(PartialEq)]
pub struct SetupView {
    /// The plugin's name for the step, its own among its steps:
    /// `memories`.
    pub step: &'static str,
    /// Where it sits among setup's steps.
    pub at: SetupAt,
    /// What the step bar calls it: `Memories`.
    pub title: String,
    /// What setup's provider tabs call it when several plugins offer the
    /// model's step: `ChatGPT`. None takes its title.
    pub tab: Option<String>,
    /// The screen's headline, and the sentence under it.
    pub heading: String,
    pub detail: String,
    /// Under the headline: what the person chooses. It ends the step
    /// with [`crate::Handle::setup_done`]; heiko draws a way to skip it,
    /// unless it is `required`.
    pub body: Node,
    /// Whether setup cannot go on without it: the model's step.
    pub required: bool,
    /// How heiko's link to the service the step connects stands, for the
    /// handshake drawn above it; none draws it plain.
    pub link: Option<SetupLink>,
    /// When set, the step is shown as disabled in the provider switcher with
    /// this short note (for example, `"Soon"`) and skipped during onboarding
    /// navigation.
    pub disabled: Option<String>,
}

/// How heiko's link to a service stands in a setup step ([`SetupView`]):
/// what the handshake above it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetupLink {
    pub state: LinkState,
    /// What the line between heiko and the service says, above it and
    /// below: `plan usage`, `connected`.
    pub above: Option<String>,
    pub below: Option<String>,
}

/// The link's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// Not connected yet.
    Idle,
    /// Waiting on the person elsewhere, such as in the browser.
    Waiting,
    Connected,
    /// Connected, but the service holds back what heiko needs.
    Declined,
    /// The service refuses this account outright.
    Blocked,
    /// The last attempt failed.
    Failed,
}

/// A run.
#[derive(Debug, Clone)]
pub struct AtRun {
    pub run: RunInfo,
}

impl PointCx for AtRun {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        self.run.id.0.to_string()
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Run {
            run: self.run.id.clone(),
        })
    }
}

/// A message the person sent, in a run's transcript.
#[derive(Debug, Clone)]
pub struct AtMessage {
    pub run: RunInfo,
    pub text: String,
    /// Its place among the transcript's items, for element ids.
    pub index: usize,
}

impl PointCx for AtMessage {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        format!("{}-{}", self.run.id.0, self.index)
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Message {
            run: self.run.id.clone(),
            index: self.index,
        })
    }
}

/// One of the plugin's anchors in a run's transcript.
#[derive(Debug, Clone)]
pub struct AtAnchor {
    pub run: RunInfo,
    pub key: String,
    /// The anchor's place among the transcript's items, for element ids.
    pub index: usize,
}

impl PointCx for AtAnchor {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        format!("{}-{}", self.run.id.0, self.key)
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Anchor {
            run: self.run.id.clone(),
            key: self.key.clone(),
            index: self.index,
        })
    }
}

/// One of the plugin's context rewrites in a run's transcript.
#[derive(Debug, Clone)]
pub struct AtRewrite {
    pub run: RunInfo,
    /// What the plugin named it ([`crate::RunCx::rewrite`]).
    pub key: String,
    /// The context's tokens before and after it, when the run saw it.
    pub tokens: Option<(u64, u64)>,
    /// Its place among the transcript's items, for element ids.
    pub index: usize,
}

impl PointCx for AtRewrite {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        format!("{}-{}", self.run.id.0, self.key)
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Rewrite {
            run: self.run.id.clone(),
            key: self.key.clone(),
            index: self.index,
        })
    }
}

/// Changes as they sit on a run's stack, newest first: a landing's
/// preview, and the card a landing leaves in the parent's chat.
#[derive(Debug, Clone)]
pub struct AtChanges {
    /// The run whose chat shows them: the child's, in its landing's
    /// preview; the parent's, on the card a landing leaves.
    pub run: RunInfo,
    pub changes: Vec<crate::vcs::ChangeInfo>,
}

impl PointCx for AtChanges {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        let newest = self
            .changes
            .first()
            .map_or("", |change| change.commit_id.as_str());
        format!("{}-{newest}", self.run.id.0)
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Changes {
            run: self.run.id.clone(),
            changes: self.changes.clone(),
        })
    }
}

/// A tool call's card, with the anchors the plugin attached to it.
#[derive(Debug, Clone)]
pub struct AtCard {
    pub run: RunInfo,
    pub call_id: String,
    pub tool: String,
    /// The plugin's anchors on the card, in the order they came.
    pub keys: Vec<String>,
    /// What the call sent and returned. Shared: a card's points share it.
    pub data: std::sync::Arc<crate::CallData>,
    /// The argument worth reading at a glance.
    pub summary: String,
    /// What a plugin cut from its result, when one did.
    pub cut: Option<crate::OutputCut>,
}

/// What a plugin shows in a run's pane ([`PANE`]).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct PaneView {
    /// What the pane's bar, and the button that opens it, call it.
    #[n(0)]
    pub title: String,
    /// Grows each time the plugin has something new to show: the
    /// interface opens the pane when it grew since the run was last
    /// drawn.
    #[n(1)]
    pub fresh: u64,
    #[n(2)]
    pub body: Node,
}

impl PointCx for AtCard {
    fn run(&self) -> Option<&RunInfo> {
        Some(&self.run)
    }

    fn key(&self) -> String {
        format!("{}-{}", self.run.id.0, self.call_id)
    }

    fn wire(&self) -> Option<AtKey> {
        Some(AtKey::Card {
            run: self.run.id.clone(),
            call: self.call_id.clone(),
        })
    }
}

/// A suggestion for the composer of a new run ([`COMPOSER_HINT`]).
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ComposerHint {
    /// What the empty composer says: `Retry the flaky sync test`.
    #[n(0)]
    pub placeholder: String,
    /// What Tab puts in it, to send as it is or change first.
    #[n(1)]
    pub prompt: String,
}

/// What a run's composer answers ([`COMPOSER_ANSWER`]): while a
/// plugin waits on the person's own words, the composer says
/// `placeholder`, and what they send goes to the plugin's `action`,
/// with `args` and the words as `text`, in place of a message to the
/// run.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct ComposerAnswer {
    /// What the empty composer says: `Or answer in your own words`.
    #[n(0)]
    pub placeholder: String,
    /// The plugin's action the words go to.
    #[n(1)]
    pub action: String,
    #[cbor(n(2), with = "heiko_ai::cbor_json")]
    #[serde(default)]
    pub args: serde_json::Value,
}

/// What a plugin puts in a project's inbox ([`INBOX`], ADR 0075): a
/// thing that waits on the person, answered where it is listed. The
/// plugin lists it while it waits, and stops once it is answered.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct InboxItem {
    /// The plugin's own name for it, the same while it waits: `held-41`.
    #[n(0)]
    pub id: String,
    /// What it is drawn with, before its title.
    #[n(1)]
    #[serde(default)]
    pub mark: InboxMark,
    /// Whose it is: `Constitution`.
    #[n(2)]
    #[serde(default)]
    pub title: String,
    /// One line under the title: `Rule R6 holds a final answer`.
    #[n(3)]
    #[serde(default)]
    pub line: String,
    /// When it started to wait, in seconds since the epoch.
    #[n(4)]
    #[serde(default)]
    pub at: Option<i64>,
    /// The run it holds, when it holds one: then it is that run's one
    /// item, in place of what the run would wait for otherwise.
    #[n(5)]
    #[serde(default)]
    pub run: Option<RunId>,
    /// The id of the issue it is about: what Enter opens, with no run.
    #[n(6)]
    #[serde(default)]
    pub issue: Option<String>,
    /// What it is about, drawn beside the list over its answers.
    #[n(7)]
    #[serde(default = "nothing")]
    pub detail: Node,
    /// What the card of answers says: `This final answer is held`.
    #[n(8)]
    #[serde(default)]
    pub prompt: String,
    /// The person's answers, in order.
    #[n(9)]
    #[serde(default)]
    pub actions: Vec<InboxAction>,
    /// The way to the rest of it, in the detail's bar: `All rules`.
    #[n(10)]
    #[serde(default)]
    pub open: Option<InboxOpen>,
}

fn nothing() -> Node {
    Node::empty()
}

/// What an [`InboxItem`] is drawn with: one of the interface's icons,
/// or the icon of a state.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum InboxMark {
    #[n(0)]
    Icon(#[n(0)] heiko_ui_data::assets::Icon),
    #[n(1)]
    Status(#[n(0)] crate::tree::State),
}

impl Default for InboxMark {
    fn default() -> Self {
        Self::Icon(heiko_ui_data::assets::Icon::Note)
    }
}

/// One of the person's answers to an [`InboxItem`]: a button that
/// carries out one of the plugin's actions.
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
pub struct InboxAction {
    /// `Send it back`.
    #[n(0)]
    #[serde(default)]
    pub label: String,
    /// The plugin's action, as a button of its page of the project
    /// carries it out.
    #[n(1)]
    #[serde(default)]
    pub action: String,
    #[cbor(n(2), with = "heiko_ai::cbor_json")]
    #[serde(default)]
    pub args: serde_json::Value,
    /// The answer the card leads with.
    #[n(3)]
    #[serde(default)]
    pub primary: bool,
    /// What Done says of the item once this answered it: `You sent it
    /// back`. Empty says the label.
    #[n(4)]
    #[serde(default)]
    pub said: String,
}

/// The way from an [`InboxItem`] to the page it is part of.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct InboxOpen {
    /// `All rules`.
    #[n(0)]
    pub label: String,
    #[n(1)]
    #[serde(default)]
    pub link: crate::Link,
}

/// The project's issues ([`ISSUES`], ADR 0075), as the plugin that keeps
/// them gives them: core knows an issue as an id on a run, and reads the
/// rest here.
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
pub struct IssueBook {
    /// The board's columns, in order.
    #[n(0)]
    #[serde(default)]
    pub columns: Vec<IssueColumn>,
    /// Every issue, in the order its column lists them.
    #[n(1)]
    #[serde(default)]
    pub issues: Vec<IssueHead>,
    /// The moves that wait for the person.
    #[n(2)]
    #[serde(default)]
    pub moves: Vec<ProposedMove>,
    /// What the person can narrow the issues by.
    #[n(3)]
    #[serde(default)]
    pub filters: Vec<IssueFilter>,
    /// The plugin's other views of them: `Graph`.
    #[n(4)]
    #[serde(default)]
    pub views: Vec<IssueView>,
    /// The plugin's action that makes an issue with no run ("Save for
    /// later"), called with `{ text }`.
    #[n(5)]
    #[serde(default)]
    pub save: Option<String>,
    /// The plugin's action that links or removes an external GitHub
    /// issue (`owner/repo#number`) on an issue, called with
    /// `{ issue, ref?, repo?, number?, remove? }` (ADR 0077).
    #[n(6)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_github: Option<String>,
    /// The plugin's action that edits an issue with no run (ADR 0079),
    /// called with `{ issue, title?, description?, priority? }`.
    #[n(7)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit: Option<String>,
}

impl IssueBook {
    /// The issue with the id `id`.
    pub fn issue(&self, id: &str) -> Option<&IssueHead> {
        self.issues.iter().find(|issue| issue.id == id)
    }

    /// The issues in the column with the id `column`, in its order.
    pub fn in_column<'a>(
        &'a self,
        column: &'a str,
    ) -> impl Iterator<Item = &'a IssueHead> + 'a {
        self.issues
            .iter()
            .filter(move |issue| issue.column == column)
    }

    /// The moves of the issue with the id `issue` that wait for the
    /// person.
    pub fn moves_of<'a>(
        &'a self,
        issue: &'a str,
    ) -> impl Iterator<Item = &'a ProposedMove> + 'a {
        self.moves
            .iter()
            .filter(move |proposed| proposed.issue == issue)
    }
}

/// A column of the board ([`IssueBook::columns`]).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct IssueColumn {
    #[n(0)]
    pub id: String,
    /// `In progress`.
    #[n(1)]
    #[serde(default)]
    pub title: String,
}

/// An issue as its card, its row and its page's head show it.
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
pub struct IssueHead {
    /// What the plugin calls it, and what a run records: `is-7a20`.
    #[n(0)]
    pub id: String,
    #[n(1)]
    #[serde(default)]
    pub title: String,
    #[n(2)]
    #[serde(default)]
    pub description: String,
    /// The id of the column it is in.
    #[n(3)]
    #[serde(default)]
    pub column: String,
    /// `P2`.
    #[n(4)]
    #[serde(default)]
    pub priority: String,
    /// Who made it.
    #[n(5)]
    #[serde(default)]
    pub maker: IssueMaker,
    /// The run it was made in, when an agent made it.
    #[n(6)]
    #[serde(default)]
    pub made_in: Option<RunId>,
    /// When it was made, in seconds since the epoch.
    #[n(7)]
    #[serde(default)]
    pub created: Option<i64>,
    /// The runs that work on it, oldest first.
    #[n(8)]
    #[serde(default)]
    pub runs: Vec<RunId>,
    /// The issues it waits on.
    #[n(9)]
    #[serde(default)]
    pub waits_on: Vec<IssueRef>,
    /// The issues that wait on it.
    #[n(10)]
    #[serde(default)]
    pub blocks: Vec<IssueRef>,
    /// The ids of the filters it passes.
    #[n(11)]
    #[serde(default)]
    pub tags: Vec<String>,
    /// The id of the filter that shows it: it is hidden unless that
    /// filter is on.
    #[n(12)]
    #[serde(default)]
    pub shown_by: Option<String>,
    /// Multi-repo pull requests opened for this issue (ADR 0077).
    #[n(13)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prs: Vec<IssuePr>,
    /// Optional external GitHub Issues linked to this issue (ADR 0077).
    #[n(14)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub github_issues: Vec<GithubIssueLink>,
    /// The moves the person may make by hand, with no run (ADR 0079):
    /// `Block`, `Close`, `Reopen`, in the order the page offers them.
    #[n(15)]
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub triage: Vec<MoveAnswer>,
}

/// A pull request tracked on an [`IssueHead`] (ADR 0077).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct IssuePr {
    /// Repository full name (`owner/name`) or short project repo name.
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub number: u64,
    #[n(2)]
    #[serde(default)]
    pub url: String,
    /// `open`, `draft`, `merged`, `closed`.
    #[n(3)]
    #[serde(default)]
    pub state: String,
    /// `none`, `running`, `passed`, `failed`.
    #[n(4)]
    #[serde(default)]
    pub checks: String,
    /// `none`, `pending`, `approved`, `changes_requested`.
    #[n(5)]
    #[serde(default)]
    pub review: String,
}

/// An external GitHub Issue linked to an [`IssueHead`] (ADR 0077).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct GithubIssueLink {
    /// Repository full name (`owner/name`).
    #[n(0)]
    pub repo: String,
    #[n(1)]
    pub number: u64,
    #[n(2)]
    #[serde(default)]
    pub title: String,
    #[n(3)]
    #[serde(default)]
    pub url: String,
}

/// Who made an issue.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum IssueMaker {
    #[default]
    #[n(0)]
    Person,
    #[n(1)]
    Agent,
}

/// Another issue, as one names it.
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct IssueRef {
    #[n(0)]
    pub id: String,
    #[n(1)]
    #[serde(default)]
    pub title: String,
}

/// What the person can narrow the issues by ([`IssueBook::filters`]).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct IssueFilter {
    #[n(0)]
    pub id: String,
    #[n(1)]
    #[serde(default)]
    pub label: String,
}

/// Another view the plugin has of the issues ([`IssueBook::views`]).
#[derive(
    Debug,
    Clone,
    Default,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct IssueView {
    /// `Graph`.
    #[n(0)]
    pub label: String,
    /// The page that draws it.
    #[n(1)]
    #[serde(default)]
    pub link: crate::Link,
}

/// A move of an issue to another column that a run proposed, and that
/// waits for the person: a run never moves a card by itself (ADR 0075).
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
pub struct ProposedMove {
    #[n(0)]
    pub id: String,
    /// The id of the issue that moves.
    #[n(1)]
    pub issue: String,
    /// The run that proposed it.
    #[n(2)]
    #[serde(default)]
    pub run: Option<RunId>,
    /// The id of the column it moves to.
    #[n(3)]
    #[serde(default)]
    pub to: String,
    /// `Landed in heiko-agent`.
    #[n(4)]
    #[serde(default)]
    pub title: String,
    /// `Landed. Move is-7a20 to Done?`
    #[n(5)]
    #[serde(default)]
    pub line: String,
    /// What moves it.
    #[n(6)]
    #[serde(default)]
    pub confirm: MoveAnswer,
    /// What leaves it where it is.
    #[n(7)]
    #[serde(default)]
    pub refuse: MoveAnswer,
}

/// One of the person's two answers to a [`ProposedMove`]: a button that
/// carries out one of the plugin's actions.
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
pub struct MoveAnswer {
    /// `Move to Done`.
    #[n(0)]
    #[serde(default)]
    pub label: String,
    /// The plugin's action, as a button of its page of the project
    /// carries it out.
    #[n(1)]
    #[serde(default)]
    pub action: String,
    #[cbor(n(2), with = "heiko_ai::cbor_json")]
    #[serde(default)]
    pub args: serde_json::Value,
}

/// An item in a run's transcript, at a plugin's anchor.
pub const TRANSCRIPT: Point<AtAnchor> = Point::new("heiko.run.transcript");
/// One of the plugin's context rewrites, drawn whole.
pub const REWRITE: Point<AtRewrite> = Point::new("heiko.run.rewrite");
/// Under the inspector's context meter.
pub const CONTEXT: Point<AtRun> = Point::new("heiko.run.context");
/// A tool call's card, drawn by the plugin whose tool it is: the first
/// to answer draws it.
pub const CARD: Point<AtCard, crate::step::Step> = Point::new("heiko.run.card");
/// Beside a tool card's title.
pub const CARD_BADGE: Point<AtCard> = Point::new("heiko.run.card.badge");
/// Under a tool card's body.
pub const CARD_BODY: Point<AtCard> = Point::new("heiko.run.card.body");
/// What a tool card says of its run, for the compare screen's branch:
/// the stat's name, its value, and a `Danger` tone when it failed. The
/// newest card with one says it: a test run's counts, from a command's
/// output.
pub const CARD_STAT: Point<AtCard, PluginStatus> =
    Point::new("heiko.run.card.stat");
/// Changes a landing brings, drawn by the VCS slot's plugin: the first
/// contribution draws them.
pub const CHANGES: Point<AtChanges> = Point::new("heiko.run.changes");
/// A kind of repository the plugin makes, with a section of the sidebar
/// and of the phone's list for them.
pub const REPO_KIND: Point<AtApp, RepoKind> = Point::new("heiko.sidebar.kind");
/// At the end of a repository's row in its kind's section: where it
/// stands, as an agent's `working` or when it wakes.
pub const KIND_ROW_END: Point<AtProject> = Point::new("heiko.sidebar.kind.end");
/// Under a repository's row in its kind's section while the row is
/// open, and under its name on the phone: its last word.
pub const KIND_ROW_LINE: Point<AtProject> =
    Point::new("heiko.sidebar.kind.line");
/// What waits on the person among the plugin's things: each new one is
/// a notice while they are away, on the computer and on the phone.
pub const WAITING: Point<AtApp, Waiting> = Point::new("heiko.app.waiting");
/// What the run is doing now, after "working" in its header while it is
/// live: the step in progress (heiko-todo's). The first contribution is
/// shown.
pub const RUN_DOING: Point<AtRun, String> = Point::new("heiko.run.doing");
/// Above a run's transcript.
pub const RUN_BANNER: Point<AtRun> = Point::new("heiko.run.banner");
/// A section of the run inspector.
pub const INSPECTOR: Point<AtRun> = Point::new("heiko.run.inspector");
/// The plugin's line in the run's plugin list.
pub const STATUS: Point<AtRun, PluginStatus> = Point::new("heiko.run.status");
/// A field of the run's plan.
pub const PLAN: Point<AtRun, PlanField> = Point::new("heiko.run.plan");
/// Where on the context meter the plugin steps in, as a share of the
/// window.
pub const CONTEXT_TRIGGER: Point<AtRun, f32> =
    Point::new("heiko.run.context.trigger");
/// A line and small print on a run's row in the sidebar: a goal's.
pub const RUN_ROW: Point<AtRun, RowNote> = Point::new("heiko.sidebar.run.row");
/// What a live run waits on the person to answer, while it waits: a
/// question heiko-ask holds the run for. The first contribution says it.
/// The run's row says the run asks, and a notification shows the
/// question while heiko's window is not focused.
pub const ASKS: Point<AtRun, String> = Point::new("heiko.run.asks");
/// A message the person sent, or heiko did, drawn by the plugin that reads
/// it as its own (a `/goal`, an agent's events); the first contribution
/// draws it.
pub const USER_MESSAGE: Point<AtMessage> = Point::new("heiko.run.user_message");
/// The sidebar's own entries, above the repositories.
pub const SIDEBAR: Point<AtApp, NavEntry> = Point::new("heiko.sidebar");
/// Entries of the sidebar's Everywhere, after History: Phones.
pub const EVERYWHERE: Point<AtApp, NavEntry> =
    Point::new("heiko.sidebar.everywhere");
/// Entries under each repository in the sidebar and the phone's Runs
/// list.
pub const SIDEBAR_PROJECT: Point<AtProject, NavEntry> =
    Point::new("heiko.sidebar.project");
/// What waits on the person in a project, beyond what its runs wait
/// for (ADR 0075): every contribution is an item of the project's
/// inbox, in the plugins' order.
pub const INBOX: Point<AtProject, InboxItem> =
    Point::new("heiko.project.inbox");
/// A section of the Models screen.
pub const MODELS: Point<AtApp> = Point::new("heiko.models.section");
/// Hits search offers besides the navigation's entries.
pub const SEARCH: Point<AtApp, NavEntry> = Point::new("heiko.search");
/// A step on a run's Plan screen: what the plugin's `start` decided.
pub const PLAN_STEPS: Point<AtRun> = Point::new("heiko.run.plan.steps");
/// What the model picker says auto does, under its efforts.
pub const PICKER_AUTO: Point<AtApp, String> = Point::new("heiko.picker.auto");
/// In the composer's place under a run's transcript, while a plugin
/// needs the person's input there more than a message: a question the
/// run waits on. The first contribution draws in its place; the
/// composer comes back once none does.
pub const COMPOSER: Point<AtRun> = Point::new("heiko.run.composer");
/// A line between a run's transcript and its composer, which stays: a
/// note the person may act on while it is new (heiko-watcher's). Every
/// contribution is drawn, in order.
pub const COMPOSER_BAND: Point<AtRun> = Point::new("heiko.run.composer.band");
/// What the composer under a live run answers, while a plugin waits on
/// the person's own words more than a message: a question the run
/// asks, which the composer answers in place of steering the run. The
/// first contribution takes what is sent; the composer stays.
pub const COMPOSER_ANSWER: Point<AtRun, ComposerAnswer> =
    Point::new("heiko.run.composer.answer");
/// What the composer of a new run in a repository says while it is
/// empty, and the prompt Tab puts in it: a suggestion of the next run
/// (ADR 0063). The first contribution is shown; with none, the composer
/// keeps its own.
pub const COMPOSER_HINT: Point<AtProject, ComposerHint> =
    Point::new("heiko.project.composer.hint");
/// The project's issues (ADR 0075), from the plugin that keeps them: the
/// first contribution is the project's.
pub const ISSUES: Point<AtProject, IssueBook> =
    Point::new("heiko.project.issues");
/// Entries in a repository's menu in the sidebar, after heiko's own: a
/// setting the plugin keeps per repository.
pub const PROJECT_MENU: Point<AtProject> =
    Point::new("heiko.sidebar.project.menu");
/// Buttons in a repository page's header, before its New run: what the
/// plugin does for the whole repository. Every contribution is drawn, in
/// order.
pub const PROJECT_ACTIONS: Point<AtProject> =
    Point::new("heiko.project.actions");

/// An item in the status bar under the desktop, after heiko's own news and
/// the jobs going on: what the plugin has to say that is not a job,
/// drawn from its data. Every contribution is drawn, in order; the bar
/// shows while any is. A phone has no status bar.
pub const ACTIVITY: Point<AtApp> = Point::new("heiko.status.activity");
/// A step of first-run setup, before Repositories or between them and
/// Ready as its [`SetupView::at`] says, in the registry's order: the
/// step bar counts it. A contribution that gives
/// none for the setup at hand is not a step, and the bar does not count
/// it. Setup is on the desktop only.
pub const SETUP: Point<AtSetup, SetupView> = Point::new("heiko.setup.step");

/// A wide pane beside a run's transcript, for what the run made for the
/// person to look at. The first contribution draws it, in the
/// inspector's place on a desktop and over the run on a phone, while the
/// person keeps it open. A plugin opens it with
/// [`crate::Handle::open_pane`].
pub const PANE: Point<AtRun, PaneView> = Point::new("heiko.run.pane");

/// Every point `heiko-ui` declares.
pub const ALL: [&str; 39] = [
    CARD.name,
    CARD_STAT.name,
    CHANGES.name,
    REPO_KIND.name,
    KIND_ROW_END.name,
    KIND_ROW_LINE.name,
    WAITING.name,
    TRANSCRIPT.name,
    REWRITE.name,
    CONTEXT.name,
    CARD_BADGE.name,
    CARD_BODY.name,
    RUN_DOING.name,
    RUN_BANNER.name,
    INSPECTOR.name,
    STATUS.name,
    PLAN.name,
    CONTEXT_TRIGGER.name,
    RUN_ROW.name,
    ASKS.name,
    USER_MESSAGE.name,
    SIDEBAR.name,
    EVERYWHERE.name,
    SIDEBAR_PROJECT.name,
    INBOX.name,
    MODELS.name,
    SEARCH.name,
    PLAN_STEPS.name,
    PICKER_AUTO.name,
    COMPOSER.name,
    COMPOSER_BAND.name,
    COMPOSER_ANSWER.name,
    COMPOSER_HINT.name,
    ISSUES.name,
    PROJECT_MENU.name,
    PROJECT_ACTIONS.name,
    ACTIVITY.name,
    SETUP.name,
    PANE.name,
];
