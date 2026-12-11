//! Rendered chat journeys against a real host and a scripted model.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_agent::tool::RunId;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui::host::HostOut;
use heiko_ui_rune::ShellRoute;
use heiko_ui_state::{
    WorkspaceEvent,
    route::Route,
    update::HostUpdate,
    view::{Item, Picture},
};
use rune::{ClipboardContent, clipboard::ClipboardImage};

use crate::common::{
    host::{host_on, top_level, until_end, wait_until_done},
    screen::{HostScreen, shows_text, type_into},
};

fn finished_chat(
    model: ScriptedModel,
    prompt: &str,
) -> (tempfile::TempDir, HostScreen, RunId) {
    let root = tempfile::tempdir().unwrap();
    let (host, mut events) = host_on(model, root.path());
    let run = top_level(&host, prompt);
    until_end(&mut events);
    wait_until_done(&host, &run);
    let mut ui = HostScreen::new(host, events, Route::Run(run.clone()));
    ui.screen.state_mut().take_workspace_events();
    (root, ui, run)
}

#[test]
fn forking_without_a_prompt_opens_the_new_chat_without_a_blank_message() {
    let model = ScriptedModel::new()
        .turn(|t| t.text("seed reply"))
        .turn(|t| t.text("fork reply"));
    let (_root, mut ui, parent) = finished_chat(model, "seed prompt");

    ui.screen.click("btn-fork").unwrap();
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let request = outgoing
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::Fork {
                run,
                prompt,
                request,
                images,
                ..
            } if run == &parent && prompt.is_empty() && images.is_empty() => {
                request.clone()
            }
            _ => None,
        })
        .expect(
            "Fork targets the parent with an empty prompt and a request ID",
        );
    ui.send(outgoing);

    let fork = ui.wait_for(|screen, output| {
        let HostOut::Update(HostUpdate::Run(view)) = output else {
            return None;
        };
        if view.fork_request.as_deref() != Some(request.as_str()) {
            return None;
        }
        assert_eq!(
            screen.state().route,
            ShellRoute::Run(view.id.0.to_string())
        );
        assert!(shows_text(screen, "seed prompt"));
        assert!(!view.items.iter().any(|item| matches!(item, Item::User(_))));
        Some(view.id.clone())
    });

    wait_until_done(&ui.host, &fork);
    let history = ui.host.block_on(ui.host.history()).unwrap();
    let stored = history
        .iter()
        .find(|view| view.id == fork)
        .expect("fork in history");
    let messages: Vec<_> = stored
        .items
        .iter()
        .filter_map(|item| match item {
            Item::User(words) => Some(words.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, ["seed prompt"]);
    assert!(stored.fork_request.is_none());
}

#[test]
fn sending_an_image_shows_it_inline_and_after_reopening() {
    let model = ScriptedModel::new()
        .turn(|t| t.text("first reply"))
        .turn(|t| t.text("image received"));
    let (_root, mut ui, run) = finished_chat(model, "seed");
    let image = ClipboardImage::from_rgba(1, 1, &[255, 0, 0, 255]).unwrap();
    ui.screen
        .paste_content(ClipboardContent::new("").with_image(image));
    assert!(
        ui.screen
            .elements()
            .iter()
            .any(|el| el.key.as_deref() == Some("composer-attachment-0"))
    );

    type_into(&mut ui.screen, "composer-input", "Check this image");
    ui.screen.click("composer-submit").unwrap();
    let outgoing = ui.screen.state_mut().take_workspace_events();
    let picture = outgoing
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::Say {
                run: target,
                text,
                images,
                ..
            } if target == &run
                && text == "Check this image"
                && images.len() == 1 =>
            {
                Some(Picture::of(&images[0]))
            }
            _ => None,
        })
        .expect(
            "Say targets the original run and carries the typed text and image",
        );
    assert_eq!(picture.mime, "image/png");
    ui.send(outgoing);
    ui.wait_for_text("Image attachment");
    assert!(shows_text(&ui.screen, "Check this image"));

    ui.host.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let history = ui.host.history().await.unwrap();
                if history.iter().any(|view| {
                    view.id == run && view.items.iter().any(|item| {
                        matches!(item, Item::Pictures(pictures) if pictures.contains(&picture))
                    })
                }) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }).await.expect("the sent image is in durable history");
    });
    ui.reopen(Route::Run(run));
    ui.wait_for_text("Image attachment");
}
