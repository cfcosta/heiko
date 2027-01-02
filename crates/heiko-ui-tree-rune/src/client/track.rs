//! Parts of one length beside each other, as wide as their share of it.

use heiko_ui_client::plan::{GraphTone, TrackSpan};
use heiko_ui_data::theme::{Type, radius};
use rune::{El, col, el, row};

use super::{Draw, graph::graph_tone};
use crate::style::{sp, text_truncated, to_rune_color, tone_color};

/// A short moment in a long day still shows.
const LEAST: f32 = 3.0;
/// A lower track has no room for words inside it.
const WITH_LABEL: u16 = 16;

impl<S: 'static, T: Eq> Draw<'_, S, T> {
    pub(super) fn render_track(
        &self,
        label: &str,
        height: u16,
        upright: bool,
        spans: &[TrackSpan],
    ) -> El {
        let mut parts = Vec::new();
        let mut reached = 0.0;
        let gap = |share: f32, parts: &mut Vec<El>| {
            if share > 0.0 {
                parts.push(along(el(), share, upright));
            }
        };
        for span in spans {
            let (from, to) = (f32::from(span.from), f32::from(span.to));
            gap(from - reached, &mut parts);
            parts.push(self.span(span, to - from, height, upright));
            reached = to;
        }
        gap(1.0 - reached, &mut parts);
        let high = f32::from(height);
        let track = if upright {
            parts.reverse();
            col().w_full()
        } else {
            row().w_full().min_w(0.0)
        };
        let track = track.h(high).shrink_by(0.0).children(parts);
        if label.is_empty() {
            track
        } else {
            track.role("img").label(label.to_owned())
        }
    }

    fn span(
        &self,
        span: &TrackSpan,
        share: f32,
        height: u16,
        upright: bool,
    ) -> El {
        let palette = self.palette;
        let words = span.label.as_ref().filter(|_| height >= WITH_LABEL);
        if span.bare {
            // A mark starts at its place and may run past the next one.
            let part = along(el(), share, upright);
            return match words {
                Some(words) => part.child(text_truncated(
                    words.clone(),
                    Type::CAPTION,
                    to_rune_color(palette.muted),
                )),
                None => part,
            };
        }
        let neutral = to_rune_color(palette.border);
        let strong = tone_color(graph_tone(span.tone), neutral, palette);
        // Words stand on a quiet color, and a bar alone on the full one.
        let fill = match (words, span.tone) {
            (None, _) | (_, GraphTone::Neutral) => strong,
            (Some(_), GraphTone::Info) => to_rune_color(palette.accent_soft),
            (Some(_), GraphTone::Good) => to_rune_color(palette.green_soft),
            (Some(_), GraphTone::Bad) => to_rune_color(palette.red_soft),
            (Some(_), GraphTone::Warn) => to_rune_color(palette.card),
        };
        let round = if height < WITH_LABEL {
            f32::from(height) / 2.0
        } else {
            radius::SMALL
        };
        let part = along(col(), share, upright).radius(round).fill(fill);
        let part = if upright {
            part.min_h(LEAST)
        } else {
            part.min_w(LEAST)
        };
        match words {
            Some(words) if !upright => {
                part.justify_center().px(sp(1.5)).clip_soft(0.0).child(
                    text_truncated(
                        words.clone(),
                        Type::CAPTION,
                        to_rune_color(palette.text),
                    ),
                )
            }
            _ => part,
        }
    }
}

fn along(part: El, share: f32, upright: bool) -> El {
    let part = part.grow(share.max(0.0));
    if upright {
        part.h(0.0).w_full()
    } else {
        part.w(0.0).h_full().min_w(0.0)
    }
}
