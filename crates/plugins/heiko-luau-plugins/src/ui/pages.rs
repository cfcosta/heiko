//! Routing data is fixed before a package receives any page inputs.
use std::collections::BTreeMap;

use heiko_ui_plugin::{
    ENTRY,
    Link,
    Scope,
    ViewCx,
    client_surface::canonical_digest,
    tree::{Node, draft_key},
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{
    LuauPluginsUi,
    PAGE,
    embed::{LUAU_APP, PAGE_PARAM, PROJECT_PARAM, embed_as},
};
use crate::Fetch;

/// Package-specific fields. Routing and editor state come from the host.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "BTreeMap<String,String>")]
pub struct PageParams(BTreeMap<String, String>);

impl From<BTreeMap<String, String>> for PageParams {
    fn from(mut fields: BTreeMap<String, String>) -> Self {
        fields.retain(|key, _| {
            !matches!(
                key.as_str(),
                ENTRY
                    | PAGE_PARAM
                    | PROJECT_PARAM
                    | heiko_ui_plugin::SCOPE
                    | "drafts"
            )
        });
        Self(fields)
    }
}

impl PageParams {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
}

pub(super) fn page(view: &mut ViewCx<'_, LuauPluginsUi>) -> Node {
    let Some(entry) = view.entry() else {
        return Node::empty();
    };
    let app = view
        .data
        .plugins
        .iter()
        .find(|p| p.name == entry)
        .and_then(|p| p.app());
    let Some(page) = view.params.get(PAGE_PARAM) else {
        return app
            .and_then(|app| app.page.as_ref())
            .map_or_else(Node::empty, |tree| embed_as(tree, entry, LUAU_APP));
    };
    let (scope, kept) = match view.params.get(PROJECT_PARAM) {
        Some(raw) => {
            let Ok(owner) = raw.parse() else {
                return Node::empty();
            };
            (
                Scope::Owner(owner),
                view.owner_data(owner).and_then(|v| v.0.get(entry)),
            )
        }
        None => (Scope::App, app.map(|app| &app.value)),
    };
    let fetch = json!(Fetch::Page {
        plugin: entry.to_owned(),
        page: page.clone(),
        scope,
        params: view.params.clone().into(),
        decide: heiko_decide::keyed(view),
        drafts: page_drafts(entry, view),
    });
    Node::Fetched {
        key: canonical_digest((&fetch, kept)),
        fetch,
    }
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
    params: BTreeMap<String, String>,
) -> Link {
    let mut params = PageParams::from(params);
    let mut link = entry_link(plugin).param(PAGE_PARAM, page);
    if let Some(owner) = owner {
        link = link.param(PROJECT_PARAM, owner);
    }
    link.params.append(&mut params.0);
    link
}

/// Small print in mono.
pub(super) fn small(text: impl Into<String>) -> Node {
    Node::mono(text)
}
