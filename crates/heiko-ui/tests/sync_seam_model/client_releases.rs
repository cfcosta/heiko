//! Drives archive repair over the existing in-memory client and server wires.

use std::{io, path::Path};

use heiko_luau_plugins_host::{registry::Registry, runtime::Manifest};
use heiko_remote::{
    outbox::ClientScope,
    wire::{Capabilities, ClientServices},
};
use heiko_ui_client::{
    release::{
        Notice,
        chunks::{ChunkAnswer, ChunkReply, ChunkRequest},
    },
    remote::ClientRequest,
};
use heiko_ui_plugin::client_services::{Origin, Port};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    client_consent::{Approval, DiskStore},
};
use heiko_ui_state::{
    client_release_activation::{Epoch, Store, Ticket},
    client_release_cache::{Cache, DownloadChoice, PhoneDownload},
    client_release_selection::{Choice, Identity, Preference, Selection},
    remote::ReleaseChunkError,
};
use heiko_vcs::{
    Checkout,
    CheckoutRepo,
    Identity as VcsIdentity,
    JjRepository,
};

use super::*;

const VIEWPORT: (f32, f32) = (430.0, 880.0);
const ENTRY: &str = "local h = require('heiko'); local marker = require('marker'); return h.ui.root { id = 'window', render = function() return h.ui.text(marker) end }";

struct Publisher {
    registry: Registry,
    port: Port,
    host: String,
}

impl Publisher {
    fn new(root: &Path, host: String) -> Self {
        let registry = Registry::at(
            root.join("registry"),
            root.join("allowed.json"),
            || {},
        );
        let port = registry.client_service_port();
        Self {
            registry,
            port,
            host,
        }
    }

    fn publish(&self, directory: &Path, marker: &str) -> Notice {
        let paths = [
            (
                "repair-layout/heiko.toml".to_owned(),
                format!(
                    "{}\n[client]\napi = 1\n",
                    Manifest::text("repair-layout", "Release repair fixture")
                ),
            ),
            (
                "repair-layout/src/plugin.luau".into(),
                "return require('heiko').plugin {}".into(),
            ),
            ("repair-layout/src/client.luau".into(), ENTRY.into()),
            (
                "repair-layout/src/marker.luau".into(),
                format!("--[=[{}]=]\nreturn {marker:?}", "x".repeat(140_000)),
            ),
        ];
        let checkout =
            CheckoutRepo::init(directory, VcsIdentity::default(), &paths)
                .unwrap();
        let revision = checkout.trunk().unwrap();
        let repository =
            JjRepository::new(Checkout::from(checkout), VcsIdentity::default());
        heiko_testing::block_on_io(async {
            self.registry.reload(&repository, &revision).await;
            let builds = self.port.release_builds();
            let [build] = builds.as_slice() else {
                panic!("one approved archive")
            };
            self.port
                .publish_installed_release(self.host.clone(), build.clone())
                .await
                .unwrap()
        })
    }
}

fn announce(harness: &mut SyncSeamHarness, notice: &Notice, drop_live: bool) {
    let mut catalog = harness.host_synced.catalog.clone();
    catalog.set_client_release(&notice.host, Some(notice.clone()));
    let body =
        canonical::encode(&HostUpdate::catalog(catalog.clone())).unwrap();
    assert!(
        !body
            .windows(ENTRY.len())
            .any(|slice| slice == ENTRY.as_bytes())
    );
    assert!(!body.windows(32).any(|slice| slice == [b'x'; 32]));
    let now = harness.tick_hlc();
    let (feeds, _) = harness.mirror.apply_update(
        &mut harness.host_synced,
        &mut harness.host_flows,
        &mut harness.host_hlc,
        now,
        &HostUpdate::catalog(catalog),
    );
    for feed in feeds {
        harness.dispatch_mirror_feed(feed);
    }
    if drop_live {
        let active = harness.phone_conn_id.unwrap();
        let index = harness.down_wire.iter().position(|(conn, down)| *conn == active && matches!(down, Down::Message { body, .. } if body.clone().into_vec().windows(notice.host.len()).any(|window| window == notice.host.as_bytes()))).unwrap();
        harness.down_wire.remove(index);
        assert_ne!(harness.phone_ws.client_release(), Some(notice));
    }
    harness.quiesce_and_assert_convergence();
    assert_eq!(harness.phone_ws.client_release(), Some(notice));
}

fn additional_peer(
    harness: &mut SyncSeamHarness,
    name: &str,
    v1: bool,
) -> (ConnId, ClientScope) {
    let secret = harness.devices.open_secret();
    let conn = harness.alloc_conn();
    let hello = Hello::Pair {
        version: VERSION,
        capabilities: Capabilities {
            client_services: if v1 { vec![1] } else { Vec::new() },
        },
        replica: ReplicaId::random(),
        secret: secret.as_str().to_owned(),
        name: name.to_owned(),
    };
    let HelloDecision::Persist(mut pending) =
        harness
            .server
            .begin_hello(conn, hello, &mut harness.devices)
    else {
        panic!("fixture peer rejected")
    };
    pending.take_undo().unwrap();
    harness.persisted_devices_cbor = harness.devices.encode().unwrap();
    let actions = harness
        .server
        .finish_hello(*pending, true, &harness.devices);
    let scope = actions
        .iter()
        .find_map(|action| match action {
            ServerAction::Welcome {
                answer:
                    Answer::Welcome {
                        host_id, device, ..
                    },
                ..
            } => Some(ClientScope {
                host: *host_id,
                pairing: device.clone(),
            }),
            _ => None,
        })
        .unwrap();
    harness.dispatch_server_actions(actions);
    assert_eq!(
        harness.server.client_services(conn),
        v1.then_some(ClientServices::V1)
    );
    (conn, scope)
}

fn request(
    harness: &mut SyncSeamHarness,
    publisher: &Publisher,
    notice: &Notice,
    range: ChunkRequest,
    id: u64,
    corrupt: bool,
) -> Result<ChunkReply, ReleaseChunkError> {
    let scope = ClientScope::from(harness.phone_creds.as_ref().unwrap());
    let step = harness.phone_machine.handle(MachineEvent::ReleaseChunk {
        id,
        scope: scope.clone(),
        notice: notice.clone(),
        request: range.clone(),
    });
    assert!(step.outs.is_empty());
    let [
        DriverCommand::SendEphemeral {
            conn_id,
            up: Up::Client { id: None, body },
        },
    ] = step.commands.as_slice()
    else {
        panic!("expected exactly one authenticated range request");
    };
    let conn = ConnId::new(*conn_id);
    let actions =
        harness
            .server
            .client_up(conn, None, body.clone(), &harness.devices);
    let [
        ServerAction::Event(ServerEvent::Up {
            body,
            device,
            client: Some(target),
            dot: None,
            ..
        }),
    ] = actions.as_slice()
    else {
        panic!("V1 server refused the authenticated range");
    };
    assert_eq!(device.id, scope.pairing);
    let ClientRequest::ReleaseChunk {
        correlation,
        request,
    } = body.decode().unwrap()
    else {
        panic!("typed range request missing")
    };
    assert_eq!(request, range);
    let origin = Origin {
        host: scope.host.to_string(),
        package: notice.package.clone(),
        principal: device.id.clone(),
    };
    let mut answer = heiko_testing::block_on_io(
        publisher.port.release_chunk(origin, request.clone()),
    );
    let ChunkAnswer::Ready { chunk } = &mut answer else {
        panic!("published archive unavailable: {answer:?}");
    };
    if corrupt {
        chunk.bytes[0] ^= 1;
    }
    let payload =
        Payload::encode_wire(&ChunkReply { request, answer }).unwrap();
    let before = harness.server.feed_seq();
    let (recipient, down) = harness
        .server
        .client_reply(target, correlation, payload, &harness.devices)
        .unwrap();
    harness.dispatch_server_actions(vec![ServerAction::Send {
        conn: recipient,
        down,
    }]);
    let [(recipient, Down::ClientReply { correlation, body })] =
        harness.down_wire.make_contiguous()
    else {
        panic!("range reply must have one private recipient");
    };
    assert_eq!(*recipient, conn);
    assert_eq!(harness.server.feed_seq(), before);
    let (correlation, body) = (*correlation, body.clone());
    harness.down_wire.clear();
    let step = harness.phone_machine.handle(MachineEvent::ClientReply {
        conn_id: conn.0,
        correlation,
        body,
    });
    assert!(step.outs.is_empty());
    let mut commands = step.commands.into_iter();
    let Some(DriverCommand::AnswerReleaseChunk {
        id: answered,
        result,
    }) = commands.next()
    else {
        panic!("client dropped a correlated range reply")
    };
    assert_eq!(answered, id);
    assert!(commands.next().is_none());
    result
}

fn prepare(
    cache: &Cache,
    scope: &ClientScope,
    notice: &Notice,
    ticket: &Ticket,
) -> PhoneDownload {
    heiko_testing::block_on_io(cache.begin_phone_download(
        scope.clone(),
        notice.clone(),
        ticket.clone(),
    ))
    .unwrap()
}

fn ranges(download: &PhoneDownload) -> Vec<ChunkRequest> {
    heiko_testing::block_on_io(download.pending()).unwrap()
}

struct DeviceView {
    shell: RuneShellState,
    cache: Cache,
    store: Store,
    path: std::path::PathBuf,
    selection: Selection,
    scope: ClientScope,
}

impl DeviceView {
    fn new(path: &Path, scope: ClientScope, choice: Choice) -> Self {
        let mut shell = RuneShellState::new_workspace(VIEWPORT.0);
        shell.client_scope = Some(scope.clone());
        shell.update_workspace(|workspace| {
            workspace.bind_client_release_host(Some(scope.host));
            ((), Vec::new())
        });
        shell
            .configure_client_consent(Arc::new(DiskStore::at(path)))
            .unwrap();
        let mut preference = Preference::default();
        preference.choice = choice;
        Self {
            shell,
            cache: Cache::at(path),
            store: Store::at(path),
            path: path.to_owned(),
            selection: Selection::new(preference),
            scope,
        }
    }

    fn observe(&mut self, notice: &Notice, first: bool) {
        let mut catalog = Catalog::default();
        catalog.set_client_release(&notice.host, Some(notice.clone()));
        self.shell
            .apply_host_update(&HostUpdate::catalog(catalog), 0);
        self.selection
            .observe(&self.scope.host.to_string(), notice.clone())
            .unwrap();
        if first {
            let mut runner =
                RuneScreenRunner::new(self.shell.clone(), VIEWPORT);
            runner.click("client-consent-follow").unwrap();
            std::mem::swap(runner.state_mut(), &mut self.shell);
            let until = Instant::now() + Duration::from_secs(2);
            while !self.shell.poll_client_consent() {
                assert!(Instant::now() < until);
                std::thread::yield_now();
            }
        }
    }

    fn activate(
        &mut self,
        notice: &Notice,
        ticket: &Ticket,
    ) -> Result<(), String> {
        if self.shell.client_release_approval_for(notice)
            != Approval::AllowedFollow
            || !self.shell.with_workspace(|workspace| {
                workspace.client_release_history().permits(notice)
            })
        {
            return Err("release is outside current consent or host".into());
        }
        let host = self.scope.host.to_string();
        let candidate = heiko_testing::block_on_io(
            self.store.candidate(&host, notice.clone()),
        )
        .map_err(|error| error.to_string())?;
        let frame = self
            .shell
            .stage_release_root(candidate.archive(), candidate.notice())?;
        if !heiko_testing::block_on_io(
            self.store.commit(&candidate, ticket.clone()),
        )
        .map_err(|error| error.to_string())?
        {
            return Err("release was replaced while staging".into());
        }
        self.shell.publish_staged_release(frame);
        Ok(())
    }

    fn sees(&self, expected: &str) {
        let runner = RuneScreenRunner::new(self.shell.clone(), VIEWPORT);
        assert!(runner.elements().iter().any(|element| !element.exiting
            && element.text.as_deref() == Some(expected)));
        assert!(runner.state().pending_client_submissions().is_empty());
    }

    fn selected(&self) -> Notice {
        heiko_testing::block_on_io(
            Store::at(&self.path).reopen(&self.scope.host.to_string()),
        )
        .unwrap()
        .unwrap()
        .notice()
        .clone()
    }

    fn restore(&mut self) {
        let host = self.scope.host.to_string();
        let previous = heiko_testing::block_on_io(self.store.reopen(&host))
            .unwrap()
            .unwrap();
        self.observe(previous.notice(), false);
        assert_eq!(
            self.shell.client_release_approval_for(previous.notice()),
            Approval::AllowedFollow
        );
        let frame = self
            .shell
            .stage_release_root(previous.archive(), previous.notice())
            .unwrap();
        self.shell.publish_staged_release(frame);
    }
}

#[test]
fn client_release_repair_resumes_the_verified_archive_after_merkle_repair() {
    use heiko_ui_state::client_release_selection::{
        Component,
        Consent,
        Effect,
        Inspection,
        Install,
    };

    let directory = tempfile::tempdir().unwrap();
    let paths = directory.path();
    let mut harness = SyncSeamHarness::with_client_protocol(true);
    let scope = ClientScope::from(harness.phone_creds.as_ref().unwrap());
    let (pinned_conn, pinned_scope) =
        additional_peer(&mut harness, "Pinned phone", true);
    let (legacy_conn, legacy_scope) =
        additional_peer(&mut harness, "Older phone", false);
    assert!(
        harness
            .server
            .client_reply_target(
                legacy_conn,
                &legacy_scope.pairing,
                &harness.devices
            )
            .is_err()
    );
    assert!(
        harness
            .server
            .client_reply_target(
                pinned_conn,
                &pinned_scope.pairing,
                &harness.devices
            )
            .is_ok()
    );
    harness.quiesce_and_assert_convergence();

    let publisher = Publisher::new(paths, scope.host.to_string());
    let first = publisher.publish(&paths.join("one"), "First verified layout");
    assert_eq!(first.generation.get(), 1);
    let first_identity = Identity::from_notice(&first).unwrap();
    let mut follower = DeviceView::new(
        &paths.join("follower"),
        scope.clone(),
        Choice::Follow {
            host: scope.host.to_string(),
        },
    );
    let mut pinned = DeviceView::new(
        &paths.join("pinned"),
        pinned_scope,
        Choice::Pinned {
            release: first_identity.clone(),
        },
    );
    announce(&mut harness, &first, false);
    follower.observe(harness.phone_ws.client_release().unwrap(), true);
    pinned.observe(&first, true);

    let epoch = Epoch::default();
    let mut ticket = epoch.advance();
    let pin_ticket = Epoch::default().advance();
    let download = prepare(&follower.cache, &follower.scope, &first, &ticket);
    let pin_seed = prepare(&pinned.cache, &pinned.scope, &first, &pin_ticket);
    let mut next_request = 1;
    let mut receive = |harness: &mut SyncSeamHarness,
                       notice: &Notice,
                       range: ChunkRequest,
                       corrupt| {
        let id = next_request;
        next_request += 1;
        request(harness, &publisher, notice, range, id, corrupt).unwrap()
    };
    let initial = ranges(&download);
    assert_eq!(initial.len(), 3);
    for range in initial {
        let reply = receive(&mut harness, &first, range, false);
        // Establish the older peer's already verified starting state.
        heiko_testing::block_on_io(pin_seed.accept(reply.clone())).unwrap();
        heiko_testing::block_on_io(download.accept(reply)).unwrap();
    }
    follower.activate(&first, &ticket).unwrap();
    pinned.activate(&first, &pin_ticket).unwrap();
    follower.sees("First verified layout");
    pinned.sees("First verified layout");

    let second =
        publisher.publish(&paths.join("two"), "Second verified layout");
    let second_identity = Identity::from_notice(&second).unwrap();
    assert_eq!(second.generation.get(), 2);
    assert_ne!(second_identity.digest, first_identity.digest);
    announce(&mut harness, &second, true);
    follower.observe(harness.phone_ws.client_release().unwrap(), false);
    pinned.observe(&second, false);
    let inspection = |_: &Identity| Inspection {
        consent: Consent::Approved,
        installed: Install::Ready,
        enabled: true,
        supported_api: true,
        required_service_available: true,
        optional_services_missing: Vec::new(),
        component: Component::Unspecified,
    };
    assert!(matches!(pinned.selection.decide(
        Some(&pinned.scope.host.to_string()), true, Some(&first_identity), inspection,
    ), Effect::Stay { release: Some(release), .. } if release == first_identity));

    let transfer = prepare(&follower.cache, &follower.scope, &second, &ticket);
    let initial = ranges(&transfer);
    assert_eq!(
        initial.iter().map(|range| range.offset).collect::<Vec<_>>(),
        [0, 65536, 131072]
    );
    assert!(follower.activate(&second, &ticket).is_err());
    let prefix = receive(&mut harness, &second, initial[0].clone(), false);
    heiko_testing::block_on_io(transfer.accept(prefix)).unwrap();
    let original_session = harness.phone_conn_id;
    harness.phone_restart();
    harness.quiesce_and_assert_convergence();
    assert_ne!(harness.phone_conn_id, original_session);
    assert_eq!(harness.phone_ws.client_release(), Some(&second));
    ticket = epoch.advance();
    let mut follower = DeviceView::new(
        &follower.path,
        ClientScope::from(harness.phone_creds.as_ref().unwrap()),
        Choice::Follow {
            host: second.host.clone(),
        },
    );
    follower.restore();
    follower.observe(&second, false);
    let transfer = prepare(&follower.cache, &follower.scope, &second, &ticket);
    assert_eq!(ranges(&transfer), initial[1..]);
    assert_eq!(follower.selected(), first);
    follower.sees("First verified layout");

    let bad = receive(&mut harness, &second, initial[1].clone(), true);
    heiko_testing::block_on_io(transfer.accept(bad)).unwrap();
    let last = receive(&mut harness, &second, initial[2].clone(), false);
    assert_eq!(
        heiko_testing::block_on_io(transfer.accept(last))
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    assert!(follower.activate(&second, &ticket).is_err());
    follower.sees("First verified layout");
    let retry = ranges(&transfer);
    assert_eq!(retry, initial);
    for range in retry {
        let reply = receive(&mut harness, &second, range, false);
        heiko_testing::block_on_io(transfer.accept(reply)).unwrap();
    }
    follower.activate(&second, &ticket).unwrap();
    assert_eq!(follower.selected(), second);
    assert_eq!(
        follower.shell.root_archive_digest(),
        Some(second_identity.digest.as_str())
    );
    follower.sees("Second verified layout");
    assert_eq!(pinned.selected(), first);
    pinned.sees("First verified layout");

    // A rollback republishes the previous bytes as a new current generation.
    let rollback =
        publisher.publish(&paths.join("three"), "First verified layout");
    assert_eq!(rollback.generation.get(), 3);
    assert_eq!(
        Identity::from_notice(&rollback).unwrap().digest,
        first_identity.digest
    );
    announce(&mut harness, &rollback, false);
    follower.observe(harness.phone_ws.client_release().unwrap(), false);
    let reused = prepare(&follower.cache, &follower.scope, &rollback, &ticket);
    assert!(ranges(&reused).is_empty());
    follower.activate(&rollback, &ticket).unwrap();
    assert_eq!(follower.selected(), rollback);
    assert_eq!(pinned.selected(), first);

    let fourth = publisher.publish(
        &paths.join("four"),
        "Release interrupted by a computer switch",
    );
    announce(&mut harness, &fourth, false);
    let transfer = prepare(&follower.cache, &follower.scope, &fourth, &ticket);
    let mut waiting = ranges(&transfer).into_iter();
    let prefix = receive(&mut harness, &fourth, waiting.next().unwrap(), false);
    heiko_testing::block_on_io(transfer.accept(prefix)).unwrap();
    let delayed =
        receive(&mut harness, &fourth, waiting.next().unwrap(), false);
    let replacement = ClientScope {
        host: ReplicaId::from_bytes([90; 16]),
        pairing: "new-computer".into(),
    };
    ticket = epoch.advance();
    heiko_testing::block_on_io(follower.cache.reconcile_phone_download(
        DownloadChoice::Stop(follower.scope.clone()),
        ticket.clone(),
    ))
    .unwrap();
    follower.scope = replacement.clone();
    follower.shell.client_scope = Some(replacement.clone());
    follower.shell.update_workspace(|workspace| {
        workspace.bind_client_release_host(Some(replacement.host));
        ((), Vec::new())
    });
    follower.shell.recover_client_release(false);
    assert_eq!(
        heiko_testing::block_on_io(transfer.accept(delayed))
            .unwrap_err()
            .kind(),
        io::ErrorKind::Interrupted
    );
    assert!(follower.activate(&fourth, &ticket).is_err());
    assert!(follower.shell.root_archive_digest().is_none());
    assert!(
        heiko_testing::block_on_io(
            follower.store.reopen(&replacement.host.to_string())
        )
        .is_err()
    );
    assert!(harness.persisted_applied_dots.is_empty());
    assert!(harness.phone_machine.outbox().is_empty());
}
