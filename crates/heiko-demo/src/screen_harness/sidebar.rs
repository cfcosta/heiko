use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{route::Route, update::HostUpdate, view::Item};

use super::demo_run_view;

pub(super) enum Scenario {
    Ready,
    Back,
}

impl Scenario {
    pub(super) fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "client-sidebar-ready" => Self::Ready,
            "client-sidebar-back" => Self::Back,
            _ => return None,
        })
    }

    pub(super) fn open(self, state: &mut RuneShellState) {
        if matches!(self, Self::Back) {
            state.apply(ShellAction::GoBack);
            return;
        }
        for (id, label) in [
            ("sidebar-topic-a", "Duplicate sidebar title"),
            ("sidebar-topic-b", "Duplicate sidebar title"),
        ] {
            let mut run =
                demo_run_view(id, label, heiko_ui_plugin::OwnerId::Personal);
            run.items.push(Item::Text(
                "sidebar-fixture-private-transcript-92635".into(),
            ));
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 0);
        }
        state.select_workspace_project(&heiko_ui_plugin::OwnerId::Personal);
        state.navigate_workspace(Route::inbox());
    }
}
