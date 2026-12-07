//! Choosing models in the workspace: the picker (a popover on a desktop,
//! a sheet on a phone) over the ChatGPT account's models, the note that
//! explains a run's fixed model, and the settings the choices go to.

use gpui::{
    AnyElement,
    Context,
    Focusable as _,
    SharedString,
    Window,
    div,
    prelude::*,
    px,
    rems,
};

use crate::{
    assets::Icon,
    models::{Effort, ModelChoice, ModelOption},
    route::Route,
    theme::{Design as _, IconSize, Theme, Type, control, sp},
    ui::{self, ButtonKind, Material as _},
    view::RunView,
    workspace::{Dialog, PickerTarget, Workspace, WorkspaceEvent},
};

impl Workspace {
    /// The model and effort a run's next message goes to, as its plan
    /// says. An effort a plugin picked counts as auto: each message is
    /// scored again; only one someone chose stays.
    pub fn model_of(run: &RunView) -> ModelChoice {
        let effort = run
            .plan
            .iter()
            .find(|field| field.name == "reasoning" && field.set_by.is_none())
            .and_then(|field| Effort::parse(&field.value))
            .unwrap_or(Effort::Auto);
        ModelChoice::new(run.model.clone(), effort)
    }

    /// The model and effort `run`'s next message goes to unless someone
    /// picks others: its repository's own, when a plugin sets one (an
    /// agent's, ADR 0037), else what its plan says ([`Self::model_of`]).
    pub fn default_of(&self, run: &RunView) -> ModelChoice {
        self.catalog
            .repo(self.repo_of(run))
            .and_then(|repo| repo.model.clone())
            .unwrap_or_else(|| Self::model_of(run))
    }

    /// What a picker for `target` starts from.
    pub fn choice_for(&self, target: &PickerTarget) -> ModelChoice {
        match target {
            PickerTarget::Next => self.next_model.clone(),
            PickerTarget::Fork => self.fork_model.clone(),
            PickerTarget::Run(run) => {
                self.run_ui.model(run).unwrap_or_else(|| {
                    self.run(run).map_or_else(
                        || self.next_model.clone(),
                        |run| self.default_of(run),
                    )
                })
            }
            PickerTarget::Default(agent) => {
                self.catalog.models.default_for(agent)
            }
        }
    }

    /// What the composer's model chip sets: the next run's model, or the
    /// open conversation's next message's. The fork banner has its own.
    pub fn composer_target(&self) -> Option<PickerTarget> {
        if self.forking.is_some() {
            return None;
        }
        match self.shown_run() {
            Some(run) => Some(PickerTarget::Run(run.id.clone())),
            None => Some(PickerTarget::Next),
        }
    }

    /// The model the next run starts on.
    pub fn next_model(&self) -> &ModelChoice {
        &self.next_model
    }

    /// The model the fork being written runs on.
    pub fn fork_model(&self) -> &ModelChoice {
        &self.fork_model
    }

    pub fn picker(&self) -> Option<&PickerTarget> {
        self.picker.as_ref()
    }

    pub fn open_picker(
        &mut self,
        target: PickerTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.picker = Some(target);
        self.model_search.update(cx, |input, cx| input.clear(cx));
        self.model_search
            .read(cx)
            .focus_handle(cx)
            .focus(window, cx);
        cx.notify();
    }

    /// Opens the picker without moving the keyboard focus to its search.
    pub fn show_picker(
        &mut self,
        target: PickerTarget,
        cx: &mut Context<Self>,
    ) {
        self.picker = Some(target);
        cx.notify();
    }

    pub fn close_picker(&mut self, cx: &mut Context<Self>) {
        self.picker = None;
        cx.notify();
    }

    /// Picks model `id`, one of the account's, for the open picker.
    pub fn pick_model(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(target) = self.picker.clone() else {
            return;
        };
        let Some(option) = self.catalog.models.find(id).cloned() else {
            return;
        };
        let choice = ModelChoice {
            model: option.id.clone(),
            ..self.choice_for(&target)
        }
        .fitted(&option.efforts);
        self.apply_choice(target, choice, cx);
        self.close_picker(cx);
    }

    /// Sets the open picker's reasoning effort.
    pub fn pick_effort(&mut self, effort: Effort, cx: &mut Context<Self>) {
        let Some(target) = self.picker.clone() else {
            return;
        };
        let choice = ModelChoice {
            effort,
            ..self.choice_for(&target)
        };
        self.apply_choice(target, choice, cx);
    }

    fn apply_choice(
        &mut self,
        target: PickerTarget,
        choice: ModelChoice,
        cx: &mut Context<Self>,
    ) {
        match target {
            PickerTarget::Next => {
                self.next_model = choice;
                self.next_model_picked = true;
            }
            PickerTarget::Fork => self.fork_model = choice,
            PickerTarget::Run(run) => {
                self.run_ui.set_model(&run, choice);
            }
            PickerTarget::Default(agent) => {
                self.set_default_model(&agent, choice, cx)
            }
        }
        cx.notify();
    }

    /// Makes `choice` `agent`'s default and saves it.
    pub fn set_default_model(
        &mut self,
        agent: &str,
        choice: ModelChoice,
        cx: &mut Context<Self>,
    ) {
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta =
            self.crdt
                .set_model_default(agent, choice.clone(), replica, stamp);
        self.project_class_a();
        if agent == "coder" && !self.next_model_picked {
            self.next_model = choice.clone();
        }
        // Shown here at once; the host merges the CRDT delta and saves it.
        cx.emit(WorkspaceEvent::SetDefaultModel {
            agent: agent.to_owned(),
            choice,
            class_a: Some(crate::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        });
        cx.notify();
    }

    /// Shows or hides a model in the picker, and saves it.
    pub fn toggle_model_hidden(&mut self, id: &str, cx: &mut Context<Self>) {
        let hidden = !self.catalog.models.settings.is_hidden(id);
        let stamp = self.tick_hlc();
        let replica = self.hlc.replica();
        let delta = self.crdt.set_model_hidden(id, hidden, replica, stamp);
        self.project_class_a();
        cx.emit(WorkspaceEvent::HideModel {
            id: id.to_owned(),
            hidden,
            class_a: Some(crate::workspace::ClassAStamp::new(
                stamp,
                Some(delta),
            )),
        });
        cx.notify();
    }

    // Views.

    /// A picker's choice, as two words of a sentence that open it: the
    /// model, and its effort.
    pub(crate) fn model_words(
        &self,
        target: PickerTarget,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<crate::ui::Phrase> {
        let choice = self.choice_for(&target);
        choice_words(&choice)
            .into_iter()
            .map(|(part, text)| {
                let target = target.clone();
                let id = SharedString::from(format!("{part}-word-{target:?}"));
                crate::ui::Phrase::Word(
                    div()
                        .id(id)
                        .flex_shrink_0()
                        .child(crate::ui::word(text, t))
                        .on_click(cx.listener(move |ws, _, window, cx| {
                            if ws.picker.as_ref() == Some(&target) {
                                ws.close_picker(cx);
                            } else {
                                ws.open_picker(target.clone(), window, cx);
                            }
                        }))
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// What floats over the app for models: the open picker, or the note
    /// on a run's fixed model.
    pub(crate) fn model_overlay(
        &self,
        phone: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(target) = self.picker.clone() {
            return Some(self.picker_view(target, phone, t, cx));
        }
        None
    }

    fn picker_view(
        &self,
        target: PickerTarget,
        phone: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let choice = self.choice_for(&target);
        let live = matches!(&target, PickerTarget::Run(run)
            if self.run(run).is_some_and(|view| view.status.is_live()));
        let models = &self.catalog.models;
        let filter = self.model_search.read(cx).text().to_owned();
        let signed_in = models.access.signed_in;
        // What auto does, as the plugin that picks the effort says.
        let auto_caption = self
            .contributions(
                heiko_ui_plugin::points::PICKER_AUTO,
                &heiko_ui_plugin::points::AtApp,
            )
            .into_iter()
            .next()
            .unwrap_or_else(|| "Auto leaves the effort to the model.".into());
        let models = &self.catalog.models;
        let shown = models.shown(&filter);
        let rows: Vec<AnyElement> = picker_rows(&shown)
            .into_iter()
            .map(|row| match row {
                PickerRow::Provider(label) => div()
                    .px(sp(3.5))
                    .pt(sp(2.5))
                    .pb(sp(1.))
                    .child(ui::text(label.to_owned(), Type::LABEL, t.dim))
                    .into_any_element(),
                PickerRow::Model(option) => {
                    model_row(option, &choice, phone, t, cx)
                }
            })
            .collect();
        let empty = rows.is_empty();
        let offered = models.efforts(&choice.model);
        let columns = if phone { 4 } else { offered.len() as u16 };
        let efforts = offered.into_iter().map(|effort| {
            let on = effort == choice.effort;
            div()
                .id(SharedString::from(format!("effort-{}", effort.label())))
                .h(rems((if phone { 34. } else { 30. }) / 16.))
                .flex()
                .items_center()
                .justify_center()
                .typeset(if phone { Type::SMALL } else { Type::CAPTION })
                .cursor_pointer()
                .text_color(t.muted)
                // The one picked is printed over the offset.
                .when(on, |segment| segment.printed(2., t))
                .child(if effort == Effort::Auto {
                    "Auto"
                } else {
                    effort.label()
                })
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.pick_effort(effort, cx)),
                )
        });
        let default = models.default_for("coder");
        let footer = div()
            .flex()
            .items_center()
            .gap(sp(2.))
            .px(sp(3.5))
            .py(sp(2.5))
            .border_t_1()
            .border_color(t.hairline)
            .typeset(Type::CAPTION)
            .text_color(t.muted)
            .child(div().flex_1().min_w(rems(0.)).child(ui::prose(
                &format!(
                    "{} · coder's default is `{}`",
                    models.access.label, default.model
                ),
                t.muted,
                t,
            )))
            .child(
                div()
                    .id("picker-settings")
                    .child(ui::text_link("Model settings", Type::CAPTION, t))
                    .on_click(cx.listener(|ws, _, _, cx| {
                        ws.close_picker(cx);
                        ws.navigate(Route::Models, cx);
                    })),
            );
        let panel = div()
            .id("model-picker")
            .flex()
            .flex_col()
            .overflow_hidden()
            .raised(t)
            .border_color(t.border_strong)
            .lifted(t)
            // Clicks inside the panel stay in it.
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                cx.stop_propagation()
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(sp(2.))
                    .h(control::LARGE)
                    .px(sp(3.5))
                    .border_b_1()
                    .border_color(t.border_strong)
                    .child(self.model_search.clone())
                    .child(ui::text(
                        format!("on your {}", models.access.label),
                        Type::CAPTION,
                        t.dim,
                    )),
            )
            .child(
                div()
                    .id("model-rows")
                    .flex()
                    .flex_col()
                    .pb(sp(1.5))
                    .max_h(rems((if phone { 380. } else { 420. }) / 16.))
                    .overflow_y_scroll()
                    .when(empty, |list| {
                        list.child(ui::empty(
                            if signed_in {
                                "No model matches."
                            } else {
                                "Sign in on the Models screen to see your \
                                 models."
                            },
                            t,
                        ))
                    })
                    .children(rows),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(sp(2.5))
                    .px(sp(3.5))
                    .py(sp(3.))
                    .border_t_1()
                    .border_color(t.hairline)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(
                                ui::text("Reasoning", Type::CAPTION, t.muted)
                                    .flex_1(),
                            )
                            .child(ui::text(
                                effort_scope(&target, live),
                                Type::CAPTION,
                                t.dim,
                            )),
                    )
                    .child(
                        div()
                            .grid()
                            .grid_cols(columns)
                            .gap(sp(1.5))
                            .children(efforts),
                    )
                    .when(choice.effort == Effort::Auto, |section| {
                        section.child(ui::text(
                            auto_caption.clone(),
                            Type::CAPTION,
                            t.muted,
                        ))
                    }),
            )
            .when(!matches!(target, PickerTarget::Default(_)), |panel| {
                panel.child(footer)
            });
        // A click outside closes the picker.
        let backdrop = div()
            .id("picker-backdrop")
            .absolute()
            .inset_0()
            // What is under it neither scrolls nor takes clicks.
            .occlude()
            .when(phone, |backdrop| backdrop.bg(t.scrim))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|ws, _, _, cx| ws.close_picker(cx)),
            );
        if phone {
            return backdrop
                .flex()
                .flex_col()
                .justify_end()
                .child(
                    panel.w_full().child(
                        div().px(sp(4.)).pb(sp(5.)).pt(sp(2.)).child(
                            div()
                                .id("picker-done")
                                .flex()
                                .flex_col()
                                .child(ui::btn(
                                    format!("Use {}", choice.label()),
                                    ui::BtnKind::Primary,
                                    ui::BtnSize::Touch,
                                    t,
                                ))
                                .on_click(cx.listener(|ws, _, _, cx| {
                                    ws.close_picker(cx)
                                })),
                        ),
                    ),
                )
                .into_any_element();
        }
        let placed = match target {
            // Over the settings screen: in the middle.
            PickerTarget::Default(_) => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(panel.w(rems(28.75))),
            // On a new run's screen, under the composer, its right edge
            // on the composer's, where the model's words end the
            // sentence.
            PickerTarget::Next
                if !self.compact() && self.route == Route::NewRun =>
            {
                let rem = px(16. * self.zoom);
                let screen = self.screen_width();
                let column = crate::theme::size::THREAD
                    .to_pixels(rem)
                    .min(screen - sp(12.).to_pixels(rem));
                div()
                    .absolute()
                    .right((screen - column) / 2. + sp(2.).to_pixels(rem))
                    .top(rems(27.))
                    .child(panel.w(rems(26.875)))
            }
            // Above the composer, by its send button.
            PickerTarget::Next | PickerTarget::Run(_) | PickerTarget::Fork => {
                div()
                    .absolute()
                    .right(rems(
                        (if self.shows_inspector() { 424. } else { 96. }) / 16.,
                    ))
                    .bottom(rems(
                        (if target == PickerTarget::Fork {
                            140.
                        } else {
                            96.
                        }) / 16.,
                    ))
                    .child(panel.w(rems(28.75)))
            }
        };
        backdrop.child(placed).into_any_element()
    }

    /// A dialog, with OK.
    pub(crate) fn dialog_view(
        &self,
        dialog: Dialog,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let actions = div()
            .id("alert-ok")
            .child(ui::button("OK", ButtonKind::Primary, t))
            .on_click(cx.listener(|ws, _, _, cx| ws.dismiss_alert(cx)))
            .into_any_element();
        ui::dialog(dialog.title, dialog.message, actions, t).into_any_element()
    }
}

/// One model in the picker: chosen, or pickable.
fn model_row(
    option: &ModelOption,
    choice: &ModelChoice,
    phone: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let picked = option.id == choice.model;
    let id = option.id.clone();
    let mark = if picked {
        ui::icon(Icon::Check, IconSize::BASE, t.accent).into_any_element()
    } else {
        div().w(rems(0.875)).into_any_element()
    };
    let row = div()
        .id(SharedString::from(format!("model-{}", option.id)))
        .flex()
        .items_center()
        .gap(sp(2.5))
        .min_h(rems((if phone { 52. } else { 40. }) / 16.))
        .px(sp(3.5))
        .child(mark);
    let row = if phone {
        row.child(
            ui::mono(option.label().to_owned(), Type::BODY, t.text)
                .flex_1()
                .min_w(rems(0.)),
        )
    } else {
        row.child(
            ui::mono(option.label().to_owned(), Type::SMALL, t.text).flex_1(),
        )
        .when(option.context > 0, |row| {
            row.child(ui::mono(option.context_label(), Type::MICRO, t.dim))
        })
    };
    row.cursor_pointer()
        .hover(|style| style.bg(gpui::white().opacity(0.04)))
        .on_click(cx.listener(move |ws, _, _, cx| ws.pick_model(&id, cx)))
        .into_any_element()
}

/// One row of the picker's list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PickerRow<'a> {
    /// A provider's name, over the models it offers.
    Provider(&'a str),
    Model(&'a ModelOption),
}

/// The picker's rows for the models `shown`, in their order. When more
/// than one provider offers them, a provider's name heads each run of
/// its models; a model of no named provider stays where it is, under
/// no heading of its own. Models of one provider are one flat list.
pub fn picker_rows<'a>(shown: &[&'a ModelOption]) -> Vec<PickerRow<'a>> {
    let mut providers = shown
        .iter()
        .map(|option| option.provider_label.as_str())
        .filter(|provider| !provider.is_empty());
    let first = providers.next();
    let many_providers = providers.any(|provider| Some(provider) != first);
    let mut rows = Vec::with_capacity(shown.len());
    let mut heading: Option<&str> = None;
    for option in shown {
        let provider = option.provider_label.as_str();
        if many_providers && !provider.is_empty() && heading != Some(provider) {
            heading = Some(provider);
            rows.push(PickerRow::Provider(provider));
        }
        rows.push(PickerRow::Model(option));
    }
    rows
}

/// When an effort picked for `target` takes effect, as the picker says
/// beside "Reasoning": a run's from its next message, and once it stops
/// when it is `live`.
pub fn effort_scope(target: &PickerTarget, live: bool) -> &'static str {
    match (target, live) {
        (PickerTarget::Run(_), true) => {
            "from your next message, once this run stops"
        }
        (PickerTarget::Run(_), false) => "from your next message",
        _ => "for the run",
    }
}

/// The two words that name `choice` in the composer's sentence: the
/// model (never empty: `"a model"` when none is chosen yet) and its
/// effort.
pub fn choice_words(choice: &ModelChoice) -> [(&'static str, String); 2] {
    let model = if choice.model.is_empty() {
        "a model".to_owned()
    } else {
        choice.model.clone()
    };
    [
        ("model", model),
        ("effort", choice.effort.label().to_owned()),
    ]
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_agent::tool::RunId;

    use super::*;

    const PROVIDERS: [&str; 4] = ["", "ChatGPT plan", "Google AI", "Ünïcode"];

    fn option(id: &str, provider_label: &str) -> ModelOption {
        ModelOption {
            id: id.to_owned(),
            name: None,
            context: 0,
            reasoning: false,
            efforts: Vec::new(),
            provider: String::new(),
            provider_label: provider_label.to_owned(),
            tier: None,
        }
    }

    /// Models numbered by where they stand, each of a provider drawn
    /// from [`PROVIDERS`] (the first is no named provider).
    fn draw_options(tc: &TestCase) -> Vec<ModelOption> {
        let providers = tc.draw(
            gs::vecs(gs::integers::<usize>().max_value(PROVIDERS.len() - 1))
                .max_size(12),
        );
        providers
            .into_iter()
            .enumerate()
            .map(|(n, provider)| option(&n.to_string(), PROVIDERS[provider]))
            .collect()
    }

    fn models<'a>(rows: &[PickerRow<'a>]) -> Vec<&'a str> {
        rows.iter()
            .filter_map(|row| match row {
                PickerRow::Model(option) => Some(option.id.as_str()),
                PickerRow::Provider(_) => None,
            })
            .collect()
    }

    fn headings<'a>(rows: &[PickerRow<'a>]) -> Vec<&'a str> {
        rows.iter()
            .filter_map(|row| match row {
                PickerRow::Provider(provider) => Some(*provider),
                PickerRow::Model(_) => None,
            })
            .collect()
    }

    /// Headings only add rows: every model shown is listed once, in the
    /// order it was shown.
    #[hegel::test(test_cases = 300)]
    fn the_picker_lists_every_model_in_order(tc: TestCase) {
        let options = draw_options(&tc);
        let shown: Vec<&ModelOption> = options.iter().collect();
        let rows = picker_rows(&shown);
        let ids: Vec<&str> =
            options.iter().map(|option| option.id.as_str()).collect();
        assert_eq!(models(&rows), ids);
    }

    /// With models of at most one named provider the list is flat; with
    /// more, the headings are the fewest that put every model of a named
    /// provider under its name: each heading names the model right under
    /// it, two in a row never name the same provider, and there is one
    /// per change of provider among the named ones (a reference count).
    #[hegel::test(test_cases = 300)]
    fn the_picker_heads_each_run_of_a_providers_models(tc: TestCase) {
        let options = draw_options(&tc);
        let shown: Vec<&ModelOption> = options.iter().collect();
        let rows = picker_rows(&shown);
        let named: Vec<&str> = options
            .iter()
            .map(|option| option.provider_label.as_str())
            .filter(|provider| !provider.is_empty())
            .collect();
        let mut distinct = named.clone();
        distinct.sort_unstable();
        distinct.dedup();
        if distinct.len() <= 1 {
            assert!(headings(&rows).is_empty(), "{rows:?}");
            return;
        }
        let changes = 1 + named.windows(2).filter(|w| w[0] != w[1]).count();
        assert_eq!(headings(&rows).len(), changes, "{rows:?}");
        assert!(headings(&rows).windows(2).all(|w| w[0] != w[1]), "{rows:?}");
        let mut under: Option<&str> = None;
        for (at, row) in rows.iter().enumerate() {
            match row {
                PickerRow::Provider(provider) => {
                    assert!(
                        matches!(rows.get(at + 1), Some(PickerRow::Model(next))
                            if next.provider_label == *provider),
                        "{provider} heads no model of its own: {rows:?}"
                    );
                    under = Some(provider);
                }
                PickerRow::Model(option)
                    if !option.provider_label.is_empty() =>
                {
                    assert_eq!(
                        under,
                        Some(option.provider_label.as_str()),
                        "{rows:?}"
                    );
                }
                PickerRow::Model(_) => {}
            }
        }
    }

    #[test]
    fn the_picker_lists_nothing_for_no_models() {
        assert!(picker_rows(&[]).is_empty());
    }

    #[test]
    fn one_model_is_listed_with_no_heading() {
        let one = option("gpt", "ChatGPT plan");
        assert_eq!(picker_rows(&[&one]), [PickerRow::Model(&one)]);
    }

    /// One named provider, with models of none among its own, is still a
    /// flat list.
    #[test]
    fn one_named_provider_is_a_flat_list() {
        let (a, b, c) = (
            option("a", "Google AI"),
            option("b", ""),
            option("c", "Google AI"),
        );
        let rows = picker_rows(&[&a, &b, &c]);
        assert!(headings(&rows).is_empty(), "{rows:?}");
    }

    /// A provider whose models come back after others is headed again;
    /// a model of no named provider between two of one provider's does
    /// not break their run.
    #[test]
    fn a_provider_is_headed_again_after_another() {
        let options = [
            option("a", "ChatGPT plan"),
            option("b", ""),
            option("c", "ChatGPT plan"),
            option("d", "Google AI"),
            option("e", "ChatGPT plan"),
        ];
        let shown: Vec<&ModelOption> = options.iter().collect();
        let rows = picker_rows(&shown);
        assert_eq!(
            headings(&rows),
            ["ChatGPT plan", "Google AI", "ChatGPT plan"]
        );
        assert_eq!(rows[0], PickerRow::Provider("ChatGPT plan"));
        assert_eq!(rows[3], PickerRow::Model(&options[2]));
        assert_eq!(rows[4], PickerRow::Provider("Google AI"));
    }

    #[test]
    fn the_effort_scope_names_when_a_pick_takes_effect() {
        let run = PickerTarget::Run(RunId("r".into()));
        assert_eq!(
            effort_scope(&run, true),
            "from your next message, once this run stops"
        );
        assert_eq!(effort_scope(&run, false), "from your next message");
        for target in [
            PickerTarget::Next,
            PickerTarget::Fork,
            PickerTarget::Default("coder".into()),
        ] {
            assert_eq!(effort_scope(&target, true), "for the run");
            assert_eq!(effort_scope(&target, false), "for the run");
        }
    }

    /// A run's plan may hold fields a plugin set and fields someone
    /// chose: only the first `reasoning` field nobody set on the
    /// person's behalf (`set_by` is `None`) decides the effort; a
    /// plugin's (`set_by` is `Some`) or an unknown word falls back to
    /// `Effort::Auto`.
    #[hegel::test(test_cases = 300)]
    fn a_runs_model_keeps_only_an_effort_someone_chose(tc: TestCase) {
        use crate::view::PlanField;

        let model = tc.draw(gs::text().max_size(12));
        let names = vec!["reasoning", "model", "temperature"];
        let values =
            vec!["auto", "low", "medium", "high", "xhigh", "none", "bogus"];
        let setters = vec![None, Some("scorer"), Some("policy")];
        let plan: Vec<PlanField> = tc
            .draw(
                gs::vecs(hegel::tuples!(
                    gs::sampled_from(names),
                    gs::sampled_from(values),
                    gs::sampled_from(setters),
                ))
                .max_size(8),
            )
            .into_iter()
            .map(|(name, value, set_by)| PlanField {
                name: name.to_owned(),
                value: value.to_owned(),
                set_by: set_by.map(str::to_owned),
            })
            .collect();
        let mut run = RunView::new(RunId("r".into()), "title", "coder", &model);
        run.set_plan(plan.clone());

        let expected_effort = plan
            .iter()
            .find(|field| field.name == "reasoning" && field.set_by.is_none())
            .and_then(|field| Effort::parse(&field.value))
            .unwrap_or(Effort::Auto);
        assert_eq!(
            Workspace::model_of(&run),
            ModelChoice::new(model, expected_effort)
        );
    }

    #[test]
    fn an_unchosen_model_reads_as_a_model_in_the_sentence() {
        use crate::view::PlanField;

        let blank = ModelChoice::new("", Effort::Auto);
        assert_eq!(
            choice_words(&blank),
            [
                ("model", "a model".to_owned()),
                ("effort", Effort::Auto.label().to_owned()),
            ]
        );
        let chosen = ModelChoice::new("gpt-5", Effort::High);
        assert_eq!(
            choice_words(&chosen),
            [
                ("model", "gpt-5".to_owned()),
                ("effort", Effort::High.label().to_owned()),
            ]
        );

        let mut run = RunView::new(RunId("r".into()), "t", "coder", "gpt-5");
        run.set_plan(vec![
            PlanField {
                name: "reasoning".into(),
                value: "high".into(),
                set_by: Some("auto-effort".into()),
            },
            PlanField {
                name: "reasoning".into(),
                value: "low".into(),
                set_by: None,
            },
        ]);
        assert_eq!(
            Workspace::model_of(&run),
            ModelChoice::new("gpt-5", Effort::Low)
        );
    }
}
