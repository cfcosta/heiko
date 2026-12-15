//! Sandboxed renderer for Luau `app:render_tree(...)` tests backed by
//! [`heiko_ui_client::plan::Node`] and [`heiko_ui_tree_rune::client::Draw`].

use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    RecordId,
    binding::{LocalControl, MountId, Owner, Registry},
    plan::{
        BindingRef,
        Limits,
        Node as PlanNode,
        NodeKey,
        Plan,
        graph_control_key,
    },
};
use heiko_ui_data::theme::Palette;
use heiko_ui_plugin::tree::{Act, LowerOptions, Node as PluginNode};
use heiko_ui_tree_rune::client::Draw;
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
    pub(super) plan: Plan,
    pub(super) owner: Owner,
    pub(super) registry: Registry<SandboxAction>,
    pub(super) mount: MountId,
    pub(super) bindings: BTreeMap<BindingRef, LocalControl>,
    pub(super) last_piece: Option<Value>,
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) acted: Vec<SandboxAction>,
}

impl TreeSandboxState {
    pub(super) fn new(width: f32, height: f32) -> Self {
        let owner = sandbox_owner();
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).expect("sandbox mount");
        let plan = Plan::new(
            PlanNode::Text {
                key: None,
                text: String::new(),
            },
            sandbox_limits(),
        )
        .expect("empty sandbox plan");
        Self {
            plan,
            owner,
            registry,
            mount,
            bindings: BTreeMap::new(),
            last_piece: None,
            width,
            height,
            acted: Vec::new(),
        }
    }

    pub(super) fn set_piece(&mut self, piece: &Value) {
        self.last_piece = Some(piece.clone());
        self.rebuild();
    }

    pub(super) fn resize(&mut self, width: f32, height: f32) {
        let was_compact = self.width < 720.0;
        self.width = width;
        self.height = height;
        if was_compact != (width < 720.0) && self.last_piece.is_some() {
            self.rebuild();
        }
    }

    fn rebuild(&mut self) {
        let Some(piece) = self.last_piece.as_ref() else {
            return;
        };
        let opts = LowerOptions {
            plugin: Some("plugin"),
            action_prefix: Some("luau/"),
            compact: self.width < 720.0,
            map_link: None,
            submit_action: None,
        };
        let lowered = PluginNode::lower(piece, &opts);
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
        let mut controls = Vec::new();
        let mut binding_map = BTreeMap::new();
        collect_sandbox_controls(
            &root,
            &act_bindings,
            &mut controls,
            &mut binding_map,
        );
        let plan = Plan::new(root, sandbox_limits()).unwrap_or_else(|_| {
            Plan::new(
                PlanNode::Text {
                    key: None,
                    text: String::new(),
                },
                sandbox_limits(),
            )
            .expect("fallback plan")
        });
        let _ = self.registry.paint(self.mount, controls);
        self.plan = plan;
        self.bindings = binding_map;
    }
}

pub(super) fn tree_sandbox_view(
    s: &TreeSandboxState,
    _cx: &mut Cx<TreeSandboxState>,
) -> El {
    let palette = &Palette::HEIKO;
    let on_press =
        Rc::new(|state: &mut TreeSandboxState, handle, _tx: &mut _| {
            if let Some(action) = state.registry.resolve(&state.owner, handle) {
                state.acted.push(action.clone());
            }
        });
    let input_view = |_key: &NodeKey, label: &str| -> Option<El> {
        Some(el().child(text(label.to_owned())))
    };
    let drawn = Draw {
        palette,
        registry: &s.registry,
        mount: s.mount,
        bindings: &s.bindings,
        on_press,
        preserve_focus: None,
        child: &|_| None,
        on_virtual_range: None,
        virtual_scroll: None,
        compact: s.width < 720.0,
        width: s.width,
    }
    .render_with_shortcuts(&s.plan, &input_view, &|_| None)
    .map(|frame| frame.view)
    .unwrap_or_else(|_| col());

    col()
        .key("tree-sandbox")
        .w_full()
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(el().w(s.width).child(drawn.w_full()))
}

fn sandbox_owner() -> Owner {
    Owner {
        window: 1,
        surface: "tree-sandbox".into(),
        package: PackageId::new("tree-sandbox"),
        contribution: ContributionId::new("sandbox"),
        project: None,
    }
}

fn sandbox_limits() -> Limits {
    Limits {
        depth: 64,
        nodes: 8192,
        bytes: 512 * 1024,
        children: 512,
    }
}

fn act_to_sandbox(act: &Act) -> SandboxAction {
    match act {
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
        Act::Submit { action, .. } => SandboxAction::Plugin {
            action: action.clone(),
            args: json!({}),
        },
    }
}

fn collect_sandbox_controls(
    node: &PlanNode,
    bindings: &BTreeMap<u64, Act>,
    controls: &mut Vec<(LocalControl, SandboxAction)>,
    binding_map: &mut BTreeMap<BindingRef, LocalControl>,
) {
    match node {
        PlanNode::Styled { content, .. } => {
            collect_sandbox_controls(content, bindings, controls, binding_map);
        }
        PlanNode::Row { children, .. } | PlanNode::Stack { children, .. } => {
            for child in children {
                collect_sandbox_controls(
                    child,
                    bindings,
                    controls,
                    binding_map,
                );
            }
        }
        PlanNode::Header { header, content } => {
            collect_sandbox_controls(header, bindings, controls, binding_map);
            collect_sandbox_controls(content, bindings, controls, binding_map);
        }
        PlanNode::Footer { footer, content } => {
            collect_sandbox_controls(footer, bindings, controls, binding_map);
            collect_sandbox_controls(content, bindings, controls, binding_map);
        }
        PlanNode::Split { rail, content, .. } => {
            collect_sandbox_controls(rail, bindings, controls, binding_map);
            collect_sandbox_controls(content, bindings, controls, binding_map);
        }
        PlanNode::Button { key, binding, .. } => {
            if let Some(act) = bindings.get(&binding.0) {
                let local = LocalControl {
                    entity: None,
                    key: key.clone(),
                };
                controls.push((local.clone(), act_to_sandbox(act)));
                binding_map.insert(*binding, local);
            }
        }
        PlanNode::Input { key, submit, .. } => {
            if let Some(binding) = submit
                && let Some(act) = bindings.get(&binding.0)
            {
                let local = LocalControl {
                    entity: None,
                    key: key.clone(),
                };
                controls.push((local.clone(), act_to_sandbox(act)));
                binding_map.insert(*binding, local);
            }
        }
        PlanNode::Graph { key, nodes, .. } => {
            for gn in nodes {
                if let Some(binding) = gn.binding
                    && let Some(act) = bindings.get(&binding.0)
                {
                    let local = LocalControl {
                        entity: Some(RecordId::new(gn.id.0.clone())),
                        key: graph_control_key(key, &gn.id),
                    };
                    controls.push((local.clone(), act_to_sandbox(act)));
                    binding_map.insert(binding, local);
                }
            }
        }
        PlanNode::Text { .. }
        | PlanNode::Prose { .. }
        | PlanNode::Code { .. }
        | PlanNode::Rule { .. }
        | PlanNode::Badge { .. }
        | PlanNode::VirtualList { .. }
        | PlanNode::Mount { .. } => {}
    }
}
