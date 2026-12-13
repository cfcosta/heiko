use heiko_agent::tool::RunId;
use heiko_ui_rune::RuneScreenRunner;
use heiko_ui_state::{
    catalog::Project,
    route::Tab,
    update::HostUpdate,
    view::RunView,
};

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
            state.select_workspace_project(&"phone-lists-other".into());
            return;
        }
        state.use_remote_legacy_pages();
        state.set_legacy_page_connection(false);
        let mut catalog = state.with_workspace(|ws| ws.synced.catalog.clone());
        catalog.projects = vec![
            Project::new("phone-lists-work", "Lists work", []),
            Project::new("phone-lists-other", "Lists other", []),
        ];
        state.apply_host_update(&HostUpdate::Catalog(Box::new(catalog)), 0);
        if matches!(self, Self::Runs) {
            let history = (0..201)
                .map(|index| {
                    RunView::new(
                        RunId(format!("phone-list-run-{index}").into()),
                        format!("Cached run {index}"),
                        "coder",
                        "model",
                    )
                    .in_project("phone-lists-work", "phone-lists-work")
                })
                .chain(std::iter::once(
                    RunView::new(
                        RunId("foreign-phone-run".into()),
                        "Other project only",
                        "coder",
                        "model",
                    )
                    .in_project("phone-lists-other", "phone-lists-other"),
                ))
                .collect();
            state.apply_host_update(&HostUpdate::History(history), 0);
        }
        state.select_workspace_project(&"phone-lists-work".into());
        state.switch_workspace_tab(if matches!(self, Self::Runs) {
            Tab::Runs
        } else {
            Tab::More
        });
    }
}
