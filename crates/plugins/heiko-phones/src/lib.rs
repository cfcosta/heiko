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
pub use half::PhonesHost;
use heiko_ui_data::assets::Icon;
pub use heiko_ui_plugin::phones::{
    Act,
    Listener,
    LocalAddress,
    NAME,
    PAGE,
    Paired,
    PhonesData,
    Serving,
    ShownCode,
};
use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    NavEntry,
    UiPlugin,
    points::{self, AtApp},
    services::names,
};

/// heiko-phones with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhonesUi;

impl UiPlugin for PhonesUi {
    type State = ();
    type Data = PhonesData;
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new()
            .provides(&[names::PAIRED_PHONES])
            .services(&[names::APP])
            .computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::<Self>::new().contribute(
            points::EVERYWHERE,
            |_: &AtApp, view| {
                let paired = view
                    .data
                    .listener
                    .bound()
                    .map_or(0, |live| live.paired.len());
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
}
