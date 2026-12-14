//! Shared OAuth account row traits, types, and core revision-binding helpers
//! for `openrouter_account`, `google_account`, and `chatgpt_account`.

use serde::{Deserialize, Serialize};

pub use crate::common::AccountPlacement as Placement;

/// Standard OAuth account row with explicit `signed_in` status.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedInAccountRow {
    pub id: String,
    pub revision: String,
    pub label: String,
    pub active: bool,
    pub signed_in: bool,
}

/// Account row interface used by [`bind_oauth_core`] to resolve switch targets
/// by exact account ID.
pub trait OAuthAccountRow {
    fn id(&self) -> &str;
    fn revision(&self) -> &str;
    fn is_active(&self) -> bool;

    fn can_switch_to(&self) -> bool {
        !self.is_active()
    }
}

impl OAuthAccountRow for SignedInAccountRow {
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

/// Common snapshot fields checked by [`bind_oauth_core`].
pub struct CoreState<'a, R> {
    pub revision: &'a str,
    pub attempt: u64,
    pub is_waiting: bool,
    pub can_cancel: bool,
    pub can_sign_out: bool,
    pub accounts: &'a [R],
}

/// Core OAuth action variants shared across account providers.
pub enum CoreAction<'a> {
    SignIn(bool),
    Cancel { attempt: u64 },
    Switch { id: &'a str },
    SignOut,
}

/// Resolves the bound revision for shared OAuth actions (`sign_in`, `cancel`,
/// `switch`, `sign_out`).
pub fn bind_oauth_core<'a, R: OAuthAccountRow>(
    state: &CoreState<'a, R>,
    action: CoreAction<'_>,
) -> Option<&'a str> {
    match action {
        CoreAction::SignIn(allowed) => allowed.then_some(state.revision),
        CoreAction::Cancel { attempt } => {
            (state.can_cancel && state.is_waiting && attempt == state.attempt)
                .then_some(state.revision)
        }
        CoreAction::Switch { id } => {
            let row = state.accounts.iter().find(|row| row.id() == id)?;
            row.can_switch_to().then_some(row.revision())
        }
        CoreAction::SignOut => state.can_sign_out.then_some(state.revision),
    }
}

/// Finds an account row by exact `id` and returns its revision when `predicate`
/// succeeds.
pub fn find_account_revision<'a, R: OAuthAccountRow>(
    accounts: &'a [R],
    id: &str,
    predicate: impl FnOnce(&R) -> bool,
) -> Option<&'a str> {
    let row = accounts.iter().find(|row| row.id() == id)?;
    predicate(row).then_some(row.revision())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bind_oauth_core_enforces_waiting_attempt_and_switch_rules() {
        let accounts = vec![
            SignedInAccountRow {
                id: "a".into(),
                revision: "rev-a".into(),
                label: "Work".into(),
                active: true,
                signed_in: true,
            },
            SignedInAccountRow {
                id: "b".into(),
                revision: "rev-b".into(),
                label: "Work".into(),
                active: false,
                signed_in: true,
            },
            SignedInAccountRow {
                id: "c".into(),
                revision: "rev-c".into(),
                label: "Old".into(),
                active: false,
                signed_in: false,
            },
        ];
        let state = CoreState {
            revision: "rev-view",
            attempt: 3,
            is_waiting: true,
            can_cancel: true,
            can_sign_out: true,
            accounts: &accounts,
        };
        assert_eq!(
            bind_oauth_core(&state, CoreAction::SignIn(true)),
            Some("rev-view")
        );
        assert_eq!(bind_oauth_core(&state, CoreAction::SignIn(false)), None);
        assert_eq!(
            bind_oauth_core(&state, CoreAction::Cancel { attempt: 3 }),
            Some("rev-view")
        );
        assert_eq!(
            bind_oauth_core(&state, CoreAction::Cancel { attempt: 2 }),
            None
        );
        assert_eq!(
            bind_oauth_core(&state, CoreAction::Switch { id: "a" }),
            None
        );
        assert_eq!(
            bind_oauth_core(&state, CoreAction::Switch { id: "b" }),
            Some("rev-b")
        );
        assert_eq!(
            bind_oauth_core(&state, CoreAction::Switch { id: "c" }),
            None
        );
        assert_eq!(
            bind_oauth_core(&state, CoreAction::SignOut),
            Some("rev-view")
        );
        assert_eq!(
            find_account_revision(&accounts, "c", |row| !row.signed_in),
            Some("rev-c")
        );
    }
}
