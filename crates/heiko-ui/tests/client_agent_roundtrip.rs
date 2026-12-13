use std::{
    fs,
    future::pending,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use heiko_agent::{agent::Agent, tool::RunId};
use heiko_agents::{Agents, clock::SystemClock, env::HostEnv};
use heiko_crdt::dot::ReplicaId;
use heiko_luau_plugins_host::{
    client_bundle::{pack_from_directory, standalone_contracts},
    registry::Registry,
    runtime::{Files, PLUGIN},
    store::Stores,
};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostChannels, HostConfig, LocalEffectSession},
};
use heiko_ui_client::{
    bundle::Verified,
    operation::create::{Outcome, Receipt, Status},
};
use heiko_ui_plugin::{
    Conversations,
    CreatedRepo,
    HostCx,
    PluginValue,
    RepoId,
    SavedSettings,
    Services,
    Turn,
    registry::HostFuture,
    ui_state::UiEvent,
};
use heiko_ui_rune::{
    RuneScreenRunner,
    RuneShellState,
    shell::{
        AgentFormConnection,
        AgentFormSubmission,
        EffectDecision,
        EffectWindow,
    },
};
use heiko_ui_state::{
    catalog::{Catalog, Project, Repo},
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::json;
use tokio::sync::Notify;

const NAME: &str = "archive-release-notes";
const PURPOSE: &str = "Archive release notes";
const REPOSITORY: &str = "created-agent-repo";
const PROJECT: &str = "created-agent-project";
const CHAT: &str = "created-agent-chat";
const MODEL: &str = "gpt-6-luna";

struct ConversationsLog {
    directory: PathBuf,
    interrupt: bool,
    repositories: Mutex<Vec<(String, String)>>,
    chats: Mutex<Vec<RepoId>>,
    turns: Mutex<Vec<Turn>>,
    turn_entered: Notify,
}

impl Conversations for ConversationsLog {
    fn make_repo(
        &self,
        _: &str,
        _: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        panic!("the legacy path cannot identify a created repository")
    }

    fn make_repo_with_identity(
        &self,
        kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<CreatedRepo>> {
        assert_eq!(kind, "agent");
        assert_eq!(name, NAME);
        fs::create_dir(self.directory.join(REPOSITORY)).unwrap();
        self.repositories
            .lock()
            .unwrap()
            .push((REPOSITORY.into(), name.into()));
        Box::pin(async {
            Ok(CreatedRepo {
                id: RepoId(REPOSITORY.into()),
                name: NAME.into(),
                project: PROJECT.into(),
            })
        })
    }

    fn chat_in(&self, repo: &RepoId) -> HostFuture<'_, anyhow::Result<String>> {
        assert_eq!(repo.0, REPOSITORY);
        self.chats.lock().unwrap().push(repo.clone());
        Box::pin(async { Ok(CHAT.into()) })
    }

    fn running(&self, _: &str) -> bool {
        false
    }

    fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            self.turns.lock().unwrap().push(turn);
            if self.interrupt {
                self.turn_entered.notify_one();
                pending::<()>().await;
            }
            Ok(())
        })
    }
}

struct Fixture {
    disk: tempfile::TempDir,
    backend: Arc<ConversationsLog>,
}

impl Fixture {
    fn new(interrupt: bool) -> Self {
        let disk = tempfile::tempdir().unwrap();
        let backend = Arc::new(ConversationsLog {
            directory: disk.path().into(),
            interrupt,
            repositories: Mutex::default(),
            chats: Mutex::default(),
            turns: Mutex::default(),
            turn_entered: Notify::new(),
        });
        Self { disk, backend }
    }

    fn start(&self) -> (Arc<Host>, HostChannels, Registry, Agents) {
        let root = self.disk.path();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let runs = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let settings_path = root.join("agent-settings.json");
        let kept_settings = settings_path.clone();
        let settings = SavedSettings::new(
            move |_, _| {
                serde_json::from_slice(&fs::read(&kept_settings).ok()?).ok()
            },
            move |plugin, project, value| {
                assert_eq!(plugin, "heiko-agents");
                assert_eq!(project, Some(PROJECT));
                let path = settings_path.clone();
                Box::pin(async move {
                    fs::write(path, serde_json::to_vec(&value)?)?;
                    Ok(())
                })
            },
        );
        let env = HostEnv::new(HostCx::new(
            runs.clone(),
            runtime.handle().clone(),
            Services::default()
                .with(settings)
                .with(self.backend.clone() as Arc<dyn Conversations>),
            root.to_owned(),
            Vec::new(),
            Arc::new(|_| {}),
        ));
        let agents = Agents::at(
            root.join("agents"),
            root.join("agent-state"),
            Arc::new(env),
            Arc::new(SystemClock),
        );
        let registry = Registry::at(
            root.join("plugins"),
            root.join("allowed.json"),
            || {},
        )
        .with_stores(Arc::new(Stores::at(root.join("stores"))));
        registry.bind_agents(Arc::new(agents.downgrade()));
        let config = HostConfig {
            credentials: Credentials::new(root.join("config")),
            model: Some(MODEL.into()),
            store: root.join("runs.db"),
            repos: root.join("repos"),
            settings: root.join("models.json"),
            project_list: root.join("projects.json"),
            home: Some(root.join("home")),
            services: Default::default(),
        };
        let (host, events) = Host::with_agent_no_jobs(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            runs,
            config,
        );
        let (host, channels) = host
            .with_service(registry.client_service_port())
            .drive(events);
        (host, channels, registry, agents)
    }

    fn assert_effects(&self) {
        assert_eq!(
            *self.backend.repositories.lock().unwrap(),
            [(REPOSITORY.to_owned(), NAME.to_owned())]
        );
        assert_eq!(
            *self.backend.chats.lock().unwrap(),
            [RepoId(REPOSITORY.into())]
        );
        let turns = self.backend.turns.lock().unwrap();
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].run, CHAT);
        assert_eq!(turns[0].model, MODEL);
        assert!(turns[0].text.contains(PURPOSE));
        let saved: serde_json::Value = serde_json::from_slice(
            &fs::read(self.disk.path().join("agent-settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["daily_cap"], 1000000);
        assert_eq!(saved["window_secs"], 30);
        assert_eq!(saved["model"], MODEL);
        assert!(self.disk.path().join(REPOSITORY).is_dir());
    }
}

fn archive() -> Verified {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../client/default");
    let files = Files::read(&path, PLUGIN).unwrap();
    let checked = standalone_contracts(&files).unwrap();
    let archive = pack_from_directory(&path, &files, &checked, &[]).unwrap();
    Verified::verify(&archive.bytes, &archive.digest).unwrap()
}

fn form(
    archive: &Verified,
    connection: AgentFormConnection,
) -> RuneScreenRunner {
    let mut workspace = HeadlessWorkspace::new(ReplicaId::from_bytes([88; 16]));
    let mut catalog = Catalog {
        projects: vec![Project::new("regular-project", "Regular project", [])],
        ..Default::default()
    };
    catalog
        .models
        .options
        .push(heiko_ui_state::models::ModelOption {
            id: MODEL.into(),
            name: None,
            context: 200_000,
            reasoning: false,
            efforts: Vec::new(),
            speeds: Default::default(),
            provider: "openai".into(),
            provider_label: "OpenAI".into(),
            tier: None,
        });
    workspace.apply(&HostUpdate::catalog(catalog), 0);
    workspace.synced.ui_state.apply(&UiEvent {
        plugin: "heiko-agents".into(),
        key: heiko_ui_plugin::tree::draft_key("new-agent-purpose"),
        value: Some(json!(PURPOSE)),
    });
    let mut state = RuneShellState::from_workspace(workspace, 1440.);
    state.install_default_luau_root(archive).unwrap();
    state.connect_agent_form(Some(connection));
    state.navigate_workspace(Route::Plugin {
        plugin: "heiko-agents".into(),
        page: "new-agent".into(),
        params: Default::default(),
    });
    RuneScreenRunner::new(state, (1440., 900.))
}

fn submit(screen: &mut RuneScreenRunner) -> AgentFormSubmission {
    let start = screen
        .elements()
        .into_iter()
        .find(|element| {
            !element.exiting
                && element.role == "button"
                && element.label.as_deref() == Some("Start it")
        })
        .and_then(|element| element.key)
        .expect("an actionable Luau Start button");
    screen.click(&start).unwrap();
    let [submitted]: [_; 1] = screen
        .state_mut()
        .take_agent_form_submissions()
        .try_into()
        .ok()
        .unwrap();
    let fields = &submitted.request.request().arguments;
    assert_eq!(fields["name"], NAME);
    assert_eq!(fields["purpose"], PURPOSE);
    assert_eq!(fields["daily_cap"], "1000000");
    assert_eq!(fields["window_secs"], "30");
    assert_eq!(fields["model"], MODEL);
    assert_eq!(fields["servers"], json!([]));
    submitted
}

fn session(
    channels: &HostChannels,
    submission: &AgentFormSubmission,
) -> LocalEffectSession {
    channels.events_tx.effect_session(
        submission.origin.clone(),
        submission.owner.clone(),
        submission.mount,
    )
}

fn conversation(screen: &mut RuneScreenRunner, matching: bool) {
    let (id, project, chat) = if matching {
        (REPOSITORY, PROJECT, CHAT)
    } else {
        ("same-name-repo", "same-name-project", "same-name-chat")
    };
    let state = screen.state_mut();
    let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
    let mut repo = Repo::new(NAME, "").in_project(project);
    repo.id.0 = id.into();
    repo.kind = Some("agent".into());
    catalog
        .projects
        .push(Project::new(project, NAME, [repo.id.clone()]));
    catalog.repos.push(repo);
    let mut agents: Vec<serde_json::Value> = catalog
        .plugin_data
        .get("heiko-agents")
        .and_then(|overview| overview.json()["agents"].as_array())
        .cloned()
        .unwrap_or_default();
    agents.push(json!({
        "name": NAME, "chat": chat, "purpose": PURPOSE, "status": { "state": "waiting" },
        "triggers": [], "versions": [], "used_today": 0, "cap_today": 1000000,
        "queued": 0, "model": "gpt-6-luna", "effort": "low",
    }));
    catalog.plugin_data.insert(
        "heiko-agents".into(),
        PluginValue::from_json(json!({ "agents": agents })),
    );
    state.apply_host_update(&HostUpdate::catalog(catalog), 0);
    state.apply_host_update(
        &HostUpdate::Run(Box::new(
            RunView::new(
                RunId(chat.into()),
                "Agent conversation",
                NAME,
                "gpt-6-luna",
            )
            .in_project(project, id),
        )),
        0,
    );
    screen.invalidate();
    screen.settle();
}

#[test]
fn client_agent_roundtrip_recovers_the_exact_trusted_submission_after_a_host_reopen()
 {
    let archive = archive();
    for (chat_first, leave, interrupt) in [
        (true, false, false),
        (false, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let fixture = Fixture::new(interrupt);
        let legacy_id = (chat_first && !leave).then(|| {
            let id = ReplicaId::from_bytes([57; 16]);
            let legacy = heiko_ui_state::class_a::PersistedClassA::new(id);
            fs::write(
                fixture.disk.path().join("crdt.cbor"),
                heiko_crdt::canonical::encode_wire(&legacy).unwrap(),
            )
            .unwrap();
            id
        });
        let (host, channels, registry, agents) = fixture.start();
        let (origin, pin) =
            channels.events_tx.enable_bundled_agent_form().unwrap();
        if let Some(id) = legacy_id {
            assert_eq!(origin.host, id.to_string());
        }
        let old_replica = host.replica_id();
        let connection = AgentFormConnection { origin, pin };
        let mut screen = form(&archive, connection.clone());
        let mut other = form(&archive, connection.clone());
        let other_route = other.state().route_debug();
        let submitted = submit(&mut screen);
        assert!(screen.state().agent_form_has_connection(&submitted));
        assert!(!other.state().agent_form_has_connection(&submitted));
        let mut wrong_origin = submitted.clone();
        wrong_origin.origin.principal.push_str("-other");
        assert!(!screen.state().agent_form_has_connection(&wrong_origin));
        let mut wrong_pin = connection.clone();
        wrong_pin.pin.provider =
            heiko_ui_client::PackageId::new("unrelated-provider");
        screen.state_mut().connect_agent_form(Some(wrong_pin));
        assert!(!screen.state().agent_form_has_connection(&submitted));
        screen.state_mut().connect_agent_form(Some(connection));
        assert!(screen.state().agent_form_has_connection(&submitted));
        let id = submitted.request.request().id;
        let flow = session(&channels, &submitted);
        let review = flow.review(submitted.request.clone()).unwrap();
        let state = screen.state_mut();
        state.bind_effect_window(Some(EffectWindow {
            window: submitted.owner.window,
            host: submitted.origin.host.clone(),
            principal: submitted.origin.principal.clone(),
        }));
        assert!(state.present_effect_confirmation(review));
        screen.invalidate();
        screen.settle();
        screen.click(&format!("effect-confirm-{id}")).unwrap();
        let [EffectDecision::Confirm(ticket)]: [EffectDecision; 1] = screen
            .state_mut()
            .take_effect_decisions()
            .try_into()
            .ok()
            .unwrap()
        else {
            panic!("the native confirmation did not approve the exact payload")
        };
        assert_eq!(ticket.id(), id);
        let canonical = submitted.request.bytes().to_vec();
        host.block_on(async {
            let invocation = flow.confirm_correlated(ticket, submitted.request.clone());
            if interrupt {
                tokio::select! {
                    _ = fixture.backend.turn_entered.notified() => {},
                    outcome = invocation => panic!("the uncertain turn completed: {outcome:?}"),
                    _ = tokio::time::sleep(Duration::from_secs(8)) => panic!("creation did not reach the expected boundary"),
                }
            } else {
                let lost = tokio::time::timeout(Duration::from_secs(8), invocation).await.unwrap().unwrap();
                assert_eq!(lost.id, id);
            }
        });
        let compatible: heiko_ui_state::class_a::PersistedClassA =
            heiko_crdt::canonical::decode(
                &fs::read(fixture.disk.path().join("crdt.cbor")).unwrap(),
            )
            .unwrap();
        assert_eq!(compatible.hlc.replica(), old_replica);
        if leave {
            screen.state_mut().navigate_workspace(Route::Inbox {
                done: false,
                item: None,
            });
        }
        flow.disconnect();
        channels.closed.cancel();
        drop((flow, channels, host, registry, agents));
        let (reopened, live, _registry, _agents) = fixture.start();
        assert_ne!(reopened.replica_id(), old_replica);
        let (current_origin, _) =
            live.events_tx.enable_bundled_agent_form().unwrap();
        assert_eq!(current_origin, submitted.origin);
        let original =
            heiko_ui_client::operation::create::Frozen::decode(&canonical)
                .unwrap();
        assert_eq!(original, submitted.request);
        let lookup = session(&live, &submitted);
        let recovered =
            reopened.block_on(lookup.status(original.clone())).unwrap();
        assert_eq!(
            reopened.block_on(lookup.status(original)),
            Ok(recovered.clone())
        );
        let expected = if interrupt {
            Outcome::NeedsReview
        } else {
            Outcome::Created {
                repository: REPOSITORY.to_owned().try_into().unwrap(),
            }
        };
        assert_eq!(
            recovered,
            Status::Finished(Receipt {
                id,
                outcome: expected
            })
        );
        let Status::Finished(receipt) = recovered else {
            unreachable!()
        };
        let prior = Receipt {
            id: heiko_ui_client::operation::OperationId::new(),
            outcome: Outcome::Created {
                repository: REPOSITORY.to_owned().try_into().unwrap(),
            },
        };
        assert!(
            !screen
                .state_mut()
                .report_agent_form(submitted.mount, &prior)
        );
        conversation(&mut screen, false);
        assert!(!screen.state_mut().open_created_agent_chat());
        if chat_first {
            conversation(&mut screen, true);
            assert!(!screen.state_mut().open_created_agent_chat());
        }
        assert!(
            !other
                .state_mut()
                .report_agent_form(submitted.mount, &receipt)
        );
        assert_eq!(other.state().route_debug(), other_route);
        assert_eq!(
            screen
                .state_mut()
                .report_agent_form(submitted.mount, &receipt),
            !leave
        );
        if !chat_first {
            conversation(&mut screen, true);
        }
        assert_eq!(
            screen.state_mut().open_created_agent_chat(),
            !leave && !interrupt
        );
        if leave {
            assert!(screen.state().route_debug().starts_with("Inbox"));
        } else if interrupt {
            assert!(screen.state().route_debug().contains("new-agent"));
            assert!(
                screen.state_mut().take_agent_form_submissions().is_empty()
            );
        } else {
            assert_eq!(
                screen.state().route_debug(),
                format!("Run(RunId(\"{CHAT}\"))")
            );
        }
        assert!(!screen.state_mut().open_created_agent_chat());
        assert!(!other.state_mut().open_created_agent_chat());
        assert_eq!(other.state().route_debug(), other_route);
        fixture.assert_effects();
        live.closed.cancel();
    }
}
