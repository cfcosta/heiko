//! heiko-direnv's UI (ADR 0017): `.envrc` questions as items of the
//! project's inbox ([`points::INBOX`]), answered there.

pub mod client_surface;
pub mod view;

use heiko_ui_plugin::{Fold, Manifest, RunCx, UiPlugin, ViewCx, points};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{NAME, ProjectData, Record, Settings};

/// heiko-direnv with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct DirenvUi;

/// Where a run's workspace's environment stands, as heiko-direnv's records
/// leave it: the last one.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub now: Option<Record>,
}

impl Fold for State {
    type Record = Record;

    fn apply(&mut self, record: Record, _run: &mut dyn RunCx) {
        self.now = Some(record);
    }
}

impl UiPlugin for DirenvUi {
    type State = State;
    type Data = ();
    type ProjectData = ProjectData;
    type Settings = Settings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .seams(&[
                heiko_ui_plugin::Seam::Start,
                heiko_ui_plugin::Seam::OnEvent,
            ])
            .services(&[
                heiko_ui_plugin::services::names::WORKSPACE_DIR,
                heiko_ui_plugin::services::names::RUN_REPOS,
            ])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute_many(points::INBOX, view::inbox)
            .client_surface(client_surface::DirenvSettingsSurface)
            .client_surface(client_surface::DirenvContributionsSurface)
    }

    /// Carry out the act an inbox action asks for.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        view::on_action(action, args, view);
    }
}
