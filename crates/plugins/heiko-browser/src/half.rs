//! Host half for `heiko-browser` (ADR 0030).

use std::sync::Arc;

use heiko_agent::plugin::Plugin;
use heiko_decide::Decider;
use heiko_ui_data::theme::Tone;
use heiko_ui_plugin::{
    Group,
    HostHalf,
    Note,
    PluginInfo,
    RunCtx,
    ScopedHostCx,
};
use serde_json::Value;

use crate::{
    Act,
    BrowserUi,
    Settings,
    backend::CdpClient,
    browser::WsCdpClient,
    plugin::BrowserPlugin,
};

/// `heiko-browser` on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct BrowserHost;

fn catalog_info(settings: &Settings) -> PluginInfo {
    let note = settings
        .binary
        .as_ref()
        .map(|_| Note::new("Custom browser", Tone::Quiet));
    PluginInfo {
        group: Group::Tools,
        note,
        description: "Headless Chromium automation over CDP, exposed to \
                      agents as `tools.browser_*` in Luau codemode."
            .into(),
        page: None,
        ..Default::default()
    }
}

impl HostHalf for BrowserHost {
    type Plugin = BrowserUi;
    type Host = ();

    async fn agent_plugins(
        &self,
        _host: &(),
        run: &RunCtx,
        settings: &Settings,
    ) -> anyhow::Result<Vec<Box<dyn Plugin>>> {
        let decider = run.services.get::<Arc<dyn Decider>>().cloned();
        let binary = settings.binary.clone();
        let plugin = BrowserPlugin::from_factory_with_decider(
            Box::new(move || {
                let binary = binary.clone();
                Box::pin(async move {
                    let client = WsCdpClient::launch(binary.as_deref()).await?;
                    Ok(Arc::new(client) as Arc<dyn CdpClient>)
                })
            }),
            decider,
        );
        Ok(vec![Box::new(plugin)])
    }

    async fn catalog(
        &self,
        _host: &(),
        _cx: &ScopedHostCx,
        settings: &Settings,
    ) -> PluginInfo {
        catalog_info(settings)
    }

    async fn act(
        &self,
        _host: &(),
        action: Value,
        cx: &ScopedHostCx,
    ) -> anyhow::Result<Option<Value>> {
        let Act::SetBinary { binary } = serde_json::from_value(action)?;
        let settings = Settings {
            binary: binary
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty()),
        };
        cx.save_settings(&settings).await?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn managed_browser_settings_never_accept_attach_commands() {
        assert!(
            serde_json::from_value::<Settings>(json!({"debug_port": 9222}))
                .is_err()
        );
        assert!(
            serde_json::from_value::<Act>(
                json!({"act":"set_debug_port","port":9222})
            )
            .is_err()
        );
        let settings = Settings {
            binary: Some("/private/chromium".into()),
        };
        assert_eq!(
            catalog_info(&settings).note.unwrap().text,
            "Custom browser"
        );
    }
}
