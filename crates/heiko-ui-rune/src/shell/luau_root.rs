//! Connects a local Luau root to the native frame and navigation reducer.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    rc::Rc,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    PackageId,
    activation::{Dispatcher, Effect, Event, Source, Target},
    agent_form,
    binding::{Handle, LocalControl, MountId, Owner, Registry},
    phone_navigation::{DRAWER, List as PhoneList, ListKind},
    plan::{NodeKey, VirtualList, VirtualViewport},
    points::Point,
    project_picker::{Action as PickerAction, Phase as PickerPhase},
    search as search_contract,
};
use heiko_ui_client_luau::{
    root::{Frame, Root},
    status::RunStatus,
};
use heiko_ui_data::theme::Palette;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::sp,
};
use heiko_ui_state::{
    client_graph_replica::Page,
    client_navigation::{MAX_RUN_PAGE, NavigationSnapshot},
};
use heiko_ui_tree_rune::client::{Draw, control_id};
use rune::{El, Key, Tx, col, edit_access, row, text, text_input};

use super::{
    ContentFrame,
    client_children::{Children, Slot, StatusCache, StatusInput},
    client_fields::{self, Context, Control, Mounted},
    client_page::{PageEntry, ReleasePages},
    navigation::KnownPages,
    project_picker,
    root::{ActiveRoot, Prepared, Render},
    search,
    shortcuts::{Binding as ShortcutBinding, Specification},
};
use crate::RuneShellState;

mod agent_keys;
mod agent_panel;
mod agent_settings;
pub(crate) mod agent_wakes;
pub(crate) mod agents_notices;
mod agents_overview;
mod beads_page;
mod chatgpt_account;
mod codemode_card;
mod codemode_decisions;
mod compare_forks;
pub(crate) mod composer_context;
pub(crate) mod composer_media;
pub(crate) mod composer_model;
mod composer_slash;
mod composer_submit;
mod decide_settings;
pub(crate) mod direnv_contributions;
mod direnv_settings;
mod google_account;
mod inbox_list;
mod inbox_preview;
mod inspector;
mod issue_detail;
pub(crate) mod issue_triage;
mod issues_board;
mod mcp_actions;
mod mcp_contributions;
pub(crate) mod mcp_editor;
mod openrouter_account;
pub(crate) mod outputs_destination;
mod outputs_read;
mod phones_management;
mod plan_screen;
mod review_draft;
mod review_merge;
mod review_open;
mod workspace_conflicts;
mod workspace_diff;
mod workspace_discard;
mod workspace_extract;
mod workspace_move;
mod workspace_rail;

fn frame_has_key(node: &heiko_ui_client::plan::Node, key: &str) -> bool {
    use heiko_ui_client::plan::Node;
    match node {
        Node::Styled { content, .. } => frame_has_key(content, key),
        Node::Text { key: node_key, .. }
        | Node::Badge { key: node_key, .. } => {
            node_key.as_ref().is_some_and(|k| k.0 == key)
        }
        Node::Row {
            key: node_key,
            children,
        }
        | Node::Stack {
            key: node_key,
            children,
        } => {
            node_key.as_ref().is_some_and(|k| k.0 == key)
                || children.iter().any(|child| frame_has_key(child, key))
        }
        Node::Header { header, content } => {
            frame_has_key(header, key) || frame_has_key(content, key)
        }
        Node::Footer { footer, content } => {
            frame_has_key(footer, key) || frame_has_key(content, key)
        }
        Node::Split { rail, content, .. } => {
            frame_has_key(rail, key) || frame_has_key(content, key)
        }
        Node::Button { key: node_key, .. }
        | Node::Input { key: node_key, .. }
        | Node::Graph { key: node_key, .. }
        | Node::VirtualList { key: node_key, .. }
        | Node::Mount { key: node_key, .. } => node_key.0 == key,
    }
}

fn canonical_digest(value: impl serde::Serialize) -> String {
    heiko_crdt::canonical::hex_encode(
        &heiko_crdt::canonical::hash_value(
            &serde_json::to_value(value).expect("client snapshot value"),
        )
        .expect("client snapshot digest"),
    )
}

fn display_capped(text: &str, limit: usize) -> String {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_control())
        .take(limit)
        .collect();
    text.truncate(text.floor_char_boundary(limit));
    text
}
mod active_work;
pub(crate) mod history;
mod models_page;
mod native_diff;
mod new_run;
mod overlays;
mod pair_flow;
mod phone_navigation;
mod plugin_chats;
mod plugin_details;
mod plugin_directory;
pub(crate) mod repository_add;
pub(crate) mod repository_rows;
mod review_status;
mod run_fork;
mod run_header;
mod run_steer;
mod scoped_plugin;
mod settings;
mod setup;
mod setup_ready;
mod setup_repos;
mod sidebar;
mod tool_artifacts;
mod tool_output;
mod transcript_page;
mod transcript_text;
mod transcript_tools;
mod vcs_cards;
mod vcs_landed;

const NAVIGATION_LISTS: [&str; 6] = [
    sidebar::KEY,
    sidebar::DRAWER_KEY,
    ListKind::Runs.key(),
    ListKind::More.key(),
    repository_rows::LIST,
    history::LIST,
];

fn unique_agent_start<'a>(
    targets: &BTreeMap<LocalControl, Effect>,
    exposed: &'a BTreeSet<LocalControl>,
    view: &agent_form::View,
) -> Option<&'a LocalControl> {
    let mut starts = exposed.iter().filter(|control| {
        matches!(
            targets.get(*control),
            Some(Effect::AgentForm(binding))
                if matches!(binding.action, agent_form::Action::Start {}) && view.admits(binding)
        )
    });
    let start = starts.next()?;
    starts.next().is_none().then_some(start)
}

fn phone_layout(state: &RuneShellState) -> bool {
    state.phone_preview
        || crate::ShellLayout::from_width(state.window_size.0).is_phone()
}

pub(super) fn dismiss_phone_back(state: &mut RuneShellState) -> bool {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    let live = Arc::clone(live);
    let mut live = live.lock().expect("client root");
    let Some(top) = live.overlays.top().cloned() else {
        return false;
    };
    if live.activation_allowed(state)
        && live.project_picker_can_close(state, &top)
    {
        live.close_top(state);
    }
    true
}

pub(crate) fn accepts_scoped_plugin_fetch(
    state: &RuneShellState,
    plugin: &str,
    key: &str,
) -> bool {
    if !key.starts_with(settings::FETCH_PREFIX)
        && !key.starts_with(setup::FETCH_PREFIX)
        && !key.starts_with(models_page::FETCH_PREFIX)
        && !key.starts_with(inbox_preview::FETCH_PREFIX)
        && !key.starts_with(inspector::FETCH_PREFIX)
        && !key.starts_with(composer_slash::FETCH_PREFIX)
        && !key.starts_with(composer_context::FETCH_PREFIX)
        && !key.starts_with(transcript_text::FETCH_PREFIX)
        && !key.starts_with(transcript_tools::FETCH_PREFIX)
        && !key.starts_with(agents_overview::FETCH_PREFIX)
        && !key.starts_with(plugin_details::FETCH_PREFIX)
    {
        return true;
    }
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    live.try_lock().ok().is_some_and(|live| {
        live.settings
            .iter()
            .chain(&live.setup_provider)
            .chain(live.model_accounts.values())
            .chain(&live.inbox_preview_plugin)
            .chain(&live.agents_needs_you)
            .chain(&live.plugin_details_settings)
            .chain(live.inspector_panel.as_ref().map(|(_, mounted)| mounted))
            .any(|mounted| mounted.accepts(state, plugin, key))
            || live.transcript_text_mounts.accepts(state, plugin, key)
            || live.transcript_tools_mounts.accepts(state, plugin, key)
    })
}

pub(crate) fn accepts_setup_reply(
    state: &RuneShellState,
    plugin: &str,
    scope: &str,
) -> bool {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return false;
    };
    live.try_lock().ok().is_some_and(|live| {
        live.setup_provider.as_ref().is_some_and(|mounted| {
            mounted.accepts_setup_reply(state, plugin, scope)
        })
    })
}

pub(crate) fn is_setup_input(key: &str) -> bool {
    key.starts_with(setup::FETCH_PREFIX)
}

pub(super) fn suspend_overlays(state: &RuneShellState) {
    if let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    {
        let mut live = live.lock().expect("client root");
        live.suspend_overlays();
        live.setup_provider = None;
        live.inbox_preview_plugin = None;
        live.agents_needs_you = None;
        live.plugin_details_settings = None;
        live.inspector_panel = None;
        live.transcript_text_mounts.clear();
        live.transcript_tools_mounts.clear();
        live.tool_output_mounts.clear();
        live.tool_artifacts_mounts.clear();
        live.vcs_card_mounts.clear();
    }
}

pub(crate) fn reconcile_account_slices(state: &mut RuneShellState) {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        return;
    };
    let live = Arc::clone(live);
    if let Ok(live) = live.try_lock() {
        live.sync_account_trackers(state);
    }
}

#[cfg(test)]
pub(super) fn capture_installed_root_press(
    state: &RuneShellState,
) -> (u64, impl Fn(&mut RuneShellState, Source) + use<>) {
    let ActiveRoot::Installed {
        client: Some(live),
        installation,
        ..
    } = &state.window_root
    else {
        panic!("expected an installed client root")
    };
    let client = Arc::clone(live);
    let captured = {
        let client = client.lock().unwrap();
        let rendered = client.rendered.as_ref().unwrap();
        assert_eq!(rendered.frame.bindings.len(), 1);
        let key = rendered.frame.bindings.values().next().unwrap();
        client.registry.handle(rendered.mount, key).unwrap()
    };
    (*installation, move |state, source| {
        client.lock().unwrap().activate(state, captured, source);
    })
}

#[cfg(test)]
pub(super) fn status_renders(state: &RuneShellState) -> usize {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &state.window_root
    else {
        panic!("expected an installed Luau root");
    };
    live.lock().unwrap().status_cache.renders()
}

pub(super) fn prepare(
    state: &RuneShellState,
    root: Root,
    installation: u64,
) -> Result<Prepared, String> {
    let mut live = Live::new(root, installation);
    let (input, _) = Input::capture(
        state,
        state.window_size,
        Some((live.root.identity(), installation)),
        &live.root.identity().package,
        None,
    );
    live.refresh(state, input)?;
    Ok(live.into_prepared())
}

pub(super) fn prepare_verified(
    state: &RuneShellState,
    verified: &heiko_ui_client::bundle::Verified,
    identity: &heiko_ui_client::ClientContribution,
    installation: u64,
    children: &Children,
) -> Result<Prepared, String> {
    let approval = heiko_ui_client_luau::bundle::Approval {
        package: &identity.package,
        digest: verified.digest(),
        pins: &std::collections::BTreeMap::new(),
    };
    let (declared, renderer) = prepare_release(
        state,
        verified,
        &approval,
        installation,
        children,
        None,
    )?;
    if declared != *identity {
        return Err(
            "the packaged root declares a different contribution".into()
        );
    }
    Ok(renderer)
}

pub(super) fn prepare_release(
    state: &RuneShellState,
    verified: &heiko_ui_client::bundle::Verified,
    approval: &heiko_ui_client_luau::bundle::Approval<'_>,
    installation: u64,
    children: &Children,
    pages: Option<&ReleasePages>,
) -> Result<(heiko_ui_client::ClientContribution, Prepared), String> {
    let (input, _) = Input::capture_with_children(
        state,
        state.window_size,
        None,
        &verified.metadata().package,
        children,
        pages,
        None,
    );
    let native = input
        .native_diff
        .as_ref()
        .and_then(|view| native_diff::Mounted::select(view, None));
    let mut native_mounts = NativeMounts::default();
    let mut review_draft_mounts = review_draft::DraftMounts::default();
    let mut agents_notices_mounts = agents_notices::AnswerMounts::default();
    let mut transcript_text_mounts = transcript_text::SlotMounts::new();
    let mut transcript_tools_mounts = transcript_tools::Mounts::default();
    let mut tool_output_mounts = tool_output::Mounts::default();
    let mut tool_artifacts_mounts = tool_artifacts::Mounts::default();
    let mut vcs_card_mounts = vcs_cards::DiffMounts::default();
    let mut vcs_landed_mounts = vcs_landed::LandedDiffMounts::default();
    let (root, frame) = heiko_ui_client_luau::bundle::stage_root_with_children(
        verified,
        approval,
        &input.props(),
        &input.mounts(
            native.as_ref(),
            &mut native_mounts,
            &mut review_draft_mounts,
            &mut agents_notices_mounts,
            &mut transcript_text_mounts,
            &mut transcript_tools_mounts,
            &mut tool_output_mounts,
            &mut tool_artifacts_mounts,
            &mut vcs_card_mounts,
            &mut vcs_landed_mounts,
        ),
    )
    .map_err(|error| error.safe_summary())?;
    let identity = root.identity().clone();
    let mut live = Live::new(root, installation);
    live.native_diff = native;
    live.native_mounts = native_mounts;
    live.review_draft_mounts = review_draft_mounts;
    live.agents_notices_mounts = agents_notices_mounts;
    live.transcript_text_mounts = transcript_text_mounts;
    live.transcript_tools_mounts = transcript_tools_mounts;
    live.tool_output_mounts = tool_output_mounts;
    live.tool_artifacts_mounts = tool_artifacts_mounts;
    live.vcs_card_mounts = vcs_card_mounts;
    live.vcs_landed_mounts = vcs_landed_mounts;
    live.install(&input, frame)?;
    live.input = Some(input);
    live.reconcile_native_plugins(state);
    Ok((identity, live.into_prepared()))
}

#[derive(Default)]
struct NativeMounts {
    slots: BTreeMap<&'static str, MountId>,
}

impl NativeMounts {
    fn mount_for(&mut self, slot: &'static str) -> MountId {
        *self
            .slots
            .entry(slot)
            .or_insert_with(|| MountId::allocate().expect("native slot mount"))
    }

    fn matches(&self, mount: MountId, slot: &'static str) -> bool {
        self.slots.get(slot).copied() == Some(mount)
    }

    fn contains_any(&self, frame: &Frame, slots: &[&'static str]) -> bool {
        frame
            .children
            .values()
            .any(|mount| slots.iter().any(|slot| self.matches(*mount, slot)))
    }

    fn slot_of(&self, mount: MountId) -> Option<&'static str> {
        self.slots
            .iter()
            .find_map(|(&slot, &id)| (id == mount).then_some(slot))
    }
}

fn insert_prop<T: serde::Serialize>(
    props: &mut serde_json::Value,
    key: &'static str,
    value: Option<&T>,
) {
    if let Some(value) = value {
        props[key] = serde_json::to_value(value).expect(key);
    }
}

#[derive(PartialEq)]
struct Input {
    navigation: NavigationSnapshot,
    issues_graph: Option<Page>,
    issues_board: Option<issues_board::IssuesBoard>,
    beads_page: Option<beads_page::BeadsPage>,
    issue_detail: Option<issue_detail::IssueDetail>,
    issue_triage: Option<issue_triage::IssueTriage>,
    plan_screen: Option<plan_screen::PlanScreen>,
    run_header: Option<heiko_ui_client::run_header::Read>,
    run_chrome: Option<run_header::RunHeader>,
    transcript_page: Option<transcript_page::TranscriptPage>,
    inspector: Option<inspector::Inspector>,
    workspace_rail: Option<workspace_rail::WorkspaceRail>,
    workspace_diff: Option<workspace_diff::WorkspaceDiff>,
    workspace_conflicts: Option<workspace_conflicts::WorkspaceConflicts>,
    workspace_move: Option<workspace_move::WorkspaceMove>,
    workspace_extract: Option<workspace_extract::WorkspaceExtract>,
    workspace_discard: Option<workspace_discard::WorkspaceDiscard>,
    review_status: Option<review_status::ReviewStatus>,
    review_draft: Option<review_draft::ReviewDraft>,
    review_merge: Option<review_merge::ReviewMerge>,
    review_open: Option<review_open::ReviewOpen>,
    compare_forks: Option<compare_forks::CompareForks>,
    phones_management: Option<phones_management::PhonesManagement>,
    openrouter_account: Option<openrouter_account::Index>,
    google_account: Option<google_account::Index>,
    chatgpt_account: Option<chatgpt_account::Index>,
    decide_settings: Option<heiko_ui_client::decide_settings::View>,
    composer_submit: Option<composer_submit::ComposerSubmit>,
    new_run: Option<new_run::NewRun>,
    run_steer: Option<run_steer::RunSteer>,
    transcript_text: Option<transcript_text::TranscriptText>,
    transcript_tools: Option<transcript_tools::TranscriptTools>,
    run_fork: Option<run_fork::RunFork>,
    outputs_read: Option<outputs_read::OutputsRead>,
    outputs_destination: Option<outputs_destination::OutputsDestination>,
    direnv_contributions: Option<direnv_contributions::DirenvContributions>,
    direnv_settings: Option<direnv_settings::DirenvSettings>,
    mcp_editor: Option<mcp_editor::McpEditor>,
    mcp_actions: Option<mcp_actions::McpActions>,
    agents_overview: Option<agents_overview::AgentsOverview>,
    agents_needs_you: Option<agents_overview::NeedsYou>,
    agents_notices: Option<agents_notices::AgentsNotices>,
    agent_panel: Option<agent_panel::AgentPanel>,
    agent_wakes: Option<agent_wakes::AgentWakes>,
    agent_keys: Option<heiko_ui_client::agent_keys::View>,
    agent_settings: Option<agent_settings::AgentSettings>,
    plugin_details: Option<plugin_details::PluginDetails>,
    plugin_chats: Option<plugin_chats::PluginChats>,
    mcp_contributions: Option<mcp_contributions::McpContributions>,
    tool_output: Option<tool_output::ToolOutput>,
    tool_artifacts: Option<tool_artifacts::ToolArtifacts>,
    vcs_cards: Option<vcs_cards::VcsCards>,
    vcs_landed: Option<vcs_landed::VcsLanded>,
    codemode_card: Option<codemode_card::CodemodeCard>,
    codemode_decisions: Option<codemode_decisions::CodemodeDecisions>,
    active_work: Option<active_work::ActiveWork>,
    history: Option<heiko_ui_client::history::View>,
    workspace_repositories: Option<heiko_ui_client::workspace_filter::View>,
    workspace_terminal: Option<heiko_ui_client::workspace_terminal::View>,
    mcp_summary: Option<heiko_ui_client::mcp_summary::View>,
    sidebar: Option<heiko_ui_client::sidebar::Sidebar>,
    phone_drawer: Option<heiko_ui_client::sidebar::Sidebar>,
    phone_navigation: Option<heiko_ui_client::phone_navigation::View>,
    phone_list: Option<PhoneList>,
    search: Option<search::Snapshot>,
    plugin_directory: Option<heiko_ui_client::plugin_directory::View>,
    plugin_directory_releases: bool,
    settings: Option<settings::Page>,
    models_page: Option<heiko_ui_client::models_page::View>,
    inbox: Option<inbox_list::Page>,
    inbox_preview: Option<inbox_preview::Preview>,
    model_accounts: Option<models_page::Accounts>,
    repository_rows: Option<heiko_ui_client::repository_rows::View>,
    repository_add: Option<heiko_ui_client::repository_add::View>,
    pair_flow: Option<heiko_ui_client::pair_flow::View>,
    setup: Option<setup::Snapshot>,
    setup_repos: Option<heiko_ui_client::setup_repos::View>,
    setup_ready: Option<heiko_ui_client::setup_ready::View>,

    project_picker: heiko_ui_client::project_picker::View,
    agent_form: Option<heiko_ui_client::agent_form::View>,
    issue_form: Option<heiko_ui_client::issue_form::View>,
    secret_entry: Option<heiko_ui_client::secret_entry::Offer>,
    native_diff: Option<native_diff::Projection>,
    project_pages: Vec<PageEntry>,
    legacy_slots: BTreeMap<String, MountId>,
    public_slots: Vec<Slot>,
    viewport: (f32, f32),
    fields: Option<Context>,
}

impl Input {
    fn capture(
        state: &RuneShellState,
        viewport: (f32, f32),
        mounting: Option<(&heiko_ui_client::ClientContribution, u64)>,
        selected: &PackageId,
        navigation_viewports: Option<(
            Option<&str>,
            &BTreeMap<NodeKey, VirtualViewport>,
        )>,
    ) -> (Self, Option<StatusInput>) {
        Self::capture_with_transcript(
            state,
            viewport,
            mounting,
            selected,
            &state.public_children,
            None,
            navigation_viewports,
            true,
            None,
            false,
            None,
            None,
            None,
            &BTreeSet::new(),
            &workspace_extract::Tracker::default(),
            &compare_forks::PendingDropConfirm::default(),
            &Arc::new(Mutex::new(openrouter_account::Tracker::default())),
            &Arc::new(Mutex::new(google_account::Tracker::default())),
            &Arc::new(Mutex::new(chatgpt_account::Tracker::default())),
            None,
            None,
            None,
            &BTreeSet::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_with_children(
        state: &RuneShellState,
        viewport: (f32, f32),
        mounting: Option<(&heiko_ui_client::ClientContribution, u64)>,
        selected: &PackageId,
        children: &Children,
        staged_pages: Option<&ReleasePages>,
        navigation_viewports: Option<(
            Option<&str>,
            &BTreeMap<NodeKey, VirtualViewport>,
        )>,
    ) -> (Self, Option<StatusInput>) {
        Self::capture_with_transcript(
            state,
            viewport,
            mounting,
            selected,
            children,
            staged_pages,
            navigation_viewports,
            true,
            None,
            false,
            None,
            None,
            None,
            &BTreeSet::new(),
            &workspace_extract::Tracker::default(),
            &compare_forks::PendingDropConfirm::default(),
            &Arc::new(Mutex::new(openrouter_account::Tracker::default())),
            &Arc::new(Mutex::new(google_account::Tracker::default())),
            &Arc::new(Mutex::new(chatgpt_account::Tracker::default())),
            None,
            None,
            None,
            &BTreeSet::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn capture_with_transcript(
        state: &RuneShellState,
        viewport: (f32, f32),
        mounting: Option<(&heiko_ui_client::ClientContribution, u64)>,
        selected: &PackageId,
        children: &Children,
        staged_pages: Option<&ReleasePages>,
        navigation_viewports: Option<(
            Option<&str>,
            &BTreeMap<NodeKey, VirtualViewport>,
        )>,
        transcript_follow_tail: bool,
        transcript_selected: Option<(&heiko_agent::tool::RunId, &str)>,
        inspector_drawer_open: bool,
        inspector_selected: Option<(&heiko_agent::tool::RunId, &str)>,
        review_selected_repo: Option<(&heiko_agent::tool::RunId, &str)>,
        history_selected: Option<(Option<&str>, &str)>,
        approved_plans: &BTreeSet<(heiko_agent::tool::RunId, String)>,
        workspace_extract_tracker: &workspace_extract::Tracker,
        compare_drop_confirm: &compare_forks::PendingDropConfirm,
        openrouter_signin: &Arc<Mutex<openrouter_account::Tracker>>,
        google_signin: &Arc<Mutex<google_account::Tracker>>,
        chatgpt_signin: &Arc<Mutex<chatgpt_account::Tracker>>,
        decide_key_entry: Option<&Arc<Mutex<decide_settings::KeyEntryState>>>,
        agent_keys_entry: Option<&Arc<Mutex<agent_keys::KeyEntryState>>>,
        outputs_read_state: Option<&outputs_read::OutputsReadState>,
        expanded_plugin_tests: &BTreeSet<String>,
    ) -> (Self, Option<StatusInput>) {
        let effective_viewport = if state.phone_preview {
            (390.0, 844.0)
        } else {
            viewport
        };
        let allows_inspector =
            crate::ShellLayout::from_width(effective_viewport.0)
                .allows_inspector();
        let transcript_viewport =
            navigation_viewports.and_then(|(_, viewports)| {
                viewports.get(&NodeKey(transcript_page::LIST.to_owned()))
            });
        let (
            navigation,
            route,
            issues_graph,
            run_header,
            run_chrome,
            transcript_page,
            selected_run_id,
            workspace_repositories,
            workspace_terminal,
            mcp_summary,
            native_diff,
            review_status,
            review_draft,
            review_merge,
            review_open,
            active_work,
            project_pages,
            legacy_slots,
            public_slots,
            fields,
            status_input,
        ) = state.with_workspace(|workspace| {
            let navigation = workspace
                .client_navigation(
                    NonZeroUsize::new(MAX_RUN_PAGE).unwrap(),
                    None,
                )
                .expect("initial navigation snapshot");
            let graph = workspace.route().issues_graph().map(|address| {
                workspace.client_graph_page(
                    address.project,
                    address.epic.as_ref(),
                    state.remote_page_connection(),
                )
            });
            let fields = mounting.and_then(|(identity, installation)| {
                let owner = client_fields::owner(
                    identity,
                    installation,
                    navigation.project.clone(),
                );
                state
                    .client_editors
                    .context
                    .as_ref()
                    .filter(|context| {
                        context.applicable(workspace.route(), &owner)
                            && context.accepts_peer(state)
                    })
                    .cloned()
            });
            let selected_run = workspace.selected_client_run();
            let run_header = selected_run
                .header(state.remote_page_connection().unwrap_or(true));
            let run_chrome =
                run_header::RunHeader::capture(state, workspace, &selected_run);
            let selected_item_for_run = transcript_selected
                .filter(|(run_id, _)| {
                    selected_run.run().is_some_and(|run| &run.id == *run_id)
                })
                .map(|(_, item)| item);
            let transcript_page = transcript_page::TranscriptPage::capture(
                state,
                workspace,
                &selected_run,
                transcript_viewport,
                transcript_follow_tail,
                selected_item_for_run,
            );
            let selected_run_id = selected_run.run().map(|run| run.id.clone());
            let project = navigation.project.as_deref();
            let pages = match staged_pages {
                Some(staged) => {
                    state.staged_release_page_entries(project, staged)
                }
                None => state.client_page_entries_for(project),
            };
            let public_slots = children.selected_for_run(
                state,
                selected,
                workspace,
                selected_run.run(),
                &pages,
            );
            let status_input = selected_run
                .run()
                .filter(|_| {
                    public_slots
                        .iter()
                        .any(|slot| slot.point == Point::RunStatus)
                })
                .map(|run| StatusInput {
                    project: navigation.project.clone(),
                    run: run.id.clone(),
                    view: RunStatus {
                        issue: run.issue.clone(),
                    },
                });
            let slots = state.legacy_child_slots(
                workspace.route(),
                navigation.project.as_deref(),
            );
            let native_diff =
                native_diff::Projection::capture(state, workspace);
            let review_status = review_status::ReviewStatus::capture(
                workspace,
                review_selected_repo,
                native_diff.is_some(),
            );
            let review_draft = review_draft::ReviewDraft::capture(workspace);
            let review_merge = review_merge::ReviewMerge::capture(workspace);
            let review_open = review_open::ReviewOpen::capture(workspace);
            let active_work =
                active_work::ActiveWork::capture(state, workspace);
            (
                navigation,
                workspace.route().clone(),
                graph,
                run_header,
                run_chrome,
                transcript_page,
                selected_run_id,
                workspace.client_repository_filter(),
                state
                    .supports_client_workspace_terminal()
                    .then(|| workspace.client_workspace_terminal())
                    .flatten(),
                super::mcp_summary::capture(state, workspace),
                native_diff,
                review_status,
                review_draft,
                review_merge,
                review_open,
                active_work,
                pages,
                slots,
                public_slots,
                fields,
                status_input,
            )
        });
        let viewport = if state.phone_preview {
            (390.0, 844.0)
        } else {
            viewport
        };
        let compact = crate::ShellLayout::from_width(viewport.0).is_phone();
        let project = navigation.project.as_deref();
        let viewport_for = |key: &str| {
            navigation_viewports
                .filter(|(previous, _)| *previous == project)
                .and_then(|(_, viewports)| {
                    viewports.get(&NodeKey(key.to_owned()))
                })
        };
        let inbox = inbox_list::Page::capture(state, compact, viewport_for);
        let inbox_preview = inbox_preview::Preview::capture(state, compact);
        let issues_board = issues_board::IssuesBoard::capture(state);
        let beads_page = beads_page::BeadsPage::capture(state);
        let issue_detail = issue_detail::IssueDetail::capture(state);
        let issue_triage = issue_triage::IssueTriage::capture(state);
        let plan_screen =
            plan_screen::PlanScreen::capture(state, approved_plans);
        let workspace_rail =
            workspace_rail::WorkspaceRail::capture(state, compact);
        let workspace_diff = workspace_diff::WorkspaceDiff::capture(state);
        let workspace_conflicts =
            workspace_conflicts::WorkspaceConflicts::capture(state, compact);
        let workspace_move =
            workspace_move::WorkspaceMove::capture(state, compact);
        let workspace_extract = workspace_extract::WorkspaceExtract::capture(
            state,
            workspace_extract_tracker,
        );
        let workspace_discard =
            workspace_discard::WorkspaceDiscard::capture(state);
        let compare_forks =
            compare_forks::CompareForks::capture(state, compare_drop_confirm);
        let phones_management = state.with_workspace(|workspace| {
            phones_management::PhonesManagement::capture(state, workspace)
        });
        let openrouter_account = {
            let mut tracker =
                openrouter_signin.lock().expect("openrouter signin tracker");
            let first = openrouter_account::Index::capture(state, &tracker);
            tracker.sync_without_clearing(first.as_ref());
            openrouter_account::Index::capture(state, &tracker)
        };
        let google_account = {
            let mut tracker =
                google_signin.lock().expect("google signin tracker");
            let first = google_account::Index::capture(state, &tracker);
            tracker.sync_without_clearing(first.as_ref());
            google_account::Index::capture(state, &tracker)
        };
        let chatgpt_account = {
            let mut tracker =
                chatgpt_signin.lock().expect("chatgpt signin tracker");
            let first = chatgpt_account::Index::capture(state, &tracker);
            tracker.sync_without_clearing(first.as_ref());
            chatgpt_account::Index::capture(state, &tracker)
        };
        let decide_settings = state.with_workspace(|workspace| {
            decide_settings::Index::capture(state, workspace, decide_key_entry)
                .map(|index| index.view())
        });
        let composer_submit =
            composer_submit::ComposerSubmit::capture(state, compact);
        let new_run = new_run::NewRun::capture(state);
        let run_steer = state.with_workspace(|workspace| {
            let selected = workspace.selected_client_run();
            run_steer::RunSteer::capture(state, workspace, &selected)
        });
        let transcript_text = transcript_text::TranscriptText::capture(state);
        let transcript_tools =
            transcript_tools::TranscriptTools::capture(state);
        let run_fork = state.with_workspace(|workspace| {
            let selected = workspace.selected_client_run();
            run_fork::RunFork::capture(state, workspace, &selected)
        });
        let outputs_read = state.with_workspace(|workspace| {
            outputs_read::OutputsRead::capture(
                state,
                workspace,
                outputs_read_state,
            )
        });
        let outputs_destination =
            outputs_destination::OutputsDestination::capture(state);
        let direnv_contributions =
            direnv_contributions::DirenvContributions::capture(state);
        let direnv_settings = state.with_workspace(|workspace| {
            direnv_settings::DirenvSettings::capture(state, workspace)
        });
        let mcp_editor = state.with_workspace(|workspace| {
            mcp_editor::McpEditor::capture(state, workspace)
        });
        let mcp_actions = state.with_workspace(|workspace| {
            mcp_actions::McpActions::capture(state, workspace)
        });
        let agents_overview = state.with_workspace(|workspace| {
            agents_overview::AgentsOverview::capture(state, workspace)
        });
        let agents_needs_you = state.with_workspace(|workspace| {
            agents_overview::NeedsYou::capture(state, workspace)
        });
        let agents_notices = agents_notices::AgentsNotices::capture(state);
        let agent_panel = agent_panel::AgentPanel::capture(state);
        let agent_wakes = agent_wakes::AgentWakes::capture(state);
        let agent_keys = state.with_workspace(|workspace| {
            agent_keys::Index::capture(state, workspace, agent_keys_entry)
                .map(|index| index.view())
        });
        let agent_settings = state.with_workspace(|workspace| {
            agent_settings::AgentSettings::capture(state, workspace)
        });
        let plugin_details = state.with_workspace(|workspace| {
            plugin_details::PluginDetails::capture(
                state,
                workspace,
                expanded_plugin_tests,
            )
        });
        let plugin_chats =
            state.with_workspace(plugin_chats::PluginChats::capture);
        let mcp_contributions = state.with_workspace(|workspace| {
            let selected_run = workspace.selected_client_run();
            mcp_contributions::McpContributions::capture(
                state,
                workspace,
                &selected_run,
            )
        });
        let tool_output = tool_output::ToolOutput::capture(state);
        let tool_artifacts = state.with_workspace(|workspace| {
            tool_artifacts::ToolArtifacts::capture(state, workspace)
        });
        let vcs_cards = vcs_cards::VcsCards::capture(state);
        let vcs_landed = state.with_workspace(|workspace| {
            vcs_landed::VcsLanded::capture(state, workspace)
        });
        let codemode_card = codemode_card::CodemodeCard::capture(state);
        let codemode_decisions =
            codemode_decisions::CodemodeDecisions::capture(state);
        let selected_inspector_section = inspector_selected
            .filter(|(run_id, _)| selected_run_id.as_ref() == Some(*run_id))
            .map(|(_, section)| section);
        let inspector = inspector::Inspector::capture(
            state,
            allows_inspector,
            inspector_drawer_open,
            selected_inspector_section,
        );
        let key = if compact {
            sidebar::DRAWER_KEY
        } else {
            sidebar::KEY
        };
        let rows =
            sidebar::Index::capture(state, project, &project_pages, compact)
                .view(viewport_for(key));
        let phone_list =
            ListKind::for_route(&navigation.route).map(|kind| PhoneList {
                kind,
                page: sidebar::Index::phone_body(
                    state,
                    kind,
                    project,
                    &project_pages,
                )
                .view(viewport_for(kind.key())),
            });
        let (sidebar, phone_drawer) = if compact {
            (None, Some(rows))
        } else {
            (Some(rows), None)
        };
        let plugin_directory = state.with_workspace(|workspace| {
            plugin_directory::Index::capture(state, workspace)
                .map(|index| index.view(viewport_for(plugin_directory::KEY)))
        });
        let plugin_directory_releases = plugin_directory.is_some()
            && !compact
            && state.desktop_layouts.is_some();
        let settings = if direnv_settings.is_none()
            && agent_settings.is_none()
            && plugin_details.is_none()
        {
            settings::Page::capture(
                state,
                &route,
                project,
                &project_pages,
                &public_slots,
                crate::ShellLayout::from_width(viewport.0),
            )
        } else {
            None
        };
        let repository_add = state.with_workspace(|workspace| {
            repository_add::Entry::capture(
                state,
                workspace,
                viewport_for(repository_add::PROGRESS),
            )
            .map(|entry| entry.into_view())
        });
        let repository_rows = state.with_workspace(|workspace| {
            repository_rows::capture(
                state,
                workspace,
                viewport_for(repository_rows::LIST),
                viewport_for(repository_rows::PROJECTS),
            )
        });
        let selected_history_run = history_selected
            .filter(|(proj, _)| *proj == project)
            .map(|(_, run)| run);
        let history = state.with_workspace(|workspace| {
            history::capture(
                state,
                workspace,
                viewport_for(history::LIST),
                selected_history_run,
            )
        });
        let model_accounts =
            models_page::Accounts::capture(state, &route, project);
        let models_page = state.with_workspace(|workspace| {
            models_page::Index::capture(workspace, model_accounts.is_some())
                .map(|index| {
                    index.view(
                        viewport_for(models_page::LIST),
                        state.models_page_error,
                    )
                })
        });
        let setup = setup::Snapshot::capture(state, &route, project);
        let setup_ready = if matches!(
            route,
            heiko_ui_state::route::Route::Setup(
                heiko_ui_state::setup::SetupStep::Ready
            )
        ) {
            let model = state.active_model_choice();
            state.with_workspace(|workspace| {
                setup_ready::Snapshot::capture(state, workspace, &model).map(
                    |snapshot| snapshot.view(viewport_for(setup_ready::LIST)),
                )
            })
        } else {
            None
        };
        let setup_repos = state.with_workspace(|workspace| {
            setup_repos::Index::capture(state, workspace)
                .map(|index| index.view(viewport_for(setup_repos::KEY)))
        });
        (
            Self {
                navigation,
                issues_graph,
                issues_board,
                beads_page,
                issue_detail,
                issue_triage,
                plan_screen,
                run_header,
                run_chrome,
                transcript_page,
                inspector,
                workspace_rail,
                workspace_diff,
                workspace_conflicts,
                workspace_move,
                workspace_extract,
                workspace_discard,
                review_status,
                review_draft,
                review_merge,
                review_open,
                compare_forks,
                phones_management,
                openrouter_account,
                google_account,
                chatgpt_account,
                decide_settings,
                composer_submit,
                new_run,
                run_steer,
                transcript_text,
                transcript_tools,
                run_fork,
                outputs_read,
                outputs_destination,
                direnv_contributions,
                direnv_settings,
                mcp_editor,
                mcp_actions,
                agents_overview,
                agents_needs_you,
                agents_notices,
                agent_panel,
                agent_wakes,
                agent_keys,
                agent_settings,
                plugin_details,
                plugin_chats,
                mcp_contributions,
                tool_output,
                tool_artifacts,
                vcs_cards,
                vcs_landed,
                codemode_card,
                codemode_decisions,
                active_work,
                history,
                workspace_repositories,
                workspace_terminal,
                mcp_summary,
                sidebar,
                phone_drawer,
                phone_list,
                plugin_directory,
                plugin_directory_releases,
                settings,
                models_page,
                inbox,
                inbox_preview,
                model_accounts,
                repository_rows,
                repository_add,
                pair_flow: pair_flow::capture(state),
                setup,
                setup_repos,
                setup_ready,
                search: search::Snapshot::capture(state, if compact {
                    crate::ShellLayout::Phone
                } else {
                    crate::ShellLayout::from_width(viewport.0)
                }),
                phone_navigation: compact.then(|| phone_navigation::capture(state)),
                project_picker: state.project_picker_view(mounting.map_or(0, |(_, installation)| installation)),
                agent_form: state.agent_form_view(selected),
                issue_form: state.issue_form_view(selected),
                secret_entry: mounting.and_then(|(id, installation)| {
                    matches!(&state.window_root, ActiveRoot::Installed { id: active, installation: current, .. } if active == id && *current == installation)
                        .then(|| state.secret_entry_offer().cloned()).flatten()
                }),
                native_diff,
                project_pages,
                legacy_slots,
                public_slots,
                viewport,
                fields,
            },
            status_input,
        )
    }

    fn mounts(
        &self,
        native: Option<&native_diff::Mounted>,
        native_mounts: &mut NativeMounts,
        review_draft_mounts: &mut review_draft::DraftMounts,
        agents_notices_mounts: &mut agents_notices::AnswerMounts,
        transcript_text_mounts: &mut transcript_text::SlotMounts,
        transcript_tools_mounts: &mut transcript_tools::Mounts,
        tool_output_mounts: &mut tool_output::Mounts,
        tool_artifacts_mounts: &mut tool_artifacts::Mounts,
        vcs_card_mounts: &mut vcs_cards::DiffMounts,
        vcs_landed_mounts: &mut vcs_landed::LandedDiffMounts,
    ) -> BTreeMap<String, MountId> {
        let mut mounts = self.legacy_slots.clone();
        mounts.extend(
            self.public_slots
                .iter()
                .map(|slot| (slot.name.clone(), slot.mount)),
        );
        if let Some(native) = native {
            mounts.insert(native_diff::SLOT.into(), native.id);
        }
        let mut mount = |slot: &'static str| {
            mounts.insert(slot.into(), native_mounts.mount_for(slot));
        };
        if self.sidebar.is_some() {
            mount(sidebar::BRAND);
            mount(sidebar::PICKER);
        }
        if self.plugin_directory_releases {
            mount(plugin_directory::RELEASES);
        }
        mount(project_picker::SLOT);
        if self
            .settings
            .as_ref()
            .is_some_and(settings::Page::native_child)
        {
            mount(settings::SLOT);
        }
        if self
            .setup
            .as_ref()
            .is_some_and(setup::Snapshot::has_provider)
        {
            mount(setup::SLOT);
        }
        if let Some(view) = &self.setup_repos {
            mount(setup_repos::FILTER);
            if view.show_project_name {
                mount(setup_repos::NAME);
            }
        }
        if self.setup_ready.is_some() {
            mount(setup_ready::TASK);
        }
        if self
            .pair_flow
            .as_ref()
            .is_some_and(|flow| flow.has_native_controls)
        {
            mount(pair_flow::CONTROLS);
        }
        if let Some(preview) = &self.inbox_preview {
            mount(inbox_preview::BODY);
            if preview.view.has_reply {
                mount(inbox_preview::REPLY);
            }
        }
        if self
            .inbox
            .as_ref()
            .is_some_and(|page| page.view.has_plugin_rows)
        {
            mount(inbox_list::PLUGIN_ROWS);
        }
        if self
            .issues_board
            .as_ref()
            .is_some_and(|board| board.view.has_moves)
        {
            mount(issues_board::MOVES_SLOT);
        }
        if self
            .beads_page
            .as_ref()
            .is_some_and(|bp| bp.view.can_import && !bp.view.offline)
        {
            mount(beads_page::INPUT_SLOT);
        }
        if self.issue_triage.is_none()
            && self.issue_detail.as_ref().is_some_and(|detail| {
                detail.view.has_triage || detail.view.has_moves
            })
        {
            mount(issue_detail::TRIAGE_SLOT);
        }
        if self
            .issue_triage
            .as_ref()
            .is_some_and(|triage| triage.view.has_reason_slot)
        {
            mount(issue_triage::REASON_SLOT);
        }
        if self
            .plan_screen
            .as_ref()
            .is_some_and(|plan| plan.view.has_plugin_steps)
        {
            mount(plan_screen::STEPS_SLOT);
        }
        if self.repository_rows.is_some() {
            mount(repository_rows::ADD);
        }
        if self.model_accounts.is_some() {
            mount(models_page::ACCOUNTS);
        }
        if self.transcript_page.is_some()
            && self
                .run_steer
                .as_ref()
                .is_none_or(|steer| steer.view.ended.is_none())
        {
            mount(transcript_page::FOOTER);
        }
        if self
            .new_run
            .as_ref()
            .is_some_and(|new_run| new_run.view.has_composer_slot)
        {
            mount(new_run::COMPOSER_SLOT);
        }
        if self
            .inspector
            .as_ref()
            .is_some_and(|inspector| inspector.view.has_panel_body)
        {
            mount(inspector::PANEL_SLOT);
        }
        if self
            .workspace_rail
            .as_ref()
            .is_some_and(|rail| rail.view.has_surface)
        {
            mount(workspace_rail::SURFACE_SLOT);
        }
        if self.workspace_move.is_some() {
            mount(workspace_move::COMMIT_TITLE_SLOT);
        }
        if self
            .workspace_discard
            .as_ref()
            .is_some_and(|discard| discard.view.has_confirm_slot)
        {
            mount(workspace_discard::CONFIRM_SLOT);
        }
        if self
            .review_status
            .as_ref()
            .is_some_and(|review| review.view.has_native_controls)
        {
            mount(review_status::CONTROLS_SLOT);
        }
        if self
            .compare_forks
            .as_ref()
            .is_some_and(|c| c.view.has_confirm_slot)
        {
            mount(compare_forks::CONFIRM_SLOT);
        }
        if self
            .phones_management
            .as_ref()
            .is_some_and(|p| p.view.has_pairing_slot)
        {
            mount(phones_management::PAIRING_SLOT);
        }
        if self
            .openrouter_account
            .as_ref()
            .is_some_and(|a| a.view.has_signin_slot)
        {
            mount(openrouter_account::SIGNIN_SLOT);
        }
        if self
            .google_account
            .as_ref()
            .is_some_and(|a| a.view.has_signin_slot)
        {
            mount(google_account::SIGNIN_SLOT);
        }
        if self
            .chatgpt_account
            .as_ref()
            .is_some_and(|a| a.view.has_signin_slot)
        {
            mount(chatgpt_account::SIGNIN_SLOT);
        }
        if self
            .decide_settings
            .as_ref()
            .is_some_and(|d| d.has_key_slot)
        {
            mount(decide_settings::SLOT);
        }
        if self
            .outputs_destination
            .as_ref()
            .is_some_and(|od| od.view.has_confirm_slot)
        {
            mount(outputs_destination::CONFIRM_SLOT);
        }
        if self
            .direnv_contributions
            .as_ref()
            .is_some_and(|d| d.view.has_review_slot)
        {
            mount(direnv_contributions::REVIEW_SLOT);
        }
        if self
            .mcp_editor
            .as_ref()
            .is_some_and(|editor| editor.view.mode.is_some())
        {
            mount(mcp_editor::NAME_SLOT);
            mount(mcp_editor::ENTRY_SLOT_NAME);
        }
        if self.agents_needs_you.is_some() {
            mount(agents_overview::SLOT);
        }
        if self
            .agent_keys
            .as_ref()
            .is_some_and(|keys| keys.has_entry_slot)
        {
            mount(agent_keys::SLOT);
        }
        if self
            .plugin_details
            .as_ref()
            .is_some_and(plugin_details::PluginDetails::has_approval_slot)
        {
            mount(plugin_details::APPROVAL_SLOT);
        }
        if self
            .plugin_details
            .as_ref()
            .is_some_and(plugin_details::PluginDetails::has_settings_slot)
        {
            mount(plugin_details::SETTINGS_SLOT);
        }
        if self
            .codemode_decisions
            .as_ref()
            .is_some_and(|cm| cm.view.has_review_slot)
        {
            mount(codemode_decisions::PROMOTION_REVIEW_SLOT);
        }
        if let Some(draft) = &self.review_draft {
            mounts.extend(draft.mounts(review_draft_mounts));
        }
        if let Some(notices) = &self.agents_notices {
            mounts.extend(notices.mounts(agents_notices_mounts));
        }
        mounts.extend(
            transcript_text_mounts.sync_mounts(self.transcript_text.as_ref()),
        );
        transcript_tools_mounts.sync_slots(self.transcript_tools.as_ref());
        mounts.extend(transcript_tools_mounts.slot_mounts());
        tool_output_mounts.sync_slots(self.tool_output.as_ref());
        mounts.extend(tool_output_mounts.slot_mounts());
        tool_artifacts_mounts.sync_slots(self.tool_artifacts.as_ref());
        mounts.extend(tool_artifacts_mounts.slot_mounts());
        mounts.extend(vcs_card_mounts.mounts_for(self.vcs_cards.as_ref()));
        if let Some(landed) = &self.vcs_landed {
            mounts.extend(landed.mounts(vcs_landed_mounts));
        }
        mounts
    }

    fn props(&self) -> serde_json::Value {
        let (width, height) = self.viewport;
        let mut props = serde_json::json!({
            "navigation": self.navigation,
            "project_pages": self.project_pages,
            "project_picker": self.project_picker,
            "slots": self.public_slots,
            "viewport": { "width": width, "height": height },
        });
        insert_prop(&mut props, "issues_graph", self.issues_graph.as_ref());
        insert_prop(
            &mut props,
            "issues_board",
            self.issues_board.as_ref().map(|b| &b.view),
        );
        insert_prop(
            &mut props,
            "beads_page",
            self.beads_page.as_ref().map(|b| &b.view),
        );
        insert_prop(
            &mut props,
            "issue_detail",
            self.issue_detail.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "issue_triage",
            self.issue_triage.as_ref().map(|t| &t.view),
        );
        insert_prop(
            &mut props,
            "plan_screen",
            self.plan_screen.as_ref().map(|p| &p.view),
        );
        insert_prop(&mut props, "run_header", self.run_header.as_ref());
        insert_prop(
            &mut props,
            "run_chrome",
            self.run_chrome.as_ref().map(|c| &c.chrome),
        );
        insert_prop(
            &mut props,
            "transcript_page",
            self.transcript_page.as_ref().map(|t| &t.page),
        );
        insert_prop(
            &mut props,
            "inspector",
            self.inspector.as_ref().map(|i| &i.view),
        );
        insert_prop(
            &mut props,
            "workspace_rail",
            self.workspace_rail.as_ref().map(|r| &r.view),
        );
        insert_prop(
            &mut props,
            "workspace_diff",
            self.workspace_diff.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "workspace_conflicts",
            self.workspace_conflicts.as_ref().map(|c| &c.view),
        );
        insert_prop(
            &mut props,
            "workspace_move",
            self.workspace_move.as_ref().map(|m| &m.view),
        );
        insert_prop(
            &mut props,
            "workspace_extract",
            self.workspace_extract.as_ref().map(|e| &e.view),
        );
        insert_prop(
            &mut props,
            "workspace_discard",
            self.workspace_discard.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "review_status",
            self.review_status.as_ref().map(|r| &r.view),
        );
        insert_prop(
            &mut props,
            "review_draft",
            self.review_draft.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "review_merge",
            self.review_merge.as_ref().map(|m| &m.view),
        );
        insert_prop(
            &mut props,
            "review_open",
            self.review_open.as_ref().map(|o| &o.view),
        );
        insert_prop(
            &mut props,
            "compare_forks",
            self.compare_forks.as_ref().map(|c| &c.view),
        );
        insert_prop(
            &mut props,
            "phones_management",
            self.phones_management.as_ref().map(|p| &p.view),
        );
        insert_prop(
            &mut props,
            "openrouter_account",
            self.openrouter_account.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "google_account",
            self.google_account.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "chatgpt_account",
            self.chatgpt_account.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "decide_settings",
            self.decide_settings.as_ref(),
        );
        insert_prop(
            &mut props,
            "composer_submit",
            self.composer_submit.as_ref().map(|c| &c.view),
        );
        insert_prop(
            &mut props,
            "new_run",
            self.new_run.as_ref().map(|n| &n.view),
        );
        insert_prop(
            &mut props,
            "run_steer",
            self.run_steer.as_ref().map(|r| &r.view),
        );
        insert_prop(
            &mut props,
            "transcript_text",
            self.transcript_text.as_ref().map(|t| &t.view),
        );
        insert_prop(
            &mut props,
            "transcript_tools",
            self.transcript_tools.as_ref().map(|t| &t.view),
        );
        insert_prop(
            &mut props,
            "run_fork",
            self.run_fork.as_ref().map(|f| &f.view),
        );
        insert_prop(
            &mut props,
            "outputs_read",
            self.outputs_read.as_ref().map(|o| &o.view),
        );
        insert_prop(
            &mut props,
            "outputs_destination",
            self.outputs_destination.as_ref().map(|o| &o.view),
        );
        insert_prop(
            &mut props,
            "direnv_contributions",
            self.direnv_contributions.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "direnv_settings",
            self.direnv_settings.as_ref().map(|d| &d.view),
        );
        insert_prop(
            &mut props,
            "mcp_editor",
            self.mcp_editor.as_ref().map(|m| &m.view),
        );
        insert_prop(
            &mut props,
            "mcp_actions",
            self.mcp_actions.as_ref().map(|m| &m.view),
        );
        insert_prop(
            &mut props,
            "agents_overview",
            self.agents_overview.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "agents_notices",
            self.agents_notices.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "agent_panel",
            self.agent_panel.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "agent_wakes",
            self.agent_wakes.as_ref().map(|a| &a.view),
        );
        insert_prop(&mut props, "agent_keys", self.agent_keys.as_ref());
        insert_prop(
            &mut props,
            "agent_settings",
            self.agent_settings.as_ref().map(|a| &a.view),
        );
        insert_prop(
            &mut props,
            "plugin_details",
            self.plugin_details.as_ref().map(|p| &p.view),
        );
        insert_prop(
            &mut props,
            "plugin_chats",
            self.plugin_chats.as_ref().map(|p| &p.view),
        );
        insert_prop(
            &mut props,
            "mcp_contributions",
            self.mcp_contributions.as_ref().map(|m| &m.view),
        );
        insert_prop(
            &mut props,
            "tool_output",
            self.tool_output.as_ref().map(|t| &t.view),
        );
        insert_prop(
            &mut props,
            "tool_artifacts",
            self.tool_artifacts.as_ref().map(|t| &t.view),
        );
        insert_prop(
            &mut props,
            "vcs_cards",
            self.vcs_cards.as_ref().map(|v| &v.view),
        );
        insert_prop(
            &mut props,
            "vcs_landed",
            self.vcs_landed.as_ref().map(|v| &v.view),
        );
        insert_prop(
            &mut props,
            "codemode_card",
            self.codemode_card.as_ref().map(|c| &c.view),
        );
        insert_prop(
            &mut props,
            "codemode_decisions",
            self.codemode_decisions.as_ref().map(|c| &c.view),
        );
        insert_prop(
            &mut props,
            "active_work",
            self.active_work.as_ref().map(|a| &a.view),
        );
        insert_prop(&mut props, "history", self.history.as_ref());
        insert_prop(
            &mut props,
            "workspace_repositories",
            self.workspace_repositories.as_ref(),
        );
        insert_prop(
            &mut props,
            "workspace_terminal",
            self.workspace_terminal.as_ref(),
        );
        insert_prop(&mut props, "mcp_summary", self.mcp_summary.as_ref());
        insert_prop(&mut props, "phone_list", self.phone_list.as_ref());
        insert_prop(
            &mut props,
            "search",
            self.search.as_ref().map(|s| &s.view),
        );
        insert_prop(&mut props, "repository_add", self.repository_add.as_ref());
        insert_prop(
            &mut props,
            "repository_rows",
            self.repository_rows.as_ref(),
        );
        insert_prop(&mut props, "inbox", self.inbox.as_ref().map(|i| &i.view));
        insert_prop(
            &mut props,
            "inbox_preview",
            self.inbox_preview.as_ref().map(|p| &p.view),
        );
        insert_prop(&mut props, "models_page", self.models_page.as_ref());
        insert_prop(&mut props, "pair_flow", self.pair_flow.as_ref());
        insert_prop(&mut props, "setup_ready", self.setup_ready.as_ref());
        insert_prop(&mut props, "setup_repos", self.setup_repos.as_ref());
        insert_prop(&mut props, "setup", self.setup.as_ref().map(|s| &s.view));
        insert_prop(
            &mut props,
            "settings",
            self.settings.as_ref().map(|s| &s.view),
        );
        insert_prop(
            &mut props,
            "plugin_directory",
            self.plugin_directory.as_ref(),
        );
        insert_prop(&mut props, "phone_drawer", self.phone_drawer.as_ref());
        insert_prop(
            &mut props,
            "phone_navigation",
            self.phone_navigation.as_ref(),
        );
        insert_prop(&mut props, "sidebar", self.sidebar.as_ref());
        insert_prop(&mut props, "agent_form", self.agent_form.as_ref());
        insert_prop(&mut props, "issue_form", self.issue_form.as_ref());
        if self.native_diff.is_some() {
            props["native_diff"] =
                serde_json::json!({ "slot": native_diff::SLOT });
        }
        if let Some(fields) = &self.fields {
            props["text_fields"] =
                serde_json::json!(fields.names().collect::<Vec<_>>());
        }
        props
    }
}

pub(crate) struct Live {
    root: Root,
    installation: u64,
    input: Option<Input>,
    native_diff: Option<native_diff::Mounted>,
    native_mounts: NativeMounts,
    review_draft_mounts: review_draft::DraftMounts,
    agents_notices_mounts: agents_notices::AnswerMounts,
    transcript_text_mounts: transcript_text::SlotMounts,
    transcript_tools_mounts: transcript_tools::Mounts,
    tool_output_mounts: tool_output::Mounts,
    tool_artifacts_mounts: tool_artifacts::Mounts,
    vcs_card_mounts: vcs_cards::DiffMounts,
    vcs_landed_mounts: vcs_landed::LandedDiffMounts,
    outputs_read_state: outputs_read::OutputsReadState,
    approved_plans: BTreeSet<(heiko_agent::tool::RunId, String)>,
    expanded_plugin_tests: BTreeSet<String>,
    workspace_extract: workspace_extract::Tracker,
    compare_drop_confirm: compare_forks::PendingDropConfirm,
    openrouter_signin: Arc<Mutex<openrouter_account::Tracker>>,
    google_signin: Arc<Mutex<google_account::Tracker>>,
    chatgpt_signin: Arc<Mutex<chatgpt_account::Tracker>>,
    decide_key_entry: Arc<Mutex<decide_settings::KeyEntryState>>,
    agent_keys_entry: Arc<Mutex<agent_keys::KeyEntryState>>,
    navigation_scroll: BTreeMap<&'static str, Arc<Mutex<f32>>>,
    transcript_scroll: Arc<Mutex<transcript_page::ScrollState>>,
    transcript_selected: Option<(heiko_agent::tool::RunId, String)>,
    inspector_selected: Option<(heiko_agent::tool::RunId, String)>,
    review_selected_repo: Option<(heiko_agent::tool::RunId, String)>,
    history_selected: Option<(Option<String>, String)>,
    rendered: Option<Rendered>,
    status_cache: StatusCache,
    failure: Option<String>,
    registry: Registry<Target>,
    dispatcher: Dispatcher,
    fields: Mounted,
    shortcut_specs: Result<Vec<Specification>, String>,
    overlays: overlays::Stack,
    overlay_changed: bool,
    viewports: BTreeMap<NodeKey, VirtualViewport>,
    viewport_changed: bool,
    search_selected: Option<String>,
    settings: Option<scoped_plugin::Mounted>,
    setup_provider: Option<scoped_plugin::Mounted>,
    inbox_preview_plugin: Option<scoped_plugin::Mounted>,
    agents_needs_you: Option<scoped_plugin::Mounted>,
    plugin_details_settings: Option<scoped_plugin::Mounted>,
    inspector_panel: Option<(String, scoped_plugin::Mounted)>,
    model_accounts: BTreeMap<&'static str, scoped_plugin::Mounted>,
}

struct Rendered {
    owner: Owner,
    mount: MountId,
    frame: Frame,
    overlays: overlays::Stack,
    shortcuts: Vec<ShortcutBinding>,
    children: BTreeMap<MountId, Arc<()>>,
    public_children: BTreeMap<MountId, Slot>,
    viewport_epoch: Arc<()>,
}

impl Live {
    pub(super) fn agent_form_root(&self) -> Root {
        self.root.clone()
    }

    fn new(root: Root, installation: u64) -> Self {
        let shortcut_specs = Specification::parse(root.shortcuts());
        Self {
            root,
            installation,
            input: None,
            native_diff: None,
            native_mounts: NativeMounts::default(),
            review_draft_mounts: review_draft::DraftMounts::default(),
            agents_notices_mounts: agents_notices::AnswerMounts::default(),
            transcript_text_mounts: transcript_text::SlotMounts::new(),
            transcript_tools_mounts: transcript_tools::Mounts::default(),
            tool_output_mounts: tool_output::Mounts::default(),
            tool_artifacts_mounts: tool_artifacts::Mounts::default(),
            vcs_card_mounts: vcs_cards::DiffMounts::default(),
            vcs_landed_mounts: vcs_landed::LandedDiffMounts::default(),
            outputs_read_state: outputs_read::OutputsReadState::default(),
            approved_plans: BTreeSet::new(),
            expanded_plugin_tests: BTreeSet::new(),
            workspace_extract: workspace_extract::Tracker::default(),
            compare_drop_confirm: compare_forks::PendingDropConfirm::default(),
            openrouter_signin: Arc::new(Mutex::new(
                openrouter_account::Tracker::default(),
            )),
            google_signin: Arc::new(Mutex::new(
                google_account::Tracker::default(),
            )),
            chatgpt_signin: Arc::new(Mutex::new(
                chatgpt_account::Tracker::default(),
            )),
            decide_key_entry: Arc::new(Mutex::new(
                decide_settings::KeyEntryState::default(),
            )),
            agent_keys_entry: Arc::new(Mutex::new(
                agent_keys::KeyEntryState::default(),
            )),
            navigation_scroll: NAVIGATION_LISTS
                .into_iter()
                .map(|key| (key, Arc::new(Mutex::new(0.0))))
                .collect(),
            transcript_scroll: Arc::new(Mutex::new(
                transcript_page::ScrollState::default(),
            )),
            transcript_selected: None,
            inspector_selected: None,
            review_selected_repo: None,
            history_selected: None,
            rendered: None,
            status_cache: StatusCache::default(),
            failure: None,
            registry: Registry::default(),
            dispatcher: Dispatcher::default(),
            fields: Mounted::default(),
            shortcut_specs,
            overlays: overlays::Stack::default(),
            overlay_changed: false,
            viewports: BTreeMap::new(),
            viewport_changed: false,
            search_selected: None,
            settings: None,
            setup_provider: None,
            inbox_preview_plugin: None,
            agents_needs_you: None,
            plugin_details_settings: None,
            inspector_panel: None,
            model_accounts: BTreeMap::new(),
        }
    }

    fn into_prepared(self) -> Prepared {
        let client = Arc::new(Mutex::new(self));
        Prepared {
            render: Self::renderer(Arc::clone(&client)),
            client: Some(client),
        }
    }

    fn renderer(live: Arc<Mutex<Self>>) -> Render {
        Arc::new(move |state, frame| {
            let mut current = live.lock().expect("client root");
            if super::shortcuts::has_overlay(state) {
                current.suspend_overlays();
            }
            let current_run = state.with_workspace(|ws| {
                ws.route().run().map(|id| id.0.to_string())
            });
            let (follow_tail, switched_run) = {
                let mut scroll = current
                    .transcript_scroll
                    .lock()
                    .expect("transcript scroll");
                let switched = scroll.run != current_run;
                if switched {
                    *scroll = transcript_page::ScrollState {
                        run: current_run.clone(),
                        offset: 0.0,
                        follow_tail: true,
                        pending_jump_tail: false,
                    };
                }
                (scroll.follow_tail, switched)
            };
            if switched_run {
                current
                    .viewports
                    .remove(&NodeKey(transcript_page::LIST.to_owned()));
                if current_run.as_deref()
                    != current
                        .transcript_selected
                        .as_ref()
                        .map(|(id, _)| id.0.as_ref())
                {
                    current.transcript_selected = None;
                }
                if current_run.as_deref()
                    != current
                        .inspector_selected
                        .as_ref()
                        .map(|(id, _)| id.0.as_ref())
                {
                    current.inspector_selected = None;
                    current.inspector_panel = None;
                }
                if current_run.as_deref()
                    != current
                        .review_selected_repo
                        .as_ref()
                        .map(|(id, _)| id.0.as_ref())
                {
                    current.review_selected_repo = None;
                }
            }
            let selected_item = current
                .transcript_selected
                .as_ref()
                .map(|(run, item)| (run, item.as_str()));
            let inspector_drawer_open =
                current.overlays.contains(inspector::DRAWER);
            let selected_inspector = current
                .inspector_selected
                .as_ref()
                .map(|(run, section)| (run, section.as_str()));
            let selected_review_repo = current
                .review_selected_repo
                .as_ref()
                .map(|(run, repo)| (run, repo.as_str()));
            let selected_history = current
                .history_selected
                .as_ref()
                .map(|(proj, run)| (proj.as_deref(), run.as_str()));
            let (input, status_input) = Input::capture_with_transcript(
                state,
                frame.viewport,
                Some((current.root.identity(), current.installation)),
                &current.root.identity().package,
                &state.public_children,
                None,
                current.input.as_ref().map(|input| {
                    (input.navigation.project.as_deref(), &current.viewports)
                }),
                follow_tail,
                selected_item,
                inspector_drawer_open,
                selected_inspector,
                selected_review_repo,
                selected_history,
                &current.approved_plans,
                &current.workspace_extract,
                &current.compare_drop_confirm,
                &current.openrouter_signin,
                &current.google_signin,
                &current.chatgpt_signin,
                Some(&current.decide_key_entry),
                Some(&current.agent_keys_entry),
                Some(&current.outputs_read_state),
                &current.expanded_plugin_tests,
            );
            let _ = current.refresh(state, input);
            current.draw(state, frame, &live, status_input.as_ref())
        })
    }

    fn refresh(
        &mut self,
        state: &RuneShellState,
        input: Input,
    ) -> Result<(), String> {
        if !self.overlay_changed
            && !self.viewport_changed
            && self.input.as_ref() == Some(&input)
        {
            return Ok(());
        }
        if let Some(previous) = &self.input {
            let changed_project =
                previous.navigation.project != input.navigation.project;
            if changed_project
                || previous.navigation.route != input.navigation.route
            {
                self.suspend_overlays();
                self.viewports.retain(|key, _| {
                    !changed_project
                        && NAVIGATION_LISTS.contains(&key.0.as_str())
                });
            }
            if changed_project {
                self.history_selected = None;
                for scroll in self.navigation_scroll.values_mut() {
                    *scroll = Arc::new(Mutex::new(0.0));
                }
            }
        }
        if self
            .overlays
            .top()
            .is_some_and(|id| id.0 == project_picker::OVERLAY)
            && !input.project_picker.open
        {
            self.overlays.pop();
            self.overlay_changed = true;
        }
        if self.input.as_ref().is_some_and(|previous| {
            previous.navigation.project != input.navigation.project
                || previous.fields != input.fields
                || previous.issues_graph.as_ref().is_some_and(|old| {
                    old.projection.is_some()
                        && input.issues_graph.as_ref().is_none_or(|graph| {
                            graph.projection.is_none()
                                || !old.same_authority(graph)
                        })
                })
        }) {
            self.expire_frame();
        }
        let result = self.replace(&input);
        if result.is_err() {
            self.overlays.clear();
            self.expire_frame();
        }
        self.input = Some(input);
        self.reconcile_native_plugins(state);
        self.overlay_changed = false;
        self.viewport_changed = false;
        self.failure = result.as_ref().err().cloned();
        result
    }

    fn suspend_overlays(&mut self) {
        if self.overlays.top().is_some() {
            self.overlays.clear();
            self.overlay_changed = true;
        }
    }

    fn expire_frame(&mut self) {
        self.settings = None;
        self.setup_provider = None;
        self.inbox_preview_plugin = None;
        self.agents_needs_you = None;
        self.plugin_details_settings = None;
        self.inspector_panel = None;
        self.transcript_text_mounts.clear();
        self.transcript_tools_mounts.clear();
        self.tool_output_mounts.clear();
        self.tool_artifacts_mounts.clear();
        self.vcs_card_mounts.clear();
        self.model_accounts.clear();
        self.status_cache.clear();
        self.native_diff = None;
        self.viewports.clear();
        if let Some(current) = self.rendered.take() {
            self.registry.unmount(current.mount);
        }
        self.fields.clear();
    }

    fn reconcile_native_plugins(&mut self, state: &RuneShellState) {
        self.reconcile_settings(state);
        let accounts = self
            .input
            .as_ref()
            .and_then(|input| input.model_accounts.as_ref())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[models_page::ACCOUNTS])
                })
            });
        if let Some(accounts) = accounts {
            accounts.reconcile(
                state,
                self.installation,
                &mut self.model_accounts,
            );
        } else {
            self.model_accounts.clear();
        }
        let active = self
            .input
            .as_ref()
            .and_then(|input| input.setup.as_ref())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[setup::SLOT])
                })
            });
        match active {
            Some(setup)
                if self
                    .setup_provider
                    .as_ref()
                    .is_none_or(|mounted| !setup.matches(mounted)) =>
            {
                self.setup_provider = setup.mount(state, self.installation);
            }
            None => self.setup_provider = None,
            Some(_) => {}
        }
        let preview_plugin = self
            .input
            .as_ref()
            .and_then(|input| input.inbox_preview.as_ref())
            .and_then(|preview| preview.plugin())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[inbox_preview::BODY])
                })
            });
        match preview_plugin {
            Some((owner, scope))
                if self
                    .inbox_preview_plugin
                    .as_ref()
                    .is_none_or(|mounted| !mounted.matches(scope, owner)) =>
            {
                self.inbox_preview_plugin = scoped_plugin::Mounted::new(
                    state,
                    scope.clone(),
                    owner,
                    self.installation,
                    inbox_preview::FETCH_PREFIX,
                );
            }
            None => self.inbox_preview_plugin = None,
            Some(_) => {}
        }
        let needs_you = self
            .input
            .as_ref()
            .and_then(|input| input.agents_needs_you.as_ref())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[agents_overview::SLOT])
                })
            });
        match needs_you {
            Some(needs_you)
                if self
                    .agents_needs_you
                    .as_ref()
                    .is_none_or(|mounted| !needs_you.matches(mounted)) =>
            {
                self.agents_needs_you =
                    needs_you.mount(state, self.installation);
            }
            None => self.agents_needs_you = None,
            Some(_) => {}
        }
        let plugin_details_settings = self
            .input
            .as_ref()
            .and_then(|input| input.plugin_details.as_ref())
            .filter(|details| details.has_settings_slot())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts.contains_any(
                        &rendered.frame,
                        &[plugin_details::SETTINGS_SLOT],
                    )
                })
            });
        match plugin_details_settings {
            Some(details)
                if self.plugin_details_settings.as_ref().is_none_or(
                    |mounted| !details.matches_settings(mounted),
                ) =>
            {
                self.plugin_details_settings =
                    details.mount_settings(state, self.installation);
            }
            None => self.plugin_details_settings = None,
            Some(_) => {}
        }
        let inspector_spec = self
            .input
            .as_ref()
            .and_then(|input| input.inspector.as_ref())
            .filter(|inspector| {
                inspector.view.open
                    && (inspector.view.placement
                        == heiko_ui_client::inspector::Placement::Pane
                        || self.overlays.contains(inspector::DRAWER))
            })
            .and_then(|inspector| inspector.panel_mount_spec())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[inspector::PANEL_SLOT])
                })
            });
        match inspector_spec {
            Some((panel_id, owner, scope))
                if self.inspector_panel.as_ref().is_none_or(
                    |(mounted_id, mounted)| {
                        mounted_id != panel_id || !mounted.matches(scope, owner)
                    },
                ) =>
            {
                self.inspector_panel = scoped_plugin::Mounted::new(
                    state,
                    scope.clone(),
                    owner,
                    self.installation,
                    inspector::FETCH_PREFIX,
                )
                .map(|mounted| (panel_id.to_owned(), mounted));
            }
            None => self.inspector_panel = None,
            Some(_) => {}
        }
        let rendered_mounts: BTreeSet<MountId> = self
            .rendered
            .as_ref()
            .map(|rendered| rendered.frame.children.values().copied().collect())
            .unwrap_or_default();
        self.transcript_text_mounts.reconcile_plugins(
            state,
            self.installation,
            self.input.as_ref().and_then(|i| i.transcript_text.as_ref()),
            &rendered_mounts,
        );
        if let Some(tools) = self
            .input
            .as_ref()
            .and_then(|i| i.transcript_tools.as_ref())
        {
            tools.reconcile(
                state,
                self.installation,
                &mut self.transcript_tools_mounts,
            );
        } else {
            self.transcript_tools_mounts.clear();
        }
    }

    fn reconcile_settings(&mut self, state: &RuneShellState) {
        let active = self
            .input
            .as_ref()
            .and_then(|input| input.settings.as_ref())
            .filter(|_| {
                self.rendered.as_ref().is_some_and(|rendered| {
                    self.native_mounts
                        .contains_any(&rendered.frame, &[settings::SLOT])
                })
            });
        match active {
            Some(page)
                if self
                    .settings
                    .as_ref()
                    .is_none_or(|mounted| !page.matches(mounted)) =>
            {
                self.settings = page.mount(state, self.installation);
            }
            None => self.settings = None,
            Some(_) => {}
        }
    }

    fn replace(&mut self, input: &Input) -> Result<(), String> {
        let previous = self.native_diff.as_ref().filter(|native| {
            self.rendered
                .as_ref()
                .is_some_and(|frame| frame.children.contains_key(&native.id))
        });
        self.native_diff = input
            .native_diff
            .as_ref()
            .and_then(|view| native_diff::Mounted::select(view, previous));
        let mut props = input.props();
        let previous_search =
            self.input.as_ref().and_then(|input| input.search.as_ref());
        if input.search.as_ref().zip(previous_search).is_none_or(
            |(next, previous)| next.view.revision != previous.view.revision,
        ) {
            self.search_selected = None;
        }
        if let Some(selected) = &self.search_selected {
            props["search"]["selected"] =
                serde_json::Value::String(selected.clone());
        }
        if input.phone_navigation.is_some() {
            props["phone_navigation"]["drawer_open"] =
                serde_json::Value::Bool(self.overlays.contains(DRAWER));
        }
        let mounts = input.mounts(
            self.native_diff.as_ref(),
            &mut self.native_mounts,
            &mut self.review_draft_mounts,
            &mut self.agents_notices_mounts,
            &mut self.transcript_text_mounts,
            &mut self.transcript_tools_mounts,
            &mut self.tool_output_mounts,
            &mut self.tool_artifacts_mounts,
            &mut self.vcs_card_mounts,
            &mut self.vcs_landed_mounts,
        );
        let frame = self
            .root
            .render_window(
                &props,
                &mounts,
                &self.viewports,
                input.secret_entry.as_ref(),
            )
            .map_err(|error| error.safe_summary())?;
        if let Some(native) = &self.native_diff
            && let Some(current) = &self.rendered
            && let Some(previous) =
                native_diff::placement(&current.frame, native.id)
            && let Some(next) = native_diff::placement(&frame, native.id)
            && previous != next
        {
            native.remember_placement();
        }
        self.install(input, frame)
    }

    fn legacy_body_prohibition(input: &Input) -> Option<&'static str> {
        use heiko_ui_client::route::Route;
        match &input.navigation.route {
            Route::Active | Route::History | Route::Runs | Route::More => Some(
                "navigation and discovery routes cannot fall back to the legacy body",
            ),
            Route::Setup { .. }
            | Route::Pair { .. }
            | Route::Models
            | Route::Repositories => Some(
                "setup, pairing, models, and repository routes cannot fall back to the legacy body",
            ),
            Route::Plugin { address }
                if input.phone_navigation.is_none()
                    && address.package.as_str() == "heiko-phones"
                    && address.page.as_str() == "phones" =>
            {
                Some(
                    "setup, pairing, models, and repository routes cannot fall back to the legacy body",
                )
            }
            Route::Issues { .. } | Route::Issue { .. } => {
                Some("issues routes cannot fall back to the legacy body")
            }
            Route::Workspace => {
                Some("workspace route cannot fall back to the legacy body")
            }
            Route::Plan { .. }
            | Route::Compare { .. }
            | Route::PullRequest { .. } => Some(
                "plan, compare, and pull request routes cannot fall back to the legacy body",
            ),
            Route::Plugins => {
                Some("management routes cannot fall back to the legacy body")
            }
            Route::Plugin { address }
                if matches!(
                    (address.package.as_str(), address.page.as_str()),
                    ("heiko-agents", "agents" | "new-agent")
                        | ("heiko-mcp", "servers")
                        | ("heiko-luau-plugins", "luau-plugins")
                        | ("heiko-decide", "key")
                ) =>
            {
                Some("management routes cannot fall back to the legacy body")
            }
            Route::Inbox { .. } | Route::NewRun | Route::Run { .. } => Some(
                "inbox, new run, and run routes cannot fall back to the legacy body",
            ),
            Route::Plugin { address }
                if address.package.as_str() == "heiko-direnv"
                    && address.page.as_str() == "settings" =>
            {
                Some(
                    "direnv settings route cannot fall back to the legacy body",
                )
            }
            Route::Plugin { .. } => None,
        }
    }

    fn install(&mut self, input: &Input, frame: Frame) -> Result<(), String> {
        if frame.body.is_some() {
            if let Some(reason) = Self::legacy_body_prohibition(input) {
                return Err(format!(
                    "{} · {reason}",
                    self.root.validation_summary(),
                ));
            }
            let owned_by_legacy: &[(&[&'static str], &str)] = &[
                (
                    &[
                        inbox_preview::BODY,
                        inbox_preview::REPLY,
                        inbox_list::PLUGIN_ROWS,
                    ],
                    "the legacy body already owns the Inbox",
                ),
                (
                    &[models_page::ACCOUNTS],
                    "the legacy body already owns the model account panels",
                ),
                (
                    &[
                        setup::SLOT,
                        setup_repos::NAME,
                        setup_repos::FILTER,
                        setup_ready::TASK,
                        pair_flow::CONTROLS,
                    ],
                    "the legacy body already owns these native controls",
                ),
                (
                    &[settings::SLOT],
                    "the legacy body already owns this settings page",
                ),
                (
                    &[plugin_directory::RELEASES],
                    "the legacy Plugins page already owns client releases",
                ),
                (
                    &[review_status::CONTROLS_SLOT],
                    "the legacy body already owns Review & ship controls",
                ),
            ];
            for (slots, message) in owned_by_legacy {
                if self.native_mounts.contains_any(&frame, slots) {
                    return Err(format!(
                        "{} · {message}",
                        self.root.validation_summary()
                    ));
                }
            }
            if self.native_diff.as_ref().is_some_and(|native| {
                frame.children.values().any(|mount| *mount == native.id)
            }) {
                return Err(format!(
                    "{} · the legacy workspace body already owns its diff",
                    self.root.validation_summary()
                ));
            }
            if self
                .transcript_text_mounts
                .mount_ids()
                .any(|id| frame.children.values().any(|mount| *mount == id))
            {
                return Err(format!(
                    "{} · the legacy body already owns transcript text slots",
                    self.root.validation_summary()
                ));
            }
        }
        let public_children = input
            .public_slots
            .iter()
            .filter(|slot| {
                frame.children.values().any(|mount| *mount == slot.mount)
            })
            .map(|slot| (slot.mount, slot.clone()))
            .collect::<BTreeMap<_, _>>();
        if frame.body.is_some()
            && public_children.values().any(|slot| {
                matches!(slot.point, Point::Composer | Point::ProjectPage)
            })
        {
            return Err(format!(
                "{} · the legacy body already contains this slot",
                self.root.validation_summary()
            ));
        }
        if input.pair_flow.is_some()
            && !self
                .native_mounts
                .contains_any(&frame, &[pair_flow::CONTROLS])
            && !frame
                .targets
                .values()
                .any(|effect| matches!(effect, Effect::PairFlow(_)))
        {
            return Err(format!(
                "{} · setup, pairing, models, and repository routes cannot fall back to the legacy body",
                self.root.validation_summary(),
            ));
        }
        let shortcut_failure =
            |error| format!("{} · {error}", self.root.validation_summary());
        let specs = self
            .shortcut_specs
            .as_ref()
            .map_err(|error| shortcut_failure(error.clone()))?;
        let selected =
            Specification::select(specs, &frame).map_err(shortcut_failure)?;
        let project = &input.navigation.project;
        if self
            .rendered
            .as_ref()
            .is_some_and(|current| &current.owner.project != project)
        {
            let current = self.rendered.take().expect("previous root");
            self.registry.unmount(current.mount);
        }
        let owner = client_fields::owner(
            self.root.identity(),
            self.installation,
            project.clone(),
        );
        self.overlays.reconcile(&frame);
        let visible = self.overlays.visible(&frame);
        self.fields
            .paint(
                input.fields.clone(),
                std::iter::once(frame.plan.root()).chain(
                    visible.clone().map(|(_, overlay, _)| overlay.plan.root()),
                ),
            )
            .map_err(|_| self.root.validation_summary())?;
        let mount = match &self.rendered {
            Some(current)
                if current.overlays == self.overlays
                    && current.frame.search.is_some()
                        == frame.search.is_some()
                    && !self.overlay_changed =>
            {
                current.mount
            }
            _ => self
                .registry
                .mount(owner.clone())
                .map_err(|_| self.root.validation_summary())?,
        };
        let controls = frame
            .base_controls
            .iter()
            .chain(visible.flat_map(|(_, overlay, _)| &overlay.controls))
            .chain(frame.search.iter().flat_map(|search| &search.controls));
        self.registry
            .paint_at_revision(
                mount,
                controls.map(|key| {
                    (
                        key.clone(),
                        Target::Direct(frame.targets[key].clone()),
                        frame.row_revisions.get(key).map(String::as_str),
                    )
                }),
            )
            .map_err(|_| self.root.validation_summary())?;
        let exposed = self.overlays.exposed(&frame);
        let shortcuts = selected
            .into_iter()
            .filter(|(_, control)| exposed.contains(control))
            .filter_map(|(chord, control)| {
                let handle = self.registry.handle(mount, control)?;
                Some(ShortcutBinding {
                    chord,
                    control: control.key.0.clone(),
                    handle,
                })
            })
            .collect();
        let children = frame
            .children
            .values()
            .map(|mount| {
                let placement = self
                    .rendered
                    .as_ref()
                    .and_then(|previous| previous.children.get(mount))
                    .cloned()
                    .unwrap_or_else(|| Arc::new(()));
                (*mount, placement)
            })
            .collect();
        self.status_cache.retain(&public_children);
        let mut lists = frame.plan.virtual_lists();
        for overlay in frame.overlays.values() {
            lists.extend(overlay.plan.virtual_lists());
        }
        // The sidebar's viewport also supplies its anchor after compact mode
        // removes the list from the plan.
        self.viewports.retain(|key, _| {
            NAVIGATION_LISTS.contains(&key.0.as_str()) || lists.contains(key)
        });
        if let Some(selected) = frame
            .search
            .as_ref()
            .and_then(|search| search.selected.as_ref())
        {
            self.search_selected = Some(selected.clone());
        }
        if let Some(previous) = &self.rendered
            && previous.mount != mount
        {
            self.registry.unmount(previous.mount);
        }
        self.rendered = Some(Rendered {
            owner,
            mount,
            frame,
            overlays: self.overlays.clone(),
            shortcuts,
            children,
            public_children,
            viewport_epoch: Arc::new(()),
        });
        Ok(())
    }

    fn draw(
        &mut self,
        state: &RuneShellState,
        frame: ContentFrame<'_>,
        live: &Arc<Mutex<Self>>,
        status_input: Option<&StatusInput>,
    ) -> El {
        let Some(current) = &self.rendered else {
            return self.draw_recovery(state, frame.theme, live);
        };
        let controller = Arc::clone(live);
        let viewport_owner = Arc::downgrade(live);
        let viewport_epoch = Arc::clone(&current.viewport_epoch);
        let live = Arc::downgrade(live);
        let modals = RefCell::new(Vec::new());
        let collect_modal = |modal| modals.borrow_mut().push(modal);
        let child_frame = frame.with_modal_mount(&collect_modal);
        let editing = state.client_editors.has_focused_editor();
        let remember_sidebar_scroll =
            |key: &NodeKey, list: &VirtualList, view: El| {
                if key.0 == transcript_page::LIST {
                    let scroll = Arc::clone(&self.transcript_scroll);
                    let (follow_tail, offset, pending_jump) = {
                        let mut guard =
                            scroll.lock().expect("transcript scroll");
                        let jump = guard.pending_jump_tail;
                        guard.pending_jump_tail = false;
                        (guard.follow_tail, guard.offset, jump)
                    };
                    let height = f32::from(list.row_height);
                    let anchor_index = self
                        .input
                        .as_ref()
                        .and_then(|input| input.transcript_page.as_ref())
                        .and_then(|page| page.page.anchor_index);
                    let restore = if follow_tail {
                        None
                    } else if let Some(first) = anchor_index {
                        Some(first as f32 * height + offset.rem_euclid(height))
                    } else if offset > 0.0 {
                        Some(offset)
                    } else {
                        self.viewports
                            .get(key)
                            .map(|vp| vp.start as f32 * height)
                    };
                    let scroller = format!("client-list-{}", key.0);
                    let tail_y = list.count as f32 * height;
                    let view = view
                        .scroll(rune::ScrollSpec {
                            stick_bottom: follow_tail,
                        })
                        .on_mount(move |_: &mut RuneShellState, tx| {
                            if follow_tail && (pending_jump || tail_y > 0.0) {
                                tx.scroll_to_instant(
                                    scroller.clone(),
                                    0.0,
                                    tail_y,
                                );
                            } else if let Some(y) = restore
                                && y > 0.0
                            {
                                tx.scroll_to_instant(scroller.clone(), 0.0, y);
                            }
                        })
                        .on_scroll_offset(move |position| {
                            scroll.lock().expect("transcript scroll").offset =
                                position.offset[1];
                        });
                    return view;
                }
                let Some(scroll) =
                    self.navigation_scroll.get(key.0.as_str()).cloned()
                else {
                    return view;
                };
                let first = self
                    .input
                    .as_ref()
                    .and_then(|input| match key.0.as_str() {
                        sidebar::KEY => input
                            .sidebar
                            .as_ref()
                            .and_then(|list| list.anchor_index),
                        sidebar::DRAWER_KEY => input
                            .phone_drawer
                            .as_ref()
                            .and_then(|list| list.anchor_index),
                        repository_rows::LIST => input
                            .repository_rows
                            .as_ref()
                            .and_then(|list| list.anchor_index),
                        history::LIST => input
                            .history
                            .as_ref()
                            .and_then(|list| list.anchor_index),
                        _ => input
                            .phone_list
                            .as_ref()
                            .and_then(|list| list.page.anchor_index),
                    })
                    .or_else(|| {
                        self.viewports.get(key).map(|viewport| viewport.start)
                    });
                let height = f32::from(list.row_height);
                let offset = *scroll.lock().expect("list scroll");
                let repository_list = key.0 == repository_rows::LIST;
                let history_list = key.0 == history::LIST;
                let restore = first.map_or_else(
                    || {
                        if repository_list || history_list {
                            offset
                        } else {
                            offset.rem_euclid(height)
                        }
                    },
                    |first| first as f32 * height + offset.rem_euclid(height),
                );
                let scroller = format!("client-list-{}", key.0);
                view.on_mount(move |state: &mut RuneShellState, tx| {
                    let requested = repository_list
                        .then(|| state.repository_focus.take())
                        .flatten()
                        .and_then(|id| {
                            state
                                .repositories
                                .iter()
                                .position(|repo| repo.id == id)
                        });
                    let offset = requested
                        .map_or(restore, |index| index as f32 * height);
                    if offset > 0.0 {
                        tx.scroll_to_instant(scroller.clone(), 0.0, offset);
                    }
                })
                .on_scroll_offset(move |position| {
                    *scroll.lock().expect("list scroll") = position.offset[1];
                })
            };
        let draw = Draw {
            palette: &Palette::HEIKO,
            registry: &self.registry,
            mount: current.mount,
            bindings: &current.frame.bindings,
            virtual_scroll: Some(&remember_sidebar_scroll),
            on_virtual_range: Some(Rc::new(
                move |key, range, anchor, revision| {
                    let Some(live) = viewport_owner.upgrade() else {
                        return false;
                    };
                    let mut live = live.lock().expect("client list viewport");
                    if live.rendered.as_ref().is_none_or(|frame| {
                        !Arc::ptr_eq(&frame.viewport_epoch, &viewport_epoch)
                    }) {
                        return false;
                    }
                    let mut viewport = VirtualViewport {
                        start: range.start,
                        end_exclusive: range.end,
                        anchor: anchor.cloned(),
                        revision: revision.to_owned(),
                    };
                    if viewport.anchor.is_none()
                        && let Some(previous) = live.viewports.get(key)
                        && previous.revision != revision
                    {
                        viewport.anchor.clone_from(&previous.anchor);
                        viewport.revision.clone_from(&previous.revision);
                    }
                    if key.0 == transcript_page::LIST
                        && let Some(count) = live
                            .input
                            .as_ref()
                            .and_then(|input| input.transcript_page.as_ref())
                            .map(|page| page.page.count)
                        && count > 0
                    {
                        let mut scroll = live
                            .transcript_scroll
                            .lock()
                            .expect("transcript scroll");
                        scroll.follow_tail = range.end >= count;
                    }
                    if live.viewports.get(key) == Some(&viewport) {
                        return false;
                    }
                    live.viewports.insert(key.clone(), viewport);
                    live.viewport_changed = true;
                    true
                },
            )),
            preserve_focus: Some(&|handle| {
                editing
                    && matches!(
                        self.registry.resolve(&current.owner, handle),
                        Some(Target::Direct(Effect::OpenOverlay(_)))
                    )
            }),
            on_press: Rc::new(move |state: &mut RuneShellState, handle, tx| {
                if let Some(live) = live.upgrade() {
                    let mut live = live.lock().expect("client root");
                    if state.overlay.is_search() {
                        live.activate_search(
                            state,
                            handle,
                            Source::Pointer,
                            tx,
                        );
                    } else {
                        live.press_with_tx(state, handle, tx);
                    }
                }
            }),
            child: &|token| {
                if current.frame.body == Some(token) {
                    if self
                        .input
                        .as_ref()
                        .and_then(Self::legacy_body_prohibition)
                        .is_some()
                    {
                        return None;
                    }
                    let owns_run_header = self
                        .input
                        .as_ref()
                        .is_some_and(|input| input.run_chrome.is_some())
                        && frame_has_key(
                            current.frame.plan.root(),
                            run_header::HEADER_KEY,
                        );
                    if owns_run_header {
                        child_frame
                            .mount_legacy_body_without_run_header(state)
                            .ok()
                    } else {
                        child_frame.mount_legacy_body(state).ok()
                    }
                } else {
                    let mount = current.frame.children.get(&token)?;
                    let placement = current.children.get(mount)?;
                    if let Some(slot) = self.native_mounts.slot_of(*mount) {
                        return match slot {
                            project_picker::SLOT => {
                                let live = Arc::downgrade(&controller);
                                Some(
                                    state
                                        .draw_project_picker_name(
                                            self.installation,
                                            frame.theme,
                                        )
                                        .on_submit(
                                            move |state: &mut RuneShellState,
                                                  tx| {
                                                if let Some(live) =
                                                    live.upgrade()
                                                {
                                                    live.lock()
                                                        .expect(
                                                            "project picker",
                                                        )
                                                        .submit_project_picker(
                                                            state,
                                                        );
                                                    tx.instant();
                                                }
                                            },
                                        ),
                                )
                            }
                            sidebar::BRAND => Some(super::sidebar_brand(
                                frame.titlebar_inset,
                                frame.theme,
                            )),
                            sidebar::PICKER => Some(super::project_selector(
                                state,
                                "",
                                frame.theme,
                            )),
                            plugin_directory::RELEASES => {
                                super::release_controls::panel(
                                    state,
                                    frame.theme,
                                )
                                .map(|panel| {
                                    col()
                                        .w_full()
                                        .h_full()
                                        .min_h(0.0)
                                        .scroll(Default::default())
                                        .child(panel)
                                })
                            }
                            repository_rows::ADD => {
                                Some(crate::repos_plugins_screens::repository_add_actions(
                                    state, frame.layout, frame.theme,
                                ))
                            }
                            transcript_page::FOOTER => {
                                let run_id = &self
                                    .input
                                    .as_ref()?
                                    .transcript_page
                                    .as_ref()?
                                    .run_id;
                                crate::screens::workspace_run_footer(
                                    state,
                                    run_id,
                                    frame.layout,
                                    frame.theme,
                                )
                            }
                            inspector::PANEL_SLOT => {
                                let inspector =
                                    self.input.as_ref()?.inspector.as_ref()?;
                                let (_, mounted) =
                                    self.inspector_panel.as_ref()?;
                                inspector.draw_panel(
                                    state,
                                    &child_frame,
                                    mounted,
                                )
                            }
                            workspace_rail::SURFACE_SLOT => self
                                .input
                                .as_ref()?
                                .workspace_rail
                                .as_ref()?
                                .draw_surface(state, frame.layout, frame.theme),
                            workspace_move::COMMIT_TITLE_SLOT => Some(
                                workspace_move::draw_commit_title(
                                    state,
                                    frame.theme,
                                ),
                            ),
                            workspace_discard::CONFIRM_SLOT => self
                                .input
                                .as_ref()?
                                .workspace_discard
                                .as_ref()?
                                .draw_confirm_slot(frame.layout, frame.theme),
                            compare_forks::CONFIRM_SLOT => self
                                .input
                                .as_ref()?
                                .compare_forks
                                .as_ref()?
                                .draw_confirm_slot(
                                    frame.layout,
                                    frame.theme,
                                    &self.compare_drop_confirm,
                                ),
                            phones_management::PAIRING_SLOT => self
                                .input
                                .as_ref()?
                                .phones_management
                                .as_ref()?
                                .draw(state, &child_frame),
                            openrouter_account::SIGNIN_SLOT => self
                                .input
                                .as_ref()?
                                .openrouter_account
                                .as_ref()?
                                .draw(
                                    state,
                                    &child_frame,
                                    &self.openrouter_signin,
                                ),
                            google_account::SIGNIN_SLOT => self
                                .input
                                .as_ref()?
                                .google_account
                                .as_ref()?
                                .draw(
                                    state,
                                    &child_frame,
                                    &self.google_signin,
                                ),
                            chatgpt_account::SIGNIN_SLOT => self
                                .input
                                .as_ref()?
                                .chatgpt_account
                                .as_ref()?
                                .draw(
                                    state,
                                    &child_frame,
                                    &self.chatgpt_signin,
                                ),
                            decide_settings::SLOT => decide_settings::draw(
                                state,
                                &child_frame,
                                &self.decide_key_entry,
                            ),
                            agent_keys::SLOT => agent_keys::draw(
                                state,
                                &child_frame,
                                &self.agent_keys_entry,
                            ),
                            mcp_editor::NAME_SLOT => self
                                .input
                                .as_ref()?
                                .mcp_editor
                                .as_ref()
                                .map(|editor| {
                                    mcp_editor::draw_name_input(
                                        state,
                                        editor.scope(),
                                        frame.theme,
                                    )
                                }),
                            mcp_editor::ENTRY_SLOT_NAME => self
                                .input
                                .as_ref()?
                                .mcp_editor
                                .as_ref()
                                .map(|editor| {
                                    mcp_editor::draw_entry_input(
                                        state,
                                        editor.scope(),
                                        frame.theme,
                                    )
                                }),
                            agents_overview::SLOT => self
                                .input
                                .as_ref()?
                                .agents_needs_you
                                .as_ref()?
                                .draw(
                                    state,
                                    &child_frame,
                                    self.agents_needs_you.as_ref(),
                                ),
                            plugin_details::APPROVAL_SLOT => self
                                .input
                                .as_ref()?
                                .plugin_details
                                .as_ref()?
                                .draw_approval(&child_frame),
                            plugin_details::SETTINGS_SLOT => self
                                .input
                                .as_ref()?
                                .plugin_details
                                .as_ref()?
                                .draw_settings(
                                    state,
                                    &child_frame,
                                    self.plugin_details_settings.as_ref(),
                                ),
                            outputs_destination::CONFIRM_SLOT => self
                                .input
                                .as_ref()?
                                .outputs_destination
                                .as_ref()?
                                .draw_confirm_slot(frame.layout, frame.theme),
                            direnv_contributions::REVIEW_SLOT => self
                                .input
                                .as_ref()?
                                .direnv_contributions
                                .as_ref()?
                                .draw_review(frame.theme),
                            new_run::COMPOSER_SLOT => self
                                .input
                                .as_ref()?
                                .new_run
                                .as_ref()?
                                .draw_composer(
                                    state,
                                    frame.layout,
                                    frame.theme,
                                    self.installation,
                                ),
                            review_status::CONTROLS_SLOT => self
                                .input
                                .as_ref()?
                                .review_status
                                .as_ref()?
                                .draw_controls(
                                    state,
                                    frame.layout,
                                    frame.theme,
                                ),
                            issue_detail::TRIAGE_SLOT => self
                                .input
                                .as_ref()?
                                .issue_detail
                                .as_ref()?
                                .draw_triage(frame.theme),
                            issue_triage::REASON_SLOT => self
                                .input
                                .as_ref()?
                                .issue_triage
                                .as_ref()?
                                .draw_reason_input(state, frame.theme),
                            beads_page::INPUT_SLOT => self
                                .input
                                .as_ref()?
                                .beads_page
                                .as_ref()
                                .map(|bp| {
                                    beads_page::draw_import_input(
                                        state,
                                        &bp.view.project,
                                        frame.theme,
                                    )
                                }),
                            plan_screen::STEPS_SLOT => self
                                .input
                                .as_ref()?
                                .plan_screen
                                .as_ref()?
                                .draw_steps(state, frame.layout),
                            inbox_preview::BODY => self
                                .input
                                .as_ref()?
                                .inbox_preview
                                .as_ref()?
                                .draw_body(
                                    state,
                                    &child_frame,
                                    self.inbox_preview_plugin.as_ref(),
                                ),
                            inbox_preview::REPLY => {
                                let preview = self
                                    .input
                                    .as_ref()?
                                    .inbox_preview
                                    .as_ref()?;
                                let permits =
                                    preview.reply_authority(self.installation)?;
                                let revision = preview.view.revision.clone();
                                let submit: crate::screens::ComposerSubmit =
                                    Rc::new(move |state| {
                                        let binding =
                                            heiko_ui_client::inbox_preview::Binding {
                                                action: heiko_ui_client::inbox_preview::Action::Send {},
                                                revision: revision.clone(),
                                            };
                                        if let Some(live) =
                                            inbox_preview::Preview::capture(
                                                state,
                                                state.is_compact(),
                                            )
                                            && live.admits(&binding)
                                        {
                                            live.apply(state, &binding);
                                        }
                                    });
                                Some(crate::screens::draw_inbox_reply(
                                    state,
                                    frame.layout,
                                    frame.theme,
                                    permits,
                                    submit,
                                ))
                            }
                            inbox_list::PLUGIN_ROWS => {
                                self.input.as_ref()?.inbox.as_ref().map(
                                    |page| {
                                        page.draw_plugins(
                                            self.installation,
                                            frame.theme,
                                        )
                                    },
                                )
                            }
                            issues_board::MOVES_SLOT => self
                                .input
                                .as_ref()?
                                .issues_board
                                .as_ref()?
                                .draw_moves(frame.theme),
                            models_page::ACCOUNTS => {
                                let accounts = self
                                    .input
                                    .as_ref()?
                                    .model_accounts
                                    .as_ref()?;
                                Some(accounts.draw(
                                    state,
                                    &child_frame,
                                    &self.model_accounts,
                                ))
                            }
                            pair_flow::CONTROLS => {
                                pair_flow::draw(state, &child_frame)
                            }
                            setup_ready::TASK => {
                                let window = Arc::downgrade(&controller);
                                let owner = current.mount;
                                Some(crate::setup_screen::first_task_field(
                                    state,
                                    frame.layout.is_phone(),
                                    frame.theme,
                                    move |state, tx| {
                                        if let Some(window) = window.upgrade() {
                                            window
                                                .lock()
                                                .expect("client first task")
                                                .submit_setup_task(
                                                    state, owner,
                                                );
                                            tx.instant();
                                        }
                                    },
                                ))
                            }
                            setup_repos::NAME => {
                                Some(crate::setup_screen::setup_project_name(
                                    state,
                                    frame.theme,
                                ))
                            }
                            setup_repos::FILTER => {
                                Some(crate::setup_screen::setup_repo_filter(
                                    state,
                                    frame.theme,
                                ))
                            }
                            setup::SLOT => {
                                let setup =
                                    self.input.as_ref()?.setup.as_ref()?;
                                setup.draw(
                                    state,
                                    &child_frame,
                                    self.setup_provider.as_ref()?,
                                )
                            }
                            settings::SLOT => {
                                let page =
                                    self.input.as_ref()?.settings.as_ref()?;
                                page.draw(
                                    state,
                                    &child_frame,
                                    self.settings.as_ref(),
                                )
                            }
                            codemode_decisions::PROMOTION_REVIEW_SLOT => self
                                .input
                                .as_ref()?
                                .codemode_decisions
                                .as_ref()?
                                .draw_review(frame.theme),
                            _ => None,
                        };
                    }
                    if let Some(draft) = self
                        .input
                        .as_ref()
                        .and_then(|i| i.review_draft.as_ref())
                        && let Some(el) = self.review_draft_mounts.draw_mount(
                            *mount,
                            draft,
                            state,
                            frame.theme,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(notices) = self
                        .input
                        .as_ref()
                        .and_then(|i| i.agents_notices.as_ref())
                        && let Some(el) = self.agents_notices_mounts.draw_mount(
                            *mount,
                            notices,
                            state,
                            frame.theme,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(slot) =
                        self.transcript_text_mounts.slot_name(*mount)
                        && let Some(text) = self
                            .input
                            .as_ref()
                            .and_then(|i| i.transcript_text.as_ref())
                        && let Some(el) = text.draw_slot(
                            slot,
                            state,
                            &child_frame,
                            self.installation,
                            &self.transcript_text_mounts,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(tools) = self
                        .input
                        .as_ref()
                        .and_then(|i| i.transcript_tools.as_ref())
                        && let Some(el) = tools.draw_mount(
                            state,
                            &child_frame,
                            &self.transcript_tools_mounts,
                            *mount,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(output) =
                        self.input.as_ref().and_then(|i| i.tool_output.as_ref())
                        && let Some(el) = output.draw_mount(
                            &child_frame,
                            &self.tool_output_mounts,
                            *mount,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(artifacts) = self
                        .input
                        .as_ref()
                        .and_then(|i| i.tool_artifacts.as_ref())
                        && let Some(el) = artifacts
                            .draw_mount(*mount, &self.tool_artifacts_mounts)
                    {
                        return Some(el);
                    }
                    if let Some(vcs) =
                        self.input.as_ref().and_then(|i| i.vcs_cards.as_ref())
                        && let Some(el) = self.vcs_card_mounts.draw_mount(
                            *mount,
                            vcs,
                            frame.theme,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(landed) =
                        self.input.as_ref().and_then(|i| i.vcs_landed.as_ref())
                        && let Some(el) = self.vcs_landed_mounts.draw_mount(
                            *mount,
                            landed,
                            frame.theme,
                        )
                    {
                        return Some(el);
                    }
                    if let Some(native) = self
                        .native_diff
                        .as_ref()
                        .filter(|native| native.id == *mount)
                    {
                        let projection =
                            self.input.as_ref()?.native_diff.as_ref()?;
                        return Some(native.render(projection, frame.theme));
                    }
                    if let Some(slot) = current.public_children.get(mount) {
                        return Some(state.draw_public_child(
                            slot,
                            self.installation,
                            placement,
                            &child_frame,
                            status_input,
                            &self.status_cache,
                        ));
                    }
                    Some(state.draw_legacy_child(
                        *mount,
                        self.installation,
                        placement,
                        &child_frame,
                    ))
                }
            },
            compact: frame.layout.is_phone(),
            width: frame.viewport.0,
        };
        let agent_form =
            state.agent_form_view(&current.owner.package).is_some();
        let input = |key: &NodeKey, label: &str| {
            let field = self.fields.control(key)?.clone();
            Some(draw_text_field(
                state,
                &controller,
                field,
                label,
                agent_form,
            ))
        };
        let hint = |handle| self.shortcut_for(handle);
        let drawn = (|| {
            let base =
                draw.render_with_shortcuts(&current.frame.plan, &input, &hint)?;
            let mut rendered_overlays = Vec::new();
            for (id, overlay, opened_from) in
                current.overlays.visible(&current.frame)
            {
                let anchor = self
                    .registry
                    .control_key(current.mount, opened_from)
                    .map(|key| heiko_ui_tree_rune::client::control_id(&key))
                    .ok_or("missing client overlay anchor")?;
                let contents =
                    draw.render_with_shortcuts(&overlay.plan, &input, &hint)?;
                let id = id.clone();
                let mount = current.mount;
                let dismiss = Arc::downgrade(&controller);
                let panel = overlays::surface(
                    &id,
                    overlay,
                    &anchor,
                    super::frame::CLIENT_OVERLAY_BOUNDARY,
                    contents.view,
                    frame.theme,
                    frame.client_overlay_viewport,
                )
                .modal_tx(
                    true,
                    move |state: &mut RuneShellState, tx| {
                        if let Some(live) = dismiss.upgrade()
                            && live
                                .lock()
                                .expect("client overlay")
                                .dismiss(state, mount, &id)
                        {
                            tx.instant();
                        }
                    },
                );
                rendered_overlays.push(panel);
            }
            let mut view = base.view.key("luau-window-root").w_full().h_full();
            if self.input.as_ref().is_some_and(|input| {
                input.setup.is_some() || input.pair_flow.is_some()
            }) && current.frame.body.is_none()
            {
                view = view.pt(frame.titlebar_inset).px(sp(4.)).pb(sp(4.));
            }
            if agent_form {
                view = view.px(sp(4.)).py(sp(3.)).scroll(Default::default());
            }
            let search = current
                .frame
                .search
                .as_ref()
                .map(|palette| {
                    let active = palette
                        .selected
                        .as_ref()
                        .and_then(|id| self.search_control(id))
                        .and_then(|control| {
                            self.registry.control_key(current.mount, control)
                        })
                        .map(|key| control_id(&key));
                    let input = |key: &NodeKey, label: &str| {
                        (key.0 == search_contract::QUERY_FIELD).then(|| {
                            search::input(
                                state,
                                &controller,
                                current.mount,
                                label,
                                active.clone(),
                            )
                        })
                    };
                    let header = draw.render_with_shortcuts(
                        &palette.header,
                        &input,
                        &|_| None,
                    )?;
                    let results = draw.render_with_shortcuts(
                        &palette.results,
                        &input,
                        &|_| None,
                    )?;
                    Ok::<_, String>(search::dialog(
                        header.view,
                        results.view,
                        active,
                        &controller,
                        current.mount,
                        frame.client_overlay_viewport,
                        frame.theme,
                    ))
                })
                .transpose()?;
            Ok::<_, String>((view, rendered_overlays, search))
        })();
        match drawn {
            Ok((view, overlays, search)) => {
                for overlay in overlays {
                    (frame.mount_client_overlay)(overlay);
                }
                if let Some(search) = search {
                    (frame.mount_search)(search);
                }
                for modal in modals.into_inner() {
                    (frame.mount_modal)(modal);
                }
                view
            }
            Err(_) => {
                self.overlays.clear();
                self.expire_frame();
                self.failure = Some(self.root.validation_summary());
                self.draw_recovery(state, frame.theme, &controller)
            }
        }
    }

    fn draw_recovery(
        &self,
        state: &RuneShellState,
        theme: &heiko_ui_kit_rune::theme::Theme,
        live: &Arc<Mutex<Self>>,
    ) -> El {
        let retry = Arc::downgrade(live);
        let revert = retry.clone();
        let generation = self.installation;
        let is_selected = move |state: &RuneShellState| {
            matches!(&state.window_root, ActiveRoot::Installed { installation, .. }
                if *installation == generation)
        };
        let controls = row().gap(sp(2.0)).child(
            pieces::btn(
                "Retry layout",
                BtnKind::Secondary,
                BtnSize::Medium,
                theme,
            )
            .key("client-root-retry")
            .on_press(move |state: &mut RuneShellState| {
                if is_selected(state)
                    && let Some(live) = retry.upgrade()
                {
                    let mut live = live.lock().expect("client root");
                    if live.failure.is_some() {
                        live.input = None;
                    }
                }
            }),
        );
        // The opt-in phone chrome already exposes the persistent revert action.
        let controls = if state.phone_client_opt_in {
            controls
        } else {
            controls.child(
                pieces::btn(
                    "Use native interface",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("client-root-recover")
                .on_press(move |state: &mut RuneShellState| {
                    if is_selected(state)
                        && revert.upgrade().is_some_and(|live| {
                            live.lock().expect("client root").failure.is_some()
                        })
                    {
                        state.recover_client_release(false);
                    }
                }),
            )
        };
        col()
            .key("client-root-failure")
            .w_full()
            .px(sp(4.0))
            .py(sp(4.0))
            .gap(sp(3.0))
            .child(text("The window layout could not be rendered"))
            .child(text(
                self.failure
                    .clone()
                    .unwrap_or_else(|| self.root.validation_summary()),
            ))
            .child(controls)
    }

    fn shortcut_for(&self, handle: Handle) -> Option<String> {
        if self.failure.is_some() {
            return None;
        }
        let bindings = &self.rendered.as_ref()?.shortcuts;
        let hints = bindings
            .iter()
            .filter(|item| item.handle == handle)
            .map(|item| item.chord.label())
            .collect::<Vec<_>>();
        (!hints.is_empty()).then(|| hints.join(", "))
    }

    pub(super) fn shortcut_labels(&self) -> Vec<(String, String)> {
        if self.failure.is_some() {
            return Vec::new();
        }
        self.rendered
            .as_ref()
            .into_iter()
            .flat_map(|rendered| &rendered.shortcuts)
            .map(|binding| (binding.control.clone(), binding.chord.label()))
            .collect()
    }

    pub(super) fn shortcut(
        &mut self,
        state: &mut RuneShellState,
        event: &rune::KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        let matches = |chord: &rune::Chord| chord.matches_tx(event, tx);
        if self
            .shortcut_specs
            .as_ref()
            .is_ok_and(|specs| specs.iter().any(|spec| matches(&spec.chord)))
        {
            if !tx.key_repeat()
                && self.failure.is_none()
                && self.input.as_ref().is_some_and(|input| {
                    state.with_workspace(|workspace| {
                        heiko_ui_client::route::Route::from(workspace.route())
                            == input.navigation.route
                    })
                })
                && let Some(handle) = self
                    .rendered
                    .as_ref()
                    .into_iter()
                    .flat_map(|rendered| &rendered.shortcuts)
                    .find(|binding| matches(&binding.chord))
                    .map(|binding| binding.handle)
            {
                self.activate_control(
                    state,
                    handle,
                    Source::Keyboard,
                    Some(tx),
                );
            }
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn press(&mut self, state: &mut RuneShellState, handle: Handle) {
        self.activate(state, handle, Source::Pointer);
    }

    fn press_with_tx(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        tx: &mut Tx,
    ) {
        self.activate_control(state, handle, Source::Pointer, Some(tx));
    }

    fn search_control(&self, id: &str) -> Option<&LocalControl> {
        let current = self.rendered.as_ref()?;
        let mut controls = current
            .frame
            .search
            .as_ref()?
            .controls
            .iter()
            .filter(|control| {
                matches!(
                    current.frame.targets.get(*control),
                    Some(Effect::Search(search_contract::Binding {
                        action: search_contract::Action::Open { row },
                        ..
                    })) if row == id
                )
            });
        let control = controls.next()?;
        controls.next().is_none().then_some(control)
    }

    fn search_live(&self, state: &RuneShellState, mount: MountId) -> bool {
        self.activation_context(state)
            && state.overlay.is_search()
            && !state.effect_confirmations.is_active()
            && self.rendered.as_ref().is_some_and(|current| {
                current.mount == mount && current.frame.search.is_some()
            })
            && self
                .input
                .as_ref()
                .and_then(|input| input.search.as_ref())
                .is_some_and(|search| {
                    search.view.revision == state.search_revision.to_string()
                })
    }

    pub(super) fn step_search(
        &mut self,
        state: &RuneShellState,
        mount: MountId,
        key: &Key,
        tx: &mut Tx,
    ) {
        if !self.search_live(state, mount) {
            return;
        }
        let Some(palette) = self
            .rendered
            .as_ref()
            .and_then(|current| current.frame.search.as_ref())
        else {
            return;
        };
        let next = match key {
            Key::Up => palette.previous.as_ref(),
            Key::Down => palette.next.as_ref(),
            _ => None,
        };
        if let Some(next) = next
            && self.search_selected.as_ref() != Some(next)
        {
            self.search_selected = Some(next.clone());
            self.viewport_changed = true;
            if let Some(control) = self.search_control(next)
                && let Some(key) = self.registry.control_key(mount, control)
            {
                tx.scroll_into_view_in("search-results", control_id(&key));
            }
            tx.instant();
        }
    }

    pub(super) fn submit_search(
        &mut self,
        state: &mut RuneShellState,
        mount: MountId,
        tx: &mut Tx,
    ) {
        if let Some(id) = self
            .rendered
            .as_ref()
            .and_then(|current| current.frame.search.as_ref())
            .and_then(|search| search.selected.as_deref())
            && self.search_live(state, mount)
            && let Some(control) = self.search_control(id)
            && let Some(handle) = self.registry.handle(mount, control)
        {
            self.activate_search(state, handle, Source::Keyboard, tx);
        }
    }

    fn activate_search(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
        tx: &mut Tx,
    ) {
        let Some(current) = &self.rendered else {
            return;
        };
        if !self.search_live(state, current.mount)
            || !current.frame.search.as_ref().is_some_and(|search| {
                search.controls.iter().any(|control| {
                    self.registry.handle(current.mount, control) == Some(handle)
                })
            })
        {
            return;
        }
        let Some(Target::Direct(Effect::Search(binding))) =
            self.registry.resolve(&current.owner, handle)
        else {
            return;
        };
        let Some(snapshot) =
            self.input.as_ref().and_then(|input| input.search.as_ref())
        else {
            return;
        };
        let layout = if phone_layout(state) {
            crate::ShellLayout::Phone
        } else {
            state.layout
        };
        let Some(latest) = search::Snapshot::capture(state, layout) else {
            return;
        };
        let Some(target) = snapshot.resolve(binding, &latest) else {
            return;
        };
        if self.dispatcher.activate(
            &self.registry,
            &current.owner,
            &Event::capture(handle, source),
            |effect| matches!(effect, Effect::Search(candidate) if candidate == binding),
            |_| unreachable!("search uses direct bindings"),
        ).is_ok() {
            if let Some(target) = target {
                target.activate(state, tx);
            } else {
                state.apply(crate::ShellAction::CloseSearch);
            }
        }
    }

    fn submit_unique_exposed(
        &mut self,
        state: &mut RuneShellState,
        expected_owner: Option<MountId>,
        matches_effect: impl Fn(&Effect) -> bool,
    ) {
        let Some(current) = self.rendered.as_ref().filter(|current| {
            expected_owner.is_none_or(|owner| current.mount == owner)
        }) else {
            return;
        };
        let exposed = current.overlays.exposed(&current.frame);
        let mut controls = exposed.iter().filter(|control| {
            current
                .frame
                .targets
                .get(*control)
                .is_some_and(&matches_effect)
        });
        if let Some(control) = controls.next()
            && controls.next().is_none()
            && let Some(handle) = self.registry.handle(current.mount, control)
        {
            self.activate(state, handle, Source::Keyboard);
        }
    }

    fn submit_project_picker(&mut self, state: &mut RuneShellState) {
        self.submit_unique_exposed(state, None, |effect| {
            matches!(
                effect,
                Effect::ProjectPicker(binding)
                    if binding.action == PickerAction::Submit
            )
        });
    }

    fn submit_agent_editor(&mut self, state: &mut RuneShellState) {
        if let Some(current) = &self.rendered
            && let Some(view) = state.agent_form_view(&current.owner.package)
            && let Some(control) = unique_agent_start(
                &current.frame.targets,
                current.overlays.exposed(&current.frame),
                &view,
            )
            && let Some(handle) = self.registry.handle(current.mount, control)
        {
            self.activate(state, handle, Source::Keyboard);
        }
    }

    fn submit_setup_task(
        &mut self,
        state: &mut RuneShellState,
        owner: MountId,
    ) {
        self.submit_unique_exposed(state, Some(owner), |effect| {
            matches!(
                effect,
                Effect::SetupReady(binding)
                    if matches!(
                        binding.action,
                        heiko_ui_client::setup_ready::Action::Start {}
                    )
            )
        });
    }

    fn activate_direct(
        &mut self,
        owner: &Owner,
        event: &Event,
        expected: &Effect,
    ) -> bool {
        self.dispatcher
            .activate(
                &self.registry,
                owner,
                event,
                |candidate| candidate == expected,
                |_| unreachable!("client control uses direct bindings"),
            )
            .is_ok()
    }

    fn activate_slice<H>(
        &mut self,
        owner: &Owner,
        event: &Event,
        effect: &Effect,
        host: Option<H>,
        admits: impl FnOnce(&H) -> bool,
        apply: impl FnOnce(&mut Self, H),
    ) {
        if let Some(host) = host
            && admits(&host)
            && self.activate_direct(owner, event, effect)
        {
            apply(self, host);
        }
    }

    fn activate(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
    ) {
        self.activate_control(state, handle, source, None);
    }

    fn activate_control(
        &mut self,
        state: &mut RuneShellState,
        handle: Handle,
        source: Source,
        tx: Option<&mut Tx>,
    ) {
        if !self.activation_allowed(state) {
            return;
        }
        let Some(current) = &self.rendered else {
            return;
        };
        let exposed = current.overlays.exposed(&current.frame);
        if !exposed
            .iter()
            .any(|key| self.registry.handle(current.mount, key) == Some(handle))
        {
            return;
        }
        let event = Event::capture(handle, source);
        let Some(Target::Direct(effect)) =
            self.registry.resolve(&current.owner, handle)
        else {
            return;
        };
        let effect = effect.clone();
        let owner = current.owner.clone();
        match &effect {
            Effect::RunHeader(binding) => {
                let header = state.with_workspace(|workspace| {
                    let selected = workspace.selected_client_run();
                    run_header::RunHeader::capture(state, workspace, &selected)
                });
                if let Some(header) = header
                    && header.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    header.apply(state, binding);
                }
                return;
            }
            Effect::TranscriptPage(binding) => {
                let follow_tail = self
                    .transcript_scroll
                    .lock()
                    .expect("transcript scroll")
                    .follow_tail;
                let viewport = self
                    .viewports
                    .get(&NodeKey(transcript_page::LIST.to_owned()));
                let selected_item = self
                    .transcript_selected
                    .as_ref()
                    .map(|(_, item)| item.as_str());
                let page = state.with_workspace(|workspace| {
                    let selected = workspace.selected_client_run();
                    transcript_page::TranscriptPage::capture(
                        state,
                        workspace,
                        &selected,
                        viewport,
                        follow_tail,
                        selected_item,
                    )
                });
                if let Some(page) = page
                    && page.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    let mut scroll = self
                        .transcript_scroll
                        .lock()
                        .expect("transcript scroll");
                    let jumped = page.apply(
                        state,
                        binding,
                        &mut self.transcript_selected,
                        &mut scroll,
                    );
                    if jumped && let Some(tx) = tx {
                        let tail_y = page.page.count as f32 * 56.0;
                        tx.scroll_to_instant(
                            format!("client-list-{}", transcript_page::LIST),
                            0.0,
                            tail_y,
                        );
                    }
                    self.viewport_changed = true;
                }
                return;
            }
            Effect::IssuesBoard(binding) => {
                let board = issues_board::IssuesBoard::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    board,
                    |b| b.admits(binding),
                    |_, b| b.apply(state, binding),
                );
                return;
            }
            Effect::IssueDetail(binding) => {
                let detail = issue_detail::IssueDetail::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    detail,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::PlanScreen(binding) => {
                let plan = plan_screen::PlanScreen::capture(
                    state,
                    &self.approved_plans,
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    plan,
                    |p| p.admits(binding),
                    |live, p| p.apply(state, binding, &mut live.approved_plans),
                );
                return;
            }
            Effect::WorkspaceRail(binding) => {
                let rail = workspace_rail::WorkspaceRail::capture(
                    state,
                    state.is_compact(),
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    rail,
                    |r| r.admits(binding),
                    |_, r| r.apply(state, binding),
                );
                return;
            }
            Effect::WorkspaceDiff(binding) => {
                let diff = workspace_diff::WorkspaceDiff::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    diff,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::WorkspaceConflicts(binding) => {
                let conflicts =
                    workspace_conflicts::WorkspaceConflicts::capture(
                        state,
                        state.is_compact(),
                    );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    conflicts,
                    |c| c.admits(binding),
                    |_, c| c.apply(state, binding),
                );
                return;
            }
            Effect::WorkspaceMove(binding) => {
                let move_slice = workspace_move::WorkspaceMove::capture(
                    state,
                    state.is_compact(),
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    move_slice,
                    |m| m.admits(binding),
                    |_, m| m.apply(state, binding),
                );
                return;
            }
            Effect::WorkspaceExtract(binding) => {
                let extract = workspace_extract::WorkspaceExtract::capture(
                    state,
                    &self.workspace_extract,
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    extract,
                    |e| e.admits(binding),
                    |live, e| {
                        e.apply(state, binding, &mut live.workspace_extract)
                    },
                );
                return;
            }
            Effect::WorkspaceDiscard(binding) => {
                let discard =
                    workspace_discard::WorkspaceDiscard::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    discard,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::IssueTriage(binding) => {
                let triage = issue_triage::IssueTriage::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    triage,
                    |t| t.admits(binding),
                    |_, t| t.apply(state, binding),
                );
                return;
            }
            Effect::BeadsPage(binding) => {
                let page = beads_page::BeadsPage::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    page,
                    |p| p.admits(binding),
                    |_, p| p.apply(state, binding),
                );
                return;
            }
            Effect::ReviewStatus(binding) => {
                let selected_repo = self
                    .review_selected_repo
                    .as_ref()
                    .map(|(run, repo)| (run, repo.as_str()));
                let review = state.with_workspace(|workspace| {
                    let has_diff =
                        native_diff::Projection::capture(state, workspace)
                            .is_some();
                    review_status::ReviewStatus::capture(
                        workspace,
                        selected_repo,
                        has_diff,
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    review,
                    |r| r.admits(binding),
                    |live, r| {
                        r.apply(state, binding, &mut live.review_selected_repo)
                    },
                );
                return;
            }
            Effect::ReviewDraft(binding) => {
                let draft =
                    state.with_workspace(review_draft::ReviewDraft::capture);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    draft,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::ReviewMerge(binding) => {
                let merge =
                    state.with_workspace(review_merge::ReviewMerge::capture);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    merge,
                    |m| m.admits(binding),
                    |_, m| m.apply(state, binding),
                );
                return;
            }
            Effect::ReviewOpen(binding) => {
                let open =
                    state.with_workspace(review_open::ReviewOpen::capture);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    open,
                    |o| o.admits(binding),
                    |_, o| o.apply(state, binding),
                );
                return;
            }
            Effect::CompareForks(binding) => {
                let compare = compare_forks::CompareForks::capture(
                    state,
                    &self.compare_drop_confirm,
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    compare,
                    |c| c.admits(binding),
                    |live, c| {
                        c.apply(state, binding, &live.compare_drop_confirm)
                    },
                );
                return;
            }
            Effect::PhonesManagement(binding) => {
                let phones = state.with_workspace(|workspace| {
                    phones_management::PhonesManagement::capture(
                        state, workspace,
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    phones,
                    |p| p.admits(binding),
                    |_, p| p.apply(state, binding),
                );
                return;
            }
            Effect::OpenRouterAccount(binding) => {
                let index = {
                    let tracker = self
                        .openrouter_signin
                        .lock()
                        .expect("openrouter signin tracker");
                    openrouter_account::Index::capture(state, &tracker)
                };
                let admitted =
                    index.as_ref().is_some_and(|a| a.admits(state, binding));
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    index,
                    |_| admitted,
                    |live, a| {
                        let mut tracker = live
                            .openrouter_signin
                            .lock()
                            .expect("openrouter signin tracker");
                        a.apply(state, &mut tracker, binding);
                    },
                );
                return;
            }
            Effect::GoogleAccount(binding) => {
                let index = {
                    let tracker = self
                        .google_signin
                        .lock()
                        .expect("google signin tracker");
                    google_account::Index::capture(state, &tracker)
                };
                let admitted =
                    index.as_ref().is_some_and(|a| a.admits(state, binding));
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    index,
                    |_| admitted,
                    |live, a| {
                        let mut tracker = live
                            .google_signin
                            .lock()
                            .expect("google signin tracker");
                        a.apply(state, &mut tracker, binding);
                    },
                );
                return;
            }
            Effect::ChatGptAccount(binding) => {
                let index = {
                    let tracker = self
                        .chatgpt_signin
                        .lock()
                        .expect("chatgpt signin tracker");
                    chatgpt_account::Index::capture(state, &tracker)
                };
                let admitted =
                    index.as_ref().is_some_and(|a| a.admits(state, binding));
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    index,
                    |_| admitted,
                    |live, a| {
                        let mut tracker = live
                            .chatgpt_signin
                            .lock()
                            .expect("chatgpt signin tracker");
                        a.apply(state, &mut tracker, binding);
                    },
                );
                return;
            }
            Effect::DecideSettings(binding) => {
                let index = state.with_workspace(|workspace| {
                    decide_settings::Index::capture(
                        state,
                        workspace,
                        Some(&self.decide_key_entry),
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    index,
                    |d| d.admits(binding),
                    |live, d| d.apply(state, binding, &live.decide_key_entry),
                );
                return;
            }
            Effect::ComposerSubmit(binding) => {
                let submit = composer_submit::ComposerSubmit::capture(
                    state,
                    phone_layout(state),
                );
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    submit,
                    |s| s.admits(binding),
                    |_, s| {
                        let _ = s.apply(state, binding);
                    },
                );
                return;
            }
            Effect::NewRun(binding) => {
                let nr = new_run::NewRun::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    nr,
                    |n| n.admits(binding),
                    |_, n| n.apply(state, binding),
                );
                return;
            }
            Effect::RunSteer(binding) => {
                let steer = state.with_workspace(|workspace| {
                    let selected = workspace.selected_client_run();
                    run_steer::RunSteer::capture(state, workspace, &selected)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    steer,
                    |s| s.admits(binding),
                    |_, s| s.apply(state, binding),
                );
                return;
            }
            Effect::TranscriptText(binding) => {
                let text = transcript_text::TranscriptText::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    text,
                    |t| t.admits(binding),
                    |_, t| {
                        let _ = t.apply(state, binding);
                    },
                );
                return;
            }
            Effect::TranscriptTools(binding) => {
                let tools = transcript_tools::TranscriptTools::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    tools,
                    |t| t.admits(binding),
                    |_, t| t.apply(state, binding),
                );
                return;
            }
            Effect::RunFork(binding) => {
                let fork = state.with_workspace(|workspace| {
                    let selected = workspace.selected_client_run();
                    run_fork::RunFork::capture(state, workspace, &selected)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    fork,
                    |f| f.admits(binding),
                    |_, f| f.apply(state, binding),
                );
                return;
            }
            Effect::OutputsRead(binding) => {
                let outputs = state.with_workspace(|workspace| {
                    outputs_read::OutputsRead::capture(
                        state,
                        workspace,
                        Some(&self.outputs_read_state),
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    outputs,
                    |o| o.admits(binding),
                    |live, o| {
                        let _ = o.apply(
                            state,
                            binding,
                            &mut live.outputs_read_state,
                        );
                    },
                );
                return;
            }
            Effect::OutputsDestination(binding) => {
                let dest =
                    outputs_destination::OutputsDestination::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    dest,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::DirenvContributions(binding) => {
                let dc =
                    direnv_contributions::DirenvContributions::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    dc,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::DirenvSettings(binding) => {
                let ds = state.with_workspace(|workspace| {
                    direnv_settings::DirenvSettings::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    ds,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::McpEditor(binding) => {
                let editor = state.with_workspace(|workspace| {
                    mcp_editor::McpEditor::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    editor,
                    |e| e.admits(binding),
                    |_, e| e.apply(state, binding),
                );
                return;
            }
            Effect::McpActions(binding) => {
                let actions = state.with_workspace(|workspace| {
                    mcp_actions::McpActions::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    actions,
                    |a| a.admits(binding),
                    |_, a| a.apply(state, binding),
                );
                return;
            }
            Effect::AgentsOverview(binding) => {
                let overview = state.with_workspace(|workspace| {
                    agents_overview::AgentsOverview::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    overview,
                    |o| o.admits(binding),
                    |_, o| o.apply(state, binding),
                );
                return;
            }
            Effect::AgentsNotices(binding) => {
                let notices = agents_notices::AgentsNotices::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    notices,
                    |n| n.admits(binding),
                    |_, n| n.apply(state, binding),
                );
                return;
            }
            Effect::AgentPanel(binding) => {
                let panel = agent_panel::AgentPanel::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    panel,
                    |p| p.admits(binding),
                    |_, p| p.apply(state, binding),
                );
                return;
            }
            Effect::AgentWakes(binding) => {
                let wakes = agent_wakes::AgentWakes::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    wakes,
                    |w| w.admits(binding),
                    |_, w| w.apply(state, binding),
                );
                return;
            }
            Effect::AgentKeys(binding) => {
                let index = state.with_workspace(|workspace| {
                    agent_keys::Index::capture(
                        state,
                        workspace,
                        Some(&self.agent_keys_entry),
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    index,
                    |k| k.admits(binding),
                    |live, k| k.apply(state, binding, &live.agent_keys_entry),
                );
                return;
            }
            Effect::AgentSettings(binding) => {
                let settings = state.with_workspace(|workspace| {
                    agent_settings::AgentSettings::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    settings,
                    |s| s.admits(binding),
                    |_, s| s.apply(state, binding),
                );
                return;
            }
            Effect::PluginDetails(binding) => {
                let details = state.with_workspace(|workspace| {
                    plugin_details::PluginDetails::capture(
                        state,
                        workspace,
                        &self.expanded_plugin_tests,
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    details,
                    |d| d.admits(binding),
                    |live, d| {
                        d.apply(state, binding, &mut live.expanded_plugin_tests);
                        if matches!(
                            binding.action,
                            heiko_ui_client::plugin_details::Action::ToggleTest { .. }
                        ) {
                            live.input = None;
                        }
                    },
                );
                return;
            }
            Effect::PluginChats(binding) => {
                let chats =
                    state.with_workspace(plugin_chats::PluginChats::capture);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    chats,
                    |c| c.admits(binding),
                    |_, c| c.apply(state, binding),
                );
                return;
            }
            Effect::McpContributions(binding) => {
                let mcp = state.with_workspace(|workspace| {
                    let selected_run = workspace.selected_client_run();
                    mcp_contributions::McpContributions::capture(
                        state,
                        workspace,
                        &selected_run,
                    )
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    mcp,
                    |m| m.admits(binding),
                    |_, m| m.apply(state, binding),
                );
                return;
            }
            Effect::ToolOutput(binding) => {
                let output = tool_output::ToolOutput::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    output,
                    |o| o.admits(binding),
                    |_, o| o.apply(state, binding),
                );
                return;
            }
            Effect::ToolArtifacts(binding) => {
                let artifacts = state.with_workspace(|workspace| {
                    tool_artifacts::ToolArtifacts::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    artifacts,
                    |a| a.admits(binding),
                    |_, a| a.apply(state, binding),
                );
                return;
            }
            Effect::VcsCards(binding) => {
                let vcs = vcs_cards::VcsCards::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    vcs,
                    |v| v.admits(binding),
                    |_, v| v.apply(state, binding),
                );
                return;
            }
            Effect::VcsLanded(binding) => {
                let landed = state.with_workspace(|workspace| {
                    vcs_landed::VcsLanded::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    landed,
                    |v| v.admits(binding),
                    |_, v| v.apply(state, binding),
                );
                return;
            }
            Effect::CodemodeCard(binding) => {
                let card = codemode_card::CodemodeCard::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    card,
                    |c| c.admits(binding),
                    |_, c| c.apply(state, binding),
                );
                return;
            }
            Effect::CodemodeDecisions(binding) => {
                let decisions =
                    codemode_decisions::CodemodeDecisions::capture(state);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    decisions,
                    |d| d.admits(binding),
                    |_, d| d.apply(state, binding),
                );
                return;
            }
            Effect::ComposerMedia(_)
            | Effect::ComposerModel(_)
            | Effect::ComposerSlash(_)
            | Effect::ComposerContext(_) => {
                return;
            }
            Effect::ActiveWork(binding) => {
                let active = state.with_workspace(|workspace| {
                    active_work::ActiveWork::capture(state, workspace)
                });
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    active,
                    |a| a.admits(binding),
                    |_, a| a.apply(state, binding),
                );
                return;
            }
            Effect::History(binding) => {
                let resolved = history::resolve(state, binding);
                self.activate_slice(
                    &owner,
                    &event,
                    &effect,
                    resolved,
                    |_| true,
                    |live, (proj, run_id)| {
                        live.history_selected = Some((proj, run_id.clone()));
                        history::apply(state, run_id);
                    },
                );
                return;
            }
            Effect::Inspector(binding) => {
                let viewport = self
                    .input
                    .as_ref()
                    .map(|input| input.viewport)
                    .unwrap_or(state.window_size);
                let allows_inspector = !state.phone_preview
                    && crate::ShellLayout::from_width(viewport.0)
                        .allows_inspector();
                let drawer_open = self.overlays.contains(inspector::DRAWER);
                let selected_section = self
                    .inspector_selected
                    .as_ref()
                    .filter(|(run_id, _)| run_id.0.as_ref() == binding.run)
                    .map(|(_, section)| section.as_str());
                let inspector = inspector::Inspector::capture(
                    state,
                    allows_inspector,
                    drawer_open,
                    selected_section,
                );
                if let Some(inspector) = inspector
                    && inspector.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    inspector.apply(
                        state,
                        binding,
                        &mut self.inspector_selected,
                    );
                    self.viewport_changed = true;
                }
                return;
            }
            Effect::PluginDirectory(binding) => {
                let index = state.with_workspace(|workspace| {
                    plugin_directory::Index::capture(state, workspace)
                });
                if let Some(index) = index
                    && index
                        .view(
                            self.viewports
                                .get(&NodeKey(plugin_directory::KEY.into())),
                        )
                        .bind(binding.action.clone())
                        .as_ref()
                        == Some(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    index.apply(state, binding.clone());
                }
                return;
            }
            Effect::ProjectPicker(binding) => {
                let valid = self
                    .overlays
                    .top()
                    .is_some_and(|id| id.0 == project_picker::OVERLAY)
                    && state
                        .project_picker_view(self.installation)
                        .admits(binding);
                if valid && self.activate_direct(&owner, &event, &effect) {
                    match binding.action {
                        PickerAction::Cancel => self.close_top(state),
                        PickerAction::Submit => state
                            .apply_project_picker(self.installation, binding),
                    }
                }
                return;
            }
            Effect::PhoneNavigation(binding) => {
                if phone_layout(state)
                    && phone_navigation::capture(state)
                        .bind(binding.action)
                        .as_ref()
                        == Some(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    phone_navigation::apply(state, binding.action);
                }
                return;
            }
            Effect::Sidebar(binding) | Effect::PhoneList(binding) => {
                let compact = phone_layout(state);
                let (project, route) = state.with_workspace(|workspace| {
                    (
                        workspace.active_project_id(),
                        heiko_ui_client::route::Route::from(workspace.route()),
                    )
                });
                let project = project.as_ref().map(|project| project.as_str());
                let pages = state.client_page_entries();
                let index = if matches!(effect, Effect::PhoneList(_)) {
                    let Some(kind) = ListKind::for_route(&route)
                        .filter(|_| current.overlays.top().is_none())
                    else {
                        return;
                    };
                    sidebar::Index::phone_body(state, kind, project, &pages)
                } else {
                    let was_compact = self
                        .input
                        .as_ref()
                        .is_some_and(|input| input.phone_drawer.is_some());
                    if compact != was_compact
                        || (compact
                            && !current
                                .overlays
                                .top()
                                .is_some_and(|id| id.0 == DRAWER))
                    {
                        return;
                    }
                    sidebar::Index::capture(state, project, &pages, compact)
                };
                if let Some((target, toggle)) = index.resolve(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    target.apply(state, toggle);
                }
                return;
            }
            Effect::RepositoryAdd(binding) => {
                let entry = state.with_workspace(|workspace| {
                    repository_add::Entry::capture(
                        state,
                        workspace,
                        self.viewports
                            .get(&NodeKey(repository_add::PROGRESS.into())),
                    )
                });
                if let Some(entry) = entry
                    && entry.admits(binding)
                    && (tx.is_some()
                        || !matches!(
                            binding.action,
                            heiko_ui_client::repository_add::Action::ChooseFolder {}
                        ))
                    && self.activate_direct(&owner, &event, &effect)
                {
                    entry.apply(state, tx, binding.action.clone());
                }
                return;
            }
            Effect::RepositoryRows(binding) => {
                if let Some(target) = repository_rows::resolve(state, binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    repository_rows::apply(state, binding, target);
                }
                return;
            }
            Effect::InboxList(binding) => {
                let inbox = inbox_list::Page::capture(
                    state,
                    state.is_compact(),
                    |key| self.viewports.get(&NodeKey(key.to_owned())),
                );
                if let Some(inbox) = inbox
                    && inbox.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    inbox.apply(state, binding);
                }
                return;
            }
            Effect::InboxPreview(binding) => {
                let preview =
                    inbox_preview::Preview::capture(state, state.is_compact());
                if let Some(preview) = preview
                    && preview.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    preview.apply(state, binding);
                }
                return;
            }
            Effect::ModelsPage(binding) => {
                let active = state.with_workspace(|workspace| {
                    models_page::Index::capture(workspace, false)
                });
                if let Some(index) = active
                    && index.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    index.apply(state, binding);
                }
                return;
            }
            Effect::PairFlow(binding) => {
                if pair_flow::capture(state)
                    .is_some_and(|view| view.admits(binding))
                    && self.activate_direct(&owner, &event, &effect)
                {
                    pair_flow::apply(state, binding.action);
                }
                return;
            }
            Effect::SetupReady(binding) => {
                let model = state.active_model_choice();
                let active = state.with_workspace(|workspace| {
                    setup_ready::Snapshot::capture(state, workspace, &model)
                });
                if let Some(snapshot) = active
                    && snapshot.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    snapshot.apply(state, binding);
                }
                return;
            }
            Effect::SetupRepos(binding) => {
                let active = state.with_workspace(|workspace| {
                    setup_repos::Index::capture(state, workspace)
                });
                if let Some(index) = active
                    && index.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    index.apply(state, binding);
                }
                return;
            }
            Effect::Setup(binding) => {
                if let Some(setup) = setup::Snapshot::capture_current(state)
                    && setup.view.admits(binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    setup.apply(state, binding);
                    self.sync_account_trackers(state);
                }
                return;
            }
            Effect::AgentForm(binding) => {
                let valid = state
                    .agent_form_view(&owner.package)
                    .is_some_and(|view| view.admits(binding));
                if valid && self.activate_direct(&owner, &event, &effect) {
                    state.apply_agent_form(binding.clone());
                }
                return;
            }
            Effect::IssueForm(binding) => {
                let valid = state
                    .issue_form_view(&owner.package)
                    .is_some_and(|view| view.admits(binding));
                if valid && self.activate_direct(&owner, &event, &effect) {
                    state.apply_issue_form(binding.clone());
                }
                return;
            }
            Effect::SecretEntry(binding) => {
                if state.allows_secret_entry(*binding)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    state.apply_secret_entry(*binding);
                }
                return;
            }
            Effect::OpenOverlay(id) => {
                let opened_from = current
                    .frame
                    .overlays
                    .get(id)
                    .and_then(|overlay| {
                        overlay.anchors().find(|anchor| {
                            self.registry.handle(current.mount, anchor)
                                == Some(handle)
                                && current.overlays.can_open_from(
                                    &current.frame,
                                    id,
                                    anchor,
                                )
                        })
                    })
                    .cloned();
                if let Some(anchor) = opened_from
                    && self.activate_direct(&owner, &event, &effect)
                {
                    if id.0 == project_picker::OVERLAY {
                        state.begin_project_picker(self.installation);
                    }
                    let restore_field = state.client_editors.suspend_preedit();
                    let overlay = &self
                        .rendered
                        .as_ref()
                        .expect("rendered frame")
                        .frame
                        .overlays[id];
                    self.overlays.open(
                        id.clone(),
                        overlay,
                        anchor,
                        restore_field,
                    );
                    self.overlay_changed = true;
                }
                return;
            }
            Effect::DismissOverlay(id) => {
                if current.overlays.top() == Some(id)
                    && self.project_picker_can_close(state, id)
                    && self.activate_direct(&owner, &event, &effect)
                {
                    self.close_top(state);
                }
                return;
            }
            _ => {}
        }
        if self.input.as_ref().is_some_and(|input| {
            input.setup.is_some() || input.pair_flow.is_some()
        }) {
            return;
        }
        let pages = state
            .client_page_entries()
            .into_iter()
            .map(|entry| (entry.address.package, entry.address.page))
            .collect::<KnownPages>();
        let _ = state.activate_navigation(
            &mut self.dispatcher,
            &self.registry,
            &current.owner,
            &event,
            &pages,
            |_| unreachable!("root navigation uses direct bindings"),
        );
        self.sync_account_trackers(state);
    }

    fn sync_account_trackers(&self, state: &mut RuneShellState) {
        {
            let mut tracker = self
                .openrouter_signin
                .lock()
                .expect("openrouter signin tracker");
            let index = openrouter_account::Index::capture(state, &tracker);
            tracker.sync(state, index.as_ref());
        }
        {
            let mut tracker =
                self.google_signin.lock().expect("google signin tracker");
            let index = google_account::Index::capture(state, &tracker);
            tracker.sync(state, index.as_ref());
        }
        {
            let mut tracker =
                self.chatgpt_signin.lock().expect("chatgpt signin tracker");
            let index = chatgpt_account::Index::capture(state, &tracker);
            tracker.sync(state, index.as_ref());
        }
        self.decide_key_entry
            .lock()
            .expect("decide key entry state")
            .reconcile(state);
        self.agent_keys_entry
            .lock()
            .expect("agent keys entry state")
            .reconcile(state);
    }

    fn activation_allowed(&self, state: &RuneShellState) -> bool {
        self.activation_context(state) && !super::shortcuts::has_overlay(state)
    }

    fn activation_context(&self, state: &RuneShellState) -> bool {
        !self.overlay_changed
            && matches!(&state.window_root, ActiveRoot::Installed { installation, .. } if *installation == self.installation)
            && state
                .window_root
                .release_owner()
                .is_none_or(|owner| owner.peer == state.client_scope)
            && state.client_consent.offer.is_none()
            && !state.secret_entry_active()
            && !super::uses_native_route(state)
            && self.input.as_ref().is_some_and(|input| {
                state.with_workspace(|workspace| {
                    heiko_ui_client::route::Route::from(workspace.route())
                        == input.navigation.route
                        && workspace
                            .active_project_id()
                            .as_ref()
                            .map(|id| id.as_str())
                            == input.navigation.project.as_deref()
                })
            })
    }

    fn dismiss(
        &mut self,
        state: &mut RuneShellState,
        mount: MountId,
        id: &NodeKey,
    ) -> bool {
        if !self.activation_allowed(state)
            || self
                .rendered
                .as_ref()
                .is_none_or(|current| current.mount != mount)
            || self.overlays.top() != Some(id)
            || !self.project_picker_can_close(state, id)
        {
            return false;
        }
        self.close_top(state);
        true
    }

    fn project_picker_can_close(
        &self,
        state: &RuneShellState,
        id: &NodeKey,
    ) -> bool {
        id.0 != project_picker::OVERLAY
            || state.project_picker_view(self.installation).phase
                != PickerPhase::Saving
    }

    fn close_top(&mut self, state: &mut RuneShellState) {
        if self
            .overlays
            .top()
            .is_some_and(|id| id.0 == project_picker::OVERLAY)
        {
            state.close_project_picker();
        }
        if let Some(field) = self.overlays.pop() {
            state.client_editors.focus_suspended_editor(field);
        }
        self.overlay_changed = true;
    }
}

fn draw_text_field(
    state: &RuneShellState,
    live: &Arc<Mutex<Live>>,
    field: Control,
    label: &str,
    agent_form: bool,
) -> El {
    use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};

    let theme = Theme::heiko();
    let edit = state.client_editors.view(&field);
    let key = field.key();
    let edit_control = field.clone();
    let resumed = field.clone();
    let edit_live = Arc::downgrade(live);
    let change_live = edit_live.clone();
    let restore_live = edit_live.clone();
    let layout_live = edit_live.clone();
    let mut input = text_input(&edit, text_style(Type::BODY))
        .key(key)
        .label(label)
        .color(theme.text)
        .w_full()
        .min_w(0.)
        .min_h(sp(8.))
        .on_edit(edit_access(move |state: &mut RuneShellState| {
            edit_field(state, &edit_live, &edit_control)
        }))
        .on_focus_change(move |state: &mut RuneShellState, focused, _| {
            if focused
                && authorized_field(&restore_live, state, &resumed).is_some()
            {
                state.client_editors.restore_preedit(&resumed);
            }
        })
        .on_layout_tx({
            let field = field.clone();
            move |state: &mut RuneShellState, _, tx| {
                if state.client_editors.wants_shared_focus(&field)
                    && authorized_field(&layout_live, state, &field).is_some()
                {
                    state.client_editors.restore_shared_focus(&field);
                    tx.focus_when_shown(field.key(), true);
                    tx.live_only();
                }
            }
        })
        .on_input_change({
            let field = field.clone();
            move |state: &mut RuneShellState, _| {
                commit_field(state, &change_live, &field);
            }
        });
    if field.multiline {
        input = input.return_inserts_newline(true);
    } else {
        input = input.single_line();
    }
    if agent_form {
        let submit_live = Arc::downgrade(live);
        input = input
            .px(sp(3.))
            .py(sp(2.))
            .radius(radius::CONTROL)
            .fill(theme.card)
            .border(
                size::LINE,
                if edit.focused {
                    theme.text_soft
                } else {
                    theme.border
                },
            )
            .on_submit(move |state: &mut RuneShellState, tx| {
                if !tx.key_repeat()
                    && authorized_field(&submit_live, state, &field).is_some()
                    && let Some(live) = submit_live.upgrade()
                {
                    live.lock()
                        .expect("client root")
                        .submit_agent_editor(state);
                }
            });
    }
    input
}

fn edit_field<'a>(
    state: &'a mut RuneShellState,
    live: &std::sync::Weak<Mutex<Live>>,
    field: &Control,
) -> &'a mut rune::TextEdit {
    if authorized_field(live, state, field).is_some() {
        state.client_editors.edit(field)
    } else {
        state.client_editors.ignore()
    }
}

fn commit_field(
    state: &mut RuneShellState,
    live: &std::sync::Weak<Mutex<Live>>,
    field: &Control,
) {
    if let Some(context) = authorized_field(live, state, field)
        && let Some(change) = state.client_editors.commit(field)
    {
        context.publish(state, field, change);
    }
}

fn authorized_field(
    live: &std::sync::Weak<Mutex<Live>>,
    state: &RuneShellState,
    field: &Control,
) -> Option<Context> {
    let context = state.active_client_text_fields()?;
    live.upgrade()?
        .lock()
        .expect("client text field")
        .fields
        .authorized(field, Some(context))
        .then(|| context.clone())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_agent::tool::RunId;
    use heiko_ui_client::{
        ApiVersion,
        ClientContribution,
        ContributionId,
        PackageId,
    };
    use heiko_ui_state::{
        catalog::{Catalog, Project},
        route::Route,
        update::HostUpdate,
        view::RunView,
        workspace::WorkspaceEvent,
    };
    use rune::{ElementInfo, Ime, Key, KeyEvent, Mods};

    use super::*;
    use crate::{
        RuneScreenRunner,
        ShellAction,
        shell::root::{Catalog as Roots, Choice, Error},
    };

    #[test]
    fn client_agent_form_enter_requires_one_exposed_current_start() {
        let view = agent_form::View {
            instance: "current-form".into(),
            revision: "2".into(),
            phase: agent_form::Phase::Editing,
            connected: true,
            name: "release-check".into(),
            purpose: "Check the release".into(),
            candidate_name: "release-check".into(),
            name_taken: false,
            models: vec!["model".into()],
            model: "model".into(),
            model_unavailable: false,
            servers: Vec::new(),
            selected_servers: BTreeSet::new(),
            daily_cap: "1000000".into(),
            window_secs: "30".into(),
        };
        let active = view.bind(agent_form::Action::Start {}).unwrap();
        let cancel = view.bind(agent_form::Action::Cancel {}).unwrap();
        let stale = agent_form::Binding {
            revision: "1".into(),
            ..active.clone()
        };
        let detached = agent_form::Binding {
            instance: "previous-form".into(),
            ..active.clone()
        };
        let key = |name: &str| LocalControl {
            entity: None,
            key: NodeKey(name.into()),
        };

        for (first, second) in [
            ("aaa-primary", "zzz-primary"),
            ("zzz-primary", "aaa-primary"),
        ] {
            let candidates = [key(first), key(second)];
            for count in 0..=2 {
                for show_cancel in [false, true] {
                    let mut targets = BTreeMap::from([
                        (
                            key("new-agent-start"),
                            Effect::AgentForm(cancel.clone()),
                        ),
                        (
                            key("stale-revision"),
                            Effect::AgentForm(stale.clone()),
                        ),
                        (
                            key("detached-form"),
                            Effect::AgentForm(detached.clone()),
                        ),
                        (
                            key("covered-by-overlay"),
                            Effect::AgentForm(active.clone()),
                        ),
                    ]);
                    let mut exposed = BTreeSet::from([
                        key("stale-revision"),
                        key("detached-form"),
                        key("unbound"),
                    ]);
                    if show_cancel {
                        exposed.insert(key("new-agent-start"));
                    }
                    for control in &candidates[..count] {
                        targets.insert(
                            control.clone(),
                            Effect::AgentForm(active.clone()),
                        );
                        exposed.insert(control.clone());
                    }
                    let expected = (count == 1).then_some(&candidates[0]);
                    assert_eq!(
                        unique_agent_start(&targets, &exposed, &view),
                        expected
                    );
                }
            }
        }
    }

    fn choice(package: &str) -> Choice {
        Choice::Installed(identity(package))
    }

    fn identity(package: &str) -> ClientContribution {
        ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(package),
            contribution: ContributionId::new("window"),
        }
    }

    fn package(roots: &mut Roots, name: &str, api: u32, order: &str) {
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(view, nav, body)
    assert(view.viewport.width >= 390 and view.viewport.height > 0)
    local controls = {{ ui.button("Layout back", nav.back()) }}
    for _, project in ipairs(view.navigation.projects) do
        table.insert(controls, ui.button(project.name, nav.project(project.id)))
    end
    for _, run in ipairs(view.navigation.runs) do
        table.insert(controls, ui.button(run.title, nav.run(run.id)))
    end
    local bar = ui.row(controls)
    return ui.stack({{{order}}})
end }}
"#
        );
        roots
            .register_luau(
                identity(name),
                api,
                BTreeMap::from([("client".to_owned(), source)]),
                "client".to_owned(),
            )
            .unwrap();
    }

    fn workspace(width: f32) -> RuneShellState {
        let mut state = RuneShellState::new_workspace(width);
        state.apply_host_update(
            &HostUpdate::Catalog(Box::new(Catalog {
                projects: vec![
                    Project::new("work", "Work layout", []),
                    Project::new("home", "Home layout", []),
                ],
                ..Default::default()
            })),
            0,
        );
        for (id, title, project) in [
            ("run-a", "Open alpha", "work"),
            ("run-b", "Open beta", "home"),
        ] {
            state.apply_host_update(
                &HostUpdate::Run(Box::new(
                    RunView::new(RunId(id.into()), title, "coder", "model")
                        .in_project(project, project),
                )),
                0,
            );
        }
        state.select_workspace_project(&"work".into());
        state.navigate_workspace(Route::inbox());
        state.take_workspace_events();
        state
    }

    fn button(runner: &RuneScreenRunner, label: &str) -> ElementInfo {
        let mut controls = runner.elements().into_iter().filter(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some(label)
                && element
                    .key
                    .as_ref()
                    .is_some_and(|key| key.starts_with("client-"))
        });
        let control = controls
            .next()
            .unwrap_or_else(|| panic!("missing {label:?}"));
        assert!(controls.next().is_none(), "duplicate button {label:?}");
        control
    }

    fn click(runner: &mut RuneScreenRunner, label: &str) {
        let [x, y, w, h] = button(runner, label).rect;
        assert!(
            x >= 0.0 && y >= 0.0 && w > 0.0 && h > 0.0,
            "{label}: {:?}",
            [x, y, w, h]
        );
        assert!(
            x + w / 2.0 < runner.viewport().0
                && y + h / 2.0 < runner.viewport().1
        );
        runner.click_xy(x + w / 2.0, y + h / 2.0);
    }

    fn route(state: &RuneShellState) -> Route {
        state.with_workspace(|workspace| workspace.route().clone())
    }

    #[test]
    fn client_search_keeps_focus_and_rejects_a_removed_selection_or_composition()
     {
        let mut roots = Roots::default();
        roots
            .register_luau(
                identity("search-layout"),
                1,
                BTreeMap::from([
                    (
                        "client".into(),
                        r#"
local ui = require("heiko").ui
local palette = require("search-palette")
return ui.root { id = "window", render = function(view, nav)
    local opener = ui.stack({ui.button("Open palette", nav.phone("search"), "opener")})
    if view.search then
        return ui.window(opener, {}, palette.render(view.search, nav))
    end
    return opener
end }
"#
                        .into(),
                    ),
                    (
                        "search-palette".into(),
                        include_str!(
                            "../../../../client/default/src/search-palette.luau"
                        )
                        .into(),
                    ),
                ]),
                "client".into(),
            )
            .unwrap();
        let mut state = workspace(390.0);
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(
                    RunId("run-alternate".into()),
                    "Open alternate",
                    "coder",
                    "model",
                )
                .in_project("work", "work"),
            )),
            0,
        );
        let mut runner = RuneScreenRunner::with_root(
            state,
            (390.0, 844.0),
            &roots,
            &choice("search-layout"),
        )
        .unwrap();
        let press = |runner: &mut RuneScreenRunner, key| {
            runner.send_key(KeyEvent {
                key,
                mods: Mods::default(),
            });
        };
        let focused = |runner: &RuneScreenRunner| {
            runner
                .elements()
                .into_iter()
                .find(|node| node.focused && !node.exiting)
                .and_then(|node| node.key)
        };
        let opener = button(&runner, "Open palette").key.unwrap();
        click(&mut runner, "Open palette");
        assert_eq!(focused(&runner).as_deref(), Some("search-input"));
        press(&mut runner, Key::Escape);
        assert_eq!(focused(&runner).as_ref(), Some(&opener));

        click(&mut runner, "Open palette");
        press(&mut runner, Key::Text("Open".into()));
        press(&mut runner, Key::Down);
        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected the search layout")
        };
        let live = Arc::clone(live);
        {
            let root = live.lock().unwrap();
            let rendered = root.rendered.as_ref().unwrap();
            assert_eq!(rendered.owner.package, PackageId::new("search-layout"));
            assert_eq!(
                rendered.owner.contribution,
                ContributionId::new("window")
            );
            let id = rendered
                .frame
                .search
                .as_ref()
                .unwrap()
                .selected
                .as_ref()
                .unwrap();
            assert_eq!(
                root.input
                    .as_ref()
                    .unwrap()
                    .search
                    .as_ref()
                    .unwrap()
                    .view
                    .rows
                    .iter()
                    .find(|row| row.id == *id)
                    .unwrap()
                    .label,
                "Open beta"
            );
            assert!(root.search_control(id).is_some());
        }

        runner.state_mut().runs.retain(|run| run.id != "run-b");
        runner.state_mut().take_events();
        runner.state_mut().take_workspace_events();
        press(&mut runner, Key::Enter);
        press(&mut runner, Key::Enter);
        assert_eq!(route(runner.state()), Route::inbox());
        assert!(runner.state().overlay.is_search());
        assert!(runner.state_mut().take_events().is_empty());
        assert!(runner.state_mut().take_workspace_events().is_empty());

        press(&mut runner, Key::Escape);
        click(&mut runner, "Open palette");
        press(&mut runner, Key::Text("Open alternate".into()));
        runner.ime(Ime::Preedit("続".into(), Some((3, 3)), Vec::new()));
        press(&mut runner, Key::Enter);
        assert_eq!(route(runner.state()), Route::inbox());
        assert!(runner.state().overlay.is_search());
        runner.ime(Ime::Commit(" ".into()));
        press(&mut runner, Key::Enter);
        assert_eq!(
            route(runner.state()),
            Route::Run(RunId("run-alternate".into()))
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert_eq!(runner.state_mut().take_events().iter().filter(|event| matches!(
            event, crate::ShellEvent::Navigated { to: crate::ShellRoute::Run(id), .. } if id == "run-alternate"
        )).count(), 1);
    }

    fn events(
        runner: &mut RuneScreenRunner,
        state: &mut RuneShellState,
    ) -> Vec<WorkspaceEvent> {
        assert_eq!(route(runner.state()), route(state));
        let actual = runner.state_mut().take_workspace_events();
        assert_eq!(actual, state.take_workspace_events());
        actual
    }

    #[test]
    fn client_activation_lifetime_repeats_native_clicks_on_one_root_mount() {
        for width in [390.0, 1440.0] {
            let mut roots = Roots::default();
            package(&mut roots, "activation-lifetime", 1, "bar");
            let mut runner = RuneScreenRunner::with_root(
                workspace(width),
                (width, 900.0),
                &roots,
                &choice("activation-lifetime"),
            )
            .unwrap();
            let ActiveRoot::Installed {
                client: Some(live), ..
            } = &runner.state().window_root
            else {
                panic!("expected the installed Luau root");
            };
            let live = Arc::clone(live);
            let mount =
                || live.lock().unwrap().rendered.as_ref().unwrap().mount;
            let original = mount();
            for _ in 0..128 {
                click(&mut runner, "Open alpha");
                assert_eq!(
                    route(runner.state()),
                    Route::Run(RunId("run-a".into()))
                );
                click(&mut runner, "Layout back");
                assert_eq!(route(runner.state()), Route::inbox());
                assert_eq!(mount(), original);
                runner.state_mut().take_workspace_events();
            }
            click(&mut runner, "Home layout");
            click(&mut runner, "Open beta");
            assert_eq!(
                route(runner.state()),
                Route::Run(RunId("run-b".into()))
            );
            assert_ne!(mount(), original);
        }
    }

    #[test]
    fn client_workspace_snapshot_renders_the_owned_header_in_a_real_root() {
        let mut state = workspace(760.0);
        let run = RunId("run-a".into());
        state.update_workspace(|workspace| {
            let active = workspace
                .synced
                .runs
                .iter_mut()
                .find(|item| item.id == run)
                .unwrap();
            active.items.push(heiko_ui_state::view::Item::Text(
                "PRIVATE TRANSCRIPT".into(),
            ));
            ((), Vec::new())
        });
        state.navigate_workspace(Route::Run(run));
        let mut roots = Roots::default();
        let id = identity("header");
        roots
            .register_luau(
                id,
                1,
                [(
                    "client".into(),
                    r#"
local h = require("heiko")
return h.ui.root { id = "window", render = function(view)
    assert(view.workspace == nil and view.registry == nil)
    local read = view.run_header
    if read == nil then return h.ui.text("No selected run") end
    if read.state == "unavailable" then return h.ui.text("Run unavailable") end
    local header = read.header
    assert(header.items == nil and header.transcript == nil)
    return h.ui.text(read.state .. ":" .. header.project .. ":" .. header.title)
end }
"#
                    .into(),
                )]
                .into(),
                "client".into(),
            )
            .unwrap();
        let mut runner = RuneScreenRunner::new(state, (760.0, 844.0));
        runner.choose_root(&roots, &choice("header")).unwrap();
        let shown = |runner: &RuneScreenRunner, expected: &str| {
            let elements = runner.elements();
            assert!(
                elements
                    .iter()
                    .any(|element| element.text.as_deref() == Some(expected)),
                "{elements:?}"
            );
            assert!(
                !elements.iter().any(|element| element.text.as_deref()
                    == Some("PRIVATE TRANSCRIPT"))
            );
        };
        shown(&runner, "ready:work:Open alpha");
        runner.state_mut().use_remote_legacy_pages();
        runner.state_mut().set_legacy_page_connection(false);
        runner.invalidate();
        runner.settle();
        shown(&runner, "stale:work:Open alpha");
        assert!(runner.state_mut().take_workspace_events().is_empty());
        runner.state_mut().navigate_workspace(Route::inbox());
        runner.invalidate();
        runner.settle();
        shown(&runner, "No selected run");
    }

    #[test]
    fn navigation_header_work_one_button_root_reuses_the_workspace_view() {
        use heiko_ui_state::view::Item;

        let mut state = workspace(390.0);
        state.update_workspace(|workspace| {
            for n in 0..1024 {
                let mut run = RunView::new(
                    RunId(format!("extra-{n:05}").into()),
                    format!("Work {n}"),
                    "coder",
                    "model",
                )
                .started("2026-12-01")
                .in_project("work", "work");
                if n == 0 {
                    run.items
                        .push(Item::Text("PRIVATE TRANSCRIPT".repeat(200)));
                }
                workspace.synced.runs.push(run);
            }
            ((), Vec::new())
        });
        let mut roots = Roots::default();
        roots
            .register_luau(
                identity("navigation-work"),
                1,
                BTreeMap::from([(
                    "client".into(),
                    r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    local first = assert(window.navigation.runs[1])
    assert(#window.navigation.runs == 50 and first.items == nil)
    return ui.stack({ ui.button("One control", nav.run(first.id), "one") })
end }
"#
                    .to_owned(),
                )]),
                "client".into(),
            )
            .unwrap();
        let mut runner = RuneScreenRunner::with_root(
            state,
            (390.0, 844.0),
            &roots,
            &choice("navigation-work"),
        )
        .unwrap();
        let shown = |runner: &RuneScreenRunner| {
            let elements = runner.elements();
            assert!(
                elements.iter().any(|element| !element.exiting
                    && element.role == "button"
                    && element.label.as_deref() == Some("One control")),
                "elements: {:?}",
                elements
                    .iter()
                    .filter_map(|e| e.text.as_deref().or(e.label.as_deref()))
                    .collect::<Vec<_>>()
            );
        };
        shown(&runner);
        let initial = runner
            .state()
            .with_workspace(|workspace| workspace.navigation_work());
        assert_eq!(initial.builds, 1);
        assert_eq!(initial.source_visits, 1026);
        assert_eq!(initial.headers, 1025);
        assert!(initial.canonical_bytes > 50_000);
        for width in [420.0, 720.0, 1100.0, 1440.0] {
            runner.resize(width, 844.0);
            shown(&runner);
        }
        let rendered = runner
            .state()
            .with_workspace(|workspace| workspace.navigation_work());
        assert!(rendered.rows > initial.rows);
        assert_eq!(
            rendered,
            heiko_ui_state::client_navigation::NavigationWork {
                rows: rendered.rows,
                ..initial
            }
        );
    }

    #[test]
    fn client_first_root_real_navigation_at_every_breakpoint() {
        let mut roots = Roots::default();
        package(&mut roots, "above", 1, "bar, body");
        package(&mut roots, "below", 1, "body, bar");
        for width in [390.0, 719.0, 720.0, 960.0, 1099.0, 1100.0, 1440.0] {
            let mut results = Vec::new();
            for (first, second) in [("above", "below"), ("below", "above")] {
                let viewport = (width, 900.0);
                let mut native = workspace(width);
                let mut runner = RuneScreenRunner::with_root(
                    workspace(width),
                    viewport,
                    &roots,
                    &choice(first),
                )
                .unwrap();
                assert_eq!(runner.root(), choice(first));
                let position = button(&runner, "Layout back").rect[1];
                click(&mut runner, "Open alpha");
                native.navigate_workspace(Route::Run(RunId("run-a".into())));
                let open_first = events(&mut runner, &mut native).len();
                click(&mut runner, "Layout back");
                native.apply(ShellAction::GoBack);
                let back = events(&mut runner, &mut native).len();
                click(&mut runner, "Home layout");
                native.apply(ShellAction::SelectProject("home".to_owned()));
                assert_eq!(
                    runner.state().with_workspace(
                        |workspace| workspace.active_project_id()
                    ),
                    Some("home".into())
                );
                let project = events(&mut runner, &mut native).len();
                runner.choose_root(&roots, &choice(second)).unwrap();
                assert_eq!(runner.root(), choice(second));
                assert!(events(&mut runner, &mut native).is_empty());
                let new_position = button(&runner, "Layout back").rect[1];
                assert!(
                    (new_position - position).abs() > 100.0,
                    "{width} {first} {position} {new_position}"
                );
                click(&mut runner, "Open beta");
                native.navigate_workspace(Route::Run(RunId("run-b".into())));
                let open_second = events(&mut runner, &mut native).len();
                results.push((open_first, back, project, open_second));
            }
            assert_eq!(results[0], results[1]);
        }
    }

    #[test]
    fn client_first_root_rejects_invalid_candidates_and_keeps_native_edit_focus()
     {
        let mut roots = Roots::default();
        package(&mut roots, "above", 1, "bar, body");
        package(&mut roots, "below", 1, "body, bar");
        package(&mut roots, "wrong-api", 2, "bar, body");
        package(&mut roots, "duplicate", 1, "bar, body, body");
        let viewport = (1440.0, 900.0);
        let mut runner = RuneScreenRunner::with_root(
            workspace(viewport.0),
            viewport,
            &roots,
            &choice("above"),
        )
        .unwrap();
        assert_eq!(
            RuneScreenRunner::new(workspace(viewport.0), viewport).root(),
            Choice::Bundled
        );
        for (name, expected) in [
            ("wrong-api", "unsupported client API"),
            ("duplicate", "evaluation or validation failed"),
        ] {
            let error = runner.choose_root(&roots, &choice(name)).unwrap_err();
            assert!(
                matches!(error, Error::Invalid { message, .. } if message.contains(expected)),
                "{name}"
            );
            assert_eq!(runner.root(), choice("above"));
        }
        click(&mut runner, "Open alpha");
        runner.click("composer-input").unwrap();
        runner.send_key(KeyEvent {
            key: Key::Text("ab".to_owned()),
            mods: Mods::default(),
        });
        runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        assert!(runner.state().composer.is_composing());
        assert_eq!(runner.state().composer_text(), "ab");
        let position = button(&runner, "Layout back").rect[1];
        runner.state_mut().take_workspace_events();
        runner.choose_root(&roots, &choice("below")).unwrap();
        assert_ne!(position, button(&runner, "Layout back").rect[1]);
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(runner.elements().iter().any(|element| {
            element.key.as_deref() == Some("composer-input") && element.focused
        }));
        runner.ime(Ime::Commit("日本".into()));
        assert_eq!(runner.state().composer_text(), "ab日本");
        assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
    }

    #[test]
    fn client_release_activate_expires_an_already_captured_click() {
        use heiko_ui_client_luau::Program;

        let mut state = workspace(390.0);
        let id = identity("downloaded");
        let program = Program::v1(
            id.package.clone(),
            BTreeMap::from([(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, nav)
    return ui.button("Open alpha", nav.run("run-a"))
end }
"#
                .to_owned(),
            )]),
        );
        let mut old =
            Live::new(Root::load(program, "client".into()).unwrap(), 9001);
        old.refresh(
            &state,
            Input::capture(&state, (390.0, 844.0), None, &id.package, None).0,
        )
        .unwrap();
        let rendered = old.rendered.as_ref().unwrap();
        assert_eq!(rendered.frame.bindings.len(), 1);
        let key = rendered.frame.bindings.values().next().unwrap();
        let captured = old.registry.handle(rendered.mount, key).unwrap();
        state.window_root = ActiveRoot::Installed {
            id,
            digest: None,
            release: None,
            render: Arc::new(|_, _| rune::text("Previous root")),
            client: None,
            installation: old.installation,
        };
        old.press(&mut state, captured);
        assert_eq!(route(&state), Route::Run(RunId("run-a".into())));
        state.navigate_workspace(Route::inbox());
        state.take_workspace_events();

        let mut next = Roots::default();
        package(&mut next, "next", 1, "bar, body");
        state.choose_root(&next, &choice("next")).unwrap();
        old.press(&mut state, captured);
        assert_eq!(route(&state), Route::inbox());
        assert!(state.take_workspace_events().is_empty());
    }

    #[test]
    fn client_ui_failure_boundary_retires_live_root_handles_and_keeps_native_recovery()
     {
        let mut roots = Roots::default();
        let live_source = r#"
local ui = require("heiko").ui
local attempts = 0
return ui.root { id = "window", render = function(window, nav, body)
    local width = window.viewport.width
    if width == 580 then
        attempts += 1
        return ui.stack({body, body})
    elseif width == 610 then
        attempts += 1
        return require("throwing")
    elseif width == 630 then
        attempts += 1
        while true do end
    end
    return ui.stack({ui.text(tostring(attempts)), ui.button("Open alpha", nav.run("run-a"))})
end }
"#;
        let modules = BTreeMap::from([
            ("client".into(), live_source.into()),
            (
                "throwing".into(),
                "error('hidden customer content 9456')".into(),
            ),
        ]);
        roots
            .register_luau(
                identity("live-failure"),
                1,
                modules,
                "client".into(),
            )
            .unwrap();
        roots
            .register_luau(
                identity("bad-candidate"),
                1,
                [(
                    "candidate".into(),
                    "error('hidden customer content 9456')".into(),
                )]
                .into(),
                "candidate".into(),
            )
            .unwrap();

        let mut runner = RuneScreenRunner::with_root(
            workspace(760.0),
            (760.0, 844.0),
            &roots,
            &choice("live-failure"),
        )
        .unwrap();
        let old = runner
            .choose_root(&roots, &choice("bad-candidate"))
            .unwrap_err();
        assert!(matches!(old, Error::Invalid { ref message, .. }
            if message.contains("src/candidate.luau") && message.contains("(Load)")
                && !message.contains("hidden customer content")));
        assert_eq!(runner.root(), choice("live-failure"));
        assert_eq!(button(&runner, "Open alpha").role, "button");

        let ActiveRoot::Installed {
            client: Some(live), ..
        } = &runner.state().window_root
        else {
            panic!("expected a live root");
        };
        let live = Arc::clone(live);
        let captured = {
            let live = live.lock().unwrap();
            let frame = live.rendered.as_ref().unwrap();
            let key = frame.frame.bindings.values().next().unwrap();
            live.registry.handle(frame.mount, key).unwrap()
        };

        for (width, location, expected) in [
            (580.0, "src/client.luau", "validation failed"),
            (610.0, "src/throwing.luau", "evaluation"),
            (630.0, "src/client.luau", "limit exceeded"),
        ] {
            runner.resize(width, 844.0);
            assert_eq!(runner.root(), choice("live-failure"));
            for _ in 0..3 {
                runner.invalidate();
                runner.settle();
                let elements = runner
                    .elements()
                    .into_iter()
                    .filter(|el| !el.exiting)
                    .collect::<Vec<_>>();
                let lines = elements
                    .iter()
                    .filter_map(|el| el.text.as_deref())
                    .collect::<Vec<_>>();
                assert_eq!(
                    lines
                        .iter()
                        .filter(|line| line.contains(location)
                            && line.contains(expected)
                            && line.contains("(View)")
                            && line.contains("live-failure"))
                        .count(),
                    1,
                    "{lines:?}"
                );
                assert!(
                    !lines
                        .iter()
                        .any(|line| line.contains("hidden customer content"))
                );
                assert!(
                    elements
                        .iter()
                        .all(|el| el.label.as_deref() != Some("Open alpha"))
                );
            }
            live.lock().unwrap().press(runner.state_mut(), captured);
            assert_eq!(route(runner.state()), Route::inbox());
            assert!(runner.state_mut().take_workspace_events().is_empty());
        }

        runner.click("client-root-retry").unwrap();
        runner.resize(760.0, 844.0);
        assert!(
            runner
                .elements()
                .iter()
                .any(|el| el.text.as_deref() == Some("4"))
        );
        click(&mut runner, "Open alpha");
        assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
        runner.resize(580.0, 844.0);
        runner.click("client-root-recover").unwrap();
        assert_eq!(runner.root(), Choice::Bundled);
        assert_eq!(route(runner.state()), Route::Run(RunId("run-a".into())));
    }

    fn editor_runner() -> (RuneScreenRunner, Arc<Mutex<Live>>) {
        let id = identity("native-field");
        let program = heiko_ui_client_luau::Program::v1(
            id.package.clone(),
            [(
                "client".to_owned(),
                r#"
local ui = require("heiko").ui
return ui.root {id = "window", render = function(window)
    if not window.text_fields or window.viewport.width < 450 then
        return ui.text("No editing form")
    end
    assert(#window.text_fields == 1 and window.text_fields[1] == "title")
    local input = ui.input("title-editor", "Issue title", "title")
    local marker = ui.text("Place indicator")
    if window.viewport.width >= 1000 then
        return ui.stack({marker, input})
    end
    return ui.row({input, marker})
end}
"#
                .to_owned(),
            )]
            .into(),
        );
        let root = Root::load(program, "client".to_owned()).unwrap();
        let live = Arc::new(Mutex::new(Live::new(root, 9190)));
        let mut state = workspace(1440.);
        state.window_root = ActiveRoot::Installed {
            id,
            digest: None,
            release: None,
            render: Live::renderer(Arc::clone(&live)),
            client: None,
            installation: 9190,
        };
        (RuneScreenRunner::new(state, (1440., 900.)), live)
    }

    type FieldChanges = Arc<Mutex<Vec<crate::ClientTextFieldChange>>>;

    fn grant_editor(
        runner: &mut RuneScreenRunner,
        entity: &str,
        revision: u64,
        initial: &str,
        changes: &FieldChanges,
    ) {
        use heiko_ui_state::client_fields::{Grant, Placement, Scope};

        let state = runner.state_mut();
        let owner = state.client_text_field_owner().unwrap();
        let grant = Grant::new(
            owner,
            Scope {
                host: "desktop".to_owned(),
                workflow: "issues/edit".to_owned(),
                project: "work".to_owned(),
                entity: heiko_ui_client::RecordId::new(entity),
                schema: "issue/v1".to_owned(),
                edit_session: None,
            },
            std::num::NonZeroU64::new(revision).unwrap(),
            [("title".to_owned(), Placement::Window)].into(),
        )
        .unwrap();
        let changes = Arc::clone(changes);
        state
            .bind_client_text_fields(
                grant,
                [("title".to_owned(), initial.to_owned())].into(),
                move |change| {
                    changes.lock().unwrap().push(change);
                },
            )
            .unwrap();
        runner.invalidate();
        runner.settle();
    }

    fn field(live: &Mutex<Live>) -> Control {
        live.lock()
            .unwrap()
            .fields
            .control(&heiko_ui_client::plan::NodeKey("title-editor".to_owned()))
            .unwrap()
            .clone()
    }

    fn textbox(runner: &RuneScreenRunner, field: &Control) -> ElementInfo {
        runner
            .elements()
            .into_iter()
            .find(|el| !el.exiting && el.key.as_deref() == Some(&field.key()))
            .expect("the native textbox is mounted")
    }

    #[test]
    fn client_native_field_retains_ime_selection_and_focus_across_luau_layouts()
    {
        use rune::accesskit::{Action, ActionData};

        let (mut runner, live) = editor_runner();
        let changes = FieldChanges::default();
        grant_editor(&mut runner, "issue-a", 1, "abcDEF", &changes);
        let control = field(&live);
        let element = textbox(&runner, &control);
        assert_eq!(element.role, "textbox");
        assert_eq!(element.label.as_deref(), Some("Issue title"));
        assert!(element.rect[2] > 0. && element.rect[3] > 0.);
        runner.send_key(KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        });
        assert!(textbox(&runner, &control).focused, "keyboard entry");
        runner.send_key(KeyEvent {
            key: Key::End,
            mods: Mods::default(),
        });
        for _ in 0..3 {
            runner.send_key(KeyEvent {
                key: Key::Left,
                mods: Mods {
                    shift: true,
                    ..Default::default()
                },
            });
        }
        let selection = runner.state().client_editors.native(&control).unwrap();
        assert_eq!((selection.anchor, selection.focus), (6, 3));
        runner.ime(Ime::Preedit("にほ".into(), Some((6, 6)), Vec::new()));
        for width in [840., 500., 1440., 840.] {
            runner.resize(width, 900.);
            let current = field(&live);
            assert_eq!(current.handle, control.handle);
            let visible = textbox(&runner, &control);
            assert!(visible.focused, "focus lost at width {width}");
            assert!(
                visible
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains("にほ")),
                "the composing text was not drawn at width {width}: {:?}",
                visible.text,
            );
            let edit = runner.state().client_editors.native(&current).unwrap();
            assert_eq!(edit.text, "abcDEF");
            assert_eq!((edit.anchor, edit.focus), (6, 3));
            assert_eq!(edit.preedit(), Some(("にほ", Some((6, 6)))));
            assert!(
                changes.lock().unwrap().is_empty(),
                "preedit escaped native state"
            );
        }
        runner.ime(Ime::Commit("日本".into()));
        let committed = runner.state().client_editors.native(&control).unwrap();
        assert_eq!(committed.text, "abc日本");
        assert_eq!((committed.anchor, committed.focus), (9, 9));
        assert_eq!(committed.preedit(), None);
        assert_eq!(
            changes
                .lock()
                .unwrap()
                .iter()
                .map(|change| change.text.as_str())
                .collect::<Vec<_>>(),
            ["abc日本"]
        );
        runner.paste_content(rune::ClipboardContent::new("🧪é"));
        assert!(runner.accessibility_action(
            &control.key(),
            Action::SetValue,
            Some(ActionData::Value("Accessibility β".into()))
        ));
        assert_eq!(
            changes
                .lock()
                .unwrap()
                .iter()
                .map(|change| change.text.as_str())
                .collect::<Vec<_>>(),
            ["abc日本", "abc日本🧪é", "Accessibility β"]
        );
        assert!(runner.state_mut().take_workspace_events().is_empty());
        assert!(runner.state().pending_client_submissions().is_empty());
    }

    #[test]
    fn client_native_field_expires_stale_callbacks_on_replacement_and_unmount()
    {
        let (mut runner, live) = editor_runner();
        let changes = FieldChanges::default();
        grant_editor(&mut runner, "issue-a", 1, "First", &changes);
        let old = field(&live);
        let weak = Arc::downgrade(&live);
        runner.click(&old.key()).unwrap();
        runner.ime(Ime::Preedit("編集中".into(), Some((9, 9)), Vec::new()));
        assert!(
            runner
                .state()
                .client_editors
                .native(&old)
                .unwrap()
                .is_composing()
        );

        grant_editor(&mut runner, "issue-b", 2, "Second", &changes);
        let replacement = field(&live);
        assert_ne!(old.handle, replacement.handle);
        assert!(!textbox(&runner, &replacement).focused);
        runner.ime(Ime::Commit("期限切れ".into()));
        edit_field(runner.state_mut(), &weak, &old)
            .replace_text("Old callback");
        commit_field(runner.state_mut(), &weak, &old);
        assert_eq!(
            runner.state().client_editors.view(&replacement).text,
            "Second"
        );
        assert!(changes.lock().unwrap().is_empty());

        runner.click(&replacement.key()).unwrap();
        runner.ime(Ime::Preedit("別".into(), Some((3, 3)), Vec::new()));
        assert!(
            runner
                .state()
                .client_editors
                .native(&replacement)
                .unwrap()
                .is_composing()
        );
        runner.resize(430., 900.);
        assert!(
            authorized_field(&weak, runner.state(), &replacement).is_none()
        );
        runner.resize(800., 900.);
        let remounted = field(&live);
        assert_ne!(replacement.handle, remounted.handle);
        assert!(!textbox(&runner, &remounted).focused);
        edit_field(runner.state_mut(), &weak, &replacement)
            .replace_text("Unmounted callback");
        commit_field(runner.state_mut(), &weak, &replacement);
        let fresh = runner.state().client_editors.view(&remounted);
        assert_eq!(fresh.text, "Second");
        assert!(fresh.preedit().is_none());
        assert!(changes.lock().unwrap().is_empty());
        assert!(runner.state_mut().take_workspace_events().is_empty());
    }

    mod active_work;
    mod adapter_audit;
    mod agent_keys;
    mod agent_panel;
    mod agent_settings;
    mod agent_wakes;
    mod agents_notices;
    mod agents_overview;
    mod beads_page;
    mod chatgpt_account;
    mod codemode_card;
    mod codemode_decisions;
    mod compare_forks;
    mod composer_context;
    mod composer_media;
    mod composer_model;
    mod composer_slash;
    mod composer_submit;
    mod decide_settings;
    mod direnv_contributions;
    mod direnv_settings;
    mod google_account;
    mod history;
    mod inspector;
    mod issue_detail;
    mod issue_triage;
    mod issues_board;
    mod issues_ownership;
    mod management_ownership;
    mod mcp_actions;
    mod mcp_contributions;
    mod mcp_editor;
    mod mcp_summary;
    mod native_surfaces;
    mod nav_ownership;
    mod new_run;
    mod openrouter_account;
    mod outputs_destination;
    mod outputs_read;
    mod overlay_focus;
    mod phone_navigation;
    mod phones_management;
    mod plan_screen;
    mod plugin_chats;
    mod plugin_details;
    mod plugin_directory;
    mod project_picker;
    mod review_draft;
    mod review_merge;
    mod review_open;
    mod review_ownership;
    mod review_status;
    mod run_fork;
    mod run_header;
    mod run_ownership;
    mod run_steer;
    mod setup_ownership;
    mod shared_fields;
    mod sidebar;
    mod theme_tokens;
    mod tool_artifacts;
    mod tool_output;
    mod transcript_page;
    mod transcript_text;
    mod transcript_tools;
    mod vcs_cards;
    mod vcs_landed;
    mod virtual_rows;
    mod workspace_conflicts;
    mod workspace_diff;
    mod workspace_discard;
    mod workspace_extract;
    mod workspace_move;
    mod workspace_ownership;
    mod workspace_rail;
    mod workspace_repositories;
    mod workspace_terminal;
}
