//! What the plugin declares and shows. The client draws its page.

use heiko_ai::providers;
use heiko_ui_plugin::{
    Declaration,
    Manifest,
    UiPlugin,
    ViewCx,
    keys::{ACT, Act, Data, NAME},
    provider::PROVIDER,
    services::names,
};
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default)]
pub struct KeysUi;

impl UiPlugin for KeysUi {
    type State = ();
    type Data = Data;
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        let hosts: Vec<&str> = providers::providers()
            .iter()
            .filter_map(|provider| {
                provider.url.strip_prefix("https://")?.split('/').next()
            })
            .collect();
        Declaration::new()
            .after(&["heiko-google"])
            .fills(&[PROVIDER.name()])
            .provides(&[names::PROVIDER_KEYS])
            .network(&hosts)
            .secrets(&["model providers"])
            .computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        if action == ACT
            && let Ok(act) = serde_json::from_value::<Act>(args.clone())
        {
            view.handle.act(act);
        }
    }
}
