//! Toolkit-agnostic side effects emitted by pure shell dispatchers and
//! applied by the active UI renderer (e.g., Rune `Tx`) at the boundary.

use heiko_ui_state::setup::RequestId;

/// Ticket identifying an in-flight repository folder-picker request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderRequest {
    pub id: RequestId,
    pub installation: Option<u64>,
}

/// Side effect requested by a toolkit-agnostic shell dispatcher.
#[derive(Clone, Debug, PartialEq)]
pub enum ShellEffect {
    FocusWhenShown {
        key: String,
        select_all: bool,
    },
    ScrollToInstant {
        key: String,
        x: f32,
        y: f32,
    },
    ScrollIntoViewIn {
        container: String,
        target: String,
    },
    OpenRepoFolderDialog {
        title: String,
        request: FolderRequest,
    },
}
