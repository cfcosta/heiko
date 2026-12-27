//! Checkouts and run workspaces on real repositories: a Git repository
//! imported into a checkout, a workspace per run, a commit per turn, and
//! a fork that starts from one turn's code.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::path::Path;

use hegel::{Generator as _, TestCase, generators as gs};
use heiko_testing::{block_on, git::git};
use heiko_ui_plugin::vcs::Link;
use heiko_vcs::{CheckoutRepo, Identity, UpdateFrom};

use crate::common::{self, run_head};

/// A Git repository with one commit on `main`, and that commit's id.
fn source(dir: &Path) -> String {
    common::init_git_repo(dir, &[("README.md", "hello\n")], "first");
    git(dir, &["rev-parse", "HEAD"])
}

#[test]
fn a_clone_imports_like_a_clone() {
    let src = tempfile::tempdir().unwrap();
    let head = source(src.path());
    let home = tempfile::tempdir().unwrap();
    let url = format!("file://{}", src.path().display());
    let unused = heiko_vcs::NonEmptyToken::new("unused").unwrap();
    let checkout = heiko_vcs::CheckoutRepo::clone(
        &url,
        Some(&unused),
        home.path().join("owner/clone"),
        Identity::default(),
    )
    .unwrap();
    assert_eq!(checkout.trunk().unwrap(), head);

    // A failed clone leaves nothing behind.
    let missing = home.path().join("missing");
    let error = heiko_vcs::CheckoutRepo::clone(
        "file:///no/such/repository",
        None,
        &missing,
        Identity::default(),
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("Cannot clone"), "{error:#}");
    assert!(!missing.exists());
}

/// A clone's main workspace is colocated with its Git store, as
/// `jj git clone --colocate` makes one: `git` in `main/` sees upstream's
/// branches as `origin/*`, the bookmarks as its branches, and `HEAD` on
/// the parent of the main workspace's working copy, with nothing to
/// commit when the working copy is empty.
#[test]
fn a_clone_is_colocated_with_its_main_workspace() {
    let src = tempfile::tempdir().unwrap();
    let head = source(src.path());
    git(src.path(), &["branch", "feature"]);
    let home = tempfile::tempdir().unwrap();
    let url = format!("file://{}", src.path().display());
    let checkout = heiko_vcs::CheckoutRepo::clone(
        &url,
        None,
        home.path().join("checkout"),
        Identity::default(),
    )
    .unwrap();
    let main = checkout.main_dir().to_owned();
    assert!(main.join(".git").is_dir());
    assert!(main.join(".jj").is_dir());
    let branches = |prefix: &str| {
        git(
            &main,
            &["for-each-ref", "--format=%(refname:short)", prefix],
        )
    };
    assert_eq!(branches("refs/heads/"), "feature\nmain");
    assert_eq!(
        branches("refs/remotes/origin/"),
        "origin\norigin/feature\norigin/main"
    );
    assert_eq!(
        git(&main, &["symbolic-ref", "refs/remotes/origin/HEAD"]),
        "refs/remotes/origin/main"
    );
    assert_eq!(git(&main, &["remote", "get-url", "origin"]), url);

    // The main chat catches up with trunk: `HEAD` follows.
    let vcs =
        block_on(heiko_vcs::Vcs::open(&main, Identity::default())).unwrap();
    block_on(vcs.move_onto(head.clone(), "main")).unwrap();
    assert_eq!(git(&main, &["rev-parse", "HEAD"]), head);
    std::fs::write(main.join("b.txt"), "b\n").unwrap();
    let ours = block_on(vcs.commit_all("ours", "main")).unwrap();
    assert_eq!(git(&main, &["rev-parse", "HEAD"]), ours.commit_id);
    assert_eq!(git(&main, &["rev-parse", "main"]), ours.commit_id);
    assert_eq!(git(&main, &["rev-parse", "origin/main"]), head);
    assert_eq!(git(&main, &["status", "--porcelain"]), "");
}

/// Clones a small public repository from GitHub over HTTPS. Needs the
/// network: `cargo nextest run --release -p heiko-vcs-host --run-ignored only
/// clones_over_https`.
#[test]
#[ignore = "needs the network"]
fn clones_over_https() {
    let home = tempfile::tempdir().unwrap();
    let checkout = heiko_vcs::CheckoutRepo::clone(
        "https://github.com/octocat/Hello-World.git",
        None,
        home.path().join("checkout"),
        Identity::default(),
    )
    .unwrap();
    assert!(!checkout.trunk().unwrap().is_empty());
    let updated = checkout
        .update(UpdateFrom::Remote {
            url: "https://github.com/octocat/Hello-World.git",
            token: None,
        })
        .unwrap();
    assert!(!updated.changed(), "Hello-World does not change");
}

/// Adds a commit on `main` in `dir`, and returns its id.
fn commit(dir: &Path, file: &str) -> String {
    std::fs::write(dir.join(file), "more\n").unwrap();
    git(dir, &["add", file]);
    git(dir, &["commit", "--quiet", "-m", file]);
    git(dir, &["rev-parse", "HEAD"])
}

/// A shallow clone imports: its `shallow` file comes along, so the
/// commits whose parents it lacks are where history starts. Updates
/// bring its new commits.
#[test]
fn a_shallow_clone_imports_and_updates() {
    let src = tempfile::tempdir().unwrap();
    source(src.path());
    commit(src.path(), "b.txt");
    let home = tempfile::tempdir().unwrap();
    let url = format!("file://{}", src.path().display());
    git(
        home.path(),
        &["clone", "--quiet", "--depth", "1", &url, "shallow"],
    );
    let shallow = home.path().join("shallow");
    let head = git(&shallow, &["rev-parse", "HEAD"]);
    let checkout = heiko_vcs::CheckoutRepo::import(
        shallow.to_str().unwrap(),
        home.path().join("checkout"),
        Identity::default(),
    )
    .unwrap();
    assert_eq!(checkout.trunk().unwrap(), head);
    assert_eq!(
        checkout.file_at(&head, "b.txt").unwrap().unwrap().0,
        b"more\n"
    );

    let next = commit(&shallow, "c.txt");
    let updated = checkout.update(UpdateFrom::Clone(&shallow)).unwrap();
    assert_eq!(updated.after, next);
    assert_eq!(checkout.parent_of(&next).unwrap(), Some(head));
}

#[test]
fn files_and_parents_are_read_at_a_commit() {
    let src = tempfile::tempdir().unwrap();
    let first = source(src.path());
    std::fs::write(src.path().join("run.sh"), "echo hi\n").unwrap();
    git(src.path(), &["add", "run.sh"]);
    git(src.path(), &["update-index", "--chmod=+x", "run.sh"]);
    git(src.path(), &["commit", "--quiet", "-m", "script"]);
    let second = git(src.path(), &["rev-parse", "HEAD"]);
    let home = tempfile::tempdir().unwrap();
    let checkout = heiko_vcs::CheckoutRepo::import(
        src.path().to_str().unwrap(),
        home.path().join("checkout"),
        Identity::default(),
    )
    .unwrap();
    assert_eq!(checkout.default_branch().as_deref(), Some("main"));
    assert_eq!(checkout.parent_of(&second).unwrap(), Some(first.clone()));
    assert_eq!(
        checkout.file_at(&second, "run.sh").unwrap(),
        Some((b"echo hi\n".to_vec(), true))
    );
    assert_eq!(
        checkout.file_at(&first, "README.md").unwrap(),
        Some((b"hello\n".to_vec(), false))
    );
    assert_eq!(checkout.file_at(&first, "run.sh").unwrap(), None);
}

#[test]
fn a_bad_source_fails_to_import() {
    let home = tempfile::tempdir().unwrap();
    let missing = home.path().join("nothing-here");
    let err = heiko_vcs::CheckoutRepo::import(
        missing.to_str().unwrap(),
        home.path().join("p"),
        Identity::default(),
    )
    .unwrap_err();
    assert!(err.to_string().contains("is not a Git repository"), "{err}");
}

/// A file's lines before and after (`None`: no file), and whether each
/// ends in a newline.
type Sides = (Option<Vec<String>>, Option<Vec<String>>, bool, bool);

/// A file's contents as lines drawn from ones that look like diff
/// syntax (`-- comment` shows as `--- comment` when removed, `++x` as
/// `+++x` when added), each with its newline except maybe the last.
#[hegel::composite]
fn lines_of(tc: &TestCase) -> Option<Vec<String>> {
    tc.draw(gs::optional(
        gs::vecs(
            gs::sampled_from(vec![
                "",
                "-",
                "--",
                "-- a",
                "--- a/x",
                "+",
                "++",
                "++ b",
                "+++ b/x",
                "@@ -1 +1 @@",
                "diff --git a/x b/x",
                " ",
                "a",
                "b",
            ])
            .map(String::from),
        )
        .max_size(8),
    ))
}

/// The line counts of a minimal edit from `before` to `after`: the lines
/// not in their longest common subsequence.
fn minimal_counts(before: &[&str], after: &[&str]) -> (usize, usize) {
    let mut lcs = vec![vec![0usize; after.len() + 1]; before.len() + 1];
    for i in (0..before.len()).rev() {
        for j in (0..after.len()).rev() {
            lcs[i][j] = if before[i] == after[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let common = lcs[0][0];
    (after.len() - common, before.len() - common)
}

/// A file's lines as `similar` splits them: each keeps its newline.
fn split_lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

fn contents(lines: &[String], newline_at_end: bool) -> String {
    let mut text = lines.join("\n");
    if newline_at_end && !lines.is_empty() {
        text.push('\n');
    }
    text
}

/// What a diff lists for each changed file is how many lines a minimal
/// edit adds and removes, whatever the lines look like: a removed
/// `-- comment` or an added `++x` counts like any other line.
// Each case commits twice through jj, which waits on the disk: slow
// under load, so the too-slow check would fail it for the machine.
#[hegel::test(
    test_cases = 40,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
#[hegel::explicit_test_case(
    files = vec![(Some(vec![String::from("-- a")]), None::<Vec<String>>, true, true)]
)]
fn diff_line_counts_match_a_minimal_edit(tc: TestCase) {
    let files: Vec<Sides> = tc.draw(
        gs::vecs(gs::tuples!(
            lines_of(),
            lines_of(),
            gs::booleans(),
            gs::booleans()
        ))
        .min_size(1)
        .max_size(2),
    );

    DIFF_FIXTURE.with(|fixture| check_diff_counts(fixture, &files));
}

/// A checkout with one workspace, made once per test thread: importing
/// one per case is too slow. Each case writes every file it names on
/// both sides, so what earlier cases left does not change its diff.
struct DiffFixture {
    _src: tempfile::TempDir,
    _home: tempfile::TempDir,
    checkout: CheckoutRepo,
    vcs: heiko_vcs::Vcs,
    runtime: tokio::runtime::Runtime,
}

thread_local! {
    static DIFF_FIXTURE: DiffFixture = {
        let src = tempfile::tempdir().unwrap();
        let head = source(src.path());
        let home = tempfile::tempdir().unwrap();
        let checkout = heiko_vcs::CheckoutRepo::import(
            src.path().to_str().unwrap(),
            home.path().join("p"),
            Identity::default(),
        )
        .unwrap();
        let vcs = checkout.add_workspace("w", &head).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        DiffFixture { _src: src, _home: home, checkout, vcs, runtime }
    };
}

fn check_diff_counts(fixture: &DiffFixture, files: &[Sides]) {
    let DiffFixture {
        checkout,
        vcs,
        runtime,
        ..
    } = fixture;
    let dir = checkout.workspace_dir("w");
    let commit = |side: usize| {
        for (n, file) in files.iter().enumerate() {
            let (lines, end) = if side == 0 {
                (&file.0, file.2)
            } else {
                (&file.1, file.3)
            };
            let path = dir.join(format!("f{n}.txt"));
            match lines {
                Some(lines) => {
                    std::fs::write(&path, contents(lines, end)).unwrap()
                }
                None => {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        runtime
            .block_on(vcs.commit_all(format!("side {side}"), run_head("sides")))
            .unwrap()
            .commit_id
    };
    let before = commit(0);
    let after = commit(1);

    let mut expected = Vec::new();
    for (n, (old, new, old_end, new_end)) in files.iter().enumerate() {
        let old = old.as_ref().map(|lines| contents(lines, *old_end));
        let new = new.as_ref().map(|lines| contents(lines, *new_end));
        if old == new {
            continue;
        }
        let (added, removed) = minimal_counts(
            &split_lines(old.as_deref().unwrap_or_default()),
            &split_lines(new.as_deref().unwrap_or_default()),
        );
        expected.push((format!("f{n}.txt"), added, removed));
    }
    let counted: Vec<(String, usize, usize)> = checkout
        .diff(&before, &after)
        .unwrap()
        .into_iter()
        .map(|file| (file.path, file.added, file.removed))
        .collect();
    assert_eq!(counted, expected);
}

/// Loads the checkout's jj repository at `root`, as the host would, to
/// rewrite commits behind the tools' backs.
fn repo_at(root: &Path) -> std::sync::Arc<jj_lib::repo::ReadonlyRepo> {
    common::load_jj_repo(&root.join("main"))
}

/// A link follows its change when the commit is rewritten, and refuses
/// a divergent one.
#[test]
fn links_follow_their_change() {
    use jj_lib::{
        backend::CommitId,
        object_id::ObjectId as _,
        repo::Repo as _,
    };

    let src = tempfile::tempdir().unwrap();
    let head = source(src.path());
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("p");
    let checkout = heiko_vcs::CheckoutRepo::import(
        src.path().to_str().unwrap(),
        &root,
        Identity::default(),
    )
    .unwrap();
    let vcs = checkout.add_workspace("w", &head).unwrap();
    std::fs::write(checkout.workspace_dir("w").join("a.txt"), "a\n").unwrap();
    let turn = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(vcs.commit_all("turn 1", run_head("r1")))
        .unwrap();
    let link = Link {
        turn: 1,
        workspace: "w".into(),
        commit_id: turn.commit_id.clone(),
        change_id: turn.change_id.clone(),
        changed: true,
        from: None,
        snapshot: false,
        repo: None,
    };
    assert_eq!(checkout.current([link.clone()]).unwrap()[0], link);

    // Rewrite the turn's commit: the change stays, the commit moves.
    let repo = repo_at(&root);
    let old = repo
        .store()
        .get_commit(&CommitId::try_from_hex(&turn.commit_id).unwrap())
        .unwrap();
    let mut tx = repo.start_transaction();
    let new = pollster::block_on(
        tx.repo_mut()
            .rewrite_commit(&old)
            .set_description("turn 1, restacked")
            .write(),
    )
    .unwrap();
    pollster::block_on(tx.repo_mut().rebase_descendants()).unwrap();
    let repo = pollster::block_on(tx.commit("rewrite turn 1")).unwrap();
    let moved = checkout.current([link.clone()]).unwrap().remove(0);
    assert_eq!(moved.commit_id, new.id().hex());
    assert_eq!(moved.change_id, link.change_id);

    // A second visible commit with the same change id: divergent.
    let mut tx = repo.start_transaction();
    pollster::block_on(
        tx.repo_mut()
            .new_commit(vec![repo.store().root_commit_id().clone()], new.tree())
            .set_change_id(new.change_id().clone())
            .write(),
    )
    .unwrap();
    pollster::block_on(tx.commit("diverge")).unwrap();
    let err = checkout.current([link]).unwrap_err().to_string();
    assert!(err.contains("divergent"), "{err}");
}

/// The main chat's workspace is `heiko-main`, in `main/`: it is not listed
/// among the runs' workspaces, and it is never forgotten. A new checkout
/// has no `default` workspace.
#[test]
fn the_main_chats_workspace_is_heiko_main() {
    let src = tempfile::tempdir().unwrap();
    let head = source(src.path());
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("checkout");
    let checkout = heiko_vcs::CheckoutRepo::open_or_import(
        src.path().to_str().unwrap(),
        &root,
        Identity::default(),
    )
    .unwrap();
    let dir = checkout.main_dir().to_owned();
    assert_eq!(dir, root.join("main"));
    assert_eq!(checkout.main_workspace(), heiko_vcs::MAIN_WORKSPACE);
    assert_eq!(
        checkout.workspace_head("default").unwrap(),
        None,
        "default is never heiko's"
    );
    assert!(
        checkout
            .add_workspace(heiko_vcs::MAIN_WORKSPACE, &head)
            .is_err()
    );
    assert_eq!(checkout.main_dir(), dir);
    assert!(checkout.workspaces().unwrap().is_empty());
    assert!(
        heiko_vcs::RunWorkspaceName::new(heiko_vcs::MAIN_WORKSPACE).is_none()
    );
    assert!(heiko_vcs::RunWorkspaceName::new("default").is_none());
}

/// What a crash inside making a `.jj` leaves: the mark it is born with,
/// and no working copy yet.
fn cut_off(root: &Path) {
    let jj = root.join(".jj");
    std::fs::remove_dir_all(jj.join("working_copy")).unwrap();
    std::fs::write(jj.join("heiko-making"), "").unwrap();
}

/// A checkout whose making a crash cut off is made again, not opened as
/// made: its main workspace's `.jj` is marked unfinished until its last
/// step, where any `main/.jj` counted as a checkout.
#[test]
fn a_checkout_cut_off_as_it_was_made_is_made_again() {
    let src = tempfile::tempdir().unwrap();
    let head = source(src.path());
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("p");
    let source = src.path().to_str().unwrap();
    let checkout =
        CheckoutRepo::import(source, &root, Identity::default()).unwrap();
    cut_off(checkout.main_dir());
    let notes = "unsaved notes";
    std::fs::write(checkout.main_dir().join("notes"), notes).unwrap();
    drop(checkout);
    assert!(!CheckoutRepo::exists(&root));
    // Only open_or_import can recover. Import itself still requires
    // an empty destination.
    assert!(matches!(
        CheckoutRepo::import(source, &root, Identity::default()),
        Err(heiko_vcs::VcsError::InTheWay(_))
    ));
    // Fail after building the replacement but before publishing it.
    let lfs = tempfile::tempdir().unwrap();
    git(lfs.path(), &["init", "--quiet"]);
    std::fs::write(lfs.path().join(".gitattributes"), "*.bin filter=lfs\n")
        .unwrap();
    git(lfs.path(), &["add", ".gitattributes"]);
    git(lfs.path(), &["commit", "--quiet", "-m", "add lfs"]);
    assert!(matches!(
        CheckoutRepo::open_or_import(
            lfs.path().to_str().unwrap(),
            &root,
            Identity::default()
        ),
        Err(heiko_vcs::VcsError::Lfs { .. })
    ));
    assert_eq!(std::fs::read_dir(home.path()).unwrap().count(), 1);
    assert_eq!(
        std::fs::read_to_string(root.join("main/notes")).unwrap(),
        notes
    );
    let checkout =
        CheckoutRepo::open_or_import(source, &root, Identity::default())
            .unwrap();
    assert_eq!(checkout.trunk().unwrap(), head);
    assert!(CheckoutRepo::exists(&root));
    let saved = std::fs::read_dir(home.path())
        .unwrap()
        .map(Result::unwrap)
        .find(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .starts_with(".p.heiko-interrupted-")
        })
        .expect("the original tree is kept beside the new checkout");
    assert_eq!(
        std::fs::read_to_string(saved.path().join("main/notes")).unwrap(),
        notes
    );
    assert!(!checkout.main_dir().join("notes").exists());
    assert_eq!(
        CheckoutRepo::open_or_import(source, &root, Identity::default())
            .unwrap()
            .trunk()
            .unwrap(),
        head
    );
}

#[test]
fn an_interrupted_main_never_displaces_a_runs_directory() {
    let src = tempfile::tempdir().unwrap();
    source(src.path());
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("p");
    let source = src.path().to_str().unwrap();
    let checkout =
        CheckoutRepo::import(source, &root, Identity::default()).unwrap();
    cut_off(checkout.main_dir());
    drop(checkout);
    std::fs::create_dir(root.join("runs")).unwrap();
    let notes = root.join("runs/notes");
    std::fs::write(&notes, "mine").unwrap();
    assert!(matches!(
        CheckoutRepo::open_or_import(source, &root, Identity::default()),
        Err(heiko_vcs::VcsError::InTheWay(_))
    ));
    assert_eq!(std::fs::read_to_string(notes).unwrap(), "mine");
    assert!(root.join("main/.jj/heiko-making").exists());
}

#[cfg(unix)]
#[test]
fn a_link_to_an_interrupted_checkout_cannot_authorize_recovery() {
    let src = tempfile::tempdir().unwrap();
    source(src.path());
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("p");
    let source = src.path().to_str().unwrap();
    let checkout =
        CheckoutRepo::import(source, &root, Identity::default()).unwrap();
    cut_off(checkout.main_dir());
    drop(checkout);
    let link = home.path().join("other");
    std::os::unix::fs::symlink(&root, &link).unwrap();
    assert!(matches!(
        CheckoutRepo::open_or_import(source, &link, Identity::default()),
        Err(heiko_vcs::VcsError::InTheWay(_))
    ));
    assert!(link.is_symlink());
    assert!(root.join("main/.jj/heiko-making").exists());
}

/// A run's workspace that a crash cut off as it was made is made again
/// on its next add, where it was opened half made and failed.
#[test]
fn a_run_workspace_cut_off_as_it_was_made_is_made_again() {
    let src = tempfile::tempdir().unwrap();
    source(src.path());
    let home = tempfile::tempdir().unwrap();
    let checkout = CheckoutRepo::import(
        src.path().to_str().unwrap(),
        home.path().join("p"),
        Identity::default(),
    )
    .unwrap();
    let base = checkout.trunk().unwrap();
    drop(checkout.add_workspace("run", &base).unwrap());
    let dir = checkout.workspace_dir("run");
    cut_off(&dir);
    std::fs::write(dir.join("draft"), "pending").unwrap();
    drop(checkout.add_workspace("run", &base).unwrap());
    let aside = std::fs::read_dir(dir.parent().unwrap())
        .unwrap()
        .map(|item| item.unwrap().path())
        .find(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(".run.heiko-interrupted-")
        })
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(aside.join("draft")).unwrap(),
        "pending"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("README.md")).unwrap(),
        "hello\n"
    );
    assert!(!dir.join(".jj").join("heiko-making").exists());
}

/// An HTTP server that answers every request with `401 Unauthorized` and
/// records the `Authorization` header (if any) of each request.
struct UnauthorizedServer {
    url: String,
    seen: std::sync::Arc<std::sync::Mutex<Vec<Option<String>>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    handle: std::thread::JoinHandle<()>,
}

impl UnauthorizedServer {
    fn start() -> Self {
        use std::{
            io::{BufRead as _, BufReader, Write as _},
            sync::{
                Arc,
                Mutex,
                atomic::{AtomicBool, Ordering},
            },
        };

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&seen);
        let stop = Arc::new(AtomicBool::new(false));
        let done = Arc::clone(&stop);
        let handle = std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        stream.set_nonblocking(false).unwrap();
                        let mut reader =
                            BufReader::new(stream.try_clone().unwrap());
                        let mut auth = None;
                        let mut line = String::new();
                        while reader.read_line(&mut line).unwrap_or(0) > 0 {
                            let trimmed = line.trim_end_matches(['\r', '\n']);
                            if trimmed.is_empty() {
                                break;
                            }
                            if let Some((name, value)) = trimmed.split_once(':')
                                && name.eq_ignore_ascii_case("authorization")
                            {
                                auth = Some(value.trim().to_owned());
                            }
                            line.clear();
                        }
                        recorded.lock().unwrap().push(auth);
                        let _ = stream.write_all(
                            b"HTTP/1.1 401 Unauthorized\r\n\
                              WWW-Authenticate: Basic realm=\"GitHub\"\r\n\
                              Content-Length: 0\r\n\
                              Connection: close\r\n\
                              \r\n",
                        );
                        let _ = stream.flush();
                    }
                    Err(err)
                        if err.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });
        Self {
            url: format!("http://{addr}/owner/private.git"),
            seen,
            stop,
            handle,
        }
    }

    fn finish(self) -> Vec<Option<String>> {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        self.handle.join().unwrap();
        self.seen.lock().unwrap().clone()
    }
}

/// Fetching or cloning over HTTP against an endpoint that requires
/// authentication never falls back to git's askpass or interactive terminal
/// prompts (`Username for ...:`), and supplies `x-access-token:<token>` when
/// a token is provided.
#[test]
fn http_fetch_never_prompts_and_sends_token_when_provided() {
    let home = tempfile::tempdir().unwrap();

    // 1. No token: fails immediately on 401 without prompting.
    let server = UnauthorizedServer::start();
    let err = CheckoutRepo::clone(
        &server.url,
        None,
        home.path().join("no-token"),
        Identity::default(),
    )
    .unwrap_err();
    let seen = server.finish();
    let msg = format!("{err:?}");
    assert!(format!("{err}").contains("Cannot clone"), "{err}");
    assert!(msg.contains("No credentials were returned"), "{msg}");
    assert_eq!(seen, vec![None]);

    // 2. Token provided: credentials callback supplies the token to gix
    //    (gix then refuses to transmit it over cleartext http://, proving
    //    the identity was populated rather than returning no credentials).
    let server = UnauthorizedServer::start();
    let token = heiko_vcs::NonEmptyToken::new("ghp_test_secret").unwrap();
    let err = CheckoutRepo::clone(
        &server.url,
        Some(&token),
        home.path().join("with-token"),
        Identity::default(),
    )
    .unwrap_err();
    let seen = server.finish();
    let msg = format!("{err:?}");
    assert!(format!("{err}").contains("Cannot clone"), "{err}");
    assert!(msg.contains("clear text over http"), "{msg}");
    assert_eq!(seen, vec![None]);
}

#[test]
fn a_workspace_name_cannot_select_a_path_or_a_reserved_workspace() {
    for invalid in [
        "",
        ".",
        "..",
        "/tmp",
        "d/e",
        "../x",
        "x/..",
        r"d\e",
        "c:dir",
        ".git",
        ".jj",
        "x\0y",
        "default",
        "heiko-main",
        "heiko-main-2",
    ] {
        assert!(
            heiko_vcs::RunWorkspaceName::new(invalid).is_none(),
            "{invalid:?}"
        );
    }
}

#[test]
fn forgetting_an_unregistered_directory_cannot_delete_its_contents() {
    let home = tempfile::tempdir().unwrap();
    let checkout =
        CheckoutRepo::init(home.path().join("repo"), Identity::default(), &[])
            .unwrap();
    let name = heiko_vcs::RunWorkspaceName::new("other").unwrap();
    let dir = checkout.workspace_dir(name.as_str());
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("draft");
    std::fs::write(&file, "unsaved").unwrap();
    checkout.forget_workspace(&name).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "unsaved");
    assert!(
        checkout
            .add_workspace(name.as_str(), &checkout.trunk().unwrap())
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), "unsaved");
    assert!(!dir.join(".git").exists());
}

#[cfg(unix)]
#[test]
fn opening_a_workspace_rejects_a_redirected_directory() {
    let home = tempfile::tempdir().unwrap();
    let checkout =
        CheckoutRepo::init(home.path().join("repo"), Identity::default(), &[])
            .unwrap();
    let other = tempfile::tempdir().unwrap();
    let dir = checkout.workspace_dir("redirected");
    std::fs::create_dir_all(dir.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(other.path(), &dir).unwrap();
    assert!(
        checkout
            .add_workspace("redirected", &checkout.trunk().unwrap())
            .is_err()
    );
    assert_eq!(std::fs::read_dir(other.path()).unwrap().count(), 0);
}
