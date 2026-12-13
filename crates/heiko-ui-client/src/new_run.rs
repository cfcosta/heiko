//! Bounded read model and actions for the New run screen and pending launch
//! rows (issue #340).

use serde::{Deserialize, Serialize};

pub const COMPOSER_SLOT: &str = "native/new-run-composer";
pub const MAX_LAUNCHES: usize = 32;
pub const MAX_RECENT_RUNS: usize = 3;
pub const HEADLINE: &str = "What should this run do?";

pub const LUAU_TYPES: &str = concat!(
    "export type NewRunLaunchStatus =\n",
    "    | { read kind: \"pending\" }\n",
    "    | { read kind: \"failed\", read reason: string }\n",
    "export type NewRunLaunchRow = {\n",
    "    read request: string,\n",
    "    read project: string,\n",
    "    read headline: string,\n",
    "    read model: string,\n",
    "    read status: NewRunLaunchStatus,\n",
    "}\n",
    "export type NewRunRecentRow = {\n",
    "    read run: string,\n",
    "    read title: string,\n",
    "    read status_label: string,\n",
    "}\n",
    "export type NewRun = {\n",
    "    read project: string,\n",
    "    read revision: string,\n",
    "    read headline: string,\n",
    "    read has_composer_slot: boolean,\n",
    "    read plan_first_offered: boolean,\n",
    "    read plan_first_enabled: boolean,\n",
    "    read launches: { read [number]: NewRunLaunchRow },\n",
    "    read recent_runs: { read [number]: NewRunRecentRow },\n",
    "}\n",
    "export type NewRunAction =\n",
    "    | { read kind: \"retry_launch\", read request: string, read revision: string }\n",
    "    | { read kind: \"edit_launch\", read request: string, read revision: string }\n",
    "    | { read kind: \"dismiss_launch\", read request: string, read revision: string }\n",
    "    | { read kind: \"open_recent_run\", read run: string, read revision: string }\n",
    "    | { read kind: \"toggle_plan_first\", read enabled: boolean, read revision: string }\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LaunchStatus {
    Pending,
    Failed { reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchRow {
    pub request: String,
    pub project: String,
    pub headline: String,
    pub model: String,
    pub status: LaunchStatus,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecentRunRow {
    pub run: String,
    pub title: String,
    pub status_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub project: String,
    pub revision: String,
    pub headline: String,
    pub has_composer_slot: bool,
    pub plan_first_offered: bool,
    pub plan_first_enabled: bool,
    pub launches: Vec<LaunchRow>,
    pub recent_runs: Vec<RecentRunRow>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    RetryLaunch { request: String, revision: String },
    EditLaunch { request: String, revision: String },
    DismissLaunch { request: String, revision: String },
    OpenRecentRun { run: String, revision: String },
    TogglePlanFirst { enabled: bool, revision: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn has_failed_launch(&self, request: &str) -> bool {
        !request.is_empty()
            && self.launches.iter().any(|row| {
                row.request == request
                    && row.project == self.project
                    && matches!(row.status, LaunchStatus::Failed { .. })
            })
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.project.is_empty() || self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::RetryLaunch { request, revision }
            | Action::EditLaunch { request, revision }
            | Action::DismissLaunch { request, revision } => {
                *revision == self.revision && self.has_failed_launch(request)
            }
            Action::OpenRecentRun { run, revision } => {
                *revision == self.revision
                    && !run.is_empty()
                    && self.recent_runs.iter().any(|row| row.run == *run)
            }
            Action::TogglePlanFirst { enabled, revision } => {
                *revision == self.revision
                    && self.plan_first_offered
                    && *enabled != self.plan_first_enabled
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

    fn sample_view() -> View {
        View {
            project: "heiko-agent".into(),
            revision: "rev-1".into(),
            headline: HEADLINE.into(),
            has_composer_slot: true,
            plan_first_offered: true,
            plan_first_enabled: false,
            launches: vec![
                LaunchRow {
                    request: "req-pending".into(),
                    project: "heiko-agent".into(),
                    headline: "Audit retries".into(),
                    model: "gpt-6.2-sol".into(),
                    status: LaunchStatus::Pending,
                },
                LaunchRow {
                    request: "req-failed".into(),
                    project: "heiko-agent".into(),
                    headline: "Fix sync".into(),
                    model: "gpt-6.2-sol".into(),
                    status: LaunchStatus::Failed {
                        reason: "offline".into(),
                    },
                },
            ],
            recent_runs: vec![RecentRunRow {
                run: "run-1".into(),
                title: "Honor retry-after".into(),
                status_label: "Running".into(),
            }],
        }
    }

    #[test]
    fn binds_failed_launches_recent_runs_and_plan_first_only_when_eligible() {
        let view = sample_view();

        let retry = view
            .bind(Action::RetryLaunch {
                request: "req-failed".into(),
                revision: "rev-1".into(),
            })
            .expect("failed launch retry binds");
        let edit = view
            .bind(Action::EditLaunch {
                request: "req-failed".into(),
                revision: "rev-1".into(),
            })
            .expect("failed launch edit binds");
        let dismiss = view
            .bind(Action::DismissLaunch {
                request: "req-failed".into(),
                revision: "rev-1".into(),
            })
            .expect("failed launch dismiss binds");
        let open = view
            .bind(Action::OpenRecentRun {
                run: "run-1".into(),
                revision: "rev-1".into(),
            })
            .expect("listed recent run binds");
        let toggle = view
            .bind(Action::TogglePlanFirst {
                enabled: true,
                revision: "rev-1".into(),
            })
            .expect("offered plan-first toggle binds");

        assert!(view.admits(&retry));
        assert!(view.admits(&edit));
        assert!(view.admits(&dismiss));
        assert!(view.admits(&open));
        assert!(view.admits(&toggle));

        // Pending or unknown launch requests cannot be retried, edited, or dismissed.
        for request in ["req-pending", "req-unknown", ""] {
            assert!(
                view.bind(Action::RetryLaunch {
                    request: request.into(),
                    revision: "rev-1".into(),
                })
                .is_none()
            );
            assert!(
                view.bind(Action::EditLaunch {
                    request: request.into(),
                    revision: "rev-1".into(),
                })
                .is_none()
            );
            assert!(
                view.bind(Action::DismissLaunch {
                    request: request.into(),
                    revision: "rev-1".into(),
                })
                .is_none()
            );
        }

        // Unlisted run or stale revision rejected.
        assert!(
            view.bind(Action::OpenRecentRun {
                run: "run-other".into(),
                revision: "rev-1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::RetryLaunch {
                request: "req-failed".into(),
                revision: "rev-stale".into(),
            })
            .is_none()
        );

        // No-op toggle or unoffered Plan First rejected.
        assert!(
            view.bind(Action::TogglePlanFirst {
                enabled: false,
                revision: "rev-1".into(),
            })
            .is_none()
        );
        let mut unoffered = view.clone();
        unoffered.plan_first_offered = false;
        assert!(
            unoffered
                .bind(Action::TogglePlanFirst {
                    enabled: true,
                    revision: "rev-1".into(),
                })
                .is_none()
        );
        assert!(!unoffered.admits(&toggle));

        // Switching project or advancing revision rejects prior bindings.
        let mut switched = view;
        switched.project = "other-project".into();
        switched.revision = "rev-2".into();
        assert!(!switched.admits(&retry));
        assert!(!switched.admits(&edit));
        assert!(!switched.admits(&dismiss));
        assert!(!switched.admits(&open));
        assert!(!switched.admits(&toggle));
    }

    #[test]
    fn action_deserialization_rejects_client_supplied_launch_payloads() {
        let injected = serde_json::json!({
            "kind": "retry_launch",
            "request": "req-failed",
            "revision": "rev-1",
            "prompt": "Injected prompt",
            "project": "other-project",
        });
        assert!(serde_json::from_value::<Action>(injected).is_err());
    }
}
