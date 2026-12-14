//! Source-role resolution for local development tools and the Luau analyzer.

use std::{
    collections::BTreeMap,
    fmt,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub use heiko_luau_plugins_host::client_fixture::PIN_FILE;
use heiko_luau_plugins_host::{
    client_contract::{self, Span},
    client_fixture::Package as ClientPackage,
    client_import_graph::{self, ImportSite},
    packages,
    runtime::Files,
};
use heiko_ui_client::{
    contract::ServiceContract,
    resolve::PublicPin,
    type_names::string_literal,
};
use serde::Serialize;

use crate::client_types::{self, Modules};

pub mod lsp;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Client,
    Provider,
    Shared,
    Test,
    Contract,
}

impl Role {
    fn sdk(self) -> Option<&'static str> {
        match self {
            Self::Client => Some("heiko-client.luau"),
            Self::Provider => Some("heiko-provider.luau"),
            Self::Shared => Some("heiko-shared.luau"),
            Self::Test => Some("heiko-test.luau"),
            Self::Contract => None,
        }
    }
}

#[derive(Debug)]
pub enum Error {
    Package(String),
    Contract(client_contract::Diagnostic),
    Imports {
        file: Option<String>,
        message: String,
    },
    Pins(String),
    Io {
        path: PathBuf,
        message: String,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Package(message) | Self::Pins(message) => {
                f.write_str(message)
            }
            Self::Contract(error) => error.fmt(f),
            Self::Imports {
                file: Some(file),
                message,
            } => write!(f, "{file}: {message}"),
            Self::Imports {
                file: None,
                message,
            } => f.write_str(message),
            Self::Io { path, message } => {
                write!(f, "{}: {message}", path.display())
            }
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Serialize)]
pub struct Definition {
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub start_byte: usize,
    pub end_byte: usize,
}

impl From<Span> for Definition {
    fn from(span: Span) -> Self {
        Self {
            file: span.file,
            line: span.line,
            column: span.column,
            start_byte: span.bytes.start,
            end_byte: span.bytes.end,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Import {
    pub name: String,
    pub target: String,
    pub literal: [usize; 2],
}

#[derive(Debug, Serialize)]
pub struct Source {
    pub role: Role,
    pub sdk: Option<&'static str>,
    pub imports: Vec<Import>,
    #[serde(skip)]
    text: String,
}

#[derive(Debug, Serialize)]
pub struct Map {
    pub format: u32,
    pub package: String,
    pub root: PathBuf,
    pub sources: BTreeMap<String, Source>,
    pub definitions: BTreeMap<String, Definition>,
}

pub struct Project {
    pub map: Map,
    modules: Modules,
    pub(crate) pins: BTreeMap<String, PublicPin>,
    provider_entry: Option<String>,
}

impl Project {
    pub fn read(root: &Path) -> Result<Self, Error> {
        let files = packages::read(root).map_err(Error::Package)?;
        Self::from_files(root, &files)
    }

    pub fn from_files(root: &Path, files: &Files) -> Result<Self, Error> {
        let root = root.canonicalize().map_err(|error| io(root, error))?;
        let parsed = files.public_contract().map_err(Error::Contract)?;
        let empty = ServiceContract(BTreeMap::new());
        let contract = parsed.as_ref().map_or(&empty, |parsed| &parsed.schema);
        if files.manifest.client.is_none() {
            return Err(Error::Package(format!(
                "{} has no client SDK declaration",
                files.manifest.name
            )));
        }
        let pins =
            ClientPackage::declared_pins(files, &root).map_err(Error::Pins)?;
        let modules = client_types::emit_public(
            contract,
            pins.iter().map(|(alias, pin)| (alias.as_str(), pin)),
        );
        let graph = client_import_graph::resolve(files).map_err(|message| {
            Error::Imports {
                file: None,
                message,
            }
        })?;
        let mut roles = BTreeMap::new();
        if let Some(host) = graph.host {
            for path in host.sources {
                roles.insert(path, Role::Provider);
            }
        }
        for path in graph.client.sources {
            let role = if graph.shared.contains(&path) {
                Role::Shared
            } else {
                Role::Client
            };
            roles.insert(path, role);
        }
        for name in files.tests.keys() {
            roles.insert(format!("tests/{name}.luau"), Role::Test);
        }
        // Tests may reach local helpers which neither native entry loads.
        let mut todo = roles
            .iter()
            .filter(|(_, role)| **role == Role::Test)
            .map(|(path, _)| path.clone())
            .collect::<Vec<_>>();
        while let Some(path) = todo.pop() {
            let text = source(files, &path).ok_or_else(|| missing(&path))?;
            for site in imports(&path, text)? {
                if let Some(name) =
                    files.libs.get_key_value(&site.name).map(|(name, _)| name)
                {
                    let dependency = format!("src/{name}.luau");
                    if !roles.contains_key(&dependency) {
                        todo.push(dependency.clone());
                        roles.insert(dependency, Role::Test);
                    }
                }
            }
        }
        let mut sources = BTreeMap::new();
        for (path, role) in &roles {
            let text =
                source(files, path).ok_or_else(|| missing(path))?.to_owned();
            let sdk = role.sdk();
            let mut mappings = Vec::new();
            for site in imports(path, &text)? {
                let target = match site.name.as_str() {
                    "heiko" => sdk.expect("executable source role").to_owned(),
                    "plugin"
                        if *role == Role::Test
                            && files
                                .client
                                .as_ref()
                                .is_some_and(|client| client.has_host) =>
                    {
                        files.entry().to_owned()
                    }
                    name => format!("src/{name}.luau"),
                };
                if site.name != "heiko" && !roles.contains_key(&target) {
                    return Err(Error::Imports {
                        file: Some(path.clone()),
                        message: format!("unresolved module {:?}", site.name),
                    });
                }
                mappings.push(Import {
                    name: site.name,
                    target,
                    literal: [site.source.start, site.source.end],
                });
            }
            sources.insert(
                path.clone(),
                Source {
                    role: *role,
                    sdk,
                    imports: mappings,
                    text,
                },
            );
        }
        let mut definitions = BTreeMap::new();
        if let Some(parsed) = parsed {
            definitions.extend(
                parsed
                    .spans
                    .into_iter()
                    .map(|(name, span)| (name, Definition::from(span))),
            );
            let local = definitions.clone();
            for (alias, pin) in &pins {
                let Some((provider, service)) = pin.name.split_once('.') else {
                    continue;
                };
                if provider != files.manifest.name
                    || pin.provider.as_str() != provider
                {
                    continue;
                }
                let prefix = format!("{service}.");
                for (name, location) in &local {
                    let Some(field) = name.strip_prefix(&prefix) else {
                        continue;
                    };
                    let Some((group, member)) = field.split_once('.') else {
                        continue;
                    };
                    let member =
                        member.split('.').next().expect("first path segment");
                    let available = match group {
                        "row" => pin.row.contains_key(member),
                        "queries" => pin.queries.contains_key(member),
                        "commands" => pin.commands.contains_key(member),
                        _ => false,
                    };
                    if available {
                        definitions.insert(
                            format!("services.{alias}.{field}"),
                            location.clone(),
                        );
                    }
                }
            }
            if let Some(path) = &files.manifest.contract {
                sources.insert(
                    path.clone(),
                    Source {
                        role: Role::Contract,
                        sdk: None,
                        imports: Vec::new(),
                        text: files.contract.clone().unwrap_or_default(),
                    },
                );
            }
        }
        let map = Map {
            format: 1,
            package: files.manifest.name.clone(),
            root,
            sources,
            definitions,
        };
        Ok(Self {
            map,
            modules,
            pins,
            provider_entry: files
                .client
                .as_ref()
                .filter(|client| client.has_host)
                .map(|_| files.entry().to_owned()),
        })
    }

    /// Replaces the generated modules and source map outside package sources.
    pub fn write(&self, out: &Path) -> Result<(), Error> {
        fs::create_dir_all(out).map_err(|error| io(out, error))?;
        let out = out.canonicalize().map_err(|error| io(out, error))?;
        for source in ["src", "tests"] {
            let directory = self.map.root.join(source);
            let directory = directory.canonicalize().unwrap_or(directory);
            if out.starts_with(&directory) {
                return Err(Error::Package(
                    "editor output must be outside package sources and tests"
                        .to_owned(),
                ));
            }
        }
        self.write_modules(&out)?;
        let map = serde_json::to_vec_pretty(&self.map)
            .expect("source map is serializable");
        write(&out.join("resolution.json"), &map)
    }

    /// Uses the precise same targets as the editor map in a private workspace.
    /// Imports are the only text changed in the staging copies.
    pub fn stage(&self, out: &Path) -> Result<Vec<String>, Error> {
        self.write_modules(out)?;
        let mut paths = Vec::new();
        for (file, source) in &self.map.sources {
            if source.role == Role::Contract {
                continue;
            }
            let mut text = source.text.clone();
            for site in source.imports.iter().rev() {
                text.replace_range(
                    site.literal[0]..site.literal[1],
                    &replacement(file, site),
                );
            }
            let path = out.join(file);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|error| io(parent, error))?;
            }
            write(&path, text.as_bytes())?;
            paths.push(file.clone());
        }
        Ok(paths)
    }

    fn edit_imports(&self, path: &str, text: &str) -> Vec<Import> {
        let role = self.map.sources[path].role;
        client_import_graph::editor_import_sites(text)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|site| {
                let target = match site.name.as_str() {
                    "heiko" => role.sdk()?.to_owned(),
                    "plugin" if role == Role::Test => {
                        self.provider_entry.clone()?
                    }
                    name => {
                        let target = format!("src/{name}.luau");
                        let dependency = self.map.sources.get(&target)?;
                        if dependency.role == Role::Contract
                            || (role != Role::Test
                                && dependency.role != role
                                && dependency.role != Role::Shared)
                        {
                            return None;
                        }
                        target
                    }
                };
                Some(Import {
                    name: site.name,
                    target,
                    literal: [site.source.start, site.source.end],
                })
            })
            .collect()
    }

    pub(crate) fn original_column(
        &self,
        path: &str,
        line: usize,
        column: usize,
    ) -> usize {
        let source = &self.map.sources[path];
        let line_start = source
            .text
            .split_inclusive('\n')
            .take(line.saturating_sub(1))
            .map(str::len)
            .sum::<usize>();
        let line_end = line_start
            + source.text[line_start..]
                .find('\n')
                .unwrap_or(source.text.len() - line_start);
        let staged = line_start + column.saturating_sub(1);
        let mut shift = 0isize;
        for site in &source.imports {
            let [start, end] = site.literal;
            if start < line_start || end > line_end {
                continue;
            }
            let replaced_start = start.saturating_add_signed(shift);
            let replaced_len = replacement(path, site).len();
            if staged < replaced_start {
                break;
            }
            if staged < replaced_start + replaced_len {
                return start - line_start + 1;
            }
            shift += replaced_len as isize - (end - start) as isize;
        }
        column.saturating_add_signed(-shift)
    }

    pub(crate) fn weakened_mode(&self) -> Option<(&str, Role, usize)> {
        self.map.sources.iter().find_map(|(path, source)| {
            if source.role == Role::Contract {
                return None;
            }
            source
                .text
                .lines()
                .map(str::trim)
                .enumerate()
                .take_while(|(_, line)| {
                    line.is_empty() || line.starts_with("--")
                })
                .find(|(_, line)| {
                    matches!(*line, "--!nocheck" | "--!nonstrict")
                })
                .map(|(line, _)| (path.as_str(), source.role, line + 1))
        })
    }

    fn write_modules(&self, out: &Path) -> Result<(), Error> {
        let shared = client_types::shared();
        for (role, source) in [
            (Role::Client, self.modules.client.as_str()),
            (Role::Provider, self.modules.provider.as_str()),
            (Role::Shared, shared.as_str()),
            (Role::Test, self.modules.test.as_str()),
        ] {
            write(&out.join(role.sdk().expect("SDK role")), source.as_bytes())?;
        }
        Ok(())
    }
}

fn source<'a>(files: &'a Files, path: &str) -> Option<&'a str> {
    let client = files.client.as_ref()?;
    if path == files.manifest.client.as_ref()?.entry {
        return Some(&client.source);
    }
    if client.has_host && path == files.entry() {
        return Some(&files.source);
    }
    let (directory, name) = path.split_once('/')?;
    let name = name.strip_suffix(".luau")?;
    match directory {
        "src" => files.libs.get(name).map(String::as_str),
        "tests" => files.tests.get(name).map(String::as_str),
        _ => None,
    }
}

fn imports(path: &str, text: &str) -> Result<Vec<ImportSite>, Error> {
    client_import_graph::import_sites(text).map_err(|message| Error::Imports {
        file: Some(path.to_owned()),
        message,
    })
}

fn missing(path: &str) -> Error {
    Error::Imports {
        file: Some(path.to_owned()),
        message: "source unavailable".to_owned(),
    }
}

fn io(path: &Path, error: impl fmt::Display) -> Error {
    Error::Io {
        path: path.to_owned(),
        message: error.to_string(),
    }
}

fn write(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let parent = path.parent().expect("a generated output has a directory");
    let mut file = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| io(path, error))?;
    file.write_all(bytes).map_err(|error| io(path, error))?;
    file.persist(path).map_err(|error| io(path, error))?;
    Ok(())
}

fn replacement(file: &str, site: &Import) -> String {
    let mut origin: Vec<_> = file.split('/').collect();
    origin.pop();
    let mut target: Vec<_> =
        site.target.trim_end_matches(".luau").split('/').collect();
    let common = origin
        .iter()
        .zip(&target)
        .take_while(|(from, to)| from == to)
        .count();
    target.drain(..common);
    let prefix = if common == origin.len() {
        "./".to_owned()
    } else {
        "../".repeat(origin.len() - common)
    };
    string_literal(&format!("{prefix}{}", target.join("/")))
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    const MANIFEST: &str = r#"
name = "garden"
version = "1.0.0"
description = "Editor fixture"
contract = "src/contract.luau"
[client]
api = 1
[client.imports.tasks]
service = "garden.tasks"
version = 1
queries = ["list"]
commands = ["finish"]
"#;
    const SCHEMA: &str = r#"
return {
    tasks = {
        version = 1, scope = "project",
        row = { title = "string", done = "boolean" },
        queries = { list = { returns = "rows", limit = 50 } },
        commands = { finish = { target = "row", returns = "row" } },
    },
}
"#;
    const CLIENT: &str = r#"
local h = require("heiko")
local format = require("format")
local tasks = h.services.tasks
return h.ui.project_page {
    id = "items", title = format("Items"),
    body = tasks.list():each(function(task)
        return h.ui.button(format(task.title), tasks.finish(task))
    end),
}
"#;
    const HOST: &str = r#"
local h = require("heiko")
local format = require("format")
local host_only = require("host_only")
return h.plugin {
    uses = {store = true},
    description = format("Provider"),
    services = {tasks = {
        records = {prefix = host_only("item/")},
        queries = {list = h.records.list},
        commands = {finish = function(task)
            local title: string = task.title
            assert(title ~= "")
            return {done = true}
        end},
    }},
}
"#;

    pub(super) fn package(root: &Path) {
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir_all(root.join("tests")).unwrap();
        for (path, source) in [
            ("heiko.toml", MANIFEST),
            ("src/contract.luau", SCHEMA),
            ("src/client.luau", CLIENT),
            ("src/plugin.luau", HOST),
            (
                "src/format.luau",
                r#"
local h = require("heiko")
return function(label: string): string
    h.ui.text(label)
    return string.upper(label)
end
"#,
            ),
            (
                "src/host_only.luau",
                r#"
local h = require("heiko")
return function(key: string): string
    h.store.get(key)
    return key
end
"#,
            ),
            (
                "tests/smoke.luau",
                r#"
local h = require("heiko")
h.test.case("works", function() h.test.equal(1, 1) end)
"#,
            ),
        ] {
            fs::write(root.join(path), source).unwrap();
        }
    }

    fn analyze(project: &Project) -> std::process::Output {
        let staging = tempfile::tempdir().unwrap();
        let paths = project.stage(staging.path()).unwrap();
        let analyzer = std::env::var_os("HEIKO_LUAU_ANALYZE")
            .unwrap_or_else(|| "luau-analyze".into());
        Command::new(analyzer)
            .arg("--mode=strict")
            .args(paths)
            .current_dir(staging.path())
            .output()
            .unwrap()
    }

    #[test]
    fn client_export_aliases_check_the_same_code_without_a_self_import() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        package(root);
        let explicit = Project::read(root).unwrap();
        let manifest = root.join("heiko.toml");
        let (implicit, _) =
            MANIFEST.split_once("[client.imports.tasks]").unwrap();
        fs::write(&manifest, implicit).unwrap();
        let project = Project::read(root).unwrap();
        assert_eq!(explicit.modules.client, project.modules.client);
        let result = analyze(&project);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        assert_eq!(
            fs::read_to_string(root.join("src/client.luau")).unwrap(),
            CLIENT
        );

        fs::write(
            &manifest,
            MANIFEST.replace("commands = [\"finish\"]", "commands = []"),
        )
        .unwrap();
        let narrowed = Project::read(root).unwrap();
        let result = analyze(&narrowed);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("finish"));
    }

    #[test]
    fn client_editor_resolver_emits_original_sources_and_compiles_distinct_roles()
     {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        package(root);
        let files = packages::read(root).unwrap();
        let before = files.digest();
        let project = Project::read(root).unwrap();
        for (name, role, sdk) in [
            ("src/client.luau", Role::Client, "heiko-client.luau"),
            ("src/plugin.luau", Role::Provider, "heiko-provider.luau"),
            ("src/format.luau", Role::Shared, "heiko-shared.luau"),
            ("src/host_only.luau", Role::Provider, "heiko-provider.luau"),
            ("tests/smoke.luau", Role::Test, "heiko-test.luau"),
        ] {
            let mapped = &project.map.sources[name];
            assert_eq!(mapped.role, role);
            assert_eq!(mapped.sdk, Some(sdk));
            assert_eq!(mapped.imports[0].target, sdk);
        }
        let jump = &project.map.definitions["services.tasks.row.title"];
        assert_eq!(jump.file, "src/contract.luau");
        assert_eq!(jump.line, 5);
        assert!(SCHEMA[jump.start_byte..jump.end_byte].contains("string"));
        let out = root.join(".heiko");
        project.write(&out).unwrap();
        let before_map = fs::read(out.join("resolution.json")).unwrap();
        Project::read(root).unwrap().write(&out).unwrap();
        assert_eq!(fs::read(out.join("resolution.json")).unwrap(), before_map);
        assert_eq!(packages::read(root).unwrap().digest(), before);
        assert_eq!(
            fs::read_to_string(root.join("src/client.luau")).unwrap(),
            CLIENT
        );
        assert!(project.write(&root.join("src/generated")).is_err());
        let output = analyze(&project);
        assert!(
            output.status.success(),
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }

    #[test]
    fn client_editor_resolver_updates_types_and_enforces_shared_purity() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        package(root);
        let out = root.join(".heiko");
        Project::read(root).unwrap().write(&out).unwrap();
        assert!(
            fs::read_to_string(out.join("heiko-client.luau"))
                .unwrap()
                .contains("read title: string")
        );

        fs::write(
            root.join("src/contract.luau"),
            SCHEMA.replace(r#"title = "string""#, r#"summary = "string""#),
        )
        .unwrap();
        fs::write(
            root.join("src/plugin.luau"),
            HOST.replace("task.title", "task.summary"),
        )
        .unwrap();
        fs::write(
            root.join("src/client.luau"),
            CLIENT
                .replace("task.title", "task.summary")
                .replace(r#"require("format")"#, r#"require("host_only")"#),
        )
        .unwrap();
        let before = packages::read(root).unwrap().digest();
        let replacement = Project::read(root).unwrap();
        replacement.write(&out).unwrap();
        let types = fs::read_to_string(out.join("heiko-client.luau")).unwrap();
        let (_, generated_services) =
            types.split_once(r#"read ["$heiko.service"]:"#).unwrap();
        assert!(generated_services.contains("read summary: string"));
        assert!(
            !generated_services
                .lines()
                .any(|line| line.trim() == "read title: string,")
        );
        assert_eq!(
            replacement.map.sources["src/host_only.luau"].role,
            Role::Shared
        );
        assert_eq!(packages::read(root).unwrap().digest(), before);
        let output = analyze(&replacement);
        assert!(!output.status.success());
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(
            errors.contains("host_only.luau") && errors.contains("store"),
            "{errors}"
        );
    }
}
