//! Host projection, trusted native pairing display, and actions for the
//! computer's Phones page (#366).
//!
//! Only available on the computer itself (`is_computer_local`). Pairing code
//! material (`code.text`, `code.secret`, `code.certificate`, `code.lines`)
//! never enters [`View`] and is rendered exclusively inside [`PAIRING_SLOT`].

use std::{
    collections::BTreeMap,
    rc::Rc,
    time::{SystemTime, UNIX_EPOCH},
};

use heiko_ui_client::phones_management::{
    Action,
    AddressRow,
    Binding,
    MAX_ADDRESSES,
    MAX_PAIRED,
    PairedRow,
    View,
};
use heiko_ui_data::theme::Palette;
use heiko_ui_state::{
    route::Route,
    workspace::{WorkspaceEvent, headless::HeadlessWorkspace},
};
use heiko_ui_tree_rune::{Act, ButtonSize, Draw, KeyValue, Kind, Node, Tone};
use rune::{El, col, el};
use serde::Deserialize;
use serde_json::json;

use super::{
    ContentFrame,
    canonical_digest as digest,
    display_capped as display,
};
use crate::state::RuneShellState;

pub(super) const PLUGIN: &str = "heiko-phones";
pub(super) const PAGE: &str = "phones";
pub(super) const PAIRING_SLOT: &str =
    heiko_ui_client::phones_management::PAIRING_SLOT;
pub(super) const QR_KEY: &str = "phones-pairing-qr";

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
pub(super) struct PhonesManagement {
    pub(super) view: View,
    address_ips: BTreeMap<String, String>,
    paired_ids: BTreeMap<String, String>,
    pairing: Option<PairingSurface>,
}

pub(super) fn is_computer_local(state: &RuneShellState) -> bool {
    state.client_scope.is_none()
        && state.remote_page_connection().is_none()
        && !cfg!(any(target_os = "android", target_os = "ios"))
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

fn queue_phones_act(state: &mut RuneShellState, action: serde_json::Value) {
    state
        .pending_workspace_events
        .push(WorkspaceEvent::PluginAct {
            plugin: PLUGIN.to_owned(),
            action,
            asker: None,
            setup_scope: None,
            request: None,
        });
}

impl PhonesManagement {
    pub(super) fn capture(
        state: &RuneShellState,
        workspace: &HeadlessWorkspace,
    ) -> Option<Self> {
        Self::capture_at(state, workspace, current_time_ms())
    }

    pub(super) fn capture_at(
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

        let raw: RawPhonesData = workspace
            .synced
            .catalog
            .plugin_data
            .get(PLUGIN)
            .and_then(|value| serde_json::from_value(value.json().clone()).ok())
            .unwrap_or_default();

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

    pub(super) fn admits(&self, binding: &Binding) -> bool {
        self.view.admits(binding)
    }

    pub(super) fn apply(&self, state: &mut RuneShellState, binding: &Binding) {
        if !is_computer_local(state) || !self.admits(binding) {
            return;
        }
        // Re-verify against the live workspace snapshot so replaced devices or
        // a scope transition between prompt and activation are rejected.
        let live = state.with_workspace(|ws| Self::capture(state, ws));
        let Some(live) = live else {
            return;
        };
        if !live.admits(binding) {
            return;
        }
        match &binding.action {
            Action::SetAllowed { allowed } => {
                queue_phones_act(
                    state,
                    json!({ "act": "allow", "allow": allowed }),
                );
            }
            Action::ListenOn { id } => {
                if let Some(ip) = live.address_ips.get(id) {
                    queue_phones_act(
                        state,
                        json!({ "act": "listen-on", "ip": ip }),
                    );
                }
            }
            Action::Revoke { id } => {
                if let Some(device_id) = live.paired_ids.get(id) {
                    queue_phones_act(
                        state,
                        json!({ "act": "revoke", "id": device_id }),
                    );
                }
            }
        }
    }

    pub(super) fn draw(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
    ) -> Option<El> {
        self.draw_at(state, frame, current_time_ms())
    }

    pub(super) fn draw_at(
        &self,
        state: &RuneShellState,
        frame: &ContentFrame<'_>,
        now_ms: i64,
    ) -> Option<El> {
        if !is_computer_local(state) {
            return None;
        }
        let surface = self.pairing.as_ref()?;
        let palette = &Palette::HEIKO;
        let width = frame.viewport.0.max(220.0);
        let compact = frame.layout.is_phone();

        let on_act = Rc::new(|s: &mut RuneShellState, act: Act| {
            if !is_computer_local(s) {
                return;
            }
            if let Act::Plugin { action, .. } = act
                && action == SHOW_CODE_ACTION
            {
                queue_phones_act(s, json!({ "act": "show-code" }));
            }
        });

        let draw =
            Draw::<RuneShellState>::new(palette, "phones-pairing-native")
                .width(width)
                .compact(compact)
                .on_act(on_act);

        let new_code_button = || Node::Button {
            label: "New code".into(),
            action: SHOW_CODE_ACTION.into(),
            args: json!({ "act": "show-code" }),
            kind: Kind::Ghost,
            icon: None,
            size: ButtonSize::Medium,
            wide: false,
        };

        let active_code =
            surface.code.as_ref().filter(|code| code.expires > now_ms);

        let Some(code) = active_code else {
            let actions = if surface.listening {
                vec![new_code_button()]
            } else {
                vec![]
            };
            let mut nodes = vec![Node::Header {
                title: "Pair a phone".into(),
                meta: vec![],
                actions,
            }];
            if !surface.listening && !surface.has_error {
                nodes.push(Node::Empty {
                    text: "Starting listener…".into(),
                });
            } else if surface.listening {
                nodes.push(Node::Toned {
                    text: "Pairing code expired. Generate a new code to pair a phone."
                        .into(),
                    tone: Tone::Neutral,
                    mono: false,
                });
            }
            return Some(col().w_full().child(draw.draw(&Node::stack(nodes))));
        };

        let header = Node::Header {
            title: "Pair a phone".into(),
            meta: vec![
                Node::Num {
                    text: "expires".into(),
                },
                Node::Due {
                    id: "code-expires".into(),
                    at: code.expires,
                },
            ],
            actions: vec![new_code_button()],
        };

        let qr_node = Node::Qr {
            text: code.text.clone(),
            size: QR_SIZE,
        };

        let details = Node::stack([
            Node::stack([
                Node::Heading {
                    text: "Code".into(),
                },
                Node::Figure {
                    text: code.secret.clone(),
                },
                Node::text("In heiko on your phone, tap Scan pairing code."),
            ]),
            Node::Rows {
                rows: vec![
                    KeyValue {
                        key: "Address".into(),
                        value: code.address.clone(),
                    },
                    KeyValue {
                        key: "Certificate".into(),
                        value: code.certificate.clone(),
                    },
                ],
            },
            Node::stack(code.lines.chunks(CERTIFICATE_GROUPS).map(|groups| {
                Node::Num {
                    text: groups.join(" "),
                }
            })),
        ]);

        Some(
            col()
                .w_full()
                .gap(8.0)
                .child(draw.draw(&header))
                .child(el().key(QR_KEY).child(draw.draw(&qr_node)))
                .child(draw.draw(&details)),
        )
    }
}
