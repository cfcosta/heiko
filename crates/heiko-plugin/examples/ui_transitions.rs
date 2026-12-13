//! Enumerate single clicks from the demo fixtures through the same headless
//! driver as Luau. Emit a JSON report with per-fixture edges.
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicUsize, Ordering},
};

use heiko_demo::screen_harness::screen_runner;
use heiko_luau_plugins_host::runtime::ScreenSession;
use serde_json::{Value, json};

#[path = "ui_transitions/actions.rs"]
mod actions;
#[path = "ui_transitions/agents.rs"]
mod agents;
#[path = "ui_transitions/platform.rs"]
mod platform;
#[path = "ui_transitions/plugins.rs"]
mod plugins;
#[path = "ui_transitions/repositories.rs"]
mod repositories;
#[path = "ui_transitions/setup.rs"]
mod setup;
#[path = "ui_transitions/workspace.rs"]
mod workspace;

type App = dyn ScreenSession;

fn open(app: &mut App, screen: &str, mode: &str) -> Result<(), String> {
    app.call(json!({"op":"reset"}))?;
    if mode == "phone" {
        app.call(json!({"op":"resize","width":390,"height":844}))?;
    }
    app.call(json!({"op":"open","screen":screen}))?;
    app.call(json!({"op":"take_events"}))?;
    platform::Requests::drain(app)?;
    Ok(())
}

fn controls(elements: &Value) -> Result<BTreeMap<String, usize>, String> {
    let mut found = BTreeMap::new();
    for el in elements.as_array().ok_or("missing elements")? {
        if matches!(
            el["kind"].as_str(),
            Some(
                "button"
                    | "tab"
                    | "link"
                    | "segment"
                    | "checkbox"
                    | "switch"
                    | "radio"
            )
        ) {
            let id = el["id"].as_str().ok_or("missing id")?.to_owned();
            *found.entry(id).or_default() += 1;
        }
    }
    Ok(found)
}

// A contract is deliberately narrower than a snapshot. A stable selector
// predicts a destination, a visible overlay, or a single workspace command.
fn contract(
    id: &str,
    from: &str,
    to: &str,
    commands: &[&str],
    after: &Value,
) -> Result<Option<&'static str>, String> {
    let destination = |expected: &str| {
        if to == expected {
            Ok(Some("route"))
        } else {
            Err(format!("expected {expected}, got {to}"))
        }
    };
    for prefix in [
        "nav-run-",
        "active-run-",
        "history-run-",
        "recent-run-",
        "runs-row-",
        "ws-open-run-",
        "issue-run-",
    ] {
        if let Some(run) = id.strip_prefix(prefix) {
            return destination(&format!("Run(RunId({run:?}))"));
        }
    }
    if let Some(issue) = id
        .strip_prefix("issue-is-")
        .or_else(|| id.strip_prefix("issue-dep-is-"))
    {
        return destination(&format!("Issue {{ issue: \"is-{issue}\" }}"));
    }
    let route = match id {
        "btn-back" | "nav-inbox" | "tab-inbox" | "inbox-tab-waiting"
        | "pair-done-btn" | "setup-ready-skip" => {
            "Inbox { done: false, item: None }"
        }
        "inbox-tab-done" => "Inbox { done: true, item: None }",
        "nav-issues" | "tab-issues" | "issues-view-board" => {
            "Issues { view: Board, column: None, filters: {} }"
        }
        "issues-view-list" => {
            "Issues { view: List, column: None, filters: {} }"
        }
        "nav-new-run" | "inbox-new-run" | "phone-new-run-btn" => "NewRun",
        "nav-active" | "more-active" => "Active",
        "nav-history" | "more-history" => "History",
        "nav-models" | "more-models" => "Models",
        "nav-plugins" | "more-plugins" => "Plugins",
        "nav-repositories" | "more-repos" => "Repositories",
        "nav-workspace" | "more-workspace" => "Workspace",
        "tab-runs" => "Runs",
        "pair-address-btn" => "Pair(Address)",
        "pair-back-btn" => "Pair(Welcome)",
        control if control.starts_with("pair-unpair-btn:") => "Pair(Welcome)",
        "pair-scan-btn" => "Pair(Scan)",
        "setup-skip" if from.contains("heiko-github/sign-in") => "Setup(Repos)",
        "setup-skip" if from.contains("step: \"import\"") => {
            r#"Setup(Plugin { plugin: "heiko-luau-plugins", step: "heiko-memory/memories" })"#
        }
        "btn-add-project" => "Setup(Repos)",
        "get-started" => {
            r#"Setup(Plugin { plugin: "heiko-chatgpt", step: "sign-in" })"#
        }
        "setup-provider-heiko-openrouter" => {
            r#"Setup(Plugin { plugin: "heiko-openrouter", step: "sign-in" })"#
        }
        "nav-pairing" => {
            r#"Plugin { plugin: "heiko-phones", page: "phones", params: {} }"#
        }
        "plan-back-run-btn" | "pr-back-run-btn" => {
            r#"Run(RunId("retry-after"))"#
        }
        _ => "",
    };
    if !route.is_empty() {
        return destination(route);
    }
    let overlay = match id {
        "btn-search" => "search-palette",
        "phone-drawer-btn" | "tab-more" => "phone-drawer-panel",
        "composer-mention-btn" => "mention-popover",
        "composer-slash-btn" => "slash-popover",
        "composer-effort-picker" => "effort-picker-popover",
        "composer-issue-picker" => "issue-picker-popover",
        "composer-model-picker" => "model-picker-popover",
        _ => "",
    };
    if !overlay.is_empty() {
        if from != to
            || !after
                .as_array()
                .is_some_and(|els| els.iter().any(|el| el["id"] == overlay))
        {
            return Err(format!("expected {overlay} over {from}, got {to}"));
        }
        return Ok(Some("overlay"));
    }
    let command = match id {
        "ship-write" => "PreparePullRequest",
        "ship-open" => "CreatePullRequest",
        "ship-merge" => "MergePullRequest",
        "plan-approve-btn" => "Say",
        "compare-drop-fork" => "DropChild",
        "compare-keep-main" | "compare-keep-fork" => "KeepBranch",
        "models-refresh" => "RefreshModels",
        "run-stop-btn" => "Cancel",
        "btn-fork" => "Fork",
        "ws-btn-open-editor" => "OpenProjectInEditor",
        "ws-btn-move-to-run" => "MoveWorkspaceToRun",
        "ws-btn-update-main" => "UpdateProjectFromMain",
        "ws-btn-start-new-run" => "StartRunFromWorkspace",
        _ if id.starts_with("model-gpt-") => "SetDefaultModel",
        _ if id.starts_with("active-stop-") => "Cancel",
        _ if id.starts_with("fork-turn-") => "Fork",
        _ => return Ok(None),
    };
    if commands != [command] {
        return Err(format!("expected one {command}, got {commands:?}"));
    }
    Ok(Some("command"))
}

fn label<'a>(elements: &'a Value, id: &str) -> Option<&'a str> {
    elements.as_array()?.iter().find(|el| el["id"] == id)?["text"].as_str()
}

// The active project is rendered first in the switcher, before the other
// projects. Resolve its identity independently of the clicked selector.
fn active_project(elements: &Value) -> Option<&str> {
    elements.as_array()?.iter().find_map(|el| {
        if el["kind"] != "button" {
            return None;
        }
        el["id"].as_str()?.strip_prefix("project-")
    })
}

struct Transition<'a> {
    screen: &'a str,
    mode: &'a str,
    from: &'a Value,
    to: &'a Value,
    before: &'a Value,
    after: &'a Value,
    events: &'a Value,
}

impl Transition<'_> {
    fn check(
        &self,
        id: &str,
        commands: &[&str],
    ) -> Result<Option<&'static str>, String> {
        let from = self.from.as_str().ok_or("missing route")?;
        let to = self.to.as_str().ok_or("missing destination")?;
        let local = from == to && commands.is_empty();
        let expect = |ok: bool, kind: &'static str, message: &str| {
            if ok {
                Ok(Some(kind))
            } else {
                Err(message.to_owned())
            }
        };
        if id.starts_with("heiko-agents-page-") {
            return self.agent_action(id, commands);
        }
        if self.screen == "plugins-yours"
            && label(self.before, id) == Some("Write a plugin")
        {
            return expect(
                to == "NewRun"
                    && label(self.after, "composer-input") == Some("/plugin ")
                    && commands.iter().all(|command| *command == "Ui"),
                "command",
                "Write a plugin must open the prefilled composer without submitting",
            );
        }
        if id.starts_with("setup-repo-") {
            return match (selection(self.before), selection(self.after)) {
                (Some(a), Some(b))
                    if a.abs_diff(b) == 1
                        && from == to
                        && commands.is_empty() =>
                {
                    Ok(Some("selection"))
                }
                _ => Err("expected a single local selection change".into()),
            };
        }
        if self.screen == "mcp-add" {
            let label = label(self.before, id);
            let elements = self.after.as_array().ok_or("missing elements")?;
            let dialog = elements
                .iter()
                .any(|el| el["kind"] == "dialog" && el["text"] == "Add server");
            let invalid = elements.iter().any(|el| {
                el["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("The entry is not JSON"))
            });
            return match label {
                Some("Cancel")
                    if !dialog && from == to && commands.is_empty() =>
                {
                    Ok(Some("overlay"))
                }
                Some("Save")
                    if dialog
                        && invalid
                        && from == to
                        && commands.is_empty() =>
                {
                    Ok(Some("overlay"))
                }
                Some("Cancel" | "Save") => {
                    Err("incorrect MCP editor dismissal or validation".into())
                }
                _ => Ok(None),
            };
        }
        if matches!(self.screen, "repository-open" | "repositories")
            && let Some(kind) = self.repository_row(id, commands)?
        {
            return Ok(Some(kind));
        }
        if let Some(kind) = self.setup_action(id, commands)? {
            return Ok(Some(kind));
        }
        if let Some(project) = id.strip_prefix("project-") {
            // Leaving a live pairing flow must also stop the pending attempt.
            let commands = if matches!(from, "Pair(Scan)" | "Pair(Address)") {
                let (last, rest) = commands
                    .split_last()
                    .ok_or("missing pairing cancellation")?;
                if *last != "Pair"
                    || self.events[rest.len()]["Pair"] != "Cancel"
                {
                    return Err("missing pairing cancellation".into());
                }
                rest
            } else {
                commands
            };
            let opened = commands == ["OpenProjects"]
                && self.events[0]["OpenProjects"]
                    .as_array()
                    .is_some_and(|ids| ids.iter().any(|v| v == project));
            return expect(
                active_project(self.after) == Some(project)
                    && (to == from
                        || to == "Inbox { done: false, item: None }")
                    && (commands.is_empty() || opened),
                "selection",
                "wrong active project, route or open project set",
            );
        }
        if id.starts_with("run-tree-toggle-") {
            let text = label(self.before, id).ok_or("missing branch label")?;
            let name = text
                .strip_prefix("Collapse runs under ")
                .ok_or("expected expanded branch")?;
            let expected = format!("Expand runs under {name}");
            let runs = |els: &Value| {
                els.as_array()
                    .unwrap()
                    .iter()
                    .filter(|el| {
                        el["id"]
                            .as_str()
                            .is_some_and(|s| s.starts_with("nav-run-"))
                    })
                    .count()
            };
            return expect(
                local
                    && label(self.after, id) == Some(expected.as_str())
                    && runs(self.after) < runs(self.before),
                "selection",
                "expected only branch collapse",
            );
        }
        if let Some(run) = id.strip_prefix("inbox-item-inbox-") {
            let expected = if self.mode == "phone" {
                format!("Run(RunId({run:?}))")
            } else {
                format!("Inbox {{ done: false, item: Some(\"inbox-{run}\") }}")
            };
            return expect(
                to == expected,
                "route",
                "wrong inbox preview or run",
            );
        }
        if let Some((entry, page)) = match id {
            "nav-plugin-heiko-luau-plugins-1" => {
                Some(("heiko-suggestions", "suggested"))
            }
            "nav-plugin-heiko-luau-plugins-2" => {
                Some(("heiko-constitution", "rules"))
            }
            _ => None,
        } {
            let project =
                active_project(self.before).ok_or("missing active project")?;
            let expected = format!(
                r#"Plugin {{ plugin: "heiko-luau-plugins", page: "luau-plugins", params: {{"entry": "{entry}", "page": "{page}", "project": "{project}"}} }}"#
            );
            return expect(
                to == expected,
                "route",
                "wrong plugin page or project",
            );
        }
        match id {
            "composer-submit"
                if label(self.before, "composer-input") == Some("") =>
            {
                expect(
                    local && label(self.after, "composer-input") == Some(""),
                    "command",
                    "empty submission must stay idle",
                )
            }
            "btn-inspector" if self.mode == "phone" => expect(
                local && label(self.after, "inspector-drawer").is_some(),
                "overlay",
                "missing inspector drawer",
            ),
            "btn-inspector" => expect(
                local
                    && label(self.before, "shell-inspector").is_some()
                    && label(self.after, "shell-inspector").is_none(),
                "overlay",
                "inspector did not close",
            ),
            "inspector-events-toggle" => expect(
                local
                    && label(self.before, "inspector-events-list").is_none()
                    && label(self.after, "inspector-events-list").is_some(),
                "overlay",
                "events did not expand",
            ),
            "issue-start-run" => {
                let issue = self.events[0]["NewRun"]["issue"]
                    .as_str()
                    .ok_or("missing launch issue")?;
                expect(
                    commands == ["NewRun"]
                        && from == format!("Issue {{ issue: {issue:?} }}")
                        && from == to,
                    "command",
                    "wrong issue launch",
                )
            }
            _ if id.starts_with("ws-toggle-run-")
                || id.starts_with("ws-conflict-exclude-") =>
            {
                expect(
                    commands == ["SetRunWorkspaceExcluded"]
                        && self.events[0]["SetRunWorkspaceExcluded"]["run"]
                            == id
                                .trim_start_matches("ws-toggle-run-")
                                .trim_start_matches("ws-conflict-exclude-"),
                    "command",
                    "wrong workspace run",
                )
            }
            _ => match self.action(id, commands)? {
                None => contract(id, from, to, commands, self.after),
                checked => Ok(checked),
            },
        }
    }
}

fn selection(elements: &Value) -> Option<u32> {
    elements.as_array()?.iter().find_map(|el| {
        let (n, total) = el["text"].as_str()?.split_once(" of ")?;
        total.parse::<u32>().ok()?;
        n.parse().ok()
    })
}

fn explore(app: &mut App, screen: &str, mode: &str) -> Result<Value, String> {
    open(app, screen, mode)?;
    let from = app.call(json!({"op":"route"}))?;
    let before = app.call(json!({"op":"elements"}))?;
    let controls = controls(&before)?;
    let mut excluded = BTreeMap::new();
    let mut actions = BTreeSet::new();
    for (id, count) in controls {
        if count != 1 {
            excluded.insert(id, "ambiguous");
        } else if let Err(e) =
            app.call(json!({"op":"assert_hittable","selector":id}))
        {
            if e.contains("has its click center outside") {
                excluded.insert(id, "offscreen");
            } else if e.contains("does not receive a click") {
                excluded.insert(id, "occluded");
            } else {
                return Err(e);
            }
        } else {
            actions.insert(id);
        }
    }
    let mut edges = BTreeMap::new();
    for id in actions {
        open(app, screen, mode)?;
        if app.call(json!({"op":"route"}))? != from {
            return Err(format!("unstable source route for {id}"));
        }
        app.call(json!({"op":"assert_hittable","selector":id}))?;
        app.call(json!({"op":"click","selector":id}))?;
        let to = app.call(json!({"op":"route"}))?;
        let observed = app.call(json!({"op":"take_events"}))?;
        let mut writes = Vec::new();
        let mut read_keys = BTreeSet::new();
        let mut reads = Vec::new();
        for event in observed.as_array().ok_or("missing events")? {
            let Some(fetch) = event.get("PluginFetch") else {
                writes.push(event.clone());
                continue;
            };
            let key = fetch["key"]
                .as_str()
                .filter(|key| !key.is_empty())
                .ok_or_else(|| format!("{id} emitted a fetch without a key"))?;
            let action = &fetch["action"];
            let valid_action = match action["act"].as_str() {
                Some("settings_view") => {
                    action["fields"].is_string()
                        && action["settings"].is_object()
                }
                Some("page") => {
                    action["page"].is_string() && action["params"].is_object()
                }
                Some("setup") => action["picked"].is_array(),
                _ => false,
            };
            if fetch["plugin"] != "heiko-luau-plugins"
                || !action["plugin"]
                    .as_str()
                    .is_some_and(|plugin| !plugin.is_empty())
                || !valid_action
                || !read_keys.insert(key)
            {
                return Err(format!(
                    "{id} emitted an invalid or duplicate plugin read"
                ));
            }
            reads.push(
                json!({"act": action["act"], "plugin": action["plugin"]}),
            );
        }
        let events = Value::Array(writes);
        let commands = events
            .as_array()
            .ok_or("missing events")?
            .iter()
            .map(|event| {
                event
                    .as_str()
                    .or_else(|| {
                        let tagged = event.as_object()?;
                        (tagged.len() == 1)
                            .then(|| tagged.keys().next().map(String::as_str))
                            .flatten()
                    })
                    .ok_or_else(|| format!("invalid event projection for {id}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let after = app.call(json!({"op":"elements"}))?;
        let requests = platform::Requests::drain(app)?;
        let transition = Transition {
            screen,
            mode,
            from: &from,
            to: &to,
            before: &before,
            after: &after,
            events: &events,
        };
        let checked = match requests.check(&transition, &id, &commands) {
            Ok(None) if id == "add-local-folder" => {
                transition.folder_dialog(app, &commands)
            }
            Ok(None) if workspace::applies(&id) => {
                let selected = app.call(json!({"op":"workspace_selection"}))?;
                transition.workspace_action(&id, &commands, &selected)
            }
            Ok(None) => transition.check(&id, &commands),
            result => result,
        };
        let changed = after != before;
        let layout = app.call(json!({"op":"assert_layout_clean"})).err();
        let (kind, error) = match checked {
            Ok(kind) => (kind, None),
            Err(err) => (None, Some(err)),
        };
        edges.insert(
            id,
            json!({
                "to":to, "events":commands, "reads":reads, "changed":changed,
                "layout":layout, "contract":kind, "error":error,
                "desktop_actions":requests.kinds(), "copies":requests.clipboard.len(),
            }),
        );
    }
    Ok(
        json!({"screen":screen,"mode":mode,"from":from,"excluded":excluded,"edges":edges}),
    )
}

fn main() -> Result<(), String> {
    let jobs: Vec<_> = heiko_demo::SCREENS
        .iter()
        .flat_map(|(name, _)| ["desktop", "phone"].map(|mode| (*name, mode)))
        .collect();
    let rows = std::sync::Mutex::new(BTreeMap::new());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..6)
            .map(|_| {
                scope.spawn(|| -> Result<(), String> {
                    let mut app = screen_runner().start()?;
                    while let Some(&(screen, mode)) =
                        jobs.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let row = explore(&mut *app, screen, mode)
                            .map_err(|err| format!("{mode}/{screen}: {err}"))?;
                        rows.lock().unwrap().insert((screen, mode), row);
                    }
                    Ok(())
                })
            })
            .collect();
        for w in workers {
            w.join().map_err(|_| "screen worker panicked")??;
        }
        Ok::<_, String>(())
    })?;
    let rows = rows.into_inner().unwrap();
    if rows.len() != jobs.len() || rows.is_empty() {
        return Err("incomplete fixture inventory".into());
    }
    let mut counts = BTreeMap::<&str, usize>::new();
    let mut pairs = BTreeSet::new();
    for ((screen, mode), row) in &rows {
        let edges = row["edges"].as_object().ok_or("missing edges")?;
        if edges.is_empty() {
            return Err(format!("no actions for {screen}/{mode}"));
        }
        for reason in row["excluded"].as_object().unwrap().values() {
            *counts.entry(reason.as_str().unwrap()).or_default() += 1;
        }
        for (id, edge) in edges {
            *counts.entry("clicked").or_default() += 1;
            if edge["to"] != row["from"] {
                *counts.entry("navigated").or_default() += 1;
                let family = |v: &Value| {
                    v.as_str()
                        .unwrap()
                        .split([' ', '('])
                        .next()
                        .unwrap()
                        .to_owned()
                };
                pairs.insert((family(&row["from"]), family(&edge["to"])));
            }
            if !edge["error"].is_null() || !edge["layout"].is_null() {
                eprintln!("{mode}/{screen}/{id} {edge}");
                *counts.entry("failed").or_default() += 1;
            } else {
                *counts
                    .entry(edge["contract"].as_str().unwrap_or("unmodeled"))
                    .or_default() += 1;
            }
        }
    }
    eprintln!(
        "{} starts, {} route family pairs, {counts:?}",
        rows.len(),
        pairs.len()
    );
    let report = json!({"counts":counts,"navigation_pairs":pairs,"starts":rows.values().collect::<Vec<_>>()});
    serde_json::to_writer(std::io::stdout(), &report)
        .map_err(|e| e.to_string())?;
    if counts.contains_key("failed") {
        return Err("transition failures".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_project_drift_and_misdirected_commands() {
        let page = json!("Workspace");
        let projects = json!([{"kind":"button","id":"project-a"},{"kind":"button","id":"project-b"}]);
        let events = json!([{"SetRunWorkspaceExcluded":{"run":"a"}}]);
        let edge = Transition {
            screen: "workspace",
            mode: "desktop",
            from: &page,
            to: &page,
            before: &projects,
            after: &projects,
            events: &events,
        };
        assert!(edge.check("project-b", &[]).is_err());
        assert!(
            edge.check("ws-toggle-run-b", &["SetRunWorkspaceExcluded"])
                .is_err()
        );
        assert_eq!(
            edge.check("ws-toggle-run-a", &["SetRunWorkspaceExcluded"]),
            Ok(Some("command"))
        );
        let issue = json!(r#"Issue { issue: "is-a" }"#);
        let wrong = json!([{"NewRun":{"issue":"is-b"}}]);
        let launch = Transition {
            from: &issue,
            to: &issue,
            events: &wrong,
            ..edge
        };
        assert!(launch.check("issue-start-run", &["NewRun"]).is_err());
    }

    #[test]
    fn reject_wrong_target_missing_overlay_and_duplicate_write() {
        let empty = json!([]);
        assert!(
            contract(
                "nav-run-backoff",
                "Active",
                r#"Run(RunId("retry-after"))"#,
                &[],
                &empty
            )
            .is_err()
        );
        assert!(
            contract("btn-search", "Models", "Models", &[], &empty).is_err()
        );
        assert!(
            contract(
                "ship-merge",
                "PR",
                "PR",
                &["MergePullRequest"; 2],
                &empty
            )
            .is_err()
        );
        assert_eq!(contract("unknown", "A", "B", &[], &empty), Ok(None));
    }
}
