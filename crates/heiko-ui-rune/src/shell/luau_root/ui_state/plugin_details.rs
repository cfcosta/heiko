//! Direct-bridge `window.state.plugin_details` projection for the Plugin
//! Details screen.

use std::collections::BTreeSet;

use heiko_ui_plugin::{
    ENTRY,
    client_surface::{
        array_slice as array_field,
        bool_field,
        str_field,
        strip_null_fields,
    },
};
use heiko_ui_state::plugins::registry;
use serde_json::{Map, Value, json};

use crate::{
    RuneShellState,
    plugins,
    shell::luau_root::{
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers as ph,
        ui_state::agents::plugin_route_params,
    },
};

pub(crate) const PLUGIN_DETAILS_UI_NAMESPACE: &str = "heiko-luau-plugins-ui";
pub(crate) const PLUGIN_DETAILS_EXPANDED_KEY: &str = "expanded_tests";
pub(crate) const LUAU_PLUGINS_MANAGER: &str = "heiko-luau-plugins";
pub(crate) const LUAU_PLUGINS_PAGE: &str = "luau-plugins";
pub(crate) const PACKAGE_ID_PARAM: &str = "package_id";

pub(super) fn insert(state: &RuneShellState, map: &mut Map<String, Value>) {
    if let Some(val) = capture_plugin_details(state) {
        map.insert("plugin_details".to_owned(), strip_null_fields(val));
    }
}

pub(crate) fn plugin_entry_id(entry: &Value) -> String {
    digest((
        str_field(entry, "name").unwrap_or_default(),
        str_field(entry, "version").unwrap_or_default(),
    ))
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

fn is_own_folder(plugin: &str, folder: &str) -> bool {
    !plugin.is_empty()
        && !folder.split(['/', '\\']).any(|s| matches!(s, "." | ".."))
        && [format!("data/{plugin}"), format!("repository/{plugin}")]
            .iter()
            .any(|own| {
                folder == own.as_str()
                    || folder
                        .strip_prefix(own.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
}

fn folder_words(folder: &str) -> String {
    match folder {
        "workspace" => "reading the run's workspace".to_owned(),
        "package" => "reading its own package".to_owned(),
        "skills" => "reading your skills folder".to_owned(),
        "data" => "reading heiko's data folder".to_owned(),
        "repository" => "reading heiko's folder for the repository".to_owned(),
        _ if folder.starts_with("package/") => {
            "reading its own package".to_owned()
        }
        _ if let Some(rest) = folder.strip_prefix("data/") => {
            format!("reading `{}` in heiko's data folder", display(rest, 80))
        }
        _ if let Some(rest) = folder.strip_prefix("repository/") => {
            format!(
                "reading `{}` in heiko's folder for the repository",
                display(rest, 80)
            )
        }
        _ if is_private_path(folder) => {
            "reading files in [redacted-path]".to_owned()
        }
        _ => format!("reading files in `{}`", display(folder, 80)),
    }
}

fn steps_in_from_json(decl: &Value) -> Vec<String> {
    let mut seams = Vec::new();
    let named = |key: &str| {
        array_field(decl, key)
            .iter()
            .filter_map(|v| str_field(v, "name"))
            .map(|n| display(n, 80))
    };
    seams.extend(named("tools").map(|n| format!("the {n} tool")));
    if let Some(hooks) = decl.get("hooks").and_then(Value::as_object) {
        for (field, label) in [
            ("start", "as a run starts"),
            ("before_tool", "before each call"),
            ("before_request", "before each model request"),
            ("after_tool_result", "after each tool result"),
            ("rewrite_context", "rewriting context"),
            ("rewritten", "after context is rewritten"),
            ("before_stop", "before a run stops"),
            ("turn_end", "as a turn ends"),
            ("on_event", "on run events"),
            ("run_end", "as a run ends"),
            ("view", "in the run's view"),
            ("app", "across the app"),
            ("models", "on the Models screen"),
            ("recover", "on startup recovery"),
        ] {
            if hooks.get(field).and_then(Value::as_bool).unwrap_or(false) {
                seams.push(label.to_owned());
            }
        }
    }
    seams.extend(named("commands").map(|n| format!("the /{n} command")));
    if bool_field(decl, "listed_commands") {
        seams.push("listing slash commands".to_owned());
    }
    seams.extend(named("jobs").map(|n| format!("the {n} job")));
    seams.extend(
        array_field(decl, "fills")
            .iter()
            .filter_map(Value::as_str)
            .map(|s| format!("filling {}", display(s, 80))),
    );
    if let Some(keys) = decl.get("keys").and_then(Value::as_object) {
        seams
            .extend(keys.keys().map(|k| format!("the {} key", display(k, 40))));
    }
    seams.truncate(32);
    seams
}

fn reaches_from_json(decl: &Value, plugin: &str) -> Vec<String> {
    let Some(uses) = decl.get("uses").and_then(Value::as_object) else {
        return Vec::new();
    };
    let flag = |k: &str| uses.get(k).and_then(Value::as_bool).unwrap_or(false);
    let strs = |k: &str| {
        uses.get(k)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let mut out: Vec<String> = strs("tools")
        .map(|t| format!("the `{}` tool", display(t, 80)))
        .collect();
    for (k, l) in [
        ("archive", "files of what it cuts"),
        ("decide", "The decider"),
        ("infer", "`infer`"),
        ("store", "a store of its own"),
        ("transcript", "reading the run's conversation"),
    ] {
        if flag(k) {
            out.push(l.into());
        }
    }
    out.extend(strs("files").map(folder_words));
    out.extend(
        strs("writes")
            .filter(|f| !is_own_folder(plugin, f))
            .map(|f| folder_words(f).replacen("reading", "writing", 1)),
    );
    for (k, l) in [
        ("chats", "waking chats"),
        ("agents", "reaching autonomous agents"),
    ] {
        if flag(k) {
            out.push(l.into());
        }
    }
    out.extend(
        strs("network").map(|h| format!("reaching `{}`", display(h, 120))),
    );
    out.extend(
        strs("secrets").map(|s| format!("the secret `{}`", display(s, 80))),
    );
    out.truncate(32);
    out
}

fn project_package_summary(
    entry: &Value,
) -> Option<(Value, String, &'static str)> {
    let name = str_field(entry, "name")?.trim();
    if name.is_empty() {
        return None;
    }
    let description = sanitize_plugin_diagnostic(
        str_field(entry, "description").unwrap_or_default(),
        180,
    );
    let version = str_field(entry, "version")
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| display(v, 64));
    let (standing, standing_label) =
        match entry.get("standing").and_then(|s| str_field(s, "state")) {
            Some("active") => ("active", "active"),
            Some("failing") => ("failing", "tests failing"),
            Some("disabled") => ("disabled", "disabled"),
            _ => ("broken", "does not load"),
        };
    let keeps_earlier = bool_field(entry, "keeps_earlier");
    let built_in = bool_field(entry, "built_in");
    let overrides_built_in = bool_field(entry, "overrides_built_in");
    let tests = array_field(entry, "tests");
    let total_tests = tests.len();
    let passed_tests = tests.iter().filter(|t| bool_field(t, "passed")).count();
    let failed_tests = total_tests.saturating_sub(passed_tests);
    let id = plugin_entry_id(entry);
    let revision = digest((
        &id,
        name,
        &description,
        &version,
        standing,
        keeps_earlier,
        overrides_built_in,
        built_in,
        passed_tests,
        failed_tests,
    ));
    Some((
        json!({
            "id": id,
            "revision": revision,
            "name": display(name, 128),
            "description": description,
            "version": version,
            "standing": standing,
            "standing_label": standing_label,
            "keeps_earlier": keeps_earlier,
            "overrides_built_in": overrides_built_in,
            "built_in": built_in,
            "passed_tests": passed_tests,
            "failed_tests": failed_tests,
            "total_tests": total_tests,
        }),
        name.to_owned(),
        standing,
    ))
}

fn capture_plugin_details(state: &RuneShellState) -> Option<Value> {
    let expanded_tests: BTreeSet<String> = ph::local_ui_get_or_default(
        state,
        PLUGIN_DETAILS_UI_NAMESPACE,
        PLUGIN_DETAILS_EXPANDED_KEY,
    );
    let (mut view, pending_settings) = state.with_workspace(|ws| {
        let params =
            plugin_route_params(ws, LUAU_PLUGINS_MANAGER, LUAU_PLUGINS_PAGE)?;
        if params.contains_key("page") {
            return None;
        }
        let managed = ph::catalog_plugin_data_raw(ws, LUAU_PLUGINS_MANAGER);
        let raw_entries =
            managed.map(|d| array_field(d, "plugins")).unwrap_or(&[]);
        let req_entry = params.get(ENTRY).map(String::as_str);
        let req_id = params.get(PACKAGE_ID_PARAM).map(String::as_str);

        if let Some(entry_name) = req_entry
            && raw_entries
                .iter()
                .find(|e| {
                    str_field(e, "name") == Some(entry_name)
                        && req_id.is_none_or(|w| plugin_entry_id(e) == w)
                })
                .is_some_and(|f| {
                    f.get("app")
                        .and_then(|a| a.get("page"))
                        .is_some_and(|p| !p.is_null())
                })
        {
            return None;
        }

        let overview_error = managed
            .and_then(|d| str_field(d, "error"))
            .filter(|err| !err.trim().is_empty())
            .map(|err| sanitize_plugin_diagnostic(err, 240));

        let (mut packages, mut active, mut failing, mut disabled) =
            (Vec::new(), 0usize, 0usize, 0usize);
        let mut matched_raw: Option<(&Value, Value, String)> = None;

        for entry in raw_entries.iter().take(64) {
            let Some((summary, name, standing)) =
                project_package_summary(entry)
            else {
                continue;
            };
            match standing {
                "active" => active += 1,
                "failing" | "broken" => failing += 1,
                "disabled" => disabled += 1,
                _ => {}
            }
            let id = summary["id"].as_str().unwrap_or_default();
            if let Some(entry_name) = req_entry
                && matched_raw.is_none()
                && name == entry_name
                && req_id.is_none_or(|w| id == w)
            {
                matched_raw = Some((entry, summary.clone(), name));
            }
            packages.push(summary);
        }

        let mut pending_settings = None;
        let detail = req_entry.map(|entry_name| {
            let Some((raw, summary, summary_name)) = matched_raw else {
                return json!({
                    "package": Value::Null,
                    "broken_error": Value::Null,
                    "steps_in": [],
                    "reaches": [],
                    "tests": [],
                    "has_settings_slot": false,
                    "missing_entry": display(entry_name, 128),
                });
            };
            let broken_error = raw
                .get("standing")
                .filter(|s| str_field(s, "state") == Some("broken"))
                .and_then(|s| str_field(s, "error"))
                .filter(|e| !e.trim().is_empty())
                .map(|e| sanitize_plugin_diagnostic(e, 320));
            let decl = raw.get("declaration");
            let pkg_id = summary["id"].as_str().unwrap_or_default();
            let tests: Vec<Value> = array_field(raw, "tests")
                .iter()
                .take(128)
                .enumerate()
                .map(|(index, t)| {
                    let raw_file =
                        str_field(t, "file").unwrap_or_default().trim();
                    let file = if is_private_path(raw_file) {
                        display(
                            raw_file
                                .rsplit(['/', '\\'])
                                .next()
                                .filter(|p| !p.is_empty())
                                .unwrap_or("[redacted-path]"),
                            128,
                        )
                    } else {
                        display(raw_file, 128)
                    };
                    let name =
                        display(str_field(t, "name").unwrap_or_default(), 160);
                    let error = str_field(t, "error")
                        .filter(|e| !e.trim().is_empty())
                        .map(|e| sanitize_plugin_diagnostic(e, 320));
                    let id = digest((pkg_id, index, &file, &name));
                    json!({
                        "id": id,
                        "file": file,
                        "name": name,
                        "passed": bool_field(t, "passed"),
                        "error": error,
                        "expanded": expanded_tests.contains(&id),
                    })
                })
                .collect();

            if decl
                .and_then(|d| d.get("settings"))
                .is_some_and(|v| !v.is_null())
                || decl
                    .and_then(|d| d.get("uses"))
                    .is_some_and(|u| !array_field(u, "secrets").is_empty())
            {
                let mut sp = params.clone();
                sp.insert(ENTRY.to_owned(), summary_name.clone());
                pending_settings = Some(sp);
            }

            let uses_infer = decl
                .and_then(|d| d.get("uses"))
                .and_then(|u| u.get("infer"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || ws
                    .synced
                    .catalog
                    .models
                    .infer_plugins
                    .iter()
                    .any(|p| p.id == summary_name);
            let model_selector = uses_infer.then(|| {
                let title = ws
                    .synced
                    .catalog
                    .models
                    .infer_plugins
                    .iter()
                    .find(|p| p.id == summary_name)
                    .map(|p| p.title.as_str())
                    .unwrap_or(summary_name.as_str());
                super::models::models_page::capture_plugin_model(
                    &ws.synced.catalog.models,
                    &summary_name,
                    title,
                    state.open_model_selector.as_deref(),
                )
            });

            json!({
                "package": summary,
                "broken_error": broken_error,
                "steps_in": decl.map(steps_in_from_json).unwrap_or_default(),
                "reaches": decl.map(|d| reaches_from_json(d, &summary_name)).unwrap_or_default(),
                "tests": tests,
                "has_settings_slot": false,
                "model_selector": model_selector,
                "missing_entry": Value::Null,
            })
        });

        let total = packages.len();
        let revision = digest((
            "heiko-plugins",
            &overview_error,
            &packages,
            &detail,
            req_entry,
            req_id,
        ));
        Some((
            json!({
                "revision": revision,
                "repo_label": "heiko-plugins",
                "overview_error": overview_error,
                "total": total,
                "active_count": active,
                "failing_count": failing,
                "disabled_count": disabled,
                "packages": packages,
                "detail": detail,
            }),
            pending_settings,
        ))
    })?;

    if let Some(settings_params) = pending_settings
        && let Some(erased) = registry().get(LUAU_PLUGINS_MANAGER)
        && plugins::with_plugin(
            state,
            erased.as_ref(),
            None,
            &settings_params,
            |p, env| p.draw_settings(env),
        )
        .0
        .is_some()
        && let Some(detail) =
            view.get_mut("detail").and_then(Value::as_object_mut)
    {
        detail.insert("has_settings_slot".to_owned(), Value::Bool(true));
    }

    Some(view)
}
