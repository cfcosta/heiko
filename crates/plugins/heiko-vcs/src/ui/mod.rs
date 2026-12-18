//! heiko-vcs's UI data and state keys (ADR 0017, ADR 0045): change
//! parsing for `vcs_status`, `vcs_diff`, `vcs_show`, `vcs_log`, and
//! `vcs_commit`, plus UI state keys under [`file_id`] and [`pick_key`].

pub mod change_diff;
pub mod change_log;
pub mod change_status;
pub mod commit;
pub mod vcs_cards_surface;
pub mod vcs_landed_surface;

use heiko_agent::tool::RunId;
use heiko_ui_plugin::{Manifest, UiPlugin, ViewCx};
use serde_json::Value;

/// The name heiko-vcs goes by in the interface.
pub const NAME: &str = "heiko-vcs";

/// heiko-vcs with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct VcsUi;

/// The action that sets a UI state key: `{"key": …, "value": …}`, a
/// null value clearing it. A log's rows pick their change with it, and
/// a diff's files open with it.
const SET: &str = "set";

pub(crate) fn pick_key_for(run: &str, call_id: &str) -> String {
    format!("pick:{run}:{call_id}")
}

/// The UI state key holding the change picked in a log card, as its
/// full change id.
pub fn pick_key(run: &RunId, call_id: &str) -> String {
    pick_key_for(run.0.as_ref(), call_id)
}

pub(crate) fn file_id_for(run: &str, call_id: &str, path: &str) -> String {
    format!("file:{run}:{call_id}:{path}")
}

/// The id of a file in a card; whether its hunks show is the UI state
/// under this id's `tree::open_key`.
pub fn file_id(run: &RunId, call_id: &str, path: &str) -> String {
    file_id_for(run.0.as_ref(), call_id, path)
}

/// What a log's pick becomes when `change_id` is clicked: that change,
/// or none when it is already the one picked.
pub fn pick(current: Option<&str>, change_id: &str) -> Option<String> {
    (current != Some(change_id)).then(|| change_id.to_owned())
}

impl UiPlugin for VcsUi {
    type State = ();
    type Data = ();
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> heiko_ui_plugin::Declaration {
        heiko_ui_plugin::Declaration::new()
            .fills(&[heiko_ui_plugin::vcs::VCS.name()])
            .provides(&[heiko_ui_plugin::services::names::VCS])
            .seams(&[
                heiko_ui_plugin::Seam::Tools,
                heiko_ui_plugin::Seam::Start,
                heiko_ui_plugin::Seam::AfterTool,
                heiko_ui_plugin::Seam::OnEvent,
                heiko_ui_plugin::Seam::BeforeStop,
                heiko_ui_plugin::Seam::Finish,
            ])
            .services(&[heiko_ui_plugin::services::names::IDENTITY])
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .client_surface(vcs_cards_surface::VcsCardsSurface)
            .client_surface(vcs_landed_surface::VcsLandedSurface)
    }

    /// What a card's buttons ask: a log's pick, a diff's file opened.
    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action != SET {
            return;
        }
        let Some(key) = args.get("key").and_then(Value::as_str) else {
            return;
        };
        let value = args.get("value").filter(|value| !value.is_null());
        view.handle.set_ui(key, value.cloned());
    }
}
