//! App and project chrome contributions drawn from active Luau plugins.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    NavEntry,
    OwnerId,
    Scope,
    points::{
        ComposerHint,
        InboxAction,
        InboxItem,
        InboxMark,
        InboxOpen,
        IssueBook,
        IssueView,
        SetupAt,
        SetupView,
    },
    tree::{Node, State as TreeState},
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    embed::{LUAU_PROJECT, embed_page, prefix},
    pages::{PageParams, entry_link, page_link},
};
use crate::{EntryState, Overview, PluginOrigin};

#[derive(Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum RawSetupAt {
    Model,
    BeforeRepositories,
    #[default]
    #[serde(other)]
    AfterRepositories,
}

impl From<RawSetupAt> for SetupAt {
    fn from(at: RawSetupAt) -> Self {
        match at {
            RawSetupAt::Model => Self::Model,
            RawSetupAt::BeforeRepositories => Self::BeforeRepositories,
            RawSetupAt::AfterRepositories => Self::AfterRepositories,
        }
    }
}

#[derive(Deserialize)]
struct RawSetupStep {
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    at: Option<RawSetupAt>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    tab: Option<String>,
    #[serde(default)]
    heading: Option<String>,
    #[serde(default)]
    detail: Option<String>,
    #[serde(default)]
    body: Value,
}

#[derive(Deserialize)]
struct RawNav {
    #[serde(default)]
    detail: Option<String>,
}

#[derive(Deserialize)]
struct RawComposerHint {
    placeholder: String,
    prompt: String,
}

#[derive(Deserialize)]
struct RawLinkTarget {
    page: String,
    #[serde(default)]
    params: Option<BTreeMap<String, Value>>,
}

#[derive(Deserialize)]
struct RawLabeledLink {
    label: String,
    #[serde(flatten)]
    target: RawLinkTarget,
}

#[derive(Deserialize)]
struct RawInboxAction {
    label: String,
    action: String,
    #[serde(default)]
    args: Value,
    #[serde(default)]
    primary: Option<bool>,
    #[serde(default)]
    said: Option<String>,
}

#[derive(Deserialize)]
struct RawInboxItem {
    id: String,
    title: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    icon: Option<String>,
    #[serde(default)]
    line: Option<String>,
    #[serde(default)]
    at: Option<i64>,
    #[serde(default)]
    run: Option<String>,
    #[serde(default)]
    issue: Option<String>,
    #[serde(default)]
    detail: Value,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    actions: Option<Vec<Value>>,
    #[serde(default)]
    open: Option<Value>,
}

#[derive(Deserialize)]
struct RawRunStatus {
    state: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tone: Option<String>,
}

fn nav_detail(value: Option<&Value>) -> Option<String> {
    let nav = value?.get("nav")?;
    serde_json::from_value::<RawNav>(nav.clone()).ok()?.detail
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|text| !text.is_empty())
}

/// The step of first-run setup one of heiko's own plugins draws (ADR 0050,
/// gap E): `{ step, at, title, heading, detail, body }`, `at` one of
/// `model`, `before_repositories` and `after_repositories`. A person's
/// plugin draws none: setup runs before theirs load.
pub(super) fn setup_steps(overview: &Overview) -> Vec<SetupView> {
    overview
        .plugins
        .iter()
        .filter_map(|entry| {
            let EntryState::Active {
                origin:
                    PluginOrigin::BuiltIn {
                        setup: Some(setup), ..
                    },
                ..
            } = &entry.state
            else {
                return None;
            };
            let raw: RawSetupStep =
                serde_json::from_value(setup.clone()).ok()?;
            let plugin = entry.name.as_str();
            let body = embed_page(&raw.body, plugin, Scope::App);
            Some(SetupView {
                step: crate::interned(&format!(
                    "{plugin}/{}",
                    raw.step.unwrap_or_default()
                )),
                at: raw.at.unwrap_or_default().into(),
                title: raw.title.unwrap_or_default(),
                tab: raw.tab,
                heading: raw.heading.unwrap_or_default(),
                detail: raw.detail.unwrap_or_default(),
                body,
                required: false,
                link: None,
                disabled: None,
            })
        })
        .collect()
}

#[cfg(test)]
pub(super) fn setup_step(overview: &Overview, nth: usize) -> Option<SetupView> {
    setup_steps(overview).into_iter().nth(nth)
}

/// The sections of the Models screen the Luau plugins draw of what their
/// `app` keeps.
pub(super) fn models_section(overview: &Overview) -> Option<Node> {
    let sections: Vec<Node> = overview
        .plugins
        .iter()
        .filter_map(|entry| {
            let EntryState::Active { app: Some(app), .. } = &entry.state else {
                return None;
            };
            let models = app.models.as_ref()?;
            (!models.is_null())
                .then(|| embed_page(models, &entry.name, Scope::App))
        })
        .collect();
    (!sections.is_empty()).then(|| Node::stack(sections))
}

/// The active plugins' entries under the project with the id `project`,
/// each opening its page there, with what it keeps of the project: its
/// `nav`'s `detail`. What of it waits on the person is an item of its
/// `inbox` ([`inbox_items`]), never a mark on its row (ADR 0075).
pub(super) fn project_nav_entries<'a>(
    overview: &'a Overview,
    kept: Option<&'a crate::ProjectValues>,
    owner: OwnerId,
) -> impl Iterator<Item = NavEntry> + 'a {
    overview.plugins.iter().filter_map(move |entry| {
        let EntryState::Active { declaration, .. } = &entry.state else {
            return None;
        };
        let nav = declaration.project_nav.as_ref()?;
        let icon = Icon::named(&nav.icon).unwrap_or(Icon::Plug);
        let mut item = NavEntry::new(
            nav.label.clone(),
            icon,
            page_link(&entry.name, &nav.page, Scope::Owner(owner)),
        );
        item.detail =
            nav_detail(kept.and_then(|values| values.0.get(&entry.name)));
        Some(item)
    })
}

/// What the active plugins list on Home of a project, of what each
/// keeps of it: its `project_data`'s `home`, `{ title, meta, rows }`, each
/// row `{ id, title, detail }` with what clicking it does: `write`, the
/// words it puts in the new run's composer, or `action` and `args`, one
/// of the plugin's actions carried out in the project. A list with
/// no rows is left out.
/// The first active plugin's `composer` of a project, from its
/// `project_data`: `{ placeholder, prompt }`, both text and neither empty.
pub(super) fn composer_hint(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
) -> Option<ComposerHint> {
    overview.plugins.iter().find_map(|entry| {
        let EntryState::Active { .. } = &entry.state else {
            return None;
        };
        let composer = kept?.0.get(&entry.name)?.get("composer")?;
        let raw: RawComposerHint =
            serde_json::from_value(composer.clone()).ok()?;
        let placeholder = raw.placeholder.trim();
        let prompt = raw.prompt.trim();
        (!placeholder.is_empty() && !prompt.is_empty()).then(|| ComposerHint {
            placeholder: placeholder.to_owned(),
            prompt: prompt.to_owned(),
        })
    })
}

/// Each package contributes the notices it keeps for this owner and
/// the notices it keeps for the app. Both use package-local item IDs.
pub(super) fn inbox_items(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
    owner: OwnerId,
) -> Vec<InboxItem> {
    let mut notices = Vec::new();
    for entry in &overview.plugins {
        let EntryState::Active { app, .. } = &entry.state else {
            continue;
        };
        let local = kept.and_then(|kept| kept.0.get(&entry.name));
        let global = app.as_ref().map(|app| &app.value);
        for (scope, value) in
            [(Scope::Owner(owner), local), (Scope::App, global)]
        {
            if let Some(items) = value.and_then(|v| v["inbox"].as_array()) {
                notices.extend(
                    items.iter().filter_map(|item| {
                        inbox_item(&entry.name, item, scope)
                    }),
                );
            }
        }
    }
    notices
}

fn contributed_link(
    plugin: &str,
    scope: Scope,
    target: RawLinkTarget,
) -> heiko_ui_plugin::Link {
    let params: BTreeMap<String, String> = target
        .params
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(key, value)| match value {
            Value::String(text) => Some((key, text)),
            _ => None,
        })
        .collect();
    PageParams::from(params).link(plugin, &target.page, scope)
}

fn inbox_item(plugin: &str, item: &Value, scope: Scope) -> Option<InboxItem> {
    let raw: RawInboxItem = serde_json::from_value(item.clone()).ok()?;
    let mark = prefix(scope);
    let id = non_empty(Some(raw.id))?;
    let title = non_empty(Some(raw.title))?;
    let drawn_with = match (raw.status, raw.icon) {
        (Some(status), _) => InboxMark::Status(
            serde_json::from_value::<TreeState>(Value::String(status)).ok()?,
        ),
        (None, Some(icon)) => InboxMark::Icon(Icon::named(&icon)?),
        (None, None) => InboxMark::default(),
    };
    let actions = raw
        .actions
        .into_iter()
        .flatten()
        .filter_map(|action| {
            let action: RawInboxAction = serde_json::from_value(action).ok()?;
            let label = non_empty(Some(action.label))?;
            let name = non_empty(Some(action.action))?;
            Some(InboxAction {
                label,
                action: format!("{mark}{plugin}/{name}"),
                args: action.args,
                primary: action.primary.unwrap_or(false),
                said: action.said.unwrap_or_default(),
            })
        })
        .collect();
    let open = raw.open.and_then(|open| {
        let open: RawLabeledLink = serde_json::from_value(open).ok()?;
        Some(InboxOpen {
            label: open.label,
            link: contributed_link(plugin, scope, open.target),
        })
    });
    Some(InboxItem {
        // The bridge is one provider for every package. Package names
        // are single path components, while the final id is opaque.
        id: match scope {
            Scope::Owner(_) => format!("owner/{plugin}/{id}"),
            Scope::App => format!("app/{plugin}/{id}"),
        },
        mark: drawn_with,
        title,
        line: raw.line.unwrap_or_default(),
        at: raw.at,
        run: non_empty(raw.run).map(|run| RunId(run.into())),
        issue: non_empty(raw.issue),
        detail: match &raw.detail {
            Value::Null => Node::empty(),
            detail => embed_page(detail, plugin, scope),
        },
        prompt: raw.prompt.unwrap_or_default(),
        actions,
        open,
    })
}

/// The issues of the project with the id `project` (ADR 0075), from the
/// first active plugin whose `project_data` keeps an `issues` table
/// there: `{ columns, issues, moves, filters, views, save, edit }`, as
/// [`IssueBook`] names them. An action it names (`save`, `edit`, a move's
/// `confirm.action` and `refuse.action`, an issue's `triage` answers) is
/// one of the plugin's own,
/// carried out in the project; a view is `{ label, page, params }`, one
/// of its pages of the project. A table that does not read as a book
/// gives none.
pub(super) fn issue_book(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
    owner: OwnerId,
) -> Option<IssueBook> {
    overview.plugins.iter().find_map(|entry| {
        let EntryState::Active { .. } = &entry.state else {
            return None;
        };
        let issues = &kept?.0.get(&entry.name)?["issues"];
        let (mut book, views) = crate::issue_book::parse(issues)?;
        let own = |action: &mut String| {
            if !action.is_empty() {
                *action = format!("{LUAU_PROJECT}{}/{action}", entry.name);
            }
        };
        if let Some(save) = &mut book.save {
            own(save);
        }
        if let Some(link_github) = &mut book.link_github {
            own(link_github);
        }
        if let Some(edit) = &mut book.edit {
            own(edit);
        }
        for issue in &mut book.issues {
            for answer in &mut issue.triage {
                own(&mut answer.action);
            }
        }
        for proposed in &mut book.moves {
            own(&mut proposed.confirm.action);
            own(&mut proposed.refuse.action);
        }
        book.views = views
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|view| {
                let view: RawLabeledLink =
                    serde_json::from_value(view.clone()).ok()?;
                Some(IssueView {
                    label: view.label,
                    link: contributed_link(
                        &entry.name,
                        Scope::Owner(owner),
                        view.target,
                    ),
                })
            })
            .collect();
        Some(book)
    })
}

/// Waiting notification groups from active plugins' `app.waiting` (`WAITING`).
pub(super) fn app_waiting(
    overview: &Overview,
) -> Option<heiko_ui_plugin::Waiting> {
    let mut groups = Vec::new();
    for entry in &overview.plugins {
        let EntryState::Active { app: Some(app), .. } = &entry.state else {
            continue;
        };
        let Some(waiting) = app.value.get("waiting").filter(|v| !v.is_null())
        else {
            continue;
        };
        if let Ok(parsed) =
            serde_json::from_value::<heiko_ui_plugin::Waiting>(waiting.clone())
        {
            groups.extend(parsed.groups.into_iter().map(|mut group| {
                group.to = group.to.from(&entry.name);
                group
            }));
        }
    }
    (!groups.is_empty()).then_some(heiko_ui_plugin::Waiting { groups })
}

/// App-backed run status badge for a run of the project with the id
/// `project`, from active plugins' `app.run_status[project]`
/// (`{ name?, state, tone? }`, ADR 0071).
pub(super) fn app_run_status<'a>(
    overview: &'a Overview,
    owner: OwnerId,
) -> impl Iterator<Item = heiko_ui_plugin::PluginStatus> + 'a {
    let key = owner.to_string();
    overview.plugins.iter().filter_map(move |entry| {
        let EntryState::Active { app: Some(app), .. } = &entry.state else {
            return None;
        };
        let status = app
            .value
            .get("run_status")?
            .get(&key)
            .filter(|v| !v.is_null())?;
        let raw: RawRunStatus = serde_json::from_value(status.clone()).ok()?;
        let name = raw.name.unwrap_or_else(|| entry.name.clone());
        let tone = raw.tone.as_deref().map_or(
            heiko_ui_data::theme::Tone::Quiet,
            heiko_ui_data::theme::Tone::from_luau_name,
        );
        Some(heiko_ui_plugin::PluginStatus {
            name,
            state: raw.state,
            tone,
        })
    })
}

/// The active plugins' sidebar entries, by name, each opening its page.
pub(super) fn nav_entries(
    overview: &Overview,
) -> impl Iterator<Item = NavEntry> + '_ {
    overview.plugins.iter().filter_map(|entry| {
        let EntryState::Active {
            declaration, app, ..
        } = &entry.state
        else {
            return None;
        };
        let nav = declaration.nav.as_ref()?;
        let icon = Icon::named(&nav.icon).unwrap_or(Icon::Plug);
        // Its page of the app, when it names one; else its card's.
        let to = match &nav.page {
            Some(page) => page_link(&entry.name, page, Scope::App),
            None => entry_link(&entry.name),
        };
        let mut item = NavEntry::new(nav.label.clone(), icon, to);
        // What its `app` keeps says the entry's detail.
        item.detail = nav_detail(app.as_ref().map(|app| &app.value));
        Some(item)
    })
}
