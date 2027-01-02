//! heiko-phones' host half: the server phones connect to, on the window
//! the host gives as [`heiko_ui_plugin::app::App`].

use std::sync::Arc;

use heiko_ui_plugin::{
    Group,
    HostHalf,
    PluginHost,
    PluginInfo,
    Provide,
    ScopedHostCx,
    phones::PairedPhones,
};

use crate::{Act, PhonesData, PhonesUi, bridge::Phones};

/// The host half for heiko's registry.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhonesHost;

/// What the host half keeps: phones, when the host has a window to
/// mirror and a directory to keep them in.
pub struct Host {
    phones: Option<Arc<Phones>>,
}

impl PluginHost for Host {
    async fn new(cx: &ScopedHostCx) -> anyhow::Result<Self> {
        let (Some(window), Some(dir)) = (cx.app(), cx.config_dir()) else {
            return Ok(Self { phones: None });
        };
        let refresh = cx.clone();
        let phones = Phones::open(
            dir.join("phones"),
            window,
            std::sync::Arc::new(move || refresh.refresh()),
        )
        .await?;
        Ok(Self {
            phones: Some(phones),
        })
    }
}

impl HostHalf for PhonesHost {
    type Plugin = PhonesUi;
    type Host = Host;

    async fn catalog(
        &self,
        host: &Host,
        _: &ScopedHostCx,
        _: &(),
    ) -> PluginInfo {
        let allowed = host.phones.as_ref().is_some_and(|p| p.allowed());
        PluginInfo {
            description: if allowed {
                "Pairs mobile devices with heiko on this computer — listening \
                 for phones."
            } else {
                "Pairs mobile devices with heiko on this computer — off."
            }
            .into(),
            group: Group::App,
            ..Default::default()
        }
    }

    async fn data(&self, host: &Host, _: &ScopedHostCx) -> PhonesData {
        host.phones.as_deref().map(Phones::data).unwrap_or_default()
    }

    fn provide(&self, host: &Host, services: &mut Provide<'_>) {
        if let Some(phones) = &host.phones {
            services.offer(
                heiko_ui_plugin::services::names::PAIRED_PHONES,
                phones.clone() as Arc<dyn PairedPhones>,
            );
        }
    }

    /// Listens for phones as the host starts, if they were allowed.
    async fn resume(&self, host: &Host, _: &ScopedHostCx) {
        if let Some(phones) = &host.phones {
            phones.resume().await;
        }
    }

    async fn act(
        &self,
        host: &Host,
        action: serde_json::Value,
        _: &ScopedHostCx,
    ) -> anyhow::Result<Option<serde_json::Value>> {
        let phones = host
            .phones
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Phone listener unavailable"))?;
        let reply = phones.act(serde_json::from_value::<Act>(action)?).await?;
        Ok(reply.map(serde_json::to_value).transpose()?)
    }
}
