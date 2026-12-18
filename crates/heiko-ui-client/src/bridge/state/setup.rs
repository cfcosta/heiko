//! Typed bridge state structs for `setup`, `setup_repos`, `setup_ready`,
//! `pair_flow`, `phones_management`, `repository_rows`, `repository_add`,
//! and `settings`.

use serde::Serialize;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupStepRef {
    Welcome,
    Repos,
    Ready,
    Plugin {
        package: &'static str,
        step: &'static str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupProviderChoice {
    pub step: SetupStepRef,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupState {
    pub current: SetupStepRef,
    pub revision: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_stage: Option<usize>,
    pub stages: Vec<String>,
    pub providers: Vec<SetupProviderChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cancel: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<&'static str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupReposFetchState {
    Idle,
    Loading,
    Empty,
    Ready,
    Failed { message: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupRepoRow {
    pub id: String,
    pub name: String,
    pub description: String,
    pub branch: String,
    pub selected: bool,
    pub available: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupReposState {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<SetupRepoRow>,
    pub total_repositories: usize,
    pub selected: usize,
    pub unavailable_selected: usize,
    pub title: String,
    pub show_project_name: bool,
    pub state: SetupReposFetchState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub more: Option<String>,
    pub submit: String,
    pub can_submit: bool,
    pub can_skip: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SetupClonePhase {
    Ready,
    Failed { message: String },
    Progress { percent: u8, detail: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupCloneRow {
    pub id: String,
    pub name: String,
    pub state: SetupClonePhase,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SetupReadyState {
    pub count: usize,
    pub clone_revision: String,
    pub start: usize,
    pub clones: Vec<SetupCloneRow>,
    pub model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<String>,
    pub can_start: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairFlowState {
    pub step: &'static str,
    pub has_native_controls: bool,
    pub can_back: bool,
    pub can_cancel: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhoneAddressRow {
    pub id: String,
    pub label: String,
    pub ip: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairedPhoneRow {
    pub id: String,
    pub name: String,
    pub paired_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PhonesManagementState {
    pub allowed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub listening: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub addresses: Vec<PhoneAddressRow>,
    pub paired: Vec<PairedPhoneRow>,
    pub has_pairing_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryRunSummary {
    pub title: String,
    pub status: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryRow {
    pub id: String,
    pub name: String,
    pub branch: String,
    pub project: String,
    pub open_prs: u32,
    pub runs: Vec<RepositoryRunSummary>,
    pub unpushed: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryDestinationProject {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryDestinations {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub projects: Vec<RepositoryDestinationProject>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryRowsState {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub rows: Vec<RepositoryRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected: Option<RepositoryRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destinations: Option<RepositoryDestinations>,
    pub can_move: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryAddCloneRow {
    pub id: String,
    pub name: String,
    pub percent: u8,
    pub state: &'static str,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryAddClones {
    pub revision: String,
    pub count: usize,
    pub start: usize,
    pub destination_available: bool,
    pub rows: Vec<RepositoryAddCloneRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RepositoryAddState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub can_choose_folder: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clones: Option<RepositoryAddClones>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SettingsPanelState {
    pub title: String,
    pub framed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
