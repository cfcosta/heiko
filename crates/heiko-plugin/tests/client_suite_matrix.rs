//! Acceptance tests for root-matrix UI suite execution and explicit case
//! accounting (issue #400).

mod common;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Output,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use common::{
    output_text,
    pack_client_bundle,
    pack_default_bundle,
    plugins_dir,
    tests_ui_dir,
    workspace_root,
};
use heiko_demo::screen_harness::{
    ScreenPlatform,
    ScreenProfile,
    ScreenRoot,
    screen_runner_with,
};
use heiko_luau_plugins::TestKind;
use heiko_luau_plugins_host::{
    built_in,
    packages,
    runtime::{ScreenRunner, ScreenSession},
};
use heiko_plugin::suite_matrix::{
    ExcludedReason,
    MatrixConfig,
    MatrixFailure,
    MatrixReport,
    RequestedOwner,
    RootSpec,
    SelectorMap,
    SelectorMapSet,
    TestClassification,
    compare_root_reports,
    enumerate_suite,
    plan_selection,
    run_matrix,
    run_matrix_with_runners,
};
use serde_json::Value;

fn pack_custom_root_bundle(
    dir: &Path,
    name: &str,
    button_label: &str,
) -> PathBuf {
    let folder = dir.join(name);
    fs::create_dir_all(folder.join("src")).expect("create root src");
    fs::write(
        folder.join("heiko.toml"),
        format!(
            "name = {name:?}\nversion = \"0.1.0\"\ndescription = \"Matrix test root\"\n\n[client]\napi = 1\n"
        ),
    )
    .expect("write heiko.toml");
    fs::write(
        folder.join("src/client.luau"),
        format!(
            r#"
local ui = require("heiko").ui
return ui.root {{
    id = "window",
    render = function(_, nav)
        return ui.stack({{
            ui.button({button_label:?}, nav.go({{ route = "models" }}), "open-models"),
        }})
    end,
}}
"#
        ),
    )
    .expect("write src/client.luau");
    pack_client_bundle(&folder, &dir.join(format!("{name}.bundle")))
}

fn run_heiko_plugin(args: &[&str], bundle: Option<&Path>) -> Output {
    common::run_heiko_plugin(args, &workspace_root(), bundle)
}

/// 1a. Enumerates the registered `tests/ui` suite once with full case
/// accounting, runs a representative portable subset (desktop, phone, and
/// preview) on both roots, compares names/cases/semantic traces/requested
/// owners, and verifies the normal single-root command still works.
#[test]
fn client_suite_matrix_enumerates_ui_suite_runs_both_roots_and_preserves_single_root()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(dir.path());
    let matrix_arg = format!("packaged,{}", bundle.display());

    // Run matrix CLI on the registered `tests/ui` suite filtered to a portable
    // onboarding property that exercises desktop and phone viewports across
    // both packaged and archive Luau root activation paths.
    let matrix_out = run_heiko_plugin(
        &[
            "test",
            "tests/ui",
            "--screen-root-matrix",
            &matrix_arg,
            "--filter",
            "onboarding workflow",
            "--seed",
            "42",
            "--cases",
            "4",
            "--json",
        ],
        Some(&bundle),
    );
    assert!(matrix_out.status.success(), "{}", output_text(&matrix_out));
    let report: MatrixReport =
        serde_json::from_slice(&matrix_out.stdout).expect("parse MatrixReport");

    assert!(report.passed, "failures: {:?}", report.failures);
    assert_eq!(report.seed, 42);
    assert_eq!(report.requested_cases, Some(4));
    assert!(
        report.accounting.expected_tests > 100,
        "full tests/ui enumeration should discover the registered suite (got {})",
        report.accounting.expected_tests
    );
    assert_eq!(report.accounting.selected_tests, 1);
    assert_eq!(
        report.accounting.selected_tests + report.accounting.excluded_tests,
        report.accounting.expected_tests
    );
    assert_eq!(
        report
            .accounting
            .excluded_by_reason
            .get("filtered_out")
            .copied(),
        Some(report.accounting.excluded_tests)
    );
    assert_eq!(report.roots.len(), 2);

    let packaged = &report.roots[0];
    let archive = &report.roots[1];
    assert_eq!(packaged.root, "packaged");
    assert_eq!(archive.root, bundle.display().to_string());
    assert!(matches!(
        &packaged.requested_owner,
        RequestedOwner::Luau { package, .. } if package == "heiko-default-root"
    ));
    assert!(matches!(
        &archive.requested_owner,
        RequestedOwner::Luau { package, .. } if package == "heiko-default-root"
    ));
    assert_eq!(packaged.executed_tests, 1);
    assert_eq!(archive.executed_tests, 1);
    assert_eq!(packaged.passed_tests, 1);
    assert_eq!(archive.passed_tests, 1);
    assert_eq!(packaged.executed_cases, 4);
    assert_eq!(archive.executed_cases, 4);
    assert_eq!(
        packaged.results[0].trace.portable_projection(),
        archive.results[0].trace.portable_projection()
    );
    assert!(
        packaged.results[0]
            .trace
            .viewports
            .iter()
            .any(|v| v == "desktop")
    );
    assert!(
        packaged.results[0]
            .trace
            .viewports
            .iter()
            .any(|v| v == "phone")
    );
    for root in [&packaged, &archive] {
        assert!(
            root.results[0]
                .trace
                .observed_owners
                .iter()
                .all(|o| o.kind == "luau"
                    && o.package.as_deref() == Some("heiko-default-root"))
        );
    }

    // Also exercise desktop, phone, and preview in one portable screen journey
    // across both Luau root activation paths.
    let preview_suite = dir.path().join("preview_suite");
    fs::create_dir_all(&preview_suite).expect("create preview suite dir");
    fs::write(
        preview_suite.join("viewport_journey.luau"),
        r#"
local t = require("heiko").test
t.screen("desktop phone and preview onboarding skip journey", function(app)
    for _, mode in ipairs({ "desktop", "phone", "preview" }) do
        app:reset()
        app[mode](app)
        app:open("ready")
        app:assert_visible("Skip to app")
        app:click("Skip to app")
        t.equal(app:route(), "Inbox { done: false, item: None }")
    end
end)
"#,
    )
    .expect("write viewport_journey.luau");

    let preview_out = run_heiko_plugin(
        &[
            "test",
            preview_suite.to_str().expect("utf8 suite"),
            "--screen-root-matrix",
            &matrix_arg,
            "--seed",
            "42",
            "--json",
        ],
        Some(&bundle),
    );
    assert!(
        preview_out.status.success(),
        "{}",
        output_text(&preview_out)
    );
    let preview_report: MatrixReport =
        serde_json::from_slice(&preview_out.stdout)
            .expect("parse preview MatrixReport");
    assert!(
        preview_report.passed,
        "failures: {:?}",
        preview_report.failures
    );
    for root in &preview_report.roots {
        let viewports = &root.results[0].trace.viewports;
        assert!(viewports.iter().any(|v| v == "desktop"), "{viewports:?}");
        assert!(viewports.iter().any(|v| v == "phone"), "{viewports:?}");
        assert!(viewports.iter().any(|v| v == "preview"), "{viewports:?}");
    }

    // Verify normal single-root commands keep working identically.
    let single_packaged = run_heiko_plugin(
        &[
            "test",
            "tests/ui",
            "--filter",
            "onboarding workflow",
            "--seed",
            "42",
            "--cases",
            "2",
            "--screen-root",
            "packaged",
            "--json",
        ],
        Some(&bundle),
    );
    assert!(
        single_packaged.status.success(),
        "{}",
        output_text(&single_packaged)
    );
    let packaged_json: Value =
        serde_json::from_slice(&single_packaged.stdout).expect("packaged json");
    assert_eq!(packaged_json[0]["tests"][0]["passed"], true);
    assert_eq!(packaged_json[0]["tests"][0]["cases"], 2);
}

/// 1b. Replays a filtered `t.screen_machine` from `tests/ui` with a known seed
/// across both Luau root activation paths and verifies identical names, cases,
/// semantic traces, requested owners, and deterministic replay.
#[test]
fn client_suite_matrix_replays_filtered_state_machine_with_known_seed_across_both_roots()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(dir.path());
    let matrix_arg = format!("packaged,{}", bundle.display());

    let run_once = || {
        let out = run_heiko_plugin(
            &[
                "test",
                "tests/ui",
                "--screen-root-matrix",
                &matrix_arg,
                "--filter",
                "launch workflow preserves intent",
                "--seed",
                "20260400",
                "--cases",
                "4",
                "--json",
            ],
            Some(&bundle),
        );
        assert!(out.status.success(), "{}", output_text(&out));
        serde_json::from_slice::<MatrixReport>(&out.stdout)
            .expect("parse machine MatrixReport")
    };

    let first = run_once();
    let second = run_once();

    assert!(first.passed, "failures: {:?}", first.failures);
    assert_eq!(first.seed, 20260400);
    assert_eq!(first.accounting.selected_tests, 1);
    assert_eq!(first.accounting.selected[0].id.kind, TestKind::Machine);

    let packaged = &first.roots[0];
    let archive = &first.roots[1];
    assert_eq!(packaged.results[0].id, archive.results[0].id);
    assert_eq!(packaged.results[0].cases, Some(4));
    assert_eq!(archive.results[0].cases, Some(4));
    assert_eq!(
        packaged.results[0].trace.portable_projection(),
        archive.results[0].trace.portable_projection()
    );
    assert!(
        !packaged.results[0].trace.events.is_empty(),
        "state machine must record semantic events"
    );
    // Deterministic replay with the same known seed yields the exact same
    // portable semantic trace.
    assert_eq!(
        first.roots[0].results[0].trace.portable_projection(),
        second.roots[0].results[0].trace.portable_projection()
    );
    assert_eq!(
        first.roots[1].results[0].trace.portable_projection(),
        second.roots[1].results[0].trace.portable_projection()
    );
}

/// 2a. Removing a test registration, substituting the old (native) root for
/// one window, or skipping all generated cases in one pass MUST fail the
/// overall comparison.
#[test]
fn client_suite_matrix_fails_on_removed_registration_substituted_root_and_skipped_cases()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(dir.path());
    let suite_dir = dir.path().join("fault_suite");
    fs::create_dir_all(&suite_dir).expect("create fault_suite");
    fs::write(
        suite_dir.join("two_journeys.luau"),
        r#"
local t = require("heiko").test
local g = t.gen

t.screen("journey_one", function(app)
    app:open("ready")
    app:click("Skip to app")
    t.equal(app:route(), "Inbox { done: false, item: None }")
end)

t.screen_property("journey_prop", function(draw, app)
    local phone = draw(g.booleans())
    if phone then app:phone() else app:desktop() end
    app:open("ready")
    app:click("Skip to app")
    t.equal(app:route(), "Inbox { done: false, item: None }")
end, { cases = 2 })
"#,
    )
    .expect("write two_journeys.luau");

    let pkgs = packages::chosen_for_test(
        std::slice::from_ref(&suite_dir),
        &workspace_root(),
    )
    .expect("load fault_suite");
    let rt = built_in::runtime().expect("tokio runtime");

    let verified = heiko_ui_rune::shell::packaged_root::read_archive(&bundle)
        .expect("verify default bundle");
    let packaged_owner = RequestedOwner::Luau {
        package: verified.metadata().package.as_str().to_owned(),
        contribution: None,
        digest: verified.digest().to_owned(),
        platform: "desktop".to_owned(),
    };
    let archive_owner = RequestedOwner::Luau {
        package: verified.metadata().package.as_str().to_owned(),
        contribution: Some("window".to_owned()),
        digest: verified.digest().to_owned(),
        platform: "desktop".to_owned(),
    };

    let native_runner = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Native,
        platform: ScreenPlatform::Desktop,
    });
    let packaged_runner = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Packaged(verified.clone()),
        platform: ScreenPlatform::Desktop,
    });
    let archive_runner = screen_runner_with(ScreenProfile {
        root: ScreenRoot::Archive {
            verified,
            contribution: heiko_ui_client::ContributionId::new("window"),
        },
        platform: ScreenPlatform::Desktop,
    });

    // Baseline passing run across both Luau root activation paths.
    let config = MatrixConfig {
        roots: vec![
            RootSpec::Packaged,
            RootSpec::Archive {
                path: bundle.clone(),
                contribution: Some("window".to_owned()),
            },
        ],
        platform: ScreenPlatform::Desktop,
        seed: Some(99),
        cases: Some(2),
        jobs: 1,
        ..MatrixConfig::default()
    };
    let baseline_report = rt
        .block_on(run_matrix_with_runners(
            &pkgs,
            &config,
            vec![
                (
                    "archive".to_owned(),
                    archive_owner.clone(),
                    archive_runner.clone(),
                    SelectorMap::default(),
                ),
                (
                    "packaged".to_owned(),
                    packaged_owner.clone(),
                    packaged_runner.clone(),
                    SelectorMap::default(),
                ),
            ],
        ))
        .expect("baseline matrix run");
    assert!(
        baseline_report.passed,
        "baseline should pass: {:?}",
        baseline_report.failures
    );

    // (a) Remove a test registration from one pass -> MUST fail with
    // MissingTestRegistration.
    let mut dropped_roots = baseline_report.roots.clone();
    dropped_roots[1].results.pop();
    let dropped_failures =
        compare_root_reports(&baseline_report.accounting, &dropped_roots);
    assert!(
        dropped_failures.iter().any(|f| matches!(
            f,
            MatrixFailure::MissingTestRegistration { root, .. } if root == "packaged"
        )),
        "expected MissingTestRegistration, got {dropped_failures:?}"
    );

    // (b) Substitute the recovery (native) root for ONE window in the packaged
    // pass -> MUST fail with OwnerMismatch naming that window.
    struct SubstituteOneWindowRunner {
        primary: Arc<dyn ScreenRunner>,
        fallback: Arc<dyn ScreenRunner>,
        substitute_on_call: usize,
        calls: AtomicUsize,
    }
    impl ScreenRunner for SubstituteOneWindowRunner {
        fn start(&self) -> Result<Box<dyn ScreenSession>, String> {
            let n = self.calls.fetch_add(1, Ordering::SeqCst);
            if n == self.substitute_on_call {
                self.fallback.start()
            } else {
                self.primary.start()
            }
        }
    }

    let sabotaged_runner: Arc<dyn ScreenRunner> =
        Arc::new(SubstituteOneWindowRunner {
            primary: packaged_runner.clone(),
            fallback: native_runner,
            substitute_on_call: 1, // window #0 is packaged, window #1 is native!
            calls: AtomicUsize::new(0),
        });
    let substituted_report = rt
        .block_on(run_matrix_with_runners(
            &pkgs,
            &config,
            vec![
                (
                    "archive".to_owned(),
                    archive_owner,
                    archive_runner,
                    SelectorMap::default(),
                ),
                (
                    "packaged".to_owned(),
                    packaged_owner,
                    sabotaged_runner,
                    SelectorMap::default(),
                ),
            ],
        ))
        .expect("substituted matrix run");
    assert!(
        !substituted_report.passed,
        "substituting the old root for one window must fail the matrix"
    );
    assert!(
        substituted_report.failures.iter().any(|f| matches!(
            f,
            MatrixFailure::OwnerMismatch { root, observed, .. }
                if root == "packaged" && observed.kind == "native"
        )),
        "expected OwnerMismatch for substituted window, got {:?}",
        substituted_report.failures
    );

    // (c) Skip all generated cases in one pass -> MUST fail with
    // SkippedGeneratedCases and CaseCountMismatch.
    let mut skipped_roots = baseline_report.roots.clone();
    let prop_res = skipped_roots[1]
        .results
        .iter_mut()
        .find(|r| r.id.kind == TestKind::Property)
        .expect("property result");
    prop_res.cases = Some(0);
    let skipped_failures =
        compare_root_reports(&baseline_report.accounting, &skipped_roots);
    assert!(
        skipped_failures.iter().any(|f| matches!(
            f,
            MatrixFailure::SkippedGeneratedCases { root, actual: 0, .. } if root == "packaged"
        )),
        "expected SkippedGeneratedCases, got {skipped_failures:?}"
    );
    assert!(
        skipped_failures.iter().any(|f| matches!(
            f,
            MatrixFailure::CaseCountMismatch { other_root, other_cases: 0, .. } if other_root == "packaged"
        )),
        "expected CaseCountMismatch, got {skipped_failures:?}"
    );
}

/// 2b. A renamed selector fails without an explicit semantic mapping and
/// passes with identical portable semantic traces once explicitly mapped.
#[test]
fn client_suite_matrix_requires_explicit_selector_map_for_renamed_selector() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root_a =
        pack_custom_root_bundle(dir.path(), "root-alpha", "Open Models");
    let root_b =
        pack_custom_root_bundle(dir.path(), "root-beta", "Browse Models");

    let suite_dir = dir.path().join("selector_suite");
    fs::create_dir_all(&suite_dir).expect("create selector_suite");
    fs::write(
        suite_dir.join("nav_models.luau"),
        r#"
local t = require("heiko").test
t.screen("navigate to models via root control", function(app)
    app:open("inbox")
    app:assert_visible("Open Models")
    app:click("Open Models")
    t.equal(app:route(), "Models")
end)
"#,
    )
    .expect("write nav_models.luau");

    let pkgs = packages::chosen_for_test(
        std::slice::from_ref(&suite_dir),
        &workspace_root(),
    )
    .expect("load selector_suite");
    let rt = built_in::runtime().expect("tokio runtime");

    let spec_a = RootSpec::Archive {
        path: root_a.clone(),
        contribution: Some("window".to_owned()),
    };
    let spec_b = RootSpec::Archive {
        path: root_b.clone(),
        contribution: Some("window".to_owned()),
    };

    // Without explicit selector mapping, root_b fails because "Open Models" was
    // renamed to "Browse Models".
    let unmapped_config = MatrixConfig {
        roots: vec![spec_a.clone(), spec_b.clone()],
        platform: ScreenPlatform::Desktop,
        seed: Some(11),
        jobs: 1,
        ..MatrixConfig::default()
    };
    let unmapped_report = rt
        .block_on(run_matrix(&pkgs, &unmapped_config))
        .expect("run unmapped matrix");
    assert!(
        !unmapped_report.passed,
        "renamed selector without explicit mapping must fail"
    );
    assert!(
        unmapped_report.failures.iter().any(|f| matches!(
            f,
            MatrixFailure::TestFailed { root, .. } if root == &spec_b.label()
        )),
        "expected TestFailed on root_b, got {:?}",
        unmapped_report.failures
    );

    // With explicit semantic selector mapping (tested via CLI `--selector-map`),
    // both roots pass and produce identical portable semantic traces.
    let map_path = dir.path().join("selectors.json");
    let map_json = serde_json::json!({
        spec_b.label(): {
            "Open Models": "Browse Models"
        }
    });
    fs::write(&map_path, serde_json::to_string_pretty(&map_json).unwrap())
        .expect("write selectors.json");

    let matrix_arg = format!("{},{}", root_a.display(), root_b.display());
    let mapped_out = run_heiko_plugin(
        &[
            "test",
            suite_dir.to_str().expect("utf8 suite"),
            "--screen-root-matrix",
            &matrix_arg,
            "--screen-contribution",
            "window",
            "--selector-map",
            map_path.to_str().expect("utf8 map"),
            "--seed",
            "11",
            "--json",
        ],
        None,
    );
    assert!(mapped_out.status.success(), "{}", output_text(&mapped_out));
    let mapped_report: MatrixReport =
        serde_json::from_slice(&mapped_out.stdout)
            .expect("parse mapped MatrixReport");
    assert!(
        mapped_report.passed,
        "failures: {:?}",
        mapped_report.failures
    );
    assert_eq!(
        mapped_report.roots[0].results[0]
            .trace
            .portable_projection(),
        mapped_report.roots[1].results[0]
            .trace
            .portable_projection()
    );
    assert_eq!(
        mapped_report.roots[1].results[0]
            .trace
            .applied_selector_mappings
            .get("Open Models")
            .map(String::as_str),
        Some("Browse Models")
    );
}

/// 2c. Intentional layout-only assertions are separated from portable
/// behaviors, and an unrelated layout-only exclusion cannot silently exclude a
/// workflow.
#[test]
fn client_suite_matrix_separates_layout_only_assertions_and_protects_workflows()
{
    let pkgs = packages::chosen_for_test(
        std::slice::from_ref(&tests_ui_dir()),
        &workspace_root(),
    )
    .expect("load tests/ui");
    let rt = built_in::runtime().expect("tokio runtime");
    let registered = rt
        .block_on(enumerate_suite(&pkgs))
        .expect("enumerate tests/ui");

    let layout_only_count = registered
        .iter()
        .filter(|t| {
            t.classification == TestClassification::IntentionalLayoutOnly
        })
        .count();
    assert!(
        layout_only_count > 0,
        "layout_sweep tests should be classified as IntentionalLayoutOnly"
    );
    assert!(
        registered
            .iter()
            .filter(|t| t.id.kind == TestKind::Machine
                || t.id.file.ends_with("_workflow"))
            .all(|t| t.classification == TestClassification::PortableBehavior),
        "all state machines and workflow tests must remain PortableBehavior"
    );

    // Excluding layout-only checks drops ONLY `layout_sweep` with explicit
    // reason `IntentionalLayoutOnly`, keeping every workflow selected.
    let exclude_layout_config = MatrixConfig {
        exclude_layout_only: true,
        ..MatrixConfig::default()
    };
    let (accounting, failures) =
        plan_selection(registered.clone(), &exclude_layout_config);
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(accounting.excluded_tests, layout_only_count);
    assert_eq!(
        accounting
            .excluded_by_reason
            .get("intentional_layout_only")
            .copied(),
        Some(layout_only_count)
    );
    assert!(accounting.excluded.iter().all(|e| {
        e.reason == ExcludedReason::IntentionalLayoutOnly
            && e.id.file.ends_with("layout_sweep")
    }));
    assert!(
        accounting
            .selected
            .iter()
            .any(|t| t.id.file.ends_with("onboarding_workflow"))
    );

    // Attempting to exclude a portable workflow under a layout-only exclusion
    // rule MUST fail validation and MUST NOT silently drop the workflow.
    let bad_config = MatrixConfig {
        filter: Some("onboarding workflow".to_owned()),
        layout_exclusions: BTreeSet::from([
            "onboarding workflow launches once after both clones unless skipped"
                .to_owned(),
        ]),
        ..MatrixConfig::default()
    };
    let (bad_accounting, bad_failures) =
        plan_selection(registered, &bad_config);
    assert_eq!(
        bad_accounting.selected_tests, 1,
        "workflow must not be silently excluded"
    );
    assert!(
        bad_failures.iter().any(|f| matches!(
            f,
            MatrixFailure::InvalidLayoutExclusion { test, .. }
                if test.contains("onboarding workflow")
        )),
        "expected InvalidLayoutExclusion, got {bad_failures:?}"
    );

    // A portable workflow that also runs `assert_layout_clean()` executes on
    // both roots, records its layout check separately, and matches semantic
    // traces cleanly.
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(dir.path());
    let mixed_suite = dir.path().join("mixed_suite");
    fs::create_dir_all(&mixed_suite).expect("create mixed_suite");
    fs::write(
        mixed_suite.join("mixed_workflow.luau"),
        r#"
local t = require("heiko").test
t.screen("workflow with incidental layout check", function(app)
    app:phone()
    app:open("ready")
    app:assert_layout_clean()
    app:click("Skip to app")
    t.equal(app:route(), "Inbox { done: false, item: None }")
end)
"#,
    )
    .expect("write mixed_workflow.luau");

    let mixed_pkgs = packages::chosen_for_test(
        std::slice::from_ref(&mixed_suite),
        &workspace_root(),
    )
    .expect("load mixed_suite");
    let verified = heiko_ui_rune::shell::packaged_root::read_archive(&bundle)
        .expect("verify default bundle");
    let report = rt
        .block_on(run_matrix_with_runners(
            &mixed_pkgs,
            &MatrixConfig {
                exclude_layout_only: true,
                seed: Some(7),
                jobs: 1,
                selector_maps: SelectorMapSet {
                    roots: BTreeMap::new(),
                },
                ..MatrixConfig::default()
            },
            vec![
                (
                    "archive".to_owned(),
                    RequestedOwner::Luau {
                        package: verified
                            .metadata()
                            .package
                            .as_str()
                            .to_owned(),
                        contribution: Some("window".to_owned()),
                        digest: verified.digest().to_owned(),
                        platform: "desktop".to_owned(),
                    },
                    screen_runner_with(ScreenProfile {
                        root: ScreenRoot::Archive {
                            verified: verified.clone(),
                            contribution: heiko_ui_client::ContributionId::new(
                                "window",
                            ),
                        },
                        platform: ScreenPlatform::Desktop,
                    }),
                    SelectorMap::default(),
                ),
                (
                    "packaged".to_owned(),
                    RequestedOwner::Luau {
                        package: verified
                            .metadata()
                            .package
                            .as_str()
                            .to_owned(),
                        contribution: None,
                        digest: verified.digest().to_owned(),
                        platform: "desktop".to_owned(),
                    },
                    screen_runner_with(ScreenProfile {
                        root: ScreenRoot::Packaged(verified),
                        platform: ScreenPlatform::Desktop,
                    }),
                    SelectorMap::default(),
                ),
            ],
        ))
        .expect("run mixed_workflow matrix");
    assert!(report.passed, "failures: {:?}", report.failures);
    assert_eq!(report.accounting.selected_tests, 1);
    assert_eq!(report.accounting.excluded_tests, 0);
    assert_eq!(report.roots[0].results[0].trace.layout_checks.len(), 1);
    assert_eq!(report.roots[1].results[0].trace.layout_checks.len(), 1);
}

#[test]
fn client_nav_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots_with_seed(
        "client_nav_ownership",
        "20260404",
        1,
        "navigation/discovery ownership",
    );
}

fn assert_gate_matrix_matches_both_roots(
    filter: &str,
    expected_tests: usize,
    gate_label: &str,
) {
    assert_gate_matrix_matches_both_roots_with_seed(
        filter,
        "20261212",
        expected_tests,
        gate_label,
    );
}

fn assert_gate_matrix_matches_both_roots_with_seed(
    filter: &str,
    seed: &str,
    expected_tests: usize,
    gate_label: &str,
) {
    let dir = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(dir.path());
    let matrix_arg = format!("packaged,{}", bundle.display());

    let matrix_out = run_heiko_plugin(
        &[
            "test",
            "tests/ui",
            "--screen-root-matrix",
            &matrix_arg,
            "--filter",
            filter,
            "--seed",
            seed,
            "--json",
        ],
        Some(&bundle),
    );
    assert!(matrix_out.status.success(), "{}", output_text(&matrix_out));
    let report: MatrixReport =
        serde_json::from_slice(&matrix_out.stdout).expect("parse MatrixReport");

    assert!(
        report.passed,
        "{gate_label} failures: {:?}",
        report.failures
    );
    assert_eq!(
        report.accounting.selected_tests, expected_tests,
        "{gate_label}: expected {expected_tests} selected tests"
    );
    assert_eq!(report.roots.len(), 2);

    let packaged = &report.roots[0];
    let archive = &report.roots[1];
    assert_eq!(packaged.root, "packaged");
    assert_eq!(archive.root, bundle.display().to_string());
    assert_eq!(packaged.passed_tests, expected_tests);
    assert_eq!(archive.passed_tests, expected_tests);
    for idx in 0..expected_tests {
        assert_eq!(
            packaged.results[idx].trace.portable_projection(),
            archive.results[idx].trace.portable_projection(),
            "{gate_label}: portable trace diverged on test {idx}"
        );
        for root in [packaged, archive] {
            assert!(
                !root.results[idx].trace.observed_owners.is_empty(),
                "{gate_label}: {} root must record observed owners",
                root.root
            );
            for owner in &root.results[idx].trace.observed_owners {
                assert_eq!(
                    owner.kind, "luau",
                    "{gate_label}: expected luau owner, got {owner:?}"
                );
                assert_eq!(
                    owner.package.as_deref(),
                    Some("heiko-default-root"),
                    "{gate_label}: expected heiko-default-root package, got {owner:?}"
                );
                assert_eq!(
                    owner.body_adapter,
                    Some(false),
                    "{gate_label}: journey must never use legacy-root-body, got {owner:?}"
                );
            }
        }
    }
}

#[test]
fn client_setup_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_setup_ownership",
        2,
        "gate #405 setup/pairing/models/repos",
    );
}

#[test]
fn client_issues_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_issues_ownership",
        1,
        "gate #407 issues ownership",
    );
}

#[test]
fn client_workspace_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_workspace_ownership",
        1,
        "gate #409 workspace ownership",
    );
}

#[test]
fn client_review_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_review_ownership",
        1,
        "gate #410 plan/compare/review ownership",
    );
}

#[test]
fn client_management_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_management_ownership",
        1,
        "gate #406 management ownership",
    );
}

#[test]
fn client_run_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_run_ownership",
        2,
        "gate #408 inbox/new-run/run ownership",
    );
}

#[test]
fn client_cards_ownership_matrix_matches_both_roots() {
    assert_gate_matrix_matches_both_roots(
        "client_cards_ownership",
        1,
        "gate #411 cards ownership",
    );
}
