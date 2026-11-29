//! The Luau plugins heiko comes with (ADR 0051): read from the folder
//! `heiko_luau_plugins::packages::find` gives, in the order its `built-in.toml`
//! lists them. The compactions rewrite in that order, the first rewrite
//! winning: fast pruning, then the tree, then the summary.
//!
//! They provide what a run cannot go without, so a listed plugin missing, a
//! package not listed and a plugin that does not load are each an error
//! heiko does not start agents past.

use std::{collections::BTreeSet, path::Path};

use serde::Deserialize;
use heiko_luau_plugins::packages;
use tokio::sync::OnceCell;

use crate::runtime::{Files, Loaded, MANIFEST, PLUGIN, load};

/// The file in the folder that lists them, in order.
pub const LIST: &str = "built-in.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    plugins: Vec<String>,
    /// Packages whose files are parts of the `heiko` module, such as
    /// heiko-std: tested as packages are, never loaded as plugins.
    #[serde(default)]
    libraries: Vec<String>,
}

/// The file's lists, read.
fn list(dir: &Path) -> Result<List, String> {
    let path = dir.join(LIST);
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    toml::from_str(&text)
        .map_err(|error| format!("{}: {}", path.display(), error.message()))
}

/// The libraries `dir` lists: packages built into `heiko`, which are
/// tested with the plugins and loaded with none. It blocks.
pub fn libraries(dir: &Path) -> Result<Vec<String>, String> {
    Ok(list(dir)?.libraries)
}

/// The plugins `dir` lists, in order, checked against what it holds: it
/// holds each and each library, and no package it does not list, the
/// skills' examples aside. It blocks.
pub fn listed(dir: &Path) -> Result<Vec<String>, String> {
    let path = dir.join(LIST);
    let List { plugins, libraries } = list(dir)?;
    let names: BTreeSet<&str> = plugins
        .iter()
        .chain(&libraries)
        .map(String::as_str)
        .collect();
    if names.len() != plugins.len() + libraries.len() {
        return Err(format!("{}: it lists a plugin twice", path.display()));
    }
    for name in plugins.iter().chain(&libraries) {
        if !dir.join(name).join(MANIFEST).is_file() {
            return Err(format!(
                "{} lists {name}, which {} does not hold",
                path.display(),
                dir.display()
            ));
        }
    }
    let entries = std::fs::read_dir(dir)
        .map_err(|error| format!("{}: {error}", dir.display()))?;
    for entry in entries.flatten() {
        let folder = entry.file_name();
        let name = folder.to_string_lossy();
        if entry.path().is_dir()
            && !name.starts_with('.')
            && name != packages::EXAMPLES
            && !names.contains(name.as_ref())
        {
            return Err(format!(
                "{} holds {name}, which {} does not list",
                dir.display(),
                path.display()
            ));
        }
    }
    Ok(plugins)
}

/// Each plugin `dir` lists, as files, in order. It blocks.
pub fn read(dir: &Path) -> Result<Vec<Files>, String> {
    // What every plugin's `heiko` is made of, read here, where reading
    // may block.
    crate::runtime::std_parts()?;
    listed(dir)?
        .iter()
        .map(|name| {
            Files::read(&dir.join(name), PLUGIN)
                .map_err(|error| format!("the built-in {name}: {error}"))
        })
        .collect()
}

/// Loads what [`read`] read, in order.
pub async fn load_all(packages: Vec<Files>) -> Result<Vec<Loaded>, String> {
    let mut loaded = Vec::with_capacity(packages.len());
    for files in packages {
        let name = files.manifest.name.clone();
        loaded.push(load(&name, files).await.map_err(|error| {
            format!("the built-in {name} does not load: {error}")
        })?);
    }
    Ok(loaded)
}

/// What [`load_all`] gave of the folder [`packages::find`] names, once for
/// the process: a host takes these, and they are plain data.
pub async fn loaded() -> Result<Vec<Loaded>, String> {
    static LOADED: OnceCell<Result<Vec<Loaded>, String>> =
        OnceCell::const_new();
    LOADED
        .get_or_init(|| async {
            let packages =
                tokio::task::spawn_blocking(|| read(&packages::find()?))
                    .await
                    .map_err(|error| error.to_string())??;
            load_all(packages).await
        })
        .await
        .clone()
}

/// The built-in `name`'s files, as [`read`] has them: for what loads one
/// plugin apart, as a test. It blocks.
pub fn files(name: &str) -> Result<Files, String> {
    Files::read(&packages::find()?.join(name), PLUGIN)
}

/// Every file in the shipped built-in folder `name` as `(relative_path, bytes)`
/// for copying into the person's plugins repository (ADR 0066). It blocks.
pub fn package_paths(name: &str) -> Result<Vec<(String, Vec<u8>)>, String> {
    let root = packages::find()?.join(name);
    if !root.is_dir() {
        return Err(format!("built-in package `{name}` not found on disk"));
    }
    fn walk(
        dir: &Path,
        prefix: &str,
        out: &mut Vec<(String, Vec<u8>)>,
    ) -> Result<(), String> {
        let entries = std::fs::read_dir(dir)
            .map_err(|error| format!("{}: {error}", dir.display()))?;
        for entry in entries {
            let entry = entry
                .map_err(|error| format!("{}: {error}", dir.display()))?;
            let file_name = entry.file_name();
            let Some(name) = file_name.to_str() else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            let path = entry.path();
            let meta = std::fs::symlink_metadata(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?;
            if meta.is_dir() {
                walk(&path, &rel, out)?;
            } else if meta.is_file() {
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                out.push((rel, bytes));
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(&root, "", &mut out)?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Loads them before the host starts, so a failure stops agents with its
/// reason rather than leaving a host without compaction. It blocks: called
/// from `main`.
#[allow(
    clippy::disallowed_methods,
    reason = "called from main, before anything else runs (ADR 0028)"
)]
pub fn load_at_start() -> anyhow::Result<()> {
    runtime()
        .map_err(anyhow::Error::msg)?
        .block_on(loaded())
        .map(|_| ())
        .map_err(anyhow::Error::msg)
}

pub fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| error.to_string())
}
