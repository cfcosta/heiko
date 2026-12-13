#!/usr/bin/env python3
"""Package, sanitize, and verify dual-root CI/nightly test artifacts (issue #403)."""

from __future__ import annotations

import argparse
import json
import re
import shlex
import sys
from pathlib import Path
from typing import Any

SCHEMA_VERSION = 1
REDACTED = "[REDACTED]"

SENSITIVE_KEY_NAMES = frozenset(
    {
        "api_key",
        "apikey",
        "access_token",
        "refresh_token",
        "client_secret",
        "secret_key",
        "private_key",
        "password",
        "passwd",
        "authorization",
        "bearer_token",
        "auth_token",
        "session_token",
        "credentials",
    }
)

PLUGIN_PRIVATE_KEY_NAMES = frozenset(
    {
        "private_state",
        "plugin_private",
        "plugin_private_data",
        "secret_store",
        "private_kv",
        "private_storage",
    }
)

SECRET_VALUE_PATTERNS = (
    ("openai_or_sk_key", re.compile(r"\bsk-[A-Za-z0-9_-]{12,}\b")),
    ("github_token", re.compile(r"\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b")),
    ("github_pat", re.compile(r"\bgithub_pat_[A-Za-z0-9_]{20,}\b")),
    ("aws_access_key", re.compile(r"\bAKIA[0-9A-Z]{16}\b")),
    ("bearer_token", re.compile(r"\bBearer\s+[A-Za-z0-9._~+/=-]{16,}")),
    (
        "private_key_pem",
        re.compile(r"-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----"),
    ),
    (
        "env_secret_assignment",
        re.compile(
            r"\b(?:TYPESAFE_API_KEY|OPENAI_API_KEY|ANTHROPIC_API_KEY|GITHUB_TOKEN|AWS_SECRET_ACCESS_KEY)\s*=\s*(?!\[REDACTED\]|\*{3,}|$)\S+"
        ),
    ),
)

SAFE_PLACEHOLDER_VALUES = frozenset({"", REDACTED, "***", "null", "none", "false", "true"})


class VerificationError(ValueError):
    """Raised when a dual-root artifact bundle violates a required invariant."""


def sanitize_string(text: str) -> str:
    result = text
    for _, pattern in SECRET_VALUE_PATTERNS:
        result = pattern.sub(REDACTED, result)
    return result


def sanitize_value(value: Any) -> Any:
    if isinstance(value, str):
        return sanitize_string(value)
    if isinstance(value, list):
        return [sanitize_value(item) for item in value]
    if isinstance(value, dict):
        cleaned: dict[str, Any] = {}
        for key, item in value.items():
            lowered = str(key).lower()
            if lowered in PLUGIN_PRIVATE_KEY_NAMES:
                continue
            if lowered in SENSITIVE_KEY_NAMES:
                if isinstance(item, str) and item.strip().lower() not in SAFE_PLACEHOLDER_VALUES:
                    cleaned[key] = REDACTED
                elif isinstance(item, (dict, list)) and item:
                    cleaned[key] = REDACTED
                else:
                    cleaned[key] = item
            else:
                cleaned[key] = sanitize_value(item)
        return cleaned
    return value


def minimize_events(
    events: list[Any], max_events: int, focus_index: int | None = None
) -> tuple[list[Any], int]:
    total = len(events)
    if total <= max_events:
        return events, 0
    if max_events <= 0:
        return [], total
    if focus_index is not None and 0 <= focus_index < total:
        half = max(1, max_events // 2)
        start = max(0, focus_index - half)
        end = min(total, start + max_events)
        start = max(0, end - max_events)
        return events[start:end], total - (end - start)
    head = max_events // 2
    tail = max_events - head
    kept = events[:head] + events[total - tail :]
    return kept, total - len(kept)


def test_identity_key(identity: dict[str, Any]) -> str:
    return f"{identity.get('package', '')}::{identity.get('file', '')}::{identity.get('name', '')}"


def build_replay_cli(
    matrix_report: dict[str, Any],
    replay_base_cmd: str,
    root_label: str | None = None,
    test_filter: str | None = None,
) -> str:
    roots = [r.get("root", "") for r in matrix_report.get("roots", []) if r.get("root")]
    parts = [replay_base_cmd]
    if root_label:
        parts.extend(["--screen-root", shlex.quote(root_label)])
    elif roots:
        parts.extend(["--screen-root-matrix", shlex.quote(",".join(roots))])
    filt = test_filter or matrix_report.get("filter")
    if filt:
        parts.extend(["--filter", shlex.quote(filt)])
    seed = matrix_report.get("seed")
    if seed is not None:
        parts.extend(["--seed", str(seed)])
    cases = matrix_report.get("requested_cases")
    if cases is not None:
        parts.extend(["--cases", str(cases)])
    reproduce = matrix_report.get("reproduce")
    if reproduce:
        parts.extend(["--reproduce", shlex.quote(str(reproduce))])
    return " ".join(parts)


def owner_identity_tuple(owner: dict[str, Any]) -> tuple[Any, ...]:
    return (
        owner.get("kind"),
        owner.get("package"),
        owner.get("contribution"),
        owner.get("digest"),
    )


def transition_owner_tuple(report: dict[str, Any]) -> tuple[Any, ...]:
    return (
        report.get("actual_root_kind") or report.get("requested_root", {}).get("kind"),
        report.get("actual_package"),
        report.get("actual_contribution"),
        report.get("actual_digest"),
    )


def scan_for_leaks(value: Any, path: str = "$") -> list[str]:
    findings: list[str] = []
    if isinstance(value, str):
        for label, pattern in SECRET_VALUE_PATTERNS:
            if pattern.search(value):
                findings.append(f"{path}: matched secret pattern {label}")
    elif isinstance(value, list):
        for index, item in enumerate(value):
            findings.extend(scan_for_leaks(item, f"{path}[{index}]"))
    elif isinstance(value, dict):
        for key, item in value.items():
            key_str = str(key)
            lowered = key_str.lower()
            child_path = f"{path}.{key_str}"
            if lowered in PLUGIN_PRIVATE_KEY_NAMES:
                findings.append(f"{child_path}: leaked plugin-private key {key_str!r}")
                continue
            if lowered in SENSITIVE_KEY_NAMES:
                if isinstance(item, str) and item.strip().lower() not in SAFE_PLACEHOLDER_VALUES:
                    findings.append(f"{child_path}: leaked unredacted credential key {key_str!r}")
                    continue
                if isinstance(item, (dict, list)) and item:
                    findings.append(
                        f"{child_path}: leaked non-empty credential container {key_str!r}"
                    )
                    continue
            findings.extend(scan_for_leaks(item, child_path))
    return findings


def load_json_object(path: Path, label: str) -> dict[str, Any]:
    if not path.is_file():
        raise VerificationError(f"missing required {label}: {path}")
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise VerificationError(f"invalid JSON in {label} ({path}): {error}") from error
    if not isinstance(data, dict):
        raise VerificationError(f"{label} ({path}) must be a JSON object")
    return data


def reconcile_transition_report(report: dict[str, Any], label: str) -> dict[str, Any]:
    root_entry = report
    if "roots" in report and isinstance(report["roots"], list) and len(report["roots"]) == 1:
        root_entry = report["roots"][0]
    if not isinstance(root_entry, dict):
        raise VerificationError(f"{label}: missing root report object")

    matrix = root_entry.get("matrix")
    if not isinstance(matrix, dict):
        raise VerificationError(f"{label}: missing matrix summary")
    expected_starts = matrix.get("expected_starts")
    actual_starts = matrix.get("actual_starts")
    complete = matrix.get("complete")
    if complete is not True:
        raise VerificationError(f"{label}: skipped matrix cell (matrix.complete is {complete!r})")
    if not isinstance(expected_starts, int) or expected_starts <= 0:
        raise VerificationError(
            f"{label}: invalid coverage denominator (expected_starts={expected_starts!r})"
        )
    if not isinstance(actual_starts, int) or actual_starts != expected_starts:
        raise VerificationError(
            f"{label}: skipped matrix cell (actual_starts={actual_starts!r} != expected_starts={expected_starts!r})"
        )

    starts = root_entry.get("starts")
    if not isinstance(starts, list) or len(starts) != actual_starts:
        raise VerificationError(
            f"{label}: invalid coverage denominator (len(starts)={len(starts) if isinstance(starts, list) else None!r} != actual_starts={actual_starts})"
        )

    counts = root_entry.get("counts")
    if not isinstance(counts, dict):
        raise VerificationError(f"{label}: missing counts object")

    raw_eligible = 0
    raw_clicked = 0
    raw_checked = 0
    raw_unmodeled = 0
    raw_failed = 0
    raw_excluded = 0
    raw_ambiguous = 0
    raw_offscreen = 0
    raw_occluded = 0

    for idx, start in enumerate(starts):
        if not isinstance(start, dict):
            raise VerificationError(f"{label}: start[{idx}] is not an object")
        edges = start.get("edges")
        excluded = start.get("excluded")
        if not isinstance(edges, dict) or not isinstance(excluded, dict):
            raise VerificationError(f"{label}: start[{idx}] missing edges/excluded objects")
        for edge in edges.values():
            if not isinstance(edge, dict):
                raise VerificationError(f"{label}: start[{idx}] edge is not an object")
            raw_eligible += 1
            raw_clicked += 1
            is_failed = edge.get("error") is not None or edge.get("layout") is not None
            if is_failed:
                raw_failed += 1
            elif isinstance(edge.get("contract"), str):
                raw_checked += 1
            else:
                raw_unmodeled += 1
        for item in excluded.values():
            raw_excluded += 1
            reason = item.get("reason") if isinstance(item, dict) else item
            if reason == "ambiguous":
                raw_ambiguous += 1
            elif reason == "offscreen":
                raw_offscreen += 1
            elif reason == "occluded":
                raw_occluded += 1
            else:
                raise VerificationError(f"{label}: unknown exclusion reason {reason!r}")

    def req_int(name: str) -> int:
        val = counts.get(name)
        if not isinstance(val, int) or isinstance(val, bool) or val < 0:
            raise VerificationError(f"{label}: invalid coverage denominator counts.{name}={val!r}")
        return val

    eligible = req_int("eligible")
    clicked = req_int("clicked")
    checked = req_int("checked")
    unmodeled = req_int("unmodeled")
    failed = req_int("failed")
    excluded_count = req_int("excluded")
    ambiguous = req_int("ambiguous")
    offscreen = req_int("offscreen")
    occluded = req_int("occluded")

    if eligible <= 0:
        raise VerificationError(f"{label}: invalid coverage denominator (eligible={eligible})")
    if clicked != eligible:
        raise VerificationError(
            f"{label}: invalid coverage denominator (clicked={clicked} != eligible={eligible})"
        )
    if checked + unmodeled + failed != clicked:
        raise VerificationError(
            f"{label}: invalid coverage denominator (checked+unmodeled+failed={checked + unmodeled + failed} != clicked={clicked})"
        )
    if ambiguous + offscreen + occluded != excluded_count:
        raise VerificationError(
            f"{label}: invalid coverage denominator (exclusion breakdown {ambiguous + offscreen + occluded} != excluded={excluded_count})"
        )
    if eligible != raw_eligible or checked != raw_checked or unmodeled != raw_unmodeled or failed != raw_failed or excluded_count != raw_excluded:
        raise VerificationError(
            f"{label}: invalid coverage denominator (reported counts do not reconcile with raw starts: "
            f"reported=({eligible},{checked},{unmodeled},{failed},{excluded_count}) "
            f"raw=({raw_eligible},{raw_checked},{raw_unmodeled},{raw_failed},{raw_excluded}))"
        )
    if failed != 0:
        raise VerificationError(f"{label}: transition report has {failed} failed edge(s)")

    distinct = root_entry.get("distinct_actions")
    if not isinstance(distinct, dict):
        raise VerificationError(f"{label}: missing distinct_actions object")
    distinct_total = distinct.get("total")
    distinct_checked = distinct.get("checked")
    if not isinstance(distinct_total, int) or distinct_total <= 0:
        raise VerificationError(
            f"{label}: invalid coverage denominator (distinct_actions.total={distinct_total!r})"
        )
    if not isinstance(distinct_checked, int) or distinct_checked <= 0:
        raise VerificationError(
            f"{label}: zero checked distinct actions (distinct_actions.checked={distinct_checked!r})"
        )

    return root_entry


def package_artifacts(
    out_dir: Path,
    mode: str,
    revision: str,
    seed: int,
    matrix_report_path: Path,
    package_digests: dict[str, str],
    transitions_native_path: Path | None = None,
    transitions_packaged_path: Path | None = None,
    fault_matrix_passed: bool | None = None,
    replay_base_cmd: str = "heiko-plugin test tests/ui",
    max_trace_events: int = 64,
    allow_failed_matrix: bool = False,
) -> Path:
    if not revision.strip():
        raise VerificationError("revision cannot be empty")
    raw_matrix = load_json_object(matrix_report_path, "raw matrix report")
    sanitized_matrix = sanitize_value(raw_matrix)

    divergent_indices: dict[str, int] = {}
    for failure in sanitized_matrix.get("failures", []):
        if isinstance(failure, dict) and failure.get("kind") == "semantic_trace_divergence":
            test_key = failure.get("test")
            idx = failure.get("first_divergent_event")
            if isinstance(test_key, str) and isinstance(idx, int):
                divergent_indices[test_key] = idx

    minimized_traces: list[dict[str, Any]] = []
    observed_digests = dict(package_digests)

    for root_report in sanitized_matrix.get("roots", []):
        if not isinstance(root_report, dict):
            continue
        root_label = str(root_report.get("root", "unknown"))
        req_owner = root_report.get("requested_owner")
        if isinstance(req_owner, dict) and isinstance(req_owner.get("digest"), str):
            observed_digests.setdefault(root_label, req_owner["digest"])
            if isinstance(req_owner.get("package"), str):
                observed_digests.setdefault(req_owner["package"], req_owner["digest"])

        for result in root_report.get("results", []):
            if not isinstance(result, dict):
                continue
            identity = result.get("id", {})
            key = test_identity_key(identity) if isinstance(identity, dict) else ""
            trace = result.get("trace")
            if isinstance(trace, dict) and isinstance(trace.get("events"), list):
                focus = divergent_indices.get(key)
                kept_events, truncated = minimize_events(trace["events"], max_trace_events, focus)
                trace["events"] = kept_events
                if truncated > 0:
                    trace["truncated_events"] = truncated
                if not result.get("passed", True) or key in divergent_indices:
                    minimized_traces.append(
                        {
                            "root": root_label,
                            "test": key,
                            "passed": bool(result.get("passed", False)),
                            "error": result.get("error"),
                            "replay_cli": build_replay_cli(
                                sanitized_matrix,
                                replay_base_cmd,
                                root_label=root_label,
                                test_filter=identity.get("name")
                                if isinstance(identity, dict)
                                else None,
                            ),
                            "windows_opened": trace.get("windows_opened", 0),
                            "observed_owners": trace.get("observed_owners", []),
                            "events": kept_events,
                            "truncated_events": truncated,
                        }
                    )

    out_dir.mkdir(parents=True, exist_ok=True)
    written_files: list[str] = ["artifact-manifest.json", "matrix-report.json", "minimized-traces.json"]

    (out_dir / "matrix-report.json").write_text(
        json.dumps(sanitized_matrix, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )

    traces_doc = {
        "schema_version": SCHEMA_VERSION,
        "revision": revision,
        "seed": seed,
        "max_trace_events": max_trace_events,
        "failure_traces": minimized_traces,
    }
    (out_dir / "minimized-traces.json").write_text(
        json.dumps(traces_doc, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )

    transition_counts: dict[str, Any] = {}
    for label, src_path, filename in (
        ("native", transitions_native_path, "ui-transitions-native.json"),
        ("packaged", transitions_packaged_path, "ui-transitions-packaged.json"),
    ):
        if src_path is None:
            continue
        raw_tr = load_json_object(src_path, f"{label} transition report")
        sanitized_tr = sanitize_value(raw_tr)
        sanitized_tr["revision"] = revision
        (out_dir / filename).write_text(
            json.dumps(sanitized_tr, indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        written_files.append(filename)
        root_entry = (
            sanitized_tr["roots"][0]
            if isinstance(sanitized_tr.get("roots"), list) and len(sanitized_tr["roots"]) == 1
            else sanitized_tr
        )
        if isinstance(root_entry, dict):
            if isinstance(root_entry.get("actual_digest"), str):
                observed_digests.setdefault(label, root_entry["actual_digest"])
            transition_counts[label] = {
                "matrix": root_entry.get("matrix", {}),
                "counts": root_entry.get("counts", {}),
                "distinct_actions": {
                    "total": root_entry.get("distinct_actions", {}).get("total"),
                    "checked": root_entry.get("distinct_actions", {}).get("checked"),
                },
            }

    accounting = sanitized_matrix.get("accounting", {})
    root_counts = {}
    per_root_replay = {}
    for root_report in sanitized_matrix.get("roots", []):
        if isinstance(root_report, dict) and isinstance(root_report.get("root"), str):
            label = root_report["root"]
            root_counts[label] = {
                "executed_tests": root_report.get("executed_tests"),
                "passed_tests": root_report.get("passed_tests"),
                "failed_tests": root_report.get("failed_tests"),
                "executed_cases": root_report.get("executed_cases"),
            }
            per_root_replay[label] = build_replay_cli(
                sanitized_matrix, replay_base_cmd, root_label=label
            )

    manifest: dict[str, Any] = {
        "schema_version": SCHEMA_VERSION,
        "mode": mode,
        "revision": revision,
        "seed": seed,
        "package_digests": observed_digests,
        "counts": {
            "expected_tests": accounting.get("expected_tests"),
            "selected_tests": accounting.get("selected_tests"),
            "excluded_tests": accounting.get("excluded_tests"),
            "roots": root_counts,
        },
        "exclusions": {
            "total": accounting.get("excluded_tests", 0),
            "by_reason": accounting.get("excluded_by_reason", {}),
            "cases": accounting.get("excluded", []),
        },
        "replay_cli": {
            "matrix": build_replay_cli(sanitized_matrix, replay_base_cmd),
            "per_root": per_root_replay,
            "failures": [
                {"root": item["root"], "test": item["test"], "cmd": item["replay_cli"]}
                for item in minimized_traces
            ],
        },
        "files": sorted(written_files),
    }
    if transition_counts:
        manifest["counts"]["transitions"] = transition_counts
    if fault_matrix_passed is not None:
        manifest["fault_matrix_passed"] = fault_matrix_passed

    (out_dir / "artifact-manifest.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )

    verify_artifacts(
        artifact_dir=out_dir,
        expected_revision=revision,
        require_transitions=(mode == "nightly")
        or (transitions_native_path is not None)
        or (transitions_packaged_path is not None),
        allow_failed_matrix=allow_failed_matrix,
    )
    return out_dir


def verify_artifacts(
    artifact_dir: Path,
    expected_revision: str,
    require_transitions: bool = False,
    allow_failed_matrix: bool = False,
) -> dict[str, Any]:
    if not expected_revision.strip():
        raise VerificationError("expected_revision must be non-empty")
    if not artifact_dir.is_dir():
        raise VerificationError(f"missing artifact directory: {artifact_dir}")

    manifest = load_json_object(artifact_dir / "artifact-manifest.json", "artifact manifest")
    matrix = load_json_object(artifact_dir / "matrix-report.json", "matrix report")
    traces = load_json_object(artifact_dir / "minimized-traces.json", "minimized traces")

    # 1. Revision freshness check (reject stale prior artifacts).
    manifest_rev = manifest.get("revision")
    if manifest_rev != expected_revision:
        raise VerificationError(
            f"stale prior artifact: manifest revision {manifest_rev!r} != expected {expected_revision!r}"
        )
    if traces.get("revision") != expected_revision:
        raise VerificationError(
            f"stale prior artifact: minimized-traces revision {traces.get('revision')!r} != expected {expected_revision!r}"
        )

    # 2. Leak check across all files in the artifact directory.
    for path in sorted(artifact_dir.rglob("*")):
        if not path.is_file():
            continue
        if path.suffix == ".json":
            doc = load_json_object(path, path.name)
            leaks = scan_for_leaks(doc, path.name)
            if leaks:
                raise VerificationError(
                    f"leaked credentials or plugin-private data in {path.name}: {'; '.join(leaks[:5])}"
                )
        else:
            raw_text = path.read_text(encoding="utf-8", errors="ignore")
            leaks = scan_for_leaks(raw_text, path.name)
            if leaks:
                raise VerificationError(
                    f"leaked credentials or plugin-private data in {path.name}: {'; '.join(leaks[:5])}"
                )

    # 3. Matrix accounting & zero-test checks.
    accounting = matrix.get("accounting")
    if not isinstance(accounting, dict):
        raise VerificationError("matrix report missing accounting object")
    expected_tests = accounting.get("expected_tests")
    selected_tests = accounting.get("selected_tests")
    if not isinstance(expected_tests, int) or expected_tests <= 0:
        raise VerificationError(f"zero tests: expected_tests={expected_tests!r}")
    if not isinstance(selected_tests, int) or selected_tests <= 0:
        raise VerificationError(f"zero tests: selected_tests={selected_tests!r}")

    if manifest.get("seed") != matrix.get("seed"):
        raise VerificationError(
            f"seed mismatch: manifest seed {manifest.get('seed')!r} != matrix seed {matrix.get('seed')!r}"
        )

    # 4. Matrix cells, distinct owners, and matching nonzero coverage.
    roots = matrix.get("roots")
    if not isinstance(roots, list) or len(roots) < 2:
        raise VerificationError(
            f"skipped matrix cell: expected at least 2 roots, found {len(roots) if isinstance(roots, list) else 0}"
        )

    package_digests = manifest.get("package_digests")
    if not isinstance(package_digests, dict) or not package_digests:
        raise VerificationError("manifest missing package_digests")

    seen_root_labels: set[str] = set()
    seen_owners: set[tuple[Any, ...]] = set()
    baseline_test_keys: set[str] | None = None
    baseline_case_counts: dict[str, int] | None = None

    for root_report in roots:
        if not isinstance(root_report, dict):
            raise VerificationError("root report entry is not an object")
        label = root_report.get("root")
        if not isinstance(label, str) or not label:
            raise VerificationError("root report missing root label")
        if label in seen_root_labels:
            raise VerificationError(f"duplicate root label in matrix report: {label!r}")
        seen_root_labels.add(label)

        req_owner = root_report.get("requested_owner")
        if not isinstance(req_owner, dict):
            raise VerificationError(f"root {label!r} missing requested_owner")
        owner_tuple = owner_identity_tuple(req_owner)
        if owner_tuple in seen_owners:
            raise VerificationError(
                f"roots do not have distinct owners: duplicate owner {owner_tuple!r} for root {label!r}"
            )
        seen_owners.add(owner_tuple)

        if req_owner.get("kind") == "luau":
            digest = req_owner.get("digest")
            if not isinstance(digest, str) or not digest:
                raise VerificationError(f"packaged root {label!r} missing package digest")
            if digest not in package_digests.values():
                raise VerificationError(
                    f"packaged root {label!r} digest {digest!r} missing from manifest package_digests"
                )

        executed_tests = root_report.get("executed_tests")
        passed_tests = root_report.get("passed_tests")
        failed_tests = root_report.get("failed_tests")
        executed_cases = root_report.get("executed_cases")
        results = root_report.get("results")

        if not isinstance(executed_tests, int) or executed_tests <= 0:
            raise VerificationError(f"zero tests executed for root {label!r}")
        if executed_tests != selected_tests:
            raise VerificationError(
                f"skipped matrix cell for root {label!r}: executed_tests={executed_tests} != selected_tests={selected_tests}"
            )
        if not isinstance(results, list) or len(results) != selected_tests:
            raise VerificationError(
                f"skipped matrix cell for root {label!r}: len(results)={len(results) if isinstance(results, list) else None} != selected_tests={selected_tests}"
            )
        if not isinstance(passed_tests, int) or not isinstance(failed_tests, int) or passed_tests + failed_tests != executed_tests:
            raise VerificationError(
                f"invalid test accounting for root {label!r}: passed({passed_tests}) + failed({failed_tests}) != executed({executed_tests})"
            )
        if not isinstance(executed_cases, int) or executed_cases <= 0:
            raise VerificationError(f"zero executed cases for root {label!r}")
        if not allow_failed_matrix and failed_tests != 0:
            raise VerificationError(f"root {label!r} recorded {failed_tests} failed test(s)")

        test_keys: set[str] = set()
        case_counts: dict[str, int] = {}
        for result in results:
            if not isinstance(result, dict):
                raise VerificationError(f"root {label!r} contains non-object test result")
            identity = result.get("id")
            if not isinstance(identity, dict):
                raise VerificationError(f"root {label!r} test result missing id")
            key = test_identity_key(identity)
            test_keys.add(key)
            cases_val = result.get("cases")
            if cases_val is not None:
                if not isinstance(cases_val, int) or cases_val <= 0:
                    raise VerificationError(f"zero cases for {label}::{key}: {cases_val!r}")
                case_counts[key] = cases_val
            if identity.get("is_screen"):
                trace = result.get("trace", {})
                observed = trace.get("observed_owners") if isinstance(trace, dict) else None
                if not isinstance(observed, list) or not observed:
                    raise VerificationError(
                        f"skipped screen verification for {label}::{key}: no observed_owners recorded"
                    )
                for obs in observed:
                    if not isinstance(obs, dict) or obs.get("kind") != req_owner.get("kind"):
                        raise VerificationError(
                            f"owner mismatch for {label}::{key}: observed {obs!r} vs requested {req_owner!r}"
                        )

        if baseline_test_keys is None:
            baseline_test_keys = test_keys
            baseline_case_counts = case_counts
        else:
            if test_keys != baseline_test_keys:
                raise VerificationError(
                    f"skipped matrix cell: root {label!r} executed different tests than baseline"
                )
            if case_counts != baseline_case_counts:
                raise VerificationError(
                    f"coverage mismatch: root {label!r} case counts {case_counts} != baseline {baseline_case_counts}"
                )

    if not allow_failed_matrix:
        if matrix.get("passed") is not True:
            raise VerificationError("matrix report passed is not true")
        if matrix.get("failures"):
            raise VerificationError(
                f"matrix report contains {len(matrix['failures'])} failure(s)"
            )

    if manifest.get("mode") == "nightly":
        require_transitions = True
        if manifest.get("fault_matrix_passed") is not True:
            raise VerificationError(
                f"nightly artifact missing passing fault_matrix_passed flag (got {manifest.get('fault_matrix_passed')!r})"
            )

    # 5. Transition reports (nightly or whenever present).
    native_tr_path = artifact_dir / "ui-transitions-native.json"
    packaged_tr_path = artifact_dir / "ui-transitions-packaged.json"
    if require_transitions or native_tr_path.exists() or packaged_tr_path.exists():
        native_tr = load_json_object(native_tr_path, "native transition report")
        packaged_tr = load_json_object(packaged_tr_path, "packaged transition report")
        for label, doc in (("native", native_tr), ("packaged", packaged_tr)):
            if doc.get("revision") != expected_revision:
                raise VerificationError(
                    f"stale prior artifact: {label} transition report revision {doc.get('revision')!r} != expected {expected_revision!r}"
                )
        native_root = reconcile_transition_report(native_tr, "ui-transitions-native.json")
        packaged_root = reconcile_transition_report(packaged_tr, "ui-transitions-packaged.json")
        if transition_owner_tuple(native_root) == transition_owner_tuple(packaged_root):
            raise VerificationError(
                "transition reports do not have distinct owners"
            )
        if native_root["matrix"]["expected_starts"] != packaged_root["matrix"]["expected_starts"]:
            raise VerificationError(
                "transition reports do not have matching start matrix denominators"
            )
        packaged_digest = packaged_root.get("actual_digest")
        if not isinstance(packaged_digest, str) or packaged_digest not in package_digests.values():
            raise VerificationError(
                f"packaged transition report digest {packaged_digest!r} missing from manifest package_digests"
            )

    return {
        "mode": manifest.get("mode"),
        "revision": manifest_rev,
        "seed": manifest.get("seed"),
        "roots": sorted(seen_root_labels),
        "selected_tests": selected_tests,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    pkg = subparsers.add_parser("package", help="Sanitize, package, and verify artifacts")
    pkg.add_argument("--out", type=Path, required=True)
    pkg.add_argument("--mode", choices=("ci", "nightly"), required=True)
    pkg.add_argument("--revision", required=True)
    pkg.add_argument("--seed", type=int, required=True)
    pkg.add_argument("--matrix-report", type=Path, required=True)
    pkg.add_argument("--package-digest", action="append", default=[])
    pkg.add_argument("--transitions-native", type=Path, default=None)
    pkg.add_argument("--transitions-packaged", type=Path, default=None)
    pkg.add_argument("--fault-matrix-passed", choices=("true", "false"), default=None)
    pkg.add_argument("--replay-base-cmd", default="heiko-plugin test tests/ui")
    pkg.add_argument("--max-trace-events", type=int, default=64)
    pkg.add_argument("--allow-failed-matrix", action="store_true")

    ver = subparsers.add_parser("verify", help="Verify an existing artifact directory")
    ver.add_argument("--artifact-dir", type=Path, required=True)
    ver.add_argument("--expected-revision", required=True)
    ver.add_argument("--require-transitions", action="store_true")
    ver.add_argument("--allow-failed-matrix", action="store_true")

    args = parser.parse_args(argv)
    try:
        if args.command == "package":
            digests: dict[str, str] = {}
            for item in args.package_digest:
                if "=" not in item:
                    raise VerificationError(
                        f"--package-digest expects key=sha256, got {item!r}"
                    )
                key, val = item.split("=", 1)
                digests[key.strip()] = val.strip()
            fault_passed = (
                None
                if args.fault_matrix_passed is None
                else args.fault_matrix_passed == "true"
            )
            package_artifacts(
                out_dir=args.out,
                mode=args.mode,
                revision=args.revision,
                seed=args.seed,
                matrix_report_path=args.matrix_report,
                package_digests=digests,
                transitions_native_path=args.transitions_native,
                transitions_packaged_path=args.transitions_packaged,
                fault_matrix_passed=fault_passed,
                replay_base_cmd=args.replay_base_cmd,
                max_trace_events=args.max_trace_events,
                allow_failed_matrix=args.allow_failed_matrix,
            )
            print(f"verified dual-root {args.mode} artifacts in {args.out}")
        else:
            summary = verify_artifacts(
                artifact_dir=args.artifact_dir,
                expected_revision=args.expected_revision,
                require_transitions=args.require_transitions,
                allow_failed_matrix=args.allow_failed_matrix,
            )
            print(
                f"verified dual-root {summary['mode']} artifacts "
                f"(rev={summary['revision'][:12]}, seed={summary['seed']}, "
                f"roots={','.join(summary['roots'])}, selected={summary['selected_tests']})"
            )
    except VerificationError as error:
        print(f"dual-root artifact verification failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
