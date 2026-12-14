//! Integration tests for GitHub issue #307 ("Save a specific handed-over
//! output on the computer under the original file grant").

use std::{
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        Mutex,
        RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use heiko_luau_plugins::{
    Uses,
    outputs_save::{
        DOWNLOADS_FOLDER,
        METHOD,
        PROVIDER,
        SaveReceipt,
        SaveRequest,
        SaveResolution,
        output_save_pin,
    },
};
use heiko_luau_plugins_host::{
    registry::{
        Registry,
        client_authority::Caller,
        outputs_effects::{
            BlobSource,
            FileSink,
            HostFileSink,
            OutputsEffects,
            OutputsPolicy,
        },
    },
    store::Stores,
};
use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::{MountId, Owner},
    operation::{
        OperationId,
        create::{
            Frozen,
            Outcome,
            confirmation::{Approved, Context, Gate},
        },
    },
};
use heiko_ui_plugin::{
    client_services::{Error, Port},
    registry::HostFuture,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

const HOST: &str = "workstation";
const PRINCIPAL: &str = "paired-phone";
const PACKAGE: &str = "outputs-layout";
const PROJECT: &str = "proj-alpha";
const RUN: &str = "run-42";
const PATH: &str = "reports/latency.md";

fn caller() -> Caller {
    Caller {
        host: HOST.into(),
        principal: PRINCIPAL.into(),
        package: PackageId::new(PACKAGE),
    }
}

fn policy() -> Arc<RwLock<OutputsPolicy>> {
    let mut policy = OutputsPolicy::new(HOST, true);
    policy.allow_client(PRINCIPAL, PackageId::new(PACKAGE), PROJECT);
    Arc::new(RwLock::new(policy))
}

fn save_request(version: u64) -> SaveRequest {
    SaveRequest {
        project: PROJECT.into(),
        run: RUN.into(),
        path: PATH.into(),
        version,
        host: HOST.into(),
        destination: DOWNLOADS_FOLDER.into(),
    }
}

fn output_record(version: u64, blob_id: &str, size_bytes: usize) -> Value {
    json!({
        "state": "handed",
        "run": RUN,
        "path": PATH,
        "name": "latency.md",
        "blob": {
            "id": blob_id,
            "digest": format!("sha256-{blob_id}"),
            "size_bytes": size_bytes,
        },
        "size": size_bytes,
        "at": 1_700_000_000 + version,
        "first": 1_700_000_001,
        "version": version,
    })
}

async fn seed_record(stores: &Stores, record: Value) {
    let kv = stores.of(PROVIDER, PROJECT).await.unwrap();
    let mut session = kv.session().await;
    session.put(&format!("output/{RUN}/{PATH}"), record);
    session.commit().await.unwrap();
}

async fn read_record(stores: &Stores) -> Option<Value> {
    let kv = stores.of(PROVIDER, PROJECT).await.unwrap();
    let session = kv.session().await;
    session.get(&format!("output/{RUN}/{PATH}")).await.unwrap()
}

type OnReadHook =
    Box<dyn Fn() -> HostFuture<'static, ()> + Send + Sync + 'static>;

struct FakeBlobSource {
    blobs: Mutex<BTreeMap<String, Vec<u8>>>,
    reads: AtomicUsize,
    on_read: Mutex<Option<OnReadHook>>,
}

impl FakeBlobSource {
    fn new(entries: impl IntoIterator<Item = (&'static str, Vec<u8>)>) -> Self {
        Self {
            blobs: Mutex::new(
                entries
                    .into_iter()
                    .map(|(id, bytes)| (id.to_owned(), bytes))
                    .collect(),
            ),
            reads: AtomicUsize::new(0),
            on_read: Mutex::new(None),
        }
    }

    fn set_on_read(&self, hook: OnReadHook) {
        *self.on_read.lock().unwrap() = Some(hook);
    }

    fn read_count(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl BlobSource for FakeBlobSource {
    fn read_blob<'a>(
        &'a self,
        _project: &'a str,
        blob: &'a Value,
    ) -> HostFuture<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let hook = self.on_read.lock().unwrap().take();
            if let Some(hook) = hook {
                hook().await;
            }
            let id = blob["id"]
                .as_str()
                .ok_or_else(|| "missing blob id".to_owned())?;
            self.blobs
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .ok_or_else(|| format!("unknown blob {id}"))
        })
    }
}

struct CountingSink {
    inner: HostFileSink,
    writes: AtomicUsize,
    hold_after_write: AtomicBool,
    written: Notify,
}

impl CountingSink {
    fn new(downloads_dir: std::path::PathBuf) -> Self {
        Self {
            inner: HostFileSink::new(downloads_dir),
            writes: AtomicUsize::new(0),
            hold_after_write: AtomicBool::new(false),
            written: Notify::new(),
        }
    }

    fn write_count(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

impl FileSink for CountingSink {
    fn write_collision_safe<'a>(
        &'a self,
        filename: &'a str,
        bytes: &'a [u8],
    ) -> HostFuture<'a, Result<String, String>> {
        Box::pin(async move {
            self.writes.fetch_add(1, Ordering::SeqCst);
            let saved =
                self.inner.write_collision_safe(filename, bytes).await?;
            self.written.notify_one();
            if self.hold_after_write.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Ok(saved)
        })
    }
}

fn build_registry(
    root: &Path,
    stores: Arc<Stores>,
    handler: Arc<OutputsEffects>,
) -> Registry {
    Registry::at(root.join("plugins"), root.join("allowed.json"), || {})
        .with_stores(stores)
        .with_external_effects(handler)
}

fn approve(
    port: &Port,
    origin: &Caller,
    request: &Frozen,
    window: u64,
) -> (Gate, Approved) {
    let authority = port.effect_authority(origin, request).unwrap();
    let now = Instant::now();
    let context = Context {
        host: origin.host.clone(),
        principal: origin.principal.clone(),
        owner: Owner {
            window,
            package: origin.package.clone(),
            surface: "root".into(),
            contribution: ContributionId::new("window"),
            project: None,
        },
        mount: MountId::allocate().unwrap(),
        grant_revision: authority.revision,
    };
    let mut gate = Gate::default();
    let review = gate
        .review(
            context.clone(),
            &authority.pin,
            request.clone(),
            authority.summary,
            now,
        )
        .unwrap();
    let approval = gate
        .approve(review.decision(), &context, &authority.pin, request, now)
        .unwrap();
    (gate, approval)
}

#[tokio::test]
async fn save_once_and_redeliver_same_operation_id_writes_single_file_with_exact_bytes()
 {
    let temp = tempfile::tempdir().unwrap();
    let downloads = temp.path().join("Downloads");
    let stores = Arc::new(Stores::at(temp.path().join("stores")));
    let payload = b"# p99 fell from 410 ms to 120 ms\n".to_vec();
    seed_record(&stores, output_record(1, "blob-v1", payload.len())).await;

    let blobs = Arc::new(FakeBlobSource::new([("blob-v1", payload.clone())]));
    let sink = Arc::new(CountingSink::new(downloads.clone()));
    let handler = Arc::new(OutputsEffects::with_io(
        stores.clone(),
        policy(),
        blobs.clone(),
        sink.clone(),
    ));
    let registry = build_registry(temp.path(), stores.clone(), handler);
    let port = registry.client_service_port();

    let op_id = OperationId::new();
    let frozen = save_request(1).freeze(op_id).unwrap();
    let (_gate1, first) = approve(&port, &caller(), &frozen, 1);
    let outcome = port.create_approved(first).await.unwrap();

    let expected_receipt = SaveReceipt {
        operation_id: op_id,
        host: HOST.into(),
        version: 1,
        saved_label: "~/Downloads/latency.md".into(),
    };
    assert_eq!(
        SaveResolution::from_outcome(op_id, &outcome).unwrap(),
        SaveResolution::Saved(expected_receipt.clone())
    );
    assert_eq!(sink.write_count(), 1);
    assert_eq!(blobs.read_count(), 1);
    assert_eq!(
        std::fs::read(downloads.join("latency.md")).unwrap(),
        payload
    );

    let stored = read_record(&stores).await.unwrap();
    assert_eq!(stored["state"], "saved");
    assert_eq!(stored["saved"], "~/Downloads/latency.md");
    assert_eq!(stored["version"], 1);

    // Redeliver the exact same OperationId: single file, zero second write.
    let (_gate2, redeliver) = approve(&port, &caller(), &frozen, 2);
    let replay = port.create_approved(redeliver).await.unwrap();
    assert_eq!(
        SaveResolution::from_outcome(op_id, &replay).unwrap(),
        SaveResolution::Saved(expected_receipt)
    );
    assert_eq!(sink.write_count(), 1);
    assert_eq!(blobs.read_count(), 1);
    assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 1);

    // Reusing the same OperationId with a changed payload is rejected.
    let changed = save_request(2).freeze(op_id).unwrap();
    let (_gate3, changed_approval) = approve(&port, &caller(), &changed, 3);
    assert_eq!(
        port.create_approved(changed_approval).await,
        Err(Error::ChangedPayload)
    );
    assert_eq!(sink.write_count(), 1);
}

#[tokio::test]
async fn explicit_save_again_uses_new_operation_id_and_collision_safe_filename()
{
    let temp = tempfile::tempdir().unwrap();
    let downloads = temp.path().join("Downloads");
    let stores = Arc::new(Stores::at(temp.path().join("stores")));
    let payload = b"report bytes v1\n".to_vec();
    seed_record(&stores, output_record(1, "blob-v1", payload.len())).await;

    let blobs = Arc::new(FakeBlobSource::new([("blob-v1", payload.clone())]));
    let sink = Arc::new(CountingSink::new(downloads.clone()));
    let handler = Arc::new(OutputsEffects::with_io(
        stores.clone(),
        policy(),
        blobs,
        sink.clone(),
    ));
    let registry = build_registry(temp.path(), stores, handler);
    let port = registry.client_service_port();

    let op1 = OperationId::new();
    let req1 = save_request(1).freeze(op1).unwrap();
    let (_g1, a1) = approve(&port, &caller(), &req1, 1);
    let out1 = port.create_approved(a1).await.unwrap();
    assert_eq!(
        SaveResolution::from_outcome(op1, &out1).unwrap(),
        SaveResolution::Saved(SaveReceipt {
            operation_id: op1,
            host: HOST.into(),
            version: 1,
            saved_label: "~/Downloads/latency.md".into(),
        })
    );

    let op2 = OperationId::new();
    let req2 = save_request(1).freeze(op2).unwrap();
    let (_g2, a2) = approve(&port, &caller(), &req2, 2);
    let out2 = port.create_approved(a2).await.unwrap();
    assert_eq!(
        SaveResolution::from_outcome(op2, &out2).unwrap(),
        SaveResolution::Saved(SaveReceipt {
            operation_id: op2,
            host: HOST.into(),
            version: 1,
            saved_label: "~/Downloads/latency (2).md".into(),
        })
    );

    assert_eq!(sink.write_count(), 2);
    assert_eq!(
        std::fs::read(downloads.join("latency.md")).unwrap(),
        payload
    );
    assert_eq!(
        std::fs::read(downloads.join("latency (2).md")).unwrap(),
        payload
    );
}

#[tokio::test]
async fn rehandover_during_write_never_marks_newer_row_saved_for_old_blob() {
    let temp = tempfile::tempdir().unwrap();
    let downloads = temp.path().join("Downloads");
    let stores = Arc::new(Stores::at(temp.path().join("stores")));
    let v1_bytes = b"version 1 bytes".to_vec();
    let v2_bytes = b"version 2 bytes".to_vec();
    seed_record(&stores, output_record(1, "blob-v1", v1_bytes.len())).await;

    let blobs = Arc::new(FakeBlobSource::new([
        ("blob-v1", v1_bytes.clone()),
        ("blob-v2", v2_bytes.clone()),
    ]));
    // Simulate agent handing over v2 while v1 is being saved.
    let stores_for_hook = stores.clone();
    let v2_len = v2_bytes.len();
    blobs.set_on_read(Box::new(move || {
        let stores = stores_for_hook.clone();
        Box::pin(async move {
            seed_record(&stores, output_record(2, "blob-v2", v2_len)).await;
        })
    }));

    let sink = Arc::new(CountingSink::new(downloads.clone()));
    let handler = Arc::new(OutputsEffects::with_io(
        stores.clone(),
        policy(),
        blobs,
        sink.clone(),
    ));
    let registry = build_registry(temp.path(), stores.clone(), handler);
    let port = registry.client_service_port();

    let op_id = OperationId::new();
    let req = save_request(1).freeze(op_id).unwrap();
    let (_gate, approval) = approve(&port, &caller(), &req, 1);
    let outcome = port.create_approved(approval).await.unwrap();

    // Receipt explicitly reports version 1, never claiming version 2 was saved.
    assert_eq!(
        SaveResolution::from_outcome(op_id, &outcome).unwrap(),
        SaveResolution::Saved(SaveReceipt {
            operation_id: op_id,
            host: HOST.into(),
            version: 1,
            saved_label: "~/Downloads/latency.md".into(),
        })
    );
    assert_eq!(
        std::fs::read(downloads.join("latency.md")).unwrap(),
        v1_bytes
    );

    // Conditional store commit skipped because record advanced to v2.
    let latest = read_record(&stores).await.unwrap();
    assert_eq!(latest["version"], 2);
    assert_eq!(latest["state"], "handed");
    assert!(latest.get("saved").is_none());
}

#[tokio::test]
async fn rejects_old_version_lost_file_grant_and_untrusted_destination_before_any_fs_call()
 {
    let temp = tempfile::tempdir().unwrap();
    let downloads = temp.path().join("Downloads");
    let stores = Arc::new(Stores::at(temp.path().join("stores")));
    let v2_bytes = b"version 2 bytes".to_vec();
    seed_record(&stores, output_record(2, "blob-v2", v2_bytes.len())).await;

    let policy = policy();
    let blobs = Arc::new(FakeBlobSource::new([("blob-v2", v2_bytes)]));
    let sink = Arc::new(CountingSink::new(downloads.clone()));
    let handler = Arc::new(OutputsEffects::with_io(
        stores.clone(),
        policy.clone(),
        blobs.clone(),
        sink.clone(),
    ));
    let registry = build_registry(temp.path(), stores, handler);
    let port = registry.client_service_port();

    // 1. Old version (requesting v1 while store is at v2) -> Rejected before blob/FS.
    let old_op = OperationId::new();
    let old_req = save_request(1).freeze(old_op).unwrap();
    let (_g1, a1) = approve(&port, &caller(), &old_req, 1);
    assert_eq!(port.create_approved(a1).await.unwrap(), Outcome::Rejected);
    assert_eq!(blobs.read_count(), 0);
    assert_eq!(sink.write_count(), 0);
    assert!(!downloads.exists());

    // 2. Untrusted destination forged into raw Frozen -> Denied before ledger/FS.
    let forged_dest = Frozen::submit(
        OperationId::new(),
        output_save_pin(),
        METHOD,
        &BTreeMap::from([
            ("project_key".into(), json!(PROJECT)),
            ("run".into(), json!(RUN)),
            ("output_path".into(), json!(PATH)),
            ("output_version".into(), json!("2")),
            ("computer".into(), json!(HOST)),
            ("destination".into(), json!("/tmp")),
        ]),
        &BTreeMap::new(),
    )
    .unwrap();
    assert!(matches!(
        port.effect_authority(&caller(), &forged_dest),
        Err(Error::Denied)
    ));

    // 3. Wrong host -> Denied before ledger/FS.
    let wrong_host = SaveRequest {
        host: "other-computer".into(),
        ..save_request(2)
    }
    .freeze(OperationId::new())
    .unwrap();
    assert!(matches!(
        port.effect_authority(&caller(), &wrong_host),
        Err(Error::Denied)
    ));

    // 4. Lost file grant after approval -> Denied before blob/FS.
    let valid_req = save_request(2).freeze(OperationId::new()).unwrap();
    let (_g2, approved_before_revoke) =
        approve(&port, &caller(), &valid_req, 2);
    policy.write().unwrap().revoke_downloads_grant();
    assert_eq!(
        port.create_approved(approved_before_revoke).await,
        Err(Error::Denied)
    );
    assert!(matches!(
        port.effect_authority(&caller(), &valid_req),
        Err(Error::Denied)
    ));
    assert_eq!(blobs.read_count(), 0);
    assert_eq!(sink.write_count(), 0);
    assert!(!downloads.exists());
}

#[tokio::test]
async fn crash_after_file_creation_recovers_as_needs_review_without_second_copy()
 {
    let temp = tempfile::tempdir().unwrap();
    let downloads = temp.path().join("Downloads");
    let stores = Arc::new(Stores::at(temp.path().join("stores")));
    let payload = b"crash-test bytes".to_vec();
    seed_record(&stores, output_record(1, "blob-v1", payload.len())).await;

    let shared_policy = policy();
    let blobs = Arc::new(FakeBlobSource::new([("blob-v1", payload.clone())]));
    let sink = Arc::new(CountingSink::new(downloads.clone()));
    sink.hold_after_write.store(true, Ordering::SeqCst);

    let handler = Arc::new(OutputsEffects::with_io(
        stores.clone(),
        shared_policy.clone(),
        blobs.clone(),
        sink.clone(),
    ));
    let registry = build_registry(temp.path(), stores, handler);
    let port = registry.client_service_port();

    let op_id = OperationId::new();
    let frozen = save_request(1).freeze(op_id).unwrap();
    let (_gate, first) = approve(&port, &caller(), &frozen, 1);
    let task_port = registry.client_service_port();
    let in_flight =
        tokio::spawn(async move { task_port.create_approved(first).await });

    tokio::time::timeout(Duration::from_secs(3), sink.written.notified())
        .await
        .unwrap();
    assert_eq!(sink.write_count(), 1);
    assert_eq!(
        std::fs::read(downloads.join("latency.md")).unwrap(),
        payload
    );

    // Simulate abrupt host crash after file creation before ledger finish.
    in_flight.abort();
    assert!(in_flight.await.unwrap_err().is_cancelled());
    drop(port);
    drop(registry);

    // Restart host on the same durable stores and recover.
    sink.hold_after_write.store(false, Ordering::SeqCst);
    let recovered_stores = Arc::new(Stores::at(temp.path().join("stores")));
    let recovered_handler = Arc::new(OutputsEffects::with_io(
        recovered_stores.clone(),
        shared_policy,
        blobs,
        sink.clone(),
    ));
    let recovered_registry =
        build_registry(temp.path(), recovered_stores, recovered_handler);
    recovered_registry
        .recover_external_effects(HOST)
        .await
        .unwrap();

    let recovered_port = recovered_registry.client_service_port();
    let (_gate2, replay) = approve(&recovered_port, &caller(), &frozen, 2);
    let outcome = recovered_port.create_approved(replay).await.unwrap();
    assert_eq!(
        SaveResolution::from_outcome(op_id, &outcome).unwrap(),
        SaveResolution::NeedsReview
    );
    // No automatic second copy was created.
    assert_eq!(sink.write_count(), 1);
    assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 1);
}

#[test]
fn has_downloads_grant_requires_both_files_and_writes() {
    let mut uses = Uses::default();
    assert!(!OutputsEffects::has_downloads_grant(&uses));
    uses.files.push(DOWNLOADS_FOLDER.into());
    assert!(!OutputsEffects::has_downloads_grant(&uses));
    uses.writes.push(DOWNLOADS_FOLDER.into());
    assert!(OutputsEffects::has_downloads_grant(&uses));
}
