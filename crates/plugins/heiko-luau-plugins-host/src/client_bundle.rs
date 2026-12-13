//! Packs the reachable client sources and public schema pins for a device.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

pub use heiko_ui_client::bundle::MAX_BUNDLE_BYTES;
use heiko_ui_client::{
    PackageId,
    bundle::{HEADER, Metadata, bundle_digest, normalized_path},
    resolve::{
        PublishedService,
        Resolution,
        Resolutions,
        effective_imports,
        exported_services,
        resolve,
    },
};
use sha2::{Digest, Sha256};

use crate::{client_import_graph, runtime::Files};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    pub files: Vec<String>,
    pub digest: String,
    pub bytes: Vec<u8>,
}

/// Packs memory-backed sources and explicit assets. The resulting bytes
/// contain neither executable host sources nor the package test inventory.
pub fn pack(
    files: &Files,
    contracts: &Resolutions,
    assets: &[String],
    asset_sources: &[(String, Vec<u8>)],
) -> Result<Bundle, String> {
    let entries = bundle_paths(files, assets)?;
    let manifest =
        files.manifest.client.as_ref().ok_or("no client manifest")?;
    let (package, exports) = public_exports(files)?;
    let imports =
        effective_imports(&package, &exports, manifest.imports.clone())
            .map_err(|error| error.to_string())?;
    if !imports.keys().eq(contracts.keys()) {
        return Err(
            "the bundle must have exactly one resolved contract per effective import"
                .to_owned(),
        );
    }
    let local = resolve(
        &package,
        &exports,
        &[],
        &BTreeMap::new(),
        imports
            .iter()
            .filter(|(_, request)| {
                exports.iter().any(|entry| entry.name == request.service)
            })
            .map(|(alias, request)| (alias.clone(), request.clone())),
        &Resolutions::new(),
    )
    .map_err(|error| error.to_string())?;
    for (alias, requested) in &imports {
        let resolved = &contracts[alias];
        if let Some(expected) = local.get(alias) {
            let matches = match (expected, resolved) {
                (
                    Resolution::Available(expected),
                    Resolution::Available(resolved),
                ) => expected.public == resolved.public,
                (
                    Resolution::OptionalUnavailable(expected),
                    Resolution::OptionalUnavailable(resolved),
                ) => expected == resolved,
                _ => false,
            };
            if !matches {
                return Err(format!(
                    "{alias}: resolved local service shape changed"
                ));
            }
            continue;
        }
        match resolved {
            Resolution::Available(pin)
                if pin.matches_import(requested)
                    && pin.fingerprints_match() => {}
            Resolution::OptionalUnavailable(_) if requested.optional => {}
            _ => {
                return Err(format!(
                    "{alias}: resolved contract does not match the manifest"
                ));
            }
        }
    }
    let metadata = Metadata {
        package,
        version: files.manifest.version.clone(),
        api: manifest.api,
        entry: manifest.entry.clone(),
        imports,
    };
    let paths = files.to_paths();
    let mut contents = BTreeMap::new();
    for (path, bytes) in &paths {
        if entries.contains(path) {
            insert_file(&mut contents, path, bytes)?;
        }
    }
    for (path, bytes) in asset_sources {
        if !path.starts_with("assets/") {
            return Err(format!("asset source is outside assets/: {path:?}"));
        }
        insert_file(&mut contents, path, bytes)?;
    }

    let mut bytes = HEADER.to_vec();
    field(
        &mut bytes,
        &serde_json::to_vec(&metadata).map_err(|e| e.to_string())?,
    )?;
    field(
        &mut bytes,
        &serde_json::to_vec(contracts).map_err(|e| e.to_string())?,
    )?;
    field(&mut bytes, &(entries.len() as u64).to_be_bytes())?;
    for path in &entries {
        let content = contents
            .get(path.as_str())
            .ok_or_else(|| format!("missing bundle file {path:?}"))?;
        field(&mut bytes, path.as_bytes())?;
        field(&mut bytes, &Sha256::digest(content))?;
        field(&mut bytes, content)?;
    }
    let digest = bundle_digest(&bytes);
    Ok(Bundle {
        files: entries.into_iter().collect(),
        digest,
        bytes,
    })
}

/// Reads only the public contract exported by a package.
pub fn public_exports(
    files: &Files,
) -> Result<(PackageId, Vec<PublishedService>), String> {
    let package = PackageId::new(&files.manifest.name);
    let contract =
        files.public_contract().map_err(|error| error.to_string())?;
    let exports = contract.as_ref().map_or_else(Vec::new, |contract| {
        exported_services(&package, &contract.schema)
    });
    Ok((package, exports))
}

/// Resolves an archive that can be built from the package's own contracts.
pub fn standalone_contracts(files: &Files) -> Result<Resolutions, String> {
    let manifest =
        files.manifest.client.as_ref().ok_or("no client manifest")?;
    let (package, exports) = public_exports(files)?;
    resolve(
        &package,
        &exports,
        &[],
        &BTreeMap::new(),
        manifest.imports.clone(),
        &Resolutions::new(),
    )
    .map_err(|error| error.to_string())
}

fn bundle_paths(
    files: &Files,
    assets: &[String],
) -> Result<BTreeSet<String>, String> {
    let mut entries = client_import_graph::resolve(files)?.client.sources;
    for path in assets {
        if !path.starts_with("assets/")
            || !normalized_path(path)
            || !entries.insert(path.clone())
        {
            return Err(format!("invalid or duplicate asset path {path:?}"));
        }
    }
    Ok(entries)
}

fn insert_file<'a>(
    contents: &mut BTreeMap<&'a str, &'a [u8]>,
    path: &'a str,
    bytes: &'a [u8],
) -> Result<(), String> {
    if !normalized_path(path) || contents.insert(path, bytes).is_some() {
        return Err(format!("invalid or duplicate bundle path {path:?}"));
    }
    Ok(())
}

fn field(bytes: &mut Vec<u8>, value: &[u8]) -> Result<(), String> {
    if value.len() > MAX_BUNDLE_BYTES.saturating_sub(bytes.len() + 8) {
        return Err("client bundle exceeds its size limit".to_owned());
    }
    bytes.extend_from_slice(&(value.len() as u64).to_be_bytes());
    bytes.extend_from_slice(value);
    Ok(())
}

/// Packs a classified disk package, checking that all bundled paths stay
/// beneath its root. Asset reads are bounded before allocating the envelope.
pub fn pack_from_directory(
    root: &Path,
    files: &Files,
    contracts: &Resolutions,
    assets: &[String],
) -> Result<Bundle, String> {
    let root = root.canonicalize().map_err(|error| error.to_string())?;
    let mut resources = Vec::new();
    let mut remaining = MAX_BUNDLE_BYTES;
    for path in bundle_paths(files, assets)? {
        let resolved = root
            .join(&path)
            .canonicalize()
            .map_err(|error| format!("{path}: {error}"))?;
        if !resolved.starts_with(&root) || !resolved.is_file() {
            return Err(format!(
                "{path}: bundle path escapes the package or is not a file"
            ));
        }
        if path.starts_with("assets/") {
            let mut bytes = Vec::new();
            std::fs::File::open(resolved)
                .map_err(|error| format!("{path}: {error}"))?
                .take((remaining + 1) as u64)
                .read_to_end(&mut bytes)
                .map_err(|error| format!("{path}: {error}"))?;
            remaining = remaining
                .checked_sub(bytes.len())
                .ok_or("client bundle exceeds its size limit")?;
            resources.push((path, bytes));
        }
    }
    pack(files, contracts, assets, &resources)
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::{
        contract::ServiceContract,
        resolve::{PublishedService, resolve},
    };

    use super::*;
    use crate::runtime::PLUGIN;

    fn fixture() -> Vec<(String, Vec<u8>)> {
        [
            ("heiko.toml", "name = \"layout\"\nversion = \"0.1.0\"\ndescription = \"PRIVATE-METADATA\"\n[client]\napi = 1\n[client.imports]\ntasks = { service = \"checklist.tasks\", version = 1, queries = [\"list\"] }\n"),
            ("src/client.luau", "return require('one')"),
            ("src/one.luau", "return require('two')"),
            ("src/two.luau", "return {}"),
            ("src/plugin.luau", "return 'HOST-ONLY-SENTINEL'"),
            ("tests/check.luau", "return 'TEST-HELPER-SENTINEL'"),
            ("README.md", "README-SENTINEL"),
        ].into_iter().map(|(path, body)| (path.into(), body.as_bytes().to_vec())).collect()
    }

    fn contracts(files: &Files, limit: u32) -> Resolutions {
        let schema = ServiceContract::parse_json(&format!(r#"{{"tasks":{{"version":1,"scope":"project","row":{{"title":"string"}},"queries":{{"list":{{"returns":"rows","limit":{limit}}}}}}}}}"#)).unwrap();
        resolve(
            &PackageId::new("layout"),
            &[],
            &[PublishedService {
                provider: PackageId::new("provider"),
                name: "checklist.tasks".into(),
                schema: schema.0["tasks"].clone(),
            }],
            &BTreeMap::new(),
            files.manifest.client.as_ref().unwrap().imports.clone(),
            &Resolutions::new(),
        )
        .unwrap()
    }

    #[test]
    fn client_bundle_local_exports_preserve_implicit_and_explicit_schema_pins()
    {
        use heiko_ui_client::bundle::{Pin, Verified};

        let fixture = |imports: &str,
                       kind: &str,
                       offline: &str,
                       private: &str| {
            Files::from_paths(&[
                ("heiko.toml".into(), format!(r#"name = "garden-records"
version = "0.1.0"
description = "Garden records"
contract = "src/contract.luau"
[client]
api = 1
{imports}
"#).into_bytes()),
                ("src/contract.luau".into(), format!(r#"return {{
    tasks = {{ version = 1, scope = "project",
        row = {{ title = "string", done = "{kind}" }},
        queries = {{ list = {{ returns = "rows", limit = 20 }} }},
        commands = {{ finish = {{ target = "row", returns = "row", offline = "{offline}" }} }},
    }},
}}"#).into_bytes()),
                ("src/client.luau".into(), b"return require('layout')".to_vec()),
                ("src/layout.luau".into(), b"return {}".to_vec()),
                ("src/plugin.luau".into(), format!("-- {private}\nreturn {{}}").into_bytes()),
                ("tests/basic.luau".into(), format!("-- {private}\nreturn {{}}").into_bytes()),
            ], PLUGIN).unwrap()
        };
        let implicit = fixture("", "boolean", "queue", "HOST-ONLY-CANARY");
        let explicit = fixture(
            r#"[client.imports.tasks]
service = "garden-records.tasks"
version = 1
queries = ["list"]
commands = ["finish"]"#,
            "boolean",
            "queue",
            "DIFFERENT-HOST-ONLY-CANARY",
        );
        let approvals = standalone_contracts(&implicit).unwrap();
        let archive = pack(&implicit, &approvals, &[], &[]).unwrap();
        let equivalent = pack(
            &explicit,
            &standalone_contracts(&explicit).unwrap(),
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(archive, equivalent);
        let checked =
            Verified::verify(&archive.bytes, &archive.digest).unwrap();
        let import = &checked.metadata().imports["tasks"];
        assert_eq!(import.service, "garden-records.tasks");
        assert_eq!(
            import.queries.iter().cloned().collect::<Vec<_>>(),
            ["list"]
        );
        assert_eq!(
            import.commands.iter().cloned().collect::<Vec<_>>(),
            ["finish"]
        );
        let Pin::Available(pin) = &checked.pins()["tasks"] else {
            panic!("missing local schema pin")
        };
        assert_eq!(pin.provider.as_str(), "garden-records");
        let Resolution::Available(approved) = &approvals["tasks"] else {
            panic!("missing approved local service")
        };
        assert_eq!(pin.as_ref(), &approved.public);
        assert_eq!(archive.files, ["src/client.luau", "src/layout.luau"]);
        assert!(
            !archive
                .bytes
                .windows(b"HOST-ONLY-CANARY".len())
                .any(|part| part == b"HOST-ONLY-CANARY")
        );

        for changed in [
            fixture("", "string", "queue", "HOST-ONLY-CANARY"),
            fixture("", "boolean", "online_only", "HOST-ONLY-CANARY"),
        ] {
            assert!(
                pack(&changed, &approvals, &[], &[])
                    .unwrap_err()
                    .contains("local service shape changed")
            );
            let updated = pack(
                &changed,
                &standalone_contracts(&changed).unwrap(),
                &[],
                &[],
            )
            .unwrap();
            assert_ne!(updated.digest, archive.digest);
            assert!(Verified::verify(&updated.bytes, &archive.digest).is_err());
            let updated =
                Verified::verify(&updated.bytes, &updated.digest).unwrap();
            assert_ne!(updated.pins()["tasks"], checked.pins()["tasks"]);
        }
    }

    #[test]
    fn client_bundle_standalone_and_installed_share_the_local_contract() {
        let manifest = |service: &str, version, query: &str, optional| {
            format!(
                r#"name = "layout"
version = "1.0.0"
description = "A layout with local and external service choices"
contract = "src/contract.luau"
[client]
api = 1
[client.imports.selected]
service = "{service}"
version = {version}
queries = ["{query}"]
optional = {optional}
"#
            )
        };
        for service in ["layout.tasks", "provider.tasks"] {
            for version in [1, 2] {
                for query in ["list", "private"] {
                    for optional in [false, true] {
                        let files = Files::from_paths(
                            &[
                                ("heiko.toml".into(), manifest(service, version, query, optional).into_bytes()),
                                ("src/contract.luau".into(), br#"return {
                                    tasks = { version = 1, scope = "project",
                                        row = { title = "string" },
                                        queries = { list = { returns = "rows", limit = 20 } },
                                    },
                                }"#.to_vec()),
                                ("src/client.luau".into(), b"return {}".to_vec()),
                                ("src/plugin.luau".into(), b"return {}".to_vec()),
                            ],
                            PLUGIN,
                        )
                        .unwrap();
                        let (package, exports) =
                            public_exports(&files).unwrap();
                        let provider = PublishedService {
                            provider: PackageId::new("provider"),
                            name: "provider.tasks".into(),
                            schema: exports[0].schema.clone(),
                        };
                        let imports =
                            &files.manifest.client.as_ref().unwrap().imports;
                        let standalone = standalone_contracts(&files);
                        let installed = resolve(
                            &package,
                            &exports,
                            &[provider],
                            &BTreeMap::new(),
                            imports.clone(),
                            &Resolutions::new(),
                        )
                        .map_err(|error| error.to_string());
                        let available =
                            |result: &Result<Resolutions, String>| {
                                result.as_ref().is_ok_and(|resolutions| {
                                    matches!(
                                        resolutions.get("selected"),
                                        Some(Resolution::Available(_))
                                    )
                                })
                            };
                        assert_eq!(
                            available(&installed),
                            version == 1 && query == "list"
                        );
                        if service == "layout.tasks" {
                            assert_eq!(standalone, installed);
                        } else {
                            assert!(!available(&standalone));
                            assert_eq!(standalone.is_ok(), optional);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn client_issue_service_read_only_pin_round_trips_archive_release_and_lock()
    {
        use heiko_ui_client::{
            bundle::{Pin, Verified},
            release::{self, Notice, Release},
        };

        use crate::client_pins::SchemaPins;

        let provider = crate::built_in::files("heiko-issues").unwrap();
        let (_, services) = public_exports(&provider).unwrap();
        let layout = Files::from_paths(
            &[
                (
                    "heiko.toml".into(),
                    br#"name = "layout"
version = "1.0.0"
description = "Read an issue"
[client]
api = 1
[client.imports.issue]
service = "heiko-issues.issue_edit"
version = 1
queries = ["read"]
"#
                    .to_vec(),
                ),
                ("src/client.luau".into(), b"return {}".to_vec()),
            ],
            PLUGIN,
        )
        .unwrap();
        let package = PackageId::new("layout");
        let imports = &layout.manifest.client.as_ref().unwrap().imports;
        let approvals = resolve(
            &package,
            &[],
            &services,
            &BTreeMap::new(),
            imports.clone(),
            &Resolutions::new(),
        )
        .unwrap();
        let Resolution::Available(approved) = &approvals["issue"] else {
            panic!("authorized read must resolve");
        };
        assert!(approved.commands.is_empty());
        let mut broken = provider.public_contract().unwrap().unwrap().schema;
        broken.0.get_mut("issue_edit").unwrap().commands.clear();
        assert!(
            broken.validate().is_err(),
            "the full provider must declare the edit"
        );

        let archive = pack(&layout, &approvals, &[], &[]).unwrap();
        let checked =
            Verified::verify(&archive.bytes, &archive.digest).unwrap();
        let Pin::Available(pin) = &checked.pins()["issue"] else {
            panic!("expected verified pin");
        };
        assert_eq!(pin.as_ref(), &approved.public);
        assert!(pin.commands.is_empty());

        let root = tempfile::tempdir().unwrap();
        let lock = root.path().join("heiko.client.lock.json");
        let pins = SchemaPins::from_resolutions(&approvals);
        pins.save(&lock, imports).unwrap();
        assert_eq!(SchemaPins::load(&lock, imports).unwrap(), pins);

        let services =
            BTreeMap::from([("issue".into(), approved.public.clone())]);
        let grants = release::required_grants(&services);
        assert_eq!(grants.len(), 1);
        assert_eq!(
            grants[0].operation,
            release::Operation::Query("read".into())
        );
        let notice = Notice {
            format: release::FORMAT,
            host: "desk".into(),
            generation: 1u64.try_into().unwrap(),
            package,
            publisher: "owner".into(),
            release: Release::Published {
                digest: archive.digest,
                bytes: archive.bytes.len() as u64,
                api: heiko_ui_client::ApiVersion::V1,
                services,
                grants,
            },
        };
        notice.validate("desk").unwrap();
    }

    #[test]
    fn client_bundle_reader_round_trips_the_real_producer() {
        let files = Files::from_paths(&fixture(), PLUGIN).unwrap();
        let contracts = contracts(&files, 50);
        let asset = "assets/logo.txt".to_owned();
        let packed = pack(
            &files,
            &contracts,
            std::slice::from_ref(&asset),
            &[(asset.clone(), b"Layout logo".to_vec())],
        )
        .unwrap();
        let verified = heiko_ui_client::bundle::Verified::verify(
            &packed.bytes,
            &packed.digest,
        )
        .unwrap();
        assert_eq!(
            packed.bytes,
            include_bytes!(
                "../../../heiko-ui-client/tests/fixtures/client-v1.bundle"
            )
        );
        assert_eq!(
            verified.files().map(|(path, _)| path).collect::<Vec<_>>(),
            packed.files
        );
        assert_eq!(verified.file(&asset), Some(&b"Layout logo"[..]));
    }

    #[test]
    fn client_bundle_digest_covers_the_closure_and_public_pins_only() {
        let paths = fixture();
        let files = Files::from_paths(&paths, PLUGIN).unwrap();
        let contracts_for = contracts(&files, 50);
        let build = |paths: &[(String, Vec<u8>)]| {
            pack(
                &Files::from_paths(paths, PLUGIN).unwrap(),
                &contracts_for,
                &[],
                &[],
            )
            .unwrap()
        };
        let bundle = build(&paths);
        assert_eq!(
            bundle.files,
            ["src/client.luau", "src/one.luau", "src/two.luau"]
        );
        let envelope = String::from_utf8_lossy(&bundle.bytes);
        for marker in [
            "HOST-ONLY-SENTINEL",
            "TEST-HELPER-SENTINEL",
            "README-SENTINEL",
            "PRIVATE-METADATA",
        ] {
            assert!(!envelope.contains(marker));
        }
        let mut reversed = paths.clone();
        reversed.reverse();
        assert_eq!(build(&reversed), bundle);
        for name in &bundle.files {
            let mut changed = paths.clone();
            changed
                .iter_mut()
                .find(|(path, _)| path == name)
                .unwrap()
                .1
                .push(b' ');
            assert_ne!(build(&changed).digest, bundle.digest, "{name}");
        }
        let mut tested = paths;
        tested
            .iter_mut()
            .find(|(path, _)| path == "tests/check.luau")
            .unwrap()
            .1
            .push(b' ');
        assert_ne!(
            Files::from_paths(&tested, PLUGIN).unwrap().digest(),
            files.digest()
        );
        assert_eq!(build(&tested), bundle);
        assert_ne!(
            pack(&files, &contracts(&files, 49), &[], &[])
                .unwrap()
                .digest,
            bundle.digest
        );
    }

    #[test]
    fn client_bundle_digest_rejects_invalid_assets_and_over_budget_envelopes() {
        let files = Files::from_paths(&fixture(), PLUGIN).unwrap();
        let contracts = contracts(&files, 50);
        let asset = "assets/logo.png".to_owned();
        for invalid in [
            "assets/../host.luau",
            "/assets/logo.png",
            "assets//logo.png",
            "assets/./logo.png",
        ] {
            assert!(
                pack(&files, &contracts, &[invalid.into()], &[]).is_err(),
                "{invalid}"
            );
        }
        assert!(
            pack(&files, &contracts, &[asset.clone(), asset.clone()], &[])
                .is_err()
        );
        assert!(
            pack(&files, &contracts, std::slice::from_ref(&asset), &[])
                .is_err()
        );
        assert!(
            pack(
                &files,
                &contracts,
                std::slice::from_ref(&asset),
                &[(asset.clone(), vec![0; MAX_BUNDLE_BYTES])]
            )
            .is_err()
        );
        assert!(
            pack(
                &files,
                &contracts,
                std::slice::from_ref(&asset),
                &[(asset.clone(), vec![0]), (asset.clone(), vec![1])]
            )
            .is_err()
        );
        let asset_sources = [(asset.clone(), vec![0, 1, 2])];
        let bundled = pack(
            &files,
            &contracts,
            std::slice::from_ref(&asset),
            &asset_sources,
        )
        .unwrap();
        assert_eq!(bundled.files[0], asset);
        assert_ne!(
            bundled.digest,
            pack(&files, &contracts, &[], &[]).unwrap().digest
        );
    }

    #[cfg(unix)]
    #[test]
    fn client_bundle_digest_rejects_symlinks_outside_the_package() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("package");
        for (path, bytes) in fixture() {
            let file = folder.join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
        let files = Files::read(&folder, PLUGIN).unwrap();
        let contracts = contracts(&files, 50);
        let outside = tmp.path().join("outside.luau");
        std::fs::write(&outside, "return 'outside'").unwrap();
        std::fs::remove_file(folder.join("src/two.luau")).unwrap();
        std::os::unix::fs::symlink(outside, folder.join("src/two.luau"))
            .unwrap();
        assert!(
            pack_from_directory(&folder, &files, &contracts, &[])
                .unwrap_err()
                .contains("escapes")
        );
    }
}
