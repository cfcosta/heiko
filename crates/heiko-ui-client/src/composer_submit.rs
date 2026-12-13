//! Public contract for composer Send and Save controls bound to the exact
//! submitted composer revision (issue #339).
//!
//! Raw draft text is never exposed in [`View`]. Instead, [`View::draft_version`]
//! carries an opaque canonical digest of `(draft_key, text, attachments,
//! selected_issue, model_choice)` so every Send, Save, and Retry action is
//! pinned to the exact revision the user submitted.

use serde::{Deserialize, Serialize};

use crate::composer;

pub const LUAU_TYPES: &str = concat!(
    "export type ComposerSubmitMode = \"new_run\" | \"run\" | \"preview\"\n",
    "export type ComposerSubmitSaveState =\n",
    "    | { read kind: \"hidden\" }\n",
    "    | { read kind: \"ready\" }\n",
    "    | { read kind: \"saving\", read request: string }\n",
    "    | { read kind: \"failed\", read error: string, read can_restore: boolean }\n",
    "export type ComposerSubmit = {\n",
    "    read mode: ComposerSubmitMode,\n",
    "    read project: string,\n",
    "    read target_run: string?,\n",
    "    read draft_key: string,\n",
    "    read draft_version: string,\n",
    "    read revision: string,\n",
    "    read can_send: boolean,\n",
    "    read send_label: string,\n",
    "    read offline_blocked: boolean,\n",
    "    read ime_or_menu_owns_enter: boolean,\n",
    "    read attachment_count: number,\n",
    "    read selected_issue: string?,\n",
    "    read model_id: string,\n",
    "    read save_state: ComposerSubmitSaveState,\n",
    "}\n",
    "export type ComposerSubmitAction =\n",
    "    | {\n",
    "        read kind: \"send\",\n",
    "        read draft_key: string,\n",
    "        read draft_version: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"save\",\n",
    "        read draft_key: string,\n",
    "        read draft_version: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"retry_save\",\n",
    "        read draft_key: string,\n",
    "        read draft_version: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"restore_saved_draft\",\n",
    "        read draft_key: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"dismiss_save\",\n",
    "        read draft_key: string,\n",
    "        read revision: string,\n",
    "    }\n",
);

/// Current Save-for-later lifecycle state for the active composer draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SaveState {
    Hidden,
    Ready,
    Saving { request: String },
    Failed { error: String, can_restore: bool },
}

/// Bounded read-only projection of composer submit and save eligibility.
///
/// Raw draft text stays inside native local edit state and CRDT storage and
/// is never exposed here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub mode: composer::Mode,
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_run: Option<String>,
    pub draft_key: String,
    pub draft_version: String,
    pub revision: String,
    pub can_send: bool,
    pub send_label: String,
    pub offline_blocked: bool,
    pub ime_or_menu_owns_enter: bool,
    pub attachment_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_issue: Option<String>,
    pub model_id: String,
    pub save_state: SaveState,
}

/// Revision-pinned composer submit and save actions.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Send {
        draft_key: String,
        draft_version: String,
        revision: String,
    },
    Save {
        draft_key: String,
        draft_version: String,
        revision: String,
    },
    RetrySave {
        draft_key: String,
        draft_version: String,
        revision: String,
    },
    RestoreSavedDraft {
        draft_key: String,
        revision: String,
    },
    DismissSave {
        draft_key: String,
        revision: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    /// Binds an action only when it matches this snapshot's exact draft key,
    /// draft version (when applicable), revision, and current eligibility.
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.draft_key.is_empty()
            || self.draft_version.is_empty()
            || self.revision.is_empty()
        {
            return None;
        }
        let allowed = match &action {
            Action::Send {
                draft_key,
                draft_version,
                revision,
            } => {
                self.can_send
                    && !self.offline_blocked
                    && !self.ime_or_menu_owns_enter
                    && draft_key == &self.draft_key
                    && draft_version == &self.draft_version
                    && revision == &self.revision
            }
            Action::Save {
                draft_key,
                draft_version,
                revision,
            } => {
                matches!(self.save_state, SaveState::Ready)
                    && !self.offline_blocked
                    && !self.ime_or_menu_owns_enter
                    && draft_key == &self.draft_key
                    && draft_version == &self.draft_version
                    && revision == &self.revision
            }
            Action::RetrySave {
                draft_key,
                draft_version,
                revision,
            } => {
                matches!(self.save_state, SaveState::Failed { .. })
                    && !self.offline_blocked
                    && !self.ime_or_menu_owns_enter
                    && draft_key == &self.draft_key
                    && draft_version == &self.draft_version
                    && revision == &self.revision
            }
            Action::RestoreSavedDraft {
                draft_key,
                revision,
            } => {
                matches!(
                    self.save_state,
                    SaveState::Failed {
                        can_restore: true,
                        ..
                    }
                ) && draft_key == &self.draft_key
                    && revision == &self.revision
            }
            Action::DismissSave {
                draft_key,
                revision,
            } => {
                matches!(self.save_state, SaveState::Failed { .. })
                    && draft_key == &self.draft_key
                    && revision == &self.revision
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_new_run_view() -> View {
        View {
            mode: composer::Mode::NewRun,
            project: "work".into(),
            target_run: None,
            draft_key: "new-run:work".into(),
            draft_version: "dv-1".into(),
            revision: "rev-1".into(),
            can_send: true,
            send_label: "Start".into(),
            offline_blocked: false,
            ime_or_menu_owns_enter: false,
            attachment_count: 1,
            selected_issue: Some("is-1".into()),
            model_id: "gpt-5.4".into(),
            save_state: SaveState::Ready,
        }
    }

    #[test]
    fn composer_submit_binds_exact_revision_and_rejects_drift_or_blockers() {
        let view = sample_new_run_view();
        let send = view
            .bind(Action::Send {
                draft_key: "new-run:work".into(),
                draft_version: "dv-1".into(),
                revision: "rev-1".into(),
            })
            .expect("exact send binds");
        let save = view
            .bind(Action::Save {
                draft_key: "new-run:work".into(),
                draft_version: "dv-1".into(),
                revision: "rev-1".into(),
            })
            .expect("exact save binds");
        assert!(view.admits(&send));
        assert!(view.admits(&save));

        // Drifted draft_version, revision, or draft_key must not bind.
        assert!(
            view.bind(Action::Send {
                draft_key: "new-run:work".into(),
                draft_version: "dv-stale".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Send {
                draft_key: "new-run:work".into(),
                draft_version: "dv-1".into(),
                revision: "rev-stale".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Save {
                draft_key: "new-run:other".into(),
                draft_version: "dv-1".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // IME or slash/popover owning Enter blocks Send and Save.
        let mut ime = view.clone();
        ime.ime_or_menu_owns_enter = true;
        assert!(!ime.admits(&send));
        assert!(!ime.admits(&save));

        // Offline blocks Send and Save.
        let mut offline = view.clone();
        offline.offline_blocked = true;
        assert!(!offline.admits(&send));
        assert!(!offline.admits(&save));

        // Newer draft version invalidates prior Send and Save bindings.
        let mut edited = view.clone();
        edited.draft_version = "dv-2".into();
        edited.revision = "rev-2".into();
        assert!(!edited.admits(&send));
        assert!(!edited.admits(&save));

        // Saving in-flight rejects Save, RetrySave, RestoreSavedDraft, DismissSave.
        let mut saving = view;
        saving.save_state = SaveState::Saving {
            request: "req-1".into(),
        };
        assert!(!saving.admits(&save));
        assert!(
            saving
                .bind(Action::RetrySave {
                    draft_key: "new-run:work".into(),
                    draft_version: "dv-1".into(),
                    revision: "rev-1".into(),
                })
                .is_none()
        );
        assert!(
            saving
                .bind(Action::DismissSave {
                    draft_key: "new-run:work".into(),
                    revision: "rev-1".into(),
                })
                .is_none()
        );
    }

    #[test]
    fn composer_submit_failed_save_binds_retry_restore_and_dismiss() {
        let mut view = sample_new_run_view();
        view.save_state = SaveState::Failed {
            error: "Issue storage offline".into(),
            can_restore: true,
        };

        let retry = view
            .bind(Action::RetrySave {
                draft_key: "new-run:work".into(),
                draft_version: "dv-1".into(),
                revision: "rev-1".into(),
            })
            .expect("retry binds when failed");
        let restore = view
            .bind(Action::RestoreSavedDraft {
                draft_key: "new-run:work".into(),
                revision: "rev-1".into(),
            })
            .expect("restore binds when can_restore=true");
        let dismiss = view
            .bind(Action::DismissSave {
                draft_key: "new-run:work".into(),
                revision: "rev-1".into(),
            })
            .expect("dismiss binds when failed");
        assert!(view.admits(&retry));
        assert!(view.admits(&restore));
        assert!(view.admits(&dismiss));

        // Save is not admitted while Failed (RetrySave is the explicit action).
        assert!(
            view.bind(Action::Save {
                draft_key: "new-run:work".into(),
                draft_version: "dv-1".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // When can_restore is false, RestoreSavedDraft is rejected while DismissSave stays allowed.
        let mut no_restore = view;
        no_restore.save_state = SaveState::Failed {
            error: "Issue storage offline".into(),
            can_restore: false,
        };
        assert!(!no_restore.admits(&restore));
        assert!(no_restore.admits(&dismiss));
    }

    #[test]
    fn composer_submit_json_roundtrip_and_unknown_field_rejection() {
        let view = sample_new_run_view();
        let encoded = serde_json::to_string(&view).unwrap();
        let decoded: View = crate::decode_json(&encoded).unwrap();
        assert_eq!(decoded, view);
        assert!(!encoded.contains("\"text\""));

        let action_json = r#"{"kind":"send","draft_key":"new-run:work","draft_version":"dv-1","revision":"rev-1"}"#;
        let action: Action = crate::decode_json(action_json).unwrap();
        assert!(view.bind(action).is_some());

        let with_extra = r#"{"kind":"send","draft_key":"new-run:work","draft_version":"dv-1","revision":"rev-1","text":"leak"}"#;
        assert!(crate::decode_json::<Action>(with_extra).is_err());
    }
}
