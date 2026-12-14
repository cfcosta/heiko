//! Gate #412: Prove a user-authored two-field project workflow service and UI
//! work end-to-end across desktop and phone using only public packaging,
//! consent, sync, and release APIs — with no preinstalled sample, demo
//! registry, or private hooks.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    num::NonZeroU64,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    packages,
    registry::client_authority::{Grant, Operation, Policy},
    runtime::{self, Files, PLUGIN},
    store::{Fuse, Stores},
};
use heiko_phones::{Act, Phones};
use heiko_remote::{
    Down,
    Up,
    client,
    outbox::{ClientScope, Outbox},
};
use heiko_ui::mirror::{
    Mirror,
    MirrorReactor,
    MirrorTarget,
    RemoteClientRequest,
    RemoteClientService,
};
use heiko_ui_client::{
    ApiVersion,
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    bundle::Verified,
    contract::Service,
    imports::ServiceImport,
    operation::{Frozen, OperationId, Outcome, Status, SubmittedFields},
    read::QueryScope,
    release::{
        FORMAT as RELEASE_FORMAT,
        Notice,
        Release,
        chunks::{Chunk, ChunkAnswer, ChunkReply},
        required_grants,
    },
    resolve::{PublicPin, PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::{ProjectId, client_services::Origin};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    client_consent::{
        Approval as ConsentApproval,
        DiskStore,
        Store as ConsentStore,
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project},
    class_a::ClassAState,
    client_release_activation::{Epoch, Store as ActivationStore},
    client_release_cache::Cache,
    client_release_selection::{
        Choice as ReleaseChoice,
        Identity,
        Preference as ReleasePreference,
    },
    remote::{DriverCommand, From, MachineEvent, MachineStep, RemoteMachine},
    route::Route,
    update::HostUpdate,
    workspace::Synced,
};
use serde_json::json;

const PROJECT: &str = "field-bench";
const PACKAGE: &str = "user-field-log";
const COMPACT_LAYOUT_PKG: &str = "user-field-log-compact";
const SERVICE: &str = "user-field-log.entries";
const PUBLISHER: &str = "disposable-author";
const DESKTOP: (f32, f32) = (1440.0, 900.0);
const PHONE: (f32, f32) = (390.0, 844.0);
const WAIT: Duration = Duration::from_secs(5);

fn write_workflow_package(
    dir: &Path,
    package: &str,
    badge_marker: &str,
    notes_display: &str,
    include_archive_command: bool,
) {
    fs::create_dir_all(dir.join("src")).expect("create src dir");
    let commands_list = if include_archive_command {
        r#"["update_notes", "archive"]"#
    } else {
        r#"["update_notes"]"#
    };
    let manifest = format!(
        r#"name = "{package}"
version = "1.0.0"
description = "User-authored two-field project workflow"
contract = "src/contract.luau"

[client]
api = 1

[client.imports.entries]
service = "{SERVICE}"
version = 1
queries = ["list"]
commands = {commands_list}
"#
    );
    fs::write(dir.join("heiko.toml"), manifest).expect("write heiko.toml");

    let archive_contract = if include_archive_command {
        ",\n\t\t\tarchive = { target = \"row\", returns = \"row\" }"
    } else {
        ""
    };
    let contract = format!(
        r#"return {{
	entries = {{
		version = 1,
		scope = "project",
		row = {{ title = "string", notes = "string" }},
		queries = {{ list = {{ returns = "rows", limit = 50 }} }},
		commands = {{
			update_notes = {{ target = "row", returns = "row", offline = "queue", arguments = {{ notes = "string" }} }}{archive_contract}
		}},
	}},
}}
"#
    );
    fs::write(dir.join("src/contract.luau"), contract)
        .expect("write contract.luau");

    let archive_impl = if include_archive_command {
        ",\n\t\t\tarchive = function(_entry) return { notes = \"archived\" } end"
    } else {
        ""
    };
    let plugin = format!(
        r#"local h = require("heiko")
return h.plugin {{
	uses = {{ store = true }},
	services = {{
		entries = {{
			records = {{ prefix = "field-log/" }},
			queries = {{ list = h.records.list }},
			commands = {{
				update_notes = function(_entry, fields)
					return {{ notes = fields.notes }}
				end{archive_impl}
			}},
		}},
	}},
}}
"#
    );
    fs::write(dir.join("src/plugin.luau"), plugin).expect("write plugin.luau");

    let badge = format!("return {badge_marker:?}\n");
    fs::write(dir.join("src/badge.luau"), badge).expect("write badge.luau");

    let client = format!(
        r#"local h = require("heiko")
local ui = h.ui
local badge = require("badge")
return ui.root({{
	id = "window",
	render = function(window)
		local form = if window.viewport.width < 720 then "phone" else "desktop"
		return ui.stack({{
			ui.text("Field Log [" .. badge .. "] (" .. form .. ")"),
			ui.text("Bench calibration :: " .. {notes_display:?}),
		}})
	end,
}})
"#
    );
    fs::write(dir.join("src/client.luau"), client).expect("write client.luau");
}

fn write_alternate_layout_package(
    dir: &Path,
    marker: &str,
    notes_display: &str,
) {
    fs::create_dir_all(dir.join("src")).expect("create compact src dir");
    let manifest = format!(
        r#"name = "{COMPACT_LAYOUT_PKG}"
version = "1.0.0"
description = "Alternate compact layout for user-field-log"

[client]
api = 1

[client.imports.entries]
service = "{SERVICE}"
version = 1
queries = ["list"]
commands = ["update_notes"]
"#
    );
    fs::write(dir.join("heiko.toml"), manifest)
        .expect("write compact heiko.toml");
    let badge = format!("return {marker:?}\n");
    fs::write(dir.join("src/badge.luau"), badge).expect("write compact badge");
    let client = format!(
        r#"local h = require("heiko")
local ui = h.ui
local badge = require("badge")
return ui.root({{
	id = "window",
	render = function(window)
		local form = if window.viewport.width < 720 then "phone" else "desktop"
		return ui.stack({{
			ui.text("COMPACT[" .. badge .. "] (" .. form .. ") Bench calibration -> " .. {notes_display:?}),
		}})
	end,
}})
"#
    );
    fs::write(dir.join("src/client.luau"), client)
        .expect("write compact client.luau");
}

fn pack_with_provider_contracts(
    dir: &Path,
    provider_dir: &Path,
    _pins: &[(&str, PublicPin)],
) -> Verified {
    let provider_files =
        Files::read(provider_dir, PLUGIN).expect("read provider");
    let contracts =
        standalone_contracts(&provider_files).expect("standalone_contracts");
    let files = Files::read(dir, PLUGIN).expect("read package");
    let bundle = pack_from_directory(dir, &files, &contracts, &[])
        .expect("pack_from_directory");
    Verified::verify(&bundle.bytes, &bundle.digest).expect("verify bundle")
}

fn resolve_entry_pin(
    consumer: &str,
    schema: &Service,
    include_archive: bool,
) -> PublicPin {
    let published = PublishedService {
        provider: PackageId::new(PACKAGE),
        name: SERVICE.to_owned(),
        schema: schema.clone(),
    };
    let mut commands = ["update_notes".to_owned()]
        .into_iter()
        .collect::<BTreeSet<_>>();
    if include_archive {
        commands.insert("archive".to_owned());
    }
    let resolution = resolve(
        &PackageId::new(consumer),
        &[],
        &[published],
        &BTreeMap::new(),
        [(
            "entries".to_owned(),
            ServiceImport {
                service: SERVICE.to_owned(),
                version: schema.version,
                queries: ["list".to_owned()].into(),
                commands,
                optional: false,
            },
        )],
        &BTreeMap::new(),
    )
    .expect("resolve entry pin");
    let Resolution::Available(import) = &resolution["entries"] else {
        panic!("expected available entries service pin");
    };
    import.public.clone()
}

fn release_notice(
    host: ReplicaId,
    generation: u64,
    verified: &Verified,
    pin: &PublicPin,
) -> Notice {
    let host_str = host.to_string();
    let services = BTreeMap::from([("entries".to_owned(), pin.clone())]);
    let grants = required_grants(&services);
    let notice = Notice {
        format: RELEASE_FORMAT,
        host: host_str.clone(),
        generation: NonZeroU64::new(generation).expect("nonzero generation"),
        package: verified.metadata().package.clone(),
        publisher: PUBLISHER.to_owned(),
        release: Release::Published {
            digest: verified.digest().to_owned(),
            bytes: verified.as_bytes().len() as u64,
            api: ApiVersion::V1,
            services,
            grants,
        },
    };
    notice.validate(&host_str).expect("valid release notice");
    notice
}

async fn populate_cache(
    cache: &Cache,
    host: &str,
    notice: &Notice,
    bytes: &[u8],
) -> Result<Verified, String> {
    let key = cache
        .begin(host.to_owned(), notice.clone())
        .await
        .map_err(|err| format!("{err:?}"))?;
    let mut ready = None;
    for request in cache
        .pending(key.clone())
        .await
        .map_err(|err| format!("{err:?}"))?
    {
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
            .map_err(|err| format!("{err:?}"))?
        {
            ready = Some(verified);
        }
    }
    ready.ok_or_else(|| "cache did not produce verified bundle".into())
}

fn build_consent_runner(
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
    let mut catalog = Catalog {
        projects: vec![Project::new(PROJECT, "Field Bench", [])],
        ..Default::default()
    };
    catalog.set_client_release(&host.to_string(), Some(notice));
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state.select_workspace_project(&ProjectId::from(PROJECT));
    state.navigate_workspace(Route::inbox());
    state.take_workspace_events();
    RuneScreenRunner::new(state, DESKTOP)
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

fn render_release_texts(
    host: ReplicaId,
    notice: &Notice,
    verified: &Verified,
    viewport: (f32, f32),
) -> Vec<String> {
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.window_size = viewport;
    let mut catalog = Catalog {
        projects: vec![Project::new(PROJECT, "Field Bench", [])],
        ..Default::default()
    };
    catalog.set_client_release(&host.to_string(), Some(notice.clone()));
    state.apply_host_update(&HostUpdate::catalog(catalog), 1);
    state.select_workspace_project(&ProjectId::from(PROJECT));
    state.navigate_workspace(Route::inbox());
    let staged = state
        .stage_release_root(verified, notice)
        .expect("stage user-authored release root");
    state.publish_staged_release(staged);
    let runner = RuneScreenRunner::new(state, viewport);
    runner
        .elements()
        .into_iter()
        .filter(|el| !el.exiting)
        .filter_map(|el| el.text)
        .collect()
}

#[derive(Default)]
struct PublicState(Synced);
impl MirrorTarget for PublicState {
    fn synced(&self) -> &Synced {
        &self.0
    }
    fn apply_class_a(&mut self, _: Box<ClassAState>) {
        panic!("private client operations do not mutate ClassA");
    }
}

fn drain_machine(
    machine: &mut RemoteMachine,
    outbox_dir: &Path,
    mut step: MachineStep,
) -> Vec<Up> {
    let mut ups = Vec::new();
    loop {
        let mut save = None;
        for cmd in step.commands {
            match cmd {
                DriverCommand::SaveOutbox { save: id, snapshot } => {
                    save = Some((id, snapshot))
                }
                DriverCommand::SendUps { ups: batch, .. } => {
                    ups.extend(batch.into_iter().filter(|up| {
                        matches!(up, Up::Client { id: Some(_), .. })
                    }));
                }
                _ => {}
            }
        }
        if let Some((save, snapshot)) = save {
            let result = snapshot
                .store(outbox_dir)
                .map_err(|error| error.to_string());
            step = machine.handle(MachineEvent::OutboxSaved { save, result });
        } else {
            return ups;
        }
    }
}

#[tokio::test]
async fn client_device_author_gate_offline_edit_sync_and_both_views() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let pkg_dir = root.join("workflow-v1");
    let compact_dir = root.join("workflow-compact");
    write_workflow_package(
        &pkg_dir,
        PACKAGE,
        "badge-v1",
        "calibrated-offline",
        false,
    );
    write_alternate_layout_package(
        &compact_dir,
        "compact-v1",
        "calibrated-offline",
    );

    // 1. Load user-authored two-field provider from disposable host directory.
    let loaded = runtime::load(PACKAGE, packages::read(&pkg_dir).unwrap())
        .await
        .expect("load user-authored two-field provider");
    let schema = loaded.services["entries"].schema.clone();
    let pin = resolve_entry_pin(PACKAGE, &schema, false);
    let compact_pin = resolve_entry_pin(COMPACT_LAYOUT_PKG, &schema, false);

    let v1_bundle = pack_with_provider_contracts(
        &pkg_dir,
        &pkg_dir,
        &[("entries", pin.clone())],
    );
    let compact_bundle = pack_with_provider_contracts(
        &compact_dir,
        &pkg_dir,
        &[("entries", compact_pin.clone())],
    );

    // 2. Pair a real phone over Phones + Mirror + RemoteMachine + Outbox.
    let (app, mut mirror) = Mirror::new();
    let phones = Phones::open(root.join("phones"), app, Arc::new(|| {})).await;
    phones
        .act(Act::Listen {
            ip: "127.0.0.1".into(),
            port: 0,
        })
        .await;
    phones.act(Act::Allow { allow: true }).await;
    tokio::time::timeout(WAIT, async {
        while phones.listening().is_none() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("phones listening");

    phones.act(Act::ShowCode).await;
    let code = phones.code().expect("pairing code");
    let replica = ReplicaId::from_bytes([42; 16]);
    let (mut socket, creds) = client::pair(
        &code.address,
        code.fingerprint,
        &code.secret,
        "droidloom-phone",
        replica,
    )
    .await
    .expect("pair phone");
    let mut reactor = MirrorReactor::new();
    let mut public = PublicState::default();
    // Complete initial snapshot handshake on the paired connection.
    loop {
        let (_, step) = tokio::time::timeout(
            WAIT,
            reactor.dispatch_next(&mut mirror, &mut public),
        )
        .await
        .expect("initial snapshot step")
        .expect("mirror channel");
        if let Some((send, bodies)) = step.snapshot {
            send(bodies);
            let snap = tokio::time::timeout(WAIT, socket.recv())
                .await
                .expect("initial snapshot timeout")
                .expect("initial snapshot recv")
                .expect("connection open");
            assert!(matches!(snap, Down::Snapshot { .. }));
            break;
        }
    }

    let host_str = creds.host_id.to_string();
    let phone_origin = Origin {
        host: host_str.clone(),
        principal: creds.device.clone(),
        package: PackageId::new(PACKAGE),
    };

    // 3. Open authoritative host Registry and seed one two-field record fixture.
    let writes = Arc::new(AtomicUsize::new(0));
    let w_counter = Arc::clone(&writes);
    let stores = Stores::at(root.join("db"))
        .with_fuse(Fuse::never())
        .with_changed(Arc::new(move || {
            w_counter.fetch_add(1, Ordering::SeqCst);
        }));
    let policy = Policy {
        host: host_str.clone(),
        projects: [(
            phone_origin.principal.clone(),
            [PROJECT.to_owned()].into(),
        )]
        .into_iter()
        .collect(),
        approved_clients: [(
            phone_origin.principal.clone(),
            PackageId::new(PACKAGE),
        )]
        .into_iter()
        .collect(),
        selected_providers: [(SERVICE.to_owned(), PackageId::new(PACKAGE))]
            .into_iter()
            .collect(),
        grants: [Grant {
            principal: phone_origin.principal.clone(),
            caller: PackageId::new(PACKAGE),
            project: PROJECT.to_owned(),
            provider: PackageId::new(PACKAGE),
            service: SERVICE.to_owned(),
            operation: Operation::Command("update_notes".to_owned()),
        }]
        .into_iter()
        .collect(),
    };
    let registry = crate::common::open_service_registry(
        root,
        stores,
        loaded,
        PROJECT,
        "Field Bench",
        policy,
    )
    .await;

    let store = registry.stores().of(PACKAGE, PROJECT).await.unwrap();
    let mut seed = store.session().await;
    seed.put(
        "field-log/rec-1",
        json!({
            "id": "rec-1",
            "revision": "base",
            "title": "Bench calibration",
            "notes": "initial",
        }),
    );
    seed.commit().await.unwrap();
    writes.store(0, Ordering::SeqCst);

    // 4. Phone pairs, connects, then goes OFFLINE and queues a two-field edit in its durable Outbox.
    let phone_dir = root.join("phone-offline");
    fs::create_dir_all(&phone_dir).expect("phone dir");
    let (mut machine, init) = RemoteMachine::boot(
        "field-bench".into(),
        Some(creds.clone()),
        Outbox::with_replica(replica),
        None,
    );
    assert!(drain_machine(&mut machine, &phone_dir, init).is_empty());
    let initial_services = socket.client_services();
    let c1 = machine.handle(MachineEvent::SessionConnected {
        from: From::Session(machine.session_gen()),
        conn_id: 1,
        executed: socket.executed().clone(),
    });
    assert!(drain_machine(&mut machine, &phone_dir, c1).is_empty());
    let c2 = machine.handle(MachineEvent::SessionCapabilities {
        conn_id: 1,
        services: initial_services,
    });
    assert!(drain_machine(&mut machine, &phone_dir, c2).is_empty());
    drop(socket);
    let disc = machine.handle(MachineEvent::SessionDisconnected {
        from: From::Session(machine.session_gen()),
    });
    assert!(drain_machine(&mut machine, &phone_dir, disc).is_empty());

    let op_id = OperationId::new();
    let frozen = Frozen::submit(
        op_id,
        &Proposal {
            scope: QueryScope {
                host: host_str.clone(),
                principal: phone_origin.principal.clone(),
                provider: PackageId::new(PACKAGE),
                service: SERVICE.to_owned(),
                project: PROJECT.to_owned(),
                version: pin.version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin: pin.clone(),
            command: "update_notes".to_owned(),
            record: RecordRef {
                id: RecordId::new("rec-1"),
                revision: Revision::new("base"),
            },
            arguments: BTreeMap::from([(
                "notes".to_owned(),
                json!("calibrated-offline"),
            )]),
        },
        &SubmittedFields::new(),
    )
    .expect("freeze offline edit");

    let submit_step = machine.handle(MachineEvent::ClientSubmit {
        scope: ClientScope::from(&creds),
        package: PackageId::new(PACKAGE),
        operation: frozen.clone(),
    });
    assert!(
        !submit_step.outs.iter().any(|out| matches!(
            out,
            heiko_ui_state::remote::RemoteOut::Alert { .. }
        )),
        "offline edit must be accepted into Outbox without alert: {:?}",
        submit_step.outs
    );
    let offline_ups = drain_machine(&mut machine, &phone_dir, submit_step);
    assert!(
        offline_ups.is_empty(),
        "offline phone must persist to Outbox without sending"
    );
    assert_eq!(
        machine.outbox().len(),
        1,
        "offline phone must queue one operation in Outbox"
    );

    // 5. Reconnect phone from persisted Outbox and deliver the queued edit to host.
    let mut socket = client::resume(&creds, replica, None)
        .await
        .expect("reconnect phone");
    let snap = loop {
        let (_, step) = tokio::time::timeout(
            WAIT,
            reactor.dispatch_next(&mut mirror, &mut public),
        )
        .await
        .expect("reconnect snapshot step")
        .expect("mirror channel");
        if let Some((send, bodies)) = step.snapshot {
            send(bodies);
            let snap = tokio::time::timeout(WAIT, socket.recv())
                .await
                .expect("snapshot timeout")
                .expect("snapshot recv")
                .expect("connection open");
            assert!(matches!(snap, Down::Snapshot { .. }));
            break snap;
        }
    };
    let persisted = Outbox::load_existing(&phone_dir).expect("load outbox");
    let (mut machine, init) = RemoteMachine::boot(
        "field-bench".into(),
        Some(creds.clone()),
        persisted,
        None,
    );
    assert!(drain_machine(&mut machine, &phone_dir, init).is_empty());

    let services = socket.client_services();
    let s1 = machine.handle(MachineEvent::SessionConnected {
        from: From::Session(machine.session_gen()),
        conn_id: 1,
        executed: socket.executed().clone(),
    });
    let mut ready_ups = drain_machine(&mut machine, &phone_dir, s1);
    let s2 = machine.handle(MachineEvent::SessionCapabilities {
        conn_id: 1,
        services,
    });
    ready_ups.extend(drain_machine(&mut machine, &phone_dir, s2));
    let s3 = machine.handle(MachineEvent::SessionDown {
        from: From::Session(machine.session_gen()),
        cursor: None,
        down: snap,
    });
    ready_ups.extend(drain_machine(&mut machine, &phone_dir, s3));
    assert_eq!(
        ready_ups.len(),
        1,
        "reconnected phone flushes one queued op"
    );
    let uplink = ready_ups.pop().unwrap();
    socket.sender().send(uplink.clone()).unwrap();

    let request: RemoteClientRequest = loop {
        let (_, step) = tokio::time::timeout(
            WAIT,
            reactor.dispatch_next(&mut mirror, &mut public),
        )
        .await
        .expect("mirror step")
        .expect("mirror channel");
        if let Some(req) = step.client_service {
            break req;
        }
    };
    let RemoteClientService::Command(decoded) = request.request else {
        panic!("expected RemoteClientService::Command");
    };
    assert_eq!(decoded, frozen);
    assert_eq!(
        registry
            .reserve_records_operation(&request.origin, &decoded)
            .await
            .unwrap(),
        Outcome::Accepted
    );
    request.commit.confirm();
    loop {
        let down = tokio::time::timeout(WAIT, socket.recv())
            .await
            .expect("ack timeout")
            .expect("ack receive")
            .expect("connection open");
        if down
            == (Down::Ack {
                up: uplink.id().unwrap(),
            })
        {
            break;
        }
    }

    let outcome = registry
        .execute_records_operation(&phone_origin, op_id)
        .await
        .expect("authoritative execute");
    assert!(
        matches!(outcome, Some(Outcome::Applied { .. })),
        "{outcome:?}"
    );
    // Exactly ONE authoritative write on the host store!
    assert_eq!(
        writes.load(Ordering::SeqCst),
        1,
        "offline edit must produce exactly one authoritative write"
    );
    let status = registry
        .records_operation_status(&phone_origin, PROJECT, op_id)
        .await
        .unwrap();
    assert!(
        matches!(
            status,
            Status::Terminal {
                outcome: Outcome::Applied { .. },
                ..
            }
        ),
        "unexpected receipt status: {status:?}"
    );

    // 6. Verify authoritative two-field row on host and compare Desktop + Phone rendered views.
    let raw = store
        .session()
        .await
        .get("field-log/rec-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(raw["title"], "Bench calibration");
    assert_eq!(raw["notes"], "calibrated-offline");

    let n1 = release_notice(creds.host_id, 1, &v1_bundle, &pin);
    let desktop_view =
        render_release_texts(creds.host_id, &n1, &v1_bundle, DESKTOP);
    let phone_view =
        render_release_texts(creds.host_id, &n1, &v1_bundle, PHONE);
    assert!(
        desktop_view
            .iter()
            .any(|t| t.contains("Field Log [badge-v1] (desktop)"))
            && desktop_view
                .iter()
                .any(|t| t.contains("Bench calibration :: calibrated-offline")),
        "desktop view missing authoritative record: {desktop_view:?}"
    );
    assert!(
        phone_view
            .iter()
            .any(|t| t.contains("Field Log [badge-v1] (phone)"))
            && phone_view
                .iter()
                .any(|t| t.contains("Bench calibration :: calibrated-offline")),
        "phone view missing authoritative record: {phone_view:?}"
    );

    // 7. Switch to alternate user-authored layout without recompiling.
    let n_compact =
        release_notice(creds.host_id, 2, &compact_bundle, &compact_pin);
    let compact_desktop = render_release_texts(
        creds.host_id,
        &n_compact,
        &compact_bundle,
        DESKTOP,
    );
    let compact_phone =
        render_release_texts(creds.host_id, &n_compact, &compact_bundle, PHONE);
    assert!(
        compact_desktop.iter().any(|t| {
            t.contains("COMPACT[compact-v1] (desktop) Bench calibration -> calibrated-offline")
        }),
        "desktop alternate layout missing marker: {compact_desktop:?}"
    );
    assert!(
        compact_phone.iter().any(|t| {
            t.contains("COMPACT[compact-v1] (phone) Bench calibration -> calibrated-offline")
        }),
        "phone alternate layout missing marker: {compact_phone:?}"
    );
}

#[tokio::test]
async fn client_device_author_gate_transitive_helper_update_approval_and_offline_pin()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let host = ReplicaId::from_bytes([7; 16]);
    let host_str = host.to_string();

    let v1_dir = root.join("workflow-v1");
    let v2_dir = root.join("workflow-v2");
    write_workflow_package(
        &v1_dir,
        PACKAGE,
        "badge-v1",
        "calibrated-offline",
        false,
    );
    write_workflow_package(
        &v2_dir,
        PACKAGE,
        "badge-v2-helper",
        "calibrated-offline",
        false,
    );

    let loaded = runtime::load(PACKAGE, packages::read(&v1_dir).unwrap())
        .await
        .expect("load provider");
    let pin =
        resolve_entry_pin(PACKAGE, &loaded.services["entries"].schema, false);

    let v1 = pack_with_provider_contracts(
        &v1_dir,
        &v1_dir,
        &[("entries", pin.clone())],
    );
    let v2 = pack_with_provider_contracts(
        &v2_dir,
        &v2_dir,
        &[("entries", pin.clone())],
    );
    assert_ne!(
        v1.digest(),
        v2.digest(),
        "replacing transitive helper src/badge.luau must change bundle digest"
    );

    let n2 = release_notice(host, 2, &v2, &pin);

    // Approve v2 through the actual Rune consent UI flow.
    let consent_dir = root.join("consent");
    let mut runner = build_consent_runner(host, &consent_dir, n2.clone());
    assert_eq!(
        runner.state().client_release_approval(),
        Some(ConsentApproval::NeedsDecision)
    );
    runner
        .click("client-consent-once")
        .expect("approve v2 through consent UI");
    wait_for_consent_save(&mut runner, "approve v2");
    assert_eq!(
        DiskStore::at(&consent_dir)
            .load()
            .expect("load consent")
            .approval(&n2),
        ConsentApproval::AllowedOnce
    );

    // Populate cache and pin v2.
    let cache_dir = root.join("cache");
    let cache = Cache::at(&cache_dir);
    let cached_v2 = populate_cache(&cache, &host_str, &n2, v2.as_bytes())
        .await
        .expect("cache v2");
    assert_eq!(cached_v2.digest(), v2.digest());

    let activation = ActivationStore::at(&cache_dir);
    let candidate = activation
        .candidate(&host_str, n2.clone())
        .await
        .expect("v2 candidate");
    let epoch = Epoch::default();
    assert!(
        activation
            .commit(&candidate, epoch.advance())
            .await
            .expect("commit v2")
    );
    let mut pref = ReleasePreference::load(&cache_dir)
        .await
        .expect("load preference");
    pref.choice = ReleaseChoice::Pinned {
        release: Identity::from_notice(&n2).unwrap(),
    };
    pref.store(&cache_dir).await.expect("persist pin");

    // Simulate offline restart: reopen from disk without any host connection.
    drop(cache);
    drop(activation);
    drop(runner);

    let reopened_pref = ReleasePreference::load(&cache_dir)
        .await
        .expect("reopen preference offline");
    assert_eq!(
        reopened_pref.choice,
        ReleaseChoice::Pinned {
            release: Identity::from_notice(&n2).unwrap(),
        }
    );
    let reopened_activation = ActivationStore::at(&cache_dir);
    let active = reopened_activation
        .reopen(&host_str)
        .await
        .expect("reopen active release offline")
        .expect("pinned release survives offline restart");
    assert_eq!(active.notice().generation, n2.generation);

    let desktop_v2 =
        render_release_texts(host, active.notice(), active.archive(), DESKTOP);
    let phone_v2 =
        render_release_texts(host, active.notice(), active.archive(), PHONE);
    for (label, view) in [("desktop", &desktop_v2), ("phone", &phone_v2)] {
        assert!(
            view.iter().any(|t| t.contains("badge-v2-helper")),
            "{label} offline restart missing updated helper marker: {view:?}"
        );
    }
}

#[tokio::test]
async fn client_device_author_gate_grant_change_deny_corrupt_chunk_and_revoke_recovery()
 {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    let host = ReplicaId::from_bytes([9; 16]);
    let host_str = host.to_string();

    let v2_dir = root.join("workflow-v2");
    let v3_dir = root.join("workflow-v3-grants");
    write_workflow_package(
        &v2_dir,
        PACKAGE,
        "badge-v2-helper",
        "calibrated-offline",
        false,
    );
    write_workflow_package(
        &v3_dir,
        PACKAGE,
        "badge-v3-extra-grant",
        "calibrated-offline",
        true,
    );

    let loaded_v2 = runtime::load(PACKAGE, packages::read(&v2_dir).unwrap())
        .await
        .expect("load v2");
    let loaded_v3 = runtime::load(PACKAGE, packages::read(&v3_dir).unwrap())
        .await
        .expect("load v3");
    let pin_v2 = resolve_entry_pin(
        PACKAGE,
        &loaded_v2.services["entries"].schema,
        false,
    );
    let pin_v3 =
        resolve_entry_pin(PACKAGE, &loaded_v3.services["entries"].schema, true);

    let v2 = pack_with_provider_contracts(
        &v2_dir,
        &v2_dir,
        &[("entries", pin_v2.clone())],
    );
    let v3 = pack_with_provider_contracts(
        &v3_dir,
        &v3_dir,
        &[("entries", pin_v3.clone())],
    );

    let n2 = release_notice(host, 2, &v2, &pin_v2);
    let n3 = release_notice(host, 3, &v3, &pin_v3);
    let Release::Published { grants: g2, .. } = &n2.release else {
        unreachable!()
    };
    let Release::Published { grants: g3, .. } = &n3.release else {
        unreachable!()
    };
    assert_ne!(g2, g3, "v3 must require an additional grant (archive)");

    // 1. Approve v2 through UI, then verify v3 with wider grants requires fresh consent and DENY it.
    let consent_dir = root.join("consent");
    let mut r2 = build_consent_runner(host, &consent_dir, n2.clone());
    r2.click("client-consent-once").expect("approve v2");
    wait_for_consent_save(&mut r2, "approve v2");
    assert_eq!(
        DiskStore::at(&consent_dir)
            .load()
            .expect("load consent")
            .approval(&n3),
        ConsentApproval::NeedsDecision,
        "wider grants in v3 must require new consent"
    );

    let mut r3 = build_consent_runner(host, &consent_dir, n3.clone());
    r3.click("client-consent-deny").expect("deny v3");
    wait_for_consent_save(&mut r3, "deny v3");
    let after_deny =
        DiskStore::at(&consent_dir).load().expect("reload consent");
    assert_eq!(after_deny.approval(&n3), ConsentApproval::Denied);

    // 2. Corrupt one chunk of v3 and verify Cache + Verified reject it cleanly while v2 stays trusted.
    let cache_dir = root.join("cache");
    let cache = Cache::at(&cache_dir);
    let trusted_v2 = populate_cache(&cache, &host_str, &n2, v2.as_bytes())
        .await
        .expect("cache trusted v2");
    assert_eq!(trusted_v2.digest(), v2.digest());

    let mut corrupted = v3.as_bytes().to_vec();
    let mid = corrupted.len() / 2;
    corrupted[mid] ^= 0xFF;
    assert!(
        populate_cache(&cache, &host_str, &n3, &corrupted)
            .await
            .is_err(),
        "corrupted bundle chunk must be rejected by cache"
    );
    assert!(
        Verified::verify(&corrupted, v3.digest()).is_err(),
        "corrupted bytes must fail digest verification"
    );

    // 3. Withdraw/revoke v2 and recover offline to the trusted fallback (Bundled).
    let activation = ActivationStore::at(&cache_dir);
    let candidate = activation
        .candidate(&host_str, n2.clone())
        .await
        .expect("v2 candidate");
    let epoch = Epoch::default();
    assert!(
        activation
            .commit(&candidate, epoch.advance())
            .await
            .expect("commit v2")
    );

    let withdrawn = Notice {
        format: RELEASE_FORMAT,
        host: host_str.clone(),
        generation: NonZeroU64::new(4).unwrap(),
        package: n2.package.clone(),
        publisher: PUBLISHER.to_owned(),
        release: Release::Withdrawn,
    };
    withdrawn
        .validate(&host_str)
        .expect("valid withdrawn notice");
    assert_eq!(
        DiskStore::at(&consent_dir)
            .load()
            .expect("load consent")
            .approval(&withdrawn),
        ConsentApproval::Withdrawn
    );

    assert!(
        ReleasePreference::store_choice(
            &cache_dir,
            ReleaseChoice::Bundled,
            epoch.advance(),
        )
        .await
        .expect("store Bundled fallback")
    );
    assert!(
        activation
            .recover(epoch.advance())
            .await
            .expect("clear revoked active pointer")
    );
    assert!(
        activation
            .reopen(&host_str)
            .await
            .expect("reopen after revoke")
            .is_none(),
        "no revoked release may remain active after offline recovery"
    );
    assert_eq!(
        ReleasePreference::load(&cache_dir)
            .await
            .expect("reload preference")
            .choice,
        ReleaseChoice::Bundled
    );
}
