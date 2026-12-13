//! Bounded model, effort, and conditional speed selection for one composer.

use serde::{Deserialize, Serialize};

/// Which composer model/effort/speed menu is currently open.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum OpenMenu {
    #[default]
    None,
    Model,
    Effort,
    Speed,
}

/// Which picker menu a composer toggle targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Menu {
    Model,
    Effort,
    Speed,
}

/// One offered model choice for the composer picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelOption {
    pub id: String,
    pub provider: String,
    pub active: bool,
}

/// One offered reasoning effort choice for the composer picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffortOption {
    pub id: String,
    pub label: String,
    pub active: bool,
}

/// One offered generation speed choice for the composer picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeedOption {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub active: bool,
}

/// Public view for model, effort, and conditional speed selection in one composer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub model_label: String,
    pub effort_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_label: Option<String>,
    pub show_speed: bool,
    pub open: OpenMenu,
    pub models: Vec<ModelOption>,
    pub efforts: Vec<EffortOption>,
    pub speeds: Vec<SpeedOption>,
}

/// Typed composer model/effort/speed actions emitted by a client composer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle { menu: Menu },
    SelectModel { id: String, provider: String },
    SelectEffort { effort: String },
    SelectSpeed { speed: String },
    Close {},
}

/// A composer model action bound to the exact snapshot revision that offered it.
pub type Binding = crate::RevisionBinding<Action>;

/// Luau type declarations exported to `heiko-plugin` for composer model views and actions.
pub const LUAU_TYPES: &str = r#"export type ComposerModelOpenMenu = "none" | "model" | "effort" | "speed"
export type ComposerModelMenu = "model" | "effort" | "speed"
export type ComposerModelOption = {
    read id: string,
    read provider: string,
    read active: boolean,
}
export type ComposerEffortOption = {
    read id: string,
    read label: string,
    read active: boolean,
}
export type ComposerSpeedOption = {
    read id: string,
    read label: string,
    read detail: string,
    read active: boolean,
}
export type ComposerModelView = {
    read revision: string,
    read model_label: string,
    read effort_label: string,
    read speed_label: string?,
    read show_speed: boolean,
    read open: ComposerModelOpenMenu,
    read models: { read [number]: ComposerModelOption },
    read efforts: { read [number]: ComposerEffortOption },
    read speeds: { read [number]: ComposerSpeedOption },
}
export type ComposerModelAction =
    | { read kind: "toggle", read menu: ComposerModelMenu }
    | { read kind: "select_model", read id: string, read provider: string }
    | { read kind: "select_effort", read effort: string }
    | { read kind: "select_speed", read speed: string }
    | { read kind: "close" }
"#;

impl View {
    /// Binds one action if and only if this snapshot currently offers that target.
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::Toggle { menu } => match menu {
                Menu::Model | Menu::Effort => true,
                Menu::Speed => self.show_speed,
            },
            Action::SelectModel { id, provider } => self
                .models
                .iter()
                .any(|option| option.id == *id && option.provider == *provider),
            Action::SelectEffort { effort } => {
                self.efforts.iter().any(|option| option.id == *effort)
            }
            Action::SelectSpeed { speed } => {
                self.show_speed
                    && self.speeds.iter().any(|option| option.id == *speed)
            }
            Action::Close {} => self.open != OpenMenu::None,
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    /// Returns whether `binding` matches this snapshot's revision and offered choices.
    pub fn admits(&self, binding: &Binding) -> bool {
        binding.revision == self.revision
            && self.bind(binding.action.clone()).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view(show_speed: bool, open: OpenMenu) -> View {
        let speeds = if show_speed {
            vec![
                SpeedOption {
                    id: "standard".into(),
                    label: "Standard".into(),
                    detail: "Default speed".into(),
                    active: true,
                },
                SpeedOption {
                    id: "fast".into(),
                    label: "Fast".into(),
                    detail: "Increased usage".into(),
                    active: false,
                },
            ]
        } else {
            vec![SpeedOption {
                id: "standard".into(),
                label: "Standard".into(),
                detail: "Default speed".into(),
                active: true,
            }]
        };
        View {
            revision: "rev-1".into(),
            model_label: "gpt-6.2-sol".into(),
            effort_label: "medium".into(),
            speed_label: show_speed.then(|| "Standard".into()),
            show_speed,
            open,
            models: vec![
                ModelOption {
                    id: "gpt-6.2-sol".into(),
                    provider: "ChatGPT".into(),
                    active: true,
                },
                ModelOption {
                    id: "gpt-6.2-luna".into(),
                    provider: "ChatGPT".into(),
                    active: false,
                },
            ],
            efforts: vec![
                EffortOption {
                    id: "low".into(),
                    label: "low".into(),
                    active: false,
                },
                EffortOption {
                    id: "medium".into(),
                    label: "medium".into(),
                    active: true,
                },
                EffortOption {
                    id: "high".into(),
                    label: "high".into(),
                    active: false,
                },
            ],
            speeds,
        }
    }

    #[test]
    fn client_composer_model_round_trips_and_validates_bindings() {
        let view = sample_view(true, OpenMenu::Model);
        let encoded = serde_json::to_string(&view).unwrap();
        let decoded: View = crate::decode_json(&encoded).unwrap();
        assert_eq!(decoded, view);

        let toggle = view
            .bind(Action::Toggle { menu: Menu::Speed })
            .expect("speed toggle allowed when show_speed is true");
        assert!(view.admits(&toggle));

        let pick_model = view
            .bind(Action::SelectModel {
                id: "gpt-6.2-luna".into(),
                provider: "ChatGPT".into(),
            })
            .expect("offered model allowed");
        assert!(view.admits(&pick_model));

        let pick_effort = view
            .bind(Action::SelectEffort {
                effort: "high".into(),
            })
            .expect("offered effort allowed");
        assert!(view.admits(&pick_effort));

        let pick_speed = view
            .bind(Action::SelectSpeed {
                speed: "fast".into(),
            })
            .expect("offered speed allowed");
        assert!(view.admits(&pick_speed));

        let close = view
            .bind(Action::Close {})
            .expect("close allowed when open");
        assert!(view.admits(&close));
    }

    #[test]
    fn client_composer_model_rejects_stale_removed_unsupported_and_hidden_speed()
     {
        let open = sample_view(true, OpenMenu::Model);
        let stale = Binding {
            revision: "rev-0".into(),
            action: Action::SelectModel {
                id: "gpt-6.2-luna".into(),
                provider: "ChatGPT".into(),
            },
        };
        assert!(!open.admits(&stale));
        assert!(
            open.bind(Action::SelectModel {
                id: "gpt-6.2-removed".into(),
                provider: "ChatGPT".into(),
            })
            .is_none()
        );
        assert!(
            open.bind(Action::SelectModel {
                id: "gpt-6.2-luna".into(),
                provider: "WrongProvider".into(),
            })
            .is_none()
        );
        assert!(
            open.bind(Action::SelectEffort {
                effort: "max".into(),
            })
            .is_none()
        );
        assert!(
            open.bind(Action::SelectSpeed {
                speed: "ultrafast".into(),
            })
            .is_none()
        );

        let hidden_speed = sample_view(false, OpenMenu::None);
        assert!(hidden_speed.speed_label.is_none());
        assert!(
            hidden_speed
                .bind(Action::Toggle { menu: Menu::Speed })
                .is_none()
        );
        assert!(
            hidden_speed
                .bind(Action::SelectSpeed {
                    speed: "standard".into(),
                })
                .is_none()
        );
        assert!(hidden_speed.bind(Action::Close {}).is_none());
    }
}
