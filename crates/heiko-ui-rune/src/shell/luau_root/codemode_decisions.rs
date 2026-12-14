//! Bounded host projection, trusted native promotion confirmation slot, and
//! digest-pinned action dispatch for `heiko-codemode` selection and promotion
//! decisions (#380).
//!
//! Unifies `inspector_tree`, `inbox_items` (`promotion:{run}:{request_id}`),
//! and `STATUS` (`heiko-codemode`) from live `heiko-codemode` plugin state
//! while keeping raw module source out of untrusted client snapshots. Final
//! `Approve promotion` confirmation executes exclusively inside
//! [`PROMOTION_REVIEW_SLOT`] under native control.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::{
    codemode_decisions::{
        Action,
        Binding,
        MAX_INBOX_ITEMS,
        MAX_MODULE_ROWS,
        MAX_PROMOTIONS,
        MAX_STORE_ROWS,
        MAX_STORE_VALUE_PREVIEW,
        ModuleScope,
        ModuleVersionRow,
        PromotionRequestRow,
        PromotionStatus,
        StatusSummary,
        StoreEntry,
        View,
    },
    operation::OperationId,
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_state::{route::Route, view::RunView, workspace::WorkspaceEvent};
use rune::{El, col, row, text};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{canonical_digest as digest, display_capped as display};
use crate::state::RuneShellState;

pub(super) const PROMOTION_REVIEW_SLOT: &str =
    heiko_ui_client::codemode_decisions::PROMOTION_REVIEW_SLOT;

const PLUGIN: &str = "heiko-codemode";
const TOOL_NAME: &str = "codemode";
const UI_NAMESPACE: &str = "heiko-codemode-decisions";
const ACTIVE_REVIEW_KEY: &str = "active_promotion_review";
const DECIDED_PREFIX: &str = "decided:";
const LAST_ERROR_KEY: &str = "last_error";
const TRACKER_KEY: &str = "in_flight_actions";

/// Mirror of `heiko_codemode::modules::Definition` for reading folded plugin
/// state without coupling `heiko-ui-rune` directly to the plugin crate.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeDefinition {
    name: String,
    version: String,
    source: String,
    signatures: Value,
    dependencies: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeTestReport {
    passed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeModuleTest {
    result: CodemodeTestReport,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeLibrary {
    versions: BTreeMap<String, CodemodeDefinition>,
    selected: BTreeMap<String, String>,
    tests: BTreeMap<String, Vec<CodemodeModuleTest>>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeRepositoryPin {
    owner: String,
    selected: BTreeMap<String, String>,
    versions: BTreeMap<String, CodemodeDefinition>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodePromotionRequest {
    id: String,
    owner: String,
    repository_scope: String,
    repository_key: String,
    root: CodemodeDefinition,
    versions: BTreeMap<String, CodemodeDefinition>,
    tests: Vec<Value>,
    digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum CodemodePromotionDecision {
    Approved,
    Declined,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct CodemodePromotionTerminal {
    request_id: String,
    owner: String,
    digest: String,
    decision: Option<CodemodePromotionDecision>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum CodemodePromotionRecord {
    Requested(Box<CodemodePromotionRequest>),
    Decided(CodemodePromotionTerminal),
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
struct CodemodeState {
    store: BTreeMap<String, Value>,
    writes: usize,
    modules: CodemodeLibrary,
    repository_pins: BTreeMap<String, CodemodeRepositoryPin>,
    promotions: Vec<CodemodePromotionRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ActivePromotionReview {
    run_id: String,
    request_id: String,
    content_digest: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DecidedPromotion {
    content_digest: String,
    approved: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum InFlightKind {
    Select { library: String, version: String },
    Promote { request_id: String, approved: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct InFlightAction {
    run_id: String,
    digest: String,
    kind: InFlightKind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ActionTracker {
    #[serde(default)]
    in_flight: BTreeMap<String, InFlightAction>,
}

/// Private host-side review target holding the exact Luau module source for
/// [`PROMOTION_REVIEW_SLOT`]. Never serialized into [`View`].
#[derive(Clone, Debug, PartialEq, Eq)]
struct ReviewTarget {
    run_id: String,
    request_id: String,
    module_name: String,
    version: String,
    repo_scope: String,
    repo_key: String,
    content_digest: String,
    source: String,
    test_count: usize,
}

fn valid_version(version: &str) -> bool {
    version.len() == 64
        && version
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn short_version(version: &str) -> String {
    version.chars().take(8).collect()
}

pub(crate) fn promotion_item_id(run_id: &str, request_id: &str) -> String {
    format!("promotion:{run_id}:{request_id}")
}

fn module_source_digest(def: &CodemodeDefinition) -> String {
    digest((
        &def.name,
        &def.version,
        &def.source,
        &def.signatures,
        &def.dependencies,
    ))
}

fn promotion_content_digest(req: &CodemodePromotionRequest) -> String {
    digest((
        &req.id,
        &req.owner,
        &req.repository_scope,
        &req.repository_key,
        &req.root.name,
        &req.root.version,
        &req.root.source,
        &req.root.signatures,
        &req.root.dependencies,
        &req.digest,
    ))
}

fn read_codemode_state(run: &RunView) -> Option<CodemodeState> {
    let raw = run.plugin_states.get(PLUGIN)?;
    serde_json::from_value(raw.json().clone()).ok()
}

fn decided_key(run_id: &str, request_id: &str) -> String {
    format!("{DECIDED_PREFIX}{run_id}\u{1f}{request_id}")
}

fn read_active_review(state: &RuneShellState) -> Option<ActivePromotionReview> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(ACTIVE_REVIEW_KEY))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_active_review(
    state: &mut RuneShellState,
    review: &ActivePromotionReview,
) {
    if let Ok(value) = serde_json::to_value(review) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(ACTIVE_REVIEW_KEY.to_owned(), value);
    }
}

fn clear_active_review(state: &mut RuneShellState) {
    if let Some(map) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        map.remove(ACTIVE_REVIEW_KEY);
    }
}

fn read_decided(
    state: &RuneShellState,
    run_id: &str,
    request_id: &str,
) -> Option<DecidedPromotion> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(&decided_key(run_id, request_id)))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
}

fn write_decided(
    state: &mut RuneShellState,
    run_id: &str,
    request_id: &str,
    record: &DecidedPromotion,
) {
    if let Ok(value) = serde_json::to_value(record) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(decided_key(run_id, request_id), value);
    }
}

fn clear_decided(state: &mut RuneShellState, run_id: &str, request_id: &str) {
    if let Some(map) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        map.remove(&decided_key(run_id, request_id));
    }
}

fn read_last_error(state: &RuneShellState) -> Option<String> {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(LAST_ERROR_KEY))
        .and_then(Value::as_str)
        .filter(|msg| !msg.trim().is_empty())
        .map(|msg| display(msg.trim(), 320))
}

fn write_last_error(state: &mut RuneShellState, message: &str) {
    let text = display(message.trim(), 320);
    if !text.is_empty() {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(LAST_ERROR_KEY.to_owned(), Value::String(text));
    }
}

fn clear_last_error(state: &mut RuneShellState) {
    if let Some(map) = state.local_plugin_ui.get_mut(UI_NAMESPACE) {
        map.remove(LAST_ERROR_KEY);
    }
}

fn read_tracker(state: &RuneShellState) -> ActionTracker {
    state
        .local_plugin_ui
        .get(UI_NAMESPACE)
        .and_then(|map| map.get(TRACKER_KEY))
        .and_then(|value| serde_json::from_value(value.clone()).ok())
        .unwrap_or_default()
}

fn write_tracker(state: &mut RuneShellState, tracker: &ActionTracker) {
    if let Ok(value) = serde_json::to_value(tracker) {
        state
            .local_plugin_ui
            .entry(UI_NAMESPACE)
            .or_default()
            .insert(TRACKER_KEY.to_owned(), value);
    }
}

/// Preserves provider ordering of promotion requests owned by `run_id`,
/// deduplicating repeated records by `request.id` (matching
/// `heiko_codemode::ui::model::requests_of`).
fn requests_of<'a>(
    records: &'a [CodemodePromotionRecord],
    run_id: &str,
) -> Vec<&'a CodemodePromotionRequest> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for record in records {
        if let CodemodePromotionRecord::Requested(req) = record
            && req.owner == run_id
            && !req.id.is_empty()
            && seen.insert(req.id.as_str())
        {
            out.push(req.as_ref());
        }
    }
    out
}

fn promotion_status(
    state: &RuneShellState,
    records: &[CodemodePromotionRecord],
    req: &CodemodePromotionRequest,
    content_digest: &str,
) -> PromotionStatus {
    let mut durable = Vec::new();
    for record in records {
        if let CodemodePromotionRecord::Decided(term) = record
            && term.request_id == req.id
            && term.owner == req.owner
            && term.digest == req.digest
            && let Some(decision) = term.decision
        {
            durable.push(decision);
        }
    }
    match durable.as_slice() {
        [CodemodePromotionDecision::Approved] => {
            return PromotionStatus::Approved;
        }
        [CodemodePromotionDecision::Declined] => {
            return PromotionStatus::Declined;
        }
        [] => {}
        // Conflicting durable decisions must never remain approvable.
        _ => return PromotionStatus::Declined,
    }
    if let Some(local) = read_decided(state, &req.owner, &req.id)
        && local.content_digest == content_digest
    {
        return if local.approved {
            PromotionStatus::Approved
        } else {
            PromotionStatus::Declined
        };
    }
    PromotionStatus::Pending
}

fn build_promotion_row(
    run_id: &str,
    req: &CodemodePromotionRequest,
    content_digest: String,
    status: PromotionStatus,
) -> PromotionRequestRow {
    let module = format!("{}@{}", req.root.name, req.root.version);
    PromotionRequestRow {
        item_id: promotion_item_id(run_id, &req.id),
        run_id: run_id.to_owned(),
        request_id: req.id.clone(),
        module_name: req.root.name.clone(),
        version: req.root.version.clone(),
        repo_scope: display(&req.repository_scope, 128),
        repo_key: display(&req.repository_key, 128),
        content_digest,
        status,
        prompt: format!(
            "A run asks to keep {module} for the repository's runs"
        ),
    }
}

fn build_review_target(
    run_id: &str,
    req: &CodemodePromotionRequest,
    content_digest: String,
) -> ReviewTarget {
    ReviewTarget {
        run_id: run_id.to_owned(),
        request_id: req.id.clone(),
        module_name: req.root.name.clone(),
        version: req.root.version.clone(),
        repo_scope: display(&req.repository_scope, 128),
        repo_key: display(&req.repository_key, 128),
        content_digest,
        source: req.root.source.clone(),
        test_count: req.tests.len(),
    }
}

fn collect_modules(run_id: &str, cm: &CodemodeState) -> Vec<ModuleVersionRow> {
    let mut rows = Vec::new();

    // 1. Repository pin modules (matches `repository_section` order).
    if let Some(pin) = cm.repository_pins.get(run_id)
        && pin.owner == run_id
    {
        for (name, version) in &pin.selected {
            if rows.len() >= MAX_MODULE_ROWS {
                break;
            }
            if let Some(def) = pin.versions.get(version)
                && def.name == *name
            {
                let short = short_version(&def.version);
                rows.push(ModuleVersionRow {
                    run_id: run_id.to_owned(),
                    library: def.name.clone(),
                    version: def.version.clone(),
                    label: format!("{}@{short}", def.name),
                    short_version: short,
                    selected: true,
                    source_digest: module_source_digest(def),
                    passed_tests: 0,
                    total_tests: 0,
                    scope: ModuleScope::Pin,
                });
            }
        }
        for def in pin.versions.values() {
            if rows.len() >= MAX_MODULE_ROWS {
                break;
            }
            if pin
                .selected
                .get(&def.name)
                .is_some_and(|version| version == &def.version)
            {
                continue;
            }
            let short = short_version(&def.version);
            rows.push(ModuleVersionRow {
                run_id: run_id.to_owned(),
                library: def.name.clone(),
                version: def.version.clone(),
                label: format!("{}@{short}", def.name),
                short_version: short,
                selected: false,
                source_digest: module_source_digest(def),
                passed_tests: 0,
                total_tests: 0,
                scope: ModuleScope::Pin,
            });
        }
    }

    // 2. Run's own scratch modules (matches `modules_section` order:
    //    selected version first, then previous versions for each library).
    for (name, selected_ver) in &cm.modules.selected {
        if rows.len() >= MAX_MODULE_ROWS {
            break;
        }
        if let Some(def) = cm.modules.versions.get(selected_ver)
            && def.name == *name
        {
            let tests = cm
                .modules
                .tests
                .get(&def.version)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let passed = tests.iter().filter(|t| t.result.passed).count();
            let short = short_version(&def.version);
            rows.push(ModuleVersionRow {
                run_id: run_id.to_owned(),
                library: def.name.clone(),
                version: def.version.clone(),
                label: format!("{}@{short}", def.name),
                short_version: short,
                selected: true,
                source_digest: module_source_digest(def),
                passed_tests: passed,
                total_tests: tests.len(),
                scope: ModuleScope::Run,
            });
        }
        for def in cm.modules.versions.values() {
            if rows.len() >= MAX_MODULE_ROWS {
                break;
            }
            if def.name != *name || def.version == *selected_ver {
                continue;
            }
            let tests = cm
                .modules
                .tests
                .get(&def.version)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let passed = tests.iter().filter(|t| t.result.passed).count();
            let short = short_version(&def.version);
            rows.push(ModuleVersionRow {
                run_id: run_id.to_owned(),
                library: def.name.clone(),
                version: def.version.clone(),
                label: format!("{}@{short}", def.name),
                short_version: short,
                selected: false,
                source_digest: module_source_digest(def),
                passed_tests: passed,
                total_tests: tests.len(),
                scope: ModuleScope::Run,
            });
        }
    }

    rows
}

fn build_status(run: &RunView, cm: &CodemodeState) -> StatusSummary {
    let scripts = run
        .cards()
        .iter()
        .filter(|card| card.tool == TOOL_NAME)
        .count();
    let stored_keys = cm.store.len();
    let state_text = match (scripts, stored_keys) {
        (0, 0) => "no scripts yet".to_owned(),
        (n, keys) => {
            let noun = if n == 1 { "script" } else { "scripts" };
            format!("{n} {noun} · {keys} stored")
        }
    };
    StatusSummary {
        owner: PLUGIN.to_owned(),
        state: state_text,
        scripts,
        stored_keys,
    }
}

fn validate_selection_against_state(
    cm: &CodemodeState,
    library: &str,
    version: &str,
    source_digest: &str,
) -> Result<(), String> {
    if !valid_version(version) {
        return Err("That module version is unsupported".to_owned());
    }
    match cm.modules.versions.get(version) {
        Some(def) if def.name == library => {
            if module_source_digest(def) != source_digest {
                Err("The saved module definition changed before selection"
                    .to_owned())
            } else {
                Ok(())
            }
        }
        Some(_) => Err("That version belongs to another module".to_owned()),
        None => Err("That module version is missing from this run".to_owned()),
    }
}

#[derive(PartialEq)]
pub(super) struct CodemodeDecisions {
    pub(super) view: View,
    review: Option<ReviewTarget>,
}

impl CodemodeDecisions {
    pub(super) fn capture(state: &RuneShellState) -> Option<Self> {
        let active_review = read_active_review(state);
        let last_error = read_last_error(state);

        state.with_workspace(|workspace| {
            let active_project =
                workspace.active_project_id().map(|id| id.0.clone());

            let mut active_run_id: Option<String> = None;
            let mut status: Option<StatusSummary> = None;
            let mut store_count: usize = 0;
            let mut store_rows: Vec<StoreEntry> = Vec::new();
            let mut modules: Vec<ModuleVersionRow> = Vec::new();
            let mut promotions: Vec<PromotionRequestRow> = Vec::new();
            let mut review_candidates: Vec<ReviewTarget> = Vec::new();

            if let Route::Run(run_id) = workspace.route()
                && let Some(run) =
                    workspace.synced.runs.iter().find(|r| r.id == *run_id)
                && let Some(cm) = read_codemode_state(run)
            {
                let run_str = run.id.0.to_string();
                active_run_id = Some(run_str.clone());
                status = Some(build_status(run, &cm));
                store_count = cm.store.len();
                store_rows = cm
                    .store
                    .iter()
                    .take(MAX_STORE_ROWS)
                    .map(|(k, v)| StoreEntry {
                        key: display(k, 128),
                        value_preview: display(
                            &v.to_string(),
                            MAX_STORE_VALUE_PREVIEW,
                        ),
                    })
                    .collect();
                modules = collect_modules(&run_str, &cm);

                for req in requests_of(&cm.promotions, &run_str)
                    .into_iter()
                    .take(MAX_PROMOTIONS)
                {
                    let content_digest = promotion_content_digest(req);
                    let req_status = promotion_status(
                        state,
                        &cm.promotions,
                        req,
                        &content_digest,
                    );
                    if req_status == PromotionStatus::Pending {
                        review_candidates.push(build_review_target(
                            &run_str,
                            req,
                            content_digest.clone(),
                        ));
                    }
                    promotions.push(build_promotion_row(
                        &run_str,
                        req,
                        content_digest,
                        req_status,
                    ));
                }
            }

            // Collect pending promotion requests across runs in the active
            // project for Inbox, preserving provider order and deduping by
            // `item_id` (`promotion:{run}:{request_id}`).
            let mut seen_inbox = BTreeSet::new();
            let mut inbox_items: Vec<PromotionRequestRow> = Vec::new();
            for run in &workspace.synced.runs {
                if let Some(proj) = active_project.as_deref()
                    && run.project.as_str() != proj
                {
                    continue;
                }
                let Some(cm) = read_codemode_state(run) else {
                    continue;
                };
                let run_str = run.id.0.to_string();
                for req in requests_of(&cm.promotions, &run_str) {
                    if inbox_items.len() >= MAX_INBOX_ITEMS {
                        break;
                    }
                    let content_digest = promotion_content_digest(req);
                    let req_status = promotion_status(
                        state,
                        &cm.promotions,
                        req,
                        &content_digest,
                    );
                    if req_status != PromotionStatus::Pending {
                        continue;
                    }
                    let row = build_promotion_row(
                        &run_str,
                        req,
                        content_digest.clone(),
                        req_status,
                    );
                    if seen_inbox.insert(row.item_id.clone()) {
                        if !review_candidates.iter().any(|c| {
                            c.run_id == run_str
                                && c.request_id == req.id
                                && c.content_digest == content_digest
                        }) {
                            review_candidates.push(build_review_target(
                                &run_str,
                                req,
                                content_digest,
                            ));
                        }
                        inbox_items.push(row);
                    }
                }
            }
            inbox_items.sort_by(|a, b| a.run_id.cmp(&b.run_id));

            // Resolve the trusted native promotion review target strictly
            // against live pending requests matching the opened
            // `(run_id, request_id, content_digest)`.
            let review = active_review.as_ref().and_then(|active| {
                review_candidates
                    .iter()
                    .find(|candidate| {
                        candidate.run_id == active.run_id
                            && candidate.request_id == active.request_id
                            && candidate.content_digest == active.content_digest
                    })
                    .cloned()
            });
            let has_review_slot = review.is_some();

            let has_any = active_run_id.is_some()
                || !inbox_items.is_empty()
                || last_error.is_some();
            if !has_any {
                return None;
            }

            let revision = digest((
                &active_run_id,
                &status,
                store_count,
                &store_rows,
                &modules,
                &promotions,
                &inbox_items,
                has_review_slot,
                &last_error,
            ));

            Some(Self {
                view: View {
                    revision,
                    run_id: active_run_id,
                    status,
                    store_count,
                    store_rows,
                    modules,
                    promotions,
                    inbox_items,
                    has_review_slot,
                    last_error,
                },
                review,
            })
        })
    }

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        let Some(live) = Self::capture(state) else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::SelectVersion {
                run_id,
                library,
                version,
                source_digest,
            } => {
                let validation = state.with_workspace(|workspace| {
                    let Route::Run(active_run) = workspace.route() else {
                        return Err(
                            "No active run for module selection".to_owned()
                        );
                    };
                    if active_run.0.as_ref() != run_id {
                        return Err(
                            "That version belongs to another run".to_owned()
                        );
                    }
                    let Some(run) = workspace
                        .synced
                        .runs
                        .iter()
                        .find(|r| r.id.0.as_ref() == run_id)
                    else {
                        return Err(
                            "That run is no longer available".to_owned()
                        );
                    };
                    let Some(cm) = read_codemode_state(run) else {
                        return Err(
                            "Codemode state is unavailable for this run"
                                .to_owned(),
                        );
                    };
                    validate_selection_against_state(
                        &cm,
                        library,
                        version,
                        source_digest,
                    )
                });

                match validation {
                    Ok(()) => {
                        clear_last_error(state);
                        let op_id = OperationId::new().to_string();
                        let mut tracker = read_tracker(state);
                        tracker.in_flight.insert(
                            op_id.clone(),
                            InFlightAction {
                                run_id: run_id.clone(),
                                digest: source_digest.clone(),
                                kind: InFlightKind::Select {
                                    library: library.clone(),
                                    version: version.clone(),
                                },
                            },
                        );
                        write_tracker(state, &tracker);
                        state.pending_workspace_events.push(
                            WorkspaceEvent::PluginAct {
                                plugin: PLUGIN.to_owned(),
                                action: json!({
                                    "action": "select",
                                    "run": run_id,
                                    "name": library,
                                    "version": version,
                                }),
                                asker: None,
                                setup_scope: None,
                                request: Some(op_id),
                            },
                        );
                    }
                    Err(err) => {
                        write_last_error(state, &err);
                    }
                }
            }
            Action::OpenPromotionReview {
                run_id,
                request_id,
                content_digest,
            } => {
                clear_last_error(state);
                write_active_review(
                    state,
                    &ActivePromotionReview {
                        run_id: run_id.clone(),
                        request_id: request_id.clone(),
                        content_digest: content_digest.clone(),
                    },
                );
            }
            Action::DeclinePromotion {
                run_id,
                request_id,
                content_digest,
            } => {
                let _ = submit_reviewed_promotion(
                    state,
                    run_id,
                    request_id,
                    content_digest,
                    false,
                );
            }
        }
    }

    /// Renders the trusted native promotion confirmation card
    /// ([`PROMOTION_REVIEW_SLOT`]).
    ///
    /// `Approve promotion` and `Decline promotion` are bound directly to the
    /// reviewed `(run_id, request_id, content_digest)` and re-validated
    /// against live host state before emitting `Action::Promote`.
    pub(super) fn draw_review(&self, theme: &Theme) -> Option<El> {
        let target = self.review.as_ref()?;
        let approve_run = target.run_id.clone();
        let approve_req = target.request_id.clone();
        let approve_digest = target.content_digest.clone();
        let decline_run = target.run_id.clone();
        let decline_req = target.request_id.clone();
        let decline_digest = target.content_digest.clone();
        let short = short_version(&target.version);

        let code = col()
            .key("codemode-promotion-review-source")
            .w_full()
            .padding(sp(2.0))
            .fill(theme.well)
            .radius(radius::CARD)
            .border(size::LINE, theme.border)
            .gap(sp(1.0))
            .child(
                text(format!("{}@{}", target.module_name, target.version))
                    .font(mono_style(12.0, Weight::SEMIBOLD))
                    .color(theme.muted),
            )
            .child(
                text(target.source.trim_end().to_owned())
                    .font(mono_style(13.0, Weight::NORMAL))
                    .color(theme.text),
            );

        let buttons = row()
            .gap(sp(2.0))
            .child(
                pieces::btn(
                    "Approve promotion",
                    BtnKind::Primary,
                    BtnSize::Medium,
                    theme,
                )
                .key("codemode-promotion-approve")
                .on_press(move |state: &mut RuneShellState| {
                    submit_reviewed_promotion(
                        state,
                        &approve_run,
                        &approve_req,
                        &approve_digest,
                        true,
                    );
                }),
            )
            .child(
                pieces::btn(
                    "Decline promotion",
                    BtnKind::Secondary,
                    BtnSize::Medium,
                    theme,
                )
                .key("codemode-promotion-decline")
                .on_press(move |state: &mut RuneShellState| {
                    submit_reviewed_promotion(
                        state,
                        &decline_run,
                        &decline_req,
                        &decline_digest,
                        false,
                    );
                }),
            )
            .child(
                pieces::btn("Cancel", BtnKind::Ghost, BtnSize::Medium, theme)
                    .key("codemode-promotion-cancel")
                    .on_press(|state: &mut RuneShellState| {
                        clear_active_review(state);
                    }),
            );

        Some(
            col()
                .key("codemode-promotion-review-slot")
                .w_full()
                .padding(sp(3.0))
                .fill(theme.card)
                .radius(radius::CARD)
                .border(size::LINE, theme.border)
                .gap(sp(2.0))
                .child(
                    text(format!(
                        "Approve promotion of {}@{short}?",
                        target.module_name
                    ))
                    .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                    .color(theme.text),
                )
                .child(
                    text(format!(
                        "Run {} · Repository {} · {} tests",
                        target.run_id, target.repo_scope, target.test_count
                    ))
                    .font(text_style(Type::CAPTION))
                    .color(theme.muted),
                )
                .child(code)
                .child(buttons),
        )
    }
}

/// Validates and dispatches a reviewed promotion decision against live host
/// state.
///
/// Rejects (returns `false`, emits zero events) when:
/// - the promotion was already decided (prevents repeated approval on
///   redraw/remount or across surfaces),
/// - the candidate was replaced (`content_digest` mismatch),
/// - the grant/request was withdrawn or moved to another project/run, or
/// - the candidate's module version is unsupported.
pub(crate) fn submit_reviewed_promotion(
    state: &mut RuneShellState,
    run_id: &str,
    request_id: &str,
    content_digest: &str,
    approved: bool,
) -> bool {
    if run_id.is_empty() || request_id.is_empty() || content_digest.is_empty() {
        clear_active_review(state);
        return false;
    }
    if let Some(existing) = read_decided(state, run_id, request_id)
        && existing.content_digest == content_digest
    {
        clear_active_review(state);
        return false;
    }

    let validation = state.with_workspace(|workspace| {
        let active_project = workspace.active_project_id();
        let Some(run) = workspace
            .synced
            .runs
            .iter()
            .find(|r| r.id.0.as_ref() == run_id)
        else {
            return Err("Promotion: run is no longer available".to_owned());
        };
        if let Some(proj) = active_project
            && run.project != proj
        {
            return Err("Promotion: run belongs to another project".to_owned());
        }
        let Some(cm) = read_codemode_state(run) else {
            return Err(
                "Promotion: codemode state is unavailable for this run"
                    .to_owned(),
            );
        };
        let Some(req) = requests_of(&cm.promotions, run_id)
            .into_iter()
            .find(|req| req.id == request_id)
        else {
            return Err(
                "Promotion: request was withdrawn or not found".to_owned()
            );
        };
        let live_digest = promotion_content_digest(req);
        if live_digest != content_digest {
            return Err(
                "Promotion: candidate changed after review opened".to_owned()
            );
        }
        if !valid_version(&req.root.version) {
            return Err(
                "Promotion: candidate module version is unsupported".to_owned()
            );
        }
        if promotion_status(state, &cm.promotions, req, &live_digest)
            != PromotionStatus::Pending
        {
            return Err("Promotion: request was already decided".to_owned());
        }
        Ok(())
    });

    if let Err(err) = validation {
        clear_active_review(state);
        write_last_error(state, &err);
        return false;
    }

    write_decided(
        state,
        run_id,
        request_id,
        &DecidedPromotion {
            content_digest: content_digest.to_owned(),
            approved,
        },
    );
    clear_active_review(state);
    clear_last_error(state);

    let op_id = OperationId::new().to_string();
    let mut tracker = read_tracker(state);
    tracker.in_flight.insert(
        op_id.clone(),
        InFlightAction {
            run_id: run_id.to_owned(),
            digest: content_digest.to_owned(),
            kind: InFlightKind::Promote {
                request_id: request_id.to_owned(),
                approved,
            },
        },
    );
    write_tracker(state, &tracker);

    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN.to_owned(),
            action: json!({
                "action": "promote",
                "run": run_id,
                "request_id": request_id,
                "decision": if approved { "approved" } else { "declined" },
            }),
            asker: None,
            setup_scope: None,
            request: Some(op_id),
        });
    true
}

/// Correlates `HostUpdate::PluginActionFinished` for `heiko-codemode` against
/// the exact in-flight action.
///
/// Late completions arriving after the candidate was replaced or the run
/// changed are dropped without mutating newer state. Current host rejections
/// surface in `View::last_error` and clear optimistic local promotion state so
/// the host rejection is never masked as success.
pub(crate) fn finish_action(
    state: &mut RuneShellState,
    plugin: &str,
    request: &str,
    error: Option<&str>,
) -> bool {
    if plugin != PLUGIN || request.is_empty() {
        return false;
    }
    let mut tracker = read_tracker(state);
    let Some(in_flight) = tracker.in_flight.remove(request) else {
        return false;
    };
    write_tracker(state, &tracker);

    let still_current = state.with_workspace(|workspace| {
        let Some(run) = workspace
            .synced
            .runs
            .iter()
            .find(|r| r.id.0.as_ref() == in_flight.run_id)
        else {
            return false;
        };
        let Some(cm) = read_codemode_state(run) else {
            return false;
        };
        match &in_flight.kind {
            InFlightKind::Select { library, version } => {
                cm.modules.versions.get(version).is_some_and(|def| {
                    def.name == *library
                        && module_source_digest(def) == in_flight.digest
                })
            }
            InFlightKind::Promote { request_id, .. } => {
                requests_of(&cm.promotions, &in_flight.run_id)
                    .into_iter()
                    .find(|req| req.id == *request_id)
                    .is_some_and(|req| {
                        promotion_content_digest(req) == in_flight.digest
                    })
            }
        }
    });

    if !still_current {
        // Late result for a replaced/withdrawn candidate: drop cleanly.
        return true;
    }

    if let Some(err) = error.map(str::trim).filter(|s| !s.is_empty()) {
        if let InFlightKind::Promote { request_id, .. } = &in_flight.kind {
            clear_decided(state, &in_flight.run_id, request_id);
        }
        write_last_error(state, err);
    } else {
        clear_last_error(state);
    }
    true
}

/// Surfaces `heiko_codemode::ui::ActionReply { error }` replies from the host
/// in `View::last_error`.
pub(crate) fn record_reply(
    state: &mut RuneShellState,
    plugin: &str,
    reply: &Value,
) -> bool {
    if plugin != PLUGIN {
        return false;
    }
    if let Some(err) = reply
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        write_last_error(state, err);
        return true;
    }
    false
}
