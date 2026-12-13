//! Bounded History run list and exact revision-bound run open action.

use serde::{Deserialize, Serialize};

pub const LUAU_TYPES: &str = concat!(
    "export type HistoryRow = {\n",
    "    read id: string,\n",
    "    read project: string,\n",
    "    read title: string,\n",
    "    read subtitle: string,\n",
    "    read meta: string,\n",
    "    read status: string,\n",
    "    read selected: boolean,\n",
    "}\n",
    "export type History = {\n",
    "    read revision: string,\n",
    "    read project: string?,\n",
    "    read count: number,\n",
    "    read start: number,\n",
    "    read anchor_index: number?,\n",
    "    read selected_run: string?,\n",
    "    read rows: { read [number]: HistoryRow },\n",
    "}\n",
    "export type HistoryAction = {\n",
    "    read kind: \"open\",\n",
    "    read run: string,\n",
    "}\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    pub count: usize,
    pub start: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_run: Option<String>,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub id: String,
    pub project: String,
    pub title: String,
    pub subtitle: String,
    pub meta: String,
    pub status: String,
    pub selected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Open { run: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let Action::Open { run } = &action;
        self.rows
            .iter()
            .any(|candidate| candidate.id == *run)
            .then(|| Binding {
                revision: self.revision.clone(),
                action,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            revision: "rev-history-1".into(),
            project: Some("work".into()),
            count: 240,
            start: 200,
            anchor_index: Some(239),
            selected_run: Some("hist-239".into()),
            rows: vec![Row {
                id: "hist-239".into(),
                project: "work".into(),
                title: "Repeated run title".into(),
                subtitle: "repo · main · gpt-6.2-sol".into(),
                meta: "12k · Done".into(),
                status: "Done".into(),
                selected: true,
            }],
        }
    }

    #[test]
    fn bind_accepts_only_exact_visible_run_id() {
        let view = sample_view();
        let bound = view
            .bind(Action::Open {
                run: "hist-239".into(),
            })
            .expect("visible run should bind");
        assert_eq!(bound.revision, "rev-history-1");
        assert_eq!(
            bound.action,
            Action::Open {
                run: "hist-239".into()
            }
        );

        assert!(
            view.bind(Action::Open {
                run: "hist-0".into(),
            })
            .is_none(),
            "off-window run must not bind"
        );
        assert!(
            view.bind(Action::Open {
                run: "Repeated run title".into(),
            })
            .is_none(),
            "display title must not bind as run id"
        );
    }

    #[test]
    fn serde_round_trip_and_deny_unknown_fields() {
        let view = sample_view();
        let json = serde_json::to_value(&view).expect("serialize view");
        let parsed: View = serde_json::from_value(json).expect("parse view");
        assert_eq!(parsed, view);

        let action: Action = serde_json::from_value(serde_json::json!({
            "kind": "open",
            "run": "hist-239"
        }))
        .expect("parse action");
        assert_eq!(
            action,
            Action::Open {
                run: "hist-239".into()
            }
        );

        let bad_action = serde_json::from_value::<Action>(serde_json::json!({
            "kind": "open",
            "run": "hist-239",
            "extra": true
        }));
        assert!(bad_action.is_err());
    }
}
