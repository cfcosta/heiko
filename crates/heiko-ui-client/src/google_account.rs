//! Google AI Ultra onboarding and Models-page account selection contract.
//!
//! Ordinary layout, account selection, and sign-in/sign-out intents belong to
//! the client while preserving the exact `force_consent` choice. Browser
//! launch, pasted OAuth callbacks, and external links stay in the trusted
//! native sign-in slot so tokens and callback URLs never enter client view
//! data.

use serde::{Deserialize, Serialize};

pub use crate::oauth_account::{Placement, SignedInAccountRow as AccountRow};
use crate::{
    common::impl_revision_view,
    oauth_account::{CoreAction, CoreState, bind_oauth_core},
};

pub const LUAU_TYPES: &str = concat!(
    "export type GoogleAccountPlacement = \"setup\" | \"models\"\n",
    "export type GoogleSignInPhase = \"unconfigured\" | \"idle\" | \"waiting\" | \"connected\" | \"failed\"\n",
    "export type GoogleAccountRow = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read label: string,\n",
    "    read active: boolean,\n",
    "    read signed_in: boolean,\n",
    "}\n",
    "export type GoogleAccount = {\n",
    "    read revision: string,\n",
    "    read placement: GoogleAccountPlacement,\n",
    "    read attempt: number,\n",
    "    read configured: boolean,\n",
    "    read phase: GoogleSignInPhase,\n",
    "    read summary: string,\n",
    "    read error: string?,\n",
    "    read accounts: { read [number]: GoogleAccountRow },\n",
    "    read can_sign_in: boolean,\n",
    "    read can_retry_force_consent: boolean,\n",
    "    read can_cancel: boolean,\n",
    "    read can_sign_out: boolean,\n",
    "    read has_signin_slot: boolean,\n",
    "}\n",
    "export type GoogleAccountAction =\n",
    "    | { read kind: \"sign_in\", read force_consent: boolean }\n",
    "    | { read kind: \"cancel\", read attempt: number }\n",
    "    | { read kind: \"switch\", read id: string }\n",
    "    | { read kind: \"sign_out\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInPhase {
    Unconfigured,
    Idle,
    Waiting,
    Connected,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub attempt: u64,
    pub configured: bool,
    pub phase: SignInPhase,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub accounts: Vec<AccountRow>,
    pub can_sign_in: bool,
    pub can_retry_force_consent: bool,
    pub can_cancel: bool,
    pub can_sign_out: bool,
    pub has_signin_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SignIn { force_consent: bool },
    Cancel { attempt: u64 },
    Switch { id: String },
    SignOut {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let state = CoreState {
            revision: &self.revision,
            attempt: self.attempt,
            is_waiting: self.phase == SignInPhase::Waiting,
            can_cancel: self.can_cancel,
            can_sign_out: self.can_sign_out,
            accounts: &self.accounts,
        };
        let core = match &action {
            Action::SignIn { force_consent } => {
                let allowed = if *force_consent {
                    self.configured
                        && self.can_retry_force_consent
                        && self.phase == SignInPhase::Failed
                } else {
                    self.configured
                        && self.can_sign_in
                        && !matches!(
                            self.phase,
                            SignInPhase::Unconfigured | SignInPhase::Waiting
                        )
                };
                CoreAction::SignIn(allowed)
            }
            Action::Cancel { attempt } => {
                CoreAction::Cancel { attempt: *attempt }
            }
            Action::Switch { id } => CoreAction::Switch { id },
            Action::SignOut {} => CoreAction::SignOut,
        };
        let revision = bind_oauth_core(&state, core)?;
        Some(Binding {
            action,
            revision: revision.to_owned(),
        })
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
    };

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            placement: Placement::Models,
            attempt: 2,
            configured: true,
            phase: SignInPhase::Connected,
            summary: "Runs use Google AI Ultra (me@example.com)".into(),
            error: None,
            accounts: vec![
                AccountRow {
                    id: "digest-a".into(),
                    revision: "row-rev-a".into(),
                    label: "me@example.com".into(),
                    active: true,
                    signed_in: true,
                },
                AccountRow {
                    id: "digest-b".into(),
                    revision: "row-rev-b".into(),
                    label: "me@example.com".into(),
                    active: false,
                    signed_in: true,
                },
                AccountRow {
                    id: "digest-c".into(),
                    revision: "row-rev-c".into(),
                    label: "expired@example.com".into(),
                    active: false,
                    signed_in: false,
                },
            ],
            can_sign_in: true,
            can_retry_force_consent: false,
            can_cancel: false,
            can_sign_out: true,
            has_signin_slot: true,
        }
    }

    #[test]
    fn preserves_force_consent_choice_and_blocks_escalation() {
        let mut view = sample_view();
        let normal = view
            .bind(Action::SignIn {
                force_consent: false,
            })
            .expect("normal sign-in binds");
        assert!(view.admits(&normal));
        assert_eq!(
            view.bind(Action::SignIn {
                force_consent: true,
            }),
            None,
            "cannot force consent outside failed retry"
        );

        view.phase = SignInPhase::Failed;
        view.can_retry_force_consent = true;
        let retry = view
            .bind(Action::SignIn {
                force_consent: true,
            })
            .expect("failed retry with force_consent binds");
        assert!(view.admits(&retry));

        view.configured = false;
        assert_eq!(
            view.bind(Action::SignIn {
                force_consent: true,
            }),
            None,
            "unconfigured host rejects force_consent retry"
        );
        assert_eq!(
            view.bind(Action::SignIn {
                force_consent: false,
            }),
            None,
            "unconfigured host rejects sign-in"
        );
    }

    #[test]
    fn binds_same_label_account_by_exact_id_and_rejects_expired_or_stale() {
        let view = sample_view();
        assert_eq!(
            view.bind(Action::Switch {
                id: "digest-a".into()
            }),
            None,
            "active account cannot be switched to"
        );
        assert_eq!(
            view.bind(Action::Switch {
                id: "digest-c".into()
            }),
            None,
            "expired/signed-out account cannot be switched to"
        );
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::Switch {
                id: "digest-b".into(),
            },
            "row-rev-b",
        );
    }

    #[test]
    fn cancel_requires_waiting_phase_and_matching_attempt() {
        let mut view = sample_view();
        assert_eq!(view.bind(Action::Cancel { attempt: 2 }), None);

        view.phase = SignInPhase::Waiting;
        view.can_cancel = true;
        assert_eq!(view.bind(Action::Cancel { attempt: 1 }), None);
        let cancel = assert_bind_admits_and_rejects_stale(
            &view,
            Action::Cancel { attempt: 2 },
            "rev-1",
        );

        view.attempt = 3;
        assert!(!view.admits(&cancel));
    }

    #[test]
    fn action_deserialization_rejects_unknown_fields() {
        assert_action_deserializes(
            r#"{"kind":"sign_in","force_consent":true}"#,
            Action::SignIn {
                force_consent: true,
            },
        );
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"sign_in","force_consent":false,"token":"ya29.secret"}"#,
        );
    }
}
