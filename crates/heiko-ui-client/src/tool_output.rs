//! Bounded read model and actions for `heiko-tools` output and search rows (#375).
//!
//! Covers `exec_command`, `write_stdin`, `read`, `ls`, `find`, `grep`, and
//! `artifact_read` cards with bounded pagination, Unicode-safe search match
//! highlight spans, explicit `Unavailable` fallback for malformed details, and
//! strictly read-only UI actions (zero command-execution actions).

use serde::{Deserialize, Serialize};

/// Plugin owner name for all `heiko-tools` output cards.
pub const OWNER: &str = "heiko-tools";

/// Maximum number of tool output cards projected per run snapshot.
pub const MAX_CARDS: usize = 128;

/// Maximum number of lines, search matches, or directory/find names materialized
/// per page in a single card.
pub const PAGE_SIZE: usize = 64;

/// Maximum UTF-8 byte length of a single projected output/match line.
pub const MAX_LINE_BYTES: usize = 512;

/// Maximum number of highlight spans attached to a single search match.
pub const MAX_SPANS_PER_MATCH: usize = 32;

/// Maximum number of receipt parts projected per card.
pub const MAX_RECEIPT_PARTS: usize = 8;

/// Maximum number of footer items projected per card.
pub const MAX_FOOT_ITEMS: usize = 8;

/// Tools handled by the `tool_output` slice.
pub const TOOL_NAMES: &[&str] = &[
    "exec_command",
    "write_stdin",
    "read",
    "ls",
    "find",
    "grep",
    "artifact_read",
];

/// Returns true when `tool` belongs to the `tool_output` slice.
pub fn is_supported_tool(tool: &str) -> bool {
    TOOL_NAMES.contains(&tool)
}

/// Reserved native slot name for a card's status mark (`mark-{call_id}`).
pub fn mark_slot(call_id: &str) -> String {
    format!("native/tool-output-mark/{call_id}")
}

/// Reserved native slot name for a card's receipt (`receipt-{call_id}`).
pub fn receipt_slot(call_id: &str) -> String {
    format!("native/tool-output-receipt/{call_id}")
}

pub const LUAU_TYPES: &str = concat!(
    "export type ToolOutputFamily = \"command\" | \"read\" | \"listing\" | \"find\" | \"grep\" | \"artifact_read\" | \"unavailable\"\n",
    "export type ToolOutputTone = \"neutral\" | \"good\" | \"warn\" | \"bad\" | \"info\"\n",
    "export type ToolOutputReceiptPart = {\n",
    "    read text: string,\n",
    "    read tone: ToolOutputTone,\n",
    "}\n",
    "export type ToolOutputLine = {\n",
    "    read number: number?,\n",
    "    read text: string,\n",
    "    read bad: boolean,\n",
    "    read quiet: boolean,\n",
    "}\n",
    "export type ToolOutputSearchMatch = {\n",
    "    read path: string,\n",
    "    read number: number,\n",
    "    read text: string,\n",
    "    read matched: boolean,\n",
    "    read spans: { read [number]: { read [number]: number } },\n",
    "}\n",
    "export type ToolOutputCard = {\n",
    "    read call_id: string,\n",
    "    read tool: string,\n",
    "    read subject: string,\n",
    "    read owner: string,\n",
    "    read family: ToolOutputFamily,\n",
    "    read mark: string,\n",
    "    read going: boolean,\n",
    "    read process_id: number?,\n",
    "    read receipt: { read [number]: ToolOutputReceiptPart },\n",
    "    read failed: string?,\n",
    "    read lines: { read [number]: ToolOutputLine },\n",
    "    read matches: { read [number]: ToolOutputSearchMatch },\n",
    "    read names: { read [number]: string },\n",
    "    read foot: { read [number]: string },\n",
    "    read clipped: boolean,\n",
    "    read total_lines: number,\n",
    "    read page: number,\n",
    "    read expanded: boolean,\n",
    "    read copy_allowed: boolean,\n",
    "    read unavailable_reason: string?,\n",
    "    read mark_slot: string?,\n",
    "    read receipt_slot: string?,\n",
    "}\n",
    "export type ToolOutput = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read cards: { read [number]: ToolOutputCard },\n",
    "}\n",
    "export type ToolOutputAction =\n",
    "    | { read kind: \"toggle_expand\", read call_id: string }\n",
    "    | { read kind: \"set_page\", read call_id: string, read page: number }\n",
);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardFamily {
    Command,
    Read,
    Listing,
    Find,
    Grep,
    ArtifactRead,
    Unavailable,
}

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptTone {
    #[default]
    Neutral,
    Good,
    Warn,
    Bad,
    Info,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReceiptPart {
    pub text: String,
    #[serde(default)]
    pub tone: ReceiptTone,
}

impl ReceiptPart {
    pub fn neutral(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: ReceiptTone::Neutral,
        }
    }

    pub fn toned(text: impl Into<String>, tone: ReceiptTone) -> Self {
        Self {
            text: text.into(),
            tone,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputLine {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    pub text: String,
    #[serde(default)]
    pub bad: bool,
    #[serde(default)]
    pub quiet: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchMatch {
    pub path: String,
    pub number: usize,
    pub text: String,
    #[serde(default)]
    pub matched: bool,
    /// 1-based inclusive UTF-8 byte spans `(start, end)` within `text`.
    #[serde(default)]
    pub spans: Vec<(usize, usize)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ToolOutputCard {
    pub call_id: String,
    pub tool: String,
    pub subject: String,
    pub owner: String,
    pub family: CardFamily,
    pub mark: String,
    #[serde(default)]
    pub going: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub process_id: Option<u64>,
    #[serde(default)]
    pub receipt: Vec<ReceiptPart>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed: Option<String>,
    #[serde(default)]
    pub lines: Vec<OutputLine>,
    #[serde(default)]
    pub matches: Vec<SearchMatch>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub foot: Vec<String>,
    #[serde(default)]
    pub clipped: bool,
    #[serde(default)]
    pub total_lines: usize,
    #[serde(default)]
    pub page: usize,
    #[serde(default)]
    pub expanded: bool,
    #[serde(default)]
    pub copy_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unavailable_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_slot: Option<String>,
}

impl ToolOutputCard {
    /// Total number of pages available for this card (always at least 1).
    pub fn page_count(&self) -> usize {
        if self.total_lines == 0 {
            1
        } else {
            self.total_lines.div_ceil(PAGE_SIZE)
        }
    }

    /// Returns true when the card carries an expandable body, footer, or
    /// unavailable diagnostic.
    pub fn has_body(&self) -> bool {
        !self.lines.is_empty()
            || !self.matches.is_empty()
            || !self.names.is_empty()
            || !self.foot.is_empty()
            || self.total_lines > 0
            || self.unavailable_reason.is_some()
            || self.family == CardFamily::Unavailable
    }

    /// Joins all receipt parts with ` · ` to match spine receipt formatting.
    pub fn receipt_text(&self) -> String {
        self.receipt
            .iter()
            .map(|part| part.text.as_str())
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub cards: Vec<ToolOutputCard>,
}

/// Strictly read-only UI actions for `tool_output` cards.
/// Command strings are inert display text and never become executable actions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    ToggleExpand { call_id: String },
    SetPage { call_id: String, page: usize },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::ToggleExpand { call_id } => {
                !call_id.is_empty()
                    && self
                        .cards
                        .iter()
                        .any(|card| card.call_id == *call_id && card.has_body())
            }
            Action::SetPage { call_id, page } => {
                !call_id.is_empty()
                    && self.cards.iter().any(|card| {
                        card.call_id == *call_id
                            && card.expanded
                            && card.page_count() > 1
                            && *page < card.page_count()
                    })
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_card(
        call_id: &str,
        family: CardFamily,
        total_lines: usize,
        expanded: bool,
    ) -> ToolOutputCard {
        ToolOutputCard {
            call_id: call_id.into(),
            tool: "exec_command".into(),
            subject: "cargo test".into(),
            owner: OWNER.into(),
            family,
            mark: "none".into(),
            going: false,
            process_id: None,
            receipt: vec![ReceiptPart::toned("exit 0", ReceiptTone::Good)],
            failed: None,
            lines: (0..total_lines.min(PAGE_SIZE))
                .map(|i| OutputLine {
                    number: None,
                    text: format!("line {i}"),
                    bad: false,
                    quiet: false,
                })
                .collect(),
            matches: Vec::new(),
            names: Vec::new(),
            foot: Vec::new(),
            clipped: total_lines > PAGE_SIZE,
            total_lines,
            page: 0,
            expanded,
            copy_allowed: true,
            unavailable_reason: None,
            mark_slot: Some(mark_slot(call_id)),
            receipt_slot: Some(receipt_slot(call_id)),
        }
    }

    #[test]
    fn tool_output_binds_toggle_and_bounded_pages_and_rejects_stale_or_invalid()
    {
        let view = View {
            run: "run-1".into(),
            revision: "rev-1".into(),
            cards: vec![
                sample_card("c-paged", CardFamily::Command, 130, true),
                sample_card("c-collapsed", CardFamily::Command, 130, false),
                sample_card("c-empty", CardFamily::Command, 0, false),
            ],
        };

        // Expandable cards bind ToggleExpand; empty card without body does not.
        let toggle = view
            .bind(Action::ToggleExpand {
                call_id: "c-paged".into(),
            })
            .expect("toggle expandable card");
        assert!(view.admits(&toggle));
        assert!(
            view.bind(Action::ToggleExpand {
                call_id: "c-empty".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::ToggleExpand {
                call_id: "missing".into(),
            })
            .is_none()
        );

        // 130 lines with PAGE_SIZE=64 => 3 pages (0, 1, 2).
        let page2 = view
            .bind(Action::SetPage {
                call_id: "c-paged".into(),
                page: 2,
            })
            .expect("page 2 in bounds");
        assert!(view.admits(&page2));

        // Out-of-bounds page rejected.
        assert!(
            view.bind(Action::SetPage {
                call_id: "c-paged".into(),
                page: 3,
            })
            .is_none()
        );

        // Collapsed card rejects SetPage until expanded.
        assert!(
            view.bind(Action::SetPage {
                call_id: "c-collapsed".into(),
                page: 1,
            })
            .is_none()
        );

        // Stale revision rejects prior binding.
        let mut stale = view.clone();
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&toggle));
        assert!(!stale.admits(&page2));

        // Command-execution actions cannot even deserialize.
        let exec_json = serde_json::json!({
            "kind": "run_command",
            "cmd": "rm -rf /",
        });
        assert!(serde_json::from_value::<Action>(exec_json).is_err());

        // JSON roundtrip preserves every field.
        let encoded = serde_json::to_value(&view).expect("serialize view");
        let decoded: View =
            serde_json::from_value(encoded).expect("deserialize view");
        assert_eq!(decoded, view);
    }

    #[test]
    fn supported_tools_match_expected_set() {
        for tool in [
            "exec_command",
            "write_stdin",
            "read",
            "ls",
            "find",
            "grep",
            "artifact_read",
        ] {
            assert!(is_supported_tool(tool), "{tool} should be supported");
        }
        for other in ["edit", "write", "vcs_diff", "codemode", "mcp_tool"] {
            assert!(
                !is_supported_tool(other),
                "{other} must not be claimed by tool_output"
            );
        }
    }
}
