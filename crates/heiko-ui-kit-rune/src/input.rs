//! Flat-printed text inputs and multiline composers over [`rune_kit`].
//!
//! Wraps [`rune_kit::TextInput`] and [`rune_kit::TextArea`] (backed by
//! [`rune::TextEdit`]) with Heiko's flat-printed tokens, supporting
//! placeholders, multiline auto-grow, masked/secret fields, monospace mode,
//! `on_edit`, `on_change`, and `on_submit`.

use rune::{El, TextEdit, Tx};
use rune_kit::{Kit, State, TextArea, TextInput};

use crate::theme::{Theme, Type, control, kit_from_theme, text_style};

/// Single-line text field builder styled with Heiko's flat-printed design tokens.
pub struct FieldInput {
    inner: TextInput,
}

impl FieldInput {
    /// Creates a new single-line input bound to `edit`.
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            inner: TextInput::new(edit).width(None).height(control::LARGE),
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.placeholder(text);
        self
    }

    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.label(text);
        self
    }

    /// Masks input for secrets / API keys.
    pub fn secret(mut self) -> Self {
        self.inner = self.inner.secure();
        self
    }

    /// Alias for [`Self::secret`].
    pub fn masked(self) -> Self {
        self.secret()
    }

    /// Switches the field to monospace without ligatures.
    pub fn mono(mut self) -> Self {
        self.inner = self.inner.text_style(text_style(Type::SMALL.mono()));
        self
    }

    /// Drops the outer box border so the field can sit inside a custom shell.
    pub fn plain(mut self) -> Self {
        self.inner = self.inner.plain();
        self
    }

    pub fn read_only(mut self, on: bool) -> Self {
        self.inner = self.inner.read_only(on);
        self
    }

    pub fn disabled(mut self, on: bool) -> Self {
        if on {
            self.inner = self.inner.state(State::Disabled);
        }
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        self.inner = self.inner.on_edit(f);
        self
    }

    pub fn on_change<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.inner = self.inner.on_change(f);
        self
    }

    pub fn on_submit<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.inner = self.inner.on_submit(f);
        self
    }

    /// Builds the field using a pre-constructed [`Kit`].
    pub fn build_with_kit(self, kit: &Kit) -> El {
        self.inner.build(kit)
    }

    /// Builds the field using `t`.
    pub fn build(self, t: &Theme) -> El {
        let kit = kit_from_theme(t);
        self.inner.build(&kit)
    }
}

/// Multiline text composer builder over [`rune_kit::TextArea`].
pub struct ComposerInput {
    inner: TextArea,
}

impl ComposerInput {
    /// Creates a new multiline composer bound to `edit` (auto-growing from 2 to 8 rows).
    pub fn new(edit: &TextEdit) -> Self {
        Self {
            inner: TextArea::new(edit).width(None).auto_grow(2, 8),
        }
    }

    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.placeholder(text);
        self
    }

    pub fn label(mut self, text: impl Into<String>) -> Self {
        self.inner = self.inner.label(text);
        self
    }

    pub fn rows(mut self, rows: usize) -> Self {
        self.inner = self.inner.rows(rows);
        self
    }

    pub fn auto_grow(mut self, min_rows: usize, max_rows: usize) -> Self {
        self.inner = self.inner.auto_grow(min_rows, max_rows);
        self
    }

    pub fn max_height(mut self, points: f32) -> Self {
        self.inner = self.inner.max_height(points);
        self
    }

    /// Drops the outer box border when embedded inside [`crate::pieces::composer_shell`].
    pub fn plain(mut self) -> Self {
        self.inner = self.inner.plain();
        self
    }

    pub fn secret(mut self) -> Self {
        self.inner = self.inner.secure();
        self
    }

    pub fn read_only(mut self, on: bool) -> Self {
        self.inner = self.inner.read_only(on);
        self
    }

    pub fn return_inserts_newline(mut self, on: bool) -> Self {
        self.inner = self.inner.return_inserts_newline(on);
        self
    }

    pub fn on_edit<S: 'static>(
        mut self,
        f: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    ) -> Self {
        self.inner = self.inner.on_edit(f);
        self
    }

    pub fn on_change<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.inner = self.inner.on_change(f);
        self
    }

    pub fn on_submit<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.inner = self.inner.on_submit(f);
        self
    }

    /// Builds the composer using a pre-constructed [`Kit`].
    pub fn build_with_kit(self, kit: &Kit) -> El {
        self.inner.build(kit)
    }

    /// Builds the composer using `t`.
    pub fn build(self, t: &Theme) -> El {
        let kit = kit_from_theme(t);
        self.inner.build(&kit)
    }
}
