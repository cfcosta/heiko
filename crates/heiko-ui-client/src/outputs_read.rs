//! Bounded read model and local actions for the Outputs screen (issue #306).

use serde::{Deserialize, Serialize};

use crate::common::{bind_revision, define_str_enum, impl_revision_view};

pub const MAX_OUTPUTS: usize = 128;
pub const MAX_PAGE_SIZE: usize = 50;

pub const LUAU_TYPES: &str = concat!(
    "export type OutputsReadPhase = \"loading\" | \"denied\" | \"ready\" | \"cached\"\n",
    "export type OutputsSortOrder = \"newest_first\" | \"oldest_first\" | \"name_asc\"\n",
    "export type OutputsSavedStatus =\n",
    "    | { read kind: \"unsaved\" }\n",
    "    | { read kind: \"saved\", read label: string }\n",
    "export type OutputsReadRow = {\n",
    "    read key: string,\n",
    "    read run: string,\n",
    "    read path: string,\n",
    "    read display_name: string,\n",
    "    read safe_note: string?,\n",
    "    read size_bytes: number,\n",
    "    read version: number,\n",
    "    read handed_at: number,\n",
    "    read saved: OutputsSavedStatus,\n",
    "}\n",
    "export type OutputsRead = {\n",
    "    read project: string,\n",
    "    read revision: string,\n",
    "    read phase: OutputsReadPhase,\n",
    "    read stale: boolean,\n",
    "    read page: number,\n",
    "    read total: number,\n",
    "    read has_more: boolean,\n",
    "    read sort: OutputsSortOrder,\n",
    "    read selected_key: string?,\n",
    "    read items: { read [number]: OutputsReadRow },\n",
    "}\n",
    "export type OutputsReadAction =\n",
    "    | { read kind: \"select\", read key: string, read revision: string }\n",
    "    | { read kind: \"open_run\", read key: string, read run: string, read revision: string }\n",
    "    | { read kind: \"next_page\", read revision: string }\n",
    "    | { read kind: \"prev_page\", read revision: string }\n",
);

/// Canonical collision-free key for an output row across runs.
pub fn output_key(run: &str, path: &str) -> String {
    format!("{run}:{path}")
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

define_str_enum! {
    pub enum Phase {
        Loading => "loading",
        Denied => "denied",
        Ready => "ready",
        Cached => "cached",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedStatus {
    Unsaved,
    Saved { label: String },
}

define_str_enum! {
    #[derive(Default)]
    pub enum SortOrder {
        #[default]
        NewestFirst => "newest_first",
        OldestFirst => "oldest_first",
        NameAsc => "name_asc",
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutputRow {
    pub key: String,
    pub run: String,
    pub path: String,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safe_note: Option<String>,
    pub size_bytes: u64,
    pub version: u32,
    pub handed_at: i64,
    pub saved: SavedStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub revision: String,
    pub phase: Phase,
    pub stale: bool,
    pub page: u32,
    pub total: usize,
    pub has_more: bool,
    #[serde(default)]
    pub sort: SortOrder,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_key: Option<String>,
    pub items: Vec<OutputRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Select {
        key: String,
        revision: String,
    },
    OpenRun {
        key: String,
        run: String,
        revision: String,
    },
    NextPage {
        revision: String,
    },
    PrevPage {
        revision: String,
    },
}

impl Action {
    pub fn revision(&self) -> &str {
        match self {
            Self::Select { revision, .. }
            | Self::OpenRun { revision, .. }
            | Self::NextPage { revision }
            | Self::PrevPage { revision } => revision.as_str(),
        }
    }
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_row(&self, key: &str) -> Option<&OutputRow> {
        self.items.iter().find(|row| row.key == key)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if !matches!(self.phase, Phase::Ready | Phase::Cached)
            || self.project.is_empty()
            || self.revision.is_empty()
            || action.revision() != self.revision
        {
            return None;
        }
        let allowed = match &action {
            Action::Select { key, .. } => self.find_row(key).is_some(),
            Action::OpenRun { key, run, .. } => {
                self.find_row(key).is_some_and(|row| row.run == *run)
            }
            Action::NextPage { .. } => self.has_more,
            Action::PrevPage { .. } => self.page > 0,
        };
        bind_revision(allowed, &self.revision, action)
    }
}

impl_revision_view!(View, Action);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_kit::{
        assert_bind_admits_and_rejects_stale,
        assert_view_json_roundtrip,
    };

    fn sample_view() -> View {
        View {
            project: "work".into(),
            revision: "rev-outputs-1".into(),
            phase: Phase::Ready,
            stale: false,
            page: 0,
            total: 2,
            has_more: false,
            sort: SortOrder::NewestFirst,
            selected_key: None,
            items: vec![
                OutputRow {
                    key: output_key("run-a", "reports/summary.md"),
                    run: "run-a".into(),
                    path: "reports/summary.md".into(),
                    display_name: "Summary report".into(),
                    safe_note: Some("First run".into()),
                    size_bytes: 3920,
                    version: 2,
                    handed_at: 1_791_806_400,
                    saved: SavedStatus::Unsaved,
                },
                OutputRow {
                    key: output_key("run-b", "reports/summary.md"),
                    run: "run-b".into(),
                    path: "reports/summary.md".into(),
                    display_name: "Summary report".into(),
                    safe_note: None,
                    size_bytes: 48_213,
                    version: 1,
                    handed_at: 1_791_806_300,
                    saved: SavedStatus::Saved {
                        label: safe_saved_label(
                            "/home/alice/Downloads/summary.md",
                        )
                        .unwrap(),
                    },
                },
            ],
        }
    }

    #[test]
    fn identical_names_across_runs_have_distinct_keys_and_strict_bindings() {
        let view = sample_view();
        assert_ne!(view.items[0].key, view.items[1].key);

        assert_bind_admits_and_rejects_stale(
            &view,
            Action::OpenRun {
                key: output_key("run-b", "reports/summary.md"),
                run: "run-b".into(),
                revision: "rev-outputs-1".into(),
            },
            "rev-outputs-1",
        );

        assert!(
            view.bind(Action::OpenRun {
                key: output_key("run-a", "reports/summary.md"),
                run: "run-b".into(),
                revision: "rev-outputs-1".into(),
            })
            .is_none(),
            "cross-run key/run mismatch must not bind"
        );
        assert!(
            view.bind(Action::OpenRun {
                key: output_key("run-b", "reports/summary.md"),
                run: "run-b".into(),
                revision: "rev-outputs-stale".into(),
            })
            .is_none(),
            "stale revision must not bind"
        );
    }

    #[test]
    fn denied_and_loading_phases_refuse_all_actions() {
        for phase in [Phase::Loading, Phase::Denied] {
            let mut view = sample_view();
            view.phase = phase;
            assert!(
                view.bind(Action::Select {
                    key: output_key("run-a", "reports/summary.md"),
                    revision: view.revision.clone(),
                })
                .is_none()
            );
            assert!(
                view.bind(Action::OpenRun {
                    key: output_key("run-a", "reports/summary.md"),
                    run: "run-a".into(),
                    revision: view.revision.clone(),
                })
                .is_none()
            );
        }
    }

    #[test]
    fn pagination_binds_only_within_bounds() {
        let mut view = sample_view();
        assert!(
            view.bind(Action::PrevPage {
                revision: view.revision.clone(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::NextPage {
                revision: view.revision.clone(),
            })
            .is_none()
        );

        view.has_more = true;
        view.page = 1;
        assert!(
            view.bind(Action::NextPage {
                revision: view.revision.clone(),
            })
            .is_some()
        );
        assert!(
            view.bind(Action::PrevPage {
                revision: view.revision.clone(),
            })
            .is_some()
        );
    }

    #[test]
    fn safe_saved_label_strips_host_filesystem_paths() {
        assert_eq!(
            safe_saved_label("/home/alice/Downloads/report.pdf").as_deref(),
            Some("~/Downloads/report.pdf")
        );
        assert_eq!(
            safe_saved_label(r"C:\Users\alice\Downloads\report.pdf").as_deref(),
            Some("~/Downloads/report.pdf")
        );
        assert_eq!(safe_saved_label(".."), None);
        assert_eq!(safe_saved_label("   "), None);

        let json = assert_view_json_roundtrip(&sample_view());
        assert!(!json.contains("/home/alice"));
        assert!(!json.contains("blob"));
        assert!(!json.contains("digest"));
    }
}
