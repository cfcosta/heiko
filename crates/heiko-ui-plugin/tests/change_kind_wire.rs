//! How a path changed has two types: `heiko_ui_data::diff::ChangeKind`,
//! which heiko's crates use, and `heiko_ui_client::common::ChangeKind`,
//! the versioned client API's own copy (that crate depends on no heiko
//! crate). The host writes the first where the client reads the second,
//! so their wire values are one contract.

use heiko_ui_client::common::ChangeKind as ClientKind;
use heiko_ui_data::diff::ChangeKind;
use serde_json::json;

#[test]
fn both_change_kinds_have_the_same_wire_values() {
    for (kind, client, name) in [
        (ChangeKind::Added, ClientKind::Added, "added"),
        (ChangeKind::Modified, ClientKind::Modified, "modified"),
        (ChangeKind::Removed, ClientKind::Removed, "removed"),
    ] {
        assert_eq!(serde_json::to_value(kind).unwrap(), json!(name));
        assert_eq!(serde_json::to_value(client).unwrap(), json!(name));
        assert_eq!(kind.name(), name);
        // Each reads what the other wrote.
        let read: ClientKind =
            serde_json::from_value(serde_json::to_value(kind).unwrap())
                .unwrap();
        assert_eq!(read, client);
        let read: ChangeKind =
            serde_json::from_value(serde_json::to_value(client).unwrap())
                .unwrap();
        assert_eq!(read, kind);
    }
}

/// On its own a kind is a bare index in CBOR, and a letter in a status
/// list.
#[test]
fn a_change_kind_is_an_index_and_a_letter() {
    for (kind, index, letter) in [
        (ChangeKind::Added, 0u8, 'A'),
        (ChangeKind::Modified, 1, 'M'),
        (ChangeKind::Removed, 2, 'D'),
    ] {
        assert_eq!(minicbor::to_vec(kind).unwrap(), [index]);
        assert_eq!(kind.letter(), letter);
    }
}
