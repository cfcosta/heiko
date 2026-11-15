//! Reading unified diffs back into lines.

use hegel::generators as gs;
use similar::TextDiff;
use heiko_ui_kit::diff::{DiffKind, DiffLine, SQUARES, parse, squares};

/// Lines that look like diff headers once a sign is put in front.
const LINES: [&str; 8] = ["-- a", "--", "++b", "+", "@@ x", "a", "", "\\ c"];

fn text(lines: &[usize]) -> String {
    lines.iter().map(|&i| format!("{}\n", LINES[i])).collect()
}

fn side(lines: &[DiffLine], drop: DiffKind) -> String {
    lines
        .iter()
        .filter(|line| line.kind != drop)
        .map(|line| format!("{}\n", line.text))
        .collect()
}

/// With the whole file as context, the old side is every line that was
/// not added and the new side every line that was not removed, however
/// much a line looks like a header.
/// (With no change there is no diff at all.)
#[hegel::test(test_cases = 200)]
fn a_whole_file_diff_gives_back_both_sides(tc: hegel::TestCase) {
    let line = || gs::integers::<usize>().max_value(LINES.len() - 1);
    let old: Vec<usize> = tc.draw(gs::vecs(line()).max_size(8));
    let new: Vec<usize> = tc.draw(gs::vecs(line()).max_size(8));
    let (old, new) = (text(&old), text(&new));
    let diff = TextDiff::from_lines(&old, &new)
        .unified_diff()
        .context_radius(usize::MAX / 2)
        .header("a", "b")
        .to_string();
    let lines = parse(&diff);
    if old == new {
        // Nothing changed: no hunk, no lines.
        assert!(lines.is_empty(), "{diff}");
        return;
    }
    assert_eq!(side(&lines, DiffKind::Added), old, "{diff}");
    assert_eq!(side(&lines, DiffKind::Removed), new, "{diff}");
}

/// A count of lines, mostly small so that the shares tie, sometimes
/// large.
fn lines() -> impl hegel::PrintableGenerator<usize> {
    hegel::one_of!(
        gs::integers::<usize>().max_value(10),
        gs::integers::<usize>().max_value(100_000),
    )
}

/// The diff the other way round draws the other way round: its green
/// squares are this one's red. More lines added, with the same removed,
/// never lights fewer green. Lit squares are all five or none, and a
/// side with lines keeps one. (A diff that adds as many as it removes
/// has no other way round, and leans green.)
#[hegel::test(test_cases = 500)]
fn mirrored_diffs_draw_mirrored_diffstats(tc: hegel::TestCase) {
    let (added, removed) = (tc.draw(lines()), tc.draw(lines()));
    let (green, red) = squares(added, removed);
    if added != removed {
        assert_eq!(squares(removed, added), (red, green), "{added} {removed}");
    }
    assert!(squares(added + 1, removed).0 >= green, "{added} {removed}");
    let lit = if added + removed == 0 { 0 } else { SQUARES };
    assert_eq!(green + red, lit);
    assert_eq!(green > 0, added > 0);
    assert_eq!(red > 0, removed > 0);
}

/// Three lines added and seven removed light one green and four red,
/// as seven added and three removed light four green and one red: each
/// diff rounded its green half up, so the first lit two green and the
/// second four.
#[test]
fn a_tied_share_rounds_toward_the_larger_side() {
    assert_eq!(squares(3, 7), (1, 4));
    assert_eq!(squares(7, 3), (4, 1));
}
