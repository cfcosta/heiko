//! Binds the issue editor layout to a scoped read and a collaborative draft.

use std::{collections::BTreeMap, num::NonZeroU64};

use heiko_ui_client::{
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    activation::Proposal,
    binding::{MountId, Owner},
    issue_form::{Action, Binding, Draft, Phase, View},
    operation::{Frozen, OperationId, Outcome},
    read::{FieldValue, QueryKey, QueryScope, ReadState, Record},
    resolve::PublicPin,
};
use heiko_ui_plugin::client_services::{Origin, Read};
use heiko_ui_state::{
    class_a::{ClassAState, now_nanos},
    client_edit_sessions::{Open, Session},
    client_fields::{Grant, Placement, Scope},
    client_operations::{Observation, Operations, State, Target},
    client_saved_frontier::FormVersion,
    route::Route,
};
use serde_json::Value;

use crate::RuneShellState;

pub type InstalledRead = (MountId, Origin, Read);
pub type DesktopRead = (CommandAuthority, InstalledRead);
pub type InstalledReadReply = (u64, MountId, ReadState);

#[derive(Clone)]
pub struct Submission {
    pub origin: Origin,
    pub operation: Frozen,
    pub initiator: MountId,
    pub authority: CommandAuthority,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandAuthority {
    HostPolicy,
    Installed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandKey {
    pub initiator: MountId,
    pub origin: Origin,
    pub project: String,
    pub operation: OperationId,
}

impl Submission {
    pub fn key(&self) -> CommandKey {
        CommandKey {
            initiator: self.initiator,
            origin: self.origin.clone(),
            project: self.operation.request().project.clone(),
            operation: self.operation.request().id,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandReport {
    Queued,
    Admitted,
    Refused,
    Outcome(Outcome),
    Unknown,
}

impl RuneShellState {
    pub fn active_desktop_client_read(&self) -> Option<DesktopRead> {
        self.issue_form_read()
    }

    pub fn take_client_submissions(&mut self) -> Vec<Submission> {
        std::mem::take(&mut self.client_submissions)
    }

    pub fn pending_client_submissions(&self) -> &[Submission] {
        &self.client_submissions
    }
}

const FIELDS: [&str; 2] = ["title", "description"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Connection {
    pub origin: Origin,
    pub pin: PublicPin,
}

#[derive(Clone, Default)]
pub(crate) struct Form {
    connection: Option<Connection>,
    editor: Option<Editor>,
    operations: Operations,
    initiatives: BTreeMap<OperationId, MountId>,
}

#[derive(Clone)]
struct Editor {
    mount: MountId,
    instance: String,
    owner: Owner,
    scope: Scope,
    query: QueryKey,
    latest: Option<Record>,
    base: Option<Revision>,
    phase: Phase,
    session: Option<Session>,
    choices: Vec<Session>,
    pending: Option<OperationId>,
}

impl Editor {
    fn target(&self) -> Target {
        Target {
            provider: self.query.scope.provider.clone(),
            service: self.query.scope.service.clone(),
            project: self.scope.project.clone(),
            record: self.scope.entity.clone(),
        }
    }

    fn phase_for_save(&self) -> bool {
        matches!(
            self.phase,
            Phase::Editing | Phase::Rejected | Phase::Conflict
        )
    }

    fn snapshot(
        &self,
        shared: &ClassAState,
    ) -> Option<(FormVersion, BTreeMap<String, String>)> {
        let session = self.session.as_ref()?;
        let version = FormVersion::capture(shared, session)?;
        let text = FIELDS
            .into_iter()
            .map(|name| {
                Some((
                    name.to_owned(),
                    shared.shared_edit_text(session, name)?.to_owned(),
                ))
            })
            .collect::<Option<_>>()?;
        Some((version, text))
    }

    fn save_base(&self) -> Option<&Revision> {
        if self.phase == Phase::Conflict {
            return Some(&self.latest.as_ref()?.reference.revision);
        }
        self.base.as_ref()
    }

    fn view(&self, shared: &ClassAState) -> View {
        let snapshot = self.snapshot(shared);
        let mut revision = format!("{:?}:{:?}", self.phase, self.save_base());
        if let Some((version, _)) = &snapshot {
            for value in version.submitted().values() {
                revision.push_str(value.as_str());
            }
        }
        let latest = (self.phase == Phase::Conflict)
            .then_some(self.latest.as_ref())
            .flatten();
        View {
            instance: self.instance.clone(),
            revision,
            issue: self.scope.entity.as_str().to_owned(),
            phase: self.phase,
            drafts: self
                .choices
                .iter()
                .map(|session| Draft {
                    session: session.id().to_string(),
                    title: shared
                        .shared_edit_text(session, "title")
                        .unwrap_or_default()
                        .to_owned(),
                })
                .collect(),
            can_save: self.phase_for_save()
                && self.save_base().is_some()
                && snapshot.is_some_and(|(_, fields)| {
                    !fields["title"].trim().is_empty()
                }),
            latest_title: latest
                .and_then(|row| field(row, "title"))
                .map(str::to_owned),
            latest_description: latest
                .and_then(|row| field(row, "description"))
                .map(str::to_owned),
        }
    }
}

fn field<'a>(row: &'a Record, name: &str) -> Option<&'a str> {
    let FieldValue::String(value) = row.fields.get(name)? else {
        return None;
    };
    Some(value)
}

impl RuneShellState {
    pub fn uses_bundled_issue_form(&self) -> bool {
        self.remote_connection().is_none()
            && matches!(
                &self.window_root,
                super::root::ActiveRoot::Installed { id, .. }
                    if id.package.as_str() == heiko_ui_client::agent_form::BUNDLED_PACKAGE
            )
    }

    pub fn connect_issue_form(
        &mut self,
        connection: Option<Connection>,
    ) -> bool {
        let owner = self.client_text_field_owner();
        let connection = connection.filter(|candidate| {
            self.remote_connection().is_none()
                && owner.as_ref().is_some_and(|owner| {
                    owner.package == candidate.origin.package
                })
        });
        if self.issue_form.connection == connection
            && self
                .issue_form
                .editor
                .as_ref()
                .is_none_or(|editor| Some(&editor.owner) == owner.as_ref())
        {
            return false;
        }
        let compatible = self
            .issue_form
            .connection
            .as_ref()
            .zip(connection.as_ref())
            .is_some_and(|(previous, next)| {
                previous.origin.host == next.origin.host
                    && previous.origin.principal == next.origin.principal
                    && previous.pin == next.pin
            });
        self.issue_form.connection = connection;
        if compatible
            && let Some(owner) = owner
            && let Some(previous) = self.issue_form.editor.as_ref()
            && self.issue_form_on_route(previous)
            && let Ok(mount) = MountId::allocate()
        {
            let mut editor = previous.clone();
            let session = (editor.phase != Phase::Denied)
                .then(|| editor.session.clone())
                .flatten();
            let saved_focus = session.as_ref().and_then(|session| {
                self.client_editors.capture_shared_focus(session)
            });
            self.detach_issue_form();
            editor.owner = owner;
            editor.mount = mount;
            editor.instance = OperationId::new().to_string();
            if editor.pending.take().is_some() {
                editor.phase = Phase::Editing;
            }
            self.issue_form.editor = Some(editor);
            if let Some(session) = session {
                self.bind_issue_draft_fields(session, saved_focus);
            }
        } else {
            self.detach_issue_form();
        }
        true
    }

    pub(crate) fn open_client_issue_form(
        &mut self,
        project: &str,
        id: &str,
    ) -> bool {
        let supported = self.issue_form.connection.is_some()
            || self.uses_bundled_issue_form();
        if let (Some(connection), Some(owner), Ok(mount)) = (
            self.issue_form.connection.clone(),
            self.client_text_field_owner(),
            MountId::allocate(),
        ) && owner.package == connection.origin.package
            && owner.project.as_deref() == Some(project)
            && self.with_workspace(|workspace| {
                matches!(workspace.route(), Route::Issue { issue } if issue == id)
            })
        {
            self.detach_issue_form();
            let entity = RecordId::new(id);
            self.issue_form.editor = Some(Editor {
                mount,
                instance: OperationId::new().to_string(),
                owner,
                scope: Scope {
                    host: connection.origin.host.clone(),
                    workflow: "heiko-issues.issue_edit/edit".into(),
                    schema: connection.pin.fingerprint.clone(),
                    project: project.to_owned(),
                    entity,
                    edit_session: None,
                },
                query: QueryKey {
                    scope: QueryScope {
                        host: connection.origin.host,
                        principal: connection.origin.principal,
                        provider: connection.pin.provider,
                        service: connection.pin.name,
                        project: project.to_owned(),
                        version: connection.pin.version,
                        query: "read".into(),
                        arguments: [("id".into(), FieldValue::String(id.to_owned()))].into(),
                    },
                    cursor: None,
                },
                latest: None,
                base: None,
                phase: Phase::Loading,
                session: None,
                choices: Vec::new(),
                pending: None,
            });
        }
        supported
    }

    fn issue_form_on_route(&self, editor: &Editor) -> bool {
        self.with_workspace(|workspace| {
            workspace.active_project_id().as_ref().map(|id| id.as_str())
                == Some(editor.scope.project.as_str())
                && matches!(workspace.route(), Route::Issue { issue } if issue == editor.scope.entity.as_str())
        })
    }

    fn active_issue_form(&self) -> Option<&Editor> {
        let editor = self.issue_form.editor.as_ref()?;
        (self.remote_connection().is_none()
            && self
                .issue_form
                .connection
                .as_ref()
                .is_some_and(|connection| {
                    connection.origin.package == editor.owner.package
                })
            && self.client_text_field_owner().as_ref() == Some(&editor.owner)
            && self.issue_form_on_route(editor))
        .then_some(editor)
    }

    pub(crate) fn sync_issue_form(&mut self) {
        if self
            .issue_form
            .editor
            .as_ref()
            .is_some_and(|editor| !self.issue_form_on_route(editor))
        {
            self.detach_issue_form();
        }
    }

    fn detach_issue_form(&mut self) {
        if let Some(editor) = self.issue_form.editor.take() {
            self.issue_form.operations.unmount(editor.mount);
            self.clear_client_text_fields();
            if let Some(id) = editor.pending
                && self.issue_form.operations.get(id).is_some_and(|operation| {
                    matches!(
                        operation.state(),
                        State::AppliedAwaitingRefresh(_)
                    )
                })
            {
                self.discard_issue_operation(id);
            }
        }
    }

    pub(super) fn issue_form_view(&self, package: &PackageId) -> Option<View> {
        let editor = self.active_issue_form()?;
        if &editor.owner.package != package {
            return None;
        }
        Some(
            self.with_workspace(|workspace| {
                editor.view(&workspace.synced.crdt)
            }),
        )
    }

    pub(super) fn issue_form_read(&self) -> Option<DesktopRead> {
        let editor = self.active_issue_form()?;
        let connection = self.issue_form.connection.as_ref()?;
        let scope = &editor.query.scope;
        Some((
            CommandAuthority::Installed,
            (
                editor.mount,
                connection.origin.clone(),
                Read {
                    pin: connection.pin.clone(),
                    project: scope.project.clone(),
                    method: scope.query.clone(),
                    arguments: scope.arguments.clone(),
                    cursor: None,
                },
            ),
        ))
    }

    pub fn apply_issue_form_read(
        &mut self,
        mount: MountId,
        read: &ReadState,
    ) -> bool {
        let Some(editor) = self
            .active_issue_form()
            .filter(|editor| editor.mount == mount)
        else {
            return false;
        };
        let ReadState::Ready(page) = read else {
            if matches!(
                read,
                ReadState::Denied
                    | ReadState::Unavailable
                    | ReadState::Error(_)
            ) {
                self.clear_client_text_fields();
                if let Some(editor) = self.issue_form.editor.as_mut() {
                    editor.phase = Phase::Denied;
                }
                return true;
            }
            return false;
        };
        if page.key() != &editor.query || page.next().is_some() {
            return false;
        }
        let [row] = page.rows() else {
            if page.rows().is_empty() {
                self.clear_client_text_fields();
                if let Some(editor) = self.issue_form.editor.as_mut() {
                    editor.phase = Phase::Denied;
                }
                return true;
            }
            return false;
        };
        if row.reference.id != editor.scope.entity {
            return false;
        }

        let restore = (editor.phase == Phase::Denied)
            .then(|| editor.session.clone())
            .flatten();
        let open = editor.session.is_none() && editor.choices.is_empty();
        let mut observed = Vec::new();
        if let Some(connection) = &self.issue_form.connection {
            let observation = Observation {
                origin: connection.origin.clone(),
                target: editor.target(),
                revision: Some(row.reference.revision.clone()),
                verified_after: None,
            };
            observed = self.issue_form.operations.observe(&observation);
        }
        if let Some(editor) = self.issue_form.editor.as_mut() {
            editor.latest = Some(row.clone());
        }
        if let Some(session) = restore {
            self.join_issue_draft(session);
        } else if open {
            let mut initial = BTreeMap::new();
            for name in FIELDS {
                let Some(value) = field(row, name) else {
                    return false;
                };
                initial.insert(name.to_owned(), value.to_owned());
            }
            let scope = self
                .issue_form
                .editor
                .as_ref()
                .expect("active issue editor")
                .scope
                .clone();
            let opened = self.update_workspace(|workspace| {
                match workspace.open_client_edit_session(
                    scope,
                    row.reference.revision.clone(),
                    &initial,
                    now_nanos(),
                ) {
                    Ok((open, event)) => {
                        (Some(open), event.into_iter().collect())
                    }
                    Err(_) => (None, Vec::new()),
                }
            });
            match opened {
                Some(Open::Joined(session) | Open::Created { session, .. }) => {
                    self.join_issue_draft(session)
                }
                Some(Open::Choose(choices)) => {
                    if let Some(editor) = self.issue_form.editor.as_mut() {
                        editor.choices = choices;
                        editor.phase = Phase::ChooseDraft;
                    }
                }
                None => {
                    if let Some(editor) = self.issue_form.editor.as_mut() {
                        editor.phase = Phase::Denied;
                    }
                }
            }
        }
        for notification in observed {
            self.finish_issue_form_operation(
                notification.id,
                notification.initiator,
                &notification.state,
            );
        }
        true
    }

    fn join_issue_draft(&mut self, session: Session) {
        let base = session.base().clone();
        if self.bind_issue_draft_fields(session, None)
            && let Some(editor) = self.issue_form.editor.as_mut()
        {
            editor.base = Some(base);
            editor.phase = Phase::Editing;
        }
    }

    fn bind_issue_draft_fields(
        &mut self,
        session: Session,
        focus: Option<super::client_fields::SharedFocus>,
    ) -> bool {
        let Some(editor) = self.active_issue_form() else {
            return false;
        };
        let grant = Grant::new(
            editor.owner.clone(),
            session.field_scope(),
            NonZeroU64::MIN,
            FIELDS
                .into_iter()
                .map(|field| (field.to_owned(), Placement::Shared))
                .collect(),
        );
        let bound = grant
            .and_then(|grant| {
                self.bind_shared_client_text_fields_with_multiline(
                    grant,
                    session.clone(),
                    Some("description".into()),
                )
            })
            .is_ok();
        let Some(editor) = self.issue_form.editor.as_mut() else {
            return false;
        };
        editor.choices.clear();
        if bound {
            editor.session = Some(session);
            self.client_editors.request_shared_focus(focus);
        } else {
            editor.phase = Phase::Denied;
        }
        bound
    }

    pub(super) fn apply_issue_form(&mut self, binding: Binding) {
        let Some(editor) = self.active_issue_form() else {
            return;
        };
        if !self
            .with_workspace(|workspace| editor.view(&workspace.synced.crdt))
            .admits(&binding)
        {
            return;
        }
        match binding.action {
            Action::Cancel {} => {
                if editor.session.is_some() {
                    self.cancel_shared_client_text_fields();
                }
                self.detach_issue_form();
            }
            Action::ChooseDraft { session } => {
                if let Some(session) = editor
                    .choices
                    .iter()
                    .find(|choice| choice.id().to_string() == session)
                    .cloned()
                {
                    self.join_issue_draft(session);
                }
            }
            Action::Save {} => self.submit_issue_draft(),
        }
    }

    fn submit_issue_draft(&mut self) {
        let (Some(editor), Some(connection)) = (
            self.active_issue_form(),
            self.issue_form.connection.as_ref(),
        ) else {
            return;
        };
        let Some(base) = editor.save_base() else {
            return;
        };
        let Some((version, text)) = self.with_workspace(|workspace| {
            editor.snapshot(&workspace.synced.crdt)
        }) else {
            return;
        };
        let proposal = Proposal {
            scope: editor.query.scope.clone(),
            pin: connection.pin.clone(),
            command: "edit".into(),
            record: RecordRef {
                id: editor.scope.entity.clone(),
                revision: base.clone(),
            },
            arguments: text
                .into_iter()
                .map(|(name, value)| {
                    (name, Value::String(value.trim().to_owned()))
                })
                .collect(),
        };
        if proposal.arguments["title"].as_str() == Some("") {
            return;
        }
        let id = OperationId::new();
        let Ok(operation) = Frozen::submit(id, &proposal, version.submitted())
        else {
            return;
        };
        let mount = editor.mount;
        let origin = connection.origin.clone();
        if self.issue_form.operations.submit(
            origin.clone(),
            &operation,
            Some(mount),
        ) {
            self.issue_form.initiatives.insert(id, mount);
            self.client_submissions.push(Submission {
                origin,
                operation,
                initiator: mount,
                authority: CommandAuthority::Installed,
            });
            let editor = self
                .issue_form
                .editor
                .as_mut()
                .expect("active issue editor");
            editor.phase = Phase::Saving;
            editor.pending = Some(id);
        }
    }

    pub fn report_issue_form_command(
        &mut self,
        key: &CommandKey,
        report: &CommandReport,
    ) -> bool {
        let Some(operation) = self.issue_form.operations.get(key.operation)
        else {
            return false;
        };
        if operation.submission.origin != key.origin
            || operation.submission.target.project != key.project
            || self.issue_form.initiatives.get(&key.operation)
                != Some(&key.initiator)
        {
            return false;
        }
        let outcome = match report {
            CommandReport::Queued | CommandReport::Refused => return true,
            CommandReport::Admitted => {
                self.issue_form
                    .operations
                    .acknowledge(&key.origin, key.operation);
                return true;
            }
            CommandReport::Unknown
            | CommandReport::Outcome(Outcome::NeedsReview) => {
                if let Some(editor) = self.issue_form.editor.as_mut()
                    && editor.pending == Some(key.operation)
                {
                    editor.phase = Phase::NeedsReview;
                }
                return true;
            }
            CommandReport::Outcome(outcome) => outcome.clone(),
        };
        let notification = self.issue_form.operations.answer(
            &key.origin,
            key.operation,
            outcome,
        );
        if let Some(saved) = self
            .issue_form
            .operations
            .confirmed_form_save(&key.origin, key.operation)
        {
            self.update_workspace(|workspace| {
                let event =
                    workspace.mark_client_form_saved(&saved, now_nanos());
                ((), event.into_iter().collect())
            });
        }
        if let Some(notification) = notification {
            self.finish_issue_form_operation(
                notification.id,
                notification.initiator,
                &notification.state,
            );
        } else if !self
            .active_issue_form()
            .is_some_and(|editor| editor.pending == Some(key.operation))
            && self.issue_form.operations.get(key.operation).is_some_and(
                |operation| {
                    !matches!(operation.state(), State::Queued | State::Waiting)
                },
            )
        {
            self.discard_issue_operation(key.operation);
        }
        true
    }

    fn finish_issue_form_operation(
        &mut self,
        id: OperationId,
        mount: MountId,
        state: &State,
    ) {
        use heiko_ui_state::client_operations::Rejection;
        let Some(editor) = self.active_issue_form().filter(|editor| {
            editor.mount == mount && editor.pending == Some(id)
        }) else {
            self.discard_issue_operation(id);
            return;
        };
        let Some(submission) = self
            .issue_form
            .operations
            .get(id)
            .map(|operation| &operation.submission)
        else {
            return;
        };
        let matches_current = self.with_workspace(|workspace| {
            editor.snapshot(&workspace.synced.crdt).is_some_and(
                |(version, _)| version.submitted() == &submission.submitted,
            )
        });
        let base = submission.base.clone();
        if matches!(state, State::Rejected(Rejection::Denied)) {
            self.clear_client_text_fields();
        }
        let editor = self
            .issue_form
            .editor
            .as_mut()
            .expect("active issue editor");
        editor.pending = None;
        editor.phase = match state {
            State::Complete(resource) => {
                if matches_current {
                    self.detach_issue_form();
                    self.discard_issue_operation(id);
                    return;
                }
                editor.base = Some(resource.record.revision.clone());
                Phase::Editing
            }
            State::Rejected(Rejection::Denied) => Phase::Denied,
            State::Rejected(_) => Phase::Rejected,
            State::Conflict(_) => {
                if editor
                    .latest
                    .as_ref()
                    .is_some_and(|latest| latest.reference.revision == base)
                {
                    editor.latest = None;
                }
                Phase::Conflict
            }
            State::NeedsReview => Phase::NeedsReview,
            _ => return,
        };
        self.discard_issue_operation(id);
    }

    fn discard_issue_operation(&mut self, id: OperationId) {
        self.issue_form.operations.discard(id);
        self.issue_form.initiatives.remove(&id);
    }
}
