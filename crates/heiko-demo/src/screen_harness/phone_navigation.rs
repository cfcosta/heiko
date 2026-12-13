use heiko_agent::tool::RunId;
use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{
    catalog::Project,
    route::Route,
    update::HostUpdate,
    view::RunView,
};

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
        state.use_remote_legacy_pages();
        state.set_legacy_page_connection(false);
        let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
        catalog.projects = vec![
            Project::new("phone-nav-a", "Phone project A", []),
            Project::new("phone-nav-b", "Phone project B", []),
        ];
        state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
        state.apply_host_update(
            &HostUpdate::Run(Box::new(
                RunView::new(
                    RunId("phone-nav-task".into()),
                    "Cached phone detail",
                    "coder",
                    "model",
                )
                .in_project("phone-nav-b", "phone-nav-b"),
            )),
            0,
        );
        state.select_workspace_project(&"phone-nav-a".into());
        state.navigate_workspace(Route::inbox());
        state.switch_workspace_tab(heiko_ui_state::route::Tab::Inbox);
    }
}
