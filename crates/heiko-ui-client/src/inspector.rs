//! Bounded run inspector state, tabs, collapsed sections, and revision-bound actions.

use serde::{Deserialize, Serialize};

pub const DRAWER: &str = "inspector-drawer";
pub const PANEL_SLOT: &str = "native/inspector-panel";
pub const DETAILS_SECTION: &str = "details";
pub const MAX_EVENTS: usize = 10;
pub const MAX_REPOS: usize = 32;
pub const MAX_PANELS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    Pane,
    Drawer,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContributionPoint {
    Inspector,
    Pane,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelTab {
    pub id: String,
    pub title: String,
    pub owner: String,
    pub point: ContributionPoint,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventSummary {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LimitMeter {
    pub label: String,
    pub value: String,
    pub meter: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Details {
    pub status: String,
    pub turns: usize,
    pub model: String,
    pub mode: String,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub repositories: Vec<String>,
    pub tokens: String,
    #[serde(default)]
    pub limits: Vec<LimitMeter>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    pub run: String,
    pub placement: Placement,
    pub open: bool,
    pub selected: String,
    pub tabs: Vec<PanelTab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
    pub events_open: bool,
    pub event_count: usize,
    pub events: Vec<EventSummary>,
    pub has_panel_body: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Toggle {},
    Select { section: String },
    ToggleEvents {},
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    pub revision: String,
    pub run: String,
    pub action: Action,
}

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        let binding = Binding {
            revision: self.revision.clone(),
            run: self.run.clone(),
            action,
        };
        self.admits(&binding).then_some(binding)
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        if self.revision != binding.revision || self.run != binding.run {
            return false;
        }
        match &binding.action {
            Action::Toggle {} => self.placement == Placement::Pane,
            Action::Select { section } => {
                self.open
                    && (section == DETAILS_SECTION
                        || self.tabs.iter().any(|tab| tab.id == *section))
            }
            Action::ToggleEvents {} => {
                self.open && self.selected == DETAILS_SECTION
            }
        }
    }
}

pub const LUAU_TYPES: &str = r#"
export type InspectorPlacement = "pane" | "drawer"
export type InspectorPoint = "inspector" | "pane"
export type InspectorPanelTab = {
    read id: string,
    read title: string,
    read owner: string,
    read point: InspectorPoint,
}
export type InspectorEventSummary = {
    read id: string,
    read text: string,
}
export type InspectorLimit = {
    read label: string,
    read value: string,
    read meter: string,
}
export type InspectorDetails = {
    read status: string,
    read turns: number,
    read model: string,
    read mode: string,
    read agent: string,
    read error: string?,
    read repositories: { read [number]: string },
    read tokens: string,
    read limits: { read [number]: InspectorLimit },
}
export type Inspector = {
    read revision: string,
    read run: string,
    read placement: InspectorPlacement,
    read open: boolean,
    read selected: string,
    read tabs: { read [number]: InspectorPanelTab },
    read details: InspectorDetails?,
    read events_open: boolean,
    read event_count: number,
    read events: { read [number]: InspectorEventSummary },
    read has_panel_body: boolean,
}
export type InspectorAction =
    | { read kind: "toggle" }
    | { read kind: "select", read section: string }
    | { read kind: "toggle_events" }
"#;

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    fn sample_view() -> View {
        View {
            revision: "rev-1".into(),
            run: "run-1".into(),
            placement: Placement::Pane,
            open: true,
            selected: DETAILS_SECTION.into(),
            tabs: vec![
                PanelTab {
                    id: "inspector:heiko-tools".into(),
                    title: "Artifacts".into(),
                    owner: "heiko-tools".into(),
                    point: ContributionPoint::Inspector,
                },
                PanelTab {
                    id: "pane:heiko-luau-plugins".into(),
                    title: "Goal".into(),
                    owner: "heiko-luau-plugins".into(),
                    point: ContributionPoint::Pane,
                },
            ],
            details: Some(Details {
                status: "Running".into(),
                turns: 2,
                model: "gpt-6.2-sol".into(),
                mode: "Medium".into(),
                agent: "coder".into(),
                error: None,
                repositories: vec!["demo".into()],
                tokens: "1.2k".into(),
                limits: vec![LimitMeter {
                    label: "Turns".into(),
                    value: "2 / 20".into(),
                    meter: "2/24".into(),
                }],
            }),
            events_open: false,
            event_count: 3,
            events: Vec::new(),
            has_panel_body: false,
        }
    }

    #[test]
    fn client_inspector_bindings_reject_stale_run_revision_and_removed_tabs() {
        let view = sample_view();
        let select_tools = view
            .bind(Action::Select {
                section: "inspector:heiko-tools".into(),
            })
            .expect("present tab binds");
        let toggle_events = view
            .bind(Action::ToggleEvents {})
            .expect("details events bind");
        let toggle_pane =
            view.bind(Action::Toggle {}).expect("desktop pane toggles");
        assert!(view.admits(&select_tools));
        assert!(view.admits(&toggle_events));
        assert!(view.admits(&toggle_pane));

        assert!(
            view.bind(Action::Select {
                section: "inspector:missing".into(),
            })
            .is_none()
        );

        let mut switched_run = view.clone();
        switched_run.run = "run-2".into();
        assert!(!switched_run.admits(&select_tools));
        assert!(!switched_run.admits(&toggle_events));
        assert!(!switched_run.admits(&toggle_pane));

        let mut removed_tab = view.clone();
        removed_tab
            .tabs
            .retain(|tab| tab.id != "inspector:heiko-tools");
        assert!(!removed_tab.admits(&select_tools));

        let mut drawer = view.clone();
        drawer.placement = Placement::Drawer;
        assert!(drawer.bind(Action::Toggle {}).is_none());
        assert!(!drawer.admits(&toggle_pane));

        let mut closed = view.clone();
        closed.open = false;
        assert!(closed.bind(Action::ToggleEvents {}).is_none());
        assert!(
            closed
                .bind(Action::Select {
                    section: DETAILS_SECTION.into(),
                })
                .is_none()
        );
        assert!(closed.bind(Action::Toggle {}).is_some());

        let mut panel_selected = view;
        panel_selected.selected = "inspector:heiko-tools".into();
        assert!(panel_selected.bind(Action::ToggleEvents {}).is_none());
    }

    #[hegel::test(test_cases = 48)]
    fn client_inspector_never_admits_mismatched_run_revision_or_missing_section(
        tc: TestCase,
    ) {
        let run = tc.draw(gs::text().min_size(1).max_size(16));
        let rev = tc.draw(gs::text().min_size(1).max_size(16));
        let other_run = tc.draw(gs::text().min_size(1).max_size(16));
        let other_rev = tc.draw(gs::text().min_size(1).max_size(16));
        let open = tc.draw(gs::booleans());
        let is_drawer = tc.draw(gs::booleans());
        let section = tc.draw(gs::text().min_size(1).max_size(24));

        let view = View {
            revision: rev.clone(),
            run: run.clone(),
            placement: if is_drawer {
                Placement::Drawer
            } else {
                Placement::Pane
            },
            open,
            selected: DETAILS_SECTION.into(),
            tabs: vec![PanelTab {
                id: "inspector:known".into(),
                title: "Known".into(),
                owner: "known".into(),
                point: ContributionPoint::Inspector,
            }],
            details: None,
            events_open: false,
            event_count: 0,
            events: Vec::new(),
            has_panel_body: false,
        };

        let binding = Binding {
            revision: other_rev.clone(),
            run: other_run.clone(),
            action: Action::Select {
                section: section.clone(),
            },
        };
        let expected = open
            && other_run == run
            && other_rev == rev
            && (section == DETAILS_SECTION || section == "inspector:known");
        assert_eq!(view.admits(&binding), expected);
    }
}
