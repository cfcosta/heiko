//! Bounded read model and actions for the Outputs save destination and
//! phone offline behavior (issue #308).
//!
//! Host-side file save confirmation stays in the trusted native slot
//! [`CONFIRM_SLOT`] (`native/outputs-save-confirm`) bound to the exact
//! `(operation_id, host_id, row_key, version, destination_label)` so a Luau
//! client can never synthesize a confirm action, bypass host destination
//! clarity, or queue saves offline.

use serde::{Deserialize, Serialize};

pub const CONFIRM_SLOT: &str = "native/outputs-save-confirm";
pub const MAX_ROWS: usize = 128;

pub const LUAU_TYPES: &str = concat!(
    "export type OutputsSaveConnection = \"connected\" | \"offline\" | \"denied\"\n",
    "export type OutputsSaveRowStatus =\n",
    "    | { read kind: \"idle\" }\n",
    "    | { read kind: \"saving\", read operation_id: string }\n",
    "    | { read kind: \"saved\", read label: string, read host_label: string, read version: number }\n",
    "    | { read kind: \"needs_review\", read operation_id: string, read message: string }\n",
    "    | { read kind: \"failed\", read message: string }\n",
    "export type OutputsSaveRowState = {\n",
    "    read key: string,\n",
    "    read run: string,\n",
    "    read path: string,\n",
    "    read version: number,\n",
    "    read status: OutputsSaveRowStatus,\n",
    "    read can_save: boolean,\n",
    "}\n",
    "export type OutputsPendingSaveConfirm = {\n",
    "    read operation_id: string,\n",
    "    read host_id: string,\n",
    "    read host_label: string,\n",
    "    read row_key: string,\n",
    "    read run: string,\n",
    "    read path: string,\n",
    "    read version: number,\n",
    "    read destination_label: string,\n",
    "}\n",
    "export type OutputsDestination = {\n",
    "    read project: string,\n",
    "    read revision: string,\n",
    "    read host_id: string,\n",
    "    read host_label: string,\n",
    "    read destination_label: string,\n",
    "    read connection: OutputsSaveConnection,\n",
    "    read rows: { read [number]: OutputsSaveRowState },\n",
    "    read pending_confirm: OutputsPendingSaveConfirm?,\n",
    "    read has_confirm_slot: boolean,\n",
    "}\n",
    "export type OutputsDestinationAction =\n",
    "    | {\n",
    "        read kind: \"request_save\",\n",
    "        read key: string,\n",
    "        read run: string,\n",
    "        read path: string,\n",
    "        read version: number,\n",
    "        read host_id: string,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"cancel_confirm\",\n",
    "        read key: string,\n",
    "        read version: number,\n",
    "        read revision: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"retry_save\",\n",
    "        read key: string,\n",
    "        read run: string,\n",
    "        read path: string,\n",
    "        read version: number,\n",
    "        read host_id: string,\n",
    "        read revision: string,\n",
    "    }\n",
);

/// Canonical collision-free key for an output row across runs.
pub fn output_key(run: &str, path: &str) -> String {
    format!("{run}:{path}")
}

/// Formats the explicit host destination label shown on desktop and phone.
pub fn destination_label(host_label: &str) -> String {
    let trimmed = host_label.trim();
    if trimmed.is_empty() {
        "~/Downloads on this computer".to_owned()
    } else {
        format!("~/Downloads on {trimmed}")
    }
}

/// Converts a saved destination string into a display-only `~/Downloads/<name>`
/// label so raw host filesystem paths never cross the client boundary.
pub fn safe_saved_label(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let name = trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())?;
    if name == "." || name == ".." {
        return None;
    }
    let clean: String =
        name.chars().filter(|c| !c.is_control()).take(120).collect();
    if clean.is_empty() {
        return None;
    }
    Some(format!("~/Downloads/{clean}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connection {
    Connected,
    Offline,
    Denied,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SaveRowStatus {
    Idle,
    Saving {
        operation_id: String,
    },
    Saved {
        label: String,
        host_label: String,
        version: u32,
    },
    NeedsReview {
        operation_id: String,
        message: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRowState {
    pub key: String,
    pub run: String,
    pub path: String,
    pub version: u32,
    pub status: SaveRowStatus,
    pub can_save: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingSaveConfirm {
    pub operation_id: String,
    pub host_id: String,
    pub host_label: String,
    pub row_key: String,
    pub run: String,
    pub path: String,
    pub version: u32,
    pub destination_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub revision: String,
    pub host_id: String,
    pub host_label: String,
    pub destination_label: String,
    pub connection: Connection,
    pub rows: Vec<SaveRowState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_confirm: Option<PendingSaveConfirm>,
    pub has_confirm_slot: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    RequestSave {
        key: String,
        run: String,
        path: String,
        version: u32,
        host_id: String,
        revision: String,
    },
    CancelConfirm {
        key: String,
        version: u32,
        revision: String,
    },
    RetrySave {
        key: String,
        run: String,
        path: String,
        version: u32,
        host_id: String,
        revision: String,
    },
}

impl Action {
    pub fn revision(&self) -> &str {
        match self {
            Self::RequestSave { revision, .. }
            | Self::CancelConfirm { revision, .. }
            | Self::RetrySave { revision, .. } => revision.as_str(),
        }
    }
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_row(&self, key: &str) -> Option<&SaveRowState> {
        self.rows.iter().find(|row| row.key == key)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty()
            || self.revision.is_empty()
            || action.revision() != self.revision
        {
            return None;
        }
        let allowed = match &action {
            Action::RequestSave {
                key,
                run,
                path,
                version,
                host_id,
                ..
            } => {
                self.connection == Connection::Connected
                    && !self.host_id.is_empty()
                    && host_id == &self.host_id
                    && self.pending_confirm.is_none()
                    && self.find_row(key).is_some_and(|row| {
                        row.can_save
                            && row.run == *run
                            && row.path == *path
                            && row.version == *version
                            && matches!(
                                row.status,
                                SaveRowStatus::Idle
                                    | SaveRowStatus::Saved { .. }
                            )
                    })
            }
            Action::RetrySave {
                key,
                run,
                path,
                version,
                host_id,
                ..
            } => {
                self.connection == Connection::Connected
                    && !self.host_id.is_empty()
                    && host_id == &self.host_id
                    && self.pending_confirm.is_none()
                    && self.find_row(key).is_some_and(|row| {
                        row.can_save
                            && row.run == *run
                            && row.path == *path
                            && row.version == *version
                            && matches!(
                                row.status,
                                SaveRowStatus::Failed { .. }
                                    | SaveRowStatus::NeedsReview { .. }
                            )
                    })
            }
            Action::CancelConfirm { key, version, .. } => {
                self.pending_confirm.as_ref().is_some_and(|confirm| {
                    confirm.row_key == *key && confirm.version == *version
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

    fn connected_view() -> View {
        View {
            project: "work".into(),
            revision: "rev-dest-1".into(),
            host_id: "host-desk-1".into(),
            host_label: "cfcosta-desk".into(),
            destination_label: destination_label("cfcosta-desk"),
            connection: Connection::Connected,
            rows: vec![SaveRowState {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                status: SaveRowStatus::Idle,
                can_save: true,
            }],
            pending_confirm: None,
            has_confirm_slot: false,
        }
    }

    #[test]
    fn outputs_destination_binds_exact_host_row_version_and_rejects_stale_or_offline()
     {
        let view = connected_view();
        let req = view
            .bind(Action::RequestSave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                host_id: "host-desk-1".into(),
                revision: "rev-dest-1".into(),
            })
            .expect("exact connected request binds");
        assert!(view.admits(&req));

        // Wrong host_id must not bind.
        assert!(
            view.bind(Action::RequestSave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                host_id: "host-other".into(),
                revision: "rev-dest-1".into(),
            })
            .is_none()
        );

        // Wrong version must not bind.
        assert!(
            view.bind(Action::RequestSave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 1,
                host_id: "host-desk-1".into(),
                revision: "rev-dest-1".into(),
            })
            .is_none()
        );

        // Offline and Denied refuse RequestSave even if can_save were true.
        for conn in [Connection::Offline, Connection::Denied] {
            let mut blocked = view.clone();
            blocked.connection = conn;
            assert!(!blocked.admits(&req));
            assert!(
                blocked
                    .bind(Action::RequestSave {
                        key: output_key("run-a", "reports/summary.md"),
                        run: "run-a".into(),
                        path: "reports/summary.md".into(),
                        version: 2,
                        host_id: "host-desk-1".into(),
                        revision: "rev-dest-1".into(),
                    })
                    .is_none()
            );
        }

        // Pending confirm blocks duplicate RequestSave and allows exact CancelConfirm.
        let mut confirming = view.clone();
        confirming.revision = "rev-dest-2".into();
        confirming.has_confirm_slot = true;
        confirming.pending_confirm = Some(PendingSaveConfirm {
            operation_id: "op-1".into(),
            host_id: "host-desk-1".into(),
            host_label: "cfcosta-desk".into(),
            row_key: output_key("run-a", "reports/summary.md"),
            run: "run-a".into(),
            path: "reports/summary.md".into(),
            version: 2,
            destination_label: destination_label("cfcosta-desk"),
        });
        assert!(
            confirming
                .bind(Action::RequestSave {
                    key: output_key("run-a", "reports/summary.md"),
                    run: "run-a".into(),
                    path: "reports/summary.md".into(),
                    version: 2,
                    host_id: "host-desk-1".into(),
                    revision: "rev-dest-2".into(),
                })
                .is_none()
        );
        let cancel = confirming
            .bind(Action::CancelConfirm {
                key: output_key("run-a", "reports/summary.md"),
                version: 2,
                revision: "rev-dest-2".into(),
            })
            .expect("cancel binds for exact pending confirm");
        assert!(confirming.admits(&cancel));
    }

    #[test]
    fn outputs_destination_retry_only_on_failed_or_needs_review_and_never_while_saving()
     {
        let mut view = connected_view();
        // Idle row refuses RetrySave.
        assert!(
            view.bind(Action::RetrySave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                host_id: "host-desk-1".into(),
                revision: view.revision.clone(),
            })
            .is_none()
        );

        // Saving row refuses both RequestSave and RetrySave.
        view.rows[0].status = SaveRowStatus::Saving {
            operation_id: "op-1".into(),
        };
        assert!(
            view.bind(Action::RequestSave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                host_id: "host-desk-1".into(),
                revision: view.revision.clone(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::RetrySave {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-a".into(),
                path: "reports/summary.md".into(),
                version: 2,
                host_id: "host-desk-1".into(),
                revision: view.revision.clone(),
            })
            .is_none()
        );

        // Failed and NeedsReview allow RetrySave.
        for status in [
            SaveRowStatus::Failed {
                message: "disk full".into(),
            },
            SaveRowStatus::NeedsReview {
                operation_id: "op-1".into(),
                message: "uncertain after disconnect".into(),
            },
        ] {
            view.rows[0].status = status;
            assert!(
                view.bind(Action::RetrySave {
                    key: output_key("run-a", "reports/summary.md"),
                    run: "run-a".into(),
                    path: "reports/summary.md".into(),
                    version: 2,
                    host_id: "host-desk-1".into(),
                    revision: view.revision.clone(),
                })
                .is_some()
            );
        }
    }

    #[test]
    fn outputs_destination_rejects_synthetic_confirm_actions() {
        for raw in [
            r#"{"kind":"confirm","key":"run-a:reports/summary.md","version":2,"revision":"rev-1"}"#,
            r#"{"kind":"confirm_save","operation_id":"op-1","key":"run-a:reports/summary.md","version":2,"revision":"rev-1"}"#,
            r#"{"kind":"request_save","key":"run-a:reports/summary.md","run":"run-a","path":"reports/summary.md","version":2,"host_id":"host-1","revision":"rev-1","confirmed":true}"#,
        ] {
            assert!(
                serde_json::from_str::<Action>(raw).is_err(),
                "synthetic confirm payload must fail deserialization: {raw}"
            );
        }
    }

    #[test]
    fn outputs_destination_safe_saved_label_strips_host_filesystem_paths() {
        assert_eq!(
            safe_saved_label("/home/alice/Downloads/summary.md").as_deref(),
            Some("~/Downloads/summary.md")
        );
        assert_eq!(
            safe_saved_label(r"C:\Users\alice\Downloads\summary.md").as_deref(),
            Some("~/Downloads/summary.md")
        );
        assert_eq!(safe_saved_label(".."), None);
        assert_eq!(
            destination_label("cfcosta-desk"),
            "~/Downloads on cfcosta-desk"
        );
    }
}
