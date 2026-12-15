//! Pairing screen for connecting phones to a computer host.

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_state::{
    pairing::{PairRequest, PairStep, PairingUpdate, Progress},
    route::Route,
    workspace::WorkspaceEvent,
};
use rune::{El, col, edit_access, row, text, text_input};

use crate::state::{RuneShellState, ShellLayout};

fn btn_size(layout: ShellLayout) -> BtnSize {
    if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    }
}

fn field_box(label: &str, input: El, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(1.5))
        .child(
            text(label)
                .font(text_style(Type::LABEL))
                .color(t.text_soft)
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .min_w(0.0)
                .min_h(size::BUTTON)
                .px(sp(3.0))
                .py(sp(2.0))
                .center_y()
                .radius(radius::CONTROL)
                .fill(t.bg)
                .border(size::LINE, t.border_strong)
                .child(input),
        )
}

fn summary_row(label: &str, value: impl Into<String>, t: &Theme) -> El {
    col()
        .w_full()
        .min_w(0.0)
        .gap(sp(0.5))
        .child(
            text(label)
                .font(text_style(Type::LABEL))
                .color(t.dim)
                .wrap(),
        )
        .child(
            text(value.into())
                .font(text_style(Type::BODY))
                .color(t.bright)
                .wrap(),
        )
}

pub(crate) fn start_scan(state: &mut RuneShellState) {
    state.update_workspace(|ws| {
        ws.pairing
            .update(PairingUpdate::Progress(Progress::Scanning));
        let mut events = ws.navigate(Route::Pair(PairStep::Scan));
        events.push(WorkspaceEvent::Pair(PairRequest::Scan));
        ((), events)
    });
    state.overlay.dismiss();
}

pub(crate) fn enter_address(state: &mut RuneShellState) {
    state.update_workspace(|ws| {
        let cancel =
            ws.route() == &Route::Pair(PairStep::Scan) && ws.pairing.leave();
        let mut events = ws.navigate(Route::Pair(PairStep::Address));
        if cancel {
            events.insert(0, WorkspaceEvent::Pair(PairRequest::Cancel));
        }
        ((), events)
    });
}

pub(crate) fn cancel_pairing(state: &mut RuneShellState) {
    state.pair_code.clear();
    state.update_workspace(|ws| {
        let event = ws
            .pairing
            .leave()
            .then_some(WorkspaceEvent::Pair(PairRequest::Cancel));
        ((), event.into_iter().collect())
    });
}

pub(crate) fn pairing_body(
    s: &RuneShellState,
    step: PairStep,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (computer, tries, unsent, progress) = s.with_workspace(|ws| {
        (
            ws.pairing.computer.clone(),
            ws.pairing.tries,
            ws.pairing.unsent.len(),
            ws.pairing.progress(),
        )
    });
    let sz = btn_size(layout);

    let mut card = col()
        .w_full()
        .min_w(0.0)
        .padding(sp(4.0))
        .gap(sp(3.0))
        .radius(radius::CARD)
        .fill(t.card)
        .border(size::LINE, t.border);

    match step {
        PairStep::Welcome => {}

        PairStep::Scan => match progress {
            Progress::Scanning => {
                card = card.child(
                    text("Opening camera…")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
            Progress::Connecting { address } => {
                card = card.child(
                    text(format!("Connecting to {address}…"))
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
            Progress::Pairing { address, .. } => {
                card = card.child(
                    text(format!("Pairing with {address}…"))
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
            Progress::Failed(msg) => {
                card = card.child(
                    text(msg).font(text_style(Type::BODY)).color(t.red).wrap(),
                );
            }
            Progress::Idle | Progress::Compare { .. } => {}
        },

        PairStep::Address => match progress {
            Progress::Compare {
                address,
                fingerprint,
            } => {
                let mut cert_card = col()
                        .key("pair-compare-card")
                        .w_full()
                        .min_w(0.0)
                        .padding(sp(3.0))
                        .gap(sp(1.5))
                        .radius(radius::CONTROL)
                        .fill(t.bg)
                        .border(size::LINE, t.border_strong)
                        .child(
                            text(format!("Confirm certificate for {address}"))
                                .font(text_style(Type::LABEL))
                                .color(t.bright)
                                .wrap(),
                        )
                        .child(
                            text("Check that this fingerprint matches the one shown in heiko on your computer before pairing.")
                                .font(text_style(Type::BODY))
                                .color(t.text_soft)
                                .wrap(),
                        )
                        .child(
                            text(fingerprint.short())
                                .font(text_style(Type::NAME))
                                .color(t.text)
                                .wrap(),
                        );
                for line in fingerprint.lines() {
                    cert_card = cert_card.child(
                        text(line).font(text_style(Type::NAME)).color(t.muted),
                    );
                }
                card = card.child(cert_card);

                let revision = s.pair_revision;
                let trust_btn =
                    pieces::btn("Trust and pair", BtnKind::Primary, sz, t)
                        .key(format!("pair-trust-btn:{revision}"))
                        .test_id("pair-trust-btn")
                        .on_press(move |state: &mut RuneShellState| {
                            if revision != state.pair_revision {
                                return;
                            }
                            state.update_workspace(|ws| {
                                if ws.route() != &Route::Pair(PairStep::Address)
                                    || ws.pairing.progress()
                                        != (Progress::Compare {
                                            address: address.clone(),
                                            fingerprint,
                                        })
                                {
                                    return ((), Vec::new());
                                }
                                ws.pairing.update(PairingUpdate::Progress(
                                    Progress::Pairing {
                                        address: address.clone(),
                                        fingerprint,
                                    },
                                ));
                                (
                                    (),
                                    vec![WorkspaceEvent::Pair(
                                        PairRequest::Trust(fingerprint),
                                    )],
                                )
                            });
                        });
                card = card.child(trust_btn);
            }
            Progress::Connecting { address } => {
                card = card.child(
                    text(format!("Connecting to {address}…"))
                        .key("pair-progress-text")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
            Progress::Pairing { address, .. } => {
                card = card.child(
                    text(format!("Pairing with {address}…"))
                        .key("pair-progress-text")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
            }
            Progress::Idle | Progress::Scanning | Progress::Failed(_) => {
                let address_input =
                    text_input(&s.pair_address.edit, text_style(Type::BODY))
                        .key("input-pair-address")
                        .color(t.text)
                        .placeholder("192.168.1.10:7443", t.dim)
                        .w_full()
                        .min_w(0.0)
                        .on_edit(edit_access(|st: &mut RuneShellState| {
                            &mut st.pair_address.edit
                        }));
                let code_input =
                    text_input(&s.pair_code, text_style(Type::BODY))
                        .key("input-pair-code")
                        .color(t.text)
                        .placeholder("Pairing code", t.dim)
                        .w_full()
                        .min_w(0.0)
                        .on_edit(edit_access(|st: &mut RuneShellState| {
                            &mut st.pair_code
                        }));

                card = card
                    .child(field_box("Computer address", address_input, t))
                    .child(field_box("Pairing code", code_input, t));

                if let Progress::Failed(msg) = progress {
                    card = card.child(
                        text(msg)
                            .key("pair-error-text")
                            .font(text_style(Type::BODY))
                            .color(t.red)
                            .wrap(),
                    );
                }

                let revision = s.pair_revision;
                let connect = pieces::btn("Connect", BtnKind::Primary, sz, t)
                    .key("pair-connect-btn")
                    .on_press(move |state: &mut RuneShellState| {
                        if revision != state.pair_revision {
                            return;
                        }
                        let address = state.pair_address.text().trim().to_owned();
                        let request = PairRequest::parse_typed(&address, state.pair_code.text.trim());
                        state.update_workspace(|ws| {
                            if ws.route() != &Route::Pair(PairStep::Address)
                                || !matches!(ws.pairing.progress(), Progress::Idle | Progress::Scanning | Progress::Failed(_))
                            {
                                return ((), Vec::new());
                            }
                            ws.fields.pair_address.set_text(address);
                            match request {
                                Ok(request @ PairRequest::Typed { .. }) => {
                                    let PairRequest::Typed { address, .. } = &request else { unreachable!() };
                                    ws.pairing.update(PairingUpdate::Progress(Progress::Connecting {
                                        address: address.clone(),
                                    }));
                                    ((), vec![WorkspaceEvent::Pair(request)])
                                }
                                Err(error) => {
                                    ws.pairing.update(PairingUpdate::Progress(Progress::Failed(error)));
                                    ((), Vec::new())
                                }
                                Ok(_) => unreachable!("parsing a typed pairing yields only a typed request"),
                            }
                        });
                    });
                card = card.child(connect);
            }
        },

        PairStep::Paired => {
            let mut summary = col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.0))
                .gap(sp(2.0))
                .radius(radius::CONTROL)
                .fill(t.bg)
                .border(size::LINE, t.border);

            if let Some(comp) = computer {
                summary = summary
                    .child(summary_row("Computer", comp.name, t))
                    .child(summary_row("Address", comp.address.to_string(), t));
                if let Some(via) = comp.via {
                    summary = summary.child(summary_row("Connection", via, t));
                }
            } else {
                let typed = s.pair_address.text().trim();
                if !typed.is_empty() {
                    summary = summary.child(summary_row("Address", typed, t));
                }
                summary = summary.child(summary_row(
                    "Status",
                    "Connected and ready to sync",
                    t,
                ));
            }

            let revision = s.pair_revision;
            let unpair_btn = pieces::btn("Unpair", BtnKind::Danger, sz, t)
                .key(format!("pair-unpair-btn:{revision}"))
                .test_id("pair-unpair-btn")
                .on_press(move |state: &mut RuneShellState| {
                    if revision != state.pair_revision {
                        return;
                    }
                    state.update_workspace(|ws| {
                        if ws.route() != &Route::Pair(PairStep::Paired) {
                            return ((), Vec::new());
                        }
                        ws.pairing.computer = None;
                        ws.pairing.tries = 0;
                        ws.pairing.unsent.clear();
                        ws.pairing.leave();
                        ws.fields.pair_address.set_text(String::new());
                        let events =
                            ws.navigate(Route::Pair(PairStep::Welcome));
                        ((), events)
                    });
                });
            card = card.child(summary).child(unpair_btn);
        }

        PairStep::Unreachable => {
            let mut guidance = col()
                .w_full()
                .min_w(0.0)
                .padding(sp(3.0))
                .gap(sp(1.5))
                .radius(radius::CONTROL)
                .fill(t.bg)
                .border(size::LINE, t.border);

            if let Some(comp) = computer {
                let detail = if tries > 0 {
                    format!(
                        "Could not reach {} ({}) after {tries} tries.",
                        comp.name, comp.address
                    )
                } else {
                    format!("Could not reach {} ({}).", comp.name, comp.address)
                };
                guidance = guidance.child(
                    text(detail)
                        .font(text_style(Type::BODY))
                        .color(t.bright)
                        .wrap(),
                );
            }
            match progress {
                Progress::Connecting { address } => {
                    guidance = guidance.child(
                        text(format!("Reconnecting to {address}…"))
                            .key("pair-retry-progress")
                            .font(text_style(Type::BODY))
                            .color(t.text_soft)
                            .wrap(),
                    );
                }
                Progress::Failed(msg) => {
                    guidance = guidance.child(
                        text(msg)
                            .key("pair-error-text")
                            .font(text_style(Type::BODY))
                            .color(t.red)
                            .wrap(),
                    );
                }
                Progress::Idle
                | Progress::Scanning
                | Progress::Compare { .. }
                | Progress::Pairing { .. } => {}
            }
            guidance = guidance
                .child(
                    text("Confirm heiko is running on your computer and both devices are on the same network or Tailscale.")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );

            let revision = s.pair_revision;
            let retry_btn = pieces::btn("Try again", BtnKind::Primary, sz, t)
                .key(format!("pair-retry-btn:{revision}"))
                .test_id("pair-retry-btn")
                .on_press(move |state: &mut RuneShellState| {
                    if revision != state.pair_revision {
                        return;
                    }
                    state.update_workspace(|ws| {
                        if ws.route() != &Route::Pair(PairStep::Unreachable)
                            || ws.pairing.busy()
                        {
                            return ((), Vec::new());
                        }
                        let Some(computer) = &ws.pairing.computer else {
                            return (
                                (),
                                ws.navigate(Route::Pair(PairStep::Address)),
                            );
                        };
                        ws.pairing.update(PairingUpdate::Reaching {
                            address: computer.address.clone(),
                        });
                        ((), vec![WorkspaceEvent::Pair(PairRequest::Retry)])
                    });
                });
            card = card.child(guidance).child(retry_btn);
        }
    }

    let mut body = col().w_full().min_w(0.0).gap(sp(3.0)).child(card);
    if unsent > 0 && matches!(step, PairStep::Paired | PairStep::Unreachable) {
        body = body.children(outbox_section(s, layout, t));
    }
    if matches!(step, PairStep::Paired | PairStep::Unreachable) {
        body = body.children(crate::pending_changes::section(s, t));
    }
    body
}

/// What waits to be sent to the computer, oldest first, with Send now
/// and a Discard for each (ADR 0081).
fn outbox_section(
    s: &RuneShellState,
    layout: ShellLayout,
    t: &Theme,
) -> Option<El> {
    let waiting = s.with_workspace(|ws| {
        ws.pairing
            .unsent
            .iter()
            .filter(|entry| {
                !s.client_operations
                    .values()
                    .any(|notice| notice.delivery == entry.id)
            })
            .map(|entry| {
                let run = entry.run.as_ref().and_then(|run| {
                    ws.synced
                        .runs
                        .iter()
                        .find(|view| &view.id == run)
                        .map(|view| view.title.clone())
                });
                (entry.clone(), run)
            })
            .collect::<Vec<_>>()
    });
    if waiting.is_empty() {
        return None;
    }
    let send_now =
        pieces::btn("Send now", BtnKind::Secondary, BtnSize::Small, t)
            .key("outbox-send-now")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.update_workspace(|_| {
                    ((), vec![WorkspaceEvent::Pair(PairRequest::Retry)])
                });
            });
    let mut section = col().key("outbox").w_full().min_w(0.0).child(
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(2.0))
            .pb(sp(2.0))
            .child(
                text("Waiting to send")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.muted),
            )
            .child(pieces::badge(waiting.len().to_string(), false, t))
            .child(row().grow(1.0))
            .child(send_now),
    );
    for (entry, run) in waiting {
        let id = entry.id;
        let mut line = col().grow(1.0).min_w(0.0).gap(sp(0.5)).child(
            text(&entry.what)
                .font(text_style(Type::ENTRY))
                .color(t.text)
                .truncate(),
        );
        let mut under = Vec::new();
        if let Some(run) = run {
            under.push(run);
        }
        if entry.sends > 1 {
            under.push(format!("sent {} times", entry.sends));
        }
        if !under.is_empty() {
            line = line.child(
                text(under.join(" · "))
                    .font(text_style(Type::CAPTION))
                    .color(if entry.sends > 1 { t.red } else { t.dim })
                    .truncate(),
            );
        }
        let discard = pieces::btn("Discard", BtnKind::Ghost, BtnSize::Small, t)
            .key(format!("outbox-discard-{id}"))
            .focusable(true)
            .on_press(move |state: &mut RuneShellState| {
                state.update_workspace(|_| {
                    ((), vec![WorkspaceEvent::Pair(PairRequest::Discard(id))])
                });
            });
        section = section.child(
            row()
                .key(format!("outbox-entry-{id}"))
                .w_full()
                .min_w(0.0)
                .min_h(size::TABLE_ROW)
                .px(sp(if layout.is_phone() { 0.0 } else { 3.0 }))
                .py(sp(2.5))
                .center_y()
                .gap(sp(2.5))
                .border_sides([0.0, 0.0, size::LINE, 0.0], t.hairline)
                .child(line)
                .child(discard),
        );
    }
    Some(section.child(
        text("Discarding a sent request cannot undo changes on the computer.")
            .font(text_style(Type::CAPTION))
            .color(t.dim),
    ))
}
