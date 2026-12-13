use std::sync::{LazyLock, Mutex};

use heiko_ui_client::{
    ApiVersion,
    bundle::{HEADER, Metadata, Verified, bundle_digest},
    composer::Mode,
    composer_context::Action as ContextAction,
};
use heiko_ui_client_luau::bundle::Approval;
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{
        self,
        AtProject,
        AtRun,
        ComposerAnswer,
        ComposerHint,
        IssueBook,
        IssueHead,
    },
    tree::{ButtonSize, Kind, Node},
};
use serde_json::Value;

use super::{
    super::composer_context::{
        AnswerDispatch,
        ComposerContext,
        REPLACEMENT_SLOT,
    },
    *,
};

#[derive(Default)]
struct Fixtures {
    books: BTreeMap<String, IssueBook>,
    hints: BTreeMap<String, ComposerHint>,
    ask_answers: BTreeMap<String, ComposerAnswer>,
    goal_bands: BTreeMap<String, Node>,
    extra_bands: BTreeMap<String, Node>,
    replacements: BTreeMap<String, Node>,
}

static FIXTURES: LazyLock<Mutex<Fixtures>> =
    LazyLock::new(|| Mutex::new(Fixtures::default()));

struct TestIssuesPlugin;

impl UiPlugin for TestIssuesPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "test-composer-context-issues"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
            .fills(&[points::ISSUES.name, points::COMPOSER_HINT.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(
                points::ISSUES,
                |at: &AtProject, _view: &mut ViewCx<'_, Self>| {
                    FIXTURES.lock().unwrap().books.get(&at.project.0).cloned()
                },
            )
            .contribute(
                points::COMPOSER_HINT,
                |at: &AtProject, _view: &mut ViewCx<'_, Self>| {
                    FIXTURES.lock().unwrap().hints.get(&at.project.0).cloned()
                },
            )
    }
}

struct TestAskPlugin;

impl UiPlugin for TestAskPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "heiko-ask"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::COMPOSER_ANSWER.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute(
            points::COMPOSER_ANSWER,
            |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                FIXTURES
                    .lock()
                    .unwrap()
                    .ask_answers
                    .get(at.run.id.0.as_ref())
                    .cloned()
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle
            .act(serde_json::json!({ "action": action, "args": args }));
    }
}

struct TestGoalPlugin;

impl UiPlugin for TestGoalPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "heiko-goal"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default().fills(&[points::COMPOSER_BAND.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().contribute_at(
            points::COMPOSER_BAND,
            10,
            |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                FIXTURES
                    .lock()
                    .unwrap()
                    .goal_bands
                    .get(at.run.id.0.as_ref())
                    .cloned()
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view.handle
            .act(serde_json::json!({ "action": action, "args": args }));
    }
}

struct TestExtraBandPlugin;

impl UiPlugin for TestExtraBandPlugin {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        "test-secondary-band"
    }

    fn declaration(&self) -> Declaration {
        Declaration::default()
            .fills(&[points::COMPOSER_BAND.name, points::COMPOSER.name])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute_at(
                points::COMPOSER_BAND,
                20,
                |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                    FIXTURES
                        .lock()
                        .unwrap()
                        .extra_bands
                        .get(at.run.id.0.as_ref())
                        .cloned()
                },
            )
            .contribute(
                points::COMPOSER,
                |at: &AtRun, _view: &mut ViewCx<'_, Self>| {
                    FIXTURES
                        .lock()
                        .unwrap()
                        .replacements
                        .get(at.run.id.0.as_ref())
                        .cloned()
                },
            )
    }
}

fn install_test_plugins(fixtures: Fixtures) {
    heiko_ui_state::plugins::install_if_unset(|| {
        heiko_ui_plugin::Registry::new()
            .with(TestIssuesPlugin)
            .with(TestAskPlugin)
            .with(TestGoalPlugin)
            .with(TestExtraBandPlugin)
    });
    *FIXTURES.lock().unwrap() = fixtures;
}

fn issue(id: &str, title: &str) -> IssueHead {
    IssueHead {
        id: id.into(),
        title: title.into(),
        ..Default::default()
    }
}

fn mount_composer_package(
    state: &mut RuneShellState,
    package: &str,
    contribution: &str,
    source: &str,
) -> ClientContribution {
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
    ClientContribution {
        api: ApiVersion::V1,
        package: PackageId::new(package),
        contribution: ContributionId::new(contribution),
    }
}

#[test]
fn client_composer_context_issue_pick_sets_new_run_issue_and_scopes_to_active_project()
 {
    install_test_plugins(Fixtures {
        books: BTreeMap::from([
            (
                "work".into(),
                IssueBook {
                    issues: vec![
                        issue("is-work-1", "Fix retry jitter"),
                        issue("is-work-2", "Port composer context"),
                    ],
                    ..Default::default()
                },
            ),
            (
                "home".into(),
                IssueBook {
                    issues: vec![issue("is-home-9", "Unrelated home issue")],
                    ..Default::default()
                },
            ),
        ]),
        hints: BTreeMap::from([(
            "work".into(),
            ComposerHint {
                placeholder: "Retry the flaky sync test".into(),
                prompt: "Retry the flaky sync test with seed 7".into(),
            },
        )]),
        ..Default::default()
    });

    let mut state = workspace(1280.0);
    state.navigate_workspace(Route::NewRun);
    state.take_workspace_events();

    let initial = ComposerContext::capture(&state, Mode::NewRun);
    assert!(initial.view.show_issue_picker);
    assert!(!initial.view.issue_picker_open);
    assert_eq!(initial.view.project.as_deref(), Some("work"));
    assert_eq!(
        initial
            .view
            .issues
            .iter()
            .map(|i| i.id.as_str())
            .collect::<Vec<_>>(),
        ["is-work-1", "is-work-2"]
    );
    assert!(
        initial.view.issues.iter().all(|i| i.id != "is-home-9"),
        "other project issues must never leak into active project's picker"
    );

    let toggle = initial
        .view
        .bind(ContextAction::ToggleIssuePicker {})
        .unwrap();
    assert!(initial.apply(&mut state, &toggle));

    let opened = ComposerContext::capture(&state, Mode::NewRun);
    assert!(opened.view.issue_picker_open);
    assert!(
        opened
            .view
            .bind(ContextAction::SelectIssue {
                id: Some("is-home-9".into()),
            })
            .is_none(),
        "cannot bind issue from inactive project"
    );
    let pick = opened
        .view
        .bind(ContextAction::SelectIssue {
            id: Some("is-work-2".into()),
        })
        .unwrap();
    assert!(opened.apply(&mut state, &pick));

    let after_pick = ComposerContext::capture(&state, Mode::NewRun);
    assert!(!after_pick.view.issue_picker_open);
    assert_eq!(after_pick.view.selected_issue_label, "is-work-2");

    let apply_hint = after_pick.view.bind(ContextAction::ApplyHint {}).unwrap();
    assert!(after_pick.apply(&mut state, &apply_hint));
    assert_eq!(
        state.composer_text(),
        "Retry the flaky sync test with seed 7"
    );

    state.apply(ShellAction::SubmitPrompt);
    let events = state.take_workspace_events();
    let new_run = events
        .iter()
        .find_map(|event| match event {
            WorkspaceEvent::NewRun { issue, prompt, .. } => {
                Some((issue.clone(), prompt.clone()))
            }
            _ => None,
        })
        .expect("expected WorkspaceEvent::NewRun");
    assert_eq!(new_run.0.as_deref(), Some("is-work-2"));
    assert_eq!(new_run.1, "Retry the flaky sync test with seed 7");
}

#[test]
fn client_composer_context_ask_answer_routes_to_plugin_act_and_rejects_resolved_prompt()
 {
    install_test_plugins(Fixtures {
        ask_answers: BTreeMap::from([(
            "run-a".into(),
            ComposerAnswer {
                placeholder: "Or answer in your own words".into(),
                action: "own".into(),
                args: serde_json::json!({ "call": "c1" }),
            },
        )]),
        ..Default::default()
    });

    let mut state = workspace(1280.0);
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    state.take_workspace_events();

    let captured = ComposerContext::capture(&state, Mode::Run);
    assert!(!captured.view.show_issue_picker);
    let answer = captured
        .view
        .answer
        .as_ref()
        .expect("active heiko-ask answer");
    assert_eq!(answer.owner, "heiko-ask");
    assert_eq!(answer.action, "own");
    assert_eq!(answer.placeholder, "Or answer in your own words");

    state.set_composer_text("Use exponential backoff");
    assert_eq!(
        captured
            .dispatch_answer_if_current(&mut state, "Use exponential backoff"),
        AnswerDispatch::Dispatched
    );
    let events = state.take_workspace_events();
    assert!(
        events.iter().all(|ev| !matches!(
            ev,
            WorkspaceEvent::Say { .. } | WorkspaceEvent::NewRun { .. }
        )),
        "COMPOSER_ANSWER must never emit plain Say or NewRun: {events:?}"
    );
    let plugin_acts: Vec<_> = events
        .iter()
        .filter_map(|ev| match ev {
            WorkspaceEvent::PluginAct { plugin, action, .. } => {
                Some((plugin.as_str(), action))
            }
            _ => None,
        })
        .collect();
    assert_eq!(plugin_acts.len(), 1);
    assert_eq!(plugin_acts[0].0, "heiko-ask");
    assert_eq!(plugin_acts[0].1["action"], "own");
    assert_eq!(plugin_acts[0].1["args"]["call"], "c1");
    assert_eq!(plugin_acts[0].1["args"]["text"], "Use exponential backoff");

    // Once the prompt is resolved, a stale submission captured against the old
    // prompt must be rejected and emit neither PluginAct nor plain Say.
    FIXTURES.lock().unwrap().ask_answers.remove("run-a");
    state.set_composer_text("Late duplicate answer");
    state.take_workspace_events();
    assert_eq!(
        captured
            .dispatch_answer_if_current(&mut state, "Late duplicate answer"),
        AnswerDispatch::RejectedStale
    );
    assert!(
        state.take_workspace_events().is_empty(),
        "resolved prompt must not fall through to Say or duplicate PluginAct"
    );
}

#[test]
fn client_composer_context_goal_band_renders_on_desktop_and_phone_and_retains_owner()
 {
    install_test_plugins(Fixtures {
        goal_bands: BTreeMap::from([(
            "run-a".into(),
            Node::row([
                Node::text("Goal: keep tests green"),
                Node::button(
                    "Clear goal",
                    Kind::Ghost,
                    ButtonSize::Small,
                    "clear_goal",
                    serde_json::json!({}),
                ),
            ]),
        )]),
        extra_bands: BTreeMap::from([(
            "run-a".into(),
            Node::text("Secondary band"),
        )]),
        ..Default::default()
    });

    let mut state = workspace(1280.0);
    let default_source = format!(
        "local composer = (function()\n{}\nend)()\nreturn composer.contribution",
        include_str!("../../../../../../client/default/src/composer.luau")
    );
    let default_composer = mount_composer_package(
        &mut state,
        "heiko-default-composer",
        "composer",
        &default_source,
    );
    state
        .set_client_composer_override(Some(default_composer.clone()))
        .unwrap();
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    state.take_workspace_events();

    assert_eq!(state.active_composer_owner(), Some(default_composer));

    let ctx = ComposerContext::capture(&state, Mode::Run);
    assert_eq!(ctx.view.bands.len(), 2);
    assert_eq!(ctx.view.bands[0].owner, "heiko-goal");
    assert_eq!(ctx.view.bands[1].owner, "test-secondary-band");
    assert_eq!(
        ctx.mount_names(),
        vec![
            ctx.view.bands[0].mount.as_str(),
            ctx.view.bands[1].mount.as_str()
        ]
    );

    let mut runner = RuneScreenRunner::new(state, (1280.0, 800.0));
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Goal: keep tests green")),
        "goal band must render on desktop"
    );
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Secondary band")),
        "secondary band must render in contribution order on desktop"
    );

    runner.resize(390.0, 844.0);
    assert!(
        runner
            .elements()
            .iter()
            .any(|el| el.text.as_deref() == Some("Goal: keep tests green")),
        "goal band must render on phone"
    );
    assert_eq!(
        runner.state().active_composer_owner().map(|o| o.package),
        Some(PackageId::new("heiko-default-composer"))
    );

    // Clicking the goal band's button dispatches to heiko-goal (its owner).
    let clear_key = runner
        .elements()
        .into_iter()
        .find(|el| {
            !el.exiting
                && el.role == "button"
                && el.label.as_deref() == Some("Clear goal")
        })
        .and_then(|el| el.key)
        .expect("Clear goal button in goal band");
    runner.click(&clear_key).unwrap();
    let events = runner.state_mut().take_workspace_events();
    assert!(
        events.iter().any(|ev| matches!(
            ev,
            WorkspaceEvent::PluginAct { plugin, action, .. }
                if plugin == "heiko-goal" && action["action"] == "clear_goal"
        )),
        "goal band action must stay owned by heiko-goal: {events:?}"
    );
}

#[test]
fn client_composer_context_alternate_composer_repositions_mounts_without_child_privileges()
 {
    install_test_plugins(Fixtures {
        goal_bands: BTreeMap::from([(
            "run-a".into(),
            Node::text("Goal band mounted"),
        )]),
        replacements: BTreeMap::from([(
            "run-a".into(),
            Node::text("Plugin replacement composer"),
        )]),
        ..Default::default()
    });

    let mut state = workspace(1280.0);
    let alt_source = r#"
local ui = require("heiko").ui
return ui.replace.composer {
    id = "alt-composer",
    render = function(props, base)
        if props.compact then
            return base
        end
        return ui.stack({ base, ui.text("Alternate wrapper chrome") })
    end,
}
"#;
    let alt_owner = mount_composer_package(
        &mut state,
        "alt-composer-pkg",
        "alt-composer",
        alt_source,
    );
    state
        .set_client_composer_override(Some(alt_owner.clone()))
        .unwrap();
    state.navigate_workspace(Route::Run(RunId("run-a".into())));

    assert_eq!(state.active_composer_owner(), Some(alt_owner));

    let ctx = ComposerContext::capture(&state, Mode::Run);
    assert_eq!(ctx.view.bands.len(), 1);
    assert_eq!(ctx.view.bands[0].owner, "heiko-goal");
    assert_eq!(
        ctx.view
            .replacement
            .as_ref()
            .map(|slot| (slot.mount.as_str(), slot.owner.as_str())),
        Some((REPLACEMENT_SLOT, "test-secondary-band"))
    );
    // Drawing each sealed mount resolves only to its original plugin owner,
    // and unknown mount names are never granted to the wrapping composer.
    assert!(
        ctx.draw_mount(&state, &ctx.view.bands[0].mount, 640.0, None, None)
            .is_some()
    );
    assert!(
        ctx.draw_mount(&state, REPLACEMENT_SLOT, 640.0, None, None)
            .is_some()
    );
    assert!(
        ctx.draw_mount(
            &state,
            "plugin/composer-band/0/forged",
            640.0,
            None,
            None
        )
        .is_none()
    );
}

#[test]
fn client_composer_context_rejects_reordered_removed_issue_and_run_switch_under_open_popup()
 {
    install_test_plugins(Fixtures {
        books: BTreeMap::from([(
            "work".into(),
            IssueBook {
                issues: vec![
                    issue("is-1", "First issue"),
                    issue("is-2", "Second issue"),
                ],
                ..Default::default()
            },
        )]),
        ask_answers: BTreeMap::from([(
            "run-a".into(),
            ComposerAnswer {
                placeholder: "Answer run-a".into(),
                action: "own".into(),
                args: serde_json::json!({ "call": "c-a" }),
            },
        )]),
        ..Default::default()
    });

    let mut state = workspace(1280.0);
    state.navigate_workspace(Route::NewRun);
    state.take_workspace_events();

    let closed = ComposerContext::capture(&state, Mode::NewRun);
    let open_action = closed
        .view
        .bind(ContextAction::ToggleIssuePicker {})
        .unwrap();
    assert!(closed.apply(&mut state, &open_action));

    let opened = ComposerContext::capture(&state, Mode::NewRun);
    let pick_first = opened
        .view
        .bind(ContextAction::SelectIssue {
            id: Some("is-1".into()),
        })
        .unwrap();

    // 1. Reorder issues under open popup -> stale binding rejected.
    FIXTURES.lock().unwrap().books.insert(
        "work".into(),
        IssueBook {
            issues: vec![
                issue("is-2", "Second issue"),
                issue("is-1", "First issue"),
            ],
            ..Default::default()
        },
    );
    assert!(!opened.clone().apply(&mut state, &pick_first));
    assert_eq!(
        state.with_workspace(|ws| ws.new_run_issue().map(str::to_owned)),
        None
    );

    // 2. Remove issue under open popup -> stale binding rejected.
    let reordered = ComposerContext::capture(&state, Mode::NewRun);
    let pick_removed = reordered
        .view
        .bind(ContextAction::SelectIssue {
            id: Some("is-1".into()),
        })
        .unwrap();
    FIXTURES.lock().unwrap().books.insert(
        "work".into(),
        IssueBook {
            issues: vec![issue("is-2", "Second issue")],
            ..Default::default()
        },
    );
    assert!(!reordered.apply(&mut state, &pick_removed));
    assert_eq!(
        state.with_workspace(|ws| ws.new_run_issue().map(str::to_owned)),
        None
    );

    // 3. Switch route to a run while popup was open -> stale binding rejected.
    let before_switch = ComposerContext::capture(&state, Mode::NewRun);
    let pick_second = before_switch
        .view
        .bind(ContextAction::SelectIssue {
            id: Some("is-2".into()),
        })
        .unwrap();
    state.navigate_workspace(Route::Run(RunId("run-a".into())));
    assert!(!before_switch.apply(&mut state, &pick_second));
    assert_eq!(
        state.with_workspace(|ws| ws.new_run_issue().map(str::to_owned)),
        None
    );

    // 4. Switch active run under an active COMPOSER_ANSWER -> stale answer
    // submission rejected with zero wrong-run Say or PluginAct.
    let on_run_a = ComposerContext::capture(&state, Mode::Run);
    assert!(on_run_a.view.answer.is_some());
    state.select_workspace_project(&"home".into());
    state.navigate_workspace(Route::Run(RunId("run-b".into())));
    state.take_workspace_events();
    assert_eq!(
        on_run_a.dispatch_answer_if_current(&mut state, "Stale run-a answer"),
        AnswerDispatch::RejectedStale
    );
    assert!(state.take_workspace_events().is_empty());
}
