//! A main chat's crew (ADR 0031): pure types live in [`heiko_ui_state::crew`].

use heiko_agent::tool::RunId;
pub use heiko_ui_state::crew::*;

use crate::{
    view::{Origin, RunView},
    workspace::Workspace,
};

impl Workspace {
    /// The sub-agents `main` spawned that the tray shows, newest first:
    /// only those still working; finished sub-agents leave the tray
    /// immediately.
    pub fn crew<'a>(&'a self, main: &'a RunView) -> Vec<Member<'a>> {
        self.sub_agents_of(&main.id)
            .filter(|run| run.status.is_live() && run.ending.is_none())
            .map(|run| Member {
                run,
                standing: standing(run),
            })
            .collect()
    }

    /// `run`'s sub-agents with a view here, newest first.
    pub fn sub_agents_of<'a>(
        &'a self,
        run: &'a RunId,
    ) -> impl Iterator<Item = &'a RunView> {
        self.runs.iter().filter(move |view| {
            matches!(&view.origin, Origin::SubAgent { parent } if parent == run)
        })
    }

    /// The run the sidebar marks for `run`: a sub-agent has no row of
    /// its own, and the run that spawned it stands for it; any other run
    /// is marked itself.
    pub fn listed_as<'a>(&self, run: &'a RunView) -> &'a RunId {
        match &run.origin {
            Origin::SubAgent { parent } => parent,
            _ => &run.id,
        }
    }
}
