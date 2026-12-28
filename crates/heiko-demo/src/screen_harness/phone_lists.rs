use heiko_ui_rune::RuneScreenRunner;
use heiko_ui_state::{catalog::Project, route::Tab, update::HostUpdate};

use super::{demo_run_view, replace_catalog_projects, set_remote_shell};

pub(super) enum Scenario {
    Runs,
    More,
    LastRun,
    OtherProject,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "client-phone-lists-runs" => Self::Runs,
            "client-phone-lists-more" => Self::More,
            "client-phone-lists-last-run" => Self::LastRun,
            "client-phone-lists-other-project" => Self::OtherProject,
            _ => return None,
        })
    }

    pub(super) fn open(self, runner: &mut RuneScreenRunner) {
        if matches!(self, Self::LastRun) {
            runner.scroll_to_y("client-list-phone-runs", 100_000.);
            return;
        }
        let state = runner.state_mut();
        if matches!(self, Self::OtherProject) {
            state.select_workspace_project(
                &"agent-0199b283-f06a-722b-8c75-476700ee0004"
                    .parse()
                    .unwrap(),
            );
            return;
        }
        set_remote_shell(state, false);
        replace_catalog_projects(
            state,
            vec![
                Project::new(heiko_ui_plugin::OwnerId::Personal, "Lists work"),
                Project::new(
                    "agent-0199b283-f06a-722b-8c75-476700ee0004"
                        .parse()
                        .unwrap(),
                    "Lists other",
                ),
            ],
        );
        if matches!(self, Self::Runs) {
            let history = (0..201)
                .map(|index| {
                    demo_run_view(
                        format!("phone-list-run-{index}"),
                        format!("Cached run {index}"),
                        heiko_ui_plugin::OwnerId::Personal,
                    )
                })
                .chain(std::iter::once(demo_run_view(
                    "foreign-phone-run",
                    "Other project only",
                    "agent-0199b283-f06a-722b-8c75-476700ee0004"
                        .parse()
                        .unwrap(),
                )))
                .collect();
            state.apply_host_update(&HostUpdate::History(history), 0);
        }
        state.select_workspace_project(&heiko_ui_plugin::OwnerId::Personal);
        state.switch_workspace_tab(if matches!(self, Self::Runs) {
            Tab::Runs
        } else {
            Tab::More
        });
    }
}
