//! `window.state.run_change`: all a session changed in its repository, file
//! by file (ADR 0093).

use heiko_ui_data::diff::FileDiff;
use heiko_ui_plugin::{
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        MAX_ERROR_BYTES,
        MountedNativeSlot,
        display_capped as display,
    },
    tree::open_key,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    NAME as OWNER,
    vcs_cards_surface::{FileRows, VcsFileRow},
};

/// Stands for the whole change where a card's files name their call.
const CHANGE: &str = "~change";
const MAX_FILES: usize = 200;
/// A change this small opens with every diff in view.
const OPEN_LINES: usize = 400;

#[derive(Debug, Clone, Copy, Default)]
pub struct RunChangeSurface;

/// What the change's half of the tab shows.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
enum Page {
    #[default]
    Changes,
    Checks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct View {
    run: String,
    page: Page,
    /// The host has not said yet.
    loading: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    uncommitted: bool,
    added: usize,
    removed: usize,
    files: Vec<VcsFileRow>,
    more_files: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Dispatch {
    RunChangeShow { run: String, page: Page },
    RunChangeToggleFile { run: String, file_id: String },
}

fn page_key(run: &str) -> String {
    format!("page:{run}")
}

fn capture(
    host: &dyn ClientSurfaceHost,
) -> Option<(View, Vec<MountedNativeSlot>)> {
    let run = host.selected_run()?;
    run.checkout.as_ref()?;
    let id = run.id.0.to_string();
    let ui_state = host.merged_plugin_ui(OWNER);
    let page = ui_state
        .get(&page_key(&id))
        .and_then(|page| Page::deserialize(page).ok())
        .unwrap_or_default();
    let mut view = View {
        run: id.clone(),
        page,
        loading: run.change.is_none(),
        error: None,
        uncommitted: false,
        added: 0,
        removed: 0,
        files: Vec::new(),
        more_files: 0,
    };
    let mut slots = Vec::new();
    match run.change.as_deref() {
        Some(Err(error)) => view.error = Some(display(error, MAX_ERROR_BYTES)),
        Some(Ok(Some(change))) => {
            let sum = |lines: fn(&FileDiff) -> usize| {
                change.files.iter().map(lines).sum::<usize>()
            };
            view.added = sum(|file| file.added);
            view.removed = sum(|file| file.removed);
            view.uncommitted = change.uncommitted;
            (view.files, view.more_files) = FileRows {
                run: &id,
                call_id: CHANGE,
                limit: MAX_FILES,
                conflicts: &[],
                interactive: true,
                open: view.added + view.removed <= OPEN_LINES,
            }
            .build(&change.files, &ui_state, &mut slots);
        }
        _ => {}
    }
    Some((view, slots))
}

impl ClientSurface for RunChangeSurface {
    fn key(&self) -> &'static str {
        "run_change"
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let (view, slots) = capture(host)?;
        let view = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::with_slots(view, slots))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !kind.starts_with("run_change_") {
            return false;
        }
        let Ok(event) = Dispatch::deserialize(payload) else {
            return false;
        };
        let Some((view, _)) = capture(host) else {
            return true;
        };
        match event {
            Dispatch::RunChangeShow { run, page } if run == view.run => {
                let value = serde_json::to_value(page).ok();
                host.set_plugin_ui(
                    OWNER,
                    &page_key(&run),
                    value.filter(|_| page != Page::default()),
                );
            }
            Dispatch::RunChangeToggleFile { run, file_id }
                if run == view.run =>
            {
                if let Some(row) =
                    view.files.iter().find(|row| row.file_id == file_id)
                {
                    let open = Value::Bool(!row.expanded);
                    host.set_plugin_ui(OWNER, &open_key(&file_id), Some(open));
                }
            }
            _ => {}
        }
        true
    }
}
