//! heiko-issues' book and band on every device (ADR 0048, ADR 0075):
//! the computer and two phones, through the real feed and encoding. The
//! person saves issues for later and starts runs on them; runs propose
//! moves; the person confirms and refuses them, the same move on two
//! devices at once; the band is folded, the project renamed, and heiko
//! starts again.
//!
//! - A column changes in two ways only: a run starts on a ready issue,
//!   which goes In progress, and the person confirms a move a run
//!   proposed. A proposal, a refusal and a restart move nothing.
//! - The same move answered on two devices is answered once: the
//!   computer's answer is taken, and the other finds the move gone.
//! - Once everything arrives, every phone shows what the computer does,
//!   the band's fold among it.
//! - The issues are their project's (ADR 0075): heiko lists the issues'
//!   project, of two repositories, and another; the store is under the
//!   project's id, a new name for the project keeps it, and the other
//!   project keeps no issue whatever is done.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_luau_plugins_host::store::{Fuse, Kv};
use heiko_testing::block_on_io;
use heiko_ui_plugin::ProjectId;
use heiko_ui_remote::WorkspaceEvent;
use serde_json::{Value, json};
use sync::{Keep, Layout, Net, Reply, Who, assert_synced};

use crate::sync;

/// The repository the issues' project has first, its other one, and
/// another project's.
const REPO: &str = "repo";
const SIBLING: &str = "repo-b";
const OTHER: &str = "other";
const LUAU: &str = "heiko-luau-plugins";

/// The projects heiko lists: the issues' own, of two repositories, and
/// another, which keeps none (ADR 0075).
fn layout() -> Layout {
    Layout(vec![vec![REPO.into(), SIBLING.into()], vec![OTHER.into()]])
}

/// Where heiko-issues keeps the project `id`'s store: its own database,
/// under the project's id.
fn store_of(net: &Net, id: &ProjectId) -> PathBuf {
    net.dir()
        .join("plugins")
        .join(LUAU)
        .join("stores")
        .join(heiko_luau_plugins::names::ISSUES)
        .join(format!("{id}.db"))
}

/// The other project's store holds no issue: what one project keeps is
/// not another's.
fn assert_other_keeps_none(net: &Net) {
    let other = net.host.project_of(OTHER).expect("listed");
    let path = store_of(net, &other);
    if !path.exists() {
        return;
    }
    let store = block_on_io(Kv::open(&path, Fuse::never())).unwrap();
    let kept = block_on_io(store.everything()).unwrap();
    let issues: Vec<&String> = kept
        .keys()
        .filter(|key| key.starts_with("issue/"))
        .collect();
    assert!(issues.is_empty(), "the other project keeps {issues:?}");
}

struct Board {
    net: Net,
    /// The issues' project.
    project: ProjectId,
    store: Arc<Kv>,
    /// How many names the project was given.
    names: usize,
    /// Each issue's column, as the model has it.
    columns: BTreeMap<String, String>,
    /// The issues with a chat that waits for the model.
    live: Vec<String>,
    /// How many issues the person saved.
    saved: usize,
    /// The band's fold, as the person left it.
    folded: Option<bool>,
}

fn issue(id: &str) -> Value {
    json!({
        "id": id, "title": format!("work on {id}"), "description": "",
        "criteria": [], "type": "task", "priority": 2, "column": "ready",
        "maker": "person", "runs": [],
        "labels": [], "comments": [], "links": [],
        "created": 1_793_700_000, "updated": 1_793_700_000,
    })
}

impl Board {
    fn new() -> Self {
        heiko::install();
        let net = Net::in_layout(2, Keep::Disk, layout());
        let project = net.host.project_of(REPO).expect("listed");
        let path = store_of(&net, &project);
        let store =
            Arc::new(block_on_io(Kv::open(&path, Fuse::never())).unwrap());
        let ids: Vec<String> = (1..=3).map(|n| format!("is-000{n}")).collect();
        block_on_io(async {
            let mut session = store.session().await;
            for id in &ids {
                session.put(&format!("issue/{id}"), issue(id));
            }
            session.commit().await.unwrap();
        });
        Self {
            net,
            project,
            store,
            names: 0,
            columns: ids.into_iter().map(|id| (id, "ready".into())).collect(),
            live: Vec::new(),
            saved: 0,
            folded: None,
        }
    }

    /// What the store keeps under `prefix`, by the rest of the key.
    fn under(&self, prefix: &str) -> BTreeMap<String, Value> {
        block_on_io(self.store.everything())
            .unwrap()
            .into_iter()
            .filter_map(|(key, value)| {
                Some((key.strip_prefix(prefix)?.to_owned(), value))
            })
            .collect()
    }

    /// Each issue's column, as the store has it.
    fn kept(&self) -> BTreeMap<String, String> {
        self.under("issue/")
            .into_iter()
            .map(|(id, issue)| {
                let column = issue["column"].as_str().unwrap_or("none");
                (id, column.to_owned())
            })
            .collect()
    }

    /// The moves that wait for the person, by issue.
    fn moves(&self) -> BTreeMap<String, Value> {
        self.under("move/")
    }

    /// A move that waits, drawn: its issue, its id and where it leads.
    fn a_move(&self, tc: &TestCase) -> Option<(String, String, String)> {
        let moves: Vec<(String, String, String)> = self
            .moves()
            .into_iter()
            .map(|(id, mv)| {
                let text = |key: &str| mv[key].as_str().unwrap().to_owned();
                (id, text("id"), text("to"))
            })
            .collect();
        (!moves.is_empty()).then(|| tc.draw(gs::sampled_from(moves)))
    }

    /// `who` carries out the issues' `action` with `args`, as a button
    /// of the board or of a proposed move does.
    fn act(&mut self, who: Who, action: &str, args: Value) {
        let act = json!({
            "act": "project_action",
            "plugin": heiko_luau_plugins::names::ISSUES,
            "project": self.project.as_str(),
            "action": action, "args": args,
        });
        let device = self.net.device(who);
        device.workspace.update(&mut device.cx, |_, cx| {
            cx.emit(WorkspaceEvent::PluginAct {
                plugin: LUAU.into(),
                action: act,
                asker: None,
            })
        });
    }

    fn in_column(&self, tc: &TestCase, column: &str) -> Option<String> {
        let ids: Vec<String> = self
            .columns
            .iter()
            .filter(|(_, at)| *at == column)
            .map(|(id, _)| id.clone())
            .collect();
        (!ids.is_empty()).then(|| tc.draw(gs::sampled_from(ids)))
    }

    fn check(&mut self) {
        self.net.settle();
        assert_eq!(self.kept(), self.columns, "the board's columns");
        assert_other_keeps_none(&self.net);
        self.net.assert_projects();
        // Each run of an issue is one the computer shows; an issue In
        // progress has one. No start is left under way.
        let runs: Vec<String> = self
            .net
            .computer
            .runs()
            .iter()
            .map(|run| run.id.0.to_string())
            .collect();
        for (id, issue) in self.under("issue/") {
            let its: Vec<&str> = issue["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            for run in &its {
                assert!(
                    runs.iter().any(|shown| shown == run),
                    "{id} has the run {run:?}, no chat"
                );
            }
            if issue["column"] == json!("in_progress") {
                assert!(!its.is_empty(), "{id} is In progress with no run");
            }
        }
        assert!(self.under("starting/").is_empty());
        for (id, mv) in self.moves() {
            assert_ne!(mv["to"].as_str(), Some(self.columns[&id].as_str()));
        }
        let ours = self.net.computer.synced();
        for phone in 0..self.net.phones.len() {
            let theirs = self.net.phones[phone].synced();
            assert_synced(&format!("phone {phone}"), &ours, &theirs);
        }
    }
}

#[hegel::state_machine]
impl Board {
    /// "Save for later", on any device: a new issue in Ready, with no
    /// run.
    #[rule(weight = 2)]
    fn save(&mut self, tc: TestCase) {
        if self.saved >= 3 {
            return;
        }
        self.saved += 1;
        let who = self.net.who(&tc, 0.5);
        let title = format!("saved {}", self.saved);
        self.act(who, "save", json!({ "text": title }));
        self.net.settle();
        let made: Vec<(String, Value)> = self
            .under("issue/")
            .into_iter()
            .filter(|(id, _)| !self.columns.contains_key(id))
            .collect();
        assert_eq!(made.len(), 1, "one issue saved: {made:#?}");
        assert_eq!(made[0].1["title"], json!(title));
        assert_eq!(made[0].1["runs"], json!([]));
        self.columns.insert(made[0].0.clone(), "ready".into());
        self.check();
    }

    /// "Start a run" on a ready card, on any device: a chat starts on
    /// the issue, which goes In progress at once.
    #[rule(weight = 3)]
    fn start_run(&mut self, tc: TestCase) {
        let Some(id) = self.in_column(&tc, "ready") else {
            return;
        };
        let who = self.net.who(&tc, 0.5);
        self.act(who, "start", json!({ "issue": id }));
        self.columns.insert(id.clone(), "in_progress".into());
        self.live.push(id);
        self.check();
    }

    /// The run of an issue proposes a move: a move waits, nothing moves.
    #[rule(weight = 4)]
    fn propose(&mut self, tc: TestCase) {
        if self.live.is_empty() {
            return;
        }
        let id = tc.draw(gs::sampled_from(self.live.clone()));
        let to =
            tc.draw(gs::sampled_from(vec!["in_review", "done", "blocked"]));
        assert!(
            self.net.gate.answer_for(
                &format!("Work on {id}"),
                Reply::Tool {
                    name: "issue_propose".into(),
                    args: json!({ "to": to, "reason": "the vendor" }),
                },
            ),
            "the run on {id} waits for the model"
        );
        self.net.host_settles();
        self.check();
    }

    /// The person confirms a move, on any device: the issue goes where
    /// the move leads.
    #[rule(weight = 4)]
    fn confirm(&mut self, tc: TestCase) {
        let Some((id, mv, to)) = self.a_move(&tc) else {
            return;
        };
        let who = self.net.who(&tc, 0.5);
        self.act(who, "confirm", json!({ "move": mv }));
        self.columns.insert(id, to);
        self.check();
        assert!(!self.moves().values().any(|kept| kept["id"] == json!(mv)));
    }

    /// The person refuses a move, on any device: it goes, and the issue
    /// stays.
    #[rule(weight = 2)]
    fn refuse(&mut self, tc: TestCase) {
        let Some((_, mv, _)) = self.a_move(&tc) else {
            return;
        };
        let who = self.net.who(&tc, 0.5);
        self.act(who, "refuse", json!({ "move": mv }));
        self.check();
        assert!(!self.moves().values().any(|kept| kept["id"] == json!(mv)));
    }

    /// The same move confirmed on the computer and refused on a phone at
    /// once: the computer's answer is taken first, and the phone's finds
    /// the move gone.
    #[rule(weight = 2)]
    fn same_move_twice(&mut self, tc: TestCase) {
        let Some((id, mv, to)) = self.a_move(&tc) else {
            return;
        };
        let phone = tc.draw(gs::integers::<usize>().max_value(1));
        self.act(Who::Computer, "confirm", json!({ "move": mv }));
        self.act(Who::Phone(phone), "refuse", json!({ "move": mv }));
        self.columns.insert(id, to);
        self.check();
    }

    /// The band over a run's composer folded or opened, on any device.
    #[rule(weight = 1)]
    fn fold_band(&mut self, tc: TestCase) {
        let open = tc.draw(gs::booleans());
        let who = self.net.who(&tc, 0.5);
        let device = self.net.device(who);
        device.workspace.update(&mut device.cx, |ws, cx| {
            ws.set_plugin_ui(
                LUAU,
                heiko_ui_plugin::tree::open_key("heiko-issues/issues-band"),
                Some(json!(open)),
                cx,
            )
        });
        self.folded = Some(!open);
        self.check();
    }

    /// The person gives the issues' project another name, on any
    /// device: its id stays, and the board with it.
    #[rule(weight = 1)]
    fn rename_the_project(&mut self, tc: TestCase) {
        let who = self.net.who(&tc, 0.5);
        self.names += 1;
        let name = format!("board {}", self.names);
        let project = self.project.clone();
        self.net.rename_project(who, &project, &name);
        self.check();
        assert_eq!(
            self.net.catalog_on(Who::Computer).project_name(&project),
            name
        );
    }

    /// heiko closes and starts again: the chats it cut off are still
    /// their issues' runs, and nothing moved.
    #[rule(weight = 1)]
    fn restart(&mut self, _tc: TestCase) {
        let before = self.moves();
        self.net.restart();
        self.live.clear();
        self.check();
        assert_eq!(self.moves(), before, "a restart proposes nothing");
    }
}

#[hegel::test(test_cases = 5, suppress_health_check = [HealthCheck::TooSlow])]
fn every_device_shows_the_issues_the_computer_does(tc: TestCase) {
    hegel::stateful::machine(Board::new()).steps(12).run(tc);
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn every_device_shows_the_issues_the_computer_does_nightly(tc: TestCase) {
    hegel::stateful::machine(Board::new()).steps(40).run(tc);
}
