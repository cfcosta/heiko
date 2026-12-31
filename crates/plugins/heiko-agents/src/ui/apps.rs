//! The app renderer is ordinary client Luau. Only this surface can read
//! native edits, bind them to the selected owner, or emit an operation.

mod change;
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
    agents::work::RequestKey,
    client_surface::{
        ActionResult,
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        InputKind,
        InputSlot,
        MAX_DIFF_BYTES,
        MountedNativeSlot,
        NativeSlot,
        OperationId,
        SurfaceRoute,
        canonical_digest as digest,
        plugin_input_key,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use self::{
    change::{Desk, Side},
    session::{Draft, Effect, Event, Release, Session, State},
};
use crate::{
    Agent,
    AgentAction,
    AgentId,
    ChatMessage,
    NAME,
    Overview,
    apps::{
        About,
        App,
        Drawn,
        Edition,
        Export,
        Field,
        FieldText,
        Label,
        Page,
        Preview,
        Proposed,
        Review,
        Step,
        Submit,
        View,
        point_at,
    },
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
            let entry =
                NavEntry::new(app.view.title(), Icon::Panel, link(agent, app));
            match app.proposed.len() {
                0 => entry,
                waiting => entry.detail(waiting.to_string()),
            }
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
    /// Shows the app, or one side of a change to it.
    ShowChange {
        side: Side,
        key: Option<RequestKey>,
    },
    PublishChange,
    DismissChange,
    /// Asks the owner to bring the change up to date with the app.
    UpdateChange,
    ToggleFile {
        path: String,
    },
    /// Puts a record in the next message to the agent, or takes it out.
    Point {
        record: String,
    },
    /// Leads to the step that proposed the change.
    ShowProposal,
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
    let proposed = catalog.get::<Overview>().agents.iter().find_map(|agent| {
        let mut all = agent.apps.iter().flat_map(|app| {
            app.proposed.iter().map(move |change| (app, change))
        });
        let (app, change) =
            all.find(|(_, change)| change.step.as_ref() == Some(&step))?;
        Some((agent, app, change))
    });
    if let Some((agent, app, change)) = proposed {
        open_change(host, agent, app, change);
        return Some(());
    }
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
    let page = place.map_or(&change.page, |place| &place.page);
    show_place(host, agent, app, page, place.map(|place| &place.record))
}

/// Opens the page of an app, and marks a record on it.
fn show_place(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    page: &Label,
    record: Option<&Label>,
) -> Option<()> {
    let pages = app.view.pages();
    let page = pages
        .iter()
        .find(|shown| shown.title == *page)
        .or(pages.first());
    let key = shown_key(agent, app);
    let old: Shown = host.local_ui(NAME, &key);
    let shown = Shown {
        record: record.cloned(),
        count: old.count + 1,
    };
    host.save_local_ui(NAME, &key, &shown);
    open_tab(host, agent, app, page?);
    host.show_thing();
    Some(())
}

/// A record in a message leads to its place in the app.
fn show_about(payload: &Value, host: &mut dyn ClientActionHost) -> Option<()> {
    let about = About::deserialize(&payload["about"]).ok()?;
    let catalog = host.catalog_plugin_data(NAME)?;
    let agent = catalog.get::<Overview>().owner(host.active_owner())?;
    let app = agent.apps.iter().find(|app| app.target.app == about.app)?;
    show_place(host, agent, app, &about.page, Some(&about.record))
}

fn desk_key(agent: &Agent, app: &App) -> String {
    digest(("change", agent.id, &app.target.app))
}

/// Opens a change in the tab of its app.
pub(super) fn open_change(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    change: &Proposed,
) {
    show_side(host, agent, app, change, Side::New);
    host.navigate_plugin(NAME, PAGE, link(agent, app).params);
    host.show_thing();
}

fn show_side(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    change: &Proposed,
    side: Side,
) {
    let mut desk: Desk = host.local_ui(NAME, &desk_key(agent, app));
    let ask = desk.show(side, change, app.target.version);
    send_review(host, agent, app, &desk, change, ask);
}

/// Saves the desk, and sends what it asks with a way back from the reply.
fn send_review(
    host: &mut dyn ClientActionHost,
    agent: &Agent,
    app: &App,
    desk: &Desk,
    change: &Proposed,
    ask: Option<(OperationId, Review)>,
) {
    let key = desk_key(agent, app);
    host.save_local_ui(NAME, &key, desk);
    let Some((request, review)) = ask else {
        return;
    };
    host.save_local_ui(NAME, &receipt(request), &key);
    let act = AgentAction::ReviewChange {
        key: change.key.clone(),
        review,
    };
    let act = json!(act.for_agent(agent.id));
    host.emit_plugin_act_with_request(NAME, act, Some(request));
}

fn receipt(request: OperationId) -> String {
    format!("change/{request}")
}

/// Hands a reply to the desk that asked for it.
fn answer_desk(
    host: &mut dyn ClientActionHost,
    request: OperationId,
    answer: impl FnOnce(&mut Desk),
) -> bool {
    let receipt = receipt(request);
    let Some(key) = host.local_ui_str(NAME, &receipt) else {
        return false;
    };
    let mut desk: Desk = host.local_ui(NAME, &key);
    answer(&mut desk);
    if desk.request() != Some(request) {
        host.local_ui_remove(NAME, &receipt);
    }
    host.save_local_ui(NAME, &key, &desk);
    true
}

fn pointed_key(agent: AgentId) -> String {
    format!("about/{agent}")
}

/// The records the next message to `agent` is about.
pub(super) fn pointed(
    host: &(impl ClientSurfaceExt + ?Sized),
    agent: AgentId,
) -> Vec<About> {
    host.local_ui(NAME, &pointed_key(agent))
}

pub(super) fn set_pointed(
    host: &mut dyn ClientActionHost,
    agent: AgentId,
    records: &[About],
) {
    let key = pointed_key(agent);
    if records.is_empty() {
        host.local_ui_remove(NAME, &key);
    } else {
        host.save_local_ui(NAME, &key, &records);
    }
}

fn point(host: &mut dyn ClientActionHost, agent: AgentId, about: About) {
    let mut records = pointed(host, agent);
    point_at(&mut records, about);
    set_pointed(host, agent, &records);
}

/// The change on show in the app's tab, whose session takes the place of
/// the owner's chat.
pub(super) fn change_on_show<'a>(
    host: &dyn ClientSurfaceHost,
    agent: &'a Agent,
) -> Option<&'a Proposed> {
    let SurfaceRoute::Plugin { params, .. } = host.route() else {
        return None;
    };
    let id = params.get("app")?;
    let app = agent.apps.iter().find(|a| a.target.app.as_str() == id)?;
    let desk: Desk = host.local_ui(NAME, &desk_key(agent, app));
    desk.change(app).filter(|_| desk.side(app) != Side::Now)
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
    /// The app's own, or the one of the change on show.
    view: &'a View,
    desk: &'a Desk,
    /// Whether `view` is the new version.
    preview: bool,
    key: String,
    session: Session,
    page: &'a Page,
    ordinal: NonZeroU16,
}

impl<'a> Open<'a> {
    fn read(
        host: &dyn ClientSurfaceHost,
        catalog: &'a PluginValue,
        desk: &'a mut Desk,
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
        *desk = host.local_ui(NAME, &desk_key(agent, app));
        let desk = &*desk;
        // The new version draws from its own copy, with fields and tables
        // of its own. None of its buttons work.
        let drawn = desk
            .change(app)
            .filter(|_| desk.side(app) == Side::New)
            .and_then(|change| match &desk.copy(change)?.drawn {
                Drawn::View(view) => Some((change, view)),
                Drawn::Failed(_) => None,
            });
        let (key, view) = drawn.map_or_else(
            || (window_key(agent, app), &app.view),
            |(change, view)| {
                (
                    digest((
                        "preview",
                        agent.id,
                        &app.target.app,
                        &change.revision,
                    )),
                    view,
                )
            },
        );
        let session: Session = host.local_ui(NAME, &key);
        let pages = view.pages();
        let title: Option<Label> = host.local_ui(NAME, &tab_key(agent, app));
        let selected = pages
            .iter()
            .position(|page| Some(&page.title) == title.as_ref())
            .unwrap_or(0);
        Some(Self {
            agent,
            app,
            view,
            desk,
            preview: drawn.is_some(),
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
        if self.preview {
            return;
        }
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
        if self.preview {
            return (Vec::new(), None, false);
        }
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

    /// What the page draws. A new version says which of its pieces the app
    /// does not have now.
    fn body(&self) -> Value {
        let mut body = json!(self.page.body);
        if self.preview {
            let now = self.app.view.pages();
            let now = now.iter().find(|page| page.title == self.page.title);
            change::mark_new(&mut body, now.map(|page| json!(page.body)));
        }
        body
    }

    /// The four sides of the change, and what the one on show needs.
    fn capture_change(
        &self,
        host: &dyn ClientSurfaceHost,
        view: &mut Value,
        slots: &mut Vec<MountedNativeSlot>,
    ) {
        let desk = self.desk;
        let Some(change) = desk.change(self.app) else {
            return;
        };
        let name = |id: AgentId| {
            let catalog = host.catalog_plugin_data(NAME);
            let agents = catalog.as_ref().map(|c| c.get::<Overview>());
            agents
                .and_then(|all| all.owner(id.scope()))
                .map_or("Former teammate".to_owned(), |a| a.name.clone())
        };
        let copy = desk.copy(change);
        let mut shown = json!({
            "side": desk.side(self.app), "key": change.key,
            "from": name(change.from), "summary": change.summary,
            "outdated": change.outdated, "reading": desk.reading(),
            "deciding": desk.deciding(), "has_step": change.step.is_some(),
            "shown": self.preview,
            "ready": copy.is_some_and(|copy| {
                matches!(copy.drawn, Drawn::View(_)) && !change.outdated
            }),
        });
        if let [_, _, ..] = self.app.proposed.as_slice() {
            shown["others"] = self
                .app
                .proposed
                .iter()
                .map(|c| json!({"key": c.key, "from": name(c.from)}))
                .collect();
        }
        if desk.tried() {
            shown["tried"] = json!(true);
        }
        if let Some(error) = desk.error() {
            shown["error"] = json!(error);
        }
        if let Some(copy) = copy {
            self.capture_side(copy, &mut shown, slots);
        }
        view["change"] = shown;
    }

    fn capture_side(
        &self,
        copy: &Preview,
        shown: &mut Value,
        slots: &mut Vec<MountedNativeSlot>,
    ) {
        if let Drawn::Failed(error) = &copy.drawn {
            shown["failed"] = json!(error);
        }
        let desk = self.desk;
        match desk.side(self.app) {
            Side::Now | Side::New => {}
            Side::Tests => shown["tests"] = Desk::tests(copy),
            Side::Code => {
                let mut room = MAX_DIFF_BYTES;
                let files = copy.files.iter().map(|file| {
                    let open = desk.unfolded(&file.path);
                    let id = format!("native/app-change-{}", file.path);
                    let mut row = json!({
                        "path": file.path, "kind": file.kind, "added": file.added,
                        "removed": file.removed, "open": open,
                    });
                    if open && let Some(left) = room.checked_sub(file.diff.len())
                    {
                        room = left;
                        slots.push(MountedNativeSlot::keyed(
                            id.clone(),
                            NativeSlot::Diff {
                                dom_key: format!("app-change-{}", file.path),
                                label: format!("Changes in {}", file.path),
                                path: file.path.clone(),
                                unified: file.diff.clone(),
                                horizontal_scroll: true,
                            },
                        ));
                        row["slot"] = json!(id);
                    }
                    row
                });
                shown["files"] = files.collect();
            }
        }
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
            self.view.pages().iter().map(|p| &p.title).collect();
        let (forms, selected, full) = self.previous(host);
        let mut view = json!({
            "agent": self.agent.name, "title": self.view.title(),
            "token": self.token(selected.map(|i| &forms[i])), "pages": pages, "selected": self.ordinal,
            "body": self.body(), "can_restore": self.app.can_revert && !self.preview,
        });
        if self.preview {
            view["preview"] = json!(true);
        }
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
        if !self.app.proposed.is_empty() {
            self.capture_change(host, &mut view, &mut slots);
        }
        if self.desk.side(self.app) == Side::Now {
            let names: BTreeMap<_, _> = self
                .page
                .named_records()
                .map(|(record, title)| (record.as_str(), title))
                .collect();
            if !names.is_empty() {
                view["records"] = json!(names);
            }
            let pointed: Vec<_> = pointed(host, self.agent.id)
                .into_iter()
                .filter(|about| about.app == self.app.target.app)
                .map(|about| about.record)
                .collect();
            if !pointed.is_empty() {
                view["pointed"] = json!(pointed);
            }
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
                Event::Select(&self.view.page(page)?.title)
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

/// Carries out what the person does with a change. Returns false for an
/// action of the app itself.
fn review_change(
    open: &Open<'_>,
    action: &Action,
    newest: &Proposed,
    host: &mut dyn ClientActionHost,
) -> bool {
    let (agent, app) = (open.agent, open.app);
    let mut desk: Desk = host.local_ui(NAME, &desk_key(agent, app));
    let change = desk.change(app).unwrap_or(newest);
    let ask = match action {
        Action::ShowChange { side, key } => {
            let wanted =
                app.proposed.iter().find(|c| Some(&c.key) == key.as_ref());
            show_side(host, agent, app, wanted.unwrap_or(change), *side);
            return true;
        }
        Action::PublishChange => desk.publish(change),
        Action::DismissChange => desk.decide(Review::Dismiss),
        Action::ToggleFile { path } => {
            desk.toggle(path.clone());
            None
        }
        Action::ShowProposal => {
            if let Some(step) = &change.step {
                host.show_step(&step.run, &step.call);
            }
            return true;
        }
        Action::UpdateChange => {
            let text = format!(
                "The change \"{}\" to {} was proposed for an older version. \
                 Read it with app_review, bring it up to date with the app \
                 as it is now, test it and publish it.",
                change.key.as_str(),
                app.view.title(),
            );
            if let Ok(text) = ChatMessage::try_from(text) {
                let act = AgentAction::Say(text).for_agent(agent.id);
                host.emit_plugin_act(NAME, json!(act));
            }
            show_side(host, agent, app, change, Side::Now);
            host.show_session();
            return true;
        }
        _ => return false,
    };
    send_review(host, agent, app, &desk, change, ask);
    true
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
        let catalog = host.catalog_plugin_data(NAME)?;
        let mut desk = Desk::default();
        Some(Open::read(host, &catalog, &mut desk)?.capture(host))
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
        if kind == "agent_show_about" {
            show_about(payload, host);
            return true;
        }
        if kind != SURFACE && kind != EDIT {
            return false;
        }
        let Some(catalog) = host.catalog_plugin_data(NAME) else {
            return true;
        };
        let mut desk = Desk::default();
        let Some(mut open) = Open::read(host, &catalog, &mut desk) else {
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
        if let Some(change) = open.app.proposed.last()
            && review_change(&open, &action, change, host)
        {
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
            Action::Point { record } => {
                let named = open
                    .page
                    .named_records()
                    .find(|(id, _)| id.as_str() == record);
                if let Some((record, title)) = named {
                    point(
                        host,
                        open.agent.id,
                        About {
                            app: open.app.target.app.clone(),
                            page: open.page.title.clone(),
                            record: record.clone(),
                            title,
                        },
                    );
                    host.show_session();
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
        if open.preview && !matches!(action, Action::Select { .. }) {
            let key = desk_key(open.agent, open.app);
            let mut desk: Desk = host.local_ui(NAME, &key);
            desk.try_button();
            host.save_local_ui(NAME, &key, &desk);
            return true;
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
        if answer_desk(host, request, |desk| desk.receive(request, reply)) {
            return true;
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
        if answer_desk(host, event.request, |desk| desk.finish(event)) {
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
