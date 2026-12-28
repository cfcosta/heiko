//! Native text and caret state is scoped to the exact proposal being edited.

use heiko_ui_kit_rune::theme::Theme;
use rune::{El, TextEdit, edit_access};

use crate::{
    RuneShellState,
    shell::luau_root::{
        plugin_helpers::draw_card_text_input,
        ui_state::review,
    },
    state::PrInput,
};

pub(crate) const TITLE: &str = "pr-title";
pub(crate) const BODY: &str = "pr-body";

pub(crate) fn draw(
    slot: &str,
    state: &RuneShellState,
    t: &Theme,
) -> Option<El> {
    let (key, title, body) = review::editable(state)?;
    let single = slot == TITLE;
    let edit = match state.pr_inputs.get(&key) {
        Some(input) if single => input.title.clone(),
        Some(input) => input.body.clone(),
        None => {
            TextEdit::new(if single { title.clone() } else { body.clone() })
        }
    };
    let label = if single { "Title" } else { "Description" };
    Some(
        draw_card_text_input(
            &edit,
            slot.to_owned(),
            label.to_owned(),
            label,
            single,
            t,
        )
        .on_edit(edit_access(move |s: &mut RuneShellState| {
            let input =
                s.pr_inputs.entry(key.clone()).or_insert_with(|| PrInput {
                    title: TextEdit::new(title.clone()),
                    body: TextEdit::new(body.clone()),
                });
            if single {
                &mut input.title
            } else {
                &mut input.body
            }
        })),
    )
}
