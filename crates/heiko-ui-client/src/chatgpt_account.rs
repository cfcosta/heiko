//! ChatGPT onboarding and Models-page account and plan-usage contract (#369).
//!
//! Ordinary layout, account selection, and sign-in/plan-usage intents belong to
//! the client. Browser launch, pasted OAuth callbacks, and external links stay
//! in the trusted native sign-in slot so tokens and callback URLs never enter
//! client view data. Consent escalation is rejected structurally: `consent = true`
//! is admitted only when plan use is explicitly disabled on the target account.

use serde::{Deserialize, Serialize};

pub use crate::oauth_account::Placement;
use crate::{
    common::impl_revision_view,
    oauth_account::{
        CoreAction,
        CoreState,
        OAuthAccountRow,
        bind_oauth_core,
        find_account_revision,
    },
};

pub const LUAU_TYPES: &str = concat!(
    "export type ChatGptAccountPlacement = \"setup\" | \"models\"\n",
    "export type ChatGptSignInPhase =\n",
    "    | \"idle\"\n",
    "    | \"waiting\"\n",
    "    | \"connected\"\n",
    "    | \"plan_disabled\"\n",
    "    | \"not_eligible\"\n",
    "    | \"failed\"\n",
    "export type ChatGptAccountState = \"plan\" | \"plan_disabled\" | \"signed_out\"\n",
    "export type ChatGptAccountRow = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read label: string,\n",
    "    read state: ChatGptAccountState,\n",
    "    read active: boolean,\n",
    "}\n",
    "export type ChatGptAccount = {\n",
    "    read revision: string,\n",
    "    read placement: ChatGptAccountPlacement,\n",
    "    read attempt: number,\n",
    "    read phase: ChatGptSignInPhase,\n",
    "    read summary: string,\n",
    "    read active_account: string?,\n",
    "    read error: string?,\n",
    "    read ineligible_detail: string?,\n",
    "    read accounts: { read [number]: ChatGptAccountRow },\n",
    "    read can_sign_in: boolean,\n",
    "    read can_enable_plan_use: boolean,\n",
    "    read can_reauth: boolean,\n",
    "    read can_cancel: boolean,\n",
    "    read can_sign_out: boolean,\n",
    "    read can_continue: boolean,\n",
    "    read has_signin_slot: boolean,\n",
    "}\n",
    "export type ChatGptAccountAction =\n",
    "    | { read kind: \"sign_in\", read account: string?, read consent: boolean }\n",
    "    | { read kind: \"cancel\", read attempt: number }\n",
    "    | { read kind: \"switch\", read id: string }\n",
    "    | { read kind: \"sign_out\" }\n",
    "    | { read kind: \"continue\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignInPhase {
    Idle,
    Waiting,
    Connected,
    PlanDisabled,
    NotEligible,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountState {
    Plan,
    PlanDisabled,
    SignedOut,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountRow {
    pub id: String,
    pub revision: String,
    pub label: String,
    pub state: AccountState,
    pub active: bool,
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
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub attempt: u64,
    pub phase: SignInPhase,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_account: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ineligible_detail: Option<String>,
    pub accounts: Vec<AccountRow>,
    pub can_sign_in: bool,
    pub can_enable_plan_use: bool,
    pub can_reauth: bool,
    pub can_cancel: bool,
    pub can_sign_out: bool,
    pub can_continue: bool,
    pub has_signin_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SignIn {
        #[serde(default)]
        account: Option<String>,
        consent: bool,
    },
    Cancel {
        attempt: u64,
    },
    Switch {
        id: String,
    },
    SignOut {},
    Continue {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let state = CoreState {
            revision: &self.revision,
            attempt: self.attempt,
            is_waiting: self.phase == SignInPhase::Waiting,
            can_cancel: self.can_cancel,
            can_sign_out: self.can_sign_out,
            accounts: &self.accounts,
        };
        let revision = match &action {
            Action::SignIn { account, consent } => {
                if self.phase == SignInPhase::Waiting {
                    return None;
                }
                match (account, *consent) {
                    (None, true) => self
                        .can_enable_plan_use
                        .then_some(self.revision.as_str())?,
                    (Some(id), true) => {
                        self.can_enable_plan_use.then(|| {
                            find_account_revision(&self.accounts, id, |row| {
                                row.state == AccountState::PlanDisabled
                            })
                        })??
                    }
                    (None, false) => (self.can_sign_in || self.can_reauth)
                        .then_some(self.revision.as_str())?,
                    (Some(id), false) => (self.can_sign_in || self.can_reauth)
                        .then(|| {
                            find_account_revision(&self.accounts, id, |row| {
                                row.state == AccountState::SignedOut
                            })
                        })??,
                }
            }
            Action::Cancel { attempt } => bind_oauth_core(
                &state,
                CoreAction::Cancel { attempt: *attempt },
            )?,
            Action::Switch { id } => {
                bind_oauth_core(&state, CoreAction::Switch { id })?
            }
            Action::SignOut {} => bind_oauth_core(&state, CoreAction::SignOut)?,
            Action::Continue {} => (self.can_continue
                && self.placement == Placement::Setup
                && self.phase == SignInPhase::Connected)
                .then_some(self.revision.as_str())?,
        };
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

    fn sample_models_view() -> View {
        View {
            revision: "rev-1".into(),
            placement: Placement::Models,
            attempt: 2,
            phase: SignInPhase::PlanDisabled,
            summary: "Plan use isn't enabled. Enable it to run tasks.".into(),
            active_account: Some("alice@example.com".into()),
            error: None,
            ineligible_detail: None,
            accounts: vec![
                AccountRow {
                    id: "digest-plan".into(),
                    revision: "row-rev-plan".into(),
                    label: "work@example.com".into(),
                    state: AccountState::Plan,
                    active: false,
                },
                AccountRow {
                    id: "digest-disabled".into(),
                    revision: "row-rev-disabled".into(),
                    label: "alice@example.com".into(),
                    state: AccountState::PlanDisabled,
                    active: true,
                },
                AccountRow {
                    id: "digest-signed-out".into(),
                    revision: "row-rev-signed-out".into(),
                    label: "old@example.com".into(),
                    state: AccountState::SignedOut,
                    active: false,
                },
            ],
            can_sign_in: true,
            can_enable_plan_use: true,
            can_reauth: false,
            can_cancel: false,
            can_sign_out: true,
            can_continue: false,
            has_signin_slot: false,
        }
    }

    #[test]
    fn binds_three_account_states_and_prevents_consent_escalation() {
        let view = sample_models_view();

        // Active PlanDisabled admits explicit consent = true.
        let enable = view
            .bind(Action::SignIn {
                account: None,
                consent: true,
            })
            .expect("plan disabled admits consent=true");
        assert!(view.admits(&enable));

        // Targeting the PlanDisabled account specifically also binds to its row revision.
        let enable_target = view
            .bind(Action::SignIn {
                account: Some("digest-disabled".into()),
                consent: true,
            })
            .expect("targeted plan-disabled account admits consent=true");
        assert_eq!(enable_target.revision, "row-rev-disabled");

        // Targeting a SignedOut or Plan account with consent=true MUST be rejected.
        assert_eq!(
            view.bind(Action::SignIn {
                account: Some("digest-signed-out".into()),
                consent: true,
            }),
            None
        );
        assert_eq!(
            view.bind(Action::SignIn {
                account: Some("digest-plan".into()),
                consent: true,
            }),
            None
        );

        // Switching to any inactive account (Plan or SignedOut) is admitted; active is rejected.
        assert_eq!(
            view.bind(Action::Switch {
                id: "digest-disabled".into()
            }),
            None
        );
        let to_plan = view
            .bind(Action::Switch {
                id: "digest-plan".into(),
            })
            .expect("inactive Plan account switches");
        assert_eq!(to_plan.revision, "row-rev-plan");
        let to_signed_out = view
            .bind(Action::Switch {
                id: "digest-signed-out".into(),
            })
            .expect("inactive SignedOut account switches");
        assert_eq!(to_signed_out.revision, "row-rev-signed-out");

        // Once active account changes to SignedOut, consent=true is rejected and reauth uses consent=false.
        let mut signed_out_view = view.clone();
        signed_out_view.revision = "rev-2".into();
        signed_out_view.phase = SignInPhase::Idle;
        signed_out_view.can_enable_plan_use = false;
        signed_out_view.can_reauth = true;
        assert!(!signed_out_view.admits(&enable));
        assert_eq!(
            signed_out_view.bind(Action::SignIn {
                account: None,
                consent: true,
            }),
            None
        );
        assert!(
            signed_out_view
                .bind(Action::SignIn {
                    account: Some("digest-signed-out".into()),
                    consent: false,
                })
                .is_some()
        );
    }

    #[test]
    fn cancel_continue_and_sign_out_reject_stale_revisions_and_attempts() {
        let mut view = sample_models_view();
        assert_eq!(view.bind(Action::Cancel { attempt: 2 }), None);
        assert_eq!(view.bind(Action::Continue {}), None);

        let sign_out = view.bind(Action::SignOut {}).unwrap();
        let mut switched = view.clone();
        switched.revision = "rev-switched".into();
        assert!(
            !switched.admits(&sign_out),
            "sign-out binding must not cross active account switch"
        );

        view.phase = SignInPhase::Waiting;
        view.can_cancel = true;
        assert_eq!(view.bind(Action::Cancel { attempt: 1 }), None);
        assert_bind_admits_and_rejects_stale(
            &view,
            Action::Cancel { attempt: 2 },
            "rev-1",
        );
        // Sign-in is blocked while waiting.
        assert_eq!(
            view.bind(Action::SignIn {
                account: None,
                consent: false,
            }),
            None
        );

        view.placement = Placement::Setup;
        view.phase = SignInPhase::Connected;
        view.can_cancel = false;
        view.can_continue = true;
        assert!(view.bind(Action::Continue {}).is_some());
    }

    #[test]
    fn action_deserialization_rejects_unknown_fields() {
        assert_action_deserializes(
            r#"{"kind":"sign_in","consent":false}"#,
            Action::SignIn {
                account: None,
                consent: false,
            },
        );
        assert_action_deserializes(
            r#"{"kind":"sign_in","account":"digest-1","consent":true}"#,
            Action::SignIn {
                account: Some("digest-1".into()),
                consent: true,
            },
        );
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"sign_in","consent":false,"token":"secret"}"#,
        );
    }
}
