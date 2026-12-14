use std::{
    io::{BufRead, BufReader, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use heiko_remote::{outbox::ClientScope, wire::ClientServices};
use heiko_ui::mirror::Mirror;
use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    Page,
    PluginValue,
    Registry,
    UiPlugin,
    ViewCx,
    app::{App, ClientOrigin, ClientUp, Commit},
    tree::{ButtonSize, Kind, Node},
    wire::{
        View,
        legacy_page::{Answer as PageAnswer, HANDLE_ACTION, Reply, Request},
    },
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::root::{Catalog as Roots, Choice},
};
use heiko_ui_state::route::Route;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::*;

const TEST: &str = "sync_seam_model::legacy_pages::client_legacy_page_actions_are_bound_to_the_rendered_session";
const LEGACY_PLUGIN: &str = "test-legacy-notes";
const LEGACY_PAGE: &str = "notes";
const LEGACY_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#;

#[derive(Clone, Default, Serialize, Deserialize)]
struct LegacyNote {
    id: String,
    text: String,
}

struct LegacyNotesPlugin;

impl UiPlugin for LegacyNotesPlugin {
    type State = ();
    type Data = Vec<LegacyNote>;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        LEGACY_PLUGIN
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().page(
            Page::new(LEGACY_PAGE, |view: &mut ViewCx<'_, Self>| Node::Stack {
                children: view
                    .data
                    .iter()
                    .map(|note| Node::Stack {
                        children: vec![
                            Node::text(note.text.clone()),
                            Node::button(
                                "Dismiss",
                                Kind::Ghost,
                                ButtonSize::default(),
                                "dismiss",
                                json!({"act": "dismiss", "notice": note.id}),
                            ),
                        ],
                    })
                    .collect(),
            })
            .phone_read(|_| true),
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == "dismiss" {
            view.handle.act(args.clone());
        }
    }

    fn bound_phone_page_action(
        &self,
        page: &str,
        action: &str,
        args: &Value,
    ) -> Option<Value> {
        (page == LEGACY_PAGE
            && action == "dismiss"
            && self.requires_phone_page_binding(args))
        .then(|| args.clone())
    }

    fn requires_phone_page_binding(&self, intent: &Value) -> bool {
        intent.get("act").and_then(Value::as_str) == Some("dismiss")
    }
}

#[derive(Serialize, Deserialize)]
enum Input {
    Frame {
        device: String,
        connection: u64,
        up: Up,
    },
    Leave {
        device: String,
    },
}

#[derive(Default, Serialize, Deserialize)]
struct Report {
    feeds: Vec<(Option<String>, Vec<u8>)>,
    reply: Option<(u64, Vec<u8>)>,
    actions: Vec<Value>,
}

fn host() {
    let registry = Registry::new().with(LegacyNotesPlugin);
    let plugin = LegacyNotesPlugin.name();
    heiko_ui_state::plugins::install(registry);
    let mut notes = vec![
        LegacyNote {
            id: "row-a".into(),
            text: "First test note".into(),
        },
        LegacyNote {
            id: "row-b".into(),
            text: "Second test note".into(),
        },
    ];
    let (app, mut inbound) = Mirror::new();
    let mut reactor = MirrorReactor::new();
    reactor.set_mirrored(true);
    let mut synced = Synced::default();
    synced
        .catalog
        .plugin_data
        .insert(plugin.to_owned(), PluginValue::typed(notes.clone()));
    let mut flows = RunFlows::default();
    let mut hlc = HlcClock::new(ReplicaId::from_bytes([3; 16]));
    let runtime = crate::common::current_thread_runtime(false);
    for line in std::io::stdin().lock().lines() {
        let input: Input = serde_json::from_str(&line.unwrap()).unwrap();
        let result = Arc::new(Mutex::new(None));
        match input {
            Input::Leave { device } => app.left(&device),
            Input::Frame {
                device,
                connection,
                up: Up::Client { id: None, body },
            } => {
                let out = result.clone();
                app.client_up(ClientUp {
                    origin: ClientOrigin {
                        host: "test-host".into(),
                        pairing: device,
                        connection,
                    },
                    delivery: None,
                    body: body.into_vec(),
                    commit: Commit::noop(),
                    reply: Arc::new(move |correlation, bytes| {
                        *out.lock().unwrap() = Some((correlation, bytes));
                        Box::pin(async { Ok(()) })
                    }),
                });
            }
            Input::Frame { device, up, .. } => {
                app.up(&device, up.body().clone().into_vec(), Commit::noop());
            }
        }
        let mut target = HostSyncedTarget {
            synced: &mut synced,
            flows: &mut flows,
            hlc: &mut hlc,
            now: 100,
        };
        let mut report = Report::default();
        if let Ok(Some((_, mut step))) = runtime.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(100),
                reactor.dispatch_next(&mut inbound, &mut target),
            )
            .await
        }) {
            runtime.block_on(step.send_page_reply());
            report.feeds.extend(
                step.feeds.into_iter().map(|feed| (feed.target, feed.body)),
            );
            for (event, _) in step.events {
                let WorkspaceEvent::PluginAct {
                    plugin: acting,
                    action,
                    ..
                } = event
                else {
                    panic!("unexpected host event {event:?}");
                };
                assert_eq!(acting, plugin);
                assert_eq!(action["act"], "dismiss");
                let notice = action["notice"].as_str().unwrap();
                let prior = notes.len();
                notes.retain(|note| note.id != notice);
                assert_eq!(notes.len() + 1, prior, "the same action ran twice");
                report.actions.push(action);
                let mut next = synced.catalog.clone();
                next.plugin_data.insert(
                    plugin.to_owned(),
                    PluginValue::typed(notes.clone()),
                );
                let (feeds, _) = reactor.apply_update(
                    &mut synced,
                    &mut flows,
                    &mut hlc,
                    100,
                    &HostUpdate::catalog(next),
                );
                report.feeds.extend(
                    feeds.into_iter().map(|feed| (feed.target, feed.body)),
                );
            }
        }
        report.reply = result.lock().unwrap().take();
        println!("HEIKO_TEST:{}", serde_json::to_string(&report).unwrap());
        std::io::stdout().flush().unwrap();
    }
}

struct HostChild {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
}

impl HostChild {
    fn start() -> Self {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env("HEIKO_LEGACY_ACTION_TEST", "host")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let output = BufReader::new(child.stdout.take().unwrap());
        Self {
            child,
            input,
            output,
        }
    }

    fn send(&mut self, input: Input) -> Report {
        let mut pipe = self.input.as_ref().unwrap();
        writeln!(pipe, "{}", serde_json::to_string(&input).unwrap()).unwrap();
        let mut output = String::new();
        loop {
            output.clear();
            assert_ne!(
                self.output.read_line(&mut output).unwrap(),
                0,
                "host stopped"
            );
            if let Some(report) = output.strip_prefix("HEIKO_TEST:") {
                return serde_json::from_str(report).unwrap();
            }
        }
    }

    fn phone(&mut self, device: &str, connection: u64, up: Up) -> Report {
        self.send(Input::Frame {
            device: device.into(),
            connection,
            up,
        })
    }
}

impl Drop for HostChild {
    fn drop(&mut self) {
        self.input.take();
        let _ = self.child.wait();
    }
}

fn machine(services: Option<ClientServices>) -> (RemoteMachine, ClientScope) {
    let creds = Credentials {
        version: 1,
        host_id: ReplicaId::from_bytes([3; 16]),
        host: "test-host".into(),
        address: SyncSeamHarness::test_address(),
        fingerprint: TEST_FINGERPRINT,
        device: "phone-a".into(),
        token: "fixture".into(),
    };
    let scope = ClientScope::from(&creds);
    let (mut machine, _) = RemoteMachine::boot(
        "Phone".into(),
        Some(creds),
        Outbox::with_replica(ReplicaId::from_bytes([4; 16])),
        None,
    );
    let from = From::Session(machine.session_gen());
    machine.handle(MachineEvent::SessionConnected {
        from,
        conn_id: 1,
        executed: Default::default(),
    });
    machine.handle(MachineEvent::SessionCapabilities {
        conn_id: 1,
        services,
    });
    (machine, scope)
}

fn private(
    machine: &mut RemoteMachine,
    scope: &ClientScope,
    request: Request,
) -> Option<Up> {
    machine
        .handle(MachineEvent::LegacyPage {
            scope: scope.clone(),
            request,
        })
        .commands
        .into_iter()
        .find_map(|command| match command {
            DriverCommand::SendEphemeral {
                up: up @ Up::Client { id: None, .. },
                ..
            } => Some(up),
            _ => None,
        })
}

fn apply_reply(
    runner: &mut RuneScreenRunner,
    machine: &mut RemoteMachine,
    report: &Report,
) {
    let (correlation, bytes) =
        report.reply.clone().expect("private phone reply");
    let step = machine.handle(MachineEvent::ClientReply {
        conn_id: 1,
        correlation,
        body: Payload::new(bytes),
    });
    assert!(step.outs.into_iter().any(|out| {
        match out {
            RemoteOut::LegacyPageReply { correlation, reply } => runner
                .state_mut()
                .apply_legacy_page_reply(correlation, *reply),
            _ => false,
        }
    }));
    runner.invalidate();
    runner.settle();
}

fn report_reply(report: &Report) -> Reply {
    canonical::decode(&report.reply.as_ref().unwrap().1).unwrap()
}

fn deliver_views(runner: &mut RuneScreenRunner, report: &Report) {
    for (device, bytes) in &report.feeds {
        let update: HostUpdate = canonical::decode(bytes).unwrap();
        if matches!(update, HostUpdate::Views { .. })
            && device.as_deref() == Some("phone-a")
        {
            runner.state_mut().apply_host_update(&update, 100);
        }
    }
    runner.invalidate();
    runner.settle();
}

fn token(report: &Report) -> String {
    let PageAnswer::Bound { tree, .. } = report_reply(report).answer else {
        panic!("expected bindings")
    };
    fn first_token(value: &Value) -> Option<String> {
        match value {
            Value::Object(fields)
                if fields.get("action").and_then(Value::as_str)
                    == Some(HANDLE_ACTION) =>
            {
                fields.get("args")?.as_str().map(str::to_owned)
            }
            Value::Object(fields) => fields.values().find_map(first_token),
            Value::Array(children) => children.iter().find_map(first_token),
            _ => None,
        }
    }
    first_token(&serde_json::to_value(tree).unwrap()).expect("handle")
}

fn legacy_up(event: WorkspaceEvent) -> Up {
    Up::Ephemeral {
        body: Payload::encode_wire(&heiko_ui_state::phones::PhoneUp::Event(
            event,
        ))
        .unwrap(),
    }
}

fn bound_up(request: &Request) -> Up {
    Up::Client {
        id: None,
        body: Payload::encode_wire(request).unwrap(),
    }
}

#[test]
fn client_legacy_page_actions_are_bound_to_the_rendered_session() {
    match std::env::var("HEIKO_LEGACY_ACTION_TEST").as_deref() {
        Ok("host") => {
            host();
            return;
        }
        Ok("phone") => {}
        _ => {
            let result = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env("HEIKO_LEGACY_ACTION_TEST", "phone")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&result.stdout),
                String::from_utf8_lossy(&result.stderr)
            );
            assert!(
                String::from_utf8_lossy(&result.stdout).contains("1 passed")
            );
            return;
        }
    }

    assert_eq!(heiko_ui_state::plugins::registry().plugins().count(), 0);
    let name = LEGACY_PLUGIN;
    let mut host = HostChild::start();
    let mut shell = RuneShellState::new_workspace(390.);
    shell.use_remote_legacy_pages();
    shell.set_legacy_page_connection(true);
    shell.navigate_workspace(Route::Plugin {
        plugin: name.into(),
        page: LEGACY_PAGE.into(),
        params: [("project".into(), "keep-this-project".into())].into(),
    });
    let root_id = ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("test-legacy-root"),
        contribution: ContributionId::new("window"),
    };
    let mut roots = Roots::default();
    roots
        .register_luau(
            root_id.clone(),
            1,
            [("client".to_owned(), LEGACY_ROOT.to_owned())].into(),
            "client".to_owned(),
        )
        .unwrap();
    let mut runner = RuneScreenRunner::with_root(
        shell,
        (390., 860.),
        &roots,
        &Choice::Installed(root_id),
    )
    .unwrap();
    let events = runner.state_mut().take_workspace_events();
    let keys = events
        .into_iter()
        .find_map(|event| match event {
            WorkspaceEvent::AskViews(keys) => Some(keys),
            _ => None,
        })
        .unwrap();
    let key = keys[0].clone();
    let initial = host.phone(
        "phone-a",
        1,
        legacy_up(WorkspaceEvent::AskViews(keys.clone())),
    );
    deliver_views(&mut runner, &initial);
    let bind = runner.state_mut().take_legacy_page_request().unwrap();
    let (mut phone, scope) = machine(Some(ClientServices::V1));
    let (mut old, old_scope) = machine(None);
    assert!(private(&mut old, &old_scope, bind.clone()).is_none());

    let available = host.phone(
        "phone-a",
        1,
        private(&mut phone, &scope, bind.clone()).unwrap(),
    );
    assert!(
        available.feeds.is_empty(),
        "bindings must stay out of the shared cache"
    );
    let initial_token = token(&available);
    assert!(initial.feeds.iter().all(|(_, bytes)| {
        !bytes
            .windows(initial_token.len())
            .any(|part| part == initial_token.as_bytes())
    }));
    apply_reply(&mut runner, &mut phone, &available);

    let buttons: Vec<_> = runner
        .elements()
        .into_iter()
        .filter(|node| {
            node.role == "button" && node.label.as_deref() == Some("Dismiss")
        })
        .collect();
    assert_eq!(buttons.len(), 2);
    let first = buttons
        .into_iter()
        .min_by(|a, b| a.rect[1].total_cmp(&b.rect[1]))
        .unwrap();
    runner.click_xy(
        first.rect[0] + first.rect[2] / 2.,
        first.rect[1] + first.rect[3] / 2.,
    );
    let press = runner.state_mut().take_legacy_page_request().unwrap();
    let Request::Invoke {
        key: pressed,
        handle,
        ..
    } = &press
    else {
        panic!("click produced an unexpected request");
    };
    assert_eq!(pressed, &key);
    assert_eq!(handle, &initial_token);

    // Give the second phone its own subscription and binding before replaying.
    host.phone(
        "phone-b",
        4,
        legacy_up(WorkspaceEvent::AskViews(keys.clone())),
    );
    let other = host.phone("phone-b", 4, bound_up(&bind));
    assert_ne!(token(&other), initial_token);
    let blocked = host.phone("phone-b", 4, bound_up(&press));
    assert_eq!(report_reply(&blocked).answer, PageAnswer::Unavailable);
    assert!(blocked.actions.is_empty());

    // The token cannot be used with a different page instance or retargeted via raw arguments.
    let mut other_key = key.clone();
    if let View::Page { params, .. } = &mut other_key.view {
        params.insert("project".into(), "other-project".into());
    }
    host.phone(
        "phone-a",
        1,
        legacy_up(WorkspaceEvent::AskViews(vec![other_key.clone()])),
    );
    let wrong = Request::Invoke {
        key: other_key,
        handle: handle.clone(),
        correlation: 100,
    };
    let blocked = host.phone("phone-a", 1, bound_up(&wrong));
    assert_eq!(report_reply(&blocked).answer, PageAnswer::Unavailable);
    assert!(blocked.actions.is_empty());
    let raw = WorkspaceEvent::PluginAct {
        plugin: name.to_owned(),
        action: json!({"act":"dismiss","notice":"row-b"}),
        asker: None,
        setup_scope: None,
        request: None,
    };
    let raw = Up::Up {
        id: 1,
        body: legacy_up(raw).body().clone(),
    };
    assert!(host.phone("phone-a", 1, raw).actions.is_empty());
    let mut retargeted = serde_json::to_value(&press).unwrap();
    retargeted["invoke"]["row"] = json!("row-b");
    let forged = Up::Client {
        id: None,
        body: Payload::encode_wire(&retargeted).unwrap(),
    };
    let rejected = host.phone("phone-a", 1, forged);
    assert!(rejected.actions.is_empty() && rejected.reply.is_none());

    let accepted = host.phone(
        "phone-a",
        1,
        private(&mut phone, &scope, press.clone()).unwrap(),
    );
    assert_eq!(
        accepted.actions,
        [json!({"act":"dismiss","notice":"row-a"})]
    );
    assert_eq!(report_reply(&accepted).answer, PageAnswer::Accepted);
    apply_reply(&mut runner, &mut phone, &accepted);
    deliver_views(&mut runner, &accepted);
    let texts: Vec<_> = runner
        .elements()
        .into_iter()
        .filter(|node| !node.exiting)
        .filter_map(|node| node.text)
        .collect();
    assert!(!texts.iter().any(|text| text.contains("First test note")));
    assert!(texts.iter().any(|text| text.contains("Second test note")));
    let rebinding = runner.state_mut().take_legacy_page_request().unwrap();
    let before_disconnect = host.phone("phone-a", 1, bound_up(&rebinding));
    let old_handle = token(&before_disconnect);
    host.send(Input::Leave {
        device: "phone-a".into(),
    });
    host.phone("phone-a", 2, legacy_up(WorkspaceEvent::AskViews(keys)));
    let stale = Request::Invoke {
        key: key.clone(),
        handle: old_handle.clone(),
        correlation: 101,
    };
    let denied = host.phone("phone-a", 2, bound_up(&stale));
    assert_eq!(report_reply(&denied).answer, PageAnswer::Unavailable);
    assert!(denied.actions.is_empty());
    let after_disconnect = host.phone("phone-a", 2, bound_up(&rebinding));
    assert_ne!(token(&after_disconnect), old_handle);
    assert!(
        host.phone("phone-a", 2, bound_up(&press))
            .actions
            .is_empty()
    );
}
