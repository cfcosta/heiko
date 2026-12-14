//! Legacy `PAGE_PARAM` routing adapter and Luau-drawn app/project pages.

use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ENTRY,
    Link,
    ViewCx,
    tree::{Node, State, draft_key},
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
        return match view.params.get(PROJECT_PARAM).cloned() {
            Some(project) => project_page(&entry, &page, &project, view),
            None => app_page(&entry, &page, view),
        };
    }
    if let Some(entry) = view.entry()
        && let Some(page) = view
            .data
            .plugins
            .iter()
            .find(|plugin| plugin.name == entry)
            .and_then(|plugin| plugin.app.as_ref())
            .and_then(|app| app.page.as_ref())
    {
        return embed_as(page, entry, LUAU_APP);
    }
    Node::Empty {
        text: String::new(),
    }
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
fn project_page(
    plugin: &str,
    page: &str,
    project: &str,
    view: &mut ViewCx<'_, LuauPluginsUi>,
) -> Node {
    let kept = view
        .project(project)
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
        .and_then(|entry| entry.app.as_ref())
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
        .and_then(|entry| entry.declaration.as_ref())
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
    entry_link(plugin).param(PAGE_PARAM, page)
}

/// The link to `plugin`'s page `page` of the project with the id
/// `project`.
pub fn project_page_link(plugin: &str, page: &str, project: &str) -> Link {
    entry_link(plugin)
        .param(PAGE_PARAM, page)
        .param(PROJECT_PARAM, project)
}

/// A state's icon.
pub(super) fn status(state: State) -> Node {
    Node::Status {
        state,
        count: None,
        label: None,
    }
}

/// Small print in mono.
pub(super) fn small(text: impl Into<String>) -> Node {
    Node::quiet_mono(text)
}
