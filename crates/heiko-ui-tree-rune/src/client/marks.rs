use heiko_ui_client::plan::{Style, TextHierarchy};
use heiko_ui_data::theme::{IconSize, Palette, Type, radius, size};
use heiko_ui_kit_rune::{
    assets::{Icon, State, icon as kit_icon},
    pieces,
    theme::Theme,
};
use rune::{El, col, el, row};

use super::{Chrome, Draw, graph::graph_tone};
use crate::style::{
    sp,
    text_styled,
    text_truncated,
    text_wrapped,
    title_type,
    to_rune_color,
    tone_color,
};

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    /// A phone is read from closer, with a thumb on it.
    fn sized(&self, ty: Type) -> Type {
        if self.compact {
            ty.sized(ty.size + 1.5)
        } else {
            ty
        }
    }

    pub(super) fn render_text(
        &self,
        label: &str,
        style: &Style,
        chrome: Chrome,
    ) -> El {
        let palette = self.palette;
        let tint = |quiet| {
            style
                .tone
                .map(|tone| tone_color(graph_tone(tone), quiet, palette))
        };
        let theme = Theme::heiko();
        let hierarchy = style.text.unwrap_or(TextHierarchy::Body);
        let mut view = match (hierarchy, chrome) {
            (TextHierarchy::Title, _) => text_wrapped(
                label.to_owned(),
                title_type(self.compact),
                tint(to_rune_color(palette.bright))
                    .unwrap_or_else(|| to_rune_color(palette.bright)),
            )
            .role("heading")
            .level(1),
            (TextHierarchy::Mono, _) => {
                let quiet = to_rune_color(palette.text_soft);
                let color = tint(quiet).unwrap_or(quiet);
                if style.grow == Some(true) || self.compact {
                    text_truncated(label.to_owned(), Type::CODE, color)
                } else {
                    text_styled(label.to_owned(), Type::CODE, color)
                        .shrink_by(0.0)
                }
            }
            (TextHierarchy::Tool, _) => {
                let quiet = to_rune_color(palette.bright);
                text_styled(
                    label.to_owned(),
                    Type::TOOL,
                    tint(quiet).unwrap_or(quiet),
                )
                .shrink_by(0.0)
            }
            (TextHierarchy::Figure, _) => text_styled(
                label.to_owned(),
                // Two numbers stand beside each other on a phone.
                if self.compact {
                    Type::FIGURE.sized(18.0)
                } else {
                    Type::FIGURE
                },
                tint(to_rune_color(palette.bright))
                    .unwrap_or_else(|| to_rune_color(palette.bright)),
            )
            .truncate(),
            (TextHierarchy::Heading, Chrome::Rail) => text_styled(
                label.to_owned(),
                Type::LABEL,
                tint(to_rune_color(palette.dim))
                    .unwrap_or_else(|| to_rune_color(palette.dim)),
            )
            .pt(sp(2.5))
            .pb(sp(1.0))
            .px(sp(2.0))
            .role("heading")
            .level(2),
            (TextHierarchy::Heading, Chrome::Header) => text_styled(
                label.to_owned(),
                Type::CONTROL,
                tint(to_rune_color(palette.bright))
                    .unwrap_or_else(|| to_rune_color(palette.bright)),
            )
            .shrink_by(0.0)
            .role("heading")
            .level(2),
            (TextHierarchy::Heading, _) => text_wrapped(
                label.to_owned(),
                self.sized(
                    Type::BASE.weight(heiko_ui_data::theme::Weight::SEMIBOLD),
                ),
                tint(to_rune_color(palette.bright))
                    .unwrap_or_else(|| to_rune_color(palette.bright)),
            )
            .role("heading")
            .level(2),
            (TextHierarchy::Caption, Chrome::Header) if self.compact => {
                let quiet = to_rune_color(palette.muted);
                text_wrapped(
                    label.to_owned(),
                    self.sized(Type::SMALL),
                    tint(quiet).unwrap_or(quiet),
                )
            }
            (TextHierarchy::Caption, Chrome::Header) => {
                let quiet = to_rune_color(palette.muted);
                text_styled(
                    label.to_owned(),
                    Type::SMALL,
                    tint(quiet).unwrap_or(quiet),
                )
                .shrink_by(0.0)
            }
            (TextHierarchy::Caption, Chrome::Footer) => {
                let quiet = to_rune_color(palette.muted);
                text_styled(
                    label.to_owned(),
                    Type::CAPTION,
                    tint(quiet).unwrap_or(quiet),
                )
                .shrink_by(0.0)
            }
            (TextHierarchy::Caption, Chrome::Rail) => {
                let quiet = to_rune_color(palette.muted);
                text_wrapped(
                    label.to_owned(),
                    Type::CAPTION,
                    tint(quiet).unwrap_or(quiet),
                )
            }
            (
                TextHierarchy::Caption,
                Chrome::Main
                | Chrome::MainAligned
                | Chrome::ListRow
                | Chrome::Tabs,
            ) => {
                let quiet = to_rune_color(palette.dim);
                text_wrapped(
                    label.to_owned(),
                    self.sized(Type::BASE.sized(12.5)),
                    tint(quiet).unwrap_or(quiet),
                )
            }
            (TextHierarchy::Body, Chrome::Header) => {
                let quiet = to_rune_color(palette.bright);
                text_styled(
                    label.to_owned(),
                    Type::CONTROL,
                    tint(quiet).unwrap_or(quiet),
                )
                .shrink_by(0.0)
            }
            (TextHierarchy::Body, Chrome::Rail) => {
                let quiet = to_rune_color(palette.text);
                text_wrapped(
                    label.to_owned(),
                    Type::CONTROL,
                    tint(quiet).unwrap_or(quiet),
                )
            }
            (TextHierarchy::Body, _) => {
                let quiet = to_rune_color(palette.text);
                text_wrapped(
                    label.to_owned(),
                    self.sized(Type::BASE),
                    tint(quiet).unwrap_or(quiet),
                )
            }
        };
        if style.mark.is_some() || style.icon.is_some() {
            let mut r = row().center_y().gap(sp(1.75)).min_w(0.0);
            if let Some(mark) = style
                .mark
                .as_deref()
                .and_then(|name| named_mark(name, 18.0, &theme))
            {
                r = r.child(mark);
            }
            if let Some(glyph) = style.icon.as_deref().and_then(named_icon) {
                r = r.child(draw_icon(
                    glyph,
                    IconSize::BASE,
                    tint(to_rune_color(palette.text_soft))
                        .unwrap_or_else(|| to_rune_color(palette.text_soft)),
                    palette,
                    false,
                ));
            }
            view = r.child(view);
        }
        if let Some(spec) = style.meter.as_deref() {
            let bar = draw_meter(
                spec,
                tint(to_rune_color(palette.accent))
                    .unwrap_or_else(|| to_rune_color(palette.accent)),
                to_rune_color(palette.bar_idle),
            );
            view = if label.is_empty() {
                bar
            } else {
                col().w_full().gap(sp(1.25)).child(view).child(bar)
            };
        }
        if style.grow == Some(true) {
            view = view.grow(1.0).w(0.0).min_w(0.0);
        }
        view
    }
}

/// How full "3/10" is, from 0 to 1.
fn meter_share(spec: &str) -> f32 {
    let Some((filled, total)) = spec.split_once('/') else {
        return 0.0;
    };
    let (Ok(filled), Ok(total)) =
        (filled.trim().parse::<u32>(), total.trim().parse::<u32>())
    else {
        return 0.0;
    };
    if total == 0 {
        return 0.0;
    }
    (filled as f32 / total as f32).min(1.0)
}

fn draw_meter(spec: &str, color: rune::Color, idle: rune::Color) -> El {
    row()
        .w_full()
        .h(4.0)
        .radius(2.0)
        .clip_rounded(2.0)
        .fill(idle)
        .child(el().w_frac(meter_share(spec)).h(4.0).fill(color))
}

pub(super) fn named_icon(name: &str) -> Option<Icon> {
    match name {
        "inbox" => Some(Icon::Target),
        "issues" => Some(Icon::Issue),
        "ask" => Some(Icon::Question),
        _ => Icon::named(name),
    }
}

pub(super) fn draw_icon(
    glyph: Icon,
    size: IconSize,
    color: rune::Color,
    palette: &Palette,
    is_primary: bool,
) -> El {
    if glyph == Icon::Spinner {
        let spinner_color = if is_primary {
            color
        } else {
            to_rune_color(palette.green)
        };
        pieces::working_spinner(size.0, spinner_color)
    } else {
        kit_icon(glyph, size, color)
    }
}

static MARK_CHECK: rune::Icon = rune::Icon {
    name: "heiko-mark-check",
    view: 14.0,
    body: r#"<path d="M3.2 7.3l2.4 2.4 5.2-5.4" fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_REVIEW: rune::Icon = rune::Icon {
    name: "heiko-mark-review",
    view: 14.0,
    body: r#"<path d="M7 2.8v5.2M4.6 5.9L7 8.3l2.4-2.4M3.6 10.8h6.8" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_ASK: rune::Icon = rune::Icon {
    name: "heiko-mark-ask",
    view: 14.0,
    body: r#"<path d="M4.9 5.0a2.2 2.2 0 1 1 3.2 2.0c-.7.35-1.1.8-1.1 1.5" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><circle cx="7" cy="11.0" r="1.05" fill="currentColor"/>"#,
};

static MARK_FAILED: rune::Icon = rune::Icon {
    name: "heiko-mark-failed",
    view: 14.0,
    body: r#"<path d="M4.2 4.2l5.6 5.6M9.8 4.2l-5.6 5.6" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

static MARK_HELD: rune::Icon = rune::Icon {
    name: "heiko-mark-held",
    view: 14.0,
    body: r#"<path d="M5.0 3.8v6.4M9.0 3.8v6.4" fill="none" stroke="currentColor" stroke-width="2.0" stroke-linecap="round"/>"#,
};

static MARK_FLAGGED: rune::Icon = rune::Icon {
    name: "heiko-mark-flagged",
    view: 14.0,
    body: r#"<path d="M4.2 11.2V3.0h5.6l-1.5 2.2 1.5 2.2H4.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static MARK_GOAL: rune::Icon = rune::Icon {
    name: "heiko-mark-goal",
    view: 14.0,
    body: r#"<rect x="4.5" y="4.5" width="5" height="5" rx="1.2" fill="currentColor"/>"#,
};

pub(super) const MARK_BADGE_SIZE: f32 = 16.0;
const MARK_BADGE_RADIUS: f32 = 4.0;
const MARK_GLYPH_SIZE: f32 = 12.0;

fn filled_status_mark(
    bg: rune::Color,
    glyph: &'static rune::Icon,
    t: &Theme,
) -> El {
    row()
        .center()
        .size(MARK_BADGE_SIZE, MARK_BADGE_SIZE)
        .radius(MARK_BADGE_RADIUS)
        .shrink_by(0.0)
        .fill(bg)
        .child(rune::icon(glyph, MARK_GLYPH_SIZE).color(t.panel))
}

pub(super) fn named_mark(name: &str, side: f32, t: &Theme) -> Option<El> {
    if let Some(app) = name.strip_prefix("app:") {
        return Some(pieces::app_glyph(app, side));
    }
    if let Some(agent) = name.strip_prefix("face:") {
        return Some(pieces::face(agent, false, side));
    }
    if let Some(agent) = name.strip_prefix("face-working:") {
        return Some(pieces::face(agent, true, side));
    }
    if name == "proposed" {
        return Some(
            row()
                .center()
                .size(MARK_BADGE_SIZE, MARK_BADGE_SIZE)
                .radius(MARK_BADGE_RADIUS)
                .shrink_by(0.0)
                .border(1.5, t.accent_text)
                .child(kit_icon(Icon::Push, IconSize(9.0), t.accent_text)),
        );
    }
    let state = match name {
        "running" | "working" => State::Working,
        "ask" | "asks" | "waiting" => State::Asks,
        "failed" | "error" => State::Failing,
        "done" | "met" | "finished" => State::Met,
        "review" => State::Review,
        "stopped" | "idle" => State::Idle,
        "held" | "paused" => State::Held,
        "flagged" => State::Flagged,
        "goal" => State::Goal,
        _ => return None,
    };
    // The look alone says nothing to a screen reader.
    let word = match state {
        State::Working => "Working",
        State::Met => "Done",
        State::Idle => "Stopped",
        State::Review => "In review",
        State::Asks => "Waiting for you",
        State::Failing | State::Limit => "Failed",
        State::Held | State::Cap => "Paused",
        State::Flagged => "Flagged",
        State::Goal => "Goal",
    };
    let mark = match state {
        State::Working => row()
            .center()
            .size(MARK_BADGE_SIZE, MARK_BADGE_SIZE)
            .radius(MARK_BADGE_RADIUS)
            .shrink_by(0.0)
            .fill(t.green_soft)
            .border(1.5, t.green)
            .child(pieces::working_spinner(10.0, t.green)),
        State::Met => filled_status_mark(t.green, &MARK_CHECK, t),
        State::Idle => filled_status_mark(t.dim, &MARK_CHECK, t),
        State::Review => filled_status_mark(t.green, &MARK_REVIEW, t),
        State::Asks => filled_status_mark(t.accent_text, &MARK_ASK, t),
        State::Failing | State::Limit => {
            filled_status_mark(t.red, &MARK_FAILED, t)
        }
        State::Held | State::Cap => {
            filled_status_mark(t.accent_text, &MARK_HELD, t)
        }
        State::Flagged => filled_status_mark(t.text_soft, &MARK_FLAGGED, t),
        State::Goal => filled_status_mark(t.dim, &MARK_GOAL, t),
    };
    Some(mark.role("mark").label(word))
}

pub(super) fn draw_badge_with_ink(
    content: &str,
    hot: bool,
    palette: &Palette,
    ink: Option<rune::Color>,
) -> El {
    let (bg, fg) = if hot {
        (to_rune_color(palette.red_soft), to_rune_color(palette.red))
    } else {
        (
            to_rune_color(palette.raised),
            to_rune_color(palette.text_soft),
        )
    };
    el().min_w(size::BADGE_MIN)
        .h(size::BADGE)
        .px(sp(1.5))
        .center()
        .fill(bg)
        .radius(radius::SMALL)
        .child(text_truncated(
            content.to_owned(),
            Type::BASE.sized(12.0),
            ink.unwrap_or(fg),
        ))
}

#[cfg(test)]
mod tests {
    use super::meter_share;

    #[test]
    fn a_meter_is_as_full_as_its_share() {
        for (spec, share) in [
            ("41/1000", 0.041),
            ("2/20", 0.1),
            ("20/20", 1.0),
            ("30/20", 1.0),
            ("0/0", 0.0),
            ("words", 0.0),
        ] {
            assert!((meter_share(spec) - share).abs() < 1e-6, "{spec}");
        }
    }

    #[hegel::test]
    fn a_meter_never_leaves_its_track(tc: hegel::TestCase) {
        let filled = tc.draw(hegel::generators::integers::<u32>());
        let total = tc.draw(hegel::generators::integers::<u32>());
        let share = meter_share(&format!("{filled}/{total}"));
        assert!((0.0..=1.0).contains(&share));
        if total > 0 && filled <= total {
            let exact = f64::from(filled) / f64::from(total);
            assert!((f64::from(share) - exact).abs() < 1e-5);
        }
    }
}
