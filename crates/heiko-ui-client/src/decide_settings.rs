//! Decision service key page and safe usage summary contract.

use serde::{Deserialize, Serialize};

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
        allowed.then(|| Binding {
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.revision == binding.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let open = models_unconfigured
            .bind(Action::OpenKeyPage {})
            .expect("models can open key page");
        assert!(models_unconfigured.admits(&open));

        let request = models_unconfigured
            .bind(Action::RequestEntry {})
            .expect("unconfigured view can request key entry");
        assert!(models_unconfigured.admits(&request));
        assert!(models_unconfigured.bind(Action::Forget {}).is_none());

        let stale = Binding {
            revision: "rev-stale".into(),
            action: Action::RequestEntry {},
        };
        assert!(!models_unconfigured.admits(&stale));

        let key_page_configured =
            sample_view(Placement::KeyPage, KeyStatus::Configured);
        assert!(key_page_configured.bind(Action::OpenKeyPage {}).is_none());
        assert!(key_page_configured.bind(Action::RequestEntry {}).is_none());
        let forget = key_page_configured
            .bind(Action::Forget {})
            .expect("configured view can forget key");
        assert!(key_page_configured.admits(&forget));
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
        let json = serde_json::to_value(&view).expect("serialize view");
        let parsed: View = serde_json::from_value(json).expect("parse view");
        assert_eq!(parsed, view);

        let action: Action = serde_json::from_value(serde_json::json!({
            "kind": "request_entry"
        }))
        .expect("parse action");
        assert_eq!(action, Action::RequestEntry {});

        assert!(
            serde_json::from_value::<Action>(serde_json::json!({
                "kind": "forget",
                "extra": true
            }))
            .is_err()
        );
        assert!(
            serde_json::from_value::<View>(serde_json::json!({
                "revision": "r1",
                "placement": "models",
                "status": "unconfigured",
                "summary": "summary",
                "can_enter_key": true,
                "can_forget": false,
                "has_key_slot": false,
                "secret_key": "should-fail"
            }))
            .is_err()
        );
    }
}
