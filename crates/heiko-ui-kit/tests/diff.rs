//! Reading unified diffs back into lines.

use hegel::generators::{self as gs, Generator as _};
use heiko_ui_kit::diff::{
    DiffKind,
    DiffLine,
    SQUARES,
    line_numbers,
    parse,
    squares,
};
use similar::TextDiff;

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

/// Diff line numbers point at the right line in each version, across
/// hunks: an added or unchanged line's number is where its text is in
/// the new file, a removed line's where it is in the old. The oracle is
/// the two files the diff was made from. Generator: files of up to 24
/// lines, numbered so that most differ, with lines that look like
/// headers among them, diffed with a context of 0 to 2 lines, so that a
/// diff has several hunks, some of one side only.
#[hegel::test(test_cases = 300)]
fn diff_line_numbers_point_at_their_line_in_each_version(tc: hegel::TestCase) {
    let line = || {
        hegel::one_of!(
            gs::integers::<usize>()
                .max_value(LINES.len() - 1)
                .map(|i| { LINES[i].to_owned() }),
            gs::integers::<u8>()
                .max_value(30)
                .map(|n| format!("line {n}")),
        )
    };
    let old: Vec<String> = tc.draw(gs::vecs(line()).max_size(24));
    let mut new = old.clone();
    for _ in 0..tc.draw(gs::integers::<usize>().max_value(4)) {
        let at = tc.draw(gs::integers::<usize>().max_value(new.len()));
        match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 if at < new.len() => {
                new.remove(at);
            }
            1 if at < new.len() => new[at] = tc.draw(line()),
            _ => new.insert(at, tc.draw(line())),
        }
    }
    let file = |lines: &[String]| -> String {
        lines.iter().map(|line| format!("{line}\n")).collect()
    };
    let radius = tc.draw(gs::integers::<usize>().max_value(2));
    let diff = TextDiff::from_lines(file(&old), file(&new))
        .unified_diff()
        .context_radius(radius)
        .header("a", "b")
        .to_string();
    let lines = parse(&diff);
    let numbers = line_numbers(&diff);
    assert_eq!(lines.len(), numbers.len());
    for (line, number) in lines.iter().zip(numbers) {
        let version = match line.kind {
            DiffKind::Removed => &old,
            DiffKind::Added | DiffKind::Context => &new,
        };
        assert_eq!(
            version.get(number as usize - 1),
            Some(&line.text),
            "{line:?} at {number} in\n{diff}"
        );
    }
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
