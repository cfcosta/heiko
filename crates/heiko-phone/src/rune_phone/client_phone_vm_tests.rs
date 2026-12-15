use std::{
    collections::BTreeMap,
    process::Command,
    sync::atomic::{AtomicUsize, Ordering},
};

use heiko_ui_client::{
    ApiVersion,
    PackageId,
    bundle::{HEADER, Metadata, bundle_digest},
};
use heiko_ui_rune::RuneScreenRunner;
use heiko_ui_state::plugins::registry;

use super::*;

const ROOT: &str = r#"
local h = require("heiko")
local title = require("title")
return h.ui.root({ id = "window", render = function(window, _nav, _, children)
    local pair = window.state and window.state.pair_flow
    if pair then
        if pair.step == "address" then
            return h.ui.stack({
                h.ui.text("Enter computer address"),
                children["native/pairing-controls"],
            })
        end
        return h.ui.stack({
            h.ui.text("Pair with your computer"),
            h.ui.button("Enter address", { kind = "pair_flow_address" }, "address"),
        })
    end
    return { piece = "text", text = title }
end })
"#;
const MARKER: &str = "Local phone layout";

pub(super) fn archive(api: u32, helper: &str) -> (Vec<u8>, String) {
    archive_with_entry(api, ROOT, helper)
}

pub(super) fn archive_with_entry(
    api: u32,
    entry: &str,
    helper: &str,
) -> (Vec<u8>, String) {
    fn field(output: &mut Vec<u8>, value: &[u8]) {
        output.extend_from_slice(&(value.len() as u64).to_be_bytes());
        output.extend_from_slice(value);
    }
    let mut output = HEADER.to_vec();
    let mut metadata = serde_json::to_value(Metadata {
        package: PackageId::new("heiko-default-root"),
        version: "0.1.0".into(),
        api: ApiVersion::V1,
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    })
    .unwrap();
    metadata["api"] = api.into();
    field(&mut output, &serde_json::to_vec(&metadata).unwrap());
    field(&mut output, b"{}");
    field(&mut output, &2u64.to_be_bytes());
    for (path, source) in
        [("src/client.luau", entry), ("src/title.luau", helper)]
    {
        let hash = bundle_digest(source.as_bytes());
        let hash: Vec<_> = (0..hash.len())
            .step_by(2)
            .map(|offset| {
                u8::from_str_radix(&hash[offset..offset + 2], 16).unwrap()
            })
            .collect();
        field(&mut output, path.as_bytes());
        field(&mut output, &hash);
        field(&mut output, source.as_bytes());
    }
    let digest = bundle_digest(&output);
    (output, digest)
}

pub(super) fn visible(runner: &RuneScreenRunner, query: &str) -> bool {
    runner.elements().iter().any(|node| {
        !node.exiting
            && (node
                .text
                .as_deref()
                .is_some_and(|value| value.contains(query))
                || node.key.as_deref() == Some(query))
    })
}

#[test]
fn client_phone_vm_boots_and_recovers_offline_in_a_registry_free_process() {
    const CHILD: &str = "HEIKO_CLIENT_PHONE_VM_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "rune_phone::client_phone_vm_tests::client_phone_vm_boots_and_recovers_offline_in_a_registry_free_process", "--nocapture"])
            .env(CHILD, "1")
            .output().unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stderr)
        );
        assert!(String::from_utf8_lossy(&child.stdout).contains("1 passed"));
        return;
    }

    assert_eq!(registry().plugins().count(), 0);
    let directory = tempfile::tempdir().unwrap();
    let scans = Arc::new(AtomicUsize::new(0));
    let platform = || {
        let scans = scans.clone();
        Platform {
            dir: directory.path().to_owned(),
            name: "offline phone".into(),
            scan: Arc::new(move || {
                scans.fetch_add(1, Ordering::SeqCst);
                Ok(None)
            }),
        }
    };
    assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 0);
    let (bytes, digest) = archive(1, &format!("return {MARKER:?}"));
    for _restart in 0..2 {
        let mut phone = PhoneRuneState::connect_with_client_bundle(
            platform(),
            &bytes,
            &digest,
        )
        .unwrap();
        assert!(phone.is_connected());
        assert!(phone.paired_computer().is_none());
        assert_eq!(phone.connection_status(), "Not paired");
        with_phone_runner(&mut phone.shell, |runner| {
            assert!(visible(runner, MARKER));
            assert!(visible(runner, "luau-window-root"));
            assert!(runner.overflow_boxes().is_empty());
            runner.click("phone-client-pair").unwrap();
            assert!(!visible(runner, MARKER));
            assert!(visible(runner, "Pair with your computer"));
            assert!(runner.overflow_boxes().is_empty());
            let address_key = runner
                .elements()
                .iter()
                .find(|node| {
                    !node.exiting
                        && node.role == "button"
                        && node.label.as_deref() == Some("Enter address")
                })
                .and_then(|node| node.key.clone())
                .expect("Enter address button");
            runner.click(&address_key).unwrap();
            assert!(visible(runner, "Enter computer address"));
            runner.click("phone-client-back").unwrap();
            assert!(visible(runner, "Pair with your computer"));
            runner.click("phone-client-back").unwrap();
            assert!(visible(runner, MARKER));
            assert!(!visible(runner, "phone-client-recover"));
            assert!(visible(runner, "phone-client-pair"));
            assert!(runner.state().peek_workspace_events().iter().all(
                |event| {
                    !matches!(
                        event,
                        WorkspaceEvent::Pair(
                            PairRequest::Scan
                                | PairRequest::Typed { .. }
                                | PairRequest::Trust(_)
                                | PairRequest::Retry
                        )
                    )
                }
            ));
        });
        phone.poll();
        assert_eq!(phone.connection_status(), "Not paired");
        assert!(phone.take_pending_ups().is_empty());
        phone.stop();
        assert!(!directory.path().join("remote.cbor").exists());
    }
    assert_eq!(scans.load(Ordering::SeqCst), 0);

    let (future, future_digest) = archive(2, "return 'unsupported'");
    let (throws, throws_digest) = archive(1, "error('throwing helper')");
    let mut corrupt = bytes.clone();
    corrupt.push(0);
    for (bad, expected) in [
        (&corrupt, &digest),
        (&future, &future_digest),
        (&throws, &throws_digest),
    ] {
        let mut phone =
            PhoneRuneState::new_with_client_bundle("phone", &bytes, &digest);
        phone.shell.start_phone_client_root(bad, expected);
        let runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        assert!(!visible(&runner, "luau-window-root"));
        assert!(!visible(&runner, MARKER));
        assert!(visible(&runner, "recovery-shell"));
        assert!(visible(&runner, "packaged-root-recovery"));
        assert!(visible(&runner, "The Luau interface could not start."));
        assert!(visible(&runner, "recovery-error-reason"));
        assert!(visible(&runner, "recovery-retry-client"));
    }
    assert_eq!(scans.load(Ordering::SeqCst), 0);
}

#[test]
fn client_phone_vm_boots_packaged_default_bundle() {
    let src_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../client/default/src");
    let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(&src_dir)
        .expect("read client/default/src")
        .filter_map(|entry| {
            let path = entry.ok()?.path();
            if path.extension().and_then(|e| e.to_str()) != Some("luau") {
                return None;
            }
            let name = path.file_name()?.to_str()?.to_owned();
            let bytes = std::fs::read(&path).ok()?;
            Some((format!("src/{name}"), bytes))
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));

    fn field(output: &mut Vec<u8>, value: &[u8]) {
        output.extend_from_slice(&(value.len() as u64).to_be_bytes());
        output.extend_from_slice(value);
    }
    let mut output = HEADER.to_vec();
    let metadata = serde_json::to_vec(&Metadata {
        package: PackageId::new("heiko-default-root"),
        version: "0.1.0".into(),
        api: ApiVersion::V1,
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    })
    .unwrap();
    field(&mut output, &metadata);
    field(&mut output, b"{}");
    field(&mut output, &(files.len() as u64).to_be_bytes());
    for (path, source) in &files {
        let hash = bundle_digest(source);
        let hash: Vec<_> = (0..hash.len())
            .step_by(2)
            .map(|offset| {
                u8::from_str_radix(&hash[offset..offset + 2], 16).unwrap()
            })
            .collect();
        field(&mut output, path.as_bytes());
        field(&mut output, &hash);
        field(&mut output, source);
    }
    let digest = bundle_digest(&output);
    let verified = heiko_ui_client::bundle::Verified::verify(&output, &digest)
        .expect("packed default bundle verifies");
    let mut phone = PhoneRuneState::new("phone");
    phone
        .shell
        .install_default_luau_root(&verified)
        .expect("packaged default bundle installs on phone shell");
}

#[test]
fn client_phone_vm_boots_embedded_default_without_bundle() {
    let phone = PhoneRuneState::new_with_embedded_client("phone");
    assert!(phone.shell.phone_client_root_ready());
    assert!(!phone.shell.packaged_root_recovery());
    assert_eq!(phone.shell.phone_client_recovery_reason(), None);
    let runner = RuneScreenRunner::new(phone.shell, PHONE_VIEWPORT);
    assert!(visible(&runner, "luau-window-root"));
}
