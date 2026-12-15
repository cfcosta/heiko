//! Bounded read-only host projection for handed-over Outputs and local Open
//! run navigation (issue #306).

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{bool_field, non_empty_str, paginate, trim_non_empty, u64_field};
use crate::{
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::plugin_scope_denied,
    },
    state::RuneShellState,
};

pub(crate) const PLUGIN: &str = "heiko-outputs";
const PAGE: &str = "outputs";
const LUAU_HOST: &str = "heiko-luau-plugins";
const MAX_OUTPUTS: usize = 128;
const MAX_PAGE_SIZE: usize = 50;

/// Converts a saved destination string into a display-only `~/Downloads/<name>`
/// label so raw host filesystem paths never cross the client boundary.
pub(crate) fn safe_saved_label(raw: &str) -> Option<String> {
    let name = trim_non_empty(raw)?
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())?;
    if name == "." || name == ".." {
        return None;
    }
    let clean: String =
        name.chars().filter(|c| !c.is_control()).take(120).collect();
    (!clean.is_empty()).then(|| format!("~/Downloads/{clean}"))
}

heiko_ui_client::define_str_enum! {
    pub(crate) enum Phase {
        Loading => "loading",
        Denied => "denied",
        Ready => "ready",
        Cached => "cached",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SavedStatus {
    Unsaved,
    Saved { label: String },
}

heiko_ui_client::define_str_enum! {
    #[derive(Default)]
    pub(crate) enum SortOrder {
        #[default]
        NewestFirst => "newest_first",
        OldestFirst => "oldest_first",
        NameAsc => "name_asc",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct OutputRow {
    pub(crate) key: String,
    pub(crate) run: String,
    pub(crate) path: String,
    pub(crate) display_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) safe_note: Option<String>,
    pub(crate) size_bytes: u64,
    pub(crate) version: u32,
    pub(crate) handed_at: i64,
    pub(crate) saved: SavedStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct View {
    pub(crate) project: String,
    pub(crate) revision: String,
    pub(crate) phase: Phase,
    pub(crate) stale: bool,
    pub(crate) page: u32,
    pub(crate) total: usize,
    pub(crate) has_more: bool,
    pub(crate) sort: SortOrder,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) selected_key: Option<String>,
    pub(crate) items: Vec<OutputRow>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct OutputsReadState {
    #[serde(default)]
    pub(crate) project: Option<String>,
    #[serde(default)]
    pub(crate) selected_key: Option<String>,
    #[serde(default)]
    pub(crate) page: u32,
    #[serde(default)]
    pub(crate) sort: SortOrder,
}

#[derive(PartialEq)]
pub(crate) struct OutputsRead {
    pub(crate) view: View,
}

pub(crate) struct OutputsRouteContext<'a> {
    pub(crate) project: String,
    pub(crate) requested_present: bool,
    pub(crate) project_allowed: bool,
    pub(crate) plugin_meta: Option<&'a Value>,
}

pub(crate) fn outputs_route_context(
    workspace: &HeadlessWorkspace,
) -> Option<OutputsRouteContext<'_>> {
    let route = workspace.route();
    let Route::Plugin {
        plugin,
        page,
        params,
    } = route
    else {
        return None;
    };
    let is_outputs = (plugin == PLUGIN && page == PAGE)
        || (plugin == LUAU_HOST
            && params.get("entry").map(String::as_str) == Some(PLUGIN)
            && params.get("page").map(String::as_str) == Some(PAGE));
    if !is_outputs {
        return None;
    }

    let active = workspace.active_project_id();
    let active_str = active.as_ref().map(|id| id.as_str());
    let route_project = params
        .get("project")
        .map(String::as_str)
        .filter(|p| !p.is_empty());
    let requested = route_project.or(active_str);
    let project_row = requested.and_then(|proj| {
        workspace
            .synced
            .catalog
            .listed_projects()
            .find(|row| row.id.as_str() == proj)
    });
    let plugin_meta = project_row
        .and_then(|row| row.plugins.get(PLUGIN))
        .map(|v| v.json());

    Some(OutputsRouteContext {
        project: requested.unwrap_or_default().to_owned(),
        requested_present: requested.is_some(),
        project_allowed: requested.is_some()
            && active_str == requested
            && project_row.is_some(),
        plugin_meta,
    })
}

fn parse_output_row(
    raw: &Value,
    fallback_run: Option<&str>,
) -> Option<OutputRow> {
    let run = non_empty_str(raw, "run").or(fallback_run)?;
    let path = display(non_empty_str(raw, "path")?, 256);
    if path.is_empty() {
        return None;
    }
    let display_source = non_empty_str(raw, "title")
        .or_else(|| non_empty_str(raw, "name"))
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path.as_str()));
    let saved = raw["saved"]
        .as_str()
        .and_then(safe_saved_label)
        .map_or(SavedStatus::Unsaved, |label| SavedStatus::Saved { label });

    Some(OutputRow {
        key: format!("{run}:{path}"),
        run: run.to_owned(),
        display_name: display(display_source, 160),
        safe_note: non_empty_str(raw, "note").map(|s| display(s, 280)),
        size_bytes: u64_field(raw, "size")
            .or_else(|| u64_field(raw, "size_bytes"))
            .unwrap_or(0),
        version: u64_field(raw, "version")
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(1)
            .max(1),
        handed_at: raw["at"]
            .as_i64()
            .or_else(|| raw["handed_at"].as_i64())
            .unwrap_or(0),
        path,
        saved,
    })
}

pub(crate) fn sort_rows(rows: &mut [OutputRow], sort: SortOrder) {
    rows.sort_by(|a, b| {
        let primary = match sort {
            SortOrder::NewestFirst => b.handed_at.cmp(&a.handed_at),
            SortOrder::OldestFirst => a.handed_at.cmp(&b.handed_at),
            SortOrder::NameAsc => a
                .display_name
                .to_lowercase()
                .cmp(&b.display_name.to_lowercase()),
        };
        primary
            .then_with(|| a.path.cmp(&b.path))
            .then_with(|| a.run.cmp(&b.run))
    });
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
    let mut ingest = |list: &[Value], fallback_run: Option<&str>| {
        for entry in list {
            if let Some(row) = parse_output_row(entry, fallback_run)
                && !foreign_runs.contains(row.run.as_str())
                && !matches!(
                    deduped.get(&row.key),
                    Some(existing)
                        if (existing.version, existing.handed_at)
                            > (row.version, row.handed_at)
                )
            {
                deduped.insert(row.key.clone(), row);
            }
        }
    };

    if let Some(list) = plugin_meta.and_then(|json| json["outputs"].as_array())
    {
        ingest(list, None);
    }
    for run in workspace
        .synced
        .runs
        .iter()
        .filter(|run| workspace.run_in_active_project(run))
    {
        if let Some(list) = run
            .plugin_states
            .get(PLUGIN)
            .and_then(|st| st.json()["outputs"].as_array())
        {
            ingest(list, Some(run.id.0.as_ref()));
        }
    }

    deduped.into_values().collect()
}

impl OutputsRead {
    fn status_view(project: String, phase: Phase, sort: SortOrder) -> Self {
        let revision = digest((&project, phase, false, 0u32, 0usize, sort));
        Self {
            view: View {
                project,
                revision,
                phase,
                stale: false,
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
        let ctx = outputs_route_context(workspace)?;
        let scoped_state = ui_state
            .filter(|st| st.project.as_deref() == Some(ctx.project.as_str()));
        let sort = scoped_state.map_or(SortOrder::NewestFirst, |st| st.sort);
        let requested_page = scoped_state.map_or(0, |st| st.page);
        let requested_selected =
            scoped_state.and_then(|st| st.selected_key.as_deref());

        if plugin_scope_denied(state, workspace, PLUGIN) {
            return Some(Self::status_view(ctx.project, Phase::Denied, sort));
        }
        if !ctx.requested_present {
            return Some(Self::status_view(ctx.project, Phase::Loading, sort));
        }
        if !ctx.project_allowed {
            return Some(Self::status_view(ctx.project, Phase::Denied, sort));
        }

        let offline = state.remote_connection() == Some(false);
        if !offline && ctx.plugin_meta.is_some_and(|j| bool_field(j, "loading"))
        {
            return Some(Self::status_view(ctx.project, Phase::Loading, sort));
        }

        let mut all_rows = collect_active_outputs(workspace, ctx.plugin_meta);
        sort_rows(&mut all_rows, sort);
        all_rows.truncate(MAX_OUTPUTS);

        let total = all_rows.len();
        let (items, page_usize, has_more) =
            paginate(&all_rows, MAX_PAGE_SIZE, requested_page as usize);
        let page = page_usize as u32;
        let selected_key = requested_selected
            .filter(|key| items.iter().any(|row| row.key == *key))
            .map(str::to_owned);

        let stale =
            offline || ctx.plugin_meta.is_some_and(|j| bool_field(j, "stale"));
        let phase = if stale { Phase::Cached } else { Phase::Ready };
        let revision =
            digest((&ctx.project, phase, stale, page, total, sort, &items));

        Some(Self {
            view: View {
                project: ctx.project,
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
