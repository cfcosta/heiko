//! Decision service key page and safe usage summary contract.

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, impl_revision_view};

pub const PLUGIN_NAME: &str = "heiko-decide";
pub const KEY_PAGE: &str = "key";
pub const KEY_SLOT: &str = "native/decide-key-entry";

pub const LUAU_TYPES: &str = concat!(
    "export type DecidePlacement = \"models\" | \"key_page\"\n",
    "export type DecideKeyStatus = \"unconfigured\" | \"configured\" | \"unreadable\"\n",
    "export type DecideSettings = {\n",
    "    read revision: string,\n",
    "    read placement: DecidePlacement,\n",
    "    read status: DecideKeyStatus,\n",
    "    read summary: string,\n",
    "    read stats_line: string?,\n",
    "    read can_enter_key: boolean,\n",
    "    read can_forget: boolean,\n",
    "    read has_key_slot: boolean,\n",
    "}\n",
    "export type DecideSettingsAction =\n",
    "    | { read kind: \"open_key_page\" }\n",
    "    | { read kind: \"request_entry\" }\n",
    "    | { read kind: \"forget\" }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Models,
    KeyPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyStatus {
    Unconfigured,
    Configured,
    Unreadable,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub placement: Placement,
    pub status: KeyStatus,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats_line: Option<String>,
    pub can_enter_key: bool,
    pub can_forget: bool,
    pub has_key_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    OpenKeyPage {},
    RequestEntry {},
    Forget {},
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::OpenKeyPage {} => self.placement == Placement::Models,
            Action::RequestEntry {} => {
                self.can_enter_key && self.status == KeyStatus::Unconfigured
            }
            Action::Forget {} => {
                self.can_forget && self.status == KeyStatus::Configured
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

    fn sample_view(placement: Placement, status: KeyStatus) -> View {
        View {
            revision: "rev-decide-1".into(),
            placement,
            status,
            summary: match status {
                KeyStatus::Configured => {
                    "Picks efforts on auto, prunes the context, checks each \
                     repository's rules and /goal"
                        .into()
                }
                KeyStatus::Unconfigured => {
                    "Without it, efforts on auto are the model's, and rules \
                     and goals are not checked"
                        .into()
                }
                KeyStatus::Unreadable => {
                    "TypeSafe key status could not be read. Key changes are \
                     disabled until status recovers."
                        .into()
                }
            },
            stats_line: (status == KeyStatus::Configured).then(|| {
                "jev-1.13 · 3 requests · 1200 input tokens · p50 210 ms".into()
            }),
            can_enter_key: status == KeyStatus::Unconfigured,
            can_forget: status == KeyStatus::Configured,
            has_key_slot: false,
        }
    }

    #[test]
    fn bind_and_admits_follow_placement_status_and_revision() {
        let models_unconfigured =
            sample_view(Placement::Models, KeyStatus::Unconfigured);
        assert_bind_admits_and_rejects_stale(
            &models_unconfigured,
            Action::OpenKeyPage {},
            "rev-decide-1",
        );
        assert_bind_admits_and_rejects_stale(
            &models_unconfigured,
            Action::RequestEntry {},
            "rev-decide-1",
        );
        assert!(models_unconfigured.bind(Action::Forget {}).is_none());

        let key_page_configured =
            sample_view(Placement::KeyPage, KeyStatus::Configured);
        assert!(key_page_configured.bind(Action::OpenKeyPage {}).is_none());
        assert!(key_page_configured.bind(Action::RequestEntry {}).is_none());
        assert_bind_admits_and_rejects_stale(
            &key_page_configured,
            Action::Forget {},
            "rev-decide-1",
        );
    }

    #[test]
    fn unreadable_status_never_admits_key_mutations() {
        let mut unreadable =
            sample_view(Placement::KeyPage, KeyStatus::Unreadable);
        // Defense in depth: even if capability flags were true, status blocks ops.
        unreadable.can_enter_key = true;
        unreadable.can_forget = true;

        assert!(unreadable.bind(Action::RequestEntry {}).is_none());
        assert!(unreadable.bind(Action::Forget {}).is_none());
        assert!(!unreadable.admits(&Binding {
            revision: unreadable.revision.clone(),
            action: Action::RequestEntry {},
        }));
        assert!(!unreadable.admits(&Binding {
            revision: unreadable.revision.clone(),
            action: Action::Forget {},
        }));
    }

    #[test]
    fn serde_round_trip_and_deny_unknown_fields() {
        let view = sample_view(Placement::KeyPage, KeyStatus::Configured);
        assert_view_json_roundtrip(&view);
        assert_action_deserializes(
            r#"{"kind":"request_entry"}"#,
            Action::RequestEntry {},
        );
        assert_rejects_unknown_action_field::<Action>(
            r#"{"kind":"forget","extra":true}"#,
        );
        assert_rejects_unknown_action_field::<View>(
            r#"{"revision":"r1","placement":"models","status":"unconfigured","summary":"summary","can_enter_key":true,"can_forget":false,"has_key_slot":false,"secret_key":"should-fail"}"#,
        );
    }
}
