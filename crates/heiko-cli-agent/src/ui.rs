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
    tree::{Node, draft_key},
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
        if action == CONTINUE && view.data.ready() {
            view.handle.setup_done();
        } else if let Some(act) = parse_action(action, args) {
            // The field keeps the path it saved; it is emptied with it.
            if act == (CliAct::SetBinary { binary: None }) {
                view.handle.set_ui(draft_key(BINARY_FIELD), None);
            }
            view.handle.act(act);
        }
    }
}

/// The field a CLI's path is typed in, and the action its Enter sends.
const BINARY_FIELD: &str = "binary";
const SET_BINARY: &str = "set_binary";
const CLEAR_BINARY: &str = "clear_binary";
const CONTINUE: &str = "continue";
/// The button that unsets the saved path: the CLI is looked up by its
/// name again, as the empty field's placeholder says.
const CLEAR_LABEL: &str = "Clear path";

/// Renders a concise flat printed card for a CLI provider on the Models page.
fn models_panel<P: CliPlugin>(data: &CliData, settings: &CliSettings) -> Node {
    let (status, enabled) = match data {
        CliData::Checking => ("Checking".to_owned(), settings.enabled),
        CliData::Disabled { .. } => (DISABLED.to_owned(), false),
        CliData::Unavailable { .. } => ("Not ready".to_owned(), true),
        CliData::Ready { version, .. } => (
            match version {
                Some(ver) => format!("Ready · {ver}"),
                None => "Ready".to_owned(),
            },
            true,
        ),
    };

    let mut children = vec![Node::row([
        Node::heading(P::LABEL),
        Node::badge(status, false),
    ])];

    if let Some(path) = data.binary_path() {
        children.push(Node::text(format!("CLI: {path}")));
    }
    if let CliData::Ready { model_count, .. } = data {
        children.push(Node::text(format!("{model_count} models available")));
    }

    // The CLI's path, saved with Enter and kept in the field. Empty, the
    // CLI is looked up by its name. Why a CLI is not ready is the line
    // under the field: the name that was not found, or
    // the configured binary that was not, or cannot be run.
    children.push(Node::text("Path to the CLI"));
    children.push(Node::input(
        BINARY_FIELD,
        format!("`{}` from PATH", P::BINARY),
        SET_BINARY,
        true,
    ));
    if let CliData::Unavailable { error, .. } = data {
        children.push(Node::text(error.clone()));
    }

    let toggle_label = if enabled { "Disable" } else { "Enable" };
    let mut buttons = vec![
        Node::button("Refresh", ButtonVariant::Secondary, "refresh", json!({})),
        Node::button(
            toggle_label,
            ButtonVariant::Secondary,
            "set_enabled",
            json!({ "enabled": !enabled }),
        ),
    ];
    if settings.binary.is_some() {
        buttons.push(Node::button(
            CLEAR_LABEL,
            ButtonVariant::Secondary,
            CLEAR_BINARY,
            json!({}),
        ));
    }
    children.push(Node::row(buttons));

    Node::card(children)
}

fn models_view<P: CliPlugin>(
    _: &AtApp,
    view: &mut ViewCx<'_, CliUi<P>>,
) -> Option<Node> {
    Some(models_panel::<P>(view.data, view.settings))
}

/// The plugin's entry in onboarding (`SetupAt::Model`, optional).
fn setup_step<P: CliPlugin>(
    _: &AtSetup,
    view: &mut ViewCx<'_, CliUi<P>>,
) -> Option<SetupView> {
    let panel = models_panel::<P>(view.data, view.settings);
    let body = if view.data.ready() {
        Node::stack([
            panel,
            Node::button(
                "Continue",
                ButtonVariant::Primary,
                CONTINUE,
                json!({}),
            ),
        ])
    } else {
        panel
    };
    Some(SetupView {
        step: P::SETUP_STEP,
        at: SetupAt::Model,
        title: P::LABEL.to_owned(),
        tab: Some(P::LABEL.to_owned()),
        heading: P::SETUP_HEADING.to_owned(),
        detail: P::SETUP_DETAIL.to_owned(),
        body,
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
            enabled: args.get("enabled")?.as_bool()?,
        }),
        // The field sends its text, trimmed and never empty.
        SET_BINARY => Some(CliAct::SetBinary {
            binary: Some(args.get("text")?.as_str()?.to_owned()),
        }),
        CLEAR_BINARY => Some(CliAct::SetBinary { binary: None }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, rc::Rc};

    use heiko_ui_client::plan::Node as PlanNode;
    use heiko_ui_plugin::{Handle, Request};

    use super::*;

    struct Fake;

    impl CliPlugin for Fake {
        const NAME: &'static str = "fake-cli";
        const LABEL: &'static str = "Fake CLI";
        const BINARY: &'static str = "fake";
        const SETUP_STEP: &'static str = "fake";
        const SETUP_HEADING: &'static str = "Fake";
        const SETUP_DETAIL: &'static str = "A fake.";

        fn step(_: &str, _: &CallData) -> Option<Step> {
            None
        }
    }

    fn settings(binary: Option<&str>) -> CliSettings {
        CliSettings {
            enabled: true,
            binary: binary.map(str::to_owned),
        }
    }

    /// The panel as it is sent to be drawn.
    fn panel(data: &CliData, settings: &CliSettings) -> String {
        models_panel::<Fake>(data, settings).value().to_string()
    }

    /// What pressing `action` with `args` asks of the interface.
    fn pressed(data: CliData, action: &str, args: Value) -> Vec<Request> {
        let asked: Rc<RefCell<Vec<Request>>> = Rc::default();
        let heard = asked.clone();
        let plugin = CliUi::<Fake>::default();
        heiko_ui_plugin::testing::with_view(
            &plugin,
            data,
            Handle::new(
                Fake::NAME,
                Rc::new(move |_, request| heard.borrow_mut().push(request)),
            ),
            |view| plugin.on_action(action, &args, view),
        );
        asked.take()
    }

    // The field says what leaving it empty means, with the CLI's own
    // name, and keeps what it saved.
    #[test]
    fn the_panel_has_a_path_field_that_names_the_cli_looked_up() {
        let drawn = panel(&CliData::default(), &settings(None));
        assert!(drawn.contains("Path to the CLI"), "{drawn}");
        assert!(drawn.contains("`fake` from PATH"), "{drawn}");
        let node = models_panel::<Fake>(&CliData::default(), &settings(None));
        let Node::Plan { bindings, .. } = node else {
            panic!("a plan");
        };
        assert!(bindings.values().any(|act| matches!(
            act,
            heiko_ui_plugin::tree::Act::Submit { field, action, keep, .. }
                if field == BINARY_FIELD && action == SET_BINARY && *keep
        )));
    }

    // Why the CLI is not ready is under the field, in the words the
    // model's row has.
    #[test]
    fn a_bad_path_s_reason_is_under_the_field() {
        let reason = "Configured binary `/opt/gone` was not found";
        let data = CliData::Unavailable {
            binary_path: None,
            error: reason.to_owned(),
        };
        let drawn = panel(&data, &settings(Some("/opt/gone")));
        let field = drawn.find("Path to the CLI").expect("the field");
        let why = drawn.find(reason).expect("the reason");
        assert!(field < why, "{drawn}");
        assert!(drawn.contains("Not ready"), "{drawn}");
    }

    // The button that returns to the lookup is there only while a path
    // is saved.
    #[test]
    fn only_a_saved_path_can_be_cleared() {
        let data = CliData::default();
        assert!(!panel(&data, &settings(None)).contains(CLEAR_LABEL));
        assert!(
            panel(&data, &settings(Some("/opt/fake"))).contains(CLEAR_LABEL)
        );
    }

    #[test]
    fn the_field_s_text_is_saved_as_the_binary() {
        assert_eq!(
            pressed(
                CliData::Checking,
                SET_BINARY,
                json!({ "text": "/opt/fake" })
            ),
            [Request::Act(json!({
                "do": "set_binary",
                "binary": "/opt/fake"
            }))]
        );
    }

    // Clearing unsets the binary and empties the field that kept it.
    #[test]
    fn clearing_unsets_the_binary_and_empties_the_field() {
        assert_eq!(
            pressed(CliData::Checking, CLEAR_BINARY, json!({})),
            [
                Request::Ui {
                    key: "binary.draft".to_owned(),
                    value: None
                },
                Request::Act(json!({ "do": "set_binary", "binary": null })),
            ]
        );
    }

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

    fn ready_data() -> CliData {
        CliData::Ready {
            binary_path: "/opt/fake".to_owned(),
            version: Some("1.5.21".to_owned()),
            model_count: 3usize.try_into().expect("nonzero"),
        }
    }

    #[test]
    fn only_a_ready_cli_accepts_continue() {
        for data in [
            CliData::Checking,
            CliData::Disabled {
                binary_path: Some("/opt/fake".to_owned()),
            },
            CliData::Unavailable {
                binary_path: None,
                error: "Missing CLI".to_owned(),
            },
        ] {
            assert!(pressed(data, CONTINUE, json!({})).is_empty());
        }
        assert_eq!(
            pressed(ready_data(), CONTINUE, json!({})),
            [Request::SetupDone]
        );
    }

    #[test]
    fn ready_status_badge_is_not_hot() {
        let ready = models_panel::<Fake>(&ready_data(), &settings(None));
        let (root, _) = ready.plan_parts().expect("expected Plan node");
        let mut badges = Vec::new();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Ready · 1.5.21", false)]);

        let disabled = models_panel::<Fake>(
            &CliData::Disabled { binary_path: None },
            &settings(None),
        );
        let (root, _) = disabled.plan_parts().expect("expected Plan node");
        badges.clear();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Disabled", false)]);

        let not_ready = models_panel::<Fake>(
            &CliData::Unavailable {
                binary_path: None,
                error: "Missing CLI".to_owned(),
            },
            &settings(None),
        );
        let (root, _) = not_ready.plan_parts().expect("expected Plan node");
        badges.clear();
        find_badges(root, &mut badges);
        assert_eq!(badges, vec![("Not ready", false)]);
    }
}
