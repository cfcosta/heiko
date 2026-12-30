//! A Luau plugin's settings pane (ADR 0029): its own page, which the host
//! draws from `settings.view` and sends as a tree, or a form drawn from
//! its schema. Both are view trees whose bound pieces (`toggle`,
//! `choice`, `field`) change a key of the plugin's settings, saved in
//! the scope the pane shows once the schema accepts the new value. The
//! pane binds them as the shared tree's switches, buttons and inputs
//! (ADR 0045). The host draws the plugin's own page, bound, and the
//! interface fetches it as a tree of the pane's.

use heiko_ui_plugin::{
    Scope,
    ViewCx,
    tree::{Node, Tone},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ActivePackage,
    Declaration,
    settings::{self, FieldKind},
    ui::LuauPluginsUi,
};

/// What the UI state keys of why a plugin's last change did not hold
/// start with, before the plugin's name.
const REJECTED: &str = "rejected/";

/// A toggle's or a choice's action: sets `args.key` to `args.value`.
const SET: &str = "setting/set";

/// A text field's Enter, after which comes its key; `{ text }`.
const TEXT: &str = "setting/text:";

/// A number field's Enter, after which comes its key; `{ text }`.
const NUMBER: &str = "setting/number:";

#[derive(Deserialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
enum BoundPiece {
    Toggle {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        detail: Option<String>,
    },
    Choice {
        #[serde(default, alias = "id")]
        key: Option<String>,
        #[serde(default)]
        multi: Option<bool>,
        #[serde(default)]
        options: Option<Vec<Value>>,
    },
    Field {
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        kind: Option<String>,
    },
}

#[derive(Serialize)]
struct SetActionArgs<'a> {
    key: &'a str,
    value: Value,
}

#[derive(Serialize)]
#[serde(tag = "piece", rename_all = "snake_case")]
enum PanePiece<'a> {
    Switch {
        label: String,
        detail: Option<String>,
        on: bool,
        action: &'static str,
        args: SetActionArgs<'a>,
    },
    Button {
        label: &'a str,
        action: &'static str,
        args: SetActionArgs<'a>,
        kind: &'static str,
    },
    Row {
        children: Vec<Value>,
    },
    Stack {
        children: Vec<Value>,
    },
    Input {
        id: String,
        placeholder: String,
        multiline: bool,
        submit: String,
        keep: bool,
    },
    Toggle {
        key: String,
        label: String,
        detail: Option<String>,
    },
    Choice {
        key: String,
        options: Vec<String>,
        multi: bool,
    },
    Field {
        key: String,
        kind: &'static str,
    },
    Text {
        text: String,
    },
    Rich {
        text: String,
    },
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("infallible serialization")
}

struct SettingsPage<'a> {
    package: ActivePackage<'a>,
    scope: Scope,
}

impl<'a> SettingsPage<'a> {
    fn open(view: &ViewCx<'a, LuauPluginsUi>) -> Result<Self, String> {
        let entry = view
            .entry()
            .ok_or("Select a plugin to view its settings.")?;
        let package = view
            .data
            .package(entry)
            .ok_or_else(|| format!("{entry} does not load."))?;
        Ok(Self {
            package,
            scope: view.scope()?,
        })
    }

    fn values(
        &self,
        view: &ViewCx<'_, LuauPluginsUi>,
    ) -> (Value, Option<String>) {
        settings::effective(
            self.package.declaration,
            view.settings.plugins.get(self.package.name),
        )
    }
}

struct Change<'a> {
    key: &'a str,
    value: Value,
}

impl<'a> Change<'a> {
    fn parse(action: &'a str, args: &'a Value) -> Result<Self, String> {
        let (key, value) = if action == SET {
            (
                args["key"].as_str().ok_or("Missing setting name")?,
                args.get("value").ok_or("Missing setting value")?.clone(),
            )
        } else {
            let text = args["text"].as_str().ok_or("Missing setting text")?;
            if let Some(key) = action.strip_prefix(TEXT) {
                (key, Value::from(text))
            } else {
                let key = action
                    .strip_prefix(NUMBER)
                    .ok_or("Unknown setting action")?;
                let number = text
                    .trim()
                    .parse()
                    .map_err(|_| format!("`{key}` should be a number"))?;
                (key, Value::Number(number))
            }
        };
        if key.split('.').any(str::is_empty) {
            return Err("Empty setting name".into());
        }
        Ok(Self { key, value })
    }

    fn apply(self, current: Value, schema: &Value) -> Result<Value, String> {
        let next = settings::set_key(current, self.key, self.value);
        settings::check(schema, &next)?;
        Ok(next)
    }
}

/// Rewrites bound settings pieces (`toggle`, `choice`, `field`) in a JSON tree
/// into standard pieces wired to the pane's save actions.
fn bind_settings_json(piece: &mut Value, current: &Value, fields: &str) {
    match piece {
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| bind_settings_json(item, current, fields)),
        Value::Object(map)
            if matches!(
                map.get("piece").and_then(Value::as_str),
                Some("toggle" | "choice" | "field")
            ) =>
        {
            *piece = bound_json(piece, current, fields);
        }
        Value::Object(map) => map
            .values_mut()
            .for_each(|item| bind_settings_json(item, current, fields)),
        _ => {}
    }
}

fn bound_json(piece: &Value, current: &Value, fields: &str) -> Value {
    let Ok(bound) = serde_json::from_value::<BoundPiece>(piece.clone()) else {
        return piece.clone();
    };
    match bound {
        BoundPiece::Toggle { key, label, detail } => {
            let key = key.unwrap_or_default();
            let on =
                settings::get_key(current, &key).as_bool().unwrap_or(false);
            to_value(&PanePiece::Switch {
                label: label.unwrap_or_default(),
                detail,
                on,
                action: SET,
                args: SetActionArgs {
                    key: &key,
                    value: Value::Bool(!on),
                },
            })
        }
        BoundPiece::Choice {
            key,
            multi,
            options,
        } => {
            let key = key.unwrap_or_default();
            let value = settings::get_key(current, &key);
            let multi = multi.unwrap_or(false);
            let picked: Vec<String> = if multi {
                value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            } else {
                value.as_str().map(str::to_owned).into_iter().collect()
            };
            let options: Vec<String> = options
                .into_iter()
                .flatten()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s),
                    _ => None,
                })
                .collect();
            let buttons: Vec<Value> = options
                .iter()
                .map(|option| {
                    let on = picked.contains(option);
                    let next = if multi {
                        let chosen: Vec<Value> = options
                            .iter()
                            .filter(|o| picked.contains(o) != (*o == option))
                            .map(|o| Value::String(o.clone()))
                            .collect();
                        Value::Array(chosen)
                    } else {
                        Value::String(option.clone())
                    };
                    to_value(&PanePiece::Button {
                        label: option,
                        action: SET,
                        args: SetActionArgs {
                            key: &key,
                            value: next,
                        },
                        kind: if on { "primary" } else { "plain" },
                    })
                })
                .collect();
            to_value(&PanePiece::Row { children: buttons })
        }
        BoundPiece::Field { key, kind } => {
            let key = key.unwrap_or_default();
            let value = settings::get_key(current, &key);
            let text = match value {
                Value::String(text) => text.clone(),
                Value::Null => String::new(),
                other => other.to_string(),
            };
            let submit = if kind.as_deref() == Some("number") {
                NUMBER
            } else {
                TEXT
            };
            to_value(&PanePiece::Stack {
                children: vec![to_value(&PanePiece::Input {
                    id: format!("{fields}{key}"),
                    placeholder: text,
                    multiline: false,
                    submit: format!("{submit}{key}"),
                    keep: true,
                })],
            })
        }
    }
}

/// The form drawn from `declaration`'s schema: each setting with its
/// label and description, as bound pieces.
fn form(declaration: &Declaration) -> Value {
    let rows: Vec<Value> = settings::fields(settings::schema_of(declaration))
        .into_iter()
        .map(|field| {
            let control = match field.kind {
                // A switch's row has its label and small print.
                FieldKind::Switch => {
                    return to_value(&PanePiece::Toggle {
                        key: field.key,
                        label: field.label,
                        detail: field.description,
                    });
                }
                FieldKind::Choice { options, multi } => {
                    to_value(&PanePiece::Choice {
                        key: field.key,
                        options,
                        multi,
                    })
                }
                FieldKind::Text => to_value(&PanePiece::Field {
                    key: field.key,
                    kind: "text",
                }),
                FieldKind::Number { .. } => to_value(&PanePiece::Field {
                    key: field.key,
                    kind: "number",
                }),
                FieldKind::Other => to_value(&PanePiece::Text {
                    text: "Set in the plugin's file.".to_owned(),
                }),
            };
            let mut head =
                vec![to_value(&PanePiece::Text { text: field.label })];
            if let Some(description) = field.description {
                head.push(to_value(&PanePiece::Rich { text: description }));
            }
            to_value(&PanePiece::Stack {
                children: vec![
                    to_value(&PanePiece::Stack { children: head }),
                    control,
                ],
            })
        })
        .collect();
    to_value(&PanePiece::Stack { children: rows })
}

/// Draws the selected settings without allocating a pending edit.
pub(crate) fn render(view: &mut ViewCx<'_, LuauPluginsUi>) -> Node {
    let page = match SettingsPage::open(view) {
        Ok(page) => page,
        Err(message) => return Node::text(message),
    };
    let ActivePackage {
        name: entry,
        declaration,
        ..
    } = page.package;
    let secrets = secrets_card(entry, declaration);
    if declaration.settings.is_none() {
        return secrets.unwrap_or_else(|| {
            Node::text(format!("{entry} has nothing to set."))
        });
    }
    let (current, fallback) = page.values(view);
    let scope = page.scope;
    let suffix = scope
        .owner()
        .map(|owner| owner.to_string())
        .unwrap_or_default();
    let fields = format!("luau-settings/{entry}/{suffix}/");
    let body = if declaration.hooks.settings_view {
        let fetch = to_value(&crate::Fetch::Settings {
            plugin: entry.to_owned(),
            settings: current,
            fields,
        });
        Node::Fetched {
            key: heiko_ui_plugin::client_surface::canonical_digest(&fetch),
            fetch,
        }
    } else {
        settings_view(Ok(form(declaration)), &current, &fields)
    };
    let rejected = view
        .ui_value(&format!("{REJECTED}{entry}"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let mut children = vec![body];
    children.extend(
        rejected
            .into_iter()
            .chain(fallback)
            .map(|why| Node::toned(why, Tone::Warn, false)),
    );
    children.extend(secrets);
    Node::card(children)
}

/// The answer to an [`crate::Fetch::Settings`]: the plugin's settings page
/// `page`, its bound pieces as the pane's of `current` with their inputs'
/// ids starting with `fields`, or why it failed; as a fetched tree.
pub fn settings_view(
    page: Result<Value, String>,
    current: &Value,
    fields: &str,
) -> Node {
    match page {
        Ok(mut tree) => {
            bind_settings_json(&mut tree, current, fields);
            Node::piece(&tree)
        }
        Err(error) => Node::toned(
            format!("Its settings page failed: {error}"),
            Tone::Bad,
            false,
        ),
    }
}

/// A field for each secret `declaration` names, which keeps what is typed
/// as the secret once Enter is pressed: never shown, never in the
/// interface's state.
fn secrets_card(entry: &str, declaration: &Declaration) -> Option<Node> {
    if declaration.uses.secrets.is_empty() {
        return None;
    }
    let mut children = vec![Node::heading("Secrets")];
    for name in &declaration.uses.secrets {
        children.push(Node::prose(format!(
            "`{name}`, for its requests to {}",
            {
                let hosts = &declaration.uses.network;
                if hosts.is_empty() {
                    "no host".to_owned()
                } else {
                    hosts.join(", ")
                }
            }
        )));
        children.push(Node::secret(
            heiko_ui_plugin::credentials::PluginKey {
                package: entry.to_owned(),
                name: name.clone(),
            },
            Some("Type a new value, then press Enter".into()),
        ));
    }
    Some(Node::card(children))
}

/// Save only the selected package, without re-rendering its page.
pub(crate) fn act(
    action: &str,
    args: &Value,
    view: &ViewCx<'_, LuauPluginsUi>,
) {
    let Ok(page) = SettingsPage::open(view) else {
        return;
    };
    let ActivePackage {
        name, declaration, ..
    } = page.package;
    if declaration.settings.is_none() {
        return;
    }
    let rejected = format!("{REJECTED}{name}");
    match Change::parse(action, args).and_then(|change| {
        change.apply(page.values(view).0, settings::schema_of(declaration))
    }) {
        Ok(next) => {
            let mut all = view.settings.clone();
            all.plugins.insert(name.to_owned(), next);
            view.handle.set_ui(rejected, None);
            view.handle.save_settings_in(page.scope, &all);
        }
        Err(why) => view.handle.set_ui(rejected, Some(Value::String(why))),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// The host's page comes back with its bound pieces as the pane's,
    /// of the settings it was drawn of: a toggle a switch that flips its
    /// key, a field an input under the pane's ids; a failure says why.
    #[test]
    fn missing_input_never_clears_a_saved_setting() {
        for (action, args) in [
            ("setting/text:name", json!({})),
            ("setting/number:limits.max", json!({"text":"NaN"})),
            (SET, json!({"key":"x"})),
            (SET, json!({"key":"limits..max","value":2})),
        ] {
            assert!(Change::parse(action, &args).is_err());
        }
        let schema =
            json!({"type":"object","properties":{"name":{"type":"string"}}});
        let current = json!({"name":"Ada"});
        assert_eq!(
            Change::parse("setting/text:name", &json!({"text":""}))
                .unwrap()
                .apply(current.clone(), &schema)
                .unwrap(),
            json!({"name":""})
        );
        assert!(
            Change::parse("setting/number:name", &json!({"text":"7"}))
                .unwrap()
                .apply(current, &schema)
                .is_err()
        );
    }

    #[test]
    fn a_settings_page_comes_back_bound() {
        use heiko_ui_client::plan::{ButtonVariant, Node as PlanNode};
        use heiko_ui_plugin::tree::Act as TreeAct;

        let page = json!({ "piece": "stack", "children": [
            { "piece": "toggle", "key": "loud", "label": "Loud" },
            { "piece": "field", "key": "name", "kind": "text" },
        ] });
        let current = json!({ "loud": true, "name": "Ada" });
        let parsed = settings_view(Ok(page), &current, "fields/");
        let Some((PlanNode::Stack { children, .. }, bindings)) =
            parsed.plan_parts()
        else {
            panic!("not a stack: {parsed:?}");
        };
        assert!(matches!(
            &children[0],
            PlanNode::Styled { style, content }
                if style.variant == Some(ButtonVariant::Switch)
                    && style.selected == Some(true)
                    && matches!(
                        content.as_ref(),
                        PlanNode::Button { binding, .. }
                            if matches!(
                                bindings.get(&binding.0),
                                Some(TreeAct::Plugin { args, .. })
                                    if args == &json!({ "key": "loud", "value": false })
                            )
                    )
        ));
        let PlanNode::Stack {
            children: field, ..
        } = &children[1]
        else {
            panic!("not a field: {:?}", children[1]);
        };
        assert!(matches!(
            &field[0],
            PlanNode::Input { field, placeholder: Some(text), .. }
                if field == "fields/name" && text == "Ada"
        ));
        let parsed_err =
            settings_view(Err("it threw".into()), &current, "fields/");
        let Some((PlanNode::Styled { content, .. }, _)) =
            parsed_err.plan_parts()
        else {
            panic!("not styled text: {parsed_err:?}");
        };
        assert!(matches!(
            content.as_ref(),
            PlanNode::Text { text, .. }
                if text == "Its settings page failed: it threw"
        ));
    }
}
