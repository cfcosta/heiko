//! Toolkit-neutral text edit buffer abstraction and Rune adapter.

use std::ops::{Deref, DerefMut};

/// Toolkit-agnostic interface for live text edit buffers owned by shell state.
pub trait EditBuffer: Clone + Default + std::fmt::Debug {
    fn new(text: impl Into<String>) -> Self;
    fn secure(self) -> Self;
    fn text(&self) -> &str;
    fn clear(&mut self);
    fn replace_text(&mut self, text: impl Into<String>);
    fn amend_text(&mut self, text: String);
    fn clear_history(&mut self);
    fn is_composing(&self) -> bool;

    fn merge_remote_text(&mut self, text: String) {
        self.amend_text(text);
        self.clear_history();
    }
}

/// Pure, toolkit-free text edit buffer used by headless shell state and tests.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextBuffer {
    pub text: String,
    pub secure: bool,
}

impl EditBuffer for TextBuffer {
    fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            secure: false,
        }
    }

    fn secure(mut self) -> Self {
        self.secure = true;
        self
    }

    fn text(&self) -> &str {
        &self.text
    }

    fn clear(&mut self) {
        self.text.clear();
    }

    fn replace_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }

    fn amend_text(&mut self, text: String) {
        self.text = text;
    }

    fn clear_history(&mut self) {}

    fn is_composing(&self) -> bool {
        false
    }
}

/// Thin Rune adapter wrapping [`rune::TextEdit`] with `Deref`/`DerefMut`
/// so Rune `text_input`/`edit_access` widgets borrow `&mut rune::TextEdit`
/// directly without mirror buffers or extra allocations.
#[repr(transparent)]
#[derive(Clone, Debug, Default)]
pub struct RuneEdit(pub rune::TextEdit);

impl From<rune::TextEdit> for RuneEdit {
    fn from(edit: rune::TextEdit) -> Self {
        Self(edit)
    }
}

impl Deref for RuneEdit {
    type Target = rune::TextEdit;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for RuneEdit {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl EditBuffer for RuneEdit {
    fn new(text: impl Into<String>) -> Self {
        Self(rune::TextEdit::new(text))
    }

    fn secure(self) -> Self {
        Self(self.0.secure())
    }

    fn text(&self) -> &str {
        &self.0.text
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn replace_text(&mut self, text: impl Into<String>) {
        self.0.replace_text(text);
    }

    fn amend_text(&mut self, text: String) {
        self.0.amend_text(text);
    }

    fn clear_history(&mut self) {
        self.0.clear_history();
    }

    fn is_composing(&self) -> bool {
        self.0.is_composing()
    }
}
