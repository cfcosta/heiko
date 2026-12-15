use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::{MountId, Owner},
    contract::ServiceContract,
    imports::ServiceImport,
    operation::{
        OperationId,
        create::{
            RepositoryRef,
            confirmation::{Context, Gate, GrantRevision, Summary},
        },
    },
    resolve::{
        PublicPin,
        PublishedService,
        Resolution as Resolved,
        Resolutions,
        resolve,
    },
};
use heiko_ui_plugin::client_services::Port;
use serde_json::json;
use tokio::sync::Notify;

use super::*;
use crate::store::Stores;

fn caller() -> Origin {
    Origin {
        host: "computer".into(),
        principal: "paired-phone".into(),
        package: PackageId::new("agent-layout"),
    }
}

fn pin() -> PublicPin {
    let contract = ServiceContract::parse_json(r#"{
        "manage": {"version": 1, "scope": "host", "row": {}, "commands": {
            "create": {"target": "create", "returns": "repository", "handler": "effect",
                "arguments": {"name": "nonempty_string", "purpose": "nonempty_string"}}
        }}
    }"#).unwrap();
    let schema = &contract.0["manage"];
    let pins = resolve(
        &caller().package,
        &[],
        &[PublishedService {
            provider: PackageId::new("agent-provider"),
            name: "agents.manage".into(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "agents".into(),
            ServiceImport {
                service: "agents.manage".into(),
                version: schema.version,
                queries: Default::default(),
                commands: ["create".into()].into(),
                optional: false,
            },
        )],
        &Resolutions::new(),
    )
    .unwrap();
    let Resolved::Available(pin) = &pins["agents"] else {
        panic!("expected a pinned provider");
    };
    pin.public.clone()
}

fn request(pin: &PublicPin, id: OperationId, name: &str) -> Frozen {
    Frozen::submit(
        id,
        pin,
        "create",
        &BTreeMap::from([
            ("name".into(), json!(name)),
            ("purpose".into(), json!("private effect notes")),
        ]),
        &BTreeMap::new(),
    )
    .unwrap()
}

struct Resource {
    directory: PathBuf,
    pin: PublicPin,
    allowed: AtomicBool,
    revision: Mutex<GrantRevision>,
    invocations: AtomicUsize,
    lookups: AtomicUsize,
    can_reconcile: bool,
    hold: AtomicBool,
    written: Notify,
}

impl Resource {
    fn new(directory: PathBuf, can_reconcile: bool) -> Self {
        Self {
            directory,
            pin: pin(),
            allowed: AtomicBool::new(true),
            revision: Mutex::new(GrantRevision::new()),
            invocations: AtomicUsize::new(0),
            lookups: AtomicUsize::new(0),
            can_reconcile,
            hold: AtomicBool::new(false),
            written: Notify::new(),
        }
    }

    fn file(&self, request: &Frozen) -> PathBuf {
        self.directory.join(request.request().id.to_string())
    }

    fn repository(&self, request: &Frozen) -> RepositoryRef {
        RepositoryRef::try_from(format!("agent-{}", request.request().id))
            .unwrap()
    }

    fn handoffs(&self) -> usize {
        self.invocations.load(Ordering::SeqCst)
    }
}

impl Handler for Resource {
    fn authorize(
        &self,
        origin: &Origin,
        request: &Frozen,
    ) -> Result<Grant, Error> {
        if origin != &caller()
            || !self.allowed.load(Ordering::SeqCst)
            || request.request().pin != self.pin
        {
            return Err(Error::Denied);
        }
        Ok(Grant {
            authority: EffectAuthority {
                pin: self.pin.clone(),
                revision: *self.revision.lock().unwrap(),
                summary: Summary {
                    purpose: "Create an agent",
                    target: "Paired computer".into(),
                    options: 2,
                },
            },
            provider_revision: "provider-v1".into(),
        })
    }

    fn invoke<'a>(
        &'a self,
        _: &'a Origin,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        Box::pin(async move {
            if !current() {
                return Resolution::Rejected;
            }
            self.invocations.fetch_add(1, Ordering::SeqCst);
            let repository = self.repository(request);
            std::fs::write(self.file(request), repository.as_str()).unwrap();
            self.written.notify_one();
            if self.hold.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Resolution::Applied { repository }
        })
    }

    fn reconcile<'a>(
        &'a self,
        _: &'a Origin,
        request: &'a Frozen,
        current: CreationGuard,
    ) -> HostFuture<'a, Resolution> {
        Box::pin(async move {
            self.lookups.fetch_add(1, Ordering::SeqCst);
            let repository = self.repository(request);
            if current()
                && self.can_reconcile
                && std::fs::read_to_string(self.file(request))
                    .is_ok_and(|actual| actual == repository.as_str())
            {
                Resolution::Applied { repository }
            } else {
                Resolution::NeedsReview
            }
        })
    }
}

fn registry(path: &Path, resource: &Arc<Resource>) -> Registry {
    Registry::at(path.join("plugins"), path.join("disabled.json"), || {})
        .with_stores(Arc::new(Stores::at(path.join("stores"))))
        .with_external_effects(resource.clone())
}

fn approve(
    port: &Port,
    request: &Frozen,
    window: u64,
    now: Instant,
) -> (Gate, Approved) {
    let origin = caller();
    let authority = port.effect_authority(&origin, request).unwrap();
    let context = Context {
        host: origin.host,
        principal: origin.principal,
        owner: Owner {
            window,
            package: origin.package,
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

#[test]
fn client_external_reservation_recovers_a_started_effect_once() {
    heiko_testing::block_on_io(async {
        for can_reconcile in [true, false] {
            let path = tempfile::tempdir().unwrap();
            let resources = path.path().join("external");
            std::fs::create_dir(&resources).unwrap();
            let resource = Arc::new(Resource::new(resources, can_reconcile));
            resource.hold.store(true, Ordering::SeqCst);
            let registry = registry(path.path(), &resource);
            let request =
                request(&resource.pin, OperationId::new(), "Original");
            let port = registry.client_service_port();
            let (_first_gate, first) =
                approve(&port, &request, 1, Instant::now());
            let (_second_gate, second) =
                approve(&port, &request, 2, Instant::now());
            let first_port = registry.client_service_port();
            let first =
                tokio::spawn(
                    async move { first_port.create_approved(first).await },
                );
            tokio::time::timeout(
                Duration::from_secs(3),
                resource.written.notified(),
            )
            .await
            .unwrap();
            assert_eq!(resource.handoffs(), 1);
            assert!(resource.file(&request).is_file());
            assert!(matches!(
                port.create_approved(second).await,
                Err(Error::Unavailable)
            ));
            assert_eq!(resource.handoffs(), 1);
            first.abort();
            assert!(first.await.unwrap_err().is_cancelled());
            let ledger = open(&registry).await.unwrap();
            assert_eq!(
                ledger
                    .read(&caller(), request.request().id)
                    .await
                    .unwrap()
                    .unwrap()
                    .state,
                State::Started
            );
            drop(ledger);
            drop(port);
            drop(registry);

            let registry = self::registry(path.path(), &resource);
            registry
                .recover_external_effects(&caller().host)
                .await
                .unwrap();
            let port = registry.client_service_port();
            let (_gate, replay) = approve(&port, &request, 3, Instant::now());
            let result = port.create_approved(replay).await.unwrap();
            let expected = if can_reconcile {
                Outcome::Created {
                    repository: resource.repository(&request),
                }
            } else {
                Outcome::NeedsReview
            };
            assert_eq!(result, expected);
            assert_eq!(resource.handoffs(), 1);
            assert_eq!(resource.lookups.load(Ordering::SeqCst), 1);
            let changed =
                self::request(&resource.pin, request.request().id, "Changed");
            let (_gate, changed) = approve(&port, &changed, 4, Instant::now());
            assert!(matches!(
                port.create_approved(changed).await,
                Err(Error::ChangedPayload)
            ));
            assert_eq!(resource.handoffs(), 1);
        }
    });
}

#[test]
fn client_external_reservation_rejects_unstarted_and_revoked_attempts() {
    heiko_testing::block_on_io(async {
        let path = tempfile::tempdir().unwrap();
        let resources = path.path().join("external");
        std::fs::create_dir(&resources).unwrap();
        let resource = Arc::new(Resource::new(resources, false));
        let registry = registry(path.path(), &resource);
        let original = request(&resource.pin, OperationId::new(), "Original");
        let mut forged: serde_json::Value =
            serde_json::from_slice(original.bytes()).unwrap();
        forged["outcome"] =
            json!({"status": "created", "repository": "forged"});
        let forged = serde_json::to_vec(&forged).unwrap();
        assert!(Frozen::decode(&forged).is_err());
        {
            let ledger = open(&registry).await.unwrap();
            let receipt = ledger
                .reserve(&caller(), &original, "provider-v1")
                .await
                .unwrap();
            assert_eq!(receipt.state, State::Reserved);
        }
        drop(registry);

        let registry = self::registry(path.path(), &resource);
        registry
            .recover_external_effects(&caller().host)
            .await
            .unwrap();
        let port = registry.client_service_port();
        let (_gate, old) = approve(&port, &original, 1, Instant::now());
        assert_eq!(port.create_approved(old).await.unwrap(), Outcome::Rejected);

        let attempt = request(&resource.pin, OperationId::new(), "Retry");
        let (_gate, stale) = approve(
            &port,
            &attempt,
            1,
            Instant::now() - Duration::from_secs(121),
        );
        assert!(matches!(
            port.create_approved(stale).await,
            Err(Error::Denied)
        ));
        let (mut gate, offline) = approve(&port, &attempt, 1, Instant::now());
        gate.disconnect();
        assert!(matches!(
            port.create_approved(offline).await,
            Err(Error::Denied)
        ));
        let (_gate, revoked) = approve(&port, &attempt, 1, Instant::now());
        *resource.revision.lock().unwrap() = GrantRevision::new();
        assert!(matches!(
            port.create_approved(revoked).await,
            Err(Error::Denied)
        ));
        let (_gate, revoked) = approve(&port, &attempt, 1, Instant::now());
        resource.allowed.store(false, Ordering::SeqCst);
        assert!(matches!(
            port.create_approved(revoked).await,
            Err(Error::Denied)
        ));
        assert_eq!(resource.handoffs(), 0);
        assert_eq!(resource.lookups.load(Ordering::SeqCst), 0);

        resource.allowed.store(true, Ordering::SeqCst);
        let (_gate, retry) = approve(&port, &attempt, 2, Instant::now());
        assert_eq!(
            port.create_approved(retry).await.unwrap(),
            Outcome::Created {
                repository: resource.repository(&attempt),
            }
        );
        assert_eq!(resource.handoffs(), 1);
    });
}
