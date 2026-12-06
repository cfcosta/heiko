//! heiko-issues (and heiko-todo) in the real host (ADR 0048, ADR 0075):
//! the computer's window over the host, with every plugin's host half,
//! a phone, and a model that answers only when the test says, so runs
//! stay live as long as it wants. Runs start on no issue; research;
//! open their issue or join one; propose moves, alone and at once; set
//! steps; end, are stopped, ask for a run on a ready issue; heiko closes
//! and starts again.
//!
//! - A run started on no issue has none, and no issue is made for it,
//!   until its agent opens one: one call makes exactly one issue, the
//!   agent's, made in that run, In progress, with the run its run; or
//!   joins one there is. Research writes nothing.
//! - Every run's issue, or that it has none, is the same in the store,
//!   on the computer and on a phone, mid-run, when it ends, when it is
//!   stopped, and when heiko starts again.
//! - A run moves no issue: an issue's column changes only as a run
//!   starts on it, or opens it, ready.
//! - One move waits for an issue at most: of runs proposing for one
//!   issue at once, each is answered, and one move is left.
//! - A run that ended by itself proposes In review for its issue; one
//!   with no issue proposes nothing.
//! - An allowed dispatch starts exactly one run, on the issue, however
//!   many devices allowed it; a denied one starts nothing.
//! - A main chat is a conversation: whatever is said in it, from the
//!   computer or a phone, it has no issue, on either, and no issue is
//!   made for it.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use hegel::{HealthCheck, TestCase, generators as gs};
use heiko_agent::tool::RunId;
use heiko_luau_plugins_host::store::{Fuse, Kv};
use heiko_testing::block_on_io;
use heiko_ui_plugin::ProjectId;
use heiko_ui_remote::{
    WorkspaceEvent,
    view::{Item, ToolState},
};
use serde_json::{Value, json};
use sync::{Keep, Layout, Net, Reply, Who};

use crate::sync;

/// The repository the issues' project has first, its other one, where
/// chats start too, and another project's.
const REPO: &str = "repo";
const SIBLING: &str = "repo-b";
const OTHER: &str = "other";
/// heiko-luau-plugins, whose host half runs heiko-todo.
const LUAU: &str = "heiko-luau-plugins";
/// What every message of the main chat's conversation opens with.
const MAIN: &str = "«main»";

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

/// A chat the test started: what its first message holds, and its run.
#[derive(Debug, Clone)]
struct Chat {
    mark: String,
    run: RunId,
}

struct Todo {
    net: Net,
    /// The issues' project: chats in either of its repositories work
    /// on issues of the one store it has.
    project: ProjectId,
    store: Arc<Kv>,
    issues: Vec<String>,
    /// The chats going on: each waits for the model.
    chats: Vec<Chat>,
    /// Each issue's runs, oldest first, as the model has it.
    runs: BTreeMap<String, Vec<RunId>>,
    /// The column each issue is kept in, as the model has it.
    columns: BTreeMap<String, &'static str>,
    next: usize,
    /// The issues handed on once: a chat started on one is told apart
    /// by its first message.
    dispatched: Vec<String>,
    /// Each issue's title, as the model has it.
    titles: BTreeMap<String, String>,
    /// Every run the test started, with its issue or none, as the model
    /// has it: live or not, before a restart and after.
    known: BTreeMap<RunId, Option<String>>,
    /// How often the main chat was written to.
    said_to_main: usize,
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

impl Todo {
    fn new() -> Self {
        heiko::install();
        let net = Net::in_layout(1, Keep::Disk, layout());
        let project = net.host.project_of(REPO).expect("listed");
        let path = store_of(&net, &project);
        let store =
            Arc::new(block_on_io(Kv::open(&path, Fuse::never())).unwrap());
        let issues: Vec<String> =
            (1..=3).map(|n| format!("is-000{n}")).collect();
        block_on_io(async {
            let mut session = store.session().await;
            for id in &issues {
                session.put(&format!("issue/{id}"), issue(id));
            }
            session.commit().await.unwrap();
        });
        Self {
            net,
            project,
            store,
            runs: issues.iter().map(|id| (id.clone(), Vec::new())).collect(),
            columns: issues.iter().map(|id| (id.clone(), "ready")).collect(),
            titles: issues
                .iter()
                .map(|id| (id.clone(), format!("work on {id}")))
                .collect(),
            issues,
            chats: Vec::new(),
            next: 0,
            dispatched: Vec::new(),
            said_to_main: 0,
            known: BTreeMap::new(),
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

    /// Each issue, as the store keeps it.
    fn kept(&self) -> BTreeMap<String, Value> {
        self.under("issue/")
    }

    /// The moves that wait for the person, by issue.
    fn moves(&self) -> BTreeMap<String, Value> {
        self.under("move/")
    }

    /// The issue `run` works on, as the model has it, if it has one.
    fn issue_of(&self, run: &RunId) -> Option<String> {
        self.known.get(run).cloned().flatten()
    }

    /// The run whose conversation starts with `mark`.
    fn run_of(&mut self, mark: &str) -> Option<RunId> {
        self.net.computer.runs().into_iter().find_map(|run| {
            let first = run.items.iter().find_map(|item| match item {
                Item::User(text) => Some(text.clone()),
                _ => None,
            })?;
            first.contains(mark).then_some(run.id)
        })
    }

    /// The last call of `tool` the run `run` made: its id, and why it
    /// failed, if it did.
    fn last_call(
        &mut self,
        run: &RunId,
        tool: &str,
    ) -> Option<(String, Option<String>)> {
        let view = self
            .net
            .computer
            .runs()
            .into_iter()
            .find(|view| &view.id == run)?;
        view.items.iter().rev().find_map(|item| match item {
            Item::Tool(card) if card.tool == tool => Some((
                card.call_id.clone(),
                match &card.state {
                    ToolState::Failed(why) => Some(why.clone()),
                    _ => None,
                },
            )),
            Item::Tool(card) if card.tool == "codemode" => {
                heiko_codemode::ui::calls(&card.call_id, &card.data)
                    .rows
                    .into_iter()
                    .rev()
                    .find(|row| row.name == tool)
                    .map(|row| (row.id, row.error))
            }
            _ => None,
        })
    }

    /// The id of the `issue_dispatch` call of `run` that waits for the
    /// person, once its Allow card shows: the run's state holds the ask.
    /// The card runs before that, while the tool's hook does, and an
    /// answer then finds nothing to take.
    fn asking(&mut self, run: &RunId) -> String {
        let deadline = std::time::Instant::now() + sync::SETTLE;
        let mut states = String::new();
        loop {
            assert!(
                std::time::Instant::now() < deadline,
                "the card never asked: {states}"
            );
            self.net.computer.cx.run_until_parked();
            let view = self
                .net
                .computer
                .runs()
                .into_iter()
                .find(|view| &view.id == run);
            if let Some(view) = &view {
                states = format!(
                    "{:?}",
                    view.plugin_states
                        .iter()
                        .map(|(name, state)| (name, state.json()))
                        .collect::<Vec<_>>()
                );
            }
            let waiting = view.and_then(|view| {
                let asks = &view.plugin_states.get(LUAU)?.json()["asks"];
                view.items.iter().rev().find_map(|item| match item {
                    Item::Tool(card)
                        if card.tool == "issue_dispatch"
                            && matches!(card.state, ToolState::Running)
                            && asks[&card.call_id]["outcome"] == "waiting" =>
                    {
                        Some(card.call_id.clone())
                    }
                    _ => None,
                })
            });
            if let Some(call) = waiting {
                return call;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn pick_chat(&self, tc: &TestCase) -> Option<Chat> {
        if self.chats.is_empty() {
            return None;
        }
        let at = tc.draw(gs::integers().max_value(self.chats.len() - 1));
        Some(self.chats[at].clone())
    }

    fn pick_issue(&self, tc: &TestCase) -> String {
        tc.draw(gs::sampled_from(self.issues.clone()))
    }

    fn answer(&mut self, chat: &Chat, reply: Reply) {
        assert!(
            self.net.gate.answer_for(&chat.mark, reply),
            "{} waits for the model",
            chat.mark
        );
    }

    /// The issues the store keeps that the model does not know yet.
    fn made(&self) -> Vec<(String, Value)> {
        self.kept()
            .into_iter()
            .filter(|(id, _)| !self.runs.contains_key(id))
            .collect()
    }

    /// A run the test started on `prompt` and the model does not know
    /// yet: it has no issue, and none was made for it.
    fn started(&mut self, run: &RunId, mark: &str) {
        let made = self.made();
        assert_eq!(made, Vec::new(), "no issue for {mark}");
        self.known.insert(run.clone(), None);
    }

    /// The person starts a chat in `repo`, of the issues' project.
    fn start_in(&mut self, _repo: &str) {
        self.next += 1;
        let mark = format!("«chat {}»", self.next);
        let device = &mut self.net.computer;
        let model = device
            .workspace
            .read_with(&device.cx, |ws, _| ws.next_model().clone());
        let prompt = format!("{mark} work");
        let project = self.project.clone();
        let device = &mut self.net.computer;
        let asked = prompt.clone();
        device.workspace.update(&mut device.cx, |_, cx| {
            cx.emit(WorkspaceEvent::NewRun {
                prompt: asked,
                model,
                project,
                images: Vec::new(),
                issue: None,
            })
        });
        self.net.host_settles();
        let run = self.run_of(&mark).expect("the chat started");
        self.started(&run, &mark);
        self.chats.push(Chat { mark, run });
        self.check();
    }

    /// The first `n` chats propose for the issue `id` at once, each to
    /// another column.
    fn propose_together(&mut self, id: &str, n: usize) {
        let contenders: Vec<Chat> = self.chats[..n].to_vec();
        let targets = ["in_review", "done", "blocked"];
        for (at, chat) in contenders.iter().enumerate() {
            self.answer(
                chat,
                Reply::Tool {
                    name: "issue_propose".into(),
                    args: json!({ "id": id, "to": targets[at], "reason": "the reason" }),
                },
            );
        }
        self.net.host_settles();
        for chat in &contenders {
            let (_, failed) =
                self.last_call(&chat.run, "issue_propose").unwrap();
            assert_eq!(failed, None, "{} could not propose", chat.mark);
        }
        let mv = &self.moves()[id];
        let by = contenders
            .iter()
            .position(|chat| mv["run"] == json!(chat.run.0.as_ref()))
            .unwrap_or_else(|| panic!("{mv} is none of theirs"));
        assert_eq!(mv["to"], json!(targets[by]), "a move is one run's, whole");
        self.check();
    }

    fn check(&mut self) {
        // The phone hears all the computer did.
        self.net.settle();
        self.net.assert_no_run_nobody_asked_for();
        assert_other_keeps_none(&self.net);
        let kept = self.kept();
        assert_eq!(
            kept.keys().collect::<Vec<_>>(),
            self.runs.keys().collect::<Vec<_>>(),
            "the issues there are"
        );
        for (id, issue) in &kept {
            // Its runs are the ones that started on it, in order: no
            // run's end, stop or cut-off takes it away.
            let runs: Vec<&str> = issue["runs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let model: Vec<&str> =
                self.runs[id].iter().map(|run| run.0.as_ref()).collect();
            assert_eq!(runs, model, "the runs of {id}");
            // No run moved it.
            assert_eq!(
                issue["column"].as_str(),
                Some(self.columns[id]),
                "the column of {id}"
            );
            assert!(issue["claim"].is_null() && issue["status"].is_null());
            assert_eq!(issue["title"], json!(self.titles[id]), "{id}'s title");
        }
        // Each run's issue, or that it has none, on the computer and a
        // phone: a run with none is in no issue's runs.
        for (run, issue) in &self.known {
            if let Some(issue) = issue {
                assert!(self.runs[issue].contains(run), "{run:?} is {issue}'s");
            } else {
                assert!(
                    self.runs.values().all(|runs| !runs.contains(run)),
                    "{run:?} is in no issue's runs"
                );
            }
            for who in [Who::Computer, Who::Phone(0)] {
                let device = self.net.device(who);
                let shown = device
                    .runs()
                    .into_iter()
                    .find(|view| &view.id == run)
                    .map(|view| view.issue);
                assert_eq!(
                    shown,
                    Some(issue.clone()),
                    "{run:?}'s issue on {who:?}"
                );
            }
        }
        // No main chat has an issue, on the computer or a phone.
        for repo in [REPO, SIBLING, OTHER] {
            let main = self.net.main_of(repo);
            for who in [Who::Computer, Who::Phone(0)] {
                let device = self.net.device(who);
                let issue = device
                    .runs()
                    .into_iter()
                    .find(|view| view.id == main)
                    .and_then(|view| view.issue);
                assert_eq!(issue, None, "{repo}'s main chat on {who:?}");
            }
        }
        // One move an issue at most, each of an issue there is, none to
        // the column its issue is in.
        for (id, mv) in self.moves() {
            assert_eq!(mv["issue"], json!(id));
            assert_ne!(mv["to"].as_str(), Some(self.columns[&id]), "{mv}");
        }
        // No start is left under way.
        assert!(self.under("starting/").is_empty());
    }

    /// `who` writes to a main chat, and it answers. It is the other
    /// project's, whose store must stay empty
    /// ([`assert_other_keeps_none`]): chats in the issues' project fork
    /// their main chat, and would open with what was said to it.
    fn say_to_main(&mut self, who: Who) {
        let main = self.net.main_of(OTHER);
        self.said_to_main += 1;
        // Its first message marks every request of its conversation.
        let text = match self.said_to_main {
            1 => format!(
                "{MAIN} Hey, I want you to do an audit of the last 24h of \
                 changes."
            ),
            n => format!("{MAIN} and now part {n}"),
        };
        self.net.say_to(who, &main, text);
        self.net.settle();
        assert!(self.net.gate.answer_for(MAIN, Reply::Text), "main asks");
        self.net.settle();
        self.check();
    }
}

#[hegel::state_machine]
impl Todo {
    /// The person starts a chat in one of the project's repositories.
    #[rule(weight = 3)]
    fn start_chat(&mut self, tc: TestCase) {
        if self.chats.len() >= 4 {
            return;
        }
        let repo = tc.draw(gs::sampled_from(vec![REPO, SIBLING]));
        self.start_in(repo);
    }

    /// The person writes to a main chat, on the computer or a phone,
    /// and it answers: no issue is made, and it has none.
    #[rule(weight = 2)]
    fn talk_to_main(&mut self, tc: TestCase) {
        let who = self.net.who(&tc, 0.5);
        self.say_to_main(who);
    }

    /// A chat researches: it reads its issue, lists and searches. It
    /// writes nothing, and a chat with no issue still has none.
    #[rule(weight = 2)]
    fn research(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let before = self.kept();
        let (name, args) = tc.draw(gs::sampled_from(vec![
            ("issue_show", json!({})),
            ("issue_list", json!({})),
            ("issue_search", json!({ "text": "work" })),
        ]));
        self.answer(
            &chat,
            Reply::Tool {
                name: name.into(),
                args,
            },
        );
        self.net.host_settles();
        let (_, failed) = self.last_call(&chat.run, name).unwrap();
        assert_eq!(failed, None, "{} could not read", chat.mark);
        assert_eq!(self.kept(), before, "research writes nothing");
        self.check();
    }

    /// A chat's work turns to changing code: it opens its issue, or
    /// joins one there is. A chat that has one is refused.
    #[rule(weight = 3)]
    fn open(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let had = self.issue_of(&chat.run);
        let joins = tc.draw(gs::booleans());
        let args = if joins {
            json!({ "id": self.pick_issue(&tc) })
        } else {
            json!({ "title": format!("Opened by {}", chat.mark) })
        };
        let before = self.kept();
        self.answer(
            &chat,
            Reply::Tool {
                name: "issue_open".into(),
                args: args.clone(),
            },
        );
        self.net.host_settles();
        let (_, failed) = self.last_call(&chat.run, "issue_open").unwrap();
        if let Some(had) = had {
            let failed = failed.unwrap_or_default();
            assert!(
                failed.contains(&format!("works on {had} already")),
                "{failed}"
            );
            assert_eq!(self.kept(), before);
            self.check();
            return;
        }
        if joins {
            let id = args["id"].as_str().unwrap().to_owned();
            if self.columns[&id] == "done" {
                assert!(failed.unwrap_or_default().contains("is done"));
                assert_eq!(self.kept(), before);
                self.check();
                return;
            }
            assert_eq!(failed, None, "{} could not join {id}", chat.mark);
            assert_eq!(self.made(), Vec::new(), "joining makes no issue");
            self.runs.get_mut(&id).unwrap().push(chat.run.clone());
            // No issue here waits on another.
            if self.columns[&id] == "ready" {
                self.columns.insert(id.clone(), "in_progress");
            }
            self.known.insert(chat.run.clone(), Some(id));
        } else {
            assert_eq!(failed, None, "{} could not open", chat.mark);
            let made = self.made();
            assert_eq!(made.len(), 1, "exactly one issue: {made:#?}");
            let (id, issue) = &made[0];
            assert_eq!(issue["runs"], json!([chat.run.0.as_ref()]));
            assert_eq!(issue["maker"], json!("agent"));
            assert_eq!(issue["made_in"], json!(chat.run.0.as_ref()));
            assert_eq!(issue["title"], args["title"]);
            self.titles
                .insert(id.clone(), args["title"].as_str().unwrap().into());
            self.runs.insert(id.clone(), vec![chat.run.clone()]);
            self.columns.insert(id.clone(), "in_progress");
            self.issues.push(id.clone());
            self.known.insert(chat.run.clone(), Some(id.clone()));
        }
        self.check();
    }

    /// A chat proposes a move of an issue: it is answered, a move
    /// waits, and nothing moved.
    #[rule(weight = 4)]
    fn propose(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let id = self.pick_issue(&tc);
        let to =
            tc.draw(gs::sampled_from(vec!["in_review", "done", "blocked"]));
        self.answer(
            &chat,
            Reply::Tool {
                name: "issue_propose".into(),
                args: json!({ "id": id, "to": to, "reason": "the reason" }),
            },
        );
        self.net.host_settles();
        let (_, failed) = self.last_call(&chat.run, "issue_propose").unwrap();
        assert_eq!(failed, None, "{} could not propose for {id}", chat.mark);
        let mv = &self.moves()[&id];
        assert_eq!(mv["to"], json!(to));
        assert_eq!(mv["run"], json!(chat.run.0.as_ref()));
        self.check();
    }

    /// Two or three chats propose for one issue at once: the store takes
    /// them one at a time, each is answered, and one move is left, the
    /// last one's.
    #[rule(weight = 2)]
    fn propose_at_once(&mut self, tc: TestCase) {
        if self.chats.len() < 2 {
            return;
        }
        let id = self.pick_issue(&tc);
        let n: usize = tc.draw(
            gs::integers()
                .min_value(2)
                .max_value(self.chats.len().min(3)),
        );
        self.propose_together(&id, n);
    }

    /// A chat sets its steps.
    #[rule(weight = 2)]
    fn set_steps(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let n = tc.draw(gs::integers::<usize>().min_value(1).max_value(3));
        let steps: Vec<String> = (0..n)
            .map(|at| format!("step {at} of {}", chat.mark))
            .collect();
        let args = json!({ "steps": steps.iter().enumerate().map(|(at, text)| json!({
            "text": text,
            "status": if at == 0 { "in_progress" } else { "pending" },
        })).collect::<Vec<_>>() });
        self.answer(
            &chat,
            Reply::Tool {
                name: "todo_write".into(),
                args,
            },
        );
        self.net.host_settles();
        let (_, failed) = self.last_call(&chat.run, "todo_write").unwrap();
        assert_eq!(failed, None, "{} could not write steps", chat.mark);
        self.check();
    }

    /// A chat's turn ends: its issue, In progress, is proposed for In
    /// review, and stays where it is, the run still its own.
    #[rule(weight = 2)]
    fn finish(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let before = self.moves();
        self.answer(&chat, Reply::Text);
        self.net.host_settles();
        self.chats.retain(|other| other.run != chat.run);
        match self.issue_of(&chat.run) {
            Some(id) => {
                let mv = &self.moves()[&id];
                assert_eq!(
                    mv["to"],
                    json!("in_review"),
                    "{id} after {}",
                    chat.mark
                );
                assert_eq!(mv["run"], json!(chat.run.0.as_ref()));
            }
            None => assert_eq!(
                self.moves(),
                before,
                "a run with no issue proposes nothing"
            ),
        }
        self.check();
    }

    /// The person stops a chat: it proposes nothing, and stays its
    /// issue's.
    #[rule(weight = 1)]
    fn cancel(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let before = self.moves();
        let device = &mut self.net.computer;
        let run = chat.run.clone();
        device.workspace.update(&mut device.cx, |_, cx| {
            cx.emit(WorkspaceEvent::Cancel { run })
        });
        self.net.host_settles();
        self.chats.retain(|other| other.run != chat.run);
        assert_eq!(self.moves(), before, "a stopped run proposes nothing");
        self.check();
    }

    /// heiko closes and starts again: the runs it cut off are over, and
    /// each is still its issue's. Nothing moved.
    #[rule(weight = 1)]
    fn restart(&mut self, _tc: TestCase) {
        let before = self.moves();
        self.net.restart();
        self.chats.clear();
        assert_eq!(self.moves(), before, "a restart proposes nothing");
        self.check();
    }

    /// A chat asks for a run on a ready issue; the person allows it from
    /// the computer and the phone at once, or denies it: one run at most
    /// starts, on the issue, which goes In progress.
    #[rule(weight = 2)]
    fn dispatch(&mut self, tc: TestCase) {
        let Some(chat) = self.pick_chat(&tc) else {
            return;
        };
        let free: Vec<String> = self
            .issues
            .iter()
            .filter(|id| {
                self.columns[*id] == "ready" && !self.dispatched.contains(id)
            })
            .cloned()
            .collect();
        if free.is_empty() || self.chats.len() >= 4 {
            return;
        }
        let id = tc.draw(gs::sampled_from(free));
        self.answer(
            &chat,
            Reply::Tool {
                name: "issue_dispatch".into(),
                args: json!({ "id": id }),
            },
        );
        // The call waits for the person, not the model: until its card
        // asks.
        let call = self.asking(&chat.run);
        let allowed = tc.draw(gs::booleans());
        let act = json!({
            "act": "answer", "run": chat.run.0.as_ref(), "call": call,
            "allowed": allowed, "reason": "not now",
        });
        let runs_before = self.net.computer.runs().len();
        for who in [Who::Computer, Who::Phone(0)] {
            let device = self.net.device(who);
            let action = act.clone();
            device.workspace.update(&mut device.cx, |_, cx| {
                cx.emit(WorkspaceEvent::PluginAct {
                    plugin: LUAU.into(),
                    action,
                    asker: None,
                })
            });
        }
        self.net.settle();
        let started = self.net.computer.runs().len() - runs_before;
        let mark = format!("Work on {id}");
        if allowed {
            assert_eq!(started, 1, "one chat starts on {id}");
            // The issues plugin asked for it.
            self.net.plugin_started_a_chat();
            let run = self.run_of(&mark).expect("the chat on the issue");
            self.runs.get_mut(&id).unwrap().push(run.clone());
            self.columns.insert(id.clone(), "in_progress");
            self.known.insert(run.clone(), Some(id.clone()));
            self.chats.push(Chat { mark, run });
        } else {
            assert_eq!(started, 0, "a denied dispatch starts nothing");
        }
        self.dispatched.push(id);
        self.check();
    }
}

#[hegel::test(test_cases = 6, suppress_health_check = [HealthCheck::TooSlow])]
fn runs_stay_with_their_issues(tc: TestCase) {
    hegel::stateful::machine(Todo::new()).steps(14).run(tc);
}

/// Two chats answered at once took each other's scripted turn, so a
/// move was one run's with the other's column: the gate scripts and
/// takes a turn under one lock. Twice, since it raced.
#[test]
fn two_runs_proposing_at_once_each_propose_their_own() {
    for _ in 0..2 {
        let mut todo = Todo::new();
        todo.start_in(REPO);
        todo.start_in(SIBLING);
        todo.propose_together("is-0001", 2);
    }
}

#[hegel::test(
    profile = "nightly_slow",
    suppress_health_check = [HealthCheck::TooSlow]
)]
#[ignore = "nightly"]
fn runs_stay_with_their_issues_nightly(tc: TestCase) {
    hegel::stateful::machine(Todo::new()).steps(40).run(tc);
}

/// Pinned from the machine: the person writes to a main chat, then
/// starts a chat. The main chat makes no issue on either device, and
/// neither does the chat: it starts on none. (At first this made an
/// issue for the main chat's words in the issues' project.)
#[test]
fn a_chat_after_the_main_chat_spoke_has_no_issue() {
    let mut todo = Todo::new();
    todo.say_to_main(Who::Computer);
    todo.say_to_main(Who::Phone(0));
    todo.start_in(REPO);
    todo.check();
}

/// The person's case: a chat that only reads makes no issue, on either
/// device; once its work turns to changing code it opens one, and the
/// run is that issue's on the computer and a phone, mid-run, at its
/// end, and after heiko starts again. Its end proposes In review only
/// then.
#[test]
fn a_chat_that_only_reads_makes_no_issue_then_opens_one() {
    let mut todo = Todo::new();
    todo.start_in(REPO);
    let chat = todo.chats[0].clone();
    for (name, args) in [
        ("issue_show", json!({})),
        ("issue_search", json!({ "text": "retry" })),
        ("issue_list", json!({})),
    ] {
        todo.answer(
            &chat,
            Reply::Tool {
                name: name.into(),
                args,
            },
        );
        todo.net.host_settles();
        assert_eq!(todo.made(), Vec::new(), "reading makes no issue");
        todo.check();
    }
    todo.answer(
        &chat,
        Reply::Tool {
            name: "issue_open".into(),
            args: json!({
                "title": "Honor Retry-After",
                "description": "The loop ignores the header.",
            }),
        },
    );
    todo.net.host_settles();
    let made = todo.made();
    assert_eq!(made.len(), 1, "{made:#?}");
    let id = made[0].0.clone();
    todo.titles.insert(id.clone(), "Honor Retry-After".into());
    todo.runs.insert(id.clone(), vec![chat.run.clone()]);
    todo.columns.insert(id.clone(), "in_progress");
    todo.issues.push(id.clone());
    todo.known.insert(chat.run.clone(), Some(id.clone()));
    todo.check();
    todo.answer(&chat, Reply::Text);
    todo.net.host_settles();
    todo.chats.clear();
    assert_eq!(todo.moves()[&id]["to"], json!("in_review"));
    todo.check();
    todo.net.restart();
    todo.check();
}
