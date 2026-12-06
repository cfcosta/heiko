//! A computer and a phone in one process, over the loopback: the phone
//! pairs by the computer's code, shows what the computer shows, and its
//! requests reach the computer's host (decision 0013).
#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};

use gpui::{Entity, TestAppContext, VisualTestContext};
use heiko_demo as demo;
use heiko_phones::{Act, Phones};
use heiko_ui::mirror;
use heiko_ui_remote::{
    Workspace,
    WorkspaceEvent,
    catalog::Catalog,
    pairing::PairStep,
    remote::{self, Platform},
    route::Route,
    update::HostUpdate,
};

fn window(
    cx: &mut TestAppContext,
    runs: Vec<heiko_ui_remote::view::RunView>,
) -> (Entity<Workspace>, VisualTestContext) {
    cx.update(heiko_ui_remote::init);
    let window = cx.add_window(|window, cx| {
        Workspace::new("heiko", runs, Catalog::default(), window, cx)
    });
    let workspace = window.root(cx).unwrap();
    (workspace, VisualTestContext::from_window(window.into(), cx))
}

/// Runs GPUI until `done` holds, while the network works on its own
/// threads.
fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..200 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

#[gpui::test]
fn a_phone_pairs_and_steers_the_computer(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let computer_dir = tempfile::tempdir().unwrap();
    let phone_dir = tempfile::tempdir().unwrap();
    // Phones allowed, on the loopback, on any free port.
    std::fs::write(
        computer_dir.path().join("settings.json"),
        r#"{"allow": true, "listen": "127.0.0.1", "port": 0}"#,
    )
    .unwrap();

    let (desktop, mut desktop_cx) = window(cx, demo::history());
    let asked = Rc::new(RefCell::new(Vec::new()));
    let seen = asked.clone();
    let app = desktop_cx.update(|_, cx| {
        cx.subscribe(&desktop, move |_, event: &WorkspaceEvent, _| {
            seen.borrow_mut().push(event.clone())
        })
        .detach();
        mirror::app(&desktop, cx)
    });
    let phones = runtime.block_on(Phones::open(
        computer_dir.path().to_owned(),
        app,
        Arc::new(|| {}),
    ));
    phones.resume();
    // The server starts on the host's runtime, a moment after.
    until(&mut desktop_cx, "the server to listen", |_| {
        phones.listening().is_some() || phones.error().is_some()
    });
    assert!(phones.listening().is_some(), "{:?}", phones.error());
    runtime.block_on(phones.act(Act::ShowCode));
    let code = phones.code().unwrap().to_string();

    // The phone's camera reads the code on the computer's screen.
    let (phone, mut phone_cx) = window(cx, Vec::new());
    let platform = Platform {
        dir: phone_dir.path().to_owned(),
        scan: Arc::new(move || Ok(Some(code.clone()))),
        name: "Test phone".into(),
    };
    phone_cx.update(|_, cx| remote::connect(platform, &phone, cx));
    phone.update(&mut phone_cx, |ws, cx| {
        assert_eq!(ws.route(), &Route::Pair(PairStep::Welcome));
        ws.scan_pairing_code(cx);
    });
    until(&mut phone_cx, "the phone to pair", |cx| {
        phone.update(cx, |ws, _| ws.route() == &Route::Pair(PairStep::Paired))
    });
    // It now shows what the computer shows.
    let runs = desktop.update(&mut desktop_cx, |ws, _| ws.runs().to_vec());
    until(&mut phone_cx, "the snapshot", |cx| {
        phone.update(cx, |ws, _| ws.runs() == runs.as_slice())
    });
    until(&mut desktop_cx, "the computer to list the phone", |_| {
        phones.paired().len() == 1
    });
    assert!(phones.code().is_none(), "a used code goes away");
    phone.update(&mut phone_cx, |ws, cx| ws.open_heiko(cx));

    // What the phone asks for reaches the computer's host.
    let run = runs[0].id.clone();
    phone.update(&mut phone_cx, |_, cx| {
        cx.emit(WorkspaceEvent::Cancel { run: run.clone() })
    });
    until(&mut desktop_cx, "the phone's request", |_| {
        asked
            .borrow()
            .contains(&WorkspaceEvent::Cancel { run: run.clone() })
    });

    // And what the computer's host applies reaches the phone.
    desktop.update(&mut desktop_cx, |ws, cx| {
        ws.apply(HostUpdate::alert("Could not cancel", "it had ended"), cx)
    });
    until(&mut phone_cx, "the host's update", |cx| {
        phone.update(cx, |ws, _| {
            ws.alert() == Some(("Could not cancel", "it had ended"))
        })
    });

    // A picture the phone asks for reaches the computer, and the answer
    // the phone, unnumbered: what the phone had of the feed is as before.
    let picture = heiko_ui_remote::view::Picture {
        key: "cd".repeat(32),
        mime: "image/png".into(),
    };
    let asked_for = WorkspaceEvent::Picture {
        run: run.clone(),
        picture: picture.clone(),
    };
    phone.update(&mut phone_cx, |_, cx| cx.emit(asked_for.clone()));
    until(&mut desktop_cx, "the phone's picture request", |_| {
        asked.borrow().contains(&asked_for)
    });
    let png = {
        let mut bytes = Vec::new();
        image::RgbImage::new(2, 2)
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .unwrap();
        bytes
    };
    desktop.update(&mut desktop_cx, |ws, cx| {
        ws.apply(
            HostUpdate::Picture {
                picture: picture.clone(),
                data: Some(png),
                error: None,
            },
            cx,
        )
    });
    until(&mut phone_cx, "the picture", |cx| {
        phone.update(cx, |ws, _| ws.has_picture(&picture.key))
    });
    assert!(mirror::transient(&HostUpdate::Picture {
        picture,
        data: None,
        error: None,
    }));
    drop(runtime);
}

/// What a plugin that only the computer may reach keeps never goes to
/// a phone: heiko-chatgpt's sign-in, in the catalog and in the views the
/// computer builds for a phone.
#[test]
fn a_computer_only_plugin_s_data_and_views_stay_on_the_computer() {
    use heiko_ui_plugin::wire::{
        AtKey,
        Built,
        Contributed,
        Layout,
        View,
        ViewKey,
    };
    use heiko_ui_remote::update::HostUpdate;
    heiko::install();
    let chatgpt = heiko_ui_plugin::PluginValue::from_json(serde_json::json!({
        "sign_in": { "state": "waiting", "url": "https://auth.openai.com/x" },
    }));
    let mut catalog = heiko_ui_remote::catalog::Catalog::default();
    catalog
        .plugin_data
        .insert(heiko_chatgpt::NAME.into(), chatgpt);
    catalog.plugin_data.insert(
        heiko_luau_plugins::NAME.into(),
        heiko_ui_plugin::PluginValue::from_json(serde_json::json!({})),
    );
    let sent = mirror::to_phones(&HostUpdate::catalog(catalog)).unwrap();
    let HostUpdate::Catalog(sent_catalog) =
        heiko_crdt::canonical::decode::<HostUpdate>(&sent).unwrap()
    else {
        panic!("expected HostUpdate::Catalog");
    };
    let data = &sent_catalog.plugin_data;
    assert!(!data.contains_key(heiko_chatgpt::NAME), "{data:?}");
    assert!(data.contains_key(heiko_luau_plugins::NAME), "{data:?}");

    let layout = Layout::default();
    let page = ViewKey {
        view: View::Page {
            plugin: heiko_chatgpt::NAME.into(),
            page: "any".into(),
            params: Default::default(),
        },
        layout,
    };
    let point = ViewKey {
        view: View::Point {
            point: heiko_ui_plugin::points::MODELS.name.into(),
            at: AtKey::App,
        },
        layout,
    };
    let outs = |plugin: &str| Contributed {
        plugin: plugin.into(),
        out: heiko_ui_plugin::wire::WireOut::Text("x".into()),
    };
    let answers = HostUpdate::Views {
        answers: vec![
            (
                page,
                Built::Title {
                    title: "secret".into(),
                },
            ),
            (
                point,
                Built::Outs {
                    outs: vec![
                        outs(heiko_chatgpt::NAME),
                        outs(heiko_luau_plugins::NAME),
                    ],
                },
            ),
        ],
    };
    let Some(HostUpdate::Views { answers }) = answers.for_phones() else {
        unreachable!()
    };
    assert_eq!(answers[0].1, Built::Nothing);
    assert_eq!(
        answers[1].1,
        Built::Outs {
            outs: vec![outs(heiko_luau_plugins::NAME)]
        }
    );
}

/// Phones allowed, but the server could not listen (its port was taken):
/// picking another address listens there, and the error goes, without
/// turning phones off and on.
#[gpui::test]
fn listening_on_another_address_after_a_failed_start_listens(
    cx: &mut TestAppContext,
) {
    cx.executor().allow_parking();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("settings.json"),
        format!(r#"{{"allow": true, "listen": "127.0.0.1", "port": {port}}}"#),
    )
    .unwrap();
    let (desktop, mut desktop_cx) = window(cx, Vec::new());
    let app = desktop_cx.update(|_, cx| mirror::app(&desktop, cx));
    let phones = runtime.block_on(Phones::open(
        dir.path().to_owned(),
        app,
        Arc::new(|| {}),
    ));
    phones.resume();
    until(&mut desktop_cx, "the start to fail", |_| {
        phones.error().is_some()
    });
    assert!(phones.listening().is_none());
    runtime.block_on(phones.act(Act::ListenOn {
        ip: "127.0.0.2".into(),
    }));
    until(&mut desktop_cx, "the server to listen", |_| {
        phones.listening().is_some()
    });
    let (listening, _) = phones.listening().unwrap();
    assert_eq!(listening.host, "127.0.0.2");
    assert_eq!(phones.error(), None);
    drop(taken);
}

#[test]
fn demo_snapshot_and_crdt_roundtrip_as_native_binary_cbor() {
    let mut synced = heiko_ui_remote::workspace::Synced {
        runs: demo::history(),
        ..Default::default()
    };
    let replica = heiko_crdt::ReplicaId::from_bytes([9; 16]);
    let stamp = heiko_crdt::Hlc::new(42, 0, replica);
    synced.crdt.set_closed(
        &heiko_agent::tool::RunId("r1".into()),
        true,
        replica,
        stamp,
    );

    let update = HostUpdate::Snapshot(Box::new(synced.clone()));
    let bytes = mirror::to_phones(&update).unwrap();
    let decoded: HostUpdate = heiko_crdt::canonical::decode(&bytes).unwrap();
    let HostUpdate::Snapshot(got) = decoded else {
        panic!("expected Snapshot");
    };
    assert_eq!(got.runs, synced.runs);
    assert_eq!(got.crdt, synced.crdt);

    // Verify `ClassADelta` encodes `ClassAState` as a native CBOR map, NOT a
    // base64url JSON string (CBOR major type 5 = 0xa0..=0xbf after key).
    let delta_bytes =
        mirror::to_phones(&HostUpdate::ClassADelta(Box::new(synced.crdt)))
            .unwrap();
    let key = b"ClassADelta";
    let pos = delta_bytes
        .windows(key.len())
        .position(|w| w == key)
        .expect("ClassADelta variant key in CBOR");
    let value_header = delta_bytes[pos + key.len()];
    assert_eq!(
        value_header >> 5,
        5,
        "ClassAState must serialize as native CBOR map (major 5), not a \
         base64 string (major 3): header=0x{value_header:02x}"
    );

    // Verify `MerklePut` encodes leaf keys and canonical CBOR blobs as CBOR
    // byte strings (`bstr`), not integer arrays.
    let put = HostUpdate::MerklePut {
        domain: heiko_crdt::sync::Domain::Runs,
        entries: vec![(b"r1".to_vec(), vec![0xca, 0xfe])],
        deleted: vec![b"r2".to_vec()],
    };
    let put_bytes = mirror::to_phones(&put).unwrap();
    let put_decoded: HostUpdate =
        heiko_crdt::canonical::decode(&put_bytes).unwrap();
    assert_eq!(put_decoded, put);
}

#[gpui::test]
fn root_digests_for_phones_scopes_views_per_device(cx: &mut TestAppContext) {
    use heiko_ui_plugin::wire::{AtKey, Layout, View, ViewKey};

    let (desktop, mut desktop_cx) = window(cx, demo::history());
    let key_a = ViewKey {
        view: View::Point {
            point: heiko_ui_plugin::points::STATUS.name.into(),
            at: AtKey::App,
        },
        layout: Layout::of(true, 390.),
    };
    let key_b = ViewKey {
        view: View::Commands { project: None },
        layout: Layout::of(true, 412.),
    };

    desktop.update(&mut desktop_cx, |ws, _| {
        let _ = ws.ask_views("phone-a", vec![key_a.clone()]);
        let _ = ws.ask_views("phone-b", vec![key_b.clone()]);
    });

    desktop.read_with(&desktop_cx, |ws, _| {
        let roots =
            ws.root_digests_for_phones(&["phone-a".into(), "phone-b".into()]);
        assert_eq!(roots.len(), 2);
        let root_a = roots
            .iter()
            .find(|(d, _)| d == "phone-a")
            .map(|(_, r)| *r)
            .unwrap();
        let root_b = roots
            .iter()
            .find(|(d, _)| d == "phone-b")
            .map(|(_, r)| *r)
            .unwrap();
        let empty = heiko_crdt::DotContext::new();
        assert_eq!(root_a, ws.root_digest_for("phone-a", &empty));
        assert_eq!(root_b, ws.root_digest_for("phone-b", &empty));
        assert_ne!(
            root_a.views, root_b.views,
            "phones viewing different screens must receive scoped view roots"
        );
        assert_ne!(
            root_a.views,
            ws.root_digest(&empty).views,
            "scoped view root must not mix in another phone's views"
        );
    });
}

#[gpui::test]
fn sync_class_a_over_mirror_converges_host_and_phone(cx: &mut TestAppContext) {
    use heiko_ui_plugin::app::Feed;
    use heiko_ui_remote::{class_a::ClassAState, phones::PhoneUp};

    let (desktop, mut desktop_cx) = window(cx, Vec::new());
    let app = desktop_cx.update(|_, cx| mirror::app(&desktop, cx));

    let sent: Arc<std::sync::Mutex<Vec<Feed>>> = Arc::default();
    let sink_log = Arc::clone(&sent);
    app.mirror(Some(Arc::new(move |feed| {
        sink_log.lock().unwrap().push(feed);
    })));
    desktop_cx.run_until_parked();

    let r_host = heiko_crdt::ReplicaId::from_bytes([1; 16]);
    let r_phone = heiko_crdt::ReplicaId::from_bytes([2; 16]);
    let mut host_crdt = ClassAState::new();
    host_crdt.set_ui(
        "demo",
        "host_key",
        Some(serde_json::json!("from-host")),
        r_host,
        heiko_crdt::Hlc::new(100, 0, r_host),
    );
    desktop.update(&mut desktop_cx, |ws, cx| {
        ws.apply(HostUpdate::ClassADelta(Box::new(host_crdt)), cx);
    });
    desktop_cx.run_until_parked();
    sent.lock().unwrap().clear();

    let mut phone_crdt = ClassAState::new();
    phone_crdt.set_ui(
        "demo",
        "phone_key",
        Some(serde_json::json!("from-phone")),
        r_phone,
        heiko_crdt::Hlc::new(200, 0, r_phone),
    );
    let up_bytes =
        remote::to_computer(&PhoneUp::SyncClassA(Box::new(phone_crdt.clone())))
            .unwrap()
            .into_vec();
    app.up("phone-1", up_bytes);
    desktop_cx.run_until_parked();

    // Desktop now holds both edits.
    let desktop_hash = desktop.read_with(&desktop_cx, |ws, _| {
        assert_eq!(
            ws.crdt().ui.get(&("demo".into(), "host_key".into())),
            Some(&Some(serde_json::json!("from-host")))
        );
        assert_eq!(
            ws.crdt().ui.get(&("demo".into(), "phone_key".into())),
            Some(&Some(serde_json::json!("from-phone")))
        );
        ws.crdt().root_hash()
    });

    // Mirror replied unicast to "phone-1" with the joined ClassAState.
    let feeds = sent.lock().unwrap();
    let reply = feeds
        .iter()
        .find(|f| f.transient && f.target.as_deref() == Some("phone-1"))
        .expect("expected unicast ClassADelta reply to phone-1");
    let HostUpdate::ClassADelta(joined) =
        heiko_crdt::canonical::decode::<HostUpdate>(&reply.body).unwrap()
    else {
        panic!("expected ClassADelta reply");
    };
    use heiko_crdt::JoinSemilattice as _;
    phone_crdt.join(*joined);
    assert_eq!(phone_crdt.root_hash(), desktop_hash);
}

/// What a phone may ask of a plugin, aimed at `plugin`.
fn plugin_event(
    tc: &hegel::TestCase,
    plugin: &str,
) -> heiko_ui_remote::WorkspaceEvent {
    use hegel::generators as gs;
    use heiko_ui_remote::WorkspaceEvent;
    let plugin = plugin.to_owned();
    let value = serde_json::json!({
        "n": tc.draw(gs::integers::<u8>()),
    });
    match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => WorkspaceEvent::PluginAct {
            plugin,
            action: value,
            asker: tc.draw(gs::optional(gs::integers::<u64>())),
        },
        1 => WorkspaceEvent::PluginFetch {
            plugin,
            key: "key".into(),
            action: value,
        },
        2 => WorkspaceEvent::PluginSettings {
            plugin,
            project: tc.draw(gs::booleans()).then(|| "project".to_owned()),
            settings: tc.draw(gs::booleans()).then_some(value),
        },
        3 => WorkspaceEvent::PluginRecord {
            run: heiko_agent::tool::RunId("run".into()),
            plugin,
            body: value,
            class_a: None,
        },
        _ => WorkspaceEvent::Ui {
            event: heiko_ui_plugin::UiEvent {
                plugin,
                key: "key".into(),
                value: Some(value),
            },
            class_a: None,
        },
    }
}

fn sent_up(up: &heiko_ui_remote::phones::PhoneUp) -> Vec<u8> {
    heiko_crdt::canonical::encode(up).unwrap()
}

/// A phone reaches a plugin only the computer may reach in no way: no
/// action, fetch, settings, record or UI key gets through to it, while
/// the same request to a plugin phones may reach does.
#[hegel::test(test_cases = 100)]
fn a_phone_asks_nothing_of_a_computer_only_plugin(tc: hegel::TestCase) {
    use heiko_ui_remote::phones::PhoneUp;
    heiko::install();
    let blocked = plugin_event(&tc, heiko_chatgpt::NAME);
    assert_eq!(
        mirror::from_phone(sent_up(&PhoneUp::Event(blocked.clone()))),
        None,
        "{blocked:?}"
    );
    let allowed = plugin_event(&tc, heiko_luau_plugins::NAME);
    assert_eq!(
        mirror::from_phone(sent_up(&PhoneUp::Event(allowed.clone()))),
        Some(PhoneUp::Event(allowed))
    );
}

/// A phone's Class A state reaches the computer without the entries of
/// plugins only the computer may reach, however it is sent.
#[hegel::test(test_cases = 50)]
fn a_phone_s_class_a_state_carries_no_computer_only_entries(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;
    use heiko_crdt::{HlcClock, ReplicaId};
    use heiko_ui_remote::{
        WorkspaceEvent,
        class_a::ClassAState,
        phones::PhoneUp,
    };
    heiko::install();
    let replica = ReplicaId::random();
    let mut clock = HlcClock::new(replica);
    let mut state = ClassAState::new();
    let edits = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    for n in 0..edits {
        let plugin = if tc.draw(gs::booleans()) {
            heiko_chatgpt::NAME
        } else {
            heiko_luau_plugins::NAME
        };
        let stamp = clock.tick(1_000);
        state.set_ui(
            plugin,
            format!("k{n}"),
            Some(serde_json::json!(n)),
            replica,
            stamp,
        );
    }
    let mut expected = state.clone();
    expected.strip_for_phones(|plugin| plugin == heiko_chatgpt::NAME);
    let ups = [
        PhoneUp::SyncClassA(Box::new(state.clone())),
        PhoneUp::Event(WorkspaceEvent::SyncClassA(Box::new(state))),
    ];
    for up in ups {
        let got = match mirror::from_phone(sent_up(&up)) {
            Some(
                PhoneUp::SyncClassA(got)
                | PhoneUp::Event(WorkspaceEvent::SyncClassA(got)),
            ) => got,
            other => panic!("{other:?}"),
        };
        assert!(
            got.ui
                .iter()
                .all(|((plugin, _), _)| plugin != heiko_chatgpt::NAME),
            "{got:?}"
        );
        assert_eq!(*got, expected);
    }
}

/// The case found: a phone's `PluginFetch` ran heiko-chatgpt's host
/// half, though only its reply was kept from the phone.
#[test]
fn a_phone_s_fetch_never_reaches_a_computer_only_plugin() {
    use heiko_ui_remote::{WorkspaceEvent, phones::PhoneUp};
    heiko::install();
    let fetch = PhoneUp::Event(WorkspaceEvent::PluginFetch {
        plugin: heiko_chatgpt::NAME.into(),
        key: "accounts".into(),
        action: serde_json::json!({ "action": "sign_out" }),
    });
    assert_eq!(mirror::from_phone(sent_up(&fetch)), None);
}
