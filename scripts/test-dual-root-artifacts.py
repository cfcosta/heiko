#!/usr/bin/env python3
"""Self-test for scripts/verify-dual-root-artifacts.py covering valid runs and all 6 negative artifact cases."""

from __future__ import annotations

import copy
import json
import runpy
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent
VERIFIER_PATH = ROOT / "verify-dual-root-artifacts.py"
MOD = runpy.run_path(str(VERIFIER_PATH))
package_artifacts = MOD["package_artifacts"]
verify_artifacts = MOD["verify_artifacts"]
VerificationError = MOD["VerificationError"]

REV = "0123456789abcdef0123456789abcdef01234567"
STALE_REV = "fedcba9876543210fedcba9876543210fedcba98"
DIGEST = "a" * 64


def sample_matrix_report(passed: bool = True) -> dict:
    test_id = {
        "package": "ui",
        "file": "ui/fault_workflow",
        "name": "fault workflow preserves semantic actions",
        "kind": "property",
        "is_screen": True,
    }
    native_owner = {"kind": "native", "platform": "desktop"}
    packaged_owner = {
        "kind": "luau",
        "package": "heiko-default-root",
        "contribution": None,
        "digest": DIGEST,
        "platform": "desktop",
    }
    return {
        "passed": passed,
        "seed": 403,
        "requested_cases": 3,
        "filter": "fault_workflow",
        "reproduce": None,
        "platform": "desktop",
        "accounting": {
            "expected_tests": 10,
            "selected_tests": 1,
            "excluded_tests": 9,
            "excluded_by_reason": {"filtered_out": 9},
            "excluded": [
                {
                    "id": {
                        "package": "ui",
                        "file": "ui/layout_sweep",
                        "name": "layout sweep",
                        "kind": "case",
                        "is_screen": True,
                    },
                    "classification": "intentional_layout_only",
                    "reason": {"reason": "filtered_out", "filter": "fault_workflow"},
                }
            ],
            "selected": [
                {
                    "id": test_id,
                    "declared_cases": 3,
                    "classification": "portable_behavior",
                }
            ],
        },
        "roots": [
            {
                "root": "native",
                "requested_owner": native_owner,
                "executed_tests": 1,
                "passed_tests": 1 if passed else 0,
                "failed_tests": 0 if passed else 1,
                "executed_cases": 3,
                "results": [
                    {
                        "id": test_id,
                        "classification": "portable_behavior",
                        "passed": passed,
                        "cases": 3,
                        "shrinks": 0,
                        "millis": 120,
                        "error": None if passed else "simulated failure",
                        "trace": {
                            "windows_opened": 1,
                            "viewports": ["desktop"],
                            "observed_owners": [
                                {
                                    "window_index": 0,
                                    "trigger": "start",
                                    "kind": "native",
                                    "package": None,
                                    "contribution": None,
                                    "selected_package": None,
                                    "selected_contribution": None,
                                    "digest": None,
                                    "platform": "desktop",
                                    "body_adapter": False,
                                }
                            ],
                            "events": [
                                {"kind": "open", "screen": "inbox", "route": "inbox"}
                                for _ in range(80)
                            ],
                            "layout_checks": [],
                            "applied_selector_mappings": {},
                        },
                    }
                ],
            },
            {
                "root": "packaged",
                "requested_owner": packaged_owner,
                "executed_tests": 1,
                "passed_tests": 1,
                "failed_tests": 0,
                "executed_cases": 3,
                "results": [
                    {
                        "id": test_id,
                        "classification": "portable_behavior",
                        "passed": True,
                        "cases": 3,
                        "shrinks": 0,
                        "millis": 140,
                        "error": None,
                        "trace": {
                            "windows_opened": 1,
                            "viewports": ["desktop"],
                            "observed_owners": [
                                {
                                    "window_index": 0,
                                    "trigger": "start",
                                    "kind": "luau",
                                    "package": "heiko-default-root",
                                    "contribution": "window",
                                    "selected_package": "heiko-default-root",
                                    "selected_contribution": "window",
                                    "digest": DIGEST,
                                    "platform": "desktop",
                                    "body_adapter": False,
                                }
                            ],
                            "events": [
                                {"kind": "open", "screen": "inbox", "route": "inbox"}
                            ],
                            "layout_checks": [],
                            "applied_selector_mappings": {},
                        },
                    }
                ],
            },
        ],
        "failures": []
        if passed
        else [
            {
                "kind": "test_failed",
                "root": "native",
                "test": "ui::ui/fault_workflow::fault workflow preserves semantic actions",
                "error": "simulated failure",
            }
        ],
    }


def sample_transition_report(root: str) -> dict:
    is_native = root == "native"
    single = {
        "root": root,
        "requested_root": {
            "kind": "native" if is_native else "luau",
            "package": None if is_native else "heiko-default-root",
            "contribution": None,
            "digest": None if is_native else DIGEST,
        },
        "actual_package": None if is_native else "heiko-default-root",
        "actual_root_kind": "native" if is_native else "luau",
        "actual_contribution": None if is_native else "window",
        "actual_digest": None if is_native else DIGEST,
        "coverage_scope": {
            "exhaustive_workflows": False,
            "multi_step_workflow_coverage": "separate",
        },
        "matrix": {
            "fixtures": 1,
            "viewports": ["desktop"],
            "expected_starts": 1,
            "actual_starts": 1,
            "complete": True,
        },
        "counts": {
            "eligible": 2,
            "clicked": 2,
            "checked": 2,
            "unmodeled": 0,
            "failed": 0,
            "excluded": 1,
            "ambiguous": 0,
            "offscreen": 1,
            "occluded": 0,
            "navigated": 1,
            "route": 1,
            "overlay": 1,
            "command": 0,
            "selection": 0,
            "contract_strength": {
                "payload_or_state": 2,
                "event_kind_only": 0,
                "unmodeled": 0,
                "failed": 0,
            },
        },
        "distinct_actions": {
            "total": 2,
            "eligible": 2,
            "checked": 2,
            "unmodeled": 0,
            "failed": 0,
            "excluded_only": 0,
            "payload_or_state": 2,
            "event_kind_only": 0,
            "actions": [],
        },
        "missing_semantic_edges": [],
        "navigation_pairs": [],
        "starts": [
            {
                "screen": "inbox",
                "viewport": "desktop",
                "edges": {
                    "btn-1": {
                        "contract": "route",
                        "contract_strength": "payload_or_state",
                        "error": None,
                        "layout": None,
                    },
                    "btn-2": {
                        "contract": "overlay",
                        "contract_strength": "payload_or_state",
                        "error": None,
                        "layout": None,
                    },
                },
                "excluded": {
                    "btn-off": {"reason": "offscreen"},
                },
            }
        ],
    }
    return {
        "coverage_scope": single["coverage_scope"],
        "root": single["root"],
        "actual_package": single["actual_package"],
        "counts": single["counts"],
        "distinct_actions": single["distinct_actions"],
        "missing_semantic_edges": single["missing_semantic_edges"],
        "navigation_pairs": single["navigation_pairs"],
        "starts": single["starts"],
        "roots": [single],
    }


def write_json(path: Path, data: dict) -> Path:
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")
    return path


def assert_cli_rejects(artifact_dir: Path, expected_substring: str, require_transitions: bool = False) -> None:
    cmd = [
        sys.executable,
        str(VERIFIER_PATH),
        "verify",
        "--artifact-dir",
        str(artifact_dir),
        "--expected-revision",
        REV,
    ]
    if require_transitions:
        cmd.append("--require-transitions")
    proc = subprocess.run(cmd, capture_output=True, text=True)
    assert proc.returncode != 0, (
        f"expected non-zero exit for {expected_substring!r}, got 0\nstdout={proc.stdout}\nstderr={proc.stderr}"
    )
    assert expected_substring in proc.stderr, (
        f"expected {expected_substring!r} in stderr, got:\n{proc.stderr}"
    )


def build_valid_nightly(tmp: Path) -> Path:
    raw_dir = tmp / "raw"
    raw_dir.mkdir(parents=True, exist_ok=True)
    matrix_path = write_json(raw_dir / "matrix.json", sample_matrix_report())
    native_tr = write_json(raw_dir / "tr-native.json", sample_transition_report("native"))
    packaged_tr = write_json(raw_dir / "tr-packaged.json", sample_transition_report("packaged"))
    out_dir = tmp / "valid-nightly"
    package_artifacts(
        out_dir=out_dir,
        mode="nightly",
        revision=REV,
        seed=403,
        matrix_report_path=matrix_path,
        package_digests={"packaged": DIGEST},
        transitions_native_path=native_tr,
        transitions_packaged_path=packaged_tr,
        fault_matrix_passed=True,
        max_trace_events=20,
    )
    return out_dir


def main() -> None:
    with tempfile.TemporaryDirectory() as tmp_str:
        tmp = Path(tmp_str)

        # Positive case 1: valid CI artifact + sanitization + trace minimization.
        raw_ci = sample_matrix_report()
        raw_ci["roots"][0]["results"][0]["trace"]["events"][0]["secret_note"] = "sk-live-secret1234567890"
        raw_ci["roots"][0]["results"][0]["trace"]["private_state"] = {"internal": "do-not-leak"}
        raw_ci_path = write_json(tmp / "raw-ci.json", raw_ci)
        ci_dir = tmp / "valid-ci"
        package_artifacts(
            out_dir=ci_dir,
            mode="ci",
            revision=REV,
            seed=403,
            matrix_report_path=raw_ci_path,
            package_digests={"packaged": DIGEST},
            max_trace_events=16,
        )
        saved_matrix = json.loads((ci_dir / "matrix-report.json").read_text(encoding="utf-8"))
        trace = saved_matrix["roots"][0]["results"][0]["trace"]
        assert len(trace["events"]) == 16, f"expected minimized trace of 16 events, got {len(trace['events'])}"
        assert trace["truncated_events"] == 64
        assert "private_state" not in trace
        assert trace["events"][0]["secret_note"] == "[REDACTED]"

        # Positive case 2: valid nightly artifact (matrix + both transition reports).
        valid_nightly = build_valid_nightly(tmp)
        summary = verify_artifacts(valid_nightly, expected_revision=REV, require_transitions=True)
        assert summary["roots"] == ["native", "packaged"]

        # Positive case 3: recorded failure produces replay_cli in minimized-traces.json.
        raw_fail_path = write_json(tmp / "raw-fail.json", sample_matrix_report(passed=False))
        fail_dir = tmp / "fail-replay"
        package_artifacts(
            out_dir=fail_dir,
            mode="ci",
            revision=REV,
            seed=403,
            matrix_report_path=raw_fail_path,
            package_digests={"packaged": DIGEST},
            allow_failed_matrix=True,
        )
        traces_doc = json.loads((fail_dir / "minimized-traces.json").read_text(encoding="utf-8"))
        assert len(traces_doc["failure_traces"]) == 1
        assert "--screen-root native" in traces_doc["failure_traces"][0]["replay_cli"]
        assert "--seed 403" in traces_doc["failure_traces"][0]["replay_cli"]
        # Default verify still rejects a failed matrix!
        assert_cli_rejects(fail_dir, "failed test")

        # Helper to clone the valid nightly artifact dir for mutation.
        def clone_valid(name: str) -> Path:
            dest = tmp / name
            dest.mkdir(parents=True, exist_ok=True)
            for item in valid_nightly.iterdir():
                (dest / item.name).write_bytes(item.read_bytes())
            return dest

        # Negative case 1: missing report.
        d1 = clone_valid("neg-missing-matrix")
        (d1 / "matrix-report.json").unlink()
        assert_cli_rejects(d1, "missing required matrix report", require_transitions=True)

        d1b = clone_valid("neg-missing-transition")
        (d1b / "ui-transitions-packaged.json").unlink()
        assert_cli_rejects(d1b, "missing required packaged transition report", require_transitions=True)

        # Negative case 2: zero tests.
        d2 = clone_valid("neg-zero-tests")
        m2 = json.loads((d2 / "matrix-report.json").read_text(encoding="utf-8"))
        m2["accounting"]["selected_tests"] = 0
        write_json(d2 / "matrix-report.json", m2)
        assert_cli_rejects(d2, "zero tests", require_transitions=True)

        # Negative case 3: skipped matrix cell (single root, missing test in second root, and duplicate owners).
        d3 = clone_valid("neg-skipped-root")
        m3 = json.loads((d3 / "matrix-report.json").read_text(encoding="utf-8"))
        m3["roots"] = m3["roots"][:1]
        write_json(d3 / "matrix-report.json", m3)
        assert_cli_rejects(d3, "skipped matrix cell", require_transitions=True)

        d3b = clone_valid("neg-skipped-cell-count")
        m3b = json.loads((d3b / "matrix-report.json").read_text(encoding="utf-8"))
        m3b["roots"][1]["executed_tests"] = 0
        write_json(d3b / "matrix-report.json", m3b)
        assert_cli_rejects(d3b, "zero tests executed", require_transitions=True)

        d3c = clone_valid("neg-duplicate-owner")
        m3c = json.loads((d3c / "matrix-report.json").read_text(encoding="utf-8"))
        m3c["roots"][1]["requested_owner"] = copy.deepcopy(m3c["roots"][0]["requested_owner"])
        write_json(d3c / "matrix-report.json", m3c)
        assert_cli_rejects(d3c, "distinct owners", require_transitions=True)

        # Negative case 4: invalid coverage denominator.
        d4 = clone_valid("neg-invalid-denominator")
        tr4 = json.loads((d4 / "ui-transitions-packaged.json").read_text(encoding="utf-8"))
        tr4["roots"][0]["counts"]["clicked"] = 1
        write_json(d4 / "ui-transitions-packaged.json", tr4)
        assert_cli_rejects(d4, "invalid coverage denominator", require_transitions=True)

        d4b = clone_valid("neg-tampered-reconcile")
        tr4b = json.loads((d4b / "ui-transitions-native.json").read_text(encoding="utf-8"))
        tr4b["roots"][0]["counts"]["eligible"] = 99
        tr4b["roots"][0]["counts"]["clicked"] = 99
        tr4b["roots"][0]["counts"]["checked"] = 99
        write_json(d4b / "ui-transitions-native.json", tr4b)
        assert_cli_rejects(d4b, "invalid coverage denominator", require_transitions=True)

        # Negative case 5: stale prior artifact (wrong revision).
        d5 = clone_valid("neg-stale-manifest")
        man5 = json.loads((d5 / "artifact-manifest.json").read_text(encoding="utf-8"))
        man5["revision"] = STALE_REV
        write_json(d5 / "artifact-manifest.json", man5)
        assert_cli_rejects(d5, "stale prior artifact", require_transitions=True)

        d5b = clone_valid("neg-stale-transition")
        tr5b = json.loads((d5b / "ui-transitions-packaged.json").read_text(encoding="utf-8"))
        tr5b["revision"] = STALE_REV
        write_json(d5b / "ui-transitions-packaged.json", tr5b)
        assert_cli_rejects(d5b, "stale prior artifact", require_transitions=True)

        # Negative case 6: leaked raw credentials / plugin-private data.
        d6a = clone_valid("neg-leaked-credential")
        m6a = json.loads((d6a / "matrix-report.json").read_text(encoding="utf-8"))
        m6a["roots"][0]["results"][0]["error"] = "Authorization: Bearer supersecret_token_value_123456"
        write_json(d6a / "matrix-report.json", m6a)
        assert_cli_rejects(d6a, "leaked credentials or plugin-private data", require_transitions=True)

        d6b = clone_valid("neg-leaked-private-data")
        m6b = json.loads((d6b / "matrix-report.json").read_text(encoding="utf-8"))
        m6b["roots"][1]["results"][0]["trace"]["plugin_private"] = {"secret_key": "raw-value"}
        write_json(d6b / "matrix-report.json", m6b)
        assert_cli_rejects(d6b, "leaked credentials or plugin-private data", require_transitions=True)

    print("dual-root artifact verifier self-test passed (3 positive cases, 12 negative cases across all 6 refusal classes)")


if __name__ == "__main__":
    main()
