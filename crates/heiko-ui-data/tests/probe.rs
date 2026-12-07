//! Geometric layout laws for UI probes (`heiko_ui_data::probe`):
//! vertical scroller containment, horizontal invariance inside a
//! sideways scroller, non-exemption of scrollers themselves, and
//! monotonicity under viewport widening and scroller addition.

use hegel::{TestCase, generators as gs};
use heiko_ui_data::probe::{
    ProbeRect,
    ProbedBox,
    SCROLLER,
    in_scroller_rect,
    runs_out_rect,
};

const KINDS: [&str; 5] = [SCROLLER, "button", "label", "cell", "card"];
const NON_SCROLLER_KINDS: [&str; 4] = ["button", "label", "cell", "card"];

fn coord() -> impl hegel::PrintableGenerator<f32> {
    gs::floats::<f32>()
        .min_value(-2_000.)
        .max_value(2_000.)
        .allow_nan(false)
        .allow_infinity(false)
}

fn span() -> impl hegel::PrintableGenerator<f32> {
    gs::floats::<f32>()
        .min_value(0.)
        .max_value(2_000.)
        .allow_nan(false)
        .allow_infinity(false)
}

type RawRect = (f32, f32, f32, f32);
type RawBox = (&'static str, RawRect);

#[hegel::composite]
fn rect_tuple(tc: &TestCase) -> RawRect {
    (
        tc.draw(coord()),
        tc.draw(coord()),
        tc.draw(span()),
        tc.draw(span()),
    )
}

fn to_rect((x, y, width, height): RawRect) -> ProbeRect {
    ProbeRect {
        x,
        y,
        width,
        height,
    }
}

#[hegel::composite]
fn scene_tuples(tc: &TestCase) -> Vec<RawBox> {
    tc.draw(
        gs::vecs(hegel::tuples!(
            gs::sampled_from(KINDS.to_vec()),
            rect_tuple()
        ))
        .max_size(10),
    )
}

fn to_probed(items: &[RawBox]) -> Vec<ProbedBox> {
    items
        .iter()
        .enumerate()
        .map(|(i, &(kind, r))| ProbedBox {
            id: format!("box-{i}"),
            kind,
            text: String::new(),
            rect: to_rect(r),
        })
        .collect()
}

/// Shifting a non-scroller element sideways never changes whether it is
/// inside a scroller, and anything inside a scroller never runs out of
/// any viewport width regardless of its horizontal offset or width.
#[hegel::test(test_cases = 400)]
fn scroller_containment_is_vertical_and_exempts_any_horizontal_scroll(
    tc: TestCase,
) {
    let kind = tc.draw(gs::sampled_from(NON_SCROLLER_KINDS.to_vec()));
    let base = to_rect(tc.draw(rect_tuple()));
    let shifted_x = tc.draw(coord());
    let shifted_w = tc.draw(span());
    let width = tc.draw(span());
    let boxes = to_probed(&tc.draw(scene_tuples()));

    let el = ProbedBox {
        id: "target".to_owned(),
        kind,
        text: String::new(),
        rect: base,
    };
    let shifted = ProbedBox {
        rect: ProbeRect {
            x: shifted_x,
            width: shifted_w,
            ..base
        },
        ..el.clone()
    };

    let inside = el.in_scroller(&boxes);
    assert_eq!(shifted.in_scroller(&boxes), inside);
    assert_eq!(
        in_scroller_rect(kind, base, boxes.iter().map(|b| (b.kind, b.rect))),
        inside
    );
    if inside {
        assert!(!el.runs_out(&boxes, width));
        assert!(!shifted.runs_out(&boxes, width));
    } else {
        let overflows = base.left() < -1. || base.right() > width + 1.;
        assert_eq!(el.runs_out(&boxes, width), overflows);
    }
}

/// A sideways scroller is never exempted by itself or by an enclosing
/// scroller: it is held directly to the screen's horizontal bounds.
#[hegel::test(test_cases = 300)]
fn scrollers_are_never_exempted_even_when_nested_inside_scrollers(
    tc: TestCase,
) {
    let rect = to_rect(tc.draw(rect_tuple()));
    let width = tc.draw(span());
    let outer = ProbeRect {
        x: rect.x - 50.,
        y: rect.y - 50.,
        width: rect.width + 100.,
        height: rect.height + 100.,
    };
    let mut boxes = to_probed(&tc.draw(scene_tuples()));
    boxes.push(ProbedBox {
        id: "self".to_owned(),
        kind: SCROLLER,
        text: String::new(),
        rect,
    });
    boxes.push(ProbedBox {
        id: "outer".to_owned(),
        kind: SCROLLER,
        text: String::new(),
        rect: outer,
    });

    assert!(!in_scroller_rect(
        SCROLLER,
        rect,
        boxes.iter().map(|b| (b.kind, b.rect))
    ));
    let expected = rect.left() < -1. || rect.right() > width + 1.;
    assert_eq!(
        runs_out_rect(
            SCROLLER,
            rect,
            boxes.iter().map(|b| (b.kind, b.rect)),
            width
        ),
        expected
    );
}

/// Widening the viewport can never make a fitting box run out; adding a
/// non-scroller box changes nothing; and adding a scroller can only
/// increase `in_scroller` and decrease `runs_out`.
#[hegel::test(test_cases = 400)]
fn widening_viewport_and_adding_boxes_obey_monotonicity_laws(tc: TestCase) {
    let kind = tc.draw(gs::sampled_from(KINDS.to_vec()));
    let target = ProbedBox {
        id: "target".to_owned(),
        kind,
        text: String::new(),
        rect: to_rect(tc.draw(rect_tuple())),
    };
    let w1 = tc.draw(span());
    let w2 = w1 + tc.draw(span());
    let boxes = to_probed(&tc.draw(scene_tuples()));

    if !target.runs_out(&boxes, w1) {
        assert!(!target.runs_out(&boxes, w2));
    }

    let extra_non_scroller = ProbedBox {
        id: "extra-control".to_owned(),
        kind: tc.draw(gs::sampled_from(NON_SCROLLER_KINDS.to_vec())),
        text: String::new(),
        rect: to_rect(tc.draw(rect_tuple())),
    };
    let mut with_control = boxes.clone();
    with_control.push(extra_non_scroller);
    assert_eq!(
        target.in_scroller(&with_control),
        target.in_scroller(&boxes)
    );
    assert_eq!(
        target.runs_out(&with_control, w1),
        target.runs_out(&boxes, w1)
    );

    let extra_scroller = ProbedBox {
        id: "extra-scroller".to_owned(),
        kind: SCROLLER,
        text: String::new(),
        rect: to_rect(tc.draw(rect_tuple())),
    };
    let mut with_scroller = boxes.clone();
    with_scroller.push(extra_scroller);
    if target.in_scroller(&boxes) {
        assert!(target.in_scroller(&with_scroller));
    }
    if target.runs_out(&with_scroller, w1) {
        assert!(target.runs_out(&boxes, w1));
    }
}

/// Constructive vertical band law: any non-scroller box whose `[top,
/// bottom]` lies within `[scroller.top() - 0.5, scroller.bottom() + 0.5]`
/// is inside the scroller; any box strictly outside the 1 px slack band
/// of a lone scroller is not.
#[hegel::test(test_cases = 300)]
fn vertical_band_around_a_scroller_partitions_inside_from_outside(
    tc: TestCase,
) {
    let scroller = to_rect(tc.draw(rect_tuple()));
    let kind = tc.draw(gs::sampled_from(NON_SCROLLER_KINDS.to_vec()));
    let x = tc.draw(coord());
    let w = tc.draw(span());
    let viewport = tc.draw(span());

    let y_in = tc.draw(
        gs::floats::<f32>()
            .min_value(scroller.top() - 0.5)
            .max_value(scroller.bottom() + 0.5)
            .allow_nan(false)
            .allow_infinity(false),
    );
    let max_h = (scroller.bottom() + 0.5 - y_in).max(0.);
    let h_in = tc.draw(
        gs::floats::<f32>()
            .min_value(0.)
            .max_value(max_h)
            .allow_nan(false)
            .allow_infinity(false),
    );
    let inside = ProbeRect {
        x,
        y: y_in,
        width: w,
        height: h_in,
    };
    assert!(in_scroller_rect(kind, inside, [(SCROLLER, scroller)]));
    assert!(!runs_out_rect(
        kind,
        inside,
        [(SCROLLER, scroller)],
        viewport
    ));

    let gap = tc.draw(
        gs::floats::<f32>()
            .min_value(1.25)
            .max_value(200.)
            .allow_nan(false)
            .allow_infinity(false),
    );
    let below = ProbeRect {
        x,
        y: scroller.bottom() + gap,
        width: w,
        height: 10.,
    };
    assert!(!in_scroller_rect(kind, below, [(SCROLLER, scroller)]));
}

#[test]
fn one_pixel_slack_boundaries_match_exact_edges() {
    let scroller = ProbeRect {
        x: 0.,
        y: 100.,
        width: 390.,
        height: 40.,
    };
    let at_slack = ProbeRect {
        x: 500.,
        y: 99.,
        width: 200.,
        height: 42.,
    };
    let past_top = ProbeRect {
        y: 98.9,
        height: 40.,
        ..at_slack
    };
    let past_bottom = ProbeRect {
        y: 100.,
        height: 41.1,
        ..at_slack
    };
    assert!(in_scroller_rect("cell", at_slack, [(SCROLLER, scroller)]));
    assert!(!in_scroller_rect("cell", past_top, [(SCROLLER, scroller)]));
    assert!(!in_scroller_rect(
        "cell",
        past_bottom,
        [(SCROLLER, scroller)]
    ));

    let none: [(&str, ProbeRect); 0] = [];
    let exact_sides = ProbeRect {
        x: -1.,
        y: 0.,
        width: 392.,
        height: 20.,
    };
    assert!(!runs_out_rect("button", exact_sides, none, 390.));
    assert!(runs_out_rect(
        "button",
        ProbeRect {
            x: -1.05,
            ..exact_sides
        },
        none,
        390.
    ));
    assert!(runs_out_rect(
        "button",
        ProbeRect {
            width: 392.05,
            ..exact_sides
        },
        none,
        390.
    ));
}
