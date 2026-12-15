//! Stages verified client archives using locally approved inputs.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::{Arc, OnceLock, RwLock},
};

use heiko_ui_client::{
    PackageId,
    binding::MountId,
    bundle::{Pin, Verified, module_name},
    resolve::PublicPin,
};
use serde_json::Value;

use crate::{
    Cancellation,
    Failure,
    Phase,
    Program,
    contributions::Collection,
    imports::{import_sites_with_parser, new_parser},
    root,
};

/// The selected digest and grants from the local activation policy.
pub struct Approval<'a> {
    pub package: &'a PackageId,
    pub digest: &'a str,
    pub pins: &'a BTreeMap<String, PublicPin>,
}

pub fn load_contributions(
    verified: &Verified,
    approval: &Approval<'_>,
    cancel: &Cancellation,
) -> Result<Collection, Failure> {
    let (program, module) = program(verified, approval)?;
    Collection::load(program, module, approval.pins.clone(), cancel)
}

/// Loads contributions from a trusted, SHA-256-verified client bundle without
/// running the `tree-sitter-luau` static import-graph AST pass.
pub fn load_contributions_trusted(
    verified: &Verified,
    approval: &Approval<'_>,
    cancel: &Cancellation,
) -> Result<Collection, Failure> {
    let (program, module) = program_trusted(verified, approval)?;
    Collection::load(program, module, approval.pins.clone(), cancel)
}

pub fn stage_root(
    verified: &Verified,
    approval: &Approval<'_>,
    view: &Value,
) -> Result<(root::Root, root::Frame), Failure> {
    stage_root_with_children(verified, approval, view, &BTreeMap::new())
}

pub fn stage_root_with_children(
    verified: &Verified,
    approval: &Approval<'_>,
    view: &Value,
    children: &BTreeMap<String, MountId>,
) -> Result<(root::Root, root::Frame), Failure> {
    let collection =
        load_contributions(verified, approval, &Cancellation::default())?;
    stage_root_from_collection(collection, view, children)
}

pub fn stage_root_from_collection<V: root::WindowView>(
    collection: Collection,
    view: &V,
    children: &BTreeMap<String, MountId>,
) -> Result<(root::Root, root::Frame), Failure> {
    let root = root::Root::from_collection(collection, None)?;
    let frame = root.render_with_children(view, children)?;
    Ok((root, frame))
}

fn check_approval<'a>(
    verified: &'a Verified,
    approval: &Approval<'_>,
) -> Result<&'a str, Failure> {
    let metadata = verified.metadata();
    if metadata.package != *approval.package
        || verified.digest() != approval.digest
    {
        return Err(failure(
            verified,
            &metadata.entry,
            "client bundle does not match its activation approval",
        ));
    }
    let available =
        verified.pins().iter().filter_map(|(alias, pin)| match pin {
            Pin::Available(pin) => Some((alias, pin.as_ref())),
            Pin::OptionalUnavailable(_) => None,
        });
    if !available.eq(approval.pins.iter()) {
        return Err(failure(
            verified,
            &metadata.entry,
            "client bundle pins do not match its activation grants",
        ));
    }
    let entry = module_name(&metadata.entry).ok_or_else(|| {
        failure(
            verified,
            &metadata.entry,
            "client bundle entry path is not a valid client module",
        )
    })?;
    if !crate::client_module_name(entry) {
        return Err(failure(
            verified,
            &metadata.entry,
            "module name is reserved outside the client role",
        ));
    }
    Ok(entry)
}

fn program(
    verified: &Verified,
    approval: &Approval<'_>,
) -> Result<(Program, String), Failure> {
    let metadata = verified.metadata();
    let entry = check_approval(verified, approval)?;
    let mut parser = new_parser()
        .map_err(|message| failure(verified, &metadata.entry, message))?;
    let mut modules = BTreeMap::new();
    visit(
        verified,
        entry,
        &mut parser,
        &mut BTreeSet::new(),
        &mut modules,
    )?;
    for (file, _) in verified.files() {
        if let Some(name) = module_name(file)
            && !modules.contains_key(name)
        {
            return Err(failure(
                verified,
                file,
                "module is outside the client entry's import graph",
            ));
        }
    }
    Ok((
        Program::v1_with_bytecode(
            metadata.package.clone(),
            modules,
            bundle_bytecode_cache(verified.digest()),
        ),
        entry.to_owned(),
    ))
}

fn program_trusted(
    verified: &Verified,
    approval: &Approval<'_>,
) -> Result<(Program, String), Failure> {
    let metadata = verified.metadata();
    let entry = check_approval(verified, approval)?;
    let mut modules = BTreeMap::new();
    for (file, bytes) in verified.files() {
        let Some(name) = module_name(file) else {
            continue;
        };
        if !crate::client_module_name(name) {
            return Err(failure(
                verified,
                file,
                "module name is reserved outside the client role",
            ));
        }
        let source = std::str::from_utf8(bytes).map_err(|_| {
            failure(verified, file, "client module source is not valid UTF-8")
        })?;
        modules.insert(name.to_owned(), source.to_owned());
    }
    if !modules.contains_key(entry) {
        return Err(failure(
            verified,
            &metadata.entry,
            "module is absent from the verified client bundle",
        ));
    }
    Ok((
        Program::v1_with_bytecode(
            metadata.package.clone(),
            modules,
            bundle_bytecode_cache(verified.digest()),
        ),
        entry.to_owned(),
    ))
}

/// Maximum number of distinct verified bundle digests kept in the bytecode cache.
const MAX_CACHED_BUNDLES: usize = 64;

fn bundle_bytecode_cache(digest: &str) -> Arc<crate::bytecode::BytecodeCache> {
    static CACHE: OnceLock<
        RwLock<HashMap<String, Arc<crate::bytecode::BytecodeCache>>>,
    > = OnceLock::new();
    let cache = CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Some(existing) = cache
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(digest)
        .cloned()
    {
        return existing;
    }
    let mut map = cache.write().unwrap_or_else(|e| e.into_inner());
    if map.len() >= MAX_CACHED_BUNDLES && !map.contains_key(digest) {
        map.clear();
    }
    Arc::clone(map.entry(digest.to_owned()).or_insert_with(|| {
        Arc::new(crate::bytecode::BytecodeCache::with_v1_sdk())
    }))
}

fn visit(
    verified: &Verified,
    name: &str,
    parser: &mut tree_sitter::Parser,
    active: &mut BTreeSet<String>,
    modules: &mut BTreeMap<String, String>,
) -> Result<(), Failure> {
    let path = format!("src/{name}.luau");
    let error = |message| failure(verified, &path, message);
    if modules.contains_key(name) {
        return Ok(());
    }
    if !crate::client_module_name(name) {
        return Err(error("module name is reserved outside the client role"));
    }
    if active.len() >= 128 {
        return Err(error("import chain exceeds 128 entries"));
    }
    if !active.insert(name.to_owned()) {
        return Err(error("client import cycle"));
    }
    let source = verified.file(&path).ok_or_else(|| {
        error("module is absent from the verified client bundle")
    })?;
    let source = std::str::from_utf8(source).expect("verified client source");
    let imports = import_sites_with_parser(parser, source)
        .map_err(|message| failure(verified, &path, message))?;
    for import in imports {
        if import.name != "heiko" {
            visit(verified, &import.name, parser, active, modules).map_err(
                |mut error| {
                    error.message = format!(
                        "{path} imports {:?}: {}",
                        import.name, error.message
                    );
                    error
                },
            )?;
        }
    }
    active.remove(name);
    modules.insert(name.to_owned(), source.to_owned());
    Ok(())
}

fn failure(
    verified: &Verified,
    source: &str,
    message: impl Into<String>,
) -> Failure {
    Failure::runtime(
        verified.metadata().package.clone(),
        source,
        Phase::Load,
        message,
    )
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use heiko_ui_client::{
        ApiVersion,
        bundle::{HEADER, Metadata, bundle_digest},
        contract::Scope,
        resolve::Resolutions,
    };
    use sha2::{Digest, Sha256};

    use super::*;

    fn verified_bundle(sources: &[(&str, &str)]) -> Verified {
        fn field(bytes: &mut Vec<u8>, value: &[u8]) {
            bytes.extend((value.len() as u64).to_be_bytes());
            bytes.extend(value);
        }
        let metadata = Metadata {
            package: PackageId::new("trusted-fixture"),
            version: "0.1.0".into(),
            api: ApiVersion::V1,
            entry: "src/client.luau".into(),
            imports: Default::default(),
        };
        let mut bytes = HEADER.to_vec();
        field(&mut bytes, &serde_json::to_vec(&metadata).unwrap());
        field(
            &mut bytes,
            &serde_json::to_vec(&Resolutions::new()).unwrap(),
        );
        field(&mut bytes, &(sources.len() as u64).to_be_bytes());
        for (path, source) in sources {
            field(&mut bytes, path.as_bytes());
            field(&mut bytes, &Sha256::digest(source.as_bytes()));
            field(&mut bytes, source.as_bytes());
        }
        Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
    }

    #[test]
    fn load_contributions_trusted_loads_valid_bundle_and_enforces_checks() {
        let entry = r#"
local h = require("heiko")
local helper = require("helper")
return h.ui.root({
    id = "root",
    render = function()
        return { piece = "text", text = helper }
    end,
})
"#;
        let verified = verified_bundle(&[
            ("src/client.luau", entry),
            ("src/helper.luau", "return 'ready'"),
        ]);
        let pins = BTreeMap::new();
        let approval = Approval {
            package: &verified.metadata().package,
            digest: verified.digest(),
            pins: &pins,
        };
        let collection = load_contributions_trusted(
            &verified,
            &approval,
            &Cancellation::default(),
        )
        .unwrap();
        let (_, frame) = stage_root_from_collection(
            collection,
            &serde_json::json!({}),
            &BTreeMap::new(),
        )
        .unwrap();
        assert!(format!("{:?}", frame.plan.root()).contains("ready"));

        let wrong_package = PackageId::new("other-pkg");
        assert!(
            load_contributions_trusted(
                &verified,
                &Approval {
                    package: &wrong_package,
                    digest: verified.digest(),
                    pins: &pins,
                },
                &Cancellation::default(),
            )
            .is_err()
        );

        assert!(
            load_contributions_trusted(
                &verified,
                &Approval {
                    package: &verified.metadata().package,
                    digest: "0000",
                    pins: &pins,
                },
                &Cancellation::default(),
            )
            .is_err()
        );

        let mut extra_pins = BTreeMap::new();
        extra_pins.insert(
            "svc".to_owned(),
            PublicPin {
                provider: PackageId::new("prov"),
                name: "svc".to_owned(),
                version: NonZeroU32::new(1).unwrap(),
                scope: Scope::Project,
                row: BTreeMap::new(),
                queries: BTreeMap::new(),
                commands: BTreeMap::new(),
                fingerprint: "deadbeef".to_owned(),
            },
        );
        assert!(
            load_contributions_trusted(
                &verified,
                &Approval {
                    package: &verified.metadata().package,
                    digest: verified.digest(),
                    pins: &extra_pins,
                },
                &Cancellation::default(),
            )
            .is_err()
        );
    }

    #[test]
    fn load_contributions_trusted_rejects_reserved_client_module_names() {
        let verified = verified_bundle(&[
            ("src/client.luau", "return {}"),
            ("src/plugin.luau", "return {}"),
        ]);
        let pins = BTreeMap::new();
        let err = match load_contributions_trusted(
            &verified,
            &Approval {
                package: &verified.metadata().package,
                digest: verified.digest(),
                pins: &pins,
            },
            &Cancellation::default(),
        ) {
            Ok(_) => panic!("expected reserved module name error"),
            Err(err) => err,
        };
        assert!(err.message.contains("reserved"), "{err:?}");
    }

    #[test]
    fn bundle_bytecode_cache_is_shared_across_loads_of_same_verified_bundle() {
        let entry = r#"
local h = require("heiko")
local helper = require("helper")
return h.ui.root({
    id = "root",
    render = function()
        return { piece = "text", text = helper }
    end,
})
"#;
        let verified = verified_bundle(&[
            ("src/client.luau", entry),
            ("src/helper.luau", "return 'cached-bundle'"),
        ]);
        let pins = BTreeMap::new();
        let approval = Approval {
            package: &verified.metadata().package,
            digest: verified.digest(),
            pins: &pins,
        };
        let first = load_contributions_trusted(
            &verified,
            &approval,
            &Cancellation::default(),
        )
        .unwrap();
        let second =
            load_contributions(&verified, &approval, &Cancellation::default())
                .unwrap();
        assert!(Arc::ptr_eq(
            &first.program().bytecode,
            &second.program().bytecode
        ));
        let client_bc = first
            .program()
            .bytecode
            .cached_module("client")
            .expect("client bytecode cached");
        assert!(Arc::ptr_eq(
            &client_bc,
            &second
                .program()
                .bytecode
                .cached_module("client")
                .expect("shared client bytecode")
        ));
    }
}
