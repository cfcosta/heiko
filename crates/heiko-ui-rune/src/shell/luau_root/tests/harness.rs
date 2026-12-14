//! Shared test harness for `luau_root::tests::*` suites.
//!
//! Centralizes the duplicated Luau root loaders, runner constructors, live
//! control lookup helpers, element interaction utilities, and ownership /
//! canary assertions used across the `luau_root/tests/` modules.

#![allow(dead_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    binding::{Handle, LocalControl},
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    plan::NodeKey,
};
use heiko_ui_client_luau::root::Root;
use heiko_ui_tree_rune::client::control_id;
use rune::{ElementInfo, Key, KeyEvent, Mods};

use super::{ActiveRoot, Input, Live, Roots, RuneScreenRunner, RuneShellState};

pub(super) const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
pub(super) const DESKTOP_VIEWPORT: (f32, f32) = (1280.0, 860.0);
pub(super) const PHONE_VIEWPORT: (f32, f32) = (390.0, 844.0);

const BODY_FALLBACK_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#;

fn default_root_src_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../client/default/src")
}

/// Reads one `.luau` module by stem (e.g. `"workspace-rail"`) from `client/default/src/`.
pub(super) fn read_default_module(name: &str) -> String {
    let path = default_root_src_dir().join(format!("{name}.luau"));
    std::fs::read_to_string(&path).unwrap_or_else(|err| {
        panic!(
            "read default Luau module {name:?} at {}: {err}",
            path.display()
        )
    })
}

/// Loads every `.luau` module in `client/default/src/` keyed by file stem.
pub(super) fn default_root_modules() -> BTreeMap<String, String> {
    let src_dir = default_root_src_dir();
    let mut modules = BTreeMap::new();
    for entry in std::fs::read_dir(&src_dir)
        .unwrap_or_else(|err| panic!("read {}: {err}", src_dir.display()))
    {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("luau") {
            let name = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .expect("module stem")
                .to_owned();
            let source = std::fs::read_to_string(&path)
                .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
            modules.insert(name, source);
        }
    }
    modules
}

/// Installs the full `client/default/src/` bundle locally under `"heiko-default-root"`.
pub(super) fn install_default_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new(DEFAULT_ROOT_PACKAGE),
            default_root_modules(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

/// Installs a focused Luau root under `"heiko-default-root"` using `entry_source`
/// as `"client"` plus the named `.luau` modules from `client/default/src/`.
pub(super) fn install_default_root_with(
    state: &mut RuneShellState,
    entry_source: &str,
    modules: &[&str],
) {
    install_package_root_with(
        state,
        DEFAULT_ROOT_PACKAGE,
        entry_source,
        modules,
    );
}

/// Installs a focused Luau root under `package` using `entry_source` as `"client"`
/// plus the named `.luau` modules from `client/default/src/`.
pub(super) fn install_package_root_with(
    state: &mut RuneShellState,
    package: &str,
    entry_source: &str,
    modules: &[&str],
) {
    let mut program_modules = default_root_modules();
    program_modules.insert("client".into(), entry_source.into());
    for name in modules {
        program_modules.insert((*name).into(), read_default_module(name));
    }
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new(package),
            program_modules,
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

/// Registers the full `client/default/src/` bundle in `roots` and returns its contribution id.
pub(super) fn register_default_root(roots: &mut Roots) -> ClientContribution {
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(DEFAULT_ROOT_PACKAGE),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(id.clone(), 1, default_root_modules(), "client".into())
        .expect("register heiko-default-root");
    id
}

/// Registers a minimal root that returns `ui.stack({ body })` for legacy-fallback rejection tests.
pub(super) fn register_body_fallback_root(
    roots: &mut Roots,
    package: &str,
) -> ClientContribution {
    let id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(package),
        contribution: ContributionId::new("window"),
    };
    roots
        .register_luau(
            id.clone(),
            1,
            BTreeMap::from([("client".into(), BODY_FALLBACK_ROOT.into())]),
            "client".into(),
        )
        .expect("register body-fallback root");
    id
}

/// Builds a verified single-file Luau child bundle for `mount_client_child_package`.
pub(super) fn verified_bundle(package: &str, source: &str) -> Verified {
    let metadata = Metadata {
        package: PackageId::new(package),
        api: ApiVersion::V1,
        version: "0.1.0".into(),
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let digest = bundle_digest(source.as_bytes());
    let digest = (0..digest.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut bytes = HEADER.to_vec();
    for field in [
        serde_json::to_vec(&metadata).unwrap().as_slice(),
        b"{}",
        &1u64.to_be_bytes(),
        metadata.entry.as_bytes(),
        &digest,
        source.as_bytes(),
    ] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
}

/// Creates a desktop `RuneScreenRunner` at [`DESKTOP_VIEWPORT`].
pub(super) fn desktop_runner(state: RuneShellState) -> RuneScreenRunner {
    RuneScreenRunner::new(state, DESKTOP_VIEWPORT)
}

/// Creates a phone `RuneScreenRunner` at [`PHONE_VIEWPORT`].
pub(super) fn phone_runner(state: RuneShellState) -> RuneScreenRunner {
    RuneScreenRunner::new(state, PHONE_VIEWPORT)
}

/// Returns the installed [`Live`] Luau root handle, panicking if none is mounted.
pub(super) fn live_root(runner: &RuneScreenRunner) -> Arc<Mutex<Live>> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        panic!("expected installed Luau window root");
    };
    Arc::clone(live)
}

/// Resolves a Luau control key to its rendered Rune element key (`client-...`).
pub(super) fn client_control_id(
    runner: &RuneScreenRunner,
    key: &str,
) -> Option<String> {
    let ActiveRoot::Installed {
        client: Some(live), ..
    } = &runner.state().window_root
    else {
        return None;
    };
    let live = live.lock().unwrap();
    let rendered = live.rendered.as_ref()?;
    let direct = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    if live.registry.handle(rendered.mount, &direct).is_some()
        && let Some(control_key) =
            live.registry.control_key(rendered.mount, &direct)
    {
        return Some(control_id(&control_key));
    }
    let local = rendered
        .frame
        .bindings
        .values()
        .find(|local| local.key.0 == key)?;
    let control_key = live.registry.control_key(rendered.mount, local)?;
    Some(control_id(&control_key))
}

/// Returns the registered [`Handle`] for a Luau control key, panicking if absent.
pub(super) fn control_handle(live: &Mutex<Live>, key: &str) -> Handle {
    let live = live.lock().unwrap();
    let current = live.rendered.as_ref().expect("rendered Luau frame");
    let direct = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    if let Some(handle) = live.registry.handle(current.mount, &direct) {
        return handle;
    }
    current
        .frame
        .bindings
        .values()
        .find(|local| local.key.0 == key)
        .and_then(|local| live.registry.handle(current.mount, local))
        .unwrap_or_else(|| panic!("missing Luau control {key:?}"))
}

/// Reports whether a Luau control key is registered in the current rendered frame.
pub(super) fn has_control(live: &Mutex<Live>, key: &str) -> bool {
    let live = live.lock().unwrap();
    let Some(current) = live.rendered.as_ref() else {
        return false;
    };
    let direct = LocalControl {
        entity: None,
        key: NodeKey(key.to_owned()),
    };
    if live.registry.handle(current.mount, &direct).is_some() {
        return true;
    }
    current.frame.bindings.values().any(|local| {
        local.key.0 == key
            && live.registry.handle(current.mount, local).is_some()
    })
}

/// Reports whether any non-exiting element has exact text or label `needle`.
pub(super) fn has_text(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref() == Some(needle)
                || el.label.as_deref() == Some(needle))
    })
}

/// Reports whether any non-exiting element's text or label contains `needle`.
pub(super) fn has_text_substr(runner: &RuneScreenRunner, needle: &str) -> bool {
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.text.as_deref().is_some_and(|text| text.contains(needle))
                || el
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(needle)))
    })
}

/// Reports whether any non-exiting element matches raw `key` or its resolved client control id.
pub(super) fn has_key(runner: &RuneScreenRunner, key: &str) -> bool {
    let client_key = client_control_id(runner, key);
    runner.elements().into_iter().any(|el| {
        !el.exiting
            && (el.key.as_deref() == Some(key)
                || (client_key.is_some() && el.key == client_key))
    })
}

/// Finds the first non-exiting button element with exact `label`.
pub(super) fn button_by_label(
    runner: &RuneScreenRunner,
    label: &str,
) -> Option<ElementInfo> {
    runner.elements().into_iter().find(|el| {
        !el.exiting && el.role == "button" && el.label.as_deref() == Some(label)
    })
}

/// Clicks the non-exiting button with exact `label`.
pub(super) fn click_label(runner: &mut RuneScreenRunner, label: &str) {
    let el = button_by_label(runner, label)
        .unwrap_or_else(|| panic!("missing button {label:?}"));
    let key = el.key.expect("button key");
    runner.click(&key).unwrap();
}

/// Clicks a Luau control by its logical key (falling back to a raw Rune key).
pub(super) fn click_control(runner: &mut RuneScreenRunner, key: &str) {
    let target =
        client_control_id(runner, key).unwrap_or_else(|| key.to_owned());
    runner.click(&target).unwrap();
}

/// Sends `text` as character `Key::Text` events without modifiers.
pub(super) fn type_text(runner: &mut RuneScreenRunner, text: &str) {
    for ch in text.chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
}

/// Clicks `key`, types `text`, and settles the runner.
pub(super) fn type_into(runner: &mut RuneScreenRunner, key: &str, text: &str) {
    let target =
        client_control_id(runner, key).unwrap_or_else(|| key.to_owned());
    runner.click(&target).unwrap();
    type_text(runner, text);
    runner.settle();
}

/// Asserts that `luau-window-root` is mounted and `legacy-root-body` is absent.
pub(super) fn assert_luau_owned(runner: &RuneScreenRunner) {
    let keys: BTreeSet<String> = runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.key)
        .collect();
    assert!(
        keys.contains("luau-window-root"),
        "expected luau-window-root to be mounted"
    );
    assert!(
        !keys.contains("legacy-root-body"),
        "unexpected fallback to legacy-root-body"
    );
}

/// Asserts that `package` owns the active `"window"` root and no legacy body is mounted.
pub(super) fn assert_luau_owner(runner: &RuneScreenRunner, package: &str) {
    assert!(
        matches!(
            &runner.state().window_root,
            ActiveRoot::Installed { id, .. }
                if id.package.as_str() == package
                    && id.contribution.as_str() == "window"
        ),
        "expected active Luau window owner {package:?}"
    );
    assert_luau_owned(runner);
}

/// Asserts that no non-exiting element has key `"legacy-root-body"`.
pub(super) fn assert_no_legacy_body(runner: &RuneScreenRunner) {
    assert!(
        runner.elements().iter().all(|el| {
            el.exiting || el.key.as_deref() != Some("legacy-root-body")
        }),
        "unexpected fallback to legacy-root-body"
    );
}

/// Asserts that `canary` does not appear in Luau props, accessibility JSON, or rendered elements.
pub(super) fn assert_canary_absent(runner: &RuneScreenRunner, canary: &str) {
    let (input, _) = Input::capture(
        runner.state(),
        runner.viewport(),
        None,
        &PackageId::new(DEFAULT_ROOT_PACKAGE),
        None,
    );
    let props = input.props().to_string();
    assert!(!props.contains(canary), "canary leaked into Luau props");
    let a11y = runner.accessibility_json().to_string();
    assert!(
        !a11y.contains(canary),
        "canary leaked into accessibility tree"
    );
    assert!(
        !format!("{:?}", runner.elements()).contains(canary),
        "canary leaked into rendered elements"
    );
}
