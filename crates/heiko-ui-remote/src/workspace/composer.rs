//! The composer: where a message is written, and the fork banner over it.

use super::*;

impl Workspace {
    /// Moves the composer's caret a row, when it has focus and a row
    /// there.
    pub(super) fn composer_row(
        &mut self,
        rows: i32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.composer.read(cx).focus_handle(cx).is_focused(window)
            && self
                .composer
                .update(cx, |input, cx| input.move_vertical(rows, cx))
    }

    /// The model and effort a message goes to, as two words of the
    /// composer's sentence that open the picker.
    pub(crate) fn sentence(
        &self,
        target: PickerTarget,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<ui::Phrase> {
        let mut parts = vec![ui::Phrase::Said("with".into())];
        parts.extend(self.model_words(target, t, cx));
        parts
    }

    /// The composer's "@" and "/": attach a file, and start a command.
    pub(super) fn composer_hints(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        vec![
            ui::icon_box_button("attach", "@", t)
                .on_click(cx.listener(|ws, _, _, cx| ws.pick_attachments(cx)))
                .into_any_element(),
            ui::icon_box_button("command", "/", t)
                .on_click(
                    cx.listener(|ws, _, window, cx| {
                        ws.start_command(window, cx)
                    }),
                )
                .into_any_element(),
        ]
    }

    /// Starts a command in an empty composer: a slash, which opens the
    /// list of commands, and the keys.
    pub(crate) fn start_command(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composer.read(cx).text().trim().is_empty() {
            self.set_composer("/", cx);
        }
        self.composer.read(cx).focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// What is attached, above the composer: an image shows itself, a
    /// file its name, each with a way to take it off.
    pub(super) fn attached(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        if self.attachments.is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(sp(2.))
                .children(self.attachments.iter().enumerate().map(
                    |(n, file)| {
                        let picture = match &file.content {
                            crate::attach::Attached::Image {
                                shown, ..
                            } => Some(
                                gpui::img(shown.clone())
                                    .h(size::MENU_ROW)
                                    .max_w(size::TILE)
                                    .rounded(crate::theme::radius::TAG)
                                    .object_fit(gpui::ObjectFit::Cover),
                            ),
                            crate::attach::Attached::Text(_) => None,
                        };
                        div()
                            .flex()
                            .items_center()
                            .gap(sp(1.5))
                            .children(picture)
                            .child(ui::tool_chip(file.name.clone(), t))
                            .child(
                                div()
                                    .id(("detach", n))
                                    .cursor_pointer()
                                    .child(ui::icon(
                                        Icon::Close,
                                        IconSize::SMALL,
                                        t.dim,
                                    ))
                                    .on_click(cx.listener(
                                        move |ws, _, _, cx| {
                                            ws.remove_attachment(n, cx)
                                        },
                                    )),
                            )
                    },
                )),
        )
    }

    /// The composer under a run's chat (`.composer`): the message, then
    /// who it goes to as a sentence of words that change, "@" and "/",
    /// and Send.
    pub(super) fn composer(
        &self,
        compact: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let queued = self
            .shown_run()
            .and_then(|run| self.flows.queued(&run.id))
            .map(|texts| texts.join(" · "));
        let label = if self.forking.is_some() {
            "Fork"
        } else {
            "Send"
        };
        let send = div()
            .id("send")
            .child(
                div()
                    .id(if compact { "phone-send" } else { "send-button" })
                    .child(ui::btn_with(
                        None,
                        label,
                        (!compact).then(|| {
                            ui::kbd_on("\u{21b5}", t).into_any_element()
                        }),
                        ui::BtnKind::Primary,
                        ui::BtnSize::Base,
                        t,
                    )),
            )
            .on_click(cx.listener(|ws, _, _, cx| ws.submit_from_button(cx)))
            .into_any_element();
        let actions = vec![send];
        let sentence = self
            .composer_target()
            .map(|target| self.sentence(target, t, cx))
            .unwrap_or_default();
        let shell = ui::composer_shell(
            self.composer.clone(),
            ui::with_sentence(sentence, t),
            // A phone's run composer has neither, as its boards draw it
            // (`phone-ask`, `phone-issue`); its new-run composer keeps
            // both.
            if compact {
                Vec::new()
            } else {
                self.composer_hints(t, cx)
            },
            actions,
            if compact {
                ui::ComposerLook::Phone
            } else {
                ui::ComposerLook::Run
            },
            t,
        );
        let above = div()
            .flex()
            .flex_col()
            .gap(sp(2.))
            .children(self.slash_popover(compact, t, cx))
            .children(self.fork_banner(t, cx))
            .when_some(self.composer_note(), |bar, text| {
                bar.child(
                    div()
                        .id("composer-note")
                        .flex()
                        .items_center()
                        .gap(sp(2.))
                        .typeset(Type::CAPTION)
                        .child(ui::status_icon(crate::assets::State::Met, t))
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(t.text_soft)
                                .child(text.to_owned()),
                        ),
                )
            })
            .when_some(queued, |bar, text| {
                bar.child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(sp(2.5))
                        .typeset(Type::CAPTION)
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_color(t.accent_text)
                                .child("Queued"),
                        )
                        .child(
                            div()
                                .flex_1()
                                .truncate()
                                .text_color(t.text_soft)
                                .child(format!(
                                    "\u{201c}{text}\u{201d} — sends after the current step."
                                )),
                        ),
                )
            })
            .children(self.attached(t, cx));
        ui::thread_row(
            div()
                .relative()
                .w_full()
                .flex()
                .flex_col()
                // Files dropped on it are attached: images as images.
                .on_drop(cx.listener(
                    |ws, paths: &gpui::ExternalPaths, _, cx| {
                        for path in paths.paths() {
                            ws.attach_path(path, cx);
                        }
                    },
                ))
                .drag_over::<gpui::ExternalPaths>(|style, _, _, _| {
                    style.opacity(0.7)
                })
                .child(above)
                .child(shell),
            compact,
        )
    }

    /// Above the composer while it writes a fork: the turn it forks
    /// after, with steps back and forward, and a way out.
    pub(super) fn fork_banner(
        &self,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let (run, turn) = self.forking.as_ref()?;
        let run = self.run(run)?;
        let last = Self::last_fork_turn(run).max(1);
        let step = |id: &'static str, glyph: Icon, delta: i32, on: bool| {
            ui::icon_box_button_with(id, glyph, t)
                .when(!on, |button| button.opacity(0.4))
                .on_click(
                    cx.listener(move |ws, _, _, cx| ws.step_fork(delta, cx)),
                )
        };
        let earlier = step("fork-earlier", Icon::Back, -1, *turn > 1);
        let later = step("fork-later", Icon::Chevron, 1, *turn < last);
        let mut parts = vec![
            ui::Phrase::Said(format!("Fork {} after turn", run.title).into()),
            ui::Phrase::Word(earlier.into_any_element()),
            ui::Phrase::Said(format!("{turn} of {last}").into()),
            ui::Phrase::Word(later.into_any_element()),
        ];
        parts.extend(self.sentence(PickerTarget::Fork, t, cx));
        Some(
            div()
                .flex()
                .items_center()
                .gap(sp(2.))
                .child(
                    div()
                        .flex_1()
                        .min_w(size::NONE)
                        .child(ui::with_sentence(parts, t).items_center()),
                )
                .child(
                    div()
                        .id("fork-cancel")
                        .child(ui::btn(
                            "Cancel",
                            ui::BtnKind::Ghost,
                            ui::BtnSize::Small,
                            t,
                        ))
                        .on_click(
                            cx.listener(|ws, _, _, cx| ws.cancel_fork(cx)),
                        ),
                ),
        )
    }
}
