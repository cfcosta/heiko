//! Phones, as a plugin (decision 0013, ADR 0045): once "Allow phones" is
//! on, heiko listens for them on this computer, pairs them by a code they
//! scan, and carries the window's mirror both ways. What crosses and
//! what a phone may ask stay the kernel's ([`heiko_ui_plugin::app`]); this
//! plugin only carries it, so it reaches nothing a phone may not.
//!
//! The Phones page is the plugin's, listed in the sidebar's Everywhere.
//! It stays on the computer (`computer_only`): its data holds the
//! pairing code.

#[cfg(feature = "host")]
mod bridge;
#[cfg(feature = "host")]
mod half;

#[cfg(feature = "host")]
pub use bridge::Phones;
#[cfg(feature = "host")]
pub use half::PhonesHost;
use heiko_ui_data::assets::Icon;
use heiko_ui_plugin::{
    Declaration,
    Link,
    Manifest,
    NavEntry,
    Page,
    UiPlugin,
    ViewCx,
    points::{self, AtApp},
    services::names,
    tree::{ButtonSize, KeyValue, Kind, Node, Segment, State, Tone},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub const NAME: &str = "heiko-phones";
/// The Phones page.
pub const PAGE: &str = "phones";
/// The page's buttons' action: its `args` are the [`Act`] to carry out.
pub const ACT: &str = "act";
/// "Allow phones", as its two segments send it: `{ value }`, on or off.
pub const ALLOW: &str = "allow";

/// What the Phones page shows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhonesData {
    /// "Allow phones": off until the person turns it on.
    pub allowed: bool,
    /// Where a phone could reach this computer.
    pub addresses: Vec<LocalAddress>,
    /// Where heiko listens, once it does: `100.84.12.7:7443`.
    pub listening: Option<String>,
    pub code: Option<ShownCode>,
    pub paired: Vec<Paired>,
    /// Why heiko could not listen, or what last went wrong.
    pub error: Option<String>,
}

/// An address of this computer a phone could reach it at.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalAddress {
    pub ip: String,
    /// Where it is, in words: `Tailscale`, `wlan0`.
    pub label: String,
}

/// A pairing code on screen, until it expires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShownCode {
    /// The code as the QR code holds it.
    pub text: String,
    /// Where it reaches the computer.
    pub address: String,
    pub secret: String,
    /// The certificate's fingerprint, short.
    pub certificate: String,
    /// The whole fingerprint, in lines, for a phone that types the
    /// address to compare with.
    pub lines: Vec<String>,
    /// When it stops working, in milliseconds since 1970.
    pub expires: i64,
}

/// A paired phone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Paired {
    pub id: String,
    pub name: String,
    /// When it paired: `2026-09-30T12:03:11Z`.
    pub paired_at: String,
    pub last_seen: Option<String>,
}

/// What the person asked of the Phones page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "act", rename_all = "kebab-case")]
pub enum Act {
    Allow {
        allow: bool,
    },
    /// Listen on this IP.
    ListenOn {
        ip: String,
    },
    /// Listen on this IP and port (used by headless `heiko serve`).
    Listen {
        ip: String,
        port: u16,
    },
    /// Return the current [`PhonesData`] snapshot.
    Status,
    ShowCode,
    HideCode,
    /// Refuse this phone's token and close its connection.
    Revoke {
        id: String,
    },
}

/// heiko-phones with its UI.
#[derive(Debug, Clone, Copy, Default)]
pub struct PhonesUi;

impl UiPlugin for PhonesUi {
    type State = ();
    type Data = PhonesData;
    type ProjectData = ();
    type Settings = ();

    fn name(&self) -> &'static str {
        NAME
    }

    fn declaration(&self) -> Declaration {
        Declaration::new().services(&[names::APP]).computer_only()
    }

    fn manifest(&self) -> Manifest<Self> {
        Manifest::new()
            .page(
                Page::new(PAGE, page)
                    .title(|_| "Phones".to_owned())
                    .framed(),
            )
            .contribute(points::EVERYWHERE, |_: &AtApp, view| {
                let paired = view.data.paired.len();
                let entry =
                    NavEntry::new("Phones", Icon::Phone, Link::page(PAGE));
                // How many are paired, as a count.
                Some(if paired > 0 {
                    entry.detail(paired.to_string())
                } else {
                    entry
                })
            })
    }

    fn on_action(
        &self,
        action: &str,
        args: &Value,
        view: &mut ViewCx<'_, Self>,
    ) {
        match action {
            ACT => {
                if let Ok(act) = serde_json::from_value::<Act>(args.clone()) {
                    view.handle.act(act);
                }
            }
            ALLOW => {
                if let Some(allow) = args.get("value").and_then(Value::as_bool)
                {
                    view.handle.act(Act::Allow { allow });
                }
            }
            _ => {}
        }
    }
}

fn button(label: &str, act: &Act, kind: Kind, size: ButtonSize) -> Node {
    Node::Button {
        label: label.into(),
        action: ACT.into(),
        args: json!(act),
        kind,
        icon: None,
        size,
        wide: false,
    }
}

/// `rows` with a hairline between each two.
fn ruled(rows: impl IntoIterator<Item = Node>) -> Vec<Node> {
    let mut ruled = Vec::new();
    for (at, row) in rows.into_iter().enumerate() {
        if at > 0 {
            ruled.push(Node::Rule);
        }
        ruled.push(row);
    }
    ruled
}

/// A section's title, with numbers and states at its end and what the
/// person can do after them.
fn header(title: &str, meta: Vec<Node>, actions: Vec<Node>) -> Node {
    Node::Header {
        title: title.into(),
        meta,
        actions,
    }
}

/// The room between two sections.
fn gap() -> Node {
    Node::Gap {
        size: Default::default(),
    }
}

/// A number or a name that is data: an address, a time.
fn num(text: impl Into<String>) -> Node {
    Node::Num { text: text.into() }
}

/// A state's icon, named `label` for who cannot see it.
fn status(state: State, label: &str) -> Node {
    Node::Status {
        state,
        count: None,
        label: Some(label.into()),
    }
}

/// "Allow phones": the setting, and its two segments.
fn allow(allowed: bool) -> Node {
    let choice = |label: &str, value: bool| Segment {
        label: label.into(),
        value: Value::Bool(value),
    };
    Node::Setting {
        label: "Allow phones".into(),
        children: vec![Node::Segments {
            choices: vec![choice("Off", false), choice("On", true)],
            picked: Value::Bool(allowed),
            action: ALLOW.into(),
            args: Value::Null,
        }],
    }
}

/// The Phones page: "Allow phones", where heiko listens and the phones
/// paired, and beside them what pairs one; on a phone, under them.
fn page(view: &mut ViewCx<'_, PhonesUi>) -> Node {
    tree(view.data, view.compact)
}

/// The page's tree: its sections; `compact` for a narrow window, one column.
fn tree(phones: &PhonesData, compact: bool) -> Node {
    let mut main = vec![
        allow(phones.allowed),
        Node::Toned {
            text: "Only while this app is open, on your network or through \
                   your VPN."
                .into(),
            tone: Tone::Neutral,
            mono: false,
        },
    ];
    if let Some(error) = &phones.error {
        main.push(Node::row([
            status(State::Stopped, "Failed"),
            Node::text(error.clone()),
        ]));
    }
    if phones.allowed {
        main.push(gap());
        main.extend(listen_on(phones));
    }
    main.push(gap());
    main.extend(paired(phones));
    if !phones.allowed {
        return Node::stack(main);
    }
    let pair = pair(phones);
    if compact {
        main.push(gap());
        main.extend(pair);
        return Node::stack(main);
    }
    Node::Table {
        head: vec![],
        rows: vec![vec![Node::stack(main), Node::stack(pair)]],
        widths: vec![1.2, 1.],
    }
}

/// Where heiko listens, and a ruled row for each address it could: the
/// one it listens on ticked, the others a click away.
fn listen_on(phones: &PhonesData) -> Vec<Node> {
    let chosen = phones
        .listening
        .as_deref()
        .and_then(|address| address.rsplit_once(':'))
        .map(|(host, _)| host);
    let addresses = phones.addresses.iter().map(|address| {
        let on = chosen == Some(address.ip.as_str());
        vec![
            Node::row([
                if on {
                    status(State::Met, "Listening")
                } else {
                    status(State::Idle, "Not listening")
                },
                if on {
                    Node::Rich {
                        text: format!("**{}**", address.label),
                    }
                } else {
                    button(
                        &address.label,
                        &Act::ListenOn {
                            ip: address.ip.clone(),
                        },
                        Kind::Ghost,
                        ButtonSize::Small,
                    )
                },
            ]),
            num(address.ip.clone()),
        ]
    });
    vec![
        header(
            "Listen on",
            match &phones.listening {
                Some(address) => {
                    vec![status(State::Met, "Listening"), num(address.clone())]
                }
                None => vec![status(State::Idle, "Not listening")],
            },
            vec![],
        ),
        Node::Table {
            head: vec![],
            rows: addresses.collect(),
            widths: vec![1., 2.6],
        },
    ]
}

/// `2026-09-30T12:03:11Z` as `2026-09-30 12:03`.
fn when(stamp: &str) -> String {
    stamp
        .get(..16)
        .map_or_else(|| stamp.to_owned(), |minute| minute.replace('T', " "))
}

/// The phones paired, a ruled row each: its name, when it paired and
/// was last seen, and the way to revoke it.
fn paired(phones: &PhonesData) -> Vec<Node> {
    let rows = phones.paired.iter().map(|phone| {
        let seen = phone.last_seen.as_deref().map_or_else(
            || "never connected".to_owned(),
            |seen| format!("last seen {}", when(seen)),
        );
        // Its name and Revoke, and when under them, which may wrap.
        Node::stack([
            Node::row([
                Node::Rich {
                    text: format!("**{}**", phone.name),
                },
                Node::Spacer,
                button(
                    "Revoke",
                    &Act::Revoke {
                        id: phone.id.clone(),
                    },
                    Kind::Ghost,
                    ButtonSize::Small,
                ),
            ]),
            Node::Toned {
                text: format!("Paired {} · {seen}", when(&phone.paired_at)),
                tone: Tone::Neutral,
                mono: false,
            },
        ])
    });
    let mut children = vec![header(
        "Paired phones",
        if phones.paired.is_empty() {
            vec![]
        } else {
            vec![num(phones.paired.len().to_string())]
        },
        vec![],
    )];
    children.extend(ruled(rows));
    if phones.paired.is_empty() {
        children.push(Node::Empty {
            text: "No phones yet.".into(),
        });
    } else {
        children.push(Node::Rule);
    }
    children
}

/// How wide the pairing QR code is, in pixels: it fits the column, over
/// the code.
const QR: f32 = 180.;

/// How many groups of the certificate's fingerprint stand on a line.
const CERTIFICATE_GROUPS: usize = 3;

/// What pairs a phone: the active pairing code (QR code over the code in
/// big print, then where it reaches the computer and its certificate), with
/// a subtle action to rotate it.
fn pair(phones: &PhonesData) -> Vec<Node> {
    let Some(code) = &phones.code else {
        let actions = if phones.listening.is_some() {
            vec![button(
                "New code",
                &Act::ShowCode,
                Kind::Ghost,
                ButtonSize::Medium,
            )]
        } else {
            vec![]
        };
        let mut children = vec![header("Pair a phone", vec![], actions)];
        if phones.listening.is_none() && phones.error.is_none() {
            children.push(Node::Empty {
                text: "Starting listener…".into(),
            });
        }
        return children;
    };
    vec![
        header(
            "Pair a phone",
            vec![
                num("expires"),
                Node::Due {
                    id: "code-expires".into(),
                    at: code.expires,
                },
            ],
            vec![button(
                "New code",
                &Act::ShowCode,
                Kind::Ghost,
                ButtonSize::Medium,
            )],
        ),
        // The QR code, then the code in big print and what to do with
        // it, then where it reaches the computer and its certificate.
        Node::row([Node::Qr {
            text: code.text.clone(),
            size: QR,
        }]),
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
        // Typing the address instead: the phone shows the whole
        // certificate, to compare with this.
        Node::stack(
            code.lines
                .chunks(CERTIFICATE_GROUPS)
                .map(|groups| num(groups.join(" "))),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn visit(node: &Node, f: &mut impl FnMut(&Node)) {
        f(node);
        match node {
            Node::Stack { children, .. }
            | Node::Row { children, .. }
            | Node::Setting { children, .. }
            | Node::Card { children } => {
                for child in children {
                    visit(child, f);
                }
            }
            Node::Header { meta, actions, .. } => {
                for child in meta.iter().chain(actions.iter()) {
                    visit(child, f);
                }
            }
            Node::Table { rows, .. } => {
                for row in rows {
                    for cell in row {
                        visit(cell, f);
                    }
                }
            }
            _ => {}
        }
    }

    fn sample_code() -> ShownCode {
        ShownCode {
            text: "heiko://pair?host=100.84.12.7:7443&secret=ABCD-1234".into(),
            address: "100.84.12.7:7443".into(),
            secret: "ABCD-1234".into(),
            certificate: "aa11:bb22".into(),
            lines: vec![
                "aa11".into(),
                "bb22".into(),
                "cc33".into(),
                "dd44".into(),
            ],
            expires: 1_900_000_000_000,
        }
    }

    #[test]
    fn tree_renders_qr_without_show_button_or_duplicate_phones_heading() {
        let data = PhonesData {
            allowed: true,
            addresses: vec![LocalAddress {
                ip: "100.84.12.7".into(),
                label: "Tailscale".into(),
            }],
            listening: Some("100.84.12.7:7443".into()),
            code: Some(sample_code()),
            paired: vec![],
            error: None,
        };

        for compact in [false, true] {
            let root = tree(&data, compact);
            let mut qrs = Vec::new();
            let mut buttons = Vec::new();
            let mut headers = Vec::new();
            visit(&root, &mut |node| match node {
                Node::Qr { text, .. } => qrs.push(text.clone()),
                Node::Button { label, .. } => buttons.push(label.clone()),
                Node::Header { title, .. } => headers.push(title.clone()),
                _ => {}
            });
            assert_eq!(qrs, vec![sample_code().text]);
            assert!(!buttons.iter().any(|b| b == "Show pairing code"));
            assert!(!buttons.iter().any(|b| b == "Hide code"));
            assert!(buttons.iter().any(|b| b == "New code"));
            assert!(!headers.iter().any(|h| h == "Phones"));
            assert!(headers.iter().any(|h| h == "Pair a phone"));
        }
    }

    #[test]
    fn tree_hides_qr_when_phones_disabled() {
        let data = PhonesData {
            allowed: false,
            addresses: vec![LocalAddress {
                ip: "100.84.12.7".into(),
                label: "Tailscale".into(),
            }],
            listening: None,
            code: None,
            paired: vec![],
            error: None,
        };

        let root = tree(&data, false);
        let mut qrs = 0usize;
        let mut headers = Vec::new();
        visit(&root, &mut |node| match node {
            Node::Qr { .. } => qrs += 1,
            Node::Header { title, .. } => headers.push(title.clone()),
            _ => {}
        });
        assert_eq!(qrs, 0);
        assert!(!headers.iter().any(|h| h == "Pair a phone"));
        assert!(!headers.iter().any(|h| h == "Phones"));
    }
}
