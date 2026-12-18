//! Typed, renderer-agnostic Luau UI dispatch command contract.
//!
//! Every `{ kind = "..." }` control payload emitted by Luau screens decodes
//! once into [`UiCommand`] by inspecting `"kind"` and deserializing directly
//! into the owning domain sub-enum.

use serde::Deserialize;

/// Unified typed UI command dispatched from Luau controls.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    Shell(ShellCommand),
    Workspace(WorkspaceEnvelope),
    Review(ReviewCommand),
    Models(ModelsCommand),
    Issues(IssuesCommand),
    Setup(SetupCommand),
    Nav(NavCommand),
    Run(RunCommand),
    Agents(AgentsCommand),
    PluginDetails(PluginDetailsCommand),
}

impl UiCommand {
    /// Parses a Luau `{ kind = "..." }` JSON payload into a typed [`UiCommand`]
    /// in a single O(1) dispatch on `"kind"`.
    pub fn from_value(value: serde_json::Value) -> Option<Self> {
        let kind = value.get("kind").and_then(serde_json::Value::as_str)?;
        if kind.starts_with("workspace_") {
            serde_json::from_value(value).ok().map(Self::Workspace)
        } else if kind.starts_with("review_") || kind.starts_with("compare_") {
            serde_json::from_value(value).ok().map(Self::Review)
        } else if kind.starts_with("models_")
            || kind.starts_with("openrouter_")
            || kind.starts_with("google_")
            || kind.starts_with("chatgpt_")
            || kind.starts_with("decide_")
            || kind.starts_with("agent_keys_")
        {
            serde_json::from_value(value).ok().map(Self::Models)
        } else if kind.starts_with("issues_") || kind.starts_with("issue_") {
            serde_json::from_value(value).ok().map(Self::Issues)
        } else if kind.starts_with("setup_")
            || kind.starts_with("pair_flow_")
            || kind.starts_with("phones_")
            || kind.starts_with("repo_")
        {
            serde_json::from_value(value).ok().map(Self::Setup)
        } else if kind.starts_with("active_work_")
            || kind.starts_with("history_")
            || kind.starts_with("sidebar_")
            || kind.starts_with("phone_")
            || kind.starts_with("inbox_")
            || kind.starts_with("plugin_chats_")
            || kind.starts_with("plugin_directory_")
        {
            serde_json::from_value(value).ok().map(Self::Nav)
        } else if kind.starts_with("new_run_")
            || kind.starts_with("run_")
            || kind.starts_with("transcript_")
            || kind.starts_with("inspector_")
            || kind.starts_with("composer_")
        {
            serde_json::from_value(value).ok().map(Self::Run)
        } else if kind.starts_with("agents_")
            || kind.starts_with("agent_panel_")
            || kind.starts_with("agent_wakes_")
        {
            serde_json::from_value(value).ok().map(Self::Agents)
        } else if kind.starts_with("plugin_details_") {
            serde_json::from_value(value).ok().map(Self::PluginDetails)
        } else {
            serde_json::from_value(value).ok().map(Self::Shell)
        }
    }
}

/// Core shell and navigation commands dispatched from Luau controls.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ShellCommand {
    /// Navigates back in workspace history.
    Back,
    /// Navigates to a top-level workspace screen by slug name.
    Navigate { route: String },
    /// Navigates to a typed client route.
    NavigateRoute { route: crate::route::Route },
    /// Switches the active project.
    SelectProject { project: String },
    /// Opens a declared client overlay by id.
    OpenOverlay { id: String },
    /// Dismisses the topmost client overlay if it matches `id`.
    DismissOverlay { id: String },
    /// Cancels the project-creation popover.
    ProjectPickerCancel,
    /// Submits the project-creation popover.
    ProjectPickerSubmit,
    /// Opens a search palette result row by id.
    SearchOpen { row: String },
    /// Closes the search palette.
    SearchClose,
    /// Applies an agent-form action.
    AgentForm { action: crate::agent_form::Action },
    /// Patches or unsets keys in a unified settings namespace (`heiko.settings.set`/`reset`).
    SettingsPatch {
        namespace: String,
        #[serde(default)]
        project: Option<String>,
        #[serde(default)]
        patch: serde_json::Value,
        #[serde(default)]
        unset: Vec<String>,
    },
}

/// Manual conflict resolution choice sent from the workspace conflicts screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ManualChoicePayload {
    WorkingCopy,
    KeepPresent,
    Delete,
}

/// Repository + file path reference sent from workspace diff/conflict actions.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct FileRef {
    pub repo: String,
    pub path: String,
}

/// Envelope pairing a workspace command with the target project id.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct WorkspaceEnvelope {
    pub project: String,
    #[serde(flatten)]
    pub event: WorkspaceCommand,
}

/// Workspace, diff, conflict, move, discard, and extract commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[allow(clippy::enum_variant_names)]
pub enum WorkspaceCommand {
    WorkspaceToggleExclude {
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceOpenRun {
        run: String,
    },
    WorkspaceRebaseRun {
        snapshot_revision: u64,
        run: String,
    },
    #[serde(alias = "workspace_move_cancel_queued_route")]
    WorkspaceCancelQueuedRoute {
        snapshot_revision: u64,
    },
    WorkspaceRetryRefresh {
        snapshot_revision: u64,
    },
    WorkspaceUpdateFromMain {
        snapshot_revision: u64,
    },
    WorkspaceResolveWithAgent {
        snapshot_revision: u64,
    },
    WorkspaceOpenTerminal,
    WorkspaceLaunchTerminal {
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceCloseTerminalPicker,
    WorkspaceOpenEditor,
    WorkspaceAddRepositories,

    WorkspaceDiffSetRepoFilter {
        #[serde(default)]
        repo: Option<String>,
    },
    WorkspaceDiffSetRunFilter {
        #[serde(default)]
        run: Option<String>,
    },
    WorkspaceDiffClearFilters,
    WorkspaceDiffSelectFile {
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceDiffRetryFileDiff {
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceConflictsExcludeRun {
        snapshot_revision: u64,
        run: String,
    },
    WorkspaceConflictsApplyManualResolution {
        snapshot_revision: u64,
        #[serde(flatten)]
        file: FileRef,
        choice: ManualChoicePayload,
    },
    WorkspaceConflictsResolveWithAgent {
        snapshot_revision: u64,
    },
    WorkspaceConflictsOpenInEditor {
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceMovePickTargetRun {
        run: String,
    },
    WorkspaceMoveToRun {
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveStartNewRun {
        snapshot_revision: u64,
    },
    WorkspaceMoveChooseDependencyFork {
        snapshot_revision: u64,
        parent_run: String,
    },
    WorkspaceMoveChooseDependencyMove {
        snapshot_revision: u64,
        target_run: String,
    },
    WorkspaceMoveDismissDependency {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_offer")]
    WorkspaceMoveClickDiscard,
    #[serde(alias = "workspace_discard_confirm")]
    WorkspaceMoveConfirmDiscard {
        snapshot_revision: u64,
    },
    #[serde(alias = "workspace_discard_cancel")]
    WorkspaceMoveCancelDiscard,
    WorkspaceMoveSelectDirtyFile {
        #[serde(flatten)]
        file: FileRef,
    },
    WorkspaceMoveOpenDirtyInEditor {
        #[serde(flatten)]
        file: FileRef,
    },

    WorkspaceExtractStart {
        snapshot_revision: u64,
    },
    WorkspaceExtractOpenCreatedRun {
        run: String,
    },
}

/// Review & ship and Compare forks commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewCommand {
    ReviewSelectRepo {
        repo: String,
    },
    ReviewOpenLink {
        repo: String,
    },
    ReviewBackToRun,
    ReviewDraftWrite {
        run: String,
    },
    ReviewOpen {
        run: String,
        proposal_version: String,
    },
    ReviewMerge {
        run: String,
        revisions_digest: String,
    },
    CompareKeepMain {
        main_id: String,
        fork_id: String,
    },
    CompareKeepFork {
        main_id: String,
        fork_id: String,
    },
    CompareRequestDropFork {
        main_id: String,
        fork_id: String,
    },
    CompareConfirmDropFork {
        main_id: String,
        fork_id: String,
    },
    CompareCancelDrop,
    CompareBack,
}

/// Models, OAuth provider accounts, decide settings, and agent keys commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelsCommand {
    ModelsSelect {
        row: String,
    },
    ModelsRefresh,
    ModelsToggleSelector {
        target: String,
    },
    ModelsSetAppModel {
        choice: String,
        #[serde(default)]
        model: Option<String>,
    },
    ModelsSetPluginModel {
        plugin: String,
        choice: String,
        #[serde(default)]
        model: Option<String>,
    },
    OpenrouterSignIn,
    OpenrouterCancel {
        attempt: u64,
    },
    OpenrouterSwitch {
        id: String,
    },
    OpenrouterSignOut,
    GoogleSignIn {
        force_consent: bool,
    },
    GoogleCancel {
        attempt: u64,
    },
    GoogleSwitch {
        id: String,
    },
    GoogleSignOut,
    ChatgptSignIn {
        #[serde(default)]
        account: Option<String>,
        consent: bool,
    },
    ChatgptCancel {
        attempt: u64,
    },
    ChatgptSwitch {
        id: String,
    },
    ChatgptSignOut,
    ChatgptContinue,
    DecideOpenKeyPage,
    DecideRequestEntry,
    DecideForget,
    AgentKeysOpenFull {
        project_id: String,
    },
    AgentKeysBack,
    AgentKeysBeginSet {
        agent: String,
        #[serde(default)]
        name: Option<String>,
    },
    AgentKeysCancelEntry,
    AgentKeysRequestRemove {
        agent: String,
        name: String,
    },
}

/// Issues board, issue detail, and issue triage commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IssuesCommand {
    IssuesBoardMode {
        mode: String,
    },
    IssuesBoardColumn {
        column: String,
    },
    IssuesBoardFilter {
        filter: String,
    },
    IssuesBoardOpenView {
        view: String,
    },
    IssuesBoardOpenIssue {
        issue: String,
    },
    IssuesBoardStartRun {
        id: String,
    },
    IssuesBoardNewIssue,
    IssueDetailBack,
    IssueDetailStartRun {
        project: String,
        issue: String,
    },
    IssueDetailOpenDep {
        issue: String,
    },
    IssueDetailOpenRun {
        run: String,
    },
    IssueDetailOpenEdit {
        project: String,
        issue: String,
    },
    IssueTriageSetPriority {
        project: String,
        issue: String,
        priority: String,
    },
    IssueTriageMove {
        project: String,
        issue: String,
        to: String,
        #[serde(default)]
        reason: Option<String>,
    },
    IssueTriageConfirmProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
        #[serde(default)]
        to: Option<String>,
    },
    IssueTriageRefuseProposal {
        project: String,
        issue: String,
        move_id: String,
        base: String,
        #[serde(default)]
        to: Option<String>,
    },
}

/// Onboarding setup, phone pairing, phone management, and repository management commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupCommand {
    SetupStart,
    SetupSelect { package: String, step: String },
    SetupSkip,
    SetupCancel,
    SetupReposToggle { row: String },
    SetupReposRetry,
    SetupReposMore,
    SetupReposSubmit,
    SetupReposSkip,
    SetupReadyStart,
    SetupReadySkip,
    SetupReadyRetry { row: String },
    PairFlowScan,
    PairFlowAddress,
    PairFlowBack,
    PairFlowCancel,
    PairFlowDone,
    PhonesSetAllowed { allowed: bool },
    PhonesListenOn { id: String },
    PhonesRevoke { id: String, paired_at: String },
    RepoRowToggle { repository: String },
    RepoRowUpdate { repository: String },
    RepoRowRemove { repository: String },
    RepoRowOpenPicker { repository: String },
    RepoRowClosePicker,
    RepoRowMove { repository: String, project: String },
    RepoAddClone,
    RepoAddChooseFolder,
    RepoAddRetryClone { row: String },
}

/// Sidebar, phone nav, active work, history, inbox, plugin chats, and plugin directory commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NavCommand {
    ActiveWorkOpen {
        run: String,
    },
    ActiveWorkStop {
        run: String,
    },
    ActiveWorkClose {
        run: String,
    },
    HistoryOpen {
        run: String,
        #[serde(default)]
        project: Option<String>,
    },
    SidebarOpen {
        row: String,
    },
    SidebarToggleGroup {
        row: String,
    },
    PhoneNav {
        action: String,
    },
    PhoneTab {
        tab: String,
    },
    InboxTab {
        done: bool,
    },
    InboxNewRun,
    InboxSelect {
        row: String,
    },
    InboxPreview {
        row: String,
    },
    InboxPreviewBack,
    InboxPreviewOpenRun,
    InboxPreviewSend,
    InboxPreviewAnswer {
        id: String,
    },
    PluginChatsWritePlugin,
    PluginChatsSelectScope {
        entry: String,
        project_id: String,
    },
    PluginChatsOpenChat {
        run_id: String,
    },
    PluginDirectoryOpen {
        package: String,
    },
    PluginDirectorySetEnabled {
        package: String,
        enabled: bool,
        #[serde(default)]
        revision: Option<String>,
    },
    PluginDirectoryChooseRole {
        slot: String,
        candidate: String,
    },
    PluginDirectoryChooseTitlePolicy {
        package: String,
    },
    PluginDirectoryResetTitlePolicy,
    PluginDirectoryWrite,
}

/// Run, transcript, inspector, and composer commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunCommand {
    NewRunRetryLaunch {
        request: String,
    },
    NewRunEditLaunch {
        request: String,
    },
    NewRunDismissLaunch {
        request: String,
    },
    NewRunOpenRecentRun {
        run: String,
    },
    RunHeaderOpenReview,
    RunHeaderFork,
    RunHeaderCancel,
    RunHeaderDismissAlert,
    RunHeaderRetryFork,
    RunHeaderEditFork,
    RunHeaderDismissFork,
    RunSteerCancelRun {
        run: String,
    },
    RunSteerRecover {
        run: String,
        steer_id: u64,
    },
    RunSteerDismiss {
        run: String,
        steer_id: u64,
    },
    RunSteerOpenParent {
        run: String,
    },
    RunSteerStartNewRun,
    RunForkAt {
        turn: u32,
    },
    RunForkRetry {
        request: String,
    },
    RunForkEditDraft {
        request: String,
    },
    RunForkDismiss {
        request: String,
    },
    TranscriptSelect {
        item: String,
    },
    TranscriptFork {
        turn: u32,
    },
    TranscriptJumpToLatest,
    TranscriptOpenLink {
        url: String,
    },
    TranscriptToggleTool {
        call_id: String,
    },
    InspectorToggle,
    InspectorSelect {
        section: String,
    },
    InspectorToggleEvents,
    ComposerSubmitSend {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitSave {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitRetrySave {
        draft_key: String,
        draft_version: String,
    },
    ComposerSubmitRestoreSavedDraft {
        draft_key: String,
    },
    ComposerSubmitDismissSave {
        draft_key: String,
    },
    ComposerContextToggleIssuePicker,
    ComposerContextSelectIssue {
        id: Option<String>,
    },
    ComposerContextApplyHint,
    ComposerMediaRemove {
        id: String,
    },
    ComposerMediaPreview {
        id: String,
    },
    ComposerModelToggle {
        menu: String,
    },
    ComposerModelSelectModel {
        id: String,
    },
    ComposerModelSelectEffort {
        effort: String,
    },
    ComposerModelSelectSpeed {
        speed: String,
    },
    ComposerModelClose,
    ComposerSlashToggle,
    ComposerSlashDismiss,
    ComposerSlashSelect {
        name: String,
    },
}

/// Agents overview, notices, panel, and scheduled wakes commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentsCommand {
    AgentsOverviewOpenChat {
        id: String,
    },
    AgentsOverviewOpenProject {
        id: String,
    },
    AgentsOverviewNewAgent,
    AgentsOverviewAllowMore {
        id: String,
    },
    AgentsNoticesSetDraft {
        agent: String,
        notice_id: String,
        text: String,
    },
    AgentsNoticesAnswer {
        agent: String,
        notice_id: String,
        answer: String,
    },
    AgentsNoticesDismiss {
        agent: String,
        notice_id: String,
    },
    AgentPanelOpenDetails,
    AgentPanelPause {
        agent: String,
    },
    AgentPanelResume {
        agent: String,
    },
    AgentPanelAllowMore {
        agent: String,
    },
    AgentWakesOpenFull {
        project_id: String,
    },
    AgentWakesBack,
    AgentWakesRequestUnschedule {
        agent: String,
        name: String,
    },
    AgentWakesCancelConfirm,
    AgentWakesConfirmUnschedule {
        agent: String,
        name: String,
    },
}

/// Plugin details screen commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginDetailsCommand {
    PluginDetailsOpenPackage { id: String },
    PluginDetailsBackToOverview,
    PluginDetailsToggleTest { id: String },
    PluginDetailsSetEnabled { id: String, enabled: bool },
    PluginDetailsForkBuiltIn { id: String },
    PluginDetailsRevertBuiltIn { id: String },
    PluginDetailsWritePlugin,
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn ui_command_routes_every_domain_in_one_pass() {
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "back" })),
            Some(UiCommand::Shell(ShellCommand::Back))
        );
        assert_eq!(
            UiCommand::from_value(json!({
                "kind": "workspace_open_terminal",
                "project": "heiko",
            })),
            Some(UiCommand::Workspace(WorkspaceEnvelope {
                project: "heiko".into(),
                event: WorkspaceCommand::WorkspaceOpenTerminal,
            }))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "review_back_to_run" })),
            Some(UiCommand::Review(ReviewCommand::ReviewBackToRun))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "models_refresh" })),
            Some(UiCommand::Models(ModelsCommand::ModelsRefresh))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "issues_board_new_issue" })),
            Some(UiCommand::Issues(IssuesCommand::IssuesBoardNewIssue))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "setup_start" })),
            Some(UiCommand::Setup(SetupCommand::SetupStart))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "inbox_new_run" })),
            Some(UiCommand::Nav(NavCommand::InboxNewRun))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "inspector_toggle" })),
            Some(UiCommand::Run(RunCommand::InspectorToggle))
        );
        assert_eq!(
            UiCommand::from_value(
                json!({ "kind": "agent_panel_open_details" })
            ),
            Some(UiCommand::Agents(AgentsCommand::AgentPanelOpenDetails))
        );
        assert_eq!(
            UiCommand::from_value(
                json!({ "kind": "plugin_details_write_plugin" })
            ),
            Some(UiCommand::PluginDetails(
                PluginDetailsCommand::PluginDetailsWritePlugin
            ))
        );
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "unknown_kind" })),
            None
        );
    }
}
