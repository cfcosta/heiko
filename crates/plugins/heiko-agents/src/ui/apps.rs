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
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        InputKind,
        InputSlot,
        OperationId,
        PluginActionFinished,
        SurfaceRoute,
        canonical_digest as digest,
        plugin_input_key,
    },
};
use serde::Deserialize;
use serde_json::{Value, json};

use self::session::{Draft, Effect, Event, Session, State};
use crate::{
    Agent,
    NAME,
    Overview,
    apps::{App, Export, Field, FieldText, Page, Submit},
};

pub(super) const PAGE: &str = "app";
const SURFACE: &str = "agent_app";

fn link(agent: &Agent, app: &App) -> Link {
    Link::page(PAGE)
        .param("owner", agent.id.scope().to_string())
        .param("app", app.target.app.as_str())
}

fn window_key(agent: &Agent, app: &App) -> String {
    digest((agent.id, &app.target.app, app.installation))
}

/// Inbox shortcuts and in-app tabs share one selection. A shortcut must
/// never replace the session holding a pending submission or export.
pub(super) fn open_tab(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    page: &Page,
) {
    let key = window_key(agent, app);
    let mut session: Session = host.local_ui(NAME, &key);
    session.handle_with_context(&Event::Select(&page.title), &mut Effect::None);
    host.save_local_ui(NAME, &key, &session);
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
    Press { button: NonZeroU16 },
    Export { download: NonZeroU16 },
    AskToRestore,
    Restore,
    Cancel,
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
        let selected = pages
            .iter()
            .position(|page| Some(&page.title) == session.inner().page.as_ref())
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

    fn token(&self) -> String {
        digest((&self.key, self.app.target.version, self.ordinal))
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

    fn capture(&self) -> ClientSurfaceOutput {
        let slots = self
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
                    on_change: None,
                }
                .mount()
            })
            .collect();
        let pages: Vec<_> =
            self.app.view.pages().iter().map(|p| &p.title).collect();
        let mut view = json!({
            "agent": self.agent.name, "title": self.app.view.title(),
            "token": self.token(), "pages": pages, "selected": self.ordinal,
            "body": self.page.body, "can_restore": self.app.can_revert,
        });
        match self.session.state() {
            State::Ready { .. } => (),
            State::Rejected { message } => view["error"] = json!(message),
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
                    if !input.keep {
                        drafts.push(Draft {
                            field,
                            fingerprint: digest(&value),
                        });
                    }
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
        Some(Open::read(host, &host.catalog_plugin_data(NAME)?)?.capture())
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != SURFACE {
            return false;
        }
        if let Some(catalog) = host.catalog_plugin_data(NAME)
            && let Some(mut open) = Open::read(host, &catalog)
            && payload["token"] == open.token()
            && let Ok(action) =
                serde_json::from_value(payload["action"].clone())
            && let Some(event) = open.event(action, host)
        {
            let mut effect = Effect::None;
            open.session.handle_with_context(&event, &mut effect);
            host.save_local_ui(NAME, &open.key, &open.session);
            if let Effect::Send(request, act) = effect {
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
                    let error = PluginActionFinished {
                        plugin: NAME.into(),
                        request: local,
                        error: Some(reason.into()),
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
        event: &PluginActionFinished,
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
                    host.remove_plugin_input(&draft.field);
                }
            }
        }
    }
}
