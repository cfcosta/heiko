//! Legacy `PAGE_PARAM` routing adapter and Luau-drawn app/project pages.

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ENTRY,
    Link,
    ViewCx,
    tree::{Node, draft_key},
};
use serde_json::{Value, json};

use super::{
    LuauPluginsUi,
    PAGE,
    embed::{LUAU_APP, PAGE_PARAM, PROJECT_PARAM, embed_as},
};
use crate::Act;

/// Legacy `PAGE_PARAM` routing adapter and Luau-drawn app/project pages.
pub(super) fn page(view: &mut ViewCx<'_, LuauPluginsUi>) -> Node {
    if let (Some(entry), Some(page)) = (
        view.entry().map(str::to_owned),
        view.params.get(PAGE_PARAM).cloned(),
    ) {
        return match view.params.get(PROJECT_PARAM) {
            Some(project) => match project.parse() {
                Ok(owner) => owner_page(&entry, &page, owner, view),
                Err(_) => Node::empty(),
            },
            None => app_page(&entry, &page, view),
        };
    }
    if let Some(entry) = view.entry()
        && let Some(page) = view
            .data
            .plugins
            .iter()
            .find(|plugin| plugin.name == entry)
            .and_then(|plugin| plugin.app())
            .and_then(|app| app.page.as_ref())
    {
        return embed_as(page, entry, LUAU_APP);
    }
    Node::empty()
}

fn fetched_page(
    prefix: &str,
    plugin: &str,
    page: &str,
    kept: String,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let params = view.params.clone();
    // Whether a decider key is saved, as the page's `ctx.run.decide`.
    let decide = heiko_decide::keyed(view);
    let drafts = page_drafts(plugin, view);
    Node::Fetched {
        key: format!(
            "{prefix}/{plugin}/{}/{kept}/{decide}/{}",
            json!(params),
            json!(drafts)
        ),
        fetch: json!(Act::Page {
            plugin: plugin.to_owned(),
            page: page.to_owned(),
            params,
            decide,
            drafts,
        }),
    }
}

/// `plugin`'s page `page` of the project with the id `project`, drawn
/// by its host half: fetched again whenever what it keeps of the project
/// changes.
fn owner_page(
    plugin: &str,
    page: &str,
    owner: heiko_ui_plugin::OwnerId,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let kept = view
        .owner_data(owner)
        .and_then(|values| values.0.get(plugin))
        .map(Value::to_string)
        .unwrap_or_default();
    fetched_page("luau-project-page", plugin, page, kept, view)
}

/// `plugin`'s page `page` of the app (ADR 0050, gap L), drawn by its host
/// half: fetched again whenever what its `app` keeps changes.
fn app_page(
    plugin: &str,
    page: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let kept = view
        .data
        .plugins
        .iter()
        .find(|entry| entry.name == plugin)
        .and_then(|entry| entry.app())
        .map(|app| app.value.to_string())
        .unwrap_or_default();
    fetched_page("luau-app-page", plugin, page, kept, view)
}

/// What the inputs `plugin`'s `drafts` names hold, by id: its pages are
/// drawn again as they change, and its run actions read them.
pub(super) fn page_drafts(
    plugin: &str,
    view: &ViewCx<'_, LuauPluginsUi>,
) -> BTreeMap<String, String> {
    let Some(declaration) = view
        .data
        .plugins
        .iter()
        .find(|entry| entry.name == plugin)
        .and_then(|entry| entry.declaration())
    else {
        return BTreeMap::new();
    };
    declaration
        .drafts
        .iter()
        .filter_map(|id| {
            let said = view
                .ui_value(&draft_key(&format!("{plugin}/{id}")))?
                .as_str()?
                .to_owned();
            (!said.is_empty()).then(|| (id.clone(), said))
        })
        .collect()
}

/// The link to `entry`'s own page.
/// The page of `entry`, one of the Luau plugins: its card, or the page it
/// draws of the app.
pub fn entry_link(entry: &str) -> Link {
    Link::page(PAGE).param(ENTRY, entry)
}

/// The link to `plugin`'s page `page` of the app (ADR 0050, gap L).
pub fn app_page_link(plugin: &str, page: &str) -> Link {
    page_link(plugin, page, None, BTreeMap::new())
}

/// The link to `plugin`'s page `page` of the project with the id
/// `project`.
pub fn project_page_link(plugin: &str, page: &str, project: &str) -> Link {
    page_link(plugin, page, Some(project), BTreeMap::new())
}

/// Routing is fixed by the contribution. Only page-local data comes
/// from its parameter bag.
pub(super) fn page_link(
    plugin: &str,
    page: &str,
    owner: Option<&str>,
    mut params: BTreeMap<String, String>,
) -> Link {
    params.retain(|key, _| {
        !matches!(
            key.as_str(),
            ENTRY | PAGE_PARAM | PROJECT_PARAM | heiko_ui_plugin::SCOPE
        )
    });
    let mut link = entry_link(plugin).param(PAGE_PARAM, page);
    if let Some(owner) = owner {
        link = link.param(PROJECT_PARAM, owner);
    }
    link.params.append(&mut params);
    link
}

/// Small print in mono.
pub(super) fn small(text: impl Into<String>) -> Node {
    Node::mono(text)
}
