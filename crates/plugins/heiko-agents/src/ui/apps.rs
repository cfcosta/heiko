//! The app renderer is ordinary client Luau. Only this surface can read
//! native edits, bind them to the selected owner, or emit an operation.

mod session;

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
};

use heiko_agent::tool::RunId;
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

use self::session::{Draft, Effect, Event, Release, Session, State};
use crate::{
    Agent,
    NAME,
    Overview,
    apps::{App, Edition, Export, Field, FieldText, Label, Page, Step, Submit},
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
    Select {
        page: NonZeroU16,
    },
    ReviewDraft,
    CloseDraft,
    DiscardDraft,
    Press {
        button: NonZeroU16,
    },
    Export {
        download: NonZeroU16,
    },
    PickChoice {
        id: String,
        value: String,
    },
    ToggleDisclosure {
        index: NonZeroU16,
    },
    SortTable {
        table: NonZeroU16,
        column: NonZeroU16,
    },
    AskToRestore,
    Restore,
    Cancel,
    /// Leads from a record to the step that changed it.
    ShowStep {
        record: String,
    },
}

/// The record a step led to. `count` tells a second visit from the first.
#[derive(Default, Serialize, Deserialize)]
struct Shown {
    record: Option<Label>,
    count: u32,
}

fn shown_key(agent: &Agent, app: &App) -> String {
    digest(("shown", agent.id, &app.target.app))
}

/// Leads from a step of the agent's chat to what it changed. `record` is
/// the place in the change, or none for the page alone.
fn show_change(payload: &Value, host: &mut dyn ClientActionHost) -> Option<()> {
    let step = Step {
        run: RunId(payload["run"].as_str()?.into()),
        call: payload["call"].as_str()?.to_owned(),
    };
    let catalog = host.catalog_plugin_data(NAME)?;
    let agent = catalog.get::<Overview>().owner(host.active_owner())?;
    let (app, change) = agent.apps.iter().find_map(|app| {
        let change = app
            .changes
            .iter()
            .rev()
            .find(|c| c.step.as_ref() == Some(&step))?;
        Some((app, change))
    })?;
    let place = payload["record"]
        .as_u64()
        .and_then(|at| change.records.get(usize::try_from(at).ok()?));
    let title = place.map_or(&change.page, |place| &place.page);
    let pages = app.view.pages();
    let page = pages
        .iter()
        .find(|page| page.title == *title)
        .or(pages.first());
    let key = shown_key(agent, app);
    let old: Shown = host.local_ui(NAME, &key);
    let shown = Shown {
        record: place.map(|place| place.record.clone()),
        count: old.count + 1,
    };
    host.save_local_ui(NAME, &key, &shown);
    open_tab(host, agent, app, page?);
    host.show_thing();
    Some(())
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
        let owner = host.active_owner();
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

    fn choice_key(&self, id: &str) -> String {
        plugin_input_key(
            NAME,
            &digest((
                "choice",
                &self.key,
                &self.page.title,
                &self.page.record,
                id,
            )),
            false,
        )
    }

    fn table_search_key(&self, table: u16) -> String {
        plugin_input_key(
            NAME,
            &digest(("table-search", &self.key, &self.page.title, table)),
            false,
        )
    }

    fn disclosures_key(&self) -> String {
        digest(("disclosures", &self.key, &self.page.title))
    }

    fn sorts_key(&self) -> String {
        digest(("table-sorts", &self.key, &self.page.title))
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
                    on_submit: None,
                }
                .mount()
            })
            .collect();
        let mut table_filters = BTreeMap::new();
        for table in self.page.searchable_tables() {
            let field_key = self.table_search_key(table);
            let current = host
                .plugin_input_draft(&field_key)
                .unwrap_or_default()
                .to_owned();
            if !current.is_empty() {
                table_filters.insert(table.to_string(), current);
            }
            slots.push(
                InputSlot {
                    field_key,
                    dom_key: format!("app-table-search-{table}"),
                    label: format!("Search table {table}"),
                    placeholder: "Filter rows…".into(),
                    kind: InputKind::Line(String::new()),
                    on_change: None,
                    on_submit: None,
                }
                .mount(),
            );
        }
        let mut choices = BTreeMap::new();
        for choice in self.page.choices() {
            let key = self.choice_key(choice.id.as_str());
            let current = host
                .plugin_input_draft(&key)
                .unwrap_or_else(|| choice.initial.as_str())
                .to_owned();
            choices.insert(choice.id.as_str().to_owned(), current);
        }
        let disclosures: BTreeSet<u16> =
            host.local_ui(NAME, &self.disclosures_key());
        let table_sorts: BTreeMap<u16, (u16, bool)> =
            host.local_ui(NAME, &self.sorts_key());
        let pages: Vec<_> =
            self.app.view.pages().iter().map(|p| &p.title).collect();
        let (forms, selected, full) = self.previous(host);
        let mut view = json!({
            "agent": self.agent.name, "title": self.app.view.title(),
            "token": self.token(selected.map(|i| &forms[i])), "pages": pages, "selected": self.ordinal,
            "body": self.page.body, "can_restore": self.app.can_revert,
        });
        if !choices.is_empty() {
            view["choices"] = json!(choices);
        }
        if !disclosures.is_empty() {
            view["disclosures"] = json!(disclosures);
        }
        if !table_sorts.is_empty() {
            let mapped: BTreeMap<String, Value> = table_sorts
                .into_iter()
                .map(|(t, (col, desc))| {
                    (t.to_string(), json!({"column": col, "desc": desc}))
                })
                .collect();
            view["table_sorts"] = json!(mapped);
        }
        if !table_filters.is_empty() {
            view["table_filters"] = json!(table_filters);
        }
        let marks: BTreeMap<_, _> = self
            .page
            .records()
            .filter_map(|record| {
                let (_, place) = self.app.changed_by(record)?;
                let named = !place.title.is_empty();
                Some((
                    record.as_str(),
                    if named { place.title.as_str() } else { "this" },
                ))
            })
            .collect();
        if !marks.is_empty() {
            view["marks"] = json!(marks);
        }
        let shown: Shown =
            host.local_ui(NAME, &shown_key(self.agent, self.app));
        if let Some(record) = shown.record {
            view["shown"] = json!({"record": record, "count": shown.count});
        }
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
                            on_submit: None,
                        }
                        .mount(),
                    );
                    labels.push(&field.label);
                }
                view["draft"]["review"] = json!({ "page": form.page, "index": i + 1, "labels": labels });
            }
        }
        match self.session.state() {
            State::Form { save } if save.pending() => {
                view["pending"] = json!(true)
            }
            State::Form { save } => {
                if let Some(error) = save.error() {
                    view["error"] = json!(error);
                }
            }
            State::Confirming { .. } => view["confirm"] = json!(true),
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
                for choice in self.page.choices() {
                    let id = choice.id.as_str();
                    let field = self.choice_key(id);
                    let value = if let Some(text) =
                        host.plugin_input_draft(&field)
                    {
                        let value = match FieldText::try_from(text.to_owned()) {
                            Ok(value) => value,
                            Err(error) => return Some(Event::Invalid(error)),
                        };
                        drafts.push(Draft {
                            field,
                            fingerprint: digest(&value),
                            keep: choice.keep,
                        });
                        value
                    } else {
                        choice.initial.clone()
                    };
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
        if kind == "agent_show_change" {
            show_change(payload, host);
            return true;
        }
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
        let key = shown_key(open.agent, open.app);
        let mut shown: Shown = host.local_ui(NAME, &key);
        if shown.record.take().is_some() {
            host.save_local_ui(NAME, &key, &shown);
        }
        match &action {
            Action::ShowStep { record } => {
                let step =
                    Label::try_from(record.clone()).ok().and_then(|record| {
                        let (step, _) = open.app.changed_by(&record)?;
                        Some(step.clone())
                    });
                if let Some(step) = step {
                    host.show_step(&step.run, &step.call);
                }
                return true;
            }
            Action::PickChoice { id, value } => {
                if let Some(choice) =
                    open.page.choices().find(|c| c.id.as_str() == id)
                    && choice.options.iter().any(|o| o.as_str() == value)
                {
                    let key = open.choice_key(id);
                    let next = if choice.multi {
                        let current = host
                            .plugin_input_draft(&key)
                            .unwrap_or_else(|| choice.initial.as_str());
                        let mut picked: Vec<&str> = current
                            .split(',')
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .collect();
                        if let Some(pos) =
                            picked.iter().position(|s| *s == value)
                        {
                            picked.remove(pos);
                        } else {
                            picked.push(value.as_str());
                        }
                        picked.join(", ")
                    } else {
                        value.clone()
                    };
                    host.set_plugin_input(key, next, false);
                }
                return true;
            }
            Action::ToggleDisclosure { index } => {
                let key = open.disclosures_key();
                let mut toggled: BTreeSet<u16> = host.local_ui(NAME, &key);
                let n = index.get();
                if !toggled.remove(&n) {
                    toggled.insert(n);
                }
                host.save_local_ui(NAME, &key, &toggled);
                return true;
            }
            Action::SortTable { table, column } => {
                let key = open.sorts_key();
                let mut sorts: BTreeMap<u16, (u16, bool)> =
                    host.local_ui(NAME, &key);
                let t = table.get();
                let c = column.get();
                let next = match sorts.get(&t).copied() {
                    Some((prev_col, false)) if prev_col == c => (c, true),
                    _ => (c, false),
                };
                sorts.insert(t, next);
                host.save_local_ui(NAME, &key, &sorts);
                return true;
            }
            _ => {}
        }
        if let Some(event) = open.event(action, host) {
            let effect =
                session::step(host, &open.key, &mut open.session, event);
            if let Effect::Select(title) = effect {
                host.save_local_ui(
                    NAME,
                    &tab_key(open.agent, open.app),
                    &title,
                );
            } else if let Effect::Send(request, act) = effect {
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
        if !matches!(
            session.state().submission().receipt(request),
            Some(Release::Export(_))
        ) {
            return false;
        }
        if let Effect::Save(document) = session::step(
            host,
            &key,
            &mut session,
            Event::Table(request, reply),
        ) {
            let request = document.request;
            if let Err(reason) = host.save_document(document) {
                let error = ActionResult {
                    plugin: NAME, request,
                    outcome: heiko_ui_plugin::client_surface::submission::Resolution::Rejected(reason),
                };
                session::step(
                    host,
                    &key,
                    &mut session,
                    Event::Finished(&error),
                );
            }
        }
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
        let mut session: Session = host.local_ui(NAME, &key);
        if let Effect::Clear(drafts) =
            session::step(host, &key, &mut session, Event::Finished(event))
        {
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
