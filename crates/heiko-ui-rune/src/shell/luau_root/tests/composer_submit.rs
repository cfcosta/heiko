use std::collections::BTreeMap;

use heiko_ui_client::{
    ApiVersion,
    ClientContribution,
    ContributionId,
    PackageId,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer::Mode,
    composer_submit::{Action, SaveState},
};
use heiko_ui_client_luau::bundle::Approval;
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    workspace::WorkspaceEvent,
};
use rune::Ime;

use super::{super::composer_submit::ComposerSubmit, *};
use crate::machines::ComposerPopover;

const COMPOSER_SUBMIT_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return ui.stack({ body })
end }
"#;

const BASELINE_COMPOSER: &str = r#"
local ui = require("heiko").ui
return ui.replace.composer({
    id = "composer",
    render = function(props, base)
        local spacing = if props.compact or props.mode == "preview" then "small" else "normal"
        return ui.style(ui.stack({ base }), { spacing = spacing })
    end,
})
"#;

fn default_composer_identity() -> ClientContribution {
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new("heiko-default-root"),
        contribution: ContributionId::new("composer"),
    }
}

fn verified_bundle(package: &str, source: &str) -> Verified {
    let metadata = Metadata {
        package: PackageId::new(package),
        api: ApiVersion::V1,
        version: "0.1.0".into(),
        entry: "src/client.luau".into(),
        imports: BTreeMap::new(),
    };
    let digest = bundle_digest(source.as_bytes());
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
        source.as_bytes(),
    ] {
        bytes.extend((field.len() as u64).to_be_bytes());
        bytes.extend(field);
    }
    Verified::verify(&bytes, &bundle_digest(&bytes)).unwrap()
}

fn install_composer_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [("client".into(), COMPOSER_SUBMIT_ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
    let archive = verified_bundle("heiko-default-root", BASELINE_COMPOSER);
    let pins = BTreeMap::new();
    state
        .mount_client_child_package(
            &archive,
            &Approval {
                package: &archive.metadata().package,
                digest: archive.digest(),
                pins: &pins,
            },
        )
        .unwrap();
    state
        .set_client_composer_override(Some(default_composer_identity()))
        .unwrap();
}

#[test]
fn composer_submit_new_run_and_existing_run_bind_freeze_and_deduplicate() {
    let mut state = workspace(1440.0);
    install_composer_root(&mut state);
    state.navigate_workspace(Route::NewRun);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    // Public ui.replace.composer wrapper parity + active owner assertion.
    assert_eq!(
        runner.state().active_composer_owner(),
        Some(default_composer_identity())
    );

    // Empty draft cannot bind Send or Save.
    let empty = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert_eq!(empty.view.mode, Mode::NewRun);
    assert_eq!(empty.view.send_label, "Start");
    assert!(!empty.view.can_send);
    assert_eq!(empty.view.save_state, SaveState::Hidden);
    assert!(
        empty
            .view
            .bind(Action::Send {
                draft_key: empty.view.draft_key.clone(),
                draft_version: empty.view.draft_version.clone(),
                revision: empty.view.revision.clone(),
            })
            .is_none()
    );

    // Type a draft, verify raw text is never leaked in View JSON, and submit once.
    runner.click("composer-input").unwrap();
    runner.ime(Ime::Commit("Ship revision-bound submit".into()));
    runner.state_mut().take_workspace_events();

    let captured = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert!(captured.view.can_send);
    assert_eq!(captured.view.save_state, SaveState::Ready);
    let view_json = serde_json::to_string(&captured.view).unwrap();
    assert!(!view_json.contains("Ship revision-bound submit"));

    let send_binding = captured
        .view
        .bind(Action::Send {
            draft_key: captured.view.draft_key.clone(),
            draft_version: captured.view.draft_version.clone(),
            revision: captured.view.revision.clone(),
        })
        .expect("current revision binds Send");

    // Double-activate idempotency: first apply succeeds and freezes payload;
    // second apply with the exact same binding is rejected with zero extra events.
    let frozen = captured
        .clone()
        .apply(runner.state_mut(), &send_binding)
        .expect("first activation admitted");
    assert_eq!(frozen.text, "Ship revision-bound submit");
    assert_eq!(frozen.draft_version, captured.view.draft_version);

    assert!(
        captured.apply(runner.state_mut(), &send_binding).is_none(),
        "double-activate must be idempotent"
    );

    let events = runner.state_mut().take_workspace_events();
    let launches: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::NewRun {
                request, prompt, ..
            } => Some((request.clone(), prompt.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].1, "Ship revision-bound submit");

    // Reject -> edit -> retry flow on NewRun.
    let failed_req = launches[0].0.clone().expect("launch request id");
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: failed_req,
            error: "temporary failure".into(),
        },
        10,
    );
    runner.state_mut().set_composer_text("Edited retry draft");
    runner.state_mut().take_workspace_events();
    let retry_frozen =
        ComposerSubmit::submit_from_enter(runner.state_mut(), false)
            .expect("Enter routes through ComposerSubmit::apply");
    assert_eq!(retry_frozen.text, "Edited retry draft");
    let retry_events = runner.state_mut().take_workspace_events();
    assert!(retry_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::NewRun { prompt, .. } if prompt == "Edited retry draft"
    )));

    // Existing run submit emits Say bound to run-a.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-a".into())));
    runner.state_mut().set_composer_text("Steer existing run");
    runner.state_mut().take_workspace_events();
    let run_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert_eq!(run_cap.view.mode, Mode::Run);
    assert_eq!(run_cap.view.send_label, "Send");
    assert_eq!(run_cap.view.target_run.as_deref(), Some("run-a"));
    assert_eq!(run_cap.view.save_state, SaveState::Hidden);

    let run_binding = run_cap
        .view
        .bind(Action::Send {
            draft_key: run_cap.view.draft_key.clone(),
            draft_version: run_cap.view.draft_version.clone(),
            revision: run_cap.view.revision.clone(),
        })
        .unwrap();
    let run_frozen = run_cap
        .apply(runner.state_mut(), &run_binding)
        .expect("existing run send admitted");
    assert_eq!(run_frozen.target_run, Some(RunId("run-a".into())));
    let say_events = runner.state_mut().take_workspace_events();
    assert!(say_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Say { run, text, .. }
            if run == &RunId("run-a".into()) && text == "Steer existing run"
    )));
}

#[test]
fn composer_submit_blocks_ime_and_command_menu_enter_and_preserves_offline_eligibility()
 {
    let mut state = workspace(1440.0);
    install_composer_root(&mut state);
    state.navigate_workspace(Route::NewRun);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    runner.click("composer-input").unwrap();
    runner.ime(Ime::Commit("Draft before IME".into()));
    runner.state_mut().take_workspace_events();

    let clean = ComposerSubmit::capture(runner.state(), false).unwrap();
    let clean_send = clean
        .view
        .bind(Action::Send {
            draft_key: clean.view.draft_key.clone(),
            draft_version: clean.view.draft_version.clone(),
            revision: clean.view.revision.clone(),
        })
        .unwrap();

    // Active IME composition blocks Send and Enter without losing draft.
    runner.ime(Ime::Preedit("かん".into(), Some((0, 6)), Vec::new()));
    assert!(runner.state().composer.is_composing());
    let ime_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert!(ime_cap.view.ime_or_menu_owns_enter);
    assert!(!ime_cap.view.can_send);
    assert!(
        ComposerSubmit::submit_from_enter(runner.state_mut(), false).is_none()
    );
    assert!(
        clean
            .clone()
            .apply(runner.state_mut(), &clean_send)
            .is_none()
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Committing IME ends composition; open slash popover still owns Enter.
    runner.ime(Ime::Commit("漢字".into()));
    runner.state_mut().take_workspace_events();
    runner
        .state_mut()
        .apply(ShellAction::ToggleComposerPopover(ComposerPopover::Slash));
    let menu_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert!(menu_cap.view.ime_or_menu_owns_enter);
    assert!(!menu_cap.view.can_send);
    assert!(
        ComposerSubmit::submit_from_enter(runner.state_mut(), false).is_none()
    );
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Close slash popover, then go offline: Send/Save blocked, draft intact.
    runner.state_mut().composer_popover.close();
    runner.state_mut().use_remote_legacy_pages();
    runner.state_mut().set_legacy_page_connection(false);
    let offline_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert!(offline_cap.view.offline_blocked);
    assert!(!offline_cap.view.can_send);
    assert!(
        ComposerSubmit::submit_from_enter(runner.state_mut(), false).is_none()
    );
    assert_eq!(runner.state().composer_text(), "Draft before IME漢字");
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Reconnect: offline eligibility restored and submit succeeds.
    runner.state_mut().set_legacy_page_connection(true);
    let online_cap = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert!(!online_cap.view.offline_blocked);
    assert!(online_cap.view.can_send);
    let submitted =
        ComposerSubmit::submit_from_enter(runner.state_mut(), false)
            .expect("reconnected submit succeeds");
    assert_eq!(submitted.text, "Draft before IME漢字");
}

#[test]
fn composer_submit_interleaved_projects_and_stale_ack_never_clear_newer_draft()
{
    let mut state = workspace(1440.0);
    install_composer_root(&mut state);
    state.navigate_workspace(Route::NewRun);
    let mut runner = RuneScreenRunner::new(state, (1440.0, 900.0));

    // Draft in project `work`.
    runner.state_mut().set_composer_text("Alpha v1");
    runner.state_mut().take_workspace_events();
    let work_v1 = ComposerSubmit::capture(runner.state(), false).unwrap();
    let work_v1_send = work_v1
        .view
        .bind(Action::Send {
            draft_key: work_v1.view.draft_key.clone(),
            draft_version: work_v1.view.draft_version.clone(),
            revision: work_v1.view.revision.clone(),
        })
        .unwrap();

    // User keeps typing v2 before v1's binding is activated: stale v1 binding
    // is rejected and v2 text stays untouched.
    runner.state_mut().set_composer_text("Alpha v2");
    runner.state_mut().take_workspace_events();
    assert!(
        work_v1
            .clone()
            .apply(runner.state_mut(), &work_v1_send)
            .is_none()
    );
    assert_eq!(runner.state().composer_text(), "Alpha v2");
    assert!(runner.state_mut().take_workspace_events().is_empty());

    // Stale ACK for v1 must NOT clear newer v2 draft.
    let work_v2 = ComposerSubmit::capture(runner.state(), false).unwrap();
    assert_ne!(work_v1.view.draft_version, work_v2.view.draft_version);
    let stale_frozen = super::super::composer_submit::FrozenSubmission {
        mode: work_v1.view.mode,
        project: work_v1.view.project.clone(),
        target_run: None,
        draft_key: work_v1.view.draft_key.clone(),
        draft_version: work_v1.view.draft_version.clone(),
        text: "Alpha v1".into(),
        images: Vec::new(),
        selected_issue: None,
        model_choice: runner.state().active_model_choice(),
    };
    assert!(
        !ComposerSubmit::can_clear_draft_for_ack(
            runner.state(),
            &stale_frozen,
            false
        ),
        "stale ACK for older draft_version must not clear newer draft"
    );

    // Switch to project `home`, type isolated draft, and verify `work`'s stale
    // binding cannot fire against `home`.
    runner.state_mut().select_workspace_project(&"home".into());
    runner.state_mut().navigate_workspace(Route::NewRun);
    runner.state_mut().set_composer_text("Beta v1");
    runner.state_mut().take_workspace_events();

    let work_v2_send = work_v2
        .view
        .bind(Action::Send {
            draft_key: work_v2.view.draft_key.clone(),
            draft_version: work_v2.view.draft_version.clone(),
            revision: work_v2.view.revision.clone(),
        })
        .unwrap();
    assert!(
        work_v2.apply(runner.state_mut(), &work_v2_send).is_none(),
        "project-A binding must not fire while project-B is active"
    );
    assert_eq!(runner.state().composer_text(), "Beta v1");

    // Submit `home` draft, then switch back to `work` and confirm `Alpha v2`
    // survived interleaved activity in `home`.
    let home_frozen =
        ComposerSubmit::submit_from_enter(runner.state_mut(), false)
            .expect("home submit succeeds");
    assert_eq!(home_frozen.project, "home");
    assert_eq!(home_frozen.text, "Beta v1");

    runner.state_mut().select_workspace_project(&"work".into());
    runner.state_mut().navigate_workspace(Route::NewRun);
    assert_eq!(runner.state().composer_text(), "Alpha v2");
}
