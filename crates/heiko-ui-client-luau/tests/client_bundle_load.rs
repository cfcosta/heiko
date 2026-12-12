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
fn client_bundle_load_checks_service_grants_and_client_multi_contribution_from_the_same_archive()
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

    let mix = format!(
        r#"{}
return h.ui.contributions({{
    page,
    h.ui.run_status {{ id = "linked", render = function() return h.ui.status_line("Ready") end }},
    h.ui.root {{ id = "root", render = function() return h.ui.text("Mixed root") end }},
    h.ui.replace.composer {{ id = "wrap", render = function(_, base) return base end }},
}})
"#,
        source.replace(
            "return h.ui.project_page",
            "local page = h.ui.project_page"
        )
    );
    let mix = verify(&metadata, &contracts, &[("src/client.luau", &mix)]);
    let mixed_approval = Approval {
        digest: mix.digest(),
        ..approval
    };
    let collection = heiko_ui_client_luau::bundle::load_contributions(
        &mix,
        &mixed_approval,
        &heiko_ui_client_luau::Cancellation::default(),
    )
    .unwrap();
    assert_eq!(collection.contributions().len(), 4);
    let (_, root) = stage_root(&mix, &mixed_approval, &json!({})).unwrap();
    assert!(
        matches!(root.plan.root(), Node::Text { text, .. } if text == "Mixed root")
    );
    let (_, page) = stage_list_page(&mix, &mixed_approval, input()).unwrap();
    assert!(
        serde_json::to_string(page.plan.root())
            .unwrap()
            .contains("Verified tasks")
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

fn installed_component(
    source: &str,
    key: &str,
    generation: u64,
    previous: Option<&heiko_ui_client_luau::component::Checkpoint>,
) -> Result<
    heiko_ui_client_luau::component::Component,
    heiko_ui_client_luau::Failure,
> {
    use heiko_ui_client::plan::NodeKey;
    use heiko_ui_client_luau::{
        Cancellation,
        bundle::stage_component,
        component::Installation,
    };

    let verified = boot(source, &[]);
    let approval = Approval {
        package: &verified.metadata().package,
        digest: verified.digest(),
        pins: &BTreeMap::new(),
    };
    stage_component(
        &verified,
        &approval,
        json!({"private_draft": "must not leak to migration"}),
        &json!({"secret": "native input"}),
        Installation {
            instance: NodeKey(key.into()),
            generation: generation.try_into().unwrap(),
        },
        previous,
        &Cancellation::default(),
    )
}

const MODEL_V1: &str = r#"
return {
    schema_version = 1,
    init = function() return { filter = "all", selection = "initial" } end,
    view = function(model)
        return { piece = "text", text = model.filter .. ":" .. model.selection }
    end,
    update = function(_, event)
        return { filter = event.filter, selection = event.selection }
    end,
}
"#;

const MODEL_V2: &str = r#"
return {
    schema_version = 2,
    init = function() return { category = "fresh", selection = "initial", migrations = 0 } end,
    view = function(model)
        return { piece = "text", text = model.category .. ":" .. model.selection }
    end,
    update = function(model) return model end,
    migrate = function(old, version)
        assert(version == 1 and table.isfrozen(old))
        assert(old.secret == nil and old.private_draft == nil and old.pending == nil)
        assert(require("heiko").store == nil)
        return { category = old.filter, selection = old.selection, migrations = (old.migrations or 0) + 1 }
    end,
}
"#;

fn remember(
    a: &mut heiko_ui_client_luau::component::Component,
    filter: &str,
    selection: &str,
) {
    let effects = a
        .activate(
            &json!({"filter": filter, "selection": selection}),
            &json!({}),
            &heiko_ui_client_luau::Cancellation::default(),
        )
        .unwrap();
    assert!(effects.is_empty());
}

#[test]
fn client_model_migration_reloads_distinct_keys_and_restores_only_private_state()
 {
    use heiko_ui_client::plan::NodeKey;
    use heiko_ui_client_luau::{
        Cancellation,
        Program,
        component::{Checkpoint, Component, Installation},
    };

    let cancel = Cancellation::default();
    let mut left = installed_component(MODEL_V1, "left", 4, None).unwrap();
    let mut right = installed_component(MODEL_V1, "right", 4, None).unwrap();
    remember(&mut left, "open", "ISS-5");
    remember(&mut right, "closed", "ISS-8");

    let checkpoints = [
        ("left", left.checkpoint().unwrap()),
        ("right", right.checkpoint().unwrap()),
    ];
    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("private-component.json");
    std::fs::write(&file, serde_json::to_vec(&checkpoints).unwrap()).unwrap();
    let decoded: BTreeMap<String, Checkpoint> =
        serde_json::from_slice::<Vec<(String, Checkpoint)>>(
            &std::fs::read(file).unwrap(),
        )
        .unwrap()
        .into_iter()
        .collect();

    let preview = Program::v1(
        PackageId::new("bundle-fixture"),
        BTreeMap::from([("client".into(), MODEL_V2.into())]),
    );
    left.reload(preview, 5u64.try_into().unwrap(), &json!({}), &cancel)
        .unwrap();
    assert_eq!(
        left.frame().model,
        json!({"category":"open","selection":"ISS-5","migrations":1})
    );

    // Window order changes. Each installed child takes only its own checkpoint.
    for (key, filter, selection) in
        [("right", "closed", "ISS-8"), ("left", "open", "ISS-5")]
    {
        let next =
            installed_component(MODEL_V2, key, 5, Some(&decoded[key])).unwrap();
        let expected = json!({"category": filter, "selection": selection, "migrations": 1});
        assert_eq!(next.frame().model, expected);
        let wire = serde_json::to_vec(&next.checkpoint().unwrap()).unwrap();
        assert!(!String::from_utf8_lossy(&wire).contains("must not leak"));
        let from_disk = serde_json::from_slice::<Checkpoint>(&wire).unwrap();
        let restored =
            installed_component(MODEL_V2, key, 5, Some(&from_disk)).unwrap();
        assert_eq!(
            restored.frame().model,
            expected,
            "reopen must not migrate again"
        );
    }

    let reset =
        MODEL_V2.split("    migrate = ").next().unwrap().to_owned() + "}";
    let fresh =
        installed_component(&reset, "left", 5, Some(&decoded["left"])).unwrap();
    let empty =
        json!({"category":"fresh","selection":"initial","migrations":0});
    assert_eq!(fresh.frame().model, empty);
    let not_the_instance =
        installed_component(MODEL_V2, "new-key", 5, Some(&decoded["left"]))
            .unwrap();
    assert_eq!(not_the_instance.frame().model, empty);
    let foreign = Component::install(
        Program::v1(
            PackageId::new("different-package"),
            BTreeMap::from([("client".into(), MODEL_V2.into())]),
        ),
        "client".into(),
        json!({}),
        &json!({}),
        Installation {
            instance: NodeKey("left".into()),
            generation: 5u64.try_into().unwrap(),
        },
        Some(&decoded["left"]),
        &cancel,
    )
    .unwrap();
    assert_eq!(foreign.frame().model, empty);
}

#[test]
fn client_model_migration_refuses_failed_effectful_oversized_and_stale_candidates()
 {
    use heiko_ui_client_luau::{Cancellation, Program};

    let mut active = installed_component(MODEL_V1, "left", 4, None).unwrap();
    remember(&mut active, "open", "ISS-5");
    let before = active.checkpoint().unwrap();
    let frame = active.frame().clone();
    let candidate = |code: &str| {
        Program::v1(
            PackageId::new("bundle-fixture"),
            BTreeMap::from([("client".into(), code.into())]),
        )
    };
    let from = r#"return { category = old.filter, selection = old.selection, migrations = (old.migrations or 0) + 1 }"#;
    for (code, phase, message) in [
        (
            "error('migration failed')",
            Phase::Migrate,
            "migration failed",
        ),
        ("while true do end", Phase::Migrate, ""),
        (
            "return string.rep('x', 220000)",
            Phase::Migrate,
            "byte limit",
        ),
        (
            "return old, {{intent='emit',name='mutate',args={}}}",
            Phase::Migrate,
            "only the private model",
        ),
        (
            "return require('heiko').store.put('private','mutated')",
            Phase::Migrate,
            "",
        ),
        ("return { category = nil, selection = 12 }", Phase::View, ""),
    ] {
        let altered = MODEL_V2.replace(from, code);
        assert_ne!(altered, MODEL_V2);
        let failure = active
            .reload(
                candidate(&altered),
                5u64.try_into().unwrap(),
                &json!({}),
                &Cancellation::default(),
            )
            .unwrap_err();
        assert_eq!(failure.phase, phase, "{failure}");
        assert!(failure.message.contains(message), "{failure}");
        if code == "while true do end" {
            use heiko_ui_client_luau::FailureKind;
            assert!(
                matches!(
                    failure.kind,
                    FailureKind::Instructions | FailureKind::Elapsed
                ),
                "{failure}"
            );
        }
        assert_eq!(active.checkpoint().unwrap(), before);
        assert_eq!(active.frame(), &frame);
    }
    let stale = active
        .reload(
            candidate(MODEL_V2),
            4u64.try_into().unwrap(),
            &json!({}),
            &Cancellation::default(),
        )
        .unwrap_err();
    assert!(stale.message.contains("stale"));
    let restored =
        installed_component(MODEL_V1, "left", 4, Some(&before)).unwrap();
    assert_eq!(restored.frame(), &frame);
    remember(&mut active, "after", "ISS-12");
    assert_eq!(active.frame().model["filter"], "after");
}
