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
    NAME,
    Settings,
    backend::CdpClient,
    browser::{LaunchConfig, WsCdpClient},
    plugin::BrowserPlugin,
};

/// `heiko-browser` on the host.
#[derive(Debug, Clone, Copy, Default)]
pub struct BrowserHost;

fn catalog_info(settings: &Settings) -> PluginInfo {
    let note = match (settings.debug_port, settings.binary.as_deref()) {
        (Some(port), _) => Some(Note::new(format!("port {port}"), Tone::Quiet)),
        (None, Some(binary)) if !binary.trim().is_empty() => {
            Some(Note::new(binary.trim().to_owned(), Tone::Quiet))
        }
        _ => None,
    };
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

fn apply_act(settings: &mut Settings, act: Act) {
    match act {
        Act::SetBinary { binary } => {
            settings.binary = binary
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty());
        }
        Act::SetDebugPort { port } => {
            settings.debug_port = port;
        }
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
        if run.is_external_agent() {
            return Ok(Vec::new());
        }
        let decider = run.services.get::<Arc<dyn Decider>>().cloned();
        let config = LaunchConfig {
            binary: settings.binary.clone(),
            debug_port: settings.debug_port,
            user_data_dir: None,
        };
        let plugin = BrowserPlugin::from_factory_with_decider(
            Box::new(move || {
                let config = config.clone();
                Box::pin(async move {
                    let client =
                        WsCdpClient::launch_or_connect(&config).await?;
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
        let act: Act = serde_json::from_value(action)?;
        let mut settings: Settings = cx.settings(NAME);
        apply_act(&mut settings, act);
        cx.save_settings(&settings).await?;
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_act_updates_and_normalizes_settings() {
        let mut settings = Settings::default();

        apply_act(
            &mut settings,
            Act::SetBinary {
                binary: Some("  /usr/bin/chromium  ".into()),
            },
        );
        assert_eq!(
            settings,
            Settings {
                binary: Some("/usr/bin/chromium".into()),
                debug_port: None,
            }
        );

        apply_act(&mut settings, Act::SetDebugPort { port: Some(9222) });
        assert_eq!(
            settings,
            Settings {
                binary: Some("/usr/bin/chromium".into()),
                debug_port: Some(9222),
            }
        );

        apply_act(
            &mut settings,
            Act::SetBinary {
                binary: Some("   ".into()),
            },
        );
        assert_eq!(
            settings,
            Settings {
                binary: None,
                debug_port: Some(9222),
            }
        );
    }

    #[test]
    fn catalog_reports_group_and_settings_note() {
        let default_info = catalog_info(&Settings::default());
        assert_eq!(default_info.group, Group::Tools);
        assert_eq!(default_info.note, None);
        assert!(default_info.description.contains("CDP"));

        let port_info = catalog_info(&Settings {
            binary: Some("/usr/bin/chromium".into()),
            debug_port: Some(9222),
        });
        assert_eq!(
            port_info.note.as_ref().map(|note| note.text.as_str()),
            Some("port 9222")
        );

        let binary_info = catalog_info(&Settings {
            binary: Some("/usr/bin/chromium".into()),
            debug_port: None,
        });
        assert_eq!(
            binary_info.note.as_ref().map(|note| note.text.as_str()),
            Some("/usr/bin/chromium")
        );
    }
}
