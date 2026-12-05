//! Pushing a chat's work to its remote (`docs/reference/vcs.md`,
//! "Pushing", ADR 0077), against a bare repository reached through a
//! `file://` URL, as GitHub would be: a chat's commits replay onto the
//! remote's trunk by a three-way merge of each commit, which a model of
//! single-line files predicts, conflicts included, and its copies push
//! as a branch. A remote's own refusal is told apart.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use hegel::{Generator as _, TestCase, generators as gs};
use heiko_testing::{block_on, git::git};
use heiko_ui_plugin::vcs::Remote;
use heiko_vcs_host::{CheckoutRepo, Identity, Vcs, VcsError};

/// A bare repository standing for GitHub, and a checkout cloned from it
/// whose main workspace has caught up with trunk.
struct Origin {
    _home: tempfile::TempDir,
    bare: PathBuf,
    url: String,
    checkout: CheckoutRepo,
    main: Vcs,
}

/// Files by path, each one line; absent paths are not in the tree.
type Files = BTreeMap<String, String>;

impl Origin {
    /// The remote's `main` starts with one commit holding `files`.
    fn new(files: &Files) -> Self {
        let home = tempfile::tempdir().unwrap();
        let bare = home.path().join("origin.git");
        std::fs::create_dir_all(&bare).unwrap();
        git(&bare, &["init", "--quiet", "--bare"]);
        let work = home.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        git(&work, &["init", "--quiet"]);
        write_files(&work, files);
        git(&work, &["add", "-A"]);
        git(
            &work,
            &["commit", "--quiet", "--allow-empty", "-m", "first"],
        );
        git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
        git(&work, &["push", "--quiet", "origin", "main"]);
        let url = format!("file://{}", bare.display());
        let checkout = heiko_vcs_host::CheckoutRepo::clone(
            &url,
            None,
            home.path().join("p"),
            Identity::default(),
        )
        .unwrap();
        let main = heiko_testing::block_on_io(heiko_vcs_host::Vcs::open(
            checkout.main_dir().to_owned(),
            Identity::default(),
        ))
        .unwrap();
        let origin = Self {
            _home: home,
            bare,
            url,
            checkout,
            main,
        };
        origin.catch_up();
        origin
    }

    fn remote(&self) -> Remote {
        Remote {
            url: self.url.clone(),
            token: None,
        }
    }

    /// The remote's `main`.
    fn origin_main(&self) -> String {
        git(&self.bare, &["rev-parse", "refs/heads/main"])
    }

    /// The main workspace onto trunk's head.
    fn catch_up(&self) {
        block_on(self.main.move_onto(
            self.checkout.trunk().unwrap(),
            self.checkout.trunk_name().unwrap(),
            true,
        ))
        .unwrap();
    }
}

fn write_files(dir: &Path, files: &Files) {
    for (path, text) in files {
        std::fs::write(dir.join(path), text).unwrap();
    }
}

/// Writes `edits` in `dir` and deletes `removed`.
fn edit(dir: &Path, edits: &Files, removed: &[String]) {
    write_files(dir, edits);
    for path in removed {
        let _ = std::fs::remove_file(dir.join(path));
    }
}

/// The files `commit` holds among `paths`, from the checkout's Git store.
fn files_at(checkout: &CheckoutRepo, commit: &str, paths: &[String]) -> Files {
    paths
        .iter()
        .filter_map(|path| {
            let (bytes, _) = checkout.file_at(commit, path).unwrap()?;
            Some((path.clone(), String::from_utf8(bytes).unwrap()))
        })
        .collect()
}

/// The `change-id` header of a commit in the Git store at `git_dir`.
fn change_header(git_dir: &Path, commit: &str) -> Option<String> {
    git(git_dir, &["cat-file", "commit", commit])
        .lines()
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix("change-id ").map(str::to_owned))
}

const PATHS: [&str; 4] = ["p0", "p1", "p2", "p3"];

/// A commit's edits: for some paths, a new line or a removal.
type Edits = BTreeMap<String, Option<String>>;

/// One line of a file.
fn line() -> impl hegel::PrintableGenerator<String> {
    gs::sampled_from(vec!["a\n", "b\n", "c\n"])
        .map(String::from)
        .print_as_debug()
}

#[hegel::composite]
fn edits(tc: &TestCase, paths: Vec<String>) -> Edits {
    let mut edits = Edits::new();
    for path in paths {
        if tc.draw(gs::booleans()) {
            edits.insert(path, tc.draw(gs::optional(line())));
        }
    }
    edits
}

#[hegel::composite]
fn files(tc: &TestCase, paths: Vec<String>) -> Files {
    let mut files = Files::new();
    for path in paths {
        if let Some(text) = tc.draw(gs::optional(line())) {
            files.insert(path, text);
        }
    }
    files
}

fn apply(files: &Files, edits: &Edits) -> Files {
    let mut after = files.clone();
    for (path, text) in edits {
        match text {
            Some(text) => after.insert(path.clone(), text.clone()),
            None => after.remove(path),
        };
    }
    after
}

/// Writes `edits` into `dir`.
fn write_edits(dir: &Path, edits: &Edits) {
    let written: Files = edits
        .iter()
        .filter_map(|(path, text)| Some((path.clone(), text.clone()?)))
        .collect();
    let removed: Vec<String> = edits
        .iter()
        .filter(|(_, text)| text.is_none())
        .map(|(path, _)| path.clone())
        .collect();
    edit(dir, &written, &removed);
}

/// A chat on trunk makes one commit per `edits`, where they change
/// something. Returns the files after each commit it made.
fn chat_commits(origin: &Origin, start: &Files, edits: &[Edits]) -> Vec<Files> {
    let trunk = origin.checkout.trunk().unwrap();
    let chat = origin.checkout.add_workspace("chat", &trunk).unwrap();
    let mut files = start.clone();
    let mut made = Vec::new();
    for (n, edits) in edits.iter().enumerate() {
        write_edits(chat.root(), edits);
        let committed =
            block_on(chat.commit_all(&format!("chat {n}"), "heiko/chat"))
                .unwrap();
        let after = apply(&files, edits);
        assert_eq!(committed.changed, after != files);
        if committed.changed {
            made.push(after.clone());
        }
        files = after;
    }
    made
}

/// The model of one replayed path: the remote's line `ours`, the
/// commit's parent's `base`, the commit's `theirs`. `Err` is a conflict.
fn merge(
    ours: Option<&String>,
    base: Option<&String>,
    theirs: Option<&String>,
) -> Result<Option<String>, ()> {
    if base == theirs {
        Ok(ours.cloned())
    } else if ours == base || ours == theirs {
        Ok(theirs.cloned())
    } else {
        Err(())
    }
}

/// The main chat's unpushed commits, then a chat's commits on them,
/// replayed onto the remote's `main`: each copy is the three-way merge
/// of its commit's change onto the copy before, path by path, as the
/// model computes it for one-line files; the first copy that would
/// conflict refuses the replay with its paths. Copies keep their
/// commit's description, stack on each other from the remote's head,
/// and get change ids of their own.
#[hegel::test(
    test_cases = 40,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn a_replay_is_the_three_way_merge_of_each_commit(tc: TestCase) {
    let paths: Vec<String> = PATHS.map(String::from).to_vec();
    let base = tc.draw(files(paths.clone()));
    let origin = Origin::new(&base);
    let mains = tc.draw(gs::vecs(edits(paths.clone())).max_size(2));
    let mut main_files = base.clone();
    for edits in &mains {
        write_edits(origin.checkout.main_dir(), edits);
        block_on(origin.main.commit_all("main's change", "main")).unwrap();
        main_files = apply(&main_files, edits);
    }
    let chats = tc.draw(gs::vecs(edits(paths.clone())).min_size(1).max_size(3));
    let made = chat_commits(&origin, &main_files, &chats);
    let head = origin.checkout.bookmark("heiko/chat").unwrap();
    let stack = match &head {
        Some(head) => origin.checkout.stack(head).unwrap(),
        None => Vec::new(),
    };
    assert_eq!(stack.len(), made.len());
    let onto = origin.checkout.upstream().unwrap().unwrap();
    assert_eq!(onto, origin.origin_main());
    let ids: Vec<String> = stack
        .iter()
        .map(|change| change.commit_id.clone())
        .collect();
    let replayed = origin.checkout.replay(&ids, &onto);

    // The model, commit by commit.
    let mut want = Vec::new();
    let mut ours = base.clone();
    let mut parent = main_files.clone();
    let mut conflict = None;
    for theirs in &made {
        let mut next = Files::new();
        let mut conflicted = Vec::new();
        for path in &paths {
            match merge(ours.get(path), parent.get(path), theirs.get(path)) {
                Ok(Some(text)) => {
                    next.insert(path.clone(), text);
                }
                Ok(None) => {}
                Err(()) => conflicted.push(path.clone()),
            }
        }
        if !conflicted.is_empty() {
            conflict = Some(conflicted);
            break;
        }
        want.push(next.clone());
        ours = next;
        parent = theirs.clone();
    }

    match (replayed, conflict) {
        (Err(VcsError::WouldConflict(got)), Some(paths)) => {
            tc.event("would conflict");
            assert_eq!(got, paths);
        }
        (Ok(copies), None) => {
            tc.event_value("copies", copies.len() as f64);
            assert_eq!(copies.len(), want.len());
            let store = origin.checkout.main_dir().to_owned().join(".git");
            let mut previous = onto.clone();
            for ((copy, files), change) in copies.iter().zip(&want).zip(&stack)
            {
                assert_eq!(&files_at(&origin.checkout, copy, &paths), files);
                assert_eq!(
                    origin.checkout.parent_of(copy).unwrap().as_deref(),
                    Some(previous.as_str())
                );
                let message = git(&store, &["log", "-1", "--format=%B", copy]);
                assert_eq!(message, change.description.trim_end());
                let own = change_header(&store, copy);
                assert!(own.is_some(), "a copy has a change id");
                assert_ne!(own, change_header(&store, &change.commit_id));
                previous = copy.clone();
            }
        }
        (got, want) => panic!("replayed {got:?}, the model says {want:?}"),
    }
}

/// A remote that refuses a branch's push for its own reasons, as a
/// protected branch does, is told apart from one that moved.
#[test]
fn a_refused_push_says_why() {
    let origin = Origin::new(&Files::new());
    chat_commits(
        &origin,
        &Files::new(),
        &[Edits::from([("f".into(), Some("ours\n".into()))])],
    );
    let head = origin.checkout.bookmark("heiko/chat").unwrap().unwrap();
    let onto = origin.checkout.upstream().unwrap().unwrap();
    let ids: Vec<String> = origin
        .checkout
        .stack(&head)
        .unwrap()
        .into_iter()
        .map(|change| change.commit_id)
        .collect();
    let copies = origin.checkout.replay(&ids, &onto).unwrap();
    // The remote's own hooks, whatever the person's settings say.
    let hooks = origin.bare.join("hooks");
    git(
        &origin.bare,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let hook = hooks.join("pre-receive");
    std::fs::write(&hook, "#!/bin/sh\necho protected >&2\nexit 1\n").unwrap();
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .unwrap();
    let error = origin
        .checkout
        .push_branch(
            origin.remote(),
            "heiko/chat",
            None,
            copies.last().unwrap(),
        )
        .unwrap_err();
    assert!(
        matches!(&error, VcsError::PushRefused { branch, .. } if branch == "heiko/chat"),
        "{error}"
    );
}
