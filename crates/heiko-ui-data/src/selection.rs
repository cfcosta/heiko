//! Text the person selects and copies across several texts, as in a
//! browser, without a toolkit: the texts drawn in a frame form one
//! [`Document`], a drag runs from one text to another in the order they
//! were drawn, and a double-click takes a word (`heiko_ui_kit::select`
//! draws it with GPUI).
//!
//! A text is known across frames by its [`Key`]: its contents and how
//! many texts with the same contents were drawn before it, so callers
//! name none. A selection only covers what is drawn: one end scrolled
//! out of a list is taken as being before the texts drawn.
//!
//! The pointer's side is a `statig` machine ([`Selecting`]): no
//! selection, being dragged from where the press was, or settled once
//! the press ends.

use std::ops::Range;

use statig::{
    Outcome::{self, Handled, Super, Transition},
    blocking::{IntoStateMachineExt as _, StateMachine},
    state_machine,
};
use unicode_segmentation::UnicodeSegmentation;

/// Where a text is, across frames: a hash of its contents and how many
/// texts with those contents were drawn before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub hash: u64,
    pub nth: usize,
}

/// One end of a selection: a text and a byte offset in it, on one of its
/// character boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct End {
    pub key: Key,
    pub index: usize,
}

/// The hash a text is known by in its [`Key`].
pub fn hash_text(text: &str) -> u64 {
    use std::hash::{Hash as _, Hasher as _};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// What the pointer does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Input<E> {
    /// It presses on `E`: a selection starts there and follows it.
    Press(E),
    /// It picks from one end to the other, a word or a line.
    Pick(E, E),
    /// It presses on nothing selectable.
    Clear,
    /// It moves, pressed, nearest `E`; `None` over a scope that draws
    /// nothing.
    Move(Option<E>),
    /// The press ends.
    Lift,
}

struct Selecting<E>(std::marker::PhantomData<E>);

impl<E> Default for Selecting<E> {
    fn default() -> Self {
        Self(std::marker::PhantomData)
    }
}

#[state_machine(
    initial = "State::none()",
    state(derive(Debug, Clone, Copy, PartialEq))
)]
impl<E: Copy + PartialEq + 'static> Selecting<E> {
    #[state(superstate = "pointer")]
    fn none(event: &Input<E>) -> Outcome<State<E>> {
        match event {
            Input::Move(_) | Input::Lift => Handled,
            _ => Super,
        }
    }

    /// The press goes on: moving the pointer moves `head`.
    #[state(superstate = "pointer")]
    fn dragging(
        anchor: &mut E,
        head: &mut E,
        event: &Input<E>,
    ) -> Outcome<State<E>> {
        match event {
            Input::Move(Some(to)) => {
                *head = *to;
                Handled
            }
            // Over a scope that draws nothing, the head stays.
            Input::Move(None) => Handled,
            Input::Lift => Transition(State::settled(*anchor, *head)),
            _ => Super,
        }
    }

    /// The press ended: the selection stays until the next.
    #[state(superstate = "pointer")]
    fn settled(
        anchor: &mut E,
        head: &mut E,
        event: &Input<E>,
    ) -> Outcome<State<E>> {
        // Its ends are its state's: statig reads them off this handler.
        let _ = (anchor, head);
        match event {
            Input::Move(_) | Input::Lift => Handled,
            _ => Super,
        }
    }

    /// A press starts again, wherever the selection was.
    #[superstate]
    fn pointer(event: &Input<E>) -> Outcome<State<E>> {
        match event {
            Input::Press(at) => Transition(State::dragging(*at, *at)),
            Input::Pick(anchor, head) => {
                Transition(State::settled(*anchor, *head))
            }
            Input::Clear => Transition(State::none()),
            Input::Move(_) | Input::Lift => Handled,
        }
    }
}

/// A selection's ends as the pointer moves them.
struct Selection<E: Copy + PartialEq + 'static>(StateMachine<Selecting<E>>);

impl<E: Copy + PartialEq + 'static> Default for Selection<E> {
    fn default() -> Self {
        Self(Selecting::default().state_machine())
    }
}

impl<E: Copy + PartialEq + 'static> Selection<E> {
    fn take(&mut self, input: Input<E>) {
        self.0.handle(&input);
    }

    /// Its ends, anchor first, when it has any.
    fn ends(&self) -> Option<(E, E)> {
        match self.0.state() {
            State::None {} => None,
            State::Dragging { anchor, head }
            | State::Settled { anchor, head } => Some((*anchor, *head)),
        }
    }

    /// Whether the press goes on.
    fn is_dragging(&self) -> bool {
        matches!(self.0.state(), State::Dragging { .. })
    }
}

/// A text drawn this frame, with what its renderer keeps of it: `laid`,
/// such as its layout and bounds.
#[derive(Debug, Clone)]
pub struct Drawn<L> {
    pub key: Key,
    pub text: String,
    pub laid: L,
}

/// The texts drawn this frame, in order, and the selection across them.
pub struct Document<L> {
    drawn: Vec<Drawn<L>>,
    selection: Selection<End>,
}

impl<L> Default for Document<L> {
    fn default() -> Self {
        Self {
            drawn: Vec::new(),
            selection: Selection::default(),
        }
    }
}

/// Where an end is in a frame's order: its text's place, `-1` for a text
/// not drawn, and its offset there.
type Place = (isize, usize);

impl<L> Document<L> {
    /// Forgets the texts drawn: a new frame draws them again. The
    /// selection stays.
    pub fn begin_frame(&mut self) {
        self.drawn.clear();
    }

    /// Adds `text`, drawn next, and returns its place in the frame.
    pub fn register(&mut self, text: String, laid: L) -> usize {
        let hash = hash_text(&text);
        let nth = self
            .drawn
            .iter()
            .filter(|drawn| drawn.key.hash == hash)
            .count();
        self.drawn.push(Drawn {
            key: Key { hash, nth },
            text,
            laid,
        });
        self.drawn.len() - 1
    }

    /// The texts drawn this frame, in order.
    pub fn drawn(&self) -> &[Drawn<L>] {
        &self.drawn
    }

    /// The end at byte `index` of the `at`th text drawn, moved back to a
    /// character boundary inside it.
    ///
    /// # Panics
    ///
    /// If fewer than `at + 1` texts are drawn.
    pub fn end_in(&self, at: usize, index: usize) -> End {
        let drawn = &self.drawn[at];
        End {
            key: drawn.key,
            index: floor_boundary(&drawn.text, index),
        }
    }

    /// A press at `end`: a selection starts there and follows the
    /// pointer.
    pub fn press(&mut self, end: End) {
        self.selection.take(Input::Press(end));
    }

    /// A double-click at `end`: its word is selected ([`word_at`]).
    pub fn pick_word(&mut self, end: End) {
        let word = self.text_of(end.key).map_or(end.index..end.index, |text| {
            word_at(text, floor_boundary(text, end.index))
        });
        self.pick(end.key, word);
    }

    /// A triple-click at `end`: all its text is selected.
    pub fn pick_text(&mut self, end: End) {
        let all = self
            .text_of(end.key)
            .map_or(end.index..end.index, |text| 0..text.len());
        self.pick(end.key, all);
    }

    fn pick(&mut self, key: Key, range: Range<usize>) {
        self.selection.take(Input::Pick(
            End {
                key,
                index: range.start,
            },
            End {
                key,
                index: range.end,
            },
        ));
    }

    /// A press on nothing selectable: the selection goes.
    pub fn clear(&mut self) {
        self.selection.take(Input::Clear);
    }

    /// The pointer moves, pressed, nearest `to`; `None` where nothing is
    /// drawn. Only a drag follows it.
    pub fn drag(&mut self, to: Option<End>) {
        self.selection.take(Input::Move(to));
    }

    /// The press ends: the selection settles.
    pub fn lift(&mut self) {
        self.selection.take(Input::Lift);
    }

    /// Whether a press goes on.
    pub fn is_dragging(&self) -> bool {
        self.selection.is_dragging()
    }

    /// The selection's ends, anchor first, when it has any.
    pub fn ends(&self) -> Option<(End, End)> {
        self.selection.ends()
    }

    /// Whether the selection's ends sit at different places in this
    /// frame.
    pub fn has_selection(&self) -> bool {
        self.ordered().is_some()
    }

    fn text_of(&self, key: Key) -> Option<&str> {
        self.drawn
            .iter()
            .find(|drawn| drawn.key == key)
            .map(|drawn| drawn.text.as_str())
    }

    /// Where `end` is in this frame's order. A text not drawn is taken
    /// as before every drawn one.
    fn place(&self, end: End) -> Place {
        match self.drawn.iter().position(|drawn| drawn.key == end.key) {
            Some(at) => (at as isize, end.index),
            None => (-1, 0),
        }
    }

    /// The selection, in order, when it selects anything.
    fn ordered(&self) -> Option<(Place, Place)> {
        let (anchor, head) = self.selection.ends()?;
        let (a, b) = (self.place(anchor), self.place(head));
        let (start, end) = if a <= b { (a, b) } else { (b, a) };
        (start != end).then_some((start, end))
    }

    /// The bytes of the `at`th drawn text that are selected, always on
    /// character boundaries of that text.
    pub fn range_of(&self, at: usize) -> Option<Range<usize>> {
        let ((start_at, start), (end_at, end)) = self.ordered()?;
        let text = &self.drawn.get(at)?.text;
        let len = text.len();
        let at = at as isize;
        if at < start_at || at > end_at {
            return None;
        }
        let from = if at == start_at {
            floor_boundary(text, start)
        } else {
            0
        };
        let to = if at == end_at {
            floor_boundary(text, end)
        } else {
            len
        };
        (from < to).then_some(from..to)
    }

    /// What is selected, as text: the selected part of each text, a line
    /// apart.
    pub fn selected_text(&self) -> Option<String> {
        let parts: Vec<&str> = (0..self.drawn.len())
            .filter_map(|at| self.drawn[at].text.get(self.range_of(at)?))
            .collect();
        (!parts.is_empty()).then(|| parts.join("\n"))
    }
}

/// `index`, moved back to a character boundary of `text`.
pub fn floor_boundary(text: &str, index: usize) -> usize {
    let mut index = index.min(text.len());
    while !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// The word around `index` in `text`: a run of graphemes that begin
/// with a letter, digit or underscore, else the one grapheme there, so
/// an accent or a joined emoji goes with what it is part of.
pub fn word_at(text: &str, index: usize) -> Range<usize> {
    let is_word = |grapheme: &str| {
        grapheme
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
    };
    let Some((at, here)) = text
        .grapheme_indices(true)
        .find(|(at, grapheme)| index < at + grapheme.len())
    else {
        return text.len()..text.len();
    };
    if !is_word(here) {
        return at..at + here.len();
    }
    let start = text[..at]
        .grapheme_indices(true)
        .rev()
        .take_while(|(_, grapheme)| is_word(grapheme))
        .last()
        .map_or(at, |(start, _)| start);
    let end = text[at..]
        .grapheme_indices(true)
        .find(|(_, grapheme)| !is_word(grapheme))
        .map_or(text.len(), |(end, _)| at + end);
    start..end
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    type At = (u8, u8);

    /// A selection under any pointer inputs, in any order (moves with
    /// no press, a lift twice, a press or pick while dragging), against
    /// what each must do.
    struct Pointer {
        selection: Selection<At>,
        /// The ends, and whether the press goes on.
        model: Option<(At, At, bool)>,
    }

    fn at(tc: &TestCase) -> At {
        (
            tc.draw(gs::integers::<u8>().max_value(3)),
            tc.draw(gs::integers::<u8>().max_value(9)),
        )
    }

    #[hegel::state_machine]
    impl Pointer {
        #[rule]
        fn press(&mut self, tc: TestCase) {
            let at = at(&tc);
            self.selection.take(Input::Press(at));
            self.model = Some((at, at, true));
        }

        #[rule]
        fn pick(&mut self, tc: TestCase) {
            let (from, to) = (at(&tc), at(&tc));
            self.selection.take(Input::Pick(from, to));
            self.model = Some((from, to, false));
        }

        #[rule]
        fn clear(&mut self, _tc: TestCase) {
            self.selection.take(Input::Clear);
            self.model = None;
        }

        #[rule(weight = 3)]
        fn moves(&mut self, tc: TestCase) {
            let to = tc.draw(gs::booleans()).then(|| at(&tc));
            let anchor = self.selection.ends().map(|(anchor, _)| anchor);
            self.selection.take(Input::Move(to));
            assert_eq!(
                self.selection.ends().map(|(anchor, _)| anchor),
                anchor,
                "a move moved the anchor"
            );
            if let (Some((_, head, true)), Some(to)) = (&mut self.model, to) {
                *head = to;
            }
        }

        #[rule]
        fn lift(&mut self, _tc: TestCase) {
            let ends = self.selection.ends();
            self.selection.take(Input::Lift);
            assert_eq!(self.selection.ends(), ends, "a lift changed the ends");
            if let Some((_, _, dragging)) = &mut self.model {
                *dragging = false;
            }
        }

        #[invariant(always_run)]
        fn the_selection_is_the_model(&mut self, _tc: TestCase) {
            assert_eq!(
                self.selection.ends(),
                self.model.map(|(anchor, head, _)| (anchor, head))
            );
            assert_eq!(
                self.selection.is_dragging(),
                self.model.is_some_and(|(_, _, dragging)| dragging)
            );
        }
    }

    #[hegel::test(test_cases = 300)]
    fn a_selection_follows_the_pointer(tc: TestCase) {
        hegel::stateful::machine(Pointer {
            selection: Selection::default(),
            model: None,
        })
        .steps(30)
        .run(tc);
    }

    /// The machine's states, compared with `.state()`.
    #[test]
    fn a_press_drags_and_a_lift_settles() {
        let mut selection = Selection::<u8>::default();
        assert_eq!(selection.0.state(), &State::none());
        selection.take(Input::Press(1));
        selection.take(Input::Move(Some(4)));
        assert_eq!(selection.0.state(), &State::dragging(1, 4));
        selection.take(Input::Lift);
        assert_eq!(selection.0.state(), &State::settled(1, 4));
        selection.take(Input::Move(Some(7)));
        assert_eq!(selection.0.state(), &State::settled(1, 4));
        selection.take(Input::Clear);
        assert_eq!(selection.0.state(), &State::none());
    }

    #[test]
    fn a_double_click_takes_the_accent_with_its_letter() {
        assert_eq!(word_at("e\u{301}", 0), 0..3);
    }

    #[test]
    fn a_word_is_letters_digits_and_underscores() {
        let text = "copy the snake_case2 word, é ok";
        let at = text.find("snake").unwrap() + 3;
        assert_eq!(&text[word_at(text, at)], "snake_case2");
        let comma = text.find(',').unwrap();
        assert_eq!(&text[word_at(text, comma)], ",");
        let accent = text.find('é').unwrap();
        assert_eq!(&text[word_at(text, accent + 1)], "é");
        assert_eq!(word_at(text, text.len()), text.len()..text.len());
    }

    /// Repeated texts are told apart by how many came before them, and an
    /// end whose text scrolled away counts as before every drawn text.
    #[test]
    fn a_scrolled_away_end_reads_as_before_the_drawn_texts() {
        let mut doc = Document::<()>::default();
        for text in ["same", "same", "other"] {
            doc.register(text.to_owned(), ());
        }
        assert_eq!(doc.drawn()[0].key.hash, doc.drawn()[1].key.hash);
        assert_ne!(doc.drawn()[0].key, doc.drawn()[1].key);
        doc.press(doc.end_in(1, 2));
        doc.drag(Some(doc.end_in(2, 3)));
        doc.lift();
        assert_eq!(doc.selected_text().as_deref(), Some("me\noth"));
        // The first "same" scrolls away: the second is now the first of
        // its contents, and the anchor's text is not drawn.
        doc.begin_frame();
        doc.register("same".to_owned(), ());
        doc.register("other".to_owned(), ());
        assert_eq!(doc.selected_text().as_deref(), Some("same\noth"));
    }

    #[test]
    fn an_end_inside_a_character_moves_back_to_its_start() {
        let mut doc = Document::<()>::default();
        doc.register("aé".to_owned(), ());
        assert_eq!(doc.end_in(0, 2).index, 1);
        assert_eq!(doc.end_in(0, 99).index, 3);
    }
}
