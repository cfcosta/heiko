//! Bounded read model and actions for `heiko-codemode` call cards from
//! streaming and stored data (#379).

use serde::{Deserialize, Serialize};

/// Plugin owner for all codemode call cards.
pub const OWNER: &str = "heiko-codemode";

pub const MAX_CARDS: usize = 64;
pub const MAX_ROWS_PER_CARD: usize = 256;
pub const MAX_ARGS_BYTES: usize = 512;
pub const MAX_ERROR_BYTES: usize = 512;
pub const MAX_PROGRESS_BYTES: usize = 256;
pub const MAX_SCRIPT_BYTES: usize = 8192;
pub const MAX_PRINTED_LINES: usize = 128;
pub const MAX_PRINTED_LINE_BYTES: usize = 512;
pub const MAX_MARKS_PER_ROW: usize = 8;

/// Scoped key for one nested call inside a codemode card (`"{call_id}/{inner_id}"`).
pub fn scoped_nested_key(call_id: &str, inner_id: &str) -> String {
    format!("{call_id}/{inner_id}")
}

/// Optional native body slot name for an expanded nested call row.
pub fn nested_body_slot(call_id: &str, inner_id: &str) -> String {
    format!("native/codemode-nested/{call_id}/{inner_id}")
}

pub const LUAU_TYPES: &str = concat!(
    "export type CodemodeSourceKind = \"live\" | \"stored\" | \"malformed\"\n",
    "export type CodemodeNestedStatus = \"running\" | \"ok\" | \"error\" | \"unknown\"\n",
    "export type CodemodeNestedCallRow = {\n",
    "    read inner_id: string,\n",
    "    read scoped_key: string,\n",
    "    read name: string,\n",
    "    read args_preview: string,\n",
    "    read status: CodemodeNestedStatus,\n",
    "    read ms: number?,\n",
    "    read error: string?,\n",
    "    read cost_label: string?,\n",
    "    read usage_uncertain: boolean,\n",
    "    read progress: string?,\n",
    "    read marks: { read [number]: string },\n",
    "    read expanded: boolean,\n",
    "    read body_slot: string?,\n",
    "}\n",
    "export type CodemodeCallCard = {\n",
    "    read call_id: string,\n",
    "    read owner: string,\n",
    "    read source_kind: CodemodeSourceKind,\n",
    "    read subject: string,\n",
    "    read receipt: { read [number]: string },\n",
    "    read failed: string?,\n",
    "    read elapsed_label: string?,\n",
    "    read rows: { read [number]: CodemodeNestedCallRow },\n",
    "    read complete: boolean,\n",
    "    read calls_open: boolean,\n",
    "    read code_open: boolean,\n",
    "    read printed_open: boolean,\n",
    "    read script_text: string?,\n",
    "    read printed_lines: { read [number]: string },\n",
    "    read store_summary: string?,\n",
    "    read has_script: boolean,\n",
    "    read has_printed: boolean,\n",
    "}\n",
    "export type CodemodeCard = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read cards: { read [number]: CodemodeCallCard },\n",
    "}\n",
    "export type CodemodeCardAction =\n",
    "    | { read kind: \"toggle_calls\", read call_id: string }\n",
    "    | { read kind: \"toggle_script\", read call_id: string }\n",
    "    | { read kind: \"toggle_printed\", read call_id: string }\n",
    "    | { read kind: \"toggle_nested\", read call_id: string, read inner_id: string }\n",
);

/// Where a codemode card's rows came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Live,
    Stored,
    Malformed,
}

/// Normalized status of one nested call row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NestedStatus {
    Running,
    Ok,
    Error,
    Unknown,
}

/// One nested tool or decider call inside a `codemode` script card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NestedCallRow {
    pub inner_id: String,
    pub scoped_key: String,
    pub name: String,
    pub args_preview: String,
    pub status: NestedStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_label: Option<String>,
    #[serde(default)]
    pub usage_uncertain: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    #[serde(default)]
    pub marks: Vec<String>,
    #[serde(default)]
    pub expanded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_slot: Option<String>,
}

/// Projected view of one `codemode` tool call card.
///
/// `script_text` is strictly inert display text and is never evaluated.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CodemodeCallCard {
    pub call_id: String,
    pub owner: String,
    pub source_kind: SourceKind,
    pub subject: String,
    #[serde(default)]
    pub receipt: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elapsed_label: Option<String>,
    #[serde(default)]
    pub rows: Vec<NestedCallRow>,
    pub complete: bool,
    pub calls_open: bool,
    pub code_open: bool,
    pub printed_open: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_text: Option<String>,
    #[serde(default)]
    pub printed_lines: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_summary: Option<String>,
    pub has_script: bool,
    pub has_printed: bool,
}

/// Bounded read model for all `codemode` call cards on the active run.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub cards: Vec<CodemodeCallCard>,
}

/// Client-callable actions for `codemode` call cards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleCalls { call_id: String },
    ToggleScript { call_id: String },
    TogglePrinted { call_id: String },
    ToggleNested { call_id: String, inner_id: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::ToggleCalls { call_id } => {
                !call_id.is_empty()
                    && self.cards.iter().any(|card| card.call_id == *call_id)
            }
            Action::ToggleScript { call_id } => {
                !call_id.is_empty()
                    && self
                        .cards
                        .iter()
                        .any(|card| card.call_id == *call_id && card.has_script)
            }
            Action::TogglePrinted { call_id } => {
                !call_id.is_empty()
                    && self.cards.iter().any(|card| {
                        card.call_id == *call_id && card.has_printed
                    })
            }
            Action::ToggleNested { call_id, inner_id } => {
                !call_id.is_empty()
                    && !inner_id.is_empty()
                    && self.cards.iter().any(|card| {
                        card.call_id == *call_id
                            && card.calls_open
                            && card.rows.iter().any(|row| {
                                row.inner_id == *inner_id
                                    && row.scoped_key
                                        == scoped_nested_key(call_id, inner_id)
                            })
                    })
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row(call_id: &str, inner_id: &str) -> NestedCallRow {
        NestedCallRow {
            inner_id: inner_id.into(),
            scoped_key: scoped_nested_key(call_id, inner_id),
            name: "read".into(),
            args_preview: r#"{"path":"README.md"}"#.into(),
            status: NestedStatus::Ok,
            ms: Some(18),
            error: None,
            cost_label: None,
            usage_uncertain: false,
            progress: None,
            marks: Vec::new(),
            expanded: false,
            body_slot: None,
        }
    }

    fn sample_card(
        call_id: &str,
        calls_open: bool,
        has_script: bool,
        has_printed: bool,
    ) -> CodemodeCallCard {
        CodemodeCallCard {
            call_id: call_id.into(),
            owner: OWNER.into(),
            source_kind: SourceKind::Stored,
            subject: "read".into(),
            receipt: vec!["1 call".into()],
            failed: None,
            elapsed_label: Some("35 ms".into()),
            rows: vec![sample_row(call_id, "1")],
            complete: true,
            calls_open,
            code_open: false,
            printed_open: false,
            script_text: None,
            printed_lines: Vec::new(),
            store_summary: None,
            has_script,
            has_printed,
        }
    }

    #[test]
    fn codemode_card_binds_only_valid_actions_for_active_revision() {
        let view = View {
            run: "run-1".into(),
            revision: "rev-1".into(),
            cards: vec![
                sample_card("call-a", true, true, true),
                sample_card("call-b", false, false, false),
            ],
        };

        let toggle_calls = view
            .bind(Action::ToggleCalls {
                call_id: "call-a".into(),
            })
            .expect("call-a calls toggle");
        let toggle_script = view
            .bind(Action::ToggleScript {
                call_id: "call-a".into(),
            })
            .expect("call-a script toggle");
        let toggle_printed = view
            .bind(Action::TogglePrinted {
                call_id: "call-a".into(),
            })
            .expect("call-a printed toggle");
        let toggle_nested = view
            .bind(Action::ToggleNested {
                call_id: "call-a".into(),
                inner_id: "1".into(),
            })
            .expect("call-a/1 nested toggle");

        assert!(view.admits(&toggle_calls));
        assert!(view.admits(&toggle_script));
        assert!(view.admits(&toggle_printed));
        assert!(view.admits(&toggle_nested));

        // Unavailable toggles and closed cards are rejected.
        assert!(
            view.bind(Action::ToggleScript {
                call_id: "call-b".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::TogglePrinted {
                call_id: "call-b".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleNested {
                call_id: "call-b".into(),
                inner_id: "1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleNested {
                call_id: "call-a".into(),
                inner_id: "missing".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleCalls {
                call_id: "missing".into(),
            })
            .is_none()
        );

        // Stale revision is rejected.
        let mut next = view.clone();
        next.revision = "rev-2".into();
        assert!(!next.admits(&toggle_calls));
        assert!(!next.admits(&toggle_nested));

        // JSON roundtrip preserves all fields.
        let encoded = serde_json::to_value(&view).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, view);
    }
}
