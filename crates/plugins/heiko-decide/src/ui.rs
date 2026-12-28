//! heiko-decide's UI half (ADR 0045): whether a TypeSafe key is saved, what
//! the decider did this session, and the actions that save or forget the key.

pub use heiko_ui_plugin::decide::{Data, Stats};
use heiko_ui_plugin::{Declaration, Manifest, UiPlugin, ViewCx};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{NAME, SYSTEM_ONE_URL};

/// What the UI asks the host half.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Act {
    /// Saves the TypeSafe key, or forgets it.
    Key { key: Option<String> },
}

/// Whether a TypeSafe key is saved, as another plugin's view reads it:
/// what its rows say when the decider cannot be asked.
pub fn keyed<P: UiPlugin>(view: &ViewCx<'_, P>) -> bool {
    view.data_of(&DecideUi).is_some_and(Data::available)
}

/// The key input's Enter, and the Remove button.
const KEY: &str = "key";
const FORGET: &str = "forget";

/// heiko-decide with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct DecideUi;

impl UiPlugin for DecideUi {
    type State = ();
    type Data = Data;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        let host = SYSTEM_ONE_URL
            .trim_start_matches("https://")
            .split('/')
            .next()
            .unwrap_or_default();
        Declaration::new()
            .provides(&[crate::SERVICE])
            .network(&[host])
            .secrets(&["typesafe"])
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
        match action {
            KEY => {
                let key = args.get("text").and_then(Value::as_str);
                if let Some(key) = key.map(str::trim).filter(|k| !k.is_empty())
                {
                    view.handle.act(Act::Key {
                        key: Some(key.to_owned()),
                    });
                }
            }
            FORGET => view.handle.act(Act::Key { key: None }),
            _ => {}
        }
    }
}
