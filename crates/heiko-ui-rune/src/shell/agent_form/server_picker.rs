use std::collections::BTreeSet;

use heiko_ui_client::contract::{MAX_SERVER_NAMES, valid_server_name};
use heiko_ui_state::catalog::Catalog;

#[derive(Clone, Default)]
pub(super) struct ServerPicker {
    pub choices: Vec<String>,
    pub effective: BTreeSet<String>,
}

impl ServerPicker {
    pub fn new(catalog: &Catalog, selected: &BTreeSet<String>) -> Self {
        let enabled = catalog
            .plugin_data
            .get("heiko-mcp")
            .and_then(|value| value.json().get("servers")?.as_array())
            .into_iter()
            .flatten()
            .filter(|server| server["enabled"].as_bool() == Some(true))
            .filter_map(|server| {
                server["name"]
                    .as_str()
                    .filter(|name| valid_server_name(name))
            });
        let mut effective = BTreeSet::new();
        let mut candidates = BTreeSet::new();
        for name in enabled {
            if selected.contains(name) {
                effective.insert(name.to_owned());
            } else {
                candidates.insert(name);
                if candidates.len() > MAX_SERVER_NAMES {
                    candidates.pop_last();
                }
            }
        }
        let remaining = MAX_SERVER_NAMES.saturating_sub(effective.len());
        let choices = effective
            .iter()
            .cloned()
            .chain(candidates.into_iter().take(remaining).map(str::to_owned))
            .collect();
        Self { choices, effective }
    }

    /// Retain withdrawn choices across refreshes. An explicit new selection
    /// can reuse one of those places when the saved selection is at its limit.
    pub fn toggle(
        &self,
        selected: &mut BTreeSet<String>,
        name: String,
    ) -> bool {
        if !self.choices.contains(&name) {
            return false;
        }
        if selected.remove(&name) {
            return true;
        }
        if selected.len() >= MAX_SERVER_NAMES {
            let Some(withdrawn) =
                selected.difference(&self.effective).next().cloned()
            else {
                return false;
            };
            selected.remove(&withdrawn);
        }
        selected.insert(name)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_ui_plugin::PluginValue;
    use serde_json::{Value, json};

    use super::*;

    fn inventory(rows: impl IntoIterator<Item = (String, bool)>) -> Catalog {
        let mut rows = rows.into_iter().map(|(name, enabled)| {
            json!({ "name": name, "enabled": enabled, "transport": "private" })
        }).collect::<Vec<_>>();
        rows.extend([
            json!({ "name": "not-explicitly-enabled" }),
            json!({ "name": "type-error", "enabled": 1 }),
            json!({ "name": "forbidden.name", "enabled": true }),
            Value::Null,
        ]);
        Catalog {
            plugin_data: [(
                "heiko-mcp".into(),
                PluginValue::from_json(json!({ "servers": rows })),
            )]
            .into(),
            ..Default::default()
        }
    }

    #[test]
    fn client_agent_form_server_selection_reserves_selected_slots_at_each_boundary()
     {
        for size in [31, 32, 33, 64] {
            let mut rows = (0..size)
                .map(|id| (format!("s-{id:02}"), true))
                .collect::<Vec<_>>();
            let late = rows.last().unwrap().0.clone();
            let selected = [rows[0].0.clone(), late.clone()].into();
            let picker = ServerPicker::new(&inventory(rows.clone()), &selected);
            assert_eq!(picker.effective, selected);
            assert_eq!(picker.choices.len(), size.min(32));
            assert_eq!(
                &picker.choices[..2],
                [rows[0].0.as_str(), late.as_str()]
            );
            rows.reverse();
            rows.push((late, true));
            let reordered = ServerPicker::new(&inventory(rows), &selected);
            assert_eq!(reordered.choices, picker.choices);
            assert_eq!(reordered.effective, picker.effective);
        }
    }

    #[hegel::test(test_cases = 96)]
    fn client_agent_form_server_selection_matches_the_enabled_choice_oracle(
        tc: hegel::TestCase,
    ) {
        use hegel::generators as gs;

        let mut catalog = (32..80)
            .map(|id| (format!("s-{id:02}"), true))
            .collect::<BTreeMap<_, _>>();
        let mut oracle = BTreeSet::new();
        let mut chosen = BTreeSet::new();
        let mut reverse = false;
        let actions = tc.draw(
            gs::vecs(gs::integers::<u16>().max_value(799))
                .min_size(1)
                .max_size(90),
        );
        for action in actions {
            let name = format!("s-{:02}", action / 10);
            let enabled = catalog
                .iter()
                .filter_map(|(name, enabled)| enabled.then_some(name.clone()))
                .collect::<BTreeSet<_>>();
            let choices = oracle
                .intersection(&enabled)
                .cloned()
                .collect::<BTreeSet<_>>();
            let allowed = choices
                .iter()
                .chain(enabled.difference(&choices))
                .take(32)
                .cloned()
                .collect::<Vec<_>>();
            let mut rows = catalog.clone().into_iter().collect::<Vec<_>>();
            if reverse {
                rows.reverse();
            }
            let picker = ServerPicker::new(&inventory(rows), &chosen);
            assert_eq!(picker.effective, choices);
            assert_eq!(picker.choices, allowed);
            match action % 10 {
                0 => {
                    catalog.remove(&name);
                }
                1 => {
                    catalog.insert(name, false);
                }
                2 | 3 => {
                    catalog.insert(name, true);
                }
                4 => reverse = !reverse,
                5 => {
                    // A freshly mounted view takes the saved desired identities.
                    chosen = chosen.iter().cloned().collect();
                }
                6..=8 => {
                    let changed = if allowed.contains(&name) {
                        if !oracle.remove(&name) {
                            if oracle.len() == 32 {
                                let withdrawn = oracle
                                    .difference(&enabled)
                                    .next()
                                    .unwrap()
                                    .clone();
                                oracle.remove(&withdrawn);
                            }
                            oracle.insert(name.clone());
                        }
                        true
                    } else {
                        false
                    };
                    assert_eq!(picker.toggle(&mut chosen, name), changed);
                }
                _ => assert_eq!(
                    picker.effective.iter().cloned().collect::<Vec<_>>(),
                    choices.iter().cloned().collect::<Vec<_>>()
                ),
            }
            assert_eq!(chosen, oracle);
            assert!(chosen.len() <= 32);
        }
    }
}
