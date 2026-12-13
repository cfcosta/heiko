//! Trusted action review lives in the native window frame.

use std::{collections::BTreeMap, time::Instant};

use heiko_ui_client::operation::{
    OperationId,
    create::confirmation::{Review, Ticket},
};
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, sp, text_style},
};
use rune::{Cx, El, col, row, text};

use crate::RuneShellState;

#[derive(Clone, PartialEq, Eq)]
pub struct EffectWindow {
    pub window: u64,
    pub host: String,
    pub principal: String,
}

#[derive(Clone, Copy)]
pub enum Decision {
    Confirm(Ticket),
    Cancel(Ticket),
}

#[derive(Clone, Default)]
pub(crate) struct Confirmations {
    window: Option<EffectWindow>,
    pending: BTreeMap<OperationId, Review>,
    decided: Vec<Decision>,
}

impl Confirmations {
    fn review_current(&self, review: &Review) -> bool {
        self.window.as_ref().is_some_and(|window| {
            review.belongs_to(window.window, &window.host, &window.principal)
        }) && Instant::now() < review.deadline
    }

    fn active(&self) -> impl Iterator<Item = &Review> {
        self.pending
            .values()
            .filter(|review| self.review_current(review))
    }

    pub(super) fn is_active(&self) -> bool {
        self.active().next().is_some()
    }
}

impl RuneShellState {
    pub fn bind_effect_window(&mut self, window: Option<EffectWindow>) {
        let state = &mut self.effect_confirmations;
        if state.window != window {
            state.pending.clear();
            state.decided.clear();
            state.window = window;
            self.revoke_secret_entry();
        }
    }

    pub fn present_effect_confirmation(&mut self, review: Review) -> bool {
        let state = &mut self.effect_confirmations;
        let now = Instant::now();
        state.pending.retain(|_, review| now < review.deadline);
        if !state.review_current(&review)
            || state.pending.contains_key(&review.id())
        {
            return false;
        }
        state.pending.insert(review.id(), review);
        true
    }

    fn decide_effect(
        &mut self,
        id: OperationId,
        ticket: Ticket,
        confirm: bool,
    ) {
        let state = &mut self.effect_confirmations;
        let Some(review) = state.pending.get(&id) else {
            return;
        };
        if review.decision() != ticket || !state.review_current(review) {
            return;
        }
        state.pending.remove(&id);
        state.decided.push(if confirm {
            Decision::Confirm(ticket)
        } else {
            Decision::Cancel(ticket)
        });
    }

    pub fn dismiss_effect_prompt(&mut self, id: OperationId) {
        self.effect_confirmations.pending.remove(&id);
    }

    pub fn take_effect_decisions(&mut self) -> Vec<Decision> {
        std::mem::take(&mut self.effect_confirmations.decided)
    }
}

pub(super) fn prompt(
    state: &RuneShellState,
    cx: &Cx<RuneShellState>,
    theme: &Theme,
) -> Option<El> {
    let mut reviews = state.effect_confirmations.active().peekable();
    let first = reviews.peek().copied()?;
    let id = first.id();
    let ticket = first.decision();
    let [top, right, bottom, left] = cx.safe_area();
    let mut content = col().w_full().gap(sp(4.0));
    for review in reviews {
        let id = review.id();
        let ticket = review.decision();
        let controls = row()
            .gap(sp(3.0))
            .child(
                pieces::btn("Cancel", BtnKind::Secondary, BtnSize::Base, theme)
                    .key(format!("effect-cancel-{id}"))
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        state.decide_effect(id, ticket, false)
                    }),
            )
            .child(
                pieces::btn("Confirm", BtnKind::Primary, BtnSize::Base, theme)
                    .key(format!("effect-confirm-{id}"))
                    .focusable(true)
                    .on_press(move |state: &mut RuneShellState| {
                        state.decide_effect(id, ticket, true)
                    }),
            );
        let details = col()
            .key(format!("effect-review-{id}"))
            .gap(sp(2.0))
            .w_full()
            .child(pieces::sub_heading(review.summary.purpose, theme))
            .child(text(review.summary.target.clone()).wrap_anywhere())
            .child(text(format!("Host {}", review.host)).wrap_anywhere())
            .child(
                text(format!("Provider {}", review.provider)).wrap_anywhere(),
            )
            .child(
                text(format!("{} submitted options", review.summary.options))
                    .font(text_style(Type::CAPTION))
                    .color(theme.text_soft),
            )
            .child(controls);
        content = content.child(details);
    }
    Some(
        col()
            .key("effect-confirmation-dialog")
            .role("dialog")
            .label("Confirm requested actions")
            .modal(true, move |state: &mut RuneShellState| {
                state.decide_effect(id, ticket, false)
            })
            .w_full()
            .h_full()
            .pt(top.max(cx.full_screen_top_inset()) + sp(3.0))
            .pb(bottom.max(cx.keyboard_inset()) + sp(3.0))
            .pr(right + sp(3.0))
            .pl(left + sp(3.0))
            .gap(sp(3.0))
            .fill(theme.bg)
            .child(pieces::sub_heading("Confirm requested actions", theme))
            .child(
                col()
                    .w_full()
                    .min_h(0.0)
                    .grow(1.0)
                    .scroll(Default::default())
                    .child(content),
            ),
    )
}
