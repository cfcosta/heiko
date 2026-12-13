//! Enumerate single clicks from the demo fixtures through the same headless
//! driver as Luau, separately for every selected application root. Emit a JSON
//! report with per-root and per-start transition coverage, distinct semantic
//! actions, contract strength, and missing semantic edges.
//!
//! This sweep measures isolated one-click transitions only; multi-step
//! workflow coverage is maintained separately in `tests/ui/*_workflow.luau`.
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    screen_runner_with,
};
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

const VIEWPORTS: [&str; 2] = ["desktop", "phone"];

#[derive(Clone, Debug, PartialEq, Eq)]
enum RootSelection {
    Native,
    Packaged,
    Archive {
        path: PathBuf,
        contribution: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ExpectedRoot {
    label: String,
    kind: &'static str,
    package: Option<String>,
    contribution: Option<String>,
    digest: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ObservedRoot {
    kind: String,
    package: Option<String>,
    contribution: Option<String>,
    digest: Option<String>,
    body_adapter: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum ContractStrength {
    PayloadOrState,
    EventKindOnly,
    Unmodeled,
    Failed,
}

impl ContractStrength {
    fn as_str(self) -> &'static str {
        match self {
            Self::PayloadOrState => "payload_or_state",
            Self::EventKindOnly => "event_kind_only",
            Self::Unmodeled => "unmodeled",
            Self::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ContractCheck {
    kind: &'static str,
    strength: ContractStrength,
}

impl RootSelection {
    fn parse(spec: &str, contribution: Option<&str>) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("root specification cannot be empty".into());
        }
        match trimmed {
            "native" => Ok(Self::Native),
            "packaged" => Ok(Self::Packaged),
            path => Ok(Self::Archive {
                path: PathBuf::from(path),
                contribution: contribution.map(str::to_owned),
            }),
        }
    }

    fn parse_args<I>(args: I) -> Result<Vec<Self>, String>
    where
        I: IntoIterator<Item = String>,
    {
        let mut raw_specs = Vec::new();
        let mut contribution: Option<String> = None;
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "--root" | "--roots" => {
                    let value = iter.next().ok_or_else(|| {
                        format!("{arg} requires a root value")
                    })?;
                    for token in value.split(',') {
                        let token = token.trim();
                        if !token.is_empty() {
                            raw_specs.push(token.to_owned());
                        }
                    }
                }
                "--contribution" => {
                    contribution = Some(iter.next().ok_or_else(|| {
                        "--contribution requires a contribution id".to_owned()
                    })?);
                }
                "--help" | "-h" => {
                    return Err(
                        "usage: ui_transitions [--root <native|packaged|file.bundle>] [--roots <r1,r2,...>] [--contribution <id>]"
                            .into(),
                    );
                }
                other => {
                    return Err(format!("unknown argument {other:?}"));
                }
            }
        }
        if raw_specs.is_empty() {
            return Ok(vec![Self::Native]);
        }
        raw_specs
            .iter()
            .map(|spec| {
                let contrib = match spec.as_str() {
                    "native" | "packaged" => None,
                    _ => contribution.as_deref(),
                };
                Self::parse(spec, contrib)
            })
            .collect()
    }

    fn label(&self) -> String {
        match self {
            Self::Native => "native".to_owned(),
            Self::Packaged => "packaged".to_owned(),
            Self::Archive { path, .. } => path.display().to_string(),
        }
    }

    fn resolve(&self) -> Result<(ScreenProfile, ExpectedRoot), String> {
        use heiko_ui_client::ContributionId;
        use heiko_ui_rune::shell::packaged_root;

        match self {
            Self::Native => Ok((
                ScreenProfile {
                    root: ScreenRoot::Native,
                    platform: ScreenPlatform::Desktop,
                },
                ExpectedRoot {
                    label: self.label(),
                    kind: "native",
                    package: None,
                    contribution: None,
                    digest: None,
                },
            )),
            Self::Packaged => {
                let verified = load_packaged_root()?;
                let package = verified.metadata().package.as_str().to_owned();
                let digest = verified.digest().to_owned();
                Ok((
                    ScreenProfile {
                        root: ScreenRoot::Packaged(verified),
                        platform: ScreenPlatform::Desktop,
                    },
                    ExpectedRoot {
                        label: self.label(),
                        kind: "luau",
                        package: Some(package),
                        contribution: None,
                        digest: Some(digest),
                    },
                ))
            }
            Self::Archive { path, contribution } => {
                let verified =
                    packaged_root::read_archive(path).map_err(|error| {
                        format!(
                            "could not verify screen bundle {}: {error}",
                            path.display()
                        )
                    })?;
                let package = verified.metadata().package.as_str().to_owned();
                let digest = verified.digest().to_owned();
                let contrib_id =
                    contribution.as_deref().unwrap_or("window").to_owned();
                Ok((
                    ScreenProfile {
                        root: ScreenRoot::Archive {
                            verified,
                            contribution: ContributionId::new(
                                contrib_id.clone(),
                            ),
                        },
                        platform: ScreenPlatform::Desktop,
                    },
                    ExpectedRoot {
                        label: self.label(),
                        kind: "luau",
                        package: Some(package),
                        contribution: Some(contrib_id),
                        digest: Some(digest),
                    },
                ))
            }
        }
    }
}

fn load_packaged_root() -> Result<heiko_ui_client::bundle::Verified, String> {
    use heiko_luau_plugins_host::{
        client_bundle::{pack_from_directory, standalone_contracts},
        runtime::{Files, PLUGIN},
    };
    use heiko_ui_client::bundle::Verified;
    use heiko_ui_rune::shell::packaged_root;

    if std::env::var_os(packaged_root::BUNDLE_ENV).is_some() {
        return packaged_root::read();
    }
    let folder =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../client/default");
    let files = Files::read(&folder, PLUGIN)?;
    let contracts = standalone_contracts(&files)?;
    let bundle = pack_from_directory(&folder, &files, &contracts, &[])?;
    Verified::verify(&bundle.bytes, &bundle.digest)
}

impl ObservedRoot {
    fn from_value(value: &Value) -> Self {
        Self {
            kind: value["kind"].as_str().unwrap_or("unknown").to_owned(),
            package: value["owner"]["package"].as_str().map(str::to_owned),
            contribution: value["owner"]["contribution"]
                .as_str()
                .map(str::to_owned),
            digest: value["digest"].as_str().map(str::to_owned),
            body_adapter: value["body_adapter"].as_bool(),
        }
    }
}

impl ExpectedRoot {
    fn verify(&self, observed: &ObservedRoot) -> Result<(), String> {
        if observed.kind != self.kind {
            return Err(format!(
                "root {} expected kind {}, got {}",
                self.label, self.kind, observed.kind
            ));
        }
        if observed.package != self.package {
            return Err(format!(
                "root {} expected package {:?}, got {:?}",
                self.label, self.package, observed.package
            ));
        }
        if let Some(expected_contrib) = &self.contribution
            && observed.contribution.as_deref()
                != Some(expected_contrib.as_str())
        {
            return Err(format!(
                "root {} expected contribution {expected_contrib:?}, got {:?}",
                self.label, observed.contribution
            ));
        }
        if let Some(expected_digest) = &self.digest
            && observed.digest.as_deref() != Some(expected_digest.as_str())
        {
            return Err(format!(
                "root {} expected digest {expected_digest}, got {:?}",
                self.label, observed.digest
            ));
        }
        Ok(())
    }
}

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

fn is_ephemeral_client_id(id: &str) -> bool {
    id.strip_prefix("client-").is_some_and(|hex| {
        hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

fn is_ephemeral_selector(id: &str) -> bool {
    is_ephemeral_client_id(id) || id.contains("MountId(")
}

fn normalize_mount_id(id: &str) -> String {
    let Some(start) = id.find("MountId(") else {
        return id.to_owned();
    };
    let rest = &id[start + "MountId(".len()..];
    let Some(end) = rest.find(')') else {
        return id.to_owned();
    };
    format!("{}MountId(*){}", &id[..start], &rest[end + 1..])
}

fn is_interactive_kind(kind: Option<&str>) -> bool {
    matches!(
        kind,
        Some(
            "button"
                | "tab"
                | "link"
                | "segment"
                | "checkbox"
                | "switch"
                | "radio"
        )
    )
}

#[derive(Clone, Debug)]
struct ControlFingerprint {
    kind: String,
    text: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    ordinal: usize,
}

fn control_fingerprints(
    elements: &Value,
) -> Result<BTreeMap<String, ControlFingerprint>, String> {
    let mut map = BTreeMap::new();
    let mut ordinal = 0usize;
    for el in elements.as_array().ok_or("missing elements")? {
        if is_interactive_kind(el["kind"].as_str()) {
            let id = el["id"].as_str().ok_or("missing id")?.to_owned();
            map.entry(id).or_insert(ControlFingerprint {
                kind: el["kind"].as_str().unwrap_or_default().to_owned(),
                text: el["text"].as_str().unwrap_or_default().to_owned(),
                x: el["x"].as_f64().unwrap_or_default(),
                y: el["y"].as_f64().unwrap_or_default(),
                w: el["w"].as_f64().unwrap_or_default(),
                h: el["h"].as_f64().unwrap_or_default(),
                ordinal,
            });
            ordinal += 1;
        }
    }
    Ok(map)
}

fn resolve_ephemeral_selector(
    elements: &Value,
    fp: &ControlFingerprint,
) -> Result<String, String> {
    let mut ordinal = 0usize;
    let mut by_ordinal = None;
    for el in elements.as_array().ok_or("missing elements")? {
        if !is_interactive_kind(el["kind"].as_str()) {
            continue;
        }
        let id = el["id"].as_str().ok_or("missing id")?;
        let kind = el["kind"].as_str().unwrap_or_default();
        let text = el["text"].as_str().unwrap_or_default();
        let x = el["x"].as_f64().unwrap_or_default();
        let y = el["y"].as_f64().unwrap_or_default();
        let w = el["w"].as_f64().unwrap_or_default();
        let h = el["h"].as_f64().unwrap_or_default();
        if kind == fp.kind
            && text == fp.text
            && (x - fp.x).abs() < 0.5
            && (y - fp.y).abs() < 0.5
            && (w - fp.w).abs() < 0.5
            && (h - fp.h).abs() < 0.5
        {
            return Ok(id.to_owned());
        }
        if ordinal == fp.ordinal && kind == fp.kind && text == fp.text {
            by_ordinal = Some(id.to_owned());
        }
        ordinal += 1;
    }
    by_ordinal.ok_or_else(|| {
        format!(
            "ephemeral control {:?} ({}) disappeared after reset",
            fp.text, fp.kind
        )
    })
}

fn report_selector_key(id: &str, fp: Option<&ControlFingerprint>) -> String {
    if is_ephemeral_client_id(id)
        && let Some(fp) = fp
    {
        let cap = slug(&fp.text);
        return if cap.is_empty() {
            format!("client:{}:{}", fp.kind, fp.ordinal)
        } else {
            format!("client:{}:{cap}:{}", fp.kind, fp.ordinal)
        };
    }
    normalize_mount_id(id)
}

fn controls(elements: &Value) -> Result<BTreeMap<String, usize>, String> {
    let mut found = BTreeMap::new();
    for el in elements.as_array().ok_or("missing elements")? {
        if is_interactive_kind(el["kind"].as_str()) {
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
        "btn-back" | "nav-inbox" | "tab-inbox" | "phone-tab-inbox"
        | "inbox-tab-waiting" | "pair-done-btn" | "setup-ready-skip" => {
            "Inbox { done: false, item: None }"
        }
        "inbox-tab-done" => "Inbox { done: true, item: None }",
        "nav-issues" | "tab-issues" | "phone-tab-issues"
        | "issues-view-board" => {
            "Issues { view: Board, column: None, filters: {} }"
        }
        "issues-view-list" => {
            "Issues { view: List, column: None, filters: {} }"
        }
        "nav-new-run" | "inbox-new-run" | "phone-new-run-btn"
        | "phone-new-run" => "NewRun",
        "nav-active" | "more-active" => "Active",
        "nav-history" | "more-history" => "History",
        "nav-models" | "more-models" => "Models",
        "nav-plugins" | "more-plugins" => "Plugins",
        "nav-repositories" | "more-repos" => "Repositories",
        "nav-workspace" | "more-workspace" => "Workspace",
        "tab-runs" | "phone-tab-runs" => "Runs",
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
        "btn-search" | "phone-search" => "search-palette",
        "phone-drawer-btn" | "tab-more" => "phone-drawer-panel",
        "phone-menu" | "phone-tab-more" => "phone-drawer",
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
        "run-stop-btn" | "phone-cancel-run" => "Cancel",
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
    #[cfg_attr(not(test), allow(dead_code))]
    fn check(
        &self,
        id: &str,
        commands: &[&str],
    ) -> Result<Option<&'static str>, String> {
        self.check_with_strength(id, commands)
            .map(|checked| checked.map(|c| c.kind))
    }

    fn check_with_strength(
        &self,
        id: &str,
        commands: &[&str],
    ) -> Result<Option<ContractCheck>, String> {
        let from = self.from.as_str().ok_or("missing route")?;
        let to = self.to.as_str().ok_or("missing destination")?;
        let local = from == to && commands.is_empty();
        let strong = |kind: &'static str| {
            Ok(Some(ContractCheck {
                kind,
                strength: ContractStrength::PayloadOrState,
            }))
        };
        let wrap_strong = |result: Result<Option<&'static str>, String>| {
            result.map(|opt| {
                opt.map(|kind| ContractCheck {
                    kind,
                    strength: ContractStrength::PayloadOrState,
                })
            })
        };
        let expect = |ok: bool, kind: &'static str, message: &str| {
            if ok {
                strong(kind)
            } else {
                Err(message.to_owned())
            }
        };
        if id.starts_with("heiko-agents-page-") {
            return wrap_strong(self.agent_action(id, commands));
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
                    strong("selection")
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
                    strong("overlay")
                }
                Some("Save")
                    if dialog
                        && invalid
                        && from == to
                        && commands.is_empty() =>
                {
                    strong("overlay")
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
            return strong(kind);
        }
        if id == "composer-save-later"
            && label(self.before, "composer-input") == Some("")
        {
            return expect(
                local && label(self.after, "composer-input") == Some(""),
                "command",
                "empty save-later must stay idle",
            );
        }
        if let Some(kind) = self.setup_action(id, commands)? {
            return strong(kind);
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
            "btn-inspector" | "phone-details" if self.mode == "phone" => {
                expect(
                    local && label(self.after, "inspector-drawer").is_some(),
                    "overlay",
                    "missing inspector drawer",
                )
            }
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
                Some(kind) => strong(kind),
                None => match contract(id, from, to, commands, self.after)? {
                    Some("command") => Ok(Some(ContractCheck {
                        kind: "command",
                        strength: ContractStrength::EventKindOnly,
                    })),
                    Some(kind) => strong(kind),
                    None => Ok(None),
                },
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

fn slug(text: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = true;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_sep = false;
        } else if !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    out.trim_matches('_').to_owned()
}

/// Maps a control selector and its context into a fixture-independent semantic
/// action key and target class so repeating a sidebar/navigation control across
/// fixtures cannot inflate distinct-action coverage.
fn semantic_action_and_target_class(
    screen: &str,
    id: &str,
    before: &Value,
    contract_kind: Option<&'static str>,
) -> (String, &'static str) {
    let caption = label(before, id).unwrap_or_default();
    if is_ephemeral_client_id(id) {
        let (action, default_class): (String, &'static str) = match caption {
            "Inbox" => ("route:inbox_waiting".into(), "route"),
            s if s.starts_with("Inbox ") => {
                ("route:inbox_waiting".into(), "route")
            }
            "Issues" => ("route:issues_board".into(), "route"),
            "Runs" => ("route:runs".into(), "route"),
            "Active" => ("route:active".into(), "route"),
            "History" => ("route:history".into(), "route"),
            "Models" => ("route:models".into(), "route"),
            "Plugins" => ("route:plugins".into(), "route"),
            "Repositories" => ("route:repositories".into(), "route"),
            "Workspace" => ("route:workspace".into(), "route"),
            "Phones" => ("route:phones".into(), "route"),
            "New run" => ("route:new_run".into(), "route"),
            "Search" => ("overlay:search_palette".into(), "overlay"),
            "Menu" | "More" => ("overlay:phone_drawer".into(), "overlay"),
            "Close menu" => ("overlay:phone_drawer_close".into(), "overlay"),
            "More options" => ("route:more_options".into(), "route"),
            "Back" => ("route:back".into(), "route"),
            "Details" => ("overlay:inspector".into(), "overlay"),
            s if s.starts_with("Collapse runs under ")
                || s.starts_with("Expand runs under ") =>
            {
                ("selection:toggle_run_branch".into(), "selection")
            }
            _ => {
                let cap = slug(caption);
                let key = if cap.is_empty() {
                    format!("client:{screen}:unnamed")
                } else {
                    format!("client:{screen}:{cap}")
                };
                (key, contract_kind.unwrap_or("unmodeled"))
            }
        };
        return (action, contract_kind.unwrap_or(default_class));
    }
    let (action, default_class): (String, &'static str) = match id {
        "btn-back" | "phone-back" => ("route:back".into(), "route"),
        "nav-inbox" | "tab-inbox" | "phone-tab-inbox" | "inbox-tab-waiting"
        | "pair-done-btn" | "setup-ready-skip" | "setup-cancel" => {
            ("route:inbox_waiting".into(), "route")
        }
        "inbox-tab-done" => ("route:inbox_done".into(), "route"),
        "nav-issues" | "tab-issues" | "phone-tab-issues"
        | "issues-view-board" | "issue-back-btn" => {
            ("route:issues_board".into(), "route")
        }
        "issues-view-list" => ("route:issues_list".into(), "route"),
        "nav-new-run" | "inbox-new-run" | "phone-new-run-btn"
        | "phone-new-run" => ("route:new_run".into(), "route"),
        "nav-active" | "more-active" => ("route:active".into(), "route"),
        "nav-history" | "more-history" => ("route:history".into(), "route"),
        "nav-models" | "more-models" => ("route:models".into(), "route"),
        "nav-plugins" | "more-plugins" => ("route:plugins".into(), "route"),
        "nav-repositories" | "more-repos" => {
            ("route:repositories".into(), "route")
        }
        "nav-workspace" | "more-workspace" => {
            ("route:workspace".into(), "route")
        }
        "tab-runs" | "phone-tab-runs" => ("route:runs".into(), "route"),
        "nav-pairing" => ("route:phones".into(), "route"),
        "btn-add-project" => ("route:add_project".into(), "route"),
        "pair-address-btn" => ("route:pair_address".into(), "route"),
        "pair-back-btn" => ("route:pair_welcome".into(), "route"),
        "pair-scan-btn" => ("route:pair_scan".into(), "route"),
        "plan-back-run-btn" | "pr-back-run-btn" | "inbox-open-run" => {
            ("route:open_run".into(), "route")
        }
        "run-review-ship" => ("route:open_pull_request".into(), "route"),
        "get-started" => ("route:setup_start".into(), "route"),
        "setup-provider-heiko-openrouter" => {
            ("route:setup_openrouter".into(), "route")
        }
        "setup-provider-heiko-chatgpt" => {
            ("selection:setup_chatgpt".into(), "selection")
        }
        "setup-skip" | "repos-skip" => {
            (format!("route:setup_skip:{screen}"), "route")
        }
        "phone-unsent" | "phone-outbox" => ("route:outbox".into(), "route"),
        "btn-search" | "phone-search" => {
            ("overlay:search_palette".into(), "overlay")
        }
        "phone-drawer-btn" | "tab-more" | "phone-menu" | "phone-tab-more" => {
            ("overlay:phone_drawer".into(), "overlay")
        }
        "phone-menu-close" => ("overlay:phone_drawer_close".into(), "overlay"),
        "phone-menu-options" => ("route:more_options".into(), "route"),
        "btn-inspector" | "phone-details" => {
            ("overlay:inspector".into(), "overlay")
        }
        "inspector-events-toggle" => {
            ("overlay:inspector_events".into(), "overlay")
        }
        "composer-mention-btn" => ("overlay:mention_popover".into(), "overlay"),
        "composer-slash-btn" => ("overlay:slash_popover".into(), "overlay"),
        "composer-effort-picker" => ("overlay:effort_picker".into(), "overlay"),
        "composer-issue-picker" => ("overlay:issue_picker".into(), "overlay"),
        "composer-model-picker" => ("overlay:model_picker".into(), "overlay"),
        "ws-btn-discard" => ("overlay:ws_discard_confirm".into(), "overlay"),
        "ws-primary-terminal" | "ws-header-terminal" => {
            ("overlay:ws_terminal_picker".into(), "overlay")
        }
        "add-local-folder" => ("overlay:add_local_folder".into(), "overlay"),
        "issue-edit" => ("overlay:issue_edit_open".into(), "overlay"),
        "issue-edit-cancel" => ("overlay:issue_edit_cancel".into(), "overlay"),
        "ship-write" => ("command:ship_write".into(), "command"),
        "ship-open" => ("command:ship_open".into(), "command"),
        "ship-merge" => ("command:ship_merge".into(), "command"),
        "plan-approve-btn" => ("command:plan_approve".into(), "command"),
        "compare-drop-fork" => ("command:compare_drop_fork".into(), "command"),
        "compare-keep-main" => ("command:compare_keep_main".into(), "command"),
        "compare-keep-fork" => ("command:compare_keep_fork".into(), "command"),
        "models-refresh" => ("command:models_refresh".into(), "command"),
        "run-stop-btn" | "phone-cancel-run" => {
            ("command:cancel_run".into(), "command")
        }
        "btn-fork" => ("command:fork_run".into(), "command"),
        "ws-btn-open-editor" => ("command:ws_open_editor".into(), "command"),
        "ws-btn-move-to-run" => ("command:ws_move_to_run".into(), "command"),
        "ws-btn-update-main" => ("command:ws_update_main".into(), "command"),
        "ws-btn-start-new-run" => {
            ("command:ws_start_new_run".into(), "command")
        }
        "ws-primary-resolve" => {
            ("command:ws_resolve_conflicts".into(), "command")
        }
        "ws-cancel-queued" | "ws-routing-cancel-queued" => {
            ("command:ws_cancel_queued".into(), "command")
        }
        "issue-start-run" => ("command:issue_start_run".into(), "command"),
        "composer-submit" => ("command:composer_submit".into(), "command"),
        "composer-save-later" => {
            ("command:composer_save_later".into(), "command")
        }
        "first-run" => ("command:setup_first_run".into(), "command"),
        "clone" => ("command:setup_clone".into(), "command"),
        "add-repository" => ("command:add_repository".into(), "command"),
        "pair-cancel-btn" => ("command:pair_cancel".into(), "command"),
        "outbox-send-now" => ("command:pair_retry".into(), "command"),
        "pr-github-btn" => ("command:open_pr_in_github".into(), "command"),
        "nav-plugin-heiko-luau-plugins-1" => {
            ("route:plugin_suggestions".into(), "route")
        }
        "nav-plugin-heiko-luau-plugins-2" => {
            ("route:plugin_constitution".into(), "route")
        }
        _ if id.starts_with("nav-run-")
            || id.starts_with("active-run-")
            || id.starts_with("history-run-")
            || id.starts_with("recent-run-")
            || id.starts_with("runs-row-")
            || id.starts_with("ws-open-run-")
            || id.starts_with("issue-run-") =>
        {
            ("route:open_run".into(), "route")
        }
        _ if id.starts_with("issue-is-") || id.starts_with("issue-dep-is-") => {
            ("route:open_issue".into(), "route")
        }
        _ if id.starts_with("project-") => {
            ("selection:switch_project".into(), "selection")
        }
        _ if id.starts_with("run-tree-toggle-") => {
            ("selection:toggle_run_branch".into(), "selection")
        }
        _ if id.starts_with("inbox-item-inbox-") => {
            ("route:open_inbox_item".into(), "route")
        }
        _ if id.starts_with("inbox-done-item-inbox-done-") => {
            ("route:open_inbox_done_item".into(), "route")
        }
        _ if id.starts_with("model-gpt-") => {
            ("command:set_default_model".into(), "command")
        }
        _ if id.starts_with("active-stop-") => {
            ("command:cancel_run".into(), "command")
        }
        _ if id.starts_with("active-close-") => {
            ("command:close_run".into(), "command")
        }
        _ if id.starts_with("fork-turn-") => {
            ("command:fork_run".into(), "command")
        }
        _ if id.starts_with("tool-toggle-") => {
            ("overlay:toggle_tool_body".into(), "overlay")
        }
        _ if id.starts_with("plugin-toggle-") => {
            ("command:toggle_plugin".into(), "command")
        }
        _ if id.starts_with("plugin-") && screen == "plugins" => {
            ("route:open_plugin_settings".into(), "route")
        }
        _ if id.starts_with("outbox-discard-") => {
            ("command:pair_discard".into(), "command")
        }
        _ if id.starts_with("pair-unpair-btn:") => {
            ("route:pair_unpair".into(), "route")
        }
        _ if id.starts_with("pair-retry-btn:") => {
            ("command:pair_retry".into(), "command")
        }
        _ if id.starts_with("pair-trust-btn:") => {
            ("command:pair_trust".into(), "command")
        }
        _ if id.starts_with("repo-move-") => {
            ("command:move_repo".into(), "command")
        }
        _ if id.starts_with("repo-update-") => {
            ("command:update_repo".into(), "command")
        }
        _ if id.starts_with("repo-remove-") => {
            ("command:remove_repo".into(), "command")
        }
        _ if id.starts_with("repo-") => {
            ("selection:toggle_repo_row".into(), "selection")
        }
        _ if id.starts_with("setup-repo-") => {
            ("selection:setup_toggle_repo".into(), "selection")
        }
        _ if id.starts_with("ws-pick-target-") => {
            ("selection:ws_pick_target".into(), "selection")
        }
        _ if id.starts_with("ws-toggle-run-")
            || id.starts_with("ws-conflict-exclude-") =>
        {
            ("command:ws_toggle_run_excluded".into(), "command")
        }
        _ if id.starts_with("ws-filter-repo-") => {
            ("selection:ws_filter_repo".into(), "selection")
        }
        _ if id.starts_with("ws-filter-run-") => {
            ("selection:ws_filter_run".into(), "selection")
        }
        _ if id == "ws-combined-file-0" => {
            ("selection:ws_toggle_combined_file".into(), "selection")
        }
        _ if id.starts_with("ws-combined-file-") => {
            ("command:ws_load_combined_file_diff".into(), "command")
        }
        _ if id.starts_with("ws-dirty-select-") => {
            ("selection:ws_select_dirty_file".into(), "selection")
        }
        _ if id.starts_with("ws-dirty-open-")
            || id.starts_with("ws-conflict-open-") =>
        {
            ("command:ws_open_file_in_editor".into(), "command")
        }
        _ if id.starts_with("issue-priority-") => {
            ("command:issue_set_priority".into(), "command")
        }
        _ if id.starts_with("issue-triage-") => {
            ("command:issue_triage".into(), "command")
        }
        _ if id.starts_with("move-confirm-") => {
            ("command:issue_confirm_move".into(), "command")
        }
        _ if id.starts_with("move-refuse-") => {
            ("command:issue_refuse_move".into(), "command")
        }
        _ if id.starts_with("inbox-plugin-act-") => {
            let cap = slug(caption);
            (format!("command:inbox_plugin_action:{cap}"), "command")
        }
        _ if id.starts_with("heiko-agents-page-") => {
            let cap = slug(caption);
            (
                format!("agents:{screen}:{cap}"),
                contract_kind.unwrap_or("unmodeled"),
            )
        }
        _ if id.starts_with("heiko-phones-page-phones.") => {
            let cap = slug(caption);
            (format!("command:phones:{cap}"), "command")
        }
        _ if id.starts_with("heiko-direnv-") => {
            let cap = slug(caption);
            (format!("command:direnv:{cap}"), "command")
        }
        _ if id.starts_with("heiko-luau-plugins-")
            || id.starts_with("heiko-") =>
        {
            let cap = slug(caption);
            let key = if cap.is_empty() {
                format!("plugin:{screen}:{id}")
            } else {
                format!("plugin:{screen}:{cap}")
            };
            (key, contract_kind.unwrap_or("unmodeled"))
        }
        _ if screen == "mcp-add" && !caption.is_empty() => (
            format!("overlay:mcp_add:{}", slug(caption)),
            contract_kind.unwrap_or("overlay"),
        ),
        _ => (
            format!("control:{screen}:{id}"),
            contract_kind.unwrap_or("unmodeled"),
        ),
    };
    let target_class = contract_kind.unwrap_or(default_class);
    (action, target_class)
}

fn exercised_effects(
    from: &Value,
    to: &Value,
    changed: bool,
    commands: &[&str],
    reads: &[Value],
    requests: &platform::Requests,
) -> Value {
    let mut kinds = Vec::new();
    let route_changed = to != from;
    if route_changed {
        kinds.push("route_change");
    }
    if changed {
        kinds.push("dom_change");
    }
    if !commands.is_empty() {
        kinds.push("command");
    }
    if !reads.is_empty() {
        kinds.push("plugin_read");
    }
    if !requests.kinds().is_empty() {
        kinds.push("desktop_action");
    }
    if !requests.clipboard.is_empty() {
        kinds.push("clipboard_write");
    }
    if kinds.is_empty() {
        kinds.push("none");
    }
    json!({
        "kinds": kinds,
        "route_changed": route_changed,
        "dom_changed": changed,
        "commands": commands,
        "plugin_reads": reads.len(),
        "desktop_actions": requests.kinds(),
        "clipboard_writes": requests.clipboard.len(),
    })
}

fn explore(
    app: &mut App,
    screen: &str,
    mode: &str,
    expected_root: &ExpectedRoot,
) -> Result<Value, String> {
    open(app, screen, mode)?;
    let observed_root =
        ObservedRoot::from_value(&app.call(json!({"op":"root"}))?);
    expected_root.verify(&observed_root)?;
    let from = app.call(json!({"op":"route"}))?;
    let before = app.call(json!({"op":"elements"}))?;
    let controls = controls(&before)?;
    let fingerprints = control_fingerprints(&before)?;
    let mut excluded = BTreeMap::new();
    let mut excluded_counts = BTreeMap::<&str, usize>::new();
    let mut actions = BTreeSet::new();
    for (id, count) in controls {
        let reason = if count != 1 {
            Some("ambiguous")
        } else if let Err(e) =
            app.call(json!({"op":"assert_hittable","selector":id}))
        {
            if e.contains("has its click center outside") {
                Some("offscreen")
            } else if e.contains("does not receive a click") {
                Some("occluded")
            } else {
                return Err(e);
            }
        } else {
            None
        };
        if let Some(reason) = reason {
            let (semantic_action, target_class) =
                semantic_action_and_target_class(screen, &id, &before, None);
            *excluded_counts.entry(reason).or_default() += 1;
            let report_key = report_selector_key(&id, fingerprints.get(&id));
            excluded.insert(
                report_key,
                json!({
                    "reason": reason,
                    "eligibility": "excluded",
                    "semantic_action": semantic_action,
                    "target_class": target_class,
                }),
            );
        } else {
            actions.insert(id);
        }
    }
    let eligible_count = actions.len();
    let mut edges = BTreeMap::new();
    let mut checked_count = 0usize;
    let mut unmodeled_count = 0usize;
    let mut failed_count = 0usize;
    for id in actions {
        open(app, screen, mode)?;
        if app.call(json!({"op":"route"}))? != from {
            return Err(format!("unstable source route for {id}"));
        }
        let (click_id, click_before) = if is_ephemeral_selector(&id) {
            let current = app.call(json!({"op":"elements"}))?;
            let fp = fingerprints
                .get(&id)
                .ok_or_else(|| format!("missing fingerprint for {id}"))?;
            let fresh = resolve_ephemeral_selector(&current, fp)?;
            (fresh, current)
        } else {
            (id.clone(), before.clone())
        };
        app.call(json!({"op":"assert_hittable","selector":click_id}))?;
        app.call(json!({"op":"click","selector":click_id}))?;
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
            before: &click_before,
            after: &after,
            events: &events,
        };
        let wrap_strong = |result: Result<Option<&'static str>, String>| {
            result.map(|opt| {
                opt.map(|kind| ContractCheck {
                    kind,
                    strength: ContractStrength::PayloadOrState,
                })
            })
        };
        let checked = match wrap_strong(requests.check(
            &transition,
            &click_id,
            &commands,
        )) {
            Ok(None) if click_id == "add-local-folder" => {
                wrap_strong(transition.folder_dialog(app, &commands))
            }
            Ok(None) if workspace::applies(&click_id) => {
                let selected = app.call(json!({"op":"workspace_selection"}))?;
                wrap_strong(
                    transition
                        .workspace_action(&click_id, &commands, &selected),
                )
            }
            Ok(None) => transition.check_with_strength(&click_id, &commands),
            result => result,
        };
        let changed = after != click_before;
        let layout = app.call(json!({"op":"assert_layout_clean"})).err();
        let (kind, strength, error) = match (checked, &layout) {
            (Err(err), _) => {
                failed_count += 1;
                (None, ContractStrength::Failed, Some(err))
            }
            (Ok(check), Some(_)) => {
                failed_count += 1;
                (check.map(|c| c.kind), ContractStrength::Failed, None)
            }
            (Ok(Some(check)), None) => {
                checked_count += 1;
                (Some(check.kind), check.strength, None)
            }
            (Ok(None), None) => {
                unmodeled_count += 1;
                (None, ContractStrength::Unmodeled, None)
            }
        };
        let (semantic_action, target_class) = semantic_action_and_target_class(
            screen,
            &click_id,
            &click_before,
            kind,
        );
        let effects = exercised_effects(
            &from, &to, changed, &commands, &reads, &requests,
        );
        let report_key = report_selector_key(&id, fingerprints.get(&id));
        edges.insert(
            report_key,
            json!({
                "eligibility": "eligible",
                "semantic_action": semantic_action,
                "target_class": target_class,
                "to": to,
                "events": commands,
                "reads": reads,
                "changed": changed,
                "layout": layout,
                "contract": kind,
                "contract_strength": strength.as_str(),
                "error": error,
                "desktop_actions": requests.kinds(),
                "copies": requests.clipboard.len(),
                "exercised_effects": effects,
            }),
        );
    }
    let excluded_total = excluded.len();
    let start_counts = json!({
        "eligible": eligible_count,
        "clicked": edges.len(),
        "checked": checked_count,
        "unmodeled": unmodeled_count,
        "failed": failed_count,
        "excluded": excluded_total,
        "ambiguous": excluded_counts.get("ambiguous").copied().unwrap_or(0),
        "offscreen": excluded_counts.get("offscreen").copied().unwrap_or(0),
        "occluded": excluded_counts.get("occluded").copied().unwrap_or(0),
    });
    Ok(json!({
        "screen": screen,
        "mode": mode,
        "from": from,
        "actual_package": observed_root.package,
        "actual_root_kind": observed_root.kind,
        "actual_contribution": observed_root.contribution,
        "actual_digest": observed_root.digest,
        "body_adapter": observed_root.body_adapter,
        "counts": start_counts,
        "excluded": excluded,
        "edges": edges,
    }))
}

#[derive(Default)]
struct ActionAggregate {
    target_classes: BTreeSet<String>,
    occurrences: usize,
    checked: usize,
    unmodeled: usize,
    failed: usize,
    excluded: usize,
    exclusion_reasons: BTreeSet<String>,
    strengths: BTreeSet<String>,
    effect_kinds: BTreeSet<String>,
    viewports: BTreeSet<String>,
    sample_selectors: BTreeSet<String>,
    sample_starts: BTreeSet<String>,
}

fn coverage_scope_value() -> Value {
    json!({
        "kind": "one_click_transition_sweep",
        "exhaustive_workflows": false,
        "multi_step_workflow_coverage": "separate",
    })
}

fn summarize_root(
    expected_root: &ExpectedRoot,
    rows: &BTreeMap<(String, String), Value>,
    expected_fixtures: &[&str],
) -> Result<Value, String> {
    let expected_starts = expected_fixtures.len() * VIEWPORTS.len();
    let mut missing_starts = Vec::new();
    for fixture in expected_fixtures {
        for mode in VIEWPORTS {
            if !rows.contains_key(&((*fixture).to_owned(), mode.to_owned())) {
                missing_starts.push(format!("{mode}/{fixture}"));
            }
        }
    }
    if !missing_starts.is_empty()
        || rows.len() != expected_starts
        || rows.is_empty()
    {
        return Err(format!(
            "incomplete fixture matrix for root {}: expected {expected_starts} starts, got {} (missing: {missing_starts:?})",
            expected_root.label,
            rows.len()
        ));
    }

    let mut eligible = 0usize;
    let mut clicked = 0usize;
    let mut checked = 0usize;
    let mut unmodeled = 0usize;
    let mut failed = 0usize;
    let mut excluded = 0usize;
    let mut navigated = 0usize;
    let mut by_contract = BTreeMap::<String, usize>::new();
    let mut by_exclusion = BTreeMap::<String, usize>::new();
    let mut by_strength = BTreeMap::<String, usize>::new();
    let mut pairs = BTreeSet::new();
    let mut distinct = BTreeMap::<String, ActionAggregate>::new();
    let mut actual_package: Option<String> = None;
    let mut actual_root_kind: Option<String> = None;
    let mut actual_contribution: Option<String> = None;
    let mut actual_digest: Option<String> = None;

    for ((screen, mode), row) in rows {
        if actual_root_kind.is_none() {
            actual_root_kind =
                row["actual_root_kind"].as_str().map(str::to_owned);
            actual_package = row["actual_package"].as_str().map(str::to_owned);
            actual_contribution =
                row["actual_contribution"].as_str().map(str::to_owned);
            actual_digest = row["actual_digest"].as_str().map(str::to_owned);
        }
        let edges = row["edges"].as_object().ok_or("missing edges")?;
        if edges.is_empty() {
            return Err(format!(
                "no actions for {}/{screen}/{mode}",
                expected_root.label
            ));
        }
        let excluded_map =
            row["excluded"].as_object().ok_or("missing excluded")?;
        for (id, item) in excluded_map {
            let reason = item["reason"]
                .as_str()
                .or_else(|| item.as_str())
                .ok_or("missing exclusion reason")?;
            excluded += 1;
            *by_exclusion.entry(reason.to_owned()).or_default() += 1;
            let action = item["semantic_action"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("control:{screen}:{id}"));
            let target_class =
                item["target_class"].as_str().unwrap_or("unmodeled");
            let agg = distinct.entry(action).or_default();
            agg.target_classes.insert(target_class.to_owned());
            agg.excluded += 1;
            agg.exclusion_reasons.insert(reason.to_owned());
            agg.viewports.insert(mode.clone());
            if agg.sample_selectors.len() < 4 {
                agg.sample_selectors.insert(id.clone());
            }
            if agg.sample_starts.len() < 4 {
                agg.sample_starts.insert(format!("{mode}/{screen}"));
            }
        }
        for (id, edge) in edges {
            eligible += 1;
            clicked += 1;
            if edge["to"] != row["from"] {
                navigated += 1;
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
            let is_failed =
                !edge["error"].is_null() || !edge["layout"].is_null();
            let strength = edge["contract_strength"]
                .as_str()
                .unwrap_or(if is_failed { "failed" } else { "unmodeled" });
            *by_strength.entry(strength.to_owned()).or_default() += 1;

            let action = edge["semantic_action"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| format!("control:{screen}:{id}"));
            let target_class =
                edge["target_class"].as_str().unwrap_or("unmodeled");
            let agg = distinct.entry(action).or_default();
            agg.target_classes.insert(target_class.to_owned());
            agg.occurrences += 1;
            agg.strengths.insert(strength.to_owned());
            agg.viewports.insert(mode.clone());
            if let Some(effect_kinds) =
                edge["exercised_effects"]["kinds"].as_array()
            {
                for kind in effect_kinds.iter().filter_map(Value::as_str) {
                    agg.effect_kinds.insert(kind.to_owned());
                }
            }
            if agg.sample_selectors.len() < 4 {
                agg.sample_selectors.insert(id.clone());
            }
            if agg.sample_starts.len() < 4 {
                agg.sample_starts.insert(format!("{mode}/{screen}"));
            }

            if is_failed {
                eprintln!(
                    "[{}] {mode}/{screen}/{id} {edge}",
                    expected_root.label
                );
                failed += 1;
                agg.failed += 1;
            } else if let Some(contract_kind) = edge["contract"].as_str() {
                checked += 1;
                *by_contract.entry(contract_kind.to_owned()).or_default() += 1;
                agg.checked += 1;
            } else {
                unmodeled += 1;
                agg.unmodeled += 1;
            }
        }
    }

    let mut distinct_eligible = 0usize;
    let mut distinct_checked = 0usize;
    let mut distinct_unmodeled = 0usize;
    let mut distinct_failed = 0usize;
    let mut distinct_excluded_only = 0usize;
    let mut distinct_payload_or_state = 0usize;
    let mut distinct_event_kind_only = 0usize;
    let mut actions_list = Vec::with_capacity(distinct.len());
    let mut missing_semantic_edges = Vec::new();

    for (action, agg) in &distinct {
        let status = if agg.failed > 0 {
            distinct_eligible += 1;
            distinct_failed += 1;
            "failed"
        } else if agg.occurrences == 0 {
            distinct_excluded_only += 1;
            "excluded_only"
        } else if agg.checked > 0 && agg.unmodeled == 0 {
            distinct_eligible += 1;
            distinct_checked += 1;
            if agg.strengths.contains("event_kind_only") {
                distinct_event_kind_only += 1;
            } else {
                distinct_payload_or_state += 1;
            }
            "checked"
        } else if agg.checked > 0 {
            distinct_eligible += 1;
            distinct_unmodeled += 1;
            "partially_unmodeled"
        } else {
            distinct_eligible += 1;
            distinct_unmodeled += 1;
            "unmodeled"
        };

        let entry = json!({
            "semantic_action": action,
            "target_classes": agg.target_classes,
            "status": status,
            "occurrences": agg.occurrences,
            "checked": agg.checked,
            "unmodeled": agg.unmodeled,
            "failed": agg.failed,
            "excluded": agg.excluded,
            "exclusion_reasons": agg.exclusion_reasons,
            "contract_strengths": agg.strengths,
            "exercised_effects": agg.effect_kinds,
            "viewports": agg.viewports,
            "sample_selectors": agg.sample_selectors,
            "sample_starts": agg.sample_starts,
        });
        if status != "checked" {
            missing_semantic_edges.push(json!({
                "semantic_action": action,
                "reason": status,
                "target_classes": agg.target_classes,
                "unmodeled": agg.unmodeled,
                "failed": agg.failed,
                "excluded": agg.excluded,
                "exclusion_reasons": agg.exclusion_reasons,
                "viewports": agg.viewports,
                "sample_selectors": agg.sample_selectors,
                "sample_starts": agg.sample_starts,
            }));
        }
        actions_list.push(entry);
    }

    let counts = json!({
        "eligible": eligible,
        "clicked": clicked,
        "checked": checked,
        "unmodeled": unmodeled,
        "failed": failed,
        "excluded": excluded,
        "ambiguous": by_exclusion.get("ambiguous").copied().unwrap_or(0),
        "offscreen": by_exclusion.get("offscreen").copied().unwrap_or(0),
        "occluded": by_exclusion.get("occluded").copied().unwrap_or(0),
        "navigated": navigated,
        "route": by_contract.get("route").copied().unwrap_or(0),
        "overlay": by_contract.get("overlay").copied().unwrap_or(0),
        "command": by_contract.get("command").copied().unwrap_or(0),
        "selection": by_contract.get("selection").copied().unwrap_or(0),
        "contract_strength": {
            "payload_or_state": by_strength.get("payload_or_state").copied().unwrap_or(0),
            "event_kind_only": by_strength.get("event_kind_only").copied().unwrap_or(0),
            "unmodeled": by_strength.get("unmodeled").copied().unwrap_or(0),
            "failed": by_strength.get("failed").copied().unwrap_or(0),
        },
    });

    let report = json!({
        "root": expected_root.label,
        "requested_root": {
            "kind": expected_root.kind,
            "package": expected_root.package,
            "contribution": expected_root.contribution,
            "digest": expected_root.digest,
        },
        "actual_package": actual_package,
        "actual_root_kind": actual_root_kind,
        "actual_contribution": actual_contribution,
        "actual_digest": actual_digest,
        "coverage_scope": coverage_scope_value(),
        "matrix": {
            "fixtures": expected_fixtures.len(),
            "viewports": VIEWPORTS,
            "expected_starts": expected_starts,
            "actual_starts": rows.len(),
            "complete": true,
        },
        "counts": counts,
        "distinct_actions": {
            "total": distinct.len(),
            "eligible": distinct_eligible,
            "checked": distinct_checked,
            "unmodeled": distinct_unmodeled,
            "failed": distinct_failed,
            "excluded_only": distinct_excluded_only,
            "payload_or_state": distinct_payload_or_state,
            "event_kind_only": distinct_event_kind_only,
            "actions": actions_list,
        },
        "missing_semantic_edges": missing_semantic_edges,
        "navigation_pairs": pairs,
        "starts": rows.values().collect::<Vec<_>>(),
    });
    reconcile_root_report(&report)?;
    Ok(report)
}

/// Independently reconciles `eligible`, `clicked`, `checked`, `unmodeled`,
/// `failed`, `excluded`, and contract-strength totals directly from raw
/// per-start edges and exclusions, and ensures scope never claims exhaustive
/// multi-step workflow coverage.
fn reconcile_root_report(report: &Value) -> Result<(), String> {
    if report["coverage_scope"]["exhaustive_workflows"] != json!(false)
        || report["coverage_scope"]["multi_step_workflow_coverage"]
            != json!("separate")
    {
        return Err(
            "one-click sweep report must not claim exhaustive workflow coverage"
                .into(),
        );
    }
    let starts = report["starts"]
        .as_array()
        .ok_or("missing starts array in root report")?;
    let mut raw_eligible = 0usize;
    let mut raw_clicked = 0usize;
    let mut raw_checked = 0usize;
    let mut raw_unmodeled = 0usize;
    let mut raw_failed = 0usize;
    let mut raw_excluded = 0usize;
    let mut raw_ambiguous = 0usize;
    let mut raw_offscreen = 0usize;
    let mut raw_occluded = 0usize;
    let mut raw_strength_total = 0usize;

    for start in starts {
        let edges = start["edges"]
            .as_object()
            .ok_or("missing edges object in start")?;
        let excluded = start["excluded"]
            .as_object()
            .ok_or("missing excluded object in start")?;
        for edge in edges.values() {
            raw_eligible += 1;
            raw_clicked += 1;
            let is_failed =
                !edge["error"].is_null() || !edge["layout"].is_null();
            if is_failed {
                raw_failed += 1;
            } else if edge["contract"].is_string() {
                raw_checked += 1;
            } else {
                raw_unmodeled += 1;
            }
            if edge["contract_strength"].is_string() {
                raw_strength_total += 1;
            }
        }
        for item in excluded.values() {
            raw_excluded += 1;
            match item["reason"].as_str().or_else(|| item.as_str()) {
                Some("ambiguous") => raw_ambiguous += 1,
                Some("offscreen") => raw_offscreen += 1,
                Some("occluded") => raw_occluded += 1,
                other => {
                    return Err(format!("unknown exclusion reason {other:?}"));
                }
            }
        }
    }

    let counts = &report["counts"];
    let get = |key: &str| -> usize {
        counts[key].as_u64().unwrap_or(usize::MAX as u64) as usize
    };
    let check_eq = |name: &str,
                    reported: usize,
                    raw: usize|
     -> Result<(), String> {
        if reported != raw {
            Err(format!(
                "reconciliation mismatch for {name}: reported {reported} != raw {raw}"
            ))
        } else {
            Ok(())
        }
    };
    check_eq("eligible", get("eligible"), raw_eligible)?;
    check_eq("clicked", get("clicked"), raw_clicked)?;
    check_eq("eligible == clicked", get("eligible"), get("clicked"))?;
    check_eq("checked", get("checked"), raw_checked)?;
    check_eq("unmodeled", get("unmodeled"), raw_unmodeled)?;
    check_eq("failed", get("failed"), raw_failed)?;
    check_eq(
        "checked + unmodeled + failed",
        get("checked") + get("unmodeled") + get("failed"),
        raw_clicked,
    )?;
    check_eq(
        "route + overlay + command + selection",
        get("route") + get("overlay") + get("command") + get("selection"),
        raw_checked,
    )?;
    check_eq("excluded", get("excluded"), raw_excluded)?;
    check_eq("ambiguous", get("ambiguous"), raw_ambiguous)?;
    check_eq("offscreen", get("offscreen"), raw_offscreen)?;
    check_eq("occluded", get("occluded"), raw_occluded)?;
    check_eq(
        "ambiguous + offscreen + occluded",
        raw_ambiguous + raw_offscreen + raw_occluded,
        raw_excluded,
    )?;
    let cs = &counts["contract_strength"];
    let cs_sum = cs["payload_or_state"].as_u64().unwrap_or(0) as usize
        + cs["event_kind_only"].as_u64().unwrap_or(0) as usize
        + cs["unmodeled"].as_u64().unwrap_or(0) as usize
        + cs["failed"].as_u64().unwrap_or(0) as usize;
    check_eq("contract_strength sum", cs_sum, raw_strength_total)?;
    check_eq("contract_strength == clicked", cs_sum, raw_clicked)?;
    Ok(())
}

fn compare_roots(reports: &[Value]) -> Value {
    let mut by_root: BTreeMap<String, BTreeMap<String, Value>> =
        BTreeMap::new();
    let mut union = BTreeSet::new();
    for report in reports {
        let root_name = report["root"].as_str().unwrap_or("unknown").to_owned();
        let mut actions = BTreeMap::new();
        if let Some(list) = report["distinct_actions"]["actions"].as_array() {
            for item in list {
                if let Some(name) = item["semantic_action"].as_str() {
                    union.insert(name.to_owned());
                    actions.insert(name.to_owned(), item.clone());
                }
            }
        }
        by_root.insert(root_name, actions);
    }

    let shared_actions: Vec<String> = union
        .iter()
        .filter(|action| {
            by_root
                .values()
                .all(|actions| actions.contains_key(*action))
        })
        .cloned()
        .collect();

    let mut unique_to_root = BTreeMap::new();
    let mut missing_by_root = BTreeMap::new();
    for (root_name, actions) in &by_root {
        let unique: Vec<Value> = actions
            .iter()
            .filter(|(action, _)| {
                by_root.iter().filter(|(other, _)| *other != root_name).all(
                    |(_, other_actions)| !other_actions.contains_key(*action),
                )
            })
            .map(|(_, item)| item.clone())
            .collect();
        let missing: Vec<String> = union
            .iter()
            .filter(|action| !actions.contains_key(*action))
            .cloned()
            .collect();
        unique_to_root.insert(root_name.clone(), unique);
        missing_by_root.insert(root_name.clone(), missing);
    }

    json!({
        "shared_action_count": shared_actions.len(),
        "shared_actions": shared_actions,
        "unique_to_root": unique_to_root,
        "missing_by_root": missing_by_root,
    })
}

fn run_root(selection: &RootSelection) -> Result<Value, String> {
    let (profile, expected_root) = selection.resolve()?;
    let fixtures: Vec<&str> =
        heiko_demo::SCREENS.iter().map(|(name, _)| *name).collect();
    let jobs: Vec<_> = fixtures
        .iter()
        .flat_map(|name| VIEWPORTS.map(|mode| (*name, mode)))
        .collect();
    let rows = std::sync::Mutex::new(BTreeMap::new());
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..6)
            .map(|_| {
                let profile = profile.clone();
                let expected_root = &expected_root;
                let jobs = &jobs;
                let rows = &rows;
                let next = &next;
                scope.spawn(move || -> Result<(), String> {
                    let mut app = screen_runner_with(profile).start()?;
                    while let Some(&(screen, mode)) =
                        jobs.get(next.fetch_add(1, Ordering::Relaxed))
                    {
                        let row =
                            explore(&mut *app, screen, mode, expected_root)
                                .map_err(|err| {
                                    format!(
                                        "{}/{mode}/{screen}: {err}",
                                        expected_root.label
                                    )
                                })?;
                        rows.lock()
                            .unwrap()
                            .insert((screen.to_owned(), mode.to_owned()), row);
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
    summarize_root(&expected_root, &rows, &fixtures)
}

fn run_roots(selections: &[RootSelection]) -> Result<Value, String> {
    if selections.is_empty() {
        return Err("at least one root must be selected".into());
    }
    let mut reports = Vec::with_capacity(selections.len());
    for selection in selections {
        let report = run_root(selection)?;
        eprintln!(
            "[{}] {} starts, {} route family pairs, distinct_actions={} (checked={}, missing={}), counts={}",
            report["root"].as_str().unwrap_or("?"),
            report["matrix"]["actual_starts"],
            report["navigation_pairs"].as_array().map_or(0, Vec::len),
            report["distinct_actions"]["total"],
            report["distinct_actions"]["checked"],
            report["missing_semantic_edges"]
                .as_array()
                .map_or(0, Vec::len),
            report["counts"],
        );
        reports.push(report);
    }
    if reports.len() == 1 {
        let single = &reports[0];
        Ok(json!({
            "coverage_scope": coverage_scope_value(),
            "root": single["root"],
            "actual_package": single["actual_package"],
            "counts": single["counts"],
            "distinct_actions": single["distinct_actions"],
            "missing_semantic_edges": single["missing_semantic_edges"],
            "navigation_pairs": single["navigation_pairs"],
            "starts": single["starts"],
            "roots": reports,
        }))
    } else {
        let comparison = compare_roots(&reports);
        Ok(json!({
            "coverage_scope": coverage_scope_value(),
            "roots": reports,
            "root_comparison": comparison,
        }))
    }
}

fn main() -> Result<(), String> {
    let selections = RootSelection::parse_args(std::env::args().skip(1))?;
    let report = run_roots(&selections)?;
    serde_json::to_writer(std::io::stdout(), &report)
        .map_err(|e| e.to_string())?;
    let failed: usize = report["roots"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|root| root["counts"]["failed"].as_u64())
        .map(|n| n as usize)
        .sum();
    if failed > 0 {
        return Err(format!("transition failures ({failed})"));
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

    #[test]
    fn root_selection_cli_and_complete_fixture_viewport_matrix() {
        assert_eq!(
            RootSelection::parse_args(std::iter::empty()).unwrap(),
            vec![RootSelection::Native]
        );
        assert_eq!(
            RootSelection::parse_args(
                ["--roots", "native,packaged"].map(str::to_owned)
            )
            .unwrap(),
            vec![RootSelection::Native, RootSelection::Packaged]
        );
        assert_eq!(
            RootSelection::parse_args(
                ["--root", "/tmp/custom.bundle", "--contribution", "alt"]
                    .map(str::to_owned)
            )
            .unwrap(),
            vec![RootSelection::Archive {
                path: PathBuf::from("/tmp/custom.bundle"),
                contribution: Some("alt".to_owned()),
            }]
        );

        let expected_root = ExpectedRoot {
            label: "native".into(),
            kind: "native",
            package: None,
            contribution: None,
            digest: None,
        };
        let before = json!([{"kind":"button","id":"nav-inbox","text":"Inbox"}]);
        let make_row = |screen: &str, mode: &str| {
            let mut edges = BTreeMap::new();
            edges.insert(
                "nav-inbox".to_owned(),
                json!({
                    "eligibility": "eligible",
                    "semantic_action": "route:inbox_waiting",
                    "target_class": "route",
                    "to": "Inbox { done: false, item: None }",
                    "events": [],
                    "reads": [],
                    "changed": false,
                    "layout": null,
                    "contract": "route",
                    "contract_strength": "payload_or_state",
                    "error": null,
                    "desktop_actions": [],
                    "copies": 0,
                    "exercised_effects": {
                        "kinds": ["none"],
                        "route_changed": false,
                        "dom_changed": false,
                        "commands": [],
                        "plugin_reads": 0,
                        "desktop_actions": [],
                        "clipboard_writes": 0,
                    },
                }),
            );
            json!({
                "screen": screen,
                "mode": mode,
                "from": "Active",
                "actual_package": null,
                "actual_root_kind": "native",
                "actual_contribution": null,
                "actual_digest": null,
                "counts": {
                    "eligible": 1, "clicked": 1, "checked": 1,
                    "unmodeled": 0, "failed": 0, "excluded": 0,
                    "ambiguous": 0, "offscreen": 0, "occluded": 0,
                },
                "excluded": {},
                "edges": edges,
            })
        };
        let _ = before;

        // Missing phone viewport must fail matrix completeness.
        let mut incomplete = BTreeMap::new();
        incomplete.insert(
            ("inbox".to_owned(), "desktop".to_owned()),
            make_row("inbox", "desktop"),
        );
        assert!(
            summarize_root(&expected_root, &incomplete, &["inbox"]).is_err()
        );

        // Complete fixture × viewport matrix succeeds and reconciles cleanly.
        let fixtures: Vec<&str> =
            heiko_demo::SCREENS.iter().map(|(name, _)| *name).collect();
        let mut full = BTreeMap::new();
        for &fixture in &fixtures {
            for mode in VIEWPORTS {
                full.insert(
                    (fixture.to_owned(), mode.to_owned()),
                    make_row(fixture, mode),
                );
            }
        }
        let report = summarize_root(&expected_root, &full, &fixtures).unwrap();
        assert_eq!(report["matrix"]["complete"], json!(true));
        assert_eq!(report["matrix"]["fixtures"], json!(fixtures.len()));
        assert_eq!(
            report["matrix"]["expected_starts"],
            json!(fixtures.len() * 2)
        );
        assert_eq!(
            report["matrix"]["actual_starts"],
            json!(fixtures.len() * 2)
        );
        assert_eq!(
            report["coverage_scope"]["exhaustive_workflows"],
            json!(false)
        );
        assert_eq!(
            report["coverage_scope"]["multi_step_workflow_coverage"],
            json!("separate")
        );
        // Sidebar action repeated across all starts still collapses to 1 distinct action.
        assert_eq!(report["counts"]["clicked"], json!(fixtures.len() * 2));
        assert_eq!(report["distinct_actions"]["total"], json!(1));
        assert_eq!(report["distinct_actions"]["checked"], json!(1));
        reconcile_root_report(&report).unwrap();
    }

    #[test]
    fn both_roots_reconcile_counts_and_surface_layout_unique_action() {
        let fixtures = ["inbox", "repositories"];
        let mut reports = Vec::new();
        for selection in [RootSelection::Native, RootSelection::Packaged] {
            let (profile, expected) = selection.resolve().unwrap();
            let mut app = screen_runner_with(profile).start().unwrap();
            let mut rows = BTreeMap::new();
            for screen in fixtures {
                for mode in VIEWPORTS {
                    let row =
                        explore(&mut *app, screen, mode, &expected).unwrap();
                    rows.insert((screen.to_owned(), mode.to_owned()), row);
                }
            }
            let report = summarize_root(&expected, &rows, &fixtures).unwrap();
            reconcile_root_report(&report).unwrap();
            if selection == RootSelection::Native {
                assert_eq!(report["actual_root_kind"], json!("native"));
                assert_eq!(report["actual_package"], Value::Null);
            } else {
                assert_eq!(report["actual_root_kind"], json!("luau"));
                assert_eq!(
                    report["actual_package"],
                    json!("heiko-default-root")
                );
            }
            assert!(report["counts"]["eligible"].as_u64().unwrap() > 0);
            assert!(report["distinct_actions"]["total"].as_u64().unwrap() > 0);
            reports.push(report);
        }

        // Desktop-only action `overlay:add_local_folder` is unique to the desktop layout.
        let native_actions = reports[0]["distinct_actions"]["actions"]
            .as_array()
            .unwrap();
        let desktop_only = native_actions
            .iter()
            .find(|item| item["semantic_action"] == "overlay:add_local_folder")
            .expect("expected desktop-only add_local_folder action");
        assert_eq!(desktop_only["viewports"], json!(["desktop"]));
        assert_eq!(desktop_only["status"], json!("checked"));

        // Compare native vs packaged roots: packaged layout surfaces its own
        // layout-unique actions and outcomes under `unique_to_root`.
        let comparison = compare_roots(&reports);
        let packaged_unique = comparison["unique_to_root"]["packaged"]
            .as_array()
            .expect("packaged unique_to_root list");
        assert!(
            !packaged_unique.is_empty(),
            "expected at least one layout-unique action on packaged root"
        );
        let sample = &packaged_unique[0];
        assert!(sample["semantic_action"].as_str().is_some());
        assert!(sample["status"].as_str().is_some());
        assert!(sample["exercised_effects"].as_array().is_some());
    }

    #[test]
    fn mutations_duplicate_selector_missing_check_weak_contract_and_retargeted_command()
     {
        let expected_root = ExpectedRoot {
            label: "native".into(),
            kind: "native",
            package: None,
            contribution: None,
            digest: None,
        };

        // 1. Duplicate a selector: `controls` counts 2, so it becomes `ambiguous`
        //    under `excluded` and surfaces in `missing_semantic_edges`.
        let dup_elements = json!([
            {"kind":"button","id":"ship-merge","text":"Merge"},
            {"kind":"button","id":"ship-merge","text":"Merge"},
            {"kind":"button","id":"nav-inbox","text":"Inbox"}
        ]);
        let found = controls(&dup_elements).unwrap();
        assert_eq!(found.get("ship-merge"), Some(&2));
        assert_eq!(found.get("nav-inbox"), Some(&1));

        let make_start =
            |screen: &str,
             mode: &str,
             edges: BTreeMap<String, Value>,
             excluded: BTreeMap<String, Value>| {
                json!({
                    "screen": screen,
                    "mode": mode,
                    "from": "PullRequest",
                    "actual_package": null,
                    "actual_root_kind": "native",
                    "actual_contribution": null,
                    "actual_digest": null,
                    "counts": {
                        "eligible": edges.len(),
                        "clicked": edges.len(),
                        "checked": 0,
                        "unmodeled": 0,
                        "failed": 0,
                        "excluded": excluded.len(),
                        "ambiguous": excluded.values().filter(|v| v["reason"] == "ambiguous").count(),
                        "offscreen": 0,
                        "occluded": 0,
                    },
                    "excluded": excluded,
                    "edges": edges,
                })
            };

        let checked_nav = json!({
            "eligibility": "eligible",
            "semantic_action": "route:inbox_waiting",
            "target_class": "route",
            "to": "Inbox { done: false, item: None }",
            "events": [],
            "reads": [],
            "changed": true,
            "layout": null,
            "contract": "route",
            "contract_strength": "payload_or_state",
            "error": null,
            "desktop_actions": [],
            "copies": 0,
            "exercised_effects": {
                "kinds": ["route_change", "dom_change"],
                "route_changed": true,
                "dom_changed": true,
                "commands": [],
                "plugin_reads": 0,
                "desktop_actions": [],
                "clipboard_writes": 0,
            },
        });
        let dup_excluded = json!({
            "reason": "ambiguous",
            "eligibility": "excluded",
            "semantic_action": "command:ship_merge",
            "target_class": "command",
        });
        let mut dup_rows = BTreeMap::new();
        for mode in VIEWPORTS {
            let mut edges = BTreeMap::new();
            edges.insert("nav-inbox".into(), checked_nav.clone());
            let mut excluded = BTreeMap::new();
            excluded.insert("ship-merge".into(), dup_excluded.clone());
            dup_rows.insert(
                ("pr-opened".into(), mode.into()),
                make_start("pr-opened", mode, edges, excluded),
            );
        }
        let dup_report =
            summarize_root(&expected_root, &dup_rows, &["pr-opened"]).unwrap();
        assert_eq!(dup_report["counts"]["ambiguous"], json!(2));
        assert_eq!(dup_report["counts"]["excluded"], json!(2));
        assert!(
            dup_report["missing_semantic_edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| {
                    m["semantic_action"] == "command:ship_merge"
                        && m["reason"] == "excluded_only"
                })
        );

        // 2. Remove the only check for a unique action: even with repeated sidebar
        //    actions checked across multiple starts, distinct_actions drops and
        //    missing_semantic_edges names the unmodeled unique action.
        let mut unmodeled_rows = BTreeMap::new();
        for screen in ["inbox", "active", "history"] {
            for mode in VIEWPORTS {
                let mut edges = BTreeMap::new();
                edges.insert("nav-inbox".into(), checked_nav.clone());
                if screen == "inbox" && mode == "desktop" {
                    edges.insert(
                        "issue-start-run".into(),
                        json!({
                            "eligibility": "eligible",
                            "semantic_action": "command:issue_start_run",
                            "target_class": "command",
                            "to": "Issue { issue: \"is-a\" }",
                            "events": ["NewRun"],
                            "reads": [],
                            "changed": false,
                            "layout": null,
                            "contract": null,
                            "contract_strength": "unmodeled",
                            "error": null,
                            "desktop_actions": [],
                            "copies": 0,
                            "exercised_effects": {
                                "kinds": ["command"],
                                "route_changed": false,
                                "dom_changed": false,
                                "commands": ["NewRun"],
                                "plugin_reads": 0,
                                "desktop_actions": [],
                                "clipboard_writes": 0,
                            },
                        }),
                    );
                }
                unmodeled_rows.insert(
                    (screen.into(), mode.into()),
                    make_start(screen, mode, edges, BTreeMap::new()),
                );
            }
        }
        let unmodeled_report = summarize_root(
            &expected_root,
            &unmodeled_rows,
            &["inbox", "active", "history"],
        )
        .unwrap();
        assert_eq!(unmodeled_report["counts"]["checked"], json!(6));
        assert_eq!(unmodeled_report["counts"]["unmodeled"], json!(1));
        assert_eq!(unmodeled_report["distinct_actions"]["checked"], json!(1));
        assert_eq!(unmodeled_report["distinct_actions"]["unmodeled"], json!(1));
        assert!(
            unmodeled_report["missing_semantic_edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| {
                    m["semantic_action"] == "command:issue_start_run"
                        && m["reason"] == "unmodeled"
                })
        );

        // 3. Replace a payload check with event-kind-only: visible in contract_strength.
        let page = json!("Workspace");
        let empty = json!([]);
        let valid_events = json!([{"SetRunWorkspaceExcluded":{"run":"a"}}]);
        let strong_transition = Transition {
            screen: "workspace",
            mode: "desktop",
            from: &page,
            to: &page,
            before: &empty,
            after: &empty,
            events: &valid_events,
        };
        assert_eq!(
            strong_transition
                .check_with_strength(
                    "ws-toggle-run-a",
                    &["SetRunWorkspaceExcluded"]
                )
                .unwrap(),
            Some(ContractCheck {
                kind: "command",
                strength: ContractStrength::PayloadOrState,
            })
        );
        // `ship-merge` in `contract()` is event-kind-only.
        let weak_transition = Transition {
            screen: "pr-opened",
            mode: "desktop",
            from: &page,
            to: &page,
            before: &empty,
            after: &empty,
            events: &json!(["MergePullRequest"]),
        };
        assert_eq!(
            weak_transition
                .check_with_strength("ship-merge", &["MergePullRequest"])
                .unwrap(),
            Some(ContractCheck {
                kind: "command",
                strength: ContractStrength::EventKindOnly,
            })
        );
        let mut weak_rows = BTreeMap::new();
        for mode in VIEWPORTS {
            let mut edges = BTreeMap::new();
            edges.insert(
                "ws-toggle-run-a".into(),
                json!({
                    "eligibility": "eligible",
                    "semantic_action": "command:ws_toggle_run_excluded",
                    "target_class": "command",
                    "to": "Workspace",
                    "events": ["SetRunWorkspaceExcluded"],
                    "reads": [],
                    "changed": false,
                    "layout": null,
                    "contract": "command",
                    "contract_strength": "event_kind_only",
                    "error": null,
                    "desktop_actions": [],
                    "copies": 0,
                    "exercised_effects": {
                        "kinds": ["command"],
                        "route_changed": false,
                        "dom_changed": false,
                        "commands": ["SetRunWorkspaceExcluded"],
                        "plugin_reads": 0,
                        "desktop_actions": [],
                        "clipboard_writes": 0,
                    },
                }),
            );
            weak_rows.insert(
                ("workspace".into(), mode.into()),
                make_start("workspace", mode, edges, BTreeMap::new()),
            );
        }
        let weak_report =
            summarize_root(&expected_root, &weak_rows, &["workspace"]).unwrap();
        assert_eq!(
            weak_report["counts"]["contract_strength"]["event_kind_only"],
            json!(2)
        );
        assert_eq!(
            weak_report["counts"]["contract_strength"]["payload_or_state"],
            json!(0)
        );
        assert_eq!(
            weak_report["distinct_actions"]["event_kind_only"],
            json!(1)
        );

        // 4. Retarget a command: contract check fails and report records failure.
        let retargeted_err = strong_transition
            .check_with_strength(
                "ws-toggle-run-b",
                &["SetRunWorkspaceExcluded"],
            )
            .unwrap_err();
        let mut failed_rows = BTreeMap::new();
        for mode in VIEWPORTS {
            let mut edges = BTreeMap::new();
            edges.insert(
                "ws-toggle-run-b".into(),
                json!({
                    "eligibility": "eligible",
                    "semantic_action": "command:ws_toggle_run_excluded",
                    "target_class": "command",
                    "to": "Workspace",
                    "events": ["SetRunWorkspaceExcluded"],
                    "reads": [],
                    "changed": false,
                    "layout": null,
                    "contract": null,
                    "contract_strength": "failed",
                    "error": retargeted_err,
                    "desktop_actions": [],
                    "copies": 0,
                    "exercised_effects": {
                        "kinds": ["command"],
                        "route_changed": false,
                        "dom_changed": false,
                        "commands": ["SetRunWorkspaceExcluded"],
                        "plugin_reads": 0,
                        "desktop_actions": [],
                        "clipboard_writes": 0,
                    },
                }),
            );
            failed_rows.insert(
                ("workspace".into(), mode.into()),
                make_start("workspace", mode, edges, BTreeMap::new()),
            );
        }
        let failed_report =
            summarize_root(&expected_root, &failed_rows, &["workspace"])
                .unwrap();
        assert_eq!(failed_report["counts"]["failed"], json!(2));
        assert_eq!(
            failed_report["counts"]["contract_strength"]["failed"],
            json!(2)
        );
        assert!(
            failed_report["missing_semantic_edges"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| {
                    m["semantic_action"] == "command:ws_toggle_run_excluded"
                        && m["reason"] == "failed"
                })
        );

        // 5. Never claim exhaustive workflow coverage from a one-click sweep.
        let mut bogus = weak_report;
        bogus["coverage_scope"]["exhaustive_workflows"] = json!(true);
        assert!(reconcile_root_report(&bogus).is_err());
    }
}
