//! Bounded read model and actions for the cross-project Active work screen.

use serde::{Deserialize, Serialize};

pub const MAX_LANES: usize = 3;
pub const MAX_ROWS: usize = 256;

pub const LUAU_TYPES: &str = concat!(
    "export type ActiveWorkRow = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read project: string,\n",
    "    read title: string,\n",
    "    read context: string,\n",
    "    read tone: \"neutral\" | \"good\" | \"warn\" | \"bad\" | \"info\",\n",
    "    read unread_label: string?,\n",
    "    read live: boolean,\n",
    "    read cancelling: boolean,\n",
    "}\n",
    "export type ActiveWorkLane = {\n",
    "    read key: \"needs_you\" | \"working\" | \"idle\",\n",
    "    read title: string,\n",
    "    read count: number,\n",
    "    read accent: boolean,\n",
    "    read rows: { read [number]: ActiveWorkRow },\n",
    "}\n",
    "export type ActiveWork = {\n",
    "    read revision: string,\n",
    "    read title: string,\n",
    "    read empty_message: string,\n",
    "    read lanes: { read [number]: ActiveWorkLane },\n",
    "}\n",
    "export type ActiveWorkAction =\n",
    "    | { read kind: \"open\", read run: string, read project: string }\n",
    "    | { read kind: \"stop\", read run: string }\n",
    "    | { read kind: \"close\", read run: string }\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub run: String,
    pub revision: String,
    pub project: String,
    pub title: String,
    pub context: String,
    pub tone: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_label: Option<String>,
    pub live: bool,
    pub cancelling: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lane {
    pub key: String,
    pub title: String,
    pub count: usize,
    pub accent: bool,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub title: String,
    pub empty_message: String,
    pub lanes: Vec<Lane>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open { run: String, project: String },
    Stop { run: String },
    Close { run: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_row(&self, run: &str) -> Option<&Row> {
        self.lanes
            .iter()
            .flat_map(|lane| lane.rows.iter())
            .find(|row| row.run == run)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let row = match &action {
            Action::Open { run, project } => {
                self.find_row(run).filter(|row| row.project == *project)?
            }
            Action::Stop { run } => self
                .find_row(run)
                .filter(|row| row.live && !row.cancelling)?,
            Action::Close { run } => {
                self.find_row(run).filter(|row| !row.live)?
            }
        };
        Some(Binding {
            action,
            revision: row.revision.clone(),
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
            revision: "view-1".into(),
            title: "Active work".into(),
            empty_message: "No run is open in any project.".into(),
            lanes: vec![
                Lane {
                    key: "needs_you".into(),
                    title: "Needs you".into(),
                    count: 1,
                    accent: true,
                    rows: vec![Row {
                        run: "run-wait".into(),
                        revision: "rev-wait".into(),
                        project: "docbert".into(),
                        title: "Shared title".into(),
                        context: "docbert · #42".into(),
                        tone: "bad".into(),
                        unread_label: Some("1 new reply".into()),
                        live: false,
                        cancelling: false,
                    }],
                },
                Lane {
                    key: "working".into(),
                    title: "Working".into(),
                    count: 2,
                    accent: false,
                    rows: vec![
                        Row {
                            run: "run-work".into(),
                            revision: "rev-work".into(),
                            project: "heiko".into(),
                            title: "Shared title".into(),
                            context: "heiko".into(),
                            tone: "info".into(),
                            unread_label: None,
                            live: true,
                            cancelling: false,
                        },
                        Row {
                            run: "run-cancelling".into(),
                            revision: "rev-cancelling".into(),
                            project: "heiko".into(),
                            title: "Stopping".into(),
                            context: "heiko".into(),
                            tone: "info".into(),
                            unread_label: None,
                            live: true,
                            cancelling: true,
                        },
                    ],
                },
            ],
        }
    }

    #[test]
    fn binds_open_stop_and_close_only_for_matching_live_rows() {
        let view = sample_view();
        let open = view
            .bind(Action::Open {
                run: "run-wait".into(),
                project: "docbert".into(),
            })
            .expect("open matching run/project");
        assert!(view.admits(&open));

        assert!(
            view.bind(Action::Open {
                run: "run-wait".into(),
                project: "heiko".into(),
            })
            .is_none(),
            "cross-project mismatch must not bind"
        );

        let stop = view
            .bind(Action::Stop {
                run: "run-work".into(),
            })
            .expect("stop live run");
        assert!(view.admits(&stop));
        assert!(
            view.bind(Action::Stop {
                run: "run-cancelling".into(),
            })
            .is_none(),
            "cancelling run cannot be stopped again"
        );
        assert!(
            view.bind(Action::Stop {
                run: "run-wait".into(),
            })
            .is_none(),
            "idle/failed run cannot be stopped"
        );

        let close = view
            .bind(Action::Close {
                run: "run-wait".into(),
            })
            .expect("close non-live run");
        assert!(view.admits(&close));
        assert!(
            view.bind(Action::Close {
                run: "run-work".into(),
            })
            .is_none(),
            "live run cannot be closed directly"
        );
    }

    #[test]
    fn rejects_stale_binding_after_row_is_removed_or_changed() {
        let view = sample_view();
        let open = view
            .bind(Action::Open {
                run: "run-wait".into(),
                project: "docbert".into(),
            })
            .unwrap();

        let mut removed = view.clone();
        removed.lanes.remove(0);
        assert!(!removed.admits(&open));

        let mut moved = view.clone();
        moved.lanes[0].rows[0].revision = "rev-wait-2".into();
        assert!(!moved.admits(&open));
    }

    #[test]
    fn serialized_view_omits_transcript_fields() {
        let json = serde_json::to_string(&sample_view()).unwrap();
        assert!(!json.contains("transcript"));
        assert!(!json.contains("messages"));
    }
}
