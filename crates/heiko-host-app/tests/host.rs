//! Run sessions on the host, fold live updates and reopen stored history.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::{path::Path, time::Duration};

use heiko_agent::{
    agent::Agent,
    event::{RunEvent, StopReason},
    tool::RunId,
};
use heiko_cli_agent::process::CliSearchPath;
use heiko_testing::{git::git, scripted::ScriptedModel};
use heiko_ui::{
    accounts::Credentials,
    host::{Host, HostConfig},
};
use heiko_ui_plugin::RepoId;
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    view::{Item, RunStatus},
};
use heiko_vcs::{Checkout, Identity};

use crate::common::{
    self,
    LuauSettings as _,
    forge::FakeForge,
    host::{
        REPO,
        WAIT,
        checkout_of,
        checkout_with_readme,
        finish_run,
        fresh_checkout,
        fresh_repo_list,
        host,
        host_config,
        host_of,
        host_on,
        host_over,
        host_with_clis,
        host_with_store,
        jj_repo,
        own_dir,
        runtime,
        top_level,
        until_end,
        wait_until_done,
    },
    vcs_commit,
};

fn write_x(path: &str) -> serde_json::Value {
    serde_json::json!({ "path": path, "content": "x\n" })
}

#[test]
fn sessions_share_neither_their_conversations_nor_their_edits() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("first"))
        .turn(|t| t.text("hello back"))
        .turn(|t| t.text("second"))
        .turn(|t| {
            t.tool_call(
                "write",
                serde_json::json!({ "path": "a.txt", "content": "a.txt\n" }),
            )
        })
        .turn(|t| t.tool_call("codemode", vcs_commit("feat: a")))
        .turn(|t| t.text("wrote a"));
    let (host, mut events) = host(llm.clone());
    let first = host
        .block_on(host.start("one", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &first.id);

    host.block_on(host.resume(
        &first.id,
        "hello first",
        &ModelChoice::default(),
    ))
    .unwrap();
    finish_run(&host, &mut events, &first.id);
    let second = host
        .block_on(host.start("two", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &second.id);
    let asked = llm.requests().pop().unwrap();
    assert!(
        !format!("{:?}", asked.transcript).contains("hello first"),
        "a session leaked the previous conversation"
    );
    let third = host
        .block_on(host.start("three", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &third.id);
    let checkout = common::checkout(&host, REPO);
    let trunk = checkout.blocking().trunk().unwrap();
    assert_eq!(checkout.blocking().file_at(&trunk, "a.txt").unwrap(), None);
    // Nothing made a run of its own for the repository.
    let listed = host.block_on(host.history()).unwrap();
    assert_eq!(listed.len(), 3, "{listed:?}");
    llm.assert_exhausted();
}

/// A run shows its prompt's first line until a model writes its title;
/// a written title comes back with history.
#[test]
fn written_titles_come_back_in_history() {
    let llm = ScriptedModel::new().turn(|t| t.text("Hello from heiko"));
    let data = tempfile::tempdir().unwrap();
    let db = data.path().join("runs.db");
    // A clone of its own: `checkout_of` makes it a Git repository.
    let clone = tempfile::tempdir().unwrap();
    let (host, mut events) = host_with_store(llm, clone.path(), &db);
    let view = host
        .block_on(host.start(
            "Say hello\nto everyone",
            &ModelChoice::default(),
            REPO,
        ))
        .unwrap();
    assert_eq!(view.title, "Say hello");
    finish_run(&host, &mut events, &view.id);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let store = heiko_store_sqlite::open(&db).await.unwrap();
            store.set_title(&view.id.0, "Greet everyone").await.unwrap();
        });
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history[0].title, "Greet everyone");
}

/// A run read back from history shows the plan it showed live: its
/// model, effort, access and workspace, and the workspace's line.
#[test]
fn a_stored_run_shows_the_plan_it_ran_with() {
    let llm = ScriptedModel::new().turn(|t| t.text("done"));
    let (host, mut events) = host(llm);
    let live = host
        .block_on(host.start("Look around", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &live.id);
    let history = host.block_on(host.history()).unwrap();
    let stored = history.iter().find(|view| view.id == live.id).unwrap();
    assert_eq!(stored.plan, live.plan);
    assert!(
        stored
            .plan
            .iter()
            .any(|field| field.name == "workspace" && !field.value.is_empty())
    );
    let workspace = |view: &heiko_ui_state::view::RunView| {
        view.plugins.iter().any(|status| status.name == "workspace")
    };
    assert_eq!(workspace(stored), workspace(&live));
}

#[test]
fn an_empty_chat_remembers_the_plan_of_its_latest_accepted_message() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("one"))
        .turn(|t| t.text("two"));
    let (host, mut events) = host(llm);
    let chat = host.block_on(host.new_conversation(REPO)).unwrap();
    for effort in [
        Effort::Auto,
        Effort::Exact(heiko_ai::responses::request::ReasoningEffort::High),
    ] {
        let choice = ModelChoice::new("gpt-5.5", effort);
        host.block_on(host.resume(&chat.id, "continue", &choice))
            .unwrap();
        finish_run(&host, &mut events, &chat.id);
        let stored = host
            .block_on(host.history())
            .unwrap()
            .into_iter()
            .find(|view| view.id == chat.id)
            .unwrap();
        let field = |name| {
            &stored
                .plan
                .iter()
                .find(|field| field.name == name)
                .unwrap()
                .value
        };
        assert_eq!(field("model"), &choice.model);
        assert_eq!(field("reasoning"), effort.label());
        assert!(!field("workspace").is_empty());
    }
}

/// A PNG of `n`×1 pixels: a different image for each `n`.
fn png(n: u32) -> heiko_ai::message::ImageContent {
    use base64::Engine as _;
    let mut bytes = Vec::new();
    image::RgbImage::new(n, 1)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    heiko_ai::message::ImageContent {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
        mime_type: "image/png".into(),
    }
}

/// Images the person sends go to the model with the message, show in
/// the run's view by reference, and the host gives their bytes back:
/// kept, or found again in the run's messages once the kept file is
/// gone. A steered message's images go with it; history shows them all.
#[test]
fn images_go_to_the_model_and_come_back_by_reference() {
    use heiko_agent::agent::Prompt;
    use heiko_ui_state::view::Picture;
    let llm = ScriptedModel::new()
        .turn(|t| t.text("A red square."))
        .turn(|t| t.text("And a wider one."));
    let (host, mut events) = host(llm.clone());
    let (first, second) = (png(3), png(5));
    let mut view = host
        .block_on(host.start(
            Prompt::new("what is this?").images(vec![first.clone()]),
            &ModelChoice::default(),
            REPO,
        ))
        .unwrap();
    let picture = Picture::of(&first);
    assert_eq!(
        view.items[..2],
        [
            Item::User("what is this?".into()),
            Item::Pictures(vec![picture.clone()]),
        ]
    );
    for event in until_end(&mut events) {
        view.apply(&event);
    }
    wait_until_done(&host, &view.id);
    // The reply streamed into the run's view.
    assert_eq!(view.status, RunStatus::Finished(StopReason::Stop));
    assert_eq!(view.last_text(), Some("A red square."));
    let sent = serde_json::to_string(&llm.requests()[0].transcript).unwrap();
    assert!(sent.contains(&first.data), "the model got the image");
    let first_bytes = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(&first.data)
            .unwrap()
    };
    assert_eq!(
        host.block_on(host.picture(&view.id, &picture)).unwrap(),
        first_bytes
    );

    // A finished chat goes on with the next message, images and all.
    host.block_on(host.resume(
        &view.id,
        Prompt::new("and this?").images(vec![second.clone()]),
        &ModelChoice::default(),
    ))
    .unwrap();
    finish_run(&host, &mut events, &view.id);
    let sent = serde_json::to_string(&llm.requests()[1].transcript).unwrap();
    assert!(sent.contains(&second.data));

    // History shows each message's pictures under it.
    let history = host.block_on(host.history()).unwrap();
    let stored = history.iter().find(|run| run.id == view.id).unwrap();
    let pictures: Vec<&Item> = stored
        .items
        .iter()
        .filter(|item| matches!(item, Item::Pictures(_)))
        .collect();
    assert_eq!(
        pictures,
        [
            &Item::Pictures(vec![picture.clone()]),
            &Item::Pictures(vec![Picture::of(&second)]),
        ]
    );

    // The kept file gone, the run's messages still hold it.
    let kept = host.uploads_dir().join(&picture.key);
    assert!(kept.exists(), "the image was kept");
    std::fs::remove_file(&kept).unwrap();
    let expected_bytes = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(&first.data)
            .unwrap()
    };
    assert_eq!(
        host.block_on(host.picture(&view.id, &picture)).unwrap(),
        expected_bytes
    );
    assert!(kept.exists(), "and it is kept again");
    // A key that is no image's is refused, and so is one the run lacks.
    let wrong = Picture {
        key: "../runs.db".into(),
        mime: "image/png".into(),
    };
    assert!(host.block_on(host.picture(&view.id, &wrong)).is_err());
    let other = Picture::of(&png(9));
    assert!(host.block_on(host.picture(&view.id, &other)).is_err());
}

/// A message steered into a live run goes with its images: the model's
/// next request has them, and the host gives the message back, images
/// and all, as the run reads it.
#[test]
fn a_steered_message_goes_with_its_images() {
    use heiko_ui::host::HostOut;
    use heiko_ui_state::{
        HostCommand,
        RequestId,
        WorkspaceEvent,
        update::HostUpdate,
    };
    let llm = ScriptedModel::new()
        .turn(|t| t.text("Looking.").delay(Duration::from_millis(300)))
        .turn(|t| t.text("Seen."));
    let (host, events) = host(llm.clone());
    let view = host
        .block_on(host.start("look at the logs", &ModelChoice::default(), REPO))
        .unwrap();
    host.take_unshown(&view.id);
    let shot = png(7);
    let request = RequestId::fresh();
    let (host, mut channels) = host.drive(events);
    channels
        .events_tx
        .send(WorkspaceEvent::Command(HostCommand::Say {
            run: view.id.clone(),
            text: "this one".into(),
            images: vec![shot.clone()],
            request,
            model: ModelChoice::default(),
            class_a: None,
        }));
    let pictures = host.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut queued = false;
            let mut read = false;
            loop {
                match channels
                    .updates_rx
                    .recv()
                    .await
                    .expect("host disconnected")
                    .0
                {
                    HostOut::Update(HostUpdate::Steered {
                        run,
                        request: id,
                        ..
                    }) if run == view.id => {
                        assert_eq!(id, request);
                        queued = true;
                    }
                    HostOut::Streamed(RunEvent::Steered {
                        run,
                        text,
                        request: id,
                        ..
                    }) if run == view.id => {
                        assert!(queued);
                        assert_eq!(id, Some(request));
                        assert_eq!(text, "this one");
                        read = true;
                    }
                    HostOut::Update(HostUpdate::Pictures { run, pictures })
                        if run == view.id =>
                    {
                        assert!(
                            read,
                            "images must follow the matching message"
                        );
                        break pictures;
                    }
                    HostOut::Streamed(RunEvent::RunEnd { .. }) => {
                        panic!("run ended without sending the picture")
                    }
                    _ => {}
                }
            }
        })
        .await
        .unwrap()
    });
    assert_eq!(pictures, [heiko_ui_state::view::Picture::of(&shot)]);
    wait_until_done(&host, &view.id);
    let sent = serde_json::to_string(&llm.requests()[1].transcript).unwrap();
    assert!(sent.contains(&shot.data));
}

#[test]
fn a_run_can_be_cancelled_from_the_ui() {
    // A response that takes 30 s to start: cancelled long before.
    let llm = ScriptedModel::new()
        .turn(|t| t.delay(Duration::from_secs(30)).text("too late"));
    let (host, mut events) = host(llm);
    let view = host
        .block_on(host.start("wait", &ModelChoice::default(), REPO))
        .unwrap();
    let deadline = std::time::Instant::now() + WAIT;
    while !host.is_running(&view.id) {
        assert!(
            std::time::Instant::now() < deadline,
            "run never became active"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(host.is_running(&view.id));
    host.cancel(&view.id);
    let ends: Vec<StopReason> = until_end(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            RunEvent::RunEnd { stop, .. } => Some(stop),
            _ => None,
        })
        .collect();
    assert_eq!(ends, [StopReason::Cancelled]);
}

#[test]
fn an_unread_background_result_cannot_silence_a_person() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi"))
        .turn(|t| t.text("noted"));
    let (host, mut events) = host(llm);
    let run = top_level(&host, "hello");
    finish_run(&host, &mut events, &run);

    // The process exited, but its steering input never reached the model.
    let words = "Process 3 ended";
    let end = heiko_ui_plugin::LaterEnd {
        call: "bg".into(),
        details: serde_json::json!({"exit": 0}),
    };
    host.block_on(host.record_call_end(&run, &end)).unwrap();
    host.block_on(host.resume(&run, words, &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &run);

    let history = host.block_on(host.history()).unwrap();
    let view = history.iter().find(|view| view.id == run).unwrap();
    assert!(
        view.items
            .iter()
            .any(|item| matches!(item, Item::User(text) if text == words)),
        "the person's message vanished: {:?}",
        view.items
    );
}

/// A message heiko started a turn with (a report, an agent's events) is
/// heiko's in the stored run too, not the person's: reloaded, it reads as
/// it did live.
#[test]
fn heiko_s_message_is_heiko_s_in_a_stored_run() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi"))
        .turn(|t| t.text("noted"))
        .turn(|t| t.text("again"));
    let (host, mut events) = host(llm);
    let main = top_level(&host, "hello");
    finish_run(&host, &mut events, &main);
    let report = "Two chats landed on main.";
    host.block_on(host.resume_by_heiko(&main, report, &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &main);
    // The person's words, even the same ones, stay theirs.
    host.block_on(host.resume(&main, report, &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &main);

    let history = host.block_on(host.history()).unwrap();
    let stored = history.iter().find(|view| view.id == main).unwrap();
    let said: Vec<(bool, &str)> = stored
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => Some((false, text.as_str())),
            Item::Heiko(text) => Some((true, text.as_str())),
            _ => None,
        })
        .collect();
    assert_eq!(said, [(false, "hello"), (true, report), (false, report)]);
}

/// Two resumes of an idle chat at once, a person's message and heiko's
/// (a plugin's turn): one starts its turn, the other is refused, and the
/// chat runs until that one turn ends.
#[test]
fn two_resumes_of_an_idle_chat_start_one_turn() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi"))
        .turn(|t| t.text("one").stall(Duration::from_millis(300)))
        .turn(|t| t.text("two").stall(Duration::from_millis(300)));
    let (host, mut events) = host(llm.clone());
    let main = top_level(&host, "hello");
    finish_run(&host, &mut events, &main);

    let choice = ModelChoice::default();
    let (person, heiko) = host.block_on(async {
        tokio::join!(
            host.resume(&main, "from the person", &choice),
            host.resume_by_heiko(&main, "from heiko", &choice),
        )
    });
    assert!(
        person.is_ok() != heiko.is_ok(),
        "{person:?} and {heiko:?}: exactly one starts"
    );
    assert!(host.is_running(&main));
    finish_run(&host, &mut events, &main);
    assert_eq!(llm.requests().len(), 2, "one turn after the first");
}

#[test]
fn a_personal_chat_continues_without_a_repository() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hi"))
        .turn(|t| t.text("again"));
    let (host, mut events) = host(llm.clone());
    let owner = heiko_ui_plugin::OwnerId::Personal;
    let view = host
        .block_on(host.start_scoped(
            "hello",
            &ModelChoice::default(),
            &owner,
            None,
            None,
        ))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    host.block_on(host.resume(&view.id, "and more", &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    llm.assert_exhausted();
    let history = host.block_on(host.history()).unwrap();
    let stored = history.iter().find(|run| run.id == view.id).unwrap();
    assert_eq!(stored.owner, owner);
    assert!(stored.checkout.is_none());
    assert!(stored.items.contains(&Item::User("and more".into())));
}

#[test]
fn runs_come_back_under_their_repository() {
    let other = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| t.text("one"))
        .turn(|t| t.text("two"));
    let (host, mut events) = host(llm);
    let host = host
        .with_repository("other", jj_repo(checkout_of(other.path())))
        .unwrap();

    let here = host
        .block_on(host.start("in the first", &ModelChoice::default(), REPO))
        .unwrap();
    assert_eq!(home_of(&host, &here), REPO);
    finish_run(&host, &mut events, &here.id);
    let there = host
        .block_on(host.start("in the other", &ModelChoice::default(), "other"))
        .unwrap();
    assert_eq!(home_of(&host, &there), "other");
    assert_eq!(here.owner, heiko_ui_plugin::OwnerId::Personal);
    assert_eq!(here.owner, there.owner);
    assert_ne!(here.checkout, there.checkout);
    finish_run(&host, &mut events, &there.id);

    let history = host.block_on(host.history()).unwrap();
    let repo_of = |id| {
        history
            .iter()
            .find(|view| view.id == id)
            .map(|view| (home_of(&host, view), view.owner))
            .unwrap()
    };
    assert_eq!(repo_of(here.id.clone()), (REPO.to_owned(), here.owner));
    assert_eq!(repo_of(there.id.clone()), ("other".to_owned(), there.owner));
    // A repository that is not listed runs nothing.
    assert!(
        host.block_on(host.start("nowhere", &ModelChoice::default(), "none"))
            .is_err()
    );
}

/// The name of the repository `view` is at home in, as `host` lists it.
fn home_of(host: &Host, view: &heiko_ui_state::view::RunView) -> String {
    let catalog = host.block_on(host.catalog());
    let home = view.checkout.as_ref().expect("a run has a home");
    catalog.repo_by_id(home).expect("listed").name.clone()
}

/// What GitHub would serve for `full_name`: a repository with one
/// commit at `owner/name.git` under `remote`.
fn served(remote: &Path, full_name: &str) -> std::path::PathBuf {
    let src = remote.join(format!("{full_name}.git"));
    std::fs::create_dir_all(&src).unwrap();
    git(&src, &["init", "--quiet"]);
    std::fs::write(src.join("README.md"), "hello\n").unwrap();
    git(&src, &["add", "README.md"]);
    git(&src, &["commit", "--quiet", "-m", "first"]);
    src
}

/// `host`, signed in to GitHub and reaching it at `remote`.
fn on_github(host: Host, remote: &Path) -> Host {
    let web = format!("file://{}", remote.display());
    let forge = FakeForge::at(web).signed_in("cfcosta");
    host.with_forge(std::sync::Arc::new(forge))
}

#[test]
fn invalid_settings_and_catalogs_do_not_reopen_as_editable_defaults() {
    let data = tempfile::tempdir().unwrap();
    let config = config_on(data.path());
    let crdt = data.path().join("crdt.cbor");
    let ui = data.path().join("ui.json");
    let bad_owner = serde_json::json!({
        "models": heiko_ui_state::models::ModelSettings::default(),
        "plugins": { "defaults": {}, "overrides": {"missing-owner":{}} },
    })
    .to_string();
    for (path, malformed) in [
        (&ui, "malformed UI preferences"),
        (&crdt, "unsupported sync state"),
        (&config.repository_list, r#"[{"id":"not a checkout"}]"#),
        (&config.settings, bad_owner.as_str()),
    ] {
        let rejected = || {
            let error = Host::new(config.clone())
                .err()
                .expect("invalid configuration must stop startup");
            assert!(
                error.to_string().contains(path.to_str().unwrap()),
                "{error:#}"
            );
            assert!(
                !config.store.exists(),
                "opening a store before configuration was accepted"
            );
        };
        std::fs::write(path, malformed).unwrap();
        rejected();
        assert_eq!(std::fs::read_to_string(path).unwrap(), malformed);
        std::fs::remove_file(path).unwrap();
        std::fs::create_dir(path).unwrap();
        rejected();
        std::fs::remove_dir(path).unwrap();
    }
}

#[test]
fn a_failed_catalog_save_never_lists_a_clone_and_a_retry_keeps_the_checkout() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    served(remote.path(), "example/lib");
    let config = config_on(data.path());
    let path = config.repository_list.clone();
    let (host, _events) = Host::new(config).unwrap();
    let host = on_github(host, remote.path());
    // Deny the atomic write by obstructing the catalog path inside the fixture.
    if path.is_file() {
        std::fs::rename(&path, data.path().join("initial.json")).unwrap();
    }
    std::fs::create_dir(&path).unwrap();
    let error = host
        .block_on(host.clone_from_forge("example/lib"))
        .unwrap_err();
    let catalog = host.block_on(host.catalog());
    assert!(
        !catalog.listed().any(|repo| repo.name == "lib"),
        "failed import was visible after {error:#}"
    );
    std::fs::remove_dir(&path).unwrap();
    drop(remote);
    let added = host.block_on(host.clone_from_forge("example/lib")).unwrap();
    drop(host);
    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let catalog = host.block_on(host.catalog());
    assert_eq!(
        catalog.listed().map(|r| &r.id).collect::<Vec<_>>(),
        [&added.id]
    );
}

#[test]
fn concurrent_acquisitions_of_one_clone_share_one_listing() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    served(remote.path(), "example/lib");
    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    let (one, two) = host.block_on(async {
        tokio::join!(
            host.clone_from_forge("example/lib"),
            host.clone_from_forge("example/lib")
        )
    });
    let id = one.unwrap().id;
    assert_eq!(two.unwrap().id, id);
    let catalog = host.block_on(host.catalog());
    assert_eq!(catalog.listed().map(|r| &r.id).collect::<Vec<_>>(), [&id]);
}

#[test]
fn repositories_are_listed_and_remembered() {
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    served(remote.path(), "a/proj");
    served(remote.path(), "b/proj");
    let names = |host: &Host| -> Vec<String> {
        host.block_on(host.catalog())
            .repos
            .iter()
            .map(|repo| repo.name.clone())
            .collect()
    };
    // Hidden checkouts and plugin sources stay out of the picker.
    let shown = |host: &Host| -> Vec<String> {
        let catalog = host.block_on(host.catalog());
        catalog.listed().map(|repo| repo.name.clone()).collect()
    };

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    // Nothing is listed until it is cloned but heiko's own plugins: not
    // even the directory heiko started in.
    assert_eq!(names(&host), ["heiko-plugins"]);
    // heiko's own, which the sidebar leaves out.
    assert_eq!(
        host.block_on(host.catalog()).repos[0].kind,
        Some(heiko_luau_plugins::KIND.to_owned())
    );
    // Two repositories with one name get two names.
    assert_eq!(
        host.block_on(host.clone_from_forge("a/proj")).unwrap().name,
        "proj"
    );
    assert_eq!(
        host.block_on(host.clone_from_forge("b/proj")).unwrap().name,
        "proj-2"
    );
    // Cloning one again keeps its name.
    assert_eq!(
        host.block_on(host.clone_from_forge("a/proj")).unwrap().name,
        "proj"
    );
    assert!(host.block_on(host.clone_from_forge("c/missing")).is_err());
    let personal_only = |host: &Host| {
        let catalog = host.block_on(host.catalog());
        assert!(
            catalog
                .owners()
                .map(|(id, _)| id)
                .eq([heiko_ui_plugin::OwnerId::Personal])
        );
    };
    personal_only(&host);
    assert_eq!(names(&host), ["heiko-plugins", "proj", "proj-2"]);
    drop(host);

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    assert_eq!(names(&host), ["heiko-plugins", "proj", "proj-2"]);
    personal_only(&host);
    host.block_on(host.remove_repo("proj")).unwrap();
    assert_eq!(names(&host), ["heiko-plugins", "proj", "proj-2"]);
    assert_eq!(shown(&host), ["proj-2"]);
    // Closed conversations are remembered too, until opened again.
    let (first, second) = (
        heiko_agent::tool::RunId("a".into()),
        heiko_agent::tool::RunId("b".into()),
    );
    let path = config_on(data.path()).repository_list;
    let before = std::fs::read(&path).unwrap();
    host.mark_closed_crdt(&first, true, None);
    host.mark_closed_crdt(&second, true, None);
    host.mark_closed_crdt(&second, false, None);
    host.block_on(host.save_crdt()).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), before);
    drop(host);

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    assert_eq!(shown(&host), ["proj-2"]);
    let crdt = host.crdt_state();
    assert_eq!(crdt.is_closed(&first), Some(true));
    assert_eq!(crdt.is_closed(&second), Some(false));
    assert_eq!(
        host.block_on(host.clone_from_forge("a/proj")).unwrap().name,
        "proj"
    );
    assert_eq!(shown(&host), ["proj", "proj-2"]);
    personal_only(&host);
}

/// A repository gets its id once, as it is listed, and keeps it: the
/// catalog and plugins see the same one, a reload brings it back, and
/// cloning it again after it was removed lists it under it. The catalog keeps
/// the forge identity and plugins see the main workspace.
#[test]
fn a_listed_repository_keeps_its_id() {
    // Every plugin's host half, as the app has them: heiko.forge is
    // heiko-luau-plugins' (heiko-github is a Luau plugin), there as heiko
    // starts and lists what it cloned, before the test's own forge.
    heiko_host_app::install();
    let data = tempfile::tempdir().unwrap();
    let remote = tempfile::tempdir().unwrap();
    served(remote.path(), "a/proj");
    served(remote.path(), "b/proj");
    let ids = |host: &Host| -> Vec<(String, RepoId)> {
        host.block_on(host.catalog())
            .repos
            .iter()
            .map(|repo| (repo.name.clone(), repo.id.clone()))
            .collect()
    };

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    let a = host.block_on(host.clone_from_forge("a/proj")).unwrap();
    let b = host.block_on(host.clone_from_forge("b/proj")).unwrap();
    assert_ne!(a.id, b.id, "two repositories, two ids");
    assert!(!a.id.0.is_empty());
    let listed = ids(&host);
    assert_eq!(listed.len(), 3, "with heiko's own: {listed:?}");
    let unique: std::collections::BTreeSet<&RepoId> =
        listed.iter().map(|(_, id)| id).collect();
    assert_eq!(unique.len(), 3, "{listed:?}");
    let ctx = host.repo("proj").unwrap();
    assert_eq!(ctx.id, a.id);
    assert_eq!(
        a.origin.as_ref().map(|source| source.remote.as_str()),
        Some("a/proj")
    );
    assert_eq!(ctx.checkout, ctx.dir.join("main"));
    assert!(ctx.checkout.join(".jj").is_dir());
    assert_eq!(ctx.purpose, heiko_ui_plugin::RepoPurpose::Code);
    assert_eq!(
        host.repo("heiko-plugins").unwrap().purpose,
        heiko_ui_plugin::RepoPurpose::PluginSource
    );
    drop(host);

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    assert_eq!(ids(&host), listed);
    assert_eq!(host.repo("proj-2").unwrap().id, b.id);
    assert_eq!(
        host.catalog_now()
            .repo("proj-2")
            .unwrap()
            .origin
            .as_ref()
            .map(|source| source.remote.as_str()),
        Some("b/proj")
    );
    host.block_on(host.remove_repo("proj")).unwrap();
    let again = host.block_on(host.clone_from_forge("a/proj")).unwrap();
    assert_eq!(again.id, a.id, "listed again under its id");
}

fn config_on(data: &Path) -> HostConfig {
    heiko_host_app::install();
    host_config(data)
}

#[test]
fn chatgpt_setup_opens_the_same_authorization_page_on_retry() {
    use heiko_ui::host::HostOut;
    use heiko_ui_rune::DesktopAction;
    use heiko_ui_state::{route::Route, setup::SetupStep};

    use crate::common::screen::{HostScreen, click_button};

    // A fresh local identity. Capture the host effect before a browser can
    // launch, then cancel the loopback listener without contacting OpenAI.
    let data = tempfile::tempdir().unwrap();
    let (host, events) =
        common::host::host_in_memory(data.path(), ScriptedModel::new());
    let mut ui = HostScreen::new(
        host,
        events,
        Route::Setup(SetupStep::Plugin {
            plugin: heiko_chatgpt::NAME,
            step: "sign-in",
        }),
    );
    click_button(&mut ui.screen, "Continue with ChatGPT →");
    let url = ui.wait_for(|_, output| match output {
        HostOut::OpenUrl(url) => Some(url.clone()),
        _ => None,
    });
    assert!(url.starts_with(heiko_ai::chatgpt::AUTHORIZE_URL));
    ui.wait_for_text("Finish in your browser");
    click_button(&mut ui.screen, "Open the page again");
    assert!(
        ui.screen.state_mut().take_desktop_actions()
            == [DesktopAction::OpenUrl(url)]
    );
    click_button(&mut ui.screen, "Cancel");
    ui.wait_for_text("Continue with ChatGPT →");
}

#[test]
fn models_follow_the_sign_in_and_settings_persist() {
    let data = tempfile::tempdir().unwrap();

    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let models = host.models();
    // No settings yet: coder runs on the model the host was given.
    assert_eq!(models.composer_choice().model, "gpt-6-luna");
    let mut settings = models.settings.clone();
    settings.composer = ModelChoice::new(
        "gpt-6-astra",
        Effort::Exact(heiko_ai::responses::request::ReasoningEffort::Low),
    );
    settings.set_hidden("gpt-5.6-terra", true);
    host.block_on(host.save_settings(settings.clone())).unwrap();
    drop(host);

    // On a ChatGPT plan the picker offers the plan's models from the
    // model table at once; the saved choices come back.
    let credentials = config_on(data.path()).credentials;
    let account = sign_in_saved(&credentials, "a@example.com", PLAN);
    let config = HostConfig {
        ..config_on(data.path())
    };
    let (host, _events) = Host::new(config).unwrap();
    let models = host.models();
    assert_eq!(models.settings, settings);
    assert_eq!(models.options, heiko_chatgpt::plan_models());
    assert!(models.access.signed_in);
    assert_eq!(models.access.label, "ChatGPT plan");
    let accounts = chatgpt_of(&host).accounts;
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, account.to_string());
    assert!(accounts[0].active);
    assert_eq!(accounts[0].state, heiko_chatgpt::ui::AccountState::Plan);
    assert_eq!(host.stopped(), None);
}

/// Scopes of a sign-in that allows plan usage.
const PLAN: &[&str] = &["chatgpt.tokens.use.direct", "email", "openid"];

/// Saves a signed-in ChatGPT record for `email` with `scopes`, as a
/// finished sign-in would, and makes it the active account.
fn sign_in_saved(
    credentials: &Credentials,
    email: &str,
    scopes: &[&str],
) -> heiko_ai::chatgpt::AccountId {
    let record = heiko_ai::chatgpt::Credentials {
        label: email.into(),
        email: Some(email.into()),
        issuer: "https://auth.openai.com".into(),
        subject: format!("sub-{email}"),
        client_id: "oaiapp_test".into(),
        ext_agent_host_id: heiko_ai::chatgpt::HostId::new_uuid(),
        id_token: None,
        access_token: Some("at".into()),
        refresh_token: Some("rt".into()),
        token_type: None,
        expires_in: None,
        expires_at: Some(u64::MAX),
        earliest_refresh_at: None,
        scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
        saved_at: String::new(),
    };
    let store = heiko_ai::chatgpt::Store::open(credentials.dir.join("chatgpt"))
        .unwrap();
    heiko_testing::block_on_io(async {
        store.save(&record).await.unwrap();
        store.set_active(&record.id()).await.unwrap();
    });
    record.id()
}

#[test]
fn runs_use_the_plan_and_never_a_declined_one() {
    let data = tempfile::tempdir().unwrap();
    let config = config_on(data.path());
    let credentials = config.credentials.clone();
    // A key saved by an older heiko is never read.
    std::fs::create_dir_all(&credentials.dir).unwrap();
    std::fs::write(credentials.dir.join("openai-key"), "sk-saved").unwrap();
    let plan = sign_in_saved(&credentials, "a@example.com", PLAN);
    let account = heiko_chatgpt::plan_account(&credentials.dir).unwrap();
    assert_eq!(account, plan);
    let (host, _events) = Host::new(config).unwrap();
    let host = host
        .with_repository(REPO, jj_repo(fresh_checkout()))
        .unwrap();
    assert!(host.models().access.signed_in);

    // Switching to an account that declined plan usage leaves nothing
    // to run on: no model is offered and runs do not start.
    let declined = sign_in_saved(&credentials, "b@example.com", &["openid"]);
    let left = heiko_chatgpt::plan_account(&credentials.dir);
    assert_eq!(left, None);
    let models = host.models();
    assert!(!models.access.signed_in);
    assert!(models.options.is_empty());
    let data = chatgpt_of(&host);
    let active = data.accounts.iter().find(|a| a.active).unwrap();
    assert_eq!(active.id, declined.to_string());
    assert_eq!(active.state, heiko_chatgpt::ui::AccountState::PlanDisabled);
    let error = host
        .block_on(host.start("hi", &ModelChoice::default(), REPO))
        .unwrap_err();
    assert!(error.to_string().contains("no model plan"), "{error}");

    // Back on the plan account, runs use the plan again.
    let store = heiko_ai::chatgpt::Store::open(credentials.dir.join("chatgpt"))
        .unwrap();
    host.block_on(store.set_active(&plan)).unwrap();
    assert!(host.models().access.signed_in);
}

#[test]
fn github_repositories_clone_into_heiko() {
    let (data, remote) =
        (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = served(remote.path(), "cfcosta/hello");

    let config = config_on(data.path());
    let (host, _events) = Host::new(config).unwrap();
    let web = format!("file://{}", remote.path().display());
    // Signed out: the forge's refusal is what the clone says.
    let forge = std::sync::Arc::new(FakeForge::at(web));
    let host = host.with_forge(forge.clone());
    let error = host
        .block_on(host.clone_from_forge("owner/../escape"))
        .unwrap_err();
    assert!(error.to_string().contains("owner/name"), "{error}");
    let error = host
        .block_on(host.clone_from_forge("cfcosta/hello"))
        .unwrap_err();
    assert!(error.to_string().contains("Sign in to GitHub"), "{error}");

    forge.sign_in("cfcosta");
    assert!(host.block_on(host.clone_from_forge("../escape")).is_err());
    assert!(host.block_on(host.clone_from_forge("cfcosta/..")).is_err());
    let repo = host
        .block_on(host.clone_from_forge("cfcosta/hello"))
        .unwrap();
    assert_eq!(repo.name, "hello");
    assert!(
        host.block_on(host.catalog())
            .repos
            .iter()
            .any(|listed| listed.name == "hello")
    );
    // The saved clone opens in a separate jj view.
    let checkout = common::checkout(&host, "hello");
    assert!(checkout.root().starts_with(data.path().join("repos")));
    assert!(!checkout.blocking().trunk().unwrap().is_empty());
    // Cloning it again lists the same repository, without fetching.
    assert_eq!(
        host.block_on(host.clone_from_forge("cfcosta/hello"))
            .unwrap()
            .name,
        "hello"
    );

    // New commits on GitHub come in with an update.
    std::fs::write(src.join("NEW.md"), "new\n").unwrap();
    git(&src, &["add", "NEW.md"]);
    git(&src, &["commit", "--quiet", "-m", "second"]);
    let before = checkout.blocking().trunk().unwrap();
    drop(host);
    let (idle, events) = Host::new(config_on(data.path())).unwrap();
    common::drive_until_idle(on_github(idle, remote.path()), events);
    assert_eq!(
        checkout.blocking().trunk().unwrap(),
        before,
        "startup fetched an idle repository"
    );
    let (host, _events) = Host::new(config_on(data.path())).unwrap();
    let host = on_github(host, remote.path());
    let updated = host.block_on(host.update_repo("hello")).unwrap();
    assert!(updated.changed());
    assert_eq!(checkout.blocking().trunk().unwrap(), updated.after);
    assert!(!host.block_on(host.update_repo("hello")).unwrap().changed());
}

#[test]
fn a_finished_run_goes_on_in_its_workspace() {
    let src = tempfile::tempdir().unwrap();
    let repos = tempfile::tempdir().unwrap();
    let checkout = checkout_with_readme(src.path(), &repos.path().join("p"));
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write_x("a.txt")))
        .turn(|t| t.tool_call("codemode", vcs_commit("feat: a")))
        .turn(|t| t.text("wrote a"))
        .turn(|t| t.tool_call("write", write_x("b.txt")))
        .turn(|t| t.tool_call("codemode", vcs_commit("feat: b")))
        .turn(|t| t.text("wrote b"));
    let (host, mut events) =
        common::host::host_in_dir(repos.path(), llm.clone(), checkout);

    let chat = host
        .block_on(host.start("write a.txt", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &chat.id);
    let dir = host.block_on(host.workspace(&chat.id)).unwrap();

    // The same session continues on another model.
    let other = ModelChoice::new("gpt-6-sol", Effort::Auto);
    host.block_on(host.resume(&chat.id, "now b.txt", &other))
        .unwrap();
    let turns: Vec<u32> = until_end(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            RunEvent::TurnStart { run, turn } if run == chat.id => Some(turn),
            _ => None,
        })
        .collect();
    assert_eq!(turns, [4, 5, 6], "turns keep counting");
    wait_until_done(&host, &chat.id);
    // The same workspace, with both turns' files.
    assert_eq!(host.block_on(host.workspace(&chat.id)).unwrap(), dir);
    assert!(dir.join("a.txt").exists() && dir.join("b.txt").exists());
    // The model saw the whole chat.
    let last = llm.requests().pop().unwrap();
    assert!(last.transcript.len() > 4, "{}", last.transcript.len());
    assert_eq!(last.settings.model, "gpt-6-sol");

    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1, "one chat, not two");
    let view = &history[0];
    assert_eq!(view.id, chat.id);
    assert_eq!(view.title, "write a.txt");
    assert_eq!(
        view.model, "gpt-6-sol",
        "it reloads on the model it went on"
    );
    assert_eq!(view.turn, 6);
    let prompts: Vec<&str> = view
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User(text) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(prompts, ["write a.txt", "now b.txt"]);
}

#[test]
fn an_effort_the_model_does_not_take_runs_at_auto() {
    let dir = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new().turn(|t| t.text("ok"));
    let (host, mut events) = host_on(llm.clone(), dir.path());
    // The provider offers gpt-5.5 at the efforts it takes.
    let host = host
        .with_provider(std::sync::Arc::new(Offers(vec![offered("gpt-5.5")])));
    // gpt-5.5 stops at xhigh; the API would reject max.
    let max = ModelChoice::new(
        "gpt-5.5",
        Effort::Exact(heiko_ai::responses::request::ReasoningEffort::Max),
    );
    let run = host
        .block_on(host.start("rename a variable", &max, REPO))
        .unwrap();
    finish_run(&host, &mut events, &run.id);
    assert_eq!(llm.requests()[0].settings.reasoning, None);
    let reasoning = run.plan.iter().find(|field| field.name == "reasoning");
    assert_eq!(reasoning.unwrap().value, "auto");
}

/// A run keeps a note in its repository's memory, the Memory screen
/// shows it, and a later run's commit that changes the file it is about,
/// even through a command, marks it as maybe stale.
#[test]
fn memory_notes_are_kept_shown_and_marked_stale_by_commits() {
    // heiko-memory is a Luau plugin: the app's plugins, Luau's host half
    // with them.
    heiko_host_app::install();
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "--quiet"]);
    std::fs::write(src.path().join("a.txt"), "one\n").unwrap();
    git(src.path(), &["add", "a.txt"]);
    git(src.path(), &["commit", "--quiet", "-m", "first"]);
    let repos = tempfile::tempdir().unwrap();
    let checkout = heiko_vcs::CheckoutRepo::import(
        src.path().to_str().unwrap(),
        repos.path().join("p"),
        Identity::default(),
    )
    .map(Checkout::from)
    .unwrap();
    let note = serde_json::json!({
        "text": "a.txt holds the count",
        "detail": "Read a.txt for the count.",
        "files": ["a.txt"],
    });
    let unrelated = serde_json::json!({
        "text": "other.txt holds labels",
        "detail": "Read other.txt for labels.",
        "files": ["other.txt"],
    });
    let exec = serde_json::json!({ "cmd": "echo two > a.txt" });
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call("codemode", common::script_call("memory_note", &note))
        })
        .turn(|t| {
            t.tool_call(
                "codemode",
                common::script_call("memory_note", &unrelated),
            )
        })
        .turn(|t| t.text("noted"))
        .turn(|t| {
            t.tool_call("codemode", common::script_call("exec_command", &exec))
        })
        .turn(|t| t.text("changed"));
    let (host, mut events) =
        common::host::host_in_dir(repos.path(), llm, checkout);
    // What memory keeps of the workspace, and its notes page as text.
    let kept = |host: &Host| {
        let catalog = host.block_on(host.catalog());
        catalog
            .owner(heiko_ui_plugin::OwnerId::Personal)
            .expect("the personal tracker is available")
            .data
            .0
            .get(heiko_luau_plugins::names::MEMORY)
            .and_then(|data| data["notes"].as_u64())
            .unwrap_or_default()
    };
    let page = |host: &Host, note_id: Option<&str>| {
        let owner = heiko_ui_plugin::OwnerId::Personal;
        let mut params = std::collections::BTreeMap::new();
        if let Some(id) = note_id {
            params.insert("note".to_owned(), id.to_owned());
        }
        let query = heiko_luau_plugins::Fetch::Page {
            plugin: heiko_luau_plugins::names::MEMORY.into(),
            page: "notes".into(),
            scope: owner.into(),
            params: params.into(),
            decide: false,
            drafts: Default::default(),
        };
        host.block_on(host.plugin_fetch(
            heiko_luau_plugins::NAME,
            serde_json::to_value(query).unwrap(),
        ))
        .expect("a page answers")
        .value()
        .to_string()
    };
    assert_eq!(kept(&host), 0);
    assert!(
        host.block_on(host.catalog())
            .plugins
            .iter()
            .any(|plugin| plugin.name == heiko_luau_plugins::NAME)
    );

    let first = host
        .block_on(host.start("note it", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &first.id);
    assert_eq!(kept(&host), 2);
    let shown = page(&host, None);
    assert!(shown.contains("a.txt holds the count"), "{shown}");
    assert!(shown.contains("other.txt holds labels"), "{shown}");
    assert!(shown.contains("a.txt"), "{shown}");
    let a_detail = page(&host, Some("0"));
    assert!(!a_detail.contains("May be stale"), "{a_detail}");
    let other_detail = page(&host, Some("1"));
    assert!(!other_detail.contains("May be stale"), "{other_detail}");

    let second = host
        .block_on(host.start("change it", &ModelChoice::default(), REPO))
        .unwrap();
    let second_events = until_end(&mut events);
    wait_until_done(&host, &second.id);
    // Confirm the scripted shell edit actually ran and modified a.txt.
    let second_ws = host.block_on(host.workspace(&second.id)).unwrap();
    assert_eq!(
        std::fs::read_to_string(second_ws.join("a.txt")).unwrap(),
        "two\n",
        "scripted exec_command must have updated a.txt; events={second_events:?}"
    );
    // The mark is made off the run's thread; give it a moment.
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let a_detail = page(&host, Some("0"));
        if a_detail.contains("May be stale") {
            let other_detail = page(&host, Some("1"));
            assert!(
                !other_detail.contains("May be stale"),
                "unrelated note should not be marked stale: {other_detail}"
            );
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never marked stale: {a_detail}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn workspace_survives_an_unusable_final_commit_message() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", serde_json::json!({"path": "committed.txt", "content": "committed\n"})))
        .turn(|t| t.tool_call("codemode", vcs_commit("feat: committed")))
        .turn(|t| t.tool_call("write", serde_json::json!({"path": "pending.txt", "content": "pending\n"})))
        .turn(|t| t.text("done"))
        .turn(|t| t.text("still done"))
        .turn(|t| t.text(""));
    let (host, mut events) = host(llm.clone());
    let chat = host
        .block_on(host.start("write both files", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &chat.id);
    let dir = host.block_on(host.workspace(&chat.id)).unwrap();
    let checkout = common::checkout(&host, REPO);
    assert_eq!(
        std::fs::read(dir.join("pending.txt")).unwrap(),
        b"pending\n"
    );
    assert_eq!(
        std::fs::read(dir.join("committed.txt")).unwrap(),
        b"committed\n"
    );
    assert!(
        checkout
            .blocking()
            .head(&heiko_vcs::Head::Run(chat.id.clone()))
            .unwrap()
            .is_some()
    );
    llm.assert_exhausted();
}
/// A CLI named `name` in `dir` that answers `--version`.
#[cfg(unix)]
fn fake_cli(dir: &Path, name: &str) {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, "#!/bin/sh\necho 1.2.3\n").unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).unwrap();
}

/// The providers of `host` that are ready, by plugin.
fn ready_providers(host: &Host) -> Vec<String> {
    host.models()
        .access
        .providers
        .into_iter()
        .filter(|provider| provider.signed_in)
        .map(|provider| provider.id)
        .collect()
}

// These tests failed on a machine with `claude` and `agy` on `PATH`: the
// CLI providers found them, were the only ready providers, and every run
// was fitted to `claude-code/sonnet` and lost heiko's own tools (`spawn`:
// "attempt to call a nil value"). A CLI provider is ready where the host
// says its CLI is, and nowhere else.
#[cfg(unix)]
#[test]
fn a_cli_provider_is_ready_only_where_the_host_looks_for_its_cli() {
    let clis = tempfile::tempdir().unwrap();
    fake_cli(clis.path(), heiko_claude_code::CLI_BINARY);
    let (found, _events) = host_with_clis(
        ScriptedModel::new(),
        &own_dir(),
        CliSearchPath(clis.path().as_os_str().to_owned()),
    );
    assert_eq!(ready_providers(&found), [heiko_claude_code::NAME]);
    let models = found.models();
    assert!(
        models.composer_choice().model.starts_with("claude-code/"),
        "{:?}",
        models.options
    );

    // What every other test's host is given: no CLI, whatever the
    // machine has.
    let (hermetic, _events) = host_with_clis(
        ScriptedModel::new(),
        &own_dir(),
        CliSearchPath::nowhere(),
    );
    assert_eq!(ready_providers(&hermetic), [] as [&str; 0]);
    assert!(hermetic.models().options.is_empty());
}

#[cfg(unix)]
#[test]
fn enabling_cli_providers_rechecks_path_and_persists_their_models() {
    use heiko_cli_agent::config::CliData;

    let data = tempfile::tempdir().unwrap();
    let bin = tempfile::tempdir().unwrap();
    let open = || {
        let rt = runtime();
        let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
        let config = HostConfig {
            services: heiko_ui_plugin::Services::default()
                .with(CliSearchPath(bin.path().as_os_str().to_owned())),
            ..config_on(data.path())
        };
        let agent = Agent::new(ScriptedModel::new()).name("coder");
        Host::with_agent_no_jobs(rt, agent, store, config)
            .unwrap()
            .0
    };
    let providers = [
        (heiko_claude_code::NAME, heiko_claude_code::CLI_BINARY),
        (heiko_antigravity::NAME, heiko_antigravity::CLI_BINARY),
    ];
    let toggle = |host: &Host, plugin, enabled: bool| {
        host.block_on(host.plugin_act(
            plugin,
            serde_json::json!({ "do": "set_enabled", "enabled": enabled }),
        ))
        .unwrap();
    };
    let host = open();
    for (plugin, _) in providers {
        toggle(&host, plugin, false);
    }
    drop(host);

    let host = open();
    for (plugin, name) in providers {
        let snapshot = host.catalog_now();
        let before = snapshot.plugin_data[plugin].get::<CliData>();
        assert_eq!(before, &CliData::Disabled { binary_path: None });
        fake_cli(bin.path(), name);
        toggle(&host, plugin, true);
        let catalog = host.catalog_now();
        let data = catalog.plugin_data[plugin].get::<CliData>();
        assert!(data.ready(), "{data:?}");
        assert_eq!(data.binary_path(), bin.path().join(name).to_str());
        assert!(
            catalog
                .models
                .options
                .iter()
                .any(|model| model.provider == plugin)
        );
    }
    drop(host);

    let ready = ready_providers(&open());
    for (plugin, _) in providers {
        assert!(ready.iter().any(|name| name == plugin));
    }
}

// The CLI providers' saved settings were never read: a provider was on
// whenever its CLI was found by name. Saved while the host runs, they
// count from the catalog the save asks for.
#[cfg(unix)]
#[test]
fn a_cli_provider_turned_off_in_its_settings_fits_no_run() {
    let clis = tempfile::tempdir().unwrap();
    fake_cli(clis.path(), heiko_claude_code::CLI_BINARY);
    let (host, _events) = host_with_clis(
        ScriptedModel::new(),
        &own_dir(),
        CliSearchPath(clis.path().as_os_str().to_owned()),
    );
    assert_eq!(ready_providers(&host), [heiko_claude_code::NAME]);

    let save = |settings: serde_json::Value| {
        host.block_on(host.save_plugin_settings(
            heiko_claude_code::NAME,
            heiko_ui_plugin::SettingsEdit::Defaults(settings),
        ))
        .unwrap();
        host.block_on(host.catalog())
    };
    let catalog = save(serde_json::json!({ "enabled": false }));
    assert_eq!(ready_providers(&host), [] as [&str; 0]);
    assert!(catalog.models.options.is_empty());
    let fitted = catalog.models.composer_choice().model;
    assert!(!fitted.starts_with("claude-code/"), "{fitted}");

    let catalog = save(serde_json::json!({ "enabled": true }));
    assert_eq!(ready_providers(&host), [heiko_claude_code::NAME]);
    assert!(
        catalog
            .models
            .composer_choice()
            .model
            .starts_with("claude-code/")
    );
}

// A test's host looks for CLIs nowhere, and a configured binary is still
// the CLI: its path is taken as it is. The catalog that carries the
// saved path is the one that says it runs.
#[cfg(unix)]
#[test]
fn a_cli_provider_runs_the_binary_its_settings_name() {
    let clis = tempfile::tempdir().unwrap();
    fake_cli(clis.path(), "my-claude");
    let (host, _events) = host_with_clis(
        ScriptedModel::new(),
        &own_dir(),
        CliSearchPath::nowhere(),
    );
    assert_eq!(ready_providers(&host), [] as [&str; 0]);

    let save = |binary: &Path| {
        host.block_on(host.save_plugin_settings(
            heiko_claude_code::NAME,
            heiko_ui_plugin::SettingsEdit::Defaults(
                serde_json::json!({ "binary": binary }),
            ),
        ))
        .unwrap();
        host.block_on(host.catalog())
    };
    let catalog = save(&clis.path().join("my-claude"));
    assert_eq!(ready_providers(&host), [heiko_claude_code::NAME]);
    assert!(
        catalog
            .models
            .composer_choice()
            .model
            .starts_with("claude-code/")
    );

    let gone = clis.path().join("gone");
    let catalog = save(&gone);
    assert_eq!(ready_providers(&host), [] as [&str; 0]);
    assert!(catalog.models.options.is_empty());

    // Its models are listed apart, with why they cannot be picked, in
    // the catalog every interface is sent, a phone too; no run is
    // fitted to one, and one is not taken as a default.
    let [unready] = catalog.models.unready.as_slice() else {
        panic!("{:?}", catalog.models.unready);
    };
    assert_eq!(unready.id, heiko_claude_code::NAME);
    assert_eq!(unready.label, heiko_claude_code::LABEL);
    assert_eq!(
        unready.reason,
        format!("Configured binary `{}` was not found", gone.display())
    );
    let model = unready.models[0].id.clone();
    assert!(model.starts_with("claude-code/"), "{model}");
    assert_eq!(catalog.clone().for_phones().models, catalog.models);
    assert!(!catalog.models.admits_default(&unready.id, &model));
    let fitted = catalog.models.composer_choice().model;
    assert!(!fitted.starts_with("claude-code/"), "{fitted}");
}

/// The instructions a request was sent with.
fn instructions_of(request: &heiko_testing::scripted::Request) -> String {
    request.settings.instructions.clone().unwrap_or_default()
}

/// A run takes the repository's `AGENTS.md`, from its own workspace,
/// into its instructions as it starts. A chat that changes the file
/// sees its own version the next time it starts, and the main chat
/// keeps reading trunk's.
#[test]
fn a_run_reads_the_repository_s_agents_file() {
    let src = tempfile::tempdir().unwrap();
    git(src.path(), &["init", "--quiet"]);
    std::fs::write(
        src.path().join("AGENTS.md"),
        "Run `make check` before you commit.\n",
    )
    .unwrap();
    git(src.path(), &["add", "AGENTS.md"]);
    git(src.path(), &["commit", "--quiet", "-m", "first"]);
    let rules = serde_json::json!({
        "path": "AGENTS.md",
        "content": "Use tabs.\n"
    });
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hello"))
        .turn(|t| t.tool_call("write", rules))
        .turn(|t| t.tool_call("codemode", vcs_commit("docs: tabs")))
        .turn(|t| t.text("the rules say tabs"))
        .turn(|t| t.text("tabs it is"))
        .turn(|t| t.text("hello again"));
    let (host, mut events) = host_on(llm.clone(), src.path());

    let main = top_level(&host, "hi");
    finish_run(&host, &mut events, &main);
    let chat = host
        .block_on(host.start("change the rules", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &chat.id);
    host.block_on(host.resume(&chat.id, "and now?", &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &chat.id);
    host.block_on(host.resume(&main, "and main?", &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &main);

    let asked: Vec<String> =
        llm.requests().iter().map(instructions_of).collect();
    assert_eq!(asked.len(), 6);
    const AGENTS_HEADING: &str = "# The repository's instructions";
    for (at, instructions) in asked.iter().enumerate() {
        assert!(
            instructions.contains(AGENTS_HEADING),
            "request {at}: {instructions}"
        );
    }
    // The main chat, and the chat as it started on trunk's files.
    for at in [0, 1, 5] {
        assert!(asked[at].contains("Run `make check`"), "{}", asked[at]);
    }
    // Within a start, the instructions stay as they were: the chat's
    // edit waits for its next start.
    assert_eq!(asked[1], asked[3]);
    assert!(asked[4].contains("Use tabs."), "{}", asked[4]);
    assert!(!asked[4].contains("make check"), "{}", asked[4]);
}

#[test]
fn fast_tier_runs_keep_direct_read_and_search_tools() {
    let main_llm = ScriptedModel::new().turn(|t| t.text("done"));
    let (host, mut events) = host(main_llm.clone());
    let fast_choice =
        ModelChoice::new("gpt-6.2-luna", heiko_ui_state::models::Effort::Auto);
    let started = host
        .block_on(host.start("inspect files", &fast_choice, REPO))
        .unwrap();
    finish_run(&host, &mut events, &started.id);
    let main = &main_llm.requests()[0];
    let names = |request: &heiko_testing::scripted::Request| -> Vec<String> {
        request
            .settings
            .tools
            .iter()
            .map(|t| t.name.clone())
            .collect()
    };
    for expected in ["read", "grep", "find", "ls", "edit", "write", "codemode"]
    {
        assert!(
            names(main).iter().any(|name| name == expected),
            "missing {expected} in {:?}",
            names(main)
        );
    }
    for removed in [
        "exec_command",
        "vcs_land",
        "spawn",
        "await_subagents",
        "subagent_poll",
        "subagent_steer",
        "intercom",
    ] {
        assert!(
            !names(main).iter().any(|name| name == removed),
            "{removed} should not be offered"
        );
    }
}

#[test]
fn conversations_go_back_to_their_connections() {
    use heiko_ai::{client::OpenAi, ws::proto::pool::Limits};
    use heiko_testing::fake_openai::{FakeOpenAi, LocalConnector, Reply};

    let fake = FakeOpenAi::new(vec![
        Reply::text("resp_1", "hello"),
        Reply::text("resp_2", "again"),
        Reply::text("resp_3", "chat"),
        Reply::text("resp_4", "main once more"),
    ])
    .report_cache();
    let address = fake.listen();
    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let client = {
        let _guard = runtime.enter();
        OpenAi::with_connector(LocalConnector(address), Limits::default())
    };
    let agent = Agent::new(client.clone()).name("coder");
    let root = tempfile::tempdir().unwrap().keep();
    let (host, mut events) = host_of(runtime, store, agent, &root);

    let main = top_level(&host, "hi");
    finish_run(&host, &mut events, &main);
    const PRIVATE: &str = "main-thread-only-c2e38546";
    host.block_on(host.resume(&main, PRIVATE, &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &main);
    let chat = host
        .block_on(host.start("a chat", &ModelChoice::default(), REPO))
        .unwrap();
    finish_run(&host, &mut events, &chat.id);
    host.block_on(host.resume(
        &main,
        "main once more",
        &ModelChoice::default(),
    ))
    .unwrap();
    finish_run(&host, &mut events, &main);

    let received = fake.received();
    assert_eq!(received.len(), 4);
    let key = |at: usize| received[at].body["prompt_cache_key"].clone();
    assert_eq!(key(0), main.0.as_ref());
    assert_eq!(key(1), main.0.as_ref());
    assert_eq!(key(2), chat.id.0.as_ref());
    assert_eq!(key(3), main.0.as_ref());
    // Main's second run: its connection, by delta, all of it cached.
    assert_eq!(received[1].connection, received[0].connection);
    assert!(received[1].body.get("previous_response_id").is_some());
    assert!(received[1].cached_tokens >= received[0].input_tokens);
    assert_eq!(received[3].connection, received[0].connection);
    assert!(received[2].body.get("previous_response_id").is_none());
    // Check the actual payload was sent before testing its absence.
    assert!(received[1].body["input"].to_string().contains(PRIVATE));
    assert!(received[2].body["input"].to_string().contains("a chat"));
    assert!(!received[2].body["input"].to_string().contains(PRIVATE));
    assert!(received[3].cached_tokens >= received[1].input_tokens);
}

/// By default, an explicit preference triggers one consolidation request
/// after the run, using the newest Luna at low reasoning effort.
#[test]
fn memory_consolidates_a_preference_on_luna_by_default() {
    heiko_host_app::install();
    let llm = ScriptedModel::new()
        .turn(|t| t.text("hello"))
        .turn(|t| t.text("nothing worth keeping"));
    let (host, mut events) =
        host_on(llm.clone(), &tempfile::tempdir().unwrap().keep());
    // Memory's own defaults, not the quiet ones the other tests take.
    let host = host.with_luau_settings(
        heiko_luau_plugins::names::MEMORY,
        serde_json::json!({}),
    );
    let main = top_level(&host, "Remember that I prefer concise answers.");
    finish_run(&host, &mut events, &main);
    let deadline = std::time::Instant::now() + WAIT;
    while llm.requests().len() < 2 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let requests = llm.requests();
    assert_eq!(requests.len(), 2);
    let pass = &requests[1].settings;
    assert!(
        pass.instructions
            .as_deref()
            .unwrap()
            .starts_with("The run below has ended"),
        "{:?}",
        pass.instructions
    );
    let luna = heiko_ai::model::plan_models()
        .into_iter()
        .find(|model| model.id.ends_with("-luna"))
        .unwrap();
    assert_eq!(pass.model, luna.id);
    let low = luna
        .efforts
        .contains(&heiko_ai::responses::request::ReasoningEffort::Low)
        .then_some(heiko_ai::responses::request::ReasoningEffort::Low);
    assert_eq!(pass.reasoning, low);
    llm.assert_exhausted();
}

/// Create an identity without opening a conversation or a checkout.
#[test]
fn a_view_fetch_cannot_create_an_agent() {
    use heiko_ui::host::HostOut;
    use heiko_ui_state::{HostCommand, WorkspaceEvent, update::HostUpdate};
    let root = tempfile::tempdir().unwrap();
    let (host, events) = reopen(root.path(), ScriptedModel::new());
    let (host, mut channels) = host.drive(events);
    channels.events_tx.send(WorkspaceEvent::Command(
        HostCommand::PluginFetch {
            plugin: heiko_agents::NAME.into(),
            key: "agent-card".into(),
            query: serde_json::json!({
                "act":"create","name":"unsolicited","purpose":"Should never run"
            }),
        },
    ));
    let reply = host.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let HostOut::Update(HostUpdate::PluginFetched {
                    key,
                    reply,
                    ..
                }) = channels.updates_rx.recv().await.unwrap().0
                    && key == "agent-card"
                {
                    break reply;
                }
            }
        })
        .await
        .expect("fetch reply")
    });
    assert_eq!(
        host.block_on(host.catalog()).owners().count(),
        1,
        "{reply:?}"
    );
    assert!(reply.is_err());
    register(&host, "unsolicited");
    assert_eq!(host.block_on(host.catalog()).owners().count(), 2);
}

fn edit_local_key(
    host: &Host,
    channels: &mut heiko_ui::host::HostChannels,
    change: heiko_ui_plugin::credentials::Edit,
    canary: &str,
) -> Option<String> {
    use heiko_ui::host::HostOut;
    use heiko_ui_plugin::client_surface::OperationId;
    use heiko_ui_state::{WorkspaceEvent, update::HostUpdate};
    let request = OperationId::new();
    let plugin = change.target().plugin();
    let event = WorkspaceEvent::EditKey { change, request };
    let metadata = serde_json::to_value(&event).unwrap();
    assert!(!metadata.to_string().contains(canary));
    assert!(!format!("{event:?}").contains(canary));
    channels.events_tx.send(event);
    host.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let HostOut::Update(HostUpdate::PluginActionFinished(
                    receipt,
                )) = channels.updates_rx.recv().await.unwrap().0
                    && receipt.request == request
                {
                    assert_eq!(receipt.plugin, plugin);
                    assert!(!format!("{receipt:?}").contains(canary));
                    break receipt.error;
                }
            }
        })
        .await
        .expect("key receipt")
    })
}

#[test]
fn plugin_keys_require_a_local_edit_and_an_active_declaration() {
    use heiko_luau_plugins::{NAME, names::GITHUB};
    use heiko_ui_plugin::credentials::{Edit, KeyValue, PluginKey};
    let root = tempfile::tempdir().unwrap();
    let (host, events) = reopen(root.path(), ScriptedModel::new());
    let (host, mut channels) = host.drive(events);
    let canary = "secret-typed-in-the-github-form";
    let path = heiko_luau_plugins::runtime::secrets_of(
        &root.path().join("config"),
        GITHUB,
    );
    let mut save = |name: &str| {
        edit_local_key(
            &host,
            &mut channels,
            Edit::Plugin {
                key: PluginKey {
                    package: GITHUB.into(),
                    name: name.parse().unwrap(),
                },
                value: KeyValue::parse(canary).unwrap(),
            },
            canary,
        )
    };
    assert!(save("undeclared").is_some());
    assert!(!path.exists());
    assert_eq!(save("github"), None);
    let forged = serde_json::json!({"act":"set_secret","plugin":GITHUB,"name":"github","value":"remote"});
    assert!(host.block_on(host.plugin_act(NAME, forged)).is_err());
    let store = heiko_tools::secrets::SecretStore::new(path);
    assert_eq!(host.block_on(store.read()).unwrap()["github"], canary);
}

#[test]
fn only_the_local_key_editor_can_change_agent_credentials() {
    use heiko_ui_plugin::{
        agents::KeyEdit,
        credentials::{Edit, KeyValue},
    };
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let (host, events) = reopen(root.path(), ScriptedModel::new());
    let agent = register(&host, "release");
    let peer = register(&host, "review");
    let (host, mut channels) = host.drive(events);
    let canary = "private-editor-value";
    let mut send = |edit| {
        edit_local_key(
            &host,
            &mut channels,
            Edit::Agent {
                agent,
                name: "github".to_owned().try_into().unwrap(),
                edit,
            },
            canary,
        )
    };
    let add = || KeyEdit::Add {
        value: KeyValue::parse(canary).unwrap(),
    };
    assert_eq!(send(add()), None);
    assert!(send(add()).is_some());
    for forged in [
        json!({"act":"set_secret","agent": agent,"name":"github","value":"forged"}),
        json!({"act":"remove_secret","agent": agent,"name":"github"}),
    ] {
        assert!(
            host.block_on(host.plugin_act(heiko_agents::NAME, forged))
                .is_err()
        );
    }
    let store = |id| {
        heiko_tools::secrets::SecretStore::of_agent(
            &root.path().join("config"),
            id,
        )
    };
    assert_eq!(
        host.block_on(store(agent).read()).unwrap()["github"],
        canary
    );
    assert!(host.block_on(store(peer).read()).unwrap().is_empty());
    assert_eq!(send(KeyEdit::Remove), None);
    assert!(host.block_on(store(agent).read()).unwrap().is_empty());
}

#[test]
fn decision_keys_are_local_and_unreadable_credentials_are_preserved() {
    use heiko_ui_plugin::{
        credentials::Edit,
        decide::{Data, KeyEdit, NAME, Token},
    };
    use serde_json::json;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config/typesafe-key");
    let canary = "private-typesafe-key";
    let add = || Edit::Decide {
        edit: KeyEdit::Add {
            value: Token::parse(canary).unwrap(),
        },
    };
    let remove = || Edit::Decide {
        edit: KeyEdit::Remove,
    };
    let status = |host: &Host| {
        host.block_on(host.catalog()).plugin_data[NAME]
            .get::<Data>()
            .clone()
    };
    {
        let (host, events) = reopen(root.path(), ScriptedModel::new());
        let (host, mut channels) = host.drive(events);
        assert_eq!(status(&host), Data::Unconfigured);
        let _ = host.block_on(
            host.plugin_act(NAME, json!({"do":"key","key":"forged"})),
        );
        assert!(!path.exists());
        assert_eq!(edit_local_key(&host, &mut channels, add(), canary), None);
        assert!(matches!(status(&host), Data::Configured { .. }));
        assert!(edit_local_key(&host, &mut channels, add(), canary).is_some());
        let _ = host
            .block_on(host.plugin_act(NAME, json!({"do":"key","key":null})));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), canary);
    }
    {
        let (host, events) = reopen(root.path(), ScriptedModel::new());
        assert!(matches!(status(&host), Data::Configured { .. }));
        let (host, mut channels) = host.drive(events);
        assert_eq!(
            edit_local_key(&host, &mut channels, remove(), canary),
            None
        );
        assert!(!path.exists());
        assert_eq!(status(&host), Data::Unconfigured);
    }
    std::fs::write(&path, "invalid token").unwrap();
    let (host, events) = reopen(root.path(), ScriptedModel::new());
    let (host, mut channels) = host.drive(events);
    assert_eq!(status(&host), Data::Unreadable);
    assert!(edit_local_key(&host, &mut channels, add(), canary).is_some());
    assert!(edit_local_key(&host, &mut channels, remove(), canary).is_some());
    assert_eq!(std::fs::read_to_string(path).unwrap(), "invalid token");
}

fn register(host: &Host, name: &str) -> heiko_agents::AgentId {
    let created=host.block_on(host.plugin_act(heiko_agents::NAME,serde_json::json!({
        "act":"create","name":name,"purpose":"Follow the release checklist"
    }))).unwrap().unwrap();
    serde_json::from_value(created["id"].clone()).unwrap()
}

#[test]
fn a_saved_name_cannot_be_reassigned_to_another_checkout() {
    let root = tempfile::tempdir().unwrap();
    let (host, _events) = common::host::host_in_dir(
        root.path(),
        ScriptedModel::new(),
        fresh_checkout(),
    );
    assert!(
        host.with_repository(REPO, jj_repo(fresh_checkout()))
            .is_err()
    );
}

fn reopen(
    data: &std::path::Path,
    model: ScriptedModel,
) -> (Host, heiko_ui::host::HostWiring) {
    let rt = runtime();
    let store = rt
        .block_on(heiko_store_sqlite::open(data.join("runs.db")))
        .unwrap();
    common::host::host_in(data, rt, store, Agent::new(model).name("coder"))
}

#[test]
fn local_issue_forms_survive_restart_without_a_session_or_checkout() {
    use heiko_luau_plugins::{Act, NAME, names::ISSUES};
    use heiko_ui_plugin::OwnerId;
    use serde_json::{Value, json};

    fn issues(host: &Host, owner: OwnerId) -> Vec<Value> {
        let catalog = host.block_on(host.catalog());
        let book = &catalog.owner(owner).unwrap().data.0[ISSUES]["issues"];
        book["issues"].as_array().unwrap().clone()
    }
    fn act(
        host: &Host,
        owner: OwnerId,
        action: &str,
        args: Value,
    ) -> anyhow::Result<()> {
        let event = Act::PageAction {
            plugin: ISSUES.into(),
            scope: owner.into(),
            action: action.into(),
            args,
        };
        host.block_on(host.plugin_act(NAME, serde_json::to_value(event)?))?;
        Ok(())
    }
    let data = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new();
    let mine = OwnerId::Personal;
    let (agent, issue) = {
        let (host, _events) = reopen(data.path(), model.clone());
        let agent = register(&host, "triage").scope();
        act(&host,mine,"save",json!({"title":"Private checklist","description":"Keep out of chat"})).unwrap();
        let personal = issues(&host, mine);
        assert_eq!(personal.len(), 1);
        let id = personal[0]["id"].as_str().unwrap().to_owned();
        assert!(
            act(
                &host,
                agent,
                "edit",
                json!({"issue":id,"title":"Wrong tracker"})
            )
            .is_err()
        );
        act(
            &host,
            agent,
            "save",
            json!({"title":"Release checklist","description":""}),
        )
        .unwrap();
        act(&host,mine,"edit",json!({"issue":id,"title":"Personal checklist","description":"First line\n\nSecond line"})).unwrap();
        (agent, id)
    };
    let (host, _events) = reopen(data.path(), model.clone());
    let personal = issues(&host, mine);
    let theirs = issues(&host, agent);
    assert_eq!(personal.len(), 1);
    assert_eq!(personal[0]["id"], issue);
    assert_eq!(personal[0]["title"], "Personal checklist");
    assert_eq!(personal[0]["description"], "First line\n\nSecond line");
    assert_eq!(personal[0]["column"], "ready");
    assert_eq!(personal[0]["runs"], json!([]));
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0]["title"], "Release checklist");
    assert!(host.block_on(host.history()).unwrap().is_empty());
    assert!(model.requests().is_empty());
}

#[test]
fn a_shared_checkout_keeps_my_tracker_private_after_agent_rename_and_restart() {
    let data = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(
                "codemode",
                common::script_call(
                    "issue_open",
                    &serde_json::json!({"title":"Private checklist"}),
                ),
            )
        })
        .turn(|t| t.text("saved"))
        .turn(|t| t.text("continue"));
    let choice = ModelChoice::default();
    let (id, repo, issue) = {
        let (host, mut events) = reopen(data.path(), llm.clone());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let id = register(&host, "dev");
        let mine = host
            .block_on(host.start("checklist", &choice, REPO))
            .unwrap();
        finish_run(&host, &mut events, &mine.id);
        assert_eq!(mine.owner, heiko_ui_plugin::OwnerId::Personal);
        let issue = host
            .block_on(host.issue_head_of(&mine.id))
            .unwrap()
            .unwrap();
        assert_eq!(issue.title, "Private checklist");
        host.block_on(host.plugin_act(
            heiko_agents::NAME,
            serde_json::json!({"act":"for","agent":id,"operation":{"rename":"build"}}),
        ))
        .unwrap();
        (id, mine.checkout.unwrap(), issue)
    };
    let (host, mut events) = reopen(data.path(), llm.clone());
    let catalog = host.block_on(host.catalog());
    assert_eq!(catalog.owner(id.scope()).unwrap().name, "build");
    assert_eq!(catalog.owners().count(), 2);
    assert_eq!(catalog.repo(REPO).unwrap().id, repo);
    let issue_id = || Some(issue.id.clone().try_into().unwrap());
    let error = host
        .block_on(host.start_as("read", &choice, id, Some(&repo), issue_id()))
        .unwrap_err();
    assert!(
        error.to_string().contains("not an issue of this tracker"),
        "{error}"
    );
    assert_eq!(llm.requests().len(), 2);
    let next = host
        .block_on(host.start_on("resume checklist", &choice, REPO, issue_id()))
        .unwrap();
    finish_run(&host, &mut events, &next.id);
    assert_eq!(
        host.block_on(host.issue_head_of(&next.id))
            .unwrap()
            .unwrap()
            .id,
        issue.id
    );
    llm.assert_exhausted();
}

#[test]
fn a_change_keeps_the_named_owner_and_private_files_after_restart() {
    let data = tempfile::tempdir().unwrap();
    let checkout = fresh_checkout();
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write_x("work.txt")))
        .turn(|t| t.text("started"))
        .turn(|t| t.text("peer"))
        .turn(|t| t.text("resumed"));
    let open = || reopen(data.path(), llm.clone());
    let choice = ModelChoice::default();
    let (owner, repo, change, dir) = {
        let (host, mut events) = open();
        let host = host.with_repository(REPO, jj_repo(checkout)).unwrap();
        let owner = register(&host, "dev");
        let peer = register(&host, "review");
        let repo = host.block_on(host.catalog()).repo(REPO).unwrap().id.clone();
        let first = host
            .block_on(host.start_as("edit", &choice, owner, Some(&repo), None))
            .unwrap();
        finish_run(&host, &mut events, &first.id);
        assert_eq!(first.owner, owner.scope());
        assert_eq!(first.checkout.as_ref(), Some(&repo));
        let dir = host.block_on(host.workspace(&first.id)).unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.join("work.txt")).unwrap(),
            "x\n"
        );
        std::fs::write(dir.join("draft"), "unfinished").unwrap();
        let other = host
            .block_on(host.start_as("review", &choice, peer, Some(&repo), None))
            .unwrap();
        finish_run(&host, &mut events, &other.id);
        let their = host.block_on(host.workspace(&other.id)).unwrap();
        assert_ne!(dir, their);
        assert!(!their.join("draft").exists());
        assert!(!their.join("work.txt").exists());
        assert_eq!(other.owner, peer.scope());
        host.block_on(host.remove_repo(REPO)).unwrap();
        assert!(
            host.block_on(host.start_as(
                "new",
                &choice,
                owner,
                Some(&repo),
                None
            ))
            .is_err()
        );
        (owner, repo, first.id, dir)
    };
    let (host, mut events) = open();
    let history = host.block_on(host.history()).unwrap();
    let prior = history.iter().find(|view| view.id == change).unwrap();
    assert_eq!(prior.owner, owner.scope());
    assert_eq!(prior.checkout.as_ref(), Some(&repo));
    host.block_on(host.resume(&change, "continue", &choice))
        .unwrap();
    finish_run(&host, &mut events, &change);
    let restored = host.block_on(host.workspace(&change)).unwrap();
    assert_eq!(restored, dir);
    assert_eq!(
        std::fs::read_to_string(dir.join("draft")).unwrap(),
        "unfinished"
    );
    assert!(
        host.block_on(host.start_as(
            "another",
            &choice,
            owner,
            Some(&repo),
            None
        ))
        .is_err()
    );
    let requests = llm.requests();
    let resumed = requests.last().unwrap();
    assert!(instructions_of(resumed).contains("Your name is dev."));
    let tools =
        format!("{:?} {:?}", resumed.settings.tools, resumed.transcript);
    assert!(tools.contains("vcs_commit"));
    assert!(!tools.contains("exec_command"));
    assert!(!tools.contains("write_stdin"));
    llm.assert_exhausted();
}

#[test]
fn direct_checkout_starts_refuse_unowned_issues_before_the_first_model_call() {
    let llm = ScriptedModel::new().turn(|t| t.text("must not reach the model"));
    let (host, _events) = host(llm.clone());
    let result = host.block_on(host.start_on(
        "start",
        &ModelChoice::default(),
        REPO,
        Some("is-missing".to_owned().try_into().unwrap()),
    ));
    assert!(result.is_err(), "an unverified issue acquired a checkout");
    assert!(host.block_on(host.history()).unwrap().is_empty());
    assert!(llm.requests().is_empty());
}

#[test]
fn a_registered_agent_keeps_its_sessions_when_its_name_changes() {
    let model = ScriptedModel::new()
        .turn(|t| t.text("first reply"))
        .turn(|t| t.text("second reply"));
    let (host, mut events) = host(model.clone());
    let id = register(&host, "triage");
    assert!(host.block_on(host.history()).unwrap().is_empty());
    let first = host.block_on(host.catalog());
    assert!(first.repo("triage").is_none());
    assert_eq!(first.owner(id.scope()).unwrap().name, "triage");
    assert!(model.requests().is_empty());
    let choice = ModelChoice::default();
    let view = host
        .block_on(host.start_as("hello", &choice, id, None, None))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    assert_eq!(view.owner, id.scope());
    assert!(view.checkout.is_none());
    host.block_on(host.plugin_act(
        heiko_agents::NAME,
        serde_json::json!({"act":"for","agent":id,"operation":{"rename":"watch"}}),
    ))
    .unwrap();
    let other = register(&host, "triage");
    assert_ne!(id, other);
    host.block_on(host.resume(&view.id, "again", &choice))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].owner, id.scope());
    let requests = model.requests();
    assert!(instructions_of(&requests[0]).contains("Your name is triage."));
    assert!(instructions_of(&requests[1]).contains("Your name is watch."));
    assert!(
        instructions_of(&requests[1]).contains("Follow the release checklist")
    );
    model.assert_exhausted();
}

struct ProbeHttp(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

#[async_trait::async_trait]
impl heiko_agent::tool::AgentTool for ProbeHttp {
    fn name(&self) -> &str {
        "probe_http"
    }

    fn description(&self) -> &str {
        "Calls http."
    }

    fn parameters(&self) -> &serde_json::Value {
        static SCHEMA: std::sync::OnceLock<serde_json::Value> =
            std::sync::OnceLock::new();
        SCHEMA.get_or_init(|| serde_json::json!({ "type": "object" }))
    }

    async fn call(
        &self,
        _args: serde_json::Value,
        ctx: heiko_agent::tool::ToolCtx,
    ) -> Result<heiko_agent::tool::ToolOutput, heiko_agent::error::ToolError>
    {
        // Nothing listens on port 1: the call fails either way, and how
        // says whether the run has `http`.
        let came = match ctx
            .call("http", serde_json::json!({ "url": "http://127.0.0.1:1/" }))
            .await
        {
            Ok(_) => "answered".to_owned(),
            Err(error) => error.to_string(),
        };
        self.0.lock().unwrap().push(came);
        Ok(heiko_agent::tool::ToolOutput::text("probed"))
    }
}

/// Only an agent's runs reach the network with `http` (ADR 0037): a
/// run in the agent's repository finds the tool; one in the person's
/// repository does not.
#[test]
fn only_an_agent_s_runs_have_http() {
    let came = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let probe = common::script_call("probe_http", &serde_json::json!({}));
    let probe_again = probe.clone();
    let llm = ScriptedModel::new()
        .turn(move |turn| turn.tool_call("codemode", probe))
        .turn(|turn| turn.text("done"))
        .turn(move |turn| turn.tool_call("codemode", probe_again))
        .turn(|turn| turn.text("done"));
    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let agent = Agent::new(llm).name("coder").tool(ProbeHttp(came.clone()));
    let (host, mut events) =
        host_of(runtime, store, agent, &tempfile::tempdir().unwrap().keep());
    let id = register(&host, REPO);
    let choice = ModelChoice::default();
    let run = host
        .block_on(host.start_as("probe", &choice, id, None, None))
        .unwrap();
    finish_run(&host, &mut events, &run.id);
    let local = host.block_on(host.start("probe", &choice, REPO)).unwrap();
    finish_run(&host, &mut events, &local.id);
    let came = came.lock().unwrap().clone();
    assert_eq!(came.len(), 2, "{came:?}");
    assert!(came[0].contains("could not connect"), "{came:?}");
    assert!(came[1].contains("Tool http not found"), "{came:?}");
}

/// An agent's commands run only in its sandbox (ADR 0037): with no
/// launcher of heiko-agents' (none is installed here, as without `bwrap`),
/// an agent's runs declare no command tools, while the person's
/// repositories' runs keep them.
#[test]
fn agents_without_checkouts_have_no_shell_or_checkout_tools() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("done"))
        .turn(|t| t.text("done"));
    let (host, mut events) = host(llm.clone());
    let id = register(&host, "triage");
    let agents = host
        .block_on(host.start_as(
            "hello",
            &ModelChoice::default(),
            id,
            None,
            None,
        ))
        .unwrap()
        .id;
    finish_run(&host, &mut events, &agents);
    let theirs = top_level(&host, "hello");
    finish_run(&host, &mut events, &theirs);

    let requests = llm.requests();
    assert_eq!(requests.len(), 2);
    let available = |n: usize| {
        format!(
            "{:?} {:?}",
            requests[n].settings.tools, requests[n].transcript
        )
    };
    let agent = available(0);
    let person = available(1);
    assert!(agent.contains("codemode"));
    for tool in [
        "agent_peers",
        "agent_handoff",
        "app_publish",
        "workspace_read",
    ] {
        assert!(agent.contains(tool), "Agent lacks {tool}");
        assert!(!person.contains(tool), "Personal session received {tool}");
    }
    for tool in ["exec_command", "write_stdin", "vcs_commit"] {
        assert!(
            !agent.contains(tool),
            "{tool} was offered to an agent without a checkout"
        );
        assert!(
            person.contains(tool),
            "{tool} is missing in a local checkout"
        );
    }
}

/// A command a turn left running goes on between turns: the next turn
/// types to it and reads what it wrote, though that turn builds its own
/// tools.
#[test]
fn a_command_left_running_goes_on_in_the_next_turn() {
    let dir = tempfile::tempdir().unwrap();
    let llm = ScriptedModel::new()
        .turn(|t| {
            t.tool_call(
                "codemode",
                common::script_call(
                    "exec_command",
                    &serde_json::json!({ "cmd": "cat", "tty": true,
                                         "yield_time_ms": 250 }),
                ),
            )
        })
        .turn(|t| t.text("cat runs"))
        .turn(|t| {
            t.tool_call(
                "codemode",
                common::script_call(
                    "write_stdin",
                    &serde_json::json!({ "process_id": 1, "chars": "hello\n",
                                         "yield_time_ms": 500 }),
                ),
            )
        })
        .turn(|t| t.text("it answered"));
    let (host, mut events) = host_on(llm.clone(), dir.path());
    let main = top_level(&host, "start cat");
    finish_run(&host, &mut events, &main);
    host.block_on(host.resume(&main, "type to it", &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &main);
    // What `write_stdin` answered: cat's echo of what it was typed. The
    // model's own call holds "hello" too, so only the result counts.
    let answered: String = llm
        .requests()
        .last()
        .unwrap()
        .transcript
        .iter()
        .filter_map(|message| match message {
            heiko_ai::message::Message::ToolResult(result)
                if result.tool_name == "codemode" =>
            {
                Some(result.content.iter().filter_map(|block| match block {
                    heiko_ai::message::InputBlock::Text(text) => {
                        Some(text.text.clone())
                    }
                    _ => None,
                }))
            }
            _ => None,
        })
        .flatten()
        .collect();
    assert!(answered.contains("hello"), "{answered}");
    assert!(!answered.contains("No process"), "{answered}");
    llm.assert_exhausted();
}

/// The interface's state for plugins (ADR 0045) is saved as it changes,
/// and a host made again over the same files has it as it was left.
#[test]
fn the_interfaces_state_comes_back_after_a_restart() {
    use heiko_ui_plugin::UiEvent;

    let dir = own_dir();
    let make = || {
        let rt = runtime();
        let store = rt.block_on(heiko_store_sqlite::memory()).unwrap();
        let config = HostConfig {
            credentials: Credentials::new(
                fresh_repo_list().with_extension("config"),
            ),
            settings: fresh_repo_list().with_extension("models"),
            ..host_config(&dir)
        };
        let agent = Agent::new(ScriptedModel::new()).name("coder");
        heiko_host_app::install();
        Host::with_agent(rt, agent, store, config).unwrap().0
    };
    let set = |key: &str, value: Option<serde_json::Value>| UiEvent {
        plugin: "heiko-goal".into(),
        key: key.into(),
        value,
    };

    let first = make();
    assert_eq!(first.ui_state(), heiko_ui_plugin::UiState::default());
    for event in [
        set("open", Some(serde_json::json!(true))),
        set("draft", Some(serde_json::json!("half a goal"))),
        set("open", None),
    ] {
        heiko_testing::block_on_io(first.set_ui(&event)).unwrap();
    }
    let left = first.ui_state();
    assert_eq!(
        left.get("heiko-goal", "draft"),
        Some(&serde_json::json!("half a goal"))
    );
    assert_eq!(left.get("heiko-goal", "open"), None);
    drop(first);

    assert_eq!(make().ui_state(), left);
}

/// What heiko-chatgpt says of the sign-ins, from its data in the host's
/// catalog.
fn chatgpt_of(host: &Host) -> heiko_chatgpt::ui::Data {
    let catalog = host.block_on(host.catalog());
    serde_json::from_value(
        catalog.plugin_data[heiko_chatgpt::NAME].json().clone(),
    )
    .unwrap()
}

/// A provider that offers `models` and runs nothing: what a host given
/// its own agent fits choices to.
struct Offers(Vec<heiko_ui_plugin::provider::ModelOption>);

impl heiko_ui_plugin::provider::Provider for Offers {
    fn label(&self) -> Option<String> {
        None
    }

    fn llm(&self) -> Option<std::sync::Arc<dyn heiko_ai::llm::Llm>> {
        None
    }

    fn models(&self) -> Vec<heiko_ui_plugin::provider::ModelOption> {
        self.0.clone()
    }

    fn stopped(&self) -> Option<heiko_ui_plugin::provider::Stopped> {
        None
    }

    fn cache_lapse<'a>(
        &'a self,
        _: &'a str,
    ) -> heiko_ui_plugin::provider::Lapse<'a> {
        Box::pin(std::future::ready(None))
    }
}

/// `id` as the model table has it, offered.
fn offered(id: &str) -> heiko_ui_plugin::provider::ModelOption {
    let model = heiko_ai::model::find(id).expect("in the model table");
    heiko_ui_plugin::provider::ModelOption {
        id: model.id.clone(),
        name: Some(model.name.clone()),
        context: model.context_window,
        reasoning: model.reasoning,
        speeds: Vec::new(),
        efforts: model.efforts.clone(),
        provider: String::new(),
        provider_label: String::new(),
        tier: None,
    }
}

/// Injecting a store fault at any Hegel-drawn call index during
/// `Host::start` (one-shot or sticky) never panics, never leaves the
/// run stuck in `host.is_running`, and allows subsequent runs to
/// succeed once storage recovers.
#[hegel::test(test_cases = 12)]
fn host_survives_injected_store_faults_and_recovers(tc: hegel::TestCase) {
    use hegel::generators as gs;
    use heiko_testing::store::{FaultKind, FaultyStore};

    let fault_at = tc.draw(gs::integers::<usize>().max_value(6));
    let sticky = tc.draw(gs::booleans());

    let llm = ScriptedModel::new()
        .turn(|t| t.text("first reply"))
        .turn(|t| t.text("recovered reply"));

    let runtime = runtime();
    let inner = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let faulty = FaultyStore::wrap(inner.clone());
    let root = tempfile::tempdir().unwrap();
    let (host, _events) =
        host_over(runtime, faulty.as_store(), llm, root.path());

    // Arm the fault right before starting the run so host construction
    // itself is exercised cleanly first.
    faulty.reset_counts();
    let kind = FaultKind::database("injected host store fault");
    if sticky {
        faulty.arm_from(fault_at, kind);
    } else {
        faulty.arm_at(fault_at, kind);
    }

    let first = host.block_on(host.start("hi", &ModelChoice::default(), REPO));
    if let Ok(ref view) = first {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while host.is_running(&view.id) && std::time::Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            !host.is_running(&view.id),
            "run stayed stuck in host.is_running after store fault (at={fault_at}, sticky={sticky}, calls={:?})",
            faulty.calls()
        );
    }

    // Reading history while storage may still be faulted must never panic.
    let history_res = host.block_on(host.history());
    if sticky && faulty.injected_faults() > 0 {
        assert!(
            history_res.is_err(),
            "sticky store fault must surface error from host.history()"
        );
    }

    // Once storage recovers, a fresh run through the same Host must
    // complete and persist `Status::Done`.
    faulty.clear_fault();
    let recovered = host
        .block_on(host.start("recover", &ModelChoice::default(), REPO))
        .expect("host must recover after store fault clears");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while host.is_running(&recovered.id) && std::time::Instant::now() < deadline
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        !host.is_running(&recovered.id),
        "recovered run did not finish within deadline"
    );
    let record = host
        .block_on(inner.run(&recovered.id.0))
        .unwrap()
        .expect("recovered run persisted");
    assert!(matches!(
        record.completion,
        Some(heiko_store::Completion::Done { .. })
    ));

    host.cancel_all();
    host.detach();
}

/// Helper: runs an idle chat through `Host::drive`, blasts `messages`
/// back-to-back into `events_tx` (simulating an offline phone replaying
/// queued `Outbox` `Say` events on reconnect), and asserts every message
/// completes sequentially with one accepted input and stream per message.
fn assert_sequential_say_burst(messages: &[String], hide: bool) {
    use heiko_ai::message::Message;
    use heiko_ui::host::HostOut;
    use heiko_ui_state::{HostCommand, WorkspaceEvent, update::HostUpdate};

    let mut llm = ScriptedModel::new().turn(|t| t.text("seed reply"));
    for (idx, _) in messages.iter().enumerate() {
        llm = llm.turn(move |t| {
            let t = if hide && idx == 0 {
                t.delay(Duration::from_millis(100))
            } else {
                t
            };
            t.text(format!("reply-{idx}"))
        });
    }

    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let root = tempfile::tempdir().unwrap();
    let (host, mut events) =
        host_over(runtime, store.clone(), llm, root.path());

    // Seed an initial finished chat so it is idle before the burst arrives.
    let seed = host
        .block_on(host.start("seed prompt", &ModelChoice::default(), REPO))
        .unwrap();
    crate::common::host::finish_run(&host, &mut events, &seed.id);
    host.take_unshown(&seed.id);
    let (host, mut channels) = host.drive(events);

    // Blast all queued messages back-to-back into the host driver loop.
    for text in messages {
        channels
            .events_tx
            .send(WorkspaceEvent::Command(HostCommand::Say {
                run: seed.id.clone(),
                text: text.clone(),
                model: ModelChoice::default(),
                images: Vec::new(),
                request: heiko_ui_state::RequestId::fresh(),
                class_a: None,
            }));
    }

    if hide {
        channels.events_tx.send(WorkspaceEvent::Command(
            HostCommand::CloseRun {
                run: seed.id.clone(),
                class_a: None,
            },
        ));
    }
    let mut completed_turns = 0usize;
    let mut accepted = Vec::new();
    let mut started = 0usize;
    let target_turns = messages.len();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while std::time::Instant::now() < deadline {
        match host.block_on(async {
            tokio::time::timeout(
                Duration::from_millis(50),
                channels.updates_rx.recv(),
            )
            .await
        }) {
            Ok(Some((HostOut::Streamed(RunEvent::RunEnd { run, .. }), _)))
                if run == seed.id =>
            {
                completed_turns += 1;
                if completed_turns >= target_turns {
                    break;
                }
            }
            Ok(Some((
                HostOut::Update(HostUpdate::Alert { title, message }),
                _,
            ))) => panic!("{title}: {message}"),
            Ok(Some((HostOut::Update(HostUpdate::Resumed(resume)), _)))
                if resume.run == seed.id =>
            {
                assert_eq!(
                    resume.input.source,
                    heiko_ai::message::InputSource::Person
                );
                let prompt = resume.input.prompt;
                assert_eq!(completed_turns, accepted.len());
                accepted.push(prompt);
            }
            Ok(Some((
                HostOut::Streamed(RunEvent::RunStart { run, .. }),
                _,
            ))) if run == seed.id => {
                started += 1;
                assert_eq!(accepted.len(), started);
            }
            Ok(None) => break,
            _ => {}
        }
    }
    assert_eq!(host.crdt_state().is_closed(&seed.id), Some(hide));
    assert_eq!(accepted, messages);
    assert_eq!(started, target_turns);
    assert_eq!(completed_turns, target_turns);

    let entries = host.block_on(store.transcript(&seed.id.0)).unwrap();
    let user_texts: Vec<String> = entries
        .iter()
        .filter_map(|e| match e {
            Message::User(user) => {
                Some(heiko_ui_state::view::user_words(&user.content))
            }
            _ => None,
        })
        .collect();
    // Skip the seed turn's prompt (which may include injected repo/skill
    // prelude blocks) and verify every queued burst message landed in exact
    // FIFO order.
    assert_eq!(
        &user_texts[1..],
        messages,
        "all burst messages must be processed sequentially in FIFO order"
    );

    let record = host.block_on(store.run(&seed.id.0)).unwrap().unwrap();
    assert!(matches!(
        record.completion,
        Some(heiko_store::Completion::Done { .. })
    ));
    assert_eq!(record.turns, 1 + target_turns as u32);

    channels.closed.cancel();
    drop(channels);
    host.cancel_all();
    host.detach();
}

#[test]
fn back_to_back_say_on_idle_chat_runs_sequentially_without_error() {
    assert_sequential_say_burst(
        &[
            "first offline msg".to_owned(),
            "second offline msg".to_owned(),
            "third offline msg".to_owned(),
        ],
        false,
    );
}

#[test]
fn hiding_a_chat_preserves_queued_messages_and_their_session() {
    assert_sequential_say_burst(
        &["one".into(), "two".into(), "three".into()],
        true,
    );
}

#[hegel::test(test_cases = 12)]
fn offline_say_burst_on_idle_chat_processes_all_messages_in_order(
    tc: hegel::TestCase,
) {
    use hegel::generators as gs;

    let count = tc.draw(gs::integers::<usize>().min_value(2).max_value(4));
    let messages: Vec<String> =
        (0..count).map(|i| format!("offline-msg-{i}")).collect();
    assert_sequential_say_burst(&messages, false);
}

#[test]
fn recursive_inference_reads_the_sessions_tree_without_a_writable_run() {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "--quiet"]);
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/main.txt"), "orchard-417\n").unwrap();
    git(root.path(), &["add", "src/main.txt"]);
    git(root.path(), &["commit", "--quiet", "-m", "seed"]);
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("codemode", serde_json::json!({
            "code": r#"
local result = tools.infer({task="Read the first file in src", context={}, depth=1})
local trace = tools.context({op="read", trace_id=result.trace_id})
return trace.text"#,
        })))
        .turn(|t| t.tool_call("codemode", serde_json::json!({
            "code": r#"
local listed = tools.repo_list({prefix = "src/"})
local file = tools.repo_read({path = listed.files[1]})
assert(file.rev == listed.rev)
return {path = file.path, content = file.content}"#,
        })))
        .turn(|t| t.text("inspected the file"))
        .turn(|t| t.text("done"));
    let (host, mut events) = host_on(llm.clone(), root.path());
    let run = common::host::start_and_finish(
        &host,
        &mut events,
        "Inspect this repository",
    );
    let requests = llm.requests();
    assert_eq!(requests.len(), 4);
    let child = &requests[2];
    let seen = serde_json::to_string(&child.transcript).unwrap();
    assert!(seen.contains("orchard-417"), "{seen}");
    assert!(seen.contains("src/main.txt"), "{seen}");
    assert_eq!(child.settings.tools.len(), 1);
    assert_eq!(child.settings.tools[0].name, "codemode");
    let text = serde_json::to_string(&requests[3].transcript).unwrap();
    assert!(
        text.contains("# Inference trace") && text.contains("orchard-417"),
        "{text}"
    );
    let dir = host.block_on(host.workspace(&run)).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.join("src/main.txt")).unwrap(),
        "orchard-417\n"
    );
    assert!(!dir.join(REPO).exists());
    assert!(!dir.join(".heiko/context.md").exists());
    assert!(!dir.join(".heiko/crew").exists());
    assert!(!dir.join("traces").exists());
    let history = host.block_on(host.history()).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].id, run);
    llm.assert_exhausted();
}

#[test]
fn a_session_without_a_checkout_keeps_private_files_and_recursive_tools() {
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write",serde_json::json!({"path":"note.txt","content":"lilac-883"})))
        .turn(|t| {
            t.tool_call(
                "codemode",
                serde_json::json!({
                    "code": r#"return tools.infer({task="Read this note", context={text="inner-431"}, depth=1})"#,
                }),
            )
        })
        .turn(|t| t.text("handled-431"))
        .turn(|t| t.text("done"))
        .turn(|t| {
            t.tool_call(
                "codemode",
                serde_json::json!({
                    "code": r#"return tools.read({path="note.txt"})"#,
                }),
            )
        })
        .turn(|t| t.text("finished"));
    let (host, mut events) = host(llm.clone());
    let owner = heiko_ui_plugin::OwnerId::Personal;
    let choice = ModelChoice::default();
    let view = host
        .block_on(host.start_scoped("Take notes", &choice, &owner, None, None))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    let requests = llm.requests();
    let settings = format!(
        "{:?} {:?}",
        requests[0].settings.tools, requests[0].transcript
    );
    assert!(settings.contains("codemode"), "{settings}");
    for denied in ["exec_command", "write_stdin", "vcs_commit"] {
        assert!(
            !settings.contains(denied),
            "{denied} available in {settings}"
        );
    }
    assert!(!instructions_of(&requests[0]).contains("Use the vcs tools"));
    assert_eq!(requests.len(), 4);
    assert!(!instructions_of(&requests[2]).contains("tools.repo_read"));
    let result = serde_json::to_string(&requests[3].transcript).unwrap();
    assert!(result.contains("handled-431"), "{result}");
    let dir = host.block_on(host.workspace(&view.id)).unwrap();
    assert!(!dir.join(".heiko/context.md").exists());
    assert!(!dir.join(".heiko/crew").exists());
    let note = dir.join("note.txt");
    assert_eq!(std::fs::read_to_string(&note).unwrap().trim(), "lilac-883");
    std::fs::write(&note, "spring-246").unwrap();
    host.block_on(host.resume(&view.id, "What was my note?", &choice))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    let requests = llm.requests();
    assert_eq!(requests.len(), 6);
    let result = serde_json::to_string(&requests[5].transcript).unwrap();
    assert!(result.contains("spring-246"), "{result}");
    llm.assert_exhausted();
}

#[cfg(unix)]
#[test]
fn resuming_keeps_unsaved_files_and_broken_symlinks() {
    let llm = ScriptedModel::new()
        .turn(|t| t.text("ready"))
        .turn(|t| t.text("resumed"));
    let (host, mut events) = host(llm);
    let owner = heiko_ui_plugin::OwnerId::Personal;
    let view = host
        .block_on(host.start_scoped(
            "capture",
            &ModelChoice::default(),
            &owner,
            None,
            None,
        ))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    let dir = host.block_on(host.workspace(&view.id)).unwrap();
    assert_eq!(
        dir.file_name().unwrap().to_str().unwrap(),
        view.id.storage_key()
    );
    let path = dir.join("observations");
    std::fs::write(&path, "unsaved").unwrap();
    std::os::unix::fs::symlink("missing", dir.join("reference")).unwrap();
    host.block_on(host.resume(&view.id, "resume", &ModelChoice::default()))
        .unwrap();
    finish_run(&host, &mut events, &view.id);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "unsaved");
    assert!(dir.join("reference").is_symlink());
}

#[test]
fn rejected_resume_emits_no_turn_and_keeps_the_last_model() {
    use heiko_testing::store::{FaultKind, FaultyStore, StoreOp};
    let runtime = runtime();
    let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
    let faulty = FaultyStore::wrap(store.clone()).fail_op(
        StoreOp::ReopenRun,
        0,
        FaultKind::Database("resume refused".into()),
    );
    let root = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.text("seed reply"))
        .turn(|t| t.text("retried"));
    let (host, mut events) =
        host_over(runtime, faulty.as_store(), model, root.path());
    let id = crate::common::host::start_and_finish(&host, &mut events, "hello");
    let before = host.block_on(store.run(&id.0)).unwrap().unwrap();
    let choice = host.choice_of(&id);
    let retry = ModelChoice::new(
        "different-model",
        Effort::Exact(heiko_ai::responses::request::ReasoningEffort::High),
    );
    let result = host.block_on(host.resume(&id, "try once", &retry));
    assert!(result.is_err());
    assert_eq!(faulty.injected_faults(), 1);
    assert_eq!(host.block_on(store.run(&id.0)).unwrap().unwrap(), before);
    assert_eq!(host.choice_of(&id), choice);
    assert!(!host.is_running(&id));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    faulty.clear_fault();
    host.block_on(host.resume(&id, "try again", &choice))
        .unwrap();
    assert!(
        matches!(events.try_recv(),Ok(heiko_ui::host::SessionEvent::Resumed(resume)) if resume.run==id)
    );
    finish_run(&host, &mut events, &id);
}

/// Restore a queued event and return the delivery the scheduler actually made.
fn scheduled_inbox(
    data: &Path,
    model: ScriptedModel,
    kind: heiko_agents::event::Kind,
) -> (
    std::sync::Arc<Host>,
    heiko_ui::host::HostChannels,
    heiko_ui_plugin::Turn,
) {
    use heiko_agents::{
        clock::{Clock, SystemClock},
        event::{Batch, Event},
    };
    use heiko_ui_plugin::{HOST_RECORD, HostEntry};

    let event = Event {
        trigger: "triage".into(),
        kind,
        id: "r:12".into(),
        at: 3600,
        data: serde_json::json!({"args":"check the queue"}),
    };
    let id = {
        let (host, _events) = reopen(data, model.clone());
        let id = register(&host, "reader");
        host.detach();
        let store = heiko_agents::state::Store::at(
            host.plugin_dir(heiko_agents::NAME).join("agents"),
        );
        host.block_on(
            store.update(id, |state| state.waiting.push(event.clone())),
        )
        .unwrap();
        id
    };
    let (host, events) = reopen(data, model);
    let (host, channels) = host.drive(events);
    let chat = host
        .block_on(host.plugin_act(
            heiko_agents::NAME,
            serde_json::json!({"act":"for", "agent":id, "operation":"chat"}),
        ))
        .unwrap()
        .unwrap();
    let run = chat["run"].as_str().unwrap().to_owned();
    let request = host.block_on(async {
        tokio::time::timeout(WAIT, async {
            loop {
                let rows = host
                    .host_cx()
                    .store
                    .records(&run, HOST_RECORD)
                    .await
                    .unwrap();
                for row in rows {
                    if let HostEntry::Delivered { request, .. } =
                        serde_json::from_str(&row).unwrap()
                    {
                        return request;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    });
    wait_until_done(&host, &RunId(run.clone().into()));
    let batch = Batch::from(event);
    let turn = heiko_ui_plugin::Turn {
        request,
        run,
        actor: batch.actor(id),
        input: batch.input(SystemClock.offset(SystemClock.now())),
        model: ModelChoice::default().model,
        effort: heiko_ai::responses::request::ReasoningEffort::Low,
    };
    (host, channels, turn)
}

#[test]
fn an_inbox_delivery_survives_a_lost_reply_and_a_later_turn() {
    let data = tempfile::tempdir().unwrap();
    let model = ScriptedModel::new()
        .turn(|t| t.text("accepted"))
        .turn(|t| t.text("answer"))
        .turn(|t| t.text("direct"));
    let (event, peer, direct) = {
        let (host, channels, event) = scheduled_inbox(
            data.path(),
            model.clone(),
            heiko_agents::event::Kind::Command,
        );
        let id = event.actor.id;
        let peer = register(&host, "writer");
        let service = host.conversations();
        let run = RunId(event.run.clone().into());
        assert!(model.requests()[0].transcript.iter().any(
                |message| matches!(
                    message, heiko_ai::message::Message::User(user)
                        if heiko_ui_state::view::user_words(&user.content) == event.input.text
                )
            ));
        // Pausing automatic deliveries must not block the person.
        host.block_on(host.plugin_act(
            heiko_agents::NAME,
            serde_json::json!({"act":"for","agent":id,"operation":{"delivery":"pause"}}),
        )).unwrap();
        // Identical words from the person must stay an ordinary message.
        host.block_on(host.resume(
            &run,
            event.input.text.clone(),
            &ModelChoice::default(),
        ))
        .unwrap();
        wait_until_done(&host, &run);
        let direct = host
            .block_on(service.start(id.scope(), "Work separately".into(), None))
            .unwrap();
        wait_until_done(&host, &RunId(direct.clone().into()));
        channels.closed.cancel();
        drop(channels);
        host.detach();
        (event, peer, direct)
    };

    // Nothing in RAM, the title, or the most recent turn can be a receipt.
    let (host, events) = reopen(data.path(), model.clone());
    let (host, channels) = host.drive(events);
    let service = host.conversations();
    let run = RunId(event.run.clone().into());
    let history = host.block_on(host.history()).unwrap();
    let saved = history.iter().find(|view| view.id == run).unwrap();
    let mut inputs = saved
        .items
        .iter()
        .filter(|item| matches!(item, Item::User(_) | Item::Events(_)));
    assert_eq!(
        inputs.next(),
        Some(&Item::Events(Box::new(event.input.card.clone())))
    );
    assert_eq!(inputs.next(), Some(&Item::User(event.input.text.clone())));
    assert_eq!(inputs.next(), None);
    assert!(
        host.block_on(service.received(
            event.actor.id,
            &event.run,
            event.request
        ))
        .unwrap()
    );
    assert!(
        !host
            .block_on(service.received(
                event.actor.id,
                &event.run,
                heiko_ui_plugin::host::RequestId::fresh()
            ))
            .unwrap()
    );
    assert!(
        host.block_on(service.received(peer, &event.run, event.request))
            .is_err()
    );
    // A direct chat is in the same workspace but cannot become the Inbox,
    // accept a pending delivery or acknowledge its receipt.
    let agent = event.actor.id;
    assert!(host.block_on(service.chat(agent, Some(&direct))).is_err());
    assert!(
        host.block_on(service.received(agent, &direct, event.request))
            .is_err()
    );
    assert!(
        host.block_on(service.turn(heiko_ui_plugin::Turn {
            run: direct,
            ..event.clone()
        }))
        .is_err()
    );
    let mut foreign = event.clone();
    foreign.actor = heiko_ui_plugin::agents::Actor::direct(peer);
    assert!(host.block_on(service.turn(foreign)).is_err());
    assert_eq!(
        host.block_on(service.turn(event.clone())).unwrap(),
        heiko_ui_plugin::Waking::Started
    );
    wait_until_done(&host, &run);
    assert_eq!(
        model.requests().len(),
        3,
        "an acknowledged delivery ran twice"
    );

    // A fresh request ID alone does not prove there is a pending delivery.
    let next = heiko_ui_plugin::Turn {
        request: heiko_ui_plugin::host::RequestId::fresh(),
        ..event
    };
    assert!(host.block_on(service.turn(next)).is_err());
    model.assert_exhausted();
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

#[test]
fn plugin_starts_stay_with_the_owner_and_never_acquire_a_default_checkout() {
    let model = ScriptedModel::new()
        .turn(|t| t.text("hello"))
        .turn(|t| t.text("done"));
    let (host, events) = host(model.clone());
    let agent = register(&host, "dispatch");
    let local = heiko_ui_plugin::OwnerId::Personal;
    let (host, channels) = host.drive(events);
    let service = host.conversations();
    for owner in [local, agent.scope()] {
        let chat = host
            .block_on(service.start(owner, "hello".into(), None))
            .unwrap();
        let run = RunId(chat.into());
        wait_until_done(&host, &run);
        let history = host.block_on(host.history()).unwrap();
        let view = history.iter().find(|view| view.id == run).unwrap();
        assert_eq!(view.owner, owner);
        assert_eq!(view.checkout, None);
    }
    assert!(
        instructions_of(model.requests().last().unwrap())
            .contains("Your name is dispatch.")
    );
    model.assert_exhausted();
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

mod team;

/// The plugin service must deliver messages even when nobody drains the UI.
#[test]
fn plugin_steering_reaches_idle_and_live_sessions_without_a_frontend() {
    let model = ScriptedModel::new()
        .turn(|t| t.text("seed"))
        .turn(|t| t.delay(Duration::from_millis(600)).text("working"))
        .turn(|t| t.text("done"));
    let (host, mut events) = host(model.clone());
    let id = crate::common::host::start_and_finish(&host, &mut events, "hello");
    host.take_unshown(&id);
    let owner = heiko_ui_plugin::OwnerId::Personal;
    let peer = register(&host, "nudge");
    let (host, channels) = host.drive(events);
    let service = host.conversations();
    host.block_on(async {
        tokio::time::timeout(Duration::from_secs(10), async {
            assert!(
                service
                    .steer(peer.scope(), id.clone(), "intrude".into())
                    .await
                    .is_err()
            );
            assert_eq!(model.requests().len(), 1);
            service
                .steer(owner, id.clone(), "idle input".into())
                .await
                .unwrap();
            assert!(service.running(&id.0));
            assert!(
                service
                    .steer(peer.scope(), id.clone(), "intrude".into())
                    .await
                    .is_err()
            );
            service
                .steer(owner, id.clone(), "live input".into())
                .await
                .unwrap();
            assert!(
                service
                    .steer(owner, RunId("missing".into()), "refuse me".into())
                    .await
                    .is_err()
            );
        })
        .await
        .expect("steering waited for the frontend");
    });
    wait_until_done(&host, &id);
    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    let last =
        serde_json::to_string(&requests.last().unwrap().transcript).unwrap();
    assert!(!last.contains("intrude"));
    for text in ["idle input", "live input"] {
        assert_eq!(last.matches(text).count(), 1, "{text}");
    }
    channels.closed.cancel();
    drop(channels);
    host.detach();
}

#[test]
fn saving_an_output_after_restart_uses_its_owner_and_handed_version() {
    use heiko_luau_plugins::{Act, NAME, names::OUTPUTS};
    use heiko_ui_plugin::OwnerId;
    use serde_json::json;
    const FILE: &str = "summary  file.md";
    let data = tempfile::tempdir().unwrap();
    let downloads = data.path().join("home/Downloads");
    std::fs::create_dir_all(&downloads).unwrap();
    std::fs::write(downloads.join(FILE), "mine").unwrap();
    let publish = || common::script_call("output", &json!({"path": FILE}));
    let llm = ScriptedModel::new()
        .turn(|t| t.tool_call("write", write_x(FILE)))
        .turn(move |t| t.tool_call("codemode", publish()))
        .turn(|t| t.tool_call("write", json!({"path":FILE,"content":"new"})))
        .turn(move |t| t.tool_call("codemode", publish()))
        .turn(|t| t.text("ready"));
    let (owner, run) = {
        let (host, mut events) = reopen(data.path(), llm.clone());
        let host = host
            .with_repository(REPO, jj_repo(fresh_checkout()))
            .unwrap();
        let agent = register(&host, "reporter");
        let repo = host.block_on(host.catalog()).repo(REPO).unwrap().id.clone();
        let start = host
            .block_on(host.start_as(
                "hand over the report",
                &ModelChoice::default(),
                agent,
                Some(&repo),
                None,
            ))
            .unwrap();
        finish_run(&host, &mut events, &start.id);
        (agent.scope(), start.id)
    };
    llm.assert_exhausted();
    let (host, _events) = reopen(data.path(), llm);
    let outputs = |owner| {
        host.block_on(host.catalog()).owner(owner).unwrap().data.0
            [OUTPUTS]["outputs"]
            .clone()
    };
    let personal = OwnerId::Personal;
    assert_eq!(outputs(personal), json!([]));
    let rows = outputs(owner);
    assert_eq!(rows[0]["path"], FILE, "{rows}");
    assert_eq!(rows[0]["version"], 2);
    let save = |scope: OwnerId, version: u32| {
        let action = Act::PageAction {
            plugin: OUTPUTS.into(),
            scope: scope.into(),
            action: "save".into(),
            args: json!({"run":run,"path":FILE,"version":version}),
        };
        host.block_on(
            host.plugin_act(NAME, serde_json::to_value(action).unwrap()),
        )
    };
    assert!(save(personal, 2).is_err());
    assert!(save(owner, 1).is_err());
    assert_eq!(std::fs::read_dir(&downloads).unwrap().count(), 1);
    save(owner, 2).unwrap();
    assert_eq!(
        std::fs::read_to_string(downloads.join(FILE)).unwrap(),
        "mine"
    );
    assert_eq!(
        std::fs::read_to_string(downloads.join("summary  file (2).md"))
            .unwrap(),
        "new"
    );
    assert_eq!(outputs(owner)[0]["state"], "saved");
}

#[test]
fn a_phone_can_override_models_only_for_shared_plugins() {
    use heiko_ui_state::{
        HostCommand,
        models::{InferenceOverride, InferenceTarget},
        phones::PhoneUp,
    };

    heiko_host_app::install();
    for (plugin, allowed) in
        [(heiko_phones::NAME, false), (heiko_direnv::NAME, true)]
    {
        let up = PhoneUp::Command(HostCommand::SetInference {
            target: InferenceTarget::Plugin(
                plugin.to_owned().try_into().unwrap(),
            ),
            choice: Some(InferenceOverride::Off),
        });
        let sent = heiko_crdt::canonical::encode(&up).unwrap();
        assert_eq!(heiko_ui::mirror::from_phone(sent), allowed.then_some(up));
    }
}

#[test]
fn phone_edits_cannot_import_desktop_settings_in_their_deltas() {
    use heiko_crdt::{HlcClock, ReplicaId, WallNanos, canonical};
    use heiko_ui_state::{
        HostCommand,
        class_a::ClassAState,
        phones::PhoneUp,
        update::computer_only,
        workspace::ClassAEdit,
    };
    heiko_host_app::install();
    let private = heiko_phones::NAME;
    assert!(computer_only(private));
    let replica = ReplicaId::random();
    let mut clock = HlcClock::new(replica);
    let mut state = ClassAState::new();
    for key in ["visible", "title.draft"] {
        state.set_ui(
            private,
            key,
            Some(serde_json::json!("private")),
            replica,
            clock.tick(WallNanos::ZERO),
        );
    }
    let run = heiko_agent::tool::RunId("shared".into());
    let stamp = clock.tick(WallNanos::ZERO);
    let expected = state.set_closed(&run, true, replica, stamp);
    let event = PhoneUp::Command(HostCommand::CloseRun {
        run,
        class_a: Some(ClassAEdit::new(stamp, state.clone())),
    });
    let wire = |up| {
        heiko_ui::mirror::from_phone(canonical::encode(&up).unwrap()).unwrap()
    };
    let sync = wire(PhoneUp::SyncClassA(Box::new(state)));
    assert_eq!(sync, PhoneUp::SyncClassA(Box::new(expected.clone())));
    let PhoneUp::Command(HostCommand::CloseRun {
        class_a: Some(edit),
        ..
    }) = wire(event)
    else {
        panic!("a shared close must still be delivered");
    };
    assert_eq!(*edit.delta, expected);
}

#[test]
fn the_phone_catalog_has_no_second_copy_of_computer_only_settings() {
    use heiko_ui_state::update::{HostUpdate, computer_only};
    const PRIVATE: &str = "private-desktop-marker";
    const SHARED: &str = "shared-marker";
    let dir = tempfile::tempdir().unwrap();
    let (host, _events) =
        common::host::host_in_memory(dir.path(), ScriptedModel::new());
    assert!(computer_only(heiko_phones::NAME));
    assert!(!computer_only(heiko_direnv::NAME));
    let host = host
        .with_plugin_settings(
            heiko_phones::NAME,
            serde_json::json!({"marker":PRIVATE}),
        )
        .with_plugin_settings(
            heiko_direnv::NAME,
            serde_json::json!({"marker":SHARED}),
        );
    let catalog = host.block_on(host.catalog());
    assert_eq!(
        catalog.settings.defaults[heiko_phones::NAME].json()["marker"],
        PRIVATE
    );
    let bytes = heiko_crdt::canonical::encode(
        &HostUpdate::catalog(catalog).for_phones(),
    )
    .unwrap();
    let sent = String::from_utf8_lossy(&bytes);
    assert!(sent.contains(SHARED));
    assert!(!sent.contains(PRIVATE));
}

#[test]
fn saving_model_choices_preserves_plugin_changes_made_since_the_form_opened() {
    let dir = tempfile::tempdir().unwrap();
    let open =
        || common::host::host_in_memory(dir.path(), ScriptedModel::new());
    let plugin = heiko_direnv::NAME;
    let config = serde_json::json!({"repos":{"docs":false}});
    {
        let (host, _events) = open();
        let mut choices = host.models().settings;
        host.block_on(host.save_plugin_settings(
            plugin,
            heiko_ui_plugin::SettingsEdit::Defaults(config.clone()),
        ))
        .unwrap();
        choices.set_hidden("gpt-6-luna", true);
        host.block_on(host.save_settings(choices)).unwrap();
    }
    let (host, _events) = open();
    let catalog = host.block_on(host.catalog());
    assert!(
        catalog
            .models
            .settings
            .hidden
            .iter()
            .any(|m| m == "gpt-6-luna")
    );
    assert_eq!(catalog.settings.defaults[plugin].json(), &config);
}

#[test]
fn concurrent_agent_defaults_preserve_both_fields_after_reopening() {
    use heiko_agents::{NAME, ReasoningEffort, Settings};
    use serde_json::json;

    let dir = tempfile::tempdir().unwrap();
    let open =
        || common::host::host_in_memory(dir.path(), ScriptedModel::new());
    let check = |host: &Host| {
        let catalog = host.block_on(host.catalog());
        let defaults = catalog.settings.defaults[NAME].get::<Settings>();
        assert_eq!(defaults.model.as_deref(), Some("gpt-6.2-sol"));
        assert_eq!(defaults.effort, ReasoningEffort::High);
    };
    {
        let (host, _events) = open();
        let edit = |field: &str, value: &str| {
            host.plugin_act(
                NAME,
                json!({
                    "act":"defaults","change":{"field":field,"value":value}
                }),
            )
        };
        let (model, effort) = host.block_on(async {
            tokio::join!(edit("model", "gpt-6.2-sol"), edit("effort", "high"))
        });
        model.unwrap();
        effort.unwrap();
        check(&host);
    }
    let (host, _events) = open();
    check(&host);
}

#[test]
fn an_owner_override_is_visible_only_after_save_and_can_return_to_defaults() {
    use heiko_ui_plugin::{OwnerId, Scope, SettingsEdit};
    let data = tempfile::tempdir().unwrap();
    heiko_host_app::install();
    let open = || {
        let runtime = runtime();
        let store = runtime.block_on(heiko_store_sqlite::memory()).unwrap();
        Host::with_agent(
            runtime,
            Agent::new(ScriptedModel::new()).name("coder"),
            store,
            host_config(data.path()),
        )
        .unwrap()
    };
    let path = host_config(data.path()).settings;
    let name = heiko_luau_plugins::NAME;
    let defaults = serde_json::json!({"plugins":{"report":{"format":"long"}}});
    let custom = serde_json::json!({"plugins":{"report":{"format":"brief"}}});
    let read = |host: &Host, owner| {
        host.block_on(host.catalog())
            .settings
            .read(name, Scope::Owner(owner))
            .unwrap()
    };
    let agent = {
        let (host, _events) = open();
        let host = host.with_plugin_settings(name, defaults.clone());
        let agent = register(&host, "reporter").scope();
        let edit = || Scope::Owner(agent).set(custom.clone());

        // A directory at the file path forces a real write error.
        std::fs::create_dir(&path).unwrap();
        assert!(
            host.block_on(host.save_plugin_settings(name, edit()))
                .is_err()
        );
        assert_eq!(read(&host, agent), defaults);
        std::fs::remove_dir(&path).unwrap();

        host.block_on(host.save_plugin_settings(name, edit()))
            .unwrap();
        assert_eq!(read(&host, OwnerId::Personal), defaults);
        assert_eq!(read(&host, agent), custom);
        agent
    };
    {
        let (host, _events) = open();
        assert_eq!(read(&host, agent), custom);
        assert_eq!(read(&host, OwnerId::Personal), defaults);
        host.block_on(
            host.save_plugin_settings(name, SettingsEdit::Inherit(agent)),
        )
        .unwrap();
    }
    let (host, _events) = open();
    assert_eq!(read(&host, agent), defaults);
}
