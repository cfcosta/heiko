//! Shared Luau package metadata, test result shapes, and the
//! `heiko.luau-packages` service boundary (ADR 0051, ADR 0069).
//!
//! Host halves that compile, evaluate, or test Luau packages (such as
//! `heiko-agents-host`) talk to the Luau runtime through [`LuauPackages`]
//! instead of depending directly on `heiko-luau-plugins-host`.

pub mod catalog;

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::registry::HostFuture;

/// The stem passed to Luau's `require`. Sibling modules can have names
/// such as `follow-ups`. A module name can never select a path.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct ModuleName<'a>(&'a str);

impl<'a> ModuleName<'a> {
    pub fn parse(raw: &'a str) -> Result<Self, String> {
        let mut bytes = raw.bytes();
        if raw.len() <= 64
            && bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
            && bytes
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        {
            Ok(Self(raw))
        } else {
            Err(format!(
                "Invalid Luau module name {raw:?}. Use 1 to 64 letters, digits, underscores or hyphens and start with a letter or underscore."
            ))
        }
    }

    pub fn as_str(self) -> &'a str {
        self.0
    }
}

/// Only the host's local key editor can invoke this service.
pub trait KeyWriter: Send + Sync {
    fn save(
        &self,
        key: crate::credentials::PluginKey,
        value: crate::credentials::KeyValue,
    ) -> HostFuture<'_, anyhow::Result<()>>;
}

/// Reads the views of packages that have an owner hook.
pub trait OwnerViews: Send + Sync {
    fn load(
        &self,
        owner: crate::OwnerId,
    ) -> HostFuture<'_, Arc<catalog::OwnerValues>>;
}

/// What the plugins page asks the host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "snake_case", deny_unknown_fields)]
pub enum Act {
    /// Enables or disables `plugin` (built-in or user plugin, ADR 0066).
    SetEnabled { plugin: String, enabled: bool },
    /// Changes the host's preference among already approved title policies.
    SetTitlePolicy {
        choice: crate::title::TitlePolicyChoice,
    },
    /// Copies the shipped built-in `plugin` into the plugins repository so the
    /// person can customize and override it (ADR 0066).
    ForkBuiltIn { plugin: String },
    /// Removes a forked override of built-in `plugin` from the plugins
    /// repository, restoring the shipped built-in (ADR 0066).
    RevertBuiltIn { plugin: String },
    /// A page runs outside a session. The required scope selects exactly
    /// one data store and never grants authority to act as its owner.
    PageAction {
        plugin: String,
        scope: crate::Scope,
        action: String,
        args: Value,
    },
    /// The person's answer to what the call `call` of `run` asked them
    /// to allow (`heiko.allow`): from whichever device answers first.
    Answer(Approval),
    /// Resolve the session, settings and state on the host. Standalone
    /// commands have no session and retain no model.
    Action {
        plugin: String,
        action: String,
        args: Value,
        run: Option<heiko_agent::tool::RunId>,
    },
}

/// A reply belongs to the exact call that rendered the two choices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub run: heiko_agent::tool::RunId,
    pub call: String,
    pub allowed: bool,
}

/// The file that says what a package is (ADR 0051).
pub const MANIFEST: &str = "heiko.toml";

/// What a package's entry is by default, the module it is required as, and
/// the field of `heiko.test` its tests find it in: how a plugin is told from
/// an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Root {
    pub entry: &'static str,
    pub libs: &'static str,
    pub module: &'static str,
    pub subject: &'static str,
}

/// A plugin's package: its entry is required as `plugin`.
pub const PLUGIN: Root = Root {
    entry: "src/plugin.luau",
    libs: "src/",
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
    pub contract: Option<String>,
    pub client: Option<ClientManifest>,
    /// Optional semantic accent token for the plugin's name and notes
    /// (ADR 0068).
    pub accent: Option<heiko_ui_data::theme::Accent>,
}

/// Opt-in to a local presentation entry, independent of the host entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientManifest {
    pub api: heiko_ui_client::ApiVersion,
    #[serde(default = "default_client_entry")]
    pub entry: String,
}

fn default_client_entry() -> String {
    "src/client.luau".to_owned()
}

fn source_stem(path: &str) -> Option<&str> {
    path.strip_prefix("src/")?
        .strip_suffix(".luau")
        .filter(|stem| {
            !stem.is_empty()
                && *stem != "heiko"
                && !stem.contains(['/', '\\', '\0'])
                && !stem.contains("..")
        })
}

/// `heiko.toml` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WrittenManifest {
    name: String,
    version: String,
    description: String,
    entry: Option<String>,
    contract: Option<String>,
    client: Option<ClientManifest>,
    accent: Option<String>,
}

impl Manifest {
    /// A package's name is exactly one visible directory component.
    /// All durable services use the same component as the manifest.
    pub fn folder(name: &str) -> Result<&std::path::Path, String> {
        if name.is_empty()
            || name.starts_with('.')
            || name.contains(['/', '\\', '\0', ':'])
        {
            return Err(format!("{name:?} is not a folder's name"));
        }
        Ok(std::path::Path::new(name))
    }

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
        Self::folder(&written.name).map_err(bad)?;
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
        if !entry.is_empty() && source_stem(&entry).is_none() {
            return Err(bad(format!(
                "`entry` is {entry:?}, not `src/<name>.luau`"
            )));
        }
        let host_path = if entry.is_empty() {
            PLUGIN.entry
        } else {
            &entry
        };
        let client_path =
            written.client.as_ref().map(|client| client.entry.as_str());
        let contract_path = written.contract.as_deref();
        for (field, path) in
            [("client.entry", client_path), ("contract", contract_path)]
        {
            if let Some(path) = path {
                if source_stem(path).is_none_or(|stem| {
                    matches!(stem, "heiko-client" | "heiko_client")
                }) {
                    return Err(bad(format!(
                        "`{field}` is {path:?}, not an available `src/<name>.luau`"
                    )));
                }
                if path == host_path {
                    return Err(bad(format!(
                        "`{field}` uses the host entry `{path}`"
                    )));
                }
            }
        }
        if contract_path.is_some() && contract_path == client_path {
            return Err(bad(
                "`client.entry` uses the `contract` source".to_owned()
            ));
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
            contract: written.contract,
            client: written.client,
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
        if let Some(contract) = &self.contract {
            out.push_str(&format!(
                "contract = {}\n",
                toml::Value::from(contract.as_str())
            ));
        }
        if let Some(client) = &self.client {
            out.push_str(&format!(
                "\n[client]\napi = {}\nentry = {}\n",
                u32::from(client.api),
                toml::Value::from(client.entry.as_str())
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<heiko_ui_client::diagnostic::Failure>,
}

/// What a test is: `t.case`, `t.property`, `t.machine`, `t.loop`, a
/// fixture held to its file, or a test file that failed outside its
/// cases.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[cbor(index_only)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    #[default]
    #[n(0)]
    Case,
    #[n(1)]
    Property,
    #[n(2)]
    Machine,
    #[n(3)]
    Loop,
    #[n(4)]
    Screen,
    #[n(5)]
    Fixture,
    #[n(6)]
    File,
}

/// A compiled Luau package whose modules can be evaluated or tested without
/// any host capabilities.
pub trait CompiledPackage: Send + Sync {
    /// Its entry's path in the folder.
    fn entry(&self) -> &str;

    /// Runs trusted host glue against the package in a fresh, isolated VM.
    /// User values arrive as the `input` global, never as source text.
    fn evaluate<'a>(
        &'a self,
        name: &'a str,
        script: &'static str,
        input: Value,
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
    /// Workspace code reaches the VM without a plugin manifest or hooks.
    fn compile(
        &self,
        unit: crate::agents::authored::Unit,
    ) -> HostFuture<'_, Result<Arc<dyn CompiledPackage>, String>>;
}

#[cfg(test)]
mod client_manifest_tests {
    use super::*;

    #[test]
    fn a_package_name_is_one_visible_folder() {
        for name in
            ["", ".", "..", ".app", "/tmp", "x/y", "x\\y", "x\0y", "C:x"]
        {
            assert!(Manifest::folder(name).is_err(), "{name:?}");
            assert!(
                Manifest::parse(&Manifest::text(name, "package")).is_err(),
                "{name:?}"
            );
        }
        for name in ["journal", "my notes", "heiko.schedule", "日記"] {
            let parsed =
                Manifest::parse(&Manifest::text(name, "package")).unwrap();
            assert_eq!(
                Manifest::folder(&parsed.name).unwrap(),
                std::path::Path::new(name)
            );
        }
    }

    #[test]
    fn client_manifest_round_trips_supported_roles() {
        for (suffix, client, contract, host) in [
            ("", None, None, ""),
            (
                "entry = \"src/custom.luau\"\n",
                None,
                None,
                "src/custom.luau",
            ),
            (
                "contract = \"src/contract.luau\"\n",
                None,
                Some("src/contract.luau"),
                "",
            ),
            ("\n[client]\napi = 1\n", Some("src/client.luau"), None, ""),
            (
                "entry = \"src/host.luau\"\ncontract = \"src/contract.luau\"\n[client]\napi = 1\nentry = \"src/front.luau\"\n",
                Some("src/front.luau"),
                Some("src/contract.luau"),
                "src/host.luau",
            ),
        ] {
            let manifest = Manifest::parse(
                &(Manifest::text("demo", "Test package") + suffix),
            )
            .unwrap();
            assert_eq!(manifest.entry, host);
            assert_eq!(manifest.contract.as_deref(), contract);
            assert_eq!(
                manifest.client.as_ref().map(|client| client.entry.as_str()),
                client
            );
            assert_eq!(Manifest::parse(&manifest.to_toml()).unwrap(), manifest);
        }
    }

    #[test]
    fn client_manifest_rejects_versions_fields_and_role_collisions() {
        for (suffix, field) in [
            ("[client]\n", "api"),
            ("[client]\napi = 2\n", "unsupported client API version"),
            ("[client]\napi = 1\nextra = true\n", "extra"),
            (
                "entry = \"src/custom.luau\"\n[client]\napi = 1\nentry = \"src/custom.luau\"\n",
                "client.entry",
            ),
            (
                "contract = \"src/client.luau\"\n[client]\napi = 1\n",
                "client.entry",
            ),
            ("contract = \"src/plugin.luau\"\n", "contract"),
        ] {
            let error = Manifest::parse(
                &(Manifest::text("demo", "Test package") + suffix),
            )
            .unwrap_err();
            assert!(error.contains(field), "{error}");
        }
    }

    #[hegel::test(test_cases = 64)]
    fn client_manifest_reports_the_invalid_source_field(tc: hegel::TestCase) {
        use hegel::generators as gs;
        let name = tc.draw(gs::from_regex("[A-Za-z0-9_]{1,20}"));
        let path = tc.draw(gs::sampled_from(vec![
            format!("src/../{name}.luau"),
            format!("src/nested/{name}.luau"),
            format!("../{name}.luau"),
            format!("src/{name}.lua"),
            "src/heiko.luau".to_owned(),
            "src/heiko_client.luau".to_owned(),
        ]));
        for (declaration, field) in [
            ("contract = ".to_owned(), "contract"),
            ("[client]\napi = 1\nentry = ".to_owned(), "client.entry"),
        ] {
            let manifest = format!(
                "{}{declaration}{}",
                Manifest::text("demo", "Test package"),
                toml::Value::from(path.as_str())
            );
            let error = Manifest::parse(&manifest).unwrap_err();
            assert!(error.contains(field), "{error}");
        }
    }
}
