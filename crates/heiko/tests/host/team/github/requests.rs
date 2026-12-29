//! Repository consent goes through Milo's Inbox and the local Git forge.
use std::{fs, path::PathBuf, time::Instant};

use heiko_agents::{NoticeId, NoticeKind, Overview};
use heiko_ai::message::{InputSource, Message};
use heiko_ui::host::HostChannels;
use heiko_ui_plugin::agents::work::{
    CheckoutListing,
    RepositoryAnswer,
    RepositoryDecision::{self, Allow, Decline},
    RepositoryPermission::Checkout,
    RepositoryRequest,
    RepositoryReview,
};
use heiko_ui_state::catalog::Repo;
use tempfile::TempDir;

use super::*;

struct Home {
    data: TempDir,
    bare: PathBuf,
    forge: Arc<FakeForge>,
}

impl Home {
    fn new() -> Self {
        let data = tempfile::tempdir().unwrap();
        let (bare, forge) = remote_repo(&data.path().join("forge"));
        Self { data, bare, forge }
    }

    fn start(&self) -> Inbox {
        self.open(Some(self.forge.clone()))
    }

    fn open(&self, forge: Option<Arc<FakeForge>>) -> Inbox {
        let model = ScriptedModel::new();
        let (mut host, events) = reopen(self.data.path(), model.clone());
        if let Some(forge) = forge {
            host = host.with_forge(forge);
        }
        let catalog = host.block_on(host.catalog());
        let team = catalog.plugin_data[NAME].get::<Overview>();
        let milo = match team.agent("milo") {
            Some(a) => a.id,
            None => register(&host, "milo"),
        };
        let (host, channels) = host.drive(events);
        Inbox {
            host,
            model,
            milo,
            channels,
        }
    }
}

struct Inbox {
    channels: HostChannels,
    host: Arc<Host>,
    model: ScriptedModel,
    milo: AgentId,
}

impl Drop for Inbox {
    fn drop(&mut self) {
        self.channels.closed.cancel();
    }
}

impl Inbox {
    fn repo(&self) -> Option<Repo> {
        let catalog = self.host.block_on(self.host.catalog());
        catalog.repo("widgets").cloned()
    }

    fn granted(&self) -> bool {
        let access = self.repo().unwrap().agent_access.unwrap();
        access.checkout_grant(self.milo).is_some()
    }

    fn request(&self) -> (NoticeId, RepositoryRequest) {
        let host = &self.host;
        let before = self.repo();
        let listing =
            before.as_ref().map_or(CheckoutListing::Unlisted, |repo| {
                repo.agent_access.as_ref().unwrap().listing(&repo.id)
            });
        let code = r#"
            local request = {repo="acme/widgets"}
            local pending = tools.agent_request_repository(request)
            assert(tools.agent_request_repository(request).id == pending.id)
            assert(#tools.agent_repositories({}).repositories == 0)
            return pending.id
        "#;
        let model = self
            .model
            .clone()
            .turn(|t| t.tool_call("codemode", json!({"code":code})))
            .turn(|t| t.text("Waiting for permission"));
        let immediate = json!({"act":"for","agent":self.milo,"operation":{"configure":{"field":"window_secs", "value":0}}});
        host.block_on(host.plugin_act(NAME, immediate)).unwrap();
        say(host, self.milo, "Start a report in acme/widgets");
        let inbox = host.block_on(host.history()).unwrap().remove(0).id;
        wait_until_done(host, &inbox);
        let catalog = host.block_on(host.catalog());
        assert_eq!(
            catalog.repo("widgets").map(|repo| &repo.agent_access),
            before.as_ref().map(|repo| &repo.agent_access)
        );
        let team = catalog.plugin_data[NAME].get::<Overview>();
        let agent = team.owner(self.milo.scope()).unwrap();
        let [notice] = agent.notices.as_slice() else {
            panic!("Expected one repository request");
        };
        let NoticeKind::Repository { request } = &notice.kind else {
            panic!("Expected a repository request");
        };
        assert_eq!(request.listing, listing);
        assert_tools_succeeded(&model, &notice.id.to_string());
        model.assert_exhausted();
        (notice.id, request.clone())
    }

    fn decide(
        &self,
        notice: NoticeId,
        decision: RepositoryDecision,
    ) -> anyhow::Result<()> {
        let act = json!({"act":"for","agent":self.milo,"operation":{"repository":{"notice":notice, "decision":decision}}});
        self.host.block_on(self.host.plugin_act(NAME, act))?;
        Ok(())
    }

    fn answer(
        &self,
        notice: NoticeId,
        decision: RepositoryDecision,
    ) -> serde_json::Value {
        self.model.clone().turn(|t| t.text("Understood"));
        self.deliver(notice, decision)
    }

    /// A decision alone wakes the Inbox. The first model call receives
    /// the answer, even when it immediately starts an independent change.
    fn deliver(
        &self,
        notice: NoticeId,
        decision: RepositoryDecision,
    ) -> serde_json::Value {
        let host = &self.host;
        let model = &self.model;
        let before = model.requests().len();
        self.decide(notice, decision).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while model.remaining() != 0 {
            assert!(Instant::now() < deadline, "Inbox never woke");
            std::thread::sleep(Duration::from_millis(10));
        }
        let history = host.block_on(host.history()).unwrap();
        let inbox = history.iter().find(|r| r.checkout.is_none()).unwrap();
        wait_until_done(host, &inbox.id);
        let requests = model.requests();
        let Some(Message::User(user)) = requests[before].transcript.last()
        else {
            panic!("Expected the agent to wake on an Inbox event");
        };
        let InputSource::Events(card) = &user.source else {
            panic!("Missing event provenance");
        };
        assert_eq!(card.count(), 1);
        assert_eq!(card.events[0].id, notice.to_string());
        assert_eq!(card.events[0].trigger, "repository");
        assert_eq!(card.events[0].kind, "answer");
        let input = user.content.text();
        let data: serde_json::Value =
            serde_json::from_str(input.lines().last().unwrap()).unwrap();
        assert_eq!(data["repo"], REPO_NAME);
        data
    }
}

#[test]
fn declining_a_repository_request_does_not_clone_or_grant_access() {
    let home = Home::new();
    let inbox = home.start();
    let (notice, _) = inbox.request();
    let event = inbox.answer(notice, Decline);
    assert_eq!(event["status"], "declined");
    assert!(event.get("repository").is_none());
    assert!(inbox.decide(notice, Allow).is_err());
    let host = &inbox.host;
    let model = inbox.model.clone()
        .turn(|t| t.tool_call("codemode", json!({"code": r#"
            assert(not pcall(tools.agent_request_repository, {repo="acme/widgets"}))
            return "Inbox only"
        "#})))
        .turn(|t| t.text("Ask in the Inbox"));
    let choice = ModelChoice::default();
    let start = host.start_as("Try again", &choice, inbox.milo, None, None);
    let direct = host.block_on(start).unwrap();
    wait_until_done(host, &direct.id);
    assert_tools_succeeded(&model, "Inbox only");
    assert!(inbox.repo().is_none());
    let github = home.data.path().join("repos/github");
    assert!(!github.join(REPO_NAME).exists());
}

#[test]
fn a_saved_request_grants_only_the_requesting_inbox_a_checkout_once() {
    let home = Home::new();
    // Only the persisted home and local remote outlive this host.
    let (notice, _) = home.start().request();
    let inbox = home.start();
    let host = &inbox.host;
    let milo = inbox.milo;
    let atlas = register(host, "atlas");
    let foreign = json!({"act":"for","agent":atlas,"operation":{"repository":{"notice":notice,"decision":"allow"}}});
    assert!(host.block_on(host.plugin_act(NAME, foreign)).is_err());
    let answer = json!({"act":"for","agent":milo,"operation":{"answer":{"notice":notice,"answer":"allow"}}});
    assert!(host.block_on(host.plugin_act(NAME, answer)).is_err());
    assert!(inbox.repo().is_none());
    let code = r#"
        local access = tools.agent_repositories({})
        local repo = access.repositories[1]
        assert(repo.repo == "acme/widgets")
        assert(not pcall(tools.agent_request_repository, {repo="Acme/Widgets"}))
        assert(#access.github == 0 and repo.publish == false and repo.merge == false)
        local issue = tools.issue_create({title="Report"}).issue
        local work = tools.agent_change({issue=issue.id, repository=repo.id})
        return work.repository
    "#;
    let model = inbox
        .model
        .clone()
        .turn(|t| t.tool_call("codemode", json!({"code":code})))
        .turn(|t| t.text("Done"))
        .turn(|t| t.text("Done"))
        .turn(|t| t.text("Reported to the Inbox"));
    let event = inbox.deliver(notice, Allow);
    assert_eq!(event["status"], "granted");
    let repo = inbox.repo().unwrap();
    assert_eq!(event["repository"]["id"], json!(repo.id));
    assert_eq!(event["repository"]["name"], repo.name);
    let access = repo.agent_access.as_ref().unwrap();
    assert!(access.checkout_grant(milo).is_some());
    assert!(access.checkout_grant(atlas).is_none());
    assert!(inbox.decide(notice, Allow).is_err());

    assert_tools_succeeded(&model, &repo.id.0);
    let history = host.block_on(host.history()).unwrap();
    let change = history.iter().find(|r| r.checkout.is_some()).unwrap();
    assert_eq!(change.owner, milo.scope());
    assert_eq!(change.checkout.as_ref(), Some(&repo.id));
    wait_until_done(host, &change.id);
    let calls = model.requests();
    let Some(Message::User(user)) = calls.last().unwrap().transcript.last()
    else {
        panic!("Expected the checkout result to wake Milo");
    };
    assert!(matches!(&user.source, InputSource::Events(card)
        if card.events.iter().any(|e| e.kind == "change" && e.id == format!("change:{}", change.id.0))));
    model.assert_exhausted();

    set_grant(host, &repo, milo, Checkout, false);
    assert!(inbox.decide(notice, Allow).is_err());
    assert!(!inbox.granted());
    host.block_on(host.remove_repo("widgets")).unwrap();
    assert!(inbox.decide(notice, Allow).is_err());
    assert!(!host.block_on(host.catalog()).is_listed("widgets"));
}

#[test]
fn approval_must_clone_a_fresh_checkout_and_can_retry_a_blocked_destination() {
    let home = Home::new();
    let inbox = home.start();
    let (notice, _) = inbox.request();
    let github = home.data.path().join("repos/github");
    let path = github.join(REPO_NAME);
    #[cfg(unix)]
    {
        let elsewhere = tempfile::tempdir().unwrap();
        fs::create_dir_all(&github).unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), github.join("acme"))
            .unwrap();
        assert!(inbox.decide(notice, Allow).is_err());
        assert!(!elsewhere.path().join("widgets").exists());
        fs::remove_file(github.join("acme")).unwrap();
    }
    fs::create_dir_all(&path).unwrap();
    // Even an empty folder cannot be used by a first-use approval.
    assert!(inbox.decide(notice, Allow).is_err());
    fs::remove_dir(&path).unwrap();
    assert!(inbox.repo().is_none());

    let event = inbox.answer(notice, Allow);
    assert_eq!(event["status"], "granted");
    let local = checkout(&inbox.host, "widgets");
    assert_eq!(
        local.blocking().trunk().unwrap(),
        bare_branch(&home.bare, "main")
    );
}

#[test]
fn an_interrupted_approval_finishes_from_its_receipt_after_a_restart() {
    let home = Home::new();
    let inbox = home.start();
    let (notice, request) = inbox.request();
    let milo = inbox.milo;
    let review = RepositoryReview {
        agent: milo,
        notice,
        request,
        decision: Allow,
    };
    // Stop after committing the checkout but before retiring the notice.
    let host = &inbox.host;
    let answer = host
        .block_on(host.conversations().review_repository(review))
        .unwrap();
    let RepositoryAnswer::Granted { repository, .. } = answer else {
        panic!("expected approval")
    };
    let access = inbox.repo().unwrap().agent_access.unwrap();
    assert!(access.approved(milo, notice));
    assert!(!access.approved(milo, NoticeId::allocate()));
    drop(inbox);

    // A conflicting tap recovers the existing receipt without a forge.
    let inbox = home.open(None);
    let event = inbox.answer(notice, Decline);
    assert_eq!(event["status"], "granted");
    assert_eq!(event["repository"]["id"], json!(repository.id));
    let current = inbox.repo().unwrap();
    assert_eq!(current.id, repository.id);
    assert_eq!(current.agent_access, Some(access));
    assert!(inbox.decide(notice, Allow).is_err());
}

#[test]
fn a_registered_checkout_needs_no_remote_and_consent_expires_on_revocation() {
    let home = Home::new();
    let repo = {
        let online = home.start();
        let host = &online.host;
        host.block_on(host.clone_from_forge(REPO_NAME)).unwrap()
    };
    // A signed-out forge cannot supply a remote, even for an existing clone.
    let offline = FakeForge::at(format!(
        "file://{}",
        home.data.path().join("forge").display()
    ));
    let inbox = home.open(Some(Arc::new(offline)));
    let (notice, _) = inbox.request();
    let event = inbox.answer(notice, Allow);
    assert_eq!(event["repository"]["id"], json!(repo.id));
    assert!(inbox.granted());
    let grant =
        |allow| set_grant(&inbox.host, &repo, inbox.milo, Checkout, allow);
    grant(false);

    // A newer decision in settings supersedes even an unanswered request.
    let (pending, _) = inbox.request();
    assert_ne!(pending, notice);
    grant(true);
    grant(false);
    assert!(inbox.decide(pending, Allow).is_err());
    assert!(!inbox.granted());
}

#[test]
fn a_pending_clone_request_cannot_grant_a_separately_added_checkout() {
    let home = Home::new();
    let inbox = home.start();
    let (notice, _) = inbox.request();
    let host = &inbox.host;
    let repo = host.block_on(host.clone_from_forge(REPO_NAME)).unwrap();
    assert!(inbox.decide(notice, Allow).is_err());
    let entry = inbox.repo().unwrap();
    assert_eq!(entry.id, repo.id);
    assert_eq!(entry.agent_access, repo.agent_access);
}
