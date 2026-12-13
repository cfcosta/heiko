//! Bounded read model and identity-bound actions for agent questions and notes
//! across the Agents overview, Inbox, and Inspector surfaces (issue #361).

use serde::{Deserialize, Serialize};

/// Upper bound on notices projected into one snapshot.
pub const MAX_NOTICES: usize = 128;

/// Upper bound on choices projected for one multiple-choice question.
pub const MAX_CHOICES: usize = 16;

/// Upper bound in bytes on a free-text answer or draft.
pub const MAX_ANSWER_BYTES: usize = 4096;

pub const LUAU_TYPES: &str = concat!(
    "export type AgentsNoticeKind = \"note\" | \"choices\" | \"free_text\"\n",
    "export type AgentsNoticesSurface = \"overview\" | \"inbox\" | \"inspector\"\n",
    "export type AgentsNoticeRow = {\n",
    "    read agent: string,\n",
    "    read notice_id: string,\n",
    "    read revision: string,\n",
    "    read kind: AgentsNoticeKind,\n",
    "    read text: string,\n",
    "    read at_ms: number,\n",
    "    read choices: { read [number]: string },\n",
    "    read draft: string,\n",
    "    read pending: boolean,\n",
    "    read error: string?,\n",
    "    read input_key: string,\n",
    "}\n",
    "export type AgentsNotices = {\n",
    "    read revision: string,\n",
    "    read surface: AgentsNoticesSurface,\n",
    "    read waiting_count: number,\n",
    "    read notices: { read [number]: AgentsNoticeRow },\n",
    "}\n",
    "export type AgentsNoticesAction =\n",
    "    | { read kind: \"set_draft\", read agent: string, read notice_id: string, read text: string }\n",
    "    | { read kind: \"answer\", read agent: string, read notice_id: string, read answer: string }\n",
    "    | { read kind: \"dismiss\", read agent: string, read notice_id: string }\n",
);

/// Canonical input identifier for `agent`'s free-text question `notice_id`,
/// matching `heiko-agents`'s `answer_input`.
pub fn answer_input_id(agent: &str, notice_id: &str) -> String {
    format!("agent-answer-{agent}-{notice_id}")
}

/// Canonical persisted UI-state draft key for `agent`'s question `notice_id`,
/// matching `heiko_ui_plugin::tree::draft_key(&answer_input_id(agent, notice_id))`.
pub fn answer_draft_key(agent: &str, notice_id: &str) -> String {
    format!("{}.draft", answer_input_id(agent, notice_id))
}

/// Canonical native text-input mount slot scoped to `(agent, notice_id)`.
pub fn answer_slot_name(agent: &str, notice_id: &str) -> String {
    format!("native/agent-notice-answer/{agent}/{notice_id}")
}

/// What kind of notice an agent left for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    Note,
    Choices,
    FreeText,
}

/// Which client surface is rendering the notice list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    Overview,
    Inbox,
    Inspector,
}

/// One agent notice, uniquely identified by `(agent, notice_id)` — never by
/// visible list index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoticeRow {
    pub agent: String,
    pub notice_id: String,
    pub revision: String,
    pub kind: NoticeKind,
    pub text: String,
    pub at_ms: i64,
    pub choices: Vec<String>,
    pub draft: String,
    pub pending: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub input_key: String,
}

/// Bounded projection of agent notices for the active surface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub surface: Surface,
    pub waiting_count: usize,
    pub notices: Vec<NoticeRow>,
}

/// Actions offered by the agent notices slice, always keyed by `(agent, notice_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetDraft {
        agent: String,
        notice_id: String,
        text: String,
    },
    Answer {
        agent: String,
        notice_id: String,
        answer: String,
    },
    Dismiss {
        agent: String,
        notice_id: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_notice(&self, agent: &str, notice_id: &str) -> Option<&NoticeRow> {
        if agent.is_empty() || notice_id.is_empty() {
            return None;
        }
        self.notices
            .iter()
            .find(|row| row.agent == agent && row.notice_id == notice_id)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::SetDraft {
                agent,
                notice_id,
                text,
            } => {
                let row = self.find_notice(agent, notice_id)?;
                if row.pending
                    || row.kind != NoticeKind::FreeText
                    || text.len() > MAX_ANSWER_BYTES
                {
                    return None;
                }
                &row.revision
            }
            Action::Answer {
                agent,
                notice_id,
                answer,
            } => {
                let row = self.find_notice(agent, notice_id)?;
                if row.pending {
                    return None;
                }
                match row.kind {
                    NoticeKind::Note => return None,
                    NoticeKind::Choices => {
                        if !row.choices.iter().any(|choice| choice == answer) {
                            return None;
                        }
                    }
                    NoticeKind::FreeText => {
                        if answer.trim().is_empty()
                            || answer.len() > MAX_ANSWER_BYTES
                        {
                            return None;
                        }
                    }
                }
                &row.revision
            }
            Action::Dismiss { agent, notice_id } => {
                let row = self.find_notice(agent, notice_id)?;
                if row.pending || row.kind != NoticeKind::Note {
                    return None;
                }
                &row.revision
            }
        };
        Some(Binding {
            action,
            revision: revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone())
            .is_some_and(|expected| expected == *binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            revision: "view-rev-1".into(),
            surface: Surface::Overview,
            waiting_count: 3,
            notices: vec![
                NoticeRow {
                    agent: "alpha".into(),
                    notice_id: "q-1".into(),
                    revision: "rev-alpha-q1".into(),
                    kind: NoticeKind::Choices,
                    text: "Deploy now?".into(),
                    at_ms: 1_700_000_001_000,
                    choices: vec!["Yes".into(), "Wait".into()],
                    draft: String::new(),
                    pending: false,
                    error: None,
                    input_key: answer_input_id("alpha", "q-1"),
                },
                NoticeRow {
                    agent: "beta".into(),
                    notice_id: "q-2".into(),
                    revision: "rev-beta-q2".into(),
                    kind: NoticeKind::FreeText,
                    text: "Deploy now?".into(),
                    at_ms: 1_700_000_002_000,
                    choices: Vec::new(),
                    draft: "Hold until CI passes".into(),
                    pending: false,
                    error: None,
                    input_key: answer_input_id("beta", "q-2"),
                },
                NoticeRow {
                    agent: "gamma".into(),
                    notice_id: "n-1".into(),
                    revision: "rev-gamma-n1".into(),
                    kind: NoticeKind::Note,
                    text: "Nightly build finished.".into(),
                    at_ms: 1_700_000_003_000,
                    choices: Vec::new(),
                    draft: String::new(),
                    pending: false,
                    error: None,
                    input_key: answer_input_id("gamma", "n-1"),
                },
            ],
        }
    }

    #[test]
    fn binds_valid_notice_actions_and_rejects_invalid_ones() {
        let view = sample_view();

        // Choices question: valid choice binds, unknown choice or dismiss refused.
        let choice = view
            .bind(Action::Answer {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
                answer: "Yes".into(),
            })
            .expect("valid choice binds");
        assert_eq!(choice.revision, "rev-alpha-q1");
        assert!(view.admits(&choice));

        assert!(
            view.bind(Action::Answer {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
                answer: "Maybe".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Dismiss {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::SetDraft {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
                text: "typed".into(),
            })
            .is_none()
        );

        // FreeText question: set_draft + non-empty answer bind, whitespace/dismiss refused.
        let draft = view
            .bind(Action::SetDraft {
                agent: "beta".into(),
                notice_id: "q-2".into(),
                text: "Ship at noon".into(),
            })
            .expect("set_draft binds on free_text");
        assert_eq!(draft.revision, "rev-beta-q2");
        assert!(view.admits(&draft));

        let free_answer = view
            .bind(Action::Answer {
                agent: "beta".into(),
                notice_id: "q-2".into(),
                answer: "  Ship at noon  ".into(),
            })
            .expect("non-empty trimmed answer binds");
        assert!(view.admits(&free_answer));

        assert!(
            view.bind(Action::Answer {
                agent: "beta".into(),
                notice_id: "q-2".into(),
                answer: "   \t\n ".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Dismiss {
                agent: "beta".into(),
                notice_id: "q-2".into(),
            })
            .is_none()
        );

        // Note: dismiss binds, answer/set_draft refused.
        let dismiss = view
            .bind(Action::Dismiss {
                agent: "gamma".into(),
                notice_id: "n-1".into(),
            })
            .expect("dismiss binds on note");
        assert_eq!(dismiss.revision, "rev-gamma-n1");
        assert!(view.admits(&dismiss));

        assert!(
            view.bind(Action::Answer {
                agent: "gamma".into(),
                notice_id: "n-1".into(),
                answer: "ok".into(),
            })
            .is_none()
        );

        // Wrong agent/notice pair refused.
        assert!(
            view.bind(Action::Answer {
                agent: "alpha".into(),
                notice_id: "q-2".into(),
                answer: "Yes".into(),
            })
            .is_none()
        );
    }

    #[test]
    fn rejects_pending_stale_and_unknown_wire_fields() {
        let mut view = sample_view();
        let choice = view
            .bind(Action::Answer {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
                answer: "Yes".into(),
            })
            .unwrap();

        view.notices[0].pending = true;
        assert!(!view.admits(&choice));
        assert!(
            view.bind(Action::Answer {
                agent: "alpha".into(),
                notice_id: "q-1".into(),
                answer: "Yes".into(),
            })
            .is_none()
        );

        view.notices[0].pending = false;
        let stale = Binding {
            action: choice.action.clone(),
            revision: "stale-rev".into(),
        };
        assert!(!view.admits(&stale));

        let encoded = serde_json::to_value(&view).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, view);

        let unknown = serde_json::from_str::<Action>(
            r#"{"kind":"dismiss","agent":"gamma","notice_id":"n-1","extra":1}"#,
        );
        assert!(unknown.is_err());

        assert_eq!(answer_input_id("alpha", "q-1"), "agent-answer-alpha-q-1");
        assert_eq!(
            answer_draft_key("alpha", "q-1"),
            "agent-answer-alpha-q-1.draft"
        );
        assert_eq!(
            answer_slot_name("alpha", "q-1"),
            "native/agent-notice-answer/alpha/q-1"
        );
    }
}
