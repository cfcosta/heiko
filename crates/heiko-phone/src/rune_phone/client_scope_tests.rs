use std::{collections::BTreeMap, path::Path};

use heiko_remote::{
    Credentials,
    DotContext,
    Down,
    Fingerprint,
    PairingSecret,
    Payload,
    ReplicaId,
    Up,
    outbox::{ClientScope, Outbox},
    wire::ClientServices,
};
use heiko_ui_client::{
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    contract::ServiceContract,
    imports::ServiceImport,
    operation::{Frozen, OperationId, Outcome, Status, SubmittedFields},
    read::QueryScope,
    remote::{ClientRequest, ClientStatus, ClientStatusReply},
    resolve::{PublishedService, Resolution, resolve},
};
use heiko_ui_plugin::client_services::Origin;
use heiko_ui_rune::RuneScreenRunner;
use heiko_ui_state::{
    client_operations::{Notice, State, Target},
    remote::{
        DriverCommand,
        From,
        MachineEvent,
        MachineStep,
        PairedSession,
        RemoteMachine,
        RemoteOut,
        SaveId,
        store,
    },
};

use super::*;

pub(super) fn credentials(host: u8, device: &str) -> Credentials {
    Credentials {
        version: 1,
        host_id: ReplicaId::from_bytes([host; 16]),
        host: "Desk".to_owned(),
        address: "127.0.0.1:7443".parse().unwrap(),
        fingerprint: Fingerprint([host; 32]),
        device: device.to_owned(),
        token: "token".repeat(9),
    }
}

pub(super) fn operation(target: &str) -> Frozen {
    let contract = ServiceContract::parse_json(
        r#"{"tasks":{"version":1,"scope":"project","row":{"done":"boolean"},"commands":{"finish":{"target":"row","returns":"row","offline":"queue"}}}}"#,
    ).unwrap();
    let candidate = PublishedService {
        provider: PackageId::new("tracker"),
        name: "tracker.tasks".to_owned(),
        schema: contract.0["tasks"].clone(),
    };
    let import = ServiceImport {
        service: candidate.name.clone(),
        version: candidate.schema.version,
        queries: Default::default(),
        commands: ["finish".to_owned()].into(),
        optional: false,
    };
    let resolved = resolve(
        &PackageId::new("layout"),
        &[],
        &[candidate],
        &BTreeMap::new(),
        [("tasks".to_owned(), import)],
        &BTreeMap::new(),
    )
    .unwrap();
    let Resolution::Available(service) = &resolved["tasks"] else {
        panic!("expected a public pin");
    };
    Frozen::submit(
        OperationId::new(),
        &Proposal {
            scope: QueryScope {
                host: "sample".into(),
                principal: "sample".into(),
                project: "garden".into(),
                provider: service.provider.clone(),
                service: service.name.clone(),
                version: service.version,
                query: "list".into(),
                arguments: BTreeMap::new(),
            },
            pin: service.public.clone(),
            command: "finish".to_owned(),
            record: RecordRef {
                id: RecordId::new(target),
                revision: Revision::new("original"),
            },
            arguments: BTreeMap::new(),
        },
        &SubmittedFields::new(),
    )
    .unwrap()
}

fn apply(phone: &mut PhoneRuneState, step: &MachineStep) {
    for out in &step.outs {
        phone.apply_remote_out(out.clone());
    }
}

fn saved(step: &MachineStep) -> (SaveId, Outbox) {
    step.commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::SaveOutbox { save, snapshot } => {
                Some((*save, snapshot.clone()))
            }
            _ => None,
        })
        .expect("outbox snapshot")
}

fn finish_save(
    machine: &mut RemoteMachine,
    dir: &Path,
    saved: (SaveId, Outbox),
) -> MachineStep {
    saved.1.store(dir).unwrap();
    machine.handle(MachineEvent::OutboxSaved {
        save: saved.0,
        result: Ok(()),
    })
}

fn negotiate(machine: &mut RemoteMachine, conn_id: u64) -> MachineStep {
    machine.handle(MachineEvent::SessionCapabilities {
        conn_id,
        services: Some(ClientServices::V1),
    })
}

fn send(
    machine: &mut RemoteMachine,
    scope: &ClientScope,
    frozen: &Frozen,
) -> MachineStep {
    machine.handle(MachineEvent::ClientSubmit {
        scope: scope.clone(),
        package: PackageId::new("layout"),
        operation: frozen.clone(),
    })
}

fn sent(step: &MachineStep) -> Vec<Up> {
    step.commands
        .iter()
        .flat_map(|command| match command {
            DriverCommand::SendUps { ups, .. } => ups.clone(),
            DriverCommand::SendEphemeral { up, .. } => vec![up.clone()],
            _ => Vec::new(),
        })
        .collect()
}

fn response(
    conn_id: u64,
    correlation: u64,
    operation: OperationId,
) -> MachineEvent {
    MachineEvent::ClientReply {
        conn_id,
        correlation,
        body: Payload::encode_wire(&ClientStatusReply {
            operation,
            project: "garden".into(),
            answer: ClientStatus::Report {
                status: Status::Terminal {
                    version: 1,
                    outcome: Outcome::Denied,
                },
            },
        })
        .unwrap(),
    }
}

fn pair(
    machine: &mut RemoteMachine,
    creds: &Credentials,
    conn_id: u64,
) -> MachineStep {
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Typed {
            address: creds.address.clone(),
            secret: PairingSecret::typed("K7QM-2XPA").unwrap(),
        },
    )));
    machine.handle(MachineEvent::ProbeFinished {
        from: From::Pairing(machine.pairing_gen()),
        result: Ok(creds.fingerprint),
    });
    machine.handle(MachineEvent::Workspace(WorkspaceEvent::Pair(
        PairRequest::Trust(creds.fingerprint),
    )));
    machine.handle(MachineEvent::PairFinished {
        from: From::Pairing(machine.pairing_gen()),
        result: Ok(PairedSession {
            credentials: creds.clone(),
            conn_id,
            executed: DotContext::new(),
            store_error: None,
        }),
    })
}

fn visible(phone: &PhoneRuneState, label: &str) -> bool {
    RuneScreenRunner::new(phone.shell.clone(), PHONE_VIEWPORT)
        .elements()
        .iter()
        .any(|element| {
            !element.exiting && element.text.as_deref() == Some(label)
        })
}

#[test]
fn client_forget_operations_never_crosses_pairing_or_host_boundaries() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let first = credentials(1, "first-pair");
    let first_scope = ClientScope::from(&first);
    let second = credentials(2, "second-pair");
    let second_scope = ClientScope::from(&second);
    let replacement = credentials(1, "replacement-pair");
    let replacement_scope = ClientScope::from(&replacement);
    store(root, Some(&first)).unwrap();
    let replica = ReplicaId::from_bytes([9; 16]);
    let (mut machine, boot) = RemoteMachine::boot(
        "phone".into(),
        Some(first.clone()),
        Outbox::with_replica(replica),
        None,
    );
    let mut phone = PhoneRuneState::new("phone");
    apply(&mut phone, &boot);
    let session = From::Session(machine.session_gen());
    let connected = machine.handle(MachineEvent::SessionConnected {
        from: session,
        conn_id: 7,
        executed: DotContext::new(),
    });
    apply(&mut phone, &connected);
    negotiate(&mut machine, 7);
    machine.handle(MachineEvent::SessionDisconnected { from: session });
    let command = operation("old-private-target");
    let id = command.request().id;
    let queued = send(&mut machine, &first_scope, &command);
    apply(&mut phone, &queued);
    assert_eq!(phone.client_operation_state(id), Some(&State::Queued));
    assert!(sent(&finish_save(&mut machine, root, saved(&queued))).is_empty());
    let stored = Outbox::load_existing(root).unwrap();
    assert_eq!(stored.client_operations(&first_scope).count(), 1);
    assert_eq!(stored.pending().count(), 1);

    machine.handle(MachineEvent::SessionRetryReady { from: session });
    let connecting = machine.handle(MachineEvent::SessionConnected {
        from: session,
        conn_id: 8,
        executed: DotContext::new(),
    });
    apply(&mut phone, &connecting);
    assert!(sent(&connecting).is_empty());
    let restored = negotiate(&mut machine, 8);
    let outbound = sent(&restored);
    let [
        Up::Client {
            id: Some(delivery),
            body,
        },
    ] = outbound.as_slice()
    else {
        panic!("restored command");
    };
    let ClientRequest::Command { frozen, .. } = body.decode().unwrap() else {
        panic!("frozen request");
    };
    assert_eq!(frozen, command.bytes());
    let ack = machine.handle(MachineEvent::SessionDown {
        from: session,
        cursor: None,
        down: Down::Ack { up: *delivery },
    });
    apply(&mut phone, &ack);
    phone
        .shell
        .navigate_workspace(Route::Pair(PairStep::Paired));
    assert!(visible(&phone, "Waiting for outcome"));
    let ack_frames = sent(&ack);
    let [Up::Client { id: None, body }] = ack_frames.as_slice() else {
        panic!("lookup for accepted operation");
    };
    let ClientRequest::Lookup { correlation, .. } = body.decode().unwrap()
    else {
        panic!("lookup payload");
    };
    let prior_timer = ack
        .commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::WaitClientLookup { token, .. } => Some(*token),
            _ => None,
        })
        .unwrap();
    let (_, before_forget) = saved(&ack);
    before_forget.store(root).unwrap();
    let reset_generation = machine.save_retry_generation();

    let discard = operation("discarded-private-target");
    let queued = send(&mut machine, &first_scope, &discard);
    apply(&mut phone, &queued);
    assert!(visible(
        &phone,
        "Discarding a sent request cannot undo changes on the computer."
    ));
    let discard_id = discard.request().id;
    let queued_delivery = machine
        .outbox()
        .client_operations(&first_scope)
        .find(|pending| pending.id == discard_id)
        .unwrap()
        .dot()
        .counter;
    let dropped = machine.handle(MachineEvent::Workspace(
        WorkspaceEvent::Pair(PairRequest::Discard(queued_delivery)),
    ));
    apply(&mut phone, &dropped);
    assert!(sent(&finish_save(&mut machine, root, saved(&dropped))).is_empty());
    assert_eq!(phone.client_operation_state(discard_id), None);
    assert!(sent(&send(&mut machine, &first_scope, &discard)).is_empty());
    assert_eq!(machine.outbox().client_operations(&first_scope).count(), 1);
    let on_disk = Outbox::load_existing(root).unwrap();
    let (mut after_discard, _) =
        RemoteMachine::boot("phone".into(), Some(first.clone()), on_disk, None);
    assert!(sent(&send(&mut after_discard, &first_scope, &discard)).is_empty());
    assert_eq!(
        after_discard
            .outbox()
            .client_operations(&first_scope)
            .count(),
        1
    );

    let late = send(&mut machine, &first_scope, &operation("old-save-only"));
    let (old_save, _) = saved(&late);

    let forget = machine.handle(MachineEvent::Forget);
    assert!(
        forget
            .commands
            .iter()
            .any(|command| matches!(command, DriverCommand::AbortSession))
    );
    assert!(
        forget
            .commands
            .iter()
            .any(|command| matches!(command, DriverCommand::DeleteCredentials))
    );
    let late_status = response(8, correlation, id);
    let late_timer = MachineEvent::ClientLookupReady {
        conn_id: 8,
        token: prior_timer,
    };
    let late_save = MachineEvent::OutboxSaved {
        save: old_save,
        result: Err("old write".to_owned()),
    };
    let late_retry = MachineEvent::OutboxRetryReady {
        generation: reset_generation,
    };
    for event in [
        late_status.clone(),
        late_timer.clone(),
        late_save.clone(),
        late_retry.clone(),
    ] {
        assert!(machine.handle(event).is_empty());
    }
    store(root, None).unwrap();
    apply(&mut phone, &forget);
    assert!(sent(&finish_save(&mut machine, root, saved(&forget))).is_empty());
    assert_eq!(phone.client_operation_state(id), None);
    assert!(heiko_ui_state::remote::load(root).is_none());
    assert!(Outbox::load_existing(root).unwrap().is_empty());

    for (creds, scope, conn_id) in [
        (&second, &second_scope, 9),
        (&replacement, &replacement_scope, 10),
    ] {
        store(root, Some(creds)).unwrap();
        let switched = pair(&mut machine, creds, conn_id);
        apply(&mut phone, &switched);
        assert!(sent(&switched).is_empty());
        assert!(
            sent(&finish_save(&mut machine, root, saved(&switched))).is_empty()
        );
        assert!(sent(&negotiate(&mut machine, conn_id)).is_empty());
        for event in [
            late_status.clone(),
            late_timer.clone(),
            late_save.clone(),
            late_retry.clone(),
        ] {
            assert!(machine.handle(event).is_empty());
        }
        assert!(send(&mut machine, &first_scope, &command).is_empty());
        assert!(!phone.apply_remote_out(RemoteOut::ClientOperation {
            origin: Origin {
                host: first_scope.host.to_string(),
                principal: first_scope.pairing.clone(),
                package: PackageId::new("layout"),
            },
            notice: Notice {
                id,
                delivery: 1,
                target: Target {
                    provider: PackageId::new("tracker"),
                    service: "tracker.tasks".into(),
                    project: "garden".into(),
                    record: RecordId::new("shared-record"),
                },
                state: State::Waiting,
            },
        }));
        phone
            .shell
            .navigate_workspace(Route::Pair(PairStep::Paired));
        assert!(!visible(&phone, "Waiting for outcome"));
        assert_eq!(phone.client_operation_state(id), None);
        let disk = Outbox::load_existing(root).unwrap();
        assert_eq!(disk.client_scope().as_ref(), Some(scope));
        assert_eq!(disk.replica(), replica);
        assert!(disk.is_empty());
        assert_eq!(disk.client_operations(&first_scope).count(), 0);

        let queued = send(&mut machine, scope, &command);
        let outbound = sent(&finish_save(&mut machine, root, saved(&queued)));
        let [
            Up::Client {
                id: Some(number), ..
            },
        ] = outbound[..]
        else {
            panic!("same operation ID is scoped to this pairing");
        };
        assert!(number > queued_delivery);
        assert!(machine.handle(late_status.clone()).is_empty());
    }

    // Even a crash leaving the previous outbox behind new credentials
    // cannot revive old private bytes, status or a request for a receipt.
    let current = heiko_ui_state::remote::load(root).unwrap();
    let (mut recovered, boot) =
        RemoteMachine::boot("phone".into(), Some(current), before_forget, None);
    apply(&mut phone, &boot);
    let from = From::Session(recovered.session_gen());
    recovered.handle(MachineEvent::SessionConnected {
        from,
        conn_id: 11,
        executed: DotContext::new(),
    });
    assert!(sent(&negotiate(&mut recovered, 11)).is_empty());
    assert!(recovered.outbox().is_empty());
    assert_eq!(phone.client_operation_state(id), None);
}

#[test]
fn client_native_pending_review_targets_one_operation_without_resubmission() {
    use heiko_ui_state::pairing::ClientAction;

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();
    let creds = credentials(1, "current-pairing");
    let scope = ClientScope::from(&creds);
    let (mut machine, _) = RemoteMachine::boot(
        "phone".into(),
        Some(creds),
        Outbox::with_replica(ReplicaId::from_bytes([9; 16])),
        None,
    );
    let from = From::Session(machine.session_gen());
    machine.handle(MachineEvent::SessionConnected {
        from,
        conn_id: 7,
        executed: DotContext::new(),
    });
    negotiate(&mut machine, 7);
    let first = operation("private-target");
    let second = operation("private-target");
    let first_id = first.request().id;
    let second_id = second.request().id;
    for frozen in [&first, &second] {
        let queued = send(&mut machine, &scope, frozen);
        assert!(matches!(
            sent(&finish_save(&mut machine, root, saved(&queued))).as_slice(),
            [Up::Client { id: Some(_), .. }]
        ));
    }
    let delivery = machine
        .outbox()
        .client_operations(&scope)
        .last()
        .unwrap()
        .dot()
        .counter;
    let ack = machine.handle(MachineEvent::SessionDown {
        from,
        cursor: None,
        down: Down::Ack { up: delivery },
    });
    let lookups = |step: &MachineStep| -> BTreeMap<OperationId, u64> {
        sent(step)
            .into_iter()
            .map(|up| {
                let Up::Client { id: None, body } = up else {
                    panic!("expected an ephemeral lookup")
                };
                let ClientRequest::Lookup {
                    correlation,
                    operation,
                    ..
                } = body.decode().unwrap()
                else {
                    panic!("manual review can only query status")
                };
                (operation, correlation)
            })
            .collect()
    };
    let automatic = lookups(&ack);
    assert_eq!(automatic.len(), 2);
    let _ = finish_save(&mut machine, root, saved(&ack));

    let action = |scope, operation, action| {
        MachineEvent::Workspace(WorkspaceEvent::Pair(PairRequest::Client {
            scope,
            operation,
            action,
        }))
    };
    let mut old_scope = scope.clone();
    old_scope.pairing = "old-pairing".into();
    let stale =
        machine.handle(action(old_scope, second_id, ClientAction::Lookup));
    assert!(stale.is_empty());
    let review =
        machine.handle(action(scope.clone(), second_id, ClientAction::Lookup));
    let selected = lookups(&review);
    assert_eq!(selected.len(), 1);
    assert_ne!(selected[&second_id], automatic[&second_id]);
    assert!(
        machine
            .handle(response(7, automatic[&second_id], second_id))
            .is_empty()
    );
    assert!(
        machine
            .handle(response(7, selected[&second_id], first_id))
            .is_empty()
    );

    let needs_review = ClientStatusReply {
        operation: second_id,
        project: "garden".into(),
        answer: ClientStatus::Report {
            status: Status::NeedsReview,
        },
    };
    let ambiguous = machine.handle(MachineEvent::ClientReply {
        conn_id: 7,
        correlation: selected[&second_id],
        body: Payload::encode_wire(&needs_review).unwrap(),
    });
    assert!(sent(&ambiguous).is_empty());
    assert_eq!(
        machine.client_operation_state(second_id),
        Some(&State::NeedsReview)
    );
    assert_eq!(
        machine.client_operation_state(first_id),
        Some(&State::Waiting)
    );
    let review_again =
        machine.handle(action(scope.clone(), second_id, ClientAction::Lookup));
    let selected = lookups(&review_again);
    assert_eq!(selected.len(), 1);
    let rejected = machine.handle(response(7, selected[&second_id], second_id));
    assert_eq!(
        machine.client_operation_state(second_id),
        Some(&State::Rejected(
            heiko_ui_state::client_operations::Rejection::Denied
        ))
    );
    assert!(sent(&rejected).is_empty());
    assert_eq!(
        machine.client_operation_state(first_id),
        Some(&State::Waiting)
    );

    let discarded =
        machine.handle(action(scope.clone(), first_id, ClientAction::Discard));
    assert!(discarded.outs.iter().any(|out| matches!(
        out, RemoteOut::ClientOperationDiscarded { scope: actual, operation }
        if actual == &scope && *operation == first_id
    )));
    assert!(sent(&discarded).is_empty());
    assert!(
        machine
            .handle(response(7, automatic[&first_id], first_id))
            .is_empty()
    );
}
