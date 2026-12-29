//! Agent-owned applications. The host supplies the agent. A client can
//! press a button on a particular page it saw, never submit a command
//! or substitute arguments for the ones the app attached to that button.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU16,
};

mod sheet;
pub use heiko_identity::AppId;
use heiko_identity::RequestId;
use serde::{Deserialize, Serialize};
use serde_json::Value;
pub use sheet::Sheet;

pub use super::authored::Edition;
use super::authored::{Application, Files};

/// Only the host can bind a command to an owner.
#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    List {},
    Read {
        app: AppId,
    },
    Checkout {
        request: super::work::Request,
    },
    Propose {
        request: super::work::Request,
        files: Files<Application>,
        summary: Label,
    },
    Review {
        key: super::work::RequestKey,
    },
    Test(Publish),
    Publish(Publish),
    Press(Submit),
    Revert(Target),
}

/// A specific rendered view, invalidated on every write and daily refresh.
/// Code activation has its own identity so record edits preserve source drafts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ViewVersion(RequestId);

impl ViewVersion {
    pub fn fresh() -> Self {
        Self(RequestId::fresh())
    }
}

/// Omitting `base` means create only. Replacing an existing application
/// requires the installation the author started editing.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publish {
    pub app: AppId,
    pub base: Option<Edition>,
    pub files: Files<Application>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub app: AppId,
    pub version: ViewVersion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Export {
    pub target: Target,
    pub page: NonZeroU16,
    pub download: NonZeroU16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Submit {
    pub target: Target,
    /// Ordinals start at one, as in the author's Luau.
    pub page: NonZeroU16,
    pub button: NonZeroU16,
    #[serde(default)]
    pub fields: BTreeMap<String, FieldText>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct FieldText(String);

impl TryFrom<String> for FieldText {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 16 * 1024 {
            return Err("An app field exceeds 16 KiB");
        }
        Ok(Self(value))
    }
}

impl FieldText {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct Label(String);

impl TryFrom<String> for Label {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, Self::Error> {
        let text = text.trim();
        if text.is_empty()
            || text.len() > 120
            || text.contains(char::is_control)
        {
            return Err("Use a short, nonempty line for an app label");
        }
        Ok(Self(text.into()))
    }
}

impl Label {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Plain,
    Primary,
    Ghost,
}

/// Opaque app JSON stored under the collection, app and possibly a view
/// tree. Leave room for those wrappers under the JSON reader's depth limit.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Value")]
pub struct AppValue(Value);

impl TryFrom<Value> for AppValue {
    type Error = &'static str;

    fn try_from(value: Value) -> Result<Self, Self::Error> {
        fn fits(value: &Value, left: usize) -> bool {
            match value {
                Value::Object(map) => {
                    left > 0 && map.values().all(|v| fits(v, left - 1))
                }
                Value::Array(list) => {
                    left > 0 && list.iter().all(|v| fits(v, left - 1))
                }
                _ => true,
            }
        }
        if !fits(&value, 64) {
            return Err("App data and arguments may nest at most 64 levels");
        }
        Ok(Self(value))
    }
}

impl AppValue {
    pub fn as_json(&self) -> &Value {
        &self.0
    }
}

/// A closed subset of `heiko.ui`. In particular an app cannot draw
/// links into other plugins, native slots, secret inputs or host actions.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case", deny_unknown_fields)]
pub enum Piece {
    Stack {
        children: Vec<Self>,
    },
    Row {
        children: Vec<Self>,
    },
    Card {
        children: Vec<Self>,
    },
    Table {
        head: Vec<Label>,
        rows: Vec<Vec<Self>>,
    },
    Text {
        text: String,
    },
    Mono {
        text: String,
    },
    Heading {
        text: Label,
    },
    Badge {
        text: String,
        #[serde(default)]
        hot: bool,
    },
    Button {
        label: Label,
        action: Label,
        #[serde(default)]
        args: AppValue,
        #[serde(default)]
        kind: Style,
    },
    Csv {
        label: Label,
        action: Label,
        #[serde(default)]
        args: AppValue,
    },
    Input(Field),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: Label,
    pub placeholder: Option<String>,
    #[serde(default)]
    pub initial: FieldText,
    #[serde(default)]
    pub multiline: bool,
    #[serde(default)]
    pub keep: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    pub title: Label,
    /// A page that edits several records gives each form its own identity.
    /// Never put identifying details here. An opaque stable key is enough.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub record: Option<Label>,
    pub body: Piece,
}

/// The parsed tree is also the dispatch table. Render and submission
/// walk it in the same order. No second tree of action bindings can drift.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Layout")]
pub struct View(Layout);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    /// Recompute the projection when the host's local date changes.
    #[serde(default)]
    daily: bool,
    title: Label,
    pages: Vec<Page>,
}

pub const MAX_FIELDS: usize = 12;

impl TryFrom<Layout> for View {
    type Error = &'static str;
    fn try_from(layout: Layout) -> Result<Self, Self::Error> {
        let pages = &layout.pages;
        if !(1..=12).contains(&pages.len()) {
            return Err("An app needs 1 to 12 pages");
        }
        let mut titles = BTreeSet::new();
        let mut remaining = 512;
        for page in pages {
            if !titles.insert(page.title.as_str()) {
                return Err("Use different page titles");
            }
            let mut inputs = BTreeSet::new();
            for (depth, piece) in page.pieces() {
                if remaining == 0 || depth > 12 {
                    return Err("App view is too large or nested too deeply");
                }
                remaining -= 1;
                if let Piece::Table { head, rows } = piece
                    && (!(1..=8).contains(&head.len())
                        || rows.iter().any(|row| row.len() != head.len()))
                {
                    return Err(
                        "Use 1 to 8 named columns with one cell per column",
                    );
                }
                if let Piece::Input(Field { id, .. }) = piece {
                    if !inputs.insert(id.as_str()) {
                        return Err("Duplicate input on this page");
                    }
                    if inputs.len() > MAX_FIELDS {
                        return Err("Use at most 12 inputs per page");
                    }
                }
            }
        }
        Ok(Self(layout))
    }
}

impl View {
    pub fn daily(&self) -> bool {
        self.0.daily
    }
    pub fn title(&self) -> &str {
        self.0.title.as_str()
    }
    pub fn pages(&self) -> &[Page] {
        &self.0.pages
    }
    pub fn page(&self, index: NonZeroU16) -> Option<&Page> {
        self.0.pages.get(usize::from(index.get() - 1))
    }
}

impl Page {
    fn pieces(&self) -> impl Iterator<Item = (usize, &Piece)> {
        let mut stack = vec![(1, &self.body)];
        std::iter::from_fn(move || {
            let (depth, node) = stack.pop()?;
            let child = |piece| (depth + 1, piece);
            match node {
                Piece::Row { children }
                | Piece::Stack { children }
                | Piece::Card { children } => {
                    stack.extend(children.iter().rev().map(child))
                }
                Piece::Table { rows, .. } => {
                    stack.extend(rows.iter().flatten().rev().map(child))
                }
                _ => (),
            }
            Some((depth, node))
        })
    }

    pub fn inputs(&self) -> impl Iterator<Item = &Field> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Input(input) => Some(input),
            _ => None,
        })
    }

    pub fn downloads(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Csv { action, args, .. } => {
                Some((action.as_str(), args.as_json()))
            }
            _ => None,
        })
    }

    pub fn buttons(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.pieces().filter_map(|(_, piece)| match piece {
            Piece::Button { action, args, .. } => {
                Some((action.as_str(), args.as_json()))
            }
            _ => None,
        })
    }
}

/// The only part of a published application shared with the client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct App {
    pub target: Target,
    pub view: View,
    /// Identifies the installed code across updates to the app's data.
    /// Drafts belong to this installation, even if the same program is restored.
    pub installation: Edition,
    pub can_revert: bool,
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn layout(items: Value) -> Value {
        json!({"title":"Contacts","pages":[{"title":"All","body":{"piece":"stack","children":items}}]})
    }

    #[test]
    fn app_arguments_fit_in_persisted_views() {
        let nested = (0..64).fold(Value::Null, |v, _| Value::Array(vec![v]));
        for piece in ["button", "csv"] {
            let view = |args: Value| {
                serde_json::from_value::<View>(layout(json!([{
                    "piece":piece, "label":"Save", "action":"save", "args":args
                }])))
            };
            let valid = view(nested.clone()).unwrap();
            let saved = serde_json::to_vec(&valid).unwrap();
            assert_eq!(serde_json::from_slice::<View>(&saved).unwrap(), valid);
            assert!(view(json!({"extra":nested})).is_err());
        }
    }

    #[test]
    fn app_views_are_closed_over_their_own_actions() {
        let field = json!({"piece":"input","id":"name"});
        let save = json!({"piece":"button","label":"Save","action":"save","args":{"id":"a"}});
        let valid = layout(json!([field,{"piece":"card","children":[save]}]));
        let view: View = serde_json::from_value(valid).unwrap();
        let page = &view.pages()[0];
        assert_eq!(page.inputs().next().unwrap().id.as_str(), "name");
        assert_eq!(page.buttons().next(), Some(("save", &json!({"id":"a"}))));
        for bad in [
            layout(json!([field, field])),
            layout(
                json!([{"piece":"table","head":["Who","When"],"rows":[[save]]}]),
            ),
            layout(
                json!([{"piece":"table","head":["Who"],"rows":[[field],[field]]}]),
            ),
            layout(json!([{"piece":"input","id":"x","submit":"agents_pause"}])),
            layout(
                json!([{"piece":"link","page":"settings","plugin":"outside"}]),
            ),
            layout(
                json!([{"piece":"button","label":"x","action":"x","plugin":"outside"}]),
            ),
            json!({"title":"Empty","pages":[]}),
        ] {
            assert!(
                serde_json::from_value::<View>(bad.clone()).is_err(),
                "{bad}"
            );
        }
    }
}
