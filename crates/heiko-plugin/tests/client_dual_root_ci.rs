//! Acceptance tests for dual-root CI/nightly wiring and replay artifact
//! verification (issue #403).

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use serde_json::Value;

const HEIKO_PLUGIN: &str = env!("CARGO_BIN_EXE_heiko-plugin");

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical workspace root")
}

fn output_text(output: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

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
fn dual_root_ci_smoke_runner_verifies_pair_replays_cli_and_rejects_stale_revision()
 {
    let root = workspace_root();
    let tmp = tempfile::tempdir().expect("tempdir");
    let out_dir = tmp.path().join("ci-artifacts");
    let revision = "1111111122222222333333334444444455555555";

    let run = Command::new("bash")
        .arg(root.join("scripts/dual-root-check.sh"))
        .args([
            "--mode",
            "ci",
            "--out",
            out_dir.to_str().expect("utf8 out_dir"),
            "--revision",
            revision,
            "--seed",
            "403",
            "--heiko-plugin",
            HEIKO_PLUGIN,
        ])
        .current_dir(&root)
        .output()
        .expect("run dual-root-check.sh --mode ci");
    assert!(run.status.success(), "{}", output_text(&run));

    let manifest: Value = serde_json::from_str(
        &fs::read_to_string(out_dir.join("artifact-manifest.json"))
            .expect("read artifact-manifest.json"),
    )
    .expect("parse artifact-manifest.json");
    assert_eq!(manifest["mode"], "ci");
    assert_eq!(manifest["revision"], revision);
    assert_eq!(manifest["seed"], 403);
    assert!(
        manifest["counts"]["selected_tests"].as_u64().unwrap_or(0) > 0,
        "manifest must record nonzero selected tests: {manifest}"
    );
    assert_eq!(
        manifest["counts"]["roots"]["native"]["executed_cases"],
        manifest["counts"]["roots"]["packaged"]["executed_cases"],
        "roots must have matching nonzero case counts"
    );
    assert!(
        manifest["package_digests"]["packaged"]
            .as_str()
            .is_some_and(|s| s.len() == 64),
        "manifest must record packaged root SHA-256 digest: {manifest}"
    );
    assert!(
        manifest["exclusions"]["total"].as_u64().is_some(),
        "manifest must record exclusions: {manifest}"
    );

    // Confirm both roots have distinct owners in matrix-report.json.
    let matrix: Value = serde_json::from_str(
        &fs::read_to_string(out_dir.join("matrix-report.json"))
            .expect("read matrix-report.json"),
    )
    .expect("parse matrix-report.json");
    let roots = matrix["roots"].as_array().expect("roots array");
    assert_eq!(roots.len(), 2);
    assert_ne!(
        roots[0]["requested_owner"]["kind"],
        roots[1]["requested_owner"]["kind"],
        "matrix roots must have distinct owners"
    );

    // Confirm replay via documented CLI works.
    let replay = Command::new("bash")
        .arg(root.join("scripts/dual-root-check.sh"))
        .args([
            "--replay",
            out_dir.to_str().expect("utf8 out_dir"),
            "--replay-root",
            "packaged",
            "--heiko-plugin",
            HEIKO_PLUGIN,
        ])
        .current_dir(&root)
        .output()
        .expect("run dual-root-check.sh --replay");
    assert!(replay.status.success(), "{}", output_text(&replay));

    // Confirm stale revision is rejected against the real generated artifact.
    let stale = Command::new("python3")
        .arg(root.join("scripts/verify-dual-root-artifacts.py"))
        .args([
            "verify",
            "--artifact-dir",
            out_dir.to_str().expect("utf8 out_dir"),
            "--expected-revision",
            "ffffffffffffffffffffffffffffffffffffffff",
        ])
        .current_dir(&root)
        .output()
        .expect("run verify with stale revision");
    assert!(
        !stale.status.success(),
        "stale revision must be rejected:\n{}",
        output_text(&stale)
    );
    assert!(
        String::from_utf8_lossy(&stale.stderr).contains("stale prior artifact"),
        "expected stale prior artifact error:\n{}",
        output_text(&stale)
    );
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
