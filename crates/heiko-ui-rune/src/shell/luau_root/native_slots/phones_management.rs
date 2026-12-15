#![allow(dead_code, unused_imports)]
pub(crate) mod types {
    // Bounded read model and actions for the computer's Phones management page (#366).
    //
    // Pairing secret material (`code.text`, `code.secret`, `code.certificate`, `code.lines`)
    // is deliberately excluded from [`View`] and stays inside the trusted native pairing
    // display slot ([`PAIRING_SLOT`]).

    use serde::{Deserialize, Serialize};

    pub const MAX_ADDRESSES: usize = 64;
    pub const MAX_PAIRED: usize = 256;
    pub const PAIRING_SLOT: &str = "native/phones-pairing";

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct AddressRow {
        pub id: String,
        pub label: String,
        pub ip: String,
        pub active: bool,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct PairedRow {
        pub id: String,
        pub revision: String,
        pub name: String,
        pub paired_at: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub last_seen: Option<String>,
    }

    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct View {
        pub revision: String,
        pub allowed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub listening: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub error: Option<String>,
        pub addresses: Vec<AddressRow>,
        pub paired: Vec<PairedRow>,
        pub has_pairing_slot: bool,
    }
}
// Host projection, trusted native pairing display, and actions for the
// computer's Phones page (#366).
//
// Only available on the computer itself (`is_computer_local`). Pairing code
// material (`code.text`, `code.secret`, `code.certificate`, `code.lines`)
// never enters [`View`] and is rendered exclusively inside [`PAIRING_SLOT`].
use std::{
    collections::BTreeMap,
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_ui_data::ticker;
use heiko_ui_kit_rune::{
    pieces::{self, BtnKind, BtnSize},
    theme::{
        Theme,
        Type,
        Weight,
        mono_style,
        radius,
        size,
        sp,
        text_style,
        text_style_weighted,
    },
};
use heiko_ui_state::{route::Route, workspace::headless::HeadlessWorkspace};
use rune::{El, Shape, canvas_with, col, el, row, text};
use serde::Deserialize;
use serde_json::json;
pub(crate) use types::*;

pub(crate) use self::types::{
    AddressRow,
    MAX_ADDRESSES,
    MAX_PAIRED,
    PairedRow,
    View,
};
use crate::{
    shell::luau_root::{
        ContentFrame,
        canonical_digest as digest,
        display_capped as display,
        plugin_helpers::{
            catalog_plugin_data,
            emit_plugin_act,
            is_desktop_local,
        },
    },
    state::RuneShellState,
};

pub(crate) const PLUGIN: &str = "heiko-phones";
pub(crate) const PAGE: &str = "phones";
pub(crate) const PAIRING_SLOT: &str = self::types::PAIRING_SLOT;
pub(crate) const QR_KEY: &str = "phones-pairing-qr";

const QR_SIZE: f32 = 180.0;
const CERTIFICATE_GROUPS: usize = 3;
const SHOW_CODE_ACTION: &str = "show-code";

#[derive(Debug, Clone, Default, Deserialize)]
struct RawPhonesData {
    #[serde(default)]
    allowed: bool,
    #[serde(default)]
    addresses: Vec<RawLocalAddress>,
    #[serde(default)]
    listening: Option<String>,
    #[serde(default)]
    code: Option<RawShownCode>,
    #[serde(default)]
    paired: Vec<RawPaired>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawLocalAddress {
    ip: String,
    label: String,
}

#[derive(Debug, Clone, Deserialize)]
struct RawShownCode {
    text: String,
    address: String,
    secret: String,
    certificate: String,
    #[serde(default)]
    lines: Vec<String>,
    expires: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct RawPaired {
    id: String,
    name: String,
    paired_at: String,
    #[serde(default)]
    last_seen: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct NativeCode {
    text: String,
    address: String,
    secret: String,
    certificate: String,
    lines: Vec<String>,
    expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PairingSurface {
    listening: bool,
    has_error: bool,
    code: Option<NativeCode>,
}

#[derive(PartialEq)]
pub(crate) struct PhonesManagement {
    pub(crate) view: View,
    address_ips: BTreeMap<String, String>,
    paired_ids: BTreeMap<String, String>,
    pairing: Option<PairingSurface>,
}

pub(crate) fn is_computer_local(state: &RuneShellState) -> bool {
    is_desktop_local(state, false)
}

fn current_time_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Formats `2026-09-30T12:03:11Z` as `2026-09-30 12:03`.
fn when(stamp: &str) -> String {
    stamp
        .get(..16)
        .map_or_else(|| stamp.to_owned(), |minute| minute.replace('T', " "))
}

impl PhonesManagement {
    pub(crate) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        Self::capture_at(state, workspace, current_time_ms())
    }

    pub(crate) fn capture_at(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
        now_ms: i64,
    ) -> Option<Self> {
        let Route::Plugin { plugin, page, .. } = workspace.route() else {
            return None;
        };
        if plugin != PLUGIN || page != PAGE || !is_computer_local(state) {
            return None;
        }

        let raw: RawPhonesData =
            catalog_plugin_data(workspace, PLUGIN).unwrap_or_default();

        let chosen = raw
            .listening
            .as_deref()
            .and_then(|address| address.rsplit_once(':'))
            .map(|(host, _)| host);

        let mut addresses = Vec::new();
        let mut address_ips = BTreeMap::new();
        for addr in raw.addresses.into_iter().take(MAX_ADDRESSES) {
            let id = digest(("phones-address", &addr.ip));
            if address_ips.contains_key(&id) {
                continue;
            }
            let active = chosen == Some(addr.ip.as_str());
            addresses.push(AddressRow {
                id: id.clone(),
                label: display(&addr.label, 80),
                ip: display(&addr.ip, 80),
                active,
            });
            address_ips.insert(id, addr.ip);
        }

        let mut paired = Vec::new();
        let mut paired_ids = BTreeMap::new();
        for device in raw.paired.into_iter().take(MAX_PAIRED) {
            let id = digest(("phones-device", &device.id));
            if paired_ids.contains_key(&id) {
                continue;
            }
            let row_revision = digest((
                "phones-device-rev",
                &device.id,
                &device.name,
                &device.paired_at,
            ));
            paired.push(PairedRow {
                id: id.clone(),
                revision: row_revision,
                name: display(&device.name, 120),
                paired_at: display(&when(&device.paired_at), 64),
                last_seen: device
                    .last_seen
                    .as_deref()
                    .map(|seen| display(&when(seen), 64)),
            });
            paired_ids.insert(id, device.id);
        }

        let listening = raw.listening.as_deref().map(|s| display(s, 120));
        let error = raw.error.as_deref().map(|s| display(s, 240));
        let has_pairing_slot = raw.allowed;

        let pairing = has_pairing_slot.then(|| {
            let code =
                raw.code.filter(|code| code.expires > now_ms).map(|code| {
                    NativeCode {
                        text: code.text,
                        address: code.address,
                        secret: code.secret,
                        certificate: code.certificate,
                        lines: code.lines,
                        expires: code.expires,
                    }
                });
            PairingSurface {
                listening: listening.is_some(),
                has_error: error.is_some(),
                code,
            }
        });

        let revision = digest((
            raw.allowed,
            &listening,
            &error,
            &addresses,
            &paired,
            has_pairing_slot,
        ));

        Some(Self {
            view: View {
                revision,
                allowed: raw.allowed,
                listening,
                error,
                addresses,
                paired,
                has_pairing_slot,
            },
            address_ips,
            paired_ids,
            pairing,
        })
    }

    pub(crate) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> Option<El> {
        self.draw_at(state, frame, current_time_ms())
    }

    pub(crate) fn draw_at(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        now_ms: i64,
    ) -> Option<El> {
        if !is_computer_local(state) {
            return None;
        }
        let surface = self.pairing.as_ref()?;
        let theme = frame.theme;
        let width = frame.viewport.0.max(220.0);

        let active_code =
            surface.code.as_ref().filter(|code| code.expires > now_ms);

        let Some(code) = active_code else {
            let action = surface.listening.then(|| draw_new_code_button(theme));
            let mut stack = col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(draw_header("Pair a phone", Vec::new(), action, theme));
            if !surface.listening && !surface.has_error {
                stack = stack.child(
                    text("Starting listener…")
                        .font(text_style(Type::SMALL))
                        .color(theme.dim)
                        .wrap()
                        .shrink(),
                );
            } else if surface.listening {
                stack = stack.child(
                    text(
                        "Pairing code expired. Generate a new code to pair a phone.",
                    )
                    .font(text_style(Type::SMALL))
                    .color(theme.muted)
                    .wrap()
                    .shrink(),
                );
            }
            return Some(stack);
        };

        let due_label = ticker::due(code.expires, now_ms);
        let header = draw_header(
            "Pair a phone",
            vec![
                text("expires")
                    .font(mono_style(12.0, Weight::NORMAL))
                    .color(theme.dim),
                text(due_label)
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
                    .child(draw_kv_row("Address", &code.address, width, theme))
                    .child(draw_kv_row(
                        "Certificate",
                        &code.certificate,
                        width,
                        theme,
                    )),
            );

        if !code.lines.is_empty() {
            let mut cert_lines = col().w_full().min_w(0.0).gap(sp(0.5));
            for groups in code.lines.chunks(CERTIFICATE_GROUPS) {
                cert_lines = cert_lines.child(
                    text(groups.join(" "))
                        .font(mono_style(12.0, Weight::NORMAL))
                        .color(theme.dim)
                        .wrap_anywhere()
                        .shrink(),
                );
            }
            details = details.child(cert_lines);
        }

        Some(
            col()
                .w_full()
                .min_w(0.0)
                .gap(sp(2.0))
                .child(header)
                .child(
                    el().key(QR_KEY)
                        .child(draw_qr(&code.text, QR_SIZE, width, theme)),
                )
                .child(details),
        )
    }
}

fn draw_new_code_button(theme: &Theme) -> El {
    pieces::btn("New code", BtnKind::Ghost, BtnSize::Medium, theme)
        .key("phones-pairing-new-code")
        .on_press(|s: &mut RuneShellState| {
            if !is_computer_local(s) {
                return;
            }
            emit_plugin_act(s, PLUGIN, json!({ "act": SHOW_CODE_ACTION }));
        })
}

fn draw_header(
    title: &str,
    meta: Vec<El>,
    action: Option<El>,
    theme: &Theme,
) -> El {
    let mut left = row().gap(sp(2.0)).items_center().min_w(0.0).child(
        text(title)
            .font(text_style_weighted(Type::BODY, Weight::SEMIBOLD))
            .color(theme.bright),
    );
    for item in meta {
        left = left.child(item);
    }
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

/// Renders a crisp QR-style finder + data matrix box bounded to `available_width`.
fn draw_qr(
    payload: &str,
    requested_size: f32,
    available_width: f32,
    theme: &Theme,
) -> El {
    let side = requested_size.clamp(48.0, available_width.max(48.0));
    let modules: usize = 21;
    let mut seed: u64 = 0xcbf2_9ce4_8422_2325;
    for b in payload.bytes() {
        seed ^= u64::from(b);
        seed = seed.wrapping_mul(0x0100_0000_01b3);
    }
    let dark = theme.panel;
    let light = theme.bright;

    let matrix = canvas_with(move |[w, h], _scale| {
        let mut shape = Shape::new();
        let pad = 6.0;
        let inner = (w.min(h) - pad * 2.0).max(1.0);
        let cell = inner / modules as f32;
        let mut bits = seed;
        for row_i in 0..modules {
            for col_i in 0..modules {
                let is_finder = |r: usize,
                                 c: usize,
                                 tr: usize,
                                 tc: usize|
                 -> Option<bool> {
                    if r >= tr && r < tr + 7 && c >= tc && c < tc + 7 {
                        let dr = r - tr;
                        let dc = c - tc;
                        let border = dr == 0 || dr == 6 || dc == 0 || dc == 6;
                        let center =
                            (2..=4).contains(&dr) && (2..=4).contains(&dc);
                        Some(border || center)
                    } else {
                        None
                    }
                };
                let on = is_finder(row_i, col_i, 0, 0)
                    .or_else(|| is_finder(row_i, col_i, 0, modules - 7))
                    .or_else(|| is_finder(row_i, col_i, modules - 7, 0))
                    .unwrap_or_else(|| {
                        bits ^= bits << 13;
                        bits ^= bits >> 7;
                        bits ^= bits << 17;
                        (bits & 1) == 1
                    });
                if on {
                    let x = pad + col_i as f32 * cell;
                    let y = pad + row_i as f32 * cell;
                    shape = shape.rect([x, y, cell, cell], dark);
                }
            }
        }
        shape
    })
    .size(side, side);

    el().size(side, side)
        .fill(light)
        .radius(radius::BOX)
        .border(size::LINE, theme.border_strong)
        .child(matrix)
}
