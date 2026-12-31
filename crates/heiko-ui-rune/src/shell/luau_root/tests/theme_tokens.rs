use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    PackageId,
    activation::Effect,
    binding::{LocalControl, MountId, Owner, Registry},
    plan::NodeKey,
    route::Route as ClientRoute,
};
use heiko_ui_client_luau::{
    Program,
    root::{Frame, Root},
};
use heiko_ui_data::theme::{Color, Palette, Type, size};
use heiko_ui_tree_rune::client::Draw;
use rune::{Cx, El, Env, Key, KeyEvent, Mods, Runtime, accesskit::Action};

use super::{Roots, choice, identity, workspace};
use crate::RuneScreenRunner;

const LAYOUT: &str = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, nav)
    local large = window.viewport.height > 700
    local heading = ui.style(ui.text("Résumé des modifications"), {
        text = if large then "heading" else "caption",
        tone = "neutral",
    })
    local first = ui.style(ui.button(
        "Ouvrir la première analyse des modifications et des vérifications",
        nav.run("run-a"), "first"
    ), { accessible_name = "Ouvrir l’analyse détaillée", selected = true })
    local unavailable = ui.style(ui.button("Vérification en attente", nav.run("run-b"), "unavailable"), {
        disabled = window.viewport.height >= 600,
    })
    local back = ui.button("Retour", nav.back(), "back")
    return ui.style(ui.stack({heading, first, unavailable, back}), {
        spacing = if large then "large" else "small",
        align = if large then "end" else "start",
    })
end }
"#;

fn load(source: &str) -> Root {
    Root::load(
        Program::v1(
            PackageId::new("theme-tokens"),
            BTreeMap::from([("client".into(), source.to_owned())]),
        ),
        "client".into(),
    )
    .unwrap()
}

struct Themed {
    frame: Frame,
    owner: Owner,
    registry: Registry<Effect>,
    mount: MountId,
    palette: Palette,
    width: f32,
    pressed: Vec<Effect>,
}

fn draw(state: &Themed, _: &mut Cx<Themed>) -> El {
    Draw {
        preserve_focus: None,
        on_virtual_range: None,
        virtual_scroll: None,
        palette: &state.palette,
        registry: &state.registry,
        mount: state.mount,
        bindings: &state.frame.bindings,
        on_press: Rc::new(|state: &mut Themed, handle, _| {
            state.pressed.push(
                state
                    .registry
                    .resolve(&state.owner, handle)
                    .expect("native control")
                    .clone(),
            );
        }),
        child: &|_| None,
        is_open: None,
        compact: state.width < 720.0,
        width: state.width,
    }
    .render(&state.frame.plan)
    .unwrap()
    .view
    .w_full()
}

fn node_by_key<'a>(
    node: &'a serde_json::Value,
    key: &str,
) -> Option<&'a serde_json::Value> {
    if node["key"] == key {
        return Some(node);
    }
    node.as_object()?.values().find_map(|value| {
        if let Some(rows) = value.as_array() {
            rows.iter().find_map(|row| node_by_key(row, key))
        } else if value.is_object() {
            node_by_key(value, key)
        } else {
            None
        }
    })
}

#[test]
fn client_theme_tokens_use_native_geometry_focus_and_accessibility() {
    use serde_json::json;

    let root = load(LAYOUT);
    let before = root
        .render(&json!({"viewport": {"width":390, "height":500}}))
        .unwrap();
    let local = |id: &str| LocalControl {
        key: NodeKey(id.to_owned()),
        entity: None,
    };
    let initial_effect = before.targets[&local("first")].clone();
    assert_eq!(
        initial_effect,
        Effect::Navigate(ClientRoute::Run {
            run: "run-a".into()
        })
    );

    for (width, large) in [
        (390.0, false),
        (1440.0, false),
        (390.0, true),
        (1440.0, true),
    ] {
        let mut palette = Palette::HEIKO;
        if large {
            palette.text = Color::rgb(0xd9b96d);
        }
        let height = if large { 900.0 } else { 600.0 };
        let frame = root
            .render(&json!({"viewport": {"width":width, "height":height}}))
            .unwrap();
        assert_eq!(frame.targets[&local("first")], initial_effect);
        assert!(!frame.targets.contains_key(&local("unavailable")));
        assert!(
            !frame
                .bindings
                .values()
                .any(|control| control == &local("unavailable"))
        );
        let owner = Owner {
            window: 1,
            surface: "theme tokens".into(),
            package: PackageId::new("theme-tokens"),
            contribution: identity("theme-tokens").contribution,
            workspace: None,
        };
        let mut registry = Registry::default();
        let mount = registry.mount(owner.clone()).unwrap();
        let old = registry.paint(mount, before.targets.clone()).unwrap();
        let first = old[&local("first")];
        let unavailable = old[&local("unavailable")];
        let still_live = registry.paint(mount, frame.targets.clone()).unwrap();
        assert_eq!(first, still_live[&local("first")]);
        assert!(registry.resolve(&owner, unavailable).is_none());
        let mut runtime = Runtime::new(
            Themed {
                frame,
                owner,
                registry,
                mount,
                palette: palette.clone(),
                width,
                pressed: Vec::new(),
            },
            draw,
            (width, height),
            Env::new(true, if large { 1.5 } else { 1.0 }),
        );
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let elements = runtime.elements();
        let named = |name: &str| {
            elements
                .iter()
                .find(|el| {
                    el.role == "button" && el.label.as_deref() == Some(name)
                })
                .expect(name)
        };
        let title = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("Résumé des modifications"))
            .unwrap();
        // Words are larger on a phone.
        assert_eq!(
            title.text_style.as_ref().unwrap().size,
            if large { Type::BASE.size } else { 12.5 }
                + if width < 720.0 { 1.5 } else { 0.0 }
        );
        assert_eq!(
            title.text_color,
            Some(heiko_ui_kit_rune::theme::color(if large {
                palette.bright
            } else {
                palette.dim
            }))
        );
        let first = named("Ouvrir l’analyse détaillée");
        let disabled = named("Vérification en attente");
        let back = named("Retour");
        let first_key = first.key.as_deref().unwrap();
        let disabled_key = disabled.key.as_deref().unwrap();
        let back_key = back.key.as_deref().unwrap();
        assert!(first.focusable && back.focusable && !disabled.focusable);
        assert!(
            first.rect[3]
                >= if width < 720.0 {
                    size::BUTTON_TOUCH
                } else {
                    size::BUTTON
                }
        );
        assert!(
            elements
                .iter()
                .filter(|el| el.text.is_some() || el.role == "button")
                .all(|el| el.rect[0] >= -0.1
                    && el.rect[0] + el.rect[2] <= width + 0.1)
        );
        let gap = first.rect[1] - (title.rect[1] + title.rect[3]);
        assert!((gap - if large { 16.0 } else { 4.0 }).abs() < 1.0, "{gap}");
        if large {
            assert!((first.rect[0] + first.rect[2] - width).abs() < 1.0);
        } else {
            assert!(first.rect[0].abs() < 1.0);
        }

        let a11y = runtime.accessibility_json();
        let first_a11y = node_by_key(&a11y, first_key).unwrap();
        let disabled_a11y = node_by_key(&a11y, disabled_key).unwrap();
        assert!(
            first_a11y["states"]
                .as_array()
                .unwrap()
                .contains(&json!("checked"))
        );
        assert!(
            disabled_a11y["states"]
                .as_array()
                .unwrap()
                .contains(&json!("disabled"))
        );
        let tab = KeyEvent {
            key: Key::Tab,
            mods: Mods::default(),
        };
        for key in [first_key, back_key] {
            runtime.key(tab.clone());
            runtime.key_up(tab.clone());
            runtime.frame(0.016);
            assert_eq!(runtime.presented_focus_key(), Some(key));
        }
        assert!(!runtime.accessibility_action(
            disabled_key,
            Action::Click,
            None
        ));
        assert!(runtime.state.pressed.is_empty());
        assert!(runtime.accessibility_action(first_key, Action::Click, None));
        runtime.frame(0.032);
        assert_eq!(
            runtime.state.pressed,
            std::slice::from_ref(&initial_effect)
        );
    }
}

#[test]
fn client_theme_tokens_reject_invalid_tokens_and_cannot_style_native_recovery()
{
    let invalid = [
        ("ui.style(ui.text('x'), {text = 'giant'})", "plan"),
        (
            "ui.style(ui.stack({ui.text('x')}), {width = 1000000})",
            "plan",
        ),
        (
            "ui.style(ui.text('x'), {disabled = true})",
            "plan.style.disabled",
        ),
        ("ui.button('  ', nav.back(), 'unnamed')", "plan.label"),
        ("ui.style(body, {tone = 'neutral'})", "plan.style"),
    ];
    for (expression, path) in invalid {
        let source = format!(
            r#"
local ui = require("heiko").ui
return ui.root {{ id = "window", render = function(_, nav, body)
    return {expression}
end }}
"#
        );
        let error = load(&source)
            .render(&serde_json::json!({}))
            .err()
            .expect(path);
        assert!(error.message.contains(path), "{error}");
    }

    // A valid first frame may fail after resize. Rune still supplies recovery.
    let dynamic = r#"
local ui = require("heiko").ui
return ui.root { id = "window", render = function(window, _, body)
    if window.viewport.width < 720 then
        return ui.style(body, {tone = "neutral"})
    end
    return ui.style(ui.stack({ui.text("Valid styling")}), {align = "start"})
end }
"#;
    let mut roots = Roots::default();
    roots
        .register_luau(
            identity("theme-recovery"),
            1,
            BTreeMap::from([("client".into(), dynamic.into())]),
            "client".into(),
        )
        .unwrap();
    let mut runner = RuneScreenRunner::with_root(
        workspace(1440.0),
        (1440.0, 900.0),
        &roots,
        &choice("theme-recovery"),
    )
    .unwrap();
    runner.resize(390.0, 844.0);
    assert!(
        runner
            .elements()
            .iter()
            .any(|node| node.key.as_deref() == Some("client-root-recover"))
    );
    runner.click("client-root-recover").unwrap();
    assert_eq!(runner.root(), super::Choice::Bundled);
}
