use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::{
    ApiVersion,
    PackageId,
    contract::ServiceContract,
    release::{
        CATALOG_KEY,
        FORMAT,
        MAX_NOTICE_BYTES,
        Notice,
        Release,
        required_grants,
    },
    resolve::{Resolution, exported_services, resolve},
};
use heiko_ui_plugin::PluginValue;

use super::*;
use crate::{
    catalog::{CheckoutStatus, PluginInfo, Project, Repo, SlotInfo, StoreInfo},
    phones::PhoneUp,
    workspace::headless::HeadlessWorkspace,
};

// Frozen catalog shape from before the release notice.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
struct LegacyCatalog {
    pub agent: String,
    pub agent_source: Option<String>,
    pub plugins: Vec<PluginInfo>,
    #[serde(default)]
    pub projects: Vec<Project>,
    pub repos: Vec<Repo>,
    pub open_projects: Vec<ProjectId>,
    pub closed_runs: Vec<heiko_agent::tool::RunId>,
    pub store: StoreInfo,
    pub pull_requests: bool,
    #[serde(default)]
    pub forge: Option<String>,
    #[serde(default)]
    pub person: String,
    #[serde(default)]
    pub slots: Vec<SlotInfo>,
    pub checkout: CheckoutStatus,
    pub update: Option<String>,
    pub models: crate::models::Models,
    #[serde(default)]
    pub plugin_data: std::collections::BTreeMap<String, PluginValue>,
    #[serde(default)]
    pub plugin_settings: std::collections::BTreeMap<String, PluginValue>,
    #[serde(default)]
    pub project_plugin_settings: std::collections::BTreeMap<
        String,
        std::collections::BTreeMap<String, PluginValue>,
    >,
    #[serde(default)]
    pub jobs: Vec<heiko_ui_plugin::JobInfo>,
}

fn released(host: ReplicaId) -> Notice {
    let package = PackageId::new("layout");
    let contract = ServiceContract::parse_json(
        r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":50}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
    ).unwrap();
    let pins = resolve(
        &package,
        &exported_services(&package, &contract),
        &[],
        &BTreeMap::new(),
        [],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(tasks) = &pins["tasks"] else {
        panic!("fixture service is available");
    };
    let services = BTreeMap::from([("tasks".into(), tasks.public.clone())]);
    let grants = required_grants(&services);
    assert_eq!(grants.len(), 2);
    Notice {
        format: FORMAT,
        host: host.to_string(),
        generation: 1.try_into().unwrap(),
        package,
        publisher: "owner".into(),
        release: Release::Published {
            digest: "12".repeat(32),
            bytes: 512,
            api: ApiVersion::V1,
            services,
            grants,
        },
    }
}

fn repair(device: &mut HeadlessWorkspace, synced: &Synced, generation: u64) {
    let merkle = ClassBMerkle::from_synced(synced, &BTreeMap::new());
    let root = merkle.root_digest(&synced.crdt, &DotContext::new());
    let mut pending = device.reconcile_heartbeat(generation, &root);
    for _ in 0..32 {
        if pending.is_empty() {
            assert_eq!(device.root_digest(), root);
            return;
        }
        pending = pending
            .into_iter()
            .flat_map(|up| match up {
                PhoneUp::MerkleProbe {
                    domain,
                    target_root,
                    prefixes,
                    ..
                } => {
                    let answers = merkle.answer_probe(domain, &prefixes);
                    device
                        .apply_merkle_reply(
                            generation,
                            domain,
                            target_root,
                            &answers,
                            2,
                        )
                        .ups
                }
                PhoneUp::MerkleFetch {
                    domain,
                    target_root,
                    keys,
                    ..
                } => {
                    let (entries, deleted) = merkle.answer_fetch(domain, &keys);
                    device
                        .apply_merkle_put(
                            generation,
                            domain,
                            target_root,
                            entries,
                            &[],
                            &deleted,
                            2,
                        )
                        .ups
                }
                other => panic!("unexpected repair request {other:?}"),
            })
            .collect();
    }
    panic!("catalog did not converge");
}

#[test]
fn client_release_descriptor_reaches_live_repaired_and_offline_replicas() {
    let host = ReplicaId::from_bytes([1; 16]);
    let notice = released(host);
    let mut synced = Synced::default();
    synced.catalog.agent = "coder".into();
    let mut live = HeadlessWorkspace::new(ReplicaId::from_bytes([2; 16]));
    let mut offline = HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]));
    live.bind_client_release_host(Some(host));
    offline.bind_client_release_host(Some(host));
    for entry in [None, Some(notice.clone())] {
        synced
            .catalog
            .set_client_release(&host.to_string(), entry.clone());
        let bytes = canonical::encode(&synced.catalog).unwrap();
        let legacy: LegacyCatalog = canonical::decode(&bytes).unwrap();
        let legacy_bytes = canonical::encode(&legacy).unwrap();
        let mut reconstructed = synced.clone();
        reconstructed.catalog = canonical::decode(&legacy_bytes).unwrap();
        let original = ClassBMerkle::from_synced(&synced, &BTreeMap::new());
        let rebuilt =
            ClassBMerkle::from_synced(&reconstructed, &BTreeMap::new());
        assert_eq!(bytes, legacy_bytes);
        assert_eq!(
            original.root_digest(&synced.crdt, &DotContext::new()),
            rebuilt.root_digest(&synced.crdt, &DotContext::new()),
        );
        let update = HostUpdate::catalog(synced.catalog.clone())
            .for_phones()
            .unwrap();
        let wire = canonical::encode_wire(&update).unwrap();
        live.apply(&canonical::decode(&wire).unwrap(), 1);
        if entry.is_none() {
            offline.apply(&update, 1);
        }
        assert_eq!(live.client_release(), entry.as_ref());
    }

    assert!(offline.client_release().is_none());
    repair(&mut offline, &synced, 2);
    assert_eq!(offline.client_release(), Some(&notice));
    let mut withdrawn = notice;
    withdrawn.generation = 2.try_into().unwrap();
    withdrawn.release = Release::Withdrawn;
    synced
        .catalog
        .set_client_release(&host.to_string(), Some(withdrawn.clone()));
    repair(&mut offline, &synced, 3);
    live.apply(&HostUpdate::catalog(synced.catalog.clone()), 3);
    assert_eq!(offline.client_release(), live.client_release());
    assert_eq!(offline.client_release(), Some(&withdrawn));

    synced.catalog.set_client_release(&host.to_string(), None);
    repair(&mut offline, &synced, 4);
    let dir = tempfile::tempdir().unwrap();
    offline.persisted_replica().store(dir.path()).unwrap();
    let replica = PersistedReplica::load(dir.path()).unwrap();
    assert_eq!(
        replica.root_digest(&DotContext::new()),
        offline.root_digest()
    );
    let mut reopened = HeadlessWorkspace::new(ReplicaId::from_bytes([4; 16]));
    reopened.bind_client_release_host(Some(host));
    reopened.restore_replica(replica.clone(), 4);
    assert_eq!(reopened.client_release(), Some(&withdrawn));
    reopened.bind_client_release_host(Some(ReplicaId::from_bytes([9; 16])));
    reopened.restore_replica(replica, 4);
    assert_eq!(reopened.client_release(), None);
}

#[hegel::test(test_cases = 48)]
fn client_release_descriptor_invalid_catalogs_preserve_withdrawal(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let host = ReplicaId::from_bytes([5; 16]);
    let published = released(host);
    let mut revoked = published.clone();
    revoked.generation = 10.try_into().unwrap();
    revoked.release = Release::Withdrawn;
    let mut catalog = Catalog::default();
    let mut workspace = HeadlessWorkspace::new(ReplicaId::from_bytes([6; 16]));
    workspace.bind_client_release_host(Some(host));
    catalog.set_client_release(&host.to_string(), Some(revoked.clone()));
    workspace.apply(&HostUpdate::catalog(catalog.clone()), 1);
    let mut forged = published.clone();
    forged.host = ReplicaId::from_bytes([7; 16]).to_string();
    forged.generation = 20.try_into().unwrap();
    let mut conflicting = published.clone();
    conflicting.generation = revoked.generation;
    let mut invalid_api = serde_json::to_value(&forged).unwrap();
    invalid_api["host"] = host.to_string().into();
    invalid_api["release"]["api"] = 999.into();
    let mut wrong_digest = serde_json::to_value(&forged).unwrap();
    wrong_digest["host"] = host.to_string().into();
    wrong_digest["release"]["digest"] = "/a/private/path".into();
    let mut wrong_pin = serde_json::to_value(&forged).unwrap();
    wrong_pin["host"] = host.to_string().into();
    wrong_pin["release"]["services"]["tasks"]["fingerprint"] = "wrong".into();
    let mut wrong_grant = serde_json::to_value(&forged).unwrap();
    wrong_grant["host"] = host.to_string().into();
    wrong_grant["release"]["grants"] = serde_json::json!([]);
    let mut candidates = [
        None,
        Some(serde_json::to_string(&published).unwrap()),
        Some(serde_json::to_string(&forged).unwrap()),
        Some(serde_json::to_string(&conflicting).unwrap()),
        Some(invalid_api.to_string()),
        Some(wrong_digest.to_string()),
        Some(wrong_pin.to_string()),
        Some(wrong_grant.to_string()),
        Some("{".into()),
        Some(" ".repeat(MAX_NOTICE_BYTES + 1)),
    ];
    for last in (1..candidates.len()).rev() {
        let index = tc.draw(gs::integers::<usize>().max_value(last));
        candidates.swap(last, index);
    }
    for candidate in candidates {
        catalog.plugin_data.remove(CATALOG_KEY);
        if let Some(candidate) = candidate {
            catalog
                .plugin_data
                .insert(CATALOG_KEY.into(), PluginValue::typed(candidate));
        }
        workspace.apply(&HostUpdate::catalog(catalog.clone()), 2);
        assert_eq!(workspace.client_release(), Some(&revoked));
    }
}

#[test]
fn client_release_descriptor_reserves_its_catalog_key_and_obeys_phone_filtering()
 {
    use crate::plugins::test_fixtures::{FAKE_COMPUTER_ONLY, install};

    install();
    let host = ReplicaId::from_bytes([1; 16]);
    let mut catalog = Catalog::default();
    let mut notice = released(host);
    catalog.plugin_data.insert(
        CATALOG_KEY.into(),
        PluginValue::typed(serde_json::to_string(&notice).unwrap()),
    );
    catalog.set_client_release(&host.to_string(), None);
    assert!(catalog.client_release().unwrap().is_none());

    notice.package = PackageId::new(FAKE_COMPUTER_ONLY);
    catalog.set_client_release(&host.to_string(), Some(notice.clone()));
    assert_eq!(catalog.client_release().unwrap(), Some(notice));
    assert!(catalog.for_phones().client_release().unwrap().is_none());
}
