//! Exercise the full checkout lifecycle with a script or a live model.
//! Only the ignored test uses a plan. HEIKO_LIVE_CHATGPT_DIR points at a
//! read-only Heiko account store and HEIKO_LIVE_MODEL selects the model.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use heiko_agent::{agent::Agent, event::StopReason, limits::Limits};
use heiko_ai::{
    chatgpt::{AccountStatus, ChatGpt, PlanUsage, Store},
    client::OpenAi,
    message::Message,
};
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_plugin::{
    agents::work::{
        CheckoutListing,
        RepositoryPermission::{GithubMerge, GithubPublish},
    },
    vcs::Repository,
};
use heiko_ui_state::view::{Item, RunStatus};
use serde_json::json;

use super::{
    AgentId,
    NAME,
    github::{REPO_NAME, remote_repo},
    jj_repo,
};
use crate::common::{
    checkout,
    forge::bare_branch,
    host::{host_in, runtime},
    vcs_commit,
};

const TIMEOUT: Duration = Duration::from_secs(300);

async fn provider() -> OpenAi {
    let dir = std::env::var_os("HEIKO_LIVE_CHATGPT_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .expect("Set HEIKO_LIVE_CHATGPT_DIR to an absolute account directory");
    let store = Store::at(dir);
    let id = store
        .active_async()
        .await
        .expect("Cannot read active account selection")
        .expect("No active account");
    let account = store
        .load_async(&id)
        .await
        .expect("Cannot read active account");
    assert_eq!(
        account.status(),
        AccountStatus::SignedIn(PlanUsage::Enabled),
        "Plan inference must be enabled"
    );
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    assert!(
        !account
            .needs_refresh((now + TIMEOUT + Duration::from_secs(30)).as_secs()),
        "Refresh the sign-in before running this read-only test"
    );
    OpenAi::chatgpt(ChatGpt::new(store), id)
}

#[test]
#[ignore = "uses a real signed-in ChatGPT plan for an Inbox and local checkout"]
fn milo_commits_a_requested_change_and_reports_back_to_the_inbox() {
    let model = std::env::var("HEIKO_LIVE_MODEL")
        .unwrap_or_else(|_| heiko_agents::default_model());
    let rt = runtime();
    let agent = Agent::new(rt.block_on(provider()));
    exercise(rt, agent, &model, 10);
}

#[test]
fn one_approval_takes_a_fresh_inbox_through_to_a_local_commit() {
    let mut script = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode", json!({"code": r#"
            return tools.agent_request_repository({repo = "acme/widgets"})
        "#})))
        .turn(|t| t.text("Waiting for access"))
        .turn_for(|transcript, t| {
            let Some(Message::User(input)) = transcript.last() else {
                panic!("Expected an approval")
            };
            let grant: serde_json::Value =
                serde_json::from_str(input.content.text().lines().last().unwrap()).unwrap();
            assert_eq!(grant["status"], "granted");
            assert_eq!(grant["repo"], REPO_NAME);
            let code = format!(r#"
                local issue = tools.issue_create({{title="Add greeting.txt"}}).issue
                return tools.agent_change({{issue=issue.id, repository={}}})
            "#, grant["repository"]["id"]);
            t.tool_call("codemode", json!({"code": code}))
        });
    // The Inbox finishes dispatch while the checkout writes, commits and
    // reports. Either session can ask for the next response first.
    for _ in 0..4 {
        script = script.turn_for(|transcript, turn| match transcript.last() {
            Some(Message::User(_)) => turn.tool_call(
                "write",
                json!({"path":"greeting.txt", "content":"Hello from Milo\n"}),
            ),
            Some(Message::ToolResult(result))
                if result.tool_name == "write" =>
            {
                turn.tool_call("codemode", vcs_commit("docs: add a greeting"))
            }
            Some(Message::ToolResult(_)) => turn.text("Done"),
            _ => panic!("Unexpected step in the Inbox or checkout"),
        });
    }
    let script = script.turn(|t| t.text("Committed greeting.txt locally"));
    exercise(runtime(), Agent::new(script.clone()), "gpt-6.3-astra", 0);
    script.assert_exhausted();
}

fn exercise(
    rt: tokio::runtime::Runtime,
    agent: Agent,
    model: &str,
    window_secs: u64,
) {
    let data = tempfile::tempdir().unwrap();
    let agent = agent.name("coder").limits(
        Limits::default()
            .max_turns(16)
            .max_tokens(200_000)
            .timeout(Duration::from_secs(150)),
    );
    let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
    let (host, events) = host_in(data.path(), rt, store, agent);
    let remote = tempfile::tempdir().unwrap();
    let (bare, forge) = remote_repo(remote.path());
    let initial = bare_branch(&bare, "main");
    let host = host.with_forge(forge.clone());
    let create = json!({
        "act": "create", "name": "milo", "purpose": "Help me maintain my code.",
        "settings": {"model": model, "effort": "medium", "window_secs": window_secs}
    });
    let created = host
        .block_on(host.plugin_act(NAME, create))
        .unwrap()
        .unwrap();
    let milo: AgentId = serde_json::from_value(created["id"].clone()).unwrap();
    let (host, channels) = host.drive(events);
    let _stop = channels.closed.clone().drop_guard();
    let request = format!(
        "In the GitHub repository {REPO_NAME}, add greeting.txt containing exactly \
         one line, \"Hello from Milo\" without the quotes, with a final newline. \
         Ask me for access if you need it, then commit locally and report back \
         here when done. Do not publish."
    );
    let settled = async || {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let runs = host.history().await.unwrap();
            if runs.is_empty()
                || runs.iter().any(|r| {
                    host.is_running(&r.id)
                        || matches!(r.status, RunStatus::Interrupted)
                })
            {
                continue;
            }
            assert!(runs.iter().all(|run| run.owner == milo.scope()));
            assert!(
                runs.iter().all(|run| run.model == model),
                "Wrong plan model"
            );
            assert!(
                runs.iter().all(|r| matches!(
                    r.status,
                    RunStatus::Finished(StopReason::Stop)
                )),
                "A model turn failed or reached a limit"
            );
            return runs;
        }
    };
    let exercise = async {
        let say = json!({"act":"for","agent":milo,"operation":{"say":request}});
        assert!(
            host.plugin_act(NAME, say).await.is_ok(),
            "Inbox refused the request"
        );
        let before = settled().await;
        assert_eq!(
            before.len(),
            1,
            "Expected only Milo's Inbox before consent"
        );
        assert!(before[0].checkout.is_none());
        let catalog = host.catalog().await;
        assert!(catalog.listed().next().is_none());
        assert!(!data.path().join("repos/github").join(REPO_NAME).exists());
        let team = catalog.plugin_data[NAME].get::<heiko_agents::Overview>();
        let [notice] = team.owner(milo.scope()).unwrap().notices.as_slice()
        else {
            panic!("Expected one repository request from Milo");
        };
        let heiko_agents::NoticeKind::Repository { request } = &notice.kind
        else {
            panic!("Expected a repository request");
        };
        assert_eq!(request.repo.as_str(), REPO_NAME);
        assert_eq!(request.listing, CheckoutListing::Unlisted);
        assert!(request.via.is_none());
        let allow = json!({"act":"for","agent":milo,"operation":{"repository":{"notice":notice.id,"decision":"allow"}}});
        host.plugin_act(NAME, allow).await.unwrap();
        let catalog = host.catalog().await;
        let repo = catalog.repo("widgets").unwrap();
        let access = repo.agent_access.as_ref().unwrap();
        assert!(access.checkout_grant(milo).is_some());
        assert!(catalog.github_reads.repos(milo).next().is_none());
        for permission in [GithubPublish, GithubMerge] {
            assert!(access.grant(milo, permission).is_none());
        }
        let answer = notice.id.to_string();
        loop {
            let runs = settled().await;
            let inbox = runs.iter().find(|r| r.checkout.is_none()).unwrap();
            assert_eq!(inbox.id, before[0].id);
            let Some(reply) = inbox.items.iter().find_map(|item| {
                let Item::Events(card) = item else {
                    return None;
                };
                card.events
                    .iter()
                    .find(|e| e.trigger == "repository" && e.id == answer)
            }) else {
                continue;
            };
            assert_eq!(reply.kind, heiko_ai::message::EventKind::Answer);
            assert_eq!(runs.len(), 2, "Expected an Inbox and one checkout");
            let change = runs
                .iter()
                .find(|r| r.checkout.as_ref() == Some(&repo.id))
                .unwrap();
            let event = format!("change:{}", change.id.0);
            let Some(at) = inbox.items.iter().position(|item| {
                let Item::Events(card) = item else {
                    return false;
                };
                card.events.iter().any(|e| {
                    e.kind == heiko_ai::message::EventKind::Change
                        && e.id == event
                })
            }) else {
                continue;
            };
            let replied = inbox.items[at + 1..].iter().any(|item| {
                matches!(item, Item::Text(text) if !text.trim().is_empty())
            });
            assert!(replied, "No Inbox reply after checkout completion");
            assert_ne!(inbox.id, change.id);
            assert!(host.issue_head_of(&inbox.id).await.unwrap().is_none());
            let issue = host
                .issue_head_of(&change.id)
                .await
                .unwrap()
                .expect("Missing local issue");
            assert!(issue.runs.contains(&change.id));
            let dir = host.workspace(&change.id).await.unwrap();
            let contents = tokio::fs::read(dir.join("greeting.txt"))
                .await
                .expect("Missing greeting.txt");
            assert!(contents == b"Hello from Milo\n", "Incorrect greeting.txt");
            let checkout = jj_repo(checkout(&host, &repo.name));
            assert!(
                checkout.change_tip(&change.id).await.unwrap().is_some(),
                "Missing local commit"
            );
            assert!(
                !checkout.has_local_edits(&change.id).await.unwrap(),
                "Uncommitted edits"
            );
            break;
        }
    };
    host.block_on(async {
        tokio::time::timeout(TIMEOUT, exercise)
            .await
            .expect("Timed out waiting for Milo's checkout and Inbox reply");
    });
    assert_eq!(bare_branch(&bare, "main"), initial);
    assert!(forge.pulls().is_empty());
}
