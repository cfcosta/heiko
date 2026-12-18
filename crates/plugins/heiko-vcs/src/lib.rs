//! Version-control tools for heiko agents, backed by jj-lib
//! (`docs/reference/vcs.md`), so the model never runs `jj` or `git` in a
//! shell, together with the cards of its tools in a run's transcript and
//! the shapes they read. The interface half is always compiled; the
//! jj-lib host half is behind the default `host` feature (ADR 0030).

#[cfg(feature = "host")]
pub mod checkout;
#[cfg(feature = "host")]
mod clone;
#[cfg(feature = "host")]
mod colocate;
#[cfg(feature = "host")]
mod config;
pub mod details;
#[cfg(feature = "host")]
mod diff;
#[cfg(feature = "host")]
pub mod error;
#[cfg(feature = "host")]
mod git_store;
#[cfg(feature = "host")]
mod graph;
#[cfg(feature = "host")]
mod half;
#[cfg(feature = "host")]
pub mod heads;
#[cfg(feature = "host")]
mod land;
#[cfg(feature = "host")]
pub mod local;
#[cfg(feature = "host")]
mod lock;
#[cfg(feature = "host")]
pub mod megamerge;
#[cfg(feature = "host")]
mod operations;
#[cfg(feature = "host")]
mod ops;
#[cfg(feature = "host")]
pub mod plugin;
#[cfg(feature = "host")]
mod reflink;
#[cfg(feature = "host")]
mod repository;
#[cfg(feature = "host")]
mod revsets;
#[cfg(feature = "host")]
pub mod run_workspace;
#[cfg(feature = "host")]
mod session;
#[cfg(feature = "host")]
mod snapshot_config;
#[cfg(feature = "host")]
mod sub_agents;
#[cfg(feature = "host")]
pub mod sweep;
#[cfg(feature = "host")]
pub mod tools;
#[cfg(feature = "host")]
pub mod types;
pub mod ui;
#[cfg(feature = "host")]
mod vcs;
#[cfg(feature = "host")]
mod workspace_init;
#[cfg(feature = "host")]
mod worktree;

#[cfg(feature = "host")]
pub use checkout::{
    Checkout,
    CheckoutRepo,
    Layout,
    MAIN_WORKSPACE,
    REMOTE,
    UpdateFrom,
    main_workspace_name,
};
#[cfg(feature = "host")]
pub use clone::{CloneError, TransferError};
#[cfg(feature = "host")]
pub use config::{JjEnv, settings as jj_settings};
pub use details::{
    ChangeInfo,
    ChangeKind,
    ChangedPath,
    Landing,
    TooLarge,
    byte_size,
};
#[cfg(feature = "host")]
pub use diff::MAX_DIFF_BYTES;
#[cfg(feature = "host")]
pub use error::VcsError;
#[cfg(feature = "host")]
pub use half::VcsHost;
#[cfg(feature = "host")]
pub use heads::{Head, MEGAMERGE_HEAD_PREFIX};
#[cfg(feature = "host")]
pub use megamerge::{
    AttributedFileChange,
    ExtractToRunOutcome,
    MegamergeConflict,
    MegamergeStatus,
    MoveToRunOutcome,
    MoveToRunPreflight,
    UpdateFromMainOutcome,
    megamerge_workspace_name,
};
#[cfg(feature = "host")]
pub use operations::{DESCRIPTION_PREFIX, HEIKO_OP_ATTRIBUTE, is_heikos};
#[cfg(feature = "host")]
pub use ops::{
    Committed,
    DEFAULT_LOG_LIMIT,
    MAX_LOG_LIMIT,
    TurnSnapshot,
    WorkingCopy,
};
#[cfg(feature = "host")]
pub use plugin::VcsPlugin;
#[cfg(feature = "host")]
pub use repository::{JjRepository, JjVcs};
#[cfg(feature = "host")]
pub use run_workspace::{
    COMMIT_THERE,
    EnteredRepos,
    JjRunWorkspace,
    RunWorkspace,
    SUB_AGENTS_DO_NOT_LAND,
};
#[cfg(feature = "host")]
pub use session::MAX_NEW_FILE_SIZE;
#[cfg(feature = "host")]
pub use types::{
    ChangeRef,
    NonEmptyToken,
    NonEmptyVec,
    RepoPath,
    RunWorkspaceName,
};
pub use ui::VcsUi;
#[cfg(feature = "host")]
pub use vcs::{Identity, Vcs};

/// What every tool returns when the run is cancelled before it starts.
#[cfg(feature = "host")]
pub const ABORTED: &str = "Operation aborted";
