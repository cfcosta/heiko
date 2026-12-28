//! One editor for creating and updating issues. Only the submission
//! is local to this client. Both fields belong to the synced workspace.

use std::collections::HashMap;

use heiko_ui_client::{
    bridge::state::issues::{IssueEditorState, Submit},
    operation::OperationId,
};
use heiko_ui_kit_rune::theme::Theme;
use heiko_ui_plugin::points::IssueBook;
use heiko_ui_state::workspace::issue_form::{Draft, Field, Form, Subject};
use rune::{El, TextEdit, edit_access};
use serde_json::json;

use super::{
    display_capped,
    plugin_helpers::draw_card_text_input,
    tracker::tracker,
};
use crate::{
    RuneShellState,
    plugins::plugin_input_key,
    state::submission::{Save, Status},
};

pub(super) const TITLE: &str = "issue-edit-title";
pub(super) const DESCRIPTION: &str = "issue-edit-description";

#[derive(PartialEq, Eq)]
pub(super) struct Editor {
    form: Form,
    draft: Draft,
    action: String,
}

pub(crate) type Saves = HashMap<Form, Save<Draft>>;

pub(super) fn open(
    state: &mut RuneShellState,
    plugin: &'static str,
    title: String,
    description: String,
) {
    state.update_workspace(|ws| {
        let Some(form) = Form::at(ws, plugin) else {
            return ((), Vec::new());
        };
        ((), form.open(ws, title, description))
    });
}

impl Editor {
    pub(super) fn capture(
        state: &RuneShellState,
        plugin: &'static str,
        book: &IssueBook,
    ) -> Option<Self> {
        state.with_workspace(|ws| {
            let form = Form::at(ws, plugin)?;
            let draft = form.read(ws)?;
            let action = match &form.subject {
                Subject::New(_) => book.save.as_ref(),
                Subject::Edit(target) => {
                    book.issue(&target.id)?;
                    book.edit.as_ref()
                }
            }?
            .clone();
            Some(Self {
                form,
                draft,
                action,
            })
        })
    }

    fn current(state: &RuneShellState, id: OperationId) -> Option<Self> {
        let (plugin, book) = tracker(state, state.active_owner())?;
        let editor = Self::capture(state, plugin, &book)?;
        (editor.draft.id == id && editor.view(state).status != Submit::Saving)
            .then_some(editor)
    }

    pub(super) fn view(&self, state: &RuneShellState) -> IssueEditorState {
        let status = match state.issue_edits.get(&self.form) {
            Some(save) if save.pending() && save.draft.id == self.draft.id => {
                Submit::Saving
            }
            Some(Save {
                draft,
                status: Status::Failed(message),
            }) if draft == &self.draft => Submit::Failed {
                message: display_capped(message, 240),
            },
            _ if self.draft.title.trim().is_empty() => Submit::MissingTitle,
            _ => Submit::Ready,
        };
        let heading = match self.form.subject {
            Subject::New(_) => "New issue",
            Subject::Edit(_) => "Edit issue",
        };
        IssueEditorState {
            id: self.draft.id,
            heading,
            status,
        }
    }

    pub(super) fn draw(
        &self,
        slot: &str,
        state: &RuneShellState,
        theme: &Theme,
    ) -> El {
        let (field, label, text) = if slot == TITLE {
            (Field::Title, "Title", &self.draft.title)
        } else {
            (Field::Description, "Description", &self.draft.description)
        };
        let form = self.form.clone();
        let id = self.draft.id;
        let plugin = form.plugin;
        let key = form.field(field);
        let field_key = plugin_input_key(plugin, &key, false);
        let edit = state
            .plugin_inputs
            .get(&field_key)
            .cloned()
            .unwrap_or_else(|| TextEdit::new(text.clone()));
        let seed = edit.clone();
        let synced = key.clone();
        draw_card_text_input(
            &edit,
            slot.to_owned(),
            label.to_owned(),
            label,
            slot == TITLE,
            theme,
        )
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            if !s.with_workspace(|ws| {
                Form::at(ws, plugin).as_ref() == Some(&form)
                    && form.opened(ws) == Some(id)
            }) {
                return &mut s.ignored_edit;
            }
            s.synced_plugin_inputs
                .entry(field_key.clone())
                .or_insert_with(|| (plugin.to_owned(), synced.clone()));
            s.plugin_inputs
                .entry(field_key.clone())
                .or_insert_with(|| seed.clone())
        }))
        .on_input_change(move |s: &mut RuneShellState, _| {
            s.sync_plugin_input_to_workspace(plugin, &key)
        })
    }
}

pub(super) fn submit(state: &mut RuneShellState, id: OperationId) {
    let Some(Editor {
        form,
        draft,
        action,
    }) = Editor::current(state, id)
    else {
        return;
    };
    if draft.title.trim().is_empty() {
        return;
    }
    let mut args = json!({"title":draft.title,"description":draft.description});
    if let Subject::Edit(target) = &form.subject {
        args["issue"] = json!(target.id);
    }
    let save = Save::send(
        state,
        form.subject.owner(),
        form.plugin,
        &action,
        &args,
        draft,
    );
    state.issue_edits.insert(form, save);
}

fn close(state: &mut RuneShellState, form: &Form, draft: &Draft) {
    let closed = state.update_workspace(|ws| {
        let events = form.close(ws, draft);
        (!events.is_empty(), events)
    });
    if closed {
        for field in [Field::Title, Field::Description] {
            let key = plugin_input_key(form.plugin, &form.field(field), false);
            state.plugin_inputs.remove(&key);
            state.synced_plugin_inputs.remove(&key);
        }
    }
}

pub(super) fn cancel(state: &mut RuneShellState, id: OperationId) {
    if let Some(editor) = Editor::current(state, id) {
        state.issue_edits.remove(&editor.form);
        close(state, &editor.form, &editor.draft);
    }
}

pub(crate) fn finish(
    state: &mut RuneShellState,
    receipt: &heiko_ui_plugin::client_surface::PluginActionFinished,
) {
    if let Some((form, draft)) = Save::finish(&mut state.issue_edits, receipt) {
        close(state, &form, &draft);
    }
}
