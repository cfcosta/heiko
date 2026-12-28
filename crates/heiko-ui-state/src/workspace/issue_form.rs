//! An open issue form has an identity of its own. The marker and the
//! two independently mergeable text fields all belong to the same tracker.

use heiko_ui_client::{bridge::command::IssueTarget, operation::OperationId};
use heiko_ui_plugin::OwnerId;
use serde_json::Value;

use super::{WorkspaceEvent, headless::HeadlessWorkspace};
use crate::{class_a::now_nanos, route::Route};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    New(OwnerId),
    Edit(IssueTarget),
}

impl Subject {
    pub fn owner(&self) -> OwnerId {
        match self {
            Self::New(owner) => *owner,
            Self::Edit(target) => target.owner,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Field {
    Title,
    Description,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Form {
    pub plugin: &'static str,
    pub subject: Subject,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Draft {
    pub id: OperationId,
    pub title: String,
    pub description: String,
}

impl Form {
    pub fn read(&self, ws: &HeadlessWorkspace) -> Option<Draft> {
        Some(Draft {
            id: self.opened(ws)?,
            title: self.text(ws, Field::Title),
            description: self.text(ws, Field::Description),
        })
    }

    pub fn at(ws: &HeadlessWorkspace, plugin: &'static str) -> Option<Self> {
        let subject = match ws.route() {
            Route::Issues { .. } => Subject::New(ws.project),
            Route::Issue { issue } => Subject::Edit(IssueTarget {
                owner: ws.project,
                id: issue.clone(),
            }),
            _ => return None,
        };
        Some(Self { plugin, subject })
    }

    fn key(&self) -> String {
        match &self.subject {
            Subject::New(owner) => format!("issue.{owner}.new.form"),
            Subject::Edit(target) => {
                format!("issue.{}.edit.{}.form", target.owner, target.id)
            }
        }
    }

    pub fn field(&self, field: Field) -> String {
        let name = match field {
            Field::Title => "title",
            Field::Description => "description",
        };
        format!("{}.{name}.draft", self.key())
    }

    pub fn opened(&self, ws: &HeadlessWorkspace) -> Option<OperationId> {
        ws.synced
            .ui_state
            .get(self.plugin, &self.key())?
            .as_str()?
            .parse()
            .ok()
    }

    fn text(&self, ws: &HeadlessWorkspace, field: Field) -> String {
        ws.synced
            .ui_state
            .get(self.plugin, &self.field(field))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    pub fn open(
        &self,
        ws: &mut HeadlessWorkspace,
        title: String,
        description: String,
    ) -> Vec<WorkspaceEvent> {
        if self.opened(ws).is_some() {
            return Vec::new();
        }
        self.write(ws, Some(OperationId::new()), title, description)
    }

    pub fn close(
        &self,
        ws: &mut HeadlessWorkspace,
        submitted: &Draft,
    ) -> Vec<WorkspaceEvent> {
        if self.read(ws).as_ref() != Some(submitted) {
            return Vec::new();
        }
        self.write(ws, None, String::new(), String::new())
    }

    fn write(
        &self,
        ws: &mut HeadlessWorkspace,
        id: Option<OperationId>,
        title: String,
        description: String,
    ) -> Vec<WorkspaceEvent> {
        let now = now_nanos();
        let mut events = Vec::new();
        for (field, value) in
            [(Field::Title, title), (Field::Description, description)]
        {
            events.extend(ws.set_plugin_draft(
                self.plugin,
                self.field(field),
                value,
                now,
            ));
        }
        events.push(ws.set_plugin_ui(
            self.plugin,
            self.key(),
            id.map(|id| Value::String(id.to_string())),
            now,
        ));
        events
    }
}
