use heiko_agent::tool::RunId;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{RunStatus, RunView},
    workspace::{HostCommand, WorkspaceEvent},
};
use rune::Ime;

use super::{harness::*, *};
use crate::shell::root::{Catalog as Roots, Choice};

fn seeded_run_state(width: f32, height: f32, phone: bool) -> RuneShellState {
    let mut state = workspace(width);
    state.window_size = (width, height);
    state.set_phone_preview(phone);
    let mut run_a = RunView::new(
        RunId("run-a".into()),
        "Inbox item A",
        "coder",
        "gpt-6-luna",
    )
    .in_owner(heiko_ui_plugin::OwnerId::Personal, "heiko");
    run_a.status = RunStatus::Running;
    let mut run_b = RunView::new(
        RunId("run-b".into()),
        "Inbox item B",
        "coder",
        "gpt-6-luna",
    )
    .in_owner(heiko_ui_plugin::OwnerId::Personal, "heiko");
    run_b.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run_a, run_b]), 0);
    state.select_owner(heiko_ui_plugin::OwnerId::Personal);
    state.take_workspace_events();
    state
}

#[test]
fn a_long_transcript_reads_the_window_i_scroll_to() {
    const LIST: &str = "client-list-run-transcript";
    for width in [1280., 390.] {
        let mut state = seeded_run_state(width, 800., width < 720.);
        let id = RunId("run-a".into());
        state.update_workspace(|ws| {
            let run = ws.synced.runs.iter_mut().find(|r| r.id == id).unwrap();
            run.items = (0..400)
                .map(|i| {
                    heiko_ui_state::view::Item::Text(format!(
                        "Transcript row {i}"
                    ))
                })
                .collect();
            ((), vec![])
        });
        state.navigate_workspace(Route::Run(id));
        let mut roots = Roots::default();
        let root = register_default_root(&mut roots);
        let mut runner = RuneScreenRunner::with_root(
            state,
            (width, 800.),
            &roots,
            &Choice::Installed(root),
        )
        .unwrap();
        runner.settle();
        let visible = |runner: &RuneScreenRunner, i| {
            runner.elements().iter().any(|e| {
                let title = format!("Transcript row {i}");
                !e.exiting
                    && e.visible[3] > 0.
                    && (e.label.as_ref() == Some(&title)
                        || e.text.as_ref() == Some(&title))
            })
        };
        assert!(visible(&runner, 399), "initial tail at {width}");
        for first in [143, 0, 222] {
            runner.scroll_to_y(LIST, first as f32 * 56.);
            assert!(
                visible(&runner, first + 1),
                "missing message {} at {width}",
                first + 1
            );
            assert!(!has_text(&runner, "Loading message…"));
            assert!(button_by_label(&runner, "Jump to latest").is_some());
        }

        let append = |runner: &mut RuneScreenRunner| {
            runner.state_mut().update_workspace(|ws| {
                let run = ws
                    .synced
                    .runs
                    .iter_mut()
                    .find(|r| &*r.id.0 == "run-a")
                    .unwrap();
                run.items.push(heiko_ui_state::view::Item::Text(format!(
                    "Transcript row {}",
                    run.items.len()
                )));
                ((), vec![])
            });
            runner.invalidate();
            runner.settle();
        };
        append(&mut runner);
        assert!(
            visible(&runner, 223),
            "new reply displaced reader at {width}"
        );
        let jump = button_by_label(&runner, "Jump to latest")
            .unwrap()
            .key
            .unwrap();
        runner.click(&jump).unwrap();
        runner.settle();
        assert!(visible(&runner, 400), "jump to last at {width}");
        append(&mut runner);
        assert!(
            visible(&runner, 401),
            "new reply hidden at the end at {width}"
        );
        assert!(button_by_label(&runner, "Jump to latest").is_none());
    }
}

#[test]
fn identical_messages_keep_distinct_ids_across_overlapping_windows() {
    use super::super::ui_state::run::TranscriptPosition::Reading;
    let mut state = seeded_run_state(1280., 800., false);
    let run = RunId("run-a".into());
    state.update_workspace(|ws| {
        let active = ws.synced.runs.iter_mut().find(|r| r.id == run).unwrap();
        active.items = vec![heiko_ui_state::view::Item::Text("Ok".into()); 400];
        ((), vec![])
    });
    state.navigate_workspace(Route::Run(run.clone()));
    let row = |state: &RuneShellState, first, index: usize| {
        let snapshot = super::super::ui_state::capture(
            state,
            (1280., 800.),
            false,
            Reading { first },
            None,
        )
        .snapshot;
        let page = snapshot.get("transcript_page").unwrap();
        let rows = page["rows"].as_array().unwrap();
        assert!(rows.len() <= 128);
        let start = page["start"].as_u64().unwrap() as usize;
        rows[index - start].clone()
    };
    let selected = row(&state, 90, 120)["id"].as_str().unwrap().to_owned();
    state.transcript_selected = Some((run, selected.clone()));
    let same = row(&state, 115, 120);
    assert_eq!(same["id"], selected);
    assert_eq!(same["selected"], true);
    assert_ne!(row(&state, 115, 119)["id"], selected);
    assert_eq!(row(&state, 115, 121)["selected"], false);
}

#[test]
fn full_chat_shows_and_sends_the_agents_current_model() {
    use heiko_ui_plugin::agents::{AgentId, NAME};
    use heiko_ui_state::catalog::OwnerCatalog;
    use serde_json::json;

    let mut state = seeded_run_state(390., 844., true);
    let id = AgentId::allocate();
    state.update_workspace(|ws| {
        ws.synced.catalog.owners =
            Some(OwnerCatalog::new([(id.scope(), "Milo")]));
        ws.synced.catalog.plugin_data.insert(
            NAME.into(),
            json!({"agents":[{
                "id":id, "name":"Milo", "purpose":"Plan the week",
                "status":{"state":"waiting"}, "triggers":[],
                "used_today":0, "grant":{"since":86400,"tokens":0}, "queued":0,
                "chat":"run-b", "model":"gpt-6-sol", "effort":"high"
            }]})
            .into(),
        );
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|run| run.id.0.as_ref() == "run-b")
            .unwrap();
        run.owner = id.scope();
        run.checkout = None;
        ((), vec![])
    });
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    let mut roots = Roots::default();
    let root = register_default_root(&mut roots);
    let mut runner = RuneScreenRunner::with_root(
        state,
        (390., 844.),
        &roots,
        &Choice::Installed(root),
    )
    .unwrap();
    runner.settle();
    assert!(has_text(&runner, "with gpt-6-sol · high"));
    runner.click("composer-input").unwrap();
    runner.ime(Ime::Commit("Add a page".into()));
    runner.click("composer-submit").unwrap();
    assert!(runner.state_mut().take_workspace_events().iter().any(
        |event| matches!(
            event, WorkspaceEvent::Command(HostCommand::Say { model, .. })
                if model.model == "gpt-6-sol" && model.effort.label() == "high"
        )
    ));
}

#[test]
fn client_run_ownership_shared_composer_single_dispatch_and_draft_isolation() {
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let mut state = seeded_run_state(1280.0, 800.0, false);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount installed default root");
    runner.settle();

    // Type draft on run-b, resize desktop -> phone -> desktop, and submit once.
    runner.click("composer-input").expect("focus composer");
    runner.ime(Ime::Commit("Steer run B once".into()));
    runner.state_mut().take_workspace_events();

    runner.resize(390.0, 844.0);
    runner.settle();
    assert_eq!(runner.state().composer_text(), "Steer run B once");

    runner.resize(1280.0, 800.0);
    runner.settle();

    // Dispatch through the mounted composer twice. The first click
    // consumes the draft and the second must be a no-op.
    runner.click("composer-submit").unwrap();
    runner.click("composer-submit").unwrap();
    let say_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::Command(HostCommand::Say { run, text, .. })
                    if run == &RunId("run-b".into())
                        && text == "Steer run B once"
            )
        })
        .collect();
    assert_eq!(
        say_events.len(),
        1,
        "1 submit on Run must emit exactly 1 Say targeting run-b"
    );

    // Switch to NewRun: Submit emits exactly 1 NewRun.
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.invalidate();
    runner.settle();
    runner
        .state_mut()
        .set_composer_text("Launch from shared composer");
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();
    runner.click("composer-submit").unwrap();
    let new_run_events: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter(|ev| {
            matches!(
                ev,
                WorkspaceEvent::Command(HostCommand::NewRun { prompt, .. })
                    if prompt == "Launch from shared composer"
            )
        })
        .collect();
    assert_eq!(
        new_run_events.len(),
        1,
        "1 click on NewRun must emit exactly 1 NewRun"
    );
}

fn run_composer() -> RuneScreenRunner {
    let mut state = seeded_run_state(1280., 800., false);
    state.navigate_workspace(Route::run_id("run-a"));
    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280., 800.),
        &roots,
        &Choice::Installed(installed),
    )
    .unwrap();
    runner.settle();
    runner
}

#[test]
fn mounted_composer_cannot_submit_the_next_draft_before_redraw() {
    let mut runner = run_composer();
    runner.set_composer("first");
    let [x, y, w, h] = runner
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("composer-submit") && !e.exiting)
        .unwrap()
        .rect;
    let state = runner.state_mut();
    state.navigate_workspace(Route::run_id("run-b"));
    state.set_composer_text("second");
    state.take_workspace_events();
    runner.click_xy(x + w / 2., y + h / 2.);
    let events = runner.state_mut().take_workspace_events();
    assert!(
        !events.iter().any(|event| matches!(
            event,
            WorkspaceEvent::Command(HostCommand::Say { .. })
        )),
        "{events:?}"
    );
    assert_eq!(runner.state().composer_text(), "second");
    runner.invalidate();
    runner.settle();
    runner.click("composer-submit").unwrap();
    assert!(runner.state_mut().take_workspace_events().iter().any(|event|
        matches!(event, WorkspaceEvent::Command(HostCommand::Say{run,text,..}) if run.0.as_ref()=="run-b" && text=="second")
    ));
}

fn pixel(color: [u8; 4]) -> rune::clipboard::ClipboardImage {
    rune::clipboard::ClipboardImage::from_rgba(1, 1, &color).unwrap()
}

#[test]
fn a_pending_clipboard_event_cannot_attach_to_the_next_run() {
    for focused in [false, true] {
        let mut runner = run_composer();
        if focused {
            runner.click("composer-input").unwrap();
        }
        let content = || {
            rune::ClipboardContent::new("").with_image(pixel([2, 3, 4, 255]))
        };
        runner
            .state_mut()
            .navigate_workspace(Route::run_id("run-b"));
        runner.paste_content(content());
        assert_eq!(
            runner.state().active_composer_image_count(),
            0,
            "focused={focused}"
        );
        runner.invalidate();
        runner.settle();
        runner.paste_content(content());
        assert_eq!(runner.state().active_composer_image_count(), 1);
        runner.open(Route::run_id("run-a"));
        assert_eq!(runner.state().active_composer_image_count(), 0);
    }
}

#[test]
fn clipboard_images_belong_to_one_draft_and_only_the_remaining_bytes_are_sent()
{
    let mut runner = run_composer();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sample.png");
    let files = || rune::ClipboardContent::new("").with_files([path.clone()]);
    runner.click("composer-input").unwrap();
    std::fs::write(&path, b"private text with an image extension").unwrap();
    runner.paste_content(files());
    assert_eq!(
        runner.state().active_composer_image_count(),
        0,
        "a file extension is not a parsed image"
    );
    std::fs::write(&path, pixel([1, 2, 3, 255]).png()).unwrap();
    runner.paste_content(files());
    assert_eq!(runner.state().active_composer_image_count(), 1);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(16 * 1024 * 1024 + 1)
        .unwrap();
    runner.paste_content(files());
    assert_eq!(
        runner.state().active_composer_image_count(),
        1,
        "over the Heiko image limit"
    );
    let image = pixel([5, 6, 7, 255]);
    let expected = crate::ComposerImage::from_bytes(
        "expected",
        "image/png",
        image.png(),
        None,
    )
    .into_image_content();
    runner.paste_content(rune::ClipboardContent::new("").with_image(image));
    assert_eq!(runner.state().active_composer_image_count(), 2);
    runner.open(Route::run_id("run-b"));
    assert_eq!(runner.state().active_composer_image_count(), 0);
    runner.open(Route::run_id("run-a"));
    runner.click("composer-attachment-remove-0").unwrap();
    assert_eq!(runner.state().active_composer_image_count(), 1);
    runner.state_mut().take_workspace_events();
    runner.click("composer-submit").unwrap();
    let sent: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::Say {
                run, images, ..
            }) => Some((run, images)),
            _ => None,
        })
        .collect();
    assert_eq!(sent, vec![(RunId("run-a".into()), vec![expected])]);
    assert_eq!(runner.state().active_composer_image_count(), 0);
}

#[test]
fn a_click_on_one_inbox_preview_cannot_follow_a_new_arrival() {
    use heiko_ui_client::activation::Effect;
    use heiko_ui_state::view::Item;

    use super::super::ui_dispatch::apply;
    let mut runner = run_composer();
    runner.state_mut().update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|run| run.id.0.as_ref() == "run-a")
            .unwrap();
        run.items.push(Item::Text("First".into()));
        ((), vec![])
    });
    runner.open(Route::inbox());
    let action = |kind: &str| {
        let live = live_root(&runner);
        let live = live.lock().unwrap();
        live.rendered
            .as_ref()
            .unwrap()
            .frame
            .targets
            .values()
            .find_map(|effect| match effect {
                Effect::Dispatch(value) if value["kind"] == kind => {
                    Some(value.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {kind}"))
    };
    let send = serde_json::json!({
        "kind": "inbox_preview_send",
        "run": "run-a",
    });
    let open = action("inbox_preview_open_run");
    let state = runner.state_mut();
    state.update_workspace(|ws| {
        assert_eq!(ws.inbox_preview_run().unwrap().id.0.as_ref(), "run-a");
        let mut new =
            RunView::new(RunId("other".into()), "Other", "coder", "model");
        new.owner = ws.owner;
        new.items.push(Item::Text("New arrival".into()));
        ws.synced.runs.insert(0, new);
        assert_eq!(ws.inbox_preview_run().unwrap().id.0.as_ref(), "other");
        ((), vec![])
    });
    state.set_composer_text("private draft");
    state.take_workspace_events();
    apply(state, send);
    assert_eq!(state.composer_text(), "private draft");
    assert!(state.take_workspace_events().is_empty());
    apply(state, open);
    assert_eq!(state.route(), Route::inbox());
}

#[test]
fn a_done_answer_never_previews_another_owners_transcript() {
    use heiko_ui_state::view::Item;

    use crate::state::ResolvedInboxItem;
    let mut runner = run_composer();
    let id = heiko_ui_client::route::InboxSelection::notice("check", "answer");
    let state = runner.state_mut();
    let peer =
        state.with_workspace(|ws| ws.synced.catalog.owners().nth(1).unwrap().0);
    let mut run =
        RunView::new(RunId("private-chat".into()), "Private", "coder", "m");
    run.owner = peer;
    run.items.push(Item::User("private-text-from-peer".into()));
    state.apply_host_update(&HostUpdate::Run(Box::new(run)), 5);
    state.record_resolved_inbox(ResolvedInboxItem {
        id: id.clone(),
        run_id: Some(RunId("private-chat".into())),
        title: "Question".into(),
        summary: String::new(),
        resolution: "Decision here".into(),
    });
    for width in [390., 1280.] {
        runner.resize(width, 844.);
        runner.open(Route::Inbox {
            done: true,
            item: None,
        });
        let key = runner
            .elements()
            .into_iter()
            .find(|element| {
                !element.exiting
                    && element.role == "button"
                    && (element.label.as_deref() == Some("Question")
                        || element.text.as_deref() == Some("Question"))
            })
            .and_then(|element| element.key)
            .unwrap_or_else(|| {
                panic!("resolved notice is unreachable at {width}")
            });
        runner.click(&key).unwrap();
        assert_eq!(
            runner.state().route(),
            Route::Inbox {
                done: true,
                item: Some(id.clone())
            }
        );
        assert!(has_text_substr(&runner, "Decision here"));
        assert!(!has_text_substr(&runner, "private-text-from-peer"));
        assert!(
            !runner.elements().iter().any(|element| !element.exiting
                && element.label.as_deref() == Some("Open the run")),
            "no cross-owner action at {width}"
        );
    }
}

#[test]
fn transcript_controls_survive_a_full_page_and_release_when_windowed() {
    use heiko_ai::message::{EventCard, EventPreview};
    use heiko_ui_client::PackageId;
    use heiko_ui_client_luau::{Program, root::Root};
    use heiko_ui_plugin::agents::{AgentId, NAME, NoticeId};
    use heiko_ui_state::{
        catalog::OwnerCatalog,
        view::{Item, ToolCard, ToolState},
    };
    use serde_json::json;

    let root = Root::load(
        Program::v1(PackageId::new("default"), default_root_modules()),
        "client".into(),
    )
    .unwrap();
    let agent = AgentId::allocate();
    let question = NoticeId::allocate();
    let plugins = super::management_ownership::agents();
    for width in [1280., 390.] {
        let mut state = seeded_run_state(width, 800., width < 720.);
        let run = RunId("run-b".into());
        state.update_workspace(|ws| {
            ws.synced.catalog.owners = Some(OwnerCatalog::new([(agent.scope(), "Milo")]));
            ws.synced.catalog.plugin_data.insert(NAME.into(),json!({"agents":[{
                "id":agent, "name":"Milo", "purpose":"Plan the week", "chat":"run-b",
                "status":{"state":"waiting"}, "triggers":[], "versions":[],
                "used_today":0, "grant":{"since":86400,"tokens":0}, "queued":0,
                "notices":[{"id":question,"at":1,"kind":"free_text","text":"Which day?"}]
            }]}).into());
            let active = ws.synced.runs.iter_mut().find(|r| r.id == run).unwrap();
            active.owner = agent.scope();
            active.checkout = None;
            ((), vec![])
        });
        state.navigate_workspace(Route::Run(run.clone()));
        state
            .expanded_cards
            .extend((0..65).map(|i| ("run-b".into(), format!("lookup-{i}"))));
        let mut slots = SliceMounts::default();
        let mut render = |items: Vec<Item>| {
            let event_batches = items
                .iter()
                .filter(|item| matches!(item, Item::Events(_)))
                .count();
            state.update_workspace(|ws| {
                ws.synced
                    .runs
                    .iter_mut()
                    .find(|r| r.id == run)
                    .unwrap()
                    .items = items;
                ((), vec![])
            });
            let input = Input::capture(
                &plugins,
                &state,
                (width, 800.),
                false,
                Default::default(),
            );
            let page = input.ui_state.get("transcript_page").unwrap();
            if event_batches > 0 {
                let rows = page["rows"].as_array().unwrap();
                assert_eq!(rows.len(), event_batches);
                for row in rows {
                    let item = &row["item"];
                    assert_eq!(item["events"].as_array().unwrap().len(), 1);
                    assert_eq!(item["omitted"], 18);
                }
            }
            let mut mounts = input.mounts(&mut slots);
            assert!(mounts.contains_key(&format!(
                "native/agent-notice-answer/{agent}/{question}"
            )));
            let frame = root
                .render_window(
                    &input.window_props(),
                    &mounts,
                    &Default::default(),
                )
                .unwrap();
            mounts
                .retain(|_, id| frame.children.values().any(|used| used == id));
            assert!(mounts.contains_key("composer"));
            mounts
        };
        render(vec![Item::User("🚀".repeat(1024)); 64]);
        let rich = render(vec![Item::Text("x".repeat(4096)); 64]);
        assert_eq!(
            rich.keys()
                .filter(|k| k.starts_with("native/transcript-rich/"))
                .count(),
            64
        );
        let cards = (0..65)
            .map(|i| {
                let mut card = ToolCard::new(
                    format!("lookup-{i}"),
                    "lookup",
                    json!({"query":"x".repeat(4096)}),
                );
                std::sync::Arc::make_mut(&mut card.data).result =
                    Some(heiko_ui_plugin::CallResult {
                        text: "y".repeat(4096),
                        details: None,
                        error: false,
                    });
                card.summary = "s".repeat(256);
                card.state = ToolState::Done {
                    summary: Some("r".repeat(256)),
                };
                Item::Tool(Box::new(card))
            })
            .collect::<Vec<_>>();
        let mut duplicate = cards[..32].to_vec();
        duplicate.push(cards[0].clone());
        let tools = render(duplicate);
        assert_eq!(
            tools
                .keys()
                .filter(|k| k.starts_with("native/tool-receipt/"))
                .count(),
            32
        );
        let expanded = render(cards[..64].to_vec());
        assert_eq!(
            expanded
                .keys()
                .filter(|k| k.starts_with("native/tool-body/"))
                .count(),
            64
        );
        let virtual_tools = render(cards);
        assert!(!virtual_tools.keys().any(|k| k.starts_with("native/tool-")));
        let event = EventPreview {
            kind: heiko_ai::message::EventKind::Poll,
            trigger: "t".repeat(80),
            id: "e".repeat(120),
            time: "07:30:00".into(),
        };
        let batch = Item::Events(Box::new(EventCard {
            span: "07:30:00".into(),
            events: vec![event; 16],
            omitted: 3,
        }));
        render(vec![batch.clone(); 64]);
        render(vec![batch; 65]);
        let window = render(vec![Item::Text("x".repeat(4096)); 65]);
        assert!(!window.keys().any(|k| k.starts_with("native/tool-")
            || k.starts_with("native/transcript-")));
    }
}

#[test]
fn run_header_and_inspector_omit_uuid_deduplicate_details_and_hide_private_checkout()
 {
    let mut state = workspace(1440.);
    state.window_size = (1440., 900.);
    let uuid = "0199b283-f06a-722b-8c75-476700ee1002";
    let long_title = heiko_ui_state::titles::from_text(
        "Plan a three-week autumn itinerary across Portugal and Spain",
    );
    assert_eq!(
        long_title,
        "Plan a three-week autumn itinerary across Portugal and Spain"
    );
    let mut run = RunView::new(
        RunId(uuid.into()),
        long_title.clone(),
        "coder",
        "gpt-6-luna",
    );
    run.owner = heiko_ui_plugin::OwnerId::Personal;
    run.checkout = None;
    run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
    state.apply_host_update(&HostUpdate::History(vec![run]), 0);
    state.select_owner(heiko_ui_plugin::OwnerId::Personal);
    state.navigate_workspace(Route::Run(RunId(uuid.into())));
    state.inspector_open = true;

    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1440., 900.),
        &roots,
        &Choice::Installed(installed),
    )
    .unwrap();
    runner.settle();

    assert!(!has_text(&runner, uuid), "raw UUID badge must not appear");
    assert!(has_text(&runner, &long_title), "full H1 title must appear");
    assert!(
        !has_text(&runner, "Private directory"),
        "non-repo run must not show Private directory"
    );
    assert!(
        !has_text(&runner, "Checkout"),
        "non-repo run must not show Checkout row"
    );
    assert!(
        !has_text(&runner, "Agent"),
        "non-repo default coder run must not show Agent row"
    );
    let details_count = runner
        .elements()
        .into_iter()
        .filter(|el| {
            !el.exiting
                && (el.text.as_deref() == Some("Details")
                    || el.label.as_deref() == Some("Details"))
        })
        .count();
    assert_eq!(
        details_count, 1,
        "Details should appear once when inspector pane is open"
    );
    assert!(
        button_by_label(&runner, "Close details").is_some(),
        "inspector pane header should provide a Close button"
    );

    // Closing the inspector restores a single Details toggle in the run header.
    let close_key = button_by_label(&runner, "Close details")
        .unwrap()
        .key
        .unwrap();
    runner.click(&close_key).unwrap();
    runner.settle();
    assert!(
        button_by_label(&runner, "Details").is_some(),
        "closed inspector should show Details toggle"
    );
}

#[test]
fn pressing_enter_in_run_composer_submits_message() {
    use rune::{Key, KeyEvent, Mods};

    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);

    let mut state = seeded_run_state(1280.0, 800.0, false);
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();

    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280.0, 800.0),
        &roots,
        &Choice::Installed(installed),
    )
    .expect("mount Run under heiko-default-root");
    runner.settle();

    runner.click("composer-input").expect("focus composer");
    runner.settle();
    for ch in "Hello from Enter".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    for ch in "Line two".chars() {
        runner.send_key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
    }
    runner.settle();
    assert!(
        !runner
            .state_mut()
            .take_workspace_events()
            .iter()
            .any(|event| {
                matches!(
                    event,
                    WorkspaceEvent::Command(HostCommand::Say { .. })
                )
            }),
        "Shift+Enter must not submit the run composer"
    );

    runner.send_key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    runner.settle();

    let sent: Vec<_> = runner
        .state_mut()
        .take_workspace_events()
        .into_iter()
        .filter_map(|event| match event {
            WorkspaceEvent::Command(HostCommand::Say { run, text, .. }) => {
                Some((run.0.to_string(), text))
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        sent,
        vec![("run-b".to_owned(), "Hello from Enter\nLine two".to_owned())]
    );
    assert!(runner.state().composer_text().is_empty());
}

#[test]
fn event_cards_show_actual_event_descriptions_in_transcript_inspector_and_inbox()
 {
    use heiko_ai::message::{EventCard, EventKind, EventPreview};
    use heiko_ui_state::view::Item;

    let single = Item::Events(Box::new(EventCard {
        span: "13:05:31".into(),
        events: vec![EventPreview {
            kind: EventKind::Message,
            trigger: "message".into(),
            id: "msg-1".into(),
            time: "13:05:31".into(),
        }],
        omitted: 0,
    }));
    let multi = Item::Events(Box::new(EventCard {
        span: "14:00:00–14:01:00".into(),
        events: vec![
            EventPreview {
                kind: EventKind::Schedule,
                trigger: "morning".into(),
                id: "sch-1".into(),
                time: "14:00:00".into(),
            },
            EventPreview {
                kind: EventKind::Command,
                trigger: "triage".into(),
                id: "cmd-1".into(),
                time: "14:01:00".into(),
            },
        ],
        omitted: 2,
    }));

    // 1. Run transcript + inspector events drawer
    let mut state = seeded_run_state(1280., 800., false);
    let run_id = RunId("run-b".into());
    state.update_workspace(|ws| {
        let run = ws.synced.runs.iter_mut().find(|r| r.id == run_id).unwrap();
        run.items = vec![single.clone(), multi.clone()];
        ((), vec![])
    });
    state.navigate_workspace(Route::Run(run_id.clone()));
    state.inspector_open = true;
    state.inspector_events_open = true;

    let mut roots = Roots::default();
    let installed = register_default_root(&mut roots);
    let mut runner = RuneScreenRunner::with_root(
        state,
        (1280., 800.),
        &roots,
        &Choice::Installed(installed.clone()),
    )
    .unwrap();
    runner.settle();

    assert!(
        has_text(&runner, "Message from a teammate"),
        "single-event card must show the event description"
    );
    assert!(
        !has_text(&runner, "1 event"),
        "single-event card must not render generic '1 event'"
    );
    assert!(
        has_text(&runner, "4 events"),
        "multi-event card must show total event count"
    );
    assert!(
        has_text(&runner, "Scheduled check · morning"),
        "multi-event card must list first event summary"
    );
    assert!(
        has_text(&runner, "Command · triage"),
        "multi-event card must list second event summary"
    );
    assert!(
        has_text(&runner, "+ 2 more"),
        "multi-event card must show '+ N more' for omitted events"
    );

    // 2. Native inbox preview transcript (same renderer as TeamChatTranscript)
    let mut inbox_state = seeded_run_state(1280., 800., false);
    let waiting_id = RunId("run-a".into());
    inbox_state.update_workspace(|ws| {
        let run = ws
            .synced
            .runs
            .iter_mut()
            .find(|r| r.id == waiting_id)
            .unwrap();
        run.status = RunStatus::Finished(heiko_agent::event::StopReason::Stop);
        run.items = vec![single, multi];
        ((), vec![])
    });
    inbox_state.navigate_workspace(Route::Inbox {
        done: true,
        item: Some(heiko_ui_state::route::InboxSelection::run(&*waiting_id.0)),
    });

    let mut inbox_runner = RuneScreenRunner::with_root(
        inbox_state,
        (1280., 800.),
        &roots,
        &Choice::Installed(installed),
    )
    .unwrap();
    inbox_runner.settle();

    assert!(
        has_text(&inbox_runner, "Message from a teammate"),
        "native inbox/team-chat single-event row must show the event summary"
    );
    assert!(
        has_text(&inbox_runner, "13:05:31"),
        "native inbox/team-chat single-event row must keep the timestamp"
    );
    assert!(
        !has_text(&inbox_runner, "1 event"),
        "native inbox/team-chat single-event row must not render generic '1 event'"
    );
    assert!(
        has_text(&inbox_runner, "4 events"),
        "native inbox/team-chat multi-event row must show total event count"
    );
    assert!(
        has_text(&inbox_runner, "Scheduled check · morning"),
        "native inbox/team-chat multi-event row must list first event summary"
    );
    assert!(
        has_text(&inbox_runner, "Command · triage"),
        "native inbox/team-chat multi-event row must list second event summary"
    );
    assert!(
        has_text(&inbox_runner, "+ 2 more"),
        "native inbox/team-chat multi-event row must show '+ N more' for omitted events"
    );
}
