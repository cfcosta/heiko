//! Typed transcript tool-step projection and expansion actions keyed by run,
//! revision, and `call_id` while preserving plugin ownership of card slots.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = r#"
export type FallbackSummary = {
    read args: string?,
    read output: string?,
    read output_is_error: boolean,
    read error: string?,
}
export type ToolStepRow = {
    read id: string,
    read call_id: string,
    read tool: string,
    read subject: string,
    read receipt: string,
    read mark: string,
    read loading: boolean,
    read has_body: boolean,
    read always_open: boolean,
    read expanded: boolean,
    read card_owner: string?,
    read mark_slot: string?,
    read receipt_slot: string?,
    read body_slot: string?,
    read action_slot: string?,
    read badge_slots: { read [number]: string },
    read card_body_slots: { read [number]: string },
    read stat_slots: { read [number]: string },
    read fallback: FallbackSummary?,
}
export type TranscriptTools = {
    read run: string,
    read revision: string,
    read rows: { read [number]: ToolStepRow },
}
export type TranscriptToolsAction =
    | { read kind: "toggle_expand", read call_id: string }
"#;

pub fn mark_slot(call_id: &str) -> String {
    format!("native/tool-mark/{call_id}")
}

pub fn receipt_slot(call_id: &str) -> String {
    format!("native/tool-receipt/{call_id}")
}

pub fn body_slot(call_id: &str) -> String {
    format!("native/tool-body/{call_id}")
}

pub fn action_slot(call_id: &str) -> String {
    format!("native/tool-action/{call_id}")
}

pub fn badge_slot(call_id: &str, index: usize) -> String {
    format!("native/tool-badge/{call_id}/{index}")
}

pub fn card_body_slot(call_id: &str, index: usize) -> String {
    format!("native/tool-card-body/{call_id}/{index}")
}

pub fn stat_slot(call_id: &str, index: usize) -> String {
    format!("native/tool-stat/{call_id}/{index}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSummary {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default)]
    pub output_is_error: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolStepRow {
    pub id: String,
    pub call_id: String,
    pub tool: String,
    pub subject: String,
    pub receipt: String,
    pub mark: String,
    pub loading: bool,
    pub has_body: bool,
    pub always_open: bool,
    pub expanded: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_slot: Option<String>,
    #[serde(default)]
    pub badge_slots: Vec<String>,
    #[serde(default)]
    pub card_body_slots: Vec<String>,
    #[serde(default)]
    pub stat_slots: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<FallbackSummary>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub rows: Vec<ToolStepRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleExpand { call_id: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Binding {
    pub run: String,
    pub revision: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let allowed = match &action {
            Action::ToggleExpand { call_id } => self.rows.iter().any(|row| {
                row.call_id == *call_id && row.has_body && !row.always_open
            }),
        };
        allowed.then(|| Binding {
            run: self.run.clone(),
            revision: self.revision.clone(),
            action,
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        binding.run == self.run
            && binding.revision == self.revision
            && self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_row(
        call_id: &str,
        has_body: bool,
        always_open: bool,
    ) -> ToolStepRow {
        ToolStepRow {
            id: format!("item:{call_id}"),
            call_id: call_id.into(),
            tool: "exec_command".into(),
            subject: "cargo test".into(),
            receipt: "exit 0 · 12 s".into(),
            mark: "none".into(),
            loading: false,
            has_body,
            always_open,
            expanded: always_open,
            card_owner: Some("heiko-exec".into()),
            mark_slot: Some(mark_slot(call_id)),
            receipt_slot: Some(receipt_slot(call_id)),
            body_slot: always_open.then(|| body_slot(call_id)),
            action_slot: None,
            badge_slots: vec![badge_slot(call_id, 0)],
            card_body_slots: vec![],
            stat_slots: vec![stat_slot(call_id, 0)],
            fallback: None,
        }
    }

    #[test]
    fn transcript_tools_binds_only_expandable_rows_for_active_run_and_revision()
    {
        let view = View {
            run: "run-1".into(),
            revision: "rev-1".into(),
            rows: vec![
                sample_row("call-a", true, false),
                sample_row("call-b", true, false),
                sample_row("call-fixed", true, true),
                sample_row("call-empty", false, false),
            ],
        };

        let toggle_a = view
            .bind(Action::ToggleExpand {
                call_id: "call-a".into(),
            })
            .expect("call-a should bind");
        let toggle_b = view
            .bind(Action::ToggleExpand {
                call_id: "call-b".into(),
            })
            .expect("call-b should bind");
        assert!(view.admits(&toggle_a));
        assert!(view.admits(&toggle_b));
        assert_ne!(toggle_a, toggle_b);

        // Always-open, bodyless, and missing calls cannot bind.
        assert!(
            view.bind(Action::ToggleExpand {
                call_id: "call-fixed".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleExpand {
                call_id: "call-empty".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleExpand {
                call_id: "missing".into(),
            })
            .is_none()
        );

        // Stale run or revision is rejected.
        let mut other_run = view.clone();
        other_run.run = "run-2".into();
        assert!(!other_run.admits(&toggle_a));

        let mut next_rev = view.clone();
        next_rev.revision = "rev-2".into();
        assert!(!next_rev.admits(&toggle_a));

        // JSON roundtrip preserves all fields.
        let encoded = serde_json::to_value(&view).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, view);
    }
}
