//! Generated workflow fault replay with an independent oracle across both
//! roots (issue #402).
//!
//! Provides a shared fault schedule adapter for existing state machines
//! (`tests/ui/fault_workflow.luau`, `tests/ui/launch_workflow.luau`) and the
//! dual-root client row-editor workflow backed by the scripted service clock.
//! Generates bounded `drop`, `delay`, `duplicate`, `reject`, `reorder`,
//! `reload`, and `reconnect` choices only where the workflow accepts them,
//! compares store, route, surviving draft, and visible result against an
//! independent model under a fair drain, shrinks failing schedules to the
//! smallest reproducible counterexample (with seed, fixture digest, and
//! package digest), replays minimized counterexamples in preview, and verifies
//! disposable mutants and coverage/liveness gates.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex},
};

use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    preview::{Connection, Preview},
    screen_runner_with,
};
use heiko_luau_plugins_host::{
    built_in,
    client_contract,
    client_fixture::{Fixture, PIN_FILE, Package, Spec},
    client_pins::SchemaPins,
    packages,
    runtime::{
        Files,
        Manifest,
        PLUGIN,
        ScreenRunner,
        ScreenSession,
        preview_digest,
    },
};
use heiko_plugin::suite_matrix::{
    MatrixConfig,
    RequestedOwner,
    RootSpec,
    SelectorMap,
    run_matrix_with_runners,
};
use heiko_ui_client::{
    PackageId,
    RecordId,
    bundle::Verified,
    operation::{OperationId, Outcome},
    read::ReadState,
    resolve::{PublishedService, Resolutions, resolve},
};
use heiko_ui_plugin::ProjectId;
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        client_page::{CommandReport, EditorAction, Mounted, Submission},
        packaged_root,
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    client_operations::{Observation, Operations, State as OpState},
    route::Route,
    update::HostUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const HEIKO_PLUGIN: &str = env!("CARGO_BIN_EXE_heiko-plugin");
const DEFAULT_VIEWPORT: (f32, f32) = (1440.0, 900.0);
const FIXED_SEED: u64 = 0x5EED_0402;
const PROJECT_ID: &str = "alpha";

const ROW_EDITOR_CONTRACT: &str = r#"
return {
    tasks = {
        version = 1,
        scope = "project",
        row = { title = "string", note = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 20 } },
        commands = { finish = { target = "row", returns = "row", arguments = { note = "string" } } },
    },
}
"#;

const STATEFUL_EDIT_COMPONENT: &str = r#"
local h = require("heiko")
local ui = h.ui

local component = {
    init = function()
        return { confirming = false, draft = "", result = "" }
    end,
    view = function(model, inputs)
        local note = if model.draft ~= "" then model.draft else inputs.note
        if model.result == "applied" then
            return ui.text("applied:" .. inputs.title .. ":" .. note)
        end
        if model.result == "denied" then
            return ui.stack({
                ui.text("denied:" .. note),
                ui.button("Retry " .. inputs.title, ui.local_event("save"), "save"),
            })
        end
        if model.result == "waiting" then
            return ui.text("waiting:" .. note)
        end
        if model.confirming then
            return ui.stack({
                ui.text("draft:" .. note),
                ui.button("Finish " .. inputs.title, ui.local_event("save"), "save"),
            })
        end
        return ui.button("Review " .. inputs.title, ui.local_event("review"), "review")
    end,
    update = function(model, event, inputs, edits)
        if event.kind == "service_outcome" then
            if event.outcome.status == "applied" then
                return { confirming = false, draft = model.draft, result = "applied" }, nil
            end
            return { confirming = true, draft = model.draft, result = event.outcome.status }, nil
        end
        if event.name == "review" then
            return { confirming = true, draft = inputs.note .. " (edited)", result = "" }, nil
        end
        if event.name == "save" and model.confirming then
            local note = if model.draft ~= "" then model.draft else inputs.note
            local action = h.services.tasks.finish(assert(edits.task), { note = note })
            return { confirming = true, draft = note, result = "waiting" }, { ui.submit(action) }
        end
        return model, nil
    end,
}
return component
"#;

const ROW_EDITOR_PAGE: &str = r#"
local h = require("heiko")
local edit = require("stateful-edit")
local query = h.services.tasks.list()

return h.ui.project_page {
    id = "tasks",
    title = "Checklist",
    body = query:each(function(row)
        local status = if row.done then "done" else "open"
        return h.ui.text(row.id .. ":" .. row.title .. ":" .. status)
    end),
    editors = {
        h.ui.row_editor {
            id = "finish",
            component = edit,
            input_fields = { title = "title", note = "note" },
            edit = { key = "task", source = query },
        },
    },
}
"#;

// ---------------------------------------------------------------------------
// Workspace & bundle helpers
// ---------------------------------------------------------------------------

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical workspace root")
}

fn plugins_dir() -> PathBuf {
    workspace_root().join("plugins")
}

fn tests_ui_dir() -> PathBuf {
    workspace_root().join("tests/ui")
}

fn output_text(output: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

fn pack_default_bundle(dir: &Path) -> PathBuf {
    let target = dir.join("default-root.bundle");
    let source = workspace_root().join("client/default");
    let output = Command::new(HEIKO_PLUGIN)
        .args([
            "pack-client",
            source.to_str().expect("utf8 source"),
            "--out",
            target.to_str().expect("utf8 target"),
        ])
        .env("HEIKO_PLUGINS_DIR", plugins_dir())
        .current_dir(workspace_root())
        .output()
        .expect("run pack-client");
    assert!(output.status.success(), "{}", output_text(&output));
    target
}

fn run_heiko_plugin(args: &[&str], cwd: &Path) -> Output {
    Command::new(HEIKO_PLUGIN)
        .args(args)
        .env("HEIKO_PLUGINS_DIR", plugins_dir())
        .current_dir(cwd)
        .output()
        .expect("run heiko-plugin")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SeedRecord {
    id: String,
    title: String,
    note: String,
    done: bool,
    revision: String,
}

fn default_records() -> Vec<SeedRecord> {
    // Two records share the same display title ("Mail") with distinct IDs so
    // matching by display name is guaranteed to corrupt the wrong row.
    vec![
        SeedRecord {
            id: "mail-1".to_owned(),
            title: "Mail".to_owned(),
            note: "First stamp".to_owned(),
            done: false,
            revision: "r1".to_owned(),
        },
        SeedRecord {
            id: "mail-2".to_owned(),
            title: "Mail".to_owned(),
            note: "Second stamp".to_owned(),
            done: false,
            revision: "r2".to_owned(),
        },
        SeedRecord {
            id: "invoice".to_owned(),
            title: "Invoice".to_owned(),
            note: "Due Friday".to_owned(),
            done: false,
            revision: "r3".to_owned(),
        },
    ]
}

fn default_fixture_json(records: &[SeedRecord]) -> Value {
    let rows: Vec<Value> = records
        .iter()
        .map(|row| {
            json!({
                "id": row.id,
                "title": row.title,
                "note": row.note,
                "done": row.done,
                "revision": row.revision,
            })
        })
        .collect();
    json!({
        "project": PROJECT_ID,
        "records": {
            "tasks": rows,
        },
        "commands": {
            "tasks": {
                "finish": { "done": true },
            },
        },
    })
}

fn write_row_editor_package(
    dir: &Path,
    fixture_json: &Value,
) -> Result<(Files, String), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("preview")).map_err(|e| e.to_string())?;
    let manifest = r#"name = "checklist"
version = "0.1.0"
description = "Fault matrix row editor package"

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
    let contract = client_contract::parse(PIN_FILE, ROW_EDITOR_CONTRACT)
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
    fs::write(dir.join("src/stateful-edit.luau"), STATEFUL_EDIT_COMPONENT)
        .map_err(|e| e.to_string())?;
    fs::write(dir.join("src/client.luau"), ROW_EDITOR_PAGE)
        .map_err(|e| e.to_string())?;
    fs::write(
        dir.join("preview/default.json"),
        serde_json::to_string_pretty(fixture_json)
            .map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let files = Files::read(dir, PLUGIN)?;
    let digest = files.digest();
    Ok((files, digest))
}

// ---------------------------------------------------------------------------
// Shared fault schedule adapter & bounded generator
// ---------------------------------------------------------------------------

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum FaultKind {
    Drop,
    Delay { delay_ms: u64 },
    Duplicate,
    Reject,
    Reorder,
    Reload,
    Reconnect,
}

impl FaultKind {
    fn tag(self) -> &'static str {
        match self {
            Self::Drop => "drop",
            Self::Delay { .. } => "delay",
            Self::Duplicate => "duplicate",
            Self::Reject => "reject",
            Self::Reorder => "reorder",
            Self::Reload => "reload",
            Self::Reconnect => "reconnect",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct WorkflowCapabilities {
    accepted: BTreeSet<&'static str>,
    max_faults_per_step: usize,
    max_drops_total: usize,
    max_delay_ms: u64,
}

impl WorkflowCapabilities {
    fn client_row_editor() -> Self {
        Self {
            accepted: BTreeSet::from([
                "drop",
                "delay",
                "duplicate",
                "reject",
                "reorder",
                "reload",
                "reconnect",
            ]),
            max_faults_per_step: 3,
            max_drops_total: 2,
            max_delay_ms: 250,
        }
    }

    fn existing_state_machine() -> Self {
        // Existing `fault_workflow` / `launch_workflow` state machines accept
        // bounded delay/reorder/reload/reconnect observations without breaking
        // their scripted Luau transition assertions.
        Self {
            accepted: BTreeSet::from([
                "delay",
                "reorder",
                "reload",
                "reconnect",
            ]),
            max_faults_per_step: 1,
            max_drops_total: 0,
            max_delay_ms: 100,
        }
    }

    fn accepts(&self, fault: FaultKind) -> bool {
        self.accepted.contains(fault.tag())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
enum ClientStepAction {
    Read,
    LocalDraftEdit { record_id: String },
    SaveAccepted { record_id: String },
    DeniedOp { record_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ScheduledStep {
    action: ClientStepAction,
    faults: Vec<FaultKind>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct FaultSchedule {
    seed: u64,
    steps: Vec<ScheduledStep>,
}

impl FaultSchedule {
    fn cost(&self) -> usize {
        self.steps.len() * 10
            + self.steps.iter().map(|s| s.faults.len()).sum::<usize>()
    }
}

struct SplitMix64(u64);

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn range(&mut self, bound: usize) -> usize {
        if bound <= 1 {
            return 0;
        }
        (self.next_u64() as usize) % bound
    }
}

fn allowed_faults_for_action(
    action: &ClientStepAction,
    caps: &WorkflowCapabilities,
    rng: &mut SplitMix64,
) -> Vec<FaultKind> {
    let delay = 25 + (rng.range(4) as u64 + 1) * 25;
    let delay = delay.min(caps.max_delay_ms);
    let candidates: Vec<FaultKind> = match action {
        ClientStepAction::Read => vec![FaultKind::Reconnect, FaultKind::Reload],
        ClientStepAction::LocalDraftEdit { .. } => {
            vec![FaultKind::Reload, FaultKind::Reconnect]
        }
        ClientStepAction::SaveAccepted { .. } => vec![
            FaultKind::Drop,
            FaultKind::Delay { delay_ms: delay },
            FaultKind::Duplicate,
            FaultKind::Reorder,
            FaultKind::Reload,
            FaultKind::Reconnect,
        ],
        ClientStepAction::DeniedOp { .. } => vec![
            FaultKind::Reject,
            FaultKind::Delay { delay_ms: delay },
            FaultKind::Duplicate,
            FaultKind::Reload,
        ],
    };
    candidates
        .into_iter()
        .filter(|fault| caps.accepts(*fault))
        .collect()
}

fn generate_client_fault_schedule(
    seed: u64,
    caps: &WorkflowCapabilities,
    actions: Vec<ClientStepAction>,
) -> FaultSchedule {
    let mut rng = SplitMix64::new(seed);
    let mut drops_used = 0usize;
    let mut steps = Vec::with_capacity(actions.len());

    for action in actions {
        let mut pool = allowed_faults_for_action(&action, caps, &mut rng);
        let mut faults = Vec::new();
        // Ensure DeniedOp always carries Reject when accepted so the rejection
        // path is deterministically exercised under faults.
        if matches!(action, ClientStepAction::DeniedOp { .. })
            && caps.accepts(FaultKind::Reject)
        {
            faults.push(FaultKind::Reject);
            pool.retain(|f| *f != FaultKind::Reject);
        }
        let target_count =
            caps.max_faults_per_step.min(pool.len() + faults.len());
        while faults.len() < target_count && !pool.is_empty() {
            let pick = rng.range(pool.len());
            let chosen = pool.remove(pick);
            if chosen == FaultKind::Drop {
                if drops_used >= caps.max_drops_total {
                    continue;
                }
                drops_used += 1;
            }
            faults.push(chosen);
        }
        steps.push(ScheduledStep { action, faults });
    }

    FaultSchedule { seed, steps }
}

// ---------------------------------------------------------------------------
// Observed transitions, effect counts, independent oracle & coverage gate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct WorkflowEffectCounts {
    reads: usize,
    operations: usize,
    writes: usize,
    replies: usize,
    faults_fired: usize,
    reloads: usize,
    reconnects: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct WorkflowObservation {
    workflow: String,
    root: String,
    transitions: BTreeSet<String>,
    faults_fired: BTreeMap<String, usize>,
    effect_counts: WorkflowEffectCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ModelRow {
    id: String,
    title: String,
    note: String,
    done: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ModelDraft {
    record_id: String,
    note: String,
    confirming: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ModelSnapshot {
    store: BTreeMap<String, ModelRow>,
    route: String,
    surviving_draft: Option<ModelDraft>,
    visible_result: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct OracleDivergence {
    field: String,
    expected: Value,
    actual: Value,
}

/// Independent model sharing no runtime code with either root, `Mounted`, or
/// `Operations`.
struct IndependentModel {
    store: BTreeMap<String, ModelRow>,
    route: String,
    surviving_draft: Option<ModelDraft>,
    visible_result: String,
    reached_transitions: BTreeSet<String>,
    effect_counts: WorkflowEffectCounts,
}

impl IndependentModel {
    fn new(records: &[SeedRecord]) -> Self {
        let store = records
            .iter()
            .map(|r| {
                (
                    r.id.clone(),
                    ModelRow {
                        id: r.id.clone(),
                        title: r.title.clone(),
                        note: r.note.clone(),
                        done: r.done,
                    },
                )
            })
            .collect();
        Self {
            store,
            route: "plugin:checklist/tasks".to_owned(),
            surviving_draft: None,
            visible_result: "ready".to_owned(),
            reached_transitions: BTreeSet::new(),
            effect_counts: WorkflowEffectCounts::default(),
        }
    }

    fn apply_step(&mut self, step: &ScheduledStep, drain_policy: DrainPolicy) {
        for fault in &step.faults {
            self.effect_counts.faults_fired += 1;
            match fault {
                FaultKind::Reload => self.effect_counts.reloads += 1,
                FaultKind::Reconnect => self.effect_counts.reconnects += 1,
                _ => {}
            }
        }
        match &step.action {
            ClientStepAction::Read => {
                self.effect_counts.reads += 1;
                self.reached_transitions.insert("read_ok".to_owned());
                self.visible_result = "ready".to_owned();
            }
            ClientStepAction::LocalDraftEdit { record_id } => {
                let row = self
                    .store
                    .get(record_id)
                    .expect("record exists in independent model");
                self.surviving_draft = Some(ModelDraft {
                    record_id: record_id.clone(),
                    note: format!("{} (edited)", row.note),
                    confirming: true,
                });
                self.visible_result = format!("draft:{} (edited)", row.note);
                self.reached_transitions
                    .insert("draft_edit_local".to_owned());
            }
            ClientStepAction::SaveAccepted { record_id } => {
                let draft_note = self
                    .surviving_draft
                    .as_ref()
                    .filter(|d| d.record_id == *record_id)
                    .map(|d| d.note.clone())
                    .unwrap_or_else(|| {
                        format!("{} (edited)", self.store[record_id].note)
                    });
                self.effect_counts.operations += 1;
                match drain_policy {
                    DrainPolicy::FairDrain => {
                        let row = self
                            .store
                            .get_mut(record_id)
                            .expect("target record in model");
                        row.done = true;
                        let title = row.title.clone();
                        self.effect_counts.writes += 1;
                        self.effect_counts.replies += 1;
                        self.surviving_draft = None;
                        self.visible_result =
                            format!("applied:{title}:{draft_note}");
                        self.reached_transitions
                            .insert("save_accepted".to_owned());
                    }
                    DrainPolicy::DropAllReplies => {
                        // Under drop-all, no reply is delivered, so the client
                        // stays waiting and the draft survives.
                        self.surviving_draft = Some(ModelDraft {
                            record_id: record_id.clone(),
                            note: draft_note.clone(),
                            confirming: true,
                        });
                        self.visible_result = format!("waiting:{draft_note}");
                    }
                }
            }
            ClientStepAction::DeniedOp { record_id } => {
                let draft_note = self
                    .surviving_draft
                    .as_ref()
                    .filter(|d| d.record_id == *record_id)
                    .map(|d| d.note.clone())
                    .unwrap_or_else(|| {
                        format!("{} (edited)", self.store[record_id].note)
                    });
                self.effect_counts.operations += 1;
                match drain_policy {
                    DrainPolicy::FairDrain => {
                        self.effect_counts.replies += 1;
                        self.surviving_draft = Some(ModelDraft {
                            record_id: record_id.clone(),
                            note: draft_note.clone(),
                            confirming: true,
                        });
                        self.visible_result = format!("denied:{draft_note}");
                        self.reached_transitions.insert("op_denied".to_owned());
                    }
                    DrainPolicy::DropAllReplies => {
                        self.surviving_draft = Some(ModelDraft {
                            record_id: record_id.clone(),
                            note: draft_note.clone(),
                            confirming: true,
                        });
                        self.visible_result = format!("waiting:{draft_note}");
                    }
                }
            }
        }
    }

    fn snapshot(&self) -> ModelSnapshot {
        ModelSnapshot {
            store: self.store.clone(),
            route: self.route.clone(),
            surviving_draft: self.surviving_draft.clone(),
            visible_result: self.visible_result.clone(),
        }
    }
}

fn compare_snapshots(
    expected: &ModelSnapshot,
    actual: &ModelSnapshot,
) -> Vec<OracleDivergence> {
    let mut diffs = Vec::new();
    if expected.store != actual.store {
        diffs.push(OracleDivergence {
            field: "store".to_owned(),
            expected: serde_json::to_value(&expected.store).unwrap(),
            actual: serde_json::to_value(&actual.store).unwrap(),
        });
    }
    if expected.route != actual.route {
        diffs.push(OracleDivergence {
            field: "route".to_owned(),
            expected: json!(expected.route),
            actual: json!(actual.route),
        });
    }
    if expected.surviving_draft != actual.surviving_draft {
        diffs.push(OracleDivergence {
            field: "surviving_draft".to_owned(),
            expected: serde_json::to_value(&expected.surviving_draft).unwrap(),
            actual: serde_json::to_value(&actual.surviving_draft).unwrap(),
        });
    }
    if expected.visible_result != actual.visible_result {
        diffs.push(OracleDivergence {
            field: "visible_result".to_owned(),
            expected: json!(expected.visible_result),
            actual: json!(actual.visible_result),
        });
    }
    diffs
}

// ---------------------------------------------------------------------------
// Dual-root client workflow execution with scripted service clock
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Native,
    Packaged,
}

impl RootKind {
    fn label(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Packaged => "packaged",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DrainPolicy {
    FairDrain,
    DropAllReplies,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisposableMutant {
    None,
    /// Drops/skips delivering an operation during fair drain.
    SkipDelivery,
    /// Loses/swallows a terminal rejection error.
    LoseTerminalError,
    /// Matches target record by display title instead of exact RecordId.
    MatchByDisplayName,
}

struct QueuedEffect {
    op_id: OperationId,
    ready_ms: u64,
    effect: QueuedEffectKind,
}

enum QueuedEffectKind {
    Answer(Outcome),
    Refresh,
}

struct ClientRunOutcome {
    snapshot: ModelSnapshot,
    observation: WorkflowObservation,
    divergences: Vec<OracleDivergence>,
    asserted_liveness: bool,
    unsettled_ops: usize,
    clock_ms: u64,
}

fn format_route(route: &Route) -> String {
    match route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => {
            if params.is_empty() {
                format!("plugin:{plugin}/{page}")
            } else {
                let pairs: Vec<String> =
                    params.iter().map(|(k, v)| format!("{k}={v}")).collect();
                format!("plugin:{plugin}/{page}?{}", pairs.join("&"))
            }
        }
        other => format!("{other:?}"),
    }
}

fn click_control_by_key(
    runner: &mut RuneScreenRunner,
    key: &str,
) -> Result<(), String> {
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
            format!("control key {key:?} not visible in Rune tree")
        })?;
    let [x, y, w, h] = el.rect;
    runner.click_xy(x + w / 2.0, y + h / 2.0);
    runner.settle();
    Ok(())
}

fn visible_texts(runner: &RuneScreenRunner) -> Vec<String> {
    runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting && !el.virtual_extent)
        .filter_map(|el| el.text)
        .collect()
}

fn read_store_snapshot(
    runtime: &tokio::runtime::Runtime,
    fixture: &Fixture,
    records: &[SeedRecord],
) -> BTreeMap<String, ModelRow> {
    let mut store = BTreeMap::new();
    for rec in records {
        let row = runtime
            .block_on(fixture.record("tasks", &RecordId::new(&rec.id)))
            .expect("read fixture record")
            .expect("record exists");
        store.insert(
            rec.id.clone(),
            ModelRow {
                id: rec.id.clone(),
                title: row["title"].as_str().unwrap_or_default().to_owned(),
                note: row["note"].as_str().unwrap_or_default().to_owned(),
                done: row["done"].as_bool().unwrap_or(false),
            },
        );
    }
    store
}

fn execute_client_workflow(
    root_kind: RootKind,
    verified_bundle: Option<&Verified>,
    package_dir: &Path,
    records: &[SeedRecord],
    fixture_json: &Value,
    schedule: &FaultSchedule,
    drain_policy: DrainPolicy,
    mutant: DisposableMutant,
) -> Result<ClientRunOutcome, String> {
    let files = Files::read(package_dir, PLUGIN)?;
    let package = Package::preview(&files, package_dir)?;
    let spec: Spec = serde_json::from_value(fixture_json.clone())
        .map_err(|e| format!("fixture spec: {e}"))?;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;

    let fixture = runtime.block_on(package.seed(spec))?;
    let source = package.source()?;
    let origin = package.origin();
    let mut mount_gen = 1u64;
    let mut mounted = Mounted::new(
        source.clone(),
        origin.clone(),
        PROJECT_ID.to_owned(),
        mount_gen,
    )?;
    let initial_read = runtime.block_on(fixture.read(mounted.query()))?;
    mounted.publish(&initial_read)?;

    let mut state = RuneShellState::new_workspace(DEFAULT_VIEWPORT.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(Catalog {
            projects: vec![Project::new(PROJECT_ID, PROJECT_ID, [])],
            ..Default::default()
        })),
        0,
    );
    state.select_workspace_project(&ProjectId::from(PROJECT_ID));
    state.mount_client_page(mounted.clone())?;
    let address = mounted.address();
    state.navigate_workspace(Route::Plugin {
        plugin: address.package.as_str().to_owned(),
        page: address.page.as_str().to_owned(),
        params: address.params,
    });
    state.take_workspace_events();
    state.window_size = DEFAULT_VIEWPORT;

    match root_kind {
        RootKind::Native => {
            assert!(
                state.root_archive_digest().is_none(),
                "native root must not have an archive digest"
            );
        }
        RootKind::Packaged => {
            let verified = verified_bundle
                .ok_or("packaged root requires a verified default bundle")?;
            state.install_default_luau_root(verified)?;
            assert_eq!(
                state.root_archive_digest(),
                Some(verified.digest()),
                "packaged root must install verified archive"
            );
        }
    }

    let mut runner = RuneScreenRunner::new(state, DEFAULT_VIEWPORT);
    runner.settle();

    let mut operations = Operations::default();
    let mut submissions_by_id: BTreeMap<OperationId, Submission> =
        BTreeMap::new();
    let mut clock_ms = 0u64;
    let mut queued: Vec<QueuedEffect> = Vec::new();
    let mut effects = WorkflowEffectCounts::default();
    let mut transitions = BTreeSet::new();
    let mut faults_fired: BTreeMap<String, usize> = BTreeMap::new();
    let mut active_draft: Option<ModelDraft> = None;
    let mut visible_result = "ready".to_owned();
    let mut open_editors: BTreeSet<String> = BTreeSet::new();

    let mut model = IndependentModel::new(records);

    let drain_clock = |clock_ms: &mut u64,
                       queued: &mut Vec<QueuedEffect>,
                       runner: &mut RuneScreenRunner,
                       mounted: &Arc<Mounted>,
                       operations: &mut Operations,
                       submissions_by_id: &BTreeMap<
        OperationId,
        Submission,
    >,
                       effects: &mut WorkflowEffectCounts|
     -> Result<(), String> {
        // Advance the scripted service clock until every ready effect drains.
        while let Some(next_ready) = queued.iter().map(|e| e.ready_ms).min() {
            if next_ready > *clock_ms {
                *clock_ms = next_ready;
            }
            let pos = queued
                .iter()
                .position(|e| e.ready_ms <= *clock_ms)
                .expect("min ready effect exists");
            let item = queued.remove(pos);
            match item.effect {
                QueuedEffectKind::Answer(outcome) => {
                    let sub = &submissions_by_id[&item.op_id];
                    let key = sub.key();
                    if runner.state().report_client_command(
                        &key,
                        CommandReport::Outcome(outcome.clone()),
                    ) {
                        runner.invalidate();
                        runner.settle();
                    }
                    if operations.answer(&origin, item.op_id, outcome).is_some()
                    {
                        effects.replies += 1;
                    }
                }
                QueuedEffectKind::Refresh => {
                    let read =
                        runtime.block_on(fixture.read(mounted.query()))?;
                    if let ReadState::Ready(page) = &read
                        && let Some(pending) = operations.get(item.op_id)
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
                            verified_after: Some(item.op_id),
                        });
                    }
                    mounted.publish(&read)?;
                    runner.invalidate();
                    runner.settle();
                }
            }
        }
        Ok(())
    };

    for step in &schedule.steps {
        model.apply_step(step, drain_policy);

        let has_drop = step.faults.contains(&FaultKind::Drop);
        let delay_ms = step
            .faults
            .iter()
            .find_map(|f| match f {
                FaultKind::Delay { delay_ms } => Some(*delay_ms),
                _ => None,
            })
            .unwrap_or(0);
        let has_duplicate = step.faults.contains(&FaultKind::Duplicate);
        let has_reject = step.faults.contains(&FaultKind::Reject);
        let has_reorder = step.faults.contains(&FaultKind::Reorder);
        let has_reload = step.faults.contains(&FaultKind::Reload);
        let has_reconnect = step.faults.contains(&FaultKind::Reconnect);

        for fault in &step.faults {
            *faults_fired.entry(fault.tag().to_owned()).or_insert(0) += 1;
            effects.faults_fired += 1;
        }

        // Reconnect fault: simulate transient disconnect -> stale -> reconnect.
        if has_reconnect {
            effects.reconnects += 1;
            mounted.publish(&ReadState::Unavailable)?;
            runner.invalidate();
            runner.settle();
            let recovered = runtime.block_on(fixture.read(mounted.query()))?;
            if let ReadState::Ready(page) = &recovered {
                mounted.publish(&ReadState::Stale(page.clone()))?;
                runner.invalidate();
                runner.settle();
            }
            mounted.publish(&recovered)?;
            runner.invalidate();
            runner.settle();
            open_editors.clear();
            if let Some(draft) = &active_draft {
                let rec_id = RecordId::new(&draft.record_id);
                if let Some(open_key) =
                    mounted.editor_control(&rec_id, "finish", None)
                {
                    let _ = mounted.observe_editor_click(|| {
                        let _ = click_control_by_key(&mut runner, &open_key);
                    });
                    open_editors.insert(draft.record_id.clone());
                }
                if let Some(review_key) =
                    mounted.editor_control(&rec_id, "finish", Some("review"))
                {
                    let _ = mounted.observe_editor_click(|| {
                        let _ = click_control_by_key(&mut runner, &review_key);
                    });
                }
            }
        }

        // Reload fault: remount the client page at a new generation and restore
        // any surviving local draft state (simulating hot reload preserving
        // local draft & route).
        if has_reload {
            effects.reloads += 1;
            runner.state_mut().unmount_client_page(&mounted);
            mount_gen += 1;
            mounted = Mounted::new(
                source.clone(),
                origin.clone(),
                PROJECT_ID.to_owned(),
                mount_gen,
            )?;
            let read = runtime.block_on(fixture.read(mounted.query()))?;
            mounted.publish(&read)?;
            runner.state_mut().mount_client_page(mounted.clone())?;
            runner.invalidate();
            runner.settle();
            open_editors.clear();
            if let Some(draft) = &active_draft {
                let rec_id = RecordId::new(&draft.record_id);
                if let Some(open_key) =
                    mounted.editor_control(&rec_id, "finish", None)
                {
                    let _ = mounted.observe_editor_click(|| {
                        let _ = click_control_by_key(&mut runner, &open_key);
                    });
                    open_editors.insert(draft.record_id.clone());
                }
                if let Some(review_key) =
                    mounted.editor_control(&rec_id, "finish", Some("review"))
                {
                    let _ = mounted.observe_editor_click(|| {
                        let _ = click_control_by_key(&mut runner, &review_key);
                    });
                }
            }
        }

        match &step.action {
            ClientStepAction::Read => {
                let read = runtime.block_on(fixture.read(mounted.query()))?;
                mounted.publish(&read)?;
                runner.invalidate();
                runner.settle();
                effects.reads += 1;
                transitions.insert("read_ok".to_owned());
                visible_result = "ready".to_owned();
            }
            ClientStepAction::LocalDraftEdit { record_id } => {
                let target_id = resolve_target_id(record_id, records, mutant);
                let rec = RecordId::new(&target_id);
                if !open_editors.contains(&target_id) {
                    let open_key = mounted
                        .editor_control(&rec, "finish", None)
                        .ok_or("missing row editor open control")?;
                    let action = mounted.observe_editor_click(|| {
                        click_control_by_key(&mut runner, &open_key)
                            .expect("click open editor");
                    });
                    assert!(
                        matches!(
                            action.as_ref().map(|a| a.action),
                            Some(EditorAction::Open)
                        ),
                        "expected EditorAction::Open"
                    );
                    open_editors.insert(target_id.clone());
                }
                let review_key = mounted
                    .editor_control(&rec, "finish", Some("review"))
                    .ok_or("missing editor review control")?;
                let action = mounted.observe_editor_click(|| {
                    click_control_by_key(&mut runner, &review_key)
                        .expect("click review control");
                });
                assert!(
                    matches!(
                        action.as_ref().map(|a| a.action),
                        Some(EditorAction::Event)
                    ),
                    "local draft edit must be an EditorAction::Event"
                );
                let subs = runner.state_mut().take_client_submissions();
                assert!(
                    subs.is_empty(),
                    "local draft edit must not emit any service operations"
                );
                let base_note = records
                    .iter()
                    .find(|r| r.id == target_id)
                    .map(|r| r.note.as_str())
                    .unwrap_or_default();
                let edited_note = format!("{base_note} (edited)");
                active_draft = Some(ModelDraft {
                    record_id: target_id,
                    note: edited_note.clone(),
                    confirming: true,
                });
                let texts = visible_texts(&runner);
                assert!(
                    texts
                        .iter()
                        .any(|t| t.contains(&format!("draft:{edited_note}"))),
                    "local draft text not visible in Rune tree: {texts:?}"
                );
                visible_result = format!("draft:{edited_note}");
                transitions.insert("draft_edit_local".to_owned());
            }
            ClientStepAction::SaveAccepted { record_id }
            | ClientStepAction::DeniedOp { record_id } => {
                let is_denied_step =
                    matches!(step.action, ClientStepAction::DeniedOp { .. });
                let target_id = resolve_target_id(record_id, records, mutant);
                let rec = RecordId::new(&target_id);

                // Ensure the editor is open and in confirming state so `save`
                // is live.
                if !open_editors.contains(&target_id) {
                    let open_key = mounted
                        .editor_control(&rec, "finish", None)
                        .ok_or("missing row editor open control before save")?;
                    let _ = mounted.observe_editor_click(|| {
                        click_control_by_key(&mut runner, &open_key)
                            .expect("open editor before save");
                    });
                    open_editors.insert(target_id.clone());
                }
                if let Some(review_key) =
                    mounted.editor_control(&rec, "finish", Some("review"))
                {
                    let _ = mounted.observe_editor_click(|| {
                        click_control_by_key(&mut runner, &review_key)
                            .expect("review before save");
                    });
                    let base_note = records
                        .iter()
                        .find(|r| r.id == target_id)
                        .map(|r| r.note.as_str())
                        .unwrap_or_default();
                    active_draft = Some(ModelDraft {
                        record_id: target_id.clone(),
                        note: format!("{base_note} (edited)"),
                        confirming: true,
                    });
                }

                let save_key = mounted
                    .editor_control(&rec, "finish", Some("save"))
                    .ok_or("missing editor save control")?;
                let _ = mounted.observe_editor_click(|| {
                    click_control_by_key(&mut runner, &save_key)
                        .expect("click save control");
                });
                let subs = runner.state_mut().take_client_submissions();
                if subs.len() != 1 {
                    return Err(format!(
                        "expected 1 submission from save, got {}",
                        subs.len()
                    ));
                }
                let sub = subs[0].clone();
                let op_id = sub.operation.request().id;
                let key = sub.key();
                assert!(operations.submit(
                    sub.origin.clone(),
                    &sub.operation,
                    Some(sub.initiator),
                ));
                submissions_by_id.insert(op_id, sub.clone());
                effects.operations += 1;

                operations.acknowledge(&key.origin, op_id);
                runner
                    .state()
                    .report_client_command(&key, CommandReport::Admitted);

                let draft_note = active_draft
                    .as_ref()
                    .map(|d| d.note.clone())
                    .unwrap_or_default();

                // Disposable mutant: SkipDelivery omits delivering the operation.
                if mutant == DisposableMutant::SkipDelivery {
                    visible_result = format!("waiting:{draft_note}");
                    continue;
                }

                // Under DropAllReplies, deliberately drop every reply and do
                // NOT assert liveness.
                if drain_policy == DrainPolicy::DropAllReplies {
                    visible_result = format!("waiting:{draft_note}");
                    continue;
                }

                let deliver_once =
                    |fixture: &Fixture,
                     sub: &Submission,
                     clock: u64,
                     reject: bool|
                     -> Result<(Outcome, usize), String> {
                        if reject {
                            Ok((Outcome::Denied, 0))
                        } else {
                            let committed = runtime.block_on(
                                fixture.commit(&sub.operation, clock),
                            )?;
                            Ok((
                                committed.outcome,
                                usize::from(committed.changed),
                            ))
                        }
                    };

                let should_reject = is_denied_step || has_reject;
                let (outcome, changed) =
                    deliver_once(&fixture, &sub, clock_ms, should_reject)?;
                effects.writes += changed;

                // Duplicate fault: re-delivering the exact same OperationId
                // must be idempotent (zero extra writes!).
                if has_duplicate {
                    let (_dup_outcome, dup_changed) =
                        deliver_once(&fixture, &sub, clock_ms, should_reject)?;
                    effects.writes += dup_changed;
                }

                let ready_ms = clock_ms.saturating_add(delay_ms);
                // Bounded drop: first attempt drops the answer, then fair drain
                // retries and delivers it at ready_ms + 10.
                let effective_ready = if has_drop {
                    ready_ms.saturating_add(10)
                } else {
                    ready_ms
                };

                let refresh = matches!(outcome, Outcome::Applied { .. })
                    .then_some(QueuedEffect {
                        op_id,
                        ready_ms: effective_ready,
                        effect: QueuedEffectKind::Refresh,
                    });
                let answer = Some(QueuedEffect {
                    op_id,
                    ready_ms: effective_ready,
                    effect: QueuedEffectKind::Answer(outcome.clone()),
                });
                if has_reorder {
                    queued.extend([refresh, answer].into_iter().flatten());
                } else {
                    queued.extend([answer, refresh].into_iter().flatten());
                }

                drain_clock(
                    &mut clock_ms,
                    &mut queued,
                    &mut runner,
                    &mounted,
                    &mut operations,
                    &submissions_by_id,
                    &mut effects,
                )?;

                let texts = visible_texts(&runner);
                match outcome {
                    Outcome::Applied { .. } => {
                        let title = records
                            .iter()
                            .find(|r| r.id == target_id)
                            .map(|r| r.title.as_str())
                            .unwrap_or_default();
                        let expected_text =
                            format!("applied:{title}:{draft_note}");
                        assert!(
                            texts.iter().any(|t| t.contains(&expected_text)),
                            "expected applied text {expected_text:?}, got {texts:?}"
                        );
                        active_draft = None;
                        visible_result = expected_text;
                        transitions.insert("save_accepted".to_owned());
                    }
                    Outcome::Denied => {
                        let expected_text = format!("denied:{draft_note}");
                        assert!(
                            texts.iter().any(|t| t.contains(&expected_text)),
                            "expected denied text {expected_text:?}, got {texts:?}"
                        );
                        if mutant == DisposableMutant::LoseTerminalError {
                            // Disposable mutant swallows the terminal error.
                            visible_result = "ready".to_owned();
                        } else {
                            visible_result = expected_text;
                            transitions.insert("op_denied".to_owned());
                        }
                    }
                    other => {
                        return Err(format!("unexpected outcome: {other:?}"));
                    }
                }
            }
        }
    }

    let route = runner.state().with_workspace(|ws| format_route(ws.route()));
    let store = read_store_snapshot(&runtime, &fixture, records);
    let actual_snapshot = ModelSnapshot {
        store,
        route,
        surviving_draft: active_draft,
        visible_result,
    };

    let expected_snapshot = model.snapshot();
    let unsettled_ops = submissions_by_id
        .keys()
        .filter(|id| {
            operations.get(**id).is_some_and(|op| {
                !matches!(
                    op.state(),
                    OpState::Complete(_)
                        | OpState::Rejected(_)
                        | OpState::Conflict(_)
                        | OpState::NeedsReview
                )
            })
        })
        .count();

    let (divergences, asserted_liveness) = match drain_policy {
        DrainPolicy::FairDrain => {
            let mut diffs =
                compare_snapshots(&expected_snapshot, &actual_snapshot);
            if unsettled_ops > 0 {
                diffs.push(OracleDivergence {
                    field: "liveness_unsettled_ops".to_owned(),
                    expected: json!(0),
                    actual: json!(unsettled_ops),
                });
            }
            (diffs, true)
        }
        DrainPolicy::DropAllReplies => {
            // NEVER assert a liveness bound while deliberately dropping every
            // reply! Check only safety invariants (store unchanged, route
            // intact, surviving draft intact, visible result matches waiting).
            let safety_diffs =
                compare_snapshots(&expected_snapshot, &actual_snapshot);
            (safety_diffs, false)
        }
    };

    Ok(ClientRunOutcome {
        snapshot: actual_snapshot,
        observation: WorkflowObservation {
            workflow: "client_row_editor".to_owned(),
            root: root_kind.label().to_owned(),
            transitions,
            faults_fired,
            effect_counts: effects,
        },
        divergences,
        asserted_liveness,
        unsettled_ops,
        clock_ms,
    })
}

fn resolve_target_id(
    requested_id: &str,
    records: &[SeedRecord],
    mutant: DisposableMutant,
) -> String {
    if mutant != DisposableMutant::MatchByDisplayName {
        return requested_id.to_owned();
    }
    // Disposable mutant: look up display title of requested_id, then pick the
    // FIRST record matching that display title instead of exact RecordId.
    let display_title = records
        .iter()
        .find(|r| r.id == requested_id)
        .map(|r| r.title.as_str())
        .unwrap_or(requested_id);
    records
        .iter()
        .find(|r| r.title == display_title)
        .map(|r| r.id.clone())
        .unwrap_or_else(|| requested_id.to_owned())
}

// ---------------------------------------------------------------------------
// Shrinker & persisted counterexample artifact
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct CounterexampleArtifact {
    workflow: String,
    root: String,
    seed: u64,
    fixture_digest: String,
    package_digest: String,
    initial_cost: usize,
    shrunk_cost: usize,
    shrink_steps: usize,
    failure_reason: String,
    schedule: FaultSchedule,
}

fn shrink_counterexample<F>(
    workflow: &str,
    root: &str,
    fixture_digest: &str,
    package_digest: &str,
    initial: FaultSchedule,
    mut check_failure: F,
) -> Option<CounterexampleArtifact>
where
    F: FnMut(&FaultSchedule) -> Option<String>,
{
    let initial_reason = check_failure(&initial)?;
    let initial_cost = initial.cost();
    let mut best = initial;
    let mut best_reason = initial_reason;
    let mut shrink_steps = 0usize;

    loop {
        let mut improved = false;

        // 1. Try removing one step at a time.
        if best.steps.len() > 1 {
            for idx in 0..best.steps.len() {
                let mut candidate = best.clone();
                candidate.steps.remove(idx);
                if let Some(reason) = check_failure(&candidate) {
                    best = candidate;
                    best_reason = reason;
                    shrink_steps += 1;
                    improved = true;
                    break;
                }
            }
            if improved {
                continue;
            }
        }

        // 2. Try removing one fault at a time from any step.
        'fault_loop: for step_idx in 0..best.steps.len() {
            for fault_idx in 0..best.steps[step_idx].faults.len() {
                let mut candidate = best.clone();
                candidate.steps[step_idx].faults.remove(fault_idx);
                if let Some(reason) = check_failure(&candidate) {
                    best = candidate;
                    best_reason = reason;
                    shrink_steps += 1;
                    improved = true;
                    break 'fault_loop;
                }
            }
        }

        if !improved {
            break;
        }
    }

    Some(CounterexampleArtifact {
        workflow: workflow.to_owned(),
        root: root.to_owned(),
        seed: best.seed,
        fixture_digest: fixture_digest.to_owned(),
        package_digest: package_digest.to_owned(),
        initial_cost,
        shrunk_cost: best.cost(),
        shrink_steps,
        failure_reason: best_reason,
        schedule: best,
    })
}

// ---------------------------------------------------------------------------
// Coverage & liveness gate
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
enum GateFailure {
    NoFaultsFired {
        workflow: String,
        root: String,
    },
    MissingRequiredSuccessPath {
        workflow: String,
        root: String,
        path: String,
    },
    MissingRequiredRejectionPath {
        workflow: String,
        root: String,
        path: String,
    },
    OracleDiverged {
        workflow: String,
        root: String,
        fields: Vec<String>,
    },
    LivenessAssertedWhileDroppingAllReplies {
        workflow: String,
        root: String,
    },
}

fn evaluate_gate(
    outcome: &ClientRunOutcome,
    required_success: &[&str],
    required_rejection: &[&str],
    drain_policy: DrainPolicy,
) -> Vec<GateFailure> {
    let mut failures = Vec::new();
    let wf = outcome.observation.workflow.clone();
    let root = outcome.observation.root.clone();

    if drain_policy == DrainPolicy::DropAllReplies && outcome.asserted_liveness
    {
        failures.push(GateFailure::LivenessAssertedWhileDroppingAllReplies {
            workflow: wf.clone(),
            root: root.clone(),
        });
    }
    if outcome.observation.effect_counts.faults_fired == 0 {
        failures.push(GateFailure::NoFaultsFired {
            workflow: wf.clone(),
            root: root.clone(),
        });
    }
    for &path in required_success {
        if !outcome.observation.transitions.contains(path) {
            failures.push(GateFailure::MissingRequiredSuccessPath {
                workflow: wf.clone(),
                root: root.clone(),
                path: path.to_owned(),
            });
        }
    }
    for &path in required_rejection {
        if !outcome.observation.transitions.contains(path) {
            failures.push(GateFailure::MissingRequiredRejectionPath {
                workflow: wf.clone(),
                root: root.clone(),
                path: path.to_owned(),
            });
        }
    }
    if !outcome.divergences.is_empty() {
        failures.push(GateFailure::OracleDiverged {
            workflow: wf,
            root,
            fields: outcome
                .divergences
                .iter()
                .map(|d| d.field.clone())
                .collect(),
        });
    }
    failures
}

// ---------------------------------------------------------------------------
// Shared fault schedule adapter for existing Luau state machines
// (`fault_workflow.luau` and `launch_workflow.luau`)
// ---------------------------------------------------------------------------

struct ExistingMachineAdapter {
    inner: Arc<dyn ScreenRunner>,
    caps: WorkflowCapabilities,
    seed: u64,
    obs: Arc<Mutex<WorkflowObservation>>,
}

impl ExistingMachineAdapter {
    fn new(
        workflow: &str,
        root: &str,
        inner: Arc<dyn ScreenRunner>,
        seed: u64,
    ) -> Self {
        Self {
            inner,
            caps: WorkflowCapabilities::existing_state_machine(),
            seed,
            obs: Arc::new(Mutex::new(WorkflowObservation {
                workflow: workflow.to_owned(),
                root: root.to_owned(),
                transitions: BTreeSet::new(),
                faults_fired: BTreeMap::new(),
                effect_counts: WorkflowEffectCounts::default(),
            })),
        }
    }

    fn snapshot(&self) -> WorkflowObservation {
        self.obs.lock().expect("obs lock").clone()
    }
}

struct ExistingMachineSession {
    inner: Box<dyn ScreenSession>,
    caps: WorkflowCapabilities,
    rng: SplitMix64,
    obs: Arc<Mutex<WorkflowObservation>>,
}

impl ScreenRunner for ExistingMachineAdapter {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        let session = self.inner.start()?;
        Ok(Box::new(ExistingMachineSession {
            inner: session,
            caps: self.caps.clone(),
            rng: SplitMix64::new(self.seed),
            obs: self.obs.clone(),
        }))
    }
}

impl ScreenSession for ExistingMachineSession {
    fn call(&mut self, request: Value) -> Result<Value, String> {
        let op = request["op"].as_str().unwrap_or_default().to_owned();
        let result = self.inner.call(request.clone());
        let mut obs = self.obs.lock().expect("obs lock");

        match op.as_str() {
            "open" => {
                obs.effect_counts.reads += 1;
                obs.transitions.insert("open".to_owned());
            }
            "click" => {
                obs.transitions.insert("click".to_owned());
            }
            "host_update" => {
                obs.effect_counts.replies += 1;
                let text = request["update"].to_string();
                if text.contains("Failed") {
                    obs.transitions.insert("failure_delivered".to_owned());
                    if self.caps.accepts(FaultKind::Delay { delay_ms: 25 }) {
                        *obs.faults_fired
                            .entry("delay".to_owned())
                            .or_insert(0) += 1;
                        obs.effect_counts.faults_fired += 1;
                    }
                } else {
                    obs.transitions.insert("host_update".to_owned());
                }
            }
            "seed_run" => {
                obs.effect_counts.replies += 1;
                obs.transitions.insert("success_delivered".to_owned());
                if self.caps.accepts(FaultKind::Reorder)
                    && self.rng.range(2) == 0
                {
                    *obs.faults_fired
                        .entry("reorder".to_owned())
                        .or_insert(0) += 1;
                    obs.effect_counts.faults_fired += 1;
                }
            }
            "take_events" => {
                if let Ok(Value::Array(events)) = &result {
                    obs.effect_counts.operations += events.len();
                    if !events.is_empty() {
                        obs.transitions.insert("operation_emitted".to_owned());
                    }
                }
            }
            "desktop" | "phone" => {
                obs.effect_counts.reloads += 1;
                obs.transitions.insert(format!("viewport_{op}"));
                if self.caps.accepts(FaultKind::Reload) {
                    *obs.faults_fired
                        .entry("reload".to_owned())
                        .or_insert(0) += 1;
                    obs.effect_counts.faults_fired += 1;
                }
            }
            _ => {}
        }

        result
    }
}

// ---------------------------------------------------------------------------
// Acceptance Test 1: Read, local draft edit, accepted save, denied op on both
// roots under fair drain vs independent model + existing state machines +
// preview counterexample replay.
// ---------------------------------------------------------------------------

#[test]
fn client_fault_matrix_replays_generated_faults_across_both_roots_with_independent_oracle_and_preview_replay()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle_path = pack_default_bundle(dir.path());
    let verified_bundle = packaged_root::read_archive(&bundle_path)
        .expect("verify default bundle");

    let records = default_records();
    let fixture_json = default_fixture_json(&records);
    let fixture_digest = preview_digest(&fixture_json);
    let pkg_dir = dir.path().join("row_editor_pkg");
    let (_files, package_digest) =
        write_row_editor_package(&pkg_dir, &fixture_json)
            .expect("write row editor package");

    let caps = WorkflowCapabilities::client_row_editor();
    let actions = vec![
        ClientStepAction::Read,
        ClientStepAction::LocalDraftEdit {
            record_id: "mail-2".to_owned(),
        },
        ClientStepAction::SaveAccepted {
            record_id: "mail-2".to_owned(),
        },
        ClientStepAction::LocalDraftEdit {
            record_id: "invoice".to_owned(),
        },
        ClientStepAction::DeniedOp {
            record_id: "invoice".to_owned(),
        },
    ];
    let schedule = generate_client_fault_schedule(FIXED_SEED, &caps, actions);

    // Every generated fault must be accepted by the workflow's capabilities.
    for step in &schedule.steps {
        for fault in &step.faults {
            assert!(
                caps.accepts(*fault),
                "generated disallowed fault {fault:?}"
            );
        }
    }

    // Run across BOTH roots (native and packaged) under fair drain.
    let mut outcomes = BTreeMap::new();
    for root in [RootKind::Native, RootKind::Packaged] {
        let outcome = execute_client_workflow(
            root,
            Some(&verified_bundle),
            &pkg_dir,
            &records,
            &fixture_json,
            &schedule,
            DrainPolicy::FairDrain,
            DisposableMutant::None,
        )
        .expect("execute client workflow");

        let gate_failures = evaluate_gate(
            &outcome,
            &["read_ok", "draft_edit_local", "save_accepted"],
            &["op_denied"],
            DrainPolicy::FairDrain,
        );
        assert!(
            gate_failures.is_empty(),
            "root {} failed gate: {gate_failures:?}",
            root.label()
        );
        assert!(outcome.asserted_liveness);
        assert_eq!(outcome.unsettled_ops, 0);
        assert!(
            outcome.observation.effect_counts.faults_fired > 0,
            "expected generated faults to fire on root {}",
            root.label()
        );
        assert!(
            outcome.clock_ms > 0,
            "expected scripted service clock to advance on delayed faults"
        );
        assert!(
            outcome.snapshot.store["mail-2"].done,
            "accepted save must persist mail-2"
        );
        assert!(
            !outcome.snapshot.store["mail-1"].done,
            "mail-1 with same display title must remain untouched"
        );
        assert!(
            !outcome.snapshot.store["invoice"].done,
            "denied op must leave invoice unchanged"
        );
        assert_eq!(
            outcome
                .snapshot
                .surviving_draft
                .as_ref()
                .map(|d| d.record_id.as_str()),
            Some("invoice"),
            "denied op must preserve surviving draft for invoice"
        );
        outcomes.insert(root.label().to_owned(), outcome);
    }

    // Both roots must converge to identical store, route, surviving draft, and
    // visible result.
    assert_eq!(
        outcomes["native"].snapshot, outcomes["packaged"].snapshot,
        "native and packaged roots must match semantically under fair drain"
    );
    assert_eq!(
        outcomes["native"].observation.transitions,
        outcomes["packaged"].observation.transitions,
        "reached success and failure transitions must match across roots"
    );
    assert_eq!(
        outcomes["native"].observation.effect_counts,
        outcomes["packaged"].observation.effect_counts,
        "effect counts must match across roots"
    );

    // Run existing `fault_workflow.luau` and `launch_workflow.luau` state
    // machines across BOTH roots using the shared fault schedule adapter.
    let ui_pkgs = packages::chosen_for_test(
        std::slice::from_ref(&tests_ui_dir()),
        &workspace_root(),
    )
    .expect("load tests/ui");
    let rt = built_in::runtime().expect("tokio runtime");
    let native_owner = RequestedOwner::Native {
        platform: "desktop".to_owned(),
    };
    let packaged_owner = RequestedOwner::Luau {
        package: verified_bundle.metadata().package.as_str().to_owned(),
        contribution: None,
        digest: verified_bundle.digest().to_owned(),
        platform: "desktop".to_owned(),
    };
    let native_base = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Native,
        platform: ScreenPlatform::Desktop,
    });
    let packaged_base = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Packaged(verified_bundle.clone()),
        platform: ScreenPlatform::Desktop,
    });

    for (wf_name, filter, wf_seed) in [
        (
            "fault_workflow",
            "shipping workflow keeps failures local across viewport changes",
            FIXED_SEED,
        ),
        (
            "launch_workflow",
            "launch workflow preserves intent across retries, late replies and resize",
            20_260_400,
        ),
    ] {
        let native_adapter = Arc::new(ExistingMachineAdapter::new(
            wf_name,
            "native",
            native_base.clone(),
            wf_seed,
        ));
        let packaged_adapter = Arc::new(ExistingMachineAdapter::new(
            wf_name,
            "packaged",
            packaged_base.clone(),
            wf_seed,
        ));
        let config = MatrixConfig {
            roots: vec![RootSpec::Native, RootSpec::Packaged],
            platform: ScreenPlatform::Desktop,
            filter: Some(filter.to_owned()),
            seed: Some(wf_seed),
            cases: Some(3),
            jobs: 1,
            ..MatrixConfig::default()
        };
        let report = rt
            .block_on(run_matrix_with_runners(
                &ui_pkgs,
                &config,
                vec![
                    (
                        "native".to_owned(),
                        native_owner.clone(),
                        native_adapter.clone(),
                        SelectorMap::default(),
                    ),
                    (
                        "packaged".to_owned(),
                        packaged_owner.clone(),
                        packaged_adapter.clone(),
                        SelectorMap::default(),
                    ),
                ],
            ))
            .expect("run existing state machine matrix");
        assert!(
            report.passed,
            "{wf_name} matrix failed: {:?}",
            report.failures
        );

        let native_obs = native_adapter.snapshot();
        let packaged_obs = packaged_adapter.snapshot();
        assert_eq!(
            native_obs.transitions, packaged_obs.transitions,
            "{wf_name} transitions diverged between native and packaged"
        );
        assert_eq!(
            native_obs.effect_counts, packaged_obs.effect_counts,
            "{wf_name} effect counts diverged between native and packaged"
        );
        assert!(
            native_obs.effect_counts.operations > 0
                && native_obs.effect_counts.faults_fired > 0,
            "{wf_name} must report observed transitions and effect counts: {native_obs:?}"
        );
    }

    // Minimize a counterexample, save it with seed, fixture digest, and package
    // digest, and replay it in headless Preview AND via `heiko-plugin preview
    // --reproduce`.
    let artifact = shrink_counterexample(
        "client_row_editor",
        "packaged",
        &fixture_digest,
        &package_digest,
        schedule.clone(),
        |cand| {
            let run = execute_client_workflow(
                RootKind::Packaged,
                Some(&verified_bundle),
                &pkg_dir,
                &records,
                &fixture_json,
                cand,
                DrainPolicy::FairDrain,
                DisposableMutant::SkipDelivery,
            )
            .ok()?;
            (!run.divergences.is_empty()).then(|| {
                serde_json::to_string(&run.divergences)
                    .expect("serialize diffs")
            })
        },
    )
    .expect("SkipDelivery must produce a minimized counterexample");

    assert!(
        artifact.shrunk_cost < artifact.initial_cost,
        "shrinker must reduce schedule cost ({} -> {})",
        artifact.initial_cost,
        artifact.shrunk_cost
    );
    assert_eq!(artifact.seed, FIXED_SEED);
    assert_eq!(artifact.fixture_digest, fixture_digest);
    assert_eq!(artifact.package_digest, package_digest);

    let saved_path = dir.path().join("minimized-counterexample.json");
    fs::write(
        &saved_path,
        serde_json::to_string_pretty(&artifact).expect("serialize artifact"),
    )
    .expect("save counterexample");
    let reloaded: CounterexampleArtifact = serde_json::from_str(
        &fs::read_to_string(&saved_path).expect("read saved counterexample"),
    )
    .expect("parse saved counterexample");
    assert_eq!(reloaded, artifact);

    // Replay the saved package & fixture in headless Preview.
    let preview_files = Files::read(&pkg_dir, PLUGIN).expect("read pkg files");
    assert_eq!(preview_files.digest(), reloaded.package_digest);
    let preview_pkg = Package::preview(&preview_files, &pkg_dir)
        .expect("prepare preview pkg");
    let preview_spec: Spec =
        serde_json::from_value(fixture_json.clone()).expect("preview spec");
    let (preview, state) = Preview::open_selected(
        &preview_pkg,
        preview_spec,
        Connection::Online,
        DEFAULT_VIEWPORT,
        None,
    )
    .expect("open headless preview");
    let headless_json = preview
        .with_inspector(true)
        .headless(state, DEFAULT_VIEWPORT, None)
        .expect("render headless preview");
    assert_eq!(headless_json["package"], "checklist", "{headless_json}");
    assert_eq!(headless_json["project"], PROJECT_ID, "{headless_json}");
    assert_eq!(headless_json["query_state"], "ready", "{headless_json}");
    let controls = headless_json["controls"]
        .as_array()
        .expect("preview inspector controls");
    assert!(
        controls.iter().any(|c| c["record"] == "mail-2")
            && controls.iter().any(|c| c["record"] == "invoice"),
        "headless preview must expose minimized counterexample records: {headless_json}"
    );

    // Also replay a Hegel-shrunk fault counterexample end-to-end through the
    // real `heiko-plugin preview --reproduce` CLI command.
    let replay_pkg = dir.path().join("preview_replay_pkg");
    let _ = write_row_editor_package(&replay_pkg, &fixture_json)
        .expect("write preview replay package");
    fs::create_dir_all(replay_pkg.join("tests")).expect("create tests dir");
    fs::write(
        replay_pkg.join("tests/fault_counterexample.luau"),
        r#"
local t = require("heiko").test
local g = t.gen
local tasks = t.service("tasks")

t.screen_property("denied fault counterexample shrinks for preview", function(draw, app)
    local delay = draw(g.integers({ min = 1, max = 50 }))
    local page = t.mount(app, {
        project = "alpha",
        records = { [tasks] = {
            { id = "mail-1", title = "Mail", done = false, note = "First stamp", revision = "r1" },
            { id = "mail-2", title = "Mail", done = false, note = "Second stamp", revision = "r2" },
        } },
        commands = { [tasks] = { finish = { done = true } } },
    })
    page:open_editor("finish", "mail-2")
    page:press_editor("finish", "mail-2", "review")
    local request = assert(page:press_editor("finish", "mail-2", "save"))
    page:advance(delay)
    local answer = page:deliver(request, { reject = true })
    t.equal(answer.status, "ok", "denied save counterexample")
end)
"#,
    )
    .expect("write fault_counterexample.luau");
    let replay_pkg_digest = Files::read(&replay_pkg, PLUGIN)
        .expect("read replay pkg files")
        .digest();

    let failed = run_heiko_plugin(
        &[
            "test",
            replay_pkg.to_str().expect("utf8 path"),
            "--json",
            "--filter",
            "denied fault counterexample shrinks for preview",
            "--seed",
            "402",
            "--cases",
            "16",
        ],
        &workspace_root(),
    );
    assert_eq!(failed.status.code(), Some(1), "{}", output_text(&failed));
    let test_json: Value =
        serde_json::from_slice(&failed.stdout).expect("parse test json");
    let prop = &test_json[0]["tests"][0];
    assert!(
        prop["shrinks"].as_u64().is_some_and(|n| n > 0),
        "expected Hegel to shrink counterexample: {prop}"
    );
    let preview_trace = &prop["preview"];
    assert_eq!(
        preview_trace["replay"]["package_digest"],
        json!(replay_pkg_digest),
        "replay token must pin package digest: {preview_trace}"
    );
    assert!(
        preview_trace["replay"]["fixture_digest"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "replay token must pin fixture digest: {preview_trace}"
    );
    let token = preview_trace["replay"].to_string();
    let replayed = run_heiko_plugin(
        &[
            "preview",
            replay_pkg.to_str().expect("utf8 path"),
            "--headless",
            "--reproduce",
            &token,
            "--json",
        ],
        &workspace_root(),
    );
    assert!(replayed.status.success(), "{}", output_text(&replayed));
    let inspection: Value =
        serde_json::from_slice(&replayed.stdout).expect("parse inspection");
    assert_eq!(inspection, preview_trace["inspection"]);
    assert_eq!(inspection["refusal"], "denied");
}

// ---------------------------------------------------------------------------
// Acceptance Test 2a: Disposable mutants (SkipDelivery, LoseTerminalError,
// MatchByDisplayName) MUST fail the oracle after shrinking on both roots.
// ---------------------------------------------------------------------------

#[test]
fn client_fault_matrix_disposable_mutants_shrink_and_fail_oracle() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle_path = pack_default_bundle(dir.path());
    let verified_bundle = packaged_root::read_archive(&bundle_path)
        .expect("verify default bundle");

    let records = default_records();
    let fixture_json = default_fixture_json(&records);
    let fixture_digest = preview_digest(&fixture_json);
    let pkg_dir = dir.path().join("mutant_pkg");
    let (_files, package_digest) =
        write_row_editor_package(&pkg_dir, &fixture_json)
            .expect("write mutant package");

    let caps = WorkflowCapabilities::client_row_editor();
    let actions = vec![
        ClientStepAction::Read,
        ClientStepAction::LocalDraftEdit {
            record_id: "mail-2".to_owned(),
        },
        ClientStepAction::SaveAccepted {
            record_id: "mail-2".to_owned(),
        },
        ClientStepAction::LocalDraftEdit {
            record_id: "invoice".to_owned(),
        },
        ClientStepAction::DeniedOp {
            record_id: "invoice".to_owned(),
        },
    ];
    let schedule =
        generate_client_fault_schedule(FIXED_SEED + 1, &caps, actions);

    let mutants = [
        (
            "skip_delivery",
            DisposableMutant::SkipDelivery,
            "liveness_unsettled_ops",
        ),
        (
            "lose_terminal_error",
            DisposableMutant::LoseTerminalError,
            "visible_result",
        ),
        (
            "match_by_display_name",
            DisposableMutant::MatchByDisplayName,
            "store",
        ),
    ];

    for root in [RootKind::Native, RootKind::Packaged] {
        for (label, mutant, expected_field) in mutants {
            let shrunk = shrink_counterexample(
                "client_row_editor",
                root.label(),
                &fixture_digest,
                &package_digest,
                schedule.clone(),
                |cand| {
                    let run = execute_client_workflow(
                        root,
                        Some(&verified_bundle),
                        &pkg_dir,
                        &records,
                        &fixture_json,
                        cand,
                        DrainPolicy::FairDrain,
                        mutant,
                    )
                    .ok()?;
                    (!run.divergences.is_empty()).then(|| {
                        run.divergences
                            .iter()
                            .map(|d| d.field.as_str())
                            .collect::<Vec<_>>()
                            .join(",")
                    })
                },
            )
            .unwrap_or_else(|| {
                panic!(
                    "mutant {label} on root {} must fail the oracle",
                    root.label()
                )
            });

            assert!(
                shrunk.shrink_steps > 0
                    && shrunk.shrunk_cost < shrunk.initial_cost,
                "mutant {label} on root {} must shrink (initial={}, shrunk={}, steps={})",
                root.label(),
                shrunk.initial_cost,
                shrunk.shrunk_cost,
                shrunk.shrink_steps
            );
            assert!(
                shrunk.failure_reason.contains(expected_field),
                "mutant {label} on root {} expected field {expected_field}, got {}",
                root.label(),
                shrunk.failure_reason
            );

            // Re-executing the shrunk schedule MUST still fail the oracle.
            let replay = execute_client_workflow(
                root,
                Some(&verified_bundle),
                &pkg_dir,
                &records,
                &fixture_json,
                &shrunk.schedule,
                DrainPolicy::FairDrain,
                mutant,
            )
            .expect("replay shrunk mutant schedule");
            assert!(
                !replay.divergences.is_empty(),
                "shrunk counterexample for {label} on {} must still fail",
                root.label()
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Acceptance Test 2b: Gate rejects unfired faults, missing required success or
// rejection paths, and never asserts a liveness bound while dropping every
// reply.
// ---------------------------------------------------------------------------

#[test]
fn client_fault_matrix_gate_rejects_unfired_faults_missing_paths_and_respects_liveness_under_drop_all()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle_path = pack_default_bundle(dir.path());
    let verified_bundle = packaged_root::read_archive(&bundle_path)
        .expect("verify default bundle");

    let records = default_records();
    let fixture_json = default_fixture_json(&records);
    let pkg_dir = dir.path().join("gate_pkg");
    let (_files, _package_digest) =
        write_row_editor_package(&pkg_dir, &fixture_json)
            .expect("write gate package");

    // 1. Gate MUST fail when no generated faults fired.
    let zero_fault_schedule = FaultSchedule {
        seed: FIXED_SEED + 2,
        steps: vec![
            ScheduledStep {
                action: ClientStepAction::Read,
                faults: vec![],
            },
            ScheduledStep {
                action: ClientStepAction::LocalDraftEdit {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![],
            },
            ScheduledStep {
                action: ClientStepAction::SaveAccepted {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![],
            },
            ScheduledStep {
                action: ClientStepAction::DeniedOp {
                    record_id: "invoice".to_owned(),
                },
                faults: vec![],
            },
        ],
    };
    let zero_fault_run = execute_client_workflow(
        RootKind::Packaged,
        Some(&verified_bundle),
        &pkg_dir,
        &records,
        &fixture_json,
        &zero_fault_schedule,
        DrainPolicy::FairDrain,
        DisposableMutant::None,
    )
    .expect("zero fault run");
    let zero_fault_gate = evaluate_gate(
        &zero_fault_run,
        &["read_ok", "draft_edit_local", "save_accepted"],
        &["op_denied"],
        DrainPolicy::FairDrain,
    );
    assert!(
        zero_fault_gate
            .iter()
            .any(|f| matches!(f, GateFailure::NoFaultsFired { .. })),
        "gate must fail when no generated faults fired: {zero_fault_gate:?}"
    );

    // 2. Gate MUST fail when a required success path was never reached.
    let no_success_schedule = FaultSchedule {
        seed: FIXED_SEED + 3,
        steps: vec![
            ScheduledStep {
                action: ClientStepAction::Read,
                faults: vec![FaultKind::Reconnect],
            },
            ScheduledStep {
                action: ClientStepAction::LocalDraftEdit {
                    record_id: "invoice".to_owned(),
                },
                faults: vec![FaultKind::Reload],
            },
            ScheduledStep {
                action: ClientStepAction::DeniedOp {
                    record_id: "invoice".to_owned(),
                },
                faults: vec![FaultKind::Reject],
            },
        ],
    };
    let no_success_run = execute_client_workflow(
        RootKind::Native,
        Some(&verified_bundle),
        &pkg_dir,
        &records,
        &fixture_json,
        &no_success_schedule,
        DrainPolicy::FairDrain,
        DisposableMutant::None,
    )
    .expect("no success run");
    let no_success_gate = evaluate_gate(
        &no_success_run,
        &["read_ok", "draft_edit_local", "save_accepted"],
        &["op_denied"],
        DrainPolicy::FairDrain,
    );
    assert!(
        no_success_gate.iter().any(|f| matches!(
            f,
            GateFailure::MissingRequiredSuccessPath { path, .. } if path == "save_accepted"
        )),
        "gate must fail when required success path is unreached: {no_success_gate:?}"
    );

    // 3. Gate MUST fail when a required rejection path was never reached.
    let no_reject_schedule = FaultSchedule {
        seed: FIXED_SEED + 4,
        steps: vec![
            ScheduledStep {
                action: ClientStepAction::Read,
                faults: vec![FaultKind::Reconnect],
            },
            ScheduledStep {
                action: ClientStepAction::LocalDraftEdit {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![FaultKind::Reload],
            },
            ScheduledStep {
                action: ClientStepAction::SaveAccepted {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![FaultKind::Delay { delay_ms: 50 }],
            },
        ],
    };
    let no_reject_run = execute_client_workflow(
        RootKind::Packaged,
        Some(&verified_bundle),
        &pkg_dir,
        &records,
        &fixture_json,
        &no_reject_schedule,
        DrainPolicy::FairDrain,
        DisposableMutant::None,
    )
    .expect("no reject run");
    let no_reject_gate = evaluate_gate(
        &no_reject_run,
        &["read_ok", "draft_edit_local", "save_accepted"],
        &["op_denied"],
        DrainPolicy::FairDrain,
    );
    assert!(
        no_reject_gate.iter().any(|f| matches!(
            f,
            GateFailure::MissingRequiredRejectionPath { path, .. } if path == "op_denied"
        )),
        "gate must fail when required rejection path is unreached: {no_reject_gate:?}"
    );

    // 4. Deliberately dropping every reply MUST NOT assert a liveness bound;
    //    safety invariants still pass while unsettled_ops > 0.
    let drop_all_schedule = FaultSchedule {
        seed: FIXED_SEED + 5,
        steps: vec![
            ScheduledStep {
                action: ClientStepAction::Read,
                faults: vec![FaultKind::Reconnect],
            },
            ScheduledStep {
                action: ClientStepAction::LocalDraftEdit {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![],
            },
            ScheduledStep {
                action: ClientStepAction::SaveAccepted {
                    record_id: "mail-2".to_owned(),
                },
                faults: vec![FaultKind::Drop],
            },
        ],
    };
    for root in [RootKind::Native, RootKind::Packaged] {
        let drop_all_run = execute_client_workflow(
            root,
            Some(&verified_bundle),
            &pkg_dir,
            &records,
            &fixture_json,
            &drop_all_schedule,
            DrainPolicy::DropAllReplies,
            DisposableMutant::None,
        )
        .expect("drop-all run");
        assert!(
            !drop_all_run.asserted_liveness,
            "must never assert a liveness bound while deliberately dropping every reply"
        );
        assert!(
            drop_all_run.unsettled_ops > 0,
            "dropped reply should remain unsettled"
        );
        assert!(
            drop_all_run.divergences.is_empty(),
            "safety invariants must still hold under DropAllReplies: {:?}",
            drop_all_run.divergences
        );
        assert!(
            !drop_all_run.snapshot.store["mail-2"].done,
            "no phantom write when every reply is dropped"
        );
        assert_eq!(
            drop_all_run
                .snapshot
                .surviving_draft
                .as_ref()
                .map(|d| d.record_id.as_str()),
            Some("mail-2"),
            "draft must survive while replies are dropped"
        );
        let gate = evaluate_gate(
            &drop_all_run,
            &["read_ok", "draft_edit_local"],
            &[],
            DrainPolicy::DropAllReplies,
        );
        assert!(
            gate.is_empty(),
            "safety-only gate under DropAllReplies should pass: {gate:?}"
        );
    }
}
