//! heiko's operations against the jj CLI's in one repository
//! (`docs/reference/vcs.md`, "Tagged operations"; ADR 0043, decision
//! 6): heiko's main chat and the jj CLI of jj-lib's version take turns in
//! a checkout's main workspace, the CLI making changes, describing them,
//! setting bookmarks and snapshotting, heiko running its tools and adding
//! and forgetting run workspaces. The operations each turn wrote are
//! exactly the ones `is_heikos` says are, or are not, heiko's, and
//! `jj op log` describes each of heiko's `heiko: …` and none of the CLI's.
//!
//! Where that CLI is not installed this test says it did not run. Each
//! world lives in a temporary directory and reads no real config.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use hegel::{TestCase, generators as gs};
use heiko_testing::block_on_io as block_on;
use heiko_vcs::{CheckoutRepo, DESCRIPTION_PREFIX, Vcs, is_heikos};
use jj_lib::object_id::ObjectId as _;
use serde_json::{Value, json};

use crate::common::{self, ToolHarness, jj_cli, ops};

/// One turn of heiko's.
#[derive(Debug, Clone, hegel::PrettyPrintable)]
enum Heiko {
    /// A file written, then `vcs_status`, which snapshots it.
    Write {
        file: String,
        text: String,
    },
    New,
    Describe(String),
    Commit(String),
    /// A run's workspace, added on trunk.
    AddRun,
    /// The newest run's workspace, forgotten.
    ForgetRun,
}

/// One turn of the jj CLI's.
#[derive(Debug, Clone, hegel::PrettyPrintable)]
enum Cli {
    /// A file written, then `jj status`, which snapshots it.
    Write {
        file: String,
        text: String,
    },
    New,
    Describe(String),
    /// `jj bookmark set <name> -r @`.
    Bookmark(String),
}

#[derive(Debug, Clone, hegel::PrettyPrintable)]
enum Turn {
    Heiko(Heiko),
    Cli(Cli),
}

#[hegel::composite]
fn turn(tc: &TestCase) -> Turn {
    let file = || {
        tc.draw(gs::sampled_from(vec!["a.txt", "b/c.txt"]))
            .to_owned()
    };
    let text = || tc.draw(gs::from_regex("[a-z]{1,6}\n").fullmatch(true));
    let message = || tc.draw(gs::from_regex("[a-z]{1,8}").fullmatch(true));
    if tc.draw(gs::booleans()) {
        Turn::Heiko(match tc.draw(gs::integers::<u8>().max_value(5)) {
            0 => Heiko::Write {
                file: file(),
                text: text(),
            },
            1 => Heiko::New,
            2 => Heiko::Describe(message()),
            3 => Heiko::Commit(message()),
            4 => Heiko::AddRun,
            _ => Heiko::ForgetRun,
        })
    } else {
        Turn::Cli(match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => Cli::Write {
                file: file(),
                text: text(),
            },
            1 => Cli::New,
            2 => Cli::Describe(message()),
            _ => Cli::Bookmark(
                tc.draw(gs::sampled_from(vec!["b1", "b2"])).to_owned(),
            ),
        })
    }
}

/// A checkout heiko made, its main chat's tools, and the jj CLI's world.
struct World {
    _dir: tempfile::TempDir,
    root: PathBuf,
    checkout: CheckoutRepo,
    tools: ToolHarness,
    runs: Vec<String>,
    made: usize,
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("config")).unwrap();
        let identity =
            common::isolated_identity(root.join("home"), root.join("config"));
        let checkout = CheckoutRepo::init(
            root.join("p"),
            identity.clone(),
            &[("a.txt".into(), "one\n".into())],
        )
        .unwrap();
        let vcs = block_on(Vcs::open(checkout.main_dir().to_owned(), identity))
            .unwrap();
        let tools = ToolHarness::new(vcs);
        Self {
            _dir: dir,
            root,
            checkout,
            tools,
            runs: Vec::new(),
            made: 0,
        }
    }

    fn main(&self) -> PathBuf {
        self.checkout.main_dir().to_owned()
    }

    fn call(&self, name: &str, args: Value) {
        // A refusal (nothing to commit) is a turn too: what it wrote,
        // its snapshot, is still heiko's.
        let _ = self.tools.call(name, args);
    }

    /// The CLI in this world, in the main workspace: its home and config
    /// directory, and no other variable of this process.
    fn cli(&self, jj: &Path, args: &[&str]) -> String {
        jj_cli::run_isolated(
            jj,
            &self.root.join("home"),
            &self.root.join("config"),
            &self.main(),
            args,
        )
    }

    fn heiko(&mut self, turn: &Heiko) {
        match turn {
            Heiko::Write { file, text } => {
                write(&self.main(), file, text);
                self.call("vcs_status", json!({}));
            }
            Heiko::New => self.call("vcs_new", json!({})),
            Heiko::Describe(message) => {
                self.call("vcs_describe", json!({ "message": message }));
            }
            Heiko::Commit(message) => {
                self.call("vcs_commit", json!({ "message": message }));
            }
            Heiko::AddRun => {
                self.made += 1;
                let name = format!("r{}", self.made);
                let trunk = self.checkout.trunk().unwrap();
                self.checkout.add_workspace(&name, &trunk).unwrap();
                self.runs.push(name);
            }
            Heiko::ForgetRun => {
                if let Some(name) = self.runs.pop() {
                    self.checkout.forget_workspace(&name).unwrap();
                }
            }
        }
    }

    fn jj(&self, jj: &Path, turn: &Cli) {
        match turn {
            Cli::Write { file, text } => {
                write(&self.main(), file, text);
                self.cli(jj, &["status"]);
            }
            Cli::New => {
                self.cli(jj, &["new"]);
            }
            Cli::Describe(message) => {
                self.cli(jj, &["describe", "-m", message]);
            }
            Cli::Bookmark(name) => {
                self.cli(
                    jj,
                    &["bookmark", "set", name, "-r", "@", "--allow-backwards"],
                );
            }
        }
    }
}

fn write(dir: &Path, file: &str, text: &str) {
    let path = dir.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// Each turn's operations are heiko's exactly when heiko took the turn, as
/// `is_heikos` tells and as `jj op log` describes them.
#[hegel::test(
    test_cases = 25,
    suppress_health_check = [hegel::HealthCheck::TooSlow]
)]
fn the_jj_cli_and_heiko_tell_whose_each_operation_is(tc: TestCase) {
    let Some(jj) = jj_cli::matching_jj() else {
        eprintln!("no jj CLI of jj-lib's version: did not compare");
        return;
    };
    let turns: Vec<Turn> = tc.draw(gs::vecs(turn()).min_size(1).max_size(10));
    let mut world = World::new();
    let mut log = ops::OpLog::open(&world.main().join(".jj").join("repo"));
    // Whose each operation is, by id: what heiko set up is heiko's, but the
    // root, which is no one's.
    let mut heikos: HashMap<String, bool> = HashMap::new();
    for op in log.new_ops() {
        let root = ops::is_root(&op);
        if root {
            assert!(!is_heikos(&op).unwrap(), "the root is not heiko's");
        } else {
            ops::assert_heikos(&op, "setup");
        }
        heikos.insert(op.id().hex(), !root);
    }
    for turn in &turns {
        match turn {
            Turn::Heiko(step) => world.heiko(step),
            Turn::Cli(step) => world.jj(&jj, step),
        }
        let by_heiko = matches!(turn, Turn::Heiko(_));
        for op in log.new_ops() {
            let what = format!("{turn:?}");
            if by_heiko {
                ops::assert_heikos(&op, &what);
            } else {
                assert!(
                    !is_heikos(&op).unwrap(),
                    "{what}: the CLI's {:?} taken for heiko's",
                    op.metadata().description
                );
            }
            heikos.insert(op.id().hex(), by_heiko);
        }
    }
    // The CLI's own log: every operation, heiko's described `heiko: …`, the
    // CLI's and the root not.
    let listed = world.cli(
        &jj,
        &[
            "op",
            "log",
            "--no-graph",
            "--ignore-working-copy",
            "-T",
            r#"id ++ "\t" ++ description.first_line() ++ "\n""#,
        ],
    );
    let mut seen = Vec::new();
    for line in listed.lines() {
        let (id, description) = line.split_once('\t').unwrap();
        let by_heiko = heikos[id];
        assert_eq!(
            description.starts_with(DESCRIPTION_PREFIX),
            by_heiko,
            "jj op log: {line}"
        );
        seen.push(id);
    }
    assert_eq!(seen.len(), heikos.len(), "jj op log lists every operation");
    tc.event_value("operations", heikos.len() as f64);
}
