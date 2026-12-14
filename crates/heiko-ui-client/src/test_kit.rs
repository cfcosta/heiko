//! Shared test assertions for UI client slices.
#![allow(dead_code)]

use std::fmt;

use serde::{Serialize, de::DeserializeOwned};

use crate::{RevisionBinding, common::RevisionView};

/// Binds `action` on `view`, verifies the expected revision and admission, and
/// confirms that a stale revision is rejected.
pub(crate) fn assert_bind_admits_and_rejects_stale<V>(
    view: &V,
    action: V::Action,
    expected_rev: &str,
) -> RevisionBinding<V::Action>
where
    V: RevisionView,
    V::Action: fmt::Debug,
{
    let binding = view
        .bind(action)
        .expect("expected action to bind on current view");
    assert_eq!(binding.revision, expected_rev);
    assert!(
        view.admits(&binding),
        "expected view to admit freshly bound action"
    );
    let stale = RevisionBinding {
        revision: format!("{expected_rev}-stale"),
        action: binding.action.clone(),
    };
    assert!(
        !view.admits(&stale),
        "expected view to reject stale revision"
    );
    binding
}

/// Asserts that `json` fails to deserialize into action type `A` (for example,
/// because of `#[serde(deny_unknown_fields)]`).
pub(crate) fn assert_rejects_unknown_action_field<
    A: DeserializeOwned + fmt::Debug,
>(
    json: &str,
) {
    assert!(
        serde_json::from_str::<A>(json).is_err(),
        "expected unknown action field to be rejected: {json}"
    );
}

/// Asserts that `json` deserializes into `expected`.
pub(crate) fn assert_action_deserializes<
    A: DeserializeOwned + PartialEq + fmt::Debug,
>(
    json: &str,
    expected: A,
) {
    let actual: A = serde_json::from_str(json)
        .expect("expected valid action JSON to deserialize");
    assert_eq!(actual, expected);
}

/// Serializes `view` to JSON, deserializes it back, asserts equality, and
/// returns the serialized JSON for optional wire checks.
pub(crate) fn assert_view_json_roundtrip<
    V: Serialize + DeserializeOwned + PartialEq + fmt::Debug,
>(
    view: &V,
) -> String {
    let json = serde_json::to_string(view).expect("view should serialize");
    let decoded: V =
        serde_json::from_str(&json).expect("view should deserialize");
    assert_eq!(&decoded, view);
    json
}

/// Asserts that `luau_types` contains every required snippet.
pub(crate) fn assert_luau_types_contains(luau_types: &str, snippets: &[&str]) {
    for snippet in snippets {
        assert!(
            luau_types.contains(snippet),
            "LUAU_TYPES missing expected snippet: {snippet}"
        );
    }
}
