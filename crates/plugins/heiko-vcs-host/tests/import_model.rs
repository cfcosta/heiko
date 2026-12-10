//! Importing and updating a checkout against its source
//! (`docs/reference/vcs.md`, "Checkouts"): a Git repository is built by
//! drawn `git` commands (commits, branches made, moved, deleted and
//! checked out, a detached `HEAD`, packed refs and objects), imported,
//! changed again and updated from. The oracle is `git` itself: the
//! source's branches and `HEAD` as `git` reports them, with trunk on
//! the branch `HEAD` named at the import.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::collections::BTreeMap;

use hegel::{Generator as _, TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_testing::{block_on, git::git};
use heiko_vcs_host::{CheckoutRepo, Head, Identity, UpdateFrom};

/// The head of the run that works beside the updates.
fn run_head() -> Head {
    Head::Run(RunId("run".into()))
}

const BRANCHES: [&str; 5] = ["main", "master", "trunk", "feature", "feat/x"];
/// jj's root commit, in a Git-backed repository.
const ROOT: &str = "0000000000000000000000000000000000000000";

/// Something done to the source.
#[derive(Debug, Clone, hegel::PrettyPrintable)]
enum Op {
    /// A commit on whatever `HEAD` is, writing `f.txt`.
    Commit(String),
    /// A branch at `HEAD`.
    Branch(String),
    Clone(String),
    Detach,
    Delete(String),
    /// Moves a branch to another's commit.
    Move(String, String),
    PackRefs,
    Gc,
}

#[hegel::composite]
fn op(tc: &TestCase) -> Op {
    let branch = || gs::sampled_from(BRANCHES.to_vec()).map(String::from);
    match tc.draw(gs::integers::<u8>().max_value(9)) {
        0..=3 => Op::Commit(tc.draw(
            gs::sampled_from(vec!["one", "two", "three"]).map(String::from),
        )),
        4 => Op::Branch(tc.draw(branch())),
        5 => Op::Clone(tc.draw(branch())),
        6 => Op::Detach,
        7 => Op::Delete(tc.draw(branch())),
        8 => Op::Move(tc.draw(branch()), tc.draw(branch())),
        _ => {
            if tc.draw(gs::booleans()) {
                Op::PackRefs
            } else {
                Op::Gc
            }
        }
    }
}

/// The source's state as `git` reports it.
struct Source {
    dir: std::path::PathBuf,
    commits: usize,
}

impl Source {
    fn branches(&self) -> BTreeMap<String, String> {
        git(
            &self.dir,
            &[
                "for-each-ref",
                "--format=%(refname:short) %(objectname)",
                "refs/heads/",
            ],
        )
        .lines()
        .map(|line| {
            let (name, id) = line.split_once(' ').unwrap();
            (name.to_owned(), id.to_owned())
        })
        .collect()
    }

    /// The branch `HEAD` names, if it names one (it may not exist yet).
    fn head_branch(&self) -> Option<String> {
        let text = std::fs::read_to_string(self.dir.join(".git/HEAD")).unwrap();
        text.trim()
            .strip_prefix("ref: refs/heads/")
            .map(str::to_owned)
    }

    fn has_head(&self) -> bool {
        heiko_testing::git::output(
            &self.dir,
            &["rev-parse", "--verify", "--quiet", "HEAD"],
        )
        .status
        .success()
    }

    /// Does `op`, when it makes sense in the source as it is.
    fn apply(&mut self, tc: &TestCase, op: &Op) {
        let branches = self.branches();
        let current = self.head_branch();
        let dir = self.dir.clone();
        match op {
            Op::Commit(text) => {
                self.commits += 1;
                std::fs::write(
                    dir.join("f.txt"),
                    format!("{text} {}\n", self.commits),
                )
                .unwrap();
                git(&dir, &["add", "-A"]);
                git(&dir, &["commit", "--quiet", "-m", text]);
                if current.is_none() {
                    tc.event("a commit on a detached HEAD");
                }
            }
            Op::Branch(name)
                if !branches.contains_key(name) && self.has_head() =>
            {
                git(&dir, &["branch", name]);
            }
            Op::Clone(name) if branches.contains_key(name) => {
                git(&dir, &["checkout", "--quiet", name]);
            }
            Op::Detach if self.has_head() => {
                git(&dir, &["checkout", "--quiet", "--detach"]);
            }
            Op::Delete(name)
                if branches.contains_key(name)
                    && current.as_ref() != Some(name) =>
            {
                git(&dir, &["branch", "--quiet", "-D", name]);
            }
            Op::Move(name, to)
                if branches.contains_key(name)
                    && branches.contains_key(to)
                    && current.as_ref() != Some(name) =>
            {
                git(&dir, &["branch", "--quiet", "-f", name, to]);
            }
            Op::PackRefs => {
                git(&dir, &["pack-refs", "--all"]);
            }
            Op::Gc => {
                git(&dir, &["gc", "--quiet"]);
            }
            _ => {}
        }
    }

    /// The trunk `vcs.md` promises: the branch `head` names (the
    /// source's `HEAD` at the import), else `main`, `master` or `trunk`,
    /// else the root commit.
    fn trunk(&self, head: Option<String>) -> String {
        let branches = self.branches();
        head.into_iter()
            .chain(["main", "master", "trunk"].map(String::from))
            .find_map(|name| branches.get(&name).cloned())
            .unwrap_or_else(|| ROOT.to_owned())
    }
}

/// The checkout holds the source's branches as bookmarks, on the same
/// commits, and its trunk is the one the reference promises, on the
/// branch `head` names.
fn check(checkout: &CheckoutRepo, source: &Source, head: Option<String>) {
    let branches = source.branches();
    let bookmarks: BTreeMap<String, String> = checkout
        .bookmarks("")
        .unwrap()
        .into_iter()
        .map(|name| {
            let id = checkout.bookmark(&name).unwrap().expect("a bookmark");
            (name, id)
        })
        .collect();
    assert_eq!(
        bookmarks, branches,
        "bookmarks against the source's branches"
    );
    assert_eq!(
        checkout.trunk().unwrap(),
        source.trunk(head.clone()),
        "trunk"
    );
    assert_eq!(checkout.default_branch(), head);
    // Every branch's files are readable at its commit.
    for id in branches.values() {
        let want = git(&source.dir, &["show", &format!("{id}:f.txt")]);
        let (got, _) = checkout.file_at(id, "f.txt").unwrap().unwrap();
        assert_eq!(String::from_utf8(got).unwrap().trim(), want);
    }
}

/// Every branch of the source becomes a bookmark on the same commit, the
/// trunk follows the rule in the reference, and an update brings in what
/// changed at the source (new commits, moved and deleted branches, a
/// new `HEAD`) while a run's workspace, commit and bookmark stay as they
/// were.
#[hegel::test(
    test_cases = 30,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn a_checkout_mirrors_its_source(tc: TestCase) {
    let initial = tc.draw(gs::sampled_from(BRANCHES.to_vec()));
    let before: Vec<Op> = tc.draw(gs::vecs(op()).max_size(8));
    let after: Vec<Op> = tc.draw(gs::vecs(op()).max_size(8));

    let home = tempfile::tempdir().unwrap();
    let mut source = Source {
        dir: home.path().join("src"),
        commits: 0,
    };
    std::fs::create_dir_all(&source.dir).unwrap();
    git(&source.dir, &["init", "--quiet", "-b", initial]);
    for op in &before {
        source.apply(&tc, op);
    }
    if source.branches().is_empty() {
        tc.event("an import with no branches");
    }
    if source.head_branch().is_none() {
        tc.event("an import with a detached HEAD");
    } else if source.trunk(source.head_branch()) != ROOT
        && !source
            .branches()
            .contains_key(&source.head_branch().unwrap())
    {
        tc.event("HEAD names a branch that is gone");
    }

    let checkout = heiko_vcs_host::CheckoutRepo::open_or_import(
        source.dir.to_str().unwrap(),
        home.path().join("p"),
        Identity::default(),
    )
    .unwrap();
    // The branch trunk follows: the one `HEAD` named at the import. An
    // update leaves it, whatever the clone has checked out since.
    let head = source.head_branch();
    check(&checkout, &source, head.clone());

    // A run works meanwhile, on the trunk as it was.
    let trunk = checkout.trunk().unwrap();
    let vcs = checkout.add_workspace("run", &trunk).unwrap();
    let run_dir = checkout.workspace_dir("run");
    std::fs::write(run_dir.join("run.txt"), "run\n").unwrap();
    let turn =
        block_on(vcs.commit_all("heiko: run 1 turn 1", run_head())).unwrap();
    let wc = checkout.workspace_head("run").unwrap();

    for op in &after {
        source.apply(&tc, op);
    }
    let updated = checkout.update(UpdateFrom::Clone(&source.dir)).unwrap();
    assert_eq!(updated.before, trunk);
    let want = source.trunk(head.clone());
    assert_eq!(updated.after, want);
    assert_eq!(updated.changed(), trunk != want);
    if updated.changed() {
        tc.event("an update moves the trunk");
    }
    if source.head_branch() != head {
        tc.event("an update from a clone on another branch");
    }
    check(&checkout, &source, head.clone());

    // The run is as it was.
    assert_eq!(
        checkout.head(&run_head()).unwrap(),
        Some(turn.commit_id.clone())
    );
    assert_eq!(checkout.workspace_head("run").unwrap(), wc);
    assert_eq!(checkout.workspaces().unwrap(), ["run"]);
    assert_eq!(
        checkout.parent_of(&turn.commit_id).unwrap().as_deref(),
        (trunk != ROOT).then_some(trunk.as_str())
    );
    assert_eq!(
        checkout.file_at(&turn.commit_id, "run.txt").unwrap(),
        Some((b"run\n".to_vec(), false))
    );
    assert_eq!(
        std::fs::read_to_string(run_dir.join("run.txt")).unwrap(),
        "run\n"
    );
    // It can go on working.
    std::fs::write(run_dir.join("run.txt"), "more\n").unwrap();
    let next =
        block_on(vcs.commit_all("heiko: run 1 turn 2", run_head())).unwrap();
    assert!(next.changed);
    assert_eq!(
        checkout.parent_of(&next.commit_id).unwrap(),
        Some(turn.commit_id)
    );

    // Opening again finds the same checkout, updated.
    let again = heiko_vcs_host::CheckoutRepo::open_or_import(
        "unused",
        home.path().join("p"),
        Identity::default(),
    )
    .unwrap();
    check(&again, &source, head);
}

/// Issue #27: Importing or cloning a repository with submodules (gitlink /
/// `.gitmodules`) or Git LFS (`filter=lfs` / `.lfsconfig`) fails with a clear
/// error and publishes nothing to the destination.
#[test]
fn import_and_clone_refuse_submodules_and_lfs() {
    use heiko_vcs_host::VcsError;

    let home = tempfile::tempdir().unwrap();

    // 1. Submodule (gitlink + .gitmodules).
    let sub = home.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    git(&sub, &["init", "--quiet", "-b", "main"]);
    std::fs::write(sub.join("s.txt"), "sub\n").unwrap();
    git(&sub, &["add", "s.txt"]);
    git(&sub, &["commit", "--quiet", "-m", "sub"]);
    let sub_sha = git(&sub, &["rev-parse", "HEAD"]);

    let with_sub = home.path().join("with-sub");
    std::fs::create_dir_all(&with_sub).unwrap();
    git(&with_sub, &["init", "--quiet", "-b", "main"]);
    std::fs::write(
        with_sub.join(".gitmodules"),
        "[submodule \"libs/sub\"]\n\tpath = libs/sub\n\turl = ../sub\n",
    )
    .unwrap();
    git(&with_sub, &["add", ".gitmodules"]);
    git(
        &with_sub,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{sub_sha},libs/sub"),
        ],
    );
    git(&with_sub, &["commit", "--quiet", "-m", "add submodule"]);

    let sub_import_dest = home.path().join("dest-sub-import");
    let err = CheckoutRepo::import(
        with_sub.to_str().unwrap(),
        &sub_import_dest,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::Submodules { .. }),
        "expected Submodules error on import, got {err:?}"
    );
    assert!(!sub_import_dest.exists());

    let sub_clone_dest = home.path().join("dest-sub-clone");
    let err = CheckoutRepo::clone(
        &format!("file://{}", with_sub.display()),
        None,
        &sub_clone_dest,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::Submodules { .. }),
        "expected Submodules error on clone, got {err:?}"
    );
    assert!(!sub_clone_dest.exists());

    // 2. Git LFS (`filter=lfs` in `.gitattributes`).
    let with_lfs = home.path().join("with-lfs");
    std::fs::create_dir_all(&with_lfs).unwrap();
    git(&with_lfs, &["init", "--quiet", "-b", "main"]);
    std::fs::write(with_lfs.join(".gitattributes"), "*.bin filter=lfs\n")
        .unwrap();
    git(&with_lfs, &["add", ".gitattributes"]);
    git(&with_lfs, &["commit", "--quiet", "-m", "add lfs"]);

    let lfs_import_dest = home.path().join("dest-lfs-import");
    let err = CheckoutRepo::import(
        with_lfs.to_str().unwrap(),
        &lfs_import_dest,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::Lfs { .. }),
        "expected Lfs error on import, got {err:?}"
    );
    assert!(!lfs_import_dest.exists());

    let lfs_clone_dest = home.path().join("dest-lfs-clone");
    let err = CheckoutRepo::clone(
        &format!("file://{}", with_lfs.display()),
        None,
        &lfs_clone_dest,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::Lfs { .. }),
        "expected Lfs error on clone, got {err:?}"
    );
    assert!(!lfs_clone_dest.exists());
}

/// Issue #41: Occupied checkout destinations (existing checkout with unsaved
/// run files, or foreign nonempty directory) are refused without deleting any
/// contents, and failed clones never delete pre-existing files.
#[test]
fn occupied_checkout_destination_is_refused_without_deleting_contents() {
    use heiko_vcs_host::VcsError;

    let home = tempfile::tempdir().unwrap();
    let src = home.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "--quiet", "-b", "main"]);
    std::fs::write(src.join("a.txt"), "hello\n").unwrap();
    git(&src, &["add", "a.txt"]);
    git(&src, &["commit", "--quiet", "-m", "first"]);

    let root = home.path().join("checkout");
    let checkout =
        CheckoutRepo::import(src.to_str().unwrap(), &root, Identity::default())
            .unwrap();
    let trunk = checkout.trunk().unwrap();
    let run = checkout.add_workspace("run-1", &trunk).unwrap();
    std::fs::write(run.root().join("unsaved.txt"), "important\n").unwrap();
    std::fs::write(root.join("sentinel.txt"), "keep-me\n").unwrap();

    // Failing clone against occupied existing checkout must refuse and preserve everything.
    let err = CheckoutRepo::clone(
        "file:///no/such/repository",
        None,
        &root,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::InTheWay(_)),
        "expected InTheWay, got {err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(run.root().join("unsaved.txt")).unwrap(),
        "important\n"
    );
    assert_eq!(
        std::fs::read_to_string(root.join("sentinel.txt")).unwrap(),
        "keep-me\n"
    );
    assert!(CheckoutRepo::exists(&root));

    // Import against foreign nonempty directory must refuse without deleting.
    let foreign = home.path().join("foreign");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join("precious.txt"), "stay\n").unwrap();
    let err = CheckoutRepo::import(
        src.to_str().unwrap(),
        &foreign,
        Identity::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, VcsError::InTheWay(_)),
        "expected InTheWay, got {err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(foreign.join("precious.txt")).unwrap(),
        "stay\n"
    );
}

/// Issue #42: Imported checkouts materialize all objects from transitive Git
/// alternates (absolute, relative, nested, `#` comments) without copying
/// `info/alternates`, remain operable after deleting the alternates, and fail
/// fast if a declared alternate is missing.
#[test]
fn import_and_update_materialize_git_alternates_independently() {
    let home = tempfile::tempdir().unwrap();

    // Base repo A.
    let repo_a = home.path().join("repo-a");
    std::fs::create_dir_all(&repo_a).unwrap();
    git(&repo_a, &["init", "--quiet", "-b", "main"]);
    std::fs::write(repo_a.join("a.txt"), "from-a\n").unwrap();
    git(&repo_a, &["add", "a.txt"]);
    git(&repo_a, &["commit", "--quiet", "-m", "commit-a"]);

    // Shared clone B (absolute alternate pointing to A's objects).
    let repo_b = home.path().join("repo-b");
    git(
        home.path(),
        &[
            "clone",
            "--quiet",
            "--shared",
            repo_a.to_str().unwrap(),
            repo_b.to_str().unwrap(),
        ],
    );
    std::fs::write(repo_b.join("b.txt"), "from-b\n").unwrap();
    git(&repo_b, &["add", "b.txt"]);
    git(&repo_b, &["commit", "--quiet", "-m", "commit-b"]);

    // Nested shared clone C with relative alternate + `#` comment pointing to B.
    let repo_c = home.path().join("repo-c");
    git(
        home.path(),
        &[
            "clone",
            "--quiet",
            "--shared",
            repo_b.to_str().unwrap(),
            repo_c.to_str().unwrap(),
        ],
    );
    std::fs::write(
        repo_c.join(".git/objects/info/alternates"),
        "# comment line\n\n../../../repo-b/.git/objects\n",
    )
    .unwrap();
    let head_c = git(&repo_c, &["rev-parse", "HEAD"]);

    let checkout_dir = home.path().join("checkout");
    let checkout = CheckoutRepo::import(
        repo_c.to_str().unwrap(),
        &checkout_dir,
        Identity::default(),
    )
    .unwrap();
    assert!(
        !checkout_dir
            .join("main/.git/objects/info/alternates")
            .exists()
    );

    // Delete both original alternate repos A and B, then reopen checkout.
    std::fs::remove_dir_all(&repo_a).unwrap();
    std::fs::remove_dir_all(&repo_b).unwrap();
    drop(checkout);

    let reopened =
        CheckoutRepo::open(&checkout_dir, Identity::default()).unwrap();
    assert_eq!(reopened.trunk().unwrap(), head_c);
    assert_eq!(
        reopened.file_at(&head_c, "a.txt").unwrap(),
        Some((b"from-a\n".to_vec(), false))
    );
    assert_eq!(
        reopened.file_at(&head_c, "b.txt").unwrap(),
        Some((b"from-b\n".to_vec(), false))
    );

    // Missing alternate fails fast on import.
    let broken = home.path().join("broken-alt");
    std::fs::create_dir_all(&broken).unwrap();
    git(&broken, &["init", "--quiet", "-b", "main"]);
    std::fs::write(broken.join("x.txt"), "x\n").unwrap();
    git(&broken, &["add", "x.txt"]);
    git(&broken, &["commit", "--quiet", "-m", "x"]);
    std::fs::create_dir_all(broken.join(".git/objects/info")).unwrap();
    std::fs::write(
        broken.join(".git/objects/info/alternates"),
        "/nonexistent/alternate/objects\n",
    )
    .unwrap();
    let broken_dest = home.path().join("broken-dest");
    assert!(
        CheckoutRepo::import(
            broken.to_str().unwrap(),
            &broken_dest,
            Identity::default(),
        )
        .is_err()
    );
    assert!(!broken_dest.exists());
}

/// Issue #46: SHA-256 repositories import, open, update, and reject format
/// mismatches cleanly without corrupt-ref errors.
#[test]
fn sha256_repo_import_update_and_format_mismatch() {
    use heiko_vcs_host::{UpdateFrom, VcsError};

    let home = tempfile::tempdir().unwrap();
    let src = home.path().join("sha256-src");
    std::fs::create_dir_all(&src).unwrap();
    git(
        &src,
        &["init", "--quiet", "--object-format=sha256", "-b", "main"],
    );
    std::fs::write(src.join("README.md"), "sha256\n").unwrap();
    git(&src, &["add", "README.md"]);
    git(&src, &["commit", "--quiet", "-m", "first"]);
    let first = git(&src, &["rev-parse", "HEAD"]);
    assert_eq!(first.len(), 64, "expected 64-hex SHA-256 commit");

    let dest = home.path().join("checkout");
    let checkout =
        CheckoutRepo::import(src.to_str().unwrap(), &dest, Identity::default())
            .unwrap();
    assert_eq!(checkout.trunk().unwrap(), first);
    let run = checkout.add_workspace("run-sha256", &first).unwrap();
    assert_eq!(
        std::fs::read_to_string(run.root().join("README.md")).unwrap(),
        "sha256\n"
    );

    // Update from the same SHA-256 source brings in the new commit.
    std::fs::write(src.join("README.md"), "sha256-v2\n").unwrap();
    git(&src, &["commit", "--quiet", "-am", "second"]);
    let second = git(&src, &["rev-parse", "HEAD"]);
    let updated = checkout.update(UpdateFrom::Clone(&src)).unwrap();
    assert_eq!(updated.before, first);
    assert_eq!(updated.after, second);

    // Updating a SHA-256 checkout from a SHA-1 source fails fast with
    // UnsupportedObjectFormat.
    let sha1_src = home.path().join("sha1-src");
    std::fs::create_dir_all(&sha1_src).unwrap();
    git(&sha1_src, &["init", "--quiet", "-b", "main"]);
    std::fs::write(sha1_src.join("a.txt"), "sha1\n").unwrap();
    git(&sha1_src, &["add", "a.txt"]);
    git(&sha1_src, &["commit", "--quiet", "-m", "sha1"]);
    let err = checkout.update(UpdateFrom::Clone(&sha1_src)).unwrap_err();
    assert!(
        matches!(err, VcsError::UnsupportedObjectFormat { .. }),
        "expected UnsupportedObjectFormat, got {err:?}"
    );
}
