//! Shared `points::MODELS` and `points::SETUP` UI views for CLI providers.

use heiko_ui_client::plan::ButtonVariant;
use heiko_ui_plugin::{
    points::{SetupAt, SetupView},
    tree::Node,
};
use serde_json::{Value, json};

use crate::config::{CliAct, CliData};

/// Renders a concise flat printed card for a CLI provider on the Models page.
pub fn models_panel(label: &str, cli_name: &str, data: &CliData) -> Node {
    let status = if !data.enabled {
        "Disabled".to_owned()
    } else if data.available {
        match &data.version {
            Some(ver) => format!("Ready · {ver}"),
            None => "Ready".to_owned(),
        }
    } else {
        format!("`{cli_name}` not found on PATH")
    };

    let mut children = vec![Node::row([
        Node::heading(label),
        Node::badge(status, data.available && data.enabled),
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

/// Builds a `SetupView` entry for onboarding (`SetupAt::Model`, optional).
pub fn setup_view(
    step: &'static str,
    label: &str,
    cli_name: &str,
    heading: &str,
    detail: &str,
    data: &CliData,
) -> SetupView {
    SetupView {
        step,
        at: SetupAt::Model,
        title: label.to_owned(),
        tab: Some(label.to_owned()),
        heading: heading.to_owned(),
        detail: detail.to_owned(),
        body: models_panel(label, cli_name, data),
        required: false,
        link: None,
        disabled: None,
    }
}

/// Decodes a UI action name + args into a [`CliAct`].
pub fn parse_action(action: &str, args: &Value) -> Option<CliAct> {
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
