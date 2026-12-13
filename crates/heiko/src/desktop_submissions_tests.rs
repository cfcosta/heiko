use std::time::{Duration, Instant};

#[path = "../../heiko-demo/tests/fixtures/client-checklist/installed.rs"]
mod installed;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    operation::Frozen,
    read::Page,
};
use heiko_ui_plugin::{
    client_services::{
        ClientServices,
        Error,
        InstalledPresentation,
        Origin,
        Port,
        Read,
        Submission,
    },
    registry::HostFuture,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    shell::root::{Catalog as RootCatalog, Choice},
};
use installed::{
    INVOICE,
    INVOICE_BASE,
    InstalledChecklist,
    LAYOUT,
    PROJECT,
    PROVIDER,
};
use tokio::sync::Semaphore;

use super::*;

struct Audit {
    inner: Port,
    requests: std_mpsc::Sender<(Origin, Frozen)>,
    gate: Arc<Semaphore>,
    lose_answer: bool,
}

impl ClientServices for Audit {
    fn installed_presentations(&self) -> Vec<InstalledPresentation> {
        self.inner.installed_presentations()
    }

    fn read_installed(
        &self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'_, Result<Page, Error>> {
        self.inner.read_installed(origin, call)
    }

    fn submit_installed(
        &self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        let _ = self.requests.send((origin.clone(), operation.clone()));
        Box::pin(async move {
            match self.inner.submit_installed(origin, operation).await? {
                Submission::Accepted(completion) => {
                    let gate = Arc::clone(&self.gate);
                    let lose_answer = self.lose_answer;
                    Ok(Submission::Accepted(Box::pin(async move {
                        let permit = gate
                            .acquire()
                            .await
                            .map_err(|_| Error::Unavailable)?;
                        permit.forget();
                        let result = completion.await?;
                        if lose_answer {
                            Err(Error::Storage)
                        } else {
                            Ok(result)
                        }
                    })))
                }
                refused => Ok(refused),
            }
        })
    }

    fn status_installed(
        &self,
        origin: Origin,
        project: String,
        operation: heiko_ui_client::operation::OperationId,
    ) -> HostFuture<'_, Result<ClientStatus, Error>> {
        self.inner.status_installed(origin, project, operation)
    }

    fn read<'a>(
        &'a self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'a, Result<Page, Error>> {
        self.inner.read(origin, call)
    }

    fn submit<'a>(
        &'a self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>> {
        self.inner.submit(origin, operation)
    }

    fn status<'a>(
        &'a self,
        origin: Origin,
        project: String,
        operation: heiko_ui_client::operation::OperationId,
    ) -> HostFuture<'a, Result<ClientStatus, Error>> {
        self.inner.status(origin, project, operation)
    }
}

fn start(
    rooted: bool,
    fixture: &mut InstalledChecklist,
) -> (LiveBridge, RuneScreenRunner, std_mpsc::Receiver<()>) {
    let host = Arc::clone(&fixture.host);
    let channels = fixture.take_channels();
    let bridge = LiveBridge::start(host.clone(), channels, None);
    let (wakes, notifications) = std_mpsc::channel();
    bridge.attach_waker(Arc::new(move || {
        let _ = wakes.send(());
    }));
    let width = if rooted { 390.0 } else { 1440.0 };
    let mut state = RuneShellState::new_workspace(width);
    state
        .configure_desktop_layouts(
            fixture.directory.path(),
            host.replica_id().to_string(),
        )
        .unwrap();
    let mut runner = if rooted {
        let id = ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("test-root"),
            contribution: ContributionId::new("root"),
        };
        let mut roots = RootCatalog::default();
        roots
            .register_luau(
                id.clone(),
                1,
                [(
                    "client".to_owned(),
                    r#"
local ui = require('heiko').ui
return ui.root { id = 'root', render = function(_, _, body, children)
    return ui.stack { ui.text('Alternate layout'), children.page or body }
end }
"#
                    .to_owned(),
                )]
                .into(),
                "client".to_owned(),
            )
            .unwrap();
        RuneScreenRunner::with_root(
            state,
            (width, 900.0),
            &roots,
            &Choice::Installed(id),
        )
        .unwrap()
    } else {
        RuneScreenRunner::new(state, (width, 900.0))
    };
    let mut bridge = bridge;
    pump(&mut bridge, &mut runner, &notifications, |runner| {
        runner
            .state()
            .projects
            .iter()
            .any(|project| project.id == PROJECT)
    });
    runner.state_mut().select_workspace_project(&PROJECT.into());
    runner.invalidate();
    runner.settle();
    if rooted {
        runner.state_mut().navigate_workspace(Route::Plugin {
            plugin: LAYOUT.to_owned(),
            page: "tasks".to_owned(),
            params: [("project".to_owned(), PROJECT.to_owned())].into(),
        });
        runner.invalidate();
        runner.settle();
    } else {
        runner.click("nav-client-page-garden-layout/tasks").unwrap();
    }
    pump(&mut bridge, &mut runner, &notifications, |runner| {
        sees(runner, "Invoice") && sees(runner, "Mail")
    });
    (bridge, runner, notifications)
}

fn pump(
    bridge: &mut LiveBridge,
    runner: &mut RuneScreenRunner,
    wakes: &std_mpsc::Receiver<()>,
    ready: impl Fn(&RuneScreenRunner) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if bridge.poll(runner.state_mut()) {
            runner.invalidate();
            runner.settle();
        }
        if ready(runner) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "desktop owner did not receive the expected state"
        );
        let _ = wakes.recv_timeout(Duration::from_millis(20));
    }
}

fn sees(runner: &RuneScreenRunner, name: &str) -> bool {
    runner.elements().iter().any(|element| {
        !element.exiting && element.text.as_deref() == Some(name)
    })
}

fn press(runner: &mut RuneScreenRunner, label: &str) {
    let key = runner
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some(label)
        })
        .and_then(|element| element.key)
        .expect("visible checklist button");
    runner.click(&key).unwrap();
}

#[test]
fn desktop_client_submission_drains_the_real_click_once_in_both_layouts() {
    for rooted in [false, true] {
        let (requests, seen) = std_mpsc::channel();
        let gate = Arc::new(Semaphore::new(0));
        let mut fixture = InstalledChecklist::with_port(
            heiko_ui_client::contract::OfflinePolicy::OnlineOnly,
            |inner| {
                Arc::new(Audit {
                    inner,
                    requests,
                    gate: gate.clone(),
                    lose_answer: rooted,
                })
            },
        );
        let (mut bridge, mut runner, wakes) = start(rooted, &mut fixture);
        press(&mut runner, "Finish Invoice");
        press(&mut runner, "Finish Invoice");
        let [queued] = runner.state().pending_client_submissions() else {
            panic!("one queued operation from the native control")
        };
        let expected_key = queued.key();
        let exact_bytes = queued.operation.bytes().to_vec();
        pump(&mut bridge, &mut runner, &wakes, |runner| {
            sees(runner, "Saving change")
        });
        assert!(runner.state().pending_client_submissions().is_empty());
        let (origin, operation) = seen.try_recv().unwrap();
        assert_eq!(origin, expected_key.origin);
        assert_eq!(operation.bytes(), exact_bytes);
        assert_eq!(operation.request().id, expected_key.operation);
        assert_eq!(operation.request().target.id.as_str(), INVOICE);
        assert_eq!(operation.request().target.revision.as_str(), INVOICE_BASE);
        assert!(fixture.io.block_on(fixture.effects()).is_empty());
        gate.add_permits(1);
        pump(&mut bridge, &mut runner, &wakes, |runner| {
            sees(runner, "Change saved")
        });
        for _ in 0..32 {
            bridge.poll(runner.state_mut());
        }
        assert!(seen.try_recv().is_err());
        assert_eq!(
            fixture.io.block_on(fixture.effects()),
            [format!("test-record/{INVOICE}")]
        );
        let project = fixture
            .io
            .block_on(fixture.registry.stores().of(PROVIDER, PROJECT))
            .unwrap();
        let (invoice, mail) = fixture.io.block_on(async {
            let store = project.session().await;
            (
                store
                    .get(&format!("test-record/{INVOICE}"))
                    .await
                    .unwrap()
                    .unwrap(),
                store.get("test-record/mail").await.unwrap().unwrap(),
            )
        });
        assert_eq!(invoice["done"], true);
        assert_eq!(mail["done"], false);
    }
}

#[hegel::test(test_cases = 16)]
fn desktop_client_submission_matches_captured_handoff_across_owner_schedule(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let denied = tc.draw(gs::booleans());
    let lose_answer = tc.draw(gs::booleans());
    let actions =
        tc.draw(gs::vecs(gs::integers::<u8>().max_value(6)).max_size(20));
    let (requests, seen) = std_mpsc::channel();
    let gate = Arc::new(Semaphore::new(0));
    let mut fixture = InstalledChecklist::with_port(
        heiko_ui_client::contract::OfflinePolicy::OnlineOnly,
        |inner| {
            Arc::new(Audit {
                inner,
                requests,
                gate: gate.clone(),
                lose_answer,
            })
        },
    );
    let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
    if denied {
        fixture
            .io
            .block_on(fixture.registry.set_enabled(PROVIDER, false))
            .unwrap();
    }
    press(&mut runner, "Finish Invoice");
    let initial = runner.state().pending_client_submissions()[0].key();
    let exact = runner.state().pending_client_submissions()[0]
        .operation
        .clone();
    let mut handed = false;
    let mut closed = false;
    let mut moved = false;
    let mut log = Vec::new();
    for action in actions.into_iter().chain([1]) {
        match action {
            0 if !moved && !closed => press(&mut runner, "Finish Invoice"),
            1 => {
                bridge.poll(runner.state_mut());
                if !closed && !handed {
                    log.push(
                        seen.recv_timeout(Duration::from_secs(2))
                            .expect("the owner forwards the captured command"),
                    );
                    handed = true;
                }
            }
            2 => {
                runner.state_mut().navigate_workspace(Route::inbox());
                runner.invalidate();
                runner.settle();
                moved = true;
            }
            3 => {
                runner
                    .state_mut()
                    .select_workspace_project(&"elsewhere".into());
                runner.invalidate();
                runner.settle();
                moved = true;
            }
            4 => gate.add_permits(1),
            5 => {
                while wakes.try_recv().is_ok() {}
                bridge.shutdown();
                assert!(wakes.try_recv().is_ok(), "shutdown wakes the owner");
                closed = true;
            }
            _ => {}
        }
    }
    gate.add_permits(1);
    if handed {
        let (origin, operation) = &log[0];
        assert_eq!(origin, &initial.origin);
        assert_eq!(operation, &exact);
        let local = fixture.service.clone();
        if !denied {
            fixture.io.block_on(async {
                let until = tokio::time::Instant::now() + Duration::from_secs(2);
                loop {
                    let answer = local.status_installed(origin.clone(), initial.project.clone(), initial.operation).await.unwrap();
                    if matches!(answer, ClientStatus::Terminal {outcome: ClientOutcome::Applied{..}, ..}) { break; }
                    assert!(tokio::time::Instant::now() < until, "handed work remains recoverable after the window closes");
                    tokio::task::yield_now().await;
                }
            });
        }
    }
    let effects = if handed && !denied {
        vec![format!("test-record/{INVOICE}")]
    } else {
        vec![]
    };
    assert_eq!(fixture.io.block_on(fixture.effects()), effects);
    assert!(runner.state().pending_client_submissions().is_empty());
    assert!(seen.try_recv().is_err());
}
