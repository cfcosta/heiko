//! Runs the generated package through the installed command line's entry points.

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const CHECKLIST: &str = "finish one checklist record";

pub(super) fn command(sandbox: &Path, args: &[&str]) -> Output {
    run(sandbox, &sandbox.join("sdk"), args)
}

pub(super) fn run(sandbox: &Path, plugins: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_heiko-plugin"))
        .args(args)
        .current_dir(sandbox)
        .env("HEIKO_PLUGINS_DIR", plugins)
        .env("XDG_DATA_HOME", sandbox.join("data"))
        .env("XDG_CONFIG_HOME", sandbox.join("config"))
        .env("XDG_STATE_HOME", sandbox.join("state"))
        .env("XDG_CACHE_HOME", sandbox.join("cache"))
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .output()
        .unwrap()
}

pub(super) fn report(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn success(sandbox: &Path, args: &[&str]) -> Output {
    let result = command(sandbox, args);
    assert!(result.status.success(), "{}", report(&result));
    result
}

#[test]
fn client_ui_starter_runs_offline_without_installing() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path();
    let built_ins = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    let sdk = root.join("sdk");
    fs::create_dir_all(sdk.join("heiko-std/src")).unwrap();
    for entry in fs::read_dir(built_ins.join("heiko-std/src")).unwrap() {
        let entry = entry.unwrap();
        fs::copy(
            entry.path(),
            sdk.join("heiko-std/src").join(entry.file_name()),
        )
        .unwrap();
    }
    fs::write(
        sdk.join("built-in.toml"),
        "plugins = []\nlibraries = [\"heiko-std\"]\n",
    )
    .unwrap();
    let registry = root.join("data/heiko/plugins");
    fs::create_dir_all(&registry).unwrap();
    fs::write(registry.join("keep"), "installed registry sentinel").unwrap();

    let new = success(
        root,
        &["new", "garden", "--ui", "--in", "packages", "--verbose"],
    );
    assert!(report(&new).contains(CHECKLIST), "{}", report(&new));
    let package = root.join("packages/garden");
    let path = package.to_str().unwrap();
    assert!(package.join("heiko.client.lock.json").is_file());
    assert!(!package.join("src/plugin.luau").exists());
    assert!(!package.join(".git").exists());

    let checked = success(root, &["check", path, "--json"]);
    let json: serde_json::Value =
        serde_json::from_slice(&checked.stdout).unwrap();
    assert_eq!(json[0]["name"], "garden");
    assert_eq!(json[0]["declaration"]["tools"], serde_json::json!([]));
    assert_eq!(json[0]["reaches"], serde_json::json!([]));
    success(root, &["types", path]);
    assert!(package.join(".heiko/heiko-client.luau").is_file());

    let args = ["test", path, "--filter", CHECKLIST, "--jobs", "1", "--json"];
    let result = success(root, &args);
    let tested: serde_json::Value =
        serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(tested[0]["name"], "garden");
    assert_eq!(tested[0]["tests"].as_array().unwrap().len(), 1);
    assert_eq!(tested[0]["tests"][0]["name"], CHECKLIST);
    assert_eq!(tested[0]["tests"][0]["passed"], true);

    let client = package.join("src/client.luau");
    let original = fs::read_to_string(&client).unwrap();
    let duplicate =
        command(root, &["new", "garden", "--ui", "--in", "packages"]);
    assert_eq!(duplicate.status.code(), Some(1), "{}", report(&duplicate));
    assert!(report(&duplicate).contains("is there already"));
    assert_eq!(fs::read_to_string(&client).unwrap(), original);

    let mutated = original.replace("tasks.finish(task)", "tasks.erase(task)");
    assert_ne!(mutated, original);
    fs::write(&client, mutated).unwrap();
    let invalid = command(root, &["check", path, "--json"]);
    assert_eq!(invalid.status.code(), Some(1), "{}", report(&invalid));
    let diagnostics: serde_json::Value =
        serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(diagnostics[0]["error"], "strict client check failed");
    assert_eq!(
        diagnostics[0]["diagnostics"][0]["span"]["file"],
        "src/client.luau"
    );
    assert_eq!(diagnostics[0]["diagnostics"][0]["span"]["line"], 13);

    assert_eq!(
        fs::read_to_string(registry.join("keep")).unwrap(),
        "installed registry sentinel"
    );
    assert_eq!(fs::read_dir(&registry).unwrap().count(), 1);
    for area in ["cache", "config", "state"] {
        assert!(!root.join(area).exists(), "{area} changed");
    }

    let ordinary = run(
        root,
        &built_ins,
        &["new", "welcome", "--in", "packages", "--verbose"],
    );
    assert!(ordinary.status.success(), "{}", report(&ordinary));
    assert!(
        report(&ordinary).contains("it greets by name"),
        "{}",
        report(&ordinary)
    );
    assert!(root.join("packages/welcome/src/plugin.luau").is_file());
    assert!(!root.join("packages/welcome/src/client.luau").exists());
}
