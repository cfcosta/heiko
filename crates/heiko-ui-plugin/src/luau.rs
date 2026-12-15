//! Shared Luau package metadata, test result shapes, and the
//! `heiko.luau-packages` service boundary (ADR 0051, ADR 0069).
//!
//! Host halves that compile, evaluate, or test Luau packages (such as
//! `heiko-agents-host`) talk to the Luau runtime through [`LuauPackages`]
//! instead of depending directly on `heiko-luau-plugins-host`.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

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
    #[serde(default)]
    pub imports: BTreeMap<String, heiko_ui_client::imports::ServiceImport>,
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
        if let Some(client) = &written.client {
            for (alias, import) in &client.imports {
                if !heiko_ui_client::imports::valid_alias(alias) {
                    return Err(bad(format!(
                        "client.imports: invalid or reserved alias {alias:?}"
                    )));
                }
                if !import.valid_service_name() {
                    return Err(bad(format!(
                        "client.imports.{alias}.service must be a qualified service name"
                    )));
                }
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
            if !client.imports.is_empty() {
                out.push_str("\n[client.imports]\n");
                for (alias, import) in &client.imports {
                    let import = toml::Value::try_from(import)
                        .expect("service import is TOML data");
                    out.push_str(&format!("{alias} = {import}\n"));
                }
            }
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

#[cfg(test)]
mod client_manifest_tests {
    use super::*;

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

#[cfg(test)]
mod client_import_manifest_tests {
    use super::*;

    fn parse(imports: &str) -> Result<Manifest, String> {
        Manifest::parse(&format!(
            "{}[client]\napi = 1\n[client.imports]\n{imports}",
            Manifest::text("layout", "Fixture")
        ))
    }

    #[test]
    fn client_import_manifest_preserves_two_aliases_and_defaults_to_read_only()
    {
        let manifest = parse(r#"
Tasks = { service = "checklist.tasks", version = 1, queries = ["list"], commands = ["finish"] }
read = { service = "checklist.tasks", version = 1, queries = ["list"], optional = true }
"#).unwrap();
        let imports = &manifest.client.as_ref().unwrap().imports;
        assert_eq!(
            imports["Tasks"].commands.iter().collect::<Vec<_>>(),
            ["finish"]
        );
        assert!(!imports["Tasks"].optional);
        assert!(
            imports["read"].optional && imports["read"].commands.is_empty()
        );
        let serialized = manifest.to_toml();
        assert_eq!(Manifest::parse(&serialized).unwrap(), manifest);
        let legacy = Manifest::parse(
            &(Manifest::text("legacy", "Fixture")
                + "entry = \"src/custom.luau\"\n"),
        )
        .unwrap();
        assert_eq!(Manifest::parse(&legacy.to_toml()).unwrap(), legacy);
    }

    #[test]
    fn client_import_manifest_rejects_invalid_requests() {
        for import in [
            r#"heiko = { service = "checklist.tasks", version = 1 }"#,
            r#"bad-alias = { service = "checklist.tasks", version = 1 }"#,
            r#"tasks = { service = "unqualified", version = 1 }"#,
            r#"tasks = { service = "checklist.tasks", version = 1, extra = true }"#,
            r#"tasks = { service = "checklist.tasks", version = 1, queries = ["list", "list"] }"#,
            r#"tasks = { service = "checklist.tasks" }"#,
            r#"tasks = { service = "checklist.tasks", version = 0 }"#,
            r#"tasks = { service = "checklist.tasks", version = 1, commands = ["*"] }"#,
        ] {
            assert!(parse(import).is_err(), "{import}");
        }
    }

    #[hegel::test(test_cases = 48)]
    fn client_import_manifest_canonicalizes_operation_permutations(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;
        let extra = tc.draw(gs::from_regex("op_[a-z]{1,10}"));
        let quote = |ops: &[&str]| {
            ops.iter()
                .map(|s| format!("{s:?}"))
                .collect::<Vec<_>>()
                .join(",")
        };
        let parse_ops = |ops: &[&str]| {
            parse(&format!(r#"tasks = {{ service = "checklist.tasks", version = 1, queries = [{}] }}"#, quote(ops))).unwrap()
        };
        let inputs = ["list", "find", extra.as_str()];
        let actual = parse_ops(&inputs[..]);
        for offset in 1..inputs.len() {
            let mut rotated = inputs;
            rotated.rotate_left(offset);
            let other = parse_ops(&rotated[..]);
            assert_eq!(actual.to_toml(), other.to_toml());
        }
    }
}
