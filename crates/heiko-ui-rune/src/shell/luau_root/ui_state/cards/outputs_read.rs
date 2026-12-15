#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and local actions for the Outputs screen (issue #306).

    use heiko_ui_client::common::bind_revision;
    use serde::{Deserialize, Serialize};

    pub const MAX_OUTPUTS: usize = 128;
    pub const MAX_PAGE_SIZE: usize = 50;

    /// Canonical collision-free key for an output row across runs.
    pub fn output_key(run: &str, path: &str) -> String {
        format!("{run}:{path}")
    }

    /// Converts a saved destination string into a display-only `~/Downloads/<name>`
    /// label so raw host filesystem paths never cross the client boundary.
    pub fn safe_saved_label(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let name = trimmed
            .rsplit(['/', '\\'])
            .find(|segment| !segment.is_empty())?;
        if name == "." || name == ".." {
            return None;
        }
        let clean: String =
            name.chars().filter(|c| !c.is_control()).take(120).collect();
        if clean.is_empty() {
            return None;
        }
        Some(format!("~/Downloads/{clean}"))
    }

    heiko_ui_client::define_str_enum! {
        pub enum Phase {
            Loading => "loading",
            Denied => "denied",
            Ready => "ready",
            Cached => "cached",
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    pub enum SavedStatus {
        Unsaved,
        Saved { label: String },
    }

    heiko_ui_client::define_str_enum! {
        #[derive(Default)]
        pub enum SortOrder {
            #[default]
            NewestFirst => "newest_first",
            OldestFirst => "oldest_first",
            NameAsc => "name_asc",
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct OutputRow {
        pub key: String,
        pub run: String,
        pub path: String,
        pub display_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub safe_note: Option<String>,
        pub size_bytes: u64,
        pub version: u32,
        pub handed_at: i64,
        pub saved: SavedStatus,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub project: String,
        pub revision: String,
        pub phase: Phase,
        pub stale: bool,
        pub page: u32,
        pub total: usize,
        pub has_more: bool,
        #[serde(default)]
        pub sort: SortOrder,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub selected_key: Option<String>,
        pub items: Vec<OutputRow>,
    }
}
// Bounded read-only host projection for handed-over Outputs and local Open run
// navigation (issue #306).
use std::collections::{BTreeMap, BTreeSet};

use heiko_agent::tool::RunId;
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde_json::Value;
pub(crate) use types::*;

pub(crate) use self::types::{
    MAX_OUTPUTS,
    MAX_PAGE_SIZE,
    OutputRow,
    Phase,
    SavedStatus,
    SortOrder,
    View,
    output_key,
    safe_saved_label,
};
use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::plugin_scope_denied,
    },
    state::RuneShellState,
};

const PLUGIN: &str = "heiko-outputs";
const PAGE: &str = "outputs";
const LUAU_HOST: &str = "heiko-luau-plugins";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputsReadState {
    pub(crate) project: Option<String>,
    pub(crate) selected_key: Option<String>,
    pub(crate) page: u32,
    pub(crate) sort: SortOrder,
}

#[derive(PartialEq)]
pub(crate) struct OutputsRead {
    pub(crate) view: View,
}

pub(crate) fn is_outputs_route(route: &Route) -> bool {
    match route {
        Route::Plugin {
            plugin,
            page,
            params,
        } => {
            (plugin == PLUGIN && page == PAGE)
                || (plugin == LUAU_HOST
                    && params.get("entry").map(String::as_str) == Some(PLUGIN)
                    && params.get("page").map(String::as_str) == Some(PAGE))
        }
        _ => false,
    }
}

pub(crate) fn route_project_param(route: &Route) -> Option<&str> {
    match route {
        Route::Plugin { params, .. } => params
            .get("project")
            .map(String::as_str)
            .filter(|project| !project.is_empty()),
        _ => None,
    }
}

fn parse_output_row(
    raw: &Value,
    fallback_run: Option<&str>,
) -> Option<OutputRow> {
    let run = raw["run"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(fallback_run)?;
    let path_raw = raw["path"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let path = display(path_raw, 256);
    if path.is_empty() {
        return None;
    }
    let display_source = raw["title"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            raw["name"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path.as_str()));
    let display_name = display(display_source, 160);
    let safe_note = raw["note"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| display(s, 280));
    let size_bytes = raw["size"]
        .as_u64()
        .or_else(|| raw["size_bytes"].as_u64())
        .unwrap_or(0);
    let version = raw["version"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(1)
        .max(1);
    let handed_at = raw["at"]
        .as_i64()
        .or_else(|| raw["handed_at"].as_i64())
        .unwrap_or(0);
    let saved = raw["saved"]
        .as_str()
        .and_then(safe_saved_label)
        .map_or(SavedStatus::Unsaved, |label| SavedStatus::Saved { label });

    Some(OutputRow {
        key: output_key(run, &path),
        run: run.to_owned(),
        path,
        display_name,
        safe_note,
        size_bytes,
        version,
        handed_at,
        saved,
    })
}

fn insert_latest(rows: &mut BTreeMap<String, OutputRow>, row: OutputRow) {
    match rows.get(&row.key) {
        Some(existing)
            if (existing.version, existing.handed_at)
                > (row.version, row.handed_at) => {}
        _ => {
            rows.insert(row.key.clone(), row);
        }
    }
}

pub(crate) fn sort_rows(rows: &mut [OutputRow], sort: SortOrder) {
    match sort {
        SortOrder::NewestFirst => rows.sort_by(|a, b| {
            b.handed_at
                .cmp(&a.handed_at)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.run.cmp(&b.run))
        }),
        SortOrder::OldestFirst => rows.sort_by(|a, b| {
            a.handed_at
                .cmp(&b.handed_at)
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.run.cmp(&b.run))
        }),
        SortOrder::NameAsc => rows.sort_by(|a, b| {
            a.display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase())
                .then_with(|| a.path.cmp(&b.path))
                .then_with(|| a.run.cmp(&b.run))
        }),
    }
}

pub(crate) fn collect_active_outputs(
    workspace: &HeadlessWorkspace,
    plugin_meta: Option<&Value>,
) -> Vec<OutputRow> {
    let foreign_runs: BTreeSet<&str> = workspace
        .synced
        .runs
        .iter()
        .filter(|run| !workspace.run_in_active_project(run))
        .map(|run| run.id.0.as_ref())
        .collect();

    let mut deduped: BTreeMap<String, OutputRow> = BTreeMap::new();

    if let Some(list) = plugin_meta.and_then(|json| json["outputs"].as_array())
    {
        for entry in list {
            if let Some(row) = parse_output_row(entry, None)
                && !foreign_runs.contains(row.run.as_str())
            {
                insert_latest(&mut deduped, row);
            }
        }
    }

    for run in workspace
        .synced
        .runs
        .iter()
        .filter(|run| workspace.run_in_active_project(run))
    {
        let Some(plugin_state) = run.plugin_states.get(PLUGIN) else {
            continue;
        };
        let Some(list) = plugin_state.json()["outputs"].as_array() else {
            continue;
        };
        for entry in list {
            if let Some(row) = parse_output_row(entry, Some(run.id.0.as_ref()))
                && !foreign_runs.contains(row.run.as_str())
            {
                insert_latest(&mut deduped, row);
            }
        }
    }

    deduped.into_values().collect()
}

impl OutputsRead {
    fn status_view(
        project: String,
        phase: Phase,
        stale: bool,
        sort: SortOrder,
    ) -> Self {
        let revision = digest(&(&project, phase, stale, 0u32, 0usize, sort));
        Self {
            view: View {
                project,
                revision,
                phase,
                stale,
                page: 0,
                total: 0,
                has_more: false,
                sort,
                selected_key: None,
                items: Vec::new(),
            },
        }
    }

    pub(crate) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        ui_state: Option<&OutputsReadState>,
    ) -> Option<Self> {
        let route = workspace.route();
        if !is_outputs_route(route) {
            return None;
        }

        let active = workspace.active_project_id();
        let active_str = active.as_ref().map(|id| id.as_str());
        let requested_project = route_project_param(route).or(active_str);
        let project = requested_project.unwrap_or_default().to_owned();

        let scoped_state = ui_state
            .filter(|st| st.project.as_deref() == Some(project.as_str()));
        let sort = scoped_state.map_or(SortOrder::NewestFirst, |st| st.sort);
        let requested_page = scoped_state.map_or(0, |st| st.page);
        let requested_selected =
            scoped_state.and_then(|st| st.selected_key.as_deref());

        if plugin_scope_denied(state, workspace, PLUGIN) {
            return Some(Self::status_view(
                project,
                Phase::Denied,
                false,
                sort,
            ));
        }

        let Some(project_str) = requested_project else {
            return Some(Self::status_view(
                project,
                Phase::Loading,
                false,
                sort,
            ));
        };
        if active_str != Some(project_str) {
            return Some(Self::status_view(
                project,
                Phase::Denied,
                false,
                sort,
            ));
        }

        let Some(project_row) = workspace
            .synced
            .catalog
            .listed_projects()
            .find(|row| row.id.as_str() == project_str)
        else {
            return Some(Self::status_view(
                project,
                Phase::Denied,
                false,
                sort,
            ));
        };

        let offline = state.remote_connection() == Some(false);
        let plugin_meta = project_row.plugins.get(PLUGIN).map(|v| v.json());
        if !offline
            && plugin_meta
                .and_then(|json| json["loading"].as_bool())
                .unwrap_or(false)
        {
            return Some(Self::status_view(
                project,
                Phase::Loading,
                false,
                sort,
            ));
        }

        let mut all_rows = collect_active_outputs(workspace, plugin_meta);
        sort_rows(&mut all_rows, sort);
        all_rows.truncate(MAX_OUTPUTS);

        let total = all_rows.len();
        let max_page = if total == 0 {
            0
        } else {
            ((total - 1) / MAX_PAGE_SIZE) as u32
        };
        let page = requested_page.min(max_page);
        let start = (page as usize) * MAX_PAGE_SIZE;
        let end = (start + MAX_PAGE_SIZE).min(total);
        let items = all_rows[start..end].to_vec();
        let has_more = end < total;
        let selected_key = requested_selected
            .filter(|key| items.iter().any(|row| row.key == *key))
            .map(str::to_owned);

        let plugin_stale = plugin_meta
            .and_then(|json| json["stale"].as_bool())
            .unwrap_or(false);
        let stale = offline || plugin_stale;
        let phase = if stale { Phase::Cached } else { Phase::Ready };
        let revision =
            digest(&(&project, phase, stale, page, total, sort, &items));

        Some(Self {
            view: View {
                project,
                revision,
                phase,
                stale,
                page,
                total,
                has_more,
                sort,
                selected_key,
                items,
            },
        })
    }

    pub(crate) fn can_open_run(
        &self,
        workspace: &HeadlessWorkspace,
        run: &str,
    ) -> bool {
        matches!(self.view.phase, Phase::Ready | Phase::Cached)
            && workspace
                .active_project_id()
                .as_ref()
                .is_some_and(|active| active.as_str() == self.view.project)
            && workspace.synced.runs.iter().any(|candidate| {
                candidate.id.0.as_ref() == run
                    && workspace.run_in_active_project(candidate)
            })
    }
}
