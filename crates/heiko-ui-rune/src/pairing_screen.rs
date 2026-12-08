//! Pairing screen for connecting phones to a computer host.

use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{Theme, Type, radius, size, sp, text_style},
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
            ws.pairing.unsent,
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

        PairStep::Address => {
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
                    text(msg).font(text_style(Type::BODY)).color(t.red).wrap(),
                );
            }

            let connect_btn = pieces::btn("Connect", BtnKind::Primary, sz, t)
                .key("pair-connect-btn")
                .on_press(|state: &mut RuneShellState| {
                    let address = state.pair_address.text().trim().to_owned();
                    let code = state.pair_code.text().trim().to_owned();
                    state.workspace_backed = true;
                    if address.is_empty() || code.is_empty() {
                        state.update_workspace(|ws| {
                            ws.fields.pair_address.set_text(address);
                            ws.fields.pair_code.set_text(code);
                            ws.pairing.update(PairingUpdate::Progress(
                                Progress::Failed(
                                    "Enter both a computer address and a pairing code."
                                        .into(),
                                ),
                            ));
                            ((), Vec::new())
                        });
                    } else {
                        state.update_workspace(|ws| {
                            ws.fields.pair_address.set_text(address);
                            ws.fields.pair_code.set_text(code);
                            ws.pairing
                                .update(PairingUpdate::Progress(Progress::Idle));
                            let events =
                                ws.navigate(Route::Pair(PairStep::Paired));
                            ((), events)
                        });
                    }
                });
            let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                .key("pair-back-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Pair(PairStep::Welcome));
                });
            card = card.child(action_bar(layout, connect_btn, back_btn));
        }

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
            if unsent > 0 {
                summary = summary.child(summary_row(
                    "Pending sync",
                    format!("{unsent} waiting"),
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
                        ws.pairing.unsent = 0;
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
            if let Progress::Failed(msg) = progress {
                guidance = guidance.child(
                    text(msg).font(text_style(Type::BODY)).color(t.red).wrap(),
                );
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
                    state.navigate_workspace(Route::Pair(PairStep::Address));
                });
            let back_btn = pieces::btn("Back", BtnKind::Secondary, sz, t)
                .key("pair-back-btn")
                .on_press(|state: &mut RuneShellState| {
                    state.navigate_workspace(Route::Pair(PairStep::Welcome));
                });
            card = card
                .child(guidance)
                .child(action_bar(layout, retry_btn, back_btn));
        }
    }

    let body = col().w_full().min_w(0.0).gap(sp(3.0)).child(card);
    page_shell(layout, "Phones", body, t)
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
}
