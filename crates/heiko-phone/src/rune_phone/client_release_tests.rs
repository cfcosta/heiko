use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};

use heiko_remote::{
    Credentials,
    outbox::{ClientScope, Outbox},
    wire::ClientServices,
};
use heiko_ui_client::{
    ApiVersion,
    PackageId,
    release::{
        FORMAT,
        Notice,
        Release,
        chunks::{Chunk, ChunkAnswer, ChunkReply},
    },
};
use heiko_ui_rune::RuneScreenRunner;
use heiko_ui_state::{
    catalog::Catalog,
    client_release_activation::Store,
    client_release_cache::Cache,
    client_release_selection::{Choice, Preference},
    remote,
    update::HostUpdate,
};

use super::{
    client_phone_vm_tests::{archive, archive_with_entry, visible},
    client_scope_tests::{credentials, operation},
    *,
};

const FIRST: &str = "The first approved layout";
const SECOND: &str = "The second approved layout";

fn open(path: &Path, credentials: &Credentials) -> PhoneRuneState {
    remote::store(path, Some(credentials)).unwrap();
    PhoneRuneState::connect(Platform {
        dir: path.to_owned(),
        name: "Offline phone".into(),
        scan: Arc::new(|| panic!("activation must not open the camera")),
    })
    .unwrap()
}

async fn cached(
    path: &Path,
    host: &str,
    generation: u64,
    helper: &str,
) -> Notice {
    cached_archive(path, host, generation, archive(1, helper)).await
}

async fn cached_archive(
    path: &Path,
    host: &str,
    generation: u64,
    archive: (Vec<u8>, String),
) -> Notice {
    let (bytes, digest) = archive;
    let notice = Notice {
        format: FORMAT,
        host: host.to_owned(),
        generation: generation.try_into().unwrap(),
        package: PackageId::new("heiko-default-root"),
        publisher: "layout-owner".into(),
        release: Release::Published {
            digest,
            bytes: bytes.len() as u64,
            api: ApiVersion::V1,
            grants: Vec::new(),
            services: BTreeMap::new(),
        },
    };
    let cache = Cache::at(path);
    let key = cache.begin(host.to_owned(), notice.clone()).await.unwrap();
    let pending = cache.pending(key.clone()).await.unwrap();
    if pending.is_empty() {
        let verified = cache.ready(key).await.unwrap().unwrap();
        assert_eq!(
            verified.digest(),
            heiko_ui_client::bundle::bundle_digest(&bytes)
        );
        return notice;
    }
    assert_eq!(pending.len(), 1);
    let request = pending.into_iter().next().unwrap();
    let reply = ChunkReply {
        request,
        answer: ChunkAnswer::Ready {
            chunk: Chunk {
                total: bytes.len() as u64,
                offset: 0,
                bytes,
            },
        },
    };
    assert!(
        cache
            .accept(key, host.to_owned(), reply)
            .await
            .unwrap()
            .is_some()
    );
    notice
}

fn announce(phone: &mut PhoneRuneState, notice: Notice) {
    let mut catalog = Catalog::default();
    catalog.set_client_release(&notice.host.clone(), Some(notice));
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(catalog)));
}

fn checkpoint(phone: &PhoneRuneState, path: &Path) {
    phone
        .shell
        .with_workspace(|workspace| workspace.persisted_replica())
        .store(path)
        .unwrap();
}

fn click(phone: &mut PhoneRuneState, key: &str) {
    let mut runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
    runner.click(key).unwrap();
    std::mem::swap(runner.state_mut(), &mut phone.shell);
}

fn shown(phone: &PhoneRuneState, marker: &str) -> bool {
    visible(
        &RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT),
        marker,
    )
}

#[track_caller]
fn until(
    phone: &mut PhoneRuneState,
    mut reached: impl FnMut(&PhoneRuneState) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        phone.poll();
        if reached(phone) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "phone did not reach the expected state: {:?}",
            phone.last_alert
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

async fn follow(path: &Path, host: &str) {
    let mut preference = Preference::default();
    preference.choice = Choice::Follow {
        host: host.to_owned(),
    };
    preference.store(path).await.unwrap();
}

#[tokio::test]
async fn client_release_activate_restores_offline_and_rollback_keeps_submitted_id()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let desk = credentials(7, &"d".repeat(22));
    let host = desk.host_id.to_string();
    let scope = ClientScope::from(&desk);
    let mut outbox = Outbox::load(path);
    outbox.bind_host(desk.host_id);
    outbox.bind_client_scope(&scope);
    assert!(outbox.note_client_services(&scope, Some(ClientServices::V1)));
    outbox.store(path).unwrap();
    follow(path, &host).await;
    let first = cached(path, &host, 1, &format!("return {FIRST:?}")).await;
    let second = cached(path, &host, 2, &format!("return {SECOND:?}")).await;
    let mut phone = open(path, &desk);
    announce(&mut phone, first.clone());
    assert!(
        !shown(&phone, FIRST),
        "an unapproved VM must stay off screen"
    );
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, FIRST));
    assert_eq!(
        Store::at(path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &first
    );

    let frozen = operation("preserved-target");
    let id = frozen.request().id;
    phone.remote.as_ref().unwrap().events_tx.submit_client(
        scope.clone(),
        first.package.clone(),
        frozen.clone(),
    );
    until(&mut phone, |phone| {
        phone.shell.client_operations.contains_key(&id)
    });
    let submitted = phone.shell.client_operations[&id].clone();
    announce(&mut phone, second.clone());
    until(&mut phone, |phone| shown(phone, SECOND));
    assert_eq!(phone.shell.client_operations[&id], submitted);
    assert_eq!(
        Store::at(path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &second
    );

    let rollback = cached(path, &host, 3, &format!("return {FIRST:?}")).await;
    announce(&mut phone, rollback.clone());
    until(&mut phone, |phone| shown(phone, FIRST));
    assert_eq!(phone.shell.client_operations[&id], submitted);
    assert_eq!(
        Store::at(path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &rollback
    );
    assert_ne!(first.generation, rollback.generation);
    checkpoint(&phone, path);
    phone.stop();
    let durable = Outbox::load(path);
    let mut operations = durable.client_operations(&scope);
    assert_eq!(operations.next().unwrap().frozen().unwrap(), frozen);
    assert!(operations.next().is_none());

    let mut restarted = open(path, &desk);
    until(&mut restarted, |phone| {
        shown(phone, FIRST) && phone.shell.client_operations.contains_key(&id)
    });
    assert_eq!(restarted.shell.client_operations.len(), 1);
    assert_eq!(
        restarted.shell.client_operations[&id].target,
        submitted.target
    );
    click(&mut restarted, "phone-client-recover");
    until(&mut restarted, |_| {
        fs::read(path.join("client-active.json"))
            .is_ok_and(|bytes| bytes == b"null")
    });
    restarted.stop();
    let mut recovered = open(path, &desk);
    assert!(!shown(&recovered, FIRST));
    assert!(!recovered.poll() || !shown(&recovered, FIRST));
    recovered.stop();
}

#[tokio::test]
async fn client_release_activate_invalid_frame_and_write_failure_preserve_previous()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let desk = credentials(8, &"d".repeat(22));
    let host = desk.host_id.to_string();
    follow(path, &host).await;
    let valid = cached(path, &host, 1, &format!("return {FIRST:?}")).await;
    let invalid = cached(path, &host, 2, "error('rejected first frame')").await;
    let next = cached(path, &host, 3, &format!("return {SECOND:?}")).await;
    let mut phone = open(path, &desk);
    announce(&mut phone, valid.clone());
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, FIRST));
    checkpoint(&phone, path);
    let pointer = path.join("client-active.json");
    let prior = fs::read(&pointer).unwrap();
    announce(&mut phone, invalid);
    phone.stop();

    let mut phone = open(path, &desk);
    until(&mut phone, |phone| shown(phone, FIRST));
    announce(&mut phone, cached(path, &host, 4, "return {}").await);
    for _ in 0..30 {
        phone.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(fs::read(&pointer).unwrap(), prior);
    assert!(shown(&phone, FIRST));
    fs::remove_file(&pointer).unwrap();
    fs::create_dir(&pointer).unwrap();
    // A fresh published generation is eligible to reach the failing write.
    let next = Notice {
        generation: 5.try_into().unwrap(),
        ..next
    };
    announce(&mut phone, next);
    for _ in 0..30 {
        phone.poll();
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(pointer.is_dir());
    assert!(shown(&phone, FIRST));
    assert!(!shown(&phone, SECOND));
    fs::remove_dir(&pointer).unwrap();
    fs::write(&pointer, prior).unwrap();
    phone.stop();
    let mut restarted = open(path, &desk);
    until(&mut restarted, |phone| shown(phone, FIRST));
    restarted.stop();
}

#[tokio::test]
async fn client_release_activate_withdrawal_revoke_and_host_switch_fail_closed()
{
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let desk = credentials(9, &"d".repeat(22));
    let host = desk.host_id.to_string();
    follow(path, &host).await;
    let first = cached(path, &host, 1, &format!("return {FIRST:?}")).await;
    let next = cached(path, &host, 3, &format!("return {SECOND:?}")).await;
    let mut phone = open(path, &desk);
    announce(&mut phone, first.clone());
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, FIRST));
    let withdrawn = Notice {
        generation: 2.try_into().unwrap(),
        release: Release::Withdrawn,
        ..first
    };
    announce(&mut phone, withdrawn);
    assert!(!shown(&phone, FIRST));
    let broken = cached(path, &host, 4, "error('no replacement')").await;
    announce(&mut phone, broken);
    checkpoint(&phone, path);
    phone.stop();

    let mut phone = open(path, &desk);
    until(&mut phone, |phone| shown(phone, "packaged-root-recovery"));
    assert!(
        !shown(&phone, FIRST),
        "withdrawal survives a newer broken offer"
    );

    let newest = Notice {
        generation: 5.try_into().unwrap(),
        ..next
    };
    announce(&mut phone, newest.clone());
    until(&mut phone, |phone| shown(phone, SECOND));
    click(&mut phone, "client-consent-review");
    click(&mut phone, "client-consent-revoke");
    assert!(!shown(&phone, SECOND));
    until(&mut phone, |phone| {
        phone.shell.client_release_approval()
            == Some(heiko_ui_rune::client_consent::Approval::Denied)
            && fs::read_to_string(path.join("client-approval.json"))
                .is_ok_and(|s| s.contains("revoked"))
    });
    checkpoint(&phone, path);
    phone.stop();
    let mut phone = open(path, &desk);
    until(&mut phone, |phone| shown(phone, "packaged-root-recovery"));
    assert!(!shown(&phone, SECOND));

    let other = credentials(10, &"e".repeat(22));
    phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(
        ClientScope::from(&other),
    )));
    assert!(!shown(&phone, SECOND));
    phone.stop();
    let mut swapped = open(path, &other);
    until(&mut swapped, |phone| shown(phone, "packaged-root-recovery"));
    assert!(!shown(&swapped, SECOND));
    swapped.stop();
}

#[tokio::test]
async fn client_release_activate_crash_before_and_after_pointer_commit() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let desk = credentials(11, &"d".repeat(22));
    let host = desk.host_id.to_string();
    let pointer = path.join("client-active.json");
    follow(path, &host).await;
    let first = cached(path, &host, 1, &format!("return {FIRST:?}")).await;
    let next = cached(path, &host, 2, &format!("return {SECOND:?}")).await;
    let broken =
        cached(path, &host, 3, "error('deliberately broken successor')").await;
    let mut phone = open(path, &desk);
    announce(&mut phone, first.clone());
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, FIRST));
    let prior = fs::read(&pointer).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.join("client-active.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    announce(&mut phone, next.clone());
    until(&mut phone, |phone| {
        phone.client_release.as_ref().unwrap().has_staged()
    });
    assert_eq!(fs::read(&pointer).unwrap(), prior);
    assert!(shown(&phone, FIRST));
    announce(&mut phone, broken);
    checkpoint(&phone, path);
    assert!(!phone.client_release.as_ref().unwrap().has_staged());
    drop(lock);
    phone.stop();

    let mut phone = open(path, &desk);
    until(&mut phone, |phone| shown(phone, FIRST));
    assert_eq!(fs::read(&pointer).unwrap(), prior);
    let final_offer = Notice {
        generation: 4.try_into().unwrap(),
        ..next
    };
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path.join("client-active.lock"))
        .unwrap();
    lock.try_lock().unwrap();
    announce(&mut phone, final_offer.clone());
    checkpoint(&phone, path);
    until(&mut phone, |phone| {
        phone.client_release.as_ref().unwrap().has_staged()
    });
    drop(lock);
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::read(&pointer).unwrap() == prior {
        assert!(
            Instant::now() < deadline,
            "pointer write never reached the durable boundary"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(shown(&phone, FIRST));
    assert!(!shown(&phone, SECOND));
    phone.stop();

    let mut restarted = open(path, &desk);
    until(&mut restarted, |phone| shown(phone, SECOND));
    assert_eq!(
        Store::at(path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &final_offer
    );
    restarted.stop();
}

fn submission_phone(
    path: &Path,
    desk: &Credentials,
    capable: bool,
) -> PhoneRuneState {
    let scope = ClientScope::from(desk);
    let mut outbox = Outbox::load(path);
    outbox.bind_host(desk.host_id);
    outbox.bind_client_scope(&scope);
    if capable {
        assert!(outbox.note_client_services(&scope, Some(ClientServices::V1)));
    }
    outbox.store(path).unwrap();
    let mut phone = open(path, desk);
    until(&mut phone, |phone| {
        phone.shell.client_scope.as_ref() == Some(&scope)
    });
    phone
}

fn submission_page(
    phone: &mut PhoneRuneState,
    scope: &ClientScope,
    queued: bool,
) -> Arc<heiko_ui_rune::shell::client_page::Mounted> {
    use heiko_ui_client::{
        RecordId,
        Revision,
        contract::ServiceContract,
        imports::ServiceImport,
        read::{Page, RawPage, RawRecord, ReadState},
        resolve::{PublishedService, Resolution, Resolutions, resolve},
    };
    use heiko_ui_client_luau::{Program, list_page::ListPage};
    use heiko_ui_plugin::client_services::Origin;
    use heiko_ui_rune::shell::client_page::Mounted;
    use heiko_ui_state::catalog::Project;
    use serde_json::json;

    let package = PackageId::new("tracker-panel");
    let mut spec = json!({
        "tasks": {
            "version": 1, "scope": "project",
            "row": {"title": "string", "done": "boolean"},
            "queries": {"list": {"returns": "rows", "limit": 20}},
            "commands": {"finish": {"target": "row", "returns": "row"}},
        }
    });
    if queued {
        spec["tasks"]["commands"]["finish"]["offline"] = json!("queue");
    }
    let contract = ServiceContract::parse_json(&spec.to_string()).unwrap();
    let schema = &contract.0["tasks"];
    let pins = resolve(
        &package,
        &[],
        &[PublishedService {
            provider: PackageId::new("tracker"),
            name: "tracker.tasks".to_owned(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "tasks".to_owned(),
            ServiceImport {
                service: "tracker.tasks".to_owned(),
                version: schema.version,
                queries: ["list".to_owned()].into(),
                commands: ["finish".to_owned()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolution::Available(pin) = &pins["tasks"] else {
        panic!("paired page pin")
    };
    let program = Program::v1(package.clone(), [("client".to_owned(), r#"
local h = require('heiko')
local tasks = h.services.tasks
return h.ui.project_page {id = 'tasks', title = 'Paired checklist', body = tasks.list():each(function(row)
    return h.ui.button('Finish ' .. row.title, tasks.finish(row))
end)}
"#.to_owned())].into());
    let mounted = Mounted::new(
        ListPage::load(program, "client".to_owned(), &pins).unwrap(),
        Origin {
            host: scope.host.to_string(),
            principal: scope.pairing.clone(),
            package,
        },
        "work".to_owned(),
        1,
    )
    .unwrap();
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(Catalog {
        projects: vec![Project::new("work", "Work", [])],
        ..Catalog::default()
    })));
    phone.shell.select_workspace_project(&"work".into());
    phone.shell.mount_client_page(Arc::clone(&mounted)).unwrap();
    phone.shell.open_client_page(mounted.address()).unwrap();
    let page = Page::validate(
        mounted.query().clone(),
        RawPage {
            snapshot: Revision::new("v1"),
            rows: vec![RawRecord {
                id: RecordId::new("9007199254740993"),
                revision: Revision::new("v1"),
                fields: [
                    ("title".to_owned(), json!("Invoice")),
                    ("done".to_owned(), json!(false)),
                ]
                .into(),
            }],
            next: None,
        },
        &pin.queries["list"],
        &pin.row,
    )
    .unwrap();
    mounted.publish(&ReadState::Ready(page)).unwrap();
    mounted
}

fn queue_from_phone_press(
    phone: &mut PhoneRuneState,
    scope: &ClientScope,
    offline: bool,
) -> heiko_ui_rune::shell::client_page::Submission {
    let mounted = submission_page(phone, scope, offline);
    press_paired_invoice(phone);
    let [submission] = phone.shell.pending_client_submissions() else {
        panic!("exactly one native page command")
    };
    assert_eq!(submission.initiator, mounted.mount());
    assert_eq!(submission.origin.host, scope.host.to_string());
    assert_eq!(submission.origin.principal, scope.pairing);
    assert_eq!(submission.operation.request().project, "work");
    assert_eq!(
        submission.operation.request().target.id.as_str(),
        "9007199254740993"
    );
    assert_eq!(
        submission.operation.request().target.revision.as_str(),
        "v1"
    );
    submission.clone()
}

fn press_paired_invoice(phone: &mut PhoneRuneState) {
    let runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
    let button = runner
        .elements()
        .into_iter()
        .find(|el| !el.exiting && el.label.as_deref() == Some("Finish Invoice"))
        .and_then(|el| el.key)
        .expect("real paired page action");
    click(phone, &button);
    click(phone, &button);
}

#[test]
fn phone_client_submission_persists_the_real_pressed_command_and_restores_exactly_once()
 {
    let root = tempfile::tempdir().unwrap();
    let desk = credentials(7, "original-pairing");
    let scope = ClientScope::from(&desk);
    let path = root.path();
    let mut phone = submission_phone(path, &desk, true);
    let submission = queue_from_phone_press(&mut phone, &scope, true);
    let id = submission.operation.request().id;
    until(&mut phone, |phone| {
        phone.shell.client_operations.contains_key(&id)
            && Outbox::load(path).client_operations(&scope).count() == 1
    });
    for _ in 0..32 {
        phone.poll();
    }
    assert!(phone.shell.pending_client_submissions().is_empty());
    let durable = Outbox::load(path);
    let record = durable.client_operations(&scope).next().unwrap();
    assert_eq!(record.frozen(), Some(submission.operation.clone()));
    let dot = record.dot();
    phone.stop();
    drop(phone);
    let mut restarted = open(path, &desk);
    until(&mut restarted, |phone| {
        phone.shell.client_operations.contains_key(&id)
    });
    let durable = Outbox::load(path);
    let [record] = durable
        .client_operations(&scope)
        .collect::<Vec<_>>()
        .try_into()
        .ok()
        .unwrap();
    assert_eq!(record.dot(), dot);
    assert_eq!(record.frozen(), Some(submission.operation));
}

#[test]
fn phone_client_submission_rejects_ineligible_offline_and_replaced_pairing() {
    for (known, offline) in [(false, true), (true, false)] {
        let root = tempfile::tempdir().unwrap();
        let desk = credentials(7, "original-pairing");
        let scope = ClientScope::from(&desk);
        let mut phone = submission_phone(root.path(), &desk, known);
        let _ = queue_from_phone_press(&mut phone, &scope, offline);
        until(&mut phone, |phone| {
            phone.last_alert.as_ref().is_some_and(|(title, _)| {
                title == "Could not queue this change"
            })
        });
        assert!(phone.shell.pending_client_submissions().is_empty());
        assert_eq!(
            Outbox::load(root.path()).client_operations(&scope).count(),
            0
        );
    }
    let root = tempfile::tempdir().unwrap();
    let desk = credentials(7, "original-pairing");
    let scope = ClientScope::from(&desk);
    let replacement = ClientScope::from(&credentials(7, "replacement-pairing"));
    let mut phone = submission_phone(root.path(), &desk, true);
    let _ = queue_from_phone_press(&mut phone, &scope, true);
    phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(
        replacement.clone(),
    )));
    phone.apply_remote_out(RemoteOut::ClientScopeChanged(Some(scope.clone())));
    for _ in 0..32 {
        phone.poll();
    }
    assert!(phone.shell.pending_client_submissions().is_empty());
    let retained = Outbox::load(root.path());
    assert_eq!(retained.client_operations(&scope).count(), 0);
    assert_eq!(retained.client_operations(&replacement).count(), 0);
}

#[test]
fn phone_client_submission_refuses_a_disarmed_page_before_handoff() {
    let root = tempfile::tempdir().unwrap();
    let desk = credentials(7, "original-pairing");
    let scope = ClientScope::from(&desk);
    let mut phone = submission_phone(root.path(), &desk, true);
    let page = submission_page(&mut phone, &scope, true);
    press_paired_invoice(&mut phone);
    assert_eq!(phone.shell.pending_client_submissions().len(), 1);
    page.disarm();
    for _ in 0..32 {
        phone.poll();
    }
    assert!(phone.shell.pending_client_submissions().is_empty());
    assert_eq!(
        Outbox::load(root.path()).client_operations(&scope).count(),
        0
    );
}

#[path = "../../../heiko-demo/tests/fixtures/client-checklist/installed.rs"]
mod garden;

#[test]
fn phone_client_submission_replays_one_real_provider_effect_after_reconnect() {
    use heiko_luau_plugins_host::registry::client_authority::{
        Grant,
        Operation,
        Policy,
    };
    use heiko_phones::{Act, Phones};
    use heiko_ui::mirror::Mirror;
    use heiko_ui_client::{contract::OfflinePolicy, read::ReadState};
    use heiko_ui_client_luau::{
        Cancellation,
        bundle::{Approval, load_contributions},
        list_page::ListPage,
    };
    use heiko_ui_plugin::client_services::{Origin, Read};
    use heiko_ui_rune::shell::client_page::Mounted;
    use heiko_ui_state::{
        catalog::Project,
        workspace::headless::HeadlessWorkspace,
    };

    let mut fixture = garden::InstalledChecklist::with_port(
        OfflinePolicy::Queue,
        std::convert::identity,
    );
    let mut channels = fixture.take_channels();
    let catalog = Catalog {
        projects: vec![Project::new(garden::PROJECT, garden::PROJECT, [])],
        ..Catalog::default()
    };
    let (app, mirror) = Mirror::new();
    let mut workspace = HeadlessWorkspace::new(fixture.host.replica_id());
    workspace.apply(&HostUpdate::catalog(catalog.clone()), 0);
    let _publisher = fixture.host.attach_mirror(
        mirror,
        Arc::new(Mutex::new(workspace)),
        channels.events_tx,
        channels.closed.clone(),
    );
    let root = fixture.directory.path();
    let device = root.join("phone");
    std::fs::create_dir(&device).unwrap();
    let replica = heiko_crdt::dot::ReplicaId::from_bytes([6; 16]);
    Outbox::with_replica(replica).store(&device).unwrap();
    let (phones, mut credentials) = fixture.io.block_on(async {
        let phones =
            Phones::open(root.join("server"), app, Arc::new(|| {})).await;
        phones
            .act(Act::Listen {
                ip: "127.0.0.1".to_owned(),
                port: 0,
            })
            .await;
        phones.act(Act::Allow { allow: true }).await;
        listening(&phones, true).await;
        phones.act(Act::ShowCode).await;
        let code = phones.code().expect("real pairing code");
        let (socket, credentials) = heiko_remote::client::pair(
            &code.address,
            code.fingerprint,
            &code.secret,
            "Rune phone",
            replica,
        )
        .await
        .unwrap();
        assert_eq!(socket.client_services(), Some(ClientServices::V1));
        drop(socket);
        phones.act(Act::Allow { allow: false }).await;
        listening(&phones, false).await;
        (phones, credentials)
    });
    let scope = ClientScope::from(&credentials);
    let package = PackageId::new(garden::LAYOUT);
    let provider = PackageId::new(garden::PROVIDER);
    let origin = Origin {
        host: scope.host.to_string(),
        principal: scope.pairing.clone(),
        package: package.clone(),
    };
    fixture.registry.set_client_service_policy(Policy {
        host: origin.host.clone(),
        projects: [(
            origin.principal.clone(),
            [garden::PROJECT.to_owned()].into(),
        )]
        .into(),
        approved_clients: [(origin.principal.clone(), package.clone())].into(),
        selected_providers: [(garden::SERVICE.to_owned(), provider.clone())]
            .into(),
        grants: [
            Operation::Query("list".to_owned()),
            Operation::Command("finish".to_owned()),
        ]
        .into_iter()
        .map(|operation| Grant {
            principal: origin.principal.clone(),
            caller: package.clone(),
            project: garden::PROJECT.to_owned(),
            provider: provider.clone(),
            service: garden::SERVICE.to_owned(),
            operation,
        })
        .collect(),
    });
    let mut phone = submission_phone(&device, &credentials, true);
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(catalog)));
    phone
        .shell
        .select_workspace_project(&garden::PROJECT.into());
    let installed = fixture
        .host
        .installed_client_presentations()
        .into_iter()
        .find(|item| item.archive.metadata().package == package)
        .unwrap();
    let contributions = load_contributions(
        &installed.archive,
        &Approval {
            package: &package,
            digest: installed.archive.digest(),
            pins: &installed.pins,
        },
        &Cancellation::default(),
    )
    .unwrap();
    let mounted = Mounted::new(
        ListPage::from_collection(contributions, Some("tasks")).unwrap(),
        origin.clone(),
        garden::PROJECT.to_owned(),
        1,
    )
    .unwrap();
    phone.shell.mount_client_page(Arc::clone(&mounted)).unwrap();
    phone.shell.open_client_page(mounted.address()).unwrap();
    let pin = installed.pins["tasks"].clone();
    assert_eq!(pin.commands["finish"].offline, OfflinePolicy::Queue);
    let ready = fixture
        .io
        .block_on(fixture.service.read(
            origin.clone(),
            Read {
                project: garden::PROJECT.to_owned(),
                pin: pin.clone(),
                method: "list".to_owned(),
                arguments: BTreeMap::new(),
                cursor: None,
            },
        ))
        .unwrap();
    mounted.publish(&ReadState::Ready(ready)).unwrap();
    let control = mounted
        .resolve_control(
            &pin,
            "finish",
            &heiko_ui_client::RecordId::new(garden::INVOICE),
            None,
        )
        .unwrap();
    click(&mut phone, &control.key);
    let frozen = phone.shell.pending_client_submissions()[0]
        .operation
        .clone();
    let id = frozen.request().id;
    assert_eq!(
        frozen.request().target.revision.as_str(),
        garden::INVOICE_BASE
    );
    until(&mut phone, |phone| {
        phone.shell.client_operations.contains_key(&id)
            && Outbox::load(&device).client_operations(&scope).count() == 1
    });
    assert!(fixture.io.block_on(fixture.effects()).is_empty());
    phone.stop();
    drop(phone);
    let pending = Outbox::load(&device);
    assert_eq!(
        pending.client_operations(&scope).next().unwrap().frozen(),
        Some(frozen.clone())
    );

    let mut reopened = open(&device, &credentials);
    until(&mut reopened, |phone| {
        phone.shell.client_operations.contains_key(&id)
    });
    reopened.stop();
    drop(reopened);

    let (address, fingerprint) = fixture.io.block_on(async {
        phones.act(Act::Allow { allow: true }).await;
        listening(&phones, true).await;
        phones.listening().unwrap()
    });
    assert_eq!(credentials.fingerprint, fingerprint);
    credentials.address = address;
    assert_eq!(ClientScope::from(&credentials), scope);
    for pass in 0..2 {
        if pass != 0 {
            pending.store(&device).unwrap();
        }
        let mut connected = open(&device, &credentials);
        until(&mut connected, |phone| {
            matches!(
                phone.client_operation_state(id),
                Some(
                    ClientOperationState::AppliedAwaitingRefresh(_)
                        | ClientOperationState::Complete(_)
                )
            )
        });
        let effects = fixture.io.block_on(fixture.effects());
        assert_eq!(effects, [format!("test-record/{}", garden::INVOICE)]);
        let final_outbox = Outbox::load(&device);
        if let Some(had) = final_outbox
            .client_operations(&scope)
            .find(|entry| entry.id == id)
        {
            assert_eq!(had.frozen(), Some(frozen.clone()));
        }
        while channels.updates_rx.try_recv().is_ok() {}
        connected.stop();
    }
    channels.closed.cancel();
}

async fn listening(phones: &heiko_phones::Phones, available: bool) {
    tokio::time::timeout(Duration::from_secs(3), async {
        while phones.listening().is_some() != available {
            assert!(
                phones.error().is_none(),
                "loopback pairing: {:?}",
                phones.error()
            );
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
}

#[hegel::test(test_cases = 16)]
fn phone_client_submission_matches_scoped_outbox_across_save_retry_and_forget(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let save_failure = tc.draw(gs::booleans());
    let forget = tc.draw(gs::booleans());
    let idle_polls = tc.draw(gs::integers::<u8>().max_value(20));
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    let desk = credentials(7, "first-pairing");
    let scope = ClientScope::from(&desk);
    let next = credentials(7, "second-pairing");
    let next_scope = ClientScope::from(&next);
    let mut phone = submission_phone(path, &desk, true);
    let captured = queue_from_phone_press(&mut phone, &scope, true);
    let operation = captured.operation.clone();
    let id = operation.request().id;
    let outbox = path.join(heiko_remote::outbox::OUTBOX_FILE);
    let backup = path.join("before-submit.cbor");
    if save_failure {
        fs::rename(&outbox, &backup).unwrap();
        fs::create_dir(&outbox).unwrap();
        until(&mut phone, |phone| {
            phone.last_alert.as_ref().is_some_and(|(title, _)| {
                title == "Could not save a change on this phone"
            })
        });
        assert!(
            outbox.is_dir(),
            "the failed save never replaced the durable state"
        );
        fs::remove_dir(&outbox).unwrap();
        fs::rename(&backup, &outbox).unwrap();
    }
    until(&mut phone, |phone| {
        phone.shell.client_operations.contains_key(&id)
            && Outbox::load(path).client_operations(&scope).count() == 1
    });
    let before = Outbox::load(path);
    let row = before.client_operations(&scope).next().unwrap();
    let delivery = row.dot();
    assert_eq!(row.frozen(), Some(operation.clone()));
    assert_eq!(before.client_operations(&next_scope).count(), 0);
    for _ in 0..idle_polls {
        phone.poll();
    }
    assert!(phone.shell.pending_client_submissions().is_empty());
    let old_notice = phone.shell.client_operations[&id].clone();
    if forget {
        phone.forget();
        until(&mut phone, |phone| {
            phone.shell.client_scope.is_none()
                && Outbox::load(path).client_operations(&scope).count() == 0
        });
    }
    phone.stop();
    drop(phone);
    let active = if forget { &next } else { &desk };
    let active_scope = ClientScope::from(active);
    let mut reopened = open(path, active);
    until(&mut reopened, |phone| {
        phone.shell.client_scope.as_ref() == Some(&active_scope)
    });
    let durable = Outbox::load(path);
    if forget {
        assert_eq!(durable.client_operations(&scope).count(), 0);
        assert_eq!(durable.client_operations(&next_scope).count(), 0);
        assert!(!reopened.apply_remote_out(RemoteOut::ClientOperation {
            origin: captured.origin,
            notice: old_notice
        }));
        assert!(!reopened.shell.client_operations.contains_key(&id));
    } else {
        let [row] = durable
            .client_operations(&scope)
            .collect::<Vec<_>>()
            .try_into()
            .ok()
            .unwrap();
        assert_eq!(row.dot(), delivery);
        assert_eq!(row.frozen(), Some(operation));
        assert_eq!(durable.client_operations(&next_scope).count(), 0);
    }
}

#[tokio::test]
async fn client_release_activate_stages_approved_phone_children_and_restores_offline()
 {
    use heiko_agent::tool::RunId;
    use heiko_ui_state::{catalog::Project, route::Route, view::RunView};
    use rune::Ime;

    const ROOT_WITH_CHILDREN: &str = r#"
local title = require("title")
local ui = require("heiko").ui
return ui.contributions({
    ui.root { id = "window", render = function(view, _, _, children)
        local items = {ui.text(title)}
        for _, slot in ipairs(view.slots) do table.insert(items, children[slot.name]) end
        return ui.stack(items)
    end },
    ui.run_status { id = "tip", render = function() return ui.status_line("Matched status") end },
    ui.replace.composer { id = "composer", render = function(_, base)
        return ui.stack({ui.text("Matched composer"), base})
    end },
})
"#;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let desk = credentials(7, &"d".repeat(22));
    let host = desk.host_id.to_string();
    let scope = ClientScope::from(&desk);
    let mut outbox = Outbox::load(path);
    outbox.bind_host(desk.host_id);
    outbox.bind_client_scope(&scope);
    assert!(outbox.note_client_services(&scope, Some(ClientServices::V1)));
    outbox.store(path).unwrap();
    follow(path, &host).await;
    let notice = cached_archive(
        path,
        &host,
        1,
        archive_with_entry(1, ROOT_WITH_CHILDREN, "return 'Matched root'"),
    )
    .await;
    let run = RunId("active".into());
    let route = Route::Run(run.clone());
    let mut phone = open(path, &desk);
    let mut catalog = Catalog {
        projects: vec![Project::new("work", "Work", [])],
        ..Catalog::default()
    };
    catalog.set_client_release(&host, Some(notice.clone()));
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(catalog)));
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::Run(Box::new(
        RunView::new(run, "Active", "coder", "model")
            .in_project("work", "Work"),
    ))));
    phone.shell.select_workspace_project(&"work".into());
    phone.shell.navigate_workspace(route.clone());
    assert!(!shown(&phone, "Matched root"));
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, "Matched root"));
    assert_eq!(
        Store::at(path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &notice
    );

    let markers = |runner: &RuneScreenRunner| {
        for marker in [
            "Matched root",
            "Matched status",
            "Matched composer",
            "composer-input",
        ] {
            assert_eq!(
                runner
                    .elements()
                    .iter()
                    .filter(|el| !el.exiting
                        && (el.text.as_deref() == Some(marker)
                            || el.key.as_deref() == Some(marker)))
                    .count(),
                1,
                "{marker}"
            );
        }
    };
    let mut runner = RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
    markers(&runner);
    runner.click("composer-input").unwrap();
    runner.ime(Ime::Commit("Keep the native draft".into()));
    std::mem::swap(runner.state_mut(), &mut phone.shell);
    assert_eq!(phone.shell.composer_text(), "Keep the native draft");
    checkpoint(&phone, path);
    phone.stop();

    let mut restarted = open(path, &desk);
    restarted.shell.select_workspace_project(&"work".into());
    restarted.shell.navigate_workspace(route);
    until(&mut restarted, |phone| shown(phone, "Matched root"));
    let restored =
        RuneScreenRunner::new(restarted.shell.clone(), PHONE_VIEWPORT);
    markers(&restored);
    assert_eq!(restored.state().composer_text(), "Keep the native draft");

    click(&mut restarted, "phone-client-recover");
    until(&mut restarted, |phone| !shown(phone, "Matched root"));
    assert!(!shown(&restarted, "Matched status"));
    assert!(!shown(&restarted, "Matched composer"));
    assert!(shown(&restarted, "recovery-shell"));
    assert_eq!(restarted.shell.composer_text(), "Keep the native draft");
    restarted.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_release_download_resumes_only_missing_ranges_on_the_real_wire()
{
    release_download(true, false, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_release_activate_completed_download_replaces_the_previous_frame()
 {
    release_download(false, true, None).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_release_download_survives_two_transient_answers() {
    release_download(false, false, Some((0, 2))).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_release_download_retries_exhaustion_on_the_same_connection() {
    release_download(false, false, Some((0, 3))).await;
    release_download(false, true, Some((1, 3))).await;
}

async fn release_download(
    restart: bool,
    previous: bool,
    fault: Option<(usize, usize)>,
) {
    use heiko_crdt::{canonical, dot::ReplicaId};
    use heiko_remote::{
        Address,
        ClientReplyTarget,
        Payload,
        Server,
        ServerConfig,
        ServerEvent,
        ServerHandle,
        SystemClock,
        client as sockets,
    };
    use heiko_ui_client::{
        release::chunks::{ChunkRequest, MAX_CHUNK_BYTES},
        remote::ClientRequest,
    };

    async fn fetch(
        phone: &mut PhoneRuneState,
        server: &ServerHandle,
        events: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
        catalog: &Catalog,
    ) -> (ClientReplyTarget, u64, ChunkRequest) {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                phone.poll();
                match events.try_recv() {
                    Ok(ServerEvent::NeedSnapshot { conn, .. }) => {
                        let update = HostUpdate::catalog(catalog.clone());
                        server.snapshot(
                            conn,
                            vec![Payload::new(
                                canonical::encode(&update).unwrap(),
                            )],
                        );
                    }
                    Ok(ServerEvent::Up {
                        dot: None,
                        body,
                        client: Some(target),
                        ..
                    }) => {
                        if let Ok(ClientRequest::ReleaseChunk {
                            correlation,
                            request,
                        }) = body.decode()
                        {
                            return (target, correlation, request);
                        }
                    }
                    Ok(_) => {}
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                        tokio::time::sleep(Duration::from_millis(2)).await;
                    }
                    Err(error) => panic!("{error}"),
                };
            }
        })
        .await
        .expect("the authorized phone requested a range")
    }

    async fn reply(
        server: &ServerHandle,
        frame: (ClientReplyTarget, u64, ChunkRequest),
        bytes: Option<&[u8]>,
    ) {
        let (target, correlation, request) = frame;
        let answer = match bytes {
            Some(bytes) => {
                let total = bytes.len() as u64;
                let range = request.checked_range(total).unwrap();
                ChunkAnswer::Ready {
                    chunk: Chunk {
                        total,
                        offset: request.offset,
                        bytes: bytes[range].to_vec(),
                    },
                }
            }
            None => ChunkAnswer::Unavailable,
        };
        let body = ChunkReply { answer, request };
        server
            .send_client_reply(
                target,
                correlation,
                Payload::encode_wire(&body).unwrap(),
            )
            .await
            .unwrap();
    }

    async fn quiet(
        phone: &mut PhoneRuneState,
        events: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
    ) {
        for _ in 0..16 {
            phone.poll();
            while let Ok(event) = events.try_recv() {
                if let ServerEvent::Up { body, .. } = event {
                    assert!(
                        !matches!(
                            body.decode::<ClientRequest>(),
                            Ok(ClientRequest::ReleaseChunk { .. })
                        ),
                        "polling or following again must not retry the download"
                    );
                }
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("phone");
    let (server, mut events) = Server::start(ServerConfig {
        listen: "127.0.0.1:0".parse().unwrap(),
        dir: directory.path().join("wire"),
        host: "Fixture computer".into(),
        clock: Arc::new(SystemClock),
    })
    .await
    .unwrap();
    let address = Address {
        host: "127.0.0.1".into(),
        port: server.local_addr().port(),
    };
    let code = server.pairing_code(address.clone());
    let replica = ReplicaId::random();
    let (raw, credentials) = sockets::pair(
        &address,
        code.fingerprint,
        &code.secret,
        "Phone fixture",
        replica,
    )
    .await
    .unwrap();
    while let Some(event) = events.recv().await {
        if let ServerEvent::NeedSnapshot { conn, .. } = event {
            server.snapshot(conn, Vec::new());
            break;
        }
    }
    drop(raw);

    let host = credentials.host_id.to_string();
    let scope = ClientScope::from(&credentials);
    let mut outbox = Outbox::with_replica(replica);
    outbox.bind_host(credentials.host_id);
    outbox.bind_client_scope(&scope);
    outbox.store(&path).unwrap();
    follow(&path, &host).await;
    let helper =
        format!("--[=[{}]=]\nreturn 'Downloaded root'", "x".repeat(140_000));
    let (bytes, digest) = archive(1, &helper);
    assert!(bytes.len() > 2 * MAX_CHUNK_BYTES as usize);
    assert!(bytes.len() < 3 * MAX_CHUNK_BYTES as usize);
    let notice = Notice {
        format: FORMAT,
        host: host.clone(),
        generation: 2.try_into().unwrap(),
        package: PackageId::new("heiko-default-root"),
        publisher: "layout-owner".into(),
        release: Release::Published {
            digest,
            bytes: bytes.len() as u64,
            api: ApiVersion::V1,
            grants: Vec::new(),
            services: BTreeMap::new(),
        },
    };
    let mut catalog = Catalog::default();
    catalog.set_client_release(&host, Some(notice.clone()));
    let cache = Cache::at(&path);
    assert!(cache.installed_notices(&host).unwrap().is_empty());

    let mut phone = open(&path, &credentials);
    if previous {
        let first = cached(&path, &host, 1, &format!("return {FIRST:?}")).await;
        announce(&mut phone, first);
        click(&mut phone, "client-consent-follow");
        until(&mut phone, |phone| shown(phone, FIRST));
    }
    announce(&mut phone, notice.clone());
    assert!(!shown(&phone, "Downloaded root"));
    if !previous {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                phone.poll();
                while let Ok(event) = events.try_recv() {
                    match event {
                        ServerEvent::NeedSnapshot { conn, .. } => {
                            let update = HostUpdate::catalog(catalog.clone());
                            server.snapshot(
                                conn,
                                vec![Payload::new(
                                    canonical::encode(&update).unwrap(),
                                )],
                            );
                        }
                        ServerEvent::Up { body, .. } => assert!(
                            !matches!(
                                body.decode::<ClientRequest>(),
                                Ok(ClientRequest::ReleaseChunk { .. })
                            ),
                            "an unapproved release requested bytes"
                        ),
                        _ => {}
                    }
                }
                if phone
                    .client_release
                    .as_ref()
                    .unwrap()
                    .has_release_connection()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        })
        .await
        .expect("the phone negotiated release delivery");
        assert!(cache.installed_notices(&host).unwrap().is_empty());
        click(&mut phone, "client-consent-follow");
    }
    let mut offsets = Vec::new();
    let mut connection = None;
    for index in 0..3 {
        let expected = index as u64 * u64::from(MAX_CHUNK_BYTES);
        let mut frame = fetch(&mut phone, &server, &mut events, &catalog).await;
        assert_eq!(frame.2.offset, expected);
        assert_eq!(frame.2.generation, notice.generation);
        assert_eq!(
            frame.2.length,
            if index < 2 {
                MAX_CHUNK_BYTES
            } else {
                (bytes.len() as u64 - expected) as u32
            }
        );
        offsets.push(frame.2.offset);
        if let Some(target) = &connection {
            assert_eq!(&frame.0, target);
        } else {
            connection = Some(frame.0.clone());
        }
        assert!(!shown(&phone, "Downloaded root"));
        assert_eq!(shown(&phone, FIRST), previous);
        assert!(
            cache
                .installed_notices(&host)
                .unwrap()
                .iter()
                .all(|cached| cached != &notice)
        );

        if restart && index == 1 {
            checkpoint(&phone, &path);
            phone.stop();
            phone = open(&path, &credentials);
            let resume =
                fetch(&mut phone, &server, &mut events, &catalog).await;
            assert_eq!(resume.2, frame.2);
            assert_ne!(resume.0, frame.0);
            connection = Some(resume.0.clone());
            frame = resume;
            offsets.push(frame.2.offset);
        }

        let failures = fault
            .filter(|(range, _)| *range == index)
            .map_or(0, |(_, count)| count);
        for failure in 1..=failures {
            let correlation = frame.1;
            reply(&server, frame, None).await;
            if failure == 3 {
                until(&mut phone, |phone| {
                    shown(phone, "Could not download the client release")
                });
                quiet(&mut phone, &mut events).await;
                assert_eq!(
                    phone.shell.client_release_approval(),
                    Some(
                        heiko_ui_rune::client_consent::Approval::AllowedFollow
                    )
                );
                assert_eq!(shown(&phone, FIRST), previous);
                assert_eq!(
                    Store::at(&path).reopen(&host).await.unwrap().is_some(),
                    previous
                );
                assert!(
                    cache.installed_archive(&host, &notice).unwrap().is_none()
                );
                assert!(Outbox::load(&path).is_empty());
                click(&mut phone, "client-consent-review");
                click(&mut phone, "client-consent-follow");
                quiet(&mut phone, &mut events).await;
                assert!(shown(&phone, "Could not download the client release"));

                click(&mut phone, "client-release-download-retry");
                let mut runner =
                    RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
                assert!(runner.click("client-release-download-retry").is_err());
            }
            frame = fetch(&mut phone, &server, &mut events, &catalog).await;
            assert_eq!(Some(&frame.0), connection.as_ref());
            assert_ne!(frame.1, correlation);
            assert_eq!(frame.2.offset, expected);
            offsets.push(frame.2.offset);
        }
        assert!(!shown(&phone, "Could not download the client release"));
        reply(&server, frame, Some(&bytes)).await;
    }
    let expected: Vec<_> = (0..3)
        .flat_map(|index| {
            let repeats = usize::from(restart && index == 1)
                + fault
                    .filter(|(range, _)| *range == index)
                    .map_or(0, |(_, count)| count);
            std::iter::repeat_n(
                index as u64 * u64::from(MAX_CHUNK_BYTES),
                repeats + 1,
            )
        })
        .collect();
    assert_eq!(offsets, expected);
    let mut restarted = phone;

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            restarted.poll();
            if restarted.client_release.as_ref().unwrap().downloaded()
                == Some(&notice)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("verified completion went to the activation owner");
    assert_eq!(
        cache
            .installed_archive(&host, &notice)
            .unwrap()
            .unwrap()
            .as_bytes(),
        bytes
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            restarted.poll();
            if shown(&restarted, "Downloaded root") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .expect("completion activates without a new notice or user action");
    assert_eq!(
        Store::at(&path)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &notice
    );
    let pointer = fs::metadata(path.join("client-active.json")).unwrap();
    for _ in 0..32 {
        restarted.poll();
        assert!(shown(&restarted, "Downloaded root"));
    }
    assert_eq!(
        fs::metadata(path.join("client-active.json"))
            .unwrap()
            .modified()
            .unwrap(),
        pointer.modified().unwrap()
    );
    assert!(Outbox::load(&path).is_empty());
    if fault.is_some() {
        checkpoint(&restarted, &path);
        restarted.stop();
        let mut reopened = open(&path, &credentials);
        until(&mut reopened, |phone| shown(phone, "Downloaded root"));
        quiet(&mut reopened, &mut events).await;
        assert!(!shown(&reopened, "Could not download the client release"));
        reopened.stop();
    } else {
        restarted.stop();
    }
}

#[tokio::test]
async fn client_release_activate_registers_a_project_page_and_restores_it_offline()
 {
    use heiko_luau_plugins_host::{client_bundle, packages};
    use heiko_ui_client::{
        ContributionId,
        contract::ServiceContract,
        imports::ServiceImport,
        read::ReadState,
        release::required_grants,
        resolve::{PublishedService, Resolution, Resolutions, resolve},
        route::PageAddress,
    };
    use heiko_ui_rune::shell::client_page::OpenError;
    use heiko_ui_state::{
        catalog::Project,
        remote::ClientReadNotice,
        route::Route,
    };

    let directory = tempfile::tempdir().unwrap();
    let author = directory.path().join("author");
    fs::create_dir_all(author.join("src")).unwrap();
    fs::write(
        author.join("heiko.toml"),
        r#"
name = "phone-project-pages"
version = "0.1.0"
description = "Two scoped views for this release"
[client]
api = 1
[client.imports.tasks]
service = "tracker.tasks"
version = 1
queries = ["list"]
"#,
    )
    .unwrap();
    fs::write(author.join("src/client.luau"), r#"
local h = require("heiko")
return h.ui.contributions({
    h.ui.project_page {
        id = "tasks",
        title = "Paired project tasks",
        body = h.services.tasks.list():each(function(row)
            return h.ui.text(row.title)
        end)
    },
    h.ui.root { id = "window", render = function(window, nav, body, children)
        local rows = { h.ui.text("Paired layout root") }
        for _, entry in ipairs(window.project_pages) do
            table.insert(rows, h.ui.button(entry.title,
                nav.go({route = "plugin", address = entry.address}), "open-paired-tasks"))
        end
        table.insert(rows, children.page or h.ui.stack({}))
        return h.ui.stack(rows)
    end },
})
"#).unwrap();
    let files = packages::read(&author).unwrap();
    let package = PackageId::new("phone-project-pages");
    let contract = ServiceContract::parse_json(r#"{"tasks":{"version":1,"scope":"project","row":{"title":"string"},"queries":{"list":{"returns":"rows","limit":10}}}}"#).unwrap();
    let service = PublishedService {
        name: "tracker.tasks".to_owned(),
        provider: PackageId::new("tracker"),
        schema: contract.0["tasks"].clone(),
    };
    let imports = BTreeMap::from([(
        "tasks".to_owned(),
        ServiceImport {
            service: service.name.clone(),
            version: service.schema.version,
            queries: ["list".to_owned()].into(),
            commands: Default::default(),
            optional: false,
        },
    )]);
    let resolutions = resolve(
        &package,
        &[],
        &[service],
        &BTreeMap::new(),
        imports,
        &Resolutions::new(),
    )
    .unwrap();
    let services = resolutions
        .iter()
        .filter_map(|(alias, item)| match item {
            Resolution::Available(item) => {
                Some((alias.clone(), item.public.clone()))
            }
            Resolution::OptionalUnavailable(_) => None,
        })
        .collect();
    let archive = client_bundle::pack(&files, &resolutions, &[], &[]).unwrap();

    let device = directory.path().join("phone");
    let desk = credentials(7, &"p".repeat(22));
    let scope = ClientScope::from(&desk);
    let host = scope.host.to_string();
    let mut outbox = Outbox::load(&device);
    outbox.bind_host(desk.host_id);
    outbox.bind_client_scope(&scope);
    assert!(outbox.note_client_services(&scope, Some(ClientServices::V1)));
    outbox.store(&device).unwrap();
    follow(&device, &host).await;
    let notice = Notice {
        format: FORMAT,
        host: host.clone(),
        generation: 1.try_into().unwrap(),
        package: package.clone(),
        publisher: "layout-owner".into(),
        release: Release::Published {
            digest: archive.digest,
            bytes: archive.bytes.len() as u64,
            api: ApiVersion::V1,
            grants: required_grants(&services),
            services,
        },
    };
    let cache = Cache::at(&device);
    let key = cache.begin(host.clone(), notice.clone()).await.unwrap();
    for request in cache.pending(key.clone()).await.unwrap() {
        let total = archive.bytes.len() as u64;
        let range = request.checked_range(total).unwrap();
        let answer = ChunkAnswer::Ready {
            chunk: Chunk {
                total,
                offset: request.offset,
                bytes: archive.bytes[range].to_vec(),
            },
        };
        cache
            .accept(key.clone(), host.clone(), ChunkReply { request, answer })
            .await
            .unwrap();
    }
    assert!(cache.ready(key).await.unwrap().is_some());

    let mut catalog = Catalog {
        projects: vec![
            Project::new("work", "Work", []),
            Project::new("other", "Other", []),
        ],
        ..Default::default()
    };
    catalog.set_client_release(&host, Some(notice.clone()));
    let address = PageAddress {
        package,
        page: ContributionId::new("tasks"),
        params: BTreeMap::new(),
    };
    let mut phone = open(&device, &desk);
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(
        catalog.clone(),
    )));
    phone.shell.select_workspace_project(&"work".into());
    assert_eq!(
        phone.shell.open_client_page(address.clone()),
        Err(OpenError::Undeclared)
    );
    assert!(phone.shell.active_client_read(&scope).is_none());
    click(&mut phone, "client-consent-follow");
    until(&mut phone, |phone| shown(phone, "Paired layout root"));
    assert_eq!(
        Store::at(&device)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &notice
    );
    let follow_page_link = |phone: &mut PhoneRuneState| {
        let mut runner =
            RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT);
        let links = runner
            .elements()
            .into_iter()
            .filter(|element| {
                !element.exiting
                    && element.label.as_deref() == Some("Paired project tasks")
            })
            .collect::<Vec<_>>();
        assert_eq!(links.len(), 1, "one approved page in Luau navigation");
        runner.click(links[0].key.as_deref().unwrap()).unwrap();
        std::mem::swap(runner.state_mut(), &mut phone.shell);
    };
    phone.shell.open_client_page(address.clone()).unwrap();
    phone.shell.navigate_workspace(Route::inbox());
    follow_page_link(&mut phone);
    let (first, first_read) = phone.shell.active_client_read(&scope).unwrap();
    assert_eq!(first_read.key.scope.project, "work");
    assert!(shown(&phone, "Loading records…"));

    let mut foreign = scope.clone();
    foreign.pairing = "unrelated-pairing".into();
    assert!(phone.shell.active_client_read(&foreign).is_none());
    phone.shell.select_workspace_project(&"other".into());
    phone.shell.navigate_workspace(Route::inbox());
    follow_page_link(&mut phone);
    let (other, read) = phone.shell.active_client_read(&scope).unwrap();
    assert_ne!(other, first);
    assert_eq!(read.key.scope.project, "other");
    assert!(!phone.shell.apply_client_read(
        &scope,
        &ClientReadNotice {
            mount: first,
            selection: first_read,
            state: Some(Arc::new(ReadState::Unavailable)),
        }
    ));
    checkpoint(&phone, &device);
    phone.stop();

    let mut phone = open(&device, &desk);
    until(&mut phone, |phone| shown(phone, "Paired layout root"));
    phone.shell.select_workspace_project(&"work".into());
    phone.shell.open_client_page(address.clone()).unwrap();
    let (reopened, read) = phone.shell.active_client_read(&scope).unwrap();
    assert_ne!(reopened, first);
    assert_eq!(read.key.scope.project, "work");
    assert!(shown(&phone, "Loading records…"));

    let replacement = Notice {
        generation: 2.try_into().unwrap(),
        ..notice.clone()
    };
    catalog.set_client_release(&host, Some(replacement.clone()));
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(
        catalog.clone(),
    )));
    until(&mut phone, |phone| {
        phone
            .shell
            .active_client_read(&scope)
            .is_some_and(|(mount, _)| mount != reopened)
    });
    assert_eq!(
        Store::at(&device)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &replacement
    );

    let withdrawn = Notice {
        generation: 3.try_into().unwrap(),
        release: Release::Withdrawn,
        ..notice
    };
    catalog.set_client_release(&host, Some(withdrawn));
    phone.apply_remote_out(RemoteOut::Host(HostUpdate::catalog(catalog)));
    assert_eq!(
        phone.shell.open_client_page(address),
        Err(OpenError::Undeclared)
    );
    assert!(phone.shell.active_client_read(&scope).is_none());
    phone.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_release_controls_follow_pin_and_revert_two_phones_independently()
 {
    let dir = tempfile::tempdir().unwrap();
    let follow_dir = dir.path().join("follower");
    let pin_dir = dir.path().join("pinned");
    let desk = credentials(48, &"f".repeat(22));
    let peer = credentials(48, &"p".repeat(22));
    let host = desk.host_id.to_string();
    let first =
        cached(&follow_dir, &host, 1, &format!("return {FIRST:?}")).await;
    assert_eq!(
        first,
        cached(&pin_dir, &host, 1, &format!("return {FIRST:?}")).await
    );
    let mut follower = open(&follow_dir, &desk);
    let mut pinned = open(&pin_dir, &peer);
    for phone in [&mut follower, &mut pinned] {
        announce(phone, first.clone());
        click(phone, "client-consent-follow");
        until(phone, |phone| shown(phone, FIRST));
    }
    assert_eq!(
        Preference::load(&follow_dir).await.unwrap().choice,
        Choice::Follow { host: host.clone() }
    );
    click(&mut pinned, "phone-release-pin");
    until(&mut pinned, |phone| {
        shown(phone, "Pinned release · active release 1")
    });

    let second =
        cached(&follow_dir, &host, 2, &format!("return {SECOND:?}")).await;
    assert_eq!(
        second,
        cached(&pin_dir, &host, 2, &format!("return {SECOND:?}")).await
    );
    announce(&mut follower, second.clone());
    announce(&mut pinned, second.clone());
    until(&mut follower, |phone| shown(phone, SECOND));
    for _ in 0..20 {
        pinned.poll();
        assert!(shown(&pinned, FIRST));
    }
    click(&mut follower, "phone-release-rollback");
    until(&mut follower, |phone| shown(phone, FIRST));
    assert_eq!(
        Store::at(&follow_dir)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &first
    );

    click(&mut follower, "phone-release-follow");
    until(&mut follower, |phone| shown(phone, SECOND));
    let newer_rollback =
        cached(&follow_dir, &host, 3, &format!("return {FIRST:?}")).await;
    assert_eq!(
        newer_rollback,
        cached(&pin_dir, &host, 3, &format!("return {FIRST:?}")).await
    );
    announce(&mut follower, newer_rollback.clone());
    announce(&mut pinned, newer_rollback.clone());
    until(&mut follower, |phone| shown(phone, FIRST));
    assert_eq!(
        Store::at(&follow_dir)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &newer_rollback
    );
    assert_eq!(
        Store::at(&pin_dir)
            .reopen(&host)
            .await
            .unwrap()
            .unwrap()
            .notice(),
        &first
    );

    click(&mut pinned, "phone-release-revert");
    until(&mut pinned, |phone| {
        !shown(phone, FIRST) && shown(phone, "Built-in interface")
    });
    assert_eq!(
        Preference::load(&pin_dir).await.unwrap().choice,
        Choice::Bundled
    );
    assert_eq!(
        pinned
            .shell
            .with_workspace(|workspace| workspace.client_release().cloned()),
        Some(newer_rollback)
    );
    assert!(shown(&follower, FIRST));
    pinned.stop();
    follower.stop();
}
