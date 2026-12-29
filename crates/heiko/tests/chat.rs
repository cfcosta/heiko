//! Rendered chat journeys against a real host and a scripted model.

#![allow(
    clippy::disallowed_methods,
    reason = "a test is a synchronous entry point (ADR 0028)"
)]

use std::time::Duration;

use heiko_agent::tool::RunId;
use heiko_testing::scripted::ScriptedModel;
use heiko_ui_state::{
    HostCommand,
    WorkspaceEvent,
    route::Route,
    view::{Item, Picture},
};
use rune::{ClipboardContent, clipboard::ClipboardImage};

use crate::common::{
    host::{host_on, start_and_finish},
    screen::{HostScreen, shows_text, type_into},
};

fn finished_chat(
    model: ScriptedModel,
    prompt: &str,
) -> (tempfile::TempDir, HostScreen, RunId) {
    let root = tempfile::tempdir().unwrap();
    let (host, mut events) = host_on(model, root.path());
    let run = start_and_finish(&host, &mut events, prompt);
    let mut ui = HostScreen::new(host, events, Route::Run(run.clone()));
    ui.screen.state_mut().take_workspace_events();
    (root, ui, run)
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
            WorkspaceEvent::Command(HostCommand::Say {
                run: target,
                text,
                images,
                ..
            }) if target == &run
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
    ui.wait_for_text("1 image attachment(s)");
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
    ui.wait_for_text("1 image attachment(s)");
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
        crate::common::host::host_in_memory(data.path(), ScriptedModel::new());
    let mut ui = HostScreen::new(
        host,
        events,
        Route::Setup(SetupStep::Plugin(heiko_ui_state::setup::SetupPage {
            plugin: heiko_chatgpt::NAME,
            step: "sign-in",
            at: heiko_ui_plugin::points::SetupAt::Model,
        })),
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
