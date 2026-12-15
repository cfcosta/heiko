use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    PackageId,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    plan::Node,
    resolve::Resolutions,
};
use heiko_ui_client_luau::{
    Phase,
    bundle::{Approval, stage_root},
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
    type RejectionCase<'a> =
        (&'a str, &'a [(&'a str, &'a str)], &'a str, &'a str);
    let cases: &[RejectionCase<'_>] = &[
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
