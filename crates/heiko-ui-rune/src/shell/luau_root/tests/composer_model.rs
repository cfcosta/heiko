use heiko_ai::responses::request::ReasoningEffort;
use heiko_ui_client::{
    ApiVersion,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer_model::{Action, Binding, Menu, OpenMenu},
};
use heiko_ui_client_luau::bundle::Approval;
use heiko_ui_state::{
    models::{
        Effort,
        ModelChoice,
        ModelOption as CatalogModelOption,
        ModelSettings,
        Models,
        Speed,
    },
    route::Route,
    update::HostUpdate,
    view::RunView,
    workspace::WorkspaceEvent,
};

use super::*;
use crate::shell::luau_root::composer_model::ComposerModel;

const BASELINE_COMPOSER: &str =
    include_str!("../../../../../../client/default/src/composer.luau");

const COMPOSER_ROOT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(_, _, body)
    return body
end }
"#;

fn mount_baseline_composer(state: &mut RuneShellState) {
    let source = format!(
        "local composer = (function()\n{BASELINE_COMPOSER}\nend)()\nreturn composer.contribution"
    );
    let metadata = Metadata {
        package: PackageId::new("heiko-default-root"),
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

fn install_composer_root(state: &mut RuneShellState) {
    let root = Root::load(
        heiko_ui_client_luau::Program::v1(
            PackageId::new("heiko-default-root"),
            [("client".into(), COMPOSER_ROOT.into())].into(),
        ),
        "client".into(),
    )
    .unwrap();
    state.install_local_root(root).unwrap();
}

fn catalog_option(
    id: &str,
    provider: &str,
    speeds: Vec<Speed>,
    efforts: Vec<ReasoningEffort>,
) -> CatalogModelOption {
    CatalogModelOption {
        id: id.into(),
        name: None,
        context: 128_000,
        reasoning: true,
        efforts,
        speeds,
        provider: provider.into(),
        provider_label: provider.into(),
        tier: None,
    }
}

fn catalog_with_models(
    default_model: &str,
    options: Vec<CatalogModelOption>,
) -> Catalog {
    let mut settings = ModelSettings::default();
    settings
        .set_default("coder", ModelChoice::new(default_model, Effort::Medium));
    Catalog {
        agent: "coder".into(),
        projects: vec![Project::new("work", "Work", [])],
        models: Models {
            options,
            settings,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn seeded_runner(
    options: Vec<CatalogModelOption>,
    default_model: &str,
) -> RuneScreenRunner {
    let mut state = RuneShellState::new_workspace(1280.0);
    state.apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_models(
            default_model,
            options,
        ))),
        0,
    );
    state.apply_host_update(
        &HostUpdate::Run(Box::new(
            RunView::new(
                RunId("run-a".into()),
                "Alpha run",
                "coder",
                "gpt-6.2-luna",
            )
            .in_project("work", "work"),
        )),
        1,
    );
    state.select_workspace_project(&"work".into());
    state.navigate_workspace(Route::NewRun);
    state.take_workspace_events();
    mount_baseline_composer(&mut state);
    install_composer_root(&mut state);
    RuneScreenRunner::new(state, (1280.0, 860.0))
}

#[test]
fn client_composer_model_owner_selection_submit_and_frozen_retry() {
    let mut runner = seeded_runner(
        vec![
            catalog_option(
                "gpt-6.2-sol",
                "ChatGPT",
                vec![Speed::Fast, Speed::Ultrafast],
                vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
            ),
            catalog_option(
                "gpt-6.2-astra",
                "ChatGPT",
                vec![Speed::Fast],
                vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
            ),
            catalog_option(
                "gpt-6.2-luna",
                "ChatGPT",
                Vec::new(),
                vec![
                    ReasoningEffort::Low,
                    ReasoningEffort::Medium,
                    ReasoningEffort::High,
                ],
            ),
        ],
        "gpt-6.2-sol",
    );

    // Active Point::Composer owner is the baseline client composer.
    assert_eq!(
        runner.state().active_composer_owner(),
        Some(ClientContribution {
            api: ApiVersion::V1,
            package: PackageId::new("heiko-default-root"),
            contribution: ContributionId::new("composer"),
        })
    );

    // Select model, effort, and speed through ComposerModel host guards.
    let initial = ComposerModel::capture(runner.state());
    assert_eq!(initial.view.model_label, "gpt-6.2-sol");
    assert_eq!(initial.view.effort_label, "medium");
    assert!(initial.view.show_speed);
    assert_eq!(initial.view.speed_label.as_deref(), Some("Standard"));

    let pick_model = initial
        .view
        .bind(Action::SelectModel {
            id: "gpt-6.2-astra".into(),
            provider: "ChatGPT".into(),
        })
        .expect("astra is offered");
    assert!(initial.apply(runner.state_mut(), &pick_model, None));
    assert!(runner.state().focus_plugin_composer);
    let model_events = runner.state_mut().take_workspace_events();
    assert!(model_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::SetDefaultModel { choice, .. }
            if choice.model == "gpt-6.2-astra"
                && choice.effort == Effort::Medium
                && choice.speed == Speed::Standard
    )));

    let after_model = ComposerModel::capture(runner.state());
    let pick_effort = after_model
        .view
        .bind(Action::SelectEffort {
            effort: "high".into(),
        })
        .expect("high effort offered");
    assert!(after_model.apply(runner.state_mut(), &pick_effort, None));
    assert!(runner.state().focus_plugin_composer);
    let effort_events = runner.state_mut().take_workspace_events();
    assert!(effort_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::SetDefaultModel { choice, .. }
            if choice.model == "gpt-6.2-astra"
                && choice.effort == Effort::High
                && choice.speed == Speed::Standard
    )));

    let after_effort = ComposerModel::capture(runner.state());
    let pick_speed = after_effort
        .view
        .bind(Action::SelectSpeed {
            speed: "fast".into(),
        })
        .expect("fast speed offered for astra");
    assert!(after_effort.apply(runner.state_mut(), &pick_speed, None));
    assert!(runner.state().focus_plugin_composer);
    let speed_events = runner.state_mut().take_workspace_events();
    assert!(speed_events.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::SetDefaultModel { choice, .. }
            if choice.model == "gpt-6.2-astra"
                && choice.effort == Effort::High
                && choice.speed == Speed::Fast
    )));

    // Submit a NewRun and verify exact { model, effort, speed }.
    runner.state_mut().set_composer_text("Check architecture");
    runner.state_mut().take_workspace_events();
    runner.state_mut().apply(ShellAction::SubmitPrompt);
    let submitted = runner.state_mut().take_workspace_events();
    let request_id = submitted
        .iter()
        .find_map(|ev| match ev {
            WorkspaceEvent::NewRun {
                request,
                prompt,
                model,
                ..
            } => {
                assert_eq!(prompt, "Check architecture");
                assert_eq!(model.model, "gpt-6.2-astra");
                assert_eq!(model.effort, Effort::High);
                assert_eq!(model.speed, Speed::Fast);
                request.clone()
            }
            _ => None,
        })
        .expect("expected NewRun event");

    // Simulate LaunchFailed, change defaults, and verify retry keeps the frozen choice.
    runner.state_mut().apply_host_update(
        &HostUpdate::LaunchFailed {
            request: request_id.clone(),
            error: "offline".into(),
        },
        2,
    );
    let before_change = ComposerModel::capture(runner.state());
    let change_model = before_change
        .view
        .bind(Action::SelectModel {
            id: "gpt-6.2-luna".into(),
            provider: "ChatGPT".into(),
        })
        .unwrap();
    assert!(before_change.apply(runner.state_mut(), &change_model, None));
    let before_effort = ComposerModel::capture(runner.state());
    let change_effort = before_effort
        .view
        .bind(Action::SelectEffort {
            effort: "low".into(),
        })
        .unwrap();
    assert!(before_effort.apply(runner.state_mut(), &change_effort, None));
    runner.state_mut().take_workspace_events();
    runner.invalidate();
    runner.settle();

    runner
        .click(&format!("launch-retry-{request_id}"))
        .expect("retry button visible");
    let retried = runner.state_mut().take_workspace_events();
    assert!(retried.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::NewRun { model, .. }
            if model.model == "gpt-6.2-astra"
                && model.effort == Effort::High
                && model.speed == Speed::Fast
    )));

    // Open existing run and verify Say emits the updated default choice.
    runner
        .state_mut()
        .navigate_workspace(Route::Run(RunId("run-a".into())));
    runner.state_mut().set_composer_text("Follow up");
    runner.state_mut().take_workspace_events();
    runner.state_mut().apply(ShellAction::SubmitPrompt);
    let followups = runner.state_mut().take_workspace_events();
    assert!(followups.iter().any(|ev| matches!(
        ev,
        WorkspaceEvent::Say { text, model, .. }
            if text == "Follow up"
                && model.model == "gpt-6.2-luna"
                && model.effort == Effort::Low
                && model.speed == Speed::Standard
    )));
}

#[test]
fn client_composer_model_default_effort_and_hidden_speed_rejected() {
    let mut runner = seeded_runner(
        vec![catalog_option(
            "gpt-6.2-luna",
            "ChatGPT",
            Vec::new(),
            Vec::new(),
        )],
        "gpt-6.2-luna",
    );

    let captured = ComposerModel::capture(runner.state());
    assert_eq!(captured.view.effort_label, "medium");
    assert!(!captured.view.show_speed);
    assert!(captured.view.speed_label.is_none());

    // Hidden speed picker cannot be toggled or selected even with a forged binding.
    let forged_toggle = Binding {
        revision: captured.view.revision.clone(),
        action: Action::Toggle { menu: Menu::Speed },
    };
    let forged_select = Binding {
        revision: captured.view.revision.clone(),
        action: Action::SelectSpeed {
            speed: "fast".into(),
        },
    };
    assert!(!captured.admits(&forged_toggle));
    assert!(!captured.admits(&forged_select));
    assert!(!captured.apply(runner.state_mut(), &forged_toggle, None));
    assert!(!captured.apply(runner.state_mut(), &forged_select, None));
    assert_eq!(runner.state().selected_speed, Speed::Standard);
    assert!(runner.state_mut().take_workspace_events().is_empty());
}

#[test]
fn client_composer_model_catalog_refresh_removed_target_and_unsupported_effort_rejected()
 {
    let mut runner = seeded_runner(
        vec![
            catalog_option(
                "gpt-6.2-sol",
                "ChatGPT",
                vec![Speed::Fast],
                vec![ReasoningEffort::Low, ReasoningEffort::High],
            ),
            catalog_option("gpt-6.2-old", "ChatGPT", Vec::new(), Vec::new()),
        ],
        "gpt-6.2-sol",
    );

    // Open model menu, capture binding for gpt-6.2-old before catalog refresh.
    let before_open = ComposerModel::capture(runner.state());
    let open_models = before_open
        .view
        .bind(Action::Toggle { menu: Menu::Model })
        .unwrap();
    assert!(before_open.apply(runner.state_mut(), &open_models, None));

    let opened = ComposerModel::capture(runner.state());
    assert_eq!(opened.view.open, OpenMenu::Model);
    let stale_pick = opened
        .view
        .bind(Action::SelectModel {
            id: "gpt-6.2-old".into(),
            provider: "ChatGPT".into(),
        })
        .expect("gpt-6.2-old was offered before refresh");

    // Unsupported effort ("max" is not in sol's declared [Low, High]) is rejected.
    let unsupported_effort = Binding {
        revision: opened.view.revision.clone(),
        action: Action::SelectEffort {
            effort: "max".into(),
        },
    };
    assert!(!opened.admits(&unsupported_effort));
    assert!(!opened.apply(runner.state_mut(), &unsupported_effort, None));

    // Refresh catalog while menu is open: remove gpt-6.2-old and drop Fast speed.
    runner.state_mut().apply_host_update(
        &HostUpdate::Catalog(Box::new(catalog_with_models(
            "gpt-6.2-sol",
            vec![catalog_option(
                "gpt-6.2-sol",
                "ChatGPT",
                Vec::new(),
                vec![ReasoningEffort::Low, ReasoningEffort::High],
            )],
        ))),
        3,
    );
    runner.state_mut().take_workspace_events();

    // Stale pick from pre-refresh snapshot is rejected and emits no SetDefaultModel.
    assert!(!opened.apply(runner.state_mut(), &stale_pick, None));
    assert!(runner.state_mut().take_workspace_events().is_empty());

    let refreshed = ComposerModel::capture(runner.state());
    assert_ne!(refreshed.view.revision, opened.view.revision);
    assert!(!refreshed.view.show_speed);
    assert_eq!(refreshed.view.models.len(), 1);
    assert_eq!(refreshed.view.models[0].id, "gpt-6.2-sol");
}
