//! Phones, as a plugin (decision 0013, ADR 0045): once "Allow phones" is
//! on, heiko listens for them on this computer, pairs them by a code they
//! scan, and carries the window's mirror both ways. What crosses and
//! what a phone may ask stay the kernel's ([`heiko_ui_plugin::app`]); this
//! plugin only carries it, so it reaches nothing a phone may not.
//!
//! The sidebar's Everywhere entry is the plugin's. Pairing controls stay on
//! the computer (`computer_only`): its data holds the pairing code.

#[cfg(feature = "host")]
mod bridge;
#[cfg(feature = "host")]
mod half;

#[cfg(feature = "host")]
pub use bridge::Phones;
#[cfg(feature = "host")]
pub use half::PhonesHost;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    NavEntry,
    UiPlugin,
    ViewCx,
    points::{self, AtApp},
    services::names,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const NAME: &str = "heiko-phones";
/// The Phones page.
pub const PAGE: &str = "phones";
/// The page's buttons' action: its `args` are the [`Act`] to carry out.
pub const ACT: &str = "act";
/// "Allow phones", as its two segments send it: `{ value }`, on or off.
pub const ALLOW: &str = "allow";

/// What the Phones page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonesData {
    /// "Allow phones": off until the person turns it on.
    pub allowed: bool,
    /// Where a phone could reach this computer.
    pub addresses: Vec<LocalAddress>,
    /// Where heiko listens, once it does: `100.84.12.7:7443`.
    pub listening: Option<String>,
    pub code: Option<ShownCode>,
    pub paired: Vec<Paired>,
    /// Why heiko could not listen, or what last went wrong.
    pub error: Option<String>,
}

/// An address of this computer a phone could reach it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAddress {
    pub ip: String,
    /// Where it is, in words: `Tailscale`, `wlan0`.
    pub label: String,
}

/// A pairing code on screen, until it expires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownCode {
    /// The code as the QR code holds it.
    pub text: String,
    /// Where it reaches the computer.
    pub address: String,
    pub secret: String,
    /// The certificate's fingerprint, short.
    pub certificate: String,
    /// The whole fingerprint, in lines, for a phone that types the
    /// address to compare with.
    pub lines: Vec<String>,
    /// When it stops working, in milliseconds since 1970.
    pub expires: i64,
}

/// A paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub id: String,
    pub name: String,
    /// When it paired: `2026-09-30T12:03:11Z`.
    pub paired_at: String,
    pub last_seen: Option<String>,
}

/// What the person asked of the Phones page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "kebab-case")]
pub enum Act {
    Allow {
        allow: bool,
    },
    /// Listen on this IP.
    ListenOn {
        ip: String,
    },
    /// Listen on this IP and port (used by headless `heiko serve`).
    Listen {
        ip: String,
        port: u16,
    },
    /// Return the current [`PhonesData`] snapshot.
    Status,
    ShowCode,
    HideCode,
    /// Refuse this phone's token and close its connection.
    Revoke {
        id: String,
    },
}

/// heiko-phones with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhonesUi;

impl UiPlugin for PhonesUi {
    type State = ();
    type Data = PhonesData;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new().services(&[names::APP]).computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::<Self>::new().contribute(
            points::EVERYWHERE,
            |_: &AtApp, view| {
                let paired = view.data.paired.len();
                let entry =
                    NavEntry::new("Phones", Icon::Phone, Link::page(PAGE));
                // How many are paired, as a count.
                Some(if paired > 0 {
                    entry.detail(paired.to_string())
                } else {
                    entry
                })
            },
        )
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        match action {
            ACT => {
                if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
                    view.handle.act(act);
                }
            }
            ALLOW => {
                if let Some(allow) = args.get("value").and_then(Value::as_bool)
                {
                    view.handle.act(Act::Allow { allow });
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use heiko_ui_plugin::Registry;

    use super::*;

    #[test]
    fn retire_phones_page() {
        let registry = Registry::new().with(PhonesUi);
        let plugin = registry.get(NAME).expect("heiko-phones registered");
        assert!(plugin.pages().is_empty());
        assert!(plugin.declaration().reach.computer_only);
        assert_eq!(plugin.contributes_to(), vec![points::EVERYWHERE.name]);
    }
}
