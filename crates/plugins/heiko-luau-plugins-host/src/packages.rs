//! What `heiko-plugin` does to packages (ADR 0053): which it means, what each
//! declares and reaches once loaded, and how its tests go. The binary
//! parses and prints; `plugin_test` and heiko-built-in-tests run the same.

use std::path::{Path, PathBuf};

use heiko_luau_plugins::{Declaration, TestKind, TestResult, Uses, packages};
use serde::Serialize;
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::runtime::{Files, MANIFEST, Manifest, PLUGIN, Progress, Step, load};

/// A package and the folder it was read from.
pub struct Package {
    pub folder: PathBuf,
    pub files: Files,
}

/// The packages `folders` name, read. With none, discovers every plugin
/// package under `here` (falling back to built-in plugins when `here` holds
/// none). It blocks.
pub fn chosen(
    folders: &[PathBuf],
    here: &Path,
) -> Result<Vec<Package>, String> {
    choose(folders, here, false)
}

/// Like [`chosen`], plus all standalone Luau test suites (`tests/**/*.luau`)
/// under `here` or any given parent folder.
pub fn chosen_for_test(
    folders: &[PathBuf],
    here: &Path,
) -> Result<Vec<Package>, String> {
    choose(folders, here, true)
}

fn choose(
    folders: &[PathBuf],
    here: &Path,
    include_suites: bool,
) -> Result<Vec<Package>, String> {
    if folders.is_empty() {
        let mut found = Vec::new();
        discover_root(here, include_suites, &mut found)?;
        if !found.is_empty() {
            return Ok(found);
        }
        let dir = packages::find()?;
        // Read as starting reads them, so a package missing from the
        // list, or one it does not list, is the error it is there.
        crate::built_in::read(&dir)?;
        // The libraries built into `heiko` are tested with them.
        return crate::built_in::listed(&dir)?
            .iter()
            .chain(&crate::built_in::libraries(&dir)?)
            .map(|name| {
                let folder = dir.join(name);
                let files = read(&folder)?;
                Ok(Package { folder, files })
            })
            .collect();
    }

    let mut out = Vec::new();
    for folder in folders {
        if folder.join(MANIFEST).is_file() {
            out.push(Package {
                folder: folder.clone(),
                files: read(folder)?,
            });
            continue;
        }
        let before = out.len();
        if folder.is_dir() {
            discover_root(folder, include_suites, &mut out)?;
        }
        if out.len() == before {
            return Err(format!(
                "{} is not a plugin's folder: it has no {MANIFEST}",
                folder.display()
            ));
        }
    }
    Ok(out)
}

/// Discovers plugin packages (and, when `include_suites` is set, standalone
/// Luau test suites) rooted at `root`.
fn discover_root(
    root: &Path,
    include_suites: bool,
    out: &mut Vec<Package>,
) -> Result<(), String> {
    if root.join(MANIFEST).is_file() {
        out.push(Package {
            folder: root.to_owned(),
            files: read(root)?,
        });
        return Ok(());
    }
    let loose = if include_suites {
        Files::read_suite(root)?
    } else {
        None
    };
    let suite_root = (loose.is_some()
        || root
            .ancestors()
            .any(|dir| dir.file_name().is_some_and(|name| name == "tests")))
    .then_some(root);
    if let Some(files) = loose {
        out.push(Package {
            folder: root.to_owned(),
            files,
        });
    }
    discover_children(root, include_suites, suite_root, out)
}

fn discover_children(
    dir: &Path,
    include_suites: bool,
    suite_root: Option<&Path>,
    out: &mut Vec<Package>,
) -> Result<(), String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut subdirs: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    subdirs.sort();

    for subdir in subdirs {
        let Some(name) = subdir.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if skip_dir(name) {
            continue;
        }
        if subdir.join(MANIFEST).is_file() {
            let manifest = std::fs::read_to_string(subdir.join(MANIFEST))
                .map_err(|error| format!("{}: {error}", subdir.display()))?;
            let manifest = Manifest::parse(&manifest)
                .map_err(|error| format!("{}: {error}", subdir.display()))?;
            let entry = manifest.entry_for(PLUGIN);
            if entry != "src/agent.luau"
                && (manifest.client.is_some()
                    || manifest.contract.is_some()
                    || !manifest.entry.is_empty()
                    || subdir.join(entry).is_file())
            {
                out.push(Package {
                    folder: subdir.clone(),
                    files: read(&subdir)?,
                });
            }
            continue;
        }
        let child_root = suite_root
            .or_else(|| (name == "tests").then_some(subdir.as_path()));
        if include_suites && let Some(root) = child_root {
            let relative =
                subdir.strip_prefix(root).expect("descendant of suite root");
            let qualified = if relative.as_os_str().is_empty() {
                name.to_owned()
            } else {
                let root_name = root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("suite");
                format!(
                    "{root_name}/{}",
                    relative
                        .iter()
                        .map(|part| part.to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                )
            };
            if let Some(files) = Files::read_suite_named(&subdir, &qualified)? {
                out.push(Package {
                    folder: subdir.clone(),
                    files,
                });
            }
        }
        discover_children(&subdir, include_suites, child_root, out)?;
    }
    Ok(())
}

fn skip_dir(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "fixtures"
                | "helpers"
                | "dist"
                | "build"
                | "result"
        )
}

/// The package at `folder`, or a plain folder of `*.luau` test files (such
/// as `tests/ui/`). It blocks.
pub fn read(folder: &Path) -> Result<Files, String> {
    if !folder.join(MANIFEST).is_file() {
        if folder.is_dir()
            && let Some(suite) = Files::read_suite(folder)?
        {
            return Ok(suite);
        }
        return Err(format!(
            "{} is not a plugin's folder: it has no {MANIFEST}",
            folder.display()
        ));
    }
    Files::read(folder, PLUGIN)
        .map_err(|error| format!("{}: {error}", folder.display()))
}

/// Source roles resolved when the package was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Host,
    Layout,
    Mixed,
}

/// What a package declares and reaches, as `heiko-plugin check` says it.
#[derive(Debug, Clone, Serialize)]
pub struct Summary {
    pub role: Role,
    pub name: String,
    pub version: String,
    pub digest: String,
    /// What it reaches, in the words the Allow uses.
    pub reaches: Vec<String>,
    pub declaration: Declaration,
}

impl Summary {
    /// Its hooks, by the names a plugin gives them.
    pub fn hooks(&self) -> Vec<String> {
        let hooks =
            serde_json::to_value(self.declaration.hooks).unwrap_or_default();
        hooks
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, on)| on.as_bool() == Some(true))
            .map(|(name, _)| name.clone())
            .collect()
    }
}

/// Reports the declarations of a package. Host entries are loaded as at startup.
pub async fn summary(files: Files) -> Result<Summary, String> {
    let name = files.manifest.name.clone();
    let version = files.manifest.version.clone();
    if files.client.as_ref().is_some_and(|client| !client.has_host) {
        return Ok(Summary {
            role: Role::Layout,
            declaration: Declaration {
                name: name.clone(),
                description: files.manifest.description.clone(),
                ..Declaration::default()
            },
            name,
            version,
            digest: files.digest(),
            reaches: Vec::new(),
        });
    }
    let loaded = load(&name, files)
        .await
        .map_err(|error| format!("{name} does not load: {error}"))?;
    Ok(Summary {
        role: if loaded.files.client.is_some() {
            Role::Mixed
        } else {
            Role::Host
        },
        reaches: loaded.declaration.uses.grown_from(&Uses::default(), &name),
        name,
        version,
        digest: loaded.digest,
        declaration: loaded.declaration,
    })
}

/// What `test` does with a package's `fixtures/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fixtures {
    /// Holds what the tests make to the files there.
    Check,
    /// Writes what the tests make, and removes what none makes.
    Bless,
}

/// Loads `files`, the package at `folder`, and runs its tests; then holds
/// the fixtures they made, and its declaration, to `fixtures/`, or with
/// [`Fixtures::Bless`] writes them there, telling `progress` how it goes.
pub async fn test(
    files: Files,
    folder: &Path,
    fixtures: Fixtures,
    cancel: CancellationToken,
    progress: &Progress,
) -> Result<Vec<TestResult>, String> {
    test_with(
        files,
        folder,
        fixtures,
        cancel,
        progress,
        &crate::runtime::TestOptions::default(),
    )
    .await
}

/// [`test`], configured by `options` (`--filter`, `--seed`, `--cases`,
/// `--reproduce`, `--timeout`).
pub async fn test_with(
    files: Files,
    folder: &Path,
    fixtures: Fixtures,
    cancel: CancellationToken,
    progress: &Progress,
    options: &crate::runtime::TestOptions,
) -> Result<Vec<TestResult>, String> {
    let name = files.manifest.name.clone();
    let loaded =
        if files.client.as_ref().is_some_and(|client| !client.has_host) {
            crate::runtime::layout_test_subject(files).await
        } else {
            load(&name, files).await
        }
        .map_err(|error| format!("{name} does not load: {error}"))?;
    let mut screen_options = options.clone();
    if let Some(runner) = &options.screen_runner
        && loaded.files.client.is_some()
        && !loaded.files.tests.is_empty()
    {
        let package = crate::client_fixture::Package::read(&loaded, folder)?;
        if let Some(client) = runner.for_client(std::sync::Arc::new(package)) {
            screen_options.screen_runner = Some(client);
        }
    }
    let tested = loaded.tested_with(cancel, progress, &screen_options).await;
    let mut results = tested.results;
    let mut made: Vec<(String, Value)> = tested
        .fixtures
        .into_iter()
        .map(|made| (made.name, made.value))
        .collect();
    let dir = folder.join("fixtures");
    let held = tokio::task::spawn_blocking(move || {
        if made.is_empty() && !dir.is_dir() {
            return Vec::new();
        }
        let declared =
            serde_json::to_value(&loaded.declaration).unwrap_or_default();
        made.push((DECLARATION.to_owned(), declared));
        hold(&dir, &made, fixtures)
    })
    .await
    .map_err(|error| error.to_string())?;
    for result in held {
        if options.matches(&result.file, &result.name) {
            progress.tell(Step::Ended(&result));
            results.push(result);
        }
    }
    Ok(results)
}

/// The fixture every package with fixtures has: its declaration.
pub const DECLARATION: &str = "declaration";

/// Holds `made` to the files in `dir`, or writes them: a result for each,
/// and one for each file there that nothing made. It blocks.
fn hold(
    dir: &Path,
    made: &[(String, Value)],
    fixtures: Fixtures,
) -> Vec<TestResult> {
    let result = |name: &str, error: Option<String>| TestResult {
        file: "fixtures".to_owned(),
        name: name.to_owned(),
        passed: error.is_none(),
        error,
        kind: TestKind::Fixture,
        ..TestResult::default()
    };
    let mut results = Vec::new();
    for (name, value) in made {
        let path = dir.join(format!("{name}.json"));
        let error = match fixtures {
            Fixtures::Bless => write(&path, value).err(),
            Fixtures::Check => match std::fs::read_to_string(&path) {
                Err(_) => Some(format!(
                    "fixtures/{name}.json is missing: `heiko-plugin test --bless` writes it"
                )),
                Ok(text) => match serde_json::from_str::<Value>(&text) {
                    Err(error) => Some(format!(
                        "fixtures/{name}.json is not JSON: {error}"
                    )),
                    Ok(kept) => difference("", &kept, value).map(|differs| {
                        format!(
                            "fixtures/{name}.json differs from what the tests \
                             make, {differs}; `heiko-plugin test --bless` writes \
                             it anew"
                        )
                    }),
                },
            },
        };
        results.push(result(name, error));
    }
    for stale in unmade(dir, made) {
        let error = match fixtures {
            Fixtures::Bless => {
                std::fs::remove_file(dir.join(&stale)).err().map(|error| {
                    format!("cannot remove fixtures/{stale}: {error}")
                })
            }
            Fixtures::Check => Some(format!(
                "fixtures/{stale} is made by no `t.fixture`: \
                 `heiko-plugin test --bless` removes it"
            )),
        };
        if let Some(error) = error {
            results.push(result(&stale, Some(error)));
        }
    }
    results
}

/// The `.json` files in `dir` that are none of `made`.
fn unmade(dir: &Path, made: &[(String, Value)]) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut unmade: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|file| {
            file.strip_suffix(".json")
                .is_some_and(|name| made.iter().all(|(made, _)| made != name))
        })
        .collect();
    unmade.sort();
    unmade
}

fn write(path: &Path, value: &Value) -> Result<(), String> {
    let shown = |error: &dyn std::fmt::Display| {
        format!("cannot write {}: {error}", path.display())
    };
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|error| shown(&error))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|error| shown(&error))?
        + "\n";
    std::fs::write(path, text).map_err(|error| shown(&error))
}

/// Where `kept` and `made` first differ, under `at`, and what each holds
/// there; none when they are the same.
pub fn difference(at: &str, kept: &Value, made: &Value) -> Option<String> {
    let here = || if at.is_empty() { "/" } else { at };
    match (kept, made) {
        (Value::Object(kept), Value::Object(made)) => {
            let mut keys: Vec<&String> =
                kept.keys().chain(made.keys()).collect();
            keys.sort();
            keys.dedup();
            keys.into_iter().find_map(|key| {
                let at = format!("{at}/{key}");
                match (kept.get(key), made.get(key)) {
                    (Some(kept), Some(made)) => difference(&at, kept, made),
                    (Some(kept), None) => Some(format!(
                        "at {at}: it holds {kept}, the tests make nothing"
                    )),
                    (None, Some(made)) => Some(format!(
                        "at {at}: it holds nothing, the tests make {made}"
                    )),
                    (None, None) => None,
                }
            })
        }
        (Value::Array(kept), Value::Array(made)) => {
            let found = kept.iter().zip(made).enumerate().find_map(
                |(index, (kept, made))| {
                    difference(&format!("{at}/{index}"), kept, made)
                },
            );
            found.or_else(|| {
                (kept.len() != made.len()).then(|| {
                    format!(
                        "at {}: it holds {} items, the tests make {}",
                        here(),
                        kept.len(),
                        made.len()
                    )
                })
            })
        }
        _ if kept == made => None,
        _ => Some(format!(
            "at {}: it holds {kept}, the tests make {made}",
            here()
        )),
    }
}

/// heiko's data directory, as the app finds it (`HostConfig::data_dir`):
/// `$XDG_DATA_HOME/heiko`, or `~/.local/share/heiko`.
pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(|home| PathBuf::from(home).join(".local/share"))
        })
        .unwrap_or_else(|| PathBuf::from("."))
        .join("heiko")
}

/// What `install` did: the package, and trunk's commit that holds it.
#[derive(Debug, Clone, Serialize)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub commit: String,
    pub repository: PathBuf,
}

/// `heiko-plugin install` (ADR 0053): tests the package at `folder`, then
/// commits it to the plugins repository under `data` (made as the app
/// makes it, if it is not there), replacing a folder of the same name.
/// The plugin is then a new version like any other: active once the
/// person allows what it reaches.
pub async fn install(
    folder: &Path,
    data: &Path,
    vcs: &dyn heiko_ui_plugin::vcs::Vcs,
) -> Result<Installed, String> {
    install_with(folder, data, vcs, &crate::runtime::TestOptions::default())
        .await
}

pub async fn install_with(
    folder: &Path,
    data: &Path,
    vcs: &dyn heiko_ui_plugin::vcs::Vcs,
    options: &crate::runtime::TestOptions,
) -> Result<Installed, String> {
    let read = folder.to_owned();
    let prepared = tokio::task::spawn_blocking(move || prepare_install(&read))
        .await
        .map_err(|error| error.to_string())??;
    install_prepared(prepared, data, vcs, options).await
}

pub struct PreparedInstall {
    files: Files,
    snapshot: Vec<(String, Vec<u8>)>,
    fixture: tempfile::TempDir,
}

impl PreparedInstall {
    pub fn files(&self) -> &Files {
        &self.files
    }

    pub fn folder(&self) -> &Path {
        self.fixture.path()
    }
}

/// Captures the exact source, schema lock, tests and assets that installation uses.
pub fn prepare_install(folder: &Path) -> Result<PreparedInstall, String> {
    let snapshot = package_files(folder)?;
    let files = Files::from_paths(&snapshot, PLUGIN)
        .map_err(|error| format!("{}: {error}", folder.display()))?;
    let fixture = tempfile::tempdir().map_err(|error| error.to_string())?;
    for (path, bytes) in &snapshot {
        let target = fixture.path().join(path);
        std::fs::create_dir_all(target.parent().expect("snapshot base"))
            .and_then(|()| std::fs::write(target, bytes))
            .map_err(|error| format!("{path}: {error}"))?;
    }
    Ok(PreparedInstall {
        files,
        snapshot,
        fixture,
    })
}

pub async fn install_prepared(
    prepared: PreparedInstall,
    data: &Path,
    vcs: &dyn heiko_ui_plugin::vcs::Vcs,
    options: &crate::runtime::TestOptions,
) -> Result<Installed, String> {
    let (
        PreparedInstall {
            files,
            snapshot,
            fixture,
        },
        built_in_names,
    ) = tokio::task::spawn_blocking(move || {
        if prepared.files.client.is_some() {
            crate::client_fixture::Package::preview(
                prepared.files(),
                prepared.folder(),
            )?
            .validate_descriptors()?;
        }
        let built_in_names = packages::find()
            .ok()
            .and_then(|dir| crate::built_in::listed(&dir).ok())
            .unwrap_or_default();
        Ok::<_, String>((prepared, built_in_names))
    })
    .await
    .map_err(|error| error.to_string())??;
    let name = files.manifest.name.clone();
    let version = files.manifest.version.clone();
    if built_in_names.contains(&name) {
        return Err(format!(
            "{name} is one of heiko's own: name yours otherwise"
        ));
    }
    let client_only =
        files.client.as_ref().is_some_and(|client| !client.has_host);
    let cancel = CancellationToken::new();
    let progress = Progress::default();
    let install_options = crate::runtime::TestOptions {
        screen_runner: options.screen_runner.clone(),
        ..crate::runtime::TestOptions::default()
    };
    let results = test_with(
        files,
        fixture.path(),
        Fixtures::Check,
        cancel,
        &progress,
        &install_options,
    )
    .await?;
    let failed: Vec<String> = results
        .iter()
        .filter(|result| !result.passed)
        .map(|result| {
            format!(
                "{} › {}: {}",
                result.file,
                result.name,
                result.error.as_deref().unwrap_or("")
            )
        })
        .collect();
    if !failed.is_empty() {
        return Err(format!(
            "{name} is not installed: its tests fail\n  {}",
            failed.join("\n  ")
        ));
    }
    if client_only {
        let receipt = client_test_receipt(data, &snapshot);
        heiko_ai::files::write_private_async(&receipt, CLIENT_TEST_PASSED)
            .await
            .map_err(|error| {
                format!("could not save the client test receipt: {error}")
            })?;
    }
    let repository = data.join(heiko_luau_plugins::repository::ROOT);
    let description = format!("install {name} {version}");
    let open = vcs
        .open(
            &repository,
            heiko_ui_plugin::vcs::Open::OrInit(
                heiko_luau_plugins::repository::first_files(),
            ),
        )
        .await
        .map_err(|error| format!("{}: {error}", repository.display()))?;
    let commit = open
        .commit_folder_on_trunk(&name, &snapshot, &description)
        .await
        .map_err(|error| format!("{}: {error}", repository.display()))?;
    Ok(Installed {
        name,
        version,
        commit,
        repository,
    })
}

const CLIENT_TEST_PASSED: &[u8] = b"heiko tested client package v1
";

fn client_test_receipt(data: &Path, paths: &[(String, Vec<u8>)]) -> PathBuf {
    use sha2::{Digest, Sha256};

    let mut hash = Sha256::new();
    let mut sorted = paths.iter().collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    for (path, bytes) in sorted {
        hash.update((path.len() as u64).to_be_bytes());
        hash.update(path.as_bytes());
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
    }
    data.join("tested-client-packages").join(
        hash.finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>(),
    )
}

pub(crate) async fn passed_client_install(
    data: &Path,
    paths: &[(String, Vec<u8>)],
) -> bool {
    use tokio::io::AsyncReadExt;

    let path = client_test_receipt(data, paths);
    let Ok(file) = tokio::fs::File::open(path).await else {
        return false;
    };
    let mut marker = Vec::new();
    file.take(CLIENT_TEST_PASSED.len() as u64 + 1)
        .read_to_end(&mut marker)
        .await
        .is_ok()
        && marker == CLIENT_TEST_PASSED
}

/// A package's files, by their paths in it: `heiko.toml`, the README, and
/// everything under `src/`, `tests/` and `fixtures/`. It blocks.
fn package_files(folder: &Path) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found = Vec::new();
    for top in [
        MANIFEST,
        "README.md",
        crate::client_fixture::PIN_FILE,
        "client-assets.txt",
    ] {
        if let Ok(bytes) = std::fs::read(folder.join(top)) {
            found.push((top.to_owned(), bytes));
        }
    }
    let mut dirs: Vec<String> =
        ["src", "tests", "fixtures", "preview", "assets"]
            .map(str::to_owned)
            .to_vec();
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(folder.join(&dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned)
            else {
                continue;
            };
            let path = format!("{dir}/{name}");
            let kind = entry
                .file_type()
                .map_err(|error| format!("{path}: {error}"))?;
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file() {
                let bytes = std::fs::read(entry.path())
                    .map_err(|error| format!("{path}: {error}"))?;
                found.push((path, bytes));
            }
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chosen_for_test_discovers_packages_and_luau_suites_in_subfolders() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path();

        // A valid plugin package.
        let plug = p.join("plugins/my-plug");
        std::fs::create_dir_all(plug.join("src")).unwrap();
        std::fs::write(
            plug.join("heiko.toml"),
            "name = \"my-plug\"\nversion = \"0.1.0\"\ndescription = \"test\"\n",
        )
        .unwrap();
        std::fs::write(plug.join("src/plugin.luau"), "return {}\n").unwrap();

        // An agent package (no src/plugin.luau) should be skipped cleanly.
        let agent = p.join("plugins/examples/my-agent");
        std::fs::create_dir_all(agent.join("src")).unwrap();
        std::fs::write(
            agent.join("heiko.toml"),
            "name = \"my-agent\"\nversion = \"0.1.0\"\ndescription = \"test\"\n",
        )
        .unwrap();
        std::fs::write(agent.join("src/agent.luau"), "return {}\n").unwrap();

        // A standalone Luau test suite under tests/ui/ with a shared helper.
        let ui = p.join("tests/ui");
        std::fs::create_dir_all(ui.join("helpers")).unwrap();
        std::fs::write(
            ui.join("helpers/shared.luau"),
            "return { answer = function() return 42 end }\n",
        )
        .unwrap();
        std::fs::write(
            ui.join("smoke.luau"),
            "local t = require(\"heiko\").test\nlocal shared = require(\"shared\")\nt.case(\"uses helper\", function() t.equal(shared.answer(), 42) end)\n",
        )
        .unwrap();

        // A non-test runtime .luau under crates/ should NOT be picked up.
        let runtime_dir = p.join("crates/foo/src");
        std::fs::create_dir_all(&runtime_dir).unwrap();
        std::fs::write(runtime_dir.join("lib.luau"), "return {}\n").unwrap();

        let found = chosen_for_test(&[], p).unwrap();
        let names: Vec<&str> = found
            .iter()
            .map(|pkg| pkg.files.manifest.name.as_str())
            .collect();
        assert_eq!(names, vec!["my-plug", "ui"]);
        let ui_pkg = found
            .iter()
            .find(|pkg| pkg.files.manifest.name == "ui")
            .unwrap();
        assert!(ui_pkg.files.libs.contains_key("shared"));
        assert!(!ui_pkg.files.tests.keys().any(|k| k.contains("shared")));

        // Run the suite to confirm require("shared") resolves in the VM.
        let modules = std::sync::Arc::new(ui_pkg.files.modules().unwrap());
        let results = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(crate::runtime::run_tests(
                "ui",
                modules,
                &ui_pkg.files,
                tokio_util::sync::CancellationToken::new(),
            ));
        assert_eq!(results.len(), 1);
        assert!(results[0].passed, "{:?}", results[0].error);

        // `chosen` (used by `check`) only picks up plugin packages.
        let checked = chosen(&[], p).unwrap();
        let checked_names: Vec<&str> = checked
            .iter()
            .map(|pkg| pkg.files.manifest.name.as_str())
            .collect();
        assert_eq!(checked_names, vec!["my-plug"]);
    }
}
