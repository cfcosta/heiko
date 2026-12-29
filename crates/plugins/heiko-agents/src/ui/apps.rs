//! The app renderer is ordinary client Luau. Only this surface can read
//! native edits, bind them to the selected owner, or emit an operation.

mod session;

use std::{collections::BTreeMap, num::NonZeroU16};

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Link,
    NavEntry,
    PluginValue,
    client_surface::{
        ActionResult,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        InputKind,
        InputSlot,
        OperationId,
        SurfaceRoute,
        canonical_digest as digest,
        plugin_input_key,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::session::{Draft, Effect, Event, Session, State};
use crate::{
    Agent,
    NAME,
    Overview,
    apps::{App, Edition, Export, Field, FieldText, Label, Page, Submit},
};

pub(super) const PAGE: &str = "app";
const SURFACE: &str = "agent_app";
const EDIT: &str = "agent_app_edit";

fn link(agent: &Agent, app: &App) -> Link {
    Link::page(PAGE)
        .param("owner", agent.id.scope().to_string())
        .param("app", app.target.app.as_str())
}

fn window_key(agent: &Agent, app: &App) -> String {
    digest((agent.id, &app.target.app, app.installation))
}

fn tab_key(agent: &Agent, app: &App) -> String {
    digest(("tab", agent.id, &app.target.app))
}

/// Inbox shortcuts and in-app tabs share one selection. A shortcut must
/// never replace the session holding a pending submission or export.
pub(super) fn open_tab(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    page: &Page,
) {
    host.save_local_ui(NAME, &tab_key(agent, app), &page.title);
    host.local_ui_remove(NAME, &format!("review/{}", window_key(agent, app)));
    host.navigate_plugin(NAME, PAGE, link(agent, app).params);
}

pub(super) fn entries(agent: &Agent) -> Vec<NavEntry> {
    agent
        .apps
        .iter()
        .map(|app| {
            NavEntry::new(app.view.title(), Icon::Panel, link(agent, app))
        })
        .collect()
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Select { page: NonZeroU16 },
    ReviewDraft,
    CloseDraft,
    DiscardDraft,
    Press { button: NonZeroU16 },
    Export { download: NonZeroU16 },
    AskToRestore,
    Restore,
    Cancel,
}

// Two full sets of the app's twelve pages, including record-specific forms.
// A new form must never silently evict another record's unsent edits.
const MAX_DRAFTS: usize = 24;

/// Only native field references, never their contents or record ids.
#[derive(Serialize, Deserialize)]
struct EditedForm {
    record: String,
    installation: Edition,
    page: Label,
    fields: Vec<EditedField>,
}

#[derive(Serialize, Deserialize)]
struct EditedField {
    label: Label,
    key: String,
    initial: String,
}

impl EditedField {
    fn unsent(&self, host: &dyn ClientSurfaceHost) -> bool {
        // A cleared native editor can be mounted again with its initial value.
        // A kept editor can still contain a value that was already submitted.
        host.plugin_input_draft(&self.key).is_some_and(|text| {
            let fingerprint = digest(text);
            !text.trim().is_empty()
                && fingerprint != self.initial
                && host
                    .local_ui_str(NAME, &self.key)
                    .is_none_or(|sent| sent != fingerprint)
        })
    }
}

struct Open<'a> {
    agent: &'a Agent,
    app: &'a App,
    key: String,
    session: Session,
    page: &'a Page,
    ordinal: NonZeroU16,
}

impl<'a> Open<'a> {
    fn read(
        host: &dyn ClientSurfaceHost,
        catalog: &'a PluginValue,
    ) -> Option<Self> {
        let SurfaceRoute::Plugin {
            plugin,
            page,
            params,
        } = host.route()
        else {
            return None;
        };
        if plugin != NAME || page != PAGE || host.plugin_scope_denied(NAME) {
            return None;
        }
        let (owner, _) = host.active_owner_data(NAME);
        if params.get("owner")? != &owner.to_string() {
            return None;
        }
        let agent = catalog.get::<Overview>().owner(owner)?;
        let id = params.get("app")?;
        let app = agent.apps.iter().find(|a| a.target.app.as_str() == id)?;
        let key = window_key(agent, app);
        let session: Session = host.local_ui(NAME, &key);
        let pages = app.view.pages();
        let title: Option<Label> = host.local_ui(NAME, &tab_key(agent, app));
        let selected = pages
            .iter()
            .position(|page| Some(&page.title) == title.as_ref())
            .unwrap_or(0);
        Some(Self {
            agent,
            app,
            key,
            session,
            page: &pages[selected],
            ordinal: NonZeroU16::new(u16::try_from(selected + 1).ok()?)?,
        })
    }

    fn token(&self, reviewing: Option<&EditedForm>) -> String {
        digest((&self.key, self.app.target.version, self.ordinal, reviewing))
    }

    fn field(&self, field: &Field) -> String {
        plugin_input_key(
            NAME,
            &digest((
                &self.key,
                &self.page.title,
                &self.page.record,
                &field.id,
                &field.initial,
            )),
            false,
        )
    }

    fn draft_key(&self) -> String {
        digest(("draft", self.agent.id, &self.app.target.app))
    }

    fn form_id(&self) -> String {
        digest((&self.key, &self.page.title, &self.page.record))
    }

    // Keep only unsent edits outside the current editors. A refresh can
    // change one field's initial value without replacing the whole record.
    fn drafts(
        &self,
        host: &dyn ClientSurfaceHost,
        record: &str,
    ) -> Vec<EditedForm> {
        let mut forms =
            host.local_ui::<Vec<EditedForm>>(NAME, &self.draft_key());
        if forms.is_empty() {
            return forms;
        }
        let active: Vec<_> =
            self.page.inputs().map(|input| self.field(input)).collect();
        forms.retain_mut(|form| {
            form.fields.retain(|field| {
                (form.record != record || !active.contains(&field.key))
                    && field.unsent(host)
            });
            !form.fields.is_empty()
        });
        forms
    }

    fn remember(&self, host: &mut dyn ClientActionHost) {
        let record = self.form_id();
        let mut forms = self.drafts(host, &record);
        if forms.len() >= MAX_DRAFTS {
            return;
        }
        let fields: Vec<_> = self
            .page
            .inputs()
            .map(|input| EditedField {
                label: input.id.clone(),
                key: self.field(input),
                initial: digest(input.initial.as_str()),
            })
            .filter(|field| field.unsent(host))
            .collect();
        if !fields.is_empty() {
            forms.push(EditedForm {
                record,
                installation: self.app.installation,
                page: self.page.title.clone(),
                fields,
            });
        }
        host.save_local_ui(NAME, &self.draft_key(), &forms);
    }

    fn previous(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> (Vec<EditedForm>, Option<usize>, bool) {
        let current = self.form_id();
        let mut forms = self.drafts(host, &current);
        let full =
            forms.len() >= MAX_DRAFTS && self.page.inputs().next().is_some();
        forms.retain(|form| {
            form.installation != self.app.installation || form.record == current
        });
        // Multiple revisions of one record can have distinct older drafts.
        let selected = host
            .local_ui_str(NAME, &format!("review/{}", self.key))
            .and_then(|id| forms.iter().position(|form| digest(form) == id));
        (forms, selected, full)
    }

    fn capture(&self, host: &dyn ClientSurfaceHost) -> ClientSurfaceOutput {
        let mut slots: Vec<_> = self
            .page
            .inputs()
            .map(|field| {
                let label = field.id.as_str();
                InputSlot {
                    field_key: self.field(field),
                    dom_key: format!("app-field-{label}"),
                    label: label.to_owned(),
                    placeholder: field.placeholder.clone().unwrap_or_default(),
                    kind: if field.multiline {
                        InputKind::Paragraph(field.initial.as_str().to_owned())
                    } else {
                        InputKind::Line(field.initial.as_str().to_owned())
                    },
                    on_change: Some(EDIT),
                }
                .mount()
            })
            .collect();
        let pages: Vec<_> =
            self.app.view.pages().iter().map(|p| &p.title).collect();
        let (forms, selected, full) = self.previous(host);
        let mut view = json!({
            "agent": self.agent.name, "title": self.app.view.title(),
            "token": self.token(selected.map(|i| &forms[i])), "pages": pages, "selected": self.ordinal,
            "body": self.page.body, "can_restore": self.app.can_revert,
        });
        if full {
            view["draft_limit"] = json!(MAX_DRAFTS);
        }
        if !forms.is_empty() {
            view["draft"] = json!({ "count": forms.len() });
            if let Some(i) = selected {
                let form = &forms[i];
                let mut labels = Vec::new();
                slots.clear();
                for (index, field) in form.fields.iter().enumerate() {
                    slots.push(
                        InputSlot {
                            field_key: field.key.clone(),
                            dom_key: format!("previous-field-{}", index + 1),
                            label: format!("Previous {}", field.label.as_str()),
                            placeholder: String::new(),
                            kind: InputKind::Paragraph(String::new()),
                            on_change: None,
                        }
                        .mount(),
                    );
                    labels.push(&field.label);
                }
                view["draft"]["review"] = json!({ "page": form.page, "index": i + 1, "labels": labels });
            }
        }
        match self.session.state() {
            State::Ready { .. } => (),
            State::Rejected { message } => view["error"] = json!(message),
            State::Unconfirmed {} => {
                view["error"] = json!(
                    heiko_ui_plugin::client_surface::submission::UNCONFIRMED
                )
            }
            State::Confirming { .. } => view["confirm"] = json!(true),
            State::Sending { .. } | State::Exporting { .. } => {
                view["pending"] = json!(true)
            }
        }
        view["revision"] = json!(digest(&view));
        ClientSurfaceOutput::with_slots(view, slots)
    }

    fn event(
        &self,
        action: Action,
        host: &dyn ClientSurfaceHost,
    ) -> Option<Event<'a>> {
        let app = self.app;
        let agent = self.agent.id;
        let version = app.target.version;
        Some(match action {
            Action::Select { page } => {
                Event::Select(&app.view.page(page)?.title)
            }
            Action::AskToRestore if app.can_revert => {
                Event::AskToRestore(version)
            }
            Action::Restore if app.can_revert => {
                Event::Restore(agent, app.target.clone())
            }
            Action::Cancel => Event::Cancel,
            Action::Export { download } => {
                self.page.downloads().nth(usize::from(download.get() - 1))?;
                Event::Export(
                    agent,
                    Export {
                        target: app.target.clone(),
                        page: self.ordinal,
                        download,
                    },
                )
            }
            Action::Press { button } => {
                self.page.buttons().nth(usize::from(button.get() - 1))?;
                let mut fields = BTreeMap::new();
                let mut drafts = Vec::new();
                for input in self.page.inputs() {
                    let id = input.id.as_str();
                    let field = self.field(input);
                    let Some(text) = host.plugin_input_draft(&field) else {
                        continue;
                    };
                    let value = match FieldText::try_from(text.to_owned()) {
                        Ok(value) => value,
                        Err(error) => return Some(Event::Invalid(error)),
                    };
                    drafts.push(Draft {
                        field,
                        fingerprint: digest(&value),
                        keep: input.keep,
                    });
                    fields.insert(id.to_owned(), value);
                }
                Event::Press(
                    agent,
                    Submit {
                        target: app.target.clone(),
                        page: self.ordinal,
                        button,
                        fields,
                    },
                    drafts,
                )
            }
            _ => return None,
        })
    }
}

pub(super) struct AppSurface;

impl ClientSurface for AppSurface {
    fn key(&self) -> &'static str {
        SURFACE
    }
    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        Some(Open::read(host, &host.catalog_plugin_data(NAME)?)?.capture(host))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != SURFACE && kind != EDIT {
            return false;
        }
        let Some(catalog) = host.catalog_plugin_data(NAME) else {
            return true;
        };
        let Some(mut open) = Open::read(host, &catalog) else {
            return true;
        };
        if kind == EDIT {
            open.remember(host);
            return true;
        }
        let (forms, selected, _) = open.previous(host);
        if payload["token"] != open.token(selected.map(|i| &forms[i])) {
            return true;
        }
        let Ok(action) = serde_json::from_value(payload["action"].clone())
        else {
            return true;
        };
        let review = format!("review/{}", open.key);
        if !forms.is_empty() && matches!(action, Action::ReviewDraft) {
            let next = selected.map_or(0, |i| (i + 1) % forms.len());
            host.save_local_ui(NAME, &review, &digest(&forms[next]));
            return true;
        }
        if let Some(i) = selected {
            // Bind discard to the displayed form, even after a late save.
            match action {
                Action::CloseDraft => host.local_ui_remove(NAME, &review),
                Action::DiscardDraft => {
                    host.local_ui_remove(NAME, &review);
                    for field in &forms[i].fields {
                        host.remove_plugin_input(&field.key);
                    }
                    open.remember(host);
                }
                _ => (),
            }
            return true;
        }
        if let Some(event) = open.event(action, host) {
            let mut effect = Effect::None;
            open.session.handle_with_context(&event, &mut effect);
            host.save_local_ui(NAME, &open.key, &open.session);
            if let Effect::Select(title) = effect {
                host.save_local_ui(
                    NAME,
                    &tab_key(open.agent, open.app),
                    &title,
                );
            } else if let Effect::Send(request, act) = effect {
                host.save_local_ui(NAME, &request.to_string(), &open.key);
                host.emit_plugin_act_with_request(
                    NAME,
                    json!(act),
                    Some(request),
                );
            }
        }
        true
    }

    fn on_plugin_reply(
        &self,
        plugin: &str,
        request: OperationId,
        reply: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if plugin != NAME {
            return false;
        }
        let receipt = request.to_string();
        let Some(key) = host.local_ui_str(NAME, &receipt) else {
            return false;
        };
        let mut session: Session = host.local_ui(NAME, &key);
        if !matches!(session.state(), State::Exporting { request: pending, .. } if *pending == request)
        {
            return false;
        }
        host.local_ui_remove(NAME, &receipt);
        let mut effect = Effect::None;
        session.handle_with_context(&Event::Table(request, reply), &mut effect);
        if let Effect::Save(document) = effect {
            let local = document.request;
            match host.save_document(document) {
                Ok(()) => host.save_local_ui(NAME, &local.to_string(), &key),
                Err(reason) => {
                    let error = ActionResult {
                        plugin: NAME,
                        request: local,
                        outcome: heiko_ui_plugin::client_surface::submission::Resolution::Rejected(reason),
                    };
                    session.handle_with_context(
                        &Event::Finished(&error),
                        &mut Effect::None,
                    );
                }
            }
        }
        host.save_local_ui(NAME, &key, &session);
        true
    }

    fn on_plugin_action_finished(
        &self,
        event: &ActionResult<'_>,
        host: &mut dyn ClientActionHost,
    ) {
        if event.plugin != NAME {
            return;
        }
        let receipt = event.request.to_string();
        let Some(key) = host.local_ui_str(NAME, &receipt) else {
            return;
        };
        host.local_ui_remove(NAME, &receipt);
        let mut session: Session = host.local_ui(NAME, &key);
        let mut effect = Effect::None;
        session.handle_with_context(&Event::Finished(event), &mut effect);
        host.save_local_ui(NAME, &key, &session);
        if let Effect::Clear(drafts) = effect {
            for draft in drafts {
                if draft.fingerprint
                    == digest(host.plugin_input_text(&draft.field))
                {
                    if draft.keep {
                        host.save_local_ui(
                            NAME,
                            &draft.field,
                            &draft.fingerprint,
                        );
                    } else {
                        host.remove_plugin_input(&draft.field);
                    }
                }
            }
        }
    }
}
