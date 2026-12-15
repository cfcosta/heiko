//! What the interface says about using a ChatGPT plan, in the words
//! OpenAI's Sign in with ChatGPT guidelines ask for: what a run that
//! stopped on the plan says next (`Provider::stopped`).
//!
//! A plan error stops the run; the plan is the only way heiko reaches a
//! model. The alert says what to do instead: manage usage, sign in
//! again, enable plan use, or read why it stopped.

use heiko_ai::refusal::Refusal;
use heiko_ui_plugin::provider::{
    StopAction,
    Stopped,
    StoppingRecovery,
    refusal_stopped,
};
use serde::{Deserialize, Serialize};

use crate::ui::USAGE_SETTINGS_URL;

/// The link to ChatGPT Settings → Usage, wherever it shows.
pub const MANAGE_USAGE: &str = "Manage usage";

/// What the interface says once the plan refused a run as `refusal`;
/// none for a temporary refusal, which the run's retries went through.
pub fn stopped(refusal: &Refusal) -> Option<Stopped> {
    refusal_stopped(refusal, |stopping, refusal| {
        let alert = PlanAlert::from_stopping(stopping, refusal.message.clone());
        let action = alert.primary().map(|(label, action)| {
            let action = match action {
                PlanAction::ManageUsage => {
                    StopAction::Open(USAGE_SETTINGS_URL.to_owned())
                }
                _ => StopAction::Models,
            };
            (label.to_owned(), action)
        });
        (alert.title().to_owned(), alert.message(), action)
    })
}

/// What a run that stopped on the plan asks of the user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanAlert {
    /// The plan's usage limit, or this app's.
    UsageLimit,
    /// OpenAI no longer takes the sign-in.
    SignInAgain { detail: String },
    /// The sign-in does not allow plan usage.
    EnablePlanUsage,
    /// A restriction, or a request or client OpenAI refused: retrying
    /// will not help.
    Stopped { detail: String },
}

/// What an alert's buttons do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanAction {
    /// Opens ChatGPT Settings → Usage.
    ManageUsage,
    /// Signs the active account in again.
    SignInAgain,
    /// Signs the active account in again, asking for plan usage.
    EnablePlanUsage,
}

impl PlanAlert {
    /// The alert for `refusal`; `None` for a temporary one, which the
    /// run's retries already went through.
    pub fn of(refusal: &Refusal) -> Option<Self> {
        let stopping = StoppingRecovery::of(refusal.recovery)?;
        Some(Self::from_stopping(stopping, refusal.message.clone()))
    }

    fn from_stopping(stopping: StoppingRecovery, detail: String) -> Self {
        match stopping {
            StoppingRecovery::UsageLimit => Self::UsageLimit,
            StoppingRecovery::SignInAgain => Self::SignInAgain { detail },
            StoppingRecovery::EnablePlanUsage => Self::EnablePlanUsage,
            StoppingRecovery::Restricted
            | StoppingRecovery::FixRequest
            | StoppingRecovery::FixClient => Self::Stopped { detail },
        }
    }

    pub fn title(&self) -> &'static str {
        match self {
            Self::UsageLimit => "Usage limit reached",
            Self::SignInAgain { .. } => "Sign in to ChatGPT again",
            Self::EnablePlanUsage => "ChatGPT plan use isn't enabled",
            Self::Stopped { .. } => "ChatGPT plan use stopped",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Self::UsageLimit => "Review your plan or this app's limit in \
                                 ChatGPT settings."
                .into(),
            Self::SignInAgain { detail } => format!(
                "OpenAI no longer accepts this sign-in. Sign in again to \
                 keep using your plan. ({detail})"
            ),
            Self::EnablePlanUsage => {
                "This sign-in does not allow heiko to use \
                                      your ChatGPT plan. Enable plan use to \
                                      keep going."
                    .into()
            }
            Self::Stopped { detail } => detail.clone(),
        }
    }

    /// The primary button, when there is something to do.
    pub fn primary(&self) -> Option<(&'static str, PlanAction)> {
        match self {
            Self::UsageLimit => Some((MANAGE_USAGE, PlanAction::ManageUsage)),
            Self::SignInAgain { .. } => {
                Some(("Sign in again", PlanAction::SignInAgain))
            }
            Self::EnablePlanUsage => {
                Some(("Enable ChatGPT plan use", PlanAction::EnablePlanUsage))
            }
            Self::Stopped { .. } => None,
        }
    }
}
