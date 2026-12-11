//! What keeps each crate's integration tests in one binary
//! (docs/reference/testing.md, "One binary per crate"): with `autotests`
//! off, a file `tests/main.rs` does not name — or a `tests/main.rs` not
//! registered as a `[[test]]` target in `Cargo.toml` — is never built,
//! so it never fails either.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde::Deserialize;

#[derive(Deserialize)]
struct Manifest {
    package: PackageSection,
    #[serde(default, rename = "test")]
    tests: Vec<TestTarget>,
}

#[derive(Deserialize)]
struct PackageSection {
    #[serde(default)]
    name: Option<String>,
    #[serde(default = "default_true")]
    autotests: bool,
}

#[derive(Deserialize)]
struct TestTarget {
    name: String,
    #[serde(default)]
    path: Option<String>,
}

fn default_true() -> bool {
    true
}

fn normalize_rel_path(path: &str) -> String {
    path.trim_start_matches("./").replace('\\', "/")
}

fn resolved_test_path(target: &TestTarget) -> String {
    match &target.path {
        Some(path) => normalize_rel_path(path),
        None => format!("tests/{}.rs", target.name),
    }
}

/// Audits a single crate directory for integration test target registration
/// and `tests/main.rs` consolidation. Returns human-readable violations.
fn check_crate_dir(crate_dir: &Path) -> Vec<String> {
    let manifest_path = crate_dir.join("Cargo.toml");
    let text = match std::fs::read_to_string(&manifest_path) {
        Ok(text) => text,
        Err(error) => {
            return vec![format!(
                "{}: could not read Cargo.toml: {error}",
                crate_dir.display()
            )];
        }
    };
    let manifest: Manifest = match toml::from_str(&text) {
        Ok(manifest) => manifest,
        Err(error) => {
            return vec![format!(
                "{}: invalid Cargo.toml: {error}",
                crate_dir.display()
            )];
        }
    };
    let name = manifest.package.name.clone().unwrap_or_else(|| {
        crate_dir
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    });

    let mut wrong = Vec::new();
    let mut main_registered = false;
    let mut apart = BTreeSet::new();

    for target in &manifest.tests {
        let rel = resolved_test_path(target);
        if !crate_dir.join(&rel).is_file() {
            wrong.push(format!(
                "{name}: [[test]] '{}' points to missing file {rel}",
                target.name
            ));
        }
        if rel == "tests/main.rs" {
            main_registered = true;
        } else if let Some(file) = rel.strip_prefix("tests/")
            && !file.contains('/')
        {
            apart.insert(file.to_owned());
        }
    }

    let tests_dir = crate_dir.join("tests");
    let Ok(entries) = std::fs::read_dir(&tests_dir) else {
        return wrong;
    };

    let mut files: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|file| file.ends_with(".rs"))
        .filter(|file| file != "main.rs" && !apart.contains(file))
        .collect();
    files.sort();

    let main = std::fs::read_to_string(tests_dir.join("main.rs")).ok();
    match main {
        Some(main) => {
            if manifest.package.autotests {
                wrong.push(format!("{name}: tests/main.rs, but autotests on"));
            }
            if !main_registered {
                wrong.push(format!(
                    "{name}: tests/main.rs is not registered as a [[test]] target"
                ));
            }
            for file in &files {
                let module = format!("mod {};", file.trim_end_matches(".rs"));
                if !main.lines().any(|line| line.trim() == module) {
                    wrong.push(format!(
                        "{name}: tests/main.rs leaves out {file}"
                    ));
                }
            }
        }
        None => {
            if files.len() >= 2 {
                wrong.push(format!(
                    "{name}: {} test files, no tests/main.rs",
                    files.len()
                ));
            } else if files.len() == 1 && !manifest.package.autotests {
                wrong.push(format!(
                    "{name}: autotests = false, but tests/{} is not registered as a [[test]] target",
                    files[0]
                ));
            }
        }
    }

    wrong
}

/// Every crate with more than one test file builds them as one binary,
/// `tests/main.rs`, which is registered with Cargo as a `[[test]]` target
/// and names each of them. A `[[test]]` of its own (a `harness = false`
/// one) stays apart.
#[test]
fn every_test_file_is_in_its_crates_one_binary() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut manifests = Vec::new();
    super::package::walk(
        &crates,
        &|path| {
            path.file_name().is_some_and(|name| name == "Cargo.toml")
                && !path.components().any(|part| part.as_os_str() == "target")
        },
        &mut manifests,
    );
    assert!(manifests.len() > 30, "{manifests:?}");
    let mut wrong = Vec::new();
    for manifest in manifests {
        let crate_dir = manifest.parent().unwrap();
        wrong.extend(check_crate_dir(crate_dir));
    }
    assert_eq!(wrong, Vec::<String>::new());
}

/// Cross-check against Cargo's own resolved metadata: every workspace
/// package that has `tests/main.rs` on disk has a Cargo `test` target
/// pointing to that exact file, and expected suites exist.
#[test]
fn cargo_metadata_registers_every_tests_main_rs() {
    let workspace_root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root");
    let output = std::process::Command::new(
        std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()),
    )
    .args(["metadata", "--no-deps", "--format-version", "1"])
    .current_dir(&workspace_root)
    .output()
    .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let meta: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("parse cargo metadata");
    let packages = meta["packages"].as_array().expect("packages array");
    assert!(packages.len() > 30, "expected workspace packages");

    let mut wrong = Vec::new();
    let mut saw_built_in = false;
    let mut saw_packages_harness = false;

    for pkg in packages {
        let pkg_name = pkg["name"].as_str().unwrap_or("<unknown>");
        let manifest_path =
            PathBuf::from(pkg["manifest_path"].as_str().unwrap());
        let crate_dir = manifest_path.parent().unwrap();
        let targets = pkg["targets"].as_array().expect("targets array");

        let test_src_paths: BTreeSet<PathBuf> = targets
            .iter()
            .filter(|t| {
                t["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|k| k == "test"))
            })
            .filter_map(|t| t["src_path"].as_str().map(PathBuf::from))
            .collect();

        if pkg_name == "heiko-built-in-tests" {
            for t in targets {
                let is_test = t["kind"]
                    .as_array()
                    .is_some_and(|kinds| kinds.iter().any(|k| k == "test"));
                if is_test {
                    match t["name"].as_str() {
                        Some("built_in") => saw_built_in = true,
                        Some("packages") => saw_packages_harness = true,
                        _ => {}
                    }
                }
            }
        }

        let main_rs = crate_dir.join("tests/main.rs");
        if main_rs.is_file() {
            let canonical_main = main_rs.canonicalize().unwrap_or(main_rs);
            let matched = test_src_paths.iter().any(|p| {
                p.canonicalize().unwrap_or_else(|_| p.clone()) == canonical_main
            });
            if !matched {
                wrong.push(format!(
                    "{pkg_name}: tests/main.rs exists on disk but is not a Cargo test target"
                ));
            }
        }
    }

    assert!(saw_built_in, "expected built_in test target in metadata");
    assert!(
        saw_packages_harness,
        "expected packages standalone test target in metadata"
    );
    assert_eq!(wrong, Vec::<String>::new());
}

#[test]
fn guard_catches_missing_manifest_target_for_tests_main() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tests")).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\nautotests = false\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("tests/main.rs"), "mod alpha;\n").unwrap();
    std::fs::write(
        dir.path().join("tests/alpha.rs"),
        "#[test] fn boom() { panic!(); }\n",
    )
    .unwrap();

    let wrong = check_crate_dir(dir.path());
    assert!(
        wrong
            .iter()
            .any(|msg| msg.contains("not registered as a [[test]] target")),
        "expected missing target violation, got: {wrong:?}"
    );
}

#[test]
fn guard_catches_unregistered_module_and_single_unregistered_file() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tests")).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\nautotests = false\n\n[[test]]\nname = \"suite\"\npath = \"tests/main.rs\"\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("tests/main.rs"), "mod alpha;\n").unwrap();
    std::fs::write(dir.path().join("tests/alpha.rs"), "").unwrap();
    std::fs::write(dir.path().join("tests/orphan.rs"), "").unwrap();

    let wrong = check_crate_dir(dir.path());
    assert!(
        wrong.iter().any(|msg| msg.contains("leaves out orphan.rs")),
        "expected unregistered module violation, got: {wrong:?}"
    );

    // Single file with autotests = false and no [[test]] target must also fail.
    let single = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(single.path().join("tests")).unwrap();
    std::fs::write(
        single.path().join("Cargo.toml"),
        "[package]\nname = \"solo\"\nversion = \"0.1.0\"\nedition = \"2024\"\nautotests = false\n",
    )
    .unwrap();
    std::fs::write(single.path().join("tests/only.rs"), "").unwrap();

    let wrong_single = check_crate_dir(single.path());
    assert!(
        wrong_single
            .iter()
            .any(|msg| msg.contains("tests/only.rs is not registered")),
        "expected unregistered single file violation, got: {wrong_single:?}"
    );
}

#[test]
fn guard_accepts_valid_consolidated_and_standalone_targets() {
    // Consolidated tests/main.rs + separate deliberate harness target.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("tests")).unwrap();
    std::fs::write(
        dir.path().join("Cargo.toml"),
        concat!(
            "[package]\nname = \"consolidated\"\nversion = \"0.1.0\"\nedition = \"2024\"\nautotests = false\n\n",
            "[[test]]\nname = \"suite\"\npath = \"tests/main.rs\"\n\n",
            "[[test]]\nname = \"custom_harness\"\npath = \"tests/custom_harness.rs\"\nharness = false\n",
        ),
    )
    .unwrap();
    std::fs::write(dir.path().join("tests/main.rs"), "mod alpha;\nmod beta;\n")
        .unwrap();
    std::fs::write(dir.path().join("tests/alpha.rs"), "").unwrap();
    std::fs::write(dir.path().join("tests/beta.rs"), "").unwrap();
    std::fs::write(dir.path().join("tests/custom_harness.rs"), "").unwrap();

    assert_eq!(check_crate_dir(dir.path()), Vec::<String>::new());

    // Standalone-only explicit harness with no tests/main.rs.
    let standalone = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(standalone.path().join("tests")).unwrap();
    std::fs::write(
        standalone.path().join("Cargo.toml"),
        concat!(
            "[package]\nname = \"standalone\"\nversion = \"0.1.0\"\nedition = \"2024\"\nautotests = false\n\n",
            "[[test]]\nname = \"runner\"\nharness = false\n",
        ),
    )
    .unwrap();
    std::fs::write(standalone.path().join("tests/runner.rs"), "").unwrap();

    assert_eq!(check_crate_dir(standalone.path()), Vec::<String>::new());
}
