//! The create-project draft belongs to this window and root selection.

use heiko_ui_client::bridge::project_picker::{Action, Binding, Phase, View};
pub(super) use heiko_ui_client::bridge::project_picker::{
    NAME_EDITOR_SLOT as SLOT,
    OVERLAY,
};
use heiko_ui_kit_rune::theme::{Theme, Type, radius, size, sp, text_style};
use heiko_ui_plugin::ProjectId;
use heiko_ui_state::{
    pairing::ClientScope,
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::{El, TextEdit, edit_access, text_input};

use super::root::ActiveRoot;
use crate::RuneShellState;
const EDITOR: &str = "client-project-create-name";

#[derive(Clone, PartialEq, Eq)]
struct Scope {
    installation: u64,
    project: Option<ProjectId>,
    route: Route,
    peer: Option<ClientScope>,
}

#[derive(Clone)]
pub(crate) struct Picker {
    name: TextEdit,
    scope: Option<Scope>,
    open: bool,
    rejected: bool,
    revision: u64,
    request: Option<String>,
}

impl Default for Picker {
    fn default() -> Self {
        Self {
            name: TextEdit::new(""),
            scope: None,
            open: false,
            rejected: false,
            revision: 0,
            request: None,
        }
    }
}

impl Picker {
    fn change(&mut self) {
        self.revision += 1;
    }
}

impl RuneShellState {
    fn project_picker_scope(&self, installation: u64) -> Scope {
        let (project, route) = self
            .with_workspace(|ws| (ws.active_project_id(), ws.route().clone()));
        Scope {
            installation,
            project,
            route,
            peer: self.client_scope.clone(),
        }
    }

    pub(super) fn project_picker_view(&self, installation: u64) -> View {
        let picker = &self.project_picker;
        let same = matches!(&self.window_root, ActiveRoot::Installed { installation: current, .. } if *current == installation)
            && picker.scope.as_ref()
                == Some(&self.project_picker_scope(installation));
        let phase = if same && picker.request.is_some() {
            Phase::Saving
        } else if self.remote_connection() == Some(false) {
            Phase::Offline
        } else if same && picker.rejected {
            Phase::Rejected
        } else {
            Phase::Editing
        };
        View {
            revision: picker.revision.to_string(),
            open: same && picker.open,
            phase,
            valid_name: same && !picker.name.text.trim().is_empty(),
        }
    }

    pub(super) fn begin_project_picker(&mut self, installation: u64) {
        let scope = self.project_picker_scope(installation);
        self.project_picker.open = true;
        if self.project_picker.scope.as_ref() != Some(&scope) {
            self.project_picker.scope = Some(scope);
            self.project_picker.name = TextEdit::new("");
            self.project_picker.request = None;
            self.project_picker.rejected = false;
        }
        self.project_picker.change();
    }

    pub(super) fn close_project_picker(&mut self) {
        self.project_picker.open = false;
        self.project_picker.change();
    }

    pub(super) fn apply_project_picker(
        &mut self,
        installation: u64,
        binding: &Binding,
    ) {
        if !self.project_picker_view(installation).admits(binding) {
            return;
        }
        match binding.action {
            Action::Cancel => self.close_project_picker(),
            Action::Submit => {
                let name = self.project_picker.name.text.trim().to_owned();
                let request = uuid::Uuid::new_v4().to_string();
                self.project_picker.request = Some(request.clone());
                self.project_picker.rejected = false;
                self.project_picker.change();
                self.update_workspace(|_| {
                    (
                        (),
                        vec![WorkspaceEvent::CreateProject {
                            name,
                            request: Some(request),
                        }],
                    )
                });
            }
        }
    }

    pub(crate) fn finish_project_picker(
        &mut self,
        request: &str,
        project: Option<&ProjectId>,
    ) {
        let Some(scope) = self.project_picker.scope.as_ref() else {
            return;
        };
        if !matches!(&self.window_root, ActiveRoot::Installed { installation, .. } if *installation == scope.installation)
            || self.project_picker.request.as_deref() != Some(request)
            || self.project_picker_scope(scope.installation) != *scope
        {
            return;
        }
        self.project_picker.request = None;
        self.project_picker.rejected = project.is_none();
        if project.is_some() {
            self.project_picker.name = TextEdit::new("");
            self.project_picker.open = false;
        }
        self.project_picker.change();
    }

    pub(super) fn draw_project_picker_name(
        &self,
        installation: u64,
        theme: &Theme,
    ) -> El {
        let allow_edit = move |state: &RuneShellState| {
            let view = state.project_picker_view(installation);
            view.open && view.phase != Phase::Saving
        };
        text_input(&self.project_picker.name, text_style(Type::BODY))
            .key(EDITOR)
            .label("Project name")
            .color(theme.text)
            .w_full()
            .min_w(0.)
            .min_h(size::BUTTON)
            .px(sp(2.0))
            .radius(radius::CONTROL)
            .border(size::LINE, theme.border)
            .single_line()
            .on_edit(edit_access(move |state: &mut RuneShellState| {
                if allow_edit(state) {
                    &mut state.project_picker.name
                } else {
                    &mut state.ignored_edit
                }
            }))
            .on_input_change(move |state: &mut RuneShellState, _| {
                if allow_edit(state) {
                    state.project_picker.change();
                }
            })
            .on_mount(move |state: &mut RuneShellState, tx| {
                if allow_edit(state) {
                    tx.focus_when_shown(EDITOR, true);
                }
            })
    }
}
