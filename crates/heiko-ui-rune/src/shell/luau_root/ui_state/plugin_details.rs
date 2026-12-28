//! One live package selection for the page, native settings and actions.

use std::collections::{BTreeMap, BTreeSet};

use heiko_ui_client::bridge::state::plugin_details::{
    PluginChatRow,
    PluginDetailView,
    PluginDetailsState as Page,
    PluginPackageSummary,
    PluginScope,
    PluginTestView,
};
use heiko_ui_plugin::{
    ENTRY,
    RepoId,
    Scope,
    luau::catalog::{Declaration, Entry, EntryState, MANAGER, TestResult},
};
use heiko_ui_state::{
    catalog::Catalog,
    view::RunView,
    workspace::headless::HeadlessWorkspace,
};
use serde_json::{Map, Value};

use super::{agents::plugin_route_params, insert_opt, nav::MANAGER_PAGE};
use crate::{
    RuneShellState,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers as ph,
    },
};

pub(crate) const PLUGIN_DETAILS_UI_NAMESPACE: &str = MANAGER;
pub(crate) const PLUGIN_DETAILS_EXPANDED_KEY: &str = "expanded_tests";
pub(crate) const PACKAGE_ID_PARAM: &str = "package_id";

pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    insert_opt(
        map,
        "plugin_details",
        state.with_workspace(|ws| {
            let page = match manager_page(ws)? {
                Selection::Overview => overview(ws),
                Selection::Missing(name) => Page::Missing {
                    name: display(name, 128),
                },
                Selection::Package { entry, params } => {
                    detail(state, ws, entry, params)
                }
            };
            Some(page)
        }),
    );
}

pub(crate) enum Selection<'a> {
    Overview,
    Missing(&'a str),
    Package {
        entry: &'a Entry,
        params: &'a BTreeMap<String, String>,
    },
}

pub(crate) fn manager_page(ws: &HeadlessWorkspace) -> Option<Selection<'_>> {
    let params = plugin_route_params(ws, MANAGER, MANAGER_PAGE)?;
    if params.contains_key("page") {
        return None;
    }
    let Some(name) = params.get(ENTRY) else {
        return Some(Selection::Overview);
    };
    let catalog = &ws.synced.catalog;
    let id = params.get(PACKAGE_ID_PARAM);
    let Some(entry) = catalog.packages().iter().find(|entry| {
        entry.name == *name
            && id.is_none_or(|id| entry_id(catalog, entry) == *id)
    }) else {
        return Some(Selection::Missing(name));
    };
    if entry.app().is_some_and(|app| app.page.is_some()) {
        return None;
    }
    Some(Selection::Package { entry, params })
}

pub(crate) fn entry_id(catalog: &Catalog, entry: &Entry) -> String {
    digest((
        catalog.luau().and_then(|o| o.commit.as_deref()),
        &entry.name,
        &entry.version,
    ))
}

pub(crate) fn settings_params(
    ws: &HeadlessWorkspace,
) -> Option<&BTreeMap<String, String>> {
    let Selection::Package { entry, params } = manager_page(ws)? else {
        return None;
    };
    let declaration = entry.declaration()?;
    let scope = Scope::settings(params).ok()?;
    if scope
        .owner()
        .is_some_and(|o| ws.synced.catalog.owner(o).is_none())
    {
        return None;
    }
    (declaration.settings.is_some() || !declaration.uses.secrets.is_empty())
        .then_some(params)
}

pub(crate) fn source(catalog: &Catalog) -> Result<&RepoId, &'static str> {
    catalog.plugin_source().ok_or_else(|| {
        if catalog.plugin_manager().is_none() {
            "Plugin writing is unavailable."
        } else {
            "The plugins repository is not listed yet."
        }
    })
}

pub(crate) fn chats(ws: &HeadlessWorkspace) -> impl Iterator<Item = &RunView> {
    let checkout = source(&ws.synced.catalog).ok();
    ws.synced.runs.iter().filter(move |run| {
        run.project == ws.project
            && checkout.is_some_and(|id| run.checkout.as_ref() == Some(id))
            && !run.title.trim().is_empty()
    })
}

pub(crate) fn scopes(
    catalog: &Catalog,
    entry: &Entry,
) -> impl Iterator<Item = (String, Scope, String)> {
    let id = entry_id(catalog, entry);
    std::iter::once((Scope::App, "Everywhere".to_owned()))
        .chain(
            catalog.owners().map(|(id, owner)| {
                (Scope::Owner(id), display(&owner.name, 120))
            }),
        )
        .map(move |(scope, label)| (digest((&id, scope)), scope, label))
}

fn is_private_path(token: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "/home/",
        "/Users/",
        "/root/",
        "/tmp/",
        "/var/",
        "/etc/",
        "/private/",
        "~/",
        "file://",
        "\\\\",
    ];
    let clean = token.trim_matches(|c: char| {
        matches!(
            c,
            '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | ':'
        )
    });
    PREFIXES.iter().any(|p| clean.starts_with(p))
        || (clean.len() >= 3
            && clean.as_bytes()[0].is_ascii_alphabetic()
            && clean.as_bytes()[1] == b':'
            && matches!(clean.as_bytes()[2], b'\\' | b'/'))
}

fn sanitize_plugin_diagnostic(raw: &str, limit: usize) -> String {
    const SRC_PREFIXES: &[&str] = &[
        "```",
        "local ",
        "function ",
        "return heiko.plugin",
        "heiko.plugin",
        "require(",
    ];
    let mut kept = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        let is_src = trimmed == "end"
            || SRC_PREFIXES.iter().any(|p| trimmed.starts_with(p));
        if in_fence || trimmed.is_empty() || is_src {
            continue;
        }
        let mut cleaned = String::with_capacity(trimmed.len());
        let mut rest = trimmed;
        while let Some(start) = rest.find("[string \"") {
            cleaned.push_str(&rest[..start]);
            cleaned.push_str("[plugin]");
            let after = &rest[start + "[string \"".len()..];
            rest = after.find("\"]").map_or("", |end| &after[end + 2..]);
        }
        cleaned.push_str(rest);
        let redacted = cleaned
            .split_whitespace()
            .map(|t| {
                if is_private_path(t) {
                    "[redacted-path]"
                } else {
                    t
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !redacted.is_empty() {
            kept.push(redacted);
        }
    }
    let joined = kept.join(" ");
    if joined.is_empty() && !raw.trim().is_empty() {
        "Diagnostic details redacted.".to_owned()
    } else {
        display(&joined, limit)
    }
}

fn diagnostic(text: Option<&str>, limit: usize) -> Option<String> {
    text.filter(|s| !s.trim().is_empty())
        .map(|s| sanitize_plugin_diagnostic(s, limit))
}

fn steps_in(decl: &Declaration) -> Vec<String> {
    let mut items: Vec<_> = decl
        .tools
        .iter()
        .map(|t| format!("the {} tool", display(&t.name, 80)))
        .collect();
    let h = &decl.hooks;
    for (enabled, label) in [
        (h.start, "as a run starts"),
        (h.before_tool, "before each call"),
        (h.before_request, "before each model request"),
        (h.after_tool_result, "after each tool result"),
        (h.rewrite_context, "rewriting context"),
        (h.rewritten, "after context is rewritten"),
        (h.before_stop, "before a run stops"),
        (h.turn_end, "as a turn ends"),
        (h.on_event, "on run events"),
        (h.run_end, "as a run ends"),
        (h.title, "naming chats"),
        (h.notify, "sending notifications"),
        (h.pr_draft, "drafting pull requests"),
        (h.project_data, "loading workspace data"),
        (h.receive_work, "receiving work"),
        (h.run_started, "when work starts"),
        (h.run_published, "when work is published"),
        (h.view, "in the run's view"),
        (h.app, "across the app"),
        (h.models, "on the Models screen"),
        (h.recover, "on startup recovery"),
        (h.page, "rendering pages"),
        (h.setup, "during setup"),
        (h.settings_view, "rendering settings"),
        (decl.listed_commands, "listing slash commands"),
    ] {
        if enabled {
            items.push(label.to_owned());
        }
    }
    items.extend(
        decl.commands
            .iter()
            .map(|c| format!("the /{} command", display(&c.name, 80))),
    );
    items.extend(decl.jobs.iter().map(|j| format!("the {} job", j.name)));
    items.extend(
        decl.fills
            .iter()
            .map(|s| format!("filling {}", display(s, 80))),
    );
    items
}

fn summary(catalog: &Catalog, entry: &Entry) -> PluginPackageSummary {
    let (standing, standing_label) = match entry.state {
        EntryState::Active { .. } => ("active", "active"),
        EntryState::Failing { .. } => ("failing", "tests failing"),
        EntryState::Broken { .. } => ("broken", "does not load"),
        EntryState::Disabled { .. } => ("disabled", "disabled"),
    };
    let passed_tests = entry.tests.iter().filter(|t| t.passed).count();
    PluginPackageSummary {
        id: entry_id(catalog, entry),
        name: display(&entry.name, 128),
        description: sanitize_plugin_diagnostic(&entry.description, 180),
        version: (!entry.version.trim().is_empty())
            .then(|| display(&entry.version, 64)),
        standing,
        standing_label,
        keeps_earlier: entry.keeps_earlier(),
        built_in: entry.is_built_in(),
        overrides_built_in: entry.overrides_built_in(),
        passed_tests,
        failed_tests: entry.tests.len() - passed_tests,
        total_tests: entry.tests.len(),
    }
}

fn overview(ws: &HeadlessWorkspace) -> Page {
    let catalog = &ws.synced.catalog;
    let mut active_count = 0;
    let mut failing_count = 0;
    let mut disabled_count = 0;
    let packages = catalog
        .packages()
        .iter()
        .map(|entry| {
            match entry.state {
                EntryState::Active { .. } => active_count += 1,
                EntryState::Failing { .. } | EntryState::Broken { .. } => {
                    failing_count += 1
                }
                EntryState::Disabled { .. } => disabled_count += 1,
            }
            summary(catalog, entry)
        })
        .collect();
    Page::Overview {
        overview_error: diagnostic(
            catalog.luau().and_then(|o| o.error.as_deref()),
            240,
        ),
        active_count,
        failing_count,
        disabled_count,
        packages,
        chats: chats(ws)
            .map(|run| PluginChatRow {
                run_id: run.id.0.to_string(),
                title: display(&run.title, 160),
                live: run.status.is_live(),
            })
            .collect(),
        write_disabled: source(catalog).err(),
    }
}

pub(crate) fn tests<'a>(
    id: &'a str,
    entry: &'a Entry,
) -> impl Iterator<Item = (String, &'a TestResult)> {
    entry.tests.iter().enumerate().map(move |(index, test)| {
        (digest((id, index, &test.file, &test.name)), test)
    })
}

fn detail(
    state: &RuneShellState,
    ws: &HeadlessWorkspace,
    entry: &Entry,
    params: &BTreeMap<String, String>,
) -> Page {
    let catalog = &ws.synced.catalog;
    let package = summary(catalog, entry);
    let selected = Scope::settings(params).ok();
    let expanded: BTreeSet<String> = ph::local_ui_get_or_default(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
    );
    let tests = tests(&package.id, entry)
        .map(|(id, t)| {
            let raw = t.file.trim();
            let file = if is_private_path(raw) {
                raw.rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("[redacted-path]")
            } else {
                raw
            };
            PluginTestView {
                expanded: expanded.contains(&id),
                id,
                file: display(file, 128),
                name: display(&t.name, 160),
                passed: t.passed,
                error: diagnostic(t.error.as_deref(), 320),
            }
        })
        .collect();
    let decl = entry.declaration();
    let model = catalog
        .models
        .infer_plugins
        .iter()
        .find(|p| p.id == entry.name);
    let uses_infer = model.is_some() || decl.is_some_and(|d| d.uses.infer);
    Page::Detail(Box::new(PluginDetailView {
        package,
        tests,
        scopes: scopes(catalog, entry)
            .map(|(id, scope, label)| PluginScope {
                id,
                label,
                selected: selected == Some(scope),
            })
            .collect(),
        broken_error: match &entry.state {
            EntryState::Broken { error, .. } => diagnostic(Some(error), 320),
            _ => None,
        },
        steps_in: decl.map(steps_in).unwrap_or_default(),
        reaches: decl
            .into_iter()
            .flat_map(|d| d.uses.describe(&entry.name))
            .map(|s| sanitize_plugin_diagnostic(&s, 200))
            .collect(),
        model_selector: uses_infer.then(|| {
            let title = model.map(|m| m.title.as_str()).unwrap_or(&entry.name);
            super::models::models_page::capture_plugin_model(
                &catalog.models,
                &entry.name,
                title,
                state.open_model_selector.as_deref(),
            )
        }),
    }))
}
