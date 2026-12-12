//! Resolves static local imports among explicitly declared package roles.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

use crate::{
    client_contract::{children, literal_string, syntax},
    runtime::Files,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sdk {
    Host,
    Client,
}

/// Canonical relative source paths reachable from the given entry, including it.
#[derive(Debug, PartialEq, Eq)]
pub struct EntryGraph {
    pub sdk: Sdk,
    pub sources: BTreeSet<String>,
    pub dependencies: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ImportGraph {
    pub host: Option<EntryGraph>,
    pub client: EntryGraph,
    /// Shared helpers are exactly those reached from both entry points.
    pub shared: BTreeSet<String>,
}

pub fn resolve(files: &Files) -> Result<ImportGraph, String> {
    let client = files.client.as_ref().ok_or("no client entry")?;
    let manifest =
        files.manifest.client.as_ref().ok_or("no client manifest")?;
    let client_entry = manifest.entry.as_str();
    let host_entry = client.has_host.then(|| files.entry());
    let contract_entry = files.manifest.contract.as_deref();
    let reserved: Vec<_> = [host_entry, Some(client_entry), contract_entry]
        .into_iter()
        .flatten()
        .filter_map(|path| path.strip_prefix("src/")?.strip_suffix(".luau"))
        .collect();
    for name in files.libs.keys() {
        if name == "heiko"
            || name.starts_with("heiko_")
            || name == "plugin"
            || name == "agent"
            || reserved.contains(&name.as_str())
        {
            return Err(format!("src/{name}.luau: module name is reserved"));
        }
    }
    let graph = |path: &str, source: &str, sdk| {
        let mut resolver = Resolver {
            files,
            reserved: &reserved,
            active: Vec::new(),
            visited: BTreeSet::new(),
            dependencies: BTreeMap::new(),
        };
        resolver.walk(path, source)?;
        Ok::<_, String>(EntryGraph {
            sdk,
            sources: resolver.visited,
            dependencies: resolver.dependencies,
        })
    };
    let host = host_entry
        .map(|path| graph(path, &files.source, Sdk::Host))
        .transpose()?;
    let client = graph(client_entry, &client.source, Sdk::Client)?;
    let shared = host
        .as_ref()
        .map(|host| {
            host.sources
                .intersection(&client.sources)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    Ok(ImportGraph {
        host,
        client,
        shared,
    })
}

struct Resolver<'a> {
    files: &'a Files,
    reserved: &'a [&'a str],
    active: Vec<String>,
    visited: BTreeSet<String>,
    dependencies: BTreeMap<String, BTreeSet<String>>,
}

impl Resolver<'_> {
    fn walk(&mut self, path: &str, source: &str) -> Result<(), String> {
        if self.active.iter().any(|active| active == path) {
            return Err(format!(
                "{} -> {path}: import cycle",
                self.active.join(" -> ")
            ));
        }
        if self.visited.contains(path) {
            return Ok(());
        }
        if self.active.len() >= 128 {
            return Err(format!("{path}: import chain exceeds 128 entries"));
        }
        self.active.push(path.to_owned());
        let names = static_requires(source).map_err(|error| {
            format!("{}: {error}", self.active.join(" -> "))
        })?;
        let mut names = names;
        names.remove("heiko");
        for name in &names {
            let dependency = format!("src/{name}.luau");
            if self.reserved.contains(&name.as_str())
                || matches!(name.as_str(), "plugin" | "agent")
            {
                return Err(format!(
                    "{} -> {dependency}: cannot import another entry or contract",
                    self.active.join(" -> ")
                ));
            }
            let text = self.files.libs.get(name).ok_or_else(|| {
                format!(
                    "{} -> {dependency}: unresolved module {name:?}",
                    self.active.join(" -> ")
                )
            })?;
            self.walk(&dependency, text)?;
        }
        self.active.pop();
        self.dependencies.insert(path.to_owned(), names);
        self.visited.insert(path.to_owned());
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSite {
    pub name: String,
    pub source: Range<usize>,
}

fn static_requires(source: &str) -> Result<BTreeSet<String>, String> {
    Ok(import_sites(source)?
        .into_iter()
        .map(|site| site.name)
        .collect())
}

/// Collect the permitted call sites before rejecting references that could
/// pass or alias the import function. Work from the syntax tree so interpolated
/// expressions are checked and comments or ordinary string bodies are ignored.
pub fn import_sites(source: &str) -> Result<Vec<ImportSite>, String> {
    let tree = syntax(source).ok_or("cannot parse source")?;
    let root = tree.root_node();
    if root.has_error() {
        return Err("invalid Luau syntax".to_owned());
    }
    let mut nodes = vec![root];
    let mut calls = BTreeSet::new();
    let mut references = BTreeSet::new();
    let mut modules = Vec::new();
    while let Some(node) = nodes.pop() {
        let text = |node: tree_sitter::Node<'_>| &source[node.byte_range()];
        if node.kind() == "identifier" && text(node) == "require" {
            references.insert(node.start_byte());
        }
        if node.kind() == "function_call"
            && let Some(callee) = node.child_by_field_name("name")
            && text(callee) == "require"
        {
            let line = node.start_position().row + 1;
            let args = node
                .child_by_field_name("arguments")
                .map(children)
                .unwrap_or_default();
            let [argument] = args.as_slice() else {
                return Err(format!(
                    "line {line}: require takes one literal module name"
                ));
            };
            let name = literal_string(source, *argument)
                .filter(|name| {
                    !name.is_empty()
                        && name.bytes().all(|ch| {
                            ch.is_ascii_alphanumeric()
                                || matches!(ch, b'_' | b'-')
                        })
                })
                .ok_or_else(|| {
                    format!("line {line}: require needs a literal module name")
                })?;
            modules.push(ImportSite {
                name,
                source: argument.byte_range(),
            });
            calls.insert(callee.start_byte());
        }
        nodes.extend(children(node));
    }
    if let Some(offset) = references.difference(&calls).next() {
        let line = source.as_bytes()[..*offset]
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            + 1;
        return Err(format!(
            "line {line}: aliasing or shadowing require is not supported"
        ));
    }
    modules.sort_unstable_by_key(|site| site.source.start);
    Ok(modules)
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;
    use crate::runtime::PLUGIN;

    fn package(front: &str, helpers: &[(String, String)]) -> Files {
        let mut paths = vec![
            ("heiko.toml".to_owned(), b"name = \"demo\"\nversion = \"0.1.0\"\ndescription = \"Fixture\"\n[client]\napi = 1\n".to_vec()),
            ("src/plugin.luau".to_owned(), b"return require('common')".to_vec()),
            ("src/client.luau".to_owned(), front.as_bytes().to_vec()),
            ("src/common.luau".to_owned(), b"return {}".to_vec()),
            ("src/host_only.luau".to_owned(), b"error('unreachable')".to_vec()),
            ("tests/shadow.luau".to_owned(), b"error('test-only')".to_vec()),
        ];
        paths.extend(helpers.iter().map(|(name, source)| {
            (format!("src/{name}.luau"), source.as_bytes().to_vec())
        }));
        let first = Files::from_paths(&paths, PLUGIN).unwrap();
        paths.reverse();
        let second = Files::from_paths(&paths, PLUGIN).unwrap();
        assert_eq!(resolve(&first), resolve(&second));
        first
    }

    #[test]
    fn client_import_graph_only_visits_literal_reachable_sources() {
        let files = package(
            "local heiko = require('heiko')\nlocal s = `word {require('left')}`\n-- require('unresolved')\nreturn require 'right'",
            &[
                ("left".into(), "return require('common')".into()),
                ("right".into(), "return require([[common]])".into()),
            ],
        );
        let graph = resolve(&files).unwrap();
        assert_eq!(
            graph.host.unwrap().sources,
            ["src/common.luau", "src/plugin.luau"]
                .map(str::to_owned)
                .into_iter()
                .collect()
        );
        assert_eq!(
            graph.client.sources,
            [
                "src/client.luau",
                "src/common.luau",
                "src/left.luau",
                "src/right.luau"
            ]
            .map(str::to_owned)
            .into_iter()
            .collect()
        );
        assert_eq!(graph.shared, BTreeSet::from(["src/common.luau".into()]));
    }

    #[tokio::test]
    async fn client_import_graph_host_load_ignores_unreachable_sources() {
        let mut files = package("error('client must not execute')", &[]);
        files.source = "local heiko = require('heiko')\nlocal common = require('common')\nreturn heiko.plugin(common)".to_owned();
        let with_unused =
            crate::runtime::load("demo", files.clone()).await.unwrap();
        files.libs.remove("host_only");
        let without_unused = crate::runtime::load("demo", files).await.unwrap();
        assert_eq!(
            serde_json::to_value(with_unused.declaration).unwrap(),
            serde_json::to_value(without_unused.declaration).unwrap()
        );
    }

    #[test]
    fn client_import_graph_reports_the_full_chain_to_forbidden_uses() {
        for (helper, phrase) in [
            ("return require('plugin')", "another entry"),
            ("return require('middle')", "import cycle"),
            ("return require('missing')", "unresolved"),
            (
                "local loader = require; return loader('common')",
                "aliasing",
            ),
            ("return require(`common`)", "literal module"),
            ("return require('com' .. 'mon')", "literal module"),
        ] {
            let files = package(
                "return require('middle')",
                &[("middle".into(), helper.into())],
            );
            let error = resolve(&files).unwrap_err();
            assert!(
                error.contains("src/client.luau -> src/middle.luau"),
                "{error}"
            );
            assert!(error.contains(phrase), "{error}");
        }
    }

    #[hegel::test(test_cases = 64)]
    fn client_import_graph_matches_an_independent_walk_on_generated_dags(
        tc: TestCase,
    ) {
        let mask = tc.draw(gs::integers::<u16>().max_value(1023));
        let mut graph = vec![Vec::new(); 5];
        let mut bit = 0;
        for (index, successors) in graph.iter_mut().enumerate() {
            for dest in index + 1..5 {
                if mask & (1 << bit) != 0 {
                    successors.push(dest);
                }
                bit += 1;
            }
        }
        let files = package(
            "return require('node0')",
            &graph
                .iter()
                .enumerate()
                .map(|(index, successors)| {
                    let imports = successors
                        .iter()
                        .map(|dest| format!("require('node{dest}')"))
                        .collect::<Vec<_>>()
                        .join(",");
                    (format!("node{index}"), format!("return {{ {imports} }}"))
                })
                .collect::<Vec<_>>(),
        );
        let mut reachable = BTreeSet::from([0]);
        for _ in 0..graph.len() {
            let more: Vec<_> = reachable
                .iter()
                .flat_map(|&index| graph[index].iter().copied())
                .collect();
            reachable.extend(more);
        }
        let mut expected = BTreeSet::from(["src/client.luau".into()]);
        expected.extend(
            reachable
                .into_iter()
                .map(|index| format!("src/node{index}.luau")),
        );
        assert_eq!(resolve(&files).unwrap().client.sources, expected);
    }
}
