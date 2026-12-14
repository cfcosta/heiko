//! Gate #415: Default switch to the verified bundled Luau root with a trusted
//! native recovery path and release-evidence verification.

mod common;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use common::{
    DESKTOP,
    PHONE,
    assert_no_overflow,
    has_key,
    has_text,
    make_project_catalog,
    make_waiting_run,
    register_luau_root,
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        packaged_root,
        root::{Catalog as Roots, Choice},
    },
};
use heiko_ui_state::{
    client_release_selection::{
        Choice as ReleaseChoice,
        Preference,
        Selection,
    },
    route::Route,
    update::HostUpdate,
};
use serde_json::json;
use tempfile::TempDir;

const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";
const RECOVERY_BANNER_KEY: &str = "packaged-root-recovery";
const RECOVERY_BANNER_TEXT: &str =
    "The Luau interface could not start. The native interface is active.";

fn default_root_id() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
    }
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    assert_eq!(hex.len() % 2, 0, "digest hex must have even length");
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("valid hex"))
        .collect()
}

fn pack_bundle_raw(
    metadata_json: &[u8],
    pins_json: &[u8],
    files: &[(&str, &[u8])],
) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    let count = (files.len() as u64).to_be_bytes();
    for field in [metadata_json, pins_json, &count] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    for (path, content) in files {
        let hash = hex_to_bytes(&bundle_digest(content));
        for field in [path.as_bytes(), hash.as_slice(), *content] {
            bytes.extend((field.len() as u64).to_be_bytes());
            bytes.extend(field);
        }
    }
    bytes
}

fn pack_default_client_bundle() -> (Vec<u8>, String) {
    let src_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/default/src");
    let mut files = BTreeMap::<String, Vec<u8>>::new();
    let mut pending = vec!["client".to_owned()];
    while let Some(name) = pending.pop() {
        let rel = format!("src/{name}.luau");
        if files.contains_key(&rel) {
            continue;
        }
        let path = src_dir.join(format!("{name}.luau"));
        let source = fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
        for site in heiko_ui_client_luau::imports::import_sites(&source)
            .unwrap_or_else(|err| {
                panic!("import_sites {}: {err}", path.display())
            })
        {
            if site.name != "heiko" {
                pending.push(site.name);
            }
        }
        files.insert(rel, source.into_bytes());
    }
    assert!(
        files.contains_key("src/client.luau"),
        "client/default/src must contain client.luau"
    );
    let metadata = Metadata {
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        version: "0.1.0".into(),
        api: ApiVersion::V1,
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let metadata_json =
        serde_json::to_vec(&metadata).expect("serialize metadata");
    let file_refs = files
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()))
        .collect::<Vec<_>>();
    let bytes = pack_bundle_raw(&metadata_json, b"{}", &file_refs);
    let digest = bundle_digest(&bytes);
    Verified::verify(&bytes, &digest)
        .expect("packed client/default bundle must verify cleanly");
    (bytes, digest)
}

fn write_archive_with_digest(
    dir: &Path,
    stem: &str,
    bytes: &[u8],
    digest: &str,
) -> PathBuf {
    let archive_path = dir.join(format!("{stem}.bundle"));
    let digest_path = archive_path.with_extension("sha256");
    fs::write(&archive_path, bytes).expect("write bundle archive");
    fs::write(&digest_path, digest).expect("write bundle sha256");
    archive_path
}

fn has_label_or_text(runner: &RuneScreenRunner, expected: &str) -> bool {
    runner.elements().iter().any(|el| {
        !el.exiting
            && (el.label.as_deref() == Some(expected)
                || el.text.as_deref() == Some(expected))
    })
}

fn seeded_state(width: f32) -> RuneShellState {
    let catalog = make_project_catalog("work", "Heiko", &["heiko"]);
    let run = make_waiting_run(
        "run-gate-415",
        "Verify bundled Luau root",
        "Confirm fresh boot uses heiko-default-root.",
    );
    let mut state = RuneShellState::new_workspace(width);
    state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 2);
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    state
}

#[derive(Debug, Clone)]
struct DeviceResult {
    platform: String,
    passed: bool,
}

#[derive(Debug, Clone)]
struct ReleaseEvidence {
    commit: String,
    bundle_digest: String,
    binary_hash: String,
    ci_passed: bool,
    skipped_workflows: Vec<String>,
    device_results: Vec<DeviceResult>,
    fixture_count: usize,
    quiet_legacy_fallback_count: usize,
    startup_ms_delta: f64,
    memory_mb_delta: f64,
    frame_ms_delta: f64,
    external_inbox_owner_binary_hash: String,
    public_bundle_fork_owner_binary_hash: String,
}

fn validate_release_evidence(
    evidence: &ReleaseEvidence,
    expected_commit: &str,
    expected_bundle_digest: &str,
) -> Result<(), String> {
    if evidence.commit.trim().is_empty() || evidence.commit != expected_commit {
        return Err(format!(
            "stale or mismatched commit evidence: got {:?}, expected {:?}",
            evidence.commit, expected_commit
        ));
    }
    if evidence.bundle_digest.trim().is_empty()
        || evidence.bundle_digest != expected_bundle_digest
    {
        return Err(format!(
            "stale or mismatched bundle digest: got {:?}, expected {:?}",
            evidence.bundle_digest, expected_bundle_digest
        ));
    }
    if evidence.binary_hash.trim().is_empty() {
        return Err("missing binary hash in release evidence".into());
    }
    if !evidence.ci_passed {
        return Err("CI gate did not pass".into());
    }
    if !evidence.skipped_workflows.is_empty() {
        return Err(format!(
            "skipped workflows are not allowed: {:?}",
            evidence.skipped_workflows
        ));
    }
    if evidence.device_results.is_empty() {
        return Err("missing device verification results".into());
    }
    for required in ["desktop", "phone"] {
        let passed = evidence
            .device_results
            .iter()
            .any(|res| res.platform == required && res.passed);
        if !passed {
            return Err(format!(
                "missing passing device result for required platform {required:?}"
            ));
        }
    }
    if evidence.fixture_count == 0 {
        return Err("zero fixture count in release evidence".into());
    }
    if evidence.quiet_legacy_fallback_count > 0 {
        return Err(format!(
            "quiet legacy fallback detected ({} occurrences)",
            evidence.quiet_legacy_fallback_count
        ));
    }
    if !evidence.startup_ms_delta.is_finite()
        || !evidence.memory_mb_delta.is_finite()
        || !evidence.frame_ms_delta.is_finite()
    {
        return Err("baseline performance deltas must be finite".into());
    }
    if evidence.external_inbox_owner_binary_hash != evidence.binary_hash {
        return Err(
            "Gate #420 external inbox owner evidence must match the release binary hash"
                .into(),
        );
    }
    if evidence.public_bundle_fork_owner_binary_hash != evidence.binary_hash {
        return Err(
            "Gate #421 public bundle fork owner evidence must match the release binary hash"
                .into(),
        );
    }
    Ok(())
}

#[test]
fn client_default_gate_boots_fresh_and_upgraded_desktop_phone_and_headless_on_bundled_root()
 {
    let dir = TempDir::new().expect("tempdir");
    let (bundle_bytes, digest) = pack_default_client_bundle();
    let archive_path = write_archive_with_digest(
        dir.path(),
        "heiko-default-root",
        &bundle_bytes,
        &digest,
    );
    let verified = packaged_root::read_archive(&archive_path)
        .expect("verified packaged default root archive");
    assert_eq!(verified.digest(), digest);
    let expected_choice = Choice::Installed(default_root_id());

    // 1. Fresh desktop boot on bundled Luau root.
    let mut fresh_desktop = seeded_state(DESKTOP.0);
    fresh_desktop
        .install_default_luau_root(&verified)
        .expect("install bundled Luau root on fresh desktop");
    let mut desktop_runner = RuneScreenRunner::new(fresh_desktop, DESKTOP);
    assert_eq!(desktop_runner.root(), expected_choice);
    assert_eq!(desktop_runner.state().selected_root(), expected_choice);
    assert_eq!(
        desktop_runner.state().root_archive_digest(),
        Some(digest.as_str())
    );
    assert!(!has_key(&desktop_runner, RECOVERY_BANNER_KEY));
    assert!(
        desktop_runner
            .state_mut()
            .take_workspace_events()
            .is_empty(),
        "fresh desktop boot must not emit spurious workspace events"
    );
    assert!(!desktop_runner.elements().is_empty());
    assert_no_overflow(&desktop_runner, "gate-415 fresh desktop");

    // 2. Upgraded desktop boot (existing data directory without a custom root override).
    let upgrade_dir = TempDir::new().expect("upgrade tempdir");
    let mut upgraded_desktop = seeded_state(DESKTOP.0);
    upgraded_desktop
        .configure_desktop_layouts(
            upgrade_dir.path(),
            "host-upgraded".to_owned(),
        )
        .expect("load default desktop layout preferences");
    upgraded_desktop
        .install_default_luau_root(&verified)
        .expect("install bundled Luau root on upgraded desktop");
    let upgraded_runner = RuneScreenRunner::new(upgraded_desktop, DESKTOP);
    assert_eq!(upgraded_runner.root(), expected_choice);
    assert_eq!(
        upgraded_runner.state().root_archive_digest(),
        Some(digest.as_str())
    );
    assert!(!has_key(&upgraded_runner, RECOVERY_BANNER_KEY));
    assert_no_overflow(&upgraded_runner, "gate-415 upgraded desktop");

    // 3. Fresh phone boot on bundled Luau root with native escape hatch available.
    let mut fresh_phone = seeded_state(PHONE.0);
    fresh_phone.start_phone_client_root(&bundle_bytes, &digest);
    assert!(fresh_phone.phone_client_root_ready());
    let phone_runner = RuneScreenRunner::new(fresh_phone, PHONE);
    assert_eq!(phone_runner.root(), expected_choice);
    assert_eq!(
        phone_runner.state().root_archive_digest(),
        Some(digest.as_str())
    );
    assert!(!has_key(&phone_runner, RECOVERY_BANNER_KEY));
    assert!(
        has_key(&phone_runner, "phone-client-recover"),
        "phone boot must keep the trusted native recovery control accessible"
    );
    assert_no_overflow(&phone_runner, "gate-415 fresh phone");

    // 4. Headless boot across primary routes stays on bundled Luau root.
    let mut headless = seeded_state(DESKTOP.0);
    headless
        .install_default_luau_root(&verified)
        .expect("install bundled Luau root on headless runner");
    let mut headless_runner = RuneScreenRunner::new(headless, DESKTOP);
    for route in [Route::inbox(), Route::NewRun, Route::Workspace] {
        headless_runner.state_mut().navigate_workspace(route);
        headless_runner.invalidate();
        headless_runner.settle();
        assert_eq!(headless_runner.root(), expected_choice);
        assert!(!has_key(&headless_runner, RECOVERY_BANNER_KEY));
    }

    // 5. Checked release evidence checklist (positive + negative fault cases).
    let expected_commit = "0123456789abcdef0123456789abcdef01234567";
    let binary_hash =
        "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
    let valid_evidence = ReleaseEvidence {
        commit: expected_commit.into(),
        bundle_digest: digest.clone(),
        binary_hash: binary_hash.into(),
        ci_passed: true,
        skipped_workflows: Vec::new(),
        device_results: vec![
            DeviceResult {
                platform: "desktop".into(),
                passed: true,
            },
            DeviceResult {
                platform: "phone".into(),
                passed: true,
            },
        ],
        fixture_count: 12,
        quiet_legacy_fallback_count: 0,
        startup_ms_delta: 4.5,
        memory_mb_delta: 2.0,
        frame_ms_delta: 0.4,
        external_inbox_owner_binary_hash: binary_hash.into(),
        public_bundle_fork_owner_binary_hash: binary_hash.into(),
    };
    validate_release_evidence(&valid_evidence, expected_commit, &digest)
        .expect("complete release evidence must pass");

    // Negative fault: missing device results.
    let mut missing_devices = valid_evidence.clone();
    missing_devices.device_results.clear();
    assert!(
        validate_release_evidence(&missing_devices, expected_commit, &digest)
            .is_err()
    );

    // Negative fault: skipped workflows.
    let mut skipped = valid_evidence.clone();
    skipped.skipped_workflows.push("phone-device-smoke".into());
    assert!(
        validate_release_evidence(&skipped, expected_commit, &digest).is_err()
    );

    // Negative fault: zero fixture counts.
    let mut zero_fixtures = valid_evidence.clone();
    zero_fixtures.fixture_count = 0;
    assert!(
        validate_release_evidence(&zero_fixtures, expected_commit, &digest)
            .is_err()
    );

    // Negative fault: quiet legacy fallback.
    let mut quiet_fallback = valid_evidence.clone();
    quiet_fallback.quiet_legacy_fallback_count = 1;
    assert!(
        validate_release_evidence(&quiet_fallback, expected_commit, &digest)
            .is_err()
    );

    // Negative fault: stale commit or stale bundle hash.
    let mut stale_commit = valid_evidence.clone();
    stale_commit.commit = "deadbeefdeadbeefdeadbeefdeadbeefdeadbeef".into();
    assert!(
        validate_release_evidence(&stale_commit, expected_commit, &digest)
            .is_err()
    );

    let mut stale_hash = valid_evidence.clone();
    stale_hash.bundle_digest = "0".repeat(64);
    assert!(
        validate_release_evidence(&stale_hash, expected_commit, &digest)
            .is_err()
    );

    // Negative fault: #420 or #421 evidence from a different binary.
    let mut mismatched_binary = valid_evidence;
    mismatched_binary.public_bundle_fork_owner_binary_hash = "1".repeat(64);
    assert!(
        validate_release_evidence(&mismatched_binary, expected_commit, &digest)
            .is_err()
    );
}

#[test]
fn client_default_gate_preserves_explicit_local_choice_and_selectable_legacy_root()
 {
    let (bundle_bytes, digest) = pack_default_client_bundle();
    let verified =
        Verified::verify(&bundle_bytes, &digest).expect("verified bundle");
    let expected_default = Choice::Installed(default_root_id());

    // 1. Explicit local custom root choice is preserved across layout changes.
    let mut roots = Roots::default();
    let custom_id = register_luau_root(
        &mut roots,
        "custom-local-root",
        r#"
local ui = require("heiko").ui
return ui.root {
    id = "window",
    render = function(window, nav)
        local mode = if window.viewport.width < 720 then "phone" else "desktop"
        return ui.button("custom-local-" .. mode, nav.back())
    end,
}
"#,
    );
    let custom_choice = Choice::Installed(custom_id);
    let mut custom_runner = RuneScreenRunner::with_root(
        seeded_state(DESKTOP.0),
        DESKTOP,
        &roots,
        &custom_choice,
    )
    .expect("mount explicit custom local root");
    assert_eq!(custom_runner.root(), custom_choice);
    assert!(has_label_or_text(&custom_runner, "custom-local-desktop"));

    custom_runner.resize(PHONE.0, PHONE.1);
    assert_eq!(custom_runner.root(), custom_choice);
    assert!(has_label_or_text(&custom_runner, "custom-local-phone"));
    assert!(!has_key(&custom_runner, RECOVERY_BANNER_KEY));

    // 2. Explicit legacy/native (Choice::Bundled) override stays selectable
    //    and is respected without silent flip or false recovery banner.
    let mut desktop_state = seeded_state(DESKTOP.0);
    desktop_state
        .install_default_luau_root(&verified)
        .expect("install bundled root before selecting legacy override");
    let mut desktop_runner = RuneScreenRunner::new(desktop_state, DESKTOP);
    assert_eq!(desktop_runner.root(), expected_default);

    desktop_runner
        .choose_root(&roots, &Choice::Bundled)
        .expect("explicitly select legacy native root");
    assert_eq!(desktop_runner.root(), Choice::Bundled);
    assert_eq!(desktop_runner.state().selected_root(), Choice::Bundled);
    assert_eq!(desktop_runner.state().root_archive_digest(), None);
    assert!(!has_key(&desktop_runner, RECOVERY_BANNER_KEY));

    // 3. Explicit phone native override via trusted control switches cleanly
    //    without marking a startup failure.
    let mut phone_state = seeded_state(PHONE.0);
    phone_state.start_phone_client_root(&bundle_bytes, &digest);
    let mut phone_runner = RuneScreenRunner::new(phone_state, PHONE);
    assert_eq!(phone_runner.root(), expected_default);
    assert!(phone_runner.state().phone_client_root_ready());

    phone_runner
        .click("phone-client-recover")
        .expect("click trusted native recovery control");
    assert_eq!(phone_runner.root(), Choice::Bundled);
    assert!(!phone_runner.state().phone_client_root_ready());
    assert!(phone_runner.state_mut().take_phone_native_request());
    assert!(!has_key(&phone_runner, RECOVERY_BANNER_KEY));

    // 4. Persisted explicit device override (ReleaseChoice::Bundled) survives
    //    serialization without silently flipping.
    let mut persisted = Preference::default();
    persisted.choice = ReleaseChoice::Bundled;
    let encoded = serde_json::to_vec(&persisted).expect("encode preference");
    let decoded: Preference =
        serde_json::from_slice(&encoded).expect("decode preference");
    let selection = Selection::new(decoded);
    assert_eq!(selection.preference().choice, ReleaseChoice::Bundled);
}

#[test]
fn client_default_gate_recovers_without_scripts_or_network_on_faults() {
    let dir = TempDir::new().expect("tempdir");

    // 1. Fault: incompatible client API version (api = 99) must fail before
    //    any Luau script runs and enter trusted native recovery with zero
    //    workspace events or desktop actions.
    let bad_api_metadata = serde_json::to_vec(&json!({
        "package": DEFAULT_ROOT_PACKAGE,
        "version": "0.1.0",
        "api": 99,
        "entry": "src/client.luau",
        "imports": {},
    }))
    .expect("serialize incompatible api metadata");
    let poison_script =
        b"error('script must never execute on incompatible api')";
    let bad_api_bytes = pack_bundle_raw(
        &bad_api_metadata,
        b"{}",
        &[("src/client.luau", poison_script)],
    );
    let bad_api_digest = bundle_digest(&bad_api_bytes);
    let bad_api_path = write_archive_with_digest(
        dir.path(),
        "bad-api",
        &bad_api_bytes,
        &bad_api_digest,
    );
    let api_err = packaged_root::read_archive(&bad_api_path)
        .expect_err("incompatible API version must be rejected");
    assert!(
        api_err.contains("unsupported client API version 99"),
        "unexpected api error: {api_err}"
    );

    let mut api_fault_state = seeded_state(PHONE.0);
    api_fault_state.start_phone_client_root(&bad_api_bytes, &bad_api_digest);
    let mut api_fault_runner = RuneScreenRunner::new(api_fault_state, PHONE);
    assert_eq!(api_fault_runner.root(), Choice::Bundled);
    assert_eq!(api_fault_runner.state().selected_root(), Choice::Bundled);
    assert_eq!(api_fault_runner.state().root_archive_digest(), None);
    assert!(!api_fault_runner.state().phone_client_root_ready());
    assert!(has_key(&api_fault_runner, RECOVERY_BANNER_KEY));
    assert!(has_text(&api_fault_runner, RECOVERY_BANNER_TEXT));
    assert!(
        api_fault_runner
            .state_mut()
            .take_workspace_events()
            .is_empty(),
        "incompatible API recovery must not emit workspace/network events"
    );
    assert!(
        api_fault_runner
            .state_mut()
            .take_desktop_actions()
            .is_empty(),
        "incompatible API recovery must not emit desktop actions"
    );

    // 2. Fault: corrupt bundle bytes (digest mismatch) and invalid header.
    let (valid_bytes, valid_digest) = pack_default_client_bundle();
    let mut corrupt_bytes = valid_bytes.clone();
    let last = corrupt_bytes.len() - 1;
    corrupt_bytes[last] ^= 0xff;
    let corrupt_path = write_archive_with_digest(
        dir.path(),
        "corrupt-bundle",
        &corrupt_bytes,
        &valid_digest,
    );
    let corrupt_err = packaged_root::read_archive(&corrupt_path)
        .expect_err("corrupt bundle must fail digest verification");
    assert!(
        corrupt_err.contains("digest does not match"),
        "unexpected corrupt bundle error: {corrupt_err}"
    );

    let mut corrupt_state = seeded_state(PHONE.0);
    corrupt_state.start_phone_client_root(&corrupt_bytes, &valid_digest);
    let mut corrupt_runner = RuneScreenRunner::new(corrupt_state, PHONE);
    assert_eq!(corrupt_runner.root(), Choice::Bundled);
    assert_eq!(corrupt_runner.state().root_archive_digest(), None);
    assert!(has_key(&corrupt_runner, RECOVERY_BANNER_KEY));
    assert!(
        corrupt_runner
            .state_mut()
            .take_workspace_events()
            .is_empty()
    );
    assert!(corrupt_runner.state_mut().take_desktop_actions().is_empty());

    let bad_header = b"not-a-valid-heiko-bundle";
    let bad_header_digest = bundle_digest(bad_header);
    let mut bad_header_state = seeded_state(PHONE.0);
    bad_header_state.start_phone_client_root(bad_header, &bad_header_digest);
    let bad_header_runner = RuneScreenRunner::new(bad_header_state, PHONE);
    assert_eq!(bad_header_runner.root(), Choice::Bundled);
    assert!(has_key(&bad_header_runner, RECOVERY_BANNER_KEY));

    // 3. Fault: verified archive whose startup script fails during load.
    let crash_metadata = serde_json::to_vec(&Metadata {
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        version: "0.1.0".into(),
        api: ApiVersion::V1,
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    })
    .expect("serialize crash metadata");
    let crash_bytes = pack_bundle_raw(
        &crash_metadata,
        b"{}",
        &[("src/client.luau", b"error('simulated startup failure')")],
    );
    let crash_digest = bundle_digest(&crash_bytes);
    let verified_crash = Verified::verify(&crash_bytes, &crash_digest)
        .expect("crash bundle archive itself is well-formed");

    // Desktop path: install_default_luau_root fails cleanly; recover_client_release(true)
    // exposes trusted native recovery without workspace/network side effects.
    let mut desktop_crash = seeded_state(DESKTOP.0);
    assert!(
        desktop_crash
            .install_default_luau_root(&verified_crash)
            .is_err(),
        "broken startup script must fail installation"
    );
    desktop_crash.recover_client_release(true);
    let mut desktop_crash_runner =
        RuneScreenRunner::new(desktop_crash, DESKTOP);
    assert_eq!(desktop_crash_runner.root(), Choice::Bundled);
    assert_eq!(desktop_crash_runner.state().root_archive_digest(), None);
    assert!(has_key(&desktop_crash_runner, RECOVERY_BANNER_KEY));
    assert!(
        desktop_crash_runner
            .state_mut()
            .take_workspace_events()
            .is_empty()
    );
    assert!(
        desktop_crash_runner
            .state_mut()
            .take_desktop_actions()
            .is_empty()
    );

    // Phone path: start_phone_client_root automatically activates native recovery,
    // and installing a valid bundle later clears recovery cleanly.
    let mut phone_crash = seeded_state(PHONE.0);
    phone_crash.start_phone_client_root(&crash_bytes, &crash_digest);
    let mut phone_crash_runner = RuneScreenRunner::new(phone_crash, PHONE);
    assert_eq!(phone_crash_runner.root(), Choice::Bundled);
    assert!(has_key(&phone_crash_runner, RECOVERY_BANNER_KEY));
    assert!(
        phone_crash_runner
            .state_mut()
            .take_workspace_events()
            .is_empty()
    );

    phone_crash_runner
        .state_mut()
        .start_phone_client_root(&valid_bytes, &valid_digest);
    phone_crash_runner.invalidate();
    phone_crash_runner.settle();
    assert_eq!(
        phone_crash_runner.root(),
        Choice::Installed(default_root_id())
    );
    assert!(!has_key(&phone_crash_runner, RECOVERY_BANNER_KEY));
}
