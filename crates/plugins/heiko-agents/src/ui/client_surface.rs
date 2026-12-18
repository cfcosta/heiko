//! Plugin-owned `ClientSurface` for `heiko-agents` (`agent_settings`, ADR 0089).

use std::collections::BTreeSet;

use heiko_ui_plugin::client_surface::{
    ClientActionHost,
    ClientSurface,
    ClientSurfaceHost,
    ClientSurfaceOutput,
    SurfaceRoute,
    array_slice as array_field,
    canonical_digest as digest,
    display_capped as display,
    str_field,
    strip_null_fields,
};
use serde_json::{Value, json};

use crate::{NAME as AGENTS_PLUGIN, Settings};

const AGENTS_SETTINGS_PAGE: &str = "settings";
const PROJECT_PARAM: &str = "project";
const EFFORTS: [&str; 3] = ["low", "medium", "high"];
const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];
const READ_ERROR: &str =
    "Stored agent settings could not be read; showing defaults.";

fn settings_route_scope(
    host: &dyn ClientSurfaceHost,
) -> Option<Option<String>> {
    match host.route() {
        SurfaceRoute::Plugin {
            plugin,
            page,
            params,
        } if plugin == AGENTS_PLUGIN && page == AGENTS_SETTINGS_PAGE => {
            Some(params.get(PROJECT_PARAM).filter(|v| !v.is_empty()).cloned())
        }
        _ => None,
    }
}

fn read_stored_settings(
    host: &dyn ClientSurfaceHost,
    scope_project: Option<&str>,
) -> (Settings, Option<Value>, Option<String>) {
    let raw = host
        .catalog_plugin_settings(AGENTS_PLUGIN, scope_project)
        .map(|pv| pv.json().clone());
    match &raw {
        None | Some(Value::Null) => (Settings::default(), raw, None),
        Some(value) => {
            match serde_json::from_value::<Settings>(value.clone()) {
                Ok(parsed) => (parsed, raw, None),
                Err(_) => {
                    (Settings::default(), raw, Some(READ_ERROR.to_owned()))
                }
            }
        }
    }
}

fn agent_settings_models(overview: Option<&Value>) -> (Vec<String>, String) {
    let mut seen = BTreeSet::new();
    let live: Vec<String> = overview
        .map(|d| array_field(d, "models"))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|id| !id.is_empty() && seen.insert((*id).to_owned()))
        .map(str::to_owned)
        .collect();
    let models = if !live.is_empty() {
        live
    } else {
        heiko_ai::model::plan_models()
            .into_iter()
            .map(|p| p.id.clone())
            .collect()
    };
    let default_model = overview
        .and_then(|d| str_field(d, "default_model"))
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let plan = heiko_ai::model::plan_models();
            plan.iter()
                .find(|m| {
                    heiko_ai::model::family_version(&m.id)
                        .is_some_and(|(family, _)| family == "luna")
                })
                .or(plan.first())
                .map_or_else(|| "gpt-6-luna".to_owned(), |m| m.id.clone())
        });
    (models, default_model)
}

fn setting_row(
    field: &str,
    label: &str,
    caption: &str,
    choices: impl IntoIterator<Item = (String, String, bool)>,
) -> Value {
    let choices: Vec<Value> = choices
        .into_iter()
        .map(|(v, l, active)| {
            json!({ "id": v, "label": l, "value": v, "active": active })
        })
        .collect();
    json!({
        "field": field,
        "label": label,
        "caption": caption,
        "choices": choices,
    })
}

/// Plugin-owned `agent_settings` surface.
pub struct AgentSettingsSurface;

impl ClientSurface for AgentSettingsSurface {
    fn key(&self) -> &'static str {
        "agent_settings"
    }

    fn dedicated_plugin_route(&self) -> bool {
        true
    }

    fn capture(
        &self,
        host: &dyn ClientSurfaceHost,
    ) -> Option<ClientSurfaceOutput> {
        let scope_project = settings_route_scope(host)?;
        let (stored, _, error) =
            read_stored_settings(host, scope_project.as_deref());
        let data = host.catalog_plugin_data(AGENTS_PLUGIN);
        let (models, default_model) =
            agent_settings_models(data.as_ref().map(|pv| pv.json()));
        let picked_model = stored.model.clone().unwrap_or(default_model);
        let picked_effort = stored.effort.as_deref().unwrap_or("low");

        let rows = vec![
            setting_row(
                "model",
                "Model",
                "What its turns run on.",
                models.into_iter().map(|id| {
                    let active = id == picked_model;
                    let label = display(&id, 200);
                    (id, label, active)
                }),
            ),
            setting_row(
                "effort",
                "Effort",
                "How hard each turn thinks.",
                EFFORTS
                    .into_iter()
                    .map(|e| (e.to_owned(), e.to_owned(), e == picked_effort)),
            ),
            setting_row(
                "daily_cap",
                "Most it may use a day",
                "At the cap it stops until tomorrow, or until you allow more.",
                CAPS.into_iter().map(|cap| {
                    let label =
                        if cap >= 1_000_000 && cap.is_multiple_of(1_000_000) {
                            format!("{}M", cap / 1_000_000)
                        } else {
                            heiko_ui_data::format::tokens(cap)
                        };
                    (cap.to_string(), label, cap == stored.daily_cap)
                }),
            ),
            setting_row(
                "window_secs",
                "Gather events for",
                "An event waits this long for others, so a burst is one turn.",
                WINDOWS.into_iter().map(|(s, l)| {
                    (s.to_string(), l.to_owned(), s == stored.window_secs)
                }),
            ),
        ];

        Some(ClientSurfaceOutput::view_only(strip_null_fields(json!({
            "revision": digest((&scope_project, &rows, &error)),
            "scope_project": scope_project,
            "rows": rows,
            "error": error,
        }))))
    }

    fn dispatch(
        &self,
        kind: &str,
        payload: &Value,
        host: &mut dyn ClientActionHost,
    ) -> bool {
        if kind != "agent_settings_select" {
            return false;
        }
        let (Some(field), Some(choice_id)) =
            (str_field(payload, "field"), str_field(payload, "choice_id"))
        else {
            return true;
        };
        let Some(scope_project) = settings_route_scope(host) else {
            return true;
        };
        let (stored, raw_settings, error) =
            read_stored_settings(host, scope_project.as_deref());
        let data = host.catalog_plugin_data(AGENTS_PLUGIN);
        let (models, _) =
            agent_settings_models(data.as_ref().map(|pv| pv.json()));

        let encoded = match field {
            "model" => models
                .iter()
                .any(|m| m == choice_id)
                .then(|| Value::String(choice_id.to_owned())),
            "effort" => EFFORTS
                .contains(&choice_id)
                .then(|| Value::String(choice_id.to_owned())),
            "daily_cap" => choice_id
                .parse::<u64>()
                .ok()
                .filter(|cap| CAPS.contains(cap))
                .map(Value::from),
            "window_secs" => choice_id
                .parse::<u64>()
                .ok()
                .filter(|secs| WINDOWS.iter().any(|(s, _)| s == secs))
                .map(Value::from),
            _ => None,
        };
        let Some(encoded) = encoded else {
            return true;
        };
        let Ok(mut merged) = serde_json::to_value(&stored) else {
            return true;
        };
        let Some(object) = merged.as_object_mut() else {
            return true;
        };
        if let Some(Value::Object(existing)) = &raw_settings
            && error.is_none()
        {
            for (k, v) in existing {
                object.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        object.insert(field.to_owned(), encoded);
        if serde_json::from_value::<Settings>(merged.clone()).is_ok() {
            host.emit_plugin_settings(
                AGENTS_PLUGIN,
                scope_project,
                Some(merged),
            );
        }
        true
    }
}
