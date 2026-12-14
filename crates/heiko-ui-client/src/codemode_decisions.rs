//! Bounded read model and actions for `heiko-codemode` module selection and
//! repository promotion decisions (#380).
//!
//! Sensitive promotion approvals execute exclusively inside the trusted native
//! [`PROMOTION_REVIEW_SLOT`]. Untrusted Luau packages can select a run's own
//! persisted module version, open a pending promotion for native review, or
//! decline a pending promotion, but cannot directly approve a promotion.

use serde::{Deserialize, Serialize};

/// Reserved trusted native child slot that renders the exact promotion source
/// and final `Approve promotion` confirmation under host control.
pub const PROMOTION_REVIEW_SLOT: &str = "native/codemode-promotion-review";

pub const MAX_STORE_ROWS: usize = 64;
pub const MAX_MODULE_ROWS: usize = 128;
pub const MAX_PROMOTIONS: usize = 64;
pub const MAX_INBOX_ITEMS: usize = 64;
pub const MAX_STORE_VALUE_PREVIEW: usize = 200;

pub const LUAU_TYPES: &str = concat!(
    "export type CodemodeModuleScope = \"run\" | \"pin\"\n",
    "export type CodemodePromotionStatus = \"pending\" | \"approved\" | \"declined\"\n",
    "export type CodemodeStoreEntry = {\n",
    "    read key: string,\n",
    "    read value_preview: string,\n",
    "}\n",
    "export type CodemodeModuleVersionRow = {\n",
    "    read run_id: string,\n",
    "    read library: string,\n",
    "    read version: string,\n",
    "    read short_version: string,\n",
    "    read label: string,\n",
    "    read selected: boolean,\n",
    "    read source_digest: string,\n",
    "    read passed_tests: number,\n",
    "    read total_tests: number,\n",
    "    read scope: CodemodeModuleScope,\n",
    "}\n",
    "export type CodemodePromotionRequestRow = {\n",
    "    read item_id: string,\n",
    "    read run_id: string,\n",
    "    read request_id: string,\n",
    "    read module_name: string,\n",
    "    read version: string,\n",
    "    read repo_scope: string,\n",
    "    read repo_key: string,\n",
    "    read content_digest: string,\n",
    "    read status: CodemodePromotionStatus,\n",
    "    read prompt: string,\n",
    "}\n",
    "export type CodemodeStatusSummary = {\n",
    "    read owner: string,\n",
    "    read state: string,\n",
    "    read scripts: number,\n",
    "    read stored_keys: number,\n",
    "}\n",
    "export type CodemodeDecisions = {\n",
    "    read revision: string,\n",
    "    read run_id: string?,\n",
    "    read status: CodemodeStatusSummary?,\n",
    "    read store_count: number,\n",
    "    read store_rows: { read [number]: CodemodeStoreEntry },\n",
    "    read modules: { read [number]: CodemodeModuleVersionRow },\n",
    "    read promotions: { read [number]: CodemodePromotionRequestRow },\n",
    "    read inbox_items: { read [number]: CodemodePromotionRequestRow },\n",
    "    read has_review_slot: boolean,\n",
    "    read last_error: string?,\n",
    "}\n",
    "export type CodemodeDecisionsAction =\n",
    "    | {\n",
    "        read kind: \"select_version\",\n",
    "        read run_id: string,\n",
    "        read library: string,\n",
    "        read version: string,\n",
    "        read source_digest: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"open_promotion_review\",\n",
    "        read run_id: string,\n",
    "        read request_id: string,\n",
    "        read content_digest: string,\n",
    "    }\n",
    "    | {\n",
    "        read kind: \"decline_promotion\",\n",
    "        read run_id: string,\n",
    "        read request_id: string,\n",
    "        read content_digest: string,\n",
    "    }\n",
);

/// Whether a module version belongs to the run's mutable selection library or
/// its immutable repository pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleScope {
    Run,
    Pin,
}

/// Terminal or pending status of a repository promotion request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PromotionStatus {
    Pending,
    Approved,
    Declined,
}

/// One bounded key/value preview from the run's codemode store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreEntry {
    pub key: String,
    pub value_preview: String,
}

/// One immutable module version visible in the codemode inspector.
///
/// Intentionally omits raw Luau source: identity is bound to
/// `(run_id, library, version, source_digest)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleVersionRow {
    pub run_id: String,
    pub library: String,
    pub version: String,
    pub short_version: String,
    pub label: String,
    pub selected: bool,
    pub source_digest: String,
    pub passed_tests: usize,
    pub total_tests: usize,
    pub scope: ModuleScope,
}

impl ModuleVersionRow {
    fn matches_select(
        &self,
        run_id: &str,
        library: &str,
        version: &str,
        source_digest: &str,
    ) -> bool {
        self.scope == ModuleScope::Run
            && !self.selected
            && !self.run_id.is_empty()
            && !self.library.is_empty()
            && !self.version.is_empty()
            && !self.source_digest.is_empty()
            && self.run_id == run_id
            && self.library == library
            && self.version == version
            && self.source_digest == source_digest
    }
}

/// One repository promotion request visible in the inspector and/or Inbox.
///
/// Intentionally omits raw Luau source and closure bodies; exact source is
/// rendered exclusively inside [`PROMOTION_REVIEW_SLOT`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PromotionRequestRow {
    pub item_id: String,
    pub run_id: String,
    pub request_id: String,
    pub module_name: String,
    pub version: String,
    pub repo_scope: String,
    pub repo_key: String,
    pub content_digest: String,
    pub status: PromotionStatus,
    pub prompt: String,
}

impl PromotionRequestRow {
    fn matches_pending(
        &self,
        run_id: &str,
        request_id: &str,
        content_digest: &str,
    ) -> bool {
        self.status == PromotionStatus::Pending
            && !self.run_id.is_empty()
            && !self.request_id.is_empty()
            && !self.content_digest.is_empty()
            && self.run_id == run_id
            && self.request_id == request_id
            && self.content_digest == content_digest
    }
}

/// Run-header status summary contributed by `heiko-codemode`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusSummary {
    pub owner: String,
    pub state: String,
    pub scripts: usize,
    pub stored_keys: usize,
}

/// Bounded read model for `heiko-codemode` selection and promotion decisions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    pub revision: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<StatusSummary>,
    pub store_count: usize,
    pub store_rows: Vec<StoreEntry>,
    pub modules: Vec<ModuleVersionRow>,
    pub promotions: Vec<PromotionRequestRow>,
    pub inbox_items: Vec<PromotionRequestRow>,
    pub has_review_slot: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// Client-callable actions for `heiko-codemode` decisions.
///
/// Note: there is intentionally no `ApprovePromotion` variant here. Untrusted
/// Luau packages cannot directly approve repository promotions; final approval
/// executes exclusively inside the trusted native [`PROMOTION_REVIEW_SLOT`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    SelectVersion {
        run_id: String,
        library: String,
        version: String,
        source_digest: String,
    },
    OpenPromotionReview {
        run_id: String,
        request_id: String,
        content_digest: String,
    },
    DeclinePromotion {
        run_id: String,
        request_id: String,
        content_digest: String,
    },
}

pub type Binding = crate::RevisionBinding<Action>;

impl View {
    pub fn bind(&self, action: Action) -> Option<Binding> {
        if self.revision.is_empty() {
            return None;
        }
        let allowed = match &action {
            Action::SelectVersion {
                run_id,
                library,
                version,
                source_digest,
            } => {
                !run_id.is_empty()
                    && !library.is_empty()
                    && !version.is_empty()
                    && !source_digest.is_empty()
                    && self.run_id.as_deref() == Some(run_id.as_str())
                    && self.modules.iter().any(|row| {
                        row.matches_select(
                            run_id,
                            library,
                            version,
                            source_digest,
                        )
                    })
            }
            Action::OpenPromotionReview {
                run_id,
                request_id,
                content_digest,
            }
            | Action::DeclinePromotion {
                run_id,
                request_id,
                content_digest,
            } => {
                !run_id.is_empty()
                    && !request_id.is_empty()
                    && !content_digest.is_empty()
                    && self
                        .promotions
                        .iter()
                        .chain(self.inbox_items.iter())
                        .any(|row| {
                            row.matches_pending(
                                run_id,
                                request_id,
                                content_digest,
                            )
                        })
            }
        };
        allowed.then(|| Binding {
            action,
            revision: self.revision.clone(),
        })
    }

    pub fn admits(&self, binding: &Binding) -> bool {
        self.bind(binding.action.clone()).as_ref() == Some(binding)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VER_1: &str =
        "1111111111111111111111111111111111111111111111111111111111111111";
    const VER_2: &str =
        "2222222222222222222222222222222222222222222222222222222222222222";
    const VER_PIN: &str =
        "3333333333333333333333333333333333333333333333333333333333333333";

    fn sample_view() -> View {
        let pending = PromotionRequestRow {
            item_id: "promotion:run-a:req-1".into(),
            run_id: "run-a".into(),
            request_id: "req-1".into(),
            module_name: "helper".into(),
            version: VER_2.into(),
            repo_scope: "org/app".into(),
            repo_key: "a".repeat(64),
            content_digest: "digest-req-1".into(),
            status: PromotionStatus::Pending,
            prompt: format!(
                "A run asks to keep helper@{VER_2} for the repository's runs"
            ),
        };
        let approved = PromotionRequestRow {
            item_id: "promotion:run-a:req-2".into(),
            run_id: "run-a".into(),
            request_id: "req-2".into(),
            module_name: "helper".into(),
            version: VER_1.into(),
            repo_scope: "org/app".into(),
            repo_key: "a".repeat(64),
            content_digest: "digest-req-2".into(),
            status: PromotionStatus::Approved,
            prompt: format!(
                "A run asks to keep helper@{VER_1} for the repository's runs"
            ),
        };
        View {
            revision: "rev-1".into(),
            run_id: Some("run-a".into()),
            status: Some(StatusSummary {
                owner: "heiko-codemode".into(),
                state: "2 scripts · 1 stored".into(),
                scripts: 2,
                stored_keys: 1,
            }),
            store_count: 1,
            store_rows: vec![StoreEntry {
                key: "cursor".into(),
                value_preview: "\"page-2\"".into(),
            }],
            modules: vec![
                ModuleVersionRow {
                    run_id: "run-a".into(),
                    library: "helper".into(),
                    version: VER_PIN.into(),
                    short_version: "33333333".into(),
                    label: "helper@33333333".into(),
                    selected: false,
                    source_digest: "src-pin".into(),
                    passed_tests: 0,
                    total_tests: 0,
                    scope: ModuleScope::Pin,
                },
                ModuleVersionRow {
                    run_id: "run-a".into(),
                    library: "helper".into(),
                    version: VER_2.into(),
                    short_version: "22222222".into(),
                    label: "helper@22222222".into(),
                    selected: true,
                    source_digest: "src-v2".into(),
                    passed_tests: 2,
                    total_tests: 2,
                    scope: ModuleScope::Run,
                },
                ModuleVersionRow {
                    run_id: "run-a".into(),
                    library: "helper".into(),
                    version: VER_1.into(),
                    short_version: "11111111".into(),
                    label: "helper@11111111".into(),
                    selected: false,
                    source_digest: "src-v1".into(),
                    passed_tests: 1,
                    total_tests: 1,
                    scope: ModuleScope::Run,
                },
            ],
            promotions: vec![pending.clone(), approved],
            inbox_items: vec![pending],
            has_review_slot: false,
            last_error: None,
        }
    }

    #[test]
    fn codemode_decisions_binds_exact_version_and_pending_promotions() {
        let view = sample_view();

        let select = view
            .bind(Action::SelectVersion {
                run_id: "run-a".into(),
                library: "helper".into(),
                version: VER_1.into(),
                source_digest: "src-v1".into(),
            })
            .expect("unselected run version binds");
        assert!(view.admits(&select));

        let open = view
            .bind(Action::OpenPromotionReview {
                run_id: "run-a".into(),
                request_id: "req-1".into(),
                content_digest: "digest-req-1".into(),
            })
            .expect("pending promotion opens for trusted review");
        assert!(view.admits(&open));

        let decline = view
            .bind(Action::DeclinePromotion {
                run_id: "run-a".into(),
                request_id: "req-1".into(),
                content_digest: "digest-req-1".into(),
            })
            .expect("pending promotion declines");
        assert!(view.admits(&decline));

        // Stale view revision rejects prior binding.
        let mut stale = view.clone();
        stale.revision = "rev-2".into();
        assert!(!stale.admits(&select));
        assert!(!stale.admits(&open));
        assert!(!stale.admits(&decline));
    }

    #[test]
    fn codemode_decisions_rejects_cross_run_pin_short_version_stale_digest_and_direct_approve()
     {
        let view = sample_view();

        // Cross-run version selection is rejected.
        assert!(
            view.bind(Action::SelectVersion {
                run_id: "run-b".into(),
                library: "helper".into(),
                version: VER_1.into(),
                source_digest: "src-v1".into(),
            })
            .is_none()
        );

        // Pin-scoped version cannot be selected as scratch version.
        assert!(
            view.bind(Action::SelectVersion {
                run_id: "run-a".into(),
                library: "helper".into(),
                version: VER_PIN.into(),
                source_digest: "src-pin".into(),
            })
            .is_none()
        );

        // Already-selected version does not re-bind.
        assert!(
            view.bind(Action::SelectVersion {
                run_id: "run-a".into(),
                library: "helper".into(),
                version: VER_2.into(),
                source_digest: "src-v2".into(),
            })
            .is_none()
        );

        // Short prefix cannot substitute for full version digest.
        assert!(
            view.bind(Action::SelectVersion {
                run_id: "run-a".into(),
                library: "helper".into(),
                version: "11111111".into(),
                source_digest: "src-v1".into(),
            })
            .is_none()
        );

        // Replaced source digest rejects selection.
        assert!(
            view.bind(Action::SelectVersion {
                run_id: "run-a".into(),
                library: "helper".into(),
                version: VER_1.into(),
                source_digest: "src-v1-replaced".into(),
            })
            .is_none()
        );

        // Replaced promotion candidate digest rejects review/decline.
        assert!(
            view.bind(Action::OpenPromotionReview {
                run_id: "run-a".into(),
                request_id: "req-1".into(),
                content_digest: "digest-req-1-mutated".into(),
            })
            .is_none()
        );

        // Already-approved promotion cannot re-open or decline.
        assert!(
            view.bind(Action::OpenPromotionReview {
                run_id: "run-a".into(),
                request_id: "req-2".into(),
                content_digest: "digest-req-2".into(),
            })
            .is_none()
        );
        assert!(
            view.bind(Action::DeclinePromotion {
                run_id: "run-a".into(),
                request_id: "req-2".into(),
                content_digest: "digest-req-2".into(),
            })
            .is_none()
        );

        // Fabricated direct approval action from untrusted Luau is rejected.
        assert!(
            crate::decode_json::<Action>(
                r#"{"kind":"approve_promotion","run_id":"run-a","request_id":"req-1","content_digest":"digest-req-1"}"#,
            )
            .is_err()
        );
    }
}
