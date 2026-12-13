use std::collections::BTreeMap;

use heiko_remote::{
    Address,
    Credentials,
    Fingerprint,
    PairingCode,
    PairingSecret,
};
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_state::{
    pairing::{PairRequest, PairStep, PairingUpdate, Progress},
    remote::{
        DriverCommand,
        MachineEvent,
        PairedSession,
        RemoteMachine,
        RemoteOut,
    },
    route::Route,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::root::{Catalog, Choice};

const CODE: &str = "PX9M-K7QA";

fn target(runner: &RuneScreenRunner, label: &str) -> ElementInfo {
    runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some(label)
        })
        .unwrap_or_else(|| panic!("missing button {label}"))
}

fn click(runner: &mut RuneScreenRunner, label: &str) {
    runner
        .click(target(runner, label).key.as_deref().unwrap())
        .unwrap();
}

fn one(runner: &mut RuneScreenRunner) -> WorkspaceEvent {
    let events = runner.state_mut().take_workspace_events();
    let [event] = events.as_slice() else {
        panic!("expected one event, got {events:?}");
    };
    event.clone()
}

fn present(runner: &mut RuneScreenRunner, outs: Vec<RemoteOut>) {
    for out in outs {
        if let RemoteOut::Pairing(update) = out {
            runner.state_mut().update_workspace(|workspace| {
                ((), workspace.apply_pairing(update))
            });
        }
    }
    runner.invalidate();
    runner.settle();
}

fn step(runner: &RuneScreenRunner) -> Route {
    runner.state().with_workspace(|ws| ws.route().clone())
}

#[test]
fn client_pairing_flow_checks_the_live_native_recipient_and_discards_cancelled_answers()
 {
    let good = ClientContribution {
        package: PackageId::new("pairing-test"),
        contribution: ContributionId::new("window"),
        api: ApiVersion::V1,
    };
    let invalid = ClientContribution {
        package: PackageId::new("pairing-invalid"),
        ..good.clone()
    };
    let mut roots = Catalog::default();
    for (id, source) in [
        (
            good.clone(),
            r#"
local ui = require("heiko").ui
local function safe(value)
    if type(value) == "string" then
        assert(not string.find(value, "PX9M-K7QA", 1, true))
    elseif type(value) == "table" then
        for _, data in value do safe(data) end
    end
end
return ui.root {id = "window", render = function(window, nav, body, children)
    local view = window.pair_flow
    if not view then return body end
    safe(window)
    local controls = {}
    if view.step == "welcome" then
        table.insert(controls, ui.button("Enter address", nav.pair_flow({kind = "address"}), "address"))
        table.insert(controls, ui.button("Scan QR code", nav.pair_flow({kind = "scan"}), "scan"))
    end
    if view.can_back then table.insert(controls, ui.button("Back", nav.pair_flow({kind = "back"}), "back")) end
    if view.can_cancel then table.insert(controls, ui.button("Cancel", nav.pair_flow({kind = "cancel"}), "cancel")) end
    local mount = children["native/pairing-controls"]
    if mount then return ui.with_header(ui.row(controls), mount) end
    return ui.row(controls)
end}
"#,
        ),
        (
            invalid.clone(),
            r#"
local ui = require("heiko").ui
return ui.root {id = "window", render = function(window, nav)
    return ui.button("Synthetic trust", nav.pair_flow({kind = "trust"}), "trust")
end}
"#,
        ),
    ] {
        roots
            .register_luau(
                id,
                1,
                BTreeMap::from([("client".into(), source.into())]),
                "client".into(),
            )
            .unwrap();
    }

    let viewport = (390., 880.);
    let mut state = RuneShellState::new_workspace(viewport.0);
    state.navigate_workspace(Route::Pair(PairStep::Welcome));
    let choice = Choice::Installed(good);
    let mut runner =
        RuneScreenRunner::with_root(state, viewport, &roots, &choice).unwrap();
    assert_eq!(runner.root(), choice);
    assert!(
        runner
            .choose_root(&roots, &Choice::Installed(invalid))
            .is_err()
    );
    assert_eq!(runner.root(), choice);
    runner.state_mut().take_workspace_events();
    click(&mut runner, "Enter address");

    let expected: Address = "127.0.0.1:7443".parse().unwrap();
    runner.state_mut().pair_address.set(expected.to_string());
    runner.click("input-pair-code").unwrap();
    for character in CODE.chars() {
        runner.send_key(rune::KeyEvent {
            key: rune::Key::Text(character.to_string()),
            mods: rune::Mods::default(),
        });
    }
    assert!(runner.state().pair_code.is_secure());
    assert!(!runner.state().pair_code.has_history());
    runner
        .choose_root(&roots, &choice)
        .expect("no secret in the projected window");
    assert!(runner.elements().iter().all(|element| {
        element
            .text
            .as_ref()
            .is_none_or(|text| !text.contains(CODE))
    }));
    assert!(
        !runner
            .state()
            .with_workspace(|ws| format!("{:?}", ws.fields))
            .contains(CODE)
    );

    click(&mut runner, "Connect");
    let typed = one(&mut runner);
    let secret = PairingSecret::typed(CODE).unwrap();
    assert_eq!(
        typed,
        WorkspaceEvent::Pair(PairRequest::Typed {
            address: expected.clone(),
            secret: secret.clone()
        })
    );
    assert!(!format!("{typed:?}").contains(secret.as_str()));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    let mut machine =
        RemoteMachine::new("Test phone", heiko_remote::outbox::Outbox::new(0));
    let trying = machine.handle(MachineEvent::Workspace(typed));
    let probe = trying
        .commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::Probe { from, address } => {
                assert_eq!(address, &expected);
                Some(*from)
            }
            _ => None,
        })
        .unwrap();
    present(&mut runner, trying.outs);

    let first = Fingerprint([17; 32]);
    let other = Fingerprint([34; 32]);
    let compared = machine.handle(MachineEvent::ProbeFinished {
        from: probe,
        result: Ok(first),
    });
    present(&mut runner, compared.outs);

    let trust = target(&runner, "Trust and pair");
    let [x, y, width, height] = trust.rect;
    let (x, y) = (x + width / 2., y + height / 2.);
    runner.runtime.pointer_move(x, y);
    runner.runtime.pointer_down(x, y);
    let competing: Address = "127.0.0.2:7443".parse().unwrap();
    present(
        &mut runner,
        vec![RemoteOut::Pairing(PairingUpdate::Progress(
            Progress::Compare {
                address: competing,
                fingerprint: other,
            },
        ))],
    );
    runner.runtime.pointer_up(x, y);
    runner.settle();
    assert!(runner.state_mut().take_workspace_events().is_empty());
    assert_ne!(target(&runner, "Trust and pair").key, trust.key);

    let attempt = machine.handle(MachineEvent::Workspace(
        WorkspaceEvent::Pair(PairRequest::Trust(other)),
    ));
    assert!(
        !attempt
            .commands
            .iter()
            .any(|command| matches!(command, DriverCommand::Pair { .. }))
    );
    present(
        &mut runner,
        vec![RemoteOut::Pairing(PairingUpdate::Progress(
            Progress::Compare {
                address: expected.clone(),
                fingerprint: first,
            },
        ))],
    );
    click(&mut runner, "Trust and pair");
    let approved = one(&mut runner);
    assert_eq!(approved, WorkspaceEvent::Pair(PairRequest::Trust(first)));
    let pairing = machine.handle(MachineEvent::Workspace(approved));
    let exchange = pairing
        .commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::Pair {
                from,
                address,
                fingerprint,
                secret: sent,
                ..
            } => {
                assert_eq!(address, &expected);
                assert_eq!(*fingerprint, first);
                assert_eq!(sent, &secret);
                Some(*from)
            }
            _ => None,
        })
        .unwrap();
    present(&mut runner, pairing.outs);

    click(&mut runner, "Cancel");
    let cancel = one(&mut runner);
    assert_eq!(cancel, WorkspaceEvent::Pair(PairRequest::Cancel));
    let cancelled = machine.handle(MachineEvent::Workspace(cancel));
    present(&mut runner, cancelled.outs);
    assert!(runner.state().pair_code.text.is_empty());
    assert!(!runner.state().pair_code.has_history());
    let credentials = |fingerprint| Credentials {
        version: 1,
        host_id: heiko_crdt::dot::ReplicaId::from_bytes([3; 16]),
        host: "desk".into(),
        address: expected.clone(),
        fingerprint,
        device: "phone".into(),
        token: "synthetic-token".into(),
    };
    let result = |fingerprint, conn_id| PairedSession {
        credentials: credentials(fingerprint),
        conn_id,
        executed: Default::default(),
        store_error: None,
    };
    let late = machine.handle(MachineEvent::PairFinished {
        from: exchange,
        result: Ok(result(first, 1)),
    });
    assert!(machine.credentials().is_none());
    present(&mut runner, late.outs);
    assert_eq!(step(&runner), Route::Pair(PairStep::Address));
    assert!(
        runner
            .state()
            .with_workspace(|workspace| workspace.pairing.computer.is_none())
    );

    click(&mut runner, "Back");
    click(&mut runner, "Scan QR code");
    let scan = one(&mut runner);
    assert_eq!(scan, WorkspaceEvent::Pair(PairRequest::Scan));
    let scanning = machine.handle(MachineEvent::Workspace(scan));
    let camera = scanning
        .commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::Scan { from } => Some(*from),
            _ => None,
        })
        .unwrap();
    present(&mut runner, scanning.outs);
    let qr = PairingCode {
        address: expected.clone(),
        fingerprint: first,
        host: "desk".into(),
        secret,
    };
    let scanned = machine.handle(MachineEvent::ScanFinished {
        from: camera,
        result: Ok(Some(qr.to_string())),
    });
    let exchange = scanned
        .commands
        .iter()
        .find_map(|command| match command {
            DriverCommand::Pair {
                from,
                address,
                fingerprint,
                ..
            } => {
                assert_eq!(address, &expected);
                assert_eq!(*fingerprint, first);
                Some(*from)
            }
            _ => None,
        })
        .unwrap();
    present(&mut runner, scanned.outs);
    let paired = machine.handle(MachineEvent::PairFinished {
        from: exchange,
        result: Ok(result(first, 2)),
    });
    present(&mut runner, paired.outs);
    assert_eq!(step(&runner), Route::Pair(PairStep::Paired));
    assert_eq!(
        machine.credentials().map(|creds| &creds.address),
        Some(&expected)
    );
}
