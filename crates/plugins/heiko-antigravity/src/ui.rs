//! UI half for `heiko-antigravity`: Models panel, optional Setup step, and
//! first-class Spine `points::CARD` steps for Antigravity CLI's native tools.

use heiko_cli_agent::{
    config::{CliData, CliSettings},
    step::antigravity_step,
    ui::{models_panel, parse_action, setup_view},
};
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    points::{self, AtApp, AtCard, AtSetup, SetupView},
    provider::PROVIDER,
    step::Step,
    tree::Node,
};
use serde_json::Value;

use crate::{CLI_BINARY, LABEL, NAME};

pub const STEP: &str = "antigravity";

/// UI plugin for Antigravity CLI.
#[derive(Debug, Clone, Copy, Default)]
pub struct AntigravityUi;

impl UiPlugin for AntigravityUi {
    type State = ();
    type Data = CliData;
    type ProjectData = ();
    type Settings = CliSettings;

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .before(&["heiko-google"])
            .fills(&[PROVIDER.name()])
            .computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .contribute(points::MODELS, models_view)
            .contribute(points::SETUP, setup_step)
            .contribute(points::CARD, card_step)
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

fn models_view(
    _: &AtApp,
    view: &mut ViewCx<'_, AntigravityUi>,
) -> Option<Node> {
    Some(models_panel(LABEL, CLI_BINARY, view.data))
}

fn setup_step(
    _: &AtSetup,
    view: &mut ViewCx<'_, AntigravityUi>,
) -> Option<SetupView> {
    Some(setup_view(
        STEP,
        LABEL,
        CLI_BINARY,
        "Use Antigravity CLI",
        "Run agents through your local `agy` CLI and its native tools.",
        view.data,
    ))
}

fn card_step(at: &AtCard, _: &mut ViewCx<'_, AntigravityUi>) -> Option<Step> {
    antigravity_step(&at.tool, &at.data)
}
