use hegel::{TestCase, generators as gs};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::OwnerId;
use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{
    catalog::{Catalog, OwnerCatalog},
    models::{Effort, ModelChoice},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::{HostCommand, WorkspaceEvent},
};

const OWNERS: [&str; 2] =
    ["personal", "agent-0199b283-f06a-722b-8c75-476700ee0004"];
const PERSONAL: usize = 0;
const RUNS: [[&str; 2]; 2] = [["a", "b"], ["c", "d"]];

fn seed(shell: &mut RuneShellState, owner: usize) {
    for name in RUNS[owner] {
        let mut run = RunView::new(RunId(name.into()), name, "coder", "one");
        run.owner = OWNERS[owner].parse().unwrap();
        run.status = RunStatus::Finished(StopReason::Stop);
        run.items.push(Item::Text("Synthetic output".into()));
        shell.apply_host_update(&HostUpdate::Run(Box::new(run)), 1);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    Run(String),
    New,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Submission {
    target: Target,
    prompt: String,
    model: String,
}

#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Surface {
    Run(usize),
    NewRun,
}

fn navigate(shell: &mut RuneShellState, owner: usize, surface: Surface) {
    let route = match surface {
        Surface::Run(slot) => Route::Run(RunId(RUNS[owner][slot].into())),
        Surface::NewRun => Route::NewRun,
    };
    shell.navigate_workspace(route);
}

fn drain(
    shell: &mut RuneShellState,
    submissions: &mut Vec<Submission>,
    clears: &mut Vec<String>,
) -> Option<(Submission, heiko_ui_state::RequestId)> {
    let mut actual = Vec::new();
    let mut cleared = Vec::new();
    let mut retry = None;
    for event in shell.take_workspace_events() {
        match event {
            WorkspaceEvent::Command(HostCommand::Say {
                run,
                text,
                model,
                ..
            }) => {
                actual.push(Submission {
                    target: Target::Run(run.0.to_string()),
                    prompt: text,
                    model: model.model,
                });
            }
            WorkspaceEvent::Command(HostCommand::NewRun {
                prompt,
                model,
                request,
                ..
            }) => {
                let submission = Submission {
                    target: Target::New,
                    prompt,
                    model: model.model,
                };
                retry = Some((submission.clone(), request));
                actual.push(submission);
            }
            WorkspaceEvent::Command(HostCommand::Ui {
                event,
                class_a: Some(stamp),
            }) if event.plugin == "heiko-composer" && event.value.is_none() => {
                assert!(
                    stamp
                        .delta
                        .drafts
                        .contains_key(&(event.plugin, event.key.clone()))
                );
                cleared.push(event.key);
            }
            _ => {}
        }
    }
    assert_eq!(actual, std::mem::take(submissions));
    assert_eq!(cleared, std::mem::take(clears));
    assert!(shell.take_workspace_events().is_empty());

    retry
}

#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Step {
    SwitchOwner,
    Open(Surface),
    ChangeModel,
    DropRuns,
    Restore,
    Submit,
    Drain,
    Retry,
}

#[hegel::test(test_cases = 250)]
fn slash_submission_target_matches_the_submit_time_state_machine(tc: TestCase) {
    use Step::*;
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            SwitchOwner,
            Open(Surface::Run(0)),
            Open(Surface::Run(1)),
            Open(Surface::NewRun),
            ChangeModel,
            DropRuns,
            Restore,
            Submit,
            Drain,
            Retry,
        ]))
        .max_size(48),
    );
    check_submissions(steps);
}

fn check_submissions(steps: impl IntoIterator<Item = Step>) {
    use Step::*;
    let mut shell = RuneShellState::new_workspace(1440.0);
    let mut catalog = Catalog {
        owners: Some(OwnerCatalog::new(
            OWNERS.map(|id| (id.parse().unwrap(), id)),
        )),
        ..Catalog::default()
    };
    catalog.models.settings.composer =
        ModelChoice::new("one", Effort::default());
    shell.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    seed(&mut shell, 0);
    seed(&mut shell, 1);
    let mut owner = PERSONAL;
    shell.select_owner(OWNERS[owner].parse().unwrap());
    let mut surface = Surface::Run(0);
    let mut present = [true; 2];
    let mut model = "one";
    let mut submissions = Vec::new();
    let mut clears = Vec::new();
    let mut retry = None;
    navigate(&mut shell, owner, surface);
    for (i, step) in steps.into_iter().enumerate() {
        match step {
            SwitchOwner => {
                owner ^= 1;
                shell.select_owner(OWNERS[owner].parse().unwrap());
                navigate(&mut shell, owner, surface);
            }
            Open(next) => {
                surface = next;
                navigate(&mut shell, owner, surface);
            }
            ChangeModel => {
                model = if model == "one" { "two" } else { "one" };
                shell.apply(ShellAction::ActivateModel(model.into()));
            }
            DropRuns => {
                present[owner] = false;
                shell.update_workspace(|ws| {
                    ws.synced
                        .runs
                        .retain(|run| run.owner.to_string() != OWNERS[owner]);
                    ((), Vec::new())
                });
                surface = Surface::Run(0);
                navigate(&mut shell, owner, surface);
            }
            Restore => {
                if !present[owner] {
                    present[owner] = true;
                    seed(&mut shell, owner);
                    navigate(&mut shell, owner, surface);
                }
            }
            Submit => {
                let target = match surface {
                    Surface::Run(slot) if present[owner] => {
                        Some(Target::Run(RUNS[owner][slot].into()))
                    }
                    Surface::NewRun => Some(Target::New),
                    _ => None,
                };
                let prompt = format!("/plan  revisit café {i}");
                shell.set_composer_text(prompt.clone());
                shell.apply(ShellAction::SubmitPrompt);
                if let Some(target) = target {
                    clears.push(match &target {
                        Target::Run(id) => format!("draft.run.{id}"),
                        Target::New => "draft.new.personal".into(),
                    });
                    submissions.push(Submission {
                        target,
                        prompt,
                        model: model.into(),
                    });
                    assert!(shell.composer_text().is_empty());
                } else {
                    assert_eq!(
                        shell.composer_text(),
                        prompt,
                        "preserve drafts when a target is gone"
                    );
                }
            }
            Drain => {
                if let Some(new) =
                    drain(&mut shell, &mut submissions, &mut clears)
                {
                    retry = Some(new);
                }
            }
            Retry => {
                if let Some((submission, request)) = &retry {
                    shell.apply_host_update(
                        &HostUpdate::LaunchFailed {
                            request: *request,
                            error: "fixture retry".into(),
                        },
                        9,
                    );
                    shell
                        .update_workspace(|ws| ((), ws.retry_launch(*request)));
                    submissions.push(submission.clone());
                }
            }
        }
        match surface {
            Surface::NewRun => owner = PERSONAL,
            Surface::Run(_) => {}
        }
        assert_eq!(
            shell.with_workspace(|ws| ws.owner),
            OWNERS[owner].parse::<OwnerId>().unwrap()
        );
    }
    drain(&mut shell, &mut submissions, &mut clears);
}
