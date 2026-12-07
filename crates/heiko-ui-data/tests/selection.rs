//! Multi-node text selection state machine and Unicode word boundaries
//! (`heiko_ui_data::selection`): stateful model testing across press,
//! forward/backward drag over repeated and distinct blocks, double-click
//! Unicode word selection, triple-click block selection, scroll eviction
//! across frames, release, clear, and copy text extraction.

use std::ops::Range;

use hegel::{TestCase, generators as gs};
use heiko_ui_data::selection::{
    Document,
    End,
    Key,
    floor_boundary,
    hash_text,
    word_at,
};
use unicode_segmentation::UnicodeSegmentation;

/// Blocks drawn in frames: distinct and repeated lines, ASCII words and
/// identifiers, punctuation, combining accents, CJK, skin-tone emoji,
/// ZWJ sequences, regional flags, and an empty block.
const BLOCKS: [&str; 10] = [
    "alpha beta_2",
    "same repeated line",
    "caf\u{65}\u{301} résumé",
    "並行 heiko 🦀",
    "emoji 👍🏽 👩\u{200d}👩\u{200d}👧 🇧🇷!",
    "punctuation, (a) [b]",
    "x",
    "",
    "tail_block 99",
    "same repeated line",
];

/// Pieces of text for fine-grained Unicode word-boundary generation.
const WORD_PIECES: [&str; 9] = [
    "a",
    "_",
    "7",
    " ",
    ",",
    "e\u{301}",
    "👍🏽",
    "👩\u{200d}👩\u{200d}👧",
    "🇧🇷",
];

/// Independent char-boundary floor via `char_indices`.
fn ref_floor_char_boundary(text: &str, raw: usize) -> usize {
    let clamped = raw.min(text.len());
    if clamped == text.len() {
        return text.len();
    }
    text.char_indices()
        .map(|(i, _)| i)
        .take_while(|&i| i <= clamped)
        .last()
        .unwrap_or(0)
}

/// Independent grapheme-cluster word oracle.
fn ref_grapheme_word(text: &str, index: usize) -> Range<usize> {
    let starts_word = |grapheme: &str| {
        grapheme
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    };
    let graphemes: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    let Some(here) = graphemes
        .iter()
        .position(|(at, grapheme)| index < at + grapheme.len())
    else {
        return text.len()..text.len();
    };
    let end_of = |i: usize| graphemes[i].0 + graphemes[i].1.len();
    if !starts_word(graphemes[here].1) {
        return graphemes[here].0..end_of(here);
    }
    let first = (0..here)
        .rev()
        .take_while(|&i| starts_word(graphemes[i].1))
        .last()
        .unwrap_or(here);
    let last = (here..graphemes.len())
        .take_while(|&i| starts_word(graphemes[i].1))
        .last()
        .unwrap_or(here);
    graphemes[first].0..end_of(last)
}

fn ref_keys(blocks: &[String]) -> Vec<Key> {
    let mut keys = Vec::with_capacity(blocks.len());
    for block in blocks {
        let hash = hash_text(block);
        let nth = keys.iter().filter(|k: &&Key| k.hash == hash).count();
        keys.push(Key { hash, nth });
    }
    keys
}

struct ReferenceDoc {
    blocks: Vec<String>,
    ends: Option<(End, End)>,
    dragging: bool,
}

impl ReferenceDoc {
    fn end_in(&self, at: usize, raw_byte: usize) -> End {
        let keys = ref_keys(&self.blocks);
        End {
            key: keys[at],
            index: ref_floor_char_boundary(&self.blocks[at], raw_byte),
        }
    }

    fn expected(&self) -> (bool, Vec<Option<Range<usize>>>, Option<String>) {
        let keys = ref_keys(&self.blocks);
        let Some((anchor, head)) = self.ends else {
            return (false, vec![None; self.blocks.len()], None);
        };
        let place = |end: End| -> (isize, usize) {
            match keys.iter().position(|&k| k == end.key) {
                Some(i) => (i as isize, end.index),
                None => (-1, 0),
            }
        };
        let (pa, pb) = (place(anchor), place(head));
        let (start, end) = if pa <= pb { (pa, pb) } else { (pb, pa) };
        if start == end {
            return (false, vec![None; self.blocks.len()], None);
        }
        let mut ranges = Vec::with_capacity(self.blocks.len());
        let mut pieces = Vec::new();
        for (i, block) in self.blocks.iter().enumerate() {
            let pos = i as isize;
            if pos < start.0 || pos > end.0 {
                ranges.push(None);
                continue;
            }
            let from = if pos == start.0 {
                ref_floor_char_boundary(block, start.1)
            } else {
                0
            };
            let to = if pos == end.0 {
                ref_floor_char_boundary(block, end.1)
            } else {
                block.len()
            };
            if from < to {
                pieces.push(&block[from..to]);
                ranges.push(Some(from..to));
            } else {
                ranges.push(None);
            }
        }
        let copied = (!pieces.is_empty()).then(|| pieces.join("\n"));
        (true, ranges, copied)
    }
}

struct SelectionModel {
    sut: Document<u32>,
    model: ReferenceDoc,
}

impl SelectionModel {
    fn new(initial: Vec<String>) -> Self {
        let mut sut = Document::default();
        for (i, text) in initial.iter().enumerate() {
            sut.register(text.clone(), i as u32);
        }
        Self {
            sut,
            model: ReferenceDoc {
                blocks: initial,
                ends: None,
                dragging: false,
            },
        }
    }

    fn apply_frame(&mut self, next: Vec<String>) {
        self.sut.begin_frame();
        for (i, text) in next.iter().enumerate() {
            let at = self.sut.register(text.clone(), i as u32);
            assert_eq!(at, i);
        }
        self.model.blocks = next;
    }

    fn draw_block_and_byte(&self, tc: &TestCase) -> (usize, usize) {
        let at = tc.draw(
            gs::integers::<usize>().max_value(self.model.blocks.len() - 1),
        );
        let max_byte = self.model.blocks[at].len() + 4;
        let raw = tc.draw(gs::integers::<usize>().max_value(max_byte));
        (at, raw)
    }
}

#[hegel::state_machine]
impl SelectionModel {
    #[rule(weight = 2)]
    fn press(&mut self, tc: TestCase) {
        if self.model.blocks.is_empty() {
            self.sut.clear();
            self.model.ends = None;
            self.model.dragging = false;
            return;
        }
        let (at, raw) = self.draw_block_and_byte(&tc);
        let sut_end = self.sut.end_in(at, raw);
        let ref_end = self.model.end_in(at, raw);
        assert_eq!(sut_end, ref_end);
        self.sut.press(sut_end);
        self.model.ends = Some((ref_end, ref_end));
        self.model.dragging = true;
    }

    #[rule(weight = 4)]
    fn drag(&mut self, tc: TestCase) {
        let over_text = !self.model.blocks.is_empty()
            && tc.draw(gs::weighted_booleans(0.85));
        let (sut_to, ref_to) = if over_text {
            let (at, raw) = self.draw_block_and_byte(&tc);
            (
                Some(self.sut.end_in(at, raw)),
                Some(self.model.end_in(at, raw)),
            )
        } else {
            (None, None)
        };
        let anchor_before = self.sut.ends().map(|(a, _)| a);
        self.sut.drag(sut_to);
        assert_eq!(
            self.sut.ends().map(|(a, _)| a),
            anchor_before,
            "drag mutated anchor"
        );
        if self.model.dragging
            && let (Some((_, head)), Some(to)) = (&mut self.model.ends, ref_to)
        {
            *head = to;
        }
    }

    #[rule(weight = 2)]
    fn double_click_word(&mut self, tc: TestCase) {
        if self.model.blocks.is_empty() {
            return;
        }
        let (at, raw) = self.draw_block_and_byte(&tc);
        let sut_end = self.sut.end_in(at, raw);
        self.sut.pick_word(sut_end);

        let ref_click = self.model.end_in(at, raw);
        let word = ref_grapheme_word(&self.model.blocks[at], ref_click.index);
        self.model.ends = Some((
            End {
                key: ref_click.key,
                index: word.start,
            },
            End {
                key: ref_click.key,
                index: word.end,
            },
        ));
        self.model.dragging = false;
    }

    #[rule]
    fn triple_click_block(&mut self, tc: TestCase) {
        if self.model.blocks.is_empty() {
            return;
        }
        let (at, raw) = self.draw_block_and_byte(&tc);
        let sut_end = self.sut.end_in(at, raw);
        self.sut.pick_text(sut_end);

        let ref_click = self.model.end_in(at, raw);
        let len = self.model.blocks[at].len();
        self.model.ends = Some((
            End {
                key: ref_click.key,
                index: 0,
            },
            End {
                key: ref_click.key,
                index: len,
            },
        ));
        self.model.dragging = false;
    }

    #[rule(weight = 2)]
    fn scroll_evict_or_redraw(&mut self, tc: TestCase) {
        let mode = tc.draw(gs::integers::<u8>().max_value(3));
        let next: Vec<String> = match mode {
            // Scroll down: evict 1..=k leading blocks and append new ones.
            0 if !self.model.blocks.is_empty() => {
                let drop_top = tc.draw(
                    gs::integers::<usize>()
                        .min_value(1)
                        .max_value(self.model.blocks.len()),
                );
                let added: Vec<&str> = tc.draw(
                    gs::vecs(gs::sampled_from(BLOCKS.to_vec())).max_size(3),
                );
                self.model.blocks[drop_top..]
                    .iter()
                    .cloned()
                    .chain(added.into_iter().map(str::to_owned))
                    .collect()
            }
            // Scroll up: evict trailing blocks and prepend new ones.
            1 if !self.model.blocks.is_empty() => {
                let keep = tc.draw(
                    gs::integers::<usize>()
                        .max_value(self.model.blocks.len() - 1),
                );
                let added: Vec<&str> = tc.draw(
                    gs::vecs(gs::sampled_from(BLOCKS.to_vec())).max_size(3),
                );
                added
                    .into_iter()
                    .map(str::to_owned)
                    .chain(self.model.blocks[..keep].iter().cloned())
                    .collect()
            }
            // Redraw identical blocks in a fresh frame.
            2 => self.model.blocks.clone(),
            // Arbitrary visible window (possibly empty).
            _ => tc
                .draw(gs::vecs(gs::sampled_from(BLOCKS.to_vec())).max_size(6))
                .into_iter()
                .map(str::to_owned)
                .collect(),
        };
        self.apply_frame(next);
    }

    #[rule(weight = 2)]
    fn release(&mut self, _tc: TestCase) {
        let ends_before = self.sut.ends();
        self.sut.lift();
        assert_eq!(self.sut.ends(), ends_before);
        self.model.dragging = false;
    }

    #[rule]
    fn clear(&mut self, _tc: TestCase) {
        self.sut.clear();
        self.model.ends = None;
        self.model.dragging = false;
    }

    #[invariant(always_run)]
    fn agrees_with_reference_and_utf8_boundaries(&self, _tc: TestCase) {
        let drawn = self.sut.drawn();
        let keys = ref_keys(&self.model.blocks);
        assert_eq!(drawn.len(), self.model.blocks.len());
        for (i, item) in drawn.iter().enumerate() {
            assert_eq!(item.laid, i as u32);
            assert_eq!(item.text, self.model.blocks[i]);
            assert_eq!(item.key, keys[i]);
        }

        assert_eq!(self.sut.is_dragging(), self.model.dragging);
        assert_eq!(self.sut.ends(), self.model.ends);

        if let Some((anchor, head)) = self.sut.ends() {
            for end in [anchor, head] {
                if let Some(item) = drawn.iter().find(|d| d.key == end.key) {
                    assert!(end.index <= item.text.len());
                    assert!(item.text.is_char_boundary(end.index));
                }
            }
        }

        let (expected_has, expected_ranges, expected_text) =
            self.model.expected();
        assert_eq!(self.sut.has_selection(), expected_has);
        assert_eq!(self.sut.range_of(drawn.len()), None);

        for (i, expected_range) in expected_ranges.iter().enumerate() {
            let got = self.sut.range_of(i);
            assert_eq!(&got, expected_range, "block {i}: {:?}", drawn[i].text);
            if let Some(range) = got {
                assert!(range.start < range.end);
                assert!(range.end <= drawn[i].text.len());
                assert!(drawn[i].text.is_char_boundary(range.start));
                assert!(drawn[i].text.is_char_boundary(range.end));
            }
        }

        assert_eq!(self.sut.selected_text(), expected_text);
    }
}

#[hegel::test(test_cases = 300)]
fn document_selection_matches_reference_across_drags_words_and_scrolls(
    tc: TestCase,
) {
    let initial: Vec<String> = tc
        .draw(
            gs::vecs(gs::sampled_from(BLOCKS.to_vec()))
                .min_size(1)
                .max_size(6),
        )
        .into_iter()
        .map(str::to_owned)
        .collect();
    hegel::stateful::machine(SelectionModel::new(initial))
        .steps(40)
        .run(tc);
}

/// A double-click anywhere in a text selects the word as graphemes read
/// it: it holds the place clicked, begins and ends between graphemes,
/// and a click anywhere in it selects it again.
#[hegel::test(test_cases = 500)]
fn a_double_click_selects_whole_characters(tc: TestCase) {
    let pieces: Vec<&str> =
        tc.draw(gs::vecs(gs::sampled_from(WORD_PIECES.to_vec())).max_size(6));
    let text = pieces.concat();
    let index = tc.draw(gs::integers::<usize>().max_value(text.len()));
    let word = word_at(&text, index);
    assert_eq!(word, ref_grapheme_word(&text, index), "{text:?} {index}");
    assert!(word.start <= index && index <= word.end, "{text:?}");
    let boundaries: Vec<usize> = text
        .grapheme_indices(true)
        .map(|(at, _)| at)
        .chain([text.len()])
        .collect();
    assert!(boundaries.contains(&word.start), "{text:?} {word:?}");
    assert!(boundaries.contains(&word.end), "{text:?} {word:?}");
    for again in word.clone() {
        assert_eq!(word_at(&text, again), word, "{text:?} {again}");
    }
}

#[test]
fn reverse_drag_across_repeated_and_distinct_blocks_orders_and_extracts_copy() {
    let mut doc = Document::<usize>::default();
    for (i, text) in ["header", "dup", "", "dup", "footer"]
        .into_iter()
        .enumerate()
    {
        doc.register(text.to_owned(), i);
    }
    // Press inside the second "dup" (block 3) and drag backwards into the
    // first "dup" (block 1), skipping across the empty block 2.
    doc.press(doc.end_in(3, 2));
    doc.drag(Some(doc.end_in(1, 1)));
    assert!(doc.is_dragging());
    assert_eq!(doc.range_of(0), None);
    assert_eq!(doc.range_of(1), Some(1..3));
    assert_eq!(doc.range_of(2), None);
    assert_eq!(doc.range_of(3), Some(0..2));
    assert_eq!(doc.range_of(4), None);
    assert_eq!(doc.selected_text().as_deref(), Some("up\ndu"));

    doc.lift();
    assert!(!doc.is_dragging());
    // Subsequent drag without a new press leaves the settled selection intact.
    doc.drag(Some(doc.end_in(0, 0)));
    assert_eq!(doc.selected_text().as_deref(), Some("up\ndu"));
}

#[test]
fn scroll_evicting_both_endpoints_clears_drawn_ranges_until_scrolled_back() {
    let mut doc = Document::<()>::default();
    for text in ["top", "middle", "bottom"] {
        doc.register(text.to_owned(), ());
    }
    doc.press(doc.end_in(0, 1));
    doc.drag(Some(doc.end_in(0, 3)));
    doc.lift();
    assert_eq!(doc.selected_text().as_deref(), Some("op"));

    // Both endpoints belong to "top", which scrolls off the top of the list.
    doc.begin_frame();
    doc.register("middle".to_owned(), ());
    doc.register("bottom".to_owned(), ());
    assert!(!doc.has_selection());
    assert_eq!(doc.selected_text(), None);

    // Scrolling back brings "top" into view again with its selection intact.
    doc.begin_frame();
    doc.register("top".to_owned(), ());
    doc.register("middle".to_owned(), ());
    assert!(doc.has_selection());
    assert_eq!(doc.selected_text().as_deref(), Some("op"));
}

#[test]
fn floor_boundary_and_double_click_snap_mid_codepoint_offsets_safely() {
    let text = "並行 🦀 caf\u{65}\u{301}";
    for raw in 0..=text.len() + 5 {
        let b = floor_boundary(text, raw);
        assert!(text.is_char_boundary(b));
    }
    let mut doc = Document::<()>::default();
    doc.register(text.to_owned(), ());
    // Byte 1 sits inside the 3-byte '並' (0..3); double-clicking there
    // selects the full CJK word "並行" (0..6).
    doc.pick_word(doc.end_in(0, 1));
    assert_eq!(doc.selected_text().as_deref(), Some("並行"));
    // Clicking on the 4-byte crab emoji selects that single grapheme.
    let crab = text.find('🦀').unwrap();
    doc.pick_word(doc.end_in(0, crab + 2));
    assert_eq!(doc.selected_text().as_deref(), Some("🦀"));
}
