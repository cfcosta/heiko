//! Bounded read model and validated actions for the Agents settings pane (#365).

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type AgentSettingsField = \"model\" | \"effort\" | \"daily_cap\" | \"window_secs\"\n",
    "export type AgentSettingsChoice = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read value: string,\n",
    "    read active: boolean,\n",
    "}\n",
    "export type AgentSettingsRow = {\n",
    "    read field: AgentSettingsField,\n",
    "    read label: string,\n",
    "    read caption: string,\n",
    "    read choices: { read [number]: AgentSettingsChoice },\n",
    "}\n",
    "export type AgentSettings = {\n",
    "    read revision: string,\n",
    "    read scope_project: string?,\n",
    "    read rows: { read [number]: AgentSettingsRow },\n",
    "    read error: string?,\n",
    "}\n",
    "export type AgentSettingsAction = {\n",
    "    read kind: \"select\",\n",
    "    read field: AgentSettingsField,\n",
    "    read choice_id: string,\n",
    "}\n",
);

#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Model,
    Effort,
    DailyCap,
    WindowSecs,
}

impl Field {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Effort => "effort",
            Self::DailyCap => "daily_cap",
            Self::WindowSecs => "window_secs",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub value: String,
    pub active: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub field: Field,
    pub label: String,
    pub caption: String,
    pub choices: Vec<Choice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_project: Option<String>,
    pub rows: Vec<Row>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select { field: Field, choice_id: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn row(&self, field: Field) -> Option<&Row> {
        self.rows.iter().find(|row| row.field == field)
    }

    pub fn choice(&self, field: Field, choice_id: &str) -> Option<&Choice> {
        self.row(field)?
            .choices
            .iter()
            .find(|choice| choice.id == choice_id)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        match &action {
            Action::Select { field, choice_id } => {
                self.choice(*field, choice_id)?;
                Some(Binding {
                    action,
                    revision: self.revision.clone(),
                })
            }
        }
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            scope_project: None,
            rows: vec![
                Row {
                    field: Field::Model,
                    label: "Model".into(),
                    caption: "What its turns run on.".into(),
                    choices: vec![
                        Choice {
                            id: "gpt-6-luna".into(),
                            label: "gpt-6-luna".into(),
                            value: "gpt-6-luna".into(),
                            active: true,
                        },
                        Choice {
                            id: "gpt-6.2-sol".into(),
                            label: "gpt-6.2-sol".into(),
                            value: "gpt-6.2-sol".into(),
                            active: false,
                        },
                    ],
                },
                Row {
                    field: Field::Effort,
                    label: "Effort".into(),
                    caption: "How hard each turn thinks.".into(),
                    choices: vec![
                        Choice {
                            id: "low".into(),
                            label: "low".into(),
                            value: "low".into(),
                            active: true,
                        },
                        Choice {
                            id: "medium".into(),
                            label: "medium".into(),
                            value: "medium".into(),
                            active: false,
                        },
                        Choice {
                            id: "high".into(),
                            label: "high".into(),
                            value: "high".into(),
                            active: false,
                        },
                    ],
                },
                Row {
                    field: Field::DailyCap,
                    label: "Most it may use a day".into(),
                    caption: "At the cap it stops until tomorrow, or until you allow more.".into(),
                    choices: vec![Choice {
                        id: "1000000".into(),
                        label: "1M".into(),
                        value: "1000000".into(),
                        active: true,
                    }],
                },
                Row {
                    field: Field::WindowSecs,
                    label: "Gather events for".into(),
                    caption: "An event waits this long for others, so a burst is one turn.".into(),
                    choices: vec![Choice {
                        id: "30".into(),
                        label: "30 s".into(),
                        value: "30".into(),
                        active: true,
                    }],
                },
            ],
            error: None,
        }
    }

    #[test]
    fn binds_every_offered_choice_and_rejects_unavailable_choice() {
        let view = sample_view();
        for row in &view.rows {
            for choice in &row.choices {
                let binding = view
                    .bind(Action::Select {
                        field: row.field,
                        choice_id: choice.id.clone(),
                    })
                    .expect("offered choice must bind");
                assert_eq!(binding.revision, "rev-1");
                assert!(view.admits(&binding));
            }
        }

        assert!(
            view.bind(Action::Select {
                field: Field::Model,
                choice_id: "nonexistent-model".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Select {
                field: Field::Effort,
                choice_id: "extreme".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Select {
                field: Field::DailyCap,
                choice_id: "999".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Select {
                field: Field::WindowSecs,
                choice_id: "999".into(),
            })
            .is_none()
        );
    }

    #[test]
    fn rejects_unknown_field_at_deserialization_and_stale_revision() {
        let unknown: Result<Action, _> = serde_json::from_str(
            r#"{"kind":"select","field":"nope","choice_id":"1"}"#,
        );
        assert!(unknown.is_err());

        let extra_key: Result<Action, _> = serde_json::from_str(
            r#"{"kind":"select","field":"effort","choice_id":"high","extra":true}"#,
        );
        assert!(extra_key.is_err());

        let view = sample_view();
        let binding = view
            .bind(Action::Select {
                field: Field::Effort,
                choice_id: "high".into(),
            })
            .unwrap();

        let mut next = view.clone();
        next.revision = "rev-2".into();
        assert!(!next.admits(&binding));

        let mut removed = view.clone();
        removed.rows[1].choices.retain(|choice| choice.id != "high");
        assert!(!removed.admits(&binding));
    }

    #[test]
    fn preserves_wire_names_for_fields_and_action() {
        assert_eq!(Field::Model.as_str(), "model");
        assert_eq!(Field::Effort.as_str(), "effort");
        assert_eq!(Field::DailyCap.as_str(), "daily_cap");
        assert_eq!(Field::WindowSecs.as_str(), "window_secs");

        let parsed: Action = serde_json::from_str(
            r#"{"kind":"select","field":"daily_cap","choice_id":"250000"}"#,
        )
        .expect("valid wire action");
        assert_eq!(
            parsed,
            Action::Select {
                field: Field::DailyCap,
                choice_id: "250000".into(),
            }
        );
    }
}
