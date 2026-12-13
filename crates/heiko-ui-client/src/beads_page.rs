//! Bounded Beads JSONL import and export page contract for one project.
//!
//! Never exposes the raw project store to Luau clients. Export JSONL is
//! produced on the host via an authorized read of `heiko-issues`
//! (`beads.export`) and explicitly bounded; graph-only offline projections are
//! always represented as [`ExportState::PartialGraphOnly`] and never labeled a
//! full backup.

use serde::{Deserialize, Serialize};

/// Maximum UTF-8 byte length of exported Beads JSONL projected to the client.
pub const MAX_EXPORT_BYTES: usize = 512 * 1024;

/// Maximum UTF-8 byte length accepted for a Beads JSONL import payload.
pub const MAX_IMPORT_BYTES: usize = 512 * 1024;

/// Native slot name for the multiline Beads JSONL import input.
pub const IMPORT_INPUT_SLOT: &str = "native/beads-import-input";

pub const LUAU_TYPES: &str = concat!(
    "export type BeadsExportState =\n",
    "    | { read kind: \"unavailable\", read reason: string }\n",
    "    | { read kind: \"partial_graph_only\", read count: number }\n",
    "    | {\n",
    "        read kind: \"ready\",\n",
    "        read jsonl: string,\n",
    "        read issue_count: number,\n",
    "        read truncated: boolean,\n",
    "        read byte_len: number,\n",
    "    }\n",
    "export type BeadsImportPhase =\n",
    "    | { read kind: \"idle\" }\n",
    "    | { read kind: \"confirming\", read target_project: string, read line_count: number }\n",
    "    | { read kind: \"submitting\" }\n",
    "    | { read kind: \"succeeded\", read summary: string }\n",
    "    | { read kind: \"failed\", read message: string }\n",
    "export type BeadsPage = {\n",
    "    read project: string,\n",
    "    read project_label: string,\n",
    "    read revision: string,\n",
    "    read offline: boolean,\n",
    "    read can_export: boolean,\n",
    "    read can_import: boolean,\n",
    "    read export: BeadsExportState,\n",
    "    read import_phase: BeadsImportPhase,\n",
    "    read import_input_slot: string,\n",
    "}\n",
    "export type BeadsPageAction =\n",
    "    | { read kind: \"refresh_export\", read project: string, read revision: string }\n",
    "    | { read kind: \"request_import\", read project: string, read revision: string }\n",
    "    | { read kind: \"confirm_import\", read project: string, read revision: string }\n",
    "    | { read kind: \"cancel_import\", read project: string, read revision: string }\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ExportState {
    Unavailable {
        reason: String,
    },
    PartialGraphOnly {
        count: usize,
    },
    Ready {
        jsonl: String,
        issue_count: usize,
        truncated: bool,
        byte_len: usize,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ImportPhase {
    Idle,
    Confirming {
        target_project: String,
        line_count: usize,
    },
    Submitting,
    Succeeded {
        summary: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub project_label: String,
    pub revision: String,
    pub offline: bool,
    pub can_export: bool,
    pub can_import: bool,
    pub export: ExportState,
    pub import_phase: ImportPhase,
    pub import_input_slot: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    RefreshExport { project: String, revision: String },
    RequestImport { project: String, revision: String },
    ConfirmImport { project: String, revision: String },
    CancelImport { project: String, revision: String },
}

pub type Binding = crate::RevisionBinding<Action>;

/// Bounds a host-generated Beads JSONL export to `max_bytes` on a complete
/// UTF-8 line boundary so truncation is always explicit and never silent.
pub fn bound_export_jsonl(
    raw: &str,
    max_bytes: usize,
) -> (String, usize, bool, usize) {
    let byte_len = raw.len();
    let issue_count =
        raw.lines().filter(|line| !line.trim().is_empty()).count();
    if byte_len <= max_bytes {
        return (raw.to_owned(), issue_count, false, byte_len);
    }

    let mut cut = raw.floor_char_boundary(max_bytes);
    if let Some(last_newline) = raw[..cut].rfind('\n') {
        cut = last_newline + 1;
    } else {
        // Single line exceeds max_bytes; keep bounded valid UTF-8 prefix.
        cut = raw.floor_char_boundary(max_bytes);
    }
    (raw[..cut].to_owned(), issue_count, true, byte_len)
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty() {
            return None;
        }
        let (project, revision) = match &action {
            Action::RefreshExport { project, revision }
            | Action::RequestImport { project, revision }
            | Action::ConfirmImport { project, revision }
            | Action::CancelImport { project, revision } => (project, revision),
        };
        if project != &self.project || revision != &self.revision {
            return None;
        }
        match &action {
            Action::RefreshExport { .. } => {
                if !self.can_export || self.offline {
                    return None;
                }
            }
            Action::RequestImport { .. } => {
                if !self.can_import
                    || self.offline
                    || matches!(self.import_phase, ImportPhase::Submitting)
                {
                    return None;
                }
            }
            Action::ConfirmImport { project, .. } => {
                if !self.can_import || self.offline {
                    return None;
                }
                match &self.import_phase {
                    ImportPhase::Confirming { target_project, .. }
                        if target_project == project => {}
                    _ => return None,
                }
            }
            Action::CancelImport { .. } => {
                if !matches!(self.import_phase, ImportPhase::Confirming { .. })
                {
                    return None;
                }
            }
        }
        Some(Binding {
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

    fn sample_view() -> View {
        View {
            project: "alpha".into(),
            project_label: "Alpha".into(),
            revision: "rev-1".into(),
            offline: false,
            can_export: true,
            can_import: true,
            export: ExportState::Ready {
                jsonl: "{\"id\":\"is-1\",\"title\":\"One\"}\n".into(),
                issue_count: 1,
                truncated: false,
                byte_len: 30,
            },
            import_phase: ImportPhase::Idle,
            import_input_slot: IMPORT_INPUT_SLOT.into(),
        }
    }

    #[test]
    fn beads_page_binds_valid_actions_and_rejects_mismatched_project_or_offline()
     {
        let view = sample_view();
        let refresh = view
            .bind(Action::RefreshExport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .unwrap();
        let req = view
            .bind(Action::RequestImport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .unwrap();
        assert!(view.admits(&refresh));
        assert!(view.admits(&req));

        // Cannot confirm or cancel while idle.
        assert!(
            view.bind(Action::ConfirmImport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::CancelImport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );

        // Wrong project or stale revision is rejected.
        assert!(
            view.bind(Action::RequestImport {
                project: "beta".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::RequestImport {
                project: "alpha".into(),
                revision: "rev-stale".into(),
            })
            .is_none()
        );

        // Confirming accepts ConfirmImport and CancelImport only for target project.
        let mut confirming = view.clone();
        confirming.import_phase = ImportPhase::Confirming {
            target_project: "alpha".into(),
            line_count: 2,
        };
        let confirm = confirming
            .bind(Action::ConfirmImport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .unwrap();
        let cancel = confirming
            .bind(Action::CancelImport {
                project: "alpha".into(),
                revision: "rev-1".into(),
            })
            .unwrap();
        assert!(confirming.admits(&confirm));
        assert!(confirming.admits(&cancel));

        // Project switch between confirmation and submit rejects ConfirmImport.
        let mut switched = confirming.clone();
        switched.project = "beta".into();
        assert!(!switched.admits(&confirm));

        // Offline rejects RefreshExport, RequestImport, and ConfirmImport.
        let mut offline = confirming;
        offline.offline = true;
        assert!(!offline.admits(&refresh));
        assert!(!offline.admits(&req));
        assert!(!offline.admits(&confirm));
    }

    #[test]
    fn bound_export_jsonl_flags_truncation_explicitly_at_line_boundary() {
        let raw = "{\"id\":\"is-1\"}\n{\"id\":\"is-2\"}\n{\"id\":\"is-3\"}\n";
        let (full, count, truncated, byte_len) = bound_export_jsonl(raw, 1024);
        assert_eq!(full, raw);
        assert_eq!(count, 3);
        assert!(!truncated);
        assert_eq!(byte_len, raw.len());

        let (cut, count, truncated, byte_len) = bound_export_jsonl(raw, 32);
        assert_eq!(cut, "{\"id\":\"is-1\"}\n{\"id\":\"is-2\"}\n");
        assert_eq!(count, 3);
        assert!(truncated);
        assert_eq!(byte_len, raw.len());
    }

    #[test]
    fn beads_page_serialization_uses_explicit_tagged_variants() {
        let mut view = sample_view();
        view.export = ExportState::PartialGraphOnly { count: 4 };
        let json = serde_json::to_string(&view).unwrap();
        assert!(json.contains("\"kind\":\"partial_graph_only\""));
        assert!(json.contains("\"count\":4"));
        assert!(
            json.contains(
                "\"import_input_slot\":\"native/beads-import-input\""
            )
        );
    }
}
