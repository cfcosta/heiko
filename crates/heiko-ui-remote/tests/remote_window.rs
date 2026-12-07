//! The phone's remote lives as long as its window (or its headless
//! [`remote::RemoteChannels`] handle): once dropped, it reaches its computer
//! no more.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{sync::Arc, time::Duration};

use gpui::{TestAppContext, VisualTestContext};
use heiko_agent::tool::RunId;
use heiko_remote::{Address, Payload, Server, ServerConfig, ServerEvent};
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::Catalog,
    pairing::{PairRequest, PairStep, PairingUpdate, Progress},
    phones::PhoneUp,
    remote::{self, Platform, RemoteOut},
    route::Route,
    update::HostUpdate,
};

#[gpui::test]
fn a_closed_window_leaves_the_computer(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .unwrap();
    let computer_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    let (server, mut events) = runtime
        .block_on(Server::start(ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            dir: computer_dir.path().to_owned(),
            host: "desk".into(),
            clock: std::sync::Arc::new(heiko_remote::SystemClock),
        }))
        .unwrap();
    let code = server
        .pairing_code(Address {
            host: "127.0.0.1".into(),
            port: server.local_addr().port(),
        })
        .to_string();

    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", Vec::new(), Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    let mut phone_cx = VisualTestContext::from_window(window.into(), cx);
    let platform = Platform {
        dir: phone_dir.path().to_owned(),
        scan: Arc::new(move || Ok(Some(code.clone()))),
        name: "Test phone".into(),
    };
    phone_cx.update(|_, cx| remote::connect(platform, &workspace, cx));
    workspace.update(&mut phone_cx, |ws, cx| ws.scan_pairing_code(cx));
    let next = |events: &mut tokio::sync::mpsc::UnboundedReceiver<_>| {
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), events.recv())
                .await
                .expect("an event in time")
                .expect("the server runs")
        })
    };
    loop {
        if let ServerEvent::NeedSnapshot { conn, .. } = next(&mut events) {
            server.snapshot(conn, Vec::new());
            break;
        }
    }
    let mut paired = false;
    for _ in 0..200 {
        phone_cx.run_until_parked();
        if workspace.read_with(&phone_cx, |ws, _| {
            ws.route() == &Route::Pair(PairStep::Paired)
        }) {
            paired = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        paired,
        "phone workspace never reached Route::Pair(PairStep::Paired)"
    );

    // The app closes: its window, and with it the phone's connection.
    phone_cx.update(|window, _| window.remove_window());
    drop(workspace);
    cx.update(|_| {});
    loop {
        if let ServerEvent::Left { .. } = next(&mut events) {
            break;
        }
    }
    drop(runtime);
}

/// Pure headless Tokio test driving `remote::drive` end-to-end without
/// `gpui::TestAppContext`: pairs via typed address + fingerprint confirmation,
/// receives `HostUpdate`s, delivers durable `Outbox` requests and observes
/// `Unsent(0)` pruning on server ack, and disconnects cleanly on drop.
#[test]
fn headless_tokio_driver_pairs_streams_updates_and_disconnects_on_drop() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();

    runtime.block_on(async {
        let computer_dir = tempfile::tempdir().unwrap();
        let phone_dir = tempfile::tempdir().unwrap();
        let (server, mut server_events) = Server::start(ServerConfig {
            listen: "127.0.0.1:0".parse().unwrap(),
            dir: computer_dir.path().to_owned(),
            host: "headless-desk".into(),
            clock: Arc::new(heiko_remote::SystemClock),
        })
        .await
        .unwrap();

        let address = Address {
            host: "127.0.0.1".into(),
            port: server.local_addr().port(),
        };
        let pairing_code = server.pairing_code(address.clone());

        let mut channels = remote::drive(Platform {
            dir: phone_dir.path().to_owned(),
            scan: Arc::new(|| Ok(None)),
            name: "Headless phone".into(),
        })
        .expect("start remote::drive");

        let recv_out =
            async |rx: &mut tokio::sync::mpsc::UnboundedReceiver<RemoteOut>| {
                tokio::time::timeout(Duration::from_secs(5), rx.recv())
                    .await
                    .expect("timed out waiting for RemoteOut")
                    .expect("RemoteChannels closed unexpectedly")
            };

        // Drain cold-start boot outputs: RestoreClassA, PhoneName, Welcome.
        let mut saw_welcome = false;
        while !saw_welcome {
            if recv_out(&mut channels.updates_rx).await
                == RemoteOut::StartPairing(PairStep::Welcome)
            {
                saw_welcome = true;
            }
        }

        // Pair using typed address + secret -> Compare -> Trust(fingerprint).
        channels.events_tx.pair(PairRequest::Typed {
            address: address.clone(),
            secret: pairing_code.secret.clone(),
        });
        let probed_fp = loop {
            if let RemoteOut::Pairing(PairingUpdate::Progress(
                Progress::Compare { fingerprint, .. },
            )) = recv_out(&mut channels.updates_rx).await
            {
                break fingerprint;
            }
        };
        assert_eq!(probed_fp, server.fingerprint());

        channels.events_tx.pair(PairRequest::Trust(probed_fp));

        // Answer the server's `NeedSnapshot` once the phone connects.
        loop {
            let ev = tokio::time::timeout(
                Duration::from_secs(5),
                server_events.recv(),
            )
            .await
            .expect("server event in time")
            .expect("server running");
            if let ServerEvent::NeedSnapshot { conn, .. } = ev {
                server.snapshot(conn, Vec::new());
                break;
            }
        }

        let mut saw_connected = false;
        while !saw_connected {
            if matches!(
                recv_out(&mut channels.updates_rx).await,
                RemoteOut::Pairing(PairingUpdate::Connected(_))
            ) {
                saw_connected = true;
            }
        }
        assert!(
            remote::load(phone_dir.path()).is_some(),
            "paired credentials persisted to remote.cbor"
        );

        // Broadcast a HostUpdate from the server -> arrives as RemoteOut::Host.
        let expected_update = HostUpdate::Catalog(Box::default());
        server.broadcast(Payload::encode_wire(&expected_update).unwrap());
        loop {
            if recv_out(&mut channels.updates_rx).await
                == RemoteOut::Host(expected_update.clone())
            {
                break;
            }
        }

        // Send a durable WorkspaceEvent -> server receives it and auto-acks,
        // pruning the outbox back to Unsent(0).
        let cancel_ev = WorkspaceEvent::Cancel {
            run: RunId("headless-run".into()),
        };
        channels.events_tx.send(cancel_ev.clone());
        loop {
            let ev = tokio::time::timeout(
                Duration::from_secs(5),
                server_events.recv(),
            )
            .await
            .expect("server Up event in time")
            .expect("server running");
            if let ServerEvent::Up { body, .. } = ev {
                let decoded: PhoneUp = body.decode().unwrap();
                assert_eq!(decoded, PhoneUp::Event(cancel_ev));
                break;
            }
        }
        // Wait until `Unsent(0)` arrives after the server's `Down::Ack`.
        loop {
            if recv_out(&mut channels.updates_rx).await
                == RemoteOut::Pairing(PairingUpdate::Unsent(0))
            {
                break;
            }
        }

        // Dropping `RemoteChannels` inside an async Tokio runtime context must
        // cleanly shut down without panicking and close the client socket so
        // the server observes `ServerEvent::Left`.
        drop(channels);
        loop {
            let ev = tokio::time::timeout(
                Duration::from_secs(5),
                server_events.recv(),
            )
            .await
            .expect("server Left event in time")
            .expect("server running");
            if matches!(ev, ServerEvent::Left { .. }) {
                break;
            }
        }
    });
}
