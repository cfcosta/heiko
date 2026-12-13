use heiko_ui_client::{
    binding::{LocalControl, Owner},
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer_media::{Action, Binding},
    plan::NodeKey,
};
use heiko_ui_client_luau::{
    Cancellation,
    Program,
    bundle::Approval,
    composer::{Base, FieldProps, Mode, Wrapper},
    contributions::Collection,
};
use rune::{
    ClipboardContent,
    clipboard::{ClipboardImage, MAX_IMAGE_BYTES},
};

use super::{
    super::composer_media::{
        ComposerMedia,
        DraftMediaStore,
        PasteRejection,
        PasteTarget,
        sanitize_label,
    },
    *,
};
use crate::ComposerImage;

const COMPOSER_PACKAGE_SOURCE: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer {
    id = "composer",
    render = function(props, base)
        return ui.stack({ base })
    end,
}
"#;

fn sample_png() -> ClipboardImage {
    ClipboardImage::from_rgba(
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ],
    )
    .expect("valid 2x2 PNG")
}

fn mount_composer_package(state: &mut RuneShellState, package: &str) {
    let metadata = Metadata {
        package: PackageId::new(package),
        api: ApiVersion::V1,
        version: "0.1.0".into(),
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let digest = bundle_digest(COMPOSER_PACKAGE_SOURCE.as_bytes());
    let digest = (0..digest.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&digest[i..i + 2], 16).unwrap())
        .collect::<Vec<_>>();
    let mut bytes = HEADER.to_vec();
    for field in [
        serde_json::to_vec(&metadata).unwrap().as_slice(),
        b"{}",
        &1u64.to_be_bytes(),
        metadata.entry.as_bytes(),
        &digest,
        COMPOSER_PACKAGE_SOURCE.as_bytes(),
    ] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    let archive = Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap();
    state
        .mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &BTreeMap::new(),
            },
        )
        .unwrap();
}

fn seeded_state() -> RuneShellState {
    let mut state = workspace(1280.0);
    let run_a =
        RunView::new(RunId("run-a".into()), "Alpha run", "coder", "model")
            .in_project("work", "work");
    let run_b =
        RunView::new(RunId("run-b".into()), "Beta run", "coder", "model")
            .in_project("work", "work");
    let run_home =
        RunView::new(RunId("run-home".into()), "Home run", "coder", "model")
            .in_project("home", "home");
    state.apply_host_update(&HostUpdate::Run(Box::new(run_a)), 1);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_b)), 2);
    state.apply_host_update(&HostUpdate::Run(Box::new(run_home)), 3);
    mount_composer_package(&mut state, "heiko-default-composer");
    state
        .set_client_composer_override(Some(ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("heiko-default-composer"),
            contribution: ContributionId::new("composer"),
        }))
        .unwrap();
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    state.take_workspace_events();
    state
}

#[test]
fn client_composer_media_owner_sanitized_plan_and_no_raw_bytes_or_paths() {
    let state = seeded_state();
    let owner = state
        .active_composer_owner()
        .expect("active composer owner on run-a");
    assert_eq!(owner.package.as_str(), "heiko-default-composer");
    assert_eq!(owner.contribution.as_str(), "composer");

    let mut store = DraftMediaStore::default();
    let draft_key = state
        .with_workspace(|ws| ws.composer_draft_key())
        .expect("run-a draft key");
    let png = sample_png();
    let secret_path = "/Users/private-user/secret-folder/capture.png";
    let image = ComposerImage::from_bytes(
        secret_path,
        "image/png",
        png.png(),
        Some(png.size()),
    );
    let base64_payload = image.data.clone();
    assert!(!base64_payload.is_empty());

    let id = store.push_attachment(draft_key, image);
    let captured = ComposerMedia::capture(&state, &store).unwrap();
    assert_eq!(captured.view.attachments.len(), 1);
    assert_eq!(captured.view.attachments[0].id, id);
    assert_eq!(captured.view.attachments[0].label, "capture.png");
    assert_eq!(captured.view.attachments[0].mime_type, "image/png");
    assert_eq!(captured.view.attachments[0].dimensions, Some((2, 2)));

    // Serialized View JSON must contain zero raw bytes, base64, or private paths.
    let view_json = serde_json::to_string(&captured.view).unwrap();
    assert!(!view_json.contains(&base64_payload), "{view_json}");
    assert!(!view_json.contains("private-user"), "{view_json}");
    assert!(!view_json.contains("secret-folder"), "{view_json}");
    assert!(!view_json.contains("iVBOR"), "{view_json}");

    // Render `client/default/src/composer-media.luau` inside a real `Wrapper`
    // and inspect the serialized `Plan` JSON for zero leaked bytes/base64/paths.
    let wrapper_source = format!(
        r#"
local ui = require("heiko").ui
local composer_media = require("composer-media")
local media = {{
    revision = {rev:?},
    draft_key = {draft:?},
    supported = true,
    attachments = {{
        {{
            id = {id:?},
            label = {label:?},
            size_label = {size:?},
            mime_type = "image/png",
            dimensions = {{ 2, 2 }},
        }},
    }},
}}
return ui.replace.composer {{
    id = "composer",
    render = function(props, base)
        local strip = composer_media.render(media, props.compact, nil, nil)
        if strip ~= nil then
            return ui.stack({{ strip, base }})
        end
        return ui.stack({{ base }})
    end,
}}
"#,
        rev = captured.view.revision,
        draft = captured.view.draft_key,
        id = captured.view.attachments[0].id,
        label = captured.view.attachments[0].label,
        size = captured.view.attachments[0].size_label,
    );
    let collection = Collection::load(
        Program::v1(
            PackageId::new("heiko-default-composer"),
            BTreeMap::from([
                ("client".to_owned(), wrapper_source),
                (
                    "composer-media".to_owned(),
                    include_str!(
                        "../../../../../../client/default/src/composer-media.luau"
                    )
                    .to_owned(),
                ),
            ]),
        ),
        "client".to_owned(),
        Default::default(),
        &Cancellation::default(),
    )
    .unwrap();
    let wrapper =
        Wrapper::from_collection(collection, Some("composer")).unwrap();
    let base = Base {
        owner: Owner {
            window: 1,
            surface: "composer".to_owned(),
            package: PackageId::new("heiko-native"),
            contribution: ContributionId::new("composer"),
            project: Some("work".to_owned()),
        },
        control: LocalControl {
            entity: None,
            key: NodeKey("composer-input".to_owned()),
        },
    };
    for compact in [false, true] {
        let frame = wrapper
            .compose(
                FieldProps {
                    compact,
                    mode: Mode::Run,
                    media: None,
                    model: None,
                    slash: None,
                    context: None,
                },
                &base,
                &[],
                &Cancellation::default(),
            )
            .unwrap();
        let plan_json = format!("{:?}", frame.plan);
        assert!(plan_json.contains("composer-attachments"), "{plan_json}");
        assert!(plan_json.contains("capture.png"), "{plan_json}");
        assert!(!plan_json.contains(&base64_payload), "{plan_json}");
        assert!(!plan_json.contains("private-user"), "{plan_json}");
        assert!(!plan_json.contains("secret-folder"), "{plan_json}");
        assert!(!plan_json.contains("iVBOR"), "{plan_json}");
    }

    assert_eq!(sanitize_label("../../etc/passwd", 3), "passwd");
    assert_eq!(sanitize_label("..", 3), "Image 3");
    assert_eq!(sanitize_label("   ", 4), "Image 4");
}

#[test]
fn client_composer_media_draft_ownership_remove_freeze_retry_and_payloads() {
    let mut state = seeded_state();
    let mut store = DraftMediaStore::default();
    let png = sample_png();

    // Paste two images under run-a.
    let target_a = store.capture_paste_target(&state).expect("run-a target");
    let first_ids = store
        .complete_paste(
            &state,
            &target_a,
            &ClipboardContent::new("").with_image(png.clone()),
        )
        .expect("paste first image");
    let second_ids = store
        .complete_paste(
            &state,
            &target_a,
            &ClipboardContent::new("").with_image(png.clone()),
        )
        .expect("paste second image");
    let id_1 = first_ids[0].clone();
    let id_2 = second_ids[0].clone();
    assert_ne!(id_1, id_2);

    // Switch to run-b: run-b has zero attachments.
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    let view_b = ComposerMedia::capture(&state, &store).unwrap();
    assert!(view_b.view.attachments.is_empty());

    // Paste a separate image under run-b.
    let target_b = store.capture_paste_target(&state).expect("run-b target");
    let b_ids = store
        .complete_paste(
            &state,
            &target_b,
            &ClipboardContent::new("").with_image(png.clone()),
        )
        .expect("paste run-b image");
    assert_eq!(b_ids.len(), 1);

    // Switch back to run-a: run-a still has its two attachments, isolated from run-b.
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    let snap_a = ComposerMedia::capture(&state, &store).unwrap();
    assert_eq!(snap_a.view.attachments.len(), 2);

    // Explicitly remove id_1 via revision-bound Action::Remove.
    let remove_1 = snap_a
        .view
        .bind(Action::Remove { id: id_1.clone() })
        .expect("bind remove id_1");
    assert!(snap_a.apply(&mut state, &mut store, &remove_1));

    // Replaying the stale binding after removal is rejected.
    let after_remove = ComposerMedia::capture(&state, &store).unwrap();
    assert_eq!(after_remove.view.attachments.len(), 1);
    assert_eq!(after_remove.view.attachments[0].id, id_2);
    assert!(!after_remove.admits(&state, &remove_1));
    assert!(!after_remove.apply(&mut state, &mut store, &remove_1));

    // Freeze run-a's remaining attachment on submission and verify Say payload.
    let frozen_images = store.freeze_submission(
        "req-run-a-1",
        &after_remove.view.draft_key,
        &after_remove.view.revision,
    );
    assert_eq!(frozen_images.len(), 1);
    assert_eq!(frozen_images[0].mime_type, "image/png");
    assert!(!frozen_images[0].data.is_empty());

    // Verify exact Say emission carries the frozen image payload.
    state.composer_images = frozen_images;
    state.set_composer_text("Check this screenshot");
    state.apply(ShellAction::SubmitPrompt);
    let say_events = state.take_workspace_events();
    assert!(
        say_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::Say { run, text, images, .. }
                if run.0.as_ref() == "run-a"
                    && text == "Check this screenshot"
                    && images.len() == 1
                    && images[0].mime_type == "image/png"
                    && !images[0].data.is_empty()
        )),
        "expected Say with exact attachment payload, got {say_events:?}"
    );

    // Failed submission restore brings back only id_2, never resurrecting id_1.
    assert!(store.restore_submission("req-run-a-1"));
    let restored = ComposerMedia::capture(&state, &store).unwrap();
    assert_eq!(restored.view.attachments.len(), 1);
    assert_eq!(restored.view.attachments[0].id, id_2);

    // Completing an old submission never affects unrelated run-b's attachment.
    let _ = store.freeze_submission(
        "req-run-a-2",
        &restored.view.draft_key,
        &restored.view.revision,
    );
    assert!(store.complete_submission("req-run-a-2"));
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    let view_b_after = ComposerMedia::capture(&state, &store).unwrap();
    assert_eq!(view_b_after.view.attachments.len(), 1);
    assert_eq!(view_b_after.view.attachments[0].id, b_ids[0]);

    // Verify NewRun submission emits exact attachment payload and clears draft.
    state.navigate_workspace(Route::NewRun);
    let target_new =
        store.capture_paste_target(&state).expect("new-run target");
    store
        .complete_paste(
            &state,
            &target_new,
            &ClipboardContent::new("").with_image(png),
        )
        .expect("paste on new run");
    let new_snap = ComposerMedia::capture(&state, &store).unwrap();
    let new_images = store.freeze_submission(
        "req-new-1",
        &new_snap.view.draft_key,
        &new_snap.view.revision,
    );
    assert_eq!(new_images.len(), 1);
    state.composer_images = new_images;
    state.set_composer_text("Launch with image");
    state.apply(ShellAction::SubmitPrompt);
    let new_events = state.take_workspace_events();
    assert!(
        new_events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::NewRun { prompt, images, .. }
                if prompt == "Launch with image"
                    && images.len() == 1
                    && images[0].mime_type == "image/png"
                    && !images[0].data.is_empty()
        )),
        "expected NewRun with exact attachment payload, got {new_events:?}"
    );
}

#[test]
fn client_composer_media_rejects_stale_project_editor_oversized_and_unsupported()
 {
    let mut state = seeded_state();
    let mut store = DraftMediaStore::default();
    let png = sample_png();

    // 1. Stale paste after switching runs is rejected.
    let target_run_a = store
        .capture_paste_target(&state)
        .expect("run-a paste target");
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    assert_eq!(
        store.complete_paste(
            &state,
            &target_run_a,
            &ClipboardContent::new("").with_image(png.clone()),
        ),
        Err(PasteRejection::StaleTarget)
    );
    assert!(
        ComposerMedia::capture(&state, &store)
            .unwrap()
            .view
            .attachments
            .is_empty()
    );

    // 2. Stale paste after switching projects is rejected.
    let target_work = store
        .capture_paste_target(&state)
        .expect("work paste target");
    state.select_workspace_project(&heiko_ui_plugin::ProjectId::from("home"));
    state.navigate_workspace(Route::Run(RunId("run-home".into())));
    assert_eq!(
        store.complete_paste(
            &state,
            &target_work,
            &ClipboardContent::new("").with_image(png.clone()),
        ),
        Err(PasteRejection::StaleTarget)
    );
    assert!(
        ComposerMedia::capture(&state, &store)
            .unwrap()
            .view
            .attachments
            .is_empty()
    );

    // 3. Stale paste after editor replacement (epoch bump) is rejected.
    let target_before_replace =
        store.capture_paste_target(&state).expect("before replace");
    let _ = store.bump_editor_epoch();
    assert_eq!(
        store.complete_paste(
            &state,
            &target_before_replace,
            &ClipboardContent::new("").with_image(png.clone()),
        ),
        Err(PasteRejection::StaleTarget)
    );

    // 4. Oversized image file exceeding MAX_IMAGE_BYTES is rejected.
    let oversized_path = std::env::temp_dir().join(format!(
        "heiko-composer-media-oversized-{}.png",
        std::process::id()
    ));
    std::fs::write(&oversized_path, vec![0u8; MAX_IMAGE_BYTES + 1]).unwrap();
    let target_now =
        store.capture_paste_target(&state).expect("current target");
    let oversized_result = store.complete_paste(
        &state,
        &target_now,
        &ClipboardContent::new("").with_files(vec![oversized_path.clone()]),
    );
    let _ = std::fs::remove_file(&oversized_path);
    assert_eq!(oversized_result, Err(PasteRejection::Oversized));
    assert!(
        ComposerMedia::capture(&state, &store)
            .unwrap()
            .view
            .attachments
            .is_empty()
    );

    // 5. Unsupported device rejects paste and preview bindings.
    store.supported = false;
    let target_unsupported =
        PasteTarget::capture(&state, store.editor_epoch()).unwrap();
    assert_eq!(
        store.complete_paste(
            &state,
            &target_unsupported,
            &ClipboardContent::new("").with_image(png),
        ),
        Err(PasteRejection::UnsupportedDevice)
    );
    let stale_preview = Binding {
        action: Action::Preview { id: "att-1".into() },
        revision: ComposerMedia::capture(&state, &store)
            .unwrap()
            .view
            .revision,
    };
    assert!(
        !ComposerMedia::capture(&state, &store)
            .unwrap()
            .admits(&state, &stale_preview)
    );
}
