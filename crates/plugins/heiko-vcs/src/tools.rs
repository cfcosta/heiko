//! The version-control tools (`docs/reference/vcs.md`, "Tools"). Each
//! is a [`TypedTool`] on a run's [`Workspaces`], run one call at a time:
//! all but `vcs_land` take the `repository` they act in.

use std::{fmt, path::Path, sync::Arc};

use async_trait::async_trait;
use heiko_agent::{
    error::ToolError,
    tool::{
        AgentTool,
        ExecutionMode,
        ToolCtx,
        ToolOutput,
        TypedAdapter,
        TypedTool,
        typed,
    },
};
use heiko_ui_plugin::TurnCommit;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::{
    ABORTED,
    error::VcsError,
    heads::Head,
    ops::{self, DEFAULT_LOG_LIMIT, Report},
    run_workspace::EnteredRepos,
    types::{ChangeRef, NonEmptyVec, RepoPath},
    vcs::{Vcs, Worker},
};

pub(crate) type CommitCallback = Arc<dyn Fn(&TurnCommit) + Send + Sync>;

/// The workspaces a run's tools act on: the one in the repository it
/// started in, and those in the repositories it entered since (ADR
/// 0075), by the names they are listed under.
#[derive(Clone)]
pub struct Workspaces {
    home: Vcs,
    entered: EnteredRepos,
    claims_run: bool,
    on_commit: Option<CommitCallback>,
}

impl fmt::Debug for Workspaces {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Workspaces")
            .field("home", &self.home)
            .field("entered", &self.entered)
            .field("claims_run", &self.claims_run)
            .field("has_commit_hook", &self.on_commit.is_some())
            .finish()
    }
}

impl From<Vcs> for Workspaces {
    fn from(home: Vcs) -> Self {
        Self {
            home,
            entered: EnteredRepos::default(),
            claims_run: false,
            on_commit: None,
        }
    }
}

impl Workspaces {
    /// `home`, and the workspaces of the repositories in `entered`.
    pub fn new(home: Vcs, entered: EnteredRepos) -> Self {
        Self {
            home,
            entered,
            claims_run: false,
            on_commit: None,
        }
    }

    /// Configures commit-time run-head claiming and notification for
    /// [`Commit`] tool calls across `home` and `entered` repositories.
    pub(crate) fn with_commit_hook(
        mut self,
        claims_run: bool,
        on_commit: Option<CommitCallback>,
    ) -> Self {
        self.claims_run = claims_run;
        self.on_commit = on_commit;
        self
    }

    /// The workspace in the repository the run started in.
    pub fn home(&self) -> &Vcs {
        &self.home
    }

    /// The workspace a call acts on: the home's (when omitted or named
    /// explicitly), or another mounted repository of the project.
    fn of(&self, repository: Option<&str>) -> Result<Vcs, ToolError> {
        let Some(name) = repository else {
            return Ok(self.home.clone());
        };
        let name = name.trim_end_matches('/');
        if self.entered.is_home(name) {
            return Ok(self.home.clone());
        }
        match self.entered.named(name) {
            Some(entered) => Ok(entered.vcs().clone()),
            None => Err(not_entered(name).into()),
        }
    }
}

/// What a tool answers when its `repository` names one the run does not
/// have mounted.
pub fn not_entered(name: &str) -> String {
    format!(
        "This run does not have a repository named `{name}` mounted in its \
         project."
    )
}

/// Checks cancellation and resolves the workspace a tool call acts on.
fn resolve_workspace(
    workspaces: &Workspaces,
    repository: Option<&str>,
    ctx: &ToolCtx,
) -> Result<Vcs, ToolError> {
    if ctx.cancel.is_cancelled() {
        return Err(ABORTED.into());
    }
    workspaces.of(repository)
}

/// Runs `op` on `vcs`'s worker thread and turns its report into tool output.
async fn run_on(
    vcs: &Vcs,
    op: impl FnOnce(&mut Worker) -> Result<Report, VcsError> + Send + 'static,
) -> Result<ToolOutput, ToolError> {
    let report = vcs.call(op).await?;
    let mut output = ToolOutput::text(report.text);
    output.details = Some(report.details);
    Ok(output)
}

/// Runs `op` on the thread of the workspace `repository` names and turns
/// its report into the output.
async fn run(
    workspaces: &Workspaces,
    repository: Option<String>,
    ctx: &ToolCtx,
    op: impl FnOnce(&mut Worker) -> Result<Report, VcsError> + Send + 'static,
) -> Result<ToolOutput, ToolError> {
    let vcs = resolve_workspace(workspaces, repository.as_deref(), ctx)?;
    run_on(&vcs, op).await
}

/// Parses a required non-empty list of repository-relative paths at the tool
/// boundary.
fn parse_non_empty_paths(
    root: &Path,
    raw: Vec<String>,
) -> Result<NonEmptyVec<RepoPath>, VcsError> {
    let parsed: Vec<RepoPath> = raw
        .iter()
        .map(|path| RepoPath::try_from_input(root, path))
        .collect::<Result<_, _>>()?;
    NonEmptyVec::new(parsed).ok_or(VcsError::NoPaths)
}

/// Parses an optional path filter at the tool boundary (`None` or empty `[]`
/// means unfiltered).
fn parse_optional_paths(
    root: &Path,
    raw: Option<Vec<String>>,
) -> Result<Option<NonEmptyVec<RepoPath>>, VcsError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let parsed: Vec<RepoPath> = raw
        .iter()
        .map(|path| RepoPath::try_from_input(root, path))
        .collect::<Result<_, _>>()?;
    Ok(NonEmptyVec::new(parsed))
}

/// `vcs_status`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct StatusArgs {
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Shows the working copy's changes against its parent, and conflicts.
pub struct Status(pub Workspaces);

#[async_trait]
impl TypedTool for Status {
    type Args = StatusArgs;
    const NAME: &'static str = crate::details::STATUS;
    const DESCRIPTION: &'static str = "Show the working-copy change (@): its change id, description and parent, the files it changes against the parent (A added, M modified, D deleted), and unresolved conflicts. File edits are recorded automatically; there is nothing to stage.";

    async fn call(
        &self,
        args: StatusArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        run(&self.0, args.repository, &ctx, ops::status).await
    }
}

/// `vcs_diff`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DiffArgs {
    /// Change id or commit id (or a unique prefix) to diff against its
    /// parent (default: the working copy)
    pub change: Option<String>,
    /// Only these files or directories, relative to the repository root
    /// (default: all)
    pub paths: Option<Vec<String>>,
    /// Byte offset into the unified diff to start from (default: 0; snapped
    /// to a UTF-8 character boundary). Pass the `offset` from a previous
    /// truncated page to continue reading.
    pub offset: Option<usize>,
    /// Maximum bytes of diff text to return in this page (default: 50KB,
    /// clamped to 1..=51200).
    pub limit: Option<usize>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Shows a change's diff against its parent, as unified diff text.
pub struct Diff(pub Workspaces);

#[async_trait]
impl TypedTool for Diff {
    type Args = DiffArgs;
    const NAME: &'static str = crate::details::DIFF;
    const DESCRIPTION: &'static str = "Show a change's diff against its parent as a unified diff, the working copy by default. Output is capped at 50KB per page; pass paths to narrow it, or offset/limit to page through a large diff.";

    async fn call(
        &self,
        args: DiffArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let vcs = resolve_workspace(&self.0, args.repository.as_deref(), &ctx)?;
        let change =
            args.change.as_deref().map(ChangeRef::parse).transpose()?;
        let paths = parse_optional_paths(vcs.root(), args.paths)?;
        run_on(&vcs, move |worker| {
            ops::diff(worker, change, paths, args.offset, args.limit)
        })
        .await
    }
}

/// `vcs_log`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LogArgs {
    /// Maximum number of changes to show (default: 10, at most 100)
    pub limit: Option<u32>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Lists the working copy and its ancestors, newest first.
pub struct Log(pub Workspaces);

#[async_trait]
impl TypedTool for Log {
    type Args = LogArgs;
    const NAME: &'static str = crate::details::LOG;
    const DESCRIPTION: &'static str = "List the working-copy change (@) and its ancestors, newest first. Each row: change id, commit id, flags (@, (empty), (conflict), (divergent), (immutable)), bookmarks in brackets, and the first line of the description. A divergent change id names more than one commit: pass its commit id instead. Pass these ids to the other vcs tools.";

    async fn call(
        &self,
        args: LogArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let limit = args.limit.unwrap_or(DEFAULT_LOG_LIMIT);
        run(&self.0, args.repository, &ctx, move |worker| {
            ops::log(worker, limit)
        })
        .await
    }
}

/// `vcs_show`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ShowArgs {
    /// Change id or commit id (or a unique prefix) to show
    pub change: String,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Shows one change: its ids, author, parents, description and diff.
pub struct Show(pub Workspaces);

#[async_trait]
impl TypedTool for Show {
    type Args = ShowArgs;
    const NAME: &'static str = crate::details::SHOW;
    const DESCRIPTION: &'static str = "Show one change: its ids, author, parents, full description and diff against its parent. Output is truncated to 50KB.";

    async fn call(
        &self,
        args: ShowArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let vcs = resolve_workspace(&self.0, args.repository.as_deref(), &ctx)?;
        let change = ChangeRef::parse(&args.change)?;
        run_on(&vcs, move |worker| ops::show(worker, change)).await
    }
}

/// `vcs_describe`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct DescribeArgs {
    /// The new description; replaces the old one
    pub message: String,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Sets the working-copy change's description.
pub struct Describe(pub Workspaces);

#[async_trait]
impl TypedTool for Describe {
    type Args = DescribeArgs;
    const NAME: &'static str = "vcs_describe";
    const DESCRIPTION: &'static str = "Set the description of the working-copy change (@), replacing the old one. Keeps working in the same change.";

    async fn call(
        &self,
        args: DescribeArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        run(&self.0, args.repository, &ctx, move |worker| {
            ops::describe(worker, args.message)
        })
        .await
    }
}

/// `vcs_commit`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct CommitArgs {
    /// The description of the finished change
    pub message: String,
    /// Files or directories to commit, relative to the repository root
    /// (default: everything the working copy changes). The rest stays
    /// in the new working-copy change.
    #[serde(default)]
    pub paths: Option<Vec<String>>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Describes the working-copy change and starts a new one on top.
pub struct Commit(pub Workspaces);

#[async_trait]
impl TypedTool for Commit {
    type Args = CommitArgs;
    const NAME: &'static str = "vcs_commit";
    const DESCRIPTION: &'static str = "Commit the working-copy change (@): set its description to message, then start a new change on top of it for further work. With paths, only those files or directories are committed, and the rest of the working copy's changes stay in the new change: commit unrelated edits apart, one change each. Nothing is committed for you: commit where a reviewer would want a boundary, with a Conventional Commits message (`type(scope): summary`, then a body saying what changed and why), and commit everything before you finish.";

    async fn call(
        &self,
        args: CommitArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let vcs = resolve_workspace(&self.0, args.repository.as_deref(), &ctx)?;
        let paths = match args.paths {
            None => None,
            Some(raw) => Some(parse_non_empty_paths(vcs.root(), raw)?),
        };
        let head = self.0.claims_run.then(|| Head::Run(ctx.run.clone()));
        let (report, committed) = vcs
            .call(move |worker| ops::commit(worker, args.message, paths, head))
            .await?;
        if let (Some(hook), Some(commit)) = (&self.0.on_commit, &committed) {
            hook(commit);
        }
        let mut output = ToolOutput::text(report.text);
        output.details = Some(report.details);
        Ok(output)
    }
}

/// `vcs_land`'s arguments: none.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct LandArgs {}

/// Proposes landing the run's commits: on the run it was forked from, or
/// into trunk for a top-level run (ADR 0014). The person confirms;
/// nothing moves here.
///
/// A run that does not land declares it all the same, so its tools match
/// those of the runs that do and it can read their prompt cache: then
/// `refusal` says why, and every call fails with it.
pub struct Land {
    pub vcs: Vcs,
    pub refusal: Option<Arc<str>>,
}

#[async_trait]
impl TypedTool for Land {
    type Args = LandArgs;
    const NAME: &'static str = "vcs_land";
    const DESCRIPTION: &'static str = "Only for a chat the person forked: when your work is finished and committed, propose landing it: your commits go onto the run you were forked from. The person sees what would land and confirms; nothing moves until they do. Call it last, with everything committed. A run started on its own never calls it: its work goes out as a pull request. A sub-agent never calls it either: its commits land on its caller when it answers.";

    async fn call(
        &self,
        _args: LandArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        if ctx.cancel.is_cancelled() {
            return Err(ABORTED.into());
        }
        if let Some(refusal) = &self.refusal {
            return Err(refusal.to_string().into());
        }
        let working_copy = self.vcs.working_copy().await?;
        if !working_copy.paths.is_empty() {
            return Err(
                VcsError::Uncommitted(working_copy.paths.join(", ")).into()
            );
        }
        let mut output = ToolOutput::text(
            "Proposed landing your commits. The person sees what would land \
             and confirms it; you can stop here.",
        );
        output.details = Some(serde_json::json!({
            "proposed": true,
            "head": working_copy.head,
        }));
        Ok(output)
    }
}

/// `vcs_new`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct NewArgs {
    /// Description for the new change (default: none)
    pub message: Option<String>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Starts a new empty change on top of the working copy.
pub struct New(pub Workspaces);

#[async_trait]
impl TypedTool for New {
    type Args = NewArgs;
    const NAME: &'static str = "vcs_new";
    const DESCRIPTION: &'static str = "Start a new empty change on top of the working-copy change (@), which keeps its description as is. Files do not change.";

    async fn call(
        &self,
        args: NewArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        run(&self.0, args.repository, &ctx, move |worker| {
            ops::new(worker, args.message)
        })
        .await
    }
}

/// `vcs_restore`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct RestoreArgs {
    /// Files or directories to restore, relative to the repository root
    /// ("." for everything)
    pub paths: Vec<String>,
    /// Change id or commit id (or a unique prefix) to take the files from
    /// (default: the working copy's parent)
    pub from: Option<String>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Restores paths in the working copy from another change.
pub struct Restore(pub Workspaces);

#[async_trait]
impl TypedTool for Restore {
    type Args = RestoreArgs;
    const NAME: &'static str = "vcs_restore";
    const DESCRIPTION: &'static str = "Discard the working copy's changes to paths: make them match the parent change again (or the change in from). Files the parent lacks are deleted.";

    async fn call(
        &self,
        args: RestoreArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let vcs = resolve_workspace(&self.0, args.repository.as_deref(), &ctx)?;
        let paths = parse_non_empty_paths(vcs.root(), args.paths)?;
        let from = args.from.as_deref().map(ChangeRef::parse).transpose()?;
        run_on(&vcs, move |worker| ops::restore(worker, paths, from)).await
    }
}

/// `vcs_resolve`'s arguments: explicitly selected files or directories.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct ResolveArgs {
    pub paths: Vec<String>,
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Accepts the current clean materialization of markerless file conflicts.
pub struct Resolve(pub Workspaces);

#[async_trait]
impl TypedTool for Resolve {
    type Args = ResolveArgs;
    const NAME: &'static str = "vcs_resolve";
    const DESCRIPTION: &'static str = "Explicitly accept the current file contents of markerless conflicts in paths. Unchanged files otherwise stay conflicted. Refuses files with conflict markers or non-file conflicts without resolving any selected path; edit markers or use vcs_restore to choose a committed side instead. Commit the resolution with vcs_commit.";

    async fn call(
        &self,
        args: ResolveArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        let vcs = resolve_workspace(&self.0, args.repository.as_deref(), &ctx)?;
        let paths = parse_non_empty_paths(vcs.root(), args.paths)?;
        run_on(&vcs, move |worker| ops::resolve_conflicts(worker, paths)).await
    }
}

/// `vcs_undo`'s arguments.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct UndoArgs {
    /// Repository of the project to act in, by name (default: the
    /// project's first repository)
    pub repository: Option<String>,
}

/// Undoes the last operation these tools made in this workspace.
pub struct Undo(pub Workspaces);

#[async_trait]
impl TypedTool for Undo {
    type Args = UndoArgs;
    const NAME: &'static str = "vcs_undo";
    const DESCRIPTION: &'static str = "Undo the last vcs_describe, vcs_commit, vcs_new, vcs_restore or vcs_resolve made in this workspace. Call it again to undo the one before. File edits made since are kept. Refuses when the last operation was not made by these tools.";

    async fn call(
        &self,
        args: UndoArgs,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        run(&self.0, args.repository, &ctx, ops::undo).await
    }
}

/// A [`TypedTool`] whose batch runs one call at a time, so that, for
/// example, `vcs_commit` then `vcs_log` see each other's effects.
pub struct Sequential<T: TypedTool>(TypedAdapter<T>);

impl<T: TypedTool> Sequential<T> {
    pub fn new(tool: T) -> Self {
        Self(typed(tool))
    }
}

#[async_trait]
impl<T: TypedTool> AgentTool for Sequential<T> {
    fn name(&self) -> &str {
        self.0.name()
    }

    fn description(&self) -> &str {
        self.0.description()
    }

    fn parameters(&self) -> &Value {
        self.0.parameters()
    }

    fn execution_mode(&self) -> ExecutionMode {
        ExecutionMode::Sequential
    }

    async fn call(
        &self,
        args: Value,
        ctx: ToolCtx,
    ) -> Result<ToolOutput, ToolError> {
        self.0.call(args, ctx).await
    }
}

/// Wraps `tool` for `Agent::tool`.
pub fn tool<T: TypedTool>(tool: T) -> Arc<dyn AgentTool> {
    Arc::new(Sequential::new(tool))
}
