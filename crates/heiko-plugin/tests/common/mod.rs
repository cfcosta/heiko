#![allow(dead_code)]

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

use heiko_luau_plugins_host::{
    client_contract,
    client_fixture::PIN_FILE,
    client_pins::SchemaPins,
    runtime::Manifest,
};
use heiko_ui_client::{
    PackageId,
    resolve::{PublishedService, Resolutions, resolve},
};

pub const HEIKO_PLUGIN: &str = env!("CARGO_BIN_EXE_heiko-plugin");

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("canonical workspace root")
}

pub fn plugins_dir() -> PathBuf {
    workspace_root().join("plugins")
}

pub fn tests_ui_dir() -> PathBuf {
    workspace_root().join("tests/ui")
}

pub fn output_text(output: &Output) -> String {
    format!(
        "status={:?}\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    )
}

pub fn combined_output(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

pub fn run_heiko_plugin(
    args: &[&str],
    cwd: &Path,
    bundle: Option<&Path>,
) -> Output {
    let mut cmd = Command::new(HEIKO_PLUGIN);
    cmd.args(args)
        .env("HEIKO_PLUGINS_DIR", plugins_dir())
        .current_dir(cwd);
    if let Some(bundle) = bundle {
        cmd.env("HEIKO_CLIENT_BUNDLE", bundle);
    }
    cmd.output().expect("run heiko-plugin")
}

pub fn pack_client_bundle(source: &Path, target: &Path) -> PathBuf {
    let output = run_heiko_plugin(
        &[
            "pack-client",
            source.to_str().expect("utf8 source"),
            "--out",
            target.to_str().expect("utf8 target"),
        ],
        &workspace_root(),
        None,
    );
    assert!(output.status.success(), "{}", output_text(&output));
    target.to_path_buf()
}

pub fn pack_default_bundle(dir: &Path) -> PathBuf {
    pack_client_bundle(
        &workspace_root().join("client/default"),
        &dir.join("default-root.bundle"),
    )
}

pub fn write_pinned_tasks_package(
    dir: &Path,
    description: &str,
    contract_source: &str,
    page_source: &str,
) -> Result<(), String> {
    fs::create_dir_all(dir.join("src")).map_err(|e| e.to_string())?;
    let manifest = format!(
        r#"name = "checklist"
version = "0.1.0"
description = {description:?}

[client]
api = 1

[client.imports.tasks]
service = "fixture-tasks.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#
    );
    let imports = Manifest::parse(&manifest)?
        .client
        .ok_or("manifest missing [client]")?
        .imports;
    let contract = client_contract::parse(PIN_FILE, contract_source)
        .map_err(|e| e.to_string())?;
    let inventory = [PublishedService {
        provider: PackageId::new("fixture-tasks"),
        name: "fixture-tasks.tasks".to_owned(),
        schema: contract.schema.0["tasks"].clone(),
    }];
    let resolved = resolve(
        &PackageId::new("checklist"),
        &[],
        &inventory,
        &BTreeMap::new(),
        imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|e| format!("{}: {:?}", e.alias, e.failure))?;
    let pins = SchemaPins::from_resolutions(&resolved);
    pins.check(&imports)?;
    let lock_json =
        serde_json::to_string_pretty(&pins).map_err(|e| e.to_string())?;
    fs::write(dir.join("heiko.toml"), manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join(PIN_FILE), lock_json).map_err(|e| e.to_string())?;
    fs::write(dir.join("src/client.luau"), page_source)
        .map_err(|e| e.to_string())?;
    Ok(())
}
