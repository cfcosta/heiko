//! Layer 1 `hegel` VCS state-machine model for the project megamerge workspace
//! (`docs/decisions/0078-always-on-project-megamerge-workspace.md`, "Layer 1").
//!
//! Drives random sequences of parallel `Root` runs, commits, uncommitted WIP,
//! fork-and-land cycles, per-run include/exclude toggles, user edits and
//! external commits in `M..=@`, conflict resolutions in `M`, whole-workspace
//! `MoveToRun` (1-repo and atomic 2-repo preflight+apply), `ExtractToNewRun`,
//! `DiscardWorkspaceEdits`, `FetchAdvanceMain`, `UpdateAllFromMain`,
//! `MergeRunOnOrigin`, and `DropRun` (detach-before-abandon) against an
//! algebraic N-way merge reference model and real `jj-lib` repositories with
//! colocated Git worktrees.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
};

use common::merge::*;
use hegel::{TestCase, generators as gs};
use heiko_agent::{
    plugin::Plugin as _,
    tool::{AgentTool, RunId, ToolCtx},
};
use heiko_testing::{block_on, block_on_io, git::git};
use heiko_ui_plugin::ProjectId;
use heiko_vcs_host::{
    CheckoutRepo,
    ExtractToRunOutcome,
    Head,
    Identity,
    MEGAMERGE_HEAD_PREFIX,
    MoveToRunOutcome,
    MoveToRunPreflight,
    UpdateFrom,
    Vcs,
    VcsPlugin,
    heads::RUN_HEAD_PREFIX,
    megamerge_workspace_name,
};
use serde_json::json;

use crate::common;

const PATHS: [&str; 3] = ["auth.rs", "ui.rs", "dir/doc.md"];
const VALUES: [&str; 5] = ["", "main\n", "one\n", "two\n", "three\n"];
const RESOLUTIONS: [Val; 3] = [Some("res-1\n"), Some("res-2\n"), None];
const MAX_RUNS: usize = 5;

type Edits = Vec<(&'static str, Val)>;

#[hegel::composite]
fn edits(tc: &TestCase) -> Edits {
    tc.draw(
        gs::vecs(gs::tuples!(
            gs::sampled_from(PATHS.to_vec()),
            gs::optional(gs::sampled_from(VALUES.to_vec())),
        ))
        .max_size(3),
    )
}

#[hegel::composite]
fn non_empty_edits(tc: &TestCase) -> Edits {
    tc.draw(
        gs::vecs(gs::tuples!(
            gs::sampled_from(PATHS.to_vec()),
            gs::optional(gs::sampled_from(VALUES.to_vec())),
        ))
        .min_size(1)
        .max_size(3),
    )
}

#[derive(Debug, Clone)]
struct ModelCommit {
    commit_id: String,
    change_id: Option<String>,
    parent: Option<usize>,
    tree: Tree,
    abandoned: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunState {
    Open,
    Merged,
    Dropped,
}

struct RunRepoState {
    ws_name: String,
    dir: PathBuf,
    vcs: Vcs,
    /// Commit indices in `RepoWorld::commits` ahead of trunk, oldest first,
    /// or empty when the run has 0 commits of its own.
    stack: Vec<usize>,
    /// The commit index `stack[0]` (or `@` when `stack` is empty) stands on.
    base: usize,
    /// Files currently on disk in the run's workspace.
    wc_disk: Tree,
    /// `@`'s tree as last snapshotted in `jj`.
    wc_seen: Tree,
    /// Whether `Head::Run` has been pointed in this repo.
    headed: bool,
}

impl RunRepoState {
    fn head_index(&self) -> usize {
        self.stack.last().copied().unwrap_or(self.base)
    }
}

struct ModelRun {
    id: RunId,
    state: RunState,
    included: bool,
    per_repo: Vec<RunRepoState>,
}

struct RepoWorld {
    label: String,
    src_dir: PathBuf,
    mm_dir: PathBuf,
    checkout: CheckoutRepo,
    log: common::ops::OpLog,
    commits: Vec<ModelCommit>,
    trunk: usize,
    upstream: usize,
    /// Current `M` state in this repository.
    m_commit_id: String,
    m_change_id: String,
    m_parent_commits: Vec<usize>,
    m_base_tree: Tree,
    m_tree: Tree,
    m_semantic_runs: Vec<usize>,
    /// Intermediate user commits between `M` and `@` (`M -> c1 -> ... -> @`),
    /// oldest first.
    user_stack: Vec<Tree>,
    /// `@` as last snapshotted in `jj` for the megamerge workspace.
    mm_wc_seen: Tree,
    /// Files currently on disk in `mm_dir`.
    mm_wc_disk: Tree,
}

struct MegamergeMachine {
    _home: tempfile::TempDir,
    project: ProjectId,
    repos: Vec<RepoWorld>,
    runs: Vec<ModelRun>,
    fork_counter: usize,
}

fn seeded_repo_template() -> &'static Path {
    static TEMPLATE: OnceLock<tempfile::TempDir> = OnceLock::new();
    TEMPLATE
        .get_or_init(|| {
            let root = tempfile::tempdir().unwrap();
            let _ = common::checkout_with(
                root.path(),
                &[("auth.rs", "main\n"), ("dir/doc.md", "main\n")],
            );
            root
        })
        .path()
}

fn initial_trunk_tree() -> Tree {
    let mut tree = Tree::new();
    set(&mut tree, "auth.rs", Term::resolved(Some("main\n")));
    set(&mut tree, "dir/doc.md", Term::resolved(Some("main\n")));
    tree
}

fn write_disk_edits(
    tc: &TestCase,
    dir: &Path,
    current_disk: &Tree,
    edits: &[(&'static str, Val)],
) -> Tree {
    let mut tree = current_disk.clone();
    for (path, value) in edits {
        let file = dir.join(path);
        match value {
            Some(text) => {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, text).unwrap();
            }
            None => match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => panic!("{err}"),
            },
        }
        if get(&tree, path).value().is_none() {
            tc.event("disk edit overwrites conflicted path");
        }
        set(&mut tree, path, Term::resolved(*value));
    }
    tree
}

fn retain_same_materializations(
    tc: &TestCase,
    seen: &Tree,
    candidate: &mut Tree,
) {
    for path in PATHS {
        let old = get(seen, path);
        if old.value().is_none()
            && let Some(value) = old.materialized()
            && get(candidate, path).value() == Some(value)
        {
            tc.event("markerless conflict retains conflict on identical bytes");
            set(candidate, path, old);
        }
    }
}

fn tree_ancestors(commits: &[ModelCommit], mut at: usize) -> Vec<usize> {
    let mut chain = Vec::new();
    loop {
        chain.push(at);
        match commits[at].parent {
            Some(p) => at = p,
            None => break,
        }
    }
    chain
}

fn is_commit_ancestor(
    commits: &[ModelCommit],
    ancestor: usize,
    descendant: usize,
) -> bool {
    tree_ancestors(commits, descendant).contains(&ancestor)
}

/// Lowest common ancestor of the virtual merge of `left` (`::left[0] | ...`)
/// and `right` (`::right`) in the single-parent trunk/run commit tree,
/// matching `jj_core::commit::find_recursive_merge_commits` (`index.common_ancestors`).
fn tree_lca(commits: &[ModelCommit], left: &[usize], right: usize) -> usize {
    let left_ancestors: BTreeSet<usize> = left
        .iter()
        .flat_map(|&node| tree_ancestors(commits, node))
        .collect();
    tree_ancestors(commits, right)
        .into_iter()
        .find(|c| left_ancestors.contains(c))
        .expect("all commits share initial trunk root 0")
}

/// Exact N-way `merge_commit_trees` model over `parent_indices` in `commits`,
/// folding pairwise LCAs before reducing `SameChange::Accept` once per path.
fn model_merge_commit_trees(
    commits: &[ModelCommit],
    parent_indices: &[usize],
) -> Tree {
    assert!(!parent_indices.is_empty());
    if parent_indices.len() == 1 {
        return commits[parent_indices[0]].tree.clone();
    }
    let mut tree = Tree::new();
    for path in PATHS {
        let mut counts = get(&commits[parent_indices[0]].tree, path).0;
        for pos in 1..parent_indices.len() {
            let lca =
                tree_lca(commits, &parent_indices[..pos], parent_indices[pos]);
            for (val, n) in get(&commits[parent_indices[pos]].tree, path).0 {
                *counts.entry(val).or_default() += n;
            }
            for (val, n) in get(&commits[lca].tree, path).0 {
                *counts.entry(val).or_default() -= n;
            }
        }
        // Reduce via `Term::rebase` identity (`counts + None - None`).
        let zero = Term::resolved(None);
        let reduced = Term::rebase(&Term(counts), &zero, &zero);
        set(&mut tree, path, reduced);
    }
    tree
}

fn model_recompute_m_tree(
    old_base: &Tree,
    new_base: &Tree,
    old_m: &Tree,
    allow_semantic: bool,
) -> (Tree, bool) {
    if old_m == old_base {
        return (new_base.clone(), false);
    }
    let mut adjusted_old_m = old_m.clone();
    let mut retained_semantic = false;
    for path in PATHS {
        let ob = get(old_base, path);
        let om = get(old_m, path);
        if ob != om && ob.value().is_some() {
            if !allow_semantic || om.value().is_none() {
                set(&mut adjusted_old_m, path, ob);
            } else {
                let nb = get(new_base, path);
                let rebased = Term::rebase(&nb, &ob, &om);
                if rebased.value().is_some() {
                    retained_semantic = true;
                } else {
                    set(&mut adjusted_old_m, path, ob);
                }
            }
        }
    }
    let mut out =
        recompute_megamerge_tree_model(old_base, new_base, &adjusted_old_m);
    // Ensure semantic paths that conflicted on rebase snap cleanly to `new_base`.
    for path in PATHS {
        let ob = get(old_base, path);
        let om = get(&adjusted_old_m, path);
        if ob != om && ob.value().is_some() && get(&out, path).value().is_none()
        {
            set(&mut out, path, get(new_base, path));
        }
    }
    (out, retained_semantic)
}

fn check_disk_matches_tree(dir: &Path, tree: &Tree, label: &str) {
    for path in PATHS {
        let term = get(tree, path);
        let on_disk = std::fs::read(dir.join(path)).ok();
        match term.value() {
            Some(value) => assert_eq!(
                on_disk.as_deref(),
                value.map(str::as_bytes),
                "{label}: resolved path {path}"
            ),
            None => {
                match term.materialized() {
                    Some(value) => assert_eq!(
                        on_disk.as_deref().unwrap_or_default(),
                        value.unwrap_or_default().as_bytes(),
                        "{label}: markerless conflicted path {path}"
                    ),
                    None => {
                        let bytes = on_disk.unwrap_or_else(|| {
                        panic!("{label}: conflicted path {path} missing on disk")
                    });
                        let text = String::from_utf8_lossy(&bytes);
                        assert!(
                            text.contains("<<<<<<<"),
                            "{label}: expected conflict markers in {path}, got {text:?}"
                        );
                    }
                }
            }
        }
    }
}

impl MegamergeMachine {
    fn new(repo_count: usize) -> Self {
        let home = tempfile::tempdir().unwrap();
        let project = ProjectId("proj".to_owned());
        let template = seeded_repo_template();
        let trunk_tree = initial_trunk_tree();

        let mut repos = Vec::with_capacity(repo_count);
        for idx in 0..repo_count {
            let label = format!("repo-{idx}");
            let slot = home.path().join(&label);
            std::fs::create_dir_all(&slot).unwrap();
            let checkout = common::open_seeded_checkout(template, &slot);
            let trunk_id = checkout.trunk().unwrap();
            let mm_dir =
                home.path().join("projects/proj/workspace").join(&label);
            let status =
                checkout.refresh_megamerge(&project, &mm_dir, &[]).unwrap();
            let log =
                common::ops::OpLog::open(&checkout.main_dir().join(".jj/repo"));
            repos.push(RepoWorld {
                label,
                src_dir: slot.join("src"),
                mm_dir,
                checkout,
                log,
                commits: vec![ModelCommit {
                    commit_id: trunk_id,
                    change_id: None,
                    parent: None,
                    tree: trunk_tree.clone(),
                    abandoned: false,
                }],
                trunk: 0,
                upstream: 0,
                m_commit_id: status.megamerge_commit_id,
                m_change_id: status.megamerge_change_id,
                m_parent_commits: vec![0],
                m_base_tree: trunk_tree.clone(),
                m_tree: trunk_tree.clone(),
                m_semantic_runs: Vec::new(),
                user_stack: Vec::new(),
                mm_wc_seen: trunk_tree.clone(),
                mm_wc_disk: trunk_tree.clone(),
            });
        }

        Self {
            _home: home,
            project,
            repos,
            runs: Vec::new(),
            fork_counter: 0,
        }
    }

    fn open_runs(&self) -> Vec<usize> {
        (0..self.runs.len())
            .filter(|&idx| self.runs[idx].state == RunState::Open)
            .collect()
    }

    fn included_run_ids(&self) -> Vec<RunId> {
        self.runs
            .iter()
            .filter(|run| run.state == RunState::Open && run.included)
            .map(|run| run.id.clone())
            .collect()
    }

    fn active_parent_runs_in(&self, repo_idx: usize) -> Vec<(usize, usize)> {
        let repo = &self.repos[repo_idx];
        let mut out = Vec::new();
        for (run_idx, run) in self.runs.iter().enumerate() {
            if run.state != RunState::Open || !run.included {
                continue;
            }
            let rstate = &run.per_repo[repo_idx];
            if !rstate.headed {
                continue;
            }
            let head_idx = rstate.head_index();
            if is_commit_ancestor(&repo.commits, head_idx, repo.trunk) {
                continue;
            }
            out.push((run_idx, head_idx));
        }
        out
    }

    fn desired_m_parents_in(
        &self,
        repo_idx: usize,
    ) -> (Vec<usize>, Vec<usize>) {
        let repo = &self.repos[repo_idx];
        let active = self.active_parent_runs_in(repo_idx);
        let any_descends_from_trunk = active.iter().any(|&(_, head_idx)| {
            is_commit_ancestor(&repo.commits, repo.trunk, head_idx)
        });
        let mut parent_commits = Vec::new();
        if active.is_empty() || !any_descends_from_trunk {
            parent_commits.push(repo.trunk);
        }
        for &(_, head_idx) in &active {
            if !parent_commits.contains(&head_idx) {
                parent_commits.push(head_idx);
            }
        }
        let active_run_indices = active.into_iter().map(|(r, _)| r).collect();
        (parent_commits, active_run_indices)
    }

    /// Snapshots `mm_wc_disk` into `mm_wc_seen` in the model as `jj` does.
    fn model_snapshot_mm(&mut self, tc: &TestCase, repo_idx: usize) {
        let repo = &mut self.repos[repo_idx];
        let mut candidate = repo.mm_wc_disk.clone();
        retain_same_materializations(tc, &repo.mm_wc_seen, &mut candidate);
        repo.mm_wc_seen = candidate;
    }

    /// Refreshes `repo_idx` and updates the model's `M` and `M..=@` stack.
    fn refresh_repo(&mut self, tc: &TestCase, repo_idx: usize) {
        let included = self.included_run_ids();
        self.model_snapshot_mm(tc, repo_idx);
        let (desired_parents, active_runs) =
            self.desired_m_parents_in(repo_idx);

        let repo = &mut self.repos[repo_idx];
        let old_m_tree = repo.m_tree.clone();
        let old_base = repo.m_base_tree.clone();
        let new_base =
            model_merge_commit_trees(&repo.commits, &desired_parents);
        let allow_semantic = !repo.m_semantic_runs.is_empty()
            && repo.m_semantic_runs.iter().all(|r| active_runs.contains(r));
        let (new_m_tree, kept_semantic) = model_recompute_m_tree(
            &old_base,
            &new_base,
            &old_m_tree,
            allow_semantic,
        );
        if !kept_semantic {
            repo.m_semantic_runs.clear();
        }

        let unchanged = repo.m_parent_commits == desired_parents
            && new_m_tree == old_m_tree;

        let status = repo
            .checkout
            .refresh_megamerge(&self.project, &repo.mm_dir, &included)
            .unwrap();
        assert_eq!(
            status.megamerge_change_id, repo.m_change_id,
            "M must preserve its stable ChangeId across refreshes"
        );

        if unchanged {
            assert_eq!(
                status.megamerge_commit_id, repo.m_commit_id,
                "idempotent refresh must not rewrite M"
            );
        } else {
            let mut prev_old = old_m_tree;
            let mut prev_new = new_m_tree.clone();
            for commit_tree in &mut repo.user_stack {
                let old_c = commit_tree.clone();
                *commit_tree = rebase_tree(&prev_new, &prev_old, &old_c);
                prev_old = old_c;
                prev_new = commit_tree.clone();
            }
            let old_wc = repo.mm_wc_seen.clone();
            repo.mm_wc_seen = rebase_tree(&prev_new, &prev_old, &old_wc);
            repo.mm_wc_disk = repo.mm_wc_seen.clone();
            repo.m_commit_id = status.megamerge_commit_id;
            repo.m_parent_commits = desired_parents;
            repo.m_base_tree = new_base;
            repo.m_tree = new_m_tree;
        }
    }

    fn refresh_all(&mut self, tc: &TestCase) {
        for idx in 0..self.repos.len() {
            self.refresh_repo(tc, idx);
        }
    }

    fn check_op_logs(&mut self, what: &str) {
        for repo in &mut self.repos {
            for op in repo.log.new_ops() {
                if common::ops::is_root(&op) {
                    assert!(
                        !heiko_vcs_host::is_heikos(&op).unwrap(),
                        "{what}: root op is not heiko's"
                    );
                } else {
                    common::ops::assert_heikos(&op, what);
                    let desc = &op.metadata().description;
                    if desc != "heiko: vcs_commit" {
                        assert!(
                            !op.metadata()
                                .attributes
                                .contains_key("heiko.vcs.tool"),
                            "{what}: host/megamerge operation {desc:?} must not carry TOOL_ATTRIBUTE"
                        );
                    }
                }
            }
        }
    }
}

#[hegel::state_machine]
impl MegamergeMachine {
    /// Starts a new isolated `Root` run across all project repositories.
    #[rule(weight = 3)]
    fn start_root_run(&mut self, tc: TestCase) {
        tc.assume(self.runs.len() < MAX_RUNS);
        let idx = self.runs.len();
        let name = format!("r{idx}");
        let id = RunId(name.as_str().into());
        let mut per_repo = Vec::with_capacity(self.repos.len());
        for repo in &self.repos {
            let trunk_id = repo.commits[repo.trunk].commit_id.clone();
            let trunk_tree = repo.commits[repo.trunk].tree.clone();
            let vcs = repo.checkout.add_workspace(&name, &trunk_id).unwrap();
            let dir = repo.checkout.workspace_dir(&name);
            per_repo.push(RunRepoState {
                ws_name: name.clone(),
                dir,
                vcs,
                stack: Vec::new(),
                base: repo.trunk,
                wc_disk: trunk_tree.clone(),
                wc_seen: trunk_tree,
                headed: false,
            });
        }
        self.runs.push(ModelRun {
            id,
            state: RunState::Open,
            included: true,
            per_repo,
        });
        tc.event("StartRootRun");
        self.refresh_all(&tc);
    }

    /// Commits changes in an open `Root` run (`vcs_commit` / `commit_all`) and
    /// refreshes `M`.
    #[rule(weight = 6)]
    fn run_commit(&mut self, tc: TestCase) {
        let open = self.open_runs();
        tc.assume(!open.is_empty());
        let run_idx = tc.draw(gs::sampled_from(open));
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(edits());

        let run_id = self.runs[run_idx].id.clone();
        let rstate = &mut self.runs[run_idx].per_repo[repo_idx];
        let mut tree =
            write_disk_edits(&tc, &rstate.dir, &rstate.wc_disk, &edits);
        retain_same_materializations(&tc, &rstate.wc_seen, &mut tree);

        let committed = block_on(
            rstate.vcs.commit_all("feat: agent turn", Head::Run(run_id)),
        )
        .unwrap();
        rstate.wc_disk = tree.clone();
        rstate.wc_seen = tree.clone();
        rstate.headed = true;

        if committed.changed {
            let parent = rstate.head_index();
            let commit_idx = self.repos[repo_idx].commits.len();
            self.repos[repo_idx].commits.push(ModelCommit {
                commit_id: committed.commit_id,
                change_id: Some(committed.change_id),
                parent: Some(parent),
                tree,
                abandoned: false,
            });
            rstate.stack.push(commit_idx);
            tc.event("RunCommit (new commit)");
        } else {
            tc.event("RunCommit (no-op)");
        }

        self.refresh_repo(&tc, repo_idx);
    }

    /// Writes uncommitted WIP in a `Root` run (optionally snapshotted via
    /// `end_turn`) and verifies `M` completely ignores uncommitted `run@` WIP.
    #[rule(weight = 3)]
    fn run_uncommitted_edit(&mut self, tc: TestCase) {
        let open = self.open_runs();
        tc.assume(!open.is_empty());
        let run_idx = tc.draw(gs::sampled_from(open));
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(non_empty_edits());
        let do_end_turn = tc.draw(gs::booleans());

        // Snapshot megamerge first so `M`'s before/after comparison isolates `run@`.
        let included = self.included_run_ids();
        self.model_snapshot_mm(&tc, repo_idx);
        let m_before = self.repos[repo_idx]
            .checkout
            .snapshot_megamerge(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &included,
            )
            .unwrap();

        let run_id = self.runs[run_idx].id.clone();
        let rstate = &mut self.runs[run_idx].per_repo[repo_idx];
        rstate.wc_disk =
            write_disk_edits(&tc, &rstate.dir, &rstate.wc_disk, &edits);
        if do_end_turn {
            let mut tree = rstate.wc_disk.clone();
            retain_same_materializations(&tc, &rstate.wc_seen, &mut tree);
            block_on(rstate.vcs.end_turn(Head::Run(run_id), None)).unwrap();
            rstate.wc_seen = tree;
            rstate.headed = true;
            tc.event("RunUncommittedEdit (snapshotted turn)");
        } else {
            tc.event("RunUncommittedEdit (raw disk)");
        }

        let included = self.included_run_ids();
        let m_after = self.repos[repo_idx]
            .checkout
            .refresh_megamerge(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &included,
            )
            .unwrap();
        assert_eq!(
            m_after.megamerge_commit_id, m_before.megamerge_commit_id,
            "uncommitted run@ WIP must never alter M"
        );
    }

    /// Spawns a `Fork` off an open `Root` run's committed head, commits in the
    /// fork, verifies `M` ignores the unlanded fork, lands the fork onto the
    /// parent `Root` run, and refreshes `M`.
    #[rule(weight = 2)]
    fn fork_and_land(&mut self, tc: TestCase) {
        let open = self.open_runs();
        tc.assume(!open.is_empty());
        let run_idx = tc.draw(gs::sampled_from(open));
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(non_empty_edits());

        self.fork_counter += 1;
        let fork_name = format!("fork-{}", self.fork_counter);
        let fork_run_id = RunId(fork_name.as_str().into());

        let parent_head_idx =
            self.runs[run_idx].per_repo[repo_idx].head_index();
        let parent_head_hex = self.repos[repo_idx].commits[parent_head_idx]
            .commit_id
            .clone();
        let parent_head_tree =
            self.repos[repo_idx].commits[parent_head_idx].tree.clone();

        let fork_vcs = self.repos[repo_idx]
            .checkout
            .add_workspace(&fork_name, &parent_head_hex)
            .unwrap();
        let fork_dir = self.repos[repo_idx].checkout.workspace_dir(&fork_name);
        let mut fork_tree =
            write_disk_edits(&tc, &fork_dir, &parent_head_tree, &edits);
        retain_same_materializations(&tc, &parent_head_tree, &mut fork_tree);
        let fork_committed = block_on(
            fork_vcs
                .commit_all("feat: fork work", Head::Run(fork_run_id.clone())),
        )
        .unwrap();

        if !fork_committed.changed {
            self.repos[repo_idx]
                .checkout
                .forget_workspace(&fork_name)
                .unwrap();
            self.repos[repo_idx]
                .checkout
                .remove_head(&Head::Run(fork_run_id))
                .unwrap();
            return;
        }

        // Land fork onto parent `Root` run.
        let parent_run_id = self.runs[run_idx].id.clone();
        let rstate = &mut self.runs[run_idx].per_repo[repo_idx];
        let mut parent_wc = rstate.wc_disk.clone();
        retain_same_materializations(&tc, &rstate.wc_seen, &mut parent_wc);

        let landing = block_on(rstate.vcs.land(
            &fork_committed.commit_id,
            Head::Run(parent_run_id),
            true,
        ))
        .unwrap();
        assert_eq!(landing.changes.len(), 1);
        let landed_change = &landing.changes[0];

        let commit_idx = self.repos[repo_idx].commits.len();
        self.repos[repo_idx].commits.push(ModelCommit {
            commit_id: landed_change.commit_id.clone(),
            change_id: Some(landed_change.change_id.clone()),
            parent: Some(parent_head_idx),
            tree: fork_tree.clone(),
            abandoned: false,
        });
        rstate.stack.push(commit_idx);
        rstate.headed = true;
        rstate.wc_seen = rebase_tree(&fork_tree, &parent_head_tree, &parent_wc);
        rstate.wc_disk = rstate.wc_seen.clone();

        self.repos[repo_idx]
            .checkout
            .forget_workspace(&fork_name)
            .unwrap();
        self.repos[repo_idx]
            .checkout
            .remove_head(&Head::Run(fork_run_id))
            .unwrap();

        tc.event("ForkAndLand");
        self.refresh_repo(&tc, repo_idx);
    }

    /// Creates a 0-commit `Fork` workspace off an open `Root` run's committed
    /// head (`Head::Run(fork)` unset) and routes `megamerge@` edits onto it,
    /// verifying `target_run_base_id` resolves `@-` (`Head::Run(parent)`) rather
    /// than falling back to `trunk`.
    #[rule(weight = 2)]
    fn route_workspace_to_zero_commit_fork(&mut self, tc: TestCase) {
        let headed_open: Vec<usize> = self
            .open_runs()
            .into_iter()
            .filter(|&idx| {
                self.runs[idx].included
                    && (0..self.repos.len()).any(|r| {
                        let rs = &self.runs[idx].per_repo[r];
                        !rs.stack.is_empty()
                            && !is_commit_ancestor(
                                &self.repos[r].commits,
                                rs.head_index(),
                                self.repos[r].trunk,
                            )
                    })
            })
            .collect();
        tc.assume(!headed_open.is_empty());
        let run_idx = tc.draw(gs::sampled_from(headed_open));
        let repo_candidates: Vec<usize> = (0..self.repos.len())
            .filter(|&r| {
                let rs = &self.runs[run_idx].per_repo[r];
                !rs.stack.is_empty()
                    && !is_commit_ancestor(
                        &self.repos[r].commits,
                        rs.head_index(),
                        self.repos[r].trunk,
                    )
            })
            .collect();
        let repo_idx = tc.draw(gs::sampled_from(repo_candidates));
        self.model_snapshot_mm(&tc, repo_idx);
        tc.assume(
            self.repos[repo_idx].mm_wc_seen != self.repos[repo_idx].m_tree,
        );

        self.fork_counter += 1;
        let fork_name = format!("fork-route-{}", self.fork_counter);
        let fork_run_id = RunId(fork_name.as_str().into());
        let parent_head_idx =
            self.runs[run_idx].per_repo[repo_idx].head_index();
        let parent_head_hex = self.repos[repo_idx].commits[parent_head_idx]
            .commit_id
            .clone();
        let parent_head_tree =
            self.repos[repo_idx].commits[parent_head_idx].tree.clone();

        let _fork_vcs = self.repos[repo_idx]
            .checkout
            .add_workspace(&fork_name, &parent_head_hex)
            .unwrap();
        let fork_dir = self.repos[repo_idx].checkout.workspace_dir(&fork_name);

        let merged = rebase_tree(
            &parent_head_tree,
            &self.repos[repo_idx].m_tree,
            &self.repos[repo_idx].mm_wc_seen,
        );
        let has_new_conflict = PATHS.iter().any(|path| {
            let after = get(&merged, path);
            let before = get(&parent_head_tree, path);
            after.value().is_none() && after != before
        });

        let included = self.included_run_ids();
        let outcome = self.repos[repo_idx]
            .checkout
            .move_megamerge_to_run(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &fork_run_id,
                Some(&fork_dir),
                "feat: routed onto 0-commit fork",
                &included,
                None,
            )
            .unwrap();

        if has_new_conflict {
            assert!(matches!(outcome, MoveToRunOutcome::Conflicted { .. }));
            tc.event("RouteToZeroCommitFork (conflicted)");
        } else {
            let MoveToRunOutcome::Moved { commit_id, .. } = outcome else {
                panic!("expected Moved onto 0-commit fork, got {outcome:?}");
            };
            assert_eq!(
                self.repos[repo_idx].checkout.parent_of(&commit_id).unwrap(),
                Some(parent_head_hex),
                "0-commit fork routed commit must descend from parent run head"
            );
            self.repos[repo_idx].user_stack.clear();
            self.repos[repo_idx].mm_wc_seen =
                self.repos[repo_idx].m_tree.clone();
            self.repos[repo_idx].mm_wc_disk =
                self.repos[repo_idx].m_tree.clone();
            tc.event("RouteToZeroCommitFork (moved)");
        }

        self.repos[repo_idx]
            .checkout
            .forget_workspace(&fork_name)
            .unwrap();
        self.repos[repo_idx]
            .checkout
            .remove_head(&Head::Run(fork_run_id))
            .unwrap();
    }

    /// Excludes (mutes) an active `Root` run from `M`.
    #[rule(weight = 3)]
    fn exclude_run(&mut self, tc: TestCase) {
        let candidates: Vec<usize> = self
            .open_runs()
            .into_iter()
            .filter(|&idx| self.runs[idx].included)
            .collect();
        tc.assume(!candidates.is_empty());
        let run_idx = tc.draw(gs::sampled_from(candidates));
        self.runs[run_idx].included = false;
        tc.event("ExcludeRun");
        self.refresh_all(&tc);
    }

    /// Re-includes a previously excluded `Root` run into `M`.
    #[rule(weight = 3)]
    fn include_run(&mut self, tc: TestCase) {
        let candidates: Vec<usize> = self
            .open_runs()
            .into_iter()
            .filter(|&idx| !self.runs[idx].included)
            .collect();
        tc.assume(!candidates.is_empty());
        let run_idx = tc.draw(gs::sampled_from(candidates));
        self.runs[run_idx].included = true;
        tc.event("IncludeRun");
        self.refresh_all(&tc);
    }

    /// User edits files directly inside the megamerge workspace (`megamerge@`).
    #[rule(weight = 4)]
    fn user_edit_in_workspace(&mut self, tc: TestCase) {
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(non_empty_edits());
        let snapshot_now = tc.draw(gs::booleans());

        let repo = &mut self.repos[repo_idx];
        repo.mm_wc_disk =
            write_disk_edits(&tc, &repo.mm_dir, &repo.mm_wc_disk, &edits);

        if snapshot_now {
            self.model_snapshot_mm(&tc, repo_idx);
            let included = self.included_run_ids();
            let repo = &self.repos[repo_idx];
            repo.checkout
                .snapshot_megamerge(&self.project, &repo.mm_dir, &included)
                .unwrap();
            tc.event("UserEditInWorkspace (snapshotted)");
        } else {
            tc.event("UserEditInWorkspace (un-snapshotted disk)");
        }
    }

    /// Simulates a power user committing inside the megamerge workspace
    /// (`M -> c1 -> ... -> @`).
    #[rule(weight = 2)]
    fn external_commit_in_workspace(&mut self, tc: TestCase) {
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(edits());

        {
            let repo = &mut self.repos[repo_idx];
            repo.mm_wc_disk =
                write_disk_edits(&tc, &repo.mm_dir, &repo.mm_wc_disk, &edits);
        }
        self.model_snapshot_mm(&tc, repo_idx);

        let mm_dir = self.repos[repo_idx].mm_dir.clone();
        let mm_vcs =
            block_on_io(Vcs::open(&mm_dir, Identity::default())).unwrap();
        let commit_tool: Arc<dyn AgentTool> = VcsPlugin::new(mm_vcs)
            .tools()
            .into_iter()
            .find(|tool| tool.name() == "vcs_commit")
            .unwrap();
        block_on_io(
            commit_tool
                .call(json!({ "message": "user wip" }), ToolCtx::detached()),
        )
        .unwrap();

        let committed_tree = self.repos[repo_idx].mm_wc_seen.clone();
        self.repos[repo_idx].user_stack.push(committed_tree);
        tc.event("ExternalCommitInWorkspace");
    }

    /// Discards all `M..=@` edits and intermediate user commits in the workspace.
    #[rule(weight = 2)]
    fn discard_workspace_edits(&mut self, tc: TestCase) {
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let included = self.included_run_ids();
        let repo = &mut self.repos[repo_idx];
        let status = repo
            .checkout
            .discard_megamerge_edits(&self.project, &repo.mm_dir, &included)
            .unwrap();
        assert!(status.dirty_changes.is_empty());
        assert_eq!(status.user_commits_above_m, 0);
        repo.user_stack.clear();
        repo.mm_wc_seen = repo.m_tree.clone();
        repo.mm_wc_disk = repo.m_tree.clone();
        tc.event("DiscardWorkspaceEdits");
    }

    /// Resolves one or more conflicted paths in `M` via path-scoped
    /// `resolve_megamerge_from_working_copy`, verifying `ReadyToApply` (#10)
    /// and that unrelated dirty edits and user commits in `M..=@` are
    /// preserved (#9).
    #[rule(weight = 3)]
    fn resolve_conflict_in_m(&mut self, tc: TestCase) {
        let conflicted_repos: Vec<usize> = (0..self.repos.len())
            .filter(|&idx| !conflicts(&self.repos[idx].m_tree).is_empty())
            .collect();
        tc.assume(!conflicted_repos.is_empty());
        let repo_idx = tc.draw(gs::sampled_from(conflicted_repos));

        let conflict_paths = conflicts(&self.repos[repo_idx].m_tree);
        let mut resolve_paths = Vec::new();
        let mut chosen_edits = Vec::new();
        for path_str in &conflict_paths {
            if resolve_paths.is_empty() || tc.draw(gs::booleans()) {
                let static_path =
                    PATHS.iter().copied().find(|p| p == path_str).unwrap();
                let val = tc.draw(gs::sampled_from(RESOLUTIONS.to_vec()));
                chosen_edits.push((static_path, val));
                resolve_paths.push(path_str.clone());
            }
        }

        {
            let repo = &mut self.repos[repo_idx];
            repo.mm_wc_disk = write_disk_edits(
                &tc,
                &repo.mm_dir,
                &repo.mm_wc_disk,
                &chosen_edits,
            );
        }
        self.model_snapshot_mm(&tc, repo_idx);

        let included = self.included_run_ids();
        let pre_snap = self.repos[repo_idx]
            .checkout
            .snapshot_megamerge(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &included,
            )
            .unwrap();
        for p in &resolve_paths {
            let entry = pre_snap
                .conflicts
                .iter()
                .find(|c| &c.path == p)
                .expect("conflict still in M before fold");
            assert_eq!(
                entry.resolution_state,
                heiko_vcs_host::megamerge::ConflictResolutionState::ReadyToApply,
                "resolved bytes on disk must report ReadyToApply before fold"
            );
        }

        let repo = &mut self.repos[repo_idx];
        let mut folded_tree = repo.m_tree.clone();
        for path_str in &resolve_paths {
            let path = PATHS.iter().copied().find(|p| p == path_str).unwrap();
            let wc_term = get(&repo.mm_wc_seen, path);
            if wc_term.value().is_some() {
                set(&mut folded_tree, path, wc_term);
            }
        }

        let expected_user_commits = repo.user_stack.len();
        let status = repo
            .checkout
            .resolve_megamerge_from_working_copy(
                &self.project,
                &repo.mm_dir,
                &included,
                &resolve_paths,
                None,
            )
            .unwrap();

        assert_eq!(status.megamerge_change_id, repo.m_change_id);
        assert_eq!(
            status.user_commits_above_m, expected_user_commits,
            "path-scoped resolution must preserve intermediate user commits"
        );

        let old_m_tree = repo.m_tree.clone();
        // Rebase model user_stack and mm_wc_seen onto `folded_tree`, snapping
        // any resolved conflict paths cleanly to `folded_tree`.
        let mut prev_old = old_m_tree;
        let mut prev_new = folded_tree.clone();
        for commit_tree in &mut repo.user_stack {
            let old_c = commit_tree.clone();
            let mut rebased = rebase_tree(&prev_new, &prev_old, &old_c);
            for path_str in &resolve_paths {
                let path =
                    PATHS.iter().copied().find(|p| p == path_str).unwrap();
                if get(&rebased, path).value().is_none() {
                    set(&mut rebased, path, get(&folded_tree, path));
                }
            }
            prev_old = old_c;
            prev_new = rebased.clone();
            *commit_tree = rebased;
        }
        let mut new_wc = rebase_tree(&prev_new, &prev_old, &repo.mm_wc_seen);
        for path_str in &resolve_paths {
            let path = PATHS.iter().copied().find(|p| p == path_str).unwrap();
            if get(&new_wc, path).value().is_none() {
                set(&mut new_wc, path, get(&folded_tree, path));
            }
        }

        repo.m_commit_id = status.megamerge_commit_id;
        repo.m_tree = folded_tree;
        repo.mm_wc_seen = new_wc.clone();
        repo.mm_wc_disk = new_wc;
        tc.event("ResolveConflictInM");
    }

    /// Routes `M..=@` across ALL touched project repositories onto a chosen
    /// included `Root` run, enforcing all-or-nothing multi-repo preflight!
    #[rule(weight = 4)]
    fn move_to_run(&mut self, tc: TestCase) {
        let candidates: Vec<usize> = self
            .open_runs()
            .into_iter()
            .filter(|&idx| self.runs[idx].included)
            .collect();
        tc.assume(!candidates.is_empty());
        let target_idx = tc.draw(gs::sampled_from(candidates));
        let target_id = self.runs[target_idx].id.clone();
        let included = self.included_run_ids();

        // Phase 1: preflight every repository and check against model prediction.
        let mut expected_merged: Vec<Option<Tree>> =
            Vec::with_capacity(self.repos.len());
        let mut any_conflicted = false;
        let mut any_clean = false;

        for repo_idx in 0..self.repos.len() {
            self.model_snapshot_mm(&tc, repo_idx);
            let repo = &self.repos[repo_idx];
            let rstate = &self.runs[target_idx].per_repo[repo_idx];
            let head_idx = rstate.head_index();
            let target_base_idx = if rstate.headed
                && !is_commit_ancestor(&repo.commits, head_idx, repo.trunk)
            {
                head_idx
            } else {
                repo.trunk
            };
            let target_base_tree = &repo.commits[target_base_idx].tree;

            let preflight = repo
                .checkout
                .preflight_move_to_run(
                    &self.project,
                    &repo.mm_dir,
                    &target_id,
                    &included,
                    None,
                )
                .unwrap();

            if repo.mm_wc_seen == repo.m_tree {
                assert!(
                    matches!(preflight, MoveToRunPreflight::Empty { .. }),
                    "expected Empty preflight in {}, got {preflight:?}",
                    repo.label
                );
                expected_merged.push(None);
                continue;
            }

            let merged =
                rebase_tree(target_base_tree, &repo.m_tree, &repo.mm_wc_seen);
            let mut new_conflicts = Vec::new();
            for path in PATHS {
                let after = get(&merged, path);
                let before = get(target_base_tree, path);
                if after.value().is_none() && after != before {
                    new_conflicts.push(path.to_owned());
                }
            }
            new_conflicts.sort();

            if !new_conflicts.is_empty() {
                assert!(
                    matches!(
                        preflight,
                        MoveToRunPreflight::Conflicted { ref paths, .. }
                            if paths == &new_conflicts
                    ),
                    "expected Conflicted({new_conflicts:?}) in {}, got {preflight:?}",
                    repo.label
                );
                any_conflicted = true;
                expected_merged.push(None);
            } else {
                assert!(
                    matches!(preflight, MoveToRunPreflight::Clean { .. }),
                    "expected Clean preflight in {}, got {preflight:?}",
                    repo.label
                );
                any_clean = true;
                expected_merged.push(Some(merged));
            }
        }

        if any_conflicted {
            if any_clean {
                tc.event(
                    "MoveToRun 2-repo atomic abort on cross-repo conflict",
                );
            } else {
                // Also verify direct `move_megamerge_to_run` on a conflicting
                // repo refuses with zero mutation.
                for repo_idx in 0..self.repos.len() {
                    let repo = &self.repos[repo_idx];
                    if repo.mm_wc_seen == repo.m_tree {
                        continue;
                    }
                    let head_before = repo
                        .checkout
                        .head(&Head::Run(target_id.clone()))
                        .unwrap();
                    let target_dir =
                        self.runs[target_idx].per_repo[repo_idx].dir.clone();
                    let outcome = repo
                        .checkout
                        .move_megamerge_to_run(
                            &self.project,
                            &repo.mm_dir,
                            &target_id,
                            Some(&target_dir),
                            "fix: should conflict",
                            &included,
                            None,
                        )
                        .unwrap();
                    if matches!(outcome, MoveToRunOutcome::Conflicted { .. }) {
                        assert_eq!(
                            repo.checkout
                                .head(&Head::Run(target_id.clone()))
                                .unwrap(),
                            head_before
                        );
                        tc.event("MoveToRun single-repo conflict refused");
                        break;
                    }
                }
            }
            return;
        }

        if !any_clean {
            tc.event("MoveToRun (empty)");
            return;
        }

        // Phase 2: all touched repos are clean -> apply across every touched repo.
        for (repo_idx, maybe_merged) in expected_merged.into_iter().enumerate()
        {
            let Some(merged_tree) = maybe_merged else {
                continue;
            };
            let target_dir =
                self.runs[target_idx].per_repo[repo_idx].dir.clone();
            // Snapshot target run's disk edits in model as `move_megamerge_to_run` does.
            {
                let rstate = &mut self.runs[target_idx].per_repo[repo_idx];
                let mut snapped = rstate.wc_disk.clone();
                retain_same_materializations(
                    &tc,
                    &rstate.wc_seen,
                    &mut snapped,
                );
                rstate.wc_seen = snapped;
            }

            let outcome = self.repos[repo_idx]
                .checkout
                .move_megamerge_to_run(
                    &self.project,
                    &self.repos[repo_idx].mm_dir,
                    &target_id,
                    Some(&target_dir),
                    "feat: routed from workspace",
                    &included,
                    None,
                )
                .unwrap();
            let MoveToRunOutcome::Moved {
                commit_id,
                change_id,
                status,
                ..
            } = outcome
            else {
                panic!("preflight was Clean, expected Moved, got {outcome:?}");
            };

            let (target_base_idx, old_wc_parent_idx) = {
                let repo = &self.repos[repo_idx];
                let rstate = &self.runs[target_idx].per_repo[repo_idx];
                let head_idx = rstate.head_index();
                let base_idx = if rstate.headed
                    && !is_commit_ancestor(&repo.commits, head_idx, repo.trunk)
                {
                    head_idx
                } else {
                    repo.trunk
                };
                (base_idx, head_idx)
            };
            let old_wc_parent_tree =
                self.repos[repo_idx].commits[old_wc_parent_idx].tree.clone();
            let minted_idx = self.repos[repo_idx].commits.len();
            self.repos[repo_idx].commits.push(ModelCommit {
                commit_id,
                change_id: Some(change_id),
                parent: Some(target_base_idx),
                tree: merged_tree.clone(),
                abandoned: false,
            });

            {
                let rstate = &mut self.runs[target_idx].per_repo[repo_idx];
                if target_base_idx == self.repos[repo_idx].trunk
                    && rstate.stack.is_empty()
                {
                    rstate.base = target_base_idx;
                }
                rstate.stack.push(minted_idx);
                rstate.headed = true;
                rstate.wc_seen = rebase_tree(
                    &merged_tree,
                    &old_wc_parent_tree,
                    &rstate.wc_seen,
                );
                rstate.wc_disk = rstate.wc_seen.clone();
            }

            let (desired_parents, active_runs) =
                self.desired_m_parents_in(repo_idx);
            let repo = &mut self.repos[repo_idx];
            let old_base = repo.m_base_tree.clone();
            let new_base =
                model_merge_commit_trees(&repo.commits, &desired_parents);
            let allow_semantic = !repo.m_semantic_runs.is_empty()
                && repo.m_semantic_runs.iter().all(|r| active_runs.contains(r));
            let (new_m_tree, kept_semantic) = model_recompute_m_tree(
                &old_base,
                &new_base,
                &repo.m_tree,
                allow_semantic,
            );
            if !kept_semantic {
                repo.m_semantic_runs.clear();
            }
            repo.m_commit_id = status.megamerge_commit_id;
            repo.m_parent_commits = desired_parents;
            repo.m_base_tree = new_base;
            repo.m_tree = new_m_tree.clone();
            repo.user_stack.clear();
            repo.mm_wc_seen = new_m_tree.clone();
            repo.mm_wc_disk = new_m_tree;
        }
        tc.event("MoveToRun (moved)");
    }

    /// Extracts `M..=@` into a brand-new `Root` run off `main`, or verifies
    /// `DependsOnRuns` refusal when the edits depend on an active sibling run.
    #[rule(weight = 3)]
    fn extract_to_new_run(&mut self, tc: TestCase) {
        tc.assume(self.runs.len() < MAX_RUNS);
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        self.model_snapshot_mm(&tc, repo_idx);

        let new_idx = self.runs.len();
        let name = format!("r{new_idx}");
        let new_id = RunId(name.as_str().into());
        let new_ws_dir = self.repos[repo_idx].checkout.workspace_dir(&name);
        let included = self.included_run_ids();

        let trunk_idx = self.repos[repo_idx].trunk;
        let trunk_tree = self.repos[repo_idx].commits[trunk_idx].tree.clone();
        let m_tree = self.repos[repo_idx].m_tree.clone();
        let wc_tree = self.repos[repo_idx].mm_wc_seen.clone();

        let outcome = self.repos[repo_idx]
            .checkout
            .extract_megamerge_to_new_run(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &new_id,
                &name,
                &new_ws_dir,
                "feat: extracted run",
                &included,
                None,
            )
            .unwrap();

        if wc_tree == m_tree {
            assert!(matches!(outcome, ExtractToRunOutcome::Empty { .. }));
            tc.event("ExtractToNewRun (empty)");
            return;
        }

        let extracted = rebase_tree(&trunk_tree, &m_tree, &wc_tree);
        let expected_conflicts = conflicts(&extracted);
        if !expected_conflicts.is_empty() {
            let mut expected_runs = BTreeSet::new();
            let repo = &self.repos[repo_idx];
            for (run_idx, head_idx) in self.active_parent_runs_in(repo_idx) {
                let lca = tree_lca(&repo.commits, &[repo.trunk], head_idx);
                let base_t = &repo.commits[lca].tree;
                let head_t = &repo.commits[head_idx].tree;
                for cpath in &expected_conflicts {
                    let sp =
                        PATHS.iter().copied().find(|p| p == cpath).unwrap();
                    if get(base_t, sp) != get(head_t, sp)
                        && get(&trunk_tree, sp) != get(head_t, sp)
                    {
                        expected_runs.insert(self.runs[run_idx].id.clone());
                    }
                }
            }
            if expected_runs.is_empty() {
                for (run_idx, head_idx) in self.active_parent_runs_in(repo_idx)
                {
                    let lca = tree_lca(&repo.commits, &[repo.trunk], head_idx);
                    let base_t = &repo.commits[lca].tree;
                    let head_t = &repo.commits[head_idx].tree;
                    for cpath in &expected_conflicts {
                        let sp =
                            PATHS.iter().copied().find(|p| p == cpath).unwrap();
                        if get(base_t, sp) != get(head_t, sp) {
                            expected_runs.insert(self.runs[run_idx].id.clone());
                        }
                    }
                }
            }
            let expected_runs: Vec<RunId> = expected_runs.into_iter().collect();
            assert_eq!(
                outcome,
                ExtractToRunOutcome::DependsOnRuns {
                    paths: expected_conflicts,
                    runs: expected_runs,
                },
                "DependsOnRuns mismatch"
            );
            assert!(!new_ws_dir.exists());
            tc.event("ExtractToNewRun (DependsOnRuns)");
            return;
        }

        let ExtractToRunOutcome::Extracted {
            commit_id,
            change_id,
            status,
            ..
        } = outcome
        else {
            panic!("expected Extracted, got {outcome:?}");
        };

        let minted_idx = self.repos[repo_idx].commits.len();
        self.repos[repo_idx].commits.push(ModelCommit {
            commit_id: commit_id.clone(),
            change_id: Some(change_id),
            parent: Some(trunk_idx),
            tree: extracted.clone(),
            abandoned: false,
        });

        let mut per_repo = Vec::with_capacity(self.repos.len());
        for (idx, repo) in self.repos.iter().enumerate() {
            if idx == repo_idx {
                let vcs =
                    block_on_io(Vcs::open(&new_ws_dir, Identity::default()))
                        .unwrap();
                per_repo.push(RunRepoState {
                    ws_name: name.clone(),
                    dir: new_ws_dir.clone(),
                    vcs,
                    stack: vec![minted_idx],
                    base: trunk_idx,
                    wc_disk: extracted.clone(),
                    wc_seen: extracted.clone(),
                    headed: true,
                });
            } else {
                let other_trunk_id = repo.commits[repo.trunk].commit_id.clone();
                let other_trunk_tree = repo.commits[repo.trunk].tree.clone();
                let vcs = repo
                    .checkout
                    .add_workspace(&name, &other_trunk_id)
                    .unwrap();
                let dir = repo.checkout.workspace_dir(&name);
                per_repo.push(RunRepoState {
                    ws_name: name.clone(),
                    dir,
                    vcs,
                    stack: Vec::new(),
                    base: repo.trunk,
                    wc_disk: other_trunk_tree.clone(),
                    wc_seen: other_trunk_tree,
                    headed: false,
                });
            }
        }
        self.runs.push(ModelRun {
            id: new_id,
            state: RunState::Open,
            included: true,
            per_repo,
        });

        let (desired_parents, active_runs) =
            self.desired_m_parents_in(repo_idx);
        let repo = &mut self.repos[repo_idx];
        let old_base = repo.m_base_tree.clone();
        let new_base =
            model_merge_commit_trees(&repo.commits, &desired_parents);
        let allow_semantic = !repo.m_semantic_runs.is_empty()
            && repo.m_semantic_runs.iter().all(|r| active_runs.contains(r));
        let (new_m_tree, kept_semantic) = model_recompute_m_tree(
            &old_base,
            &new_base,
            &repo.m_tree,
            allow_semantic,
        );
        if !kept_semantic {
            repo.m_semantic_runs.clear();
        }
        repo.m_commit_id = status.megamerge_commit_id;
        repo.m_parent_commits = desired_parents;
        repo.m_base_tree = new_base;
        repo.m_tree = new_m_tree.clone();
        repo.user_stack.clear();
        repo.mm_wc_seen = new_m_tree.clone();
        repo.mm_wc_disk = new_m_tree;

        tc.event("ExtractToNewRun (extracted)");
    }

    /// Advances `origin/main` and fetches into the checkout (`UpdateFrom::Clone`),
    /// then refreshes `M`.
    #[rule(weight = 2)]
    fn fetch_advance_main(&mut self, tc: TestCase) {
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let edits = tc.draw(non_empty_edits());

        let new_trunk_idx = {
            let repo = &mut self.repos[repo_idx];
            let prev_tree = repo.commits[repo.upstream].tree.clone();
            let next_tree =
                write_disk_edits(&tc, &repo.src_dir, &prev_tree, &edits);
            git(&repo.src_dir, &["add", "-A"]);
            git(
                &repo.src_dir,
                &["commit", "--quiet", "--allow-empty", "-m", "origin advance"],
            );
            let head_hex = git(&repo.src_dir, &["rev-parse", "HEAD"]);
            let updated = repo
                .checkout
                .update(UpdateFrom::Clone(&repo.src_dir))
                .unwrap();
            assert_eq!(updated.after, head_hex);

            let idx = repo.commits.len();
            repo.commits.push(ModelCommit {
                commit_id: head_hex,
                change_id: None,
                parent: Some(repo.upstream),
                tree: next_tree,
                abandoned: false,
            });
            repo.upstream = idx;
            repo.trunk = idx;
            idx
        };
        let _ = new_trunk_idx;
        tc.event("FetchAdvanceMain");
        self.refresh_repo(&tc, repo_idx);
    }

    /// Rebases clean idle arms onto `main` while leaving conflicting or
    /// non-idle arms untouched on their prior base.
    #[rule(weight = 2)]
    fn update_all_from_main(&mut self, tc: TestCase) {
        let repo_idx =
            tc.draw(gs::integers::<usize>().max_value(self.repos.len() - 1));
        let open = self.open_runs();
        let mut idle_indices = Vec::new();
        let mut idle_ids = Vec::new();
        for run_idx in open {
            if tc.draw(gs::weighted_booleans(0.8)) {
                idle_indices.push(run_idx);
                idle_ids.push(self.runs[run_idx].id.clone());
            }
        }

        // Snapshot idle workspaces' disk changes in the model, matching
        // `update_megamerge_from_main`.
        for &run_idx in &idle_indices {
            let rstate = &mut self.runs[run_idx].per_repo[repo_idx];
            let mut snapped = rstate.wc_disk.clone();
            retain_same_materializations(&tc, &rstate.wc_seen, &mut snapped);
            rstate.wc_seen = snapped;
        }
        self.model_snapshot_mm(&tc, repo_idx);

        let trunk_idx = self.repos[repo_idx].trunk;
        let trunk_tree = self.repos[repo_idx].commits[trunk_idx].tree.clone();
        let mut expected_rebased = Vec::new();
        let mut expected_conflicted = Vec::new();

        for &run_idx in &idle_indices {
            let rstate = &self.runs[run_idx].per_repo[repo_idx];
            if !rstate.headed || rstate.stack.is_empty() {
                continue;
            }
            let head_idx = rstate.head_index();
            if is_commit_ancestor(
                &self.repos[repo_idx].commits,
                head_idx,
                trunk_idx,
            ) {
                continue;
            }
            let root_idx = rstate.stack[0];
            if is_commit_ancestor(
                &self.repos[repo_idx].commits,
                trunk_idx,
                root_idx,
            ) {
                continue;
            }

            let mut prev_old =
                self.repos[repo_idx].commits[rstate.base].tree.clone();
            let mut prev_new = trunk_tree.clone();
            let mut simulated_trees = Vec::with_capacity(rstate.stack.len());
            let mut new_conflicts = BTreeSet::new();
            for &c_idx in &rstate.stack {
                let old_c = self.repos[repo_idx].commits[c_idx].tree.clone();
                let old_c_conflicts: BTreeSet<String> =
                    conflicts(&old_c).into_iter().collect();
                let rebased_c = rebase_tree(&prev_new, &prev_old, &old_c);
                for path in conflicts(&rebased_c) {
                    if !old_c_conflicts.contains(&path) {
                        new_conflicts.insert(path);
                    }
                }
                simulated_trees.push(rebased_c.clone());
                prev_old = old_c;
                prev_new = rebased_c;
            }

            if !new_conflicts.is_empty() {
                expected_conflicted.push((
                    self.runs[run_idx].id.clone(),
                    new_conflicts.into_iter().collect::<Vec<_>>(),
                ));
            } else {
                expected_rebased.push((run_idx, simulated_trees));
            }
        }

        let included = self.included_run_ids();
        let outcome = self.repos[repo_idx]
            .checkout
            .update_megamerge_from_main(
                &self.project,
                &self.repos[repo_idx].mm_dir,
                &idle_ids,
                &included,
            )
            .unwrap();

        let expected_rebased_ids: Vec<RunId> = expected_rebased
            .iter()
            .map(|&(idx, _)| self.runs[idx].id.clone())
            .collect();
        assert_eq!(outcome.rebased_runs, expected_rebased_ids);
        assert_eq!(outcome.conflicted_runs, expected_conflicted);

        for (run_idx, new_trees) in expected_rebased {
            let run_id = self.runs[run_idx].id.clone();
            let new_head_hex = self.repos[repo_idx]
                .checkout
                .head(&Head::Run(run_id))
                .unwrap()
                .unwrap();
            let stack_changes =
                self.repos[repo_idx].checkout.stack(&new_head_hex).unwrap();
            let rstate = &mut self.runs[run_idx].per_repo[repo_idx];
            assert_eq!(stack_changes.len(), rstate.stack.len());

            let old_head_tree = self.repos[repo_idx].commits
                [rstate.head_index()]
            .tree
            .clone();
            let mut parent_idx = trunk_idx;
            let mut new_stack = Vec::with_capacity(rstate.stack.len());
            for ((&c_idx, tree), change) in rstate
                .stack
                .iter()
                .zip(new_trees.iter())
                .zip(stack_changes.iter())
            {
                let old_change_id =
                    self.repos[repo_idx].commits[c_idx].change_id.clone();
                assert_eq!(
                    old_change_id.as_deref(),
                    Some(change.change_id.as_str()),
                    "UpdateAllFromMain must preserve run commit ChangeId"
                );
                self.repos[repo_idx].commits[c_idx].abandoned = true;
                let new_idx = self.repos[repo_idx].commits.len();
                self.repos[repo_idx].commits.push(ModelCommit {
                    commit_id: change.commit_id.clone(),
                    change_id: old_change_id,
                    parent: Some(parent_idx),
                    tree: tree.clone(),
                    abandoned: false,
                });
                new_stack.push(new_idx);
                parent_idx = new_idx;
            }
            rstate.stack = new_stack;
            rstate.base = trunk_idx;
            let new_head_tree = new_trees.last().unwrap().clone();
            rstate.wc_seen =
                rebase_tree(&new_head_tree, &old_head_tree, &rstate.wc_seen);
            rstate.wc_disk = rstate.wc_seen.clone();
        }

        // Update model's `M` and `M..=@` for `repo_idx`.
        let (desired_parents, active_runs) =
            self.desired_m_parents_in(repo_idx);
        let repo = &mut self.repos[repo_idx];
        let old_m_tree = repo.m_tree.clone();
        let old_base = repo.m_base_tree.clone();
        let new_base =
            model_merge_commit_trees(&repo.commits, &desired_parents);
        let allow_semantic = !repo.m_semantic_runs.is_empty()
            && repo.m_semantic_runs.iter().all(|r| active_runs.contains(r));
        let (new_m_tree, kept_semantic) = model_recompute_m_tree(
            &old_base,
            &new_base,
            &old_m_tree,
            allow_semantic,
        );
        if !kept_semantic {
            repo.m_semantic_runs.clear();
        }
        if repo.m_parent_commits != desired_parents || new_m_tree != old_m_tree
        {
            let mut prev_old = old_m_tree;
            let mut prev_new = new_m_tree.clone();
            for commit_tree in &mut repo.user_stack {
                let old_c = commit_tree.clone();
                *commit_tree = rebase_tree(&prev_new, &prev_old, &old_c);
                prev_old = old_c;
                prev_new = commit_tree.clone();
            }
            let old_wc = repo.mm_wc_seen.clone();
            repo.mm_wc_seen = rebase_tree(&prev_new, &prev_old, &old_wc);
            repo.mm_wc_disk = repo.mm_wc_seen.clone();
            repo.m_commit_id = outcome.status.megamerge_commit_id;
            repo.m_parent_commits = desired_parents;
            repo.m_base_tree = new_base;
            repo.m_tree = new_m_tree;
        }
        tc.event("UpdateAllFromMain");
    }

    /// Simulates a `Root` run's pull request merging on GitHub (`origin/main`
    /// advances with the run's replayed commits, then the run detaches and
    /// closes).
    #[rule(weight = 2)]
    fn merge_run_on_origin(&mut self, tc: TestCase) {
        let candidates: Vec<usize> = self
            .open_runs()
            .into_iter()
            .filter(|&run_idx| {
                // Must have at least 1 commit in some repo, and replay cleanly
                // onto trunk in every repo where it has commits.
                let mut any_commits = false;
                for (repo_idx, repo) in self.repos.iter().enumerate() {
                    let rstate = &self.runs[run_idx].per_repo[repo_idx];
                    if !rstate.headed || rstate.stack.is_empty() {
                        continue;
                    }
                    any_commits = true;
                    let trunk_tree = &repo.commits[repo.trunk].tree;
                    let base_tree = &repo.commits[rstate.base].tree;
                    let head_tree = &repo.commits[rstate.head_index()].tree;
                    let merged = rebase_tree(trunk_tree, base_tree, head_tree);
                    if !conflicts(&merged).is_empty() {
                        return false;
                    }
                }
                any_commits
            })
            .collect();
        tc.assume(!candidates.is_empty());
        let run_idx = tc.draw(gs::sampled_from(candidates));

        // Advance `origin/main` in each repo where `run_idx` had commits.
        for (repo_idx, repo) in self.repos.iter_mut().enumerate() {
            let rstate = &self.runs[run_idx].per_repo[repo_idx];
            if rstate.headed && !rstate.stack.is_empty() {
                let trunk_tree = repo.commits[repo.trunk].tree.clone();
                let base_tree = repo.commits[rstate.base].tree.clone();
                let head_tree = repo.commits[rstate.head_index()].tree.clone();
                let merged_tree =
                    rebase_tree(&trunk_tree, &base_tree, &head_tree);
                let edits: Vec<(&'static str, Val)> = PATHS
                    .iter()
                    .map(|&p| (p, get(&merged_tree, p).value().unwrap()))
                    .collect();
                let _ =
                    write_disk_edits(&tc, &repo.src_dir, &trunk_tree, &edits);
                git(&repo.src_dir, &["add", "-A"]);
                git(
                    &repo.src_dir,
                    &[
                        "commit",
                        "--quiet",
                        "--allow-empty",
                        "-m",
                        "merge PR on origin",
                    ],
                );
                let head_hex = git(&repo.src_dir, &["rev-parse", "HEAD"]);
                repo.checkout
                    .update(UpdateFrom::Clone(&repo.src_dir))
                    .unwrap();
                let idx = repo.commits.len();
                repo.commits.push(ModelCommit {
                    commit_id: head_hex,
                    change_id: None,
                    parent: Some(repo.upstream),
                    tree: merged_tree,
                    abandoned: false,
                });
                repo.upstream = idx;
                repo.trunk = idx;
            }
        }

        let dropping_id = self.runs[run_idx].id.clone();
        self.runs[run_idx].state = RunState::Merged;
        self.refresh_all(&tc);

        for (repo_idx, repo) in self.repos.iter().enumerate() {
            let ws_name = &self.runs[run_idx].per_repo[repo_idx].ws_name;
            repo.checkout.forget_workspace(ws_name).unwrap();
            repo.checkout
                .remove_head(&Head::Run(dropping_id.clone()))
                .unwrap();
        }
        tc.event("MergeRunOnOrigin");
    }

    /// Drops a `Root` run using detach-before-abandon so `M` never descends
    /// from an abandoned commit or gains duplicate `main` parents.
    #[rule(weight = 2)]
    fn drop_run(&mut self, tc: TestCase) {
        let open = self.open_runs();
        tc.assume(!open.is_empty());
        let run_idx = tc.draw(gs::sampled_from(open));
        let dropping_id = self.runs[run_idx].id.clone();

        // Mark dropped and detach from `M` BEFORE `abandon_beyond`.
        self.runs[run_idx].state = RunState::Dropped;
        let remaining = self.included_run_ids();
        for repo_idx in 0..self.repos.len() {
            self.model_snapshot_mm(&tc, repo_idx);
            let (desired_parents, active_runs) =
                self.desired_m_parents_in(repo_idx);
            let repo = &mut self.repos[repo_idx];
            let old_m_tree = repo.m_tree.clone();
            let old_base = repo.m_base_tree.clone();
            let new_base =
                model_merge_commit_trees(&repo.commits, &desired_parents);
            let allow_semantic = !repo.m_semantic_runs.is_empty()
                && repo.m_semantic_runs.iter().all(|r| active_runs.contains(r));
            let (new_m_tree, kept_semantic) = model_recompute_m_tree(
                &old_base,
                &new_base,
                &old_m_tree,
                allow_semantic,
            );
            if !kept_semantic {
                repo.m_semantic_runs.clear();
            }

            let status = repo
                .checkout
                .detach_run_from_megamerge(
                    &self.project,
                    &repo.mm_dir,
                    &dropping_id,
                    &remaining,
                )
                .unwrap()
                .expect("megamerge workspace exists");

            if repo.m_parent_commits != desired_parents
                || new_m_tree != old_m_tree
            {
                let mut prev_old = old_m_tree;
                let mut prev_new = new_m_tree.clone();
                for commit_tree in &mut repo.user_stack {
                    let old_c = commit_tree.clone();
                    *commit_tree = rebase_tree(&prev_new, &prev_old, &old_c);
                    prev_old = old_c;
                    prev_new = commit_tree.clone();
                }
                let old_wc = repo.mm_wc_seen.clone();
                repo.mm_wc_seen = rebase_tree(&prev_new, &prev_old, &old_wc);
                repo.mm_wc_disk = repo.mm_wc_seen.clone();
                repo.m_commit_id = status.megamerge_commit_id;
                repo.m_parent_commits = desired_parents;
                repo.m_base_tree = new_base;
                repo.m_tree = new_m_tree;
            }

            let rstate = &self.runs[run_idx].per_repo[repo_idx];
            if let Some(head_hex) =
                repo.checkout.head(&Head::Run(dropping_id.clone())).unwrap()
            {
                let trunk_hex = repo.commits[repo.trunk].commit_id.clone();
                let mut keeps = vec![trunk_hex];
                // Keep any ancestor shared with an earlier trunk commit too.
                keeps.push(repo.commits[rstate.base].commit_id.clone());
                let keep_refs: Vec<&str> =
                    keeps.iter().map(String::as_str).collect();
                repo.checkout.abandon_beyond(&keep_refs, &head_hex).unwrap();
                for &c_idx in &rstate.stack {
                    repo.commits[c_idx].abandoned = true;
                }
            }
            repo.checkout.forget_workspace(&rstate.ws_name).unwrap();
            repo.checkout
                .remove_head(&Head::Run(dropping_id.clone()))
                .unwrap();
        }
        tc.event("DropRun");
    }

    #[invariant(always_run)]
    fn check_all_layer_1_invariants(&mut self, _tc: TestCase) {
        self.check_op_logs("megamerge state machine");
        let included = self.included_run_ids();

        for repo_idx in 0..self.repos.len() {
            let expected_active = self.active_parent_runs_in(repo_idx);
            let desired_parents = self.desired_m_parents_in(repo_idx).0;
            let repo = &mut self.repos[repo_idx];
            let label = &repo.label;

            // Invariant 3: Read-only `main`.
            assert_eq!(
                repo.checkout.trunk().unwrap(),
                repo.commits[repo.trunk].commit_id,
                "{label}: local main must only move on fetch"
            );

            // `Head::Megamerge` and `refs/heiko/megamerge/<project>` match `M`,
            // never leaking into Git branches or run heads.
            assert_eq!(
                repo.checkout
                    .head(&Head::Megamerge(self.project.clone()))
                    .unwrap(),
                Some(repo.m_commit_id.clone()),
                "{label}: Head::Megamerge"
            );
            assert_eq!(
                common::git_refs(&repo.checkout, MEGAMERGE_HEAD_PREFIX),
                BTreeMap::from([(
                    format!("{MEGAMERGE_HEAD_PREFIX}{}", self.project.0),
                    repo.m_commit_id.clone(),
                )]),
                "{label}: refs/heiko/megamerge/*"
            );
            assert!(
                repo.checkout
                    .run_heads()
                    .unwrap()
                    .iter()
                    .all(|h| h.starts_with(RUN_HEAD_PREFIX)),
                "{label}: run_heads must never include megamerge refs"
            );
            assert!(
                !repo
                    .checkout
                    .workspaces()
                    .unwrap()
                    .contains(&megamerge_workspace_name(&self.project)),
                "{label}: megamerge workspace must stay out of run workspaces"
            );
            common::assert_no_run_branches(&repo.checkout);

            // Invariant 1, 5, 6: Exact disk & tree match for `M` and `megamerge@`.
            check_disk_matches_tree(
                &repo.mm_dir,
                &repo.mm_wc_disk,
                &format!("{label} megamerge disk"),
            );
            assert_eq!(
                repo.checkout.conflicts(&repo.m_commit_id).unwrap(),
                conflicts(&repo.m_tree),
                "{label}: M conflict paths"
            );
            if conflicts(&repo.m_tree).is_empty() {
                for path in PATHS {
                    let got = repo
                        .checkout
                        .file_at(&repo.m_commit_id, path)
                        .unwrap()
                        .map(|(b, _)| b);
                    let want = get(&repo.m_tree, path)
                        .value()
                        .unwrap()
                        .map(|s| s.as_bytes().to_vec());
                    assert_eq!(got, want, "{label}: M store content on {path}");
                }
            }

            let mm_wc_hex = repo
                .checkout
                .workspace_head(&megamerge_workspace_name(&self.project))
                .unwrap()
                .expect("megamerge workspace head");
            assert_eq!(
                repo.checkout.conflicts(&mm_wc_hex).unwrap(),
                conflicts(&repo.mm_wc_seen),
                "{label}: megamerge@ snapshotted conflicts"
            );

            // Colocated Git `HEAD` points at `M` whenever `M..@` has no intermediate
            // user commits.
            if repo.user_stack.is_empty() {
                let git_repo = gix::open(&repo.mm_dir).unwrap();
                assert_eq!(
                    git_repo.head_id().unwrap().to_string(),
                    repo.m_commit_id,
                    "{label}: colocated Git HEAD must track M"
                );
            }

            // Invariant 1 & 2 & 8: Every open `Root` run is isolated, matches
            // its own disk tree, and NEVER has `M` as an ancestor (PR purity).
            for (run_idx, run) in self.runs.iter().enumerate() {
                let rstate = &run.per_repo[repo_idx];
                if run.state == RunState::Open {
                    check_disk_matches_tree(
                        &rstate.dir,
                        &rstate.wc_disk,
                        &format!("{label} run {}", run.id.0),
                    );
                    if rstate.headed {
                        let head_hex = repo
                            .checkout
                            .head(&Head::Run(run.id.clone()))
                            .unwrap()
                            .expect("headed open run has Head::Run");
                        assert_eq!(
                            head_hex,
                            repo.commits[rstate.head_index()].commit_id,
                            "{label}: Head::Run({})",
                            run.id.0
                        );
                        assert!(
                            !repo
                                .checkout
                                .is_ancestor(&repo.m_commit_id, &head_hex)
                                .unwrap(),
                            "{label}: PR purity violated — M is ancestor of run {}",
                            run.id.0
                        );
                    }
                } else {
                    assert_eq!(
                        repo.checkout.head(&Head::Run(run.id.clone())).unwrap(),
                        None,
                        "{label}: closed run {} still has Head::Run",
                        run_idx
                    );
                }
            }

            // Invariant 7: Double-refresh idempotency when no un-snapshotted
            // disk bytes are pending in `mm_dir`, and exact `MegamergeStatus`
            // verification.
            let expected_parents: Vec<(RunId, String)> = expected_active
                .iter()
                .map(|&(r_idx, h_idx)| {
                    (
                        self.runs[r_idx].id.clone(),
                        repo.commits[h_idx].commit_id.clone(),
                    )
                })
                .collect();

            if repo.mm_wc_disk == repo.mm_wc_seen
                && repo.m_parent_commits == desired_parents
            {
                let repeat = repo
                    .checkout
                    .refresh_megamerge(&self.project, &repo.mm_dir, &included)
                    .unwrap();
                let ops_written = repo.log.new_ops();
                assert!(
                    ops_written.is_empty(),
                    "{label}: idempotent double refresh wrote {} ops",
                    ops_written.len()
                );
                assert_eq!(repeat.megamerge_commit_id, repo.m_commit_id);
                assert_eq!(repeat.megamerge_change_id, repo.m_change_id);
                assert_eq!(repeat.wc_commit_id, mm_wc_hex);
                assert_eq!(repeat.included_parents, expected_parents);
                assert_eq!(repeat.user_commits_above_m, repo.user_stack.len());
                let status_conflict_paths: Vec<String> =
                    repeat.conflicts.iter().map(|c| c.path.clone()).collect();
                assert_eq!(status_conflict_paths, conflicts(&repo.m_tree));
            }
        }
    }
}

#[hegel::test(
    test_cases = 25,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn megamerge_single_repo_behaves_like_the_model(tc: TestCase) {
    hegel::stateful::machine(MegamergeMachine::new(1))
        .steps(40)
        .run(tc);
}

#[hegel::test(
    test_cases = 20,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn megamerge_two_repo_project_behaves_like_the_model(tc: TestCase) {
    hegel::stateful::machine(MegamergeMachine::new(2))
        .steps(35)
        .run(tc);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn megamerge_behaves_like_the_model_nightly(tc: TestCase) {
    let repo_count = tc.draw(gs::sampled_from(vec![1_usize, 2_usize]));
    hegel::stateful::machine(MegamergeMachine::new(repo_count))
        .steps(50)
        .run(tc);
}
