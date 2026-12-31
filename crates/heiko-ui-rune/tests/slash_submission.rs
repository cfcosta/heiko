use hegel::{TestCase, generators as gs};
use heiko_agent::{event::StopReason, tool::RunId};
use heiko_ui_plugin::OwnerId;
use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{
    catalog::{Catalog, OwnerCatalog},
    route::Route,
    update::HostUpdate,
    view::{Item, RunStatus, RunView},
    workspace::{HostCommand, WorkspaceEvent},
};

const OWNERS: [&str; 2] = [
    "agent-0199b283-f06a-722b-8c75-476700ee1000",
    "agent-0199b283-f06a-722b-8c75-476700ee0004",
];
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
struct Submission {
    run: String,
    prompt: String,
}

fn navigate(shell: &mut RuneShellState, owner: usize, slot: usize) {
    shell.navigate_workspace(Route::run_id(RUNS[owner][slot]));
}

fn drain(
    shell: &mut RuneShellState,
    submissions: &mut Vec<Submission>,
    clears: &mut Vec<String>,
) {
    let mut actual = Vec::new();
    let mut cleared = Vec::new();
    for event in shell.take_workspace_events() {
        match event {
            WorkspaceEvent::Command(HostCommand::Say { run, text, .. }) => {
                actual.push(Submission {
                    run: run.0.to_string(),
                    prompt: text,
                });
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
}

#[derive(Debug, Clone, Copy, hegel::PrettyPrintable)]
enum Step {
    SwitchOwner,
    Open(usize),
    DropRuns,
    Restore,
    Submit,
    Drain,
}

#[hegel::test(test_cases = 250)]
fn slash_submission_target_matches_the_submit_time_state_machine(tc: TestCase) {
    use Step::*;
    let steps = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            SwitchOwner,
            Open(0),
            Open(1),
            DropRuns,
            Restore,
            Submit,
            Drain,
        ]))
        .max_size(48),
    );
    check_submissions(steps);
}

fn check_submissions(steps: impl IntoIterator<Item = Step>) {
    use Step::*;
    let mut shell = RuneShellState::new_workspace(1440.0);
    let catalog = Catalog {
        owners: Some(OwnerCatalog::new(
            OWNERS.map(|id| (id.parse().unwrap(), id)),
        )),
        ..Catalog::default()
    };
    shell.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
    seed(&mut shell, 0);
    seed(&mut shell, 1);
    let mut owner = 0;
    shell.select_owner(OWNERS[owner].parse().unwrap());
    let mut slot = 0;
    let mut present = [true; 2];
    let mut submissions = Vec::new();
    let mut clears = Vec::new();
    navigate(&mut shell, owner, slot);
    for (i, step) in steps.into_iter().enumerate() {
        match step {
            SwitchOwner => {
                owner ^= 1;
                shell.select_owner(OWNERS[owner].parse().unwrap());
                navigate(&mut shell, owner, slot);
            }
            Open(next) => {
                slot = next;
                navigate(&mut shell, owner, slot);
            }
            DropRuns => {
                present[owner] = false;
                shell.update_workspace(|ws| {
                    ws.synced
                        .runs
                        .retain(|run| run.owner.to_string() != OWNERS[owner]);
                    ((), Vec::new())
                });
                slot = 0;
                navigate(&mut shell, owner, slot);
            }
            Restore => {
                if !present[owner] {
                    present[owner] = true;
                    seed(&mut shell, owner);
                    navigate(&mut shell, owner, slot);
                }
            }
            Submit => {
                let prompt = format!("/plan  revisit café {i}");
                shell.set_composer_text(prompt.clone());
                shell.apply(ShellAction::SubmitPrompt);
                if present[owner] {
                    let run = RUNS[owner][slot].to_owned();
                    clears.push(format!("draft.run.{run}"));
                    submissions.push(Submission { run, prompt });
                    assert!(shell.composer_text().is_empty());
                } else {
                    assert_eq!(
                        shell.composer_text(),
                        prompt,
                        "preserve drafts when a target is gone"
                    );
                }
            }
            Drain => drain(&mut shell, &mut submissions, &mut clears),
        }
        assert_eq!(
            shell.with_workspace(|ws| ws.owner),
            OWNERS[owner].parse::<OwnerId>().unwrap()
        );
    }
    drain(&mut shell, &mut submissions, &mut clears);
}
