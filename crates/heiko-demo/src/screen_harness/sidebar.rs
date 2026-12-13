use heiko_agent::tool::RunId;
use heiko_ui_rune::{RuneShellState, ShellAction};
use heiko_ui_state::{
    route::Route,
    update::HostUpdate,
    view::{Item, Origin, RunView},
};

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
        for (id, label, parent) in [
            ("sidebar-topic-a", "Duplicate sidebar title", None),
            ("sidebar-topic-b", "Duplicate sidebar title", None),
            (
                "sidebar-child",
                "Nested sidebar run",
                Some("sidebar-topic-b"),
            ),
        ] {
            let mut run =
                RunView::new(RunId(id.into()), label, "coder", "model")
                    .in_project("heiko-agent", "heiko-agent");
            run.items.push(Item::Text(
                "sidebar-fixture-private-transcript-92635".into(),
            ));
            if let Some(parent) = parent {
                run.origin = Origin::SubAgent {
                    parent: RunId(parent.into()),
                };
            }
            state.apply_host_update(&HostUpdate::Run(Box::new(run)), 0);
        }
        state.select_workspace_project(&"heiko-agent".into());
        state.navigate_workspace(Route::inbox());
    }
}
