//! The reference model of heiko-issues' store (ADR 0048, ADR 0075):
//! each change the tools, the person's actions and heiko's news of runs
//! make, the slow, plain way, over issues and the moves that wait as
//! the plugin keeps them.

use std::collections::{BTreeMap, BTreeSet};

use hegel::{TestCase, generators as gs};
use heiko_luau_plugins_host::runtime::Hook;
use serde_json::{Value, json};

use super::plain;

pub const RUNS: [&str; 2] = ["r1", "r2"];

/// The runs heiko tells the plugin of: the two that call tools, and
/// two more.
pub const STARTED: [&str; 4] = ["r1", "r2", "r3", "f1"];

/// One call the test makes.
#[derive(Debug, Clone)]
pub enum Op {
    Create {
        title: String,
        kind: String,
        priority: i64,
        criteria: usize,
        parent: Option<String>,
        blocked_by: Vec<String>,
    },
    Priority {
        id: String,
        priority: i64,
    },
    Link {
        id: String,
        kind: String,
        on: String,
        remove: bool,
    },
    /// The step's run opens its issue: joins `id`, or makes one titled
    /// `title`.
    Open {
        id: Option<String>,
        title: String,
    },
    /// heiko tells of the run `run`: on `issue`, as a fork of `parent`,
    /// or with neither.
    Started {
        run: String,
        issue: Option<String>,
        parent: Option<String>,
        text: String,
    },
    /// The step's run proposes a move of `id`, or of its own issue.
    Propose {
        id: Option<String>,
        to: String,
        reason: String,
    },
    /// The person confirms the move `mv`.
    Confirm {
        mv: String,
    },
    /// The person refuses it.
    Refuse {
        mv: String,
    },
    /// heiko tells that `run` landed in `repos`.
    Landed {
        run: String,
        repos: Vec<String>,
    },
    RunEnd,
    Check {
        id: String,
        at: i64,
    },
    Comment {
        id: String,
        text: String,
    },
    Delete {
        id: String,
    },
}

/// A call, by which run and when.
#[derive(Debug, Clone)]
pub struct Step {
    pub run: String,
    pub now: i64,
    pub op: Op,
}

impl Step {
    /// The hook the plugin is called on, and with what.
    pub fn call(&self) -> (Hook, Value) {
        let tool = |name: &str, args: Value| (Hook::Tool(name.into()), args);
        match &self.op {
            Op::Create {
                title,
                kind,
                priority,
                criteria,
                parent,
                blocked_by,
            } => {
                let mut args = json!({
                    "title": title,
                    "type": kind,
                    "priority": format!("P{priority}"),
                    "criteria": (0..*criteria).map(|n| format!("c{n}")).collect::<Vec<_>>(),
                });
                if let Some(parent) = parent {
                    args["parent"] = json!(parent);
                }
                if !blocked_by.is_empty() {
                    args["blocked_by"] = json!(blocked_by);
                }
                tool("issue_create", args)
            }
            Op::Priority { id, priority } => tool(
                "issue_update",
                json!({ "id": id, "priority": format!("P{priority}") }),
            ),
            Op::Link {
                id,
                kind,
                on,
                remove,
            } => tool(
                "issue_link",
                json!({ "id": id, "kind": kind, "on": on, "remove": remove }),
            ),
            Op::Open { id: Some(id), .. } => {
                tool("issue_open", json!({ "id": id }))
            }
            Op::Open { id: None, title } => {
                tool("issue_open", json!({ "title": title }))
            }
            Op::Started {
                run,
                issue,
                parent,
                text,
            } => (
                Hook::RunStarted,
                json!({ "run": run, "issue": issue, "parent": parent, "text": text, "repo": "home" }),
            ),
            Op::Propose { id, to, reason } => {
                let mut args = json!({ "to": to, "reason": reason });
                if let Some(id) = id {
                    args["id"] = json!(id);
                }
                tool("issue_propose", args)
            }
            Op::Confirm { mv } => {
                (Hook::Action("confirm".into()), json!({ "move": mv }))
            }
            Op::Refuse { mv } => {
                (Hook::Action("refuse".into()), json!({ "move": mv }))
            }
            Op::Landed { run, repos } => {
                (Hook::RunLanded, json!({ "run": run, "repos": repos }))
            }
            Op::RunEnd => (
                Hook::RunEnd,
                json!({ "stop": "Stop", "text": "", "turns": 1, "cost": 0 }),
            ),
            Op::Check { id, at } => {
                tool("issue_check", json!({ "id": id, "criterion": at }))
            }
            Op::Comment { id, text } => {
                tool("issue_comment", json!({ "id": id, "text": text }))
            }
            Op::Delete { id } => {
                (Hook::Action("undo".into()), json!({ "forget": id }))
            }
        }
    }
}

/// The reference model of the store: issues as the plugin keeps them,
/// the ids retired, and the moves that wait for the person, by issue.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Store {
    pub issues: BTreeMap<String, Value>,
    pub retired: BTreeSet<String>,
    pub moves: BTreeMap<String, Value>,
    /// How many moves were ever proposed: the next one's number.
    pub seq: i64,
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

/// A column's title.
fn title_of(column: &str) -> &'static str {
    match column {
        "ready" => "Ready",
        "in_progress" => "In progress",
        "in_review" => "In review",
        "blocked" => "Blocked",
        "done" => "Done",
        other => panic!("no column {other}"),
    }
}

/// What a run asks of the person: a move of `issue` to `to`.
struct Ask<'a> {
    issue: &'a str,
    to: &'a str,
    run: &'a str,
    title: String,
    line: String,
    reason: Option<String>,
    on: Option<&'a str>,
    blocked: Option<String>,
    unlink: bool,
    again: bool,
}

impl Store {
    fn taken(&self, id: &str) -> bool {
        self.issues.contains_key(id) || self.retired.contains(id)
    }

    /// The issue `run` works on: the one whose runs hold it, the newest
    /// if several do.
    pub fn of_run(&self, run: &str) -> Option<String> {
        self.issues
            .iter()
            .filter(|(_, issue)| {
                issue["runs"]
                    .as_array()
                    .is_some_and(|runs| runs.contains(&json!(run)))
            })
            .max_by(|(a_id, a), (b_id, b)| {
                let at = |issue: &Value| issue["created"].as_f64().unwrap();
                at(a).total_cmp(&at(b)).then(a_id.cmp(b_id))
            })
            .map(|(id, _)| id.clone())
    }

    fn links(issue: &Value) -> Vec<(String, String)> {
        issue["links"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|link| {
                (text(&link["id"]).to_owned(), text(&link["kind"]).to_owned())
            })
            .collect()
    }

    fn set_links(issue: &mut Value, links: &[(String, String)]) {
        issue["links"] = json!(
            links
                .iter()
                .map(|(id, kind)| json!({ "id": id, "kind": kind }))
                .collect::<Vec<_>>()
        );
    }

    /// Whether `issue` has a `blocks` link from `on`.
    fn waits_on(issue: &Value, on: &str) -> bool {
        Self::links(issue).contains(&(on.to_owned(), "blocks".to_owned()))
    }

    /// The issues not Done that block `id`, in id order.
    fn open_blockers(&self, id: &str) -> Vec<String> {
        let mut out: Vec<String> = Self::links(&self.issues[id])
            .into_iter()
            .filter(|(on, kind)| {
                kind == "blocks"
                    && self
                        .issues
                        .get(on)
                        .is_some_and(|by| by["column"] != json!("done"))
            })
            .map(|(on, _)| on)
            .collect();
        out.sort();
        out
    }

    /// The column `id` shows in: the one it is kept in, but Blocked for
    /// a Ready issue that waits on one not Done.
    pub fn shown(&self, id: &str) -> String {
        let column = text(&self.issues[id]["column"]);
        if column == "ready" && !self.open_blockers(id).is_empty() {
            return "blocked".into();
        }
        column.to_owned()
    }

    /// Whether a way leads from `from` to `to` through `blocks` links.
    fn reaches(&self, from: &str, to: &str, seen: &mut Vec<String>) -> bool {
        if from == to {
            return true;
        }
        if seen.iter().any(|s| s == from) {
            return false;
        }
        seen.push(from.to_owned());
        let next: Vec<String> = self
            .issues
            .iter()
            .filter(|(_, issue)| Self::waits_on(issue, from))
            .map(|(id, _)| id.clone())
            .collect();
        next.iter().any(|id| self.reaches(id, to, seen))
    }

    /// Whether `blocker` may come to block `id`.
    fn may_block(&self, blocker: &str, id: &str) -> bool {
        blocker != id && !self.reaches(id, blocker, &mut Vec::new())
    }

    /// Whether `id` may go to Done: an epic once its children all have.
    fn may_close(&self, id: &str) -> bool {
        self.issues[id]["type"] != json!("epic")
            || !self.issues.values().any(|child| {
                Self::links(child).contains(&(id.to_owned(), "parent".into()))
                    && child["column"] != json!("done")
            })
    }

    fn get(&self, id: &str) -> Result<Value, ()> {
        self.issues.get(id).cloned().ok_or(())
    }

    fn save(&mut self, mut issue: Value, now: i64) {
        issue["updated"] = json!(now);
        self.put(issue);
    }

    /// `issue` kept as it is: `updated` stays.
    fn put(&mut self, issue: Value) {
        self.issues
            .insert(text(&issue["id"]).to_owned(), plain(&issue));
    }

    /// `issue` to `column`, as `place` does: a column's own fields go
    /// with it, and what the person declined.
    fn place(issue: &mut Value, column: &str) {
        let from = text(&issue["column"]).to_owned();
        if from == column {
            return;
        }
        let map = issue.as_object_mut().unwrap();
        if from == "done" {
            map.remove("closed");
            map.remove("close_reason");
        }
        if from == "blocked" {
            map.remove("blocked");
        }
        map.insert("column".into(), json!(column));
        map.remove("declined");
    }

    /// Drops each move with nothing left to ask.
    fn settle(&mut self) {
        let gone: Vec<String> = self
            .moves
            .iter()
            .filter(|(id, mv)| {
                let Some(issue) = self.issues.get(*id) else {
                    return true;
                };
                if self.shown(id) == text(&mv["to"]) {
                    return true;
                }
                let Some(on) = mv["on"].as_str() else {
                    return false;
                };
                if mv["unlink"] == json!(true) {
                    !Self::waits_on(issue, on)
                } else {
                    self.issues
                        .get(on)
                        .is_none_or(|by| by["column"] == json!("done"))
                }
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in gone {
            self.moves.remove(&id);
        }
    }

    /// `ask`, as `issues.propose` takes it: whether a move was made, or
    /// refused.
    fn propose(&mut self, now: i64, ask: Ask) -> Result<bool, ()> {
        let mut issue = self.get(ask.issue)?;
        if self.shown(ask.issue) == ask.to {
            return Ok(false);
        }
        if ask.to == "done" && !self.may_close(ask.issue) {
            return Err(());
        }
        if let Some(on) = ask.on {
            let other = self.get(on)?;
            let waits = Self::waits_on(&issue, on);
            if ask.unlink {
                if !waits {
                    return Err(());
                }
            } else if other["column"] == json!("done")
                || (!waits && !self.may_block(on, ask.issue))
            {
                return Err(());
            }
        }
        let what = ask.on.map(str::to_owned).or(ask.blocked.clone());
        let mut declined = json!({ "run": ask.run, "to": ask.to });
        if let Some(what) = &what {
            declined["what"] = json!(what);
        }
        if !ask.again && issue["declined"] == declined {
            return Ok(false);
        }
        if ask.again && !issue["declined"].is_null() {
            issue.as_object_mut().unwrap().remove("declined");
            self.put(issue);
        }
        self.seq += 1;
        let mut mv = json!({
            "id": format!("mv-{}", self.seq),
            "n": self.seq,
            "at": now,
            "issue": ask.issue,
            "run": ask.run,
            "to": ask.to,
            "title": ask.title,
            "line": ask.line,
        });
        if let Some(reason) = ask.reason {
            mv["reason"] = json!(reason);
        }
        if let Some(on) = ask.on {
            mv["on"] = json!(on);
        }
        if let Some(blocked) = ask.blocked {
            mv["blocked"] = json!(blocked);
        }
        if ask.unlink {
            mv["unlink"] = json!(true);
        }
        self.moves.insert(ask.issue.to_owned(), plain(&mv));
        Ok(true)
    }

    /// The issue the move `mv` waits for.
    fn waiting(&self, mv: &str) -> Option<String> {
        self.moves
            .iter()
            .find(|(_, kept)| kept["id"] == json!(mv))
            .map(|(id, _)| id.clone())
    }

    fn child_id(&self, parent: &str) -> String {
        let prefix = format!("{parent}.");
        let highest = self
            .issues
            .keys()
            .chain(&self.retired)
            .filter_map(|id| id.strip_prefix(&prefix)?.parse::<u64>().ok())
            .max()
            .unwrap_or(0);
        format!("{prefix}{}", highest + 1)
    }

    /// A new issue's id, which the plugin chose: never one there is or
    /// was. Of calls made at once, an order in which the id is taken is
    /// not the order they were made in: refused, for another to explain.
    fn new_id(&self, answered: Option<&str>) -> Result<String, ()> {
        let id = answered.ok_or(())?.to_owned();
        assert!(id.starts_with("is-"), "a new issue's id {id} is not one");
        if self.taken(&id) {
            return Err(());
        }
        Ok(id)
    }

    /// Whether the plugin answered the run's issue as `id`, when it
    /// answered.
    fn answered(answer: &Result<Value, String>, id: &str) -> Result<(), ()> {
        match answer {
            Ok(said) if said.as_str() != Some(id) => Err(()),
            _ => Ok(()),
        }
    }

    /// What `step` does here, given what the plugin answered: `Ok` when
    /// it may be done, `Err` when it is refused.
    pub fn apply(
        &mut self,
        step: &Step,
        answer: &Result<Value, String>,
    ) -> Result<(), ()> {
        let now = step.now;
        match &step.op {
            Op::Create {
                title,
                kind,
                priority,
                criteria,
                parent,
                blocked_by,
            } => {
                let mut links = Vec::new();
                let id = match parent {
                    Some(parent) => {
                        let epic = self.get(parent)?;
                        if epic["type"] != json!("epic") {
                            return Err(());
                        }
                        links.push(json!({ "id": parent, "kind": "parent" }));
                        self.child_id(parent)
                    }
                    None => self.new_id(
                        answer
                            .as_ref()
                            .ok()
                            .and_then(|out| out["issue"]["id"].as_str()),
                    )?,
                };
                if let Some(own) = self.of_run(&step.run) {
                    links.push(json!({ "id": own, "kind": "found_while" }));
                }
                let mut seen = Vec::new();
                for by in blocked_by {
                    if !seen.contains(by) {
                        self.get(by)?;
                        seen.push(by.clone());
                        links.push(json!({ "id": by, "kind": "blocks" }));
                    }
                }
                let issue = json!({
                    "id": id,
                    "title": title,
                    "description": "",
                    "criteria": (0..*criteria).map(|n| json!({ "text": format!("c{n}"), "done": false })).collect::<Vec<_>>(),
                    "type": kind,
                    "priority": priority,
                    "column": "ready",
                    "maker": "agent",
                    "made_in": step.run,
                    "runs": [],
                    "labels": [],
                    "comments": [],
                    "links": links,
                    "created": now,
                });
                self.save(issue, now);
            }
            Op::Priority { id, priority } => {
                let mut issue = self.get(id)?;
                issue["priority"] = json!(priority);
                self.save(issue, now);
            }
            Op::Link {
                id,
                kind,
                on,
                remove,
            } => {
                // `id blocks on` is stored on `on` as `{ id, kind: "blocks" }`;
                // `id blocked_by on` is stored on `id` as `{ id: on, kind: "blocks" }`.
                let (target_id, other_id, stored_kind) = match kind.as_str() {
                    "blocks" => (on, id, "blocks"),
                    "blocked_by" => (id, on, "blocks"),
                    other => (id, on, other),
                };
                let mut issue = self.get(target_id)?;
                let other = self.get(other_id)?;
                // A blocking link that would change the column the issue
                // shows in is not made: it is proposed.
                if stored_kind == "blocks" && issue["column"] == json!("ready")
                {
                    let open = self.open_blockers(target_id);
                    let to = if *remove {
                        (open == [other_id.clone()]).then_some("ready")
                    } else {
                        (open.is_empty()
                            && other["column"] != json!("done")
                            && !Self::waits_on(&issue, other_id)
                            && other_id != target_id)
                            .then_some("blocked")
                    };
                    if let Some(to) = to {
                        let waits = if *remove {
                            "No longer waits on"
                        } else {
                            "Waits on"
                        };
                        self.propose(
                            now,
                            Ask {
                                issue: target_id,
                                to,
                                run: &step.run,
                                title: format!(
                                    "{waits} {other_id}: {}",
                                    text(&other["title"])
                                ),
                                line: format!(
                                    "Move {target_id} to {}?",
                                    title_of(to)
                                ),
                                reason: None,
                                on: Some(other_id),
                                blocked: None,
                                unlink: *remove,
                                again: false,
                            },
                        )?;
                        return Ok(());
                    }
                }
                let mut links = Self::links(&issue);
                let link = (other_id.clone(), stored_kind.to_owned());
                let at = links.iter().position(|l| *l == link);
                if *remove {
                    links.remove(at.ok_or(())?);
                } else if at.is_none() {
                    match stored_kind {
                        "blocks" => {
                            if !self.may_block(other_id, target_id) {
                                return Err(());
                            }
                        }
                        "parent" => {
                            if other["type"] != json!("epic")
                                || links.iter().any(|(_, k)| k == "parent")
                            {
                                return Err(());
                            }
                        }
                        _ => {
                            if other_id == target_id {
                                return Err(());
                            }
                        }
                    }
                    links.push(link);
                }
                Self::set_links(&mut issue, &links);
                self.save(issue, now);
                self.settle();
            }
            Op::Started {
                run,
                issue,
                parent,
                text: asked,
            } => {
                if let Some(had) = self.of_run(run) {
                    return Self::answered(answer, &had);
                }
                let id = parent
                    .as_deref()
                    .and_then(|parent| self.of_run(parent))
                    .or_else(|| {
                        issue.clone().filter(|id| self.issues.contains_key(id))
                    });
                let Some(id) = id else {
                    // It starts on no issue: none is made, and none is
                    // answered (ADR 0075).
                    let _ = asked;
                    return match answer {
                        Ok(said) if !said.is_null() => Err(()),
                        _ => Ok(()),
                    };
                };
                Self::answered(answer, &id)?;
                let ready = self.shown(&id) == "ready";
                let mut issue = self.get(&id)?;
                issue["runs"].as_array_mut().unwrap().push(json!(run));
                if ready {
                    Self::place(&mut issue, "in_progress");
                }
                self.save(issue, now);
                self.settle();
            }
            Op::Open { id, title } => {
                // A run has one issue.
                if self.of_run(&step.run).is_some() {
                    return Err(());
                }
                let said = answer
                    .as_ref()
                    .ok()
                    .and_then(|out| out["issue"]["id"].as_str());
                match id {
                    Some(id) => {
                        let mut issue = self.get(id)?;
                        if issue["column"] == json!("done") {
                            return Err(());
                        }
                        if said.is_some_and(|said| said != id) {
                            return Err(());
                        }
                        let ready = self.shown(id) == "ready";
                        issue["runs"]
                            .as_array_mut()
                            .unwrap()
                            .push(json!(step.run));
                        if ready {
                            Self::place(&mut issue, "in_progress");
                        }
                        self.save(issue, now);
                        self.settle();
                    }
                    None => {
                        let id = self.new_id(said)?;
                        let issue = json!({
                            "id": id,
                            "title": title,
                            "description": "",
                            "criteria": [],
                            "type": "task",
                            "priority": 2,
                            "column": "in_progress",
                            "maker": "agent",
                            "made_in": step.run,
                            "runs": [step.run],
                            "labels": [],
                            "comments": [],
                            "links": [],
                            "created": now,
                        });
                        self.save(issue, now);
                    }
                }
            }
            Op::Propose { id, to, reason } => {
                let id =
                    id.clone().or_else(|| self.of_run(&step.run)).ok_or(())?;
                self.get(&id)?;
                let line = format!("Move {id} to {}?", title_of(to));
                let (title, kept, on, blocked) = match to.as_str() {
                    "in_review" if reason.is_empty() => {
                        ("Ready for review".to_owned(), None, None, None)
                    }
                    "in_review" => (reason.clone(), None, None, None),
                    _ if reason.is_empty() => return Err(()),
                    "done" => {
                        (reason.clone(), Some(reason.clone()), None, None)
                    }
                    _ => match self.issues.get(reason) {
                        Some(on) => (
                            format!(
                                "Waits on {reason}: {}",
                                text(&on["title"])
                            ),
                            None,
                            Some(reason.as_str()),
                            None,
                        ),
                        None => (
                            format!("Waits on {reason}"),
                            None,
                            None,
                            Some(reason.clone()),
                        ),
                    },
                };
                self.propose(
                    now,
                    Ask {
                        issue: &id,
                        to,
                        run: &step.run,
                        title,
                        line,
                        reason: kept,
                        on,
                        blocked,
                        unlink: false,
                        again: false,
                    },
                )?;
            }
            Op::Confirm { mv } => {
                let Some(id) = self.waiting(mv) else {
                    return Ok(());
                };
                let mv = self.moves[&id].clone();
                let mut issue = self.get(&id)?;
                let to = text(&mv["to"]);
                if to == "done" {
                    if !self.may_close(&id) {
                        return Err(());
                    }
                    Self::place(&mut issue, "done");
                    issue["closed"] = json!(now);
                    issue["close_reason"] = if mv["reason"].is_null() {
                        mv["title"].clone()
                    } else {
                        mv["reason"].clone()
                    };
                } else if let Some(on) = mv["on"].as_str() {
                    let mut links = Self::links(&issue);
                    let link = (on.to_owned(), "blocks".to_owned());
                    if mv["unlink"] == json!(true) {
                        links.retain(|l| *l != link);
                        Self::set_links(&mut issue, &links);
                    } else {
                        if !links.contains(&link) {
                            if !self.may_block(on, &id) {
                                return Err(());
                            }
                            links.push(link);
                            Self::set_links(&mut issue, &links);
                        }
                        // To wait on an issue is to be Ready, and linked.
                        Self::place(&mut issue, "ready");
                    }
                } else {
                    Self::place(&mut issue, to);
                    if to == "blocked" {
                        issue["blocked"] = if mv["blocked"].is_null() {
                            json!("something outside heiko")
                        } else {
                            mv["blocked"].clone()
                        };
                    }
                }
                self.save(issue, now);
                self.moves.remove(&id);
                self.settle();
            }
            Op::Refuse { mv } => {
                let Some(id) = self.waiting(mv) else {
                    return Ok(());
                };
                let mv = self.moves.remove(&id).unwrap();
                let mut issue = self.get(&id)?;
                let mut declined = json!({ "run": mv["run"], "to": mv["to"] });
                let what = if mv["on"].is_null() {
                    &mv["blocked"]
                } else {
                    &mv["on"]
                };
                if !what.is_null() {
                    declined["what"] = what.clone();
                }
                issue["declined"] = declined;
                self.put(issue);
            }
            Op::Landed { run, repos } => {
                let Some(id) = self.of_run(run) else {
                    return Ok(());
                };
                if self.issues[&id]["column"] == json!("done")
                    || !self.may_close(&id)
                {
                    return Ok(());
                }
                let title = match repos.as_slice() {
                    [] => "Landed".to_owned(),
                    [one] => format!("Landed in {one}"),
                    [first @ .., last] => {
                        format!("Landed in {} and {last}", first.join(", "))
                    }
                };
                self.propose(
                    now,
                    Ask {
                        issue: &id,
                        to: "done",
                        run,
                        title: title.clone(),
                        line: format!("Landed. Move {id} to Done?"),
                        reason: Some(title),
                        on: None,
                        blocked: None,
                        unlink: false,
                        again: true,
                    },
                )?;
            }
            Op::RunEnd => {
                // It ended by itself: its issue, In progress, is proposed
                // for In review. Nothing moves, and the run stays its issue's.
                let Some(id) = self.of_run(&step.run) else {
                    return Ok(());
                };
                if self.issues[&id]["column"] != json!("in_progress") {
                    return Ok(());
                }
                self.propose(
                    now,
                    Ask {
                        issue: &id,
                        to: "in_review",
                        run: &step.run,
                        title: "Ready for review".into(),
                        line: format!("Move {id} to In review?"),
                        reason: None,
                        on: None,
                        blocked: None,
                        unlink: false,
                        again: false,
                    },
                )?;
            }
            Op::Check { id, at } => {
                let mut issue = self.get(id)?;
                let criteria = issue["criteria"].as_array_mut().ok_or(())?;
                let criterion = criteria
                    .get_mut((*at as usize).wrapping_sub(1))
                    .ok_or(())?;
                criterion["done"] = json!(true);
                self.save(issue, now);
            }
            Op::Comment { id, text: said } => {
                let mut issue = self.get(id)?;
                issue["comments"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({ "at": now, "by": step.run, "text": said }));
                self.save(issue, now);
            }
            Op::Delete { id } => {
                // An issue a run works on stays: the run would have none.
                let gone = self.get(id)?;
                if gone["runs"].as_array().is_some_and(|runs| !runs.is_empty())
                {
                    return Err(());
                }
                let others: Vec<String> = self.issues.keys().cloned().collect();
                for other in others {
                    let issue = self.issues[&other].clone();
                    let links = Self::links(&issue);
                    let left: Vec<_> = links
                        .iter()
                        .filter(|(on, _)| on != id)
                        .cloned()
                        .collect();
                    if left.len() != links.len() {
                        let mut issue = issue;
                        Self::set_links(&mut issue, &left);
                        self.save(issue, now);
                    }
                }
                self.issues.remove(id);
                self.moves.remove(id);
                self.retired.insert(id.clone());
                self.settle();
            }
        }
        Ok(())
    }
}

/// A step to try, drawn from what there is.
pub fn draw_step(tc: &TestCase, model: &Store, now: &mut i64) -> Step {
    // The clock, moved forward and, now and then, back.
    *now += tc.draw(gs::integers::<i64>().min_value(-30).max_value(120));
    let run = tc.draw(gs::sampled_from(RUNS.to_vec())).to_owned();
    let mut ids: Vec<String> = model.issues.keys().cloned().collect();
    // Now and then an id there is no issue for.
    ids.push("is-none".into());
    let id = || tc.draw(gs::sampled_from(ids.clone()));
    let started = || tc.draw(gs::sampled_from(STARTED.to_vec())).to_owned();
    // A move that waits, or now and then one that does not.
    let mut moves: Vec<String> = model
        .moves
        .values()
        .map(|mv| text(&mv["id"]).to_owned())
        .collect();
    moves.push("mv-0".into());
    let mv = || tc.draw(gs::sampled_from(moves.clone()));
    let op = match tc.draw(gs::integers::<u8>().max_value(19)) {
        0..=2 => {
            let epics: Vec<String> = model
                .issues
                .iter()
                .filter(|(_, issue)| issue["type"] == json!("epic"))
                .map(|(id, _)| id.clone())
                .collect();
            let parent = (!epics.is_empty() && tc.draw(gs::booleans()))
                .then(|| tc.draw(gs::sampled_from(epics)));
            // Born waiting, now and then, on what there is or is not.
            let blocked_by = if tc.draw(gs::integers::<u8>().max_value(3)) == 0
            {
                (0..tc.draw(gs::integers::<u8>().min_value(1).max_value(2)))
                    .map(|_| id())
                    .collect()
            } else {
                Vec::new()
            };
            Op::Create {
                title: format!("issue {}", tc.draw(gs::integers::<u16>())),
                kind: tc
                    .draw(gs::sampled_from(vec!["task", "bug", "epic"]))
                    .to_owned(),
                priority: tc.draw(gs::integers().min_value(0).max_value(4)),
                criteria: tc.draw(gs::integers().max_value(2)),
                parent,
                blocked_by,
            }
        }
        3 => Op::Priority {
            id: id(),
            priority: tc.draw(gs::integers().min_value(0).max_value(4)),
        },
        6 => Op::Open {
            id: tc.draw(gs::booleans()).then(&id),
            title: format!("opened {}", tc.draw(gs::integers::<u16>())),
        },
        4..=5 => Op::Link {
            id: id(),
            kind: tc
                .draw(gs::sampled_from(vec![
                    "blocks",
                    "blocked_by",
                    "parent",
                    "found_while",
                    "related",
                ]))
                .to_owned(),
            on: id(),
            remove: tc.draw(gs::booleans()),
        },
        7..=9 => {
            let named = tc.draw(gs::booleans()).then(&id);
            let parent = (tc.draw(gs::integers::<u8>().max_value(3)) == 0)
                .then(&started);
            Op::Started {
                run: started(),
                issue: named,
                parent,
                text: format!("asked {}", tc.draw(gs::integers::<u16>())),
            }
        }
        10..=12 => {
            let to = tc
                .draw(gs::sampled_from(vec!["in_review", "done", "blocked"]))
                .to_owned();
            // What a blocked one waits on: an issue, or something else;
            // now and then no reason at all.
            let reason = match tc.draw(gs::integers::<u8>().max_value(5)) {
                0 => String::new(),
                1 | 2 if to == "blocked" => id(),
                _ => "the reason".to_owned(),
            };
            Op::Propose {
                id: tc.draw(gs::booleans()).then(&id),
                to,
                reason,
            }
        }
        13 | 14 => Op::Confirm { mv: mv() },
        15 => Op::Refuse { mv: mv() },
        16 => Op::Landed {
            run: started(),
            repos: tc.draw(gs::sampled_from(vec![
                vec![],
                vec!["a".to_owned()],
                vec!["a".to_owned(), "b".to_owned()],
                vec!["a".to_owned(), "b".to_owned(), "c".to_owned()],
            ])),
        },
        17 => Op::RunEnd,
        18 => {
            if tc.draw(gs::booleans()) {
                Op::Check {
                    id: id(),
                    at: tc.draw(gs::integers().min_value(0).max_value(2)),
                }
            } else {
                Op::Comment {
                    id: id(),
                    text: format!("said {}", tc.draw(gs::integers::<u8>())),
                }
            }
        }
        _ => Op::Delete { id: id() },
    };
    Step { run, now: *now, op }
}

/// Every order of `steps`, by their positions.
fn orders(n: usize) -> Vec<Vec<usize>> {
    if n == 0 {
        return vec![Vec::new()];
    }
    let mut out = Vec::new();
    for first in 0..n {
        for rest in orders(n - 1) {
            let mut order = vec![first];
            order.extend(
                rest.into_iter()
                    .map(|at| if at >= first { at + 1 } else { at }),
            );
            out.push(order);
        }
    }
    out
}

/// The model after `steps` in some order that explains every answer and
/// leaves what `store` keeps; panics if none does.
pub fn explain(
    model: &Store,
    steps: &[Step],
    answers: &[Result<Value, String>],
    store: &super::Kept,
) -> Store {
    for order in orders(steps.len()) {
        let mut tried = model.clone();
        let fits = order.iter().all(|&at| {
            let ok = tried.clone().apply(&steps[at], &answers[at]).is_ok();
            let fits = ok == answers[at].is_ok();
            if ok {
                tried.apply(&steps[at], &answers[at]).unwrap();
            }
            fits
        });
        let retired: Vec<String> = tried.retired.iter().cloned().collect();
        if fits
            && tried.issues == store.issues
            && retired == store.retired
            && tried.moves == store.moves
        {
            return tried;
        }
    }
    panic!(
        "no order of {steps:#?} explains {answers:#?}\n\
         the store keeps {:#?}\nand the moves {:#?}\nthe model had {model:#?}",
        store.issues, store.moves
    );
}
