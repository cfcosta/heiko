//! Shared Luau package metadata, test result shapes, and the
//! `heiko.luau-packages` service boundary (ADR 0051, ADR 0069).
//!
//! Host halves that compile, evaluate, or test Luau packages (such as
//! `heiko-agents-host`) talk to the Luau runtime through [`LuauPackages`]
//! instead of depending directly on `heiko-luau-plugins-host`.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::registry::HostFuture;

/// The file that says what a package is (ADR 0051).
pub const MANIFEST: &str = "heiko.toml";

/// What a package's entry is by default, the module it is required as, and
/// the field of `heiko.test` its tests find it in: how a plugin is told from
/// an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Root {
    pub entry: &'static str,
    pub module: &'static str,
    pub subject: &'static str,
}

/// A plugin's package: its entry is required as `plugin`.
pub const PLUGIN: Root = Root {
    entry: "src/plugin.luau",
    module: "plugin",
    subject: "_plugin",
};

impl Default for Root {
    fn default() -> Self {
        PLUGIN
    }
}

/// A package's `heiko.toml` (ADR 0051), checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Manifest {
    /// The folder's name, which is the plugin's or the agent's.
    pub name: String,
    /// For the person: a digest names a version, not this.
    pub version: String,
    pub description: String,
    /// The entry's path in the folder; empty for the [`Root`]'s default.
    pub entry: String,
    /// Optional semantic accent token for the plugin's name and notes
    /// (ADR 0068).
    pub accent: Option<heiko_ui_data::theme::Accent>,
}

/// `heiko.toml` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenManifest {
    name: String,
    version: String,
    description: String,
    entry: Option<String>,
    accent: Option<String>,
}

impl Manifest {
    /// The package entry, with the selected role's default filled in.
    pub fn entry_for(&self, root: Root) -> &str {
        if self.entry.is_empty() {
            root.entry
        } else {
            &self.entry
        }
    }

    /// Reads `heiko.toml`'s text. A field it does not know, a missing one and
    /// a bad value are each an error, which says which.
    pub fn parse(text: &str) -> Result<Self, String> {
        let written: WrittenManifest = toml::from_str(text)
            .map_err(|error| format!("{MANIFEST}: {}", error.message()))?;
        let bad = |why: String| format!("{MANIFEST}: {why}");
        if written.name.is_empty()
            || written.name.contains(['/', '\\'])
            || written.name.starts_with('.')
        {
            return Err(bad(format!(
                "{:?} is not a folder's name",
                written.name
            )));
        }
        let numbers: Vec<&str> = written.version.split('.').collect();
        if numbers.len() != 3
            || numbers.iter().any(|number| {
                number.is_empty()
                    || !number.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err(bad(format!(
                "`version` is {:?}, not three numbers: MAJOR.MINOR.PATCH",
                written.version
            )));
        }
        if written.description.trim().is_empty()
            || written.description.contains('\n')
        {
            return Err(bad("`description` is one line, not empty".to_owned()));
        }
        let entry = written.entry.unwrap_or_default();
        if !entry.is_empty() {
            let stem = entry
                .strip_prefix("src/")
                .and_then(|rest| rest.strip_suffix(".luau"));
            if !stem.is_some_and(|stem| {
                !stem.is_empty()
                    && stem != "heiko"
                    && !stem.contains(['/', '\\'])
                    && !stem.contains("..")
            }) {
                return Err(bad(format!(
                    "`entry` is {entry:?}, not `src/<name>.luau`"
                )));
            }
        }
        let accent = match written.accent {
            None => None,
            Some(ref raw) => {
                let Some(accent) = heiko_ui_data::theme::Accent::named(raw)
                else {
                    let valid: Vec<&str> = heiko_ui_data::theme::Accent::ALL
                        .iter()
                        .map(|a| a.name())
                        .collect();
                    return Err(bad(format!(
                        "`accent` is {raw:?}, not one of {}",
                        valid.join(", ")
                    )));
                };
                Some(accent)
            }
        };
        Ok(Self {
            name: written.name,
            version: written.version,
            description: written.description,
            entry,
            accent,
        })
    }

    /// A `heiko.toml` saying `name` and `description`, at version 0.1.0 with
    /// the default entry: what a test or a new package starts from.
    pub fn text(name: &str, description: &str) -> String {
        format!(
            "name = {}\nversion = \"0.1.0\"\ndescription = {}\n",
            toml::Value::from(name),
            toml::Value::from(description),
        )
    }

    /// Serializes this manifest back to `heiko.toml` text.
    pub fn to_toml(&self) -> String {
        let mut out = format!(
            "name = {}\nversion = {}\ndescription = {}\n",
            toml::Value::from(self.name.as_str()),
            toml::Value::from(self.version.as_str()),
            toml::Value::from(self.description.as_str()),
        );
        if !self.entry.is_empty() {
            out.push_str(&format!(
                "entry = {}\n",
                toml::Value::from(self.entry.as_str())
            ));
        }
        if let Some(accent) = self.accent {
            out.push_str(&format!(
                "accent = {}\n",
                toml::Value::from(accent.name())
            ));
        }
        out
    }
}

/// `text` as a Luau long string, at a level `text` cannot close, nor
/// its last `]` with the closing bracket.
pub fn long_string(text: &str) -> String {
    let closed = format!("{text}]");
    let mut level = 0;
    while closed.contains(&format!("]{}]", "=".repeat(level))) {
        level += 1;
    }
    let equals = "=".repeat(level);
    format!("[{equals}[{text}]{equals}]")
}

/// One case of a plugin's tests, as it came out.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TestResult {
    /// Its file under `tests/`, without `.luau`.
    pub file: String,
    pub name: String,
    pub passed: bool,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub kind: TestKind,
    /// How long it ran, when that is known.
    #[serde(default)]
    pub millis: Option<u64>,
    /// The cases a property or machine ran before it failed, or all it
    /// ran when it held.
    #[serde(default)]
    pub cases: Option<u64>,
    /// The cases hegel tried after the first failure, shrinking it.
    #[serde(default)]
    pub shrinks: Option<u64>,
}

/// What a test is: `t.case`, `t.property`, `t.machine`, `t.loop`, a
/// fixture held to its file, or a test file that failed outside its
/// cases.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    #[default]
    Case,
    Property,
    Machine,
    Loop,
    Screen,
    Fixture,
    File,
}

/// A compiled Luau package whose modules can be evaluated or tested without
/// any host capabilities.
pub trait CompiledPackage: Send + Sync {
    /// Its entry's path in the folder.
    fn entry(&self) -> &str;

    /// Its checked `heiko.toml`.
    fn manifest(&self) -> &Manifest;

    /// Evaluates `script` against the package's modules, reaching nothing.
    fn evaluate<'a>(
        &'a self,
        name: &'a str,
        script: String,
        limit: Duration,
        cancel: CancellationToken,
    ) -> HostFuture<'a, Result<Value, String>>;

    /// Runs the package's tests under `tests/`, reaching nothing.
    fn run_tests<'a>(
        &'a self,
        name: &'a str,
        cancel: CancellationToken,
    ) -> HostFuture<'a, Vec<TestResult>>;
}

/// Service (`heiko.luau-packages`) that compiles Luau packages from files.
pub trait LuauPackages: Send + Sync {
    /// Parses `paths` under `root` and compiles its Luau modules.
    fn compile<'a>(
        &'a self,
        paths: &'a [(String, Vec<u8>)],
        root: Root,
    ) -> HostFuture<'a, Result<Arc<dyn CompiledPackage>, String>>;
}
