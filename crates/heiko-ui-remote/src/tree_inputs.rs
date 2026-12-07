//! The editors of plugins' tree inputs (ADR 0045). A draft is the
//! interface's state; the editor only edits it. Each edit goes back as
//! the draft, and a draft changed on another interface replaces what
//! the editor shows once this one's own edits have come back.
//!
//! What an editor does with a draw or an edit is decided by a
//! [`DraftEditorMachine`], which knows nothing of the toolkit: it answers
//! with [`DraftEffect`]s, which the editor's `TextInput` carries out.

use std::{
    cell::RefCell,
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{App, AppContext as _, Entity};
use heiko_ui_kit::input::{InputEvent, TextInput};
use heiko_ui_tree::{InputSpec, OnSubmit};
use serde_json::Value;
use statig::{
    Outcome::{self, Handled, Transition},
    blocking::{InitializedStateMachine, IntoStateMachineExt as _},
    state_machine,
};

use crate::{plugins::Asker, tree_widgets::LruMap};

/// Maximum number of live plugin input editors retained per window.
const MAX_EDITORS: usize = 128;

/// Maximum number of unacknowledged sent drafts queued per editor.
const MAX_SENT: usize = 32;

/// How long an unacknowledged local draft blocks incoming remote updates
/// before expiring (so a dropped or rejected edit never wedges the editor).
const SENT_TIMEOUT: Duration = Duration::from_secs(5);

/// What the editor is to do after a draw or an edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftEffect {
    /// Show this text in place of what the editor shows.
    ReplaceInputText(String),
    /// Send this as the draft: none once the editor is emptied.
    EmitUiDraft(Option<String>),
    /// Take the keys.
    RequestFocus,
}

/// What an editor's draft is told.
enum DraftInput<'a> {
    /// The tree drew the input again, with this draft and focus number.
    Drawn {
        draft: &'a str,
        focus: Option<u64>,
        now: Instant,
    },
    /// The editor's text became this.
    Edited { text: &'a str, now: Instant },
}

/// What every state of a draft knows.
struct Draft {
    /// What the editor showed last: an edit is a change from it.
    shown: String,
    /// The focus number it last took the keys for.
    focused: Option<u64>,
}

#[state_machine(
    initial = "DraftState::synced()",
    state(name = "DraftState", derive(Debug, Clone, PartialEq, Eq)),
    superstate(name = "DraftSuperstate")
)]
impl Draft {
    /// Every edit it sent came back (or expired): a draft changed
    /// elsewhere is shown at once.
    #[state]
    fn synced(
        &mut self,
        context: &mut Vec<DraftEffect>,
        event: &DraftInput<'_>,
    ) -> Outcome<DraftState> {
        match *event {
            DraftInput::Drawn { draft, focus, .. } => {
                self.follow_focus(focus, context);
                self.show(draft, context);
                Handled
            }
            DraftInput::Edited { text, now } => {
                if !self.send(text, context) {
                    return Handled;
                }
                Transition(DraftState::awaiting_echo(VecDeque::from([(
                    text.to_owned(),
                    now,
                )])))
            }
        }
    }

    /// Some of its edits have not come back yet, oldest first, each with
    /// when it was sent: the drafts drawn meanwhile are its own, late.
    #[state]
    fn awaiting_echo(
        &mut self,
        sent: &mut VecDeque<(String, Instant)>,
        context: &mut Vec<DraftEffect>,
        event: &DraftInput<'_>,
    ) -> Outcome<DraftState> {
        match *event {
            DraftInput::Drawn { draft, focus, now } => {
                self.follow_focus(focus, context);
                sent.retain(|(_, at)| {
                    now.saturating_duration_since(*at) < SENT_TIMEOUT
                });
                match sent.iter().position(|(text, _)| text == draft) {
                    // Its own edits came back, up to this one.
                    Some(at) => {
                        sent.drain(..=at);
                    }
                    // Changed elsewhere, once its own are all back.
                    None if sent.is_empty() => self.show(draft, context),
                    None => {}
                }
                if sent.is_empty() {
                    Transition(DraftState::synced())
                } else {
                    Handled
                }
            }
            DraftInput::Edited { text, now } => {
                if self.send(text, context) {
                    while sent.len() >= MAX_SENT {
                        sent.pop_front();
                    }
                    sent.push_back((text.to_owned(), now));
                }
                Handled
            }
        }
    }

    /// A secret: only ever what this editor holds. Nothing is sent, and
    /// no draft from elsewhere replaces it.
    #[state]
    fn secret_local(
        &mut self,
        context: &mut Vec<DraftEffect>,
        event: &DraftInput<'_>,
    ) -> Outcome<DraftState> {
        match *event {
            DraftInput::Drawn { focus, .. } => {
                self.follow_focus(focus, context);
            }
            DraftInput::Edited { text, .. } => text.clone_into(&mut self.shown),
        }
        Handled
    }
}

impl Draft {
    /// Takes the keys for a new focus number.
    fn follow_focus(
        &mut self,
        focus: Option<u64>,
        effects: &mut Vec<DraftEffect>,
    ) {
        if focus.is_some() && focus != self.focused {
            effects.push(DraftEffect::RequestFocus);
        }
        self.focused = focus;
    }

    /// Shows `draft` when it is not what the editor shows.
    fn show(&mut self, draft: &str, effects: &mut Vec<DraftEffect>) {
        if self.shown != draft {
            draft.clone_into(&mut self.shown);
            effects.push(DraftEffect::ReplaceInputText(draft.to_owned()));
        }
    }

    /// Sends `text` as the draft when it is an edit, not the editor
    /// showing what it was told to; says whether it was.
    fn send(&mut self, text: &str, effects: &mut Vec<DraftEffect>) -> bool {
        if self.shown == text {
            return false;
        }
        text.clone_into(&mut self.shown);
        effects.push(DraftEffect::EmitUiDraft(
            (!text.is_empty()).then(|| text.to_owned()),
        ));
        true
    }
}

/// One input's draft, apart from the toolkit: what the editor shows,
/// which of its edits have not come back, and the focus number it took
/// the keys for. Times are passed in, so it is driven without a clock.
pub struct DraftEditorMachine(InitializedStateMachine<Draft>);

impl DraftEditorMachine {
    /// An editor opened on `draft`: a secret's stays local. It takes the
    /// keys at once when drawn with a focus number.
    pub fn open(
        draft: String,
        secret: bool,
        focus: Option<u64>,
    ) -> (Self, Vec<DraftEffect>) {
        let mut machine = Draft {
            shown: draft,
            focused: focus,
        }
        .uninitialized_state_machine();
        if secret {
            *machine.state_mut() = DraftState::secret_local();
        }
        let mut effects = Vec::new();
        let machine = machine.init_with_context(&mut effects);
        if focus.is_some() {
            effects.push(DraftEffect::RequestFocus);
        }
        (Self(machine), effects)
    }

    /// The tree drew the input again with `draft` and `focus`, at `now`.
    pub fn drawn(
        &mut self,
        draft: &str,
        focus: Option<u64>,
        now: Instant,
    ) -> Vec<DraftEffect> {
        self.tell(&DraftInput::Drawn { draft, focus, now })
    }

    /// The editor's text became `text`, at `now`.
    pub fn edited(&mut self, text: &str, now: Instant) -> Vec<DraftEffect> {
        self.tell(&DraftInput::Edited { text, now })
    }

    fn tell(&mut self, input: &DraftInput<'_>) -> Vec<DraftEffect> {
        let mut effects = Vec::new();
        self.0.handle_with_context(input, &mut effects);
        effects
    }

    /// What the editor shows.
    pub fn shown(&self) -> &str {
        &self.0.inner().shown
    }

    #[cfg(test)]
    fn state(&self) -> &DraftState {
        self.0.state()
    }

    /// How many sent edits have not come back.
    #[cfg(test)]
    fn unacknowledged(&self) -> usize {
        match self.0.state() {
            DraftState::AwaitingEcho { sent } => sent.len(),
            DraftState::Synced {} | DraftState::SecretLocal {} => 0,
        }
    }
}

/// One input's editor, and what it knows of its draft.
struct Editor {
    input: Entity<TextInput>,
    draft: DraftEditorMachine,
    /// What its Enter does, as the tree drew it last.
    on_submit: Option<OnSubmit>,
    /// Dropped automatically when this editor is evicted.
    _subscriptions: [gpui::Subscription; 2],
}

/// Every input's editor in one window, by plugin and key.
pub struct TreeInputs {
    editors: LruMap<Editor>,
}

impl Default for TreeInputs {
    fn default() -> Self {
        Self {
            editors: LruMap::new(MAX_EDITORS),
        }
    }
}

/// The editor of `spec`'s input for `plugin`, made the first time from
/// its draft.
pub fn editor(
    inputs: &Rc<RefCell<TreeInputs>>,
    handle: &Asker,
    spec: InputSpec,
    cx: &mut App,
) -> Entity<TextInput> {
    let id = format!("{}\u{0}{}", handle.plugin(), spec.key);
    let found = {
        let mut all = inputs.borrow_mut();
        all.editors.get_touch(&id).map(|editor| {
            editor.on_submit = spec.on_submit.clone();
            let effects =
                editor.draft.drawn(&spec.draft, spec.focus, Instant::now());
            (editor.input.clone(), effects)
        })
    };
    let key = spec.key.clone();
    let (input, effects) = match found {
        Some(found) => found,
        None => make(inputs, handle, &id, spec, cx),
    };
    carry_out(&input, handle, &key, effects, cx);
    input
}

/// Carries out what `input`'s draft answered.
fn carry_out(
    input: &Entity<TextInput>,
    handle: &Asker,
    key: &str,
    effects: Vec<DraftEffect>,
    cx: &mut App,
) {
    for effect in effects {
        match effect {
            DraftEffect::ReplaceInputText(text) => {
                input.update(cx, |input, cx| input.set_text(text, cx));
            }
            DraftEffect::EmitUiDraft(text) => {
                handle.set_ui(key.to_owned(), text.map(Value::String), cx);
            }
            DraftEffect::RequestFocus => {
                use gpui::Focusable as _;
                let focus = input.read(cx).focus_handle(cx);
                handle.focus(&focus, cx);
            }
        }
    }
}

/// Makes the editor `id`, showing `spec`'s draft, that sends its edits
/// as the draft and carries out its Enter; with what it does first.
fn make(
    inputs: &Rc<RefCell<TreeInputs>>,
    handle: &Asker,
    id: &str,
    spec: InputSpec,
    cx: &mut App,
) -> (Entity<TextInput>, Vec<DraftEffect>) {
    let InputSpec {
        key,
        draft,
        placeholder,
        multiline,
        keep,
        secret,
        focus,
        on_submit,
    } = spec;
    let input = cx.new(|cx| {
        let mut input = TextInput::new(placeholder, cx);
        if multiline {
            input = input.multiline();
        }
        if keep {
            input = input.keep_on_submit();
        }
        if secret {
            input = input.masked();
        }
        input.set_text(draft.clone(), cx);
        input
    });
    let observe = {
        let (inputs, handle, id) =
            (Rc::downgrade(inputs), handle.clone(), id.to_owned());
        cx.observe(&input, move |input, cx| {
            let Some(inputs) = inputs.upgrade() else {
                return;
            };
            let text = input.read(cx).text().to_owned();
            let effects = {
                let mut all = inputs.borrow_mut();
                let Some(editor) = all.editors.get_mut_untouched(&id) else {
                    return;
                };
                editor.draft.edited(&text, Instant::now())
            };
            carry_out(&input, &handle, &key, effects, cx);
        })
    };
    let subscribe = {
        let (inputs, id) = (Rc::downgrade(inputs), id.to_owned());
        cx.subscribe(&input, move |_, event: &InputEvent, cx| {
            let Some(inputs) = inputs.upgrade() else {
                return;
            };
            let InputEvent::Submit(text) = event;
            let on_submit = inputs
                .borrow()
                .editors
                .get(&id)
                .and_then(|editor| editor.on_submit.clone());
            if let Some(on_submit) = on_submit {
                on_submit(text.clone(), cx);
            }
        })
    };
    let (draft, effects) = DraftEditorMachine::open(draft, secret, focus);
    inputs.borrow_mut().editors.insert(
        id.to_owned(),
        Editor {
            input: input.clone(),
            draft,
            on_submit,
            _subscriptions: [observe, subscribe],
        },
    );
    (input, effects)
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_ui_plugin::Request;
    use serde_json::json;

    use super::*;
    use crate::plugins::Ask;

    fn spec(draft: &str) -> InputSpec {
        InputSpec {
            key: "note.draft".into(),
            draft: draft.into(),
            placeholder: String::new(),
            multiline: false,
            keep: false,
            secret: false,
            focus: None,
            on_submit: None,
        }
    }

    fn emit(text: &str) -> DraftEffect {
        DraftEffect::EmitUiDraft(Some(text.to_owned()))
    }

    fn replace(text: &str) -> DraftEffect {
        DraftEffect::ReplaceInputText(text.to_owned())
    }

    /// A secret's editor sends nothing as its draft: what is typed in it
    /// stays in this window, and no draft from elsewhere replaces it.
    #[gpui::test]
    fn a_secret_stays_in_its_editor(cx: &mut gpui::TestAppContext) {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let handle = Asker::new(
            "p",
            Rc::new(move |_, ask, _: &mut App| {
                if let Ask::Plugin(request) = ask {
                    seen.borrow_mut().push(request)
                }
            }),
        );
        let inputs = Rc::new(RefCell::new(TreeInputs::default()));
        let secret = |draft: &str| InputSpec {
            secret: true,
            ..spec(draft)
        };
        let input = cx.update(|cx| editor(&inputs, &handle, secret(""), cx));
        input.update(cx, |input, cx| input.set_text("hunter2", cx));
        cx.run_until_parked();
        assert!(sent.borrow().is_empty(), "{:?}", sent.borrow());
        cx.update(|cx| editor(&inputs, &handle, secret("elsewhere"), cx));
        assert_eq!(
            input.read_with(cx, |input, _| input.text().to_owned()),
            "hunter2"
        );
    }

    /// An editor shows its draft, sends each edit back as the draft,
    /// keeps its own edits while the state has not come back with them,
    /// and shows a draft changed elsewhere once it has, without sending
    /// that change back.
    #[gpui::test]
    fn an_editor_follows_its_draft(cx: &mut gpui::TestAppContext) {
        let sent = Rc::new(RefCell::new(Vec::new()));
        let seen = sent.clone();
        let handle = Asker::new(
            "p",
            Rc::new(move |_, ask, _: &mut App| {
                if let Ask::Plugin(request) = ask {
                    seen.borrow_mut().push(request)
                }
            }),
        );
        let inputs = Rc::new(RefCell::new(TreeInputs::default()));
        let text = |input: &Entity<TextInput>,
                    cx: &mut gpui::TestAppContext| {
            input.read_with(cx, |input, _| input.text().to_owned())
        };

        let input = cx.update(|cx| editor(&inputs, &handle, spec("hi"), cx));
        assert_eq!(text(&input, cx), "hi");
        input.update(cx, |input, cx| input.set_text("hi!", cx));
        cx.run_until_parked();
        assert_eq!(
            *sent.borrow(),
            [Request::Ui {
                key: "note.draft".into(),
                value: Some(json!("hi!")),
            }]
        );

        // Drawn before the state came back with the edit: it stays.
        cx.update(|cx| editor(&inputs, &handle, spec("hi"), cx));
        assert_eq!(text(&input, cx), "hi!");
        // The state comes back with it, then another interface changes it.
        cx.update(|cx| editor(&inputs, &handle, spec("hi!"), cx));
        cx.update(|cx| editor(&inputs, &handle, spec("elsewhere"), cx));
        assert_eq!(text(&input, cx), "elsewhere");
        cx.run_until_parked();
        assert_eq!(sent.borrow().len(), 1);

        // Emptied, it forgets the draft.
        input.update(cx, |input, cx| input.set_text("", cx));
        cx.run_until_parked();
        assert_eq!(
            sent.borrow().last(),
            Some(&Request::Ui {
                key: "note.draft".into(),
                value: None,
            })
        );
    }

    /// An editor opened with a focus number takes the keys at once; one
    /// without does not; a secret opens local.
    #[test]
    fn an_editor_opens_on_its_draft() {
        let (draft, effects) =
            DraftEditorMachine::open("hi".into(), false, None);
        assert_eq!(effects, []);
        assert_eq!(draft.shown(), "hi");
        assert_eq!(draft.state(), &DraftState::Synced {});
        let (draft, effects) =
            DraftEditorMachine::open("".into(), true, Some(3));
        assert_eq!(effects, [DraftEffect::RequestFocus]);
        assert_eq!(draft.state(), &DraftState::SecretLocal {});
    }

    /// An echo that comes back out of order acknowledges every edit sent
    /// before it, and a stale echo of an older edit replaces nothing.
    #[test]
    fn an_out_of_order_echo_acknowledges_the_edits_before_it() {
        let t0 = Instant::now();
        let (mut draft, _) =
            DraftEditorMachine::open(String::new(), false, None);
        assert_eq!(draft.edited("a", t0), [emit("a")]);
        assert_eq!(draft.edited("ab", t0), [emit("ab")]);
        assert_eq!(draft.edited("abc", t0), [emit("abc")]);
        assert_eq!(draft.drawn("ab", None, t0), []);
        assert_eq!(draft.unacknowledged(), 1);
        // The older echo, late: its own, already acknowledged, and still
        // waiting on "abc": nothing replaces what it shows.
        assert_eq!(draft.drawn("a", None, t0), []);
        assert_eq!(draft.shown(), "abc");
        assert_eq!(draft.drawn("abc", None, t0), []);
        assert_eq!(draft.state(), &DraftState::Synced {});
    }

    /// An edit whose echo was dropped blocks drafts from elsewhere only
    /// until [`SENT_TIMEOUT`]; then the next draw shows them.
    #[test]
    fn a_dropped_echo_expires_after_the_timeout() {
        let t0 = Instant::now();
        let (mut draft, _) =
            DraftEditorMachine::open(String::new(), false, None);
        draft.edited("mine", t0);
        let just_before = t0 + SENT_TIMEOUT - Duration::from_millis(1);
        assert_eq!(draft.drawn("theirs", None, just_before), []);
        assert_eq!(draft.shown(), "mine");
        assert_eq!(
            draft.drawn("theirs", None, t0 + SENT_TIMEOUT),
            [replace("theirs")]
        );
        assert_eq!(draft.state(), &DraftState::Synced {});
    }

    /// At most [`MAX_SENT`] edits wait for their echo: the oldest go.
    #[test]
    fn the_edits_waiting_for_their_echo_are_bounded() {
        let t0 = Instant::now();
        let (mut draft, _) =
            DraftEditorMachine::open(String::new(), false, None);
        for n in 0..(MAX_SENT + 5) {
            draft.edited(&n.to_string(), t0);
        }
        assert_eq!(draft.unacknowledged(), MAX_SENT);
        // The first edits fell out: their echo is a draft from elsewhere,
        // which waits for the rest.
        assert_eq!(draft.drawn("0", None, t0), []);
        assert_eq!(draft.unacknowledged(), MAX_SENT);
    }

    /// Emptying the editor sends no draft at all, not an empty one; the
    /// editor showing what it was told to sends nothing.
    #[test]
    fn an_emptied_editor_sends_no_draft() {
        let t0 = Instant::now();
        let (mut draft, _) = DraftEditorMachine::open("x".into(), false, None);
        assert_eq!(draft.edited("", t0), [DraftEffect::EmitUiDraft(None)]);
        assert_eq!(draft.edited("", t0), []);
        assert_eq!(draft.drawn("", None, t0), []);
        assert_eq!(draft.drawn("y", None, t0), [replace("y")]);
        // The editor showing "y" is no edit.
        assert_eq!(draft.edited("y", t0), []);
    }

    /// The keys are taken for each new focus number, and only then.
    #[test]
    fn a_new_focus_number_takes_the_keys() {
        let t0 = Instant::now();
        let (mut draft, _) =
            DraftEditorMachine::open("".into(), false, Some(1));
        assert_eq!(draft.drawn("", Some(1), t0), []);
        assert_eq!(draft.drawn("", Some(2), t0), [DraftEffect::RequestFocus]);
        assert_eq!(draft.drawn("", None, t0), []);
        assert_eq!(draft.drawn("", Some(2), t0), [DraftEffect::RequestFocus]);
    }

    /// The texts edits and drafts are drawn from: few, so echoes,
    /// repeats and collisions between edits and drafts are common.
    fn texts() -> Vec<&'static str> {
        vec!["", "a", "ab", "abc", "b", "x", "xy"]
    }

    /// The reference: the draft protocol written plainly over a list,
    /// next to the machine, which an editor's `TextInput` would follow.
    struct DraftModel {
        machine: DraftEditorMachine,
        /// What the editor's `TextInput` shows, moved only by effects and
        /// the person's edits.
        input: String,
        secret: bool,
        start: Instant,
        clock: Duration,
        shown: String,
        sent: VecDeque<(String, Duration)>,
        focused: Option<u64>,
        /// Every draft sent, so echoes come back late, twice, or never.
        history: Vec<String>,
    }

    impl DraftModel {
        fn new(draft: &str, secret: bool, focus: Option<u64>) -> Self {
            let (machine, effects) =
                DraftEditorMachine::open(draft.to_owned(), secret, focus);
            assert_eq!(
                effects,
                focus
                    .map(|_| DraftEffect::RequestFocus)
                    .into_iter()
                    .collect::<Vec<_>>()
            );
            Self {
                machine,
                input: draft.to_owned(),
                secret,
                start: Instant::now(),
                clock: Duration::ZERO,
                shown: draft.to_owned(),
                sent: VecDeque::new(),
                focused: focus,
                history: Vec::new(),
            }
        }

        fn now(&self) -> Instant {
            self.start + self.clock
        }

        fn apply(&mut self, effects: &[DraftEffect]) {
            for effect in effects {
                if let DraftEffect::ReplaceInputText(text) = effect {
                    self.input.clone_from(text);
                }
            }
        }

        /// The tree draws `draft` with `focus`: what the reference says
        /// the editor does, against what the machine answers.
        fn draw(&mut self, draft: &str, focus: Option<u64>) {
            let mut expected = Vec::new();
            if focus.is_some() && focus != self.focused {
                expected.push(DraftEffect::RequestFocus);
            }
            self.focused = focus;
            if !self.secret {
                let clock = self.clock;
                self.sent.retain(|(_, at)| clock - *at < SENT_TIMEOUT);
                if let Some(at) = self.sent.iter().position(|(s, _)| s == draft)
                {
                    self.sent.drain(..=at);
                } else if self.sent.is_empty() && self.shown != draft {
                    self.shown = draft.to_owned();
                    expected.push(replace(draft));
                }
            }
            let effects = self.machine.drawn(draft, focus, self.now());
            assert_eq!(effects, expected, "drawing {draft:?}");
            self.apply(&effects);
        }
    }

    #[hegel::state_machine]
    impl DraftModel {
        /// The person types: the editor's text becomes one of the texts.
        #[rule(weight = 3)]
        fn edit(&mut self, tc: TestCase) {
            let text: &str = tc.draw(gs::sampled_from(texts()));
            let mut expected = Vec::new();
            if text != self.shown {
                self.shown = text.to_owned();
                if !self.secret {
                    while self.sent.len() >= MAX_SENT {
                        self.sent.pop_front();
                    }
                    self.sent.push_back((text.to_owned(), self.clock));
                    self.history.push(text.to_owned());
                    expected.push(DraftEffect::EmitUiDraft(
                        (!text.is_empty()).then(|| text.to_owned()),
                    ));
                }
            }
            self.input = text.to_owned();
            let effects = self.machine.edited(text, self.now());
            assert_eq!(effects, expected, "editing to {text:?}");
            self.apply(&effects);
        }

        /// The state comes back with one of the drafts sent: in order,
        /// late, twice, or after a newer one.
        #[rule(weight = 3)]
        fn echo(&mut self, tc: TestCase) {
            // Before anything was sent, an echo is any draft at all.
            let sent = if self.history.is_empty() {
                texts().into_iter().map(str::to_owned).collect()
            } else {
                self.history.clone()
            };
            let draft = tc.draw(gs::sampled_from(sent));
            let focus = self.focused;
            self.draw(&draft, focus);
        }

        /// Another interface changed the draft, or the tree drew the
        /// input again with a new focus number.
        #[rule(weight = 2)]
        fn draw_from_elsewhere(&mut self, tc: TestCase) {
            let draft: &str = tc.draw(gs::sampled_from(texts()));
            let focus =
                tc.draw(gs::optional(gs::integers::<u64>().max_value(3)));
            self.draw(draft, focus);
        }

        /// Time goes by: sometimes past the timeout.
        #[rule]
        fn wait(&mut self, tc: TestCase) {
            let millis = tc.draw(gs::integers::<u64>().max_value(7_000));
            self.clock += Duration::from_millis(millis);
        }

        /// The machine agrees with the reference on what it shows and
        /// waits for, and the editor's text is what the machine shows.
        #[invariant]
        fn agrees_with_the_reference(&self, _tc: TestCase) {
            assert_eq!(self.machine.shown(), self.shown);
            assert_eq!(self.input, self.shown, "the input follows the draft");
            assert!(self.sent.len() <= MAX_SENT);
            assert_eq!(self.machine.unacknowledged(), self.sent.len());
            let state = self.machine.state();
            if self.secret {
                assert_eq!(state, &DraftState::SecretLocal {});
            } else if self.sent.is_empty() {
                assert_eq!(state, &DraftState::Synced {});
            } else {
                assert!(matches!(state, DraftState::AwaitingEcho { .. }));
            }
        }
    }

    /// Edits, echoes delayed, dropped, repeated or out of order, drafts
    /// from elsewhere, focus numbers and time: the machine does what the
    /// plain protocol does, a secret never leaves the editor, and what
    /// the editor shows is what the machine shows.
    #[hegel::test(test_cases = 300)]
    fn the_draft_machine_follows_the_protocol(tc: TestCase) {
        let draft: &str = tc.draw(gs::sampled_from(texts()));
        let secret = tc.draw(gs::booleans());
        let focus = tc.draw(gs::optional(gs::integers::<u64>().max_value(3)));
        hegel::stateful::machine(DraftModel::new(draft, secret, focus))
            .steps(60)
            .run(tc);
    }
}
