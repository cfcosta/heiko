use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ContributionId,
    PackageId,
    binding::{Owner, Registry},
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    contract::ServiceContract,
    plan::Node,
    read::ReadState,
    resolve::{PublishedService, Resolution, Resolutions, resolve},
};
use heiko_ui_client_luau::{
    Phase,
    bundle::{Approval, PageInput, stage_list_page, stage_root},
    list_page::Layout,
};
use serde_json::json;
use sha2::{Digest, Sha256};

const ROOT: &str = r#"
local h = require("heiko")
local first = require("first")
return h.ui.root({
    id = "root",
    render = function()
        return { piece = "text", text = first }
    end
})
"#;
const FIRST: &str = r#"return require([=[second]=])"#;

fn metadata() -> Metadata {
    Metadata {
        package: PackageId::new("bundle-fixture"),
        version: "0.1.0".into(),
        api: ApiVersion::V1,
        entry: "src/client.luau".into(),
        imports: Default::default(),
    }
}

fn archive(
    metadata: &Metadata,
    contracts: &Resolutions,
    sources: &[(&str, &str)],
) -> Vec<u8> {
    fn field(bytes: &mut Vec<u8>, value: &[u8]) {
        bytes.extend((value.len() as u64).to_be_bytes());
        bytes.extend(value);
    }
    let mut bytes = HEADER.to_vec();
    field(&mut bytes, &serde_json::to_vec(metadata).unwrap());
    field(&mut bytes, &serde_json::to_vec(contracts).unwrap());
    field(&mut bytes, &(sources.len() as u64).to_be_bytes());
    for (path, source) in sources {
        field(&mut bytes, path.as_bytes());
        field(&mut bytes, &Sha256::digest(source.as_bytes()));
        field(&mut bytes, source.as_bytes());
    }
    bytes
}

fn verify(
    metadata: &Metadata,
    contracts: &Resolutions,
    sources: &[(&str, &str)],
) -> Verified {
    let bytes = archive(metadata, contracts, sources);
    Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
}

fn boot(entry: &str, rest: &[(&str, &str)]) -> Verified {
    let sources: Vec<_> = std::iter::once(("src/client.luau", entry))
        .chain(rest.iter().copied())
        .collect();
    verify(&metadata(), &Resolutions::new(), &sources)
}

fn root(
    verified: &Verified,
) -> Result<
    (
        heiko_ui_client_luau::root::Root,
        heiko_ui_client_luau::root::Frame,
    ),
    heiko_ui_client_luau::Failure,
> {
    let approval = Approval {
        package: &verified.metadata().package,
        digest: verified.digest(),
        pins: &BTreeMap::new(),
    };
    stage_root(verified, &approval, &json!({}))
}

#[test]
fn client_bundle_load_uses_a_distinct_immutable_source_closure_per_generation()
{
    let source_dir = tempfile::tempdir().unwrap();
    let helper = source_dir.path().join("second.luau");
    let compile = |text: &str| {
        std::fs::write(&helper, format!("return {text:?}")).unwrap();
        let helper = std::fs::read_to_string(&helper).unwrap();
        boot(
            ROOT,
            &[("src/first.luau", FIRST), ("src/second.luau", &helper)],
        )
    };

    let initial = compile("first generation");
    let candidate = compile("second generation");
    std::fs::write(helper, "error('source directory was reopened')").unwrap();
    let (live, old_frame) = root(&initial).unwrap();
    let (replacement, new_frame) = root(&candidate).unwrap();
    let text = |text: &str| Node::Text {
        key: None,
        text: text.to_owned(),
    };
    assert_eq!(old_frame.plan.root(), &text("first generation"));
    assert_eq!(new_frame.plan.root(), &text("second generation"));
    assert!(old_frame.targets.is_empty() && new_frame.targets.is_empty());
    assert_eq!(live.identity(), replacement.identity());
    assert_ne!(initial.digest(), candidate.digest());

    let bad = boot(
        ROOT,
        &[
            ("src/first.luau", FIRST),
            ("src/second.luau", "error('broken generation')"),
        ],
    );
    let failure = root(&bad).err().unwrap();
    assert!(failure.to_string().contains("src/second.luau"), "{failure}");
    assert_eq!(
        live.render(&json!({})).unwrap().plan.root(),
        &text("first generation")
    );

    let wrong_approval = Approval {
        package: &candidate.metadata().package,
        digest: initial.digest(),
        pins: &BTreeMap::new(),
    };
    let error = stage_root(&candidate, &wrong_approval, &json!({}))
        .err()
        .unwrap();
    assert!(error.message.contains("activation approval"));
}

#[test]
fn client_bundle_load_rejects_incorrect_closures_sdk_and_effects_before_activation()
 {
    let marker = tempfile::tempdir().unwrap();
    let path = marker.path().join("unexpected");
    let cases: &[(&str, &[(&str, &str)], &str, &str)] = &[
        (
            "return require('unknown')",
            &[],
            "src/unknown.luau",
            "absent",
        ),
        (
            "return require('plugin')",
            &[("src/plugin.luau", "return {}")],
            "src/plugin.luau",
            "reserved",
        ),
        (
            "return require('markdown')",
            &[("assets/markdown.luau", "return {}")],
            "src/markdown.luau",
            "absent",
        ),
        (
            "return require('first')",
            &[("src/first.luau", "return require('client')")],
            "src/client.luau",
            "cycle",
        ),
        (
            "local name = 'first'; return require(name)",
            &[("src/first.luau", "return {}")],
            "src/client.luau",
            "literal module name",
        ),
        (
            "return {}",
            &[("src/first.luau", "return {}")],
            "src/first.luau",
            "outside the client",
        ),
        (
            "local h = require('heiko'); return h.ui.missing({})",
            &[],
            "src/client.luau",
            "nil",
        ),
        (
            "local h = require('heiko'); return h.ui.root({id='root', render=function() error('failing draw') end})",
            &[],
            "src/client.luau",
            "failing draw",
        ),
    ];
    for (entry, rest, source, message) in cases {
        let error = root(&boot(entry, rest))
            .err()
            .expect("the candidate must fail");
        assert!(
            error.to_string().contains(source)
                && error.message.contains(message),
            "{error}"
        );
    }
    let source = format!("return io.open({:?}, 'w')", path.to_string_lossy());
    let failure = root(&boot(&source, &[])).err().unwrap();
    assert_eq!(failure.phase, Phase::Load);
    assert!(failure.to_string().contains("src/client.luau"));
    assert!(!path.exists());
    let invalid = archive(
        &metadata(),
        &Resolutions::new(),
        &[
            ("src/client.luau", ROOT),
            ("tests/helper.luau", "return {}"),
        ],
    );
    assert!(
        Verified::verify(&invalid, &bundle_digest(&invalid))
            .unwrap_err()
            .contains("tests/helper.luau")
    );
}

#[test]
fn client_bundle_load_checks_service_grants_without_starting_a_query_or_command()
 {
    let mut metadata = metadata();
    metadata.imports = serde_json::from_value(json!({
        "tasks": {"service":"tracker.tasks","version":1,"queries":["list"],"commands":["finish"]}
    })).unwrap();
    let schema = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row","offline":"queue"}}}}"#).unwrap();
    let contracts = resolve(
        &metadata.package,
        &[],
        &[PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".into(),
            schema: schema.0["tasks"].clone(),
        }],
        &BTreeMap::new(),
        metadata.imports.clone(),
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &contracts["tasks"] else {
        panic!("contract did not resolve")
    };
    let pins = BTreeMap::from([("tasks".to_owned(), pin.public.clone())]);
    let source = r#"
local h = require('heiko')
return h.ui.project_page({ id = 'list', title = 'Verified tasks',
    body = h.services.tasks.list():each(function(row)
        return { piece = 'text', text = row.title }
    end)
})
"#;
    let first = verify(&metadata, &contracts, &[("src/client.luau", source)]);
    let owner = Owner {
        window: 1,
        surface: "ready".into(),
        package: metadata.package.clone(),
        contribution: ContributionId::new("list"),
        project: Some("project".into()),
    };
    let mut registry = Registry::<()>::default();
    let mount = registry.mount(owner.clone()).unwrap();
    let input = || PageInput {
        mount,
        owner: &owner,
        host: "host",
        principal: "pairing",
        project: "project",
        read: &ReadState::Loading,
        layout: Layout::Stack,
    };
    let approval = Approval {
        package: &metadata.package,
        digest: first.digest(),
        pins: &pins,
    };
    let (_, frame) = stage_list_page(&first, &approval, input()).unwrap();
    assert!(frame.targets.is_empty());
    assert!(frame.bindings.is_empty());
    let output = serde_json::to_string(frame.plan.root()).unwrap();
    assert!(
        output.contains("Verified tasks") && output.contains("Loading records")
    );

    let denied = Approval {
        pins: &BTreeMap::new(),
        ..approval
    };
    let error = stage_list_page(&first, &denied, input()).err().unwrap();
    assert!(error.message.contains("activation grants"));
    let triggering = source.replace(
        "return h.ui.project_page",
        "h.services.tasks.finish({title = 'forged'})\nreturn h.ui.project_page",
    );
    let stage =
        verify(&metadata, &contracts, &[("src/client.luau", &triggering)]);
    let approved = Approval {
        digest: stage.digest(),
        ..approval
    };
    let error = stage_list_page(&stage, &approved, input()).err().unwrap();
    assert!(
        error.message.contains("current page row")
            && error.to_string().contains("src/client.luau"),
        "{error}"
    );
}
