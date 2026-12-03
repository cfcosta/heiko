//! A phone pairing with the heiko on a computer (decision 0013): what to
//! do on the computer, the camera or a typed address, the phone's name
//! once paired, and what to check when the computer does not answer.
//!
//! These are phone screens, in ADR 0075's look: the phone's top bar,
//! then a title, a sentence, rows and the actions under the thumb. A
//! desktop window (`--open pair`) shows them in the content panel, in a
//! column of a phone's width.

use gpui::{
    AnyElement,
    Context,
    Div,
    Hsla,
    SharedString,
    div,
    prelude::*,
    rems,
};

use crate::{
    pairing::{Computer, PairStep, Progress},
    theme::{Design as _, Theme, Type, radius, size, sp, weight},
    ui::{self, BtnKind, BtnSize, SquareLook, State, field, phone_body},
    workspace::Workspace,
};

pub fn render(
    ws: &Workspace,
    step: PairStep,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let body = match step {
        PairStep::Welcome => welcome(t, cx),
        PairStep::Scan => scan(ws, t, cx),
        PairStep::Address => address(ws, t, cx),
        PairStep::Paired => paired(ws, t, cx),
        PairStep::Unreachable => unreachable(ws, t, cx),
    };
    div()
        .size_full()
        .flex()
        .flex_col()
        .bg(t.bg)
        .child(title_bar(ws, step.title(), compact, t, cx))
        .child(
            phone_body("pair-body")
                .typeset(Type::BASE_PHONE)
                .text_color(t.text_soft)
                .when(!compact, |body| body.items_center())
                .child(
                    div()
                        .w_full()
                        .flex_1()
                        .when(!compact, |col| col.max_w(rems(26.25)).py(sp(8.)))
                        .flex()
                        .flex_col()
                        .gap(sp(6.))
                        .child(body),
                ),
        )
        .into_any_element()
}

/// The screen's top bar: the way back when there is one, else heiko's
/// mark, and the screen's title. On a desktop, the panel's bar with
/// heiko's brand and the crumbs.
fn title_bar(
    ws: &Workspace,
    title: &'static str,
    compact: bool,
    t: &Theme,
    cx: &mut Context<Workspace>,
) -> Div {
    if !compact {
        return ui::top_bar(t)
            .pl(sp(3.5))
            .child(ui::brand(t).mb(size::NONE))
            .child(ui::crumbs(None, &["Phone".into(), title.into()], t));
    }
    let leading = if ws.can_go_back() {
        div()
            .id("task-back")
            .cursor_pointer()
            .child(ui::phone_back("Back", t))
            .on_click(cx.listener(|ws, _, _, cx| ws.back(cx)))
            .into_any_element()
    } else {
        ui::brand_mark(t).into_any_element()
    };
    ui::phone_top_bar(
        leading,
        Some(div().truncate().child(title).into_any_element()),
        Vec::new(),
        t,
    )
}

/// A screen's title and the sentence under it.
fn heading_block(text: String, sub: &str, t: &Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(sp(2.5))
        .child(ui::page_title(text, true, t))
        .child(ui::description(sub.to_owned(), t))
}

/// The screen's main action, as wide as the phone.
fn primary(
    id: &'static str,
    label: &'static str,
    t: &Theme,
) -> gpui::Stateful<Div> {
    div().id(id).w_full().flex().flex_col().child(ui::btn(
        label,
        BtnKind::Primary,
        BtnSize::Touch,
        t,
    ))
}

/// Another action: a ghost button, as easy to hit.
fn secondary(
    id: &'static str,
    label: &'static str,
    t: &Theme,
) -> gpui::Stateful<Div> {
    div().id(id).w_full().flex().flex_col().child(ui::btn(
        label,
        BtnKind::Ghost,
        BtnSize::Touch,
        t,
    ))
}

/// A heading over a group of rows.
fn group(heading: &'static str, t: &Theme) -> Div {
    div()
        .pb(sp(2.))
        .border_b_1()
        .border_color(t.border)
        .child(ui::sub_heading(heading, t))
}

/// A number in its square, at a row's left.
fn number(n: usize, t: &Theme) -> Div {
    ui::project_square((n + 1).to_string(), SquareLook::Dim, t)
}

/// A row over a line: what stands at its left, and its lines.
fn row(lead: impl IntoElement, lines: Div, t: &Theme) -> Div {
    div()
        .flex()
        .items_start()
        .gap(sp(3.))
        .py(sp(3.))
        .border_b_1()
        .border_color(t.border)
        .child(div().flex_shrink_0().child(lead))
        .child(
            lines
                .flex_1()
                .min_w(rems(0.))
                .flex()
                .flex_col()
                .gap(sp(0.5)),
        )
}

/// Something under way: the working icon and what it is.
fn working(text: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(sp(2.5))
        .min_h(size::BUTTON_TOUCH)
        .text_color(t.text_soft)
        .child(ui::status_icon(State::Working, t))
        .child(div().flex_1().min_w(rems(0.)).child(text.into()))
}

/// Takes what room is left, so the actions sit at the bottom, under
/// the thumb.
fn spacer() -> Div {
    div().flex_1()
}

fn welcome(t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let steps = [
        "Open heiko › Phones",
        "Turn on Allow phones",
        "Show the pairing code",
    ];
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(sp(7.))
        .pt(sp(4.))
        .child(div().flex().child(ui::brand(t)))
        .child(heading_block(
            "heiko, from your phone".into(),
            "Connect to the heiko running on your computer. Your runs work \
             there, with your repositories, tools and sign-ins. This \
             phone shows and steers them.",
            t,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .child(group("On your computer", t))
                .children(steps.into_iter().enumerate().map(|(n, step)| {
                    row(
                        number(n, t),
                        div().text_color(t.text).child(step),
                        t,
                    )
                })),
        )
        .child(spacer())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.5))
                .child(primary("pair-scan", "Scan pairing code", t).on_click(
                    cx.listener(|ws, _, _, cx| ws.scan_pairing_code(cx)),
                ))
                .child(
                    secondary("pair-type", "Enter the address instead", t)
                        .on_click(
                            cx.listener(|ws, _, _, cx| ws.type_address(cx)),
                        ),
                ),
        )
}

/// A step of connecting, as a row: met, under way, or not reached yet,
/// as its icon says.
fn check(state: State, text: &str, detail: Option<String>, t: &Theme) -> Div {
    let (ink, strong): (Hsla, bool) = match state {
        State::Met => (t.text, true),
        State::Working => (t.text, false),
        _ => (t.dim, false),
    };
    row(
        ui::status_icon(state, t),
        div()
            .child(
                div()
                    .text_color(ink)
                    .when(strong, |text| text.font_weight(weight::EMPHASIS))
                    .child(text.to_owned()),
            )
            .children(detail.map(|d| ui::num(d, t).text_color(t.dim))),
        t,
    )
}

/// The camera's frame: the card's fill with four violet corner
/// brackets. heiko's viewfinder opens over this screen and reads the
/// code; this stands in for it once it closes.
fn viewfinder(t: &Theme) -> Div {
    let corner = |top: bool, left: bool| {
        let side = rems(0.125);
        let mark = div()
            .absolute()
            .size(rems(2.25))
            .border_color(t.accent_text);
        let mark = if top {
            mark.top_0().border_t(side)
        } else {
            mark.bottom_0().border_b(side)
        };
        if left {
            mark.left_0().border_l(side)
        } else {
            mark.right_0().border_r(side)
        }
    };
    div()
        .h(rems(20.))
        .flex()
        .items_center()
        .justify_center()
        .bg(t.card)
        .border_1()
        .border_color(t.border)
        .rounded(radius::CARD)
        .child(
            div()
                .relative()
                .size(rems(13.75))
                .flex()
                .items_center()
                .justify_center()
                .p(sp(8.))
                .child(corner(true, true))
                .child(corner(true, false))
                .child(corner(false, true))
                .child(corner(false, false))
                .child(
                    div()
                        .typeset(Type::SMALL)
                        .text_color(t.text_soft)
                        .text_center()
                        .child("Point the camera at the code on your computer"),
                ),
        )
}

fn scan(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let progress = &ws.pairing.progress();
    let (found, certificate, pairing) = match progress {
        Progress::Connecting { address } => (
            (State::Working, Some(address.to_string())),
            (State::Idle, None),
            State::Idle,
        ),
        Progress::Compare {
            address,
            fingerprint,
        }
        | Progress::Pairing {
            address,
            fingerprint,
        } => (
            (State::Met, Some(address.to_string())),
            (State::Met, Some(fingerprint.short())),
            State::Working,
        ),
        _ => ((State::Idle, None), (State::Idle, None), State::Idle),
    };
    let failed = match progress {
        Progress::Failed(error) => Some(error.clone()),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(4.5))
        .child(viewfinder(t))
        .child(
            div()
                .flex()
                .flex_col()
                .child(group("Pairing", t))
                .child(check(found.0, "Found heiko", found.1, t))
                .child(check(
                    certificate.0,
                    "Certificate matches the code",
                    certificate.1,
                    t,
                ))
                .child(check(pairing, "Pairing…", None, t)),
        )
        .when_some(failed, |col, error| {
            col.child(ui::error_line(error, t))
                .child(primary("pair-rescan", "Scan again", t).on_click(
                    cx.listener(|ws, _, _, cx| ws.scan_pairing_code(cx)),
                ))
                // Without the camera, as when it is not allowed.
                .child(
                    secondary(
                        "pair-rescan-type",
                        "Enter the address instead",
                        t,
                    )
                    .on_click(cx.listener(|ws, _, _, cx| ws.type_address(cx))),
                )
        })
        .child(
            div()
                .typeset(Type::SMALL.leading(1.55))
                .text_color(t.dim)
                .child(
                    "The code works once and expires in a few minutes. If the \
                 certificate doesn't match, heiko stops here and tells you.",
                ),
        )
}

fn address(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let connect = || {
        primary("pair-connect", "Connect", t)
            .on_click(cx.listener(|ws, _, _, cx| ws.connect_typed(cx)))
    };
    let status = match &ws.pairing.progress() {
        Progress::Idle | Progress::Scanning => connect().into_any_element(),
        Progress::Connecting { address } => {
            working(format!("Connecting to {address}…"), t).into_any_element()
        }
        Progress::Compare { fingerprint, .. } => div()
            .flex()
            .flex_col()
            .gap(sp(3.))
            .child(group("Certificate", t))
            .child(
                div()
                    .text_color(t.text)
                    .font_weight(weight::EMPHASIS)
                    .child("Does your computer show this certificate?"),
            )
            .child(
                div()
                    .typeset(Type::SMALL)
                    .text_color(t.dim)
                    .child("Compare it with Certificate under Pair a phone."),
            )
            .child(
                // Two columns of four, as the computer shows it.
                div().flex().flex_wrap().gap_y(sp(1.)).children(
                    fingerprint
                        .lines()
                        .into_iter()
                        .map(|line| ui::num(line, t).text_color(t.text).w_1_2()),
                ),
            )
            .child(
                primary("pair-trust", "It matches", t).mt(sp(2.)).on_click(
                    cx.listener(|ws, _, _, cx| ws.trust_certificate(cx)),
                ),
            )
            .child(secondary("pair-distrust", "It doesn't", t).on_click(
                cx.listener(|ws, _, _, cx| ws.distrust_certificate(cx)),
            ))
            .into_any_element(),
        Progress::Pairing { .. } => working("Pairing…", t).into_any_element(),
        Progress::Failed(error) => div()
            .flex()
            .flex_col()
            .gap(sp(3.))
            .child(ui::error_line(error.clone(), t))
            .child(connect())
            .into_any_element(),
    };
    div()
        .flex()
        .flex_col()
        .gap(sp(5.))
        .child(heading_block(
            "Pair by address".into(),
            "Type the address and the code your computer shows under Pair a \
             phone. With no QR code to check it against, you compare the \
             certificate yourself.",
            t,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(ui::sub_heading("Address", t))
                .child(field(&ws.pair_address, true, t)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(ui::sub_heading("Pairing code", t))
                .child(field(&ws.pair_code, true, t)),
        )
        .child(status)
}

fn computer_name(computer: Option<&Computer>) -> String {
    computer.map_or_else(|| "your computer".into(), |c| c.name.clone())
}

fn paired(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let computer = ws.pairing.computer.as_ref();
    let details = computer.map(|c| {
        let mut rows = vec![
            ui::prop_row("Computer", div().child(c.name.clone()), t),
            ui::prop_row("Address", ui::num(c.address.to_string(), t), t),
        ];
        if let Some(via) = &c.via {
            rows.push(ui::prop_row("Reaches it", div().child(via.clone()), t));
        }
        rows.push(ui::prop_row(
            "Certificate",
            ui::num(c.fingerprint.short(), t),
            t,
        ));
        ui::prop_group(
            Some("Computer".into()),
            rows.into_iter().map(IntoElement::into_any_element).collect(),
            t,
        )
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(sp(6.))
        .pt(sp(4.))
        .child(div().flex().child(ui::status_icon(State::Met, t)))
        .child(heading_block(
            format!("Paired with {}", computer_name(computer)),
            "This phone now has its own key, kept in its keystore. You can \
             revoke it from your computer at any time.",
            t,
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(ui::sub_heading(
                    "This phone's name, as your computer lists it",
                    t,
                ))
                .child(field(&ws.phone_name, false, t)),
        )
        .children(details)
        .child(spacer())
        .child(
            primary("pair-open", "Open heiko", t)
                .on_click(cx.listener(|ws, _, _, cx| ws.open_heiko(cx))),
        )
}

fn unreachable(ws: &Workspace, t: &Theme, cx: &mut Context<Workspace>) -> Div {
    let pairing = &ws.pairing;
    let computer = pairing.computer.as_ref();
    let checks = [
        (
            "Is heiko open on your computer?",
            "Phones reach heiko only while the app runs.",
        ),
        ("Is Allow phones on?", "heiko › Phones on your computer."),
        ("Away from home?", "Connect your VPN on this phone."),
    ];
    let tries = match pairing.tries {
        1 => "1 try".to_owned(),
        n => format!("{n} tries"),
    };
    let failed = match pairing.progress() {
        Progress::Failed(reason) => Some(reason),
        _ => None,
    };
    div()
        .flex()
        .flex_col()
        .flex_1()
        .gap(sp(5.))
        .pt(sp(4.))
        .child(div().flex().child(ui::status_icon(State::Failing, t)))
        .when_some(failed, |col, error| col.child(ui::error_line(error, t)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.))
                .child(
                    ui::page_title(
                        format!("Can't reach {}", computer_name(computer)),
                        true,
                        t,
                    ),
                )
                .children(computer.map(|c| {
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(sp(1.))
                        .typeset(Type::SMALL)
                        .text_color(t.dim)
                        .child(ui::num(c.address.to_string(), t))
                        .child(format!("didn't answer after {tries}."))
                })),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .child(group("Check", t))
                .children(checks.into_iter().enumerate().map(
                    |(n, (ask, hint))| {
                        row(
                            number(n, t),
                            div()
                                .child(div().text_color(t.text).child(ask))
                                .child(
                                    div()
                                        .typeset(Type::CAPTION)
                                        .text_color(t.dim)
                                        .child(hint),
                                ),
                            t,
                        )
                    },
                )),
        )
        .child(
            div()
                .typeset(Type::SMALL.leading(1.55))
                .text_color(t.dim)
                .child(
                    "If heiko says this phone was revoked, pair it again \
                     with a new code.",
                ),
        )
        .child(spacer())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(sp(2.5))
                .child(if pairing.busy() {
                    working(
                        format!("Connecting to {}…", computer_name(computer)),
                        t,
                    )
                    .into_any_element()
                } else {
                    primary("pair-retry", "Try again", t)
                        .on_click(
                            cx.listener(|ws, _, _, cx| ws.retry_connection(cx)),
                        )
                        .into_any_element()
                })
                .child(secondary("pair-again", "Pair again", t).on_click(
                    cx.listener(|ws, _, _, cx| ws.scan_pairing_code(cx)),
                )),
        )
}
