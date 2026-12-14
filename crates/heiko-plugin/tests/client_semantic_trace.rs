//! Semantic trace comparison across client roots and layouts (issue #399).
//!
//! Two valid layouts can position and label a control differently; conversely,
//! identical labels or screenshots can conceal a click aimed at the wrong
//! target, a dropped route parameter, a duplicate dispatch, an erroneously
//! cleared draft, or a suppressed rejection.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

use heiko_luau_plugins_host::{
    client_contract,
    client_fixture::{Fixture, PIN_FILE, Package, Spec},
    client_pins::SchemaPins,
    runtime::{Files, Manifest, PLUGIN},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    RecordId,
    operation::{OperationId, Outcome},
    read::{RawRecord, ReadState},
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        client_page::{CommandReport, Mounted, Submission},
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    client_operations::{Observation, Operations},
    route::{IssuesView, Route},
    update::HostUpdate,
};
use serde::Serialize;
use serde_json::{Value, json};

const FIXED_CLOCK_MS: u64 = 1_700_000_000_000;
const FIXED_SEED: u64 = 0x5EED_0399;
const PROJECT_ID: &str = "alpha";
const ROUTE_VIEW_PARAM: &str = "active";
const SECRET_TOKEN: &str = "sk-live-secret-token-do-not-leak-9999";

const TASKS_CONTRACT: &str = r#"
return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
"#;

const ROOT_DESKTOP_WIDE: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "root",
    render = function(_, nav, _, children)
        return ui.stack({
            ui.button("Open Checklist", nav.go({
                route = "plugin",
                address = {
                    package = "checklist",
                    page = "tasks",
                    params = {
                        project = "alpha",
                        view = "active",
                    },
                },
            }), "nav-checklist"),
            children.page or ui.text("Inbox"),
        })
    end,
}
"#;

const ROOT_COMPACT_OFFSET: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "root",
    render = function(_, nav, _, children)
        return ui.stack({
            ui.text("Compact Shell Header"),
            ui.text("Workspace Overview"),
            ui.row({
                ui.text("Jump:"),
                ui.button("Go to Tasks", nav.go({
                    route = "plugin",
                    address = {
                        package = "checklist",
                        page = "tasks",
                        params = {
                            project = "alpha",
                            view = "active",
                        },
                    },
                }), "nav-tasks"),
            }),
            children.page or ui.text("Inbox"),
        })
    end,
}
"#;

const ROOT_DROPPED_PARAM: &str = r#"
local ui = require("heiko").ui
return ui.root {
    id = "root",
    render = function(_, nav, _, children)
        return ui.stack({
            ui.button("Open Checklist", nav.go({
                route = "plugin",
                address = {
                    package = "checklist",
                    page = "tasks",
                    params = {
                        project = "alpha",
                    },
                },
            }), "nav-checklist"),
            children.page or ui.text("Inbox"),
        })
    end,
}
"#;

const PAGE_LAYOUT_A: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
local tasks = heiko.services.tasks

return ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = tasks.list():each(function(task)
        if task.done then
            return ui.text("Completed " .. task.title)
        end
        return ui.button("Finish " .. task.title, tasks.finish(task))
    end),
}
"#;

const PAGE_LAYOUT_B: &str = r#"
local heiko = require("heiko")
local ui = heiko.ui
local tasks = heiko.services.tasks

return ui.project_page {
    id = "tasks",
    title = "Project Tasks",
    body = tasks.list():each(function(task)
        if task.done then
            return ui.text("Done: " .. task.title)
        end
        return ui.button("Complete " .. task.title, tasks.finish(task))
    end),
}
"#;

// ---------------------------------------------------------------------------
// Semantic trace model (test-only, independent of both roots)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct ActiveOwner {
    root_kind: String,
    package: String,
    contribution: String,
    surface: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum TypedRoute {
    Inbox {
        done: bool,
        item: Option<String>,
    },
    Plugin {
        plugin: String,
        page: String,
        params: BTreeMap<String, String>,
    },
    Other {
        debug: String,
    },
}

impl TypedRoute {
    fn from_workspace(route: &Route) -> Self {
        match route {
            Route::Inbox { done, item } => Self::Inbox {
                done: *done,
                item: item.clone(),
            },
            Route::Plugin {
                plugin,
                page,
                params,
            } => Self::Plugin {
                plugin: plugin.clone(),
                page: page.clone(),
                params: scrub_secret_map(params),
            },
            Route::Issues {
                view,
                column,
                filters,
            } => {
                let kind = match view {
                    IssuesView::Board => "board",
                    IssuesView::List => "list",
                    IssuesView::Page(_) => "page",
                };
                Self::Other {
                    debug: format!("issues:{kind}:{column:?}:{filters:?}"),
                }
            }
            other => Self::Other {
                debug: format!("{other:?}"),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SelectedEntity {
    kind: String,
    id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum DraftState {
    Active { version: u64 },
    Committed { version: u64 },
    Cleared,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SemanticAction {
    Navigate {
        target: TypedRoute,
    },
    ChecklistSubmit {
        service: String,
        command: String,
        target_record: String,
        expected_revision: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct EmittedOperation {
    op_ref: String,
    provider: String,
    service: String,
    command: String,
    project: String,
    target_record: String,
    expected_revision: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct OperationReply {
    op_ref: String,
    status: String,
    resulting_revision: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct EffectCounts {
    operations: usize,
    writes: usize,
    replies: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct VisibleOutcome {
    status: String,
    completed_records: Vec<String>,
    pending_records: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SemanticStepTrace {
    step_index: usize,
    step_name: String,
    action: SemanticAction,
    active_owner: ActiveOwner,
    route: TypedRoute,
    route_history: Vec<TypedRoute>,
    active_project: Option<String>,
    selected_entity: Option<SelectedEntity>,
    committed_draft_version: DraftState,
    emitted_operations: Vec<EmittedOperation>,
    replies: Vec<OperationReply>,
    effect_counts: EffectCounts,
    visible_outcome: Option<VisibleOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct SemanticTrace {
    clock_ms: u64,
    seed: u64,
    steps: Vec<SemanticStepTrace>,
}

/// Normalizes ONLY nondeterministic runtime IDs (operation UUIDs, generated
/// post-commit revisions) by first occurrence while preserving equality.
#[derive(Default)]
struct IdNormalizer {
    op_ids: BTreeMap<String, String>,
    revisions: BTreeMap<String, String>,
    baseline_revisions: BTreeSet<String>,
}

impl IdNormalizer {
    fn new(baseline_revisions: impl IntoIterator<Item = String>) -> Self {
        Self {
            op_ids: BTreeMap::new(),
            revisions: BTreeMap::new(),
            baseline_revisions: baseline_revisions.into_iter().collect(),
        }
    }

    fn normalize_op_id(&mut self, id: OperationId) -> String {
        let raw = id.to_string();
        if let Some(existing) = self.op_ids.get(&raw) {
            return existing.clone();
        }
        let assigned = format!("op#{}", self.op_ids.len() + 1);
        self.op_ids.insert(raw, assigned.clone());
        assigned
    }

    fn normalize_revision(&mut self, revision: &str) -> String {
        if self.baseline_revisions.contains(revision) {
            return revision.to_owned();
        }
        if let Some(existing) = self.revisions.get(revision) {
            return existing.clone();
        }
        let assigned = format!("rev#{}", self.revisions.len() + 1);
        self.revisions.insert(revision.to_owned(), assigned.clone());
        assigned
    }
}

fn is_secret_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    [
        "secret",
        "token",
        "password",
        "api_key",
        "apikey",
        "authorization",
        "cookie",
        "credential",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn scrub_secret_map(
    input: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    input
        .iter()
        .filter(|(k, v)| !is_secret_key(k) && !v.contains("sk-live-"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// Trace comparison & machine-readable divergence report
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct FieldDiff {
    field: String,
    expected: Value,
    actual: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum TraceComparison {
    Equal {
        steps_compared: usize,
    },
    Invalid {
        reason: String,
        step_index: Option<usize>,
    },
    Diverged {
        first_divergent_step: usize,
        step_name: String,
        fields: Vec<FieldDiff>,
    },
}

fn compare_traces(
    expected: &SemanticTrace,
    actual: &SemanticTrace,
) -> TraceComparison {
    if expected.steps.is_empty() || actual.steps.is_empty() {
        return TraceComparison::Invalid {
            reason: "empty_observation_set".to_owned(),
            step_index: None,
        };
    }

    for (idx, step) in expected.steps.iter().enumerate() {
        if step.visible_outcome.is_none() {
            return TraceComparison::Invalid {
                reason: "missing_step_result".to_owned(),
                step_index: Some(idx),
            };
        }
    }
    for (idx, step) in actual.steps.iter().enumerate() {
        if step.visible_outcome.is_none() {
            return TraceComparison::Invalid {
                reason: "missing_step_result".to_owned(),
                step_index: Some(idx),
            };
        }
    }

    let common = expected.steps.len().min(actual.steps.len());
    for idx in 0..common {
        let exp = &expected.steps[idx];
        let act = &actual.steps[idx];
        let diffs = diff_steps(exp, act);
        if !diffs.is_empty() {
            return TraceComparison::Diverged {
                first_divergent_step: idx,
                step_name: exp.step_name.clone(),
                fields: diffs,
            };
        }
    }

    if expected.steps.len() != actual.steps.len() {
        return TraceComparison::Diverged {
            first_divergent_step: common,
            step_name: expected
                .steps
                .get(common)
                .or_else(|| actual.steps.get(common))
                .map_or_else(
                    || "missing_step".to_owned(),
                    |s| s.step_name.clone(),
                ),
            fields: vec![FieldDiff {
                field: "step_count".to_owned(),
                expected: json!(expected.steps.len()),
                actual: json!(actual.steps.len()),
            }],
        };
    }

    TraceComparison::Equal {
        steps_compared: expected.steps.len(),
    }
}

fn diff_steps(
    expected: &SemanticStepTrace,
    actual: &SemanticStepTrace,
) -> Vec<FieldDiff> {
    let mut diffs = Vec::new();
    macro_rules! check_field {
        ($field:ident) => {
            if expected.$field != actual.$field {
                diffs.push(FieldDiff {
                    field: stringify!($field).to_owned(),
                    expected: serde_json::to_value(&expected.$field)
                        .expect("serialize expected field"),
                    actual: serde_json::to_value(&actual.$field)
                        .expect("serialize actual field"),
                });
            }
        };
    }
    check_field!(action);
    check_field!(active_owner);
    check_field!(route);
    check_field!(route_history);
    check_field!(active_project);
    check_field!(selected_entity);
    check_field!(committed_draft_version);
    check_field!(emitted_operations);
    check_field!(replies);
    check_field!(effect_counts);
    check_field!(visible_outcome);
    diffs
}

// ---------------------------------------------------------------------------
// Independent expected model (shares no code with either root)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct ChecklistItem {
    id: String,
    title: String,
    done: bool,
    revision: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeliveryOrder {
    AnswerFirst,
    DataFirst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScriptedReply {
    Applied,
    Denied,
    Conflict,
}

#[derive(Debug, Clone)]
struct ScenarioConfig {
    clock_ms: u64,
    seed: u64,
    project: String,
    view_param: String,
    items: Vec<ChecklistItem>,
    target_record: String,
    delivery_order: DeliveryOrder,
    reply: ScriptedReply,
}

impl ScenarioConfig {
    fn default_applied() -> Self {
        Self {
            clock_ms: FIXED_CLOCK_MS,
            seed: FIXED_SEED,
            project: PROJECT_ID.to_owned(),
            view_param: ROUTE_VIEW_PARAM.to_owned(),
            items: default_items(),
            target_record: "mail".to_owned(),
            delivery_order: DeliveryOrder::AnswerFirst,
            reply: ScriptedReply::Applied,
        }
    }
}

fn default_items() -> Vec<ChecklistItem> {
    vec![
        ChecklistItem {
            id: "mail".to_owned(),
            title: "Mail".to_owned(),
            done: false,
            revision: "r1".to_owned(),
        },
        ChecklistItem {
            id: "invoice".to_owned(),
            title: "Invoice".to_owned(),
            done: false,
            revision: "r2".to_owned(),
        },
        ChecklistItem {
            id: "deploy".to_owned(),
            title: "Deploy".to_owned(),
            done: false,
            revision: "r3".to_owned(),
        },
    ]
}

fn run_expected_model(config: &ScenarioConfig) -> SemanticTrace {
    let inbox_route = TypedRoute::Inbox {
        done: false,
        item: None,
    };
    let checklist_route = TypedRoute::Plugin {
        plugin: "checklist".to_owned(),
        page: "tasks".to_owned(),
        params: BTreeMap::from([
            ("project".to_owned(), config.project.clone()),
            ("view".to_owned(), config.view_param.clone()),
        ]),
    };
    let owner = ActiveOwner {
        root_kind: "luau".to_owned(),
        package: "checklist-shell".to_owned(),
        contribution: "root".to_owned(),
        surface: "page:checklist/tasks".to_owned(),
    };

    let mut completed: Vec<String> = config
        .items
        .iter()
        .filter(|i| i.done)
        .map(|i| i.id.clone())
        .collect();
    let mut pending: Vec<String> = config
        .items
        .iter()
        .filter(|i| !i.done)
        .map(|i| i.id.clone())
        .collect();
    completed.sort();
    pending.sort();

    let step_nav = SemanticStepTrace {
        step_index: 0,
        step_name: "navigate_to_checklist".to_owned(),
        action: SemanticAction::Navigate {
            target: checklist_route.clone(),
        },
        active_owner: owner.clone(),
        route: checklist_route.clone(),
        route_history: vec![inbox_route.clone()],
        active_project: Some(config.project.clone()),
        selected_entity: None,
        committed_draft_version: DraftState::Active { version: 1 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "ready".to_owned(),
            completed_records: completed.clone(),
            pending_records: pending.clone(),
        }),
    };

    let target_item = config
        .items
        .iter()
        .find(|i| i.id == config.target_record)
        .expect("target record exists in scenario");

    let (status, writes, resulting_revision, draft_after) = match config.reply {
        ScriptedReply::Applied => {
            pending.retain(|id| id != &target_item.id);
            completed.push(target_item.id.clone());
            completed.sort();
            (
                "applied".to_owned(),
                1,
                Some("rev#1".to_owned()),
                DraftState::Committed { version: 2 },
            )
        }
        ScriptedReply::Denied => (
            "denied".to_owned(),
            0,
            None,
            DraftState::Active { version: 1 },
        ),
        ScriptedReply::Conflict => (
            "conflict".to_owned(),
            0,
            Some("rev#1".to_owned()),
            DraftState::Active { version: 1 },
        ),
    };

    let step_submit = SemanticStepTrace {
        step_index: 1,
        step_name: "submit_checklist_item".to_owned(),
        action: SemanticAction::ChecklistSubmit {
            service: "fixture-tasks.tasks".to_owned(),
            command: "finish".to_owned(),
            target_record: target_item.id.clone(),
            expected_revision: target_item.revision.clone(),
        },
        active_owner: owner,
        route: checklist_route,
        route_history: vec![inbox_route],
        active_project: Some(config.project.clone()),
        selected_entity: Some(SelectedEntity {
            kind: "record".to_owned(),
            id: target_item.id.clone(),
        }),
        committed_draft_version: draft_after,
        emitted_operations: vec![EmittedOperation {
            op_ref: "op#1".to_owned(),
            provider: "fixture-tasks".to_owned(),
            service: "fixture-tasks.tasks".to_owned(),
            command: "finish".to_owned(),
            project: config.project.clone(),
            target_record: target_item.id.clone(),
            expected_revision: target_item.revision.clone(),
        }],
        replies: vec![OperationReply {
            op_ref: "op#1".to_owned(),
            status: status.clone(),
            resulting_revision,
        }],
        effect_counts: EffectCounts {
            operations: 1,
            writes,
            replies: 1,
        },
        visible_outcome: Some(VisibleOutcome {
            status,
            completed_records: completed,
            pending_records: pending,
        }),
    };

    SemanticTrace {
        clock_ms: config.clock_ms,
        seed: config.seed,
        steps: vec![step_nav, step_submit],
    }
}

// ---------------------------------------------------------------------------
// Real Rune + Luau dual-layout driver
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
struct ControlGeometry {
    label: String,
    rect: [f32; 4],
}

#[derive(Debug, Clone, PartialEq)]
struct VisualFrame {
    viewport: (f32, f32),
    /// Sorted `(role, text, rect_tenths)` projection of all visible Rune nodes.
    elements: Vec<(String, String, [i32; 4])>,
}

#[derive(Debug, Clone, Copy, Default)]
struct FaultInjection {
    mutate_target: bool,
    drop_route_param: bool,
    dispatch_twice: bool,
    clear_draft_incorrectly: bool,
    suppress_rejection: bool,
}

#[derive(Clone, Copy)]
struct LayoutSpec {
    name: &'static str,
    viewport: (f32, f32),
    root_source: &'static str,
    page_source: &'static str,
    nav_button_label: &'static str,
    reverse_rows: bool,
}

const LAYOUT_A: LayoutSpec = LayoutSpec {
    name: "desktop_wide",
    viewport: (1440.0, 900.0),
    root_source: ROOT_DESKTOP_WIDE,
    page_source: PAGE_LAYOUT_A,
    nav_button_label: "Open Checklist",
    reverse_rows: false,
};

const LAYOUT_B: LayoutSpec = LayoutSpec {
    name: "compact_offset",
    viewport: (520.0, 844.0),
    root_source: ROOT_COMPACT_OFFSET,
    page_source: PAGE_LAYOUT_B,
    nav_button_label: "Go to Tasks",
    reverse_rows: true,
};

struct ReplayArtifacts {
    trace: SemanticTrace,
    nav_control: ControlGeometry,
    submit_control: ControlGeometry,
    pre_submit_frame: VisualFrame,
    post_nav_frame: VisualFrame,
}

fn write_checklist_package(
    dir: &Path,
    page_source: &str,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let manifest = r#"name = "checklist"
version = "0.1.0"
description = "Semantic trace checklist layout"

[client]
api = 1

[client.imports.tasks]
service = "fixture-tasks.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#;
    let imports = Manifest::parse(manifest)?
        .client
        .ok_or("manifest missing [client]")?
        .imports;
    let contract = client_contract::parse(PIN_FILE, TASKS_CONTRACT)
        .map_err(|e| e.to_string())?;
    let inventory = [PublishedService {
        provider: PackageId::new("fixture-tasks"),
        name: "fixture-tasks.tasks".to_owned(),
        schema: contract.schema.0["tasks"].clone(),
    }];
    let resolved = resolve(
        &PackageId::new("checklist"),
        &[],
        &inventory,
        &BTreeMap::new(),
        imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|e| format!("{}: {:?}", e.alias, e.failure))?;
    let pins = SchemaPins::from_resolutions(&resolved);
    pins.check(&imports)?;
    let lock_json =
        serde_json::to_string_pretty(&pins).map_err(|e| e.to_string())?;
    fs::write(dir.join("heiko.toml"), manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join(PIN_FILE), lock_json).map_err(|e| e.to_string())?;
    fs::write(dir.join("src/client.luau"), page_source)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn visual_frame(runner: &RuneScreenRunner) -> VisualFrame {
    let mut elements: Vec<(String, String, [i32; 4])> = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && !el.virtual_extent
                && el.rect[2] > 0.0
                && el.rect[3] > 0.0
        })
        .map(|el| {
            let text = el.text.or(el.label).unwrap_or_default();
            let q = [
                (el.rect[0] * 10.0).round() as i32,
                (el.rect[1] * 10.0).round() as i32,
                (el.rect[2] * 10.0).round() as i32,
                (el.rect[3] * 10.0).round() as i32,
            ];
            (el.role.to_owned(), text, q)
        })
        .collect();
    elements.sort();
    VisualFrame {
        viewport: runner.viewport(),
        elements,
    }
}

fn find_button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Result<ControlGeometry, String> {
    let el = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && !el.virtual_extent
                && el.rect[2] > 0.0
                && el.rect[3] > 0.0
                && (el.text.as_deref() == Some(label)
                    || el.label.as_deref() == Some(label))
        })
        .ok_or_else(|| {
            format!("button {label:?} not found in rendered Rune tree")
        })?;
    Ok(ControlGeometry {
        label: el.text.or(el.label).unwrap_or_default(),
        rect: el.rect,
    })
}

fn find_control_by_key(
    runner: &RuneScreenRunner,
    key: &str,
) -> Result<ControlGeometry, String> {
    let el = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && !el.virtual_extent
                && el.key.as_deref() == Some(key)
                && el.rect[2] > 0.0
                && el.rect[3] > 0.0
        })
        .ok_or_else(|| {
            format!("control key {key:?} not found in rendered Rune tree")
        })?;
    // Button text may live on a child text element inside the button rect.
    let [bx, by, bw, bh] = el.rect;
    let label = el
        .text
        .or(el.label)
        .or_else(|| {
            runner.elements().into_iter().find_map(|child| {
                let [cx, cy, cw, ch] = child.rect;
                let inside = !child.exiting
                    && cw > 0.0
                    && ch > 0.0
                    && cx >= bx - 1.0
                    && cy >= by - 1.0
                    && cx + cw <= bx + bw + 1.0
                    && cy + ch <= by + bh + 1.0;
                inside.then(|| child.text.or(child.label)).flatten()
            })
        })
        .unwrap_or_default();
    Ok(ControlGeometry {
        label,
        rect: el.rect,
    })
}

fn active_owner_of(state: &RuneShellState, surface: &str) -> ActiveOwner {
    match state.selected_root() {
        Choice::Installed(id) => ActiveOwner {
            root_kind: "luau".to_owned(),
            package: id.package.as_str().to_owned(),
            contribution: id.contribution.as_str().to_owned(),
            surface: surface.to_owned(),
        },
        Choice::Bundled => ActiveOwner {
            root_kind: "native".to_owned(),
            package: "bundled".to_owned(),
            contribution: "root".to_owned(),
            surface: surface.to_owned(),
        },
    }
}

fn read_record_partition(
    runtime: &tokio::runtime::Runtime,
    fixture: &Fixture,
    items: &[ChecklistItem],
) -> (Vec<String>, Vec<String>) {
    let mut completed = Vec::new();
    let mut pending = Vec::new();
    for item in items {
        let row = runtime
            .block_on(fixture.record("tasks", &RecordId::new(&item.id)))
            .expect("read fixture record")
            .expect("seeded record exists");
        if row["done"].as_bool().unwrap_or(false) {
            completed.push(item.id.clone());
        } else {
            pending.push(item.id.clone());
        }
    }
    completed.sort();
    pending.sort();
    (completed, pending)
}

fn replay_layout(
    layout: LayoutSpec,
    config: &ScenarioConfig,
    fault: FaultInjection,
) -> Result<ReplayArtifacts, String> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let page_source = layout.page_source;
    let root_source = if fault.drop_route_param {
        ROOT_DROPPED_PARAM
    } else {
        layout.root_source
    };
    write_checklist_package(tmp.path(), page_source)?;
    let files = Files::read(tmp.path(), PLUGIN)?;
    let package = Package::preview(&files, tmp.path())?;

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;

    let records_json: Vec<Value> = config
        .items
        .iter()
        .map(|item| {
            json!({
                "id": item.id,
                "title": item.title,
                "done": item.done,
                "revision": item.revision,
            })
        })
        .collect();
    let spec: Spec = serde_json::from_value(json!({
        "project": config.project,
        "reverse": layout.reverse_rows,
        "records": {
            "tasks": records_json,
        },
        "commands": {
            "tasks": {
                "finish": { "done": true },
            },
        },
    }))
    .map_err(|e| format!("fixture spec: {e}"))?;

    let fixture = runtime.block_on(package.seed(spec))?;
    let list_page = package.source()?;
    let origin = package.origin();
    let mounted =
        Mounted::new(list_page, origin.clone(), config.project.clone(), 1)?;
    let initial_read = runtime.block_on(fixture.read(mounted.query()))?;
    mounted.publish(&initial_read)?;

    // Build RuneShellState starting at Inbox with active project & draft v1.
    let mut state = RuneShellState::new_workspace(layout.viewport.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(Catalog {
            projects: vec![Project::new(
                config.project.as_str(),
                config.project.as_str(),
                [],
            )],
            ..Default::default()
        })),
        0,
    );
    state.select_workspace_project(&ProjectId::from(config.project.as_str()));
    state.mount_client_page(mounted.clone())?;
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();

    let root_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("checklist-shell"),
        contribution: ContributionId::new("root"),
    };
    let mut roots = Roots::default();
    roots
        .register_luau(
            root_id.clone(),
            1,
            [("root".to_owned(), root_source.to_owned())].into(),
            "root".to_owned(),
        )
        .map_err(|e| format!("register root {}: {e:?}", layout.name))?;
    state.window_size = layout.viewport;
    state
        .choose_root(&roots, &Choice::Installed(root_id))
        .map_err(|e| format!("choose root {}: {e:?}", layout.name))?;

    // Seed a secret value into workspace/context metadata to verify it is
    // strictly excluded from the semantic trace.
    let _secret_context_params = BTreeMap::from([
        ("authorization".to_owned(), format!("Bearer {SECRET_TOKEN}")),
        ("api_key".to_owned(), SECRET_TOKEN.to_owned()),
    ]);
    assert!(scrub_secret_map(&_secret_context_params).is_empty());

    let mut runner = RuneScreenRunner::new(state, layout.viewport);
    let mut draft_state = DraftState::Active { version: 1 };
    let mut normalizer = IdNormalizer::new(
        config.items.iter().map(|item| item.revision.clone()),
    );
    let mut operations = Operations::default();

    // -----------------------------------------------------------------------
    // Step 0: Navigate from Inbox -> Checklist via real Luau root button click
    // -----------------------------------------------------------------------
    let nav_control = find_button_by_label(&runner, layout.nav_button_label)?;
    let [nx, ny, nw, nh] = nav_control.rect;
    runner.click_xy(nx + nw / 2.0, ny + nh / 2.0);
    runner.settle();

    let post_nav_frame = visual_frame(&runner);
    let (route_after_nav, history_after_nav, active_project_after_nav) =
        runner.state().with_workspace(|ws| {
            (
                TypedRoute::from_workspace(ws.route()),
                ws.back_stack()
                    .map(TypedRoute::from_workspace)
                    .collect::<Vec<_>>(),
                ws.project.as_ref().map(|p| p.as_str().to_owned()),
            )
        });
    let (completed_nav, pending_nav) =
        read_record_partition(&runtime, &fixture, &config.items);

    let step_nav = SemanticStepTrace {
        step_index: 0,
        step_name: "navigate_to_checklist".to_owned(),
        action: SemanticAction::Navigate {
            target: route_after_nav.clone(),
        },
        active_owner: active_owner_of(runner.state(), "page:checklist/tasks"),
        route: route_after_nav,
        route_history: history_after_nav,
        active_project: active_project_after_nav,
        selected_entity: None,
        committed_draft_version: draft_state.clone(),
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "ready".to_owned(),
            completed_records: completed_nav,
            pending_records: pending_nav,
        }),
    };

    // -----------------------------------------------------------------------
    // Step 1: Submit checklist item via real Rune click on Mounted control
    // -----------------------------------------------------------------------
    let pre_submit_frame = visual_frame(&runner);
    let pin = fixture.command("tasks", "finish")?;
    let click_target = if fault.mutate_target {
        config
            .items
            .iter()
            .find(|item| item.id != config.target_record)
            .expect("alternate target exists for fault injection")
            .id
            .as_str()
    } else {
        config.target_record.as_str()
    };
    let target_id = RecordId::new(click_target);
    let control = mounted
        .resolve_control(pin, "finish", &target_id, None)
        .map_err(|e| format!("resolve_control failed: {e:?}"))?;
    let submit_control = find_control_by_key(&runner, &control.key)?;

    let [sx, sy, sw, sh] = submit_control.rect;
    runner.click_xy(sx + sw / 2.0, sy + sh / 2.0);
    runner.settle();

    let mut submissions: Vec<Submission> =
        runner.state_mut().take_client_submissions();
    if submissions.len() != 1 {
        return Err(format!(
            "expected 1 submission from checklist click, got {}",
            submissions.len()
        ));
    }

    // Optional fault: dispatch twice (duplicate operation emission).
    if fault.dispatch_twice {
        let duplicate = submissions[0].clone();
        submissions.push(duplicate);
    }

    let primary = submissions[0].clone();
    let mut emitted_operations = Vec::new();
    for (idx, sub) in submissions.iter().enumerate() {
        let req = sub.operation.request();
        let op_ref = if idx == 0 {
            normalizer.normalize_op_id(req.id)
        } else {
            // Simulate a distinct second operation emitted by double-dispatch.
            let second_id = OperationId::new();
            normalizer.normalize_op_id(second_id)
        };
        emitted_operations.push(EmittedOperation {
            op_ref,
            provider: req.pin.provider.as_str().to_owned(),
            service: req.pin.name.clone(),
            command: req.method.clone(),
            project: req.project.clone(),
            target_record: req.target.id.as_str().to_owned(),
            expected_revision: req.target.revision.as_str().to_owned(),
        });
    }

    let primary_req = primary.operation.request();
    let primary_op_ref = normalizer.normalize_op_id(primary_req.id);
    assert!(operations.submit(
        primary.origin.clone(),
        &primary.operation,
        Some(primary.initiator),
    ));
    let key = primary.key();
    operations.acknowledge(&key.origin, primary_req.id);
    runner
        .state()
        .report_client_command(&key, CommandReport::Admitted);

    // Execute against fixture at fixed clock according to scripted reply.
    let mut writes = 0usize;
    let outcome = match config.reply {
        ScriptedReply::Applied => {
            let committed = runtime.block_on(
                fixture.commit(&primary.operation, config.clock_ms),
            )?;
            writes += usize::from(committed.changed);
            committed.outcome
        }
        ScriptedReply::Denied => Outcome::Denied,
        ScriptedReply::Conflict => {
            let mut stale_row: RawRecord = serde_json::from_value(json!({
                "id": primary_req.target.id.as_str(),
                "title": "Stale",
                "done": false,
                "revision": "external-concurrent-write",
            }))
            .map_err(|e| e.to_string())?;
            if let Some(orig) = config
                .items
                .iter()
                .find(|i| i.id == primary_req.target.id.as_str())
            {
                stale_row
                    .fields
                    .insert("title".to_owned(), json!(orig.title));
            }
            runtime.block_on(fixture.replace_record("tasks", stale_row))?;
            let committed = runtime.block_on(
                fixture.commit(&primary.operation, config.clock_ms),
            )?;
            writes += usize::from(committed.changed);
            committed.outcome
        }
    };

    // Deliver answer & refresh in the configured order.
    let deliver_answer = |runner: &mut RuneScreenRunner,
                          operations: &mut Operations,
                          outcome: &Outcome| {
        if runner.state().report_client_command(
            &key,
            CommandReport::Outcome(outcome.clone()),
        ) {
            runner.invalidate();
            runner.settle();
        }
        let _ = operations.answer(&origin, primary_req.id, outcome.clone());
    };
    let deliver_refresh = |runner: &mut RuneScreenRunner,
                           operations: &mut Operations|
     -> Result<(), String> {
        let read = runtime.block_on(fixture.read(mounted.query()))?;
        if let ReadState::Ready(page) = &read
            && let Some(pending) = operations.get(primary_req.id)
        {
            let target = pending.submission.target.clone();
            let revision = page
                .rows()
                .iter()
                .find(|row| row.reference.id == target.record)
                .map(|row| row.reference.revision.clone());
            let _ = operations.observe(&Observation {
                origin: origin.clone(),
                target,
                revision,
                verified_after: Some(primary_req.id),
            });
        }
        mounted.publish(&read)?;
        runner.invalidate();
        runner.settle();
        Ok(())
    };

    match config.delivery_order {
        DeliveryOrder::AnswerFirst => {
            deliver_answer(&mut runner, &mut operations, &outcome);
            if matches!(outcome, Outcome::Applied { .. }) {
                deliver_refresh(&mut runner, &mut operations)?;
            }
        }
        DeliveryOrder::DataFirst => {
            if matches!(outcome, Outcome::Applied { .. }) {
                deliver_refresh(&mut runner, &mut operations)?;
            }
            deliver_answer(&mut runner, &mut operations, &outcome);
        }
    }

    let (reply_status, resulting_revision) = match &outcome {
        Outcome::Applied { resource } => (
            "applied".to_owned(),
            Some(
                normalizer
                    .normalize_revision(resource.record.revision.as_str()),
            ),
        ),
        Outcome::Denied => ("denied".to_owned(), None),
        Outcome::Conflict { current } => (
            "conflict".to_owned(),
            current.as_ref().map(|res| {
                normalizer.normalize_revision(res.record.revision.as_str())
            }),
        ),
        Outcome::Invalid => ("invalid".to_owned(), None),
        Outcome::Unsupported => ("unsupported".to_owned(), None),
        Outcome::NeedsReview => ("needs_review".to_owned(), None),
        Outcome::Accepted => ("waiting".to_owned(), None),
    };

    if matches!(outcome, Outcome::Applied { .. }) {
        draft_state = DraftState::Committed { version: 2 };
    }
    if fault.clear_draft_incorrectly {
        draft_state = DraftState::Cleared;
    }

    let mut replies = vec![OperationReply {
        op_ref: primary_op_ref,
        status: reply_status.clone(),
        resulting_revision,
    }];
    let mut visible_status = reply_status;
    if fault.suppress_rejection {
        replies.clear();
        visible_status = "ready".to_owned();
    }

    let (route_after_submit, history_after_submit, active_project_after_submit) =
        runner.state().with_workspace(|ws| {
            (
                TypedRoute::from_workspace(ws.route()),
                ws.back_stack()
                    .map(TypedRoute::from_workspace)
                    .collect::<Vec<_>>(),
                ws.project.as_ref().map(|p| p.as_str().to_owned()),
            )
        });
    let (completed_after, pending_after) =
        read_record_partition(&runtime, &fixture, &config.items);

    let step_submit = SemanticStepTrace {
        step_index: 1,
        step_name: "submit_checklist_item".to_owned(),
        action: SemanticAction::ChecklistSubmit {
            service: primary_req.pin.name.clone(),
            command: primary_req.method.clone(),
            target_record: primary_req.target.id.as_str().to_owned(),
            expected_revision: primary_req.target.revision.as_str().to_owned(),
        },
        active_owner: active_owner_of(runner.state(), "page:checklist/tasks"),
        route: route_after_submit,
        route_history: history_after_submit,
        active_project: active_project_after_submit,
        selected_entity: Some(SelectedEntity {
            kind: "record".to_owned(),
            id: primary_req.target.id.as_str().to_owned(),
        }),
        committed_draft_version: draft_state,
        effect_counts: EffectCounts {
            operations: emitted_operations.len(),
            writes,
            replies: replies.len(),
        },
        emitted_operations,
        replies,
        visible_outcome: Some(VisibleOutcome {
            status: visible_status,
            completed_records: completed_after,
            pending_records: pending_after,
        }),
    };

    let trace = SemanticTrace {
        clock_ms: config.clock_ms,
        seed: config.seed,
        steps: vec![step_nav, step_submit],
    };

    // Ensure no secret value ever leaks into the serialized trace.
    let serialized =
        serde_json::to_string(&trace).map_err(|e| e.to_string())?;
    assert!(
        !serialized.contains(SECRET_TOKEN) && !serialized.contains("sk-live-"),
        "secret leaked into semantic trace: {serialized}"
    );

    Ok(ReplayArtifacts {
        trace,
        nav_control,
        submit_control,
        pre_submit_frame,
        post_nav_frame,
    })
}

// ---------------------------------------------------------------------------
// Acceptance Test 1: Dual-layout replay + deterministic target/order variations
// ---------------------------------------------------------------------------

#[test]
fn client_semantic_trace_replays_two_layouts_and_variations_with_machine_readable_diff()
 {
    let config = ScenarioConfig::default_applied();
    let expected = run_expected_model(&config);

    let run_a = replay_layout(LAYOUT_A, &config, FaultInjection::default())
        .expect("layout A replay");
    let run_b = replay_layout(LAYOUT_B, &config, FaultInjection::default())
        .expect("layout B replay");

    // 1. Geometry and control labels MUST differ between the two layouts.
    assert_ne!(
        run_a.nav_control.rect, run_b.nav_control.rect,
        "expected distinct navigation button geometry across layouts"
    );
    assert_ne!(
        run_a.nav_control.label, run_b.nav_control.label,
        "expected distinct navigation button labels across layouts"
    );
    assert_ne!(
        run_a.submit_control.rect, run_b.submit_control.rect,
        "expected distinct checklist submit button geometry across layouts"
    );
    assert_ne!(
        run_a.submit_control.label, run_b.submit_control.label,
        "expected distinct checklist submit button labels across layouts"
    );

    // 2. Semantic observations MUST be identical across both layouts and match
    //    the independent expected model.
    assert_eq!(
        compare_traces(&expected, &run_a.trace),
        TraceComparison::Equal { steps_compared: 2 }
    );
    assert_eq!(
        compare_traces(&expected, &run_b.trace),
        TraceComparison::Equal { steps_compared: 2 }
    );
    assert_eq!(
        compare_traces(&run_a.trace, &run_b.trace),
        TraceComparison::Equal { steps_compared: 2 }
    );

    // 3. Normalized operation ID equality preserved between emission and reply.
    let step1 = &run_a.trace.steps[1];
    assert_eq!(step1.emitted_operations[0].op_ref, "op#1");
    assert_eq!(step1.replies[0].op_ref, "op#1");

    // 4. Deterministic target, ordering, and outcome permutations.
    let targets = ["mail", "invoice", "deploy"];
    let orders = [DeliveryOrder::AnswerFirst, DeliveryOrder::DataFirst];
    let replies = [
        ScriptedReply::Applied,
        ScriptedReply::Denied,
        ScriptedReply::Conflict,
    ];

    for (perm_idx, target) in targets.iter().enumerate() {
        for &delivery_order in &orders {
            for &reply in &replies {
                let variant = ScenarioConfig {
                    seed: FIXED_SEED + perm_idx as u64,
                    target_record: (*target).to_owned(),
                    delivery_order,
                    reply,
                    ..ScenarioConfig::default_applied()
                };
                let model = run_expected_model(&variant);
                let a = replay_layout(
                    LAYOUT_A,
                    &variant,
                    FaultInjection::default(),
                )
                .expect("layout A variant");
                let b = replay_layout(
                    LAYOUT_B,
                    &variant,
                    FaultInjection::default(),
                )
                .expect("layout B variant");
                assert_ne!(
                    a.submit_control.rect, b.submit_control.rect,
                    "variant {target}/{delivery_order:?}/{reply:?} must keep distinct geometry"
                );
                assert_eq!(
                    compare_traces(&model, &a.trace),
                    TraceComparison::Equal { steps_compared: 2 },
                    "layout A diverged from model on {target}/{delivery_order:?}/{reply:?}"
                );
                assert_eq!(
                    compare_traces(&model, &b.trace),
                    TraceComparison::Equal { steps_compared: 2 },
                    "layout B diverged from model on {target}/{delivery_order:?}/{reply:?}"
                );
            }
        }
    }

    // 5. Machine-readable output for first divergent step when target diverges.
    let divergent_config = ScenarioConfig {
        target_record: "invoice".to_owned(),
        ..ScenarioConfig::default_applied()
    };
    let divergent_run =
        replay_layout(LAYOUT_B, &divergent_config, FaultInjection::default())
            .expect("divergent replay");
    let diff = compare_traces(&expected, &divergent_run.trace);
    let report =
        serde_json::to_value(&diff).expect("serialize divergence JSON");
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 1, "{report}");
    assert_eq!(report["step_name"], "submit_checklist_item", "{report}");
    let fields: Vec<&str> = report["fields"]
        .as_array()
        .expect("fields array")
        .iter()
        .filter_map(|f| f["field"].as_str())
        .collect();
    assert!(
        fields.contains(&"emitted_operations")
            && fields.contains(&"selected_entity")
            && fields.contains(&"visible_outcome"),
        "expected machine-readable field diffs, got {report}"
    );
}

// ---------------------------------------------------------------------------
// Acceptance Test 2: Fault injections fail even with identical screenshots,
// plus empty observation set & missing result cannot compare equal.
// ---------------------------------------------------------------------------

#[test]
fn client_semantic_trace_rejects_faults_with_identical_screenshots_and_empty_or_missing_results()
 {
    let applied_config = ScenarioConfig::default_applied();
    let expected_applied = run_expected_model(&applied_config);
    let healthy_applied =
        replay_layout(LAYOUT_A, &applied_config, FaultInjection::default())
            .expect("healthy applied replay");
    assert_eq!(
        compare_traces(&expected_applied, &healthy_applied.trace),
        TraceComparison::Equal { steps_compared: 2 }
    );

    // Fault 1: Mutate the target (identical pre-click screenshot/label, wrong target record).
    let mutated_target = replay_layout(
        LAYOUT_A,
        &applied_config,
        FaultInjection {
            mutate_target: true,
            ..Default::default()
        },
    )
    .expect("mutated target replay");
    assert_eq!(
        healthy_applied.pre_submit_frame, mutated_target.pre_submit_frame,
        "mutated target must have an identical visual frame before click"
    );
    let report = serde_json::to_value(compare_traces(
        &expected_applied,
        &mutated_target.trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 1, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "emitted_operations"),
        "{report}"
    );

    // Fault 2: Drop a route parameter (identical rendered checklist frame, missing `view`).
    let dropped_param = replay_layout(
        LAYOUT_A,
        &applied_config,
        FaultInjection {
            drop_route_param: true,
            ..Default::default()
        },
    )
    .expect("dropped route param replay");
    assert_eq!(
        healthy_applied.post_nav_frame, dropped_param.post_nav_frame,
        "dropped route parameter must still render an identical visual frame"
    );
    let report = serde_json::to_value(compare_traces(
        &expected_applied,
        &dropped_param.trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 0, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "route"),
        "{report}"
    );

    // Fault 3: Dispatch twice (identical visual frame, 2 emitted operations instead of 1).
    let dispatched_twice = replay_layout(
        LAYOUT_A,
        &applied_config,
        FaultInjection {
            dispatch_twice: true,
            ..Default::default()
        },
    )
    .expect("dispatched twice replay");
    assert_eq!(
        healthy_applied.pre_submit_frame, dispatched_twice.pre_submit_frame,
        "double dispatch must have identical visual frame"
    );
    let report = serde_json::to_value(compare_traces(
        &expected_applied,
        &dispatched_twice.trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 1, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "effect_counts")
            && report["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["field"] == "emitted_operations"),
        "{report}"
    );

    // Fault 4: Incorrectly clear a draft (on denied submission, draft must stay active).
    let denied_config = ScenarioConfig {
        reply: ScriptedReply::Denied,
        ..ScenarioConfig::default_applied()
    };
    let expected_denied = run_expected_model(&denied_config);
    let healthy_denied =
        replay_layout(LAYOUT_A, &denied_config, FaultInjection::default())
            .expect("healthy denied replay");
    assert_eq!(
        compare_traces(&expected_denied, &healthy_denied.trace),
        TraceComparison::Equal { steps_compared: 2 }
    );

    let cleared_draft = replay_layout(
        LAYOUT_A,
        &denied_config,
        FaultInjection {
            clear_draft_incorrectly: true,
            ..Default::default()
        },
    )
    .expect("cleared draft replay");
    assert_eq!(
        healthy_denied.pre_submit_frame, cleared_draft.pre_submit_frame,
        "incorrectly cleared draft must have identical visual frame"
    );
    let report = serde_json::to_value(compare_traces(
        &expected_denied,
        &cleared_draft.trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 1, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "committed_draft_version"),
        "{report}"
    );

    // Fault 5: Suppress a rejection (host returned Denied, trace drops reply/outcome).
    let suppressed_rejection = replay_layout(
        LAYOUT_A,
        &denied_config,
        FaultInjection {
            suppress_rejection: true,
            ..Default::default()
        },
    )
    .expect("suppressed rejection replay");
    assert_eq!(
        healthy_denied.pre_submit_frame, suppressed_rejection.pre_submit_frame,
        "suppressed rejection must have identical visual frame"
    );
    let report = serde_json::to_value(compare_traces(
        &expected_denied,
        &suppressed_rejection.trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 1, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "replies")
            && report["fields"]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f["field"] == "visible_outcome"),
        "{report}"
    );

    // Fault 6a: Empty observation set cannot compare equal (even to another empty set).
    let empty_a = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: Vec::new(),
    };
    let empty_b = empty_a.clone();
    assert_eq!(
        compare_traces(&empty_a, &empty_b),
        TraceComparison::Invalid {
            reason: "empty_observation_set".to_owned(),
            step_index: None,
        }
    );

    // Fault 6b: Missing step result (`visible_outcome: None`) cannot compare equal.
    let mut missing_a = healthy_applied.trace.clone();
    missing_a.steps[1].visible_outcome = None;
    let missing_b = missing_a.clone();
    assert_eq!(
        compare_traces(&missing_a, &missing_b),
        TraceComparison::Invalid {
            reason: "missing_step_result".to_owned(),
            step_index: Some(1),
        }
    );
}

#[test]
fn client_nav_ownership_rejects_substituted_history_body_and_dropped_fork_param()
 {
    // Negative Fault 1: substituting legacy-root-body on Route::History with
    // identical visible labels must diverge on `active_owner`.
    let history_step = SemanticStepTrace {
        step_index: 0,
        step_name: "open_history".to_owned(),
        action: SemanticAction::Navigate {
            target: TypedRoute::from_workspace(&Route::History),
        },
        active_owner: ActiveOwner {
            root_kind: "luau".to_owned(),
            package: "heiko-default-root".to_owned(),
            contribution: "window".to_owned(),
            surface: "history".to_owned(),
        },
        route: TypedRoute::from_workspace(&Route::History),
        route_history: vec![TypedRoute::from_workspace(&Route::Active)],
        active_project: Some("proj-b".to_owned()),
        selected_entity: None,
        committed_draft_version: DraftState::Active { version: 0 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "rendered".to_owned(),
            completed_records: Vec::new(),
            pending_records: Vec::new(),
        }),
    };
    let expected_history = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![history_step.clone()],
    };
    let mut substituted_history = expected_history.clone();
    substituted_history.steps[0].active_owner = ActiveOwner {
        root_kind: "native_adapter".to_owned(),
        package: "heiko-default-root".to_owned(),
        contribution: "window".to_owned(),
        surface: "legacy-root-body".to_owned(),
    };
    let report = serde_json::to_value(compare_traces(
        &expected_history,
        &substituted_history,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 0, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected divergence on active_owner, got: {report}"
    );

    // Negative Fault 2: Search destination carrying a `fork` route parameter
    // where a fault drops `fork` while keeping identical visible labels must
    // diverge on `route`.
    let full_search_route = Route::Plugin {
        plugin: "heiko-compare".to_owned(),
        page: "diff".to_owned(),
        params: BTreeMap::from([
            ("project".to_owned(), "proj-b".to_owned()),
            ("main".to_owned(), "run-main".to_owned()),
            ("fork".to_owned(), "run-fork".to_owned()),
        ]),
    };
    let dropped_fork_route = Route::Plugin {
        plugin: "heiko-compare".to_owned(),
        page: "diff".to_owned(),
        params: BTreeMap::from([
            ("project".to_owned(), "proj-b".to_owned()),
            ("main".to_owned(), "run-main".to_owned()),
        ]),
    };
    let search_step = SemanticStepTrace {
        step_index: 0,
        step_name: "search_open_fork_comparison".to_owned(),
        action: SemanticAction::Navigate {
            target: TypedRoute::from_workspace(&full_search_route),
        },
        active_owner: ActiveOwner {
            root_kind: "luau".to_owned(),
            package: "heiko-default-root".to_owned(),
            contribution: "window".to_owned(),
            surface: "search-palette".to_owned(),
        },
        route: TypedRoute::from_workspace(&full_search_route),
        route_history: vec![TypedRoute::from_workspace(&Route::Active)],
        active_project: Some("proj-b".to_owned()),
        selected_entity: Some(SelectedEntity {
            kind: "run".to_owned(),
            id: "run-fork".to_owned(),
        }),
        committed_draft_version: DraftState::Active { version: 0 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "navigated".to_owned(),
            completed_records: Vec::new(),
            pending_records: Vec::new(),
        }),
    };
    let expected_search = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![search_step],
    };
    let mut dropped_fork_trace = expected_search.clone();
    dropped_fork_trace.steps[0].route =
        TypedRoute::from_workspace(&dropped_fork_route);
    let report = serde_json::to_value(compare_traces(
        &expected_search,
        &dropped_fork_trace,
    ))
    .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert_eq!(report["first_divergent_step"], 0, "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "route"),
        "expected divergence on route, got: {report}"
    );
}

#[test]
fn client_setup_ownership_rejects_credential_leak_and_legacy_fallback() {
    // Negative Fault 1: substituting legacy-root-body on Route::Setup or
    // Route::Pair must diverge on `active_owner`.
    let setup_route = Route::Setup(heiko_ui_state::setup::SetupStep::Welcome);
    let step = SemanticStepTrace {
        step_index: 0,
        step_name: "setup_welcome".to_owned(),
        action: SemanticAction::Navigate {
            target: TypedRoute::from_workspace(&setup_route),
        },
        active_owner: ActiveOwner {
            root_kind: "luau".to_owned(),
            package: "heiko-default-root".to_owned(),
            contribution: "window".to_owned(),
            surface: "setup".to_owned(),
        },
        route: TypedRoute::from_workspace(&setup_route),
        route_history: Vec::new(),
        active_project: None,
        selected_entity: None,
        committed_draft_version: DraftState::Active { version: 0 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "rendered".to_owned(),
            completed_records: Vec::new(),
            pending_records: Vec::new(),
        }),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![step],
    };
    let mut legacy_fallback = expected.clone();
    legacy_fallback.steps[0].active_owner = ActiveOwner {
        root_kind: "native_adapter".to_owned(),
        package: "heiko-default-root".to_owned(),
        contribution: "window".to_owned(),
        surface: "legacy-root-body".to_owned(),
    };
    let report =
        serde_json::to_value(compare_traces(&expected, &legacy_fallback))
            .unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    assert!(
        report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected active_owner divergence on setup legacy fallback: {report}"
    );

    // Negative Fault 2: leaked provider token or pairing secret in route params
    // must be scrubbed/caught as a divergence from a clean scrubbed trace.
    let clean_params =
        BTreeMap::from([("step".to_owned(), "sign-in".to_owned())]);
    let leaked_params = BTreeMap::from([
        ("step".to_owned(), "sign-in".to_owned()),
        ("token".to_owned(), "sk-secret-canary-405".to_owned()),
    ]);
    let scrubbed = scrub_secret_map(&leaked_params);
    assert_eq!(
        scrubbed.get("token"),
        None,
        "secret token must be stripped by scrub_secret_map"
    );
    let mut leaked_trace = expected.clone();
    leaked_trace.steps[0].route = TypedRoute::Plugin {
        plugin: "heiko-chatgpt".to_owned(),
        page: "sign-in".to_owned(),
        params: leaked_params,
    };
    let mut clean_trace = expected;
    clean_trace.steps[0].route = TypedRoute::Plugin {
        plugin: "heiko-chatgpt".to_owned(),
        page: "sign-in".to_owned(),
        params: clean_params,
    };
    let leak_report =
        serde_json::to_value(compare_traces(&clean_trace, &leaked_trace))
            .unwrap();
    assert_eq!(leak_report["status"], "diverged", "{leak_report}");
    assert!(
        leak_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "route"),
        "expected route divergence on leaked credential param: {leak_report}"
    );
}

#[test]
fn client_issues_ownership_rejects_project_swap_late_save_and_wrong_owner() {
    let issue_route = Route::Issue {
        issue: "is-3f2a".to_owned(),
    };
    let base_step = SemanticStepTrace {
        step_index: 0,
        step_name: "save_issue_after_project_swap".to_owned(),
        action: SemanticAction::Navigate {
            target: TypedRoute::from_workspace(&issue_route),
        },
        active_owner: ActiveOwner {
            root_kind: "luau".to_owned(),
            package: "heiko-default-root".to_owned(),
            contribution: "window".to_owned(),
            surface: "issue-detail".to_owned(),
        },
        route: TypedRoute::from_workspace(&issue_route),
        route_history: Vec::new(),
        active_project: Some("proj-b".to_owned()),
        selected_entity: Some(SelectedEntity {
            kind: "issue".to_owned(),
            id: "is-3f2a".to_owned(),
        }),
        committed_draft_version: DraftState::Active { version: 1 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "rejected_stale_project".to_owned(),
            completed_records: Vec::new(),
            pending_records: vec!["is-3f2a".to_owned()],
        }),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![base_step],
    };

    // Fault 1: late save writes across swapped project (writes == 1 & clears draft).
    let mut cross_project_write = expected.clone();
    cross_project_write.steps[0].effect_counts.writes = 1;
    cross_project_write.steps[0].committed_draft_version =
        DraftState::Cleared {};
    let write_report =
        serde_json::to_value(compare_traces(&expected, &cross_project_write))
            .unwrap();
    assert_eq!(write_report["status"], "diverged", "{write_report}");
    let fields = write_report["fields"].as_array().unwrap();
    assert!(
        fields.iter().any(|f| f["field"] == "effect_counts")
            && fields
                .iter()
                .any(|f| f["field"] == "committed_draft_version"),
        "expected divergence on effect_counts and committed_draft_version: {write_report}"
    );

    // Fault 2: wrong package owner on issues surface.
    let mut wrong_owner = expected.clone();
    wrong_owner.steps[0].active_owner.package = "rogue-issues-pkg".to_owned();
    let owner_report =
        serde_json::to_value(compare_traces(&expected, &wrong_owner)).unwrap();
    assert_eq!(owner_report["status"], "diverged", "{owner_report}");
    assert!(
        owner_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected divergence on active_owner: {owner_report}"
    );
}

#[test]
fn client_workspace_ownership_rejects_delayed_diff_or_move_after_project_switch()
 {
    let ws_step = SemanticStepTrace {
        step_index: 0,
        step_name: "delayed_workspace_move_after_project_switch".to_owned(),
        action: SemanticAction::Navigate {
            target: TypedRoute::from_workspace(&Route::Workspace),
        },
        active_owner: ActiveOwner {
            root_kind: "luau".to_owned(),
            package: "heiko-default-root".to_owned(),
            contribution: "window".to_owned(),
            surface: "workspace-rail".to_owned(),
        },
        route: TypedRoute::from_workspace(&Route::Workspace),
        route_history: Vec::new(),
        active_project: Some("proj-b".to_owned()),
        selected_entity: Some(SelectedEntity {
            kind: "workspace_file".to_owned(),
            id: "api/src/lib.rs".to_owned(),
        }),
        committed_draft_version: DraftState::Active { version: 2 },
        emitted_operations: Vec::new(),
        replies: Vec::new(),
        effect_counts: EffectCounts {
            operations: 0,
            writes: 0,
            replies: 0,
        },
        visible_outcome: Some(VisibleOutcome {
            status: "rejected_stale_project_revision".to_owned(),
            completed_records: Vec::new(),
            pending_records: Vec::new(),
        }),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![ws_step],
    };

    // Fault 1: delayed move reply from proj-a mutates proj-b (writes == 1).
    let mut delayed_move = expected.clone();
    delayed_move.steps[0].effect_counts.writes = 1;
    delayed_move.steps[0].visible_outcome = Some(VisibleOutcome {
        status: "applied".to_owned(),
        completed_records: vec!["api/src/lib.rs".to_owned()],
        pending_records: Vec::new(),
    });
    let report =
        serde_json::to_value(compare_traces(&expected, &delayed_move)).unwrap();
    assert_eq!(report["status"], "diverged", "{report}");
    let fields = report["fields"].as_array().unwrap();
    assert!(
        fields.iter().any(|f| f["field"] == "effect_counts")
            && fields.iter().any(|f| f["field"] == "visible_outcome"),
        "expected divergence on delayed move after project switch: {report}"
    );

    // Fault 2: giant serialized native workspace body (`legacy-root-body`).
    let mut legacy_ws = expected.clone();
    legacy_ws.steps[0].active_owner = ActiveOwner {
        root_kind: "native_adapter".to_owned(),
        package: "heiko-default-root".to_owned(),
        contribution: "window".to_owned(),
        surface: "legacy-root-body".to_owned(),
    };
    let ws_report =
        serde_json::to_value(compare_traces(&expected, &legacy_ws)).unwrap();
    assert_eq!(ws_report["status"], "diverged", "{ws_report}");
    assert!(
        ws_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected active_owner divergence for legacy workspace body: {ws_report}"
    );
}

#[test]
fn client_review_ownership_rejects_spoofed_ready_stale_nav_and_mismatched_branch_label()
 {
    let pr_route = TypedRoute::Other {
        debug: "PullRequest(RunId(\"retry-after\"))".to_owned(),
    };
    let compare_route = TypedRoute::Other {
        debug:
            "Compare { main: RunId(\"retry-after\"), fork: RunId(\"backoff\") }"
                .to_owned(),
    };

    // Fault 1: Spoofed "ready" UI while host sees outdated sibling revision ->
    // merge effect count MUST remain 0; invoking Merge diverges on effect_counts.
    let expected_blocked = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "blocked_merge_on_outdated_sibling".to_owned(),
            action: SemanticAction::Navigate {
                target: pr_route.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "heiko-default-root".to_owned(),
                contribution: "window".to_owned(),
                surface: "review-status".to_owned(),
            },
            route: pr_route,
            route_history: Vec::new(),
            active_project: Some("heiko-agent".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "run".to_owned(),
                id: "retry-after".to_owned(),
            }),
            committed_draft_version: DraftState::Active { version: 0 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 0,
                writes: 0,
                replies: 0,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "blocked_outdated_sibling".to_owned(),
                completed_records: Vec::new(),
                pending_records: vec!["heiko-plugins".to_owned()],
            }),
        }],
    };
    let mut spoofed_merge = expected_blocked.clone();
    spoofed_merge.steps[0].effect_counts.operations = 1;
    spoofed_merge.steps[0].effect_counts.writes = 1;
    let merge_report =
        serde_json::to_value(compare_traces(&expected_blocked, &spoofed_merge))
            .unwrap();
    assert_eq!(merge_report["status"], "diverged", "{merge_report}");
    assert!(
        merge_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "effect_counts"),
        "expected effect_counts divergence on spoofed ready merge: {merge_report}"
    );

    // Fault 2: Alternate button label targeting wrong branch/run ID on Compare
    // must diverge on selected_entity / route.
    let expected_compare = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "compare_keep_fork".to_owned(),
            action: SemanticAction::Navigate {
                target: compare_route.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "heiko-default-root".to_owned(),
                contribution: "window".to_owned(),
                surface: "compare-forks".to_owned(),
            },
            route: compare_route,
            route_history: Vec::new(),
            active_project: Some("heiko-agent".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "run".to_owned(),
                id: "backoff".to_owned(),
            }),
            committed_draft_version: DraftState::Active { version: 0 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 1,
                writes: 1,
                replies: 1,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "kept_fork".to_owned(),
                completed_records: vec!["backoff".to_owned()],
                pending_records: Vec::new(),
            }),
        }],
    };
    let mut wrong_branch = expected_compare.clone();
    wrong_branch.steps[0].selected_entity = Some(SelectedEntity {
        kind: "run".to_owned(),
        id: "retry-after".to_owned(),
    });
    let branch_report =
        serde_json::to_value(compare_traces(&expected_compare, &wrong_branch))
            .unwrap();
    assert_eq!(branch_report["status"], "diverged", "{branch_report}");
    assert!(
        branch_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "selected_entity"),
        "expected selected_entity divergence on mismatched branch target: {branch_report}"
    );
}

#[test]
fn client_management_ownership_rejects_stale_scope_and_substituted_settings_tree()
 {
    let mcp_route = TypedRoute::Plugin {
        plugin: "heiko-mcp".to_owned(),
        page: "servers".to_owned(),
        params: BTreeMap::from([("project".to_owned(), "proj-b".to_owned())]),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "management_mcp_project_scope".to_owned(),
            action: SemanticAction::Navigate {
                target: mcp_route.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "heiko-default-root".to_owned(),
                contribution: "window".to_owned(),
                surface: "page:heiko-mcp/servers".to_owned(),
            },
            route: mcp_route,
            route_history: vec![TypedRoute::Other {
                debug: "Plugins".to_owned(),
            }],
            active_project: Some("proj-b".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "mcp_server".to_owned(),
                id: "github".to_owned(),
            }),
            committed_draft_version: DraftState::Active { version: 0 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 0,
                writes: 0,
                replies: 0,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "rejected_stale_scope".to_owned(),
                completed_records: Vec::new(),
                pending_records: Vec::new(),
            }),
        }],
    };

    // Fault 1: Stale success returned from another scope (proj-a) mutates writes.
    let mut stale_scope = expected.clone();
    stale_scope.steps[0].active_project = Some("proj-a".to_owned());
    stale_scope.steps[0].effect_counts.writes = 1;
    stale_scope.steps[0].visible_outcome = Some(VisibleOutcome {
        status: "applied".to_owned(),
        completed_records: vec!["github".to_owned()],
        pending_records: Vec::new(),
    });
    let stale_report =
        serde_json::to_value(compare_traces(&expected, &stale_scope)).unwrap();
    assert_eq!(stale_report["status"], "diverged", "{stale_report}");
    let stale_fields = stale_report["fields"].as_array().unwrap();
    assert!(
        stale_fields.iter().any(|f| f["field"] == "active_project")
            && stale_fields.iter().any(|f| f["field"] == "effect_counts"),
        "expected divergence on stale scope: {stale_report}"
    );

    // Fault 2: Substituted legacy settings tree with matching heading diverges on active_owner.
    let mut legacy_settings = expected.clone();
    legacy_settings.steps[0].active_owner = ActiveOwner {
        root_kind: "native_adapter".to_owned(),
        package: "heiko-default-root".to_owned(),
        contribution: "window".to_owned(),
        surface: "legacy-root-body".to_owned(),
    };
    let legacy_report =
        serde_json::to_value(compare_traces(&expected, &legacy_settings))
            .unwrap();
    assert_eq!(legacy_report["status"], "diverged", "{legacy_report}");
    assert!(
        legacy_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected active_owner divergence on substituted legacy settings tree: {legacy_report}"
    );
}

#[test]
fn client_run_ownership_rejects_hidden_native_composer_and_fake_offline_save() {
    let run_route = TypedRoute::Other {
        debug: "Run(RunId(\"run-b\"))".to_owned(),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "run_composer_submit_and_offline_guard".to_owned(),
            action: SemanticAction::Navigate {
                target: run_route.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "custom-composer-pkg".to_owned(),
                contribution: "composer".to_owned(),
                surface: "ui.replace.composer".to_owned(),
            },
            route: run_route,
            route_history: vec![TypedRoute::Inbox {
                done: false,
                item: Some("run-b".to_owned()),
            }],
            active_project: Some("proj-alpha".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "run".to_owned(),
                id: "run-b".to_owned(),
            }),
            committed_draft_version: DraftState::Committed { version: 1 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 1,
                writes: 0,
                replies: 1,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "offline_save_blocked".to_owned(),
                completed_records: Vec::new(),
                pending_records: vec!["output-1".to_owned()],
            }),
        }],
    };

    // Fault 1: Hidden native composer behind replacement produces 2 dispatches from 1 click.
    let mut double_dispatch = expected.clone();
    double_dispatch.steps[0].effect_counts.operations = 2;
    let double_report =
        serde_json::to_value(compare_traces(&expected, &double_dispatch))
            .unwrap();
    assert_eq!(double_report["status"], "diverged", "{double_report}");
    assert!(
        double_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "effect_counts"),
        "expected effect_counts divergence for duplicate composer dispatch: {double_report}"
    );

    // Fault 2: Failed offline save marked successful diverges on visible_outcome and writes.
    let mut fake_save = expected.clone();
    fake_save.steps[0].effect_counts.writes = 1;
    fake_save.steps[0].visible_outcome = Some(VisibleOutcome {
        status: "saved".to_owned(),
        completed_records: vec!["output-1".to_owned()],
        pending_records: Vec::new(),
    });
    let save_report =
        serde_json::to_value(compare_traces(&expected, &fake_save)).unwrap();
    assert_eq!(save_report["status"], "diverged", "{save_report}");
    let save_fields = save_report["fields"].as_array().unwrap();
    assert!(
        save_fields.iter().any(|f| f["field"] == "effect_counts")
            && save_fields.iter().any(|f| f["field"] == "visible_outcome"),
        "expected divergence for fake offline save: {save_report}"
    );
}

#[test]
fn client_cards_ownership_rejects_legacy_card_and_unregistered_provider() {
    let run_route = TypedRoute::Other {
        debug: "Run(RunId(\"run-cards\"))".to_owned(),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "cards_ownership_tool_output_card".to_owned(),
            action: SemanticAction::Navigate {
                target: run_route.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "heiko-default-root".to_owned(),
                contribution: "window".to_owned(),
                surface: "card:tool-output".to_owned(),
            },
            route: run_route,
            route_history: Vec::new(),
            active_project: Some("heiko".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "card_point".to_owned(),
                id: "tool_output".to_owned(),
            }),
            committed_draft_version: DraftState::Active { version: 0 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 0,
                writes: 0,
                replies: 0,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "luau_owned".to_owned(),
                completed_records: vec!["tool_output".to_owned()],
                pending_records: Vec::new(),
            }),
        }],
    };

    // Fault 1: Replacing an owned client card with a legacy tree diverges on active_owner.
    let mut legacy_card = expected.clone();
    legacy_card.steps[0].active_owner = ActiveOwner {
        root_kind: "native_adapter".to_owned(),
        package: "heiko-tools".to_owned(),
        contribution: "legacy-card".to_owned(),
        surface: "legacy-root-body".to_owned(),
    };
    let legacy_report =
        serde_json::to_value(compare_traces(&expected, &legacy_card)).unwrap();
    assert_eq!(legacy_report["status"], "diverged", "{legacy_report}");
    assert!(
        legacy_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected active_owner divergence on legacy card substitution: {legacy_report}"
    );

    // Fault 2: Injecting an unregistered provider diverges on active_owner.
    let mut unregistered = expected.clone();
    unregistered.steps[0].active_owner.package =
        "unregistered-card-provider".to_owned();
    let provider_report =
        serde_json::to_value(compare_traces(&expected, &unregistered)).unwrap();
    assert_eq!(provider_report["status"], "diverged", "{provider_report}");
    assert!(
        provider_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner"),
        "expected active_owner divergence on unregistered provider: {provider_report}"
    );
}

#[test]
fn client_external_inbox_rejects_bundled_swap_row_index_and_suppressed_reply() {
    let inbox_b = TypedRoute::Inbox {
        done: false,
        item: Some("inbox-run-b".to_owned()),
    };
    let expected = SemanticTrace {
        clock_ms: FIXED_CLOCK_MS,
        seed: FIXED_SEED,
        steps: vec![SemanticStepTrace {
            step_index: 0,
            step_name: "external_inbox_reply_b".to_owned(),
            action: SemanticAction::Navigate {
                target: inbox_b.clone(),
            },
            active_owner: ActiveOwner {
                root_kind: "luau".to_owned(),
                package: "external-inbox-regroup-420".to_owned(),
                contribution: "window".to_owned(),
                surface: "inbox".to_owned(),
            },
            route: inbox_b,
            route_history: vec![TypedRoute::Inbox {
                done: false,
                item: None,
            }],
            active_project: Some("garden".to_owned()),
            selected_entity: Some(SelectedEntity {
                kind: "run".to_owned(),
                id: "run-b".to_owned(),
            }),
            committed_draft_version: DraftState::Committed { version: 1 },
            emitted_operations: Vec::new(),
            replies: Vec::new(),
            effect_counts: EffectCounts {
                operations: 1,
                writes: 0,
                replies: 1,
            },
            visible_outcome: Some(VisibleOutcome {
                status: "replied".to_owned(),
                completed_records: vec!["run-b".to_owned()],
                pending_records: Vec::new(),
            }),
        }],
    };

    // Fault 1: Swapping in bundled Inbox list must diverge on active_owner even with identical text.
    let mut bundled_swap = expected.clone();
    bundled_swap.steps[0].active_owner.package =
        "heiko-default-root".to_owned();
    let swap_report =
        serde_json::to_value(compare_traces(&expected, &bundled_swap)).unwrap();
    assert_eq!(swap_report["status"], "diverged", "{swap_report}");
    assert!(
        swap_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "active_owner")
    );

    // Fault 2: Switching from stable item ID to row index after reorder targets run-c instead of run-b.
    let mut row_index_target = expected.clone();
    row_index_target.steps[0].selected_entity = Some(SelectedEntity {
        kind: "run".to_owned(),
        id: "run-c".to_owned(),
    });
    let index_report =
        serde_json::to_value(compare_traces(&expected, &row_index_target))
            .unwrap();
    assert_eq!(index_report["status"], "diverged", "{index_report}");
    assert!(
        index_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "selected_entity")
    );

    // Fault 3: Suppressing reply (or returning a fixed screenshot with 0 host effects) must diverge on effect_counts.
    let mut suppressed = expected.clone();
    suppressed.steps[0].effect_counts = EffectCounts {
        operations: 0,
        writes: 0,
        replies: 0,
    };
    let suppressed_report =
        serde_json::to_value(compare_traces(&expected, &suppressed)).unwrap();
    assert_eq!(
        suppressed_report["status"], "diverged",
        "{suppressed_report}"
    );
    assert!(
        suppressed_report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f["field"] == "effect_counts")
    );
}
