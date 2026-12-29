//! Typed, renderer-agnostic Luau UI dispatch command contract.
//!
//! Every `{ kind = "..." }` control payload emitted by Luau screens decodes
//! once into [`UiCommand`] by inspecting `"kind"` and deserializing directly
//! into the owning domain sub-enum.

use serde::Deserialize;

use super::state::models::{InferenceOverride, InferenceTarget};

/// Unified typed UI command dispatched from Luau controls.
#[derive(Debug, Clone, PartialEq)]
pub enum UiCommand {
    Shell(ShellCommand),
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
        if kind.starts_with("review_") {
            serde_json::from_value(value).ok().map(Self::Review)
        } else if kind.starts_with("models_")
            || kind.starts_with("openrouter_")
            || kind.starts_with("google_")
            || kind.starts_with("chatgpt_")
            || kind.starts_with("decide_")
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
            || kind.starts_with("plugin_directory_")
        {
            serde_json::from_value(value).ok().map(Self::Nav)
        } else if kind.starts_with("new_run_")
            || kind.starts_with("run_")
            || kind.starts_with("transcript_")
            || kind.starts_with("inspector_")
        {
            serde_json::from_value(value).ok().map(Self::Run)
        } else if kind.starts_with("agents_") || kind.starts_with("agent_") {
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
    /// Opens a declared client overlay by id.
    OpenOverlay { id: String },
    /// Dismisses the topmost client overlay if it matches `id`.
    DismissOverlay { id: String },
}

/// Review & ship commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReviewCommand {
    ReviewOpenLink { run: String },
    ReviewBackToRun,
    ReviewSubmit { run: String, version: String },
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
        target: InferenceTarget,
    },
    ModelsSetInference {
        target: InferenceTarget,
        choice: InferenceOverride,
    },
    ModelsResetInference {
        target: InferenceTarget,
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
}

/// Issue IDs are local to a tracker. A retained control always carries
/// the workspace it was rendered for.
#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, Deserialize)]
pub struct IssueTarget {
    pub owner: heiko_identity::OwnerId,
    pub id: String,
}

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
        target: IssueTarget,
    },
    IssuesBoardStartRun {
        target: IssueTarget,
    },
    IssuesBoardNewIssue {
        owner: heiko_identity::OwnerId,
    },
    IssueEditorSave {
        id: crate::operation::OperationId,
    },
    IssueEditorCancel {
        id: crate::operation::OperationId,
    },
    IssueDetailBack,
    IssueDetailStartRun {
        target: IssueTarget,
    },
    IssueDetailOpenDep {
        target: IssueTarget,
        dependency: String,
    },
    IssueDetailOpenRun {
        target: IssueTarget,
        run: String,
    },
    IssueDetailOpenEdit {
        target: IssueTarget,
    },
    IssueTriageSetPriority {
        target: IssueTarget,
        priority: String,
    },
    IssueTriageMove {
        target: IssueTarget,
        revision: String,
    },
    IssueTriageAnswer {
        revision: String,
        choice: MoveChoice,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveChoice {
    Confirm,
    Refuse,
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
    SetupReadySkip,
    SetupReadyRetry { row: String },
    PairFlowScan,
    PairFlowAddress,
    PairFlowBack,
    PairFlowCancel,
    PairFlowDone,
    PhonesSetAllowed { allowed: bool },
    PhonesChoose { id: String },
    RepoRowToggle { repository: String },
    RepoRowUpdate { repository: String },
    RepoRowRemove { repository: String },
    RepoAddClone,
    RepoAddChooseFolder,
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
    },
    SidebarOpen {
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
    InboxPreviewOpenRun {
        run: String,
    },
    InboxPreviewSend {
        run: String,
    },
    InboxPreviewAnswer {
        id: String,
    },
    PluginDirectoryOpen {
        package: String,
        revision: String,
    },
    PluginDirectorySetEnabled {
        package: String,
        revision: String,
        enabled: bool,
    },

    PluginDirectoryChooseRole {
        slot: String,
        candidate: String,
    },
    PluginDirectoryChooseTitlePolicy {
        package: String,
    },
    PluginDirectoryResetTitlePolicy,
}

/// Run, transcript and inspector commands.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RunCommand {
    NewRunRetryLaunch {
        request: heiko_identity::RequestId,
    },
    NewRunEditLaunch {
        request: heiko_identity::RequestId,
    },
    NewRunDismissLaunch {
        request: heiko_identity::RequestId,
    },
    NewRunOpenRecentRun {
        run: String,
    },
    RunHeaderOpenReview,
    RunHeaderCancel {
        run: String,
    },
    RunHeaderDismissAlert,
    RunSteerRecover {
        run: String,
        request: heiko_identity::RequestId,
    },
    RunSteerDismiss {
        run: String,
        request: heiko_identity::RequestId,
    },
    RunSteerStartNewRun,
    TranscriptSelect {
        item: String,
    },
    TranscriptJumpToLatest,
    TranscriptToggleTool {
        call_id: String,
    },
    InspectorToggle,
    InspectorSelect {
        section: String,
    },
    InspectorToggleEvents,
}

/// Agent management, notifications and schedules.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AgentsCommand {
    AgentsOverviewOpenChat {
        id: heiko_identity::AgentId,
    },
    AgentsOverviewOpenSettings {
        id: heiko_identity::AgentId,
    },
    AgentsOverviewNewAgent,
    AgentsAllowMore {
        agent: heiko_identity::AgentId,
        expected: super::state::agents::Allowance,
    },
    AgentsNoticesSubmit {
        #[serde(flatten)]
        target: super::state::agents::NoticeTarget,
    },
    AgentsNoticesChoose {
        #[serde(flatten)]
        target: super::state::agents::NoticeTarget,
        answer: String,
    },
    AgentsNoticesRepository {
        #[serde(flatten)]
        target: super::state::agents::NoticeTarget,
        decision: super::state::agents::RepositoryDecision,
    },
    AgentsNoticesDismiss {
        #[serde(flatten)]
        target: super::state::agents::NoticeTarget,
    },
    AgentPanelDelivery {
        agent: heiko_identity::AgentId,
        delivery: super::state::agents::DeliveryControl,
    },
    AgentSectionOpen {
        section: super::state::agents::AgentSection,
        agent: heiko_identity::AgentId,
    },
    AgentSectionBack {
        section: super::state::agents::AgentSection,
        agent: heiko_identity::AgentId,
    },
    AgentKeysBegin {
        agent: heiko_identity::AgentId,
        intent: super::state::agents::KeyIntent,
    },
    AgentWakesRequestUnschedule {
        agent: heiko_identity::AgentId,
        schedule: heiko_identity::ScheduleId,
    },
    AgentWakesCancelConfirm {
        agent: heiko_identity::AgentId,
        schedule: heiko_identity::ScheduleId,
    },
    AgentWakesConfirmUnschedule {
        agent: heiko_identity::AgentId,
        schedule: heiko_identity::ScheduleId,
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
    PluginDetailsSelectScope { id: String },
    PluginDetailsOpenChat { run_id: String },
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn inference_commands_keep_the_target_and_choice_distinct() {
        let app = json!({"kind": "app"});
        let plugin = json!({"kind": "plugin", "plugin": "notes"});
        assert_eq!(
            UiCommand::from_value(json!({
                "kind": "models_toggle_selector", "target": app
            })),
            Some(UiCommand::Models(ModelsCommand::ModelsToggleSelector {
                target: InferenceTarget::App,
            }))
        );
        assert_eq!(
            UiCommand::from_value(json!({
                "kind": "models_set_inference", "target": app, "choice": {"kind": "off"}
            })),
            Some(UiCommand::Models(ModelsCommand::ModelsSetInference {
                target: InferenceTarget::App,
                choice: InferenceOverride::Off,
            }))
        );
        assert!(matches!(
            UiCommand::from_value(json!({
                "kind": "models_set_inference", "target": plugin,
                "choice": {"kind": "model", "model": "Alpha/Atlas"}
            })),
            Some(UiCommand::Models(ModelsCommand::ModelsSetInference {
                target: InferenceTarget::Plugin(id),
                choice: InferenceOverride::Model(model),
            })) if id.as_str() == "notes" && model.as_str() == "Alpha/Atlas"
        ));
        assert!(matches!(
            UiCommand::from_value(json!({
                "kind": "models_reset_inference", "target": plugin
            })),
            Some(UiCommand::Models(ModelsCommand::ModelsResetInference {
                target: InferenceTarget::Plugin(id),
            })) if id.as_str() == "notes"
        ));
    }

    #[test]
    fn inference_commands_reject_ambiguous_or_incomplete_selections() {
        let app = json!({"kind": "app"});
        let off = json!({"kind": "off"});
        let set = |target: &serde_json::Value, choice: &serde_json::Value| json!({"kind": "models_set_inference", "target": target, "choice": choice});
        for command in [
            set(&json!({"kind": "app", "plugin": "other"}), &off),
            set(&json!({"kind": "plugin"}), &off),
            set(&json!({"kind": "plugin", "plugin": "  "}), &off),
            set(&app, &json!({"kind": "off", "model": "x"})),
            set(&app, &json!({"kind": "model"})),
            set(&app, &json!({"kind": "model", "model": " \t"})),
            set(&app, &json!({"kind": "app_default"})),
            json!({"kind": "models_set_inference", "target": app}),
            json!({"kind": "models_set_inference", "target": app, "plugin": "other", "choice": off}),
            json!({"kind": "models_reset_inference", "target": app, "choice": off}),
        ] {
            assert_eq!(
                UiCommand::from_value(command.clone()),
                None,
                "{command}"
            );
        }
    }

    #[test]
    fn ui_command_routes_every_domain_in_one_pass() {
        assert_eq!(
            UiCommand::from_value(json!({ "kind": "back" })),
            Some(UiCommand::Shell(ShellCommand::Back))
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
            UiCommand::from_value(
                json!({ "kind": "issues_board_new_issue", "owner":"personal" })
            ),
            Some(UiCommand::Issues(IssuesCommand::IssuesBoardNewIssue {
                owner: heiko_identity::OwnerId::Personal
            }))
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
                json!({ "kind": "agents_overview_new_agent" })
            ),
            Some(UiCommand::Agents(AgentsCommand::AgentsOverviewNewAgent))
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
