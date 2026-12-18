//! The UI half every CLI provider plugin has: [`CliUi`], with its
//! `points::MODELS` panel, its optional `points::SETUP` step and its
//! `points::CARD` steps, for the plugin a [`CliPlugin`] describes.

use std::marker::PhantomData;

use heiko_ui_client::plan::ButtonVariant;
use heiko_ui_plugin::{
    CallData,
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtCard, AtSetup, SetupAt, SetupView},
    provider::PROVIDER,
    step::Step,
    tree::Node,
};
use serde_json::{Value, json};

use crate::config::{CliAct, CliData, CliSettings, DISABLED};

/// What one CLI provider plugin differs in on screen. The plugin gives it
/// on a marker type, and [`CliUi`] of that type is its UI half.
pub trait CliPlugin: Send + Sync + 'static {
    /// The plugin's name as registered in heiko.
    const NAME: &'static str;
    /// The provider as people read it.
    const LABEL: &'static str;
    /// The CLI's executable name on `PATH`.
    const BINARY: &'static str;
    /// The plugin's step in Setup.
    const SETUP_STEP: &'static str;
    /// That step's heading.
    const SETUP_HEADING: &'static str;
    /// The sentence under the heading.
    const SETUP_DETAIL: &'static str;

    /// The Spine step of a call to `tool`, one of the CLI's own tools;
    /// none for any other tool.
    fn step(tool: &str, data: &CallData) -> Option<Step>;
}

/// The UI half of the CLI provider plugin `P` describes.
pub struct CliUi<P>(PhantomData<fn() -> P>);

impl<P> Default for CliUi<P> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<P: CliPlugin> UiPlugin for CliUi<P> {
    type State = ();
    type Data = CliData;
    type ProjectData = ();
    type Settings = CliSettings;

    fn name(&self) -> &'static str {
        P::NAME
    }

    fn declaration(&self) -> Declaration {
        // After the providers a person signs in to: setup's first step
        // is ChatGPT's sign-in (ADR 0045), and a CLI's step, which asks
        // nothing, would be first by its name.
        Declaration::new()
            .after(&["heiko-chatgpt", "heiko-openrouter"])
            .before(&["heiko-google"])
            .fills(&[PROVIDER.name()])
            .computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::MODELS, models_view::<P>)
            .contribute(points::SETUP, setup_step::<P>)
            .contribute(points::CARD, card_step::<P>)
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if let Some(act) = parse_action(action, args) {
            view.handle.act(act);
        }
    }
}

/// Renders a concise flat printed card for a CLI provider on the Models page.
fn models_panel(label: &str, data: &CliData) -> Node {
    // Why a CLI is not ready is the line under its path (`data.error`):
    // the name that was not found, or the configured binary that was
    // not, or cannot be run.
    let status = if !data.enabled {
        DISABLED.to_owned()
    } else if data.available {
        match &data.version {
            Some(ver) => format!("Ready · {ver}"),
            None => "Ready".to_owned(),
        }
    } else {
        "Not ready".to_owned()
    };

    let mut children = vec![Node::row([
        Node::heading(label),
        Node::badge(status, false),
    ])];

    if let Some(path) = &data.binary_path {
        children.push(Node::text(format!("CLI: {path}")));
    }
    if data.available && data.enabled && data.model_count > 0 {
        children
            .push(Node::text(format!("{} models available", data.model_count)));
    }
    if let Some(err) = &data.error {
        children.push(Node::text(err.clone()));
    }

    let toggle_label = if data.enabled { "Disable" } else { "Enable" };
    children.push(Node::row([
        Node::button("Refresh", ButtonVariant::Secondary, "refresh", json!({})),
        Node::button(
            toggle_label,
            ButtonVariant::Secondary,
            "set_enabled",
            json!({ "enabled": !data.enabled }),
        ),
    ]));

    Node::card(children)
}

fn models_view<P: CliPlugin>(
    _: &AtApp,
    view: &mut ViewCx<'_, CliUi<P>>,
) -> Option<Node> {
    Some(models_panel(P::LABEL, view.data))
}

/// The plugin's entry in onboarding (`SetupAt::Model`, optional).
fn setup_step<P: CliPlugin>(
    _: &AtSetup,
    view: &mut ViewCx<'_, CliUi<P>>,
) -> Option<SetupView> {
    Some(SetupView {
        step: P::SETUP_STEP,
        at: SetupAt::Model,
        title: P::LABEL.to_owned(),
        tab: Some(P::LABEL.to_owned()),
        heading: P::SETUP_HEADING.to_owned(),
        detail: P::SETUP_DETAIL.to_owned(),
        body: models_panel(P::LABEL, view.data),
        required: false,
        link: None,
        disabled: None,
    })
}

fn card_step<P: CliPlugin>(
    at: &AtCard,
    _: &mut ViewCx<'_, CliUi<P>>,
) -> Option<Step> {
    P::step(&at.tool, &at.data)
}

/// Decodes a UI action name + args into a [`CliAct`].
fn parse_action(action: &str, args: &Value) -> Option<CliAct> {
    match action {
        "refresh" => Some(CliAct::Refresh),
        "set_enabled" => Some(CliAct::SetEnabled {
            enabled: args
                .get("enabled")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_client::plan::Node as PlanNode;

    use super::*;

    fn find_badges<'a>(node: &'a PlanNode, out: &mut Vec<(&'a str, bool)>) {
        match node {
            PlanNode::Badge { text, hot, .. } => {
                out.push((text.as_str(), *hot))
            }
            PlanNode::Stack { children, .. }
            | PlanNode::Row { children, .. } => {
                for child in children {
                    find_badges(child, out);
                }
            }
            PlanNode::Styled { content, .. } => find_badges(content, out),
            PlanNode::Header { header, content } => {
                find_badges(header, out);
                find_badges(content, out);
            }
            PlanNode::Footer { footer, content } => {
                find_badges(footer, out);
                find_badges(content, out);
            }
            PlanNode::Split { rail, content, .. } => {
                find_badges(rail, out);
                find_badges(content, out);
            }
            _ => {}
        }
    }

    #[test]
    fn ready_status_badge_is_not_hot() {
        let ready = models_panel(
            "Antigravity",
            &CliData {
                available: true,
                enabled: true,
                version: Some("1.5.21".to_owned()),
                model_count: 3,
                ..CliData::default()
            },
        );
        let (root, _, _) = ready.plan_parts().expect("expected Plan node");
        let mut badges = Vec::new();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Ready · 1.5.21", false)]);

        let disabled = models_panel(
            "Antigravity",
            &CliData {
                available: true,
                enabled: false,
                ..CliData::default()
            },
        );
        let (root, _, _) = disabled.plan_parts().expect("expected Plan node");
        badges.clear();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Disabled", false)]);

        let not_ready = models_panel(
            "Antigravity",
            &CliData {
                available: false,
                enabled: true,
                ..CliData::default()
            },
        );
        let (root, _, _) = not_ready.plan_parts().expect("expected Plan node");
        badges.clear();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Not ready", false)]);
    }
}
