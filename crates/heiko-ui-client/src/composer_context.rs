//! Public contract for the composer issue picker and contributed composer
//! bands, hints, replacements, and answer targets.

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

/// One issue offered by the active project's issue picker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IssueOption {
    pub id: String,
    pub title: String,
    pub active: bool,
}

/// A sealed child mount slot for an ordered composer band or replacement.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MountSlot {
    pub mount: String,
    pub owner: String,
}

/// A project-scoped suggestion contributed via `COMPOSER_HINT`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hint {
    pub placeholder: String,
    pub has_prompt: bool,
}

/// An active run-scoped answer target contributed via `COMPOSER_ANSWER`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Answer {
    pub placeholder: String,
    pub owner: String,
    pub action: String,
}

/// Read-only composer context snapshot passed into `Point::Composer`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub show_issue_picker: bool,
    pub issue_picker_open: bool,
    pub selected_issue_label: String,
    #[serde(default)]
    pub issues: Vec<IssueOption>,
    #[serde(default)]
    pub bands: Vec<MountSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replacement: Option<MountSlot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<Hint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<Answer>,
}

/// Typed actions for the composer context surface.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleIssuePicker {},
    SelectIssue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    ApplyHint {},
}

pub type Binding = crate::RevisionBinding<Action>;

/// Luau type declarations exported for `Point::Composer` clients.
pub const LUAU_TYPES: &str = "\
export type ComposerIssueOption = { read id: string, read title: string, read active: boolean }\n\
export type ComposerMountSlot = { read mount: string, read owner: string }\n\
export type ComposerHint = { read placeholder: string, read has_prompt: boolean }\n\
export type ComposerAnswer = { read placeholder: string, read owner: string, read action: string }\n\
export type ComposerContext = {\n\
    read revision: string,\n\
    read project: string?,\n\
    read show_issue_picker: boolean,\n\
    read issue_picker_open: boolean,\n\
    read selected_issue_label: string,\n\
    read issues: { read [number]: ComposerIssueOption },\n\
    read bands: { read [number]: ComposerMountSlot },\n\
    read replacement: ComposerMountSlot?,\n\
    read hint: ComposerHint?,\n\
    read answer: ComposerAnswer?,\n\
}\n\
export type ComposerContextAction =\n\
    | { read kind: \"toggle_issue_picker\" }\n\
    | { read kind: \"select_issue\", read id: string? }\n\
    | { read kind: \"apply_hint\" }\n";

impl View {
    /// Binds an action only when it is currently eligible in this snapshot.
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::ToggleIssuePicker {} => self.show_issue_picker,
            Action::SelectIssue { id } => {
                self.show_issue_picker
                    && self.issue_picker_open
                    && match id {
                        None => true,
                        Some(id) => {
                            self.issues.iter().any(|issue| &issue.id == id)
                        }
                    }
            }
            Action::ApplyHint {} => {
                self.hint.as_ref().is_some_and(|hint| hint.has_prompt)
            }
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_action_deserializes,
        assert_bind_admits_and_rejects_stale,
        assert_rejects_unknown_action_field,
        assert_view_json_roundtrip,
    };

    fn new_run_view() -> View {
        View {
            revision: "rev-1".into(),
            project: Some("work".into()),
            show_issue_picker: true,
            issue_picker_open: true,
            selected_issue_label: "no issue".into(),
            issues: vec![
                IssueOption {
                    id: "is-1".into(),
                    title: "Fix retry jitter".into(),
                    active: false,
                },
                IssueOption {
                    id: "is-2".into(),
                    title: "Port composer context".into(),
                    active: false,
                },
            ],
            bands: Vec::new(),
            replacement: None,
            hint: Some(Hint {
                placeholder: "Retry the flaky sync test".into(),
                has_prompt: true,
            }),
            answer: None,
        }
    }

    #[test]
    fn composer_context_binds_and_admits_only_current_eligible_actions() {
        let view = new_run_view();
        let toggle = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ToggleIssuePicker {},
            "rev-1",
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::SelectIssue { id: None },
            "rev-1",
        );
        let pick_one = assert_bind_admits_and_rejects_stale(
            &view,
            Action::SelectIssue {
                id: Some("is-1".into()),
            },
            "rev-1",
        );
        let apply_hint = assert_bind_admits_and_rejects_stale(
            &view,
            Action::ApplyHint {},
            "rev-1",
        );
        assert!(
            view.bind(Action::SelectIssue {
                id: Some("missing".into()),
            })
            .is_none()
        );

        let mut closed = view.clone();
        closed.issue_picker_open = false;
        assert!(closed.bind(Action::ToggleIssuePicker {}).is_some());
        assert!(closed.bind(Action::SelectIssue { id: None }).is_none());
        assert!(!closed.admits(&pick_one));

        let mut removed = view.clone();
        removed.issues.retain(|issue| issue.id != "is-1");
        assert!(!removed.admits(&pick_one));

        let mut run_mode = view.clone();
        run_mode.show_issue_picker = false;
        assert!(run_mode.bind(Action::ToggleIssuePicker {}).is_none());
        assert!(!run_mode.admits(&toggle));

        let mut empty_hint = view;
        empty_hint.hint = Some(Hint {
            placeholder: "Empty prompt".into(),
            has_prompt: false,
        });
        assert!(empty_hint.bind(Action::ApplyHint {}).is_none());
        assert!(!empty_hint.admits(&apply_hint));
    }

    #[test]
    fn composer_context_json_round_trip_and_action_decoding() {
        let view = View {
            bands: vec![MountSlot {
                mount: "plugin/composer-band/0/heiko-goal".into(),
                owner: "heiko-goal".into(),
            }],
            replacement: Some(MountSlot {
                mount: "plugin/composer-replacement".into(),
                owner: "custom-composer".into(),
            }),
            answer: Some(Answer {
                placeholder: "Or answer in your own words".into(),
                owner: "heiko-ask".into(),
                action: "own".into(),
            }),
            ..new_run_view()
        };
        assert_view_json_roundtrip(&view);

        for (raw, expected) in [
            (
                r#"{"kind":"toggle_issue_picker"}"#,
                Action::ToggleIssuePicker {},
            ),
            (
                r#"{"kind":"select_issue"}"#,
                Action::SelectIssue { id: None },
            ),
            (
                r#"{"kind":"select_issue","id":"is-2"}"#,
                Action::SelectIssue {
                    id: Some("is-2".into()),
                },
            ),
            (r#"{"kind":"apply_hint"}"#, Action::ApplyHint {}),
        ] {
            assert_action_deserializes(raw, expected);
        }
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"select_issue","extra":1}"#,
        );
    }
}
