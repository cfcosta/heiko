//! Direct-bridge `window.state` projections for the Run, Transcript,
//! Inspector, and Composer screens (Wave B7).
//!
//! Self-contained relative to legacy `heiko-ui-client::<screen>` and
//! `luau_root::<screen>` modules so Wave C can delete them cleanly.

mod chrome;
mod composer;
pub(crate) mod media_store;
mod transcript;

use std::collections::BTreeSet;

use heiko_agent::tool::RunId;
use heiko_crdt::canonical;
use heiko_ui_plugin::{
    CommandsAt,
    PluginValue,
    points::{self, AtRun},
    tree::Node,
    wire::{Built, Layout, View as WireView, ViewKey},
};
use heiko_ui_state::{
    models::{Effort, ModelChoice},
    plugins::registry,
    view::{Ending, Item, RunView},
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Map, Value};

use super::super::{
    canonical_digest as digest,
    display_capped as capped,
    phone_layout,
};
use crate::{ComposerImage, RuneShellState};

pub(crate) const TRANSCRIPT_LIST_KEY: &str = "run-transcript";
pub(crate) const COMPOSER_INPUT_KEY: &str = "composer-input";
pub(crate) const DETAILS_SECTION: &str = "details";
pub(crate) const MAX_INSPECTOR_PANELS: usize = 8;

const COMPOSER_EFFORTS: [Effort; 4] =
    [Effort::Low, Effort::Medium, Effort::High, Effort::Max];

/// Populates all Run, Transcript, Inspector, and Composer keys on
/// `window.state`.
pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    viewport: (f32, f32),
) {
    let compact = phone_layout(state);
    let allows_inspector = !state.phone_preview
        && crate::ShellLayout::from_width(viewport.0).allows_inspector();

    let mut domain = Map::new();
    chrome::insert(&mut domain, state);
    transcript::insert(&mut domain, state, allows_inspector);
    composer::insert(&mut domain, state, compact);
    for (k, mut v) in domain {
        strip_nulls(&mut v);
        map.insert(k, v);
    }
}

/// Recursively removes `Value::Null` entries from JSON objects so optional
/// fields arrive in Luau as `nil` rather than `mlua::null` userdata.
fn strip_nulls(value: &mut Value) {
    match value {
        Value::Object(obj) => {
            obj.retain(|_, v| !v.is_null());
            for v in obj.values_mut() {
                strip_nulls(v);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                strip_nulls(v);
            }
        }
        _ => {}
    }
}

pub(crate) fn logical_item_id(run_id: &RunId, item: &Item) -> String {
    let encoded =
        canonical::encode(item).expect("transcript Item encodes to CBOR");
    let mut payload = Vec::with_capacity(run_id.0.len() + 1 + encoded.len());
    payload.extend_from_slice(run_id.0.as_bytes());
    payload.push(0);
    payload.extend_from_slice(&encoded);
    let hash = canonical::blake3_hash(&payload);
    let hex = canonical::hex_encode(&hash);
    format!("item:{}", &hex[..16])
}

pub(crate) fn unique_item_id(
    base: String,
    seen: &mut BTreeSet<String>,
) -> String {
    if seen.insert(base.clone()) {
        return base;
    }
    let mut suffix = 1usize;
    loop {
        let candidate = format!("{base}:dup{suffix}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Returns `true` only for safe external URL schemes (`https://`, `http://`,
/// `mailto:`) without ASCII control characters.
pub(crate) fn is_permitted_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return false;
    }
    let Some((scheme, rest)) = trimmed.split_once(':') else {
        return false;
    };
    match scheme.to_ascii_lowercase().as_str() {
        "https" | "http" => {
            rest.starts_with("//")
                && rest.len() > 2
                && !rest[2..].starts_with('/')
                && !rest[2..].chars().all(char::is_whitespace)
        }
        "mailto" => {
            !rest.is_empty()
                && !rest.starts_with('/')
                && !rest.chars().any(char::is_whitespace)
        }
        _ => false,
    }
}

pub(crate) fn ended_bar_for(
    ending: &Ending,
    parent: Option<&RunId>,
) -> (&'static str, Option<String>) {
    match ending {
        Ending::Merged { .. } => {
            ("Merged. This run takes no more messages.", None)
        }
        Ending::Landed { on, .. } => (
            "Landed on its parent. This run takes no more messages.",
            Some(on.0.to_string()),
        ),
        Ending::Dropped => (
            "Dropped. This run takes no more messages.",
            parent.map(|id| id.0.to_string()),
        ),
    }
}

pub(crate) fn compute_draft_version(
    draft_key: &str,
    text: &str,
    images: &[ComposerImage],
    selected_issue: Option<&str>,
    model_choice: &ModelChoice,
) -> String {
    digest((draft_key, text, images, selected_issue, model_choice))
}

pub(crate) fn ime_or_menu_owns_enter(state: &RuneShellState) -> bool {
    state.composer.is_composing()
        || state.composer_popover.is_open()
        || !state.slash_suggestions().is_empty()
}

pub(crate) fn offered_efforts(
    state: &RuneShellState,
    model_id: &str,
) -> Vec<Effort> {
    let declared = state.with_workspace(|ws| {
        ws.synced
            .catalog
            .models
            .find(model_id)
            .map(|option| option.efforts.clone())
            .unwrap_or_default()
    });
    if declared.is_empty() {
        return COMPOSER_EFFORTS.to_vec();
    }
    let allowed: Vec<Effort> = declared.into_iter().map(Effort::of).collect();
    let filtered: Vec<Effort> = COMPOSER_EFFORTS
        .into_iter()
        .filter(|effort| allowed.contains(effort))
        .collect();
    if filtered.is_empty() {
        COMPOSER_EFFORTS.to_vec()
    } else {
        filtered
    }
}

pub(crate) fn canonical_command_name(raw: &str) -> String {
    if raw.starts_with('/') {
        raw.to_owned()
    } else {
        format!("/{raw}")
    }
}

pub(crate) fn plugin_allowed_in_catalog(
    workspace: &HeadlessWorkspace,
    plugin_name: &str,
) -> bool {
    if workspace.synced.catalog.plugins.is_empty() {
        return true;
    }
    workspace
        .synced
        .catalog
        .plugins
        .iter()
        .any(|info| info.name == plugin_name)
}

pub(crate) fn collect_plugin_commands(
    state: &RuneShellState,
    workspace: &HeadlessWorkspace,
    project: Option<&str>,
    compact: bool,
) -> Vec<(String, heiko_ui_plugin::registry::CommandInfo)> {
    if state.remote_connection().is_some() {
        let key = ViewKey {
            view: WireView::Commands {
                project: project.map(str::to_owned),
            },
            layout: Layout::of(compact, state.screen_width()),
        };
        return match workspace.views.get(&key) {
            Some(Built::Commands { commands }) => commands.clone(),
            _ => Vec::new(),
        };
    }

    let mut out = Vec::new();
    for plugin in registry().plugins() {
        let plugin_name = plugin.name();
        if !plugin_allowed_in_catalog(workspace, plugin_name) {
            continue;
        }
        let no_data = PluginValue::default();
        let data = workspace
            .synced
            .catalog
            .plugin_data
            .get(plugin_name)
            .unwrap_or(&no_data);
        let project_ctx = project.and_then(|id| {
            workspace
                .synced
                .catalog
                .projects
                .iter()
                .find(|entry| !entry.hidden && entry.id.0 == id)
                .and_then(|entry| {
                    entry.plugins.get(plugin_name).map(|value| (id, value))
                })
        });
        for info in plugin.commands(CommandsAt {
            data,
            project: project_ctx,
        }) {
            out.push((plugin_name.to_owned(), info));
        }
    }
    out
}

pub(crate) fn inspector_tab_ids(
    state: &RuneShellState,
    live_run: &RunView,
) -> Vec<(String, String, &'static str, &'static str)> {
    let at_run = AtRun {
        run: live_run.info(),
    };
    let mut tabs = Vec::new();
    let mut counts: std::collections::BTreeMap<
        (&'static str, &'static str),
        usize,
    > = std::collections::BTreeMap::new();
    let mut push = |prefix: &'static str,
                    point: &'static str,
                    owner: &'static str,
                    title: String| {
        if tabs.len() >= MAX_INSPECTOR_PANELS {
            return;
        }
        let occ = counts.entry((prefix, owner)).or_insert(0);
        let id = if *occ == 0 {
            format!("{prefix}:{owner}")
        } else {
            format!("{prefix}:{owner}:{}", *occ)
        };
        *occ += 1;
        tabs.push((id, title, owner, point));
    };
    for (owner, node) in
        crate::plugins::contributions_by(state, points::INSPECTOR, &at_run)
    {
        let title = inspector_node_title(&node, owner);
        push("inspector", "inspector", owner, title);
    }
    for (owner, pane) in
        crate::plugins::contributions_by(state, points::PANE, &at_run)
    {
        let title = if pane.title.trim().is_empty() {
            display_owner(owner)
        } else {
            capped(pane.title.trim(), 64)
        };
        push("pane", "pane", owner, title);
    }
    tabs
}

fn inspector_node_title(node: &Node, owner: &str) -> String {
    if let Some(title) = extract_node_title(node)
        && !title.trim().is_empty()
    {
        return capped(title.trim(), 64);
    }
    display_owner(owner)
}

fn extract_node_title(node: &Node) -> Option<&str> {
    let (root, _, _) = node.plan_parts()?;
    extract_plan_title(root)
}

fn extract_plan_title(node: &heiko_ui_client::plan::Node) -> Option<&str> {
    use heiko_ui_client::plan::{Node as PlanNode, TextHierarchy};
    match node {
        PlanNode::Styled { style, content } => {
            if matches!(
                style.text,
                Some(TextHierarchy::Heading | TextHierarchy::Title)
            ) && let PlanNode::Text { text, .. } = content.as_ref()
            {
                return Some(text.as_str());
            }
            extract_plan_title(content)
        }
        PlanNode::Stack { children, .. } | PlanNode::Row { children, .. } => {
            children.iter().find_map(extract_plan_title)
        }
        _ => None,
    }
}

fn display_owner(owner: &str) -> String {
    let trimmed = owner.strip_prefix("heiko-").unwrap_or(owner);
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let mut label = first.to_uppercase().to_string();
            label.push_str(chars.as_str());
            capped(&label, 64)
        }
        None => "Panel".to_owned(),
    }
}
