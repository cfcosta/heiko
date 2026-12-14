//! Acceptance tests for dual-root CI/nightly wiring and replay artifact
//! verification (issue #403).

mod common;

use std::{fs, process::Command};

use common::{
    output_text,
    pack_default_bundle,
    run_heiko_plugin,
    workspace_root,
};
use serde_json::Value;

#[test]
fn dual_root_artifact_verifier_rejects_all_six_negative_cases() {
    let root = workspace_root();
    let output = Command::new("python3")
        .arg(root.join("scripts/test-dual-root-artifacts.py"))
        .current_dir(&root)
        .output()
        .expect("run test-dual-root-artifacts.py");
    assert!(output.status.success(), "{}", output_text(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("all 6 refusal classes"),
        "unexpected output:\n{}",
        output_text(&output)
    );
}

#[test]
fn packaged_luau_root_ci_smoke_verifies_fault_workflow_and_replay_cli() {
    let root = workspace_root();
    let tmp = tempfile::tempdir().expect("tempdir");
    let bundle = pack_default_bundle(tmp.path());
    let matrix_arg = format!("packaged,{}", bundle.display());

    let run = run_heiko_plugin(
        &[
            "test",
            "tests/ui",
            "--screen-root-matrix",
            &matrix_arg,
            "--filter",
            "fault_workflow",
            "--seed",
            "403",
            "--cases",
            "3",
            "--json",
        ],
        &root,
        Some(&bundle),
    );
    assert!(run.status.success(), "{}", output_text(&run));

    let matrix: Value =
        serde_json::from_slice(&run.stdout).expect("parse matrix report");
    assert_eq!(matrix["passed"], true, "{matrix}");
    assert_eq!(matrix["seed"], 403);
    assert!(
        matrix["accounting"]["selected_tests"].as_u64().unwrap_or(0) > 0,
        "matrix must record nonzero selected tests: {matrix}"
    );
    let roots = matrix["roots"].as_array().expect("roots array");
    assert_eq!(roots.len(), 2);
    assert_eq!(roots[0]["executed_cases"], roots[1]["executed_cases"]);
    assert!(roots[0]["executed_cases"].as_u64().unwrap_or(0) > 0);
    for entry in roots {
        assert_eq!(entry["requested_owner"]["kind"], "luau");
        assert_eq!(entry["requested_owner"]["package"], "heiko-default-root");
        assert_eq!(
            entry["requested_owner"]["digest"].as_str().map(str::len),
            Some(64)
        );
    }

    // Confirm single-root replay via `--screen-root packaged` works.
    let replay = run_heiko_plugin(
        &[
            "test",
            "tests/ui",
            "--screen-root",
            "packaged",
            "--filter",
            "fault_workflow",
            "--seed",
            "403",
            "--cases",
            "3",
            "--json",
        ],
        &root,
        Some(&bundle),
    );
    assert!(replay.status.success(), "{}", output_text(&replay));
    let replay_json: Value =
        serde_json::from_slice(&replay.stdout).expect("parse replay json");
    assert_eq!(replay_json[0]["tests"][0]["passed"], true);
}

#[test]
fn workflows_wire_dual_root_ci_and_nightly_with_release_tests_and_no_release_deploy()
 {
    let root = workspace_root();
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml"))
        .expect("read ci.yml");
    let nightly =
        fs::read_to_string(root.join(".github/workflows/nightly.yml"))
            .expect("read nightly.yml");

    assert!(ci.contains("scripts/dual-root-check.sh --mode ci --nix"));
    assert!(ci.contains("release-tests"));
    assert!(ci.contains("dual-root-ci"));
    assert!(!ci.contains("gh release"));

    assert!(
        nightly.contains("scripts/dual-root-check.sh --mode nightly --nix")
    );
    assert!(nightly.contains("release-tests"));
    assert!(nightly.contains("dual-root-nightly"));
    assert!(!nightly.contains("gh release"));
}
