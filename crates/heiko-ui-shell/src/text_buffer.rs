//! Toolkit-neutral text edit buffer abstraction.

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
