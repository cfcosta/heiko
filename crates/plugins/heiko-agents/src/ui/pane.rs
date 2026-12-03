//! heiko-agents' settings pane (ADR 0029): an agent's model and effort,
//! the most it may use a day, and how long its events gather. Each
//! agent keeps them as its repository's copy, in heiko's data, where the
//! agent cannot change them. A view tree (ADR 0045).

use heiko_ui_plugin::{
    ViewCx,
    tree::{Node, Tone},
};
use serde_json::{Value, json};

use super::{AgentsUi, SETTINGS, segments};
use crate::Settings;

/// The efforts an agent can run at.
const EFFORTS: [&str; 3] = ["low", "medium", "high"];

/// The tokens it may use a day, as the pane offers them.
const CAPS: [u64; 5] = [250_000, 500_000, 1_000_000, 2_000_000, 5_000_000];

/// How long its events gather, in seconds, as the pane offers it.
const WINDOWS: [(u64, &str); 4] =
    [(10, "10 s"), (30, "30 s"), (60, "1 min"), (300, "5 min")];

/// The pane; a choice saves the setting it is of, in the scope shown.
pub(super) fn render(view: &mut ViewCx<'_, AgentsUi>) -> Node {
    pane(view.settings, view.data)
}

/// The pane's tree: for each setting, its name with its choices at the
/// end, the one chosen raised, over what it means.
fn pane(settings: &Settings, overview: &crate::Overview) -> Node {
    // A setting, kept under `field` of the settings: a click saves the
    // choice's value there.
    let row = |name: &str,
               caption: &str,
               field: &str,
               choices: Vec<(String, Value)>,
               picked: Value| {
        Node::stack([
            Node::Setting {
                label: name.into(),
                children: vec![segments(
                    choices,
                    picked,
                    SETTINGS,
                    json!({ "field": field }),
                )],
            },
            Node::Toned {
                text: caption.into(),
                tone: Tone::Neutral,
                mono: false,
            },
        ])
    };
    let model = settings
        .model
        .clone()
        .unwrap_or_else(|| overview.default_model());
    let models = overview
        .available_models()
        .into_iter()
        .map(|id| (id.clone(), json!(id)))
        .collect();
    let efforts = EFFORTS
        .into_iter()
        .map(|effort| (effort.to_owned(), json!(effort)))
        .collect();
    let caps = CAPS
        .into_iter()
        .map(|cap| (super::cap_label(cap), json!(cap)))
        .collect();
    let windows = WINDOWS
        .into_iter()
        .map(|(seconds, label)| (label.to_owned(), json!(seconds)))
        .collect();
    Node::Card {
        children: vec![
            row(
                "Model",
                "What its turns run on.",
                "model",
                models,
                json!(model),
            ),
            Node::Rule,
            row(
                "Effort",
                "How hard each turn thinks.",
                "effort",
                efforts,
                json!(settings.effort()),
            ),
            Node::Rule,
            row(
                "Most it may use a day",
                "At the cap it stops until tomorrow, or until you allow more.",
                "daily_cap",
                caps,
                json!(settings.daily_cap),
            ),
            Node::Rule,
            row(
                "Gather events for",
                "An event waits this long for others, so a burst is one turn.",
                "window_secs",
                windows,
                json!(settings.window_secs),
            ),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::with_setting;

    /// Every choice of the pane names a field the settings have and a
    /// value it holds: carried out, it is the choice that shows picked.
    #[test]
    fn every_choice_of_the_pane_saves_and_shows_picked() {
        let settings = Settings::default();
        let overview = crate::Overview::default();
        let Node::Card { children } = pane(&settings, &overview) else {
            panic!("a card");
        };
        let mut seen = 0;
        for child in &children {
            let Node::Stack { children } = child else {
                continue;
            };
            let Node::Setting { children, .. } = &children[0] else {
                panic!("a setting: {:?}", children[0]);
            };
            let Node::Segments {
                choices,
                action,
                args,
                ..
            } = &children[0]
            else {
                panic!("its choices: {:?}", children[0]);
            };
            assert_eq!(action, SETTINGS);
            let field = args["field"].as_str().unwrap();
            for choice in choices {
                seen += 1;
                let saved = with_setting(&settings, field, &choice.value)
                    .unwrap_or_else(|| panic!("{field}: {:?}", choice.value));
                let Node::Card { children } = pane(&saved, &overview) else {
                    panic!("a card");
                };
                assert!(
                    format!("{children:?}").contains(&format!(
                        "picked: {:?}",
                        choice.value
                    )),
                    "{field} shows {:?}",
                    choice.value
                );
            }
        }
        assert!(seen >= EFFORTS.len() + CAPS.len() + WINDOWS.len());
    }

    /// A field the settings have not, or a value it cannot hold, saves
    /// nothing.
    #[test]
    fn a_setting_that_does_not_read_saves_nothing() {
        let settings = Settings::default();
        assert_eq!(with_setting(&settings, "nope", &json!(1)), None);
        assert_eq!(with_setting(&settings, "daily_cap", &json!("x")), None);
    }
}
