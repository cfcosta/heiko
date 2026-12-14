use std::time::{Duration, Instant};

use hegel::{TestCase, generators as gs};
use heiko_crdt::dot::ReplicaId;
use heiko_ui_client::{
    ApiVersion,
    PackageId,
    release::{FORMAT, Release},
};
use heiko_ui_rune::{RuneScreenRunner, client_consent::DiskStore};
use heiko_ui_state::{catalog::Catalog, remote, update::HostUpdate};

use super::*;
use crate::rune_phone::{PHONE_VIEWPORT, client_phone_vm_tests::archive};

const RETRY: &str = "client-release-download-retry";

thread_local! {
    // The actor is unpaired and only supplies the channel type. Reuse it
    // between schedules, which drive activation with parked transport tasks.
    static TRANSPORT: (remote::RemoteChannels, tempfile::TempDir) = {
        let directory = tempfile::tempdir().unwrap();
        let channels = remote::drive(remote::Platform {
            dir: directory.path().to_owned(),
            name: "Retry fixture".into(),
            scan: Arc::new(|| panic!("retry must not open the camera")),
        }).unwrap();
        (channels, directory)
    };
}

#[derive(Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    InFlight,
    Failed,
}

fn click(shell: &mut RuneShellState, key: &str) -> bool {
    let mut runner = RuneScreenRunner::new(shell.clone(), PHONE_VIEWPORT);
    if runner.click(key).is_err() {
        return false;
    }
    std::mem::swap(shell, runner.state_mut());
    true
}

fn visible(shell: &RuneShellState) -> bool {
    RuneScreenRunner::new(shell.clone(), PHONE_VIEWPORT)
        .elements()
        .iter()
        .any(|element| {
            !element.exiting && element.key.as_deref() == Some(RETRY)
        })
}

fn announce(shell: &mut RuneShellState, notice: &Notice) {
    let mut catalog = Catalog::default();
    catalog.set_client_release(&notice.host, Some(notice.clone()));
    shell.apply_host_update(&HostUpdate::catalog(catalog), 0);
}

fn follow(shell: &mut RuneShellState) {
    assert!(click(shell, "client-consent-follow"));
    let until = Instant::now() + Duration::from_secs(2);
    while !shell.poll_client_consent() {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    assert_eq!(
        shell.client_release_approval(),
        Some(Approval::AllowedFollow)
    );
}

fn state(dir: &Path, scope: &ClientScope, notice: &Notice) -> RuneShellState {
    let mut shell = RuneShellState::new_workspace(PHONE_VIEWPORT.0);
    shell.client_scope = Some(scope.clone());
    shell.update_workspace(|workspace| {
        workspace.bind_client_release_host(Some(scope.host));
        ((), Vec::new())
    });
    shell
        .configure_client_consent(Arc::new(DiskStore::at(dir)))
        .unwrap();
    let (bytes, digest) = archive(1, "return 'Initial root'");
    shell.start_phone_client_root(&bytes, &digest);
    announce(&mut shell, notice);
    shell
}

fn assert_state(owner: &Activation, shell: &RuneShellState, phase: &Phase) {
    assert_eq!(owner.downloading.is_some(), *phase == Phase::InFlight);
    assert_eq!(owner.failed_download.is_some(), *phase == Phase::Failed);
    assert_eq!(visible(shell), *phase == Phase::Failed);
    assert!(owner.active.is_none());
}

#[hegel::test(test_cases = 24)]
fn client_release_download_rejects_retired_attempts_and_retry_controls(
    tc: TestCase,
) {
    let actions =
        tc.draw(gs::vecs(gs::integers::<u8>().max_value(6)).max_size(10));
    let boundary = tc.draw(gs::integers::<u8>().max_value(5));
    let directory = tempfile::tempdir().unwrap();
    let scope = ClientScope {
        host: ReplicaId::random(),
        pairing: "paired-user".into(),
    };
    let dir = directory.path();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let events = TRANSPORT.with(|(channels, _)| channels.events_tx.clone());
    let (bytes, digest) = archive(1, "return 'Approved release'");
    let mut notice = Notice {
        format: FORMAT,
        host: scope.host.to_string(),
        generation: 1.try_into().unwrap(),
        package: PackageId::new("heiko-default-root"),
        publisher: "layout-owner".into(),
        release: Release::Published {
            digest,
            bytes: bytes.len() as u64,
            api: ApiVersion::V1,
            grants: Vec::new(),
            services: Default::default(),
        },
    };
    let mut shell = state(dir, &scope, &notice);
    follow(&mut shell);
    let make_owner = || {
        Activation::new(
            dir,
            runtime.handle().clone(),
            Arc::default(),
            events.clone(),
        )
    };
    let mut owner = make_owner();
    owner.set_connection(Some((1, scope.clone())));
    owner.choice = Some(Choice::Follow {
        host: scope.host.to_string(),
    });
    owner.observe(&mut shell);
    // Drive the activation owner directly, while the transport remains parked.
    // The real-wire tests exercise the matching pending byte ranges.
    let ticket = owner.epoch.advance();
    owner.start_download(&shell, notice.clone(), ticket.clone());
    let mut phase = Phase::InFlight;
    let mut retired: Option<Arc<()>> = None;
    for action in [2].into_iter().chain(actions) {
        match action {
            0 | 1 => {}
            2 | 5 | 6 if phase == Phase::InFlight => {
                let token = owner.downloading.as_ref().unwrap().token.clone();
                retired = Some(token.clone());
                let result = match action {
                    5 => Err(DownloadFailure::Other(
                        io::ErrorKind::PermissionDenied.into(),
                    )),
                    6 => Err(DownloadFailure::Other(
                        io::ErrorKind::InvalidData.into(),
                    )),
                    _ => Err(DownloadFailure::Exhausted),
                };
                owner
                    .tx
                    .send((
                        ticket.clone(),
                        Update::Downloaded(notice.clone(), token, result),
                    ))
                    .unwrap();
                phase = if action == 2 {
                    Phase::Failed
                } else {
                    Phase::Idle
                };
            }
            3 => {
                assert_eq!(click(&mut shell, RETRY), phase == Phase::Failed);
                if phase == Phase::Failed {
                    phase = Phase::InFlight;
                }
            }
            4 => {
                if let Some(token) = retired.as_ref() {
                    owner
                        .tx
                        .send((
                            ticket.clone(),
                            Update::Downloaded(
                                notice.clone(),
                                token.clone(),
                                Ok(()),
                            ),
                        ))
                        .unwrap();
                }
            }
            _ => {}
        }
        owner.poll(&mut shell);
        assert_state(&owner, &shell, &phase);
    }
    let retiring = owner
        .downloading
        .as_ref()
        .map(|download| download.token.clone())
        .or_else(|| {
            owner
                .failed_download
                .as_ref()
                .map(|failure| failure.token.clone())
        })
        .or(retired)
        .unwrap();
    if phase == Phase::Failed {
        assert!(click(&mut shell, RETRY));
    }
    let old = notice.clone();
    notice.generation = 2.try_into().unwrap();
    match boundary {
        0 => {
            notice.release = Release::Withdrawn;
            announce(&mut shell, &notice);
        }
        1 => {
            assert!(click(&mut shell, "client-consent-review"));
            assert!(click(&mut shell, "client-consent-revoke"));
        }
        2 => {
            shell.client_scope = Some(ClientScope {
                host: ReplicaId::random(),
                pairing: "other-user".into(),
            });
        }
        3 => announce(&mut shell, &notice),
        4 => assert!(click(&mut shell, "phone-release-revert")),
        5 => {
            drop(owner);
            shell = state(dir, &scope, &old);
            owner = make_owner();
            owner.set_connection(Some((2, scope.clone())));
        }
        _ => unreachable!(),
    }
    owner
        .tx
        .send((
            ticket,
            Update::Downloaded(old, retiring, Err(DownloadFailure::Exhausted)),
        ))
        .unwrap();
    owner.poll(&mut shell);
    assert_state(&owner, &shell, &Phase::Idle);
    assert!(!click(&mut shell, RETRY));
    drop(owner);
    assert!(
        runtime
            .block_on(Store::at(dir).reopen(&scope.host.to_string()))
            .unwrap()
            .is_none()
    );
}
