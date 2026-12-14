//! OpenRouter onboarding and Models-page account selection contract.
//!
//! Ordinary layout, account selection, and sign-in/sign-out intents belong to
//! the client. Browser launch, pasted OAuth callbacks, and external links stay
//! in the trusted native sign-in slot so tokens and callback URLs never enter
//! client view data.

use serde::{Deserialize, Serialize};

pub use crate::oauth_account::Placement;
use crate::{
    common::impl_revision_view,
    oauth_account::{CoreAction, CoreState, OAuthAccountRow, bind_oauth_core},
};

pub const LUAU_TYPES: &str = concat!(
    "export type OpenRouterPlacement = \"setup\" | \"models\"\n",
    "export type OpenRouterSignInPhase = \"idle\" | \"waiting\" | \"connected\" | \"failed\"\n",
    "export type OpenRouterAccountRow = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read label: string,\n",
    "    read detail: string?,\n",
    "    read active: boolean,\n",
    "    read signed_in: boolean,\n",
    "}\n",
    "export type OpenRouterAccountView = {\n",
    "    read revision: string,\n",
    "    read placement: OpenRouterPlacement,\n",
    "    read attempt: number,\n",
    "    read phase: OpenRouterSignInPhase,\n",
    "    read summary: string,\n",
    "    read error: string?,\n",
    "    read accounts: { read [number]: OpenRouterAccountRow },\n",
    "    read can_sign_in: boolean,\n",
    "    read can_cancel: boolean,\n",
    "    read can_sign_out: boolean,\n",
    "    read has_signin_slot: boolean,\n",
    "}\n",
    "export type OpenRouterAccountAction =\n",
    "    | { read kind: \"sign_in\" }\n",
    "    | { read kind: \"cancel\", read attempt: number }\n",
    "    | { read kind: \"switch\", read id: string }\n",
    "    | { read kind: \"sign_out\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInPhase {
    Idle,
    Waiting,
    Connected,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRow {
    pub id: String,
    pub revision: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    pub active: bool,
    pub signed_in: bool,
}

impl OAuthAccountRow for AccountRow {
    fn id(&self) -> &str {
        &self.id
    }

    fn revision(&self) -> &str {
        &self.revision
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn can_switch_to(&self) -> bool {
        self.signed_in && !self.active
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub attempt: u64,
    pub phase: SignInPhase,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub accounts: Vec<AccountRow>,
    pub can_sign_in: bool,
    pub can_cancel: bool,
    pub can_sign_out: bool,
    pub has_signin_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SignIn {},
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
            Action::SignIn {} => CoreAction::SignIn(self.can_sign_in),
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
            phase: SignInPhase::Connected,
            summary: "Runs use OpenRouter (Work)".into(),
            error: None,
            accounts: vec![
                AccountRow {
                    id: "digest-a".into(),
                    revision: "row-rev-a".into(),
                    label: "Work".into(),
                    detail: Some("Active".into()),
                    active: true,
                    signed_in: true,
                },
                AccountRow {
                    id: "digest-b".into(),
                    revision: "row-rev-b".into(),
                    label: "Work".into(),
                    detail: Some("Signed in".into()),
                    active: false,
                    signed_in: true,
                },
                AccountRow {
                    id: "digest-c".into(),
                    revision: "row-rev-c".into(),
                    label: "Old".into(),
                    detail: Some("Signed out".into()),
                    active: false,
                    signed_in: false,
                },
            ],
            can_sign_in: true,
            can_cancel: false,
            can_sign_out: true,
            has_signin_slot: true,
        }
    }

    #[test]
    fn binds_same_label_account_by_exact_id_and_rejects_inactive_or_stale() {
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
            "signed-out account cannot be switched to"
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
            r#"{"kind":"cancel","attempt":4}"#,
            Action::Cancel { attempt: 4 },
        );
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"sign_in","token":"secret"}"#,
        );
    }
}
