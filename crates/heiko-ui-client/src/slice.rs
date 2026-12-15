//! Shared client-slice contract and single-source registry macro.
//!
//! Each standard UI slice implements [`ClientSlice`] and is listed once in
//! `client_slices!`, generating both its slice type and
//! [`for_each_client_slice!`] while eliminating duplicated Luau binding
//! closures, generated `heiko.d.luau` declarations, and native dispatch
//! boilerplate.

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
    /// Whether `heiko-plugin` should auto-emit `Window` / `Navigation`
    /// declarations for this slice. False for slices whose declarations
    /// remain inline in `client_types::CLIENT`.
    const EMIT_IN_CLIENT: bool = true;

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
        $module:ident,
        $key_prefix:literal,
        $unavailable:literal
        $(, prop = $prop:literal)?
        $(, nav = $nav:literal)?
        $(, view = $view_ident:ident)?
        $(, view_type = $view_type:literal)?
        $(, action_type = $action_type:literal)?
        $(, luau_types = $luau_types:expr)?
        $(, emit_in_client = $emit_in_client:expr)?
        $(,)?
    ) => {
        pub struct $name;

        impl ClientSlice for $name {
            const PROP: &'static str =
                define_client_slice!(@or stringify!($module) $(, $prop)?);
            const NAV: &'static str =
                define_client_slice!(@or Self::PROP $(, $nav)?);
            const KEY_PREFIX: &'static str = $key_prefix;
            const VIEW_TYPE: &'static str =
                define_client_slice!(@or stringify!($name) $(, $view_type)?);
            const ACTION_TYPE: &'static str = define_client_slice!(
                @or concat!(stringify!($name), "Action") $(, $action_type)?
            );
            const UNAVAILABLE: &'static str = $unavailable;
            const LUAU_TYPES: &'static str = define_client_slice!(
                @or crate::$module::LUAU_TYPES $(, $luau_types)?
            );
            const EMIT_IN_CLIENT: bool =
                define_client_slice!(@or true $(, $emit_in_client)?);

            type View = define_client_slice!(
                @view_ty $module $(, $view_ident)?
            );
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
                Effect::$name(binding)
            }
        }
    };
    (@or $default:expr) => {
        $default
    };
    (@or $default:expr, $override:expr) => {
        $override
    };
    (@view_ty $module:ident) => {
        crate::$module::View
    };
    (@view_ty $module:ident, $view_ident:ident) => {
        crate::$module::$view_ident
    };
}

macro_rules! define_for_each_client_slice {
    ($d:tt; $($name:ident),* $(,)?) => {
        /// Invokes `$cb!(SliceType)` once for every slice migrated to [`ClientSlice`].
        #[macro_export]
        macro_rules! for_each_client_slice {
            ($d cb:ident) => {
                $( $d cb!($d crate::slice::$name); )*
            };
        }
    };
}

macro_rules! client_slices {
    (
        $d:tt;
        $(
            $name:ident($($args:tt)*)
        ),* $(,)?
    ) => {
        $( define_client_slice!($name, $($args)*); )*
        define_for_each_client_slice!($d; $($name),*);
    };
}

client_slices! {
    $;
    ActiveWork(active_work, "active-work", "this Active work action is unavailable"),
    History(history, "history", "this History action is unavailable"),
    ModelsPage(models_page, "models-page", "this Models page action is unavailable", luau_types = ""),
    PairFlow(pair_flow, "pair-flow", "this pairing action is unavailable", action_type = "PairAction", luau_types = ""),
    IssuesBoard(issues_board, "issues-board", "this Issues action is unavailable"),
    WorkspaceRail(workspace_rail, "workspace-rail", "this Workspace action is unavailable"),
    WorkspaceDiff(workspace_diff, "workspace-diff", "this Workspace combined diff action is unavailable"),
    WorkspaceConflicts(workspace_conflicts, "workspace-conflicts", "this Workspace conflicts action is unavailable"),
    WorkspaceMove(workspace_move, "workspace-move", "this Workspace move action is unavailable"),
    WorkspaceExtract(workspace_extract, "workspace-extract", "this Workspace extract action is unavailable"),
    WorkspaceDiscard(workspace_discard, "workspace-discard", "this Workspace discard action is unavailable"),
    ReviewStatus(review_status, "review-status", "this Review & ship action is unavailable"),
    IssueDetail(issue_detail, "issue-detail", "this Issue detail action is unavailable"),
    IssueTriage(issue_triage, "issue-triage", "this Issue triage action is unavailable"),
    BeadsPage(beads_page, "beads-page", "this Beads page action is unavailable"),
    PlanScreen(plan_screen, "plan-screen", "this Plan action is unavailable"),
    ReviewDraft(review_draft, "review-draft", "this pull request draft action is unavailable"),
    ReviewMerge(review_merge, "review-merge", "this pull request merge action is unavailable"),
    ReviewOpen(review_open, "review-open", "this pull request open action is unavailable"),
    CompareForks(compare_forks, "compare-forks", "this Compare forks action is unavailable"),
    PhonesManagement(phones_management, "phones-management", "this Phones management action is unavailable"),
    OpenRouterAccount(openrouter_account, "openrouter-account", "this OpenRouter account action is unavailable", view_type = "OpenRouterAccountView"),
    GoogleAccount(google_account, "google-account", "this Google account action is unavailable"),
    ChatGptAccount(chatgpt_account, "chatgpt-account", "this ChatGPT account action is unavailable"),
    DecideSettings(decide_settings, "decide-settings", "this Decide settings action is unavailable"),
    ComposerSubmit(composer_submit, "composer-submit", "this Composer submit action is unavailable"),
    NewRun(new_run, "new-run", "this New run action is unavailable"),
    RunSteer(run_steer, "run-steer", "this Run steering action is unavailable"),
    TranscriptText(transcript_text, "transcript-text", "this Transcript text action is unavailable", view_type = "TranscriptTextView"),
    TranscriptTools(transcript_tools, "transcript-tools", "this Transcript tools action is unavailable"),
    RunFork(run_fork, "run-fork", "this Run fork action is unavailable"),
    OutputsRead(outputs_read, "outputs-read", "this Outputs read action is unavailable"),
    OutputsDestination(outputs_destination, "outputs-destination", "this Outputs save action is unavailable"),
    DirenvContributions(direnv_contributions, "direnv-contributions", "this directory environment action is unavailable"),
    DirenvSettings(direnv_settings, "direnv-settings", "this direnv settings action is unavailable"),
    McpEditor(mcp_editor, "mcp-editor", "this MCP editor action is unavailable"),
    McpActions(mcp_actions, "mcp-actions", "this MCP server action is unavailable"),
    AgentsOverview(agents_overview, "agents-overview", "this Agents overview action is unavailable"),
    AgentsNotices(agents_notices, "agents-notices", "this Agent notice action is unavailable"),
    AgentPanel(agent_panel, "agent-panel", "this Agent panel action is unavailable"),
    AgentWakes(agent_wakes, "agent-wakes", "this Agent wakes action is unavailable"),
    AgentKeys(agent_keys, "agent-keys", "this Agent keys action is unavailable"),
    AgentSettings(agent_settings, "agent-settings", "this Agents settings action is unavailable"),
    PluginDetails(plugin_details, "plugin-details", "this Plugin details action is unavailable"),
    PluginChats(plugin_chats, "plugin-chats", "this Plugin workspace action is unavailable"),
    McpContributions(mcp_contributions, "mcp-contributions", "this MCP contribution action is unavailable"),
    ToolOutput(tool_output, "tool-output", "this Tool output action is unavailable"),
    ToolArtifacts(tool_artifacts, "tool-artifacts", "this Tools artifact action is unavailable"),
    VcsCards(vcs_cards, "vcs-cards", "this VCS card action is unavailable"),
    VcsLanded(vcs_landed, "vcs-landed", "this VCS landed changes action is unavailable"),
    CodemodeCard(codemode_card, "codemode-card", "this Codemode card action is unavailable"),
    RepositoryAdd(repository_add, "repository-add", "this repository add action is unavailable", luau_types = "", emit_in_client = false),
    RepositoryRows(repository_rows, "repository-rows", "this repository action is unavailable", luau_types = "", emit_in_client = false),
    InboxList(inbox_list, "inbox", "this Inbox action is unavailable", prop = "inbox", nav = "inbox", luau_types = "", emit_in_client = false),
    InboxPreview(inbox_preview, "inbox-preview", "this Inbox preview action is unavailable", luau_types = "", emit_in_client = false),
    RunHeader(run_header, "run-header", "this run header action is unavailable", prop = "run_chrome", nav = "run_header", view = Chrome, luau_types = "", emit_in_client = false),
    TranscriptPage(transcript_page, "transcript-page", "this transcript page action is unavailable", view = Page, luau_types = "", emit_in_client = false),
    Inspector(inspector, "inspector", "this inspector action is unavailable", luau_types = "", emit_in_client = false),
    Setup(setup, "setup", "this setup action is unavailable", luau_types = "", emit_in_client = false),
    SetupRepos(setup_repos, "setup-repos", "this repository picker action is unavailable", luau_types = "", emit_in_client = false),
    SetupReady(setup_ready, "setup-ready", "this first task action is unavailable", luau_types = "", emit_in_client = false),
    AgentForm(agent_form, "agent-form", "this Agent form action is unavailable", luau_types = "", emit_in_client = false),
    IssueForm(issue_form, "issue-form", "this issue editor action is unavailable", luau_types = "", emit_in_client = false),
    PluginDirectory(plugin_directory, "plugin-directory", "this plugin directory action is unavailable", luau_types = "", emit_in_client = false),
}
