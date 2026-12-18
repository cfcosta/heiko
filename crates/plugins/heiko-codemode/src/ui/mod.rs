//! heiko-codemode's UI (ADR 0017, ADR 0089): the `codemode` call card via
//! [`CodemodeCardSurface`], plus the run store/inference fold state.

pub mod client_surface;
mod model;

pub use client_surface::CodemodeCardSurface;
use heiko_ui_plugin::{Manifest, UiPlugin};
pub use model::{
    State,
    TraceView,
    calls_key,
    code_key,
    description,
    failure,
    inference_traces,
    printed_key,
    script,
    wall,
};

use crate::PLUGIN;

/// heiko-codemode with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct CodemodeUi;

impl UiPlugin for CodemodeUi {
    type State = State;
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        PLUGIN
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        // Its `start` lists the Luau signatures of the tools in the run's
        // plan and nests `Direct` tools under `codemode`, so every plugin
        // that adds tools comes first.
        heiko_ui_plugin::Declaration::new()
            .after(&[
                "heiko-agents",
                "heiko-luau-plugins",
                "heiko-mcp",
                "heiko-tools",
                "heiko-vcs",
            ])
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
            ])
            .services(&[
                heiko_decide::SERVICE,
                heiko_ui_plugin::services::names::MODEL,
                heiko_ui_plugin::services::names::WORKSPACE_DIR,
                heiko_ui_plugin::services::names::ARTIFACTS,
                heiko_ui_plugin::services::names::REPO_TREE,
            ])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new().client_surface(CodemodeCardSurface)
    }
}
