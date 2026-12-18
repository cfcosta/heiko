//! Thin Rune adapter implementing [`heiko_ui_shell::EditBuffer`] for [`rune::TextEdit`].

use std::ops::{Deref, DerefMut};

pub use heiko_ui_shell::{EditBuffer, TextBuffer};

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
