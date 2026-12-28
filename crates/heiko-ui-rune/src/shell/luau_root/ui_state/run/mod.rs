//! Run, transcript and inspector views.

mod chrome;
pub(in crate::shell::luau_root) mod transcript;

use heiko_agent::tool::RunId;
use heiko_crdt::canonical;
use heiko_ui_plugin::{
    points::{self, AtRun},
    tree::Node,
};
use heiko_ui_state::view::{Item, RunView};
use serde_json::{Map, Value};

use super::super::display_capped as capped;
use crate::RuneShellState;

pub(crate) const TRANSCRIPT_LIST_KEY: &str = "run-transcript";
pub(crate) const DETAILS_SECTION: &str = "details";
pub(crate) const MAX_INSPECTOR_PANELS: usize = 8;

pub(super) fn insert(
    map: &mut Map<String, Value>,
    state: &RuneShellState,
    viewport: (f32, f32),
    inspector_drawer_open: bool,
    position: TranscriptPosition,
) {
    let allows_inspector = !state.phone_preview
        && crate::ShellLayout::from_width(viewport.0).allows_inspector();

    chrome::insert(map, state);
    transcript::insert(
        map,
        state,
        allows_inspector,
        inspector_drawer_open,
        position,
    );
}

pub(crate) const RICH_TRANSCRIPT_LIMIT: usize = 64;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TranscriptPosition {
    #[default]
    Tail,
    Reading {
        first: usize,
    },
}

impl TranscriptPosition {
    pub(super) fn window(self, count: usize) -> std::ops::Range<usize> {
        // The client requests up to 128 rows with at most 24 preceding
        // the first visible row. Near the end, fill the same page as Tail.
        const LIMIT: usize = 128;
        let last = count.saturating_sub(LIMIT);
        let start = match self {
            Self::Tail => last,
            Self::Reading { first } => first.saturating_sub(24).min(last),
        };
        start..(start + LIMIT).min(count)
    }
}

// Absolute position separates identical messages even when the preceding
// copy has scrolled out of the supplied window. Include the content so a
// replacement at the same index cannot inherit the old controls.
pub(crate) fn logical_item_id(
    run_id: &RunId,
    index: usize,
    item: &Item,
) -> String {
    let hash = canonical::hash_value(&(run_id.0.as_ref(), index as u64, item))
        .expect("transcript Item encodes to CBOR");
    let hex = canonical::hex_encode(&hash);
    format!("item:{index}:{}", &hex[..16])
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
            display_owner(owner, "Panel", 64)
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
    display_owner(owner, "Panel", 64)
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

pub(super) fn display_owner(raw: &str, fallback: &str, limit: usize) -> String {
    let trimmed = raw.strip_prefix("heiko-").unwrap_or(raw).trim();
    let mut chars = trimmed.chars();
    match chars.next() {
        Some(first) => {
            let mut label = first.to_uppercase().to_string();
            label.push_str(chars.as_str());
            capped(&label, limit)
        }
        None => fallback.to_owned(),
    }
}
