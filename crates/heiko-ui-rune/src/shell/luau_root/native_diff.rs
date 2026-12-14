use std::sync::{Arc, Mutex};

use heiko_ui_client::{
    binding::MountId,
    plan::{MountToken, Node},
};
use heiko_ui_client_luau::root::Frame;
use heiko_ui_data::diff::FileDiff;
use heiko_ui_kit_rune::{
    diff::unified_diff,
    theme::{Theme, sp},
};
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::headless::HeadlessWorkspace,
};
use rune::{El, col, text};

use crate::RuneShellState;

pub(super) const SLOT: &str = "native/workspace-diff";
const MAX_BYTES: usize = 512 * 1024;
const MAX_LINES: usize = 10_000;

#[derive(Clone, PartialEq, Eq)]
struct Selection {
    repository: String,
    path: String,
    revisions: (String, String),
}

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    peer: Option<ClientScope>,
    project: String,
    selection: Option<Selection>,
}

#[derive(Clone, PartialEq, Eq)]
enum Content {
    SelectFile,
    Unavailable,
    TooLarge,
    Diff(FileDiff),
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Projection {
    scope: Scope,
    content: Content,
}

impl Projection {
    pub fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        let peer = state.client_scope.as_ref();
        if !matches!(workspace.route(), Route::Workspace)
            || (state.remote_page_connection().is_some()
                && (peer.is_none() || peer != workspace.client_peer()))
        {
            return None;
        }
        let project = workspace.active_project_id()?;
        let snapshot = workspace.project_workspace(&project)?;
        if snapshot.has_conflicts() || snapshot.is_dirty() {
            return None;
        }
        let view = workspace.project_workspace_view(&project);
        let selection = view
            .and_then(|view| view.selected_file.as_ref())
            .filter(|(repository, path)| {
                snapshot
                    .combined_files
                    .iter()
                    .any(|file| file.repo == *repository && file.path == *path)
            });
        let (selection, content) = if let Some((repository, path)) = selection {
            let revisions = snapshot.diff_key_for(repository);
            let content = view
                .and_then(|view| {
                    view.loaded_combined_diffs
                        .get(&(repository.clone(), path.clone()))
                })
                .filter(|cached| {
                    cached.diff_key == revisions && cached.diff.path == *path
                })
                .map_or(Content::Unavailable, |cached| {
                    if file_diff_bounded(&cached.diff) {
                        Content::Diff(cached.diff.clone())
                    } else {
                        Content::TooLarge
                    }
                });
            (
                Some(Selection {
                    repository: repository.clone(),
                    path: path.clone(),
                    revisions,
                }),
                content,
            )
        } else {
            (None, Content::SelectFile)
        };
        Some(Self {
            scope: Scope {
                peer: state.client_scope.clone(),
                project: project.0,
                selection,
            },
            content,
        })
    }
}

pub(super) fn file_diff_bounded(diff: &FileDiff) -> bool {
    if diff.truncated {
        return false;
    }
    let mut lines = 0;
    let mut bytes = 0_usize;
    for hunk in &diff.hunks {
        lines += 1;
        bytes = bytes.saturating_add(hunk.header.len().saturating_add(1));
        for line in &hunk.lines {
            lines += 1;
            bytes = bytes.saturating_add(line.text.len().saturating_add(2));
            if lines > MAX_LINES || bytes > MAX_BYTES {
                return false;
            }
        }
        if lines > MAX_LINES || bytes > MAX_BYTES {
            return false;
        }
    }
    true
}

#[derive(Clone)]
pub(super) struct Mounted {
    scope: Scope,
    pub id: MountId,
    position: Arc<Mutex<Position>>,
}

#[derive(Clone, Copy, Default)]
struct Position {
    offset: [f32; 2],
    focused: bool,
    pending: Option<([f32; 2], bool)>,
}

pub(super) fn placement(frame: &Frame, id: MountId) -> Option<Vec<usize>> {
    fn find(node: &Node, token: MountToken, indexes: &mut Vec<usize>) -> bool {
        match node {
            Node::Mount { token: mounted, .. } => *mounted == token,
            Node::Styled { content, .. } => find(content, token, indexes),
            Node::Split { rail, content, .. }
            | Node::Header {
                header: rail,
                content,
            }
            | Node::Footer {
                footer: rail,
                content,
            } => {
                indexes.push(0);
                if find(rail, token, indexes) {
                    return true;
                }
                indexes.pop();
                indexes.push(1);
                if find(content, token, indexes) {
                    return true;
                }
                indexes.pop();
                false
            }
            Node::Row { children, .. } | Node::Stack { children, .. } => {
                for (index, child) in children.iter().enumerate() {
                    indexes.push(index);
                    if find(child, token, indexes) {
                        return true;
                    }
                    indexes.pop();
                }
                false
            }
            _ => false,
        }
    }
    let token = frame
        .children
        .iter()
        .find_map(|(token, mounted)| (*mounted == id).then_some(*token))?;
    let mut indexes = Vec::new();
    find(frame.plan.root(), token, &mut indexes).then_some(indexes)
}

impl Mounted {
    pub fn select(
        projection: &Projection,
        current: Option<&Self>,
    ) -> Option<Self> {
        if let Some(mounted) =
            current.filter(|current| current.scope == projection.scope)
        {
            return Some(mounted.clone());
        }
        Some(Self {
            scope: projection.scope.clone(),
            id: MountId::allocate().ok()?,
            position: Arc::default(),
        })
    }

    /// Capture focus and scroll before Rune detaches the previous placement.
    pub fn remember_placement(&self) {
        let mut state = self.position.lock().expect("native diff position");
        state.pending = Some((state.offset, state.focused));
    }

    pub fn render(&self, projection: &Projection, theme: &Theme) -> El {
        if projection.scope != self.scope {
            return text("The selected diff is unavailable.")
                .key("native-workspace-diff-status")
                .wrap_anywhere();
        }
        let message = match &projection.content {
            Content::SelectFile => "Select a file to view its diff.",
            Content::Unavailable => "The selected diff is unavailable.",
            Content::TooLarge => "The selected diff is too large to show here.",
            Content::Diff(diff) => return self.diff(diff, theme),
        };
        text(message)
            .key("native-workspace-diff-status")
            .wrap_anywhere()
    }

    fn diff(&self, diff: &FileDiff, theme: &Theme) -> El {
        let key = format!("native-workspace-diff-{:?}", self.id);
        let scroll = Arc::clone(&self.position);
        let focus = Arc::clone(&self.position);
        let placement = Arc::clone(&self.position);
        let restored = key.clone();
        col()
            .key(key)
            .role("region")
            .label(format!("Diff for {}", diff.path))
            .focusable(true)
            .selection_group(true)
            .w_full()
            .min_w(0.0)
            .max_h(sp(128.0))
            .scroll(Default::default())
            .scroll_anchor()
            .on_scroll_offset(move |at| {
                scroll.lock().expect("native diff position").offset = at.offset;
            })
            .on_focus_change(move |_: &mut RuneShellState, focused, _| {
                focus.lock().expect("native diff position").focused = focused;
            })
            .on_layout_tx(move |_: &mut RuneShellState, _, tx| {
                tx.live_only();
                let pending = placement
                    .lock()
                    .expect("native diff position")
                    .pending
                    .take();
                if let Some(([x, y], focused)) = pending {
                    if x > 0.0 || y > 0.0 {
                        tx.scroll_to_instant(restored.clone(), x, y);
                    }
                    if focused {
                        tx.focus_when_shown(restored.clone(), true);
                    }
                }
            })
            .child(unified_diff(&diff.unified(), Some(&diff.path), theme))
    }
}
