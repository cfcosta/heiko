use heiko_ui_client::{
    binding::MountId,
    operation::create::{
        Frozen as Create,
        Outcome as CreateOutcome,
        RepositoryRef,
        confirmation::{Approved, GrantRevision, Summary},
    },
};
use heiko_ui_plugin::client_services::EffectAuthority;

use super::*;

fn pin() -> PublicPin {
    let contract = ServiceContract::parse_json(r#"{
        "manage": {"version":1, "scope":"host", "row":{}, "commands":{
            "create":{"target":"create", "returns":"repository", "handler":"effect",
                "arguments":{"name":"nonempty_string","purpose":"nonempty_string","servers":"server_names"}}
        }}
    }"#).unwrap();
    let schema = &contract.0["manage"];
    let consents = resolve(
        &PackageId::new("layout"),
        &[],
        &[PublishedService {
            provider: PackageId::new("agents"),
            name: "agents.manage".into(),
            schema: schema.clone(),
        }],
        &BTreeMap::new(),
        [(
            "agents".to_owned(),
            ServiceImport {
                service: "agents.manage".into(),
                version: schema.version,
                queries: Default::default(),
                commands: ["create".into()].into(),
                optional: false,
            },
        )],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(result) = &consents["agents"] else {
        panic!("expected a completed resolution");
    };
    result.public.clone()
}

fn create(
    id: OperationId,
    pin: &PublicPin,
    name: &str,
    purpose: &str,
) -> Create {
    Create::submit(
        id,
        pin,
        "create",
        &[
            ("name".into(), json!(name)),
            ("purpose".into(), json!(purpose)),
            ("servers".into(), json!([])),
        ]
        .into(),
        &SubmittedFields::new(),
    )
    .unwrap()
}

struct Sink {
    pin: PublicPin,
    revision: Mutex<GrantRevision>,
    applied: Mutex<Vec<(OperationId, [u8; 32])>>,
}

impl ClientServices for Sink {
    fn read(&self, _: Origin, _: Read) -> HostFuture<'_, Result<Page, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn submit(
        &self,
        _: Origin,
        _: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn status(
        &self,
        _: Origin,
        _: String,
        _: OperationId,
    ) -> HostFuture<'_, Result<Status, Error>> {
        Box::pin(async { Err(Error::Unavailable) })
    }

    fn effect_authority(
        &self,
        origin: &Origin,
        request: &Create,
    ) -> Result<EffectAuthority, Error> {
        if origin.principal != "owner" || origin.package.as_str() != "layout" {
            return Err(Error::Denied);
        }
        Ok(EffectAuthority {
            pin: self.pin.clone(),
            revision: *self.revision.lock().unwrap(),
            summary: Summary {
                purpose: "Create an agent",
                target: request.request().arguments["name"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                options: request.request().arguments.len(),
            },
        })
    }

    fn create_approved(
        &self,
        approved: Approved,
    ) -> HostFuture<'_, Result<CreateOutcome, Error>> {
        Box::pin(async move {
            let context = approved.context();
            if !approved.is_current(std::time::Instant::now())
                || context.grant_revision != *self.revision.lock().unwrap()
            {
                return Err(Error::Denied);
            }
            let frozen = approved.request();
            self.applied
                .lock()
                .unwrap()
                .push((frozen.request().id, frozen.hash()));
            let repository = RepositoryRef::try_from(
                frozen.request().arguments["name"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            )
            .unwrap();
            Ok(CreateOutcome::Created { repository })
        })
    }
}

#[test]
fn client_effect_confirmation_checks_the_live_authority_at_the_host_boundary() {
    const CANARY: &str = "synthetic-argument-canary";
    let pin = pin();
    let sink = Arc::new(Sink {
        pin: pin.clone(),
        revision: Mutex::new(GrantRevision::new()),
        applied: Mutex::new(Vec::new()),
    });
    let (_dir, host) = with_port(sink.clone());
    let (tx, _rx) = mpsc::unbounded_channel();
    let events = HostEventsTx {
        host: Arc::downgrade(&host),
        tx,
    };
    let origin = Origin {
        host: host.replica_id().to_string(),
        package: PackageId::new("layout"),
        principal: "owner".into(),
    };
    let owner = |window| Owner {
        window,
        package: origin.package.clone(),
        contribution: ContributionId::new("form"),
        surface: "new-agent".into(),
        project: None,
    };
    let session = events.effect_session(
        origin.clone(),
        owner(1),
        MountId::allocate().unwrap(),
    );
    let other_window = events.effect_session(
        origin.clone(),
        owner(2),
        MountId::allocate().unwrap(),
    );
    let other_host = events.effect_session(
        Origin {
            host: "different-host".into(),
            ..origin.clone()
        },
        owner(1),
        MountId::allocate().unwrap(),
    );
    let other_principal = events.effect_session(
        Origin {
            principal: "guest".into(),
            ..origin.clone()
        },
        owner(1),
        MountId::allocate().unwrap(),
    );
    let first = create(OperationId::new(), &pin, "first-agent", CANARY);
    let second = create(OperationId::new(), &pin, "second-agent", CANARY);
    let first_review = session.review(first.clone()).unwrap();
    let second_review = session.review(second.clone()).unwrap();
    assert!(!format!("{second_review:?}").contains(CANARY));
    assert_eq!(second_review.summary.target, "second-agent");
    assert_eq!(second_review.provider, "agents");
    assert_eq!(second_review.host, origin.host);
    assert_eq!(second_review.id(), second.request().id);
    let ticket = second_review.decision();

    host.runtime.block_on(async {
        let swapped = create(
            second.request().id,
            &pin,
            "second-agent",
            "changed-purpose",
        );
        assert_eq!(
            session.confirm(ticket, swapped).await,
            Err(Error::ChangedPayload)
        );
        assert_eq!(
            other_window.confirm(ticket, second.clone()).await,
            Err(Error::Invalid)
        );
        assert_eq!(
            other_host.confirm(ticket, second.clone()).await,
            Err(Error::Denied)
        );
        assert_eq!(
            other_principal.confirm(ticket, second.clone()).await,
            Err(Error::Denied)
        );
        assert!(sink.applied.lock().unwrap().is_empty());
        session.cancel(first_review.decision(), &first).unwrap();
        assert_eq!(
            session.confirm(first_review.decision(), first).await,
            Err(Error::Invalid)
        );
        assert_eq!(
            session.confirm(ticket, second.clone()).await,
            Ok(CreateOutcome::Created {
                repository: RepositoryRef::try_from("second-agent".to_owned())
                    .unwrap()
            })
        );
        assert_eq!(
            session.confirm(ticket, second.clone()).await,
            Err(Error::Invalid)
        );

        let third = create(OperationId::new(), &pin, "third-agent", CANARY);
        let review = session.review(third.clone()).unwrap();
        *sink.revision.lock().unwrap() = GrantRevision::new();
        assert_eq!(
            session.confirm(review.decision(), third).await,
            Err(Error::Denied)
        );

        let fourth = create(OperationId::new(), &pin, "fourth-agent", CANARY);
        let review = session.review(fourth.clone()).unwrap();
        session.disconnect();
        assert_eq!(
            session.confirm(review.decision(), fourth).await,
            Err(Error::Invalid)
        );
        assert!(matches!(
            session.review(create(
                OperationId::new(),
                &pin,
                "later-agent",
                CANARY
            )),
            Err(Error::Unavailable)
        ));
        assert_eq!(
            *sink.applied.lock().unwrap(),
            [(second.request().id, second.hash())]
        );
    });
}
