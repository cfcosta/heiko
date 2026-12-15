//! The version-one public projection of the selected workspace run.

use serde::{Deserialize, Serialize};

use crate::Revision;

pub const SERVICE: &str = "heiko-native.run-header";
pub const QUERY: &str = "selected";
pub const VERSION: std::num::NonZeroU32 = std::num::NonZeroU32::MIN;

macro_rules! statuses {
    ($($idx:literal => $name:ident => $text:literal),+ $(,)?) => {
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            Serialize,
            Deserialize,
            minicbor::Encode,
            minicbor::Decode,
        )]
        pub enum Status {
            $(#[n($idx)] #[serde(rename = $text)] $name),+
        }

        impl Status {
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$name => $text),+ }
            }
        }

        pub const LUAU_TYPES: &str = concat!(
            "export type RunHeaderStatus = never", $(" | \"", $text, "\""),+,
            "\nexport type RunHeader = { read project: string, read id: string, read title: string, read status: RunHeaderStatus, read revision: string }\n",
            "export type RunHeaderRead = { read state: \"ready\" | \"stale\", read header: RunHeader } | { read state: \"unavailable\" }\n",
            "export type RunReviewOffer = { read stage: string, read unpushed: number }\n",
            "export type RunAlert = { read title: string, read message: string }\n",
            "export type RunForkFailure = { read error: string, read prompt: string, read can_edit: boolean }\n",
            "export type RunChrome = {\n",
            "    read revision: string,\n",
            "    read available: boolean,\n",
            "    read project: string,\n",
            "    read branch: string,\n",
            "    read title: string,\n",
            "    read can_cancel: boolean,\n",
            "    read cancelling: boolean,\n",
            "    read fork_origin: number?,\n",
            "    read review: RunReviewOffer?,\n",
            "    read alert: RunAlert?,\n",
            "    read fork_failure: RunForkFailure?,\n",
            "}\n",
            "export type RunHeaderAction =\n",
            "    | { read kind: \"open_review\" }\n",
            "    | { read kind: \"fork\" }\n",
            "    | { read kind: \"cancel\" }\n",
            "    | { read kind: \"dismiss_alert\" }\n",
            "    | { read kind: \"retry_fork\" }\n",
            "    | { read kind: \"edit_fork\" }\n",
            "    | { read kind: \"dismiss_fork\" }\n",
        );
    };
}

statuses!(
    0 => Planning => "planning",
    1 => Running => "running",
    2 => Finished => "finished",
    3 => Interrupted => "interrupted",
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Header {
    pub project: String,
    pub id: String,
    pub title: String,
    pub status: Status,
    pub revision: Revision,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Read {
    Ready { header: Header },
    Stale { header: Header },
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewOffer {
    pub stage: String,
    #[serde(default)]
    pub unpushed: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alert {
    pub title: String,
    pub message: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkFailure {
    pub error: String,
    pub prompt: String,
    pub can_edit: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Chrome {
    pub revision: String,
    pub available: bool,
    #[serde(default)]
    pub project: String,
    pub branch: String,
    pub title: String,
    #[serde(default)]
    pub can_cancel: bool,
    #[serde(default)]
    pub cancelling: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_origin: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewOffer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alert: Option<Alert>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_failure: Option<ForkFailure>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenReview {},
    Fork {},
    Cancel {},
    DismissAlert {},
    RetryFork {},
    EditFork {},
    DismissFork {},
}

impl Chrome {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if !self.available {
            return None;
        }
        let allowed = match &action {
            Action::OpenReview {} => self.review.is_some(),
            Action::Fork {} => true,
            Action::Cancel {} => self.can_cancel && !self.cancelling,
            Action::DismissAlert {} => self.alert.is_some(),
            Action::RetryFork {} => self.fork_failure.is_some(),
            Action::EditFork {} => self
                .fork_failure
                .as_ref()
                .is_some_and(|failure| failure.can_edit),
            Action::DismissFork {} => self.fork_failure.is_some(),
        };
        crate::common::bind_revision(allowed, &self.revision, action)
    }
}

crate::common::impl_bound_slice!(Chrome, Action);

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_chrome() -> Chrome {
        Chrome {
            revision: "rev-1".into(),
            available: true,
            project: "heiko-agent".into(),
            branch: "feat/header".into(),
            title: "Port header".into(),
            can_cancel: true,
            cancelling: false,
            fork_origin: Some(3),
            review: Some(ReviewOffer {
                stage: "Ready for review".into(),
                unpushed: 3,
            }),
            alert: Some(Alert {
                title: "Send failed".into(),
                message: "Offline".into(),
            }),
            fork_failure: Some(ForkFailure {
                error: "Refused".into(),
                prompt: "Retry prompt".into(),
                can_edit: true,
            }),
        }
    }

    #[test]
    fn chrome_binds_only_eligible_actions_and_rejects_stale_revisions() {
        let chrome = ready_chrome();
        let review = chrome.bind(Action::OpenReview {}).expect("eligible");
        let fork = chrome.bind(Action::Fork {}).expect("fork eligible");
        let cancel = chrome.bind(Action::Cancel {}).expect("cancel eligible");
        assert!(chrome.admits(&review));
        assert!(chrome.admits(&fork));
        assert!(chrome.admits(&cancel));

        let mut changed = chrome.clone();
        changed.revision = "rev-2".into();
        assert!(!changed.admits(&review));
        assert!(!changed.admits(&fork));
        assert!(!changed.admits(&cancel));

        let mut cancelling = chrome.clone();
        cancelling.cancelling = true;
        assert!(cancelling.bind(Action::Cancel {}).is_none());

        let mut inactive = chrome.clone();
        inactive.can_cancel = false;
        assert!(inactive.bind(Action::Cancel {}).is_none());

        let mut ineligible = chrome.clone();
        ineligible.review = None;
        assert!(ineligible.bind(Action::OpenReview {}).is_none());
        assert!(!ineligible.admits(&review));

        let mut unavailable = chrome.clone();
        unavailable.available = false;
        assert!(unavailable.bind(Action::OpenReview {}).is_none());
        assert!(unavailable.bind(Action::Fork {}).is_none());
        assert!(unavailable.bind(Action::Cancel {}).is_none());
        assert!(unavailable.bind(Action::DismissAlert {}).is_none());
        assert!(!unavailable.admits(&review));

        let mut no_edit = chrome;
        no_edit.fork_failure.as_mut().unwrap().can_edit = false;
        assert!(no_edit.bind(Action::EditFork {}).is_none());
        assert!(no_edit.bind(Action::RetryFork {}).is_some());
        assert!(no_edit.bind(Action::DismissFork {}).is_some());
    }
}
