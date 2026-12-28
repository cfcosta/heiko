//! App and project chrome contributions drawn from active Luau plugins.

use heiko_agent::tool::RunId;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    NavEntry,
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
    tree::Node,
};
use serde_json::Value;

use super::{
    embed::{LUAU_APP, LUAU_PROJECT, embed_app, embed_as, embed_project},
    pages::{app_page_link, entry_link, project_page_link},
};
use crate::{EntryState, Overview, PluginOrigin};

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
            if setup.is_null() {
                return None;
            }
            let plugin = entry.name.as_str();
            let text =
                |key: &str| setup[key].as_str().unwrap_or_default().to_owned();
            let at = match setup["at"].as_str() {
                Some("model") => SetupAt::Model,
                Some("before_repositories") => SetupAt::BeforeRepositories,
                _ => SetupAt::AfterRepositories,
            };
            let body = embed_as(&setup["body"], plugin, LUAU_APP);
            Some(SetupView {
                step: crate::interned(&format!("{plugin}/{}", text("step"))),
                at,
                title: text("title"),
                tab: setup["tab"].as_str().map(str::to_owned),
                heading: text("heading"),
                detail: text("detail"),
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
            (!models.is_null()).then(|| embed_as(models, &entry.name, LUAU_APP))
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
    project: &'a str,
) -> impl Iterator<Item = NavEntry> + 'a {
    overview.plugins.iter().filter_map(move |entry| {
        let EntryState::Active { declaration, .. } = &entry.state else {
            return None;
        };
        let nav = declaration.project_nav.as_ref()?;
        let icon = Icon::named(&nav.icon).unwrap_or(Icon::Plug);
        let said = kept
            .and_then(|values| values.0.get(&entry.name))
            .map(|value| &value["nav"]);
        let mut item = NavEntry::new(
            nav.label.clone(),
            icon,
            project_page_link(&entry.name, &nav.page, project),
        );
        item.detail = said
            .and_then(|nav| nav["detail"].as_str())
            .map(str::to_owned);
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
        let composer = &kept?.0.get(&entry.name)?["composer"];
        let text = |key: &str| {
            composer[key]
                .as_str()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        Some(ComposerHint {
            placeholder: text("placeholder")?,
            prompt: text("prompt")?,
        })
    })
}

/// Each package contributes the notices it keeps for this owner and
/// the notices it keeps for the app. Both use package-local item IDs.
pub(super) fn inbox_items(
    overview: &Overview,
    kept: Option<&crate::ProjectValues>,
    project: &str,
) -> Vec<InboxItem> {
    let mut notices = Vec::new();
    for entry in &overview.plugins {
        let EntryState::Active { app, .. } = &entry.state else {
            continue;
        };
        let local = kept.and_then(|kept| kept.0.get(&entry.name));
        let global = app.as_ref().map(|app| &app.value);
        for (scope, value) in [(Some(project), local), (None, global)] {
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

fn inbox_item(
    plugin: &str,
    item: &Value,
    project: Option<&str>,
) -> Option<InboxItem> {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let some = |value: &Value| {
        value
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let mark = match project {
        Some(_) => LUAU_PROJECT,
        None => LUAU_APP,
    };
    let id = some(&item["id"])?;
    let title = some(&item["title"])?;
    let drawn_with = match (item["status"].as_str(), item["icon"].as_str()) {
        (Some(status), _) => InboxMark::Status(
            serde_json::from_value(Value::String(status.to_owned())).ok()?,
        ),
        (None, Some(icon)) => InboxMark::Icon(Icon::named(icon)?),
        (None, None) => InboxMark::default(),
    };
    let actions = item["actions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|action| {
            Some(InboxAction {
                label: some(&action["label"])?,
                action: format!("{mark}{plugin}/{}", some(&action["action"])?),
                args: action["args"].clone(),
                primary: action["primary"].as_bool().unwrap_or(false),
                said: text(&action["said"]),
            })
        })
        .collect();
    let open = item["open"].as_object().and_then(|open| {
        let page = open.get("page")?.as_str()?;
        let mut link = match project {
            Some(project) => project_page_link(plugin, page, project),
            None => app_page_link(plugin, page),
        };
        let params = open.get("params").and_then(Value::as_object);
        for (name, value) in params.into_iter().flatten() {
            if let Some(value) = value.as_str() {
                link = link.param(name, value);
            }
        }
        Some(InboxOpen {
            label: open.get("label")?.as_str()?.to_owned(),
            link,
        })
    });
    Some(InboxItem {
        // The bridge is one provider for every package. Package names
        // are single path components, while the final id is opaque.
        id: match project {
            Some(_) => format!("owner/{plugin}/{id}"),
            None => format!("app/{plugin}/{id}"),
        },
        mark: drawn_with,
        title,
        line: text(&item["line"]),
        at: item["at"].as_i64(),
        run: some(&item["run"]).map(|run| RunId(run.into())),
        issue: some(&item["issue"]),
        detail: match (&item["detail"], project) {
            (Value::Null, _) => Node::empty(),
            (detail, Some(project)) => embed_project(detail, plugin, project),
            (detail, None) => embed_app(detail, plugin),
        },
        prompt: text(&item["prompt"]),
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
    project: &str,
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
                let page = view["page"].as_str()?;
                let mut link = project_page_link(&entry.name, page, project);
                let params = view["params"].as_object();
                for (name, value) in params.into_iter().flatten() {
                    if let Some(value) = value.as_str() {
                        link = link.param(name, value);
                    }
                }
                Some(IssueView {
                    label: view["label"].as_str()?.to_owned(),
                    link,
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
    project: &'a str,
) -> impl Iterator<Item = heiko_ui_plugin::PluginStatus> + 'a {
    overview.plugins.iter().filter_map(move |entry| {
        let EntryState::Active { app: Some(app), .. } = &entry.state else {
            return None;
        };
        let status = app
            .value
            .get("run_status")?
            .get(project)
            .filter(|v| !v.is_null())?;
        let state = status.get("state")?.as_str()?.to_owned();
        let name = status
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&entry.name)
            .to_owned();
        let tone = status.get("tone").and_then(Value::as_str).map_or(
            heiko_ui_data::theme::Tone::Quiet,
            heiko_ui_data::theme::Tone::from_luau_name,
        );
        Some(heiko_ui_plugin::PluginStatus { name, state, tone })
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
            Some(page) => app_page_link(&entry.name, page),
            None => entry_link(&entry.name),
        };
        let mut item = NavEntry::new(nav.label.clone(), icon, to);
        // What its `app` keeps says the entry's detail.
        let said = app.as_ref().map(|app| &app.value["nav"]);
        item.detail = said
            .and_then(|nav| nav["detail"].as_str())
            .map(str::to_owned);
        Some(item)
    })
}
