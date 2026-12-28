//! Plugin-owned `outputs_read` client surface (ADR 0089, issue #306).
//!
//! Bounded read-only host projection for handed-over Outputs and local Open
//! run navigation.

use std::collections::BTreeMap;

use heiko_agent::tool::RunId;
pub(crate) use heiko_luau_plugins::{
    NAME as LUAU_HOST,
    names::OUTPUTS as PLUGIN,
};
use heiko_luau_plugins::{ProjectValues, ui as luau};
use heiko_ui_plugin::{
    ENTRY,
    OwnerId,
    client_surface::{
        ClientActionHost,
        ClientSurface,
        ClientSurfaceExt,
        ClientSurfaceHost,
        ClientSurfaceOutput,
        SurfaceRoute,
        array_field,
        bool_field,
        display_capped,
        paginate,
        trim_non_empty,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
const PAGE: &str = "outputs";

pub(crate) const MAX_OUTPUTS: usize = 128;
const MAX_PAGE_SIZE: usize = 50;
const UI_NAMESPACE: &str = "heiko-outputs-read";
const STATE_KEY: &str = "state";

pub(crate) use heiko_ui_plugin::client_surface::canonical_digest;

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
    pub(crate) owner: OwnerId,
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
struct OutputsReadState {
    #[serde(default)]
    owner: Option<OwnerId>,
    #[serde(default)]
    selected_key: Option<String>,
    #[serde(default)]
    page: u32,
    #[serde(default)]
    sort: SortOrder,
}

pub(crate) struct OutputsRouteContext {
    pub(crate) owner: OwnerId,
    pub(crate) plugin_meta: Option<Value>,
}

pub(crate) fn output_context(
    host: &dyn ClientSurfaceHost,
) -> OutputsRouteContext {
    let (owner, data) = host.active_owner_data(LUAU_HOST);
    let plugin_meta = data
        .filter(|_| !host.plugin_scope_denied(PLUGIN))
        .and_then(|data| data.get::<ProjectValues>().0.get(PLUGIN).cloned());
    OutputsRouteContext { owner, plugin_meta }
}

pub(crate) fn outputs_route_context(
    host: &dyn ClientSurfaceHost,
) -> Option<OutputsRouteContext> {
    let SurfaceRoute::Plugin {
        plugin,
        page,
        params,
    } = host.route()
    else {
        return None;
    };
    if plugin != LUAU_HOST
        || page != luau::PAGE
        || params.get(ENTRY)?.as_str() != PLUGIN
        || params.get(luau::PAGE_PARAM)?.as_str() != PAGE
    {
        return None;
    }
    let mut ctx = output_context(host);
    if params
        .get(luau::PROJECT_PARAM)
        .is_none_or(|raw| raw.parse::<OwnerId>().ok() != Some(ctx.owner))
    {
        ctx.plugin_meta = None;
    }
    Some(ctx)
}

/// The Luau handover owns the file identity. Only labels and notes can
/// be shortened for display. A save must use the exact path and version.
#[derive(Deserialize)]
struct Handover<'a> {
    run: &'a str,
    path: &'a str,
    title: Option<&'a str>,
    note: Option<&'a str>,
    size: u64,
    at: i64,
    version: std::num::NonZeroU32,
    #[serde(flatten, borrow)]
    state: StoredState<'a>,
}

#[derive(Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum StoredState<'a> {
    Handed,
    Saved { saved: &'a str },
}

fn parse_output_row(
    raw: &Value,
    source_run: Option<&str>,
) -> Option<OutputRow> {
    let handover = Handover::deserialize(raw).ok()?;
    let Handover {
        run,
        path,
        title,
        note,
        size,
        at,
        version,
        state,
    } = handover;
    if run.is_empty()
        || source_run.is_some_and(|id| id != run)
        || run.contains(['/', '\\', ':'])
        || run.chars().any(char::is_control)
        || path.is_empty()
        || path.starts_with(['/', '~'])
        || path.ends_with('/')
        || path.split('/').any(|part| part == "..")
        || path.chars().any(char::is_control)
    {
        return None;
    }
    let saved = match state {
        StoredState::Handed => SavedStatus::Unsaved,
        StoredState::Saved { saved } => SavedStatus::Saved {
            label: safe_saved_label(saved)?,
        },
    };
    let display_source = title
        .and_then(trim_non_empty)
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path));
    Some(OutputRow {
        key: format!("{run}:{path}"),
        run: run.into(),
        path: path.into(),
        display_name: display_capped(display_source, 160),
        safe_note: note
            .and_then(trim_non_empty)
            .map(|s| display_capped(s, 280)),
        size_bytes: size,
        version: version.get(),
        handed_at: at,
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
    host: &dyn ClientSurfaceHost,
    plugin_meta: Option<&Value>,
) -> Vec<OutputRow> {
    let mut deduped: BTreeMap<String, OutputRow> = BTreeMap::new();
    let mut ingest = |list: &[Value], source_run: Option<&str>| {
        for entry in list {
            if let Some(row) = parse_output_row(entry, source_run)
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

    for run in host.active_runs(LUAU_HOST) {
        if let Some(state) = run.state
            && let Some(plugin) = state.get::<luau::State>().plugins.get(PLUGIN)
            && let Some(list) = array_field(&plugin.state, "outputs")
        {
            ingest(list, Some(run.id.0.as_ref()));
        }
    }
    // A page action updates the owner's store without rewriting run history.
    // Prefer that receipt when the run still shows the same handed version.
    if let Some(list) =
        plugin_meta.and_then(|json| array_field(json, "outputs"))
    {
        ingest(list, None);
    }
    deduped.into_values().collect()
}

fn read_state(host: &dyn ClientSurfaceHost) -> OutputsReadState {
    host.local_ui(UI_NAMESPACE, STATE_KEY)
}

fn write_state(host: &mut dyn ClientActionHost, state: &OutputsReadState) {
    host.save_local_ui(UI_NAMESPACE, STATE_KEY, state);
}

fn status_view(owner: OwnerId, phase: Phase, sort: SortOrder) -> View {
    let revision = canonical_digest((&owner, phase, false, 0u32, 0usize, sort));
    View {
        owner,
        revision,
        phase,
        stale: false,
        page: 0,
        total: 0,
        has_more: false,
        sort,
        selected_key: None,
        items: Vec::new(),
    }
}

fn capture_view(host: &dyn ClientSurfaceHost) -> Option<View> {
    let ctx = outputs_route_context(host)?;
    let ui_state = read_state(host);
    let scoped_state = (ui_state.owner == Some(ctx.owner)).then_some(&ui_state);
    let sort = scoped_state.map_or(SortOrder::NewestFirst, |st| st.sort);
    let requested_page = scoped_state.map_or(0, |st| st.page);
    let requested_selected =
        scoped_state.and_then(|st| st.selected_key.as_deref());

    if ctx.plugin_meta.is_none() {
        return Some(status_view(ctx.owner, Phase::Denied, sort));
    }

    let offline = host.connection().offline;
    if !offline
        && ctx
            .plugin_meta
            .as_ref()
            .is_some_and(|j| bool_field(j, "loading"))
    {
        return Some(status_view(ctx.owner, Phase::Loading, sort));
    }

    let mut all_rows = collect_active_outputs(host, ctx.plugin_meta.as_ref());
    sort_rows(&mut all_rows, sort);
    all_rows.truncate(MAX_OUTPUTS);

    let total = all_rows.len();
    let (items, page_usize, has_more) =
        paginate(&all_rows, MAX_PAGE_SIZE, requested_page as usize);
    let page = page_usize as u32;
    let selected_key = requested_selected
        .filter(|key| items.iter().any(|row| row.key == *key))
        .map(str::to_owned);

    let stale = offline
        || ctx
            .plugin_meta
            .as_ref()
            .is_some_and(|j| bool_field(j, "stale"));
    let phase = if stale { Phase::Cached } else { Phase::Ready };
    let revision =
        canonical_digest((&ctx.owner, phase, stale, page, total, sort, &items));

    Some(View {
        owner: ctx.owner,
        revision,
        phase,
        stale,
        page,
        total,
        has_more,
        sort,
        selected_key,
        items,
    })
}

fn capture_ready(host: &dyn ClientSurfaceHost, revision: &str) -> Option<View> {
    let live = capture_view(host)?;
    let ready = matches!(live.phase, Phase::Ready | Phase::Cached);
    (ready && live.revision == revision).then_some(live)
}

fn save_state(
    host: &mut dyn ClientActionHost,
    live: View,
    selected_key: Option<String>,
    page: u32,
) {
    write_state(
        host,
        &OutputsReadState {
            owner: Some(live.owner),
            selected_key,
            page,
            sort: live.sort,
        },
    );
}

#[allow(
    clippy::enum_variant_names,
    reason = "variant names mirror the snake_case Luau dispatch kind tags"
)]
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum OutputsReadDispatchEvent {
    OutputsReadSelect {
        key: String,
        revision: String,
    },
    OutputsReadOpenRun {
        key: String,
        run: String,
        revision: String,
    },
    OutputsReadNextPage {
        revision: String,
    },
    OutputsReadPrevPage {
        revision: String,
    },
}

/// Plugin-owned `outputs_read` client surface.
pub struct OutputsReadSurface;

impl ClientSurface for OutputsReadSurface {
    fn key(&self) -> &'static str {
        "outputs_read"
    }

    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let view = capture_view(host)?;
        let json = serde_json::to_value(view).ok()?;
        Some(ClientSurfaceOutput::view_only(json))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if !matches!(
            kind,
            "outputs_read_select"
                | "outputs_read_open_run"
                | "outputs_read_next_page"
                | "outputs_read_prev_page"
        ) {
            return false;
        }
        let Ok(event) =
            serde_json::from_value::<OutputsReadDispatchEvent>(payload.clone())
        else {
            return false;
        };

        match event {
            OutputsReadDispatchEvent::OutputsReadSelect { key, revision } => {
                if let Some(live) = capture_ready(host, &revision)
                    && live.items.iter().any(|r| r.key == key)
                {
                    let page = live.page;
                    save_state(host, live, Some(key), page);
                }
            }
            OutputsReadDispatchEvent::OutputsReadOpenRun {
                key,
                run,
                revision,
            } => {
                if let Some(live) = capture_ready(host, &revision)
                    && host
                        .active_runs(LUAU_HOST)
                        .iter()
                        .any(|candidate| candidate.id.0.as_ref() == run)
                    && live.items.iter().any(|r| r.key == key && r.run == run)
                {
                    let page = live.page;
                    save_state(host, live, Some(key), page);
                    host.navigate_run(RunId(run.into()));
                }
            }
            OutputsReadDispatchEvent::OutputsReadNextPage { revision } => {
                if let Some(live) = capture_ready(host, &revision)
                    && live.has_more
                {
                    let next = live.page.saturating_add(1);
                    save_state(host, live, None, next);
                }
            }
            OutputsReadDispatchEvent::OutputsReadPrevPage { revision } => {
                if let Some(live) = capture_ready(host, &revision)
                    && live.page > 0
                {
                    let prev = live.page - 1;
                    save_state(host, live, None, prev);
                }
            }
        }

        true
    }
}

#[cfg(test)]
#[test]
fn save_keys_keep_the_exact_path_and_version_of_the_handover() {
    let mut row = serde_json::json!({
        "state":"handed","run":"run-a","path":"reports/a  b.md","size":1,"at":0,"version":2,
    });
    let valid = parse_output_row(&row, Some("run-a")).unwrap();
    assert_eq!(valid.path, "reports/a  b.md");
    assert!(parse_output_row(&row, Some("run-b")).is_none());
    row["path"] = "reports/a b.md".into();
    assert_ne!(valid.key, parse_output_row(&row, None).unwrap().key);
    row["version"] = 0.into();
    assert!(parse_output_row(&row, None).is_none());
    row["version"] = 2.into();
    row["state"] = "saved".into();
    assert!(parse_output_row(&row, None).is_none());
}
