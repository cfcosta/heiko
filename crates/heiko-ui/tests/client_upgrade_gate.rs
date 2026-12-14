//! Gate #414: Rehearse upgrade, rollback, and recovery with existing paired
//! state across `ClassAState`, `PersistedReplica`, `Outbox`, and client release
//! `Preference` / `Cache` / `Store` boundaries.

use std::{
    collections::BTreeMap,
    fs,
    num::{NonZeroU32, NonZeroU64},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use heiko_agent::tool::RunId;
use heiko_ai::files::write_private_temp;
use heiko_crdt::{
    canonical,
    dot::{Dot, DotContext, Hlc, ReplicaId},
    store::JoinSemilattice,
};
use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    runtime::{Files, PLUGIN},
};
use heiko_remote::{
    Credentials,
    Fingerprint,
    PairingSecret,
    Payload,
    Up,
    outbox::{ClientScope, OUTBOX_FILE, Outbox, QueueClientError},
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    bundle::Verified,
    contract::{FieldType, ServiceContract},
    imports::ServiceImport,
    operation::{Frozen, OperationId},
    read::{FieldValue, QueryScope},
    release::{
        FORMAT as RELEASE_FORMAT,
        Notice,
        Release,
        chunks::{Chunk, ChunkAnswer, ChunkReply},
        required_grants,
    },
    resolve::{PublicPin, PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{ProjectId, RepoId, UiState, client_services::Origin};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    client_consent::{Approval, DiskStore, Store as ConsentStore},
    shell::{packaged_root, root::Choice as RootChoice},
};
use heiko_ui_state::{
    WorkspaceEvent,
    catalog::{Catalog, Project, Repo},
    class_a::PersistedClassA,
    class_b::{PersistedReplica, REPLICA_FILE},
    client_edit_sessions::{Open, Session},
    client_field_upgrade::{
        Error as FieldUpgradeError,
        Recovery,
        Scope as FieldUpgradeScope,
        TypedValue,
        Upgrade,
        View as FieldUpgradeView,
    },
    client_fields::Scope as EditScope,
    client_preferences::{
        Merge,
        Preference as TypedPreference,
        Schema as PreferenceSchema,
        Scope as PreferenceScope,
    },
    client_release_activation::{Epoch, Store as ActivationStore},
    client_release_cache::Cache,
    client_release_selection::{
        Choice as ReleaseChoice,
        Component,
        Consent,
        Effect,
        Failure,
        Identity,
        Inspection,
        Install,
        Preference as ReleasePreference,
        Selection,
    },
    pairing::PairRequest,
    remote::{
        DriverCommand,
        From as MachineFrom,
        MachineEvent,
        PairedSession,
        RemoteMachine,
        SaveId,
    },
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::headless::HeadlessWorkspace,
};
use serde::Deserialize;
use serde_json::json;

use crate::common::current_thread_runtime;

const DESKTOP: (f32, f32) = (1440.0, 900.0);
const DEFAULT_ROOT_PACKAGE: &str = "heiko-default-root";
const DEFAULT_ROOT_CONTRIBUTION: &str = "window";

#[derive(Debug, Deserialize)]
struct LegacyManifest {
    paired_host_byte: u8,
    secondary_host_byte: u8,
    phone_replica_byte: u8,
    host_name: String,
    secondary_host_name: String,
    pairing_device: String,
    project_id: String,
    project_name: String,
    run_id: String,
    run_title: String,
    legacy_delivery_id: u64,
    legacy_delivery_text: String,
    editor: LegacyEditorFixture,
    disabled_builtin_override: LegacyOverrideFixture,
    legacy_field_upgrade: LegacyFieldFixture,
}

#[derive(Debug, Deserialize)]
struct LegacyEditorFixture {
    workflow: String,
    entity: String,
    schema: String,
    base_revision: String,
    initial_title: String,
    edited_title: String,
}

#[derive(Debug, Deserialize)]
struct LegacyOverrideFixture {
    plugin: String,
    key: String,
    value: bool,
}

#[derive(Debug, Deserialize)]
struct LegacyFieldFixture {
    owner: String,
    field: String,
    source_key: String,
    initial_text: String,
    returning_v1_text: String,
}

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/upgrade_gate")
}

fn load_legacy_manifest() -> LegacyManifest {
    let path = fixture_dir().join("legacy_manifest.json");
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    serde_json::from_str(&raw)
        .unwrap_or_else(|err| panic!("parse {}: {err}", path.display()))
}

fn decode_hex(hex: &str) -> Vec<u8> {
    let cleaned: String = hex.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(cleaned.len() % 2, 0, "hex fixture must have even length");
    let nibble = |byte: u8| match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        other => panic!("invalid hex byte: {other}"),
    };
    cleaned
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| (nibble(pair[0]) << 4) | nibble(pair[1]))
        .collect()
}

fn load_legacy_outbox_bytes() -> Vec<u8> {
    let path = fixture_dir().join("legacy_outbox_v1.hex");
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|err| panic!("read {}: {err}", path.display()));
    decode_hex(&raw)
}

fn bundled_source_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default")
}

fn pack_bundled_root() -> Verified {
    let dir = bundled_source_dir();
    let files = Files::read(&dir, PLUGIN)
        .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
    let contracts = standalone_contracts(&files)
        .unwrap_or_else(|err| panic!("standalone_contracts: {err}"));
    let bundle = pack_from_directory(&dir, &files, &contracts, &[])
        .unwrap_or_else(|err| panic!("pack_from_directory: {err}"));
    Verified::verify(&bundle.bytes, &bundle.digest)
        .unwrap_or_else(|err| panic!("verify packed bundle: {err}"))
}

fn host_credentials(
    host_byte: u8,
    host_name: &str,
    device: &str,
) -> Credentials {
    Credentials {
        version: 1,
        host_id: ReplicaId::from_bytes([host_byte; 16]),
        host: host_name.to_owned(),
        address: "127.0.0.1:7443".parse().unwrap(),
        fingerprint: Fingerprint([host_byte; 32]),
        device: device.to_owned(),
        token: "t".repeat(43),
    }
}

fn paired_catalog(manifest: &LegacyManifest) -> Catalog {
    let project = ProjectId::from(manifest.project_id.as_str());
    let mut repo = Repo::new("garden-repo", "");
    repo.project = project.clone();
    let repo_id: RepoId = repo.id.clone();
    Catalog {
        person: "Paired pre-upgrade workspace".to_owned(),
        projects: vec![Project::new(
            project,
            &manifest.project_name,
            [repo_id],
        )],
        repos: vec![repo],
        ..Catalog::default()
    }
}

fn paired_run(manifest: &LegacyManifest) -> RunView {
    let mut run = RunView::new(
        RunId(Arc::from(manifest.run_id.as_str())),
        &manifest.run_title,
        "coder",
        "test",
    );
    run.project = ProjectId::from(manifest.project_id.as_str());
    run.status = RunStatus::Running;
    run.items
        .push(Item::Text("cached pre-upgrade output".into()));
    run
}

fn editor_scope(manifest: &LegacyManifest, host: ReplicaId) -> EditScope {
    EditScope {
        host: host.to_string(),
        workflow: manifest.editor.workflow.clone(),
        project: manifest.project_id.clone(),
        entity: RecordId::new(&manifest.editor.entity),
        schema: manifest.editor.schema.clone(),
        edit_session: None,
    }
}

fn preference_schema(
    manifest: &LegacyManifest,
    host: ReplicaId,
) -> (PreferenceSchema, Origin) {
    let scope = PreferenceScope {
        host: host.to_string(),
        project: manifest.project_id.clone(),
        owner: PackageId::new(&manifest.disabled_builtin_override.plugin),
        schema: "overrides/v1".into(),
    };
    let origin = Origin {
        host: scope.host.clone(),
        principal: "owner".into(),
        package: scope.owner.clone(),
    };
    let schema = PreferenceSchema::new(
        scope,
        [(
            "disable_builtin_inbox".to_owned(),
            TypedPreference {
                default: FieldValue::Boolean(false),
                merge: Merge::LastWriterWins,
            },
        )],
    )
    .expect("valid preference schema");
    (schema, origin)
}

fn field_upgrade(
    manifest: &LegacyManifest,
    host: ReplicaId,
) -> (Upgrade, Origin) {
    let scope = FieldUpgradeScope {
        host: host.to_string(),
        project: manifest.project_id.clone(),
        owner: PackageId::new(&manifest.legacy_field_upgrade.owner),
        field: manifest.legacy_field_upgrade.field.clone(),
    };
    let origin = Origin {
        host: scope.host.clone(),
        principal: "owner".into(),
        package: scope.owner.clone(),
    };
    let shape = BTreeMap::from([
        ("mode".to_owned(), FieldType::String),
        ("expanded".to_owned(), FieldType::Boolean),
    ]);
    let upgrade = Upgrade::new(
        scope,
        manifest.legacy_field_upgrade.source_key.clone(),
        NonZeroU32::new(1).unwrap(),
        NonZeroU32::new(2).unwrap(),
        shape,
    )
    .expect("valid v1->v2 field upgrade");
    (upgrade, origin)
}

fn typed_layout(mode: &str, expanded: bool) -> TypedValue {
    BTreeMap::from([
        ("mode".to_owned(), FieldValue::String(mode.to_owned())),
        ("expanded".to_owned(), FieldValue::Boolean(expanded)),
    ])
}

fn build_paired_workspace(
    manifest: &LegacyManifest,
) -> (HeadlessWorkspace, Session, ReplicaId, ReplicaId) {
    let host = ReplicaId::from_bytes([manifest.paired_host_byte; 16]);
    let phone = ReplicaId::from_bytes([manifest.phone_replica_byte; 16]);
    let mut ws = HeadlessWorkspace::new(phone);
    let _ = ws.apply(&HostUpdate::catalog(paired_catalog(manifest)), 10);
    let _ = ws.apply(&HostUpdate::Run(Box::new(paired_run(manifest))), 11);
    let _ = ws.select_project(&ProjectId::from(manifest.project_id.as_str()));

    // 1. Active shared editor session with unsaved local edits.
    let scope = editor_scope(manifest, host);
    let initial = BTreeMap::from([
        ("title".to_owned(), manifest.editor.initial_title.clone()),
        ("description".to_owned(), String::new()),
    ]);
    let (opened, _) = ws
        .open_client_edit_session(
            scope,
            Revision::new(&manifest.editor.base_revision),
            &initial,
            20,
        )
        .expect("open active editor session");
    let Open::Created { session, .. } = opened else {
        panic!("expected new active editor session");
    };
    let _ = ws.change_client_edit_text(
        &session,
        "title",
        manifest.editor.edited_title.clone(),
        25,
    );

    // 2. Disabled built-in override in both legacy UI state and typed Class A preferences.
    let override_stamp = Hlc::new(30, 0, phone);
    ws.synced.crdt.set_ui(
        manifest.disabled_builtin_override.plugin.clone(),
        manifest.disabled_builtin_override.key.clone(),
        Some(json!(manifest.disabled_builtin_override.value)),
        phone,
        override_stamp,
    );
    let (pref_schema, pref_origin) = preference_schema(manifest, host);
    pref_schema
        .write(
            &mut ws.synced.crdt,
            &pref_origin,
            &manifest.project_id,
            "disable_builtin_inbox",
            Some(FieldValue::Boolean(true)),
            Hlc::new(31, 0, phone),
        )
        .expect("record typed disabled built-in override");

    // 3. Pre-migration collaborative field draft ready for explicit v1 -> v2 upgrade.
    ws.synced.crdt.set_ui(
        manifest.legacy_field_upgrade.owner.clone(),
        manifest.legacy_field_upgrade.source_key.clone(),
        Some(json!(manifest.legacy_field_upgrade.initial_text)),
        phone,
        Hlc::new(32, 0, phone),
    );

    (ws, session, host, phone)
}

fn release_notice_for(
    host: ReplicaId,
    generation: u64,
    verified: &Verified,
    services: BTreeMap<String, PublicPin>,
) -> Notice {
    let grants = required_grants(&services);
    let notice = Notice {
        format: RELEASE_FORMAT,
        host: host.to_string(),
        generation: NonZeroU64::new(generation).expect("nonzero generation"),
        package: verified.metadata().package.clone(),
        publisher: "paired-upgrade-publisher".to_owned(),
        release: Release::Published {
            digest: verified.digest().to_owned(),
            bytes: verified.as_bytes().len() as u64,
            api: ApiVersion::V1,
            services,
            grants,
        },
    };
    notice
        .validate(&host.to_string())
        .expect("constructed release notice must be valid");
    notice
}

fn service_pin(package: &PackageId, with_command: bool) -> PublicPin {
    let service = ServiceContract::parse_json(
        r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"queries":{"list":{"returns":"rows","limit":10}},"commands":{"finish":{"target":"row","returns":"row"}}}}"#,
    )
    .expect("parse contract");
    let public = PublishedService {
        provider: PackageId::new("tracker"),
        name: "tracker.tasks".to_owned(),
        schema: service.0["tasks"].clone(),
    };
    let commands = if with_command {
        ["finish".to_owned()].into()
    } else {
        Default::default()
    };
    let import = ServiceImport {
        service: public.name.clone(),
        version: public.schema.version,
        queries: ["list".to_owned()].into(),
        commands,
        optional: false,
    };
    let resolved = resolve(
        package,
        &[],
        &[public],
        &BTreeMap::new(),
        [("tasks".to_owned(), import)],
        &BTreeMap::new(),
    )
    .expect("resolve service pin");
    let Resolution::Available(pin) = &resolved["tasks"] else {
        panic!("expected available task pin");
    };
    pin.public.clone()
}

fn sample_frozen_operation(package: &PackageId, project: &str) -> Frozen {
    let pin = service_pin(package, true);
    let proposed = Proposal {
        scope: QueryScope {
            host: "desk".to_owned(),
            principal: "paired".to_owned(),
            project: project.to_owned(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            version: pin.version,
            query: "list".to_owned(),
            arguments: BTreeMap::new(),
        },
        pin,
        command: "finish".to_owned(),
        record: RecordRef {
            id: RecordId::new("task-1"),
            revision: Revision::new("9007199254740993"),
        },
        arguments: BTreeMap::new(),
    };
    Frozen::submit(
        OperationId::new(),
        &proposed,
        &[("done".to_owned(), Revision::new("9007199254740995"))].into(),
    )
    .expect("freeze sample client command")
}

async fn populate_release_cache(
    cache: &Cache,
    host: &str,
    notice: &Notice,
    bytes: &[u8],
) -> Verified {
    let key = cache
        .begin(host.to_owned(), notice.clone())
        .await
        .expect("admit release notice into cache");
    let mut ready = None;
    for request in cache.pending(key.clone()).await.expect("pending chunks") {
        let start = request.offset as usize;
        let end = (start + request.length as usize).min(bytes.len());
        let reply = ChunkReply {
            request: request.clone(),
            answer: ChunkAnswer::Ready {
                chunk: Chunk {
                    total: bytes.len() as u64,
                    offset: request.offset,
                    bytes: bytes[start..end].to_vec(),
                },
            },
        };
        if let Some(verified) = cache
            .accept(key.clone(), host.to_owned(), reply)
            .await
            .expect("accept verified chunk")
        {
            ready = Some(verified);
        }
    }
    ready.expect("cache did not promote verified archive after all chunks")
}

fn write_user_installation_sentinel(dir: &Path) -> (PathBuf, Vec<u8>) {
    let user_dir = dir.join("user-installed-custom-root");
    fs::create_dir_all(&user_dir).expect("create user install dir");
    let path = user_dir.join("custom-root.bundle");
    let bytes =
        b"user-installed-custom-client-archive-do-not-overwrite\n".to_vec();
    fs::write(&path, &bytes).expect("write user installation sentinel");
    (path, bytes)
}

fn wait_for_consent_save(runner: &mut RuneScreenRunner, label: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !runner.state_mut().poll_client_consent() {
        assert!(
            Instant::now() < deadline,
            "{label}: timed out waiting for client consent persistence"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    runner.invalidate();
    runner.settle();
}

fn build_consent_runner(
    manifest: &LegacyManifest,
    host: ReplicaId,
    consent_dir: &Path,
    notice: Notice,
) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(DESKTOP.0);
    state.window_size = DESKTOP;
    state
        .configure_client_consent(Arc::new(DiskStore::at(consent_dir)))
        .expect("configure consent store");
    state.update_workspace(|ws| {
        ws.bind_client_release_host(Some(host));
        ((), Vec::new())
    });
    let mut catalog = paired_catalog(manifest);
    catalog.set_client_release(&host.to_string(), Some(notice));
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state
        .apply_host_update(&HostUpdate::Run(Box::new(paired_run(manifest))), 2);
    state.select_workspace_project(&ProjectId::from(
        manifest.project_id.as_str(),
    ));
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    RuneScreenRunner::new(state, DESKTOP)
}

fn sent_ups(commands: &[DriverCommand]) -> Vec<Up> {
    commands
        .iter()
        .filter_map(|cmd| match cmd {
            DriverCommand::SendUps { ups, .. } => Some(ups.clone()),
            _ => None,
        })
        .flatten()
        .collect()
}

fn first_save_id(commands: &[DriverCommand]) -> Option<(SaveId, Outbox)> {
    commands.iter().find_map(|cmd| match cmd {
        DriverCommand::SaveOutbox { save, snapshot } => {
            Some((*save, snapshot.clone()))
        }
        _ => None,
    })
}

#[test]
fn client_upgrade_gate_replays_paired_replica_outbox_editor_and_rollback() {
    let rt = current_thread_runtime(true);
    let manifest = load_legacy_manifest();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    // Separate user-installed package directory that upgrade/rollback must never overwrite.
    let (user_install_path, user_install_bytes) =
        write_user_installation_sentinel(root);

    // 1. Seed frozen pre-migration v1 outbox on disk and verify lossless reload.
    let legacy_outbox_bytes = load_legacy_outbox_bytes();
    fs::write(root.join(OUTBOX_FILE), &legacy_outbox_bytes)
        .expect("write frozen v1 outbox fixture");
    let outbox = Outbox::load_existing(root).expect("load frozen v1 outbox");
    assert_eq!(
        outbox.replica(),
        ReplicaId::from_bytes([manifest.phone_replica_byte; 16])
    );
    let expected_legacy_payload =
        Payload::encode_wire(&manifest.legacy_delivery_text).unwrap();
    assert_eq!(
        outbox.pending().collect::<Vec<_>>(),
        vec![Up::Up {
            id: manifest.legacy_delivery_id,
            body: expected_legacy_payload.clone(),
        }]
    );

    // 2. Build and persist the paired pre-migration replica (active editor + disabled override).
    let (ws, session, host, _phone) = build_paired_workspace(&manifest);
    ws.persisted_replica()
        .store(root)
        .expect("persist pre-migration replica");
    let restored_replica =
        PersistedReplica::load(root).expect("reload persisted replica");
    let mut offline_ws = HeadlessWorkspace::new(ReplicaId::random());
    offline_ws.restore_replica(restored_replica, 50);
    assert_eq!(
        offline_ws.synced.crdt.shared_edit_text(&session, "title"),
        Some(manifest.editor.edited_title.as_str()),
        "active editor draft must survive paired replica reload"
    );
    let mut projected_ui = UiState::default();
    offline_ws.synced.crdt.project_ui(&mut projected_ui);
    assert_eq!(
        projected_ui.get(
            &manifest.disabled_builtin_override.plugin,
            &manifest.disabled_builtin_override.key,
        ),
        Some(&json!(manifest.disabled_builtin_override.value)),
        "disabled built-in override must remain intact across upgrade"
    );

    // 3. Connect to an old nonnegotiating peer (ClientServices = None) and verify
    //    legacy delivery 41 replays intact with zero unsupported Up::Client frames.
    let creds = host_credentials(
        manifest.paired_host_byte,
        &manifest.host_name,
        &manifest.pairing_device,
    );
    let (mut machine, _) = RemoteMachine::boot(
        "phone".to_owned(),
        Some(creds.clone()),
        outbox,
        None,
    );
    let session_from = MachineFrom::Session(machine.session_gen());
    let connected_step = machine.handle(MachineEvent::SessionConnected {
        from: session_from,
        conn_id: 1,
        executed: DotContext::new(),
    });
    let caps_step = machine.handle(MachineEvent::SessionCapabilities {
        conn_id: 1,
        services: None,
    });
    assert_eq!(machine.active_client_services(), None);

    let all_ups: Vec<Up> = sent_ups(&connected_step.commands)
        .into_iter()
        .chain(sent_ups(&caps_step.commands))
        .collect();
    assert!(
        all_ups.iter().all(|up| matches!(up, Up::Up { .. })),
        "old nonnegotiating peer must receive zero Up::Client frames: {all_ups:?}"
    );
    assert!(
        all_ups.contains(&Up::Up {
            id: manifest.legacy_delivery_id,
            body: expected_legacy_payload,
        }),
        "unsent legacy delivery 41 must replay to the old peer"
    );

    // 4. Select bundled Luau root, activate a release candidate, then roll back / safe-mode.
    let bundled = pack_bundled_root();
    let mut shell = RuneShellState::new_workspace(DESKTOP.0);
    shell.window_size = DESKTOP;
    shell
        .install_default_luau_root(&bundled)
        .expect("install bundled default Luau root");
    assert_eq!(
        shell.selected_root(),
        RootChoice::Installed(ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new(DEFAULT_ROOT_PACKAGE),
            contribution: ContributionId::new(DEFAULT_ROOT_CONTRIBUTION),
        })
    );
    assert_eq!(shell.root_archive_digest(), Some(bundled.digest()));
    assert!(!shell.packaged_root_recovery());

    rt.block_on(async {
        let cache = Cache::at(root);
        let notice = release_notice_for(host, 1, &bundled, BTreeMap::new());
        let verified = populate_release_cache(
            &cache,
            &host.to_string(),
            &notice,
            bundled.as_bytes(),
        )
        .await;
        assert_eq!(verified.digest(), bundled.digest());

        let store = ActivationStore::at(root);
        let candidate = store
            .candidate(&host.to_string(), notice.clone())
            .await
            .expect("candidate from cache");
        let epoch = Epoch::default();
        assert!(
            store
                .commit(&candidate, epoch.advance())
                .await
                .expect("commit active release pointer")
        );

        let mut pref = ReleasePreference::load(root)
            .await
            .expect("load default preference");
        pref.choice = ReleaseChoice::Pinned {
            release: Identity::from_notice(&notice).unwrap(),
        };
        pref.store(root).await.expect("store pinned choice");

        // Roll back to Bundled safe-mode.
        assert!(
            ReleasePreference::store_choice(
                root,
                ReleaseChoice::Bundled,
                epoch.advance(),
            )
            .await
            .expect("store rollback choice")
        );
        assert!(
            store
                .recover(epoch.advance())
                .await
                .expect("recover active pointer")
        );
        assert!(
            store
                .reopen(&host.to_string())
                .await
                .expect("reopen after rollback")
                .is_none()
        );
        assert_eq!(
            ReleasePreference::load(root)
                .await
                .expect("reload preference after rollback")
                .choice,
            ReleaseChoice::Bundled
        );
    });

    shell.recover_client_release(false);
    assert_eq!(shell.selected_root(), RootChoice::Bundled);
    assert_eq!(shell.root_archive_digest(), None);
    assert!(!shell.packaged_root_recovery());

    // User installation must never be overwritten by bundled selection or rollback.
    assert_eq!(
        fs::read(&user_install_path).expect("read user installation"),
        user_install_bytes,
        "upgrade and rollback must never overwrite user installation"
    );
}

#[test]
fn client_upgrade_gate_survives_interruption_at_each_migration_boundary_idempotently()
 {
    let rt = current_thread_runtime(true);
    let manifest = load_legacy_manifest();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    let (mut ws, session, host, phone) = build_paired_workspace(&manifest);
    let (pref_schema, pref_origin) = preference_schema(&manifest, host);
    let (upgrade, upgrade_origin) = field_upgrade(&manifest, host);

    // --- Boundary 1: ClassAState / PersistedClassA (`crdt.cbor`) interruption ---
    let crdt_path = root.join("crdt.cbor");
    let mut persisted_crdt = PersistedClassA {
        version: heiko_ui_state::class_a::FORMAT_VERSION,
        state: ws.synced.crdt.clone(),
        hlc: heiko_crdt::dot::HlcClock::new(phone),
    };
    fs::write(
        &crdt_path,
        canonical::encode(&persisted_crdt).expect("encode crdt.cbor"),
    )
    .expect("write initial crdt.cbor");

    // Simulate crash mid-write while importing v1 -> v2 field upgrade.
    let mut interrupted = persisted_crdt.clone();
    upgrade
        .import(
            &mut interrupted.state,
            &upgrade_origin,
            &manifest.project_id,
            Hlc::new(40, 0, phone),
            |text| Some(typed_layout(text, false)),
        )
        .expect("import during interrupted attempt")
        .expect("initial import delta");
    let half_bytes = canonical::encode(&interrupted).unwrap();
    let truncated_crdt =
        write_private_temp(&crdt_path, &half_bytes[..half_bytes.len() / 2])
            .expect("stage truncated crdt temp");
    assert!(truncated_crdt.is_file());

    // Reopen after interruption: original crdt.cbor is untouched, retry succeeds.
    persisted_crdt =
        canonical::decode::<PersistedClassA>(&fs::read(&crdt_path).unwrap())
            .expect("decode untouched crdt.cbor")
            .reopened();
    assert_eq!(
        upgrade
            .read(&persisted_crdt.state, &upgrade_origin, &manifest.project_id)
            .unwrap()
            .value,
        None
    );
    upgrade
        .import(
            &mut persisted_crdt.state,
            &upgrade_origin,
            &manifest.project_id,
            Hlc::new(41, 0, phone),
            |text| Some(typed_layout(text, false)),
        )
        .expect("retry import after crash")
        .expect("retry produces delta");
    fs::write(&crdt_path, canonical::encode(&persisted_crdt).unwrap())
        .expect("commit crdt.cbor");

    // Double-restore idempotency on crdt.cbor.
    let crdt_restore_1 =
        canonical::decode::<PersistedClassA>(&fs::read(&crdt_path).unwrap())
            .unwrap()
            .reopened();
    let mut crdt_restore_2 =
        canonical::decode::<PersistedClassA>(&fs::read(&crdt_path).unwrap())
            .unwrap()
            .reopened();
    assert_eq!(crdt_restore_1.state, crdt_restore_2.state);
    assert!(
        upgrade
            .import(
                &mut crdt_restore_2.state,
                &upgrade_origin,
                &manifest.project_id,
                Hlc::new(42, 0, phone),
                |_| panic!("second import after restore must be a no-op"),
            )
            .unwrap()
            .is_none()
    );
    assert_eq!(
        pref_schema
            .read(&crdt_restore_2.state, &pref_origin, &manifest.project_id)
            .unwrap()["disable_builtin_inbox"],
        FieldValue::Boolean(true)
    );

    // --- Boundary 2: PersistedReplica (`replica.cbor`) interruption + double restore ---
    ws.synced.crdt.join(crdt_restore_2.state.clone());
    let replica_snap = ws.persisted_replica();
    replica_snap.store(root).expect("store replica.cbor");
    let replica_bytes = fs::read(root.join(REPLICA_FILE)).unwrap();
    let truncated_replica = write_private_temp(
        &root.join(REPLICA_FILE),
        &replica_bytes[..replica_bytes.len() / 2],
    )
    .expect("stage truncated replica temp");
    assert!(truncated_replica.is_file());

    let loaded_1 = PersistedReplica::load(root).expect("first replica reload");
    let loaded_2 = PersistedReplica::load(root).expect("second replica reload");
    assert_eq!(loaded_1.synced, loaded_2.synced);
    assert_eq!(
        loaded_1.root_digest(&DotContext::new()),
        loaded_2.root_digest(&DotContext::new()),
        "double restore of PersistedReplica must be idempotent"
    );

    let mut offline_1 = HeadlessWorkspace::new(ReplicaId::random());
    offline_1.restore_replica(loaded_1, 100);
    let mut offline_2 = HeadlessWorkspace::new(ReplicaId::random());
    offline_2.restore_replica(loaded_2, 100);
    assert_eq!(
        offline_1.synced.runs.len(),
        1,
        "offline cached run must remain usable"
    );
    assert_eq!(
        offline_1.synced.runs[0].id.0.as_ref(),
        manifest.run_id.as_str()
    );
    assert_eq!(
        offline_1.synced.crdt.shared_edit_text(&session, "title"),
        Some(manifest.editor.edited_title.as_str())
    );
    assert_eq!(
        offline_2.synced.crdt.shared_edit_text(&session, "title"),
        Some(manifest.editor.edited_title.as_str())
    );
    assert_eq!(
        offline_1.synced.crdt.root_hash(),
        offline_2.synced.crdt.root_hash()
    );

    // --- Boundary 3: Outbox (`outbox.cbor`) interruption + double restore + old peer ---
    let legacy_bytes = load_legacy_outbox_bytes();
    fs::write(root.join(OUTBOX_FILE), &legacy_bytes)
        .expect("write frozen v1 outbox");
    let mut outbox = Outbox::load_existing(root).expect("load v1 outbox");
    let scope = ClientScope {
        host,
        pairing: manifest.pairing_device.clone(),
    };
    assert!(
        !outbox.bind_client_scope(&scope),
        "binding same host preserves legacy outbox"
    );
    outbox.store(root).expect("persist bound outbox");
    let committed_outbox_bytes = fs::read(root.join(OUTBOX_FILE)).unwrap();

    // Simulate interrupted staging and failed write to a non-directory path.
    let _ = write_private_temp(
        &root.join(OUTBOX_FILE),
        &committed_outbox_bytes[..committed_outbox_bytes.len() / 2],
    )
    .expect("stage truncated outbox temp");
    let not_a_dir = root.join("file-blocking-dir");
    fs::write(&not_a_dir, b"not a directory").unwrap();
    assert!(outbox.store(&not_a_dir).is_err());

    let outbox_1 = Outbox::load_existing(root).expect("first outbox reload");
    let outbox_2 = Outbox::load_existing(root).expect("second outbox reload");
    assert_eq!(outbox_1, outbox_2);
    assert_eq!(outbox_1.client_scope(), Some(scope.clone()));
    let expected_legacy = Payload::encode_wire(&manifest.legacy_delivery_text)
        .expect("encode legacy payload");
    let expected_dot = Dot::new(phone, manifest.legacy_delivery_id);
    assert_eq!(outbox_1.replica(), expected_dot.replica);
    assert_eq!(
        outbox_1.pending().collect::<Vec<_>>(),
        vec![Up::Up {
            id: expected_dot.counter,
            body: expected_legacy.clone(),
        }]
    );

    // Old nonnegotiating peer receives only legacy frames, zero Up::Client frames.
    let creds = host_credentials(
        manifest.paired_host_byte,
        &manifest.host_name,
        &manifest.pairing_device,
    );
    let (mut machine, _) =
        RemoteMachine::boot("phone".to_owned(), Some(creds), outbox_2, None);
    let from = MachineFrom::Session(machine.session_gen());
    let s1 = machine.handle(MachineEvent::SessionConnected {
        from,
        conn_id: 7,
        executed: DotContext::new(),
    });
    let s2 = machine.handle(MachineEvent::SessionCapabilities {
        conn_id: 7,
        services: None,
    });
    let ups: Vec<Up> = sent_ups(&s1.commands)
        .into_iter()
        .chain(sent_ups(&s2.commands))
        .collect();
    assert!(ups.iter().all(|up| matches!(up, Up::Up { .. })));
    assert!(ups.contains(&Up::Up {
        id: manifest.legacy_delivery_id,
        body: expected_legacy,
    }));

    // --- Boundary 4: Release Preference, Activation Store & Consent Scope ---
    let bundled = pack_bundled_root();
    let services = BTreeMap::from([(
        "tasks".to_owned(),
        service_pin(&bundled.metadata().package, false),
    )]);
    let notice = release_notice_for(host, 1, &bundled, services);

    // Record scoped consent (read-only query pin) and verify wider command scope is denied/re-asked.
    let consent_dir = root.join("consent");
    let mut consent_runner =
        build_consent_runner(&manifest, host, &consent_dir, notice.clone());
    assert_eq!(
        consent_runner.state().client_release_approval(),
        Some(Approval::NeedsDecision)
    );
    consent_runner
        .click("client-consent-once")
        .expect("approve scoped release");
    wait_for_consent_save(&mut consent_runner, "approve scoped release");

    let disk_consent = DiskStore::at(&consent_dir);
    let decisions_1 = disk_consent.load().expect("first consent load");
    let decisions_2 = disk_consent.load().expect("second consent load");
    assert_eq!(decisions_1.approval(&notice), Approval::AllowedOnce);
    assert_eq!(decisions_2.approval(&notice), Approval::AllowedOnce);
    let wider_services = BTreeMap::from([(
        "tasks".to_owned(),
        service_pin(&bundled.metadata().package, true),
    )]);
    let wider_notice = release_notice_for(host, 2, &bundled, wider_services);
    assert_eq!(
        decisions_2.approval(&wider_notice),
        Approval::NeedsDecision,
        "persisted consent must never widen permission scope across upgrade"
    );

    let cache_notice = release_notice_for(host, 1, &bundled, BTreeMap::new());
    rt.block_on(async {
        let cache = Cache::at(root);
        populate_release_cache(
            &cache,
            &host.to_string(),
            &cache_notice,
            bundled.as_bytes(),
        )
        .await;
        let store = ActivationStore::at(root);
        let candidate = store
            .candidate(&host.to_string(), cache_notice.clone())
            .await
            .expect("candidate");
        let epoch = Epoch::default();
        let stale = epoch.advance();
        let current = epoch.advance();

        // Stale/interrupted ticket cannot commit activation pointer or choice.
        assert!(!store.commit(&candidate, stale.clone()).await.unwrap());
        assert!(
            !ReleasePreference::store_choice(
                root,
                ReleaseChoice::Follow {
                    host: host.to_string(),
                },
                stale,
            )
            .await
            .unwrap()
        );
        assert!(store.reopen(&host.to_string()).await.unwrap().is_none());

        // Current ticket commits cleanly and double-reopen is idempotent.
        assert!(store.commit(&candidate, current.clone()).await.unwrap());
        assert!(
            ReleasePreference::store_choice(
                root,
                ReleaseChoice::Follow {
                    host: host.to_string(),
                },
                current,
            )
            .await
            .unwrap()
        );
        let reopen_1 = store
            .reopen(&host.to_string())
            .await
            .unwrap()
            .expect("first reopen");
        let reopen_2 = store
            .reopen(&host.to_string())
            .await
            .unwrap()
            .expect("second reopen");
        assert_eq!(reopen_1.notice(), reopen_2.notice());
        assert_eq!(reopen_1.archive().digest(), reopen_2.archive().digest());
        assert_eq!(
            ReleasePreference::load(root).await.unwrap(),
            ReleasePreference::load(root).await.unwrap()
        );
    });
}

#[test]
fn client_upgrade_gate_rejects_corrupt_archive_old_writer_and_host_switch_mid_save()
 {
    let rt = current_thread_runtime(true);
    let manifest = load_legacy_manifest();
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();

    let (user_install_path, user_install_bytes) =
        write_user_installation_sentinel(root);

    // =========================================================================
    // Fault 1: Corrupt chosen archive -> fails visibly to recovery without
    // overwriting user install or auto-installing.
    // =========================================================================
    let bundled = pack_bundled_root();
    let archive_path = root.join("chosen-root.bundle");
    let mut corrupted_bytes = bundled.as_bytes().to_vec();
    let mid = corrupted_bytes.len() / 2;
    corrupted_bytes[mid] ^= 0xFF;
    fs::write(&archive_path, &corrupted_bytes).expect("write corrupt archive");
    fs::write(archive_path.with_extension("sha256"), bundled.digest())
        .expect("write expected sha256");

    let read_err = packaged_root::read_archive(&archive_path)
        .expect_err("corrupt chosen archive must fail digest verification");
    assert!(
        read_err.contains("digest"),
        "corrupt archive error must surface visibly: {read_err}"
    );

    let mut shell = RuneShellState::new_workspace(DESKTOP.0);
    shell.recover_client_release(true);
    assert_eq!(shell.selected_root(), RootChoice::Bundled);
    assert!(
        shell.packaged_root_recovery(),
        "corrupt chosen archive must enter visible recovery mode"
    );

    // Also verify Selection::decide refuses a broken archive without auto-installing.
    let host_a = ReplicaId::from_bytes([manifest.paired_host_byte; 16]);
    let notice_a = release_notice_for(host_a, 1, &bundled, BTreeMap::new());
    let mut pref = ReleasePreference::default();
    pref.choice = ReleaseChoice::Pinned {
        release: Identity::from_notice(&notice_a).unwrap(),
    };
    let mut selection = Selection::new(pref);
    selection
        .observe(&host_a.to_string(), notice_a.clone())
        .expect("observe notice");
    let effect =
        selection.decide(Some(&host_a.to_string()), true, None, |_| {
            Inspection {
                consent: Consent::Approved,
                installed: Install::Broken,
                enabled: true,
                supported_api: true,
                required_service_available: true,
                optional_services_missing: Vec::new(),
                component: Component::Ready,
            }
        });
    assert_eq!(
        effect,
        Effect::ShowError {
            failure: Failure::InvalidArchive,
            keep: None,
        },
        "broken archive must fail visibly instead of auto-installing"
    );

    // Verify chunk cache rejects corrupted bytes during download too.
    rt.block_on(async {
        let cache = Cache::at(root);
        let key = cache
            .begin(host_a.to_string(), notice_a.clone())
            .await
            .expect("begin cache entry");
        let requests = cache.pending(key.clone()).await.expect("pending");
        let mut saw_error = false;
        for req in requests {
            let start = req.offset as usize;
            let end = (start + req.length as usize).min(corrupted_bytes.len());
            let reply = ChunkReply {
                request: req.clone(),
                answer: ChunkAnswer::Ready {
                    chunk: Chunk {
                        total: corrupted_bytes.len() as u64,
                        offset: req.offset,
                        bytes: corrupted_bytes[start..end].to_vec(),
                    },
                },
            };
            if cache
                .accept(key.clone(), host_a.to_string(), reply)
                .await
                .is_err()
            {
                saw_error = true;
                break;
            }
        }
        assert!(saw_error, "cache must reject corrupted archive chunks");
        assert!(
            cache.ready(key).await.unwrap().is_none(),
            "corrupted archive must never promote to ready"
        );
    });
    assert_eq!(
        fs::read(&user_install_path).unwrap(),
        user_install_bytes,
        "corrupt archive recovery must never touch user installation"
    );

    // =========================================================================
    // Fault 2: Returning older field writer & unsupported downgrade -> fail
    // visibly while preserving recoverable data.
    // =========================================================================
    let (mut ws, session, _, phone) = build_paired_workspace(&manifest);
    let (upgrade, upgrade_origin) = field_upgrade(&manifest, host_a);

    // Unsupported downgrade (from >= to) is rejected cleanly.
    let downgrade_err = Upgrade::new(
        FieldUpgradeScope {
            host: host_a.to_string(),
            project: manifest.project_id.clone(),
            owner: PackageId::new(&manifest.legacy_field_upgrade.owner),
            field: manifest.legacy_field_upgrade.field.clone(),
        },
        manifest.legacy_field_upgrade.source_key.clone(),
        NonZeroU32::new(2).unwrap(),
        NonZeroU32::new(1).unwrap(),
        BTreeMap::from([("mode".to_owned(), FieldType::String)]),
    );
    assert!(
        matches!(downgrade_err, Err(FieldUpgradeError::InvalidSchema)),
        "downgrade schema must be rejected visibly"
    );

    // Perform v1 -> v2 import on upgraded replica, then receive edit from an older v1 peer.
    let pre_import_legacy = ws.synced.crdt.clone();
    upgrade
        .import(
            &mut ws.synced.crdt,
            &upgrade_origin,
            &manifest.project_id,
            Hlc::new(50, 0, phone),
            |text| Some(typed_layout(text, false)),
        )
        .expect("import v1 -> v2")
        .expect("import delta");

    let mut old_writer = pre_import_legacy;
    let old_replica = ReplicaId::from_bytes([12; 16]);
    let returning_delta = old_writer.set_ui(
        manifest.legacy_field_upgrade.owner.clone(),
        manifest.legacy_field_upgrade.source_key.clone(),
        Some(json!(manifest.legacy_field_upgrade.returning_v1_text)),
        old_replica,
        Hlc::new(60, 0, old_replica),
    );
    ws.synced.crdt.join(returning_delta);
    assert_eq!(
        upgrade
            .read(&ws.synced.crdt, &upgrade_origin, &manifest.project_id)
            .expect("read upgraded field with returning legacy writer"),
        FieldUpgradeView {
            legacy_text: Some(
                manifest.legacy_field_upgrade.returning_v1_text.clone()
            ),
            value: Some(typed_layout(
                &manifest.legacy_field_upgrade.initial_text,
                false
            )),
            recovery: Some(Recovery::Changed(
                manifest.legacy_field_upgrade.returning_v1_text.clone()
            )),
        },
        "returning older field writer must surface visible Recovery::Changed while preserving both values"
    );

    // Corrupt/unsupported future outbox version is backed up rather than silently dropped.
    let bad_outbox_dir = root.join("bad-outbox");
    fs::create_dir_all(&bad_outbox_dir).unwrap();
    fs::write(bad_outbox_dir.join(OUTBOX_FILE), b"not-valid-cbor-outbox")
        .unwrap();
    assert!(Outbox::load_existing(&bad_outbox_dir).is_none());
    assert!(
        bad_outbox_dir.join("outbox.cbor.corrupt").is_file(),
        "corrupt outbox must be preserved as .corrupt for recovery"
    );

    // =========================================================================
    // Fault 3: Switch hosts while save is outstanding -> no silent draft loss,
    // no widened grant, and no duplicate or cross-host delivery.
    // =========================================================================
    let replica_a_dir = root.join("host-a-replica");
    fs::create_dir_all(&replica_a_dir).unwrap();
    ws.persisted_replica()
        .store(&replica_a_dir)
        .expect("persist host A replica before switch");

    // Approve consent strictly for host A.
    let consent_dir = root.join("host-switch-consent");
    let mut consent_runner =
        build_consent_runner(&manifest, host_a, &consent_dir, notice_a.clone());
    consent_runner
        .click("client-consent-once")
        .expect("approve notice for host A");
    wait_for_consent_save(&mut consent_runner, "approve host A");
    let decisions = DiskStore::at(&consent_dir).load().expect("load consent");
    assert_eq!(decisions.approval(&notice_a), Approval::AllowedOnce);

    // Construct host B notice with identical bundle digest: host A consent must NOT carry over.
    let host_b = ReplicaId::from_bytes([manifest.secondary_host_byte; 16]);
    let notice_b = release_notice_for(host_b, 1, &bundled, BTreeMap::new());
    assert_eq!(
        decisions.approval(&notice_b),
        Approval::NeedsDecision,
        "switching hosts must never widen or carry over grants to host B"
    );

    // Boot RemoteMachine on host A with frozen legacy outbox, queue a new request
    // so an outbox save is in-flight, then switch to host B BEFORE OutboxSaved completes.
    let creds_a = host_credentials(
        manifest.paired_host_byte,
        &manifest.host_name,
        &manifest.pairing_device,
    );
    let creds_b = host_credentials(
        manifest.secondary_host_byte,
        &manifest.secondary_host_name,
        "phone-host-b-0002",
    );
    let outbox_dir = root.join("host-switch-outbox");
    fs::create_dir_all(&outbox_dir).unwrap();
    fs::write(outbox_dir.join(OUTBOX_FILE), load_legacy_outbox_bytes())
        .unwrap();
    let mut outbox_a =
        Outbox::load_existing(&outbox_dir).expect("load host A outbox");
    let scope_a = ClientScope::from(&creds_a);
    assert!(!outbox_a.bind_client_scope(&scope_a));
    let op_a = sample_frozen_operation(
        &PackageId::new("checklist"),
        &manifest.project_id,
    );
    let dot_a = outbox_a
        .push_client(&scope_a, PackageId::new("checklist"), &op_a)
        .expect("queue client op for host A");

    let (mut machine, _) =
        RemoteMachine::boot("phone".to_owned(), Some(creds_a), outbox_a, None);
    // Queue one more workspace event on host A to produce an outstanding SaveOutbox.
    let queued_step =
        machine.handle(MachineEvent::Workspace(WorkspaceEvent::CloseRun {
            run: RunId(Arc::from(manifest.run_id.as_str())),
            class_a: None,
        }));
    let (in_flight_save, _) = first_save_id(&queued_step.commands)
        .expect("expected outstanding SaveOutbox before host switch");

    // Switch to host B while `in_flight_save` for host A is still outstanding.
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Typed {
            address: creds_b.address.clone(),
            secret: PairingSecret::typed("K7QM-2XPA").unwrap(),
        },
    )));
    let p_probe = MachineFrom::Pairing(machine.pairing_gen());
    machine.handle(MachineEvent::ProbeFinished {
        from: p_probe,
        result: Ok(creds_b.fingerprint),
    });
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Trust(creds_b.fingerprint),
    )));
    let p_pair = MachineFrom::Pairing(machine.pairing_gen());
    let switch_step = machine.handle(MachineEvent::PairFinished {
        from: p_pair,
        result: Ok(PairedSession {
            credentials: creds_b.clone(),
            conn_id: 99,
            executed: DotContext::new(),
            store_error: None,
        }),
    });

    // Late completion of host A's outstanding save arrives after switching to host B.
    let late_save_step = machine.handle(MachineEvent::OutboxSaved {
        save: in_flight_save,
        result: Ok(()),
    });

    assert_eq!(machine.credentials(), Some(&creds_b));
    assert!(
        machine.outbox().is_empty(),
        "host A pending deliveries must be cleared on host switch"
    );
    assert_eq!(
        machine.outbox().client_operations(&scope_a).count(),
        0,
        "host A client operations must not remain active after host switch"
    );
    let ups_to_b: Vec<Up> = sent_ups(&switch_step.commands)
        .into_iter()
        .chain(sent_ups(&late_save_step.commands))
        .collect();
    assert!(
        ups_to_b.is_empty(),
        "host A pending items must never be delivered to host B: {ups_to_b:?}"
    );
    // Attempting to re-queue host A's operation under host A scope now fails with WrongScope.
    let mut switched_outbox = machine.outbox().clone();
    assert_eq!(
        switched_outbox.push_client(
            &scope_a,
            PackageId::new("checklist"),
            &op_a
        ),
        Err(QueueClientError::WrongScope)
    );
    // Monotonic counter never reuses dot_a's number after switch.
    let next_on_b = switched_outbox
        .push(Payload::encode_wire("fresh-on-b").unwrap())
        .id()
        .expect("fresh delivery id");
    assert!(
        next_on_b > dot_a.counter,
        "delivery counter must stay strictly monotonic across host switch"
    );

    // Host A's persisted replica on disk still preserves the active editor draft (no silent draft loss).
    let preserved_a = PersistedReplica::load(&replica_a_dir)
        .expect("reload host A replica after host switch");
    assert_eq!(
        preserved_a.synced.crdt.shared_edit_text(&session, "title"),
        Some(manifest.editor.edited_title.as_str()),
        "host A active editor draft must not be silently lost"
    );
}
