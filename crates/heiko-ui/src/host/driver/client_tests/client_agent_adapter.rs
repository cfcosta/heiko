use heiko_agents::{Agents, clock::SystemClock, env::HostEnv};
use heiko_luau_plugins_host::{
    registry::{
        Registry as Plugins,
        agent_effects::creation_pin,
        client_authority::{Grant, Operation, Policy},
    },
    store::Stores,
};
use heiko_ui_client::{
    binding::MountId,
    operation::create::{
        Frozen as Create,
        Outcome,
        Receipt,
        RepositoryRef,
        Status,
    },
};
use heiko_ui_plugin::{
    Conversations,
    CreatedRepo,
    HostCx,
    RepoId,
    SavedSettings,
    Services,
    Turn,
};
use tokio::sync::Notify;

use super::*;
use crate::host::driver::LocalEffectSession;

#[derive(Default)]
struct Conversation {
    repos: Mutex<Vec<(RepoId, String)>>,
    turns: Mutex<Vec<Turn>>,
    first_turn: Notify,
    release_first_turn: Notify,
}

impl Conversations for Conversation {
    fn make_repo(
        &self,
        _: &str,
        _: &str,
    ) -> HostFuture<'_, anyhow::Result<()>> {
        panic!("legacy repository creation cannot prove an identity")
    }

    fn make_repo_with_identity(
        &self,
        kind: &str,
        name: &str,
    ) -> HostFuture<'_, anyhow::Result<CreatedRepo>> {
        assert_eq!(kind, heiko_agents::KIND);
        let mut repos = self.repos.lock().unwrap();
        let slot = repos.len();
        let id = RepoId(format!("repo-{slot}"));
        repos.push((id.clone(), name.to_owned()));
        Box::pin(async move {
            Ok(CreatedRepo {
                id,
                name: "same-agent".into(),
                project: format!("project-{slot}").as_str().into(),
            })
        })
    }

    fn chat_in(&self, repo: &RepoId) -> HostFuture<'_, anyhow::Result<String>> {
        let chat = format!("chat-{repo}");
        Box::pin(async move { Ok(chat) })
    }

    fn running(&self, _: &str) -> bool {
        false
    }

    fn turn(&self, turn: Turn) -> HostFuture<'_, anyhow::Result<()>> {
        Box::pin(async move {
            let hold = turn.run == "chat-repo-0";
            self.turns.lock().unwrap().push(turn);
            if hold {
                self.first_turn.notify_one();
                self.release_first_turn.notified().await;
            }
            Ok(())
        })
    }
}

struct Fixture {
    _directory: tempfile::TempDir,
    _agents: Agents,
    plugins: Plugins,
    host: Arc<Host>,
    origin: Origin,
    conversation: Arc<Conversation>,
    settings: SavedSettings,
}

impl Fixture {
    fn new() -> Self {
        let (_directory, host) = test_host();
        let root = _directory.path();
        let plugins =
            Plugins::at(root.join("plugins"), root.join("allowed.json"), || {})
                .with_stores(Arc::new(Stores::at(root.join("stores"))));
        let conversation = Arc::new(Conversation::default());
        let settings = SavedSettings::in_memory();
        let store =
            host.runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        let env = HostEnv::new(HostCx::new(
            store,
            host.runtime.handle().clone(),
            Services::default()
                .with(settings.clone())
                .with(conversation.clone() as Arc<dyn Conversations>),
            root.to_path_buf(),
            Vec::new(),
            Arc::new(|_| {}),
        ));
        let agents = Agents::at(
            root.join("agents"),
            root.join("agent-state"),
            Arc::new(env),
            Arc::new(SystemClock),
        );
        plugins.bind_agents(Arc::new(agents.downgrade()));
        let host = Arc::new(
            Arc::into_inner(host)
                .expect("unique test host")
                .with_service(plugins.client_service_port()),
        );
        let origin = Origin {
            host: host.replica_id().to_string(),
            principal: "owner".into(),
            package: PackageId::new("layout"),
        };
        let fixture = Self {
            _directory,
            _agents: agents,
            plugins,
            host,
            origin,
            conversation,
            settings,
        };
        fixture.allow(true);
        fixture
    }

    fn allow(&self, allowed: bool) {
        self.plugins.set_client_service_policy(Policy {
            host: self.origin.host.clone(),
            approved_clients: [(
                self.origin.principal.clone(),
                self.origin.package.clone(),
            )]
            .into(),
            grants: allowed
                .then(|| Grant {
                    principal: self.origin.principal.clone(),
                    caller: self.origin.package.clone(),
                    project: String::new(),
                    provider: creation_pin().provider.clone(),
                    service: creation_pin().name.clone(),
                    operation: Operation::Command("create".into()),
                })
                .into_iter()
                .collect(),
            ..Default::default()
        });
    }

    fn form(&self, window: u64) -> LocalEffectSession {
        let (tx, _) = mpsc::unbounded_channel();
        HostEventsTx {
            tx,
            host: Arc::downgrade(&self.host),
        }
        .effect_session(
            self.origin.clone(),
            Owner {
                window,
                package: self.origin.package.clone(),
                contribution: ContributionId::new("agent-form"),
                surface: "new-agent".into(),
                project: None,
            },
            MountId::allocate().unwrap(),
        )
    }
}

fn request(
    id: OperationId,
    purpose: &str,
    model: &str,
    servers: &[&str],
) -> Create {
    Create::submit(
        id,
        creation_pin(),
        "create",
        &[
            ("name".into(), json!("same-agent")),
            ("purpose".into(), json!(purpose)),
            ("model".into(), json!(model)),
            ("daily_cap".into(), json!("42")),
            ("servers".into(), json!(servers)),
        ]
        .into(),
        &SubmittedFields::new(),
    )
    .unwrap()
}

fn created(operation: &Create, repository: &str) -> Receipt {
    Receipt {
        id: operation.request().id,
        outcome: Outcome::Created {
            repository: RepositoryRef::try_from(repository.to_owned()).unwrap(),
        },
    }
}

#[test]
fn client_agent_adapter_reports_the_exact_operation_when_two_forms_finish_out_of_order()
 {
    let fixture = Fixture::new();
    let first =
        request(OperationId::new(), "first purpose", "first-model", &["git"]);
    let second = request(
        OperationId::new(),
        "second purpose",
        "second-model",
        &["docs", "issues"],
    );
    let form = fixture.form(1);
    let other = fixture.form(2);
    let first_ticket = form.review(first.clone()).unwrap().decision();
    let second_ticket = other.review(second.clone()).unwrap().decision();

    fixture.host.runtime.block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let initial = async {
                let receipt = form
                    .confirm_correlated(first_ticket, first.clone())
                    .await
                    .unwrap();
                assert_eq!(receipt, created(&first, "repo-0"));
            };
            let reversed = async {
                fixture.conversation.first_turn.notified().await;
                assert_eq!(
                    other.status(first.clone()).await,
                    Ok(Status::Pending)
                );
                let receipt = other
                    .confirm_correlated(second_ticket, second.clone())
                    .await
                    .unwrap();
                assert_eq!(receipt, created(&second, "repo-1"));
                assert_eq!(
                    other.status(first.clone()).await,
                    Ok(Status::Pending)
                );
                fixture.conversation.release_first_turn.notify_one();
            };
            tokio::join!(initial, reversed);
        })
        .await
        .expect("each admitted creation sent its first turn");

        form.disconnect();
        other.disconnect();
        let reopened = fixture.form(3);
        for (original, repo) in [(&first, "repo-0"), (&second, "repo-1")] {
            assert_eq!(
                reopened.status(original.clone()).await,
                Ok(Status::Finished(created(original, repo)))
            );
        }
        assert_eq!(
            reopened
                .status(request(
                    first.request().id,
                    "changed",
                    "first-model",
                    &["git"]
                ))
                .await,
            Err(Error::ChangedPayload)
        );
    });
    let repos = fixture.conversation.repos.lock().unwrap();
    assert_eq!(repos.len(), 2);
    assert_eq!(repos[0].1, repos[1].1);
    let turns = fixture.conversation.turns.lock().unwrap();
    assert_eq!(turns.len(), 2);
    for (slot, (model, purpose, servers)) in [
        ("first-model", "first purpose", "git"),
        ("second-model", "second purpose", "docs, issues"),
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(turns[slot].run, format!("chat-repo-{slot}"));
        assert_eq!(turns[slot].model, model);
        assert!(turns[slot].text.contains(purpose));
        assert!(
            turns[slot]
                .text
                .contains(&format!("start with: {servers}."))
        );
        let saved = fixture
            .settings
            .read(heiko_agents::NAME, Some(&format!("project-{slot}")))
            .unwrap();
        assert_eq!(saved["model"], model);
        assert_eq!(saved["daily_cap"], 42);
    }
}

#[test]
fn client_agent_adapter_rejects_revoked_and_offline_requests_and_quarantines_late_results()
 {
    let fixture = Fixture::new();
    let blocked = request(OperationId::new(), "blocked", "first-model", &[]);
    let first = request(OperationId::new(), "interrupted", "first-model", &[]);
    let retry = request(OperationId::new(), "retry", "second-model", &[]);
    let form = fixture.form(1);
    let offline = fixture.form(2);
    let ticket = form.review(blocked.clone()).unwrap().decision();
    let offline_ticket = offline.review(blocked.clone()).unwrap().decision();
    offline.disconnect();
    fixture.allow(false);

    fixture.host.runtime.block_on(async {
        assert_eq!(
            form.confirm_correlated(ticket, blocked.clone()).await,
            Err(Error::Denied)
        );
        assert_eq!(form.status(blocked.clone()).await, Err(Error::Denied));
        fixture.allow(true);
        assert_eq!(
            offline
                .confirm_correlated(offline_ticket, blocked.clone())
                .await,
            Err(Error::Invalid)
        );
        assert_eq!(
            offline.status(blocked.clone()).await,
            Err(Error::Unavailable)
        );
        assert_eq!(form.status(blocked).await, Ok(Status::Unknown));
        assert!(fixture.conversation.repos.lock().unwrap().is_empty());

        let ticket = form.review(first.clone()).unwrap().decision();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let interrupted = async {
                assert_eq!(
                    form.confirm_correlated(ticket, first.clone()).await,
                    Err(Error::Denied)
                );
            };
            let retry_after_disconnect = async {
                fixture.conversation.first_turn.notified().await;
                form.disconnect();
                fixture.allow(false);
                fixture.allow(true);
                let reopened = fixture.form(3);
                let ticket = reopened.review(retry.clone()).unwrap().decision();
                assert_eq!(
                    reopened.confirm_correlated(ticket, retry.clone()).await,
                    Ok(created(&retry, "repo-1"))
                );
                assert_eq!(
                    reopened.status(first.clone()).await,
                    Ok(Status::Pending)
                );
                fixture.conversation.release_first_turn.notify_one();
            };
            tokio::join!(interrupted, retry_after_disconnect);
        })
        .await
        .expect("only the admitted creations reach the backend");

        let reopened = fixture.form(4);
        assert_eq!(
            reopened.status(first.clone()).await,
            Ok(Status::Finished(Receipt {
                id: first.request().id,
                outcome: Outcome::NeedsReview
            }))
        );
        assert_eq!(
            reopened.status(retry.clone()).await,
            Ok(Status::Finished(created(&retry, "repo-1")))
        );
        let ticket = reopened.review(first.clone()).unwrap().decision();
        assert_eq!(
            reopened.confirm_correlated(ticket, first.clone()).await,
            Ok(Receipt {
                id: first.request().id,
                outcome: Outcome::NeedsReview
            })
        );
    });
    assert_eq!(fixture.conversation.repos.lock().unwrap().len(), 2);
    assert_eq!(fixture.conversation.turns.lock().unwrap().len(), 2);
}
