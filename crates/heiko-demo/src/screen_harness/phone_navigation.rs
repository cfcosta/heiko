use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{catalog::Project, route::Route, update::HostUpdate};

use super::{demo_run_view, replace_catalog_projects, set_remote_shell};

pub(super) enum Scenario {
    Cached,
    Back,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "client-phone-navigation-cached" => Self::Cached,
            "client-phone-navigation-back" => Self::Back,
            _ => return None,
        })
    }

    pub(super) fn open(self, state: &mut RuneShellState) {
        if matches!(self, Self::Back) {
            state.apply(ShellAction::GoBack);
            return;
        }
        set_remote_shell(state, false);
        replace_catalog_projects(
            state,
            vec![
                Project::new(
                    heiko_ui_plugin::OwnerId::Personal,
                    "Phone project A",
                ),
                Project::new(
                    "agent-0199b283-f06a-722b-8c75-476700ee0004"
                        .parse()
                        .unwrap(),
                    "Phone project B",
                ),
            ],
        );
        state.apply_host_update(
            &HostUpdate::Run(Box::new(demo_run_view(
                "phone-nav-task",
                "Cached phone detail",
                "agent-0199b283-f06a-722b-8c75-476700ee0004"
                    .parse()
                    .unwrap(),
            ))),
            0,
        );
        state.select_workspace_project(&heiko_ui_plugin::OwnerId::Personal);
        state.navigate_workspace(Route::inbox());
        state.switch_workspace_tab(heiko_ui_state::route::Tab::Inbox);
    }
}
