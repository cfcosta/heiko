//! Rune editors backed by the current window's native field grant.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use heiko_ui_client::{
    binding::{LocalControl, Owner},
    plan::{Node, NodeKey},
};
use heiko_ui_state::{
    class_a::ClassAState,
    client_edit_sessions::Session,
    client_fields::{Bindings, FieldHandle, FieldId, Grant, Mount},
    route::Route,
};
use rune::TextEdit;

use super::{root::ActiveRoot, uses_native_route};
use crate::RuneShellState;

#[derive(Clone)]
pub(super) struct Context(Arc<ContextData>);

struct ContextData {
    route: Route,
    grant: Grant,
    initial: BTreeMap<String, String>,
    multiline: Option<String>,
    target: Target,
}

enum Target {
    Local(Arc<dyn Fn(Change) + Send + Sync>),
    Shared(Session),
}

impl PartialEq for Context {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Context {
    pub(super) fn applicable(&self, route: &Route, owner: &Owner) -> bool {
        &self.0.route == route && self.0.grant.owner() == owner
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.0.initial.keys().map(String::as_str)
    }

    pub(super) fn accepts_peer(&self, state: &RuneShellState) -> bool {
        match &self.0.target {
            Target::Local(_) => true,
            Target::Shared(session) => peer_matches(state, session),
        }
    }

    pub(super) fn publish(
        &self,
        state: &mut RuneShellState,
        field: &Control,
        change: Change,
    ) {
        match &self.0.target {
            Target::Local(changed) => changed(change),
            Target::Shared(session) => {
                state.update_workspace(|workspace| {
                    let event = workspace.change_client_edit_text(
                        session,
                        &field.name,
                        change.text,
                        heiko_ui_state::class_a::now_nanos(),
                    );
                    ((), event.into_iter().collect())
                });
            }
        }
    }
}

/// Only committed plain text is delivered to the native workflow.
pub struct Change {
    pub field: FieldId,
    pub text: String,
}

impl RuneShellState {
    /// The exact selected root's identity for a native workflow's field grant.
    pub(super) fn client_text_field_owner(&self) -> Option<Owner> {
        let ActiveRoot::Installed {
            id, installation, ..
        } = &self.window_root
        else {
            return None;
        };
        if uses_native_route(self) || self.client_consent.offer.is_some() {
            return None;
        }
        let project =
            self.with_workspace(|workspace| workspace.active_project_id())?;
        Some(owner(id, *installation, Some(project.0)))
    }

    /// Opens a route-local editor with values supplied by the native owner.
    /// A new grant starts fresh editor state. Layout changes leave it intact.
    pub fn bind_client_text_fields(
        &mut self,
        grant: Grant,
        initial: BTreeMap<String, String>,
        changed: impl Fn(Change) + Send + Sync + 'static,
    ) -> Result<(), heiko_ui_state::client_fields::Error> {
        self.bind_client_text_fields_with_multiline(
            grant, initial, None, changed,
        )
    }

    pub(super) fn bind_client_text_fields_with_multiline(
        &mut self,
        grant: Grant,
        initial: BTreeMap<String, String>,
        multiline: Option<String>,
        changed: impl Fn(Change) + Send + Sync + 'static,
    ) -> Result<(), heiko_ui_state::client_fields::Error> {
        use heiko_ui_state::client_fields::Error;

        if self.client_text_field_owner().as_ref() != Some(grant.owner())
            || initial.keys().any(|name| !grant.permits(name))
            || multiline
                .as_ref()
                .is_some_and(|name| !initial.contains_key(name))
        {
            return Err(Error::Denied);
        }
        let route = self.with_workspace(|workspace| workspace.route().clone());
        self.client_editors.configure(
            route,
            grant,
            initial,
            multiline,
            Target::Local(Arc::new(changed)),
        );
        Ok(())
    }

    /// Mounts existing Class A text with a grant for this exact session.
    pub fn bind_shared_client_text_fields(
        &mut self,
        grant: Grant,
        session: Session,
    ) -> Result<(), heiko_ui_state::client_fields::Error> {
        self.bind_shared_client_text_fields_with_multiline(grant, session, None)
    }

    pub(super) fn bind_shared_client_text_fields_with_multiline(
        &mut self,
        grant: Grant,
        session: Session,
        multiline: Option<String>,
    ) -> Result<(), heiko_ui_state::client_fields::Error> {
        use heiko_ui_state::client_fields::Error;

        let scope = session.field_scope();
        if self.client_text_field_owner().as_ref() != Some(grant.owner())
            || !peer_matches(self, &session)
            || session
                .fields()
                .any(|name| !grant.permits_shared(&scope, name))
        {
            return Err(Error::Denied);
        }
        let (route, values) = self.with_workspace(|workspace| {
            let draft = &workspace.synced.crdt;
            let values = session
                .fields()
                .map(|name| {
                    draft
                        .shared_edit_text(&session, name)
                        .map(|value| (name.to_owned(), value.to_owned()))
                })
                .collect::<Option<BTreeMap<_, _>>>();
            (workspace.route().clone(), values)
        });
        let values = values.ok_or(Error::Denied)?;
        if multiline
            .as_ref()
            .is_some_and(|name| !values.contains_key(name))
        {
            return Err(Error::Denied);
        }
        self.client_editors.configure(
            route,
            grant,
            values,
            multiline,
            Target::Shared(session),
        );
        Ok(())
    }

    /// Explicit user cancellation is different from closing or replacing the view.
    pub fn cancel_shared_client_text_fields(&mut self) -> bool {
        let Some(context) = self.active_client_text_fields().cloned() else {
            return false;
        };
        let Target::Shared(session) = &context.0.target else {
            return false;
        };
        let cancelled = self.update_workspace(|workspace| {
            let event = workspace.cancel_client_edit_session(
                session,
                heiko_ui_state::class_a::now_nanos(),
            );
            (event.is_some(), event.into_iter().collect())
        });
        if cancelled {
            self.client_editors.clear();
        }
        cancelled
    }

    pub fn clear_client_text_fields(&mut self) {
        self.client_editors.clear();
    }

    pub(super) fn active_client_text_fields(&self) -> Option<&Context> {
        let context = self.client_editors.context.as_ref()?;
        let owner = self.client_text_field_owner()?;
        self.with_workspace(|workspace| {
            context.applicable(workspace.route(), &owner)
                && context.accepts_peer(self)
        })
        .then_some(context)
    }
}

fn peer_matches(state: &RuneShellState, session: &Session) -> bool {
    state.remote_page_connection().is_none()
        || state
            .client_scope
            .as_ref()
            .is_some_and(|scope| scope.host.to_string() == session.scope().host)
}

pub(super) fn owner(
    id: &heiko_ui_client::ClientContribution,
    window: u64,
    project: Option<String>,
) -> Owner {
    Owner {
        window,
        surface: "window-root".to_owned(),
        package: id.package.clone(),
        contribution: id.contribution.clone(),
        project,
    }
}

#[derive(Clone)]
struct Editor {
    handle: FieldHandle,
    native: TextEdit,
    committed: String,
    suspended_preedit: Option<rune::Ime>,
}

#[derive(Clone, Default)]
pub(crate) struct LocalEditors {
    pub(super) context: Option<Context>,
    editors: BTreeMap<FieldId, Editor>,
    replicated: BTreeMap<String, String>,
    ignored: TextEdit,
    shared_focus: Option<SharedFocus>,
}

#[derive(Clone)]
pub(super) struct SharedFocus {
    field: FieldId,
    native: TextEdit,
}

impl LocalEditors {
    fn configure(
        &mut self,
        route: Route,
        grant: Grant,
        initial: BTreeMap<String, String>,
        multiline: Option<String>,
        target: Target,
    ) {
        self.editors.clear();
        self.replicated.clear();
        self.shared_focus = None;
        self.context = Some(Context(Arc::new(ContextData {
            route,
            grant,
            initial,
            multiline,
            target,
        })));
    }

    pub(crate) fn clear(&mut self) {
        self.context = None;
        self.editors.clear();
        self.replicated.clear();
        self.shared_focus = None;
    }

    pub(crate) fn reconcile(&mut self, state: &ClassAState) {
        let Some(context) = &self.context else { return };
        let Target::Shared(session) = &context.0.target else {
            return;
        };
        if state
            .shared_edit_session(session.scope(), session.id())
            .as_ref()
            != Some(session)
        {
            self.clear();
            return;
        }
        for name in session.fields() {
            let Some(value) = state.shared_edit_text(session, name) else {
                continue;
            };
            if self.replicated.get(name).map(String::as_str) == Some(value) {
                continue;
            }
            self.replicated.insert(name.to_owned(), value.to_owned());
            let Some(identity) = context.0.grant.field_identity(name) else {
                continue;
            };
            if let Some(editor) = self.editors.get_mut(&identity) {
                if editor.native.text != value {
                    crate::state::merge_remote_text(
                        &mut editor.native,
                        value.to_owned(),
                    );
                }
                editor.committed = value.to_owned();
            }
        }
    }

    fn current(&self, field: &Control) -> Option<&Editor> {
        self.editors.get(&field.identity)
    }

    pub(super) fn view(&self, field: &Control) -> TextEdit {
        if let Some(current) = self.current(field) {
            if current.handle == field.handle {
                return current.native.clone();
            }
            return TextEdit::new(current.committed.clone());
        }
        TextEdit::new(
            self.replicated
                .get(&field.name)
                .unwrap_or(&field.initial)
                .clone(),
        )
    }

    pub(super) fn has_focused_editor(&self) -> bool {
        self.editors.values().any(|editor| editor.native.focused)
    }

    pub(super) fn capture_shared_focus(
        &self,
        session: &Session,
    ) -> Option<SharedFocus> {
        let context = self.context.as_ref()?;
        if !matches!(&context.0.target, Target::Shared(current) if current == session)
        {
            return None;
        }
        self.editors
            .iter()
            .find(|(_, editor)| editor.native.focused)
            .map(|(field, editor)| SharedFocus {
                field: field.clone(),
                native: editor.native.clone(),
            })
    }

    pub(super) fn request_shared_focus(&mut self, focus: Option<SharedFocus>) {
        self.shared_focus = focus;
    }

    pub(super) fn wants_shared_focus(&self, field: &Control) -> bool {
        self.shared_focus
            .as_ref()
            .is_some_and(|focus| focus.field == field.identity)
    }

    pub(super) fn restore_shared_focus(&mut self, field: &Control) {
        if self.wants_shared_focus(field)
            && let Some(focus) = self.shared_focus.take()
        {
            let native = self.edit(field);
            if native.text == focus.native.text {
                *native = focus.native;
            }
            native.focused = false;
        }
    }

    /// Rune normally commits preedit on focus loss. Opening a client modal
    /// pauses this local composition until the same field takes focus again.
    pub(super) fn suspend_preedit(&mut self) -> Option<FieldHandle> {
        let editor = self.editors.values_mut().find(|editor| {
            editor.native.focused && editor.native.preedit().is_some()
        })?;
        let (text, cursor) = editor.native.preedit()?;
        editor.suspended_preedit = Some(rune::Ime::Preedit(
            text.to_owned(),
            cursor,
            editor.native.preedit_clauses(),
        ));
        editor.native.cancel_composition();
        Some(editor.handle)
    }

    pub(super) fn focus_suspended_editor(&mut self, handle: FieldHandle) {
        if let Some(editor) = self.editors.values_mut().find(|editor| {
            editor.handle == handle && editor.suspended_preedit.is_some()
        }) {
            editor.native.focused = true;
        }
    }

    pub(super) fn restore_preedit(&mut self, field: &Control) {
        if let Some(editor) = self.editors.get_mut(&field.identity)
            && editor.handle == field.handle
            && let Some(preedit) = editor.suspended_preedit.take()
        {
            editor.native.ime(&preedit);
        }
    }

    #[cfg(test)]
    pub(super) fn native(&self, field: &Control) -> Option<&TextEdit> {
        self.current(field)
            .filter(|editor| editor.handle == field.handle)
            .map(|editor| &editor.native)
    }

    pub(super) fn edit(&mut self, field: &Control) -> &mut TextEdit {
        let editor =
            self.editors
                .entry(field.identity.clone())
                .or_insert_with(|| Editor {
                    handle: field.handle,
                    native: TextEdit::new(
                        self.replicated
                            .get(&field.name)
                            .unwrap_or(&field.initial)
                            .clone(),
                    ),
                    committed: self
                        .replicated
                        .get(&field.name)
                        .unwrap_or(&field.initial)
                        .clone(),
                    suspended_preedit: None,
                });
        if editor.handle != field.handle {
            editor.handle = field.handle;
            editor.native = TextEdit::new(editor.committed.clone());
            editor.suspended_preedit = None;
        }
        &mut editor.native
    }

    pub(crate) fn ignore(&mut self) -> &mut TextEdit {
        self.ignored = TextEdit::default();
        &mut self.ignored
    }

    pub(super) fn commit(&mut self, field: &Control) -> Option<Change> {
        let Some(editor) = self.editors.get_mut(&field.identity) else {
            return None;
        };
        if editor.handle != field.handle
            || editor.committed == editor.native.text
        {
            return None;
        }
        editor.committed.clone_from(&editor.native.text);
        Some(Change {
            field: field.identity.clone(),
            text: editor.committed.clone(),
        })
    }
}

#[derive(Clone)]
pub(super) struct Control {
    pub handle: FieldHandle,
    identity: FieldId,
    initial: String,
    name: String,
    pub(super) multiline: bool,
}

impl Control {
    /// This key changes on rebinding or remount. Neither identity comes from
    /// the package's path through the layout tree.
    pub(super) fn key(&self) -> String {
        self.handle.render_key()
    }
}

#[derive(Default)]
pub(super) struct Mounted {
    bindings: Bindings,
    mount: Option<Mount>,
    current: Option<Context>,
    controls: BTreeMap<NodeKey, Control>,
}

impl Mounted {
    pub(super) fn paint<'a>(
        &mut self,
        context: Option<Context>,
        nodes: impl IntoIterator<Item = &'a Node>,
    ) -> Result<(), String> {
        if self.current != context {
            self.clear();
        }
        let mut requested = BTreeMap::new();
        for node in nodes {
            names(node, &mut requested)?;
        }
        let Some(context) = context else {
            return requested.is_empty().then_some(()).ok_or_else(|| {
                "this view does not hold an active text field grant".to_owned()
            });
        };
        let mut unique = BTreeSet::new();
        for name in requested.values() {
            if !unique.insert(*name) || !context.0.initial.contains_key(*name) {
                return Err(
                    "client text field is repeated or unavailable".to_owned()
                );
            }
        }
        let grant = &context.0.grant;
        if self.mount.is_none() {
            self.mount = Some(
                self.bindings
                    .mount(grant.owner().clone())
                    .map_err(problem)?,
            );
        }
        let painted = self
            .bindings
            .paint(
                self.mount.as_ref().expect("mounted field grant"),
                grant,
                requested.iter().map(|(key, name)| {
                    (
                        LocalControl {
                            entity: None,
                            key: (*key).clone(),
                        },
                        (*name).to_owned(),
                    )
                }),
            )
            .map_err(problem)?;
        self.controls = painted
            .into_iter()
            .map(|(local, handle)| {
                let identity = self
                    .bindings
                    .resolve(grant.owner(), Some(grant), handle)
                    .expect("the painted field was authorized")
                    .clone();
                let name = requested[&local.key].to_owned();
                let initial = context.0.initial[&name].clone();
                (
                    local.key,
                    Control {
                        handle,
                        identity,
                        initial,
                        multiline: context.0.multiline.as_ref() == Some(&name),
                        name,
                    },
                )
            })
            .collect();
        self.current = Some(context);
        Ok(())
    }

    pub(super) fn clear(&mut self) {
        if let Some(mount) = self.mount.take() {
            self.bindings.unmount(mount);
        }
        self.controls.clear();
        self.current = None;
    }

    pub(super) fn control(&self, key: &NodeKey) -> Option<&Control> {
        self.controls.get(key)
    }

    pub(super) fn authorized(
        &self,
        field: &Control,
        context: Option<&Context>,
    ) -> bool {
        let Some(context) =
            context.filter(|context| self.current.as_ref() == Some(*context))
        else {
            return false;
        };
        let grant = &context.0.grant;
        self.bindings
            .resolve(grant.owner(), Some(grant), field.handle)
            == Some(&field.identity)
    }
}

fn names<'a>(
    node: &'a Node,
    fields: &mut BTreeMap<&'a NodeKey, &'a str>,
) -> Result<(), String> {
    match node {
        Node::Input { key, field, .. } => {
            if fields.insert(key, field).is_some() {
                return Err(
                    "client text field control key is repeated".to_owned()
                );
            }
        }
        Node::Styled { content, .. } => names(content, fields)?,
        Node::Split { rail, content, .. }
        | Node::Header {
            header: rail,
            content,
        }
        | Node::Footer {
            footer: rail,
            content,
        } => {
            names(rail, fields)?;
            names(content, fields)?;
        }
        Node::Stack { children, .. } | Node::Row { children, .. } => {
            for child in children {
                names(child, fields)?;
            }
        }
        Node::VirtualList { list, .. } => {
            for row in &list.rows {
                names(&row.content, fields)?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn problem(error: heiko_ui_state::client_fields::Error) -> String {
    format!("invalid native text field binding: {error:?}")
}
