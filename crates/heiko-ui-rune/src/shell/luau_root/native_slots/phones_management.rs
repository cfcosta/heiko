// Trusted native pairing display slot for the computer's Phones page (#366).
//
// Only available on the computer itself (`is_computer_local`). Pairing code
// material (`code.text`, `code.secret`, `code.certificate`, `code.lines`)
// is rendered exclusively inside [`PAIRING_SLOT`].
use std::{
    collections::{BTreeMap, BTreeSet},
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_ui_client::bridge::{
    UiStateSnapshot,
    state::setup::{PairedPhoneRow, PhoneAddressRow, PhonesManagementState},
};
use heiko_ui_data::ticker;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    qr::Matrix,
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_plugin::phones::{
    Act,
    Listener,
    NAME,
    PAGE,
    PhonesData,
    ShownCode,
};
use heiko_ui_state::route::Route;
use rune::{El, col, el, row, text};

use crate::{
    shell::luau_root::{
        ContentFrame,
        canonical_digest as digest,
        display_capped as capped,
        plugin_helpers::{
            catalog_plugin_data,
            emit_plugin_act,
            is_desktop_local,
        },
    },
    state::RuneShellState,
};

pub(crate) const PAIRING_SLOT: &str = "native/phones-pairing";

const QR_KEY: &str = "phones-pairing-qr";
const QR_SIZE: f32 = 180.0;
const CERTIFICATE_GROUPS: usize = 3;
/// Only the pairing slot holds the code. No pairing material enters Luau.
#[derive(PartialEq)]
pub(crate) struct PairingSlot(ShownCode);

struct Page {
    view: PhonesManagementState,
    choices: BTreeMap<String, Act>,
    slot: Option<PairingSlot>,
}

fn when(stamp: &str) -> String {
    stamp
        .get(..16)
        .map_or_else(|| capped(stamp, 64), |minute| minute.replace('T', " "))
}

fn current(state: &RuneShellState) -> Option<PhonesData> {
    if !is_desktop_local(state, false) {
        return None;
    }
    state.with_workspace(|ws| match ws.route() {
        Route::Plugin { plugin, page, .. }
            if plugin == NAME && page == PAGE =>
        {
            catalog_plugin_data(ws, NAME)
        }
        _ => None,
    })
}

impl Page {
    fn new(data: PhonesData) -> Self {
        let allowed = data.listener.allowed();
        let (slot, devices, error) = match data.listener {
            Listener::Listening(bound) => {
                (Some(PairingSlot(bound.code)), bound.paired, None)
            }
            Listener::Failed { error } => {
                (None, Vec::new(), Some(capped(&error, 240)))
            }
            Listener::Starting | Listener::Off => (None, Vec::new(), None),
        };
        let address = slot.as_ref().map(|slot| slot.0.address);
        let mut choices = BTreeMap::new();
        let mut seen = BTreeSet::new();
        let mut addresses = Vec::new();
        if allowed {
            for addr in data.addresses.into_iter().take(64) {
                let id = digest(("phones-address", &addr.ip));
                if !seen.insert(id.clone()) {
                    continue;
                }
                let active = address.is_some_and(|a| a.ip() == addr.ip);
                addresses.push(PhoneAddressRow {
                    id: id.clone(),
                    label: capped(&addr.label, 80),
                    ip: addr.ip.to_string(),
                    active,
                });
                if !active {
                    choices.insert(id, Act::ListenOn { ip: addr.ip });
                }
            }
        }
        let mut paired = Vec::new();
        for device in devices.into_iter().take(256) {
            // Display time is rounded to a minute. Bind the control to the full pairing.
            let id = digest(("phones-device", &device.id, &device.paired_at));
            if !seen.insert(id.clone()) {
                continue;
            }
            paired.push(PairedPhoneRow {
                id: id.clone(),
                name: capped(&device.name, 120),
                paired_at: when(&device.paired_at),
                last_seen: device.last_seen.as_deref().map(when),
            });
            choices.insert(id, Act::Revoke { id: device.id });
        }
        Self {
            view: PhonesManagementState {
                allowed,
                listening: address.map(|a| a.to_string()),
                error,
                addresses,
                paired,
            },
            slot,
            choices,
        }
    }
}

pub(crate) fn capture(
    state: &RuneShellState,
    snapshot: &mut UiStateSnapshot,
) -> Option<PairingSlot> {
    let page = Page::new(current(state)?);
    snapshot.insert_domain(
        "phones_management",
        serde_json::to_value(page.view).expect("phone screen is serializable"),
    );
    page.slot
}

fn send(state: &mut RuneShellState, action: Act) {
    emit_plugin_act(
        state,
        NAME,
        serde_json::to_value(action).expect("phone command is serializable"),
    );
}

pub(crate) fn allow(state: &mut RuneShellState, allow: bool) {
    if current(state).is_some_and(|data| data.listener.allowed() != allow) {
        send(state, Act::Allow { allow });
    }
}

pub(crate) fn choose(state: &mut RuneShellState, id: &str) {
    if let Some(action) =
        current(state).and_then(|data| Page::new(data).choices.remove(id))
    {
        send(state, action);
    }
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl PairingSlot {
    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> Option<El> {
        if !is_desktop_local(state, false) {
            return None;
        }
        let now_ms = current_time_ms();
        let theme = frame.theme;
        let width = frame.viewport.0.max(220.0);
        let code = &self.0;
        if code.expires <= now_ms {
            return Some(col().w_full().min_w(0.0).gap(sp(2.0))
                .child(draw_header(Vec::new(), Some(draw_new_code_button(theme)),theme))
                .child(text("Pairing code expired. Generate a new code to pair a phone.")
                    .font(text_style(Type::SMALL)).color(theme.muted).wrap().shrink()));
        }

        let header = draw_header(
            vec![
                text("expires")
                    .font(mono_style(12.0, Weight::NORMAL))
                    .color(theme.dim),
                text(ticker::due(code.expires, now_ms))
                    .key("code-expires")
                    .font(mono_style(12.0, Weight::NORMAL))
                    .color(theme.dim),
            ],
            Some(draw_new_code_button(theme)),
            theme,
        );

        let mut details = col()
            .w_full()
            .min_w(0.0)
            .gap(sp(3.0))
            .child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .gap(sp(1.0))
                    .child(
                        text("Code")
                            .font(text_style_weighted(
                                Type::CAPTION,
                                Weight::SEMIBOLD,
                            ))
                            .color(theme.muted),
                    )
                    .child(
                        text(code.secret.clone())
                            .font(text_style(Type::FIGURE))
                            .color(theme.bright)
                            .truncate()
                            .shrink(),
                    )
                    .child(
                        text("In heiko on your phone, tap Scan pairing code.")
                            .font(text_style(Type::BODY))
                            .color(theme.text)
                            .wrap()
                            .shrink(),
                    ),
            )
            .child(
                col()
                    .w_full()
                    .min_w(0.0)
                    .child(draw_kv_row(
                        "Address",
                        &code.address.to_string(),
                        width,
                        theme,
                    ))
                    .child(draw_kv_row(
                        "Certificate",
                        &code.certificate,
                        width,
                        theme,
                    )),
            );

        if !code.lines.is_empty() {
            details =
                details.child(col().w_full().min_w(0.0).gap(sp(0.5)).children(
                    code.lines.chunks(CERTIFICATE_GROUPS).map(|groups| {
                        text(groups.join(" "))
                            .font(mono_style(12.0, Weight::NORMAL))
                            .color(theme.dim)
                            .wrap_anywhere()
                            .shrink()
                    }),
                ));
        }

        Some(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(header)
                .child(
                    Matrix::encode(&code.text)
                        .and_then(|qr| qr.render(QR_SIZE.min(width)))
                        .map(|image| image.key(QR_KEY))
                        .unwrap_or_else(|| {
                            text("Enter the address and code on your phone.")
                        }),
                )
                .child(details),
        )
    }
}

fn draw_new_code_button(theme: &Theme) -> El {
    pieces::btn("New code", BtnKind::Ghost, BtnSize::Medium, theme)
        .key("phones-pairing-new-code")
        .on_press(|s: &mut RuneShellState| {
            if current(s).is_some_and(|data| data.listener.bound().is_some()) {
                send(s, Act::ShowCode);
            }
        })
}

fn draw_header(meta: Vec<El>, action: Option<El>, theme: &Theme) -> El {
    let left = row()
        .gap(sp(2.0))
        .items_center()
        .min_w(0.0)
        .child(
            text("Pair a phone")
                .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
                .color(theme.bright),
        )
        .children(meta);
    let mut bar = row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .justify_between()
        .gap(sp(2.0))
        .child(left);
    if let Some(btn) = action {
        bar = bar.child(btn);
    }
    bar
}

fn draw_kv_row(
    key: &str,
    value: &str,
    available_width: f32,
    theme: &Theme,
) -> El {
    row()
        .w_full()
        .min_w(0.0)
        .min_h(size::PROP_ROW)
        .py(sp(1.5))
        .gap(sp(3.0))
        .items_center()
        .border_sides([0.0, 0.0, size::LINE, 0.0], theme.hairline)
        .child(
            el().w(size::PROP_NAME.min(available_width * 0.4))
                .min_w(0.0)
                .child(
                    text(key)
                        .font(text_style(Type::CAPTION))
                        .color(theme.dim)
                        .truncate()
                        .shrink(),
                ),
        )
        .child(
            el().grow(1.0).min_w(0.0).child(
                text(value)
                    .font(text_style(Type::SMALL))
                    .color(theme.text)
                    .wrap_anywhere()
                    .shrink(),
            ),
        )
}
