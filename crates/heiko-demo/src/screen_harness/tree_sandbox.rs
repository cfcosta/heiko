//! Sandboxed renderer for Luau `app:render_tree(...)` tests backed by
//! [`heiko_ui_client::plan::Node`] and [`heiko_ui_tree_rune::client::Draw`].

use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::Owner,
    plan::Node as PlanNode,
};
use heiko_ui_kit_rune::theme::sp;
use heiko_ui_plugin::tree::{Act, Node as PluginNode, PieceSource};
use rune::{Cx, El, ScrollSpec, col, el, text};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SandboxAction {
    Plugin { action: String, args: Value },
    Navigate(String),
    Ui { key: String, value: Value },
}

impl SandboxAction {
    pub(super) fn into_json(self) -> Value {
        match self {
            Self::Plugin { action, args } => json!({
                "kind": "plugin",
                "action": action,
                "args": args,
            }),
            Self::Navigate(link) => json!({
                "kind": "navigate",
                "link": link,
            }),
            Self::Ui { key, value } => json!({
                "kind": "ui",
                "key": key,
                "value": value,
            }),
        }
    }
}

pub(super) struct TreeSandboxState {
    piece: Value,
    view: El,
    pub(super) acted: Vec<SandboxAction>,
}

impl TreeSandboxState {
    pub(super) fn new(piece: Value, width: f32) -> Result<Self, String> {
        Ok(Self {
            view: render(&piece, width)?,
            piece,
            acted: Vec::new(),
        })
    }

    pub(super) fn resize(&mut self, width: f32) -> Result<(), String> {
        self.view = render(&self.piece, width)?;
        Ok(())
    }
}

/// Compute the frame while the caller can still report a failing test.
fn render(piece: &Value, width: f32) -> Result<El, String> {
    let opts = PieceSource {
        plugin: "plugin",
        action_prefix: "luau/",
        map_link: None,
        app_credentials: false,
        submit_action: None,
    };
    let lowered = PluginNode::lower(piece, Some(&opts));
    let (root, act_bindings) = match lowered {
        PluginNode::Plan { root, bindings, .. } => (root, bindings),
        PluginNode::Fetched { key, .. } => (
            PlanNode::Text {
                key: None,
                text: format!("Loading {key}…"),
            },
            BTreeMap::new(),
        ),
    };
    let drawn = heiko_ui_tree_rune::client::PluginView {
        owner: sandbox_owner(),
        root,
        bindings: &act_bindings,
        on_press: Rc::new(|state: &mut TreeSandboxState, action: &Act, _tx| {
            state.acted.push(act_to_sandbox(action));
        }),
        input: &|_, _, label| Some(el().child(text(label.to_owned()))),
        child: &|_| None,
        is_open: None,
        compact: width < 720.0,
        width,
    }
    .render()?;
    // The space a page has around it in the app.
    let around = sp(if width < 720.0 { 4.0 } else { 6.0 });
    Ok(el().w(width).px(around).child(drawn.w_full()))
}

pub(super) fn tree_sandbox_view(
    s: &TreeSandboxState,
    _cx: &mut Cx<TreeSandboxState>,
) -> El {
    col()
        .key("tree-sandbox")
        .w_full()
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(s.view.clone())
}

#[test]
fn an_invalid_graph_is_a_failed_render() {
    let result = TreeSandboxState::new(
        json!({
            "piece":"graph",
            "nodes":[{"id":"a"}],
            "edges":[["a","missing"]]
        }),
        390.,
    );
    assert!(matches!(result,Err(e) if e.contains("missing endpoint")));
}

fn sandbox_owner() -> Owner {
    Owner {
        window: 1,
        surface: "tree-sandbox".into(),
        package: PackageId::new("tree-sandbox"),
        contribution: ContributionId::new("sandbox"),
        workspace: None,
    }
}

fn act_to_sandbox(act: &Act) -> SandboxAction {
    match act {
        Act::SaveKey(_) => unreachable!("the sandbox never binds credentials"),
        Act::Plugin { action, args } => SandboxAction::Plugin {
            action: action.clone(),
            args: args.clone(),
        },
        Act::Navigate(link) => SandboxAction::Navigate(
            serde_json::to_value(link)
                .unwrap_or(Value::Null)
                .to_string(),
        ),
        Act::Ui { key, value } => SandboxAction::Ui {
            key: key.clone(),
            value: value.clone().unwrap_or(Value::Null),
        },
        Act::UiToggle { key, default } => SandboxAction::Ui {
            key: key.clone(),
            value: Value::Bool(!default),
        },
        Act::Submit { action, .. } => SandboxAction::Plugin {
            action: action.clone(),
            args: json!({}),
        },
    }
}
