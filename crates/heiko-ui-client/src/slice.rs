//! Shared client-slice contract and single-source registry macro.
//!
//! Each standard UI slice implements [`ClientSlice`] and is listed once in
//! [`for_each_client_slice!`], eliminating duplicated Luau binding closures,
//! generated `heiko.d.luau` declarations, and native dispatch boilerplate.

use std::fmt;

use serde::{Serialize, de::DeserializeOwned};

use crate::activation::Effect;

/// Metadata and binding contract for one standard Luau client slice.
pub trait ClientSlice: 'static {
    /// JSON property name on `Window`.
    const PROP: &'static str;
    /// Method name on `Navigation` (defaults to [`Self::PROP`]).
    const NAV: &'static str = Self::PROP;
    /// Prefix used when generating default control keys.
    const KEY_PREFIX: &'static str;
    /// Luau type name of the optional field on `Window`.
    const VIEW_TYPE: &'static str;
    /// Luau type name of the action argument on `Navigation`.
    const ACTION_TYPE: &'static str;
    /// Runtime error message when `bind` refuses an action.
    const UNAVAILABLE: &'static str;
    /// Luau type definitions emitted before `Window` / `Navigation`.
    /// Leave empty if the slice's types are still inline in `CLIENT`.
    const LUAU_TYPES: &'static str = "";

    type View: Serialize + DeserializeOwned + Clone + Send + Sync + 'static;
    type Action: DeserializeOwned
        + fmt::Debug
        + Clone
        + PartialEq
        + Eq
        + Send
        + Sync
        + 'static;
    type Binding: Clone + PartialEq + Eq + Send + Sync + 'static;

    fn bind(view: &Self::View, action: Self::Action) -> Option<Self::Binding>;

    fn action(binding: &Self::Binding) -> &Self::Action;

    fn into_effect(binding: Self::Binding) -> Effect;

    fn key(binding: &Self::Binding) -> String {
        format!("{}:{:?}", Self::KEY_PREFIX, Self::action(binding))
    }

    fn admits(view: &Self::View, binding: &Self::Binding) -> bool {
        Self::bind(view, Self::action(binding).clone()).as_ref()
            == Some(binding)
    }
}

macro_rules! define_client_slice {
    (
        $name:ident,
        mod: $module:ident,
        effect: $variant:ident,
        prop: $prop:literal,
        key_prefix: $key_prefix:literal,
        view_type: $view_type:literal,
        action_type: $action_type:literal,
        unavailable: $unavailable:literal,
        luau_types: $luau_types:expr $(,)?
    ) => {
        pub struct $name;

        impl ClientSlice for $name {
            const PROP: &'static str = $prop;
            const KEY_PREFIX: &'static str = $key_prefix;
            const VIEW_TYPE: &'static str = $view_type;
            const ACTION_TYPE: &'static str = $action_type;
            const UNAVAILABLE: &'static str = $unavailable;
            const LUAU_TYPES: &'static str = $luau_types;

            type View = crate::$module::View;
            type Action = crate::$module::Action;
            type Binding = crate::$module::Binding;

            fn bind(
                view: &Self::View,
                action: Self::Action,
            ) -> Option<Self::Binding> {
                view.bind(action)
            }

            fn action(binding: &Self::Binding) -> &Self::Action {
                &binding.action
            }

            fn into_effect(binding: Self::Binding) -> Effect {
                Effect::$variant(binding)
            }
        }
    };
}

define_client_slice!(
    ActiveWork,
    mod: active_work,
    effect: ActiveWork,
    prop: "active_work",
    key_prefix: "active-work",
    view_type: "ActiveWork",
    action_type: "ActiveWorkAction",
    unavailable: "this Active work action is unavailable",
    luau_types: crate::active_work::LUAU_TYPES,
);

define_client_slice!(
    History,
    mod: history,
    effect: History,
    prop: "history",
    key_prefix: "history",
    view_type: "History",
    action_type: "HistoryAction",
    unavailable: "this History action is unavailable",
    luau_types: crate::history::LUAU_TYPES,
);

define_client_slice!(
    ModelsPage,
    mod: models_page,
    effect: ModelsPage,
    prop: "models_page",
    key_prefix: "models-page",
    view_type: "ModelsPage",
    action_type: "ModelsPageAction",
    unavailable: "this Models page action is unavailable",
    luau_types: "",
);

define_client_slice!(
    PairFlow,
    mod: pair_flow,
    effect: PairFlow,
    prop: "pair_flow",
    key_prefix: "pair-flow",
    view_type: "PairFlow",
    action_type: "PairAction",
    unavailable: "this pairing action is unavailable",
    luau_types: "",
);

define_client_slice!(
    IssuesBoard,
    mod: issues_board,
    effect: IssuesBoard,
    prop: "issues_board",
    key_prefix: "issues-board",
    view_type: "IssuesBoard",
    action_type: "IssuesBoardAction",
    unavailable: "this Issues action is unavailable",
    luau_types: crate::issues_board::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceRail,
    mod: workspace_rail,
    effect: WorkspaceRail,
    prop: "workspace_rail",
    key_prefix: "workspace-rail",
    view_type: "WorkspaceRail",
    action_type: "WorkspaceRailAction",
    unavailable: "this Workspace action is unavailable",
    luau_types: crate::workspace_rail::LUAU_TYPES,
);

define_client_slice!(
    ReviewStatus,
    mod: review_status,
    effect: ReviewStatus,
    prop: "review_status",
    key_prefix: "review-status",
    view_type: "ReviewStatus",
    action_type: "ReviewStatusAction",
    unavailable: "this Review & ship action is unavailable",
    luau_types: crate::review_status::LUAU_TYPES,
);

define_client_slice!(
    IssueDetail,
    mod: issue_detail,
    effect: IssueDetail,
    prop: "issue_detail",
    key_prefix: "issue-detail",
    view_type: "IssueDetail",
    action_type: "IssueDetailAction",
    unavailable: "this Issue detail action is unavailable",
    luau_types: crate::issue_detail::LUAU_TYPES,
);

define_client_slice!(
    PlanScreen,
    mod: plan_screen,
    effect: PlanScreen,
    prop: "plan_screen",
    key_prefix: "plan-screen",
    view_type: "PlanScreen",
    action_type: "PlanScreenAction",
    unavailable: "this Plan action is unavailable",
    luau_types: crate::plan_screen::LUAU_TYPES,
);

define_client_slice!(
    ReviewDraft,
    mod: review_draft,
    effect: ReviewDraft,
    prop: "review_draft",
    key_prefix: "review-draft",
    view_type: "ReviewDraft",
    action_type: "ReviewDraftAction",
    unavailable: "this pull request draft action is unavailable",
    luau_types: crate::review_draft::LUAU_TYPES,
);

define_client_slice!(
    ReviewMerge,
    mod: review_merge,
    effect: ReviewMerge,
    prop: "review_merge",
    key_prefix: "review-merge",
    view_type: "ReviewMerge",
    action_type: "ReviewMergeAction",
    unavailable: "this pull request merge action is unavailable",
    luau_types: crate::review_merge::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceDiff,
    mod: workspace_diff,
    effect: WorkspaceDiff,
    prop: "workspace_diff",
    key_prefix: "workspace-diff",
    view_type: "WorkspaceDiff",
    action_type: "WorkspaceDiffAction",
    unavailable: "this Workspace combined diff action is unavailable",
    luau_types: crate::workspace_diff::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceConflicts,
    mod: workspace_conflicts,
    effect: WorkspaceConflicts,
    prop: "workspace_conflicts",
    key_prefix: "workspace-conflicts",
    view_type: "WorkspaceConflicts",
    action_type: "WorkspaceConflictsAction",
    unavailable: "this Workspace conflicts action is unavailable",
    luau_types: crate::workspace_conflicts::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceMove,
    mod: workspace_move,
    effect: WorkspaceMove,
    prop: "workspace_move",
    key_prefix: "workspace-move",
    view_type: "WorkspaceMove",
    action_type: "WorkspaceMoveAction",
    unavailable: "this Workspace move action is unavailable",
    luau_types: crate::workspace_move::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceExtract,
    mod: workspace_extract,
    effect: WorkspaceExtract,
    prop: "workspace_extract",
    key_prefix: "workspace-extract",
    view_type: "WorkspaceExtract",
    action_type: "WorkspaceExtractAction",
    unavailable: "this Workspace extract action is unavailable",
    luau_types: crate::workspace_extract::LUAU_TYPES,
);

define_client_slice!(
    WorkspaceDiscard,
    mod: workspace_discard,
    effect: WorkspaceDiscard,
    prop: "workspace_discard",
    key_prefix: "workspace-discard",
    view_type: "WorkspaceDiscard",
    action_type: "WorkspaceDiscardAction",
    unavailable: "this Workspace discard action is unavailable",
    luau_types: crate::workspace_discard::LUAU_TYPES,
);

define_client_slice!(
    IssueTriage,
    mod: issue_triage,
    effect: IssueTriage,
    prop: "issue_triage",
    key_prefix: "issue-triage",
    view_type: "IssueTriage",
    action_type: "IssueTriageAction",
    unavailable: "this Issue triage action is unavailable",
    luau_types: crate::issue_triage::LUAU_TYPES,
);

define_client_slice!(
    BeadsPage,
    mod: beads_page,
    effect: BeadsPage,
    prop: "beads_page",
    key_prefix: "beads-page",
    view_type: "BeadsPage",
    action_type: "BeadsPageAction",
    unavailable: "this Beads page action is unavailable",
    luau_types: crate::beads_page::LUAU_TYPES,
);

define_client_slice!(
    ReviewOpen,
    mod: review_open,
    effect: ReviewOpen,
    prop: "review_open",
    key_prefix: "review-open",
    view_type: "ReviewOpen",
    action_type: "ReviewOpenAction",
    unavailable: "this pull request open action is unavailable",
    luau_types: crate::review_open::LUAU_TYPES,
);

define_client_slice!(
    CompareForks,
    mod: compare_forks,
    effect: CompareForks,
    prop: "compare_forks",
    key_prefix: "compare-forks",
    view_type: "CompareForks",
    action_type: "CompareForksAction",
    unavailable: "this Compare forks action is unavailable",
    luau_types: crate::compare_forks::LUAU_TYPES,
);

define_client_slice!(
    PhonesManagement,
    mod: phones_management,
    effect: PhonesManagement,
    prop: "phones_management",
    key_prefix: "phones-management",
    view_type: "PhonesManagement",
    action_type: "PhonesManagementAction",
    unavailable: "this Phones management action is unavailable",
    luau_types: crate::phones_management::LUAU_TYPES,
);

define_client_slice!(
    OpenRouterAccount,
    mod: openrouter_account,
    effect: OpenRouterAccount,
    prop: "openrouter_account",
    key_prefix: "openrouter-account",
    view_type: "OpenRouterAccountView",
    action_type: "OpenRouterAccountAction",
    unavailable: "this OpenRouter account action is unavailable",
    luau_types: crate::openrouter_account::LUAU_TYPES,
);

define_client_slice!(
    GoogleAccount,
    mod: google_account,
    effect: GoogleAccount,
    prop: "google_account",
    key_prefix: "google-account",
    view_type: "GoogleAccount",
    action_type: "GoogleAccountAction",
    unavailable: "this Google account action is unavailable",
    luau_types: crate::google_account::LUAU_TYPES,
);

define_client_slice!(
    ChatGptAccount,
    mod: chatgpt_account,
    effect: ChatGptAccount,
    prop: "chatgpt_account",
    key_prefix: "chatgpt-account",
    view_type: "ChatGptAccount",
    action_type: "ChatGptAccountAction",
    unavailable: "this ChatGPT account action is unavailable",
    luau_types: crate::chatgpt_account::LUAU_TYPES,
);

define_client_slice!(
    DecideSettings,
    mod: decide_settings,
    effect: DecideSettings,
    prop: "decide_settings",
    key_prefix: "decide-settings",
    view_type: "DecideSettings",
    action_type: "DecideSettingsAction",
    unavailable: "this Decide settings action is unavailable",
    luau_types: crate::decide_settings::LUAU_TYPES,
);

define_client_slice!(
    ComposerSubmit,
    mod: composer_submit,
    effect: ComposerSubmit,
    prop: "composer_submit",
    key_prefix: "composer-submit",
    view_type: "ComposerSubmit",
    action_type: "ComposerSubmitAction",
    unavailable: "this Composer submit action is unavailable",
    luau_types: crate::composer_submit::LUAU_TYPES,
);

define_client_slice!(
    NewRun,
    mod: new_run,
    effect: NewRun,
    prop: "new_run",
    key_prefix: "new-run",
    view_type: "NewRun",
    action_type: "NewRunAction",
    unavailable: "this New run action is unavailable",
    luau_types: crate::new_run::LUAU_TYPES,
);

define_client_slice!(
    RunSteer,
    mod: run_steer,
    effect: RunSteer,
    prop: "run_steer",
    key_prefix: "run-steer",
    view_type: "RunSteer",
    action_type: "RunSteerAction",
    unavailable: "this Run steering action is unavailable",
    luau_types: crate::run_steer::LUAU_TYPES,
);

define_client_slice!(
    TranscriptText,
    mod: transcript_text,
    effect: TranscriptText,
    prop: "transcript_text",
    key_prefix: "transcript-text",
    view_type: "TranscriptTextView",
    action_type: "TranscriptTextAction",
    unavailable: "this Transcript text action is unavailable",
    luau_types: crate::transcript_text::LUAU_TYPES,
);

define_client_slice!(
    TranscriptTools,
    mod: transcript_tools,
    effect: TranscriptTools,
    prop: "transcript_tools",
    key_prefix: "transcript-tools",
    view_type: "TranscriptTools",
    action_type: "TranscriptToolsAction",
    unavailable: "this Transcript tools action is unavailable",
    luau_types: crate::transcript_tools::LUAU_TYPES,
);

define_client_slice!(
    RunFork,
    mod: run_fork,
    effect: RunFork,
    prop: "run_fork",
    key_prefix: "run-fork",
    view_type: "RunFork",
    action_type: "RunForkAction",
    unavailable: "this Run fork action is unavailable",
    luau_types: crate::run_fork::LUAU_TYPES,
);

define_client_slice!(
    OutputsRead,
    mod: outputs_read,
    effect: OutputsRead,
    prop: "outputs_read",
    key_prefix: "outputs-read",
    view_type: "OutputsRead",
    action_type: "OutputsReadAction",
    unavailable: "this Outputs read action is unavailable",
    luau_types: crate::outputs_read::LUAU_TYPES,
);

define_client_slice!(
    OutputsDestination,
    mod: outputs_destination,
    effect: OutputsDestination,
    prop: "outputs_destination",
    key_prefix: "outputs-destination",
    view_type: "OutputsDestination",
    action_type: "OutputsDestinationAction",
    unavailable: "this Outputs save action is unavailable",
    luau_types: crate::outputs_destination::LUAU_TYPES,
);

define_client_slice!(
    DirenvContributions,
    mod: direnv_contributions,
    effect: DirenvContributions,
    prop: "direnv_contributions",
    key_prefix: "direnv-contributions",
    view_type: "DirenvContributions",
    action_type: "DirenvContributionsAction",
    unavailable: "this directory environment action is unavailable",
    luau_types: crate::direnv_contributions::LUAU_TYPES,
);

define_client_slice!(
    DirenvSettings,
    mod: direnv_settings,
    effect: DirenvSettings,
    prop: "direnv_settings",
    key_prefix: "direnv-settings",
    view_type: "DirenvSettings",
    action_type: "DirenvSettingsAction",
    unavailable: "this direnv settings action is unavailable",
    luau_types: crate::direnv_settings::LUAU_TYPES,
);

define_client_slice!(
    McpEditor,
    mod: mcp_editor,
    effect: McpEditor,
    prop: "mcp_editor",
    key_prefix: "mcp-editor",
    view_type: "McpEditor",
    action_type: "McpEditorAction",
    unavailable: "this MCP editor action is unavailable",
    luau_types: crate::mcp_editor::LUAU_TYPES,
);

define_client_slice!(
    McpActions,
    mod: mcp_actions,
    effect: McpActions,
    prop: "mcp_actions",
    key_prefix: "mcp-actions",
    view_type: "McpActions",
    action_type: "McpActionsAction",
    unavailable: "this MCP server action is unavailable",
    luau_types: crate::mcp_actions::LUAU_TYPES,
);

define_client_slice!(
    AgentsOverview,
    mod: agents_overview,
    effect: AgentsOverview,
    prop: "agents_overview",
    key_prefix: "agents-overview",
    view_type: "AgentsOverview",
    action_type: "AgentsOverviewAction",
    unavailable: "this Agents overview action is unavailable",
    luau_types: crate::agents_overview::LUAU_TYPES,
);

define_client_slice!(
    AgentsNotices,
    mod: agents_notices,
    effect: AgentsNotices,
    prop: "agents_notices",
    key_prefix: "agents-notices",
    view_type: "AgentsNotices",
    action_type: "AgentsNoticesAction",
    unavailable: "this Agent notice action is unavailable",
    luau_types: crate::agents_notices::LUAU_TYPES,
);

define_client_slice!(
    AgentPanel,
    mod: agent_panel,
    effect: AgentPanel,
    prop: "agent_panel",
    key_prefix: "agent-panel",
    view_type: "AgentPanel",
    action_type: "AgentPanelAction",
    unavailable: "this Agent panel action is unavailable",
    luau_types: crate::agent_panel::LUAU_TYPES,
);

define_client_slice!(
    AgentWakes,
    mod: agent_wakes,
    effect: AgentWakes,
    prop: "agent_wakes",
    key_prefix: "agent-wakes",
    view_type: "AgentWakes",
    action_type: "AgentWakesAction",
    unavailable: "this Agent wakes action is unavailable",
    luau_types: crate::agent_wakes::LUAU_TYPES,
);

define_client_slice!(
    AgentKeys,
    mod: agent_keys,
    effect: AgentKeys,
    prop: "agent_keys",
    key_prefix: "agent-keys",
    view_type: "AgentKeys",
    action_type: "AgentKeysAction",
    unavailable: "this Agent keys action is unavailable",
    luau_types: crate::agent_keys::LUAU_TYPES,
);

define_client_slice!(
    AgentSettings,
    mod: agent_settings,
    effect: AgentSettings,
    prop: "agent_settings",
    key_prefix: "agent-settings",
    view_type: "AgentSettings",
    action_type: "AgentSettingsAction",
    unavailable: "this Agents settings action is unavailable",
    luau_types: crate::agent_settings::LUAU_TYPES,
);

define_client_slice!(
    PluginDetails,
    mod: plugin_details,
    effect: PluginDetails,
    prop: "plugin_details",
    key_prefix: "plugin-details",
    view_type: "PluginDetails",
    action_type: "PluginDetailsAction",
    unavailable: "this Plugin details action is unavailable",
    luau_types: crate::plugin_details::LUAU_TYPES,
);

define_client_slice!(
    PluginChats,
    mod: plugin_chats,
    effect: PluginChats,
    prop: "plugin_chats",
    key_prefix: "plugin-chats",
    view_type: "PluginChats",
    action_type: "PluginChatsAction",
    unavailable: "this Plugin workspace action is unavailable",
    luau_types: crate::plugin_chats::LUAU_TYPES,
);

define_client_slice!(
    McpContributions,
    mod: mcp_contributions,
    effect: McpContributions,
    prop: "mcp_contributions",
    key_prefix: "mcp-contributions",
    view_type: "McpContributions",
    action_type: "McpContributionsAction",
    unavailable: "this MCP contribution action is unavailable",
    luau_types: crate::mcp_contributions::LUAU_TYPES,
);

define_client_slice!(
    ToolOutput,
    mod: tool_output,
    effect: ToolOutput,
    prop: "tool_output",
    key_prefix: "tool-output",
    view_type: "ToolOutput",
    action_type: "ToolOutputAction",
    unavailable: "this Tool output action is unavailable",
    luau_types: crate::tool_output::LUAU_TYPES,
);

define_client_slice!(
    ToolArtifacts,
    mod: tool_artifacts,
    effect: ToolArtifacts,
    prop: "tool_artifacts",
    key_prefix: "tool-artifacts",
    view_type: "ToolArtifacts",
    action_type: "ToolArtifactsAction",
    unavailable: "this Tools artifact action is unavailable",
    luau_types: crate::tool_artifacts::LUAU_TYPES,
);

define_client_slice!(
    VcsCards,
    mod: vcs_cards,
    effect: VcsCards,
    prop: "vcs_cards",
    key_prefix: "vcs-cards",
    view_type: "VcsCards",
    action_type: "VcsCardsAction",
    unavailable: "this VCS card action is unavailable",
    luau_types: crate::vcs_cards::LUAU_TYPES,
);

define_client_slice!(
    VcsLanded,
    mod: vcs_landed,
    effect: VcsLanded,
    prop: "vcs_landed",
    key_prefix: "vcs-landed",
    view_type: "VcsLanded",
    action_type: "VcsLandedAction",
    unavailable: "this VCS landed changes action is unavailable",
    luau_types: crate::vcs_landed::LUAU_TYPES,
);

define_client_slice!(
    CodemodeCard,
    mod: codemode_card,
    effect: CodemodeCard,
    prop: "codemode_card",
    key_prefix: "codemode-card",
    view_type: "CodemodeCard",
    action_type: "CodemodeCardAction",
    unavailable: "this Codemode card action is unavailable",
    luau_types: crate::codemode_card::LUAU_TYPES,
);

define_client_slice!(
    CodemodeDecisions,
    mod: codemode_decisions,
    effect: CodemodeDecisions,
    prop: "codemode_decisions",
    key_prefix: "codemode-decisions",
    view_type: "CodemodeDecisions",
    action_type: "CodemodeDecisionsAction",
    unavailable: "this Codemode decision action is unavailable",
    luau_types: crate::codemode_decisions::LUAU_TYPES,
);

/// Invokes `$cb!(SliceType)` once for every slice migrated to [`ClientSlice`].
#[macro_export]
macro_rules! for_each_client_slice {
    ($cb:ident) => {
        $cb!($crate::slice::ActiveWork);
        $cb!($crate::slice::History);
        $cb!($crate::slice::ModelsPage);
        $cb!($crate::slice::PairFlow);
        $cb!($crate::slice::IssuesBoard);
        $cb!($crate::slice::WorkspaceRail);
        $cb!($crate::slice::WorkspaceDiff);
        $cb!($crate::slice::WorkspaceConflicts);
        $cb!($crate::slice::WorkspaceMove);
        $cb!($crate::slice::WorkspaceExtract);
        $cb!($crate::slice::WorkspaceDiscard);
        $cb!($crate::slice::ReviewStatus);
        $cb!($crate::slice::IssueDetail);
        $cb!($crate::slice::IssueTriage);
        $cb!($crate::slice::BeadsPage);
        $cb!($crate::slice::PlanScreen);
        $cb!($crate::slice::ReviewDraft);
        $cb!($crate::slice::ReviewMerge);
        $cb!($crate::slice::ReviewOpen);
        $cb!($crate::slice::CompareForks);
        $cb!($crate::slice::PhonesManagement);
        $cb!($crate::slice::OpenRouterAccount);
        $cb!($crate::slice::GoogleAccount);
        $cb!($crate::slice::ChatGptAccount);
        $cb!($crate::slice::DecideSettings);
        $cb!($crate::slice::ComposerSubmit);
        $cb!($crate::slice::NewRun);
        $cb!($crate::slice::RunSteer);
        $cb!($crate::slice::TranscriptText);
        $cb!($crate::slice::TranscriptTools);
        $cb!($crate::slice::RunFork);
        $cb!($crate::slice::OutputsRead);
        $cb!($crate::slice::OutputsDestination);
        $cb!($crate::slice::DirenvContributions);
        $cb!($crate::slice::DirenvSettings);
        $cb!($crate::slice::McpEditor);
        $cb!($crate::slice::McpActions);
        $cb!($crate::slice::AgentsOverview);
        $cb!($crate::slice::AgentsNotices);
        $cb!($crate::slice::AgentPanel);
        $cb!($crate::slice::AgentWakes);
        $cb!($crate::slice::AgentKeys);
        $cb!($crate::slice::AgentSettings);
        $cb!($crate::slice::PluginDetails);
        $cb!($crate::slice::PluginChats);
        $cb!($crate::slice::McpContributions);
        $cb!($crate::slice::ToolOutput);
        $cb!($crate::slice::ToolArtifacts);
        $cb!($crate::slice::VcsCards);
        $cb!($crate::slice::VcsLanded);
        $cb!($crate::slice::CodemodeCard);
        $cb!($crate::slice::CodemodeDecisions);
    };
}
