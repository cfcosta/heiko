use std::{collections::BTreeMap, rc::Rc};

use heiko_ui_client::{
    ContributionId,
    PackageId,
    binding::{Owner, Registry},
    plan::{Limits, MountToken, Node as ClientNode, NodeKey, Plan},
};
use heiko_ui_data::theme::{Color, Face, Palette, Type, Weight};
use heiko_ui_kit_rune::theme;
use heiko_ui_tree_rune::{
    Draw,
    Node,
    client,
    sp,
    to_rune_color,
    to_text_style,
};
use rune::{Cx, El, Env, Family, Runtime};

#[test]
fn shared_rune_tokens_preserve_color_channels_and_spacing() {
    fn linear(byte: u8) -> f32 {
        let srgb = f64::from(byte) / 255.0;
        let linear = if srgb <= 0.04045 {
            srgb / 12.92
        } else {
            ((srgb + 0.055) / 1.055).powf(2.4)
        };
        linear as f32
    }

    const KIT_TWO_STEPS: f32 = theme::sp(2.0);
    assert_eq!(KIT_TWO_STEPS, 8.0);
    for i in 0u32..=u32::from(u16::MAX) {
        let rgba = i.wrapping_mul(0x9e37_79b9);
        let [r, g, b, a] = rgba.to_be_bytes();
        let data = Color::rgba(rgba);
        for color in [to_rune_color(data), theme::color(data)] {
            for (actual, reference) in [color.r, color.g, color.b]
                .into_iter()
                .zip([r, g, b].map(linear))
            {
                assert!((actual - reference).abs() < 3e-7, "{rgba:#010x}");
            }
            assert_eq!(color.a, f32::from(a) / 255.0, "{rgba:#010x}");
        }
        let steps = i as f32 / 17.0;
        let reference = steps * 4.0;
        assert_eq!(sp(steps), reference);
        assert_eq!(theme::sp(steps), reference);
    }
}

#[test]
fn shared_rune_tokens_preserve_both_monospace_policies() {
    for size in [11.0, 12.5, 13.0, 14.0, 15.0, 16.5, 22.0, 26.0] {
        for (face, family, kit_features) in [
            (Face::Inherited, Family::Sans, ""),
            (Face::Mono, Family::Mono, "'liga' 0, 'calt' 0"),
        ] {
            for weight in [None, Some(350.0), Some(500.0), Some(700.0)] {
                for line_height in [None, Some(1.0), Some(1.25), Some(1.62)] {
                    let token = Type {
                        size,
                        weight: weight.map(Weight),
                        line_height,
                        face,
                    };
                    for (style, features) in [
                        (to_text_style(token), ""),
                        (theme::text_style(token), kit_features),
                    ] {
                        assert_eq!(style.size, size);
                        assert_eq!(style.family, family);
                        assert_eq!(style.weight, weight.unwrap_or(400.0));
                        assert_eq!(
                            style.line_height,
                            size * line_height.unwrap_or(0.0)
                        );
                        assert_eq!(style.tracking, 0.0);
                        assert_eq!(style.features, features, "{face:?}");
                    }
                }
            }
        }
    }
}

const BODY: &str = "An ordinary body";
const CODE: &str = "type Item = A -> B";

fn code() -> Node {
    Node::Code {
        text: CODE.to_owned(),
        lang: Some("rust".to_owned()),
        first_line: None,
    }
}

fn draw_compatibility(_: &(), _: &mut Cx<()>) -> El {
    let draw = Draw::<()>::new(&Palette::HEIKO, "compatibility").width(375.0);
    rune::col()
        .child(draw.draw(&Node::text(BODY)))
        .child(draw.draw(&code()))
}

fn draw_client(_: &(), _: &mut Cx<()>) -> El {
    let plan = Plan::new(
        ClientNode::Stack {
            key: None,
            children: vec![
                ClientNode::Text {
                    key: None,
                    text: BODY.to_owned(),
                },
                ClientNode::Mount {
                    key: NodeKey("code".to_owned()),
                    token: MountToken(1),
                },
            ],
        },
        Limits::default(),
    )
    .unwrap();
    let mut registry = Registry::<()>::default();
    let mount = registry
        .mount(Owner {
            window: 1,
            surface: "tokens".to_owned(),
            package: PackageId::new("tokens"),
            contribution: ContributionId::new("page"),
            project: None,
        })
        .unwrap();
    client::Draw {
        preserve_focus: None,
        on_virtual_range: None,
        virtual_scroll: None,
        palette: &Palette::HEIKO,
        registry: &registry,
        mount,
        bindings: &BTreeMap::new(),
        on_press: Rc::new(|_: &mut (), _, _| panic!("static plan")),
        child: &|token| {
            assert_eq!(token, MountToken(1));
            Some(Draw::<()>::new(&Palette::HEIKO, "mounted-code").draw(&code()))
        },
        compact: true,
        width: 375.0,
    }
    .render(&plan)
    .unwrap()
    .view
}

#[test]
fn shared_rune_tokens_render_body_and_code_in_both_trees() {
    for (view, body_size) in [
        (draw_compatibility as fn(&(), &mut Cx<()>) -> El, 13.0),
        (draw_client as fn(&(), &mut Cx<()>) -> El, 14.0),
    ] {
        let mut runtime =
            Runtime::new((), view, (375.0, 400.0), Env::new(true, 1.0));
        heiko_ui_kit_rune::assets::register_fonts(&mut runtime);
        runtime.frame(0.0);
        let elements = runtime.elements();
        let style = |expected| {
            elements
                .iter()
                .find(|el| el.text.as_deref() == Some(expected))
                .and_then(|el| el.text_style.as_ref())
                .unwrap_or_else(|| panic!("missing rendered text {expected:?}"))
        };
        let body = style(BODY);
        let code = style(CODE);
        assert_eq!(body.size, body_size);
        assert_eq!(body.line_height, body_size * 1.25);
        assert_eq!(code.size, 12.5);
        assert_eq!(code.line_height, 15.625);
        assert!(body.family.is_some());
        assert!(code.family.is_some());
        assert_ne!(body.family, code.family);
    }
}
