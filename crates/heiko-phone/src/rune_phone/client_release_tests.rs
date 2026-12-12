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
    client_phone_vm_tests::{archive, visible},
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
    let (bytes, digest) = archive(1, helper);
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
