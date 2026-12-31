//! App and owner chrome contributions drawn from active Luau plugins.

use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    NavEntry,
    OwnerId,
    Scope,
    points::{ComposerHint, IssueBook, SetupAt, SetupView},
    tree::Node,
};
use serde::Deserialize;
use serde_json::Value;

use super::{
    embed::{LUAU_OWNER, embed_page},
    pages::{entry_link, page_link},
};
use crate::{Overview, PluginOrigin};

#[derive(Deserialize)]
struct RawSetupStep {
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    at: SetupAt,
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

/// The step of first-run setup one of heiko's own plugins draws (ADR 0050,
/// gap E): `{ step, at, title, heading, detail, body }`, `at` one of
/// `model`, `forge` and `extension`. A person's
/// plugin draws none: setup runs before theirs load.
pub(super) fn setup_steps(overview: &Overview) -> Vec<SetupView> {
    overview
        .active()
        .filter_map(|entry| {
            let PluginOrigin::BuiltIn {
                setup: Some(setup), ..
            } = entry.origin
            else {
                return None;
            };
            let raw: RawSetupStep =
                serde_json::from_value(setup.clone()).ok()?;
            let plugin = entry.name;
            let body = embed_page(&raw.body, plugin, Scope::App);
            Some(SetupView {
                step: crate::interned(&format!(
                    "{plugin}/{}",
                    raw.step.unwrap_or_default()
                )),
                at: raw.at,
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
        .active()
        .filter_map(|entry| {
            let models = entry.app?.models.as_ref()?;
            (!models.is_null())
                .then(|| embed_page(models, entry.name, Scope::App))
        })
        .collect();
    (!sections.is_empty()).then(|| Node::stack(sections))
}

/// The active plugins' entries under the workspace with the id `owner`,
/// each opening its page there, with what it keeps of the owner: its
/// `nav`'s `detail`, never a mark that asks for attention (ADR 0075).
pub(super) fn owner_nav_entries<'a>(
    overview: &'a Overview,
    kept: Option<&'a crate::OwnerValues>,
    owner: OwnerId,
) -> impl Iterator<Item = NavEntry> + 'a {
    overview.active().filter_map(move |entry| {
        let nav = entry.declaration.owner_nav.as_ref()?;
        if owner == OwnerId::Personal && entry.name == crate::names::SKILLS {
            return Some(nav_entry(
                nav,
                entry_link(entry.name),
                entry.app.map(|app| &app.value),
            ));
        }
        let to = page_link(entry.name, &nav.page, Scope::Owner(owner));
        Some(nav_entry(nav, to, kept.and_then(|v| v.0.get(entry.name))))
    })
}

fn nav_entry<P>(
    nav: &crate::Nav<P>,
    to: heiko_ui_plugin::Link,
    data: Option<&Value>,
) -> NavEntry {
    let mut item = NavEntry::new(
        nav.label.clone(),
        Icon::named(&nav.icon).unwrap_or(Icon::Plug),
        to,
    );
    item.detail = nav_detail(data);
    item
}

/// A suggestion for the selected owner’s empty composer.
pub(super) fn composer_hint(
    overview: &Overview,
    kept: Option<&crate::OwnerValues>,
) -> Option<ComposerHint> {
    overview.active().find_map(|entry| {
        let composer = kept?.0.get(entry.name)?.get("composer")?;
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

/// Read the first active tracker for this owner. Scope all mutations
/// to that plugin before handing the book to the board.
pub(super) fn issue_book(
    overview: &Overview,
    kept: Option<&crate::OwnerValues>,
) -> Option<IssueBook> {
    overview.active().find_map(|entry| {
        let issues = &kept?.0.get(entry.name)?["issues"];
        let mut book = crate::issue_book::parse(issues)?;
        let own = |action: &mut String| {
            if !action.is_empty() {
                *action = format!("{LUAU_OWNER}{}/{action}", entry.name);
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
        Some(book)
    })
}

/// Waiting notification groups from active plugins' `app.waiting` (`WAITING`).
pub(super) fn app_waiting(
    overview: &Overview,
) -> Option<heiko_ui_plugin::Waiting> {
    let mut groups = Vec::new();
    for entry in overview.active() {
        let Some(app) = entry.app else {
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
                group.to = group.to.from(entry.name);
                group
            }));
        }
    }
    (!groups.is_empty()).then_some(heiko_ui_plugin::Waiting { groups })
}

/// App-backed run status badge for a run of the workspace with the id
/// `owner`, from active plugins' `app.run_status[owner]`
/// (`{ name?, state, tone? }`, ADR 0071).
pub(super) fn app_run_status<'a>(
    overview: &'a Overview,
    owner: OwnerId,
) -> impl Iterator<Item = heiko_ui_plugin::PluginStatus> + 'a {
    let key = owner.to_string();
    overview.active().filter_map(move |entry| {
        let app = entry.app?;
        let status = app
            .value
            .get("run_status")?
            .get(&key)
            .filter(|v| !v.is_null())?;
        let raw: RawRunStatus = serde_json::from_value(status.clone()).ok()?;
        let name = raw.name.unwrap_or_else(|| entry.name.to_owned());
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
    overview.active().filter_map(|entry| {
        let nav = entry.declaration.nav.as_ref()?;
        let to = match &nav.page {
            Some(page) => page_link(entry.name, page, Scope::App),
            None => entry_link(entry.name),
        };
        Some(nav_entry(nav, to, entry.app.map(|app| &app.value)))
    })
}
