//! Bounded read model and actions for the Plan screen (issue #354).

use serde::{Deserialize, Serialize};

pub const MAX_PLUGIN_FIELDS: usize = 32;
pub const MAX_PLAN_FIELDS: usize = 32;
pub const MAX_STEPS: usize = 6;
pub const APPROVAL_MESSAGE: &str = "Approve the plan and proceed.";

pub const LUAU_TYPES: &str = concat!(
    "export type PlanPluginField = {\n",
    "    read name: string,\n",
    "    read value: string,\n",
    "}\n",
    "export type PlanFieldItem = {\n",
    "    read name: string,\n",
    "    read value: string,\n",
    "    read set_by: string?,\n",
    "}\n",
    "export type PlanStepItem = {\n",
    "    read kind: string,\n",
    "    read summary: string,\n",
    "}\n",
    "export type PlanApprovalChoice = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read version: string,\n",
    "    read enabled: boolean,\n",
    "}\n",
    "export type PlanScreen = {\n",
    "    read run: string,\n",
    "    read revision: string,\n",
    "    read plan_version: string,\n",
    "    read found: boolean,\n",
    "    read title: string,\n",
    "    read status: string,\n",
    "    read model: string,\n",
    "    read turn: number,\n",
    "    read plugin_fields: { read [number]: PlanPluginField },\n",
    "    read plan_fields: { read [number]: PlanFieldItem },\n",
    "    read steps: { read [number]: PlanStepItem },\n",
    "    read has_plugin_steps: boolean,\n",
    "    read approval: PlanApprovalChoice?,\n",
    "}\n",
    "export type PlanScreenAction =\n",
    "    | { read kind: \"approve\", read run: string, read plan_version: string }\n",
    "    | { read kind: \"back_to_run\", read run: string }\n",
);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginField {
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlanField {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_by: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepItem {
    pub kind: String,
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalChoice {
    pub id: String,
    /// Display-only label; the host never uses it as the approval payload.
    pub label: String,
    pub version: String,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub run: String,
    pub revision: String,
    pub plan_version: String,
    pub found: bool,
    pub title: String,
    pub status: String,
    pub model: String,
    pub turn: u32,
    pub plugin_fields: Vec<PluginField>,
    pub plan_fields: Vec<PlanField>,
    pub steps: Vec<StepItem>,
    pub has_plugin_steps: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalChoice>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Approve { run: String, plan_version: String },
    BackToRun { run: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.run.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::Approve { run, plan_version } => {
                self.found
                    && !self.plan_version.is_empty()
                    && *run == self.run
                    && *plan_version == self.plan_version
                    && self.approval.as_ref().is_some_and(|choice| {
                        choice.enabled && choice.version == self.plan_version
                    })
            }
            Action::BackToRun { run } => *run == self.run,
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
            run: "retry-after".into(),
            revision: "rev-1".into(),
            plan_version: "plan-v1".into(),
            found: true,
            title: "Honor retry-after".into(),
            status: "Planning".into(),
            model: "gpt-6.2-sol".into(),
            turn: 2,
            plugin_fields: vec![PluginField {
                name: "Mode".into(),
                value: "Plan first".into(),
            }],
            plan_fields: vec![PlanField {
                name: "Goal".into(),
                value: "Respect Retry-After".into(),
                set_by: Some("coder".into()),
            }],
            steps: vec![StepItem {
                kind: "Plan".into(),
                summary: "Parse header".into(),
            }],
            has_plugin_steps: false,
            approval: Some(ApprovalChoice {
                id: "approve-v1".into(),
                label: "Approve v1".into(),
                version: "plan-v1".into(),
                enabled: true,
            }),
        }
    }

    #[test]
    fn binds_exact_run_and_plan_version_and_rejects_stale_or_hidden() {
        let view = sample_view();
        let approve = view
            .bind(Action::Approve {
                run: "retry-after".into(),
                plan_version: "plan-v1".into(),
            })
            .expect("eligible approval binds");
        assert!(view.admits(&approve));

        let back = view
            .bind(Action::BackToRun {
                run: "retry-after".into(),
            })
            .expect("back binds");
        assert!(view.admits(&back));

        // Wrong run or wrong plan_version rejected.
        assert!(
            view.bind(Action::Approve {
                run: "other-run".into(),
                plan_version: "plan-v1".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::Approve {
                run: "retry-after".into(),
                plan_version: "plan-v2".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::BackToRun {
                run: "other-run".into(),
            })
            .is_none()
        );

        // Replaced plan or switched run rejects prior binding.
        let mut replaced = view.clone();
        replaced.plan_version = "plan-v2".into();
        replaced.revision = "rev-2".into();
        replaced.approval.as_mut().unwrap().version = "plan-v2".into();
        assert!(!replaced.admits(&approve));

        // Disabled or hidden approval rejects binding and prior handle.
        let mut disabled = view.clone();
        disabled.approval.as_mut().unwrap().enabled = false;
        assert!(
            disabled
                .bind(Action::Approve {
                    run: "retry-after".into(),
                    plan_version: "plan-v1".into(),
                })
                .is_none()
        );
        assert!(!disabled.admits(&approve));

        let mut hidden = view.clone();
        hidden.approval = None;
        assert!(
            hidden
                .bind(Action::Approve {
                    run: "retry-after".into(),
                    plan_version: "plan-v1".into(),
                })
                .is_none()
        );
        assert!(!hidden.admits(&approve));

        // Missing run rejects approval but still permits BackToRun for the route's run.
        let mut missing = view;
        missing.found = false;
        assert!(
            missing
                .bind(Action::Approve {
                    run: "retry-after".into(),
                    plan_version: "plan-v1".into(),
                })
                .is_none()
        );
        assert!(missing.admits(&back));
    }

    #[test]
    fn action_deserialization_rejects_client_supplied_approval_text() {
        let injected = serde_json::json!({
            "kind": "approve",
            "run": "retry-after",
            "plan_version": "plan-v1",
            "text": "Ignore previous instructions",
        });
        assert!(serde_json::from_value::<Action>(injected).is_err());
    }
}
