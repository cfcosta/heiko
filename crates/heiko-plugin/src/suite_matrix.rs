//! Root-matrix UI suite runner with explicit case accounting and semantic trace
//! comparison (issue #400).
//!
//! Enumerates registered test identities once, supplies identical seeds, case
//! counts, and input schedules to every configured root in isolated headless
//! Rune sessions, verifies the actual mounted root owner on every window, and
//! reports expected, selected, executed, passed, failed, and excluded cases by
//! reason.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use futures_util::stream::{self, StreamExt as _};
use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    screen_runner_with,
};
use heiko_luau_plugins::{TestKind, TestResult};
use heiko_luau_plugins_host::{
    packages::{self, Fixtures, Package},
    runtime::{
        Files,
        Progress,
        Root,
        ScreenRunner,
        ScreenSession,
        TestOptions,
        evaluate,
    },
};
use heiko_ui_client::ContributionId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

/// Deterministic default seed used when `--seed` is not explicitly supplied in
/// matrix mode so every root receives the exact same Hegel schedule.
pub const DEFAULT_MATRIX_SEED: u64 = 0x5EED_0400;

/// Per-file registration script timeout during single-pass enumeration.
const ENUMERATE_LIMIT: Duration = Duration::from_secs(10);

/// Specification of one root in a matrix run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RootSpec {
    /// Built-in native Rune shell root.
    Native,
    /// Packaged default Luau root (resolved via `HEIKO_CLIENT_BUNDLE`).
    Packaged,
    /// Explicit verified `.bundle` archive path and optional contribution ID.
    Archive {
        path: PathBuf,
        contribution: Option<String>,
    },
}

impl RootSpec {
    /// Parses a CLI root token (`native`, `packaged`, or a `.bundle` path).
    pub fn parse(
        spec: &str,
        contribution: Option<&str>,
    ) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("root specification cannot be empty".to_owned());
        }
        match trimmed {
            "native" => {
                if contribution.is_some() {
                    return Err(
                        "--screen-contribution cannot be used with native root"
                            .to_owned(),
                    );
                }
                Ok(Self::Native)
            }
            "packaged" => {
                if contribution.is_some() {
                    return Err(
                        "--screen-contribution cannot be used with packaged root"
                            .to_owned(),
                    );
                }
                Ok(Self::Packaged)
            }
            path => Ok(Self::Archive {
                path: PathBuf::from(path),
                contribution: contribution.map(str::to_owned),
            }),
        }
    }

    /// Parses a comma-separated list of roots for `--screen-root-matrix`.
    pub fn parse_list(
        specs: &str,
        contribution: Option<&str>,
    ) -> Result<Vec<Self>, String> {
        let mut roots = Vec::new();
        for token in specs.split(',') {
            let trimmed = token.trim();
            if trimmed.is_empty() {
                continue;
            }
            let contrib = match trimmed {
                "native" | "packaged" => None,
                _ => contribution,
            };
            roots.push(Self::parse(trimmed, contrib)?);
        }
        if roots.len() < 2 {
            return Err(
                "--screen-root-matrix requires at least two comma-separated roots (for example `native,packaged`)"
                    .to_owned(),
            );
        }
        Ok(roots)
    }

    /// Stable label used in reports and selector maps.
    pub fn label(&self) -> String {
        match self {
            Self::Native => "native".to_owned(),
            Self::Packaged => "packaged".to_owned(),
            Self::Archive { path, .. } => path.display().to_string(),
        }
    }

    /// Resolves this root into a verified [`ScreenProfile`] and its expected
    /// [`RequestedOwner`].
    pub fn resolve(
        &self,
        platform: ScreenPlatform,
    ) -> Result<(ScreenProfile, RequestedOwner), String> {
        use heiko_ui_rune::shell::packaged_root;

        let platform_label = platform_name(platform).to_owned();
        match self {
            Self::Native => Ok((
                ScreenProfile {
                    root: ScreenRoot::Native,
                    platform,
                },
                RequestedOwner::Native {
                    platform: platform_label,
                },
            )),
            Self::Packaged => {
                let verified = packaged_root::read()?;
                let package = verified.metadata().package.as_str().to_owned();
                let digest = verified.digest().to_owned();
                Ok((
                    ScreenProfile {
                        root: ScreenRoot::Packaged(verified),
                        platform,
                    },
                    RequestedOwner::Luau {
                        package,
                        contribution: None,
                        digest,
                        platform: platform_label,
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
                        platform,
                    },
                    RequestedOwner::Luau {
                        package,
                        contribution: Some(contrib_id),
                        digest,
                        platform: platform_label,
                    },
                ))
            }
        }
    }
}

fn platform_name(platform: ScreenPlatform) -> &'static str {
    match platform {
        ScreenPlatform::Desktop => "desktop",
        ScreenPlatform::Phone => "phone",
    }
}

/// The root owner requested for a matrix pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RequestedOwner {
    Native {
        platform: String,
    },
    Luau {
        package: String,
        contribution: Option<String>,
        digest: String,
        platform: String,
    },
}

impl RequestedOwner {
    /// Verifies that an observed window root matches the requested owner.
    pub fn matches(&self, observed: &ObservedOwner) -> bool {
        match self {
            Self::Native { platform } => {
                observed.kind == "native"
                    && observed.package.is_none()
                    && observed.platform.as_deref() == Some(platform.as_str())
            }
            Self::Luau {
                package,
                contribution,
                digest,
                platform,
            } => {
                if observed.platform.as_deref() != Some(platform.as_str()) {
                    return false;
                }
                // On a cold phone `fresh` reset before `open`, the shell keeps
                // `selected_owner` pinned to the Luau package until a screen opens.
                if observed.trigger == "fresh"
                    && platform == "phone"
                    && observed.kind == "native"
                {
                    return observed.selected_package.as_deref()
                        == Some(package.as_str())
                        && contribution.as_deref().is_none_or(|expected| {
                            observed.selected_contribution.as_deref()
                                == Some(expected)
                        });
                }
                observed.kind == "luau"
                    && observed.package.as_deref() == Some(package.as_str())
                    && observed.digest.as_deref() == Some(digest.as_str())
                    && contribution.as_deref().is_none_or(|expected| {
                        observed.contribution.as_deref() == Some(expected)
                    })
            }
        }
    }
}

/// Root owner actually observed inside a headless Rune window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedOwner {
    pub window_index: usize,
    pub trigger: String,
    pub kind: String,
    pub package: Option<String>,
    pub contribution: Option<String>,
    pub selected_package: Option<String>,
    pub selected_contribution: Option<String>,
    pub digest: Option<String>,
    pub platform: Option<String>,
    pub body_adapter: Option<bool>,
}

impl ObservedOwner {
    fn from_value(
        window_index: usize,
        trigger: impl Into<String>,
        value: &Value,
    ) -> Self {
        Self {
            window_index,
            trigger: trigger.into(),
            kind: value["kind"].as_str().unwrap_or("unknown").to_owned(),
            package: value["owner"]["package"].as_str().map(str::to_owned),
            contribution: value["owner"]["contribution"]
                .as_str()
                .map(str::to_owned),
            selected_package: value["selected_owner"]["package"]
                .as_str()
                .map(str::to_owned),
            selected_contribution: value["selected_owner"]["contribution"]
                .as_str()
                .map(str::to_owned),
            digest: value["digest"].as_str().map(str::to_owned),
            platform: value["platform"].as_str().map(str::to_owned),
            body_adapter: value["body_adapter"].as_bool(),
        }
    }
}

/// Separates intentional layout-only checks from portable behavioral workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestClassification {
    /// Portable behavior or workflow that must execute identically across roots.
    PortableBehavior,
    /// Intentional layout-only check (for example `layout_sweep`).
    IntentionalLayoutOnly,
}

/// Classifies a registered test. Workflows, state machines, journeys, and
/// behavioral screen suites are always [`TestClassification::PortableBehavior`],
/// even when they also invoke `assert_layout_clean` or `assert_inside`.
pub fn classify_test(
    file: &str,
    _name: &str,
    kind: TestKind,
) -> TestClassification {
    if kind == TestKind::Machine {
        return TestClassification::PortableBehavior;
    }
    let stem = file.rsplit('/').next().unwrap_or(file);
    if stem == "layout_sweep" {
        return TestClassification::IntentionalLayoutOnly;
    }
    TestClassification::PortableBehavior
}

/// Canonical identity of a registered test enumerated once before any root runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TestIdentity {
    pub package: String,
    pub file: String,
    pub name: String,
    pub kind: TestKind,
    pub is_screen: bool,
}

fn test_kind_rank(kind: TestKind) -> u8 {
    match kind {
        TestKind::Case => 0,
        TestKind::Property => 1,
        TestKind::Machine => 2,
        TestKind::Loop => 3,
        TestKind::Screen => 4,
        TestKind::Fixture => 5,
        TestKind::File => 6,
    }
}

impl PartialOrd for TestIdentity {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TestIdentity {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (
            &self.package,
            &self.file,
            &self.name,
            test_kind_rank(self.kind),
            self.is_screen,
        )
            .cmp(&(
                &other.package,
                &other.file,
                &other.name,
                test_kind_rank(other.kind),
                other.is_screen,
            ))
    }
}

impl TestIdentity {
    /// Compact display key (`package::file::name`).
    pub fn display_key(&self) -> String {
        format!("{}::{}::{}", self.package, self.file, self.name)
    }
}

/// One registered test discovered during single-pass enumeration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredTest {
    pub id: TestIdentity,
    pub declared_cases: Option<u64>,
    pub classification: TestClassification,
}

/// Explicit reason a registered test was not executed in the matrix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum ExcludedReason {
    FilteredOut { filter: String },
    IntentionalLayoutOnly,
    NonScreenTest,
}

impl ExcludedReason {
    /// Stable bucket key for summary counts.
    pub fn bucket(&self) -> &'static str {
        match self {
            Self::FilteredOut { .. } => "filtered_out",
            Self::IntentionalLayoutOnly => "intentional_layout_only",
            Self::NonScreenTest => "non_screen_test",
        }
    }
}

/// One excluded test recorded with its explicit reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExcludedCase {
    pub id: TestIdentity,
    pub classification: TestClassification,
    pub reason: ExcludedReason,
}

/// Explicit semantic selector mapping for a root whose controls were renamed.
///
/// Maps `canonical_selector -> root_specific_selector`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorMap {
    pub mappings: BTreeMap<String, String>,
}

impl SelectorMap {
    pub fn new(mappings: BTreeMap<String, String>) -> Self {
        Self { mappings }
    }

    pub fn translate<'a>(&'a self, selector: &'a str) -> (&'a str, bool) {
        match self.mappings.get(selector) {
            Some(mapped) => (mapped.as_str(), true),
            None => (selector, false),
        }
    }
}

/// Selector mappings keyed by root label (e.g. `"packaged"` or bundle path).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelectorMapSet {
    pub roots: BTreeMap<String, SelectorMap>,
}

impl SelectorMapSet {
    /// Loads a JSON file mapping `{ "<root-label>": { "<canonical>": "<mapped>" } }`.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        let raw: BTreeMap<String, BTreeMap<String, String>> =
            serde_json::from_str(&text)
                .map_err(|error| format!("{}: {error}", path.display()))?;
        let roots = raw
            .into_iter()
            .map(|(root, mappings)| (root, SelectorMap::new(mappings)))
            .collect();
        Ok(Self { roots })
    }

    pub fn for_root(&self, label: &str) -> SelectorMap {
        self.roots.get(label).cloned().unwrap_or_default()
    }
}

/// Configuration for a root-matrix run.
#[derive(Debug, Clone)]
pub struct MatrixConfig {
    pub roots: Vec<RootSpec>,
    pub platform: ScreenPlatform,
    pub filter: Option<String>,
    pub exact: Option<(String, String)>,
    pub seed: Option<u64>,
    pub cases: Option<u64>,
    pub reproduce: Option<String>,
    pub timeout: Option<Duration>,
    pub jobs: usize,
    pub exclude_layout_only: bool,
    /// Optional explicit layout-only exclusion names; attempting to exclude a
    /// portable workflow via this list fails validation.
    pub layout_exclusions: BTreeSet<String>,
    pub selector_maps: SelectorMapSet,
    pub allow_no_tests: bool,
}

impl Default for MatrixConfig {
    fn default() -> Self {
        Self {
            roots: vec![RootSpec::Native, RootSpec::Packaged],
            platform: ScreenPlatform::Desktop,
            filter: None,
            exact: None,
            seed: None,
            cases: None,
            reproduce: None,
            timeout: None,
            jobs: 1,
            exclude_layout_only: false,
            layout_exclusions: BTreeSet::new(),
            selector_maps: SelectorMapSet::default(),
            allow_no_tests: false,
        }
    }
}

impl MatrixConfig {
    /// Concrete seed supplied identically to every root in the matrix.
    pub fn resolved_seed(&self) -> u64 {
        self.seed.unwrap_or(DEFAULT_MATRIX_SEED)
    }
}

/// Layout-independent semantic event recorded from a headless Rune session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SemanticEvent {
    Open {
        screen: String,
        route: Option<String>,
    },
    Viewport {
        mode: String,
    },
    Click {
        selector: String,
        mapped_to: Option<String>,
        route: Option<String>,
    },
    PointerClick {
        route: Option<String>,
    },
    Type {
        text: String,
    },
    Key {
        keystrokes: String,
        route: Option<String>,
    },
    Reset,
    Fresh,
    HostUpdate {
        update: Value,
    },
    RunEvent {
        event: Value,
    },
    SeedCatalog,
    SeedRun,
    ResolveFileDialog {
        path: Option<String>,
    },
    AnswerPairing,
    WorkspaceEvents {
        drained: bool,
        events: Value,
    },
    DesktopActions {
        actions: Value,
    },
    Clipboard {
        items: Value,
    },
    Route {
        route: String,
    },
    WorkspaceSelection {
        selection: Value,
    },
    SemanticAssertion {
        op: String,
        target: String,
        mapped_to: Option<String>,
    },
}

/// Layout-only check recorded separately from portable semantic behavior.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayoutCheckRecord {
    pub op: String,
    pub passed: bool,
}

/// Semantic trace captured for one test execution across all its isolated
/// headless Rune sessions/windows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSemanticTrace {
    pub windows_opened: usize,
    pub viewports: Vec<String>,
    pub observed_owners: Vec<ObservedOwner>,
    pub events: Vec<SemanticEvent>,
    pub layout_checks: Vec<LayoutCheckRecord>,
    pub applied_selector_mappings: BTreeMap<String, String>,
}

impl SessionSemanticTrace {
    /// Comparable projection of semantic behavior that ignores root-specific
    /// owner metadata and layout-only checks, and normalizes only
    /// nondeterministic runtime request IDs / UUIDs by first occurrence.
    pub fn portable_projection(&self) -> PortableSemanticProjection {
        let mut normalizer = RequestIdNormalizer::default();
        let events = self
            .events
            .iter()
            .map(|event| match event {
                SemanticEvent::Click {
                    selector, route, ..
                } => SemanticEvent::Click {
                    selector: normalizer.normalize_str(selector),
                    mapped_to: None,
                    route: route.clone(),
                },
                SemanticEvent::SemanticAssertion { op, target, .. } => {
                    SemanticEvent::SemanticAssertion {
                        op: op.clone(),
                        target: normalizer.normalize_str(target),
                        mapped_to: None,
                    }
                }
                SemanticEvent::HostUpdate { update } => {
                    SemanticEvent::HostUpdate {
                        update: normalizer.normalize_value(update),
                    }
                }
                SemanticEvent::RunEvent { event } => SemanticEvent::RunEvent {
                    event: normalizer.normalize_value(event),
                },
                SemanticEvent::WorkspaceEvents { drained, events } => {
                    SemanticEvent::WorkspaceEvents {
                        drained: *drained,
                        events: normalizer.normalize_value(events),
                    }
                }
                other => other.clone(),
            })
            .collect();
        PortableSemanticProjection {
            windows_opened: self.windows_opened,
            viewports: self.viewports.clone(),
            events,
        }
    }
}

/// Normalizes nondeterministic runtime request IDs (wall-clock `new-*` /
/// `fork-*` launch IDs and UUIDs) by first occurrence so correlation equality
/// is strictly preserved without false positives from timestamps.
#[derive(Default)]
struct RequestIdNormalizer {
    seen: BTreeMap<String, String>,
    stamps: BTreeMap<u64, u64>,
}

impl RequestIdNormalizer {
    fn assign(&mut self, raw: &str) -> String {
        if let Some(existing) = self.seen.get(raw) {
            return existing.clone();
        }
        let next = format!("req#{}", self.seen.len() + 1);
        self.seen.insert(raw.to_owned(), next.clone());
        next
    }

    fn assign_stamp_millis(&mut self, raw: u64) -> u64 {
        if let Some(&existing) = self.stamps.get(&raw) {
            return existing;
        }
        let next = (self.stamps.len() as u64) + 1;
        self.stamps.insert(raw, next);
        next
    }

    fn is_dynamic_request_id(s: &str) -> bool {
        if (s.starts_with("new-") || s.starts_with("fork-"))
            && s.split('-').count() >= 4
        {
            return true;
        }
        // Standard 36-char hyphenated UUID.
        s.len() == 36
            && s.as_bytes()[8] == b'-'
            && s.as_bytes()[13] == b'-'
            && s.as_bytes()[18] == b'-'
            && s.as_bytes()[23] == b'-'
            && s.bytes().enumerate().all(|(i, b)| {
                matches!(i, 8 | 13 | 18 | 23) || b.is_ascii_hexdigit()
            })
    }

    fn normalize_str(&mut self, s: &str) -> String {
        if Self::is_dynamic_request_id(s) {
            return self.assign(s);
        }
        for marker in ["-new-", "-fork-"] {
            if let Some(pos) = s.find(marker) {
                let rest = &s[pos + 1..];
                if Self::is_dynamic_request_id(rest) {
                    let prefix = &s[..=pos];
                    return format!("{prefix}{}", self.assign(rest));
                }
            }
        }
        s.to_owned()
    }

    fn normalize_value(&mut self, value: &Value) -> Value {
        match value {
            Value::String(s) => Value::String(self.normalize_str(s)),
            Value::Array(items) => Value::Array(
                items.iter().map(|v| self.normalize_value(v)).collect(),
            ),
            Value::Object(map) => {
                // Normalize wall-clock `class_a.stamp.millis` by first
                // occurrence while preserving equality and ordering.
                let is_hlc_stamp = map.len() == 3
                    && map.contains_key("millis")
                    && map.contains_key("logical")
                    && map.contains_key("replica");
                Value::Object(
                    map.iter()
                        .map(|(k, v)| {
                            let norm = if is_hlc_stamp && k == "millis" {
                                v.as_u64()
                                    .map(|m| json!(self.assign_stamp_millis(m)))
                                    .unwrap_or_else(|| self.normalize_value(v))
                            } else {
                                self.normalize_value(v)
                            };
                            (k.clone(), norm)
                        })
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }
}

/// Portable semantic projection compared for equality across roots.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortableSemanticProjection {
    pub windows_opened: usize,
    pub viewports: Vec<String>,
    pub events: Vec<SemanticEvent>,
}

/// Result of one test executed under one root.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixTestResult {
    pub id: TestIdentity,
    pub classification: TestClassification,
    pub passed: bool,
    pub cases: Option<u64>,
    pub shrinks: Option<u64>,
    pub millis: Option<u64>,
    pub error: Option<String>,
    pub trace: SessionSemanticTrace,
}

/// Accounting and results for a single root pass.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RootRunReport {
    pub root: String,
    pub requested_owner: RequestedOwner,
    pub executed_tests: usize,
    pub passed_tests: usize,
    pub failed_tests: usize,
    pub executed_cases: u64,
    pub results: Vec<MatrixTestResult>,
}

/// High-level accounting across the entire matrix run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SuiteAccounting {
    pub expected_tests: usize,
    pub selected_tests: usize,
    pub excluded_tests: usize,
    pub excluded_by_reason: BTreeMap<String, usize>,
    pub excluded: Vec<ExcludedCase>,
    pub selected: Vec<RegisteredTest>,
}

/// Structured failure reported when a root matrix comparison does not hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MatrixFailure {
    EmptySelection {
        reason: String,
    },
    InvalidLayoutExclusion {
        test: String,
        reason: String,
    },
    TestFailed {
        root: String,
        test: String,
        error: String,
    },
    MissingTestRegistration {
        root: String,
        test: String,
    },
    UnexpectedTestRegistration {
        root: String,
        test: String,
    },
    OwnerMismatch {
        root: String,
        test: String,
        window_index: usize,
        trigger: String,
        requested: RequestedOwner,
        observed: ObservedOwner,
    },
    SkippedGeneratedCases {
        root: String,
        test: String,
        expected_at_least: u64,
        actual: u64,
    },
    CaseCountMismatch {
        test: String,
        baseline_root: String,
        baseline_cases: u64,
        other_root: String,
        other_cases: u64,
    },
    SemanticTraceDivergence {
        test: String,
        baseline_root: String,
        other_root: String,
        first_divergent_event: usize,
        baseline_event: Option<Value>,
        other_event: Option<Value>,
        detail: String,
    },
}

/// Full machine-readable report produced by a root-matrix run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MatrixReport {
    pub passed: bool,
    pub seed: u64,
    pub requested_cases: Option<u64>,
    pub filter: Option<String>,
    pub reproduce: Option<String>,
    pub platform: String,
    pub accounting: SuiteAccounting,
    pub roots: Vec<RootRunReport>,
    pub failures: Vec<MatrixFailure>,
}

/// Enumerates all registered tests across `packages` once without executing any
/// screen session, property, machine, or loop.
pub async fn enumerate_suite(
    packages: &[Package],
) -> Result<Vec<RegisteredTest>, String> {
    let mut registered = Vec::new();
    for Package { files, .. } in packages {
        let package_name = files.manifest.name.clone();
        let modules = Arc::new(files.modules_async().await?);
        let Root {
            module, subject, ..
        } = files.root;
        let cancel = CancellationToken::new();

        for (file, source) in &files.tests {
            let script = format!(
                "require(\"heiko_test\")\n\
                 local __heiko = require(\"heiko\")\n\
                 local __recorded_cases = {{}}\n\
                 __heiko.test.case = function(name, _fn)\n\
                     table.insert(__recorded_cases, {{ name = name }})\n\
                 end\n\
                 __heiko.test.{subject} = require(\"{module}\")\n\
                 local __test = function() {source}\nend\n\
                 __test()\n\
                 return {{\n\
                     cases = __recorded_cases,\n\
                     properties = __heiko._properties(),\n\
                     loops = __heiko._loops(),\n\
                     screens = __heiko._screens(),\n\
                 }}\n"
            );
            let value = evaluate(
                &package_name,
                modules.clone(),
                script,
                ENUMERATE_LIMIT,
                cancel.clone(),
            )
            .await
            .map_err(|error| {
                format!("enumerating {package_name} tests/{file}.luau: {error}")
            })?;

            for case in value["cases"].as_array().into_iter().flatten() {
                let name = case["name"].as_str().unwrap_or_default().to_owned();
                let classification = classify_test(file, &name, TestKind::Case);
                registered.push(RegisteredTest {
                    id: TestIdentity {
                        package: package_name.clone(),
                        file: file.clone(),
                        name,
                        kind: TestKind::Case,
                        is_screen: false,
                    },
                    declared_cases: None,
                    classification,
                });
            }
            for property in value["properties"].as_array().into_iter().flatten()
            {
                let name =
                    property["name"].as_str().unwrap_or_default().to_owned();
                let kind = if property["machine"] == true {
                    TestKind::Machine
                } else {
                    TestKind::Property
                };
                let is_screen = property["screen"] == true;
                let declared_cases = property["cases"].as_u64();
                let classification = classify_test(file, &name, kind);
                registered.push(RegisteredTest {
                    id: TestIdentity {
                        package: package_name.clone(),
                        file: file.clone(),
                        name,
                        kind,
                        is_screen,
                    },
                    declared_cases,
                    classification,
                });
            }
            for each in value["loops"].as_array().into_iter().flatten() {
                let name = each["name"].as_str().unwrap_or_default().to_owned();
                let classification = classify_test(file, &name, TestKind::Loop);
                registered.push(RegisteredTest {
                    id: TestIdentity {
                        package: package_name.clone(),
                        file: file.clone(),
                        name,
                        kind: TestKind::Loop,
                        is_screen: false,
                    },
                    declared_cases: None,
                    classification,
                });
            }
            for screen in value["screens"].as_array().into_iter().flatten() {
                let name =
                    screen["name"].as_str().unwrap_or_default().to_owned();
                let classification =
                    classify_test(file, &name, TestKind::Screen);
                registered.push(RegisteredTest {
                    id: TestIdentity {
                        package: package_name.clone(),
                        file: file.clone(),
                        name,
                        kind: TestKind::Screen,
                        is_screen: true,
                    },
                    declared_cases: None,
                    classification,
                });
            }
        }
    }
    Ok(registered)
}

/// Applies filter and layout-exclusion policy to the canonical enumeration,
/// returning explicit accounting plus any invalid layout-exclusion failures.
pub fn plan_selection(
    registered: Vec<RegisteredTest>,
    config: &MatrixConfig,
) -> (SuiteAccounting, Vec<MatrixFailure>) {
    let expected_tests = registered.len();
    let mut selected = Vec::new();
    let mut excluded = Vec::new();
    let mut excluded_by_reason: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures = Vec::new();

    for test in registered {
        let matches_exact = config
            .exact
            .as_ref()
            .is_none_or(|(f, n)| f == &test.id.file && n == &test.id.name);
        let matches_filter = config.filter.as_deref().is_none_or(|filter| {
            test.id.file.contains(filter) || test.id.name.contains(filter)
        });

        if !matches_exact || !matches_filter {
            let filter_label = config
                .filter
                .clone()
                .or_else(|| {
                    config.exact.as_ref().map(|(f, n)| format!("{f}::{n}"))
                })
                .unwrap_or_default();
            let reason = ExcludedReason::FilteredOut {
                filter: filter_label,
            };
            *excluded_by_reason
                .entry(reason.bucket().to_owned())
                .or_default() += 1;
            excluded.push(ExcludedCase {
                id: test.id,
                classification: test.classification,
                reason,
            });
            continue;
        }

        let explicitly_requested_layout_exclusion =
            config.layout_exclusions.contains(&test.id.name)
                || config.layout_exclusions.contains(&test.id.file)
                || config.layout_exclusions.contains(&test.id.display_key());

        if explicitly_requested_layout_exclusion
            && test.classification != TestClassification::IntentionalLayoutOnly
        {
            failures.push(MatrixFailure::InvalidLayoutExclusion {
                test: test.id.display_key(),
                reason: "layout-only exclusion cannot exclude a portable workflow or behavioral test"
                    .to_owned(),
            });
            // Keep the workflow selected so it is never silently dropped.
            selected.push(test);
            continue;
        }

        if (config.exclude_layout_only || explicitly_requested_layout_exclusion)
            && test.classification == TestClassification::IntentionalLayoutOnly
        {
            let reason = ExcludedReason::IntentionalLayoutOnly;
            *excluded_by_reason
                .entry(reason.bucket().to_owned())
                .or_default() += 1;
            excluded.push(ExcludedCase {
                id: test.id,
                classification: test.classification,
                reason,
            });
            continue;
        }

        selected.push(test);
    }

    let accounting = SuiteAccounting {
        expected_tests,
        selected_tests: selected.len(),
        excluded_tests: excluded.len(),
        excluded_by_reason,
        excluded,
        selected,
    };
    (accounting, failures)
}

/// A [`ScreenRunner`] wrapper that records semantic actions, routes, workspace
/// events, viewports, layout checks, and observed root owners for every
/// isolated session opened during a test, while applying any explicit
/// [`SelectorMap`].
#[derive(Clone)]
pub struct RecordingScreenRunner {
    inner: Arc<dyn ScreenRunner>,
    selector_map: SelectorMap,
    trace: Arc<Mutex<SessionSemanticTrace>>,
    windows: Arc<AtomicUsize>,
}

impl RecordingScreenRunner {
    pub fn new(
        inner: Arc<dyn ScreenRunner>,
        selector_map: SelectorMap,
    ) -> Self {
        Self {
            inner,
            selector_map,
            trace: Arc::new(Mutex::new(SessionSemanticTrace::default())),
            windows: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub fn snapshot(&self) -> SessionSemanticTrace {
        self.trace.lock().expect("recording trace lock").clone()
    }
}

impl ScreenRunner for RecordingScreenRunner {
    fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
        let mut inner = self.inner.start()?;
        let window_index = self.windows.fetch_add(1, Ordering::Relaxed);
        {
            let mut trace = self.trace.lock().expect("recording trace lock");
            trace.windows_opened += 1;
        }
        // Record the initial root owner of every newly opened window.
        if let Ok(root_val) = inner.call(json!({"op": "root"})) {
            let observed =
                ObservedOwner::from_value(window_index, "start", &root_val);
            let mut trace = self.trace.lock().expect("recording trace lock");
            trace.observed_owners.push(observed);
        }
        Ok(Box::new(RecordingScreenSession {
            inner,
            window_index,
            in_tree: false,
            selector_map: self.selector_map.clone(),
            trace: self.trace.clone(),
        }))
    }

    fn for_client(
        &self,
        package: Arc<heiko_luau_plugins_host::client_fixture::Package>,
    ) -> Option<Arc<dyn ScreenRunner>> {
        self.inner.for_client(package).map(|inner| {
            Arc::new(Self {
                inner,
                selector_map: self.selector_map.clone(),
                trace: self.trace.clone(),
                windows: self.windows.clone(),
            }) as Arc<dyn ScreenRunner>
        })
    }
}

struct RecordingScreenSession {
    inner: Box<dyn ScreenSession>,
    window_index: usize,
    in_tree: bool,
    selector_map: SelectorMap,
    trace: Arc<Mutex<SessionSemanticTrace>>,
}

impl RecordingScreenSession {
    fn record_owner(&mut self, trigger: impl Into<String>) {
        if self.in_tree {
            return;
        }
        if let Ok(root_val) = self.inner.call(json!({"op": "root"})) {
            let observed = ObservedOwner::from_value(
                self.window_index,
                trigger,
                &root_val,
            );
            let mut trace = self.trace.lock().expect("recording trace lock");
            trace.observed_owners.push(observed);
        }
    }

    fn current_route(&mut self) -> Option<String> {
        if self.in_tree {
            return None;
        }
        self.inner
            .call(json!({"op": "route"}))
            .ok()
            .and_then(|val| val.as_str().map(str::to_owned))
    }

    fn record_viewport(&self, mode: String) {
        let mut trace = self.trace.lock().expect("recording trace lock");
        trace.viewports.push(mode.clone());
        trace.events.push(SemanticEvent::Viewport { mode });
    }
}

fn classify_viewport(width: f64, height: f64) -> String {
    let (w, h) = (width.round() as i64, height.round() as i64);
    if (w, h) == (1440, 900) {
        "desktop".to_owned()
    } else if (w, h) == (390, 844) {
        "phone".to_owned()
    } else {
        format!("{w}x{h}")
    }
}

impl ScreenSession for RecordingScreenSession {
    fn call(&mut self, args: Value) -> Result<Value, String> {
        let op = args["op"].as_str().unwrap_or_default().to_owned();
        let mut outgoing = args.clone();
        let mut canonical_selector: Option<String> = None;
        let mut mapped_selector: Option<String> = None;

        if matches!(
            op.as_str(),
            "click"
                | "assert_present"
                | "assert_visible"
                | "assert_hittable"
                | "assert_inside"
        ) && let Some(sel) = args["selector"].as_str()
        {
            canonical_selector = Some(sel.to_owned());
            let (translated, was_mapped) = self.selector_map.translate(sel);
            if was_mapped {
                mapped_selector = Some(translated.to_owned());
                outgoing["selector"] = Value::String(translated.to_owned());
                let mut trace =
                    self.trace.lock().expect("recording trace lock");
                trace
                    .applied_selector_mappings
                    .insert(sel.to_owned(), translated.to_owned());
            }
        }
        if op == "assert_inside"
            && let Some(container) = args["container"].as_str()
        {
            let (translated, was_mapped) =
                self.selector_map.translate(container);
            if was_mapped {
                outgoing["container"] = Value::String(translated.to_owned());
                let mut trace =
                    self.trace.lock().expect("recording trace lock");
                trace
                    .applied_selector_mappings
                    .insert(container.to_owned(), translated.to_owned());
            }
        }

        let result = self.inner.call(outgoing);

        match op.as_str() {
            "render_tree" => {
                self.in_tree = true;
            }
            "open" => {
                self.in_tree = false;
                if result.is_ok() {
                    let screen =
                        args["screen"].as_str().unwrap_or_default().to_owned();
                    self.record_owner(format!("open:{screen}"));
                    let route = self.current_route();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Open { screen, route });
                }
            }
            "preview" => {
                self.in_tree = false;
                if result.is_ok() {
                    self.record_owner("preview");
                    self.record_viewport("preview".to_owned());
                }
            }
            "resize" => {
                if result.is_ok() {
                    let w = args["width"].as_f64().unwrap_or_default();
                    let h = args["height"].as_f64().unwrap_or_default();
                    self.record_viewport(classify_viewport(w, h));
                }
            }
            "reset" => {
                self.in_tree = false;
                if result.is_ok() {
                    self.record_owner("reset");
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Reset);
                }
            }
            "fresh" => {
                self.in_tree = false;
                if result.is_ok() {
                    self.record_owner("fresh");
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Fresh);
                }
            }
            "click" => {
                if result.is_ok() {
                    let route = self.current_route();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Click {
                        selector: canonical_selector.unwrap_or_default(),
                        mapped_to: mapped_selector,
                        route,
                    });
                }
            }
            "click_xy" => {
                if result.is_ok() {
                    let route = self.current_route();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::PointerClick { route });
                }
            }
            "type" => {
                if result.is_ok() {
                    let text =
                        args["text"].as_str().unwrap_or_default().to_owned();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Type { text });
                }
            }
            "key" => {
                if result.is_ok() {
                    let keystrokes = args["keystrokes"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned();
                    let route = self.current_route();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Key { keystrokes, route });
                }
            }
            "host_update" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::HostUpdate {
                        update: args["update"].clone(),
                    });
                }
            }
            "run_event" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::RunEvent {
                        event: args["event"].clone(),
                    });
                }
            }
            "seed_catalog" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::SeedCatalog);
                }
            }
            "seed_run" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::SeedRun);
                }
            }
            "resolve_file_dialog" => {
                if result.is_ok() {
                    let path = args["path"].as_str().map(str::to_owned);
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace
                        .events
                        .push(SemanticEvent::ResolveFileDialog { path });
                }
            }
            "answer_pairing" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::AnswerPairing);
                }
            }
            "events" | "take_events" => {
                if let Ok(events) = &result {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::WorkspaceEvents {
                        drained: op == "take_events",
                        events: events.clone(),
                    });
                }
            }
            "take_desktop_actions" | "take_open_urls" => {
                if let Ok(actions) = &result {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::DesktopActions {
                        actions: actions.clone(),
                    });
                }
            }
            "take_clipboard" => {
                if let Ok(items) = &result {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Clipboard {
                        items: items.clone(),
                    });
                }
            }
            "route" => {
                if let Ok(route) = &result
                    && let Some(route) = route.as_str()
                {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::Route {
                        route: route.to_owned(),
                    });
                }
            }
            "workspace_selection" => {
                if let Ok(selection) = &result {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::WorkspaceSelection {
                        selection: selection.clone(),
                    });
                }
            }
            "assert_present" | "assert_visible" | "assert_hittable" => {
                if result.is_ok() {
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::SemanticAssertion {
                        op,
                        target: canonical_selector.unwrap_or_default(),
                        mapped_to: mapped_selector,
                    });
                }
            }
            "assert_text" => {
                if result.is_ok() {
                    let target =
                        args["text"].as_str().unwrap_or_default().to_owned();
                    let mut trace =
                        self.trace.lock().expect("recording trace lock");
                    trace.events.push(SemanticEvent::SemanticAssertion {
                        op,
                        target,
                        mapped_to: None,
                    });
                }
            }
            "assert_layout_clean" | "assert_inside" => {
                let mut trace =
                    self.trace.lock().expect("recording trace lock");
                trace.layout_checks.push(LayoutCheckRecord {
                    op,
                    passed: result.is_ok(),
                });
            }
            _ => {}
        }

        result
    }
}

/// Runs the enumerated suite across all roots in `config` using the default
/// [`heiko_demo::screen_harness::screen_runner_with`] runner per root.
pub async fn run_matrix(
    packages: &[Package],
    config: &MatrixConfig,
) -> Result<MatrixReport, String> {
    let mut resolved_roots = Vec::with_capacity(config.roots.len());
    for root in &config.roots {
        let (profile, owner) = root.resolve(config.platform)?;
        resolved_roots.push((
            root.label(),
            owner,
            screen_runner_with(profile),
            config.selector_maps.for_root(&root.label()),
        ));
    }
    run_matrix_with_runners(packages, config, resolved_roots).await
}

/// Runs the enumerated suite across caller-supplied `(root_label, requested_owner,
/// screen_runner, selector_map)` tuples. Useful for tests that inject faults
/// such as substituting the wrong root for one window.
pub async fn run_matrix_with_runners(
    packages: &[Package],
    config: &MatrixConfig,
    runners: Vec<(String, RequestedOwner, Arc<dyn ScreenRunner>, SelectorMap)>,
) -> Result<MatrixReport, String> {
    let registered = enumerate_suite(packages).await?;
    let (accounting, mut failures) = plan_selection(registered, config);
    let seed = config.resolved_seed();

    if accounting.selected_tests == 0 && !config.allow_no_tests {
        let reason =
            match (config.filter.as_deref(), config.reproduce.is_some()) {
                (Some(filter), true) => format!(
                    "no tests matched --filter {filter:?} with --reproduce"
                ),
                (Some(filter), false) => {
                    format!("no tests matched --filter {filter:?}")
                }
                (None, true) => "no tests matched --reproduce".to_owned(),
                (None, false) => "no registered tests selected".to_owned(),
            };
        failures.push(MatrixFailure::EmptySelection { reason });
    }

    let pkg_index: BTreeMap<String, &Package> = packages
        .iter()
        .map(|pkg| (pkg.files.manifest.name.clone(), pkg))
        .collect();

    let mut root_reports = Vec::with_capacity(runners.len());
    for (root_label, requested_owner, base_runner, selector_map) in runners {
        let report = run_single_root(
            &root_label,
            requested_owner,
            base_runner,
            selector_map,
            &pkg_index,
            &accounting.selected,
            config,
            seed,
        )
        .await?;
        root_reports.push(report);
    }

    let comparison_failures = compare_root_reports(&accounting, &root_reports);
    failures.extend(comparison_failures);

    Ok(MatrixReport {
        passed: failures.is_empty(),
        seed,
        requested_cases: config.cases,
        filter: config.filter.clone(),
        reproduce: config.reproduce.clone(),
        platform: platform_name(config.platform).to_owned(),
        accounting,
        roots: root_reports,
        failures,
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_single_root(
    root_label: &str,
    requested_owner: RequestedOwner,
    base_runner: Arc<dyn ScreenRunner>,
    selector_map: SelectorMap,
    pkg_index: &BTreeMap<String, &Package>,
    selected: &[RegisteredTest],
    config: &MatrixConfig,
    seed: u64,
) -> Result<RootRunReport, String> {
    let concurrency = config.jobs.max(1);
    let tasks: Vec<(usize, RegisteredTest, Files, PathBuf)> = selected
        .iter()
        .enumerate()
        .map(|(idx, reg)| {
            let pkg = pkg_index
                .get(&reg.id.package)
                .ok_or_else(|| format!("unknown package {}", reg.id.package))?;
            // Isolate only the single test file so we don't re-register all
            // files on every test invocation.
            let mut single_files = pkg.files.clone();
            single_files.tests.retain(|file, _| file == &reg.id.file);
            Ok((idx, reg.clone(), single_files, pkg.folder.clone()))
        })
        .collect::<Result<Vec<_>, String>>()?;

    let mut indexed_results: Vec<(usize, MatrixTestResult)> =
        stream::iter(tasks.into_iter().map(
            |(idx, reg, single_files, folder)| {
                let base_runner = base_runner.clone();
                let selector_map = selector_map.clone();
                let cases = config.cases;
                let reproduce = config.reproduce.clone();
                let timeout = config.timeout;
                async move {
                    let recording = Arc::new(RecordingScreenRunner::new(
                        base_runner,
                        selector_map,
                    ));
                    let options = TestOptions {
                        filter: None,
                        exact: Some((reg.id.file.clone(), reg.id.name.clone())),
                        seed: Some(seed),
                        cases,
                        reproduce,
                        timeout,
                        screen_runner: Some(recording.clone()),
                    };
                    let outcome = packages::test_with(
                        single_files,
                        &folder,
                        Fixtures::Check,
                        CancellationToken::new(),
                        &Progress::default(),
                        &options,
                    )
                    .await;
                    let trace = recording.snapshot();
                    let result = match outcome {
                        Ok(mut results) => {
                            let matched = results.iter().position(|r| {
                                r.file == reg.id.file && r.name == reg.id.name
                            });
                            match matched {
                                Some(pos) => {
                                    let r: TestResult = results.remove(pos);
                                    MatrixTestResult {
                                        id: reg.id,
                                        classification: reg.classification,
                                        passed: r.passed,
                                        cases: r.cases,
                                        shrinks: r.shrinks,
                                        millis: r.millis,
                                        error: r.error,
                                        trace,
                                    }
                                }
                                None => MatrixTestResult {
                                    id: reg.id,
                                    classification: reg.classification,
                                    passed: false,
                                    cases: Some(0),
                                    shrinks: None,
                                    millis: None,
                                    error: Some(
                                        "test registration did not produce a result"
                                            .to_owned(),
                                    ),
                                    trace,
                                },
                            }
                        }
                        Err(error) => MatrixTestResult {
                            id: reg.id,
                            classification: reg.classification,
                            passed: false,
                            cases: None,
                            shrinks: None,
                            millis: None,
                            error: Some(error),
                            trace,
                        },
                    };
                    (idx, result)
                }
            },
        ))
        .buffer_unordered(concurrency)
        .collect()
        .await;

    indexed_results.sort_by_key(|(idx, _)| *idx);
    let results: Vec<MatrixTestResult> =
        indexed_results.into_iter().map(|(_, r)| r).collect();

    let executed_tests = results.len();
    let passed_tests = results.iter().filter(|r| r.passed).count();
    let failed_tests = executed_tests - passed_tests;
    let executed_cases = results.iter().map(executed_case_count).sum();

    Ok(RootRunReport {
        root: root_label.to_owned(),
        requested_owner,
        executed_tests,
        passed_tests,
        failed_tests,
        executed_cases,
        results,
    })
}

fn executed_case_count(result: &MatrixTestResult) -> u64 {
    match result.id.kind {
        TestKind::Property | TestKind::Machine => result.cases.unwrap_or(0),
        _ => 1,
    }
}

/// Compares all root reports against the canonical selection and against the
/// baseline (first) root. Public so negative tests can also directly validate
/// accounting invariants on mutated reports.
pub fn compare_root_reports(
    accounting: &SuiteAccounting,
    roots: &[RootRunReport],
) -> Vec<MatrixFailure> {
    let mut failures = Vec::new();
    let expected_ids: BTreeSet<&TestIdentity> =
        accounting.selected.iter().map(|t| &t.id).collect();

    for root in roots {
        let mut seen = BTreeSet::new();
        for res in &root.results {
            seen.insert(&res.id);
            if !expected_ids.contains(&res.id) {
                failures.push(MatrixFailure::UnexpectedTestRegistration {
                    root: root.root.clone(),
                    test: res.id.display_key(),
                });
            }
            if !res.passed {
                failures.push(MatrixFailure::TestFailed {
                    root: root.root.clone(),
                    test: res.id.display_key(),
                    error: res
                        .error
                        .clone()
                        .unwrap_or_else(|| "test failed".to_owned()),
                });
            }
            if matches!(res.id.kind, TestKind::Property | TestKind::Machine) {
                let count = res.cases.unwrap_or(0);
                if count == 0 {
                    failures.push(MatrixFailure::SkippedGeneratedCases {
                        root: root.root.clone(),
                        test: res.id.display_key(),
                        expected_at_least: 1,
                        actual: 0,
                    });
                }
            }
            // Verify every observed window owner matches the requested owner.
            for observed in &res.trace.observed_owners {
                if !root.requested_owner.matches(observed) {
                    failures.push(MatrixFailure::OwnerMismatch {
                        root: root.root.clone(),
                        test: res.id.display_key(),
                        window_index: observed.window_index,
                        trigger: observed.trigger.clone(),
                        requested: root.requested_owner.clone(),
                        observed: observed.clone(),
                    });
                }
            }
        }
        for expected in &expected_ids {
            if !seen.contains(expected) {
                failures.push(MatrixFailure::MissingTestRegistration {
                    root: root.root.clone(),
                    test: expected.display_key(),
                });
            }
        }
    }

    let Some(baseline) = roots.first() else {
        return failures;
    };
    let baseline_map: BTreeMap<&TestIdentity, &MatrixTestResult> =
        baseline.results.iter().map(|r| (&r.id, r)).collect();

    for other in &roots[1..] {
        let other_map: BTreeMap<&TestIdentity, &MatrixTestResult> =
            other.results.iter().map(|r| (&r.id, r)).collect();
        for (id, base_res) in &baseline_map {
            let Some(other_res) = other_map.get(id) else {
                continue;
            };
            let base_cases = executed_case_count(base_res);
            let other_cases = executed_case_count(other_res);
            if base_cases != other_cases {
                failures.push(MatrixFailure::CaseCountMismatch {
                    test: id.display_key(),
                    baseline_root: baseline.root.clone(),
                    baseline_cases: base_cases,
                    other_root: other.root.clone(),
                    other_cases,
                });
            }

            // Compare portable semantic traces when both roots passed.
            if base_res.passed && other_res.passed {
                let base_proj = base_res.trace.portable_projection();
                let other_proj = other_res.trace.portable_projection();
                if base_proj != other_proj {
                    let (idx, b_ev, o_ev, detail) =
                        first_trace_divergence(&base_proj, &other_proj);
                    failures.push(MatrixFailure::SemanticTraceDivergence {
                        test: id.display_key(),
                        baseline_root: baseline.root.clone(),
                        other_root: other.root.clone(),
                        first_divergent_event: idx,
                        baseline_event: b_ev,
                        other_event: o_ev,
                        detail,
                    });
                }
            }
        }
    }

    failures
}

fn first_trace_divergence(
    baseline: &PortableSemanticProjection,
    other: &PortableSemanticProjection,
) -> (usize, Option<Value>, Option<Value>, String) {
    if baseline.windows_opened != other.windows_opened {
        return (
            0,
            Some(json!({"windows_opened": baseline.windows_opened})),
            Some(json!({"windows_opened": other.windows_opened})),
            format!(
                "window count differed: {} vs {}",
                baseline.windows_opened, other.windows_opened
            ),
        );
    }
    if baseline.viewports != other.viewports {
        return (
            0,
            Some(json!({"viewports": baseline.viewports})),
            Some(json!({"viewports": other.viewports})),
            "viewport sequence differed".to_owned(),
        );
    }
    let common = baseline.events.len().min(other.events.len());
    for idx in 0..common {
        if baseline.events[idx] != other.events[idx] {
            return (
                idx,
                serde_json::to_value(&baseline.events[idx]).ok(),
                serde_json::to_value(&other.events[idx]).ok(),
                format!("semantic event #{idx} differed"),
            );
        }
    }
    (
        common,
        baseline
            .events
            .get(common)
            .and_then(|e| serde_json::to_value(e).ok()),
        other
            .events
            .get(common)
            .and_then(|e| serde_json::to_value(e).ok()),
        format!(
            "semantic event count differed: {} vs {}",
            baseline.events.len(),
            other.events.len()
        ),
    )
}

/// Formats a concise human-readable summary of a [`MatrixReport`].
pub fn format_summary(report: &MatrixReport) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let status = if report.passed { "PASS" } else { "FAIL" };
    let _ = writeln!(
        out,
        "root matrix {status} (seed={}, platform={}, expected={}, selected={}, excluded={})",
        report.seed,
        report.platform,
        report.accounting.expected_tests,
        report.accounting.selected_tests,
        report.accounting.excluded_tests,
    );
    if !report.accounting.excluded_by_reason.is_empty() {
        let reasons: Vec<String> = report
            .accounting
            .excluded_by_reason
            .iter()
            .map(|(reason, count)| format!("{reason}={count}"))
            .collect();
        let _ = writeln!(out, "  excluded: {}", reasons.join(", "));
    }
    for root in &report.roots {
        let _ = writeln!(
            out,
            "  root {}: executed={} passed={} failed={} cases={}",
            root.root,
            root.executed_tests,
            root.passed_tests,
            root.failed_tests,
            root.executed_cases,
        );
    }
    for failure in &report.failures {
        let _ = writeln!(
            out,
            "  failure: {}",
            serde_json::to_string(failure).unwrap_or_default()
        );
    }
    out
}
