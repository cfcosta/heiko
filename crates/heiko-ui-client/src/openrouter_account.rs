//! OpenRouter onboarding and Models-page account selection contract.
//!
//! Ordinary layout, account selection, and sign-in/sign-out intents belong to
//! the client. Browser launch, pasted OAuth callbacks, and external links stay
//! in the trusted native sign-in slot so tokens and callback URLs never enter
//! client view data.

use serde::{Deserialize, Serialize};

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
pub enum Placement {
    Setup,
    Models,
}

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
        let revision = match &action {
            Action::SignIn {} => self.can_sign_in.then_some(&self.revision)?,
            Action::Cancel { attempt } => (self.can_cancel
                && self.phase == SignInPhase::Waiting
                && *attempt == self.attempt)
                .then_some(&self.revision)?,
            Action::Switch { id } => {
                let row = self.accounts.iter().find(|row| &row.id == id)?;
                (row.signed_in && !row.active).then_some(&row.revision)?
            }
            Action::SignOut {} => {
                self.can_sign_out.then_some(&self.revision)?
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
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
        let switch = view
            .bind(Action::Switch {
                id: "digest-b".into(),
            })
            .expect("second same-label account binds");
        assert_eq!(switch.revision, "row-rev-b");
        assert!(view.admits(&switch));

        let stale = Binding {
            revision: "row-rev-old".into(),
            ..switch
        };
        assert!(!view.admits(&stale));
    }

    #[test]
    fn cancel_requires_waiting_phase_and_matching_attempt() {
        let mut view = sample_view();
        assert_eq!(view.bind(Action::Cancel { attempt: 2 }), None);

        view.phase = SignInPhase::Waiting;
        view.can_cancel = true;
        assert_eq!(view.bind(Action::Cancel { attempt: 1 }), None);
        let cancel = view
            .bind(Action::Cancel { attempt: 2 })
            .expect("current attempt cancels");
        assert!(view.admits(&cancel));

        view.attempt = 3;
        assert!(!view.admits(&cancel));
    }

    #[test]
    fn action_deserialization_rejects_unknown_fields() {
        let ok: Action =
            serde_json::from_str(r#"{"kind":"cancel","attempt":4}"#).unwrap();
        assert_eq!(ok, Action::Cancel { attempt: 4 });
        assert!(
            serde_json::from_str::<Action>(
                r#"{"kind":"sign_in","token":"secret"}"#
            )
            .is_err()
        );
    }
}
