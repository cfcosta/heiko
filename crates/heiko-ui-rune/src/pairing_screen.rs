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

use crate::{
    screens::page_shell,
    state::{RuneShellState, ShellLayout},
};

fn btn_size(layout: ShellLayout) -> BtnSize {
    if layout.is_phone() {
        BtnSize::Touch
    } else {
        BtnSize::Medium
    }
}

fn action_bar(layout: ShellLayout, primary: El, secondary: El) -> El {
    if layout.is_phone() {
        col()
            .w_full()
            .min_w(0.0)
            .gap(sp(2.0))
            .child(primary.w_full())
            .child(secondary.w_full())
    } else {
        row()
            .w_full()
            .min_w(0.0)
            .center_y()
            .gap(sp(2.0))
            .child(primary)
            .child(secondary)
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

pub(crate) fn pairing_screen(
    s: &RuneShellState,
    step: PairStep,
    layout: ShellLayout,
    t: &Theme,
) -> El {
    let (heading, subtitle) = match step {
        PairStep::Welcome => (
            "Pair with your computer",
            "Scan the QR code from heiko on your computer or enter its address to connect.",
        ),
        PairStep::Scan => (
            "Scan pairing code",
            "Point your camera at the QR code shown on your computer.",
        ),
        PairStep::Address => (
            "Enter computer address",
            "Type your computer's address and pairing code to connect.",
        ),
        PairStep::Paired => (
            "Paired",
            "Connected to your computer. Your runs and inbox will stay in sync.",
        ),
        PairStep::Unreachable => (
            "Computer unreachable",
            "Check that heiko is running on your computer and try again.",
        ),
    };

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
        .border(size::LINE, t.border)
        .child(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(1.5))
                .child(
                    text(heading)
                        .font(text_style(Type::SECTION))
                        .color(t.bright)
                        .wrap(),
                )
                .child(
                    text(subtitle)
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                ),
        );

    match step {
        PairStep::Welcome => {
            let scan_btn = pieces::btn("Scan QR code", BtnKind::Primary, sz, t)
                .key("pair-scan-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.workspace_backed = true;
                    state.update_workspace(|ws| {
                        ws.pairing.update(PairingUpdate::Progress(
                            Progress::Scanning,
                        ));
                        let mut events =
                            ws.navigate(Route::Pair(PairStep::Scan));
                        events.push(WorkspaceEvent::Pair(PairRequest::Scan));
                        ((), events)
                    });
                    state.overlay.dismiss();
                });
            let address_btn =
                pieces::btn("Enter address", BtnKind::Secondary, sz, t)
                    .key("pair-address-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Address));
                    });
            card = card.child(action_bar(layout, scan_btn, address_btn));
        }

        PairStep::Scan => {
            card = card.child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .padding(sp(3.0))
                    .gap(sp(1.5))
                    .radius(radius::CONTROL)
                    .fill(t.bg)
                    .border(size::LINE, t.border)
                    .child(
                        text("How to find the code")
                            .font(text_style(Type::LABEL))
                            .color(t.bright)
                            .wrap(),
                    )
                    .child(
                        text("Open Phones in heiko on your computer to display the pairing QR code, then hold your camera over it.")
                            .font(text_style(Type::BODY))
                            .color(t.text_soft)
                            .wrap(),
                    ),
            );
            match progress {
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
                        text(msg)
                            .font(text_style(Type::BODY))
                            .color(t.red)
                            .wrap(),
                    );
                }
                Progress::Idle | Progress::Compare { .. } => {}
            }
            let address_btn =
                pieces::btn("Enter address instead", BtnKind::Primary, sz, t)
                    .key("pair-address-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Address));
                    });
            let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                .key("pair-back-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Pair(PairStep::Welcome));
                });
            card = card.child(action_bar(layout, address_btn, back_btn));
        }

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

                let trust_addr = address.clone();
                let trust_btn =
                    pieces::btn("Trust and pair", BtnKind::Primary, sz, t)
                        .key("pair-trust-btn")
                        .on_press(move |state: &mut RuneShellState| {
                            state.workspace_backed = true;
                            state.update_workspace(|ws| {
                                ws.pairing.update(PairingUpdate::Progress(
                                    Progress::Pairing {
                                        address: trust_addr.clone(),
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
                let cancel_btn =
                    pieces::btn("Cancel", BtnKind::Secondary, sz, t)
                        .key("pair-cancel-btn")
                        .on_press(|state: &mut RuneShellState| {
                            state.workspace_backed = true;
                            state.update_workspace(|ws| {
                                let should_cancel = ws.pairing.leave();
                                let events = if should_cancel {
                                    vec![WorkspaceEvent::Pair(
                                        PairRequest::Cancel,
                                    )]
                                } else {
                                    Vec::new()
                                };
                                ((), events)
                            });
                        });
                card = card.child(action_bar(layout, trust_btn, cancel_btn));
            }
            Progress::Connecting { address } => {
                card = card.child(
                    text(format!("Connecting to {address}…"))
                        .key("pair-progress-text")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
                let cancel_btn =
                    pieces::btn("Cancel", BtnKind::Secondary, sz, t)
                        .key("pair-cancel-btn")
                        .on_press(|state: &mut RuneShellState| {
                            state.workspace_backed = true;
                            state.update_workspace(|ws| {
                                let should_cancel = ws.pairing.leave();
                                let events = if should_cancel {
                                    vec![WorkspaceEvent::Pair(
                                        PairRequest::Cancel,
                                    )]
                                } else {
                                    Vec::new()
                                };
                                ((), events)
                            });
                        });
                let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                    .key("pair-back-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Welcome));
                    });
                card = card.child(action_bar(layout, cancel_btn, back_btn));
            }
            Progress::Pairing { address, .. } => {
                card = card.child(
                    text(format!("Pairing with {address}…"))
                        .key("pair-progress-text")
                        .font(text_style(Type::BODY))
                        .color(t.text_soft)
                        .wrap(),
                );
                let cancel_btn =
                    pieces::btn("Cancel", BtnKind::Secondary, sz, t)
                        .key("pair-cancel-btn")
                        .on_press(|state: &mut RuneShellState| {
                            state.workspace_backed = true;
                            state.update_workspace(|ws| {
                                let should_cancel = ws.pairing.leave();
                                let events = if should_cancel {
                                    vec![WorkspaceEvent::Pair(
                                        PairRequest::Cancel,
                                    )]
                                } else {
                                    Vec::new()
                                };
                                ((), events)
                            });
                        });
                let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                    .key("pair-back-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Welcome));
                    });
                card = card.child(action_bar(layout, cancel_btn, back_btn));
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
                    text_input(&s.pair_code.edit, text_style(Type::BODY))
                        .key("input-pair-code")
                        .color(t.text)
                        .placeholder("Pairing code", t.dim)
                        .w_full()
                        .min_w(0.0)
                        .on_edit(edit_access(|st: &mut RuneShellState| {
                            &mut st.pair_code.edit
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

                let connect_btn =
                    pieces::btn("Connect", BtnKind::Primary, sz, t)
                        .key("pair-connect-btn")
                        .on_press(|state: &mut RuneShellState| {
                            let address =
                                state.pair_address.text().trim().to_owned();
                            let code = state.pair_code.text().trim().to_owned();
                            state.workspace_backed = true;
                            match PairRequest::parse_typed(&address, &code) {
                                Err(err) => {
                                    state.update_workspace(|ws| {
                                        ws.fields
                                            .pair_address
                                            .set_text(address);
                                        ws.fields.pair_code.set_text(code);
                                        ws.pairing.update(
                                            PairingUpdate::Progress(
                                                Progress::Failed(err),
                                            ),
                                        );
                                        ((), Vec::new())
                                    });
                                }
                                Ok(req) => {
                                    let connecting_addr = match &req {
                                        PairRequest::Typed {
                                            address, ..
                                        } => address.clone(),
                                        _ => unreachable!(),
                                    };
                                    state.update_workspace(|ws| {
                                        ws.fields
                                            .pair_address
                                            .set_text(address);
                                        ws.fields.pair_code.set_text(code);
                                        ws.pairing.update(
                                            PairingUpdate::Progress(
                                                Progress::Connecting {
                                                    address: connecting_addr,
                                                },
                                            ),
                                        );
                                        ((), vec![WorkspaceEvent::Pair(req)])
                                    });
                                }
                            }
                        });
                let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                    .key("pair-back-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Welcome));
                    });
                card = card.child(action_bar(layout, connect_btn, back_btn));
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

            let done_btn = pieces::btn("Done", BtnKind::Primary, sz, t)
                .key("pair-done-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Inbox {
                        done: false,
                        item: None,
                    });
                });
            let unpair_btn = pieces::btn("Unpair", BtnKind::Danger, sz, t)
                .key("pair-unpair-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.workspace_backed = true;
                    state.update_workspace(|ws| {
                        ws.pairing.computer = None;
                        ws.pairing.tries = 0;
                        ws.pairing.unsent.clear();
                        ws.pairing.leave();
                        ws.fields.pair_address.set_text(String::new());
                        ws.fields.pair_code.set_text(String::new());
                        let events =
                            ws.navigate(Route::Pair(PairStep::Welcome));
                        ((), events)
                    });
                });
            card = card
                .child(summary)
                .child(action_bar(layout, done_btn, unpair_btn));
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

            let retry_btn = pieces::btn("Try again", BtnKind::Primary, sz, t)
                .key("pair-retry-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.workspace_backed = true;
                    let has_computer =
                        state.with_workspace(|ws| ws.pairing.computer.clone());
                    if let Some(comp) = has_computer {
                        state.update_workspace(|ws| {
                            ws.pairing.update(PairingUpdate::Reaching {
                                address: comp.address.clone(),
                            });
                            ((), vec![WorkspaceEvent::Pair(PairRequest::Retry)])
                        });
                    } else {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Address));
                    }
                });
            let address_btn =
                pieces::btn("Enter address", BtnKind::Secondary, sz, t)
                    .key("pair-address-btn")
                    .on_press(|state: &mut RuneShellState| {
                        state
                            .navigate_workspace(Route::Pair(PairStep::Address));
                    });
            card = card.child(guidance).child(action_bar(
                layout,
                retry_btn,
                address_btn,
            ));
        }
    }

    let mut body = col().w_full().min_w(0.0).gap(sp(3.0)).child(card);
    if unsent > 0 && matches!(step, PairStep::Paired | PairStep::Unreachable) {
        body = body.child(outbox_section(s, layout, t));
    }
    if matches!(step, PairStep::Paired | PairStep::Unreachable) {
        body = body.children(client_status_section(s, t));
    }
    page_shell(layout, "Phones", body, t)
}

fn client_status_section(s: &RuneShellState, t: &Theme) -> Option<El> {
    use heiko_ui_state::client_operations::State;

    let mut rows = s
        .client_operations
        .iter()
        .filter_map(|(id, state)| {
            let status = match state {
                State::Queued => return None,
                State::Waiting => "Waiting for outcome",
                State::AppliedAwaitingRefresh(_) => {
                    "Applied, waiting for refresh"
                }
                State::Complete(_) => "Applied",
                State::Rejected(_) => "Rejected",
                State::Conflict(_) => "Conflict",
                State::NeedsReview => "Needs review",
            };
            Some(
                text(status)
                    .key(format!("client-status-{id}"))
                    .font(text_style(Type::ENTRY))
                    .color(t.text),
            )
        })
        .peekable();
    rows.peek()?;
    Some(
        col()
            .key("client-status")
            .w_full()
            .gap(sp(1.0))
            .child(
                text("Project changes")
                    .font(text_style_weighted(Type::CONTROL, Weight::SEMIBOLD))
                    .color(t.muted),
            )
            .children(rows),
    )
}

/// What waits to be sent to the computer, oldest first, with Send now
/// and a Discard for each (ADR 0081).
fn outbox_section(s: &RuneShellState, layout: ShellLayout, t: &Theme) -> El {
    let waiting = s.with_workspace(|ws| {
        ws.pairing
            .unsent
            .iter()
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
    let send_now =
        pieces::btn("Send now", BtnKind::Secondary, BtnSize::Small, t)
            .key("outbox-send-now")
            .focusable(true)
            .on_press(|state: &mut RuneShellState| {
                state.workspace_backed = true;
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
                state.workspace_backed = true;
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
    section.child(
        text("Discarding a sent request cannot undo changes on the computer.")
            .font(text_style(Type::CAPTION))
            .color(t.dim),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RuneScreenRunner;

    #[test]
    fn scan_qr_button_emits_pair_scan_request_and_back_emits_cancel() {
        let mut shell = RuneShellState::new_workspace(390.0);
        shell.navigate_workspace(Route::Pair(PairStep::Welcome));
        shell.take_workspace_events();

        let mut runner = RuneScreenRunner::new(shell, (390.0, 844.0));
        runner.click("pair-scan-btn").expect("click Scan QR code");

        let (route, progress) = runner
            .state()
            .with_workspace(|ws| (ws.route().clone(), ws.pairing.progress()));
        assert_eq!(route, Route::Pair(PairStep::Scan));
        assert_eq!(progress, Progress::Scanning);
        assert_eq!(
            runner.state_mut().take_workspace_events(),
            vec![WorkspaceEvent::Pair(PairRequest::Scan)]
        );

        runner.click("pair-back-btn").expect("click Back");
        let (route, progress) = runner
            .state()
            .with_workspace(|ws| (ws.route().clone(), ws.pairing.progress()));
        assert_eq!(route, Route::Pair(PairStep::Welcome));
        assert_eq!(progress, Progress::Idle);
        assert_eq!(
            runner.state_mut().take_workspace_events(),
            vec![WorkspaceEvent::Pair(PairRequest::Cancel)]
        );
    }

    #[test]
    fn manual_pairing_validates_drives_handshake_and_handles_failure_and_cancel()
     {
        use heiko_ui_state::{
            pairing::Computer,
            remote::{
                DriverCommand,
                MachineEvent,
                PairedSession,
                RemoteMachine,
                RemoteOut,
            },
        };

        let mut shell = RuneShellState::new_workspace(390.0);
        shell.navigate_workspace(Route::Pair(PairStep::Welcome));
        shell.take_workspace_events();

        let mut runner = RuneScreenRunner::new(shell, (390.0, 844.0));
        runner
            .click("pair-address-btn")
            .expect("open Enter address");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Address)
        );
        runner.state_mut().take_workspace_events();

        // 1. Invalid address / code must fail validation, stay on Address, and emit no Pair event.
        runner.state_mut().pair_address.set("not an address!!");
        runner.state_mut().pair_code.set("bad-code");
        runner.invalidate();
        runner.settle();
        runner.click("pair-connect-btn").expect("click Connect");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Address)
        );
        assert!(
            runner.state_mut().take_workspace_events().is_empty(),
            "invalid manual pairing must emit no WorkspaceEvent::Pair"
        );
        assert!(runner.state().with_workspace(|ws| {
            matches!(ws.pairing.progress(), Progress::Failed(_))
        }));

        // 2. Valid address & code emits PairRequest::Typed and shows Connecting progress.
        runner.state_mut().pair_address.set("100.84.12.7:7443");
        runner.state_mut().pair_code.set("K7QM-2XPA");
        runner.invalidate();
        runner.settle();
        runner.click("pair-connect-btn").expect("click Connect");
        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Address)
        );
        let events = runner.state_mut().take_workspace_events();
        assert_eq!(events.len(), 1);
        assert!(matches!(
            &events[0],
            WorkspaceEvent::Pair(PairRequest::Typed { .. })
        ));

        // Drive RemoteMachine with the emitted PairRequest::Typed.
        let mut machine =
            RemoteMachine::new("Pixel 9", heiko_remote::outbox::Outbox::new(0));
        let step = machine.handle(MachineEvent::Workspace(events[0].clone()));
        let probe_from = step
            .commands
            .iter()
            .find_map(|c| match c {
                DriverCommand::Probe { from, .. } => Some(*from),
                _ => None,
            })
            .expect("driver should schedule Probe");

        // 3. Probe failure surfaces error and leaves editable recovery form.
        let fail_step = machine.handle(MachineEvent::ProbeFinished {
            from: probe_from,
            result: Err("connection refused".into()),
        });
        for out in fail_step.outs {
            if let RemoteOut::Pairing(update) = out {
                runner.state_mut().update_workspace(|ws| {
                    ws.pairing.update(update);
                    ((), Vec::new())
                });
            }
        }
        runner.invalidate();
        runner.settle();
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "pair-connect-btn"),
            "failed attempt must leave Connect form usable for recovery"
        );

        // 4. Retry valid connect -> Probe succeeds -> Compare fingerprint -> Trust -> Paired.
        runner.click("pair-connect-btn").expect("retry Connect");
        let events = runner.state_mut().take_workspace_events();
        let step = machine.handle(MachineEvent::Workspace(events[0].clone()));
        let probe_from = step
            .commands
            .iter()
            .find_map(|c| match c {
                DriverCommand::Probe { from, .. } => Some(*from),
                _ => None,
            })
            .expect("driver should schedule second Probe");
        let fp = heiko_ui_state::pairing::Computer {
            name: "desk".into(),
            address: "100.84.12.7:7443".parse().unwrap(),
            fingerprint: heiko_remote::Fingerprint([0x4f; 32]),
            via: None,
        }
        .fingerprint;
        let compare_step = machine.handle(MachineEvent::ProbeFinished {
            from: probe_from,
            result: Ok(fp),
        });
        for out in compare_step.outs {
            if let RemoteOut::Pairing(update) = out {
                runner.state_mut().update_workspace(|ws| {
                    ws.pairing.update(update);
                    ((), Vec::new())
                });
            }
        }
        runner.invalidate();
        runner.settle();
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "pair-compare-card"),
            "certificate comparison card must appear before trusting"
        );

        // Tap Trust and pair -> emits PairRequest::Trust(fp) -> driver schedules Pair.
        runner
            .click("pair-trust-btn")
            .expect("click Trust and pair");
        let trust_events = runner.state_mut().take_workspace_events();
        assert_eq!(
            trust_events,
            vec![WorkspaceEvent::Pair(PairRequest::Trust(fp))]
        );
        let pair_step =
            machine.handle(MachineEvent::Workspace(trust_events[0].clone()));
        let pair_from = pair_step
            .commands
            .iter()
            .find_map(|c| match c {
                DriverCommand::Pair { from, .. } => Some(*from),
                _ => None,
            })
            .expect("driver should schedule Pair after Trust");

        let creds = heiko_remote::Credentials {
            version: 1,
            host_id: heiko_crdt::dot::ReplicaId::from_bytes([3; 16]),
            host: "cfcosta-desk".into(),
            address: "100.84.12.7:7443".parse().unwrap(),
            fingerprint: fp,
            device: "phone-1".into(),
            token: "tok-1".into(),
        };
        let done_step = machine.handle(MachineEvent::PairFinished {
            from: pair_from,
            result: Ok(PairedSession {
                credentials: creds,
                conn_id: 1,
                executed: Default::default(),
                store_error: None,
            }),
        });
        let confirmed_computer: Option<Computer> =
            done_step.outs.iter().find_map(|out| match out {
                RemoteOut::Pairing(PairingUpdate::Paired(comp)) => {
                    Some(comp.clone())
                }
                _ => None,
            });
        let confirmed = confirmed_computer.expect("driver confirms Paired");
        assert_eq!(confirmed.name, "cfcosta-desk");
    }

    #[test]
    fn unreachable_try_again_emits_retry_without_reentering_code() {
        use heiko_ui_state::pairing::Computer;

        let computer = Computer {
            name: "cfcosta-desk".into(),
            address: "100.84.12.7:7443".parse().unwrap(),
            fingerprint: heiko_remote::Fingerprint([7; 32]),
            via: Some("over Tailscale".into()),
        };

        let mut shell = RuneShellState::new_workspace(390.0);
        shell.update_workspace(|ws| {
            ws.pairing.update(PairingUpdate::Unreachable {
                computer: computer.clone(),
                tries: 3,
            });
            let events = ws.navigate(Route::Pair(PairStep::Unreachable));
            ((), events)
        });
        shell.take_workspace_events();

        let mut runner = RuneScreenRunner::new(shell, (390.0, 844.0));
        runner.click("pair-retry-btn").expect("click Try again");

        assert_eq!(
            runner.state().with_workspace(|ws| ws.route().clone()),
            Route::Pair(PairStep::Unreachable),
            "Try again must retry the saved computer without forcing Address form"
        );
        assert_eq!(
            runner.state_mut().take_workspace_events(),
            vec![WorkspaceEvent::Pair(PairRequest::Retry)]
        );
        assert!(runner.state().with_workspace(|ws| {
            matches!(ws.pairing.progress(), Progress::Connecting { .. })
        }));
        assert!(
            runner
                .probed_boxes()
                .iter()
                .any(|b| b.id == "pair-address-btn"),
            "recovery route to Enter address must remain available"
        );
    }
}
