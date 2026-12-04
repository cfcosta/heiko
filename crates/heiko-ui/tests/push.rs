//! Sending work to GitHub (ADR 0023): a repository's main chat pushes
//! trunk with `git`, and a chat's pull request carries only the chat's
//! commits, replayed onto GitHub's `main`. GitHub is a bare repository
//! reached through a `file://` URL, and the forge a fake that opens the
//! pull requests and answers their checks.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use heiko_agent::{agent::Agent, event::RunEvent, tool::RunId};
use heiko_testing::{
    git::{self, git},
    scripted::ScriptedModel,
};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_remote::{models::ModelChoice, push::PushFailure};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::common::{self, LuauSettings as _, forge::FakeForge};

const FULL_NAME: &str = "cfcosta/hello";
const WAIT: Duration = Duration::from_secs(60);

/// GitHub as a bare repository at `<remote>/cfcosta/hello.git`, whose
/// `main` has one commit with `README.md`, and a checkout that pushes to
/// it as someone else would.
struct GitHub {
    remote: tempfile::TempDir,
    bare: PathBuf,
    work: PathBuf,
}

impl GitHub {
    fn new() -> Self {
        let remote = tempfile::tempdir().unwrap();
        let work = remote.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--quiet"]);
        std::fs::write(work.join("README.md"), "hello\n").unwrap();
        git(&work, &["add", "README.md"]);
        git(&work, &["commit", "--quiet", "-m", "first"]);
        let bare = remote.path().join(format!("{FULL_NAME}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        git(
            remote.path(),
            &["clone", "--quiet", "--bare", "work", bare.to_str().unwrap()],
        );
        git(&work, &["remote", "add", "github", bare.to_str().unwrap()]);
        Self { remote, bare, work }
    }

    /// The forge, signed in, its clones and pushes going here.
    fn forge(&self) -> std::sync::Arc<FakeForge> {
        let web = format!("file://{}", self.remote.path().display());
        std::sync::Arc::new(FakeForge::at(web).signed_in("cfcosta"))
    }

    /// GitHub's `main`, or another branch.
    fn branch(&self, name: &str) -> String {
        git(&self.bare, &["rev-parse", &format!("refs/heads/{name}")])
    }

    /// Whether `commit` on GitHub has `path`.
    fn has(&self, commit: &str, path: &str) -> bool {
        git::output(
            &self.bare,
            &["cat-file", "-e", &format!("{commit}:{path}")],
        )
        .status
        .success()
    }

    /// Someone else pushes a commit writing `path` to GitHub's `main`.
    fn push_upstream(&self, path: &str) {
        git(
            &self.work,
            &["pull", "--quiet", "--ff-only", "github", "main"],
        );
        std::fs::write(self.work.join(path), "theirs\n").unwrap();
        git(&self.work, &["add", path]);
        git(&self.work, &["commit", "--quiet", "-m", "upstream"]);
        git(&self.work, &["push", "--quiet", "github", "HEAD:main"]);
    }
}

/// A host signed in to GitHub, reaching it at `github` through `forge`,
/// on `llm`, with nothing cloned yet.
fn host(
    llm: ScriptedModel,
    forge: std::sync::Arc<FakeForge>,
    data: &Path,
) -> (Host, UnboundedReceiver<RunEvent>) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let config = HostConfig {
        credentials: Credentials::new(data.join("config")),
        model: Some("gpt-6-luna".into()),
        store: data.join("unused.db"),
        repos: data.join("repos"),
        settings: data.join("models.json"),
        project_list: data.join("projects.json"),
        home: Some(data.join("home")),
        services: Default::default(),
    };
    let agent = Agent::new(llm).name("coder");
    heiko::install();
    let (host, events) = Host::with_agent(runtime, agent, store, config);
    // Memory's pass after each run asks the model once more: these
    // scripts answer only the requests they write.
    let host = host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({ "after_each_run": false }),
    );
    (host.with_forge(forge), events)
}

fn until_end(events: &mut UnboundedReceiver<RunEvent>) {
    let deadline = std::time::Instant::now() + WAIT;
    while std::time::Instant::now() < deadline {
        match events.try_recv() {
            Ok(RunEvent::RunEnd { .. }) => return,
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("no RunEnd within {WAIT:?}");
}

fn wait_until_done(host: &Host, run: &RunId) {
    let deadline = std::time::Instant::now() + WAIT;
    while host.is_running(run) && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(!host.is_running(run));
}

/// Runs `run` on `prompt` to its end: the main chat goes on, as a
/// message to it does.
fn go_on(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    run: &RunId,
    prompt: &str,
) {
    host.block_on(host.resume(run, prompt, &ModelChoice::default()))
        .unwrap();
    until_end(events);
    wait_until_done(host, run);
}

/// Runs a chat in `repo` on `prompt` to its end and lands it on trunk:
/// what it committed is trunk's, and GitHub does not have it yet.
fn land_chat(
    host: &Host,
    events: &mut UnboundedReceiver<RunEvent>,
    repo: &str,
    prompt: &str,
) {
    let chat = host
        .block_on(host.start(prompt, &ModelChoice::default(), repo))
        .unwrap();
    until_end(events);
    wait_until_done(host, &chat.id);
    host.block_on(host.land(&chat.id)).unwrap();
}

/// What a chat writes at `path` in the repository, mounted in its
/// project workspace as `hello/` (ADR 0076).
fn mounted(path: &str) -> String {
    format!("hello/{path}")
}

fn write(path: &str, text: &str) -> serde_json::Value {
    serde_json::json!({ "path": path, "content": text })
}

fn commit(message: &str) -> serde_json::Value {
    serde_json::json!({ "message": message })
}

/// The repository as the sidebar lists it.
fn listed(host: &Host, name: &str) -> heiko_ui_remote::catalog::Repo {
    host.block_on(host.catalog()).repo(name).unwrap().clone()
}

/// The main chat's commits go to GitHub as they are, and the count
/// ahead of GitHub follows. After someone else pushed, the push is
/// refused as GitHub's `main` having moved and changes nothing; fetch
/// and push puts the main chat's commit on top of theirs, with its
/// change id, and pushes it.
#[test]
fn main_pushes_and_a_moved_main_fetches_first() {
    let github = GitHub::new();
    let data = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write("m.txt", "main\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add m")))
        .turn(|t| t.text("done"))
        .turn(|t| t.tool_call("write", write("n.txt", "main\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add n")))
        .turn(|t| t.text("done"));
    let (host, mut events) = host(llm, github.forge(), data.path());
    let repo = host.block_on(host.clone_from_forge(FULL_NAME)).unwrap();
    let checkout = common::checkout(&host, &repo.name);
    let main = host.block_on(host.main_of(&repo.name)).unwrap();
    assert_eq!(listed(&host, &repo.name).unpushed, 0);

    go_on(&host, &mut events, &main, "write m");
    let ahead = listed(&host, &repo.name);
    assert_eq!(
        ahead.unpushed, 0,
        "Catalog never surfaces unpushed local main changes (ADR 0077)"
    );
    assert_eq!(checkout.blocking().unpushed().unwrap().len(), 1);
    assert_eq!(ahead.trunk.as_deref(), Some("main"));

    let pushed = host.block_on(host.push_main(&repo.name, false)).unwrap();
    assert_eq!(pushed.branch, "main");
    assert_eq!(pushed.changes.len(), 1);
    assert_eq!(pushed.changes[0].title, "feat: add m");
    assert_eq!(github.branch("main"), checkout.blocking().trunk().unwrap());
    assert_eq!(pushed.to, checkout.blocking().trunk().unwrap());
    assert!(github.has(&pushed.to, "m.txt"));
    assert_eq!(listed(&host, &repo.name).unpushed, 0);

    go_on(&host, &mut events, &main, "write n");
    let waiting = checkout.blocking().unpushed().unwrap();
    assert_eq!(waiting.len(), 1);
    github.push_upstream("u.txt");
    let before = github.branch("main");
    let refused = host
        .block_on(host.push_main(&repo.name, false))
        .unwrap_err();
    assert_eq!(
        refused,
        PushFailure::Moved {
            branch: "main".into(),
            ahead: 1
        }
    );
    assert_eq!(github.branch("main"), before, "nothing was pushed");

    let pushed = host.block_on(host.push_main(&repo.name, true)).unwrap();
    assert_eq!(pushed.from.as_deref(), Some(before.as_str()));
    assert_eq!(pushed.changes.len(), 1);
    assert_eq!(pushed.changes[0].change_id, waiting[0].change_id);
    let head = github.branch("main");
    assert_eq!(head, checkout.blocking().trunk().unwrap());
    for path in ["m.txt", "n.txt", "u.txt"] {
        assert!(github.has(&head, path), "{path}");
    }
    assert!(checkout.blocking().unpushed().unwrap().is_empty());
}

/// A chat started after trunk took a landing GitHub does not have: its
/// pull request carries the chat's commits alone, replayed on GitHub's
/// `main`, pushed with `git` to the pull request's branch. The chat's
/// later commits go to the same branch, on top. The run trunk's
/// landings went on opens none: trunk pushes.
#[test]
fn a_chat_pull_request_carries_only_its_commits_after_main_committed() {
    let github = GitHub::new();
    let data = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write(&mounted("m.txt"), "main\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add m")))
        .turn(|t| t.text("done"))
        .turn(|t| t.tool_call("write", write(&mounted("c.txt"), "chat\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add c")))
        .turn(|t| t.text("Wrote c.txt. cargo test: 3 passed."))
        .turn(|t| t.tool_call("write", write(&mounted("d.txt"), "chat\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add d")))
        .turn(|t| t.text("Added d.txt."));
    let forge = github.forge();
    let (host, mut events) = host(llm, forge.clone(), data.path());
    let repo = host.block_on(host.clone_from_forge(FULL_NAME)).unwrap();
    let checkout = common::checkout(&host, &repo.name);
    land_chat(&host, &mut events, &repo.name, "write m");
    let main = host.block_on(host.main_of(&repo.name)).unwrap();
    let mains = checkout.blocking().trunk().unwrap();
    let origin = github.branch("main");

    let chat = host
        .block_on(host.start(
            "write c, please",
            &ModelChoice::default(),
            &repo.name,
        ))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat.id);

    let error = host.block_on(host.prepare_pull_request(&main)).unwrap_err();
    assert!(error.to_string().contains("pushes to GitHub"), "{error}");

    let draft = host.block_on(host.prepare_pull_request(&chat.id)).unwrap();
    assert_eq!(draft.repo, FULL_NAME);
    assert_eq!(draft.base, "main");
    assert!(draft.mergeable);
    assert_eq!(draft.commits.len(), 1);
    assert_eq!(draft.commits[0].title, "feat: add c");
    assert_eq!((draft.commits[0].added, draft.commits[0].removed), (1, 0));
    assert!(
        draft.summary.starts_with("1 file over "),
        "{}",
        draft.summary
    );

    let (opened, head) = host
        .block_on(host.create_pull_request(
            &chat.id,
            &draft,
            "Write c",
            "The body",
            true,
            true,
            &["alice".into()],
        ))
        .unwrap();
    assert_eq!(opened.number, 7);
    assert_eq!(github.branch(&draft.head), head);
    // On GitHub's main, with the chat's file and not the main chat's.
    let parent = git(&github.bare, &["rev-parse", &format!("{head}^")]);
    assert_eq!(parent, origin);
    assert!(github.has(&head, "c.txt"));
    assert!(!github.has(&head, "m.txt"));
    let carries_main = git::output(
        &github.bare,
        &["merge-base", "--is-ancestor", &mains, &head],
    );
    assert!(!carries_main.status.success());
    assert_eq!(github.branch("main"), origin, "main was not pushed");
    // The forge is asked for the pull request alone, as drafted, with
    // its reviewers: the commits went with `git`.
    let pulls = forge.pulls();
    assert_eq!(pulls.len(), 1);
    let pull = &pulls[0];
    assert_eq!(pull.repo, FULL_NAME);
    assert_eq!(
        (pull.base.as_str(), pull.head.as_str()),
        ("main", &*draft.head)
    );
    assert_eq!(
        (pull.title.as_str(), pull.body.as_str()),
        ("Write c", "The body")
    );
    assert!(pull.draft);
    assert_eq!(pull.reviewers, ["alice"]);
    assert_eq!(forge.asked(), [format!("open_pull {FULL_NAME}")]);
    assert_eq!(
        host.block_on(host.pull_request_checks(&chat.id)).unwrap(),
        heiko_ui_remote::pull_request::Checks::Passed
    );
    // Of the commit that went.
    assert_eq!(forge.asked()[1], format!("checks {FULL_NAME} {head}"));

    // A later commit goes on top of the branch.
    assert!(host.keeps_pushing(&chat.id));
    go_on(&host, &mut events, &chat.id, "add d");
    assert!(host.block_on(host.push_later_commits(&chat.id)).unwrap());
    let later = github.branch(&draft.head);
    assert_eq!(
        git(&github.bare, &["rev-parse", &format!("{later}^")]),
        head
    );
    assert!(github.has(&later, "d.txt"));
    assert!(!github.has(&later, "m.txt"));
    assert!(
        !host.block_on(host.push_later_commits(&chat.id)).unwrap(),
        "nothing new"
    );
}

/// A chat that changes what trunk has not pushed cannot go on GitHub's
/// `main` alone: the pull request is refused, naming the file.
#[test]
fn a_chat_on_mains_unpushed_file_would_conflict() {
    let github = GitHub::new();
    let data = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write(&mounted("m.txt"), "main\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("feat: add m")))
        .turn(|t| t.text("done"))
        .turn(|t| t.tool_call("write", write(&mounted("m.txt"), "chat\n")))
        .turn(|t| t.tool_call("vcs_commit", commit("fix: change m")))
        .turn(|t| t.text("done"));
    let (host, mut events) = host(llm, github.forge(), data.path());
    let repo = host.block_on(host.clone_from_forge(FULL_NAME)).unwrap();
    land_chat(&host, &mut events, &repo.name, "write m");
    let chat = host
        .block_on(host.start("change m", &ModelChoice::default(), &repo.name))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &chat.id);
    let error = host
        .block_on(host.prepare_pull_request(&chat.id))
        .unwrap_err();
    assert_eq!(error.to_string(), "would conflict on origin/main: m.txt");
}

/// Multi-repo project end-to-end (ADR 0077):
/// - Mounts 2 GitHub repos (`cfcosta/api`, `cfcosta/web`) + 1 local-only
///   repo (`notes`) in a single project.
/// - Links external GitHub issue `cfcosta/api#19` (`Closes cfcosta/api#19`).
/// - Ships PRs across both GitHub repos (cross-linking sibling PRs!) and
///   creates `ship/<issue>` bookmark in `notes` without ever mutating local
///   `main` in any repository.
/// - Resumes the `In review` run AND folds a stacked fork into it, verifying
///   both advance the open PR branches without touching `main`.
/// - Merges the PR set via `merge_pull_requests`, verifying `origin/main` is
///   fetched into local `main`, the run becomes `Ending::Merged`, and
///   `heiko-issues` transitions `Ready -> In progress -> In review -> Done`.
#[test]
fn multi_repo_project_ships_prs_and_local_bookmarks_tracks_issues_and_merges_without_touching_main()
 {
    use heiko_ui_plugin::forge::MergeMethod;
    use heiko_ui_remote::{view::Ending, workspace::AddTo};

    let remote_root = tempfile::tempdir().unwrap();
    let make_bare = |full: &str, init_file: &str| -> PathBuf {
        let src = remote_root
            .path()
            .join(format!("src-{}", full.replace('/', "-")));
        std::fs::create_dir_all(&src).unwrap();
        git(&src, &["init", "--quiet"]);
        std::fs::write(src.join(init_file), "v0\n").unwrap();
        git(&src, &["add", init_file]);
        git(&src, &["commit", "--quiet", "-m", "initial"]);
        let bare = remote_root.path().join(format!("{full}.git"));
        std::fs::create_dir_all(bare.parent().unwrap()).unwrap();
        git(
            remote_root.path(),
            &[
                "clone",
                "--quiet",
                "--bare",
                src.to_str().unwrap(),
                bare.to_str().unwrap(),
            ],
        );
        bare
    };
    let api_bare = make_bare("cfcosta/api", "api.txt");
    let web_bare = make_bare("cfcosta/web", "web.txt");

    let local_folder = remote_root.path().join("notes");
    std::fs::create_dir_all(&local_folder).unwrap();
    git(&local_folder, &["init", "--quiet"]);
    std::fs::write(local_folder.join("notes.md"), "init\n").unwrap();
    git(&local_folder, &["add", "notes.md"]);
    git(&local_folder, &["commit", "--quiet", "-m", "initial notes"]);

    let web_url = format!("file://{}", remote_root.path().display());
    let forge =
        std::sync::Arc::new(FakeForge::at(web_url).signed_in("cfcosta"));

    let llm = ScriptedModel::new()
        // Root run turn 1: open issue, link GitHub issue, write & commit across all 3 repos.
        .turn(|t| {
            t.tool_call(
                "issue_open",
                serde_json::json!({ "title": "Ship multi-repo auth" }),
            )
        })
        .turn(|t| {
            t.tool_call(
                "issue_link_github",
                serde_json::json!({
                    "repo": "cfcosta/api",
                    "number": 19,
                    "title": "Auth token race"
                }),
            )
        })
        .turn(|t| t.tool_call("write", write("@api/auth.rs", "pub fn auth() {}\n")))
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                serde_json::json!({ "repository": "api", "message": "feat(api): add auth" }),
            )
        })
        .turn(|t| t.tool_call("write", write("@web/login.ts", "export const login = 1;\n")))
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                serde_json::json!({ "repository": "web", "message": "feat(web): add login" }),
            )
        })
        .turn(|t| t.tool_call("write", write("@notes/plan.md", "shipped\n")))
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                serde_json::json!({ "repository": "notes", "message": "docs(notes): record plan" }),
            )
        })
        .turn(|t| t.text("Implemented auth across api, web, and notes. 8 passed."))
        // Follow-up turn while In review:
        .turn(|t| t.tool_call("write", write("@api/refresh.rs", "pub fn refresh() {}\n")))
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                serde_json::json!({ "repository": "api", "message": "fix(api): refresh token" }),
            )
        })
        .turn(|t| t.text("Added token refresh."))
        // Stacked fork turn:
        .turn(|t| t.tool_call("write", write("@web/logout.ts", "export const logout = 1;\n")))
        .turn(|t| {
            t.tool_call(
                "vcs_commit",
                serde_json::json!({ "repository": "web", "message": "feat(web): add logout" }),
            )
        })
        .turn(|t| t.text("Added logout in fork."));

    let data = tempfile::tempdir().unwrap();
    let (host, mut events) = host(llm, forge.clone(), data.path());
    let project = host.block_on(host.create_project("platform")).unwrap();
    let api_repo = host
        .block_on(host.clone_from_forge_into(
            "cfcosta/api",
            &AddTo::Project(project.clone()),
        ))
        .unwrap();
    let web_repo = host
        .block_on(host.clone_from_forge_into(
            "cfcosta/web",
            &AddTo::Project(project.clone()),
        ))
        .unwrap();
    let notes_repo = host
        .block_on(host.add_local_into(
            &local_folder,
            AddTo::Project(project.clone()),
            |_| std::ops::ControlFlow::Continue(()),
        ))
        .unwrap();

    let api_checkout = common::checkout(&host, &api_repo.name);
    let web_checkout = common::checkout(&host, &web_repo.name);
    let notes_checkout = common::checkout(&host, &notes_repo.name);
    let api_main_0 = api_checkout.blocking().trunk().unwrap();
    let web_main_0 = web_checkout.blocking().trunk().unwrap();
    let notes_main_0 = notes_checkout.blocking().trunk().unwrap();

    // Start Root run in the multi-repo project.
    let run = host
        .block_on(host.start_in_project(
            "Ship multi-repo auth",
            &ModelChoice::default(),
            &project,
            None,
        ))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &run.id);

    let issue_before = host.block_on(host.issue_head_of(&run.id)).unwrap();
    assert_eq!(issue_before.column, "in_progress");
    assert_eq!(issue_before.github_issues.len(), 1);
    assert_eq!(issue_before.github_issues[0].number, 19);

    // Prepare multi-repo PR draft set.
    let draft = host.block_on(host.prepare_pull_request(&run.id)).unwrap();
    assert_eq!(draft.repo, "cfcosta/api");
    assert_eq!(draft.siblings.len(), 1);
    assert_eq!(draft.siblings[0].repo, "cfcosta/web");
    assert_eq!(draft.local_bookmarks.len(), 1);
    assert_eq!(draft.local_bookmarks[0].repo, "notes");
    assert!(
        draft.local_bookmarks[0].bookmark.starts_with("ship/"),
        "local bookmark must use ship/ prefix: {}",
        draft.local_bookmarks[0].bookmark
    );
    assert!(
        draft.body.contains("Closes cfcosta/api#19"),
        "body missing Closes line: {}",
        draft.body
    );
    assert!(
        !draft.siblings[0].body.contains("Closes cfcosta/api#19"),
        "web PR must not close api's GitHub issue"
    );

    // Ship all repos together!
    let (shipped, _) = host
        .block_on(host.ship_pull_requests(
            &run.id,
            &draft,
            &draft.title,
            &draft.body,
            false,
            true,
            &["reviewer1".into()],
            &[],
        ))
        .unwrap();
    assert!(shipped.is_open());
    assert_eq!(shipped.total_prs(), 2);

    // Verify cross-linked sibling PR bodies on the forge!
    let pulls = forge.pulls();
    assert_eq!(pulls.len(), 2);
    assert!(
        pulls[0].body.contains("cfcosta/web#8"),
        "api PR body should cross-link web#8: {}",
        pulls[0].body
    );
    assert!(
        pulls[1].body.contains("cfcosta/api#7"),
        "web PR body should cross-link api#7: {}",
        pulls[1].body
    );

    // Verify local-only repo received `ship/<issue>` bookmark and local `main`
    // in ALL THREE repos was NEVER mutated!
    let ship_ref = format!("refs/heads/{}", draft.local_bookmarks[0].bookmark);
    let ship_sha = git(&local_folder, &["rev-parse", &ship_ref]);
    assert!(!ship_sha.is_empty());
    assert_eq!(api_checkout.blocking().trunk().unwrap(), api_main_0);
    assert_eq!(web_checkout.blocking().trunk().unwrap(), web_main_0);
    assert_eq!(notes_checkout.blocking().trunk().unwrap(), notes_main_0);

    // Catalog reports open_prs == 1 on api and web!
    assert_eq!(listed(&host, &api_repo.name).open_prs, 1);
    assert_eq!(listed(&host, &web_repo.name).open_prs, 1);

    // Issue moved to `in_review` with 2 PRs!
    let issue_in_review = host.block_on(host.issue_head_of(&run.id)).unwrap();
    assert_eq!(issue_in_review.column, "in_review");
    assert_eq!(issue_in_review.prs.len(), 2);

    // Run stays resumable (`In review`)! Follow-up turn pushes to api's PR branch.
    assert_eq!(host.block_on(host.ending_of(&run.id)).unwrap(), None);
    go_on(&host, &mut events, &run.id, "add token refresh");
    assert!(host.block_on(host.push_later_commits(&run.id)).unwrap());
    let api_pr_head = git(
        &api_bare,
        &["rev-parse", &format!("refs/heads/{}", draft.head)],
    );
    assert!(
        git::output(
            &api_bare,
            &["cat-file", "-e", &format!("{api_pr_head}:refresh.rs")]
        )
        .status
        .success()
    );

    // Stacked fork folds into `run` across repos AND pushes to `web`'s open PR!
    let fork = host
        .block_on(host.fork(
            &run.id,
            None,
            "add logout",
            &ModelChoice::default(),
        ))
        .unwrap();
    until_end(&mut events);
    wait_until_done(&host, &fork.id);
    host.block_on(host.land_all_atomic(&fork.id, &[])).unwrap();
    assert!(matches!(
        host.block_on(host.ending_of(&fork.id)).unwrap(),
        Some(Ending::Landed { ref on, .. }) if on == &run.id
    ));
    let web_pr_head = git(
        &web_bare,
        &[
            "rev-parse",
            &format!("refs/heads/{}", draft.siblings[0].head),
        ],
    );
    assert!(
        git::output(
            &web_bare,
            &["cat-file", "-e", &format!("{web_pr_head}:logout.ts")]
        )
        .status
        .success()
    );
    // Local `main` STILL untouched before merge!
    assert_eq!(api_checkout.blocking().trunk().unwrap(), api_main_0);
    assert_eq!(web_checkout.blocking().trunk().unwrap(), web_main_0);

    // Merge the PR set from heiko!
    let merged_count = host
        .block_on(host.merge_pull_requests(&run.id, MergeMethod::Squash))
        .unwrap();
    assert_eq!(merged_count, 2);
    assert_eq!(
        host.block_on(host.ending_of(&run.id)).unwrap(),
        Some(Ending::Merged { prs: 2 })
    );
    assert_eq!(listed(&host, &api_repo.name).open_prs, 0);
    assert_eq!(listed(&host, &web_repo.name).open_prs, 0);

    // Local `main` in api and web advanced ONLY via fetch from `origin/main`!
    assert_eq!(
        api_checkout.blocking().trunk().unwrap(),
        git(&api_bare, &["rev-parse", "refs/heads/main"])
    );
    assert_eq!(
        web_checkout.blocking().trunk().unwrap(),
        git(&web_bare, &["rev-parse", "refs/heads/main"])
    );
    assert_eq!(notes_checkout.blocking().trunk().unwrap(), notes_main_0);

    // Issue transitioned directly to `done` with both PRs marked `merged`!
    let issue_done = host.block_on(host.issue_head_of(&run.id)).unwrap();
    assert_eq!(issue_done.column, "done");
    assert!(issue_done.prs.iter().all(|pr| pr.state == "merged"));
}
