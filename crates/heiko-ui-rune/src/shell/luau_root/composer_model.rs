//! Captures composer model/effort/speed state and guards composer picker actions.

use heiko_ui_client::composer_model::{
    Action,
    Binding,
    EffortOption,
    Menu,
    ModelOption,
    OpenMenu,
    SpeedOption,
    View,
};
use heiko_ui_state::models::{Effort, Speed};
use rune::Tx;

use super::canonical_digest as digest;
use crate::{RuneShellState, ShellAction, machines::ComposerPopover};

pub(crate) const COMPOSER_INPUT_KEY: &str = "composer-input";
const DEFAULT_MODEL_LABEL: &str = "gpt-6.2-sol";
const COMPOSER_EFFORTS: [Effort; 4] =
    [Effort::Low, Effort::Medium, Effort::High, Effort::Max];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComposerModel {
    pub(crate) view: View,
}

impl ComposerModel {
    /// Captures the bounded model, effort, and conditional speed state for the
    /// active composer without exposing draft text or internal catalog objects.
    pub(crate) fn capture(state: &RuneShellState) -> Self {
        let models: Vec<ModelOption> = state
            .models
            .iter()
            .map(|entry| ModelOption {
                id: entry.id.clone(),
                provider: entry.provider.clone(),
                active: entry.active,
            })
            .collect();

        let model_label = state
            .models
            .iter()
            .find(|entry| entry.active)
            .or_else(|| state.models.first())
            .map(|entry| entry.id.clone())
            .unwrap_or_else(|| DEFAULT_MODEL_LABEL.to_owned());

        let supported_efforts = offered_efforts(state, &model_label);
        let efforts: Vec<EffortOption> = supported_efforts
            .into_iter()
            .map(|effort| {
                let label = effort.label().to_owned();
                EffortOption {
                    id: label.clone(),
                    label,
                    active: state.selected_effort == effort,
                }
            })
            .collect();
        let effort_label = state.selected_effort.label().to_owned();

        let speeds: Vec<SpeedOption> = state
            .composer_speeds()
            .map(|speed| {
                let label = speed.label().to_owned();
                SpeedOption {
                    id: label.to_ascii_lowercase(),
                    label,
                    detail: if speed.is_standard() {
                        "Default speed".to_owned()
                    } else {
                        "Increased usage".to_owned()
                    },
                    active: state.selected_speed == speed,
                }
            })
            .collect();
        let show_speed = speeds.len() > 1;
        let speed_label =
            show_speed.then(|| state.selected_speed.label().to_owned());

        let open = match state.composer_popover {
            ComposerPopover::Model if !models.is_empty() => OpenMenu::Model,
            ComposerPopover::Effort => OpenMenu::Effort,
            ComposerPopover::Speed if show_speed => OpenMenu::Speed,
            ComposerPopover::Closed
            | ComposerPopover::Model
            | ComposerPopover::Speed
            | ComposerPopover::Issue
            | ComposerPopover::Mention
            | ComposerPopover::Slash => OpenMenu::None,
        };

        let revision = digest((
            &model_label,
            &effort_label,
            &speed_label,
            show_speed,
            open,
            &models,
            &efforts,
            &speeds,
        ));

        Self {
            view: View {
                revision,
                model_label,
                effort_label,
                speed_label,
                show_speed,
                open,
                models,
                efforts,
                speeds,
            },
        }
    }

    /// Returns whether `binding` matches this captured composer snapshot.
    pub(crate) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    /// Validates `binding` against both the rendered snapshot and live shell
    /// state before mutating model, effort, speed, or popover state.
    pub(crate) fn apply(
        &self,
        state: &mut RuneShellState,
        binding: &Binding,
        tx: Option<&mut Tx>,
    ) -> bool {
        if !self.admits(binding) {
            return false;
        }
        let live = Self::capture(state);
        if !live.admits(binding) {
            return false;
        }

        match &binding.action {
            Action::Toggle { menu } => match menu {
                Menu::Model => {
                    state.apply(ShellAction::ToggleComposerPopover(
                        ComposerPopover::Model,
                    ));
                    true
                }
                Menu::Effort => {
                    state.apply(ShellAction::ToggleComposerPopover(
                        ComposerPopover::Effort,
                    ));
                    true
                }
                Menu::Speed => {
                    if !live.view.show_speed {
                        return false;
                    }
                    state.apply(ShellAction::ToggleComposerPopover(
                        ComposerPopover::Speed,
                    ));
                    true
                }
            },
            Action::SelectModel { id, provider } => {
                if !state
                    .models
                    .iter()
                    .any(|entry| entry.id == *id && entry.provider == *provider)
                {
                    return false;
                }
                state.request_default_model(id, None);
                restore_composer_focus(state, tx);
                true
            }
            Action::SelectEffort { effort } => {
                let Some(parsed) = parse_composer_effort(effort) else {
                    return false;
                };
                if !live.view.efforts.iter().any(|opt| opt.id == *effort) {
                    return false;
                }
                state.apply(ShellAction::SetEffort(parsed));
                restore_composer_focus(state, tx);
                true
            }
            Action::SelectSpeed { speed } => {
                if !live.view.show_speed {
                    return false;
                }
                let Some(parsed) = parse_composer_speed(speed) else {
                    return false;
                };
                if !state.composer_speeds().any(|offered| offered == parsed) {
                    return false;
                }
                state.apply(ShellAction::SetSpeed(parsed));
                restore_composer_focus(state, tx);
                true
            }
            Action::Close {} => {
                state.composer_popover.close();
                restore_composer_focus(state, tx);
                true
            }
        }
    }
}

fn offered_efforts(state: &RuneShellState, model_id: &str) -> Vec<Effort> {
    let declared = state.with_workspace(|ws| {
        ws.synced
            .catalog
            .models
            .find(model_id)
            .map(|option| option.efforts.clone())
            .unwrap_or_default()
    });
    if declared.is_empty() {
        return COMPOSER_EFFORTS.to_vec();
    }
    let allowed: Vec<Effort> = declared.into_iter().map(Effort::of).collect();
    let filtered: Vec<Effort> = COMPOSER_EFFORTS
        .into_iter()
        .filter(|effort| allowed.contains(effort))
        .collect();
    if filtered.is_empty() {
        COMPOSER_EFFORTS.to_vec()
    } else {
        filtered
    }
}

fn parse_composer_effort(label: &str) -> Option<Effort> {
    let effort = Effort::parse(label)?;
    COMPOSER_EFFORTS.contains(&effort).then_some(effort)
}

fn parse_composer_speed(id: &str) -> Option<Speed> {
    match id {
        "standard" => Some(Speed::Standard),
        "fast" => Some(Speed::Fast),
        "ultrafast" => Some(Speed::Ultrafast),
        _ => None,
    }
}

fn restore_composer_focus(state: &mut RuneShellState, tx: Option<&mut Tx>) {
    state.focus_plugin_composer = true;
    if let Some(tx) = tx {
        tx.focus_when_shown(COMPOSER_INPUT_KEY, false);
    }
}
