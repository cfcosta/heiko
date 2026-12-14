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
return ui.root { id = 'root', render = function(_, _, _, children)
    return ui.stack { ui.text('Alternate layout'), children.page or ui.text('Inbox') }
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
        super::install_default_root(&mut state);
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
        press(&mut runner, "Alternate checklist");
    }
    pump(&mut bridge, &mut runner, &notifications, |runner| {
        sees(runner, "Invoice") && sees(runner, "Mail")
    });
    (bridge, runner, notifications)
}

#[track_caller]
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
            "desktop owner did not receive the expected state. Route: {}. Selection: {:?}. Visible labels: {:?}",
            runner.state().route_debug(),
            runner
                .state()
                .active_installed_client_read()
                .map(|(_, _, call)| call.project),
            runner
                .elements()
                .into_iter()
                .filter(|e| !e.exiting)
                .filter_map(|e| e.text)
                .take(36)
                .collect::<Vec<_>>()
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

#[test]
fn client_page_component_saves_through_the_installed_desktop_owner() {
    for reopen in [false, true] {
        let (requests, seen) = std_mpsc::channel();
        let gate = Arc::new(Semaphore::new(0));
        let mut fixture = InstalledChecklist::with_sources(
            heiko_ui_client::contract::OfflinePolicy::OnlineOnly,
            |inner| {
                Arc::new(Audit {
                    inner,
                    requests,
                    gate: gate.clone(),
                    lose_answer: false,
                })
            },
            true,
        );
        let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
        let open_editors = |runner: &mut RuneScreenRunner| {
            let buttons: Vec<_> = runner
                .elements()
                .into_iter()
                .filter_map(|element| {
                    (!element.exiting
                        && element.role == "button"
                        && element.label.as_deref() == Some("Edit"))
                    .then_some(element.key)
                    .flatten()
                })
                .collect();
            assert_eq!(buttons.len(), 2);
            for key in buttons {
                runner.click(&key).unwrap();
            }
            assert!(sees(runner, "Review Invoice"));
            assert!(sees(runner, "Review Mail"));
        };
        open_editors(&mut runner);
        press(&mut runner, "Review Invoice");
        assert!(sees(&runner, "Finish Invoice"));
        assert!(sees(&runner, "Review Mail"));
        assert!(runner.state().pending_client_submissions().is_empty());
        assert!(seen.try_recv().is_err());
        assert!(fixture.io.block_on(fixture.effects()).is_empty());

        press(&mut runner, "Finish Invoice");
        assert!(sees(&runner, "waiting"));
        let [queued] = runner.state().pending_client_submissions() else {
            panic!("one native editor submission")
        };
        let expected_key = queued.key();
        let frozen = queued.operation.clone();
        assert_eq!(frozen.request().target.id.as_str(), INVOICE);
        assert_eq!(frozen.request().target.revision.as_str(), INVOICE_BASE);
        assert_eq!(frozen.request().arguments["note"], "File before Friday");
        pump(&mut bridge, &mut runner, &wakes, |runner| {
            sees(runner, "Saving change")
        });
        let (origin, accepted) = seen
            .try_recv()
            .expect("native desktop bridge dispatches the submitted editor");
        assert_eq!(origin, expected_key.origin);
        assert_eq!(accepted, frozen);
        assert!(fixture.io.block_on(fixture.effects()).is_empty());

        if reopen {
            runner.state_mut().navigate_workspace(Route::inbox());
            runner.invalidate();
            runner.settle();
            press(&mut runner, "Alternate checklist");
            pump(&mut bridge, &mut runner, &wakes, |runner| {
                sees(runner, "Invoice")
            });
            open_editors(&mut runner);
            assert!(!sees(&runner, "waiting"));
        }
        gate.add_permits(1);
        pump(&mut bridge, &mut runner, &wakes, |runner| {
            sees(runner, "Change saved")
        });
        assert_eq!(sees(&runner, "applied"), !reopen);
        assert_eq!(sees(&runner, "Review Invoice"), reopen);
        assert!(sees(&runner, "Review Mail"));
        assert!(seen.try_recv().is_err());
        assert_eq!(
            fixture.io.block_on(fixture.effects()),
            [format!("test-record/{INVOICE}")]
        );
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

struct ReadProbe {
    inner: Port,
    started: std_mpsc::Sender<(String, heiko_ui_client::Revision)>,
    delay: Arc<Mutex<Option<tokio::sync::oneshot::Receiver<()>>>>,
}

impl ClientServices for ReadProbe {
    fn installed_presentations(&self) -> Vec<InstalledPresentation> {
        self.inner.installed_presentations()
    }

    fn watch_installed_read(
        &self,
        origin: &Origin,
        call: &Read,
    ) -> Option<watch::Receiver<()>> {
        self.inner.watch_installed_read(origin, call)
    }

    fn read_installed(
        &self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'_, Result<Page, Error>> {
        let delay = self.delay.lock().unwrap().take();
        Box::pin(async move {
            let project = call.project.clone();
            let page = self.inner.read_installed(origin, call).await?;
            let _ = self.started.send((project, page.snapshot().clone()));
            if let Some(delay) = delay {
                delay.await.map_err(|_| Error::Unavailable)?;
            }
            Ok(page)
        })
    }

    fn submit_installed(
        &self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        self.inner.submit_installed(origin, operation)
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

fn store_record(
    fixture: &InstalledChecklist,
    project: &str,
    key: &str,
    row: serde_json::Value,
) {
    fixture.io.block_on(async {
        let records = fixture
            .registry
            .stores()
            .of(PROVIDER, project)
            .await
            .unwrap();
        let mut writer = records.session().await;
        writer.put(key, row);
        writer.commit().await.unwrap();
    });
}

fn row(id: &str, title: &str, done: bool, revision: &str) -> serde_json::Value {
    serde_json::json!({ "id": id, "revision": revision, "title": title, "done": done })
}

fn delivers_reads() -> (
    InstalledChecklist,
    std_mpsc::Receiver<(String, heiko_ui_client::Revision)>,
    Arc<Mutex<Option<tokio::sync::oneshot::Receiver<()>>>>,
) {
    let (started, log) = std_mpsc::channel();
    let delay = Arc::new(Mutex::new(None));
    let fixture = InstalledChecklist::with_port(
        heiko_ui_client::contract::OfflinePolicy::OnlineOnly,
        |inner| {
            Arc::new(ReadProbe {
                inner,
                started,
                delay: Arc::clone(&delay),
            })
        },
    );
    (fixture, log, delay)
}

#[test]
fn desktop_client_read_refreshes_only_the_matching_committed_scope() {
    let (mut fixture, read, _) = delivers_reads();
    let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
    assert_eq!(read.try_recv().unwrap().0, PROJECT);
    let (mount, origin, call) =
        runner.state().active_installed_client_read().unwrap();
    store_record(
        &fixture,
        PROJECT,
        "another-service/spare",
        row("spare", "Other service", false, "one"),
    );
    store_record(
        &fixture,
        "elsewhere",
        "test-record/spare",
        row("spare", "Other project", false, "one"),
    );
    for _ in 0..32 {
        bridge.poll(runner.state_mut());
    }
    assert!(read.try_recv().is_err());
    assert!(fixture.io.block_on(fixture.effects()).is_empty());

    press(&mut runner, "Finish Invoice");
    pump(&mut bridge, &mut runner, &wakes, |runner| {
        sees(runner, "Done Invoice")
    });
    assert_eq!(read.try_recv().unwrap().0, PROJECT);
    assert_eq!(
        runner.state().active_installed_client_read(),
        Some((mount, origin.clone(), call.clone()))
    );
    assert!(runner.elements().iter().any(|element| !element.exiting
        && element.label.as_deref() == Some("Finish Mail")));
    assert_eq!(
        fixture.io.block_on(fixture.effects()),
        [format!("test-record/{INVOICE}")]
    );
    for _ in 0..32 {
        bridge.poll(runner.state_mut());
    }
    assert!(read.try_recv().is_err());

    store_record(
        &fixture,
        PROJECT,
        &format!("test-record/{INVOICE}"),
        row(
            INVOICE,
            "Invoice from another writer",
            false,
            "writer-revision",
        ),
    );
    pump(&mut bridge, &mut runner, &wakes, |runner| {
        sees(runner, "Invoice from another writer")
    });
    assert_eq!(read.try_recv().unwrap().0, PROJECT);
    assert_eq!(
        runner.state().active_installed_client_read(),
        Some((mount, origin, call))
    );
    assert!(!sees(&runner, "Done Invoice"));
}

fn arm_delay(
    delay: &Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
) -> tokio::sync::oneshot::Sender<()> {
    let (release, held) = tokio::sync::oneshot::channel();
    *delay.lock().unwrap() = Some(held);
    release
}

fn release_and_settle(
    release: tokio::sync::oneshot::Sender<()>,
    wakes: &std_mpsc::Receiver<()>,
    bridge: &mut LiveBridge,
    runner: &mut RuneScreenRunner,
) {
    while wakes.try_recv().is_ok() {}
    release.send(()).unwrap();
    wakes.recv_timeout(Duration::from_secs(2)).unwrap();
    bridge.poll(runner.state_mut());
    runner.invalidate();
    runner.settle();
}

#[test]
fn desktop_client_read_fences_an_older_result_and_a_revoked_mount() {
    let (mut fixture, reads, delay) = delivers_reads();
    let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
    let _ = reads.try_recv().unwrap();
    let mount = runner.state().active_installed_client_read().unwrap().0;
    let release = arm_delay(&delay);
    store_record(
        &fixture,
        PROJECT,
        "test-record/spare",
        row("spare", "Spare", false, "one"),
    );
    bridge.poll(runner.state_mut());
    let stale = reads.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(stale.0, PROJECT);
    press(&mut runner, "Finish Invoice");
    pump(&mut bridge, &mut runner, &wakes, |runner| {
        sees(runner, "Done Invoice")
    });
    let current = reads.try_recv().unwrap();
    assert_eq!(current.0, PROJECT);
    assert_ne!(current.1, stale.1);
    release_and_settle(release, &wakes, &mut bridge, &mut runner);
    assert!(sees(&runner, "Done Invoice"));
    assert_eq!(
        runner.state().active_installed_client_read().unwrap().0,
        mount
    );
    assert!(reads.try_recv().is_err());

    let release = arm_delay(&delay);
    store_record(
        &fixture,
        PROJECT,
        "test-record/spare",
        row("spare", "After save", false, "two"),
    );
    bridge.poll(runner.state_mut());
    let _ = reads.recv_timeout(Duration::from_secs(2)).unwrap();
    fixture
        .io
        .block_on(fixture.registry.set_enabled(PROVIDER, false))
        .unwrap();
    fixture.host.catalog_changed();
    pump(&mut bridge, &mut runner, &wakes, |runner| {
        runner.state().active_installed_client_read().is_none()
    });
    assert!(!sees(&runner, "Done Invoice"));
    release_and_settle(release, &wakes, &mut bridge, &mut runner);
    assert!(!sees(&runner, "Done Invoice"));
    assert!(reads.try_recv().is_err());
}

#[test]
fn desktop_client_read_discards_held_rows_on_project_switch_or_detach() {
    for detach in [false, true] {
        let (mut fixture, reads, delay) = delivers_reads();
        let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
        assert_eq!(reads.try_recv().unwrap().0, PROJECT);
        let release = arm_delay(&delay);
        store_record(
            &fixture,
            PROJECT,
            "test-record/spare",
            row("spare", "Held original row", false, "held-read"),
        );
        bridge.poll(runner.state_mut());
        assert_eq!(
            reads.recv_timeout(Duration::from_secs(2)).unwrap().0,
            PROJECT
        );
        if detach {
            bridge.shutdown();
        } else {
            runner
                .state_mut()
                .select_workspace_project(&"elsewhere".into());
        }
        bridge.poll(runner.state_mut());
        release_and_settle(release, &wakes, &mut bridge, &mut runner);
        assert!(!sees(&runner, "Held original row"));
        assert!(reads.try_recv().is_err());
    }
}

#[hegel::test(test_cases = 16)]
fn desktop_client_read_matches_selected_generation_and_coalesced_writes(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let schedule =
        tc.draw(gs::vecs(gs::integers::<u8>().max_value(6)).max_size(20));
    let (mut fixture, reads, _) = delivers_reads();
    let (mut bridge, mut runner, wakes) = start(false, &mut fixture);
    assert_eq!(reads.try_recv().unwrap().0, PROJECT);
    let mut selected = true;
    let mut attached = true;
    let mut generation = bridge.installed_read_generation;
    let mut marker: Option<String> = None;
    for (position, event) in schedule.into_iter().enumerate() {
        let mut issue = false;
        match event {
            0 => {}
            1 | 5 => {
                let title = format!("Written row {position}");
                if event == 5 {
                    store_record(
                        &fixture,
                        PROJECT,
                        "test-record/model",
                        row("model", "Intermediate", false, "preview"),
                    );
                }
                store_record(
                    &fixture,
                    PROJECT,
                    "test-record/model",
                    row("model", &title, false, &format!("read-{position}")),
                );
                marker = Some(title);
                issue = selected && attached;
                if issue {
                    generation = generation.wrapping_add(1);
                }
            }
            2 => store_record(
                &fixture,
                "elsewhere",
                "test-record/model",
                row("model", "Private elsewhere", false, "elsewhere"),
            ),
            3 if selected && attached => {
                runner.state_mut().navigate_workspace(Route::inbox());
                runner.invalidate();
                runner.settle();
                selected = false;
                generation = generation.wrapping_add(1);
            }
            4 if !selected && attached => {
                press(&mut runner, "Alternate checklist");
                selected = true;
                issue = true;
                generation = generation.wrapping_add(1);
            }
            6 => {
                attached = false;
                bridge.shutdown();
            }
            _ => {}
        }
        if bridge.poll(runner.state_mut()) {
            runner.invalidate();
            runner.settle();
        }
        assert_eq!(bridge.installed_read_generation, generation);
        if issue {
            assert_eq!(
                reads.recv_timeout(Duration::from_secs(2)).unwrap().0,
                PROJECT
            );
            if let Some(title) = &marker {
                pump(&mut bridge, &mut runner, &wakes, |runner| {
                    sees(runner, title)
                });
            }
        }
        for _ in 0..4 {
            bridge.poll(runner.state_mut());
        }
        assert!(reads.try_recv().is_err());
        assert!(!sees(&runner, "Private elsewhere"));
    }
}

#[test]
fn desktop_client_cached_read_uses_the_published_owners_live_grant() {
    use heiko_luau_plugins_host::registry::client_authority::{
        Grant,
        Operation,
        Policy,
    };
    use heiko_ui_client::read::ReadState;
    use heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL;

    let fixture = InstalledChecklist::with_port(
        heiko_ui_client::contract::OfflinePolicy::OnlineOnly,
        |port| port,
    );
    let host = fixture.host.replica_id().to_string();
    let layout = fixture
        .host
        .installed_client_presentations()
        .into_iter()
        .find(|package| package.archive.metadata().package.as_str() == LAYOUT)
        .unwrap();
    let pin = layout.pins["tasks"].clone();
    let origin = Origin {
        host: host.clone(),
        principal: "published-layout-owner".into(),
        package: PackageId::new(LAYOUT),
    };
    let read = Read {
        project: PROJECT.into(),
        method: "list".into(),
        pin: pin.clone(),
        arguments: Default::default(),
        cursor: None,
    };
    let policy = |granted: bool| {
        let grant = Grant {
            principal: origin.principal.clone(),
            caller: origin.package.clone(),
            project: PROJECT.into(),
            provider: pin.provider.clone(),
            service: pin.name.clone(),
            operation: Operation::Query("list".into()),
        };
        Policy {
            host: host.clone(),
            projects: [(origin.principal.clone(), [PROJECT.into()].into())]
                .into(),
            approved_clients: [(
                origin.principal.clone(),
                origin.package.clone(),
            )]
            .into(),
            selected_providers: [(pin.name.clone(), pin.provider.clone())]
                .into(),
            grants: granted.then_some(grant).into_iter().collect(),
        }
    };
    let execute = |origin: &Origin| {
        fixture.io.block_on(
            fixture
                .host
                .read_cached_client(origin.clone(), read.clone()),
        )
    };

    fixture.registry.set_client_service_policy(policy(false));
    assert!(
        fixture
            .host
            .watch_cached_client_read(&origin, &read)
            .is_none()
    );
    assert_eq!(execute(&origin), ReadState::Denied);
    fixture.registry.set_client_service_policy(policy(true));
    let mut watch = fixture
        .host
        .watch_cached_client_read(&origin, &read)
        .unwrap();
    let initial = execute(&origin);
    let ReadState::Ready(initial) = initial else {
        panic!("expected an approved cached read")
    };
    assert_eq!(initial.key().scope.principal, origin.principal);
    assert_eq!(initial.rows()[0].reference.id.as_str(), INVOICE);

    store_record(
        &fixture,
        PROJECT,
        "test-record/second",
        row("second", "Published page record", false, "new"),
    );
    assert!(watch.has_changed().unwrap());
    let _ = watch.borrow_and_update();
    let ReadState::Ready(updated) = execute(&origin) else {
        panic!("expected refreshed rows")
    };
    assert!(
        updated
            .rows()
            .iter()
            .any(|row| row.reference.id.as_str() == "second")
    );

    let local = Origin {
        principal: INSTALLED_PRINCIPAL.to_owned(),
        ..origin.clone()
    };
    assert!(
        fixture
            .host
            .watch_cached_client_read(&local, &read)
            .is_none()
    );
    assert_eq!(execute(&local), ReadState::Denied);
    fixture.registry.set_client_service_policy(policy(false));
    assert!(
        fixture
            .host
            .watch_cached_client_read(&origin, &read)
            .is_none()
    );
    assert_eq!(execute(&origin), ReadState::Denied);
}

#[test]
fn client_release_controls_native_confirmation_reaches_the_host_catalog() {
    use heiko_luau_plugins_host::{packages, registry::Registry};
    use heiko_testing::scripted::ScriptedModel;
    use heiko_ui_client::release::{CATALOG_KEY, Release};
    use heiko_ui_plugin::vcs::{Open, Vcs};
    use heiko_vcs::{Identity, JjVcs};

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let folder = path.join("publication");
    let data = path.join("data");
    for (file, source) in [
        (
            "heiko.toml",
            "name = \"publication\"\nversion = \"1.2.0\"\ndescription = \"Native publication fixture\"\n[client]\napi = 1\n",
        ),
        (
            "src/client.luau",
            "local h = require('heiko'); local marker = require('marker'); return h.ui.root { id = 'window', render = function() return h.ui.text(marker) end }",
        ),
        ("src/marker.luau", "return 'Native published root'"),
        (
            "tests/layout.luau",
            "local t = require('heiko').test; t.case('layout fixture', function() t.equal('ready', 'ready') end)",
        ),
    ] {
        let file = folder.join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, source).unwrap();
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let (registry, runs) = runtime.block_on(async {
        let vcs = JjVcs {
            identity: Identity::default(),
        };
        let installed = packages::install(&folder, &data, &vcs).await.unwrap();
        let repo = vcs
            .open(&installed.repository, Open::Existing)
            .await
            .unwrap();
        let registry = Registry::at(
            installed.repository,
            data.join("allowed.json"),
            || {},
        );
        registry.reload(&*repo, &installed.commit).await;
        (registry, heiko_store_sqlite::memory().await.unwrap())
    });
    let available = registry.client_service_port().release_builds();
    let [build] = available.as_slice() else {
        panic!("one approved root presentation")
    };
    let io = runtime.handle().clone();
    let config = HostConfig {
        credentials: Credentials::new(path.join("config")),
        model: Some("fixture".to_owned()),
        store: path.join("runs.db"),
        repos: path.join("repos"),
        settings: path.join("models.json"),
        project_list: path.join("projects.json"),
        home: Some(path.join("home")),
        services: heiko_ui_plugin::Services::default(),
    };
    let (host, events) = Host::with_agent_no_jobs(
        runtime,
        heiko_agent::agent::Agent::new(ScriptedModel::new()),
        runs,
        config,
    );
    let (host, channels) = host
        .with_service(registry.client_service_port())
        .drive(events);
    let mut bridge = LiveBridge::start(host.clone(), channels, None);
    let (wakes, notifications) = std_mpsc::channel();
    bridge.attach_waker(Arc::new(move || {
        let _ = wakes.send(());
    }));
    let host_id = host.replica_id().to_string();
    let mut state = RuneShellState::new_workspace(1440.0);
    super::install_default_root(&mut state);
    state
        .configure_desktop_layouts(path, host_id.clone())
        .unwrap();
    state.apply(ShellAction::Navigate(heiko_ui_rune::ShellRoute::Plugins));
    let mut runner = RuneScreenRunner::new(state, (1440.0, 960.0));
    let active = format!("Active · publication 1.2.0 · {}", build.digest);
    pump(&mut bridge, &mut runner, &notifications, |runner| {
        sees(runner, &active)
    });
    runner.click("client-release-review-publication").unwrap();
    bridge.poll(runner.state_mut());
    assert!(
        io.block_on(registry.client_release_notice(&host_id))
            .unwrap()
            .is_none()
    );
    runner.click("client-release-publish").unwrap();
    pump(&mut bridge, &mut runner, &notifications, |runner| {
        sees(runner, "Published release 1")
    });
    let verified = io
        .block_on(registry.client_release_notice(&host_id))
        .unwrap()
        .unwrap();
    let projected = io.block_on(host.catalog());
    let value = projected.plugin_data[CATALOG_KEY].json();
    assert_eq!(
        heiko_ui_client::release::Notice::decode(value.as_str().unwrap())
            .unwrap(),
        verified,
    );
    assert_eq!(verified.generation.get(), 1);
    assert!(
        matches!(verified.release, Release::Published { digest, .. } if digest == build.digest)
    );
    bridge.shutdown();
}
