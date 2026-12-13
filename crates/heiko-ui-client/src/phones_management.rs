//! Bounded read model and actions for the computer's Phones management page (#366).
//!
//! Pairing secret material (`code.text`, `code.secret`, `code.certificate`, `code.lines`)
//! is deliberately excluded from [`View`] and stays inside the trusted native pairing
//! display slot ([`PAIRING_SLOT`]).

use serde::{Deserialize, Serialize};

pub const MAX_ADDRESSES: usize = 64;
pub const MAX_PAIRED: usize = 256;
pub const PAIRING_SLOT: &str = "native/phones-pairing";

pub const LUAU_TYPES: &str = concat!(
    "export type PhonesAddressRow = {\n",
    "    read id: string,\n",
    "    read label: string,\n",
    "    read ip: string,\n",
    "    read active: boolean,\n",
    "}\n",
    "export type PhonesPairedRow = {\n",
    "    read id: string,\n",
    "    read revision: string,\n",
    "    read name: string,\n",
    "    read paired_at: string,\n",
    "    read last_seen: string?,\n",
    "}\n",
    "export type PhonesManagement = {\n",
    "    read revision: string,\n",
    "    read allowed: boolean,\n",
    "    read listening: string?,\n",
    "    read error: string?,\n",
    "    read addresses: { read [number]: PhonesAddressRow },\n",
    "    read paired: { read [number]: PhonesPairedRow },\n",
    "    read has_pairing_slot: boolean,\n",
    "}\n",
    "export type PhonesManagementAction =\n",
    "    | { read kind: \"set_allowed\", read allowed: boolean }\n",
    "    | { read kind: \"listen_on\", read id: string }\n",
    "    | { read kind: \"revoke\", read id: string }\n",
);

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

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SetAllowed { allowed: bool },
    ListenOn { id: String },
    Revoke { id: String },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    fn find_paired(&self, id: &str) -> Option<&PairedRow> {
        self.paired.iter().find(|row| row.id == id)
    }

    pub fn bind(&self, action: Action) -> Option<Binding> {
        let revision = match &action {
            Action::SetAllowed { allowed } => {
                if *allowed == self.allowed {
                    return None;
                }
                self.revision.clone()
            }
            Action::ListenOn { id } => {
                if !self.allowed
                    || !self
                        .addresses
                        .iter()
                        .any(|row| row.id == *id && !row.active)
                {
                    return None;
                }
                self.revision.clone()
            }
            Action::Revoke { id } => self.find_paired(id)?.revision.clone(),
        };
        Some(Binding { action, revision })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_view() -> View {
        View {
            revision: "phones-rev-1".into(),
            allowed: true,
            listening: Some("100.84.12.7:7443".into()),
            error: None,
            addresses: vec![
                AddressRow {
                    id: "addr-ts".into(),
                    label: "Tailscale".into(),
                    ip: "100.84.12.7".into(),
                    active: true,
                },
                AddressRow {
                    id: "addr-wifi".into(),
                    label: "wlan0".into(),
                    ip: "192.168.1.42".into(),
                    active: false,
                },
            ],
            paired: vec![
                PairedRow {
                    id: "dev-digest-a".into(),
                    revision: "dev-rev-a".into(),
                    name: "Pixel 9".into(),
                    paired_at: "2026-09-30 12:03".into(),
                    last_seen: Some("2026-10-01 08:15".into()),
                },
                PairedRow {
                    id: "dev-digest-b".into(),
                    revision: "dev-rev-b".into(),
                    name: "Pixel 9".into(),
                    paired_at: "2026-10-02 09:15".into(),
                    last_seen: None,
                },
            ],
            has_pairing_slot: true,
        }
    }

    #[test]
    fn binds_allow_listen_and_revoke_for_live_rows_only() {
        let view = sample_view();

        let disable = view
            .bind(Action::SetAllowed { allowed: false })
            .expect("disable when currently allowed");
        assert!(view.admits(&disable));
        assert!(
            view.bind(Action::SetAllowed { allowed: true }).is_none(),
            "redundant enable must not bind"
        );

        let listen = view
            .bind(Action::ListenOn {
                id: "addr-wifi".into(),
            })
            .expect("listen on inactive address");
        assert!(view.admits(&listen));
        assert!(
            view.bind(Action::ListenOn {
                id: "addr-ts".into(),
            })
            .is_none(),
            "already-active address must not bind"
        );
        assert!(
            view.bind(Action::ListenOn {
                id: "addr-unknown".into(),
            })
            .is_none(),
            "unknown address must not bind"
        );

        let revoke = view
            .bind(Action::Revoke {
                id: "dev-digest-b".into(),
            })
            .expect("revoke listed paired phone");
        assert!(view.admits(&revoke));
        assert!(
            view.bind(Action::Revoke {
                id: "dev-unknown".into(),
            })
            .is_none(),
            "unknown device must not bind"
        );
    }

    #[test]
    fn rejects_stale_revoke_after_device_replacement_or_removal() {
        let view = sample_view();
        let revoke = view
            .bind(Action::Revoke {
                id: "dev-digest-b".into(),
            })
            .unwrap();

        // Reordering preserves the semantic id and row revision.
        let mut reordered = view.clone();
        reordered.paired.reverse();
        assert!(reordered.admits(&revoke));

        // Replacing the device changes its revision or id -> rejected.
        let mut replaced = view.clone();
        replaced.paired[1].revision = "dev-rev-b-replaced".into();
        assert!(!replaced.admits(&revoke));

        let mut removed = view.clone();
        removed.paired.pop();
        assert!(!removed.admits(&revoke));
    }

    #[test]
    fn serialized_view_omits_pairing_secret_material() {
        let json = serde_json::to_string(&sample_view()).unwrap();
        for forbidden in ["secret", "certificate", "lines", "code"] {
            assert!(
                !json.contains(forbidden),
                "PhonesManagement View JSON must not expose {forbidden}: {json}"
            );
        }
    }
}
