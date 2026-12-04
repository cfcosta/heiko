//! Models and accounts (ADR 0075's look): each agent's default as a row
//! with the words that change it; plugins' sections (the provider's
//! accounts, the forge's sign-in); and the models as a table, grouped by
//! provider, each with a switch for whether the picker shows it.

use gpui::{AnyElement, Context, SharedString, div, prelude::*};

use crate::{
    theme::{Theme, size, sp, weight},
    ui,
    workspace::{PickerTarget, Workspace},
};

/// The models table's shares of its width: the model, its context, the
/// switch.
const WEIGHTS: [f32; 3] = [2., 1., 0.6];

pub fn render(
    ws: &Workspace,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let models = &ws.catalog.models;
    // Each agent, what it is for, and the words that change its model.
    let defaults = models
        .agents
        .iter()
        .map(|(agent, what)| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(sp(4.))
                .gap_y(sp(1.5))
                .min_h(size::SETTING_ROW)
                .py(sp(2.))
                .border_b_1()
                .border_color(t.border)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(size::NONE)
                        .gap(sp(0.5))
                        .child(
                            div()
                                .truncate()
                                .font_weight(weight::EMPHASIS)
                                .text_color(t.text)
                                .child(agent.clone()),
                        )
                        .child(div().text_color(t.dim).child(what.clone())),
                )
                .child(ui::with_sentence(
                    ws.model_words(PickerTarget::Default(agent.clone()), t, cx),
                    t,
                ))
        })
        .collect::<Vec<_>>();

    let mut distinct_providers: Vec<&str> = Vec::new();
    for option in &models.options {
        let label = option.provider_label.as_str();
        if !label.is_empty() && !distinct_providers.contains(&label) {
            distinct_providers.push(label);
        }
    }
    let group_by_provider = distinct_providers.len() > 1;
    let (weights, titles): (&[f32], &[&str]) = if compact {
        (&[2., 0.6], &["Model", "In the picker"])
    } else {
        (&WEIGHTS, &["Model", "Context", "In the picker"])
    };
    let mut table = div()
        .flex()
        .flex_col()
        .mt(sp(2.))
        .border_1()
        .border_color(t.border)
        .rounded(crate::theme::radius::CARD)
        .overflow_hidden()
        .child(ui::table_head(
            titles
                .iter()
                .map(|title| title.into_any_element())
                .collect(),
            &[],
            weights,
            t,
        ));
    let mut current_provider: Option<&str> = None;
    for option in &models.options {
        if group_by_provider
            && !option.provider_label.is_empty()
            && current_provider != Some(option.provider_label.as_str())
        {
            current_provider = Some(option.provider_label.as_str());
            let count = models
                .options
                .iter()
                .filter(|other| other.provider_label == option.provider_label)
                .count();
            table = table.child(ui::table_group_row(
                option.provider_label.clone(),
                Some(count.to_string().into()),
                t,
            ));
        }
        let hidden = models.settings.is_hidden(&option.id);
        let id = option.id.clone();
        let mut cells = vec![
            ui::num(option.label().to_owned(), t)
                .text_color(t.text)
                .truncate()
                .into_any_element(),
        ];
        if !compact {
            cells.push(
                ui::num(option.context_label(), t)
                    .text_color(t.dim)
                    .into_any_element(),
            );
        }
        cells.push(
            div()
                .id(SharedString::from(format!("show-{id}")))
                .child(ui::switch(!hidden, t))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.toggle_model_hidden(&id, cx)
                }))
                .into_any_element(),
        );
        table = table.child(
            ui::table_row(cells, &[], weights, t).min_h(size::SETTING_ROW),
        );
    }

    let page = ui::page_column()
        .when(compact, |page| page.px(sp(4.)).pt(sp(2.)))
        .child(ui::section_title("Defaults", t).mt(sp(2.)))
        .children(defaults)
        // What plugins add to the screen: the provider's accounts, the
        // forge's sign-in, their settings.
        .children(
            ws.drawn(
                heiko_ui_plugin::points::MODELS,
                &heiko_ui_plugin::points::AtApp,
                cx,
            )
            .into_iter()
            .map(|drawn| div().pt(sp(6.)).child(drawn)),
        )
        .child(ui::section_title("Models", t))
        .child(table);
    div()
        .id("models")
        .flex_1()
        .min_h(size::NONE)
        .overflow_y_scroll()
        .child(page)
        .into_any_element()
}
