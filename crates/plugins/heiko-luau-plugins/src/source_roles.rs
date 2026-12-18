//! Classifies package sources before any Luau code runs.

use std::collections::BTreeSet;

use crate::runtime::{MANIFEST, Manifest, Root};

/// Declared entry paths. Undeclared source files are helpers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceRoles<'a> {
    pub host: Option<&'a str>,
    pub client: Option<&'a str>,
    pub contract: Option<&'a str>,
}

impl<'a> SourceRoles<'a> {
    pub fn classify(
        manifest: &'a Manifest,
        root: Root,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self, String> {
        let mut present = BTreeSet::new();
        for path in paths {
            if !present.insert(path) {
                return Err(format!("duplicate package path {path:?}"));
            }
        }
        let host_entry = manifest.entry_for(root);
        let client =
            manifest.client.as_ref().map(|client| client.entry.as_str());
        let contract = manifest.contract.as_deref();
        let host = (present.contains(host_entry)
            || client.is_none()
            || contract.is_some()
            || !manifest.entry.is_empty())
        .then_some(host_entry);
        let mut claimed = BTreeSet::new();
        for (field, path) in [
            ("entry", host),
            ("client.entry", client),
            ("contract", contract),
        ] {
            let Some(path) = path else { continue };
            if !claimed.insert(path) {
                return Err(format!(
                    "{MANIFEST}: {field} reuses entry path {path:?}"
                ));
            }
            if !present.contains(path) {
                if client.is_none() && contract.is_none() {
                    return Err(format!("the folder has no {path}"));
                }
                return Err(format!(
                    "{MANIFEST}: {field} points to missing {path}"
                ));
            }
        }
        Ok(Self {
            host,
            client,
            contract,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        packages,
        runtime::{Files, PLUGIN, load},
    };

    #[test]
    fn client_source_roles_are_identical_across_readers_and_discovery() {
        heiko_testing::block_on_io(async {
            let root = tempfile::tempdir().unwrap();
            let fixtures = [
                (
                    "legacy",
                    "",
                    vec![
                        ("src/plugin.luau", "return {}"),
                        ("src/client.luau", "-- ordinary helper"),
                    ],
                    None,
                    None,
                ),
                (
                    "front",
                    "[client]\napi = 1\n",
                    vec![("src/client.luau", "error('client evaluated')")],
                    Some(false),
                    None,
                ),
                (
                    "both",
                    "entry = \"src/core.luau\"\ncontract = \"src/api.luau\"\n[client]\napi = 1\nentry = \"src/front.luau\"\n",
                    vec![
                        ("src/core.luau", "return {}"),
                        ("src/front.luau", "error('client evaluated')"),
                        ("src/api.luau", "return {}"),
                        ("src/helper.luau", "return {}"),
                    ],
                    Some(true),
                    Some("return {}"),
                ),
            ];
            for (name, manifest, entries, host, contract) in fixtures {
                let folder = root.path().join(name);
                std::fs::create_dir_all(folder.join("src")).unwrap();
                let base = format!(
                    "name = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"fixture\"\n{manifest}"
                );
                let mut paths =
                    vec![("heiko.toml".to_owned(), base.into_bytes())];
                paths.extend(entries.into_iter().map(|(path, content)| {
                    (path.to_owned(), content.as_bytes().to_vec())
                }));
                for (path, bytes) in &paths {
                    std::fs::write(folder.join(path), bytes).unwrap();
                }
                let memory = Files::from_paths(&paths, PLUGIN).unwrap();
                assert_eq!(
                    memory.client.as_ref().map(|client| client.has_host),
                    host
                );
                assert_eq!(memory.contract.as_deref(), contract);
                assert_eq!(
                    memory.to_paths(),
                    packages::read(&folder).unwrap().to_paths()
                );
                assert_eq!(
                    Files::from_paths(&memory.to_paths(), PLUGIN)
                        .unwrap()
                        .to_paths(),
                    memory.to_paths()
                );
                let discovered =
                    packages::chosen(&[root.path().to_owned()], root.path())
                        .unwrap();
                let package = discovered
                    .iter()
                    .find(|package| package.files.manifest.name == name)
                    .unwrap();
                assert_eq!(package.files.to_paths(), memory.to_paths());
                if name == "legacy" {
                    assert_eq!(memory.libs["client"], "-- ordinary helper");
                } else {
                    assert!(!memory.libs.contains_key("client"));
                    assert!(!memory.libs.contains_key("front"));
                    assert!(!memory.libs.contains_key("api"));
                    if host == Some(false) {
                        let error = load(name, memory).await.err().unwrap();
                        assert!(
                            error
                                .contains("client activation is not supported"),
                            "{error}"
                        );
                    }
                }
            }
        });
    }

    #[test]
    fn client_source_roles_reject_missing_aliased_and_duplicate_paths() {
        let base =
            "name = \"demo\"\nversion = \"0.1.0\"\ndescription = \"fixture\"\n";
        let classify = |manifest: &str, paths: &[&str]| {
            let mut sources = vec![(
                "heiko.toml".to_owned(),
                format!("{base}{manifest}").into_bytes(),
            )];
            sources.extend(
                paths.iter().map(|path| (path.to_string(), Vec::new())),
            );
            Files::from_paths(&sources, PLUGIN).err().unwrap()
        };
        assert!(classify("[client]\napi = 1", &[]).contains("client.entry"));
        assert!(
            classify(
                "entry = \"src/core.luau\"\n[client]\napi = 1",
                &["src/client.luau"]
            )
            .contains("src/core.luau")
        );
        assert!(
            classify(
                "contract = \"src/api.luau\"\n[client]\napi = 1",
                &["src/client.luau", "src/api.luau"]
            )
            .contains("src/plugin.luau")
        );
        assert!(
            classify(
                "contract = \"src/client.luau\"\n[client]\napi = 1",
                &["src/client.luau"]
            )
            .contains("client.entry")
        );
        assert!(
            classify(
                "[client]\napi = 1",
                &["src/client.luau", "src/client.luau"]
            )
            .contains("duplicate package path")
        );
    }
}
